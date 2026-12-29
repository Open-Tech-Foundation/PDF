//! Images a scene draws, from the caller's registry, as PDF image XObjects.
//!
//! Decoding is `otf-pixels`' work. A JPEG whose header it reads (8-bit,
//! baseline or progressive Huffman: what every PDF reader decodes) is
//! embedded as it is (`DCTDecode`), CMYK included; it refuses 12-bit,
//! arithmetic and lossless JPEGs. Anything else is decoded to 8-bit grey or
//! RGB and compressed with Flate; alpha, which `otf-pixels` keeps straight,
//! becomes a soft mask (`/SMask`). Rows are the image's stored rows, as
//! `otf-pixels` gives them: orientation is the caller's to apply.

use otf_2d_engine_scene::{ImageRef, Sampling};
use otf_pdf_doc::Store;
use otf_pdf_syntax::filters::flate_encode;
use otf_pdf_syntax::{Dict, Name, ObjId, Object, Stream};
use otf_pixels::{EncodeOptions, Format, Image, JpegColour, PixelFormat, read_jpeg_header};

use crate::{Error, Result};

/// The colour space a JPEG is embedded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JpegSpace {
    Gray,
    Rgb,
    /// CMYK, or YCCK (the reader undoes the transform); `inverted` when
    /// Adobe stored the samples inverted.
    Cmyk {
        inverted: bool,
    },
}

/// An image's pixels, ready to embed.
#[derive(Debug)]
pub(crate) enum ImageData {
    /// A JPEG embedded as it is.
    Jpeg {
        bytes: Vec<u8>,
        width: u32,
        height: u32,
        space: JpegSpace,
    },
    /// Decoded 8-bit samples, rows packed, with alpha apart if it has any
    /// that is not opaque.
    Samples {
        width: u32,
        height: u32,
        gray: bool,
        color: Vec<u8>,
        alpha: Option<Vec<u8>>,
    },
}

/// A registered image, and how it has been drawn.
#[derive(Debug)]
pub(crate) struct ImageEntry {
    pub data: ImageData,
    /// Drawn nearest (`/Interpolate false`), and drawn smooth.
    pub used: [bool; 2],
}

impl ImageEntry {
    pub fn new(data: ImageData) -> Self {
        Self {
            data,
            used: [false; 2],
        }
    }

    /// Whether it is drawn with a soft mask for its alpha.
    pub fn has_alpha(&self) -> bool {
        matches!(self.data, ImageData::Samples { alpha: Some(_), .. })
    }

    /// Its pixels as 2D-Engine takes them: RGBA, premultiplied, sRGB-encoded.
    /// Without `colours`, white: only the alpha is wanted, and a JPEG need
    /// not be decoded for it.
    pub fn premultiplied(&self, colours: bool) -> Result<Vec<u8>> {
        let decoded;
        let data = match &self.data {
            ImageData::Jpeg { bytes, .. } if colours => {
                decoded = decode(Image::from_stream(std::io::Cursor::new(bytes.clone()))?)?;
                &decoded
            }
            data => data,
        };
        let (w, h) = self.size();
        let count = w as usize * h as usize;
        let mut out = Vec::with_capacity(count.saturating_mul(4));
        let (gray, color, alpha) = match data {
            ImageData::Samples {
                gray, color, alpha, ..
            } => (*gray, color.as_slice(), alpha.as_deref()),
            ImageData::Jpeg { .. } => (true, &[][..], None),
        };
        let channels = if gray { 1 } else { 3 };
        for i in 0..count {
            let a = alpha.and_then(|m| m.get(i)).copied().unwrap_or(255);
            let sample = |c: usize| {
                let at = i * channels + if gray { 0 } else { c };
                let v = if colours {
                    color.get(at).copied()
                } else {
                    None
                };
                let v = u32::from(v.unwrap_or(255)) * u32::from(a);
                u8::try_from((v + 127) / 255).unwrap_or(255)
            };
            out.extend([sample(0), sample(1), sample(2), a]);
        }
        Ok(out)
    }

    /// Whether its samples are CMYK.
    pub fn is_cmyk(&self) -> bool {
        matches!(
            self.data,
            ImageData::Jpeg {
                space: JpegSpace::Cmyk { .. },
                ..
            }
        )
    }

    pub fn size(&self) -> (u32, u32) {
        match self.data {
            ImageData::Jpeg { width, height, .. } | ImageData::Samples { width, height, .. } => {
                (width, height)
            }
        }
    }

    /// Records a draw with `sampling` and returns the `/XObject` name.
    pub fn draw(&mut self, handle: ImageRef, sampling: Sampling) -> Name {
        let smooth = sampling == Sampling::Bilinear;
        if let Some(used) = self.used.get_mut(usize::from(smooth)) {
            *used = true;
        }
        Name::from(resource_name(handle, smooth).as_str())
    }
}

/// The `/XObject` name of `handle` drawn smooth or not.
pub(crate) fn resource_name(handle: ImageRef, smooth: bool) -> String {
    format!("Im{}{}", handle.index(), if smooth { "s" } else { "" })
}

/// Decodes `image` to 8-bit samples.
pub(crate) fn decode(image: Image) -> Result<ImageData> {
    let descriptor = image.descriptor()?;
    let (gray, has_alpha) = match descriptor.pixel {
        PixelFormat::Gray8 | PixelFormat::Gray16 => (true, false),
        PixelFormat::GrayA8 => (true, true),
        PixelFormat::Rgb8 | PixelFormat::Rgb16 | PixelFormat::RgbF32 => (false, false),
        _ => (false, true),
    };
    let target = match (gray, has_alpha) {
        (true, false) => PixelFormat::Gray8,
        (true, true) => PixelFormat::GrayA8,
        (false, false) => PixelFormat::Rgb8,
        (false, true) => PixelFormat::Rgba8,
    };
    let bytes = image
        .to_pixel_format(target)
        .output(Format::Raw, EncodeOptions::default())
        .bytes()?;
    let (width, height) = (descriptor.width, descriptor.height);
    let channels = usize::from(!gray) * 2 + 1;
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(channels + usize::from(has_alpha)))
        .ok_or(Error::Unsupported("an image too large to address"))?;
    if bytes.len() != expected || width == 0 || height == 0 {
        return Err(Error::Unsupported(
            "an image whose pixels do not match its size",
        ));
    }
    let (color, alpha) = if has_alpha {
        let stride = channels + 1;
        let mut color = Vec::with_capacity(bytes.len() / stride * channels);
        let mut alpha = Vec::with_capacity(bytes.len() / stride);
        for pixel in bytes.chunks_exact(stride) {
            let (c, a) = pixel.split_at(channels);
            color.extend_from_slice(c);
            alpha.extend_from_slice(a);
        }
        let opaque = alpha.iter().all(|a| *a == 255);
        (color, (!opaque).then_some(alpha))
    } else {
        (bytes, None)
    };
    Ok(ImageData::Samples {
        width,
        height,
        gray,
        color,
        alpha,
    })
}

/// Reads an encoded image: a JPEG `otf-pixels` reads as 8-bit grey or RGB is
/// kept as it is; anything else is decoded.
pub(crate) fn read_encoded(bytes: Vec<u8>) -> Result<ImageData> {
    if bytes.starts_with(&[0xff, 0xd8]) {
        // A JPEG: embedded as it is when its header reads, else refused
        // with the reason `otf-pixels` gives.
        let header = read_jpeg_header(&bytes)?;
        let space = match (header.colour, header.components) {
            (JpegColour::Gray, 1) => JpegSpace::Gray,
            (JpegColour::YCbCr | JpegColour::Rgb, 3) => JpegSpace::Rgb,
            (JpegColour::Cmyk | JpegColour::Ycck, 4) => JpegSpace::Cmyk {
                inverted: header.inverted(),
            },
            _ => return Err(Error::Unsupported("a JPEG with an unusual colour model")),
        };
        if header.bits_per_sample != 8 || header.width == 0 || header.height == 0 {
            return Err(Error::Unsupported("a JPEG that is not 8-bit or is empty"));
        }
        return Ok(ImageData::Jpeg {
            width: header.width,
            height: header.height,
            space,
            bytes,
        });
    }
    decode(Image::from_stream(std::io::Cursor::new(bytes))?)
}

/// Writes the XObjects `entry` was drawn as and returns them by name.
pub(crate) fn embed(
    store: &mut Store,
    handle: ImageRef,
    entry: &ImageEntry,
    interpolate: bool,
) -> Result<Vec<(String, ObjId)>> {
    let mut out = Vec::new();
    // The samples (and mask) are shared by both sampling variants.
    let (mut base, raw, mask) = match &entry.data {
        ImageData::Jpeg {
            bytes,
            width,
            height,
            space,
        } => {
            let mut d = header(
                *width,
                *height,
                match space {
                    JpegSpace::Gray => "DeviceGray",
                    JpegSpace::Rgb => "DeviceRGB",
                    JpegSpace::Cmyk { .. } => "DeviceCMYK",
                },
            );
            if *space == (JpegSpace::Cmyk { inverted: true }) {
                d.insert(
                    "Decode",
                    [1i64, 0, 1, 0, 1, 0, 1, 0]
                        .iter()
                        .map(|v| Object::Int(*v))
                        .collect::<Vec<_>>(),
                );
            }
            d.insert("Filter", Name::from("DCTDecode"));
            (d, bytes.clone(), None)
        }
        ImageData::Samples {
            width,
            height,
            gray,
            color,
            alpha,
        } => {
            let mut d = header(
                *width,
                *height,
                if *gray { "DeviceGray" } else { "DeviceRGB" },
            );
            d.insert("Filter", Name::from("FlateDecode"));
            let mask = match alpha {
                Some(alpha) => {
                    let mut m = header(*width, *height, "DeviceGray");
                    m.insert("Filter", Name::from("FlateDecode"));
                    Some(store.add(Object::Stream(Stream {
                        dict: m,
                        raw: flate_encode(alpha)?.into(),
                    }))?)
                }
                None => None,
            };
            (d, flate_encode(color)?, mask)
        }
    };
    if let Some(mask) = mask {
        base.insert("SMask", mask);
    }
    for (smooth, used) in [(false, entry.used[0]), (true, entry.used[1])] {
        if !used {
            continue;
        }
        let mut dict = base.clone();
        if smooth && interpolate {
            dict.insert("Interpolate", true);
        }
        let id = store.add(Object::Stream(Stream {
            dict,
            raw: raw.clone().into(),
        }))?;
        out.push((resource_name(handle, smooth), id));
    }
    Ok(out)
}

fn header(width: u32, height: u32, space: &str) -> Dict {
    let mut d = Dict::new();
    d.insert("Type", Name::from("XObject"));
    d.insert("Subtype", Name::from("Image"));
    d.insert("Width", i64::from(width));
    d.insert("Height", i64::from(height));
    d.insert("ColorSpace", Name::from(space));
    d.insert("BitsPerComponent", 8i64);
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use otf_pixels::ImageDescriptor;

    fn raw(width: u32, height: u32, pixel: PixelFormat, bytes: Vec<u8>) -> Image {
        let descriptor = ImageDescriptor::new(width, height, pixel).unwrap();
        Image::from_raw(descriptor, bytes).unwrap()
    }

    #[test]
    fn alpha_is_split_into_a_mask() {
        let image = raw(
            2,
            1,
            PixelFormat::Rgba8,
            vec![255, 0, 0, 255, 0, 0, 255, 128],
        );
        let ImageData::Samples {
            color, alpha, gray, ..
        } = decode(image).unwrap()
        else {
            panic!("not samples");
        };
        assert!(!gray);
        assert_eq!(color, [255, 0, 0, 0, 0, 255]);
        assert_eq!(alpha, Some(vec![255, 128]));
    }

    /// What the engine is given is what `otf-pixels` takes back from it: the
    /// two multiply alike, encoded sRGB by alpha.
    #[test]
    fn premultiplied_pixels_are_the_ones_pixels_reads() {
        let straight: Vec<u8> = (0..=255u8).flat_map(|a| [200, 60, a, a]).collect();
        let entry =
            ImageEntry::new(decode(raw(256, 1, PixelFormat::Rgba8, straight.clone())).unwrap());
        let ours = entry.premultiplied(true).unwrap();
        let order = otf_pixels::ChannelOrder::Rgba;
        let back = Image::from_srgb_premultiplied(256, 1, 1024, order, &ours)
            .unwrap()
            .output(Format::Raw, EncodeOptions::default())
            .bytes()
            .unwrap();
        for (was, is) in straight.chunks(4).zip(back.chunks(4)) {
            let a = was[3];
            assert_eq!(is[3], a);
            // As near as the multiplied byte can hold it.
            let near = 128u8.checked_div(a).map_or(255, |n| n.saturating_add(1));
            for c in 0..3 {
                assert!(a == 0 || was[c].abs_diff(is[c]) <= near, "{was:?} {is:?}");
            }
        }
    }

    #[test]
    fn opaque_alpha_needs_no_mask() {
        let image = raw(1, 1, PixelFormat::GrayA8, vec![9, 255]);
        let ImageData::Samples {
            color, alpha, gray, ..
        } = decode(image).unwrap()
        else {
            panic!("not samples");
        };
        assert!(gray);
        assert_eq!(color, [9]);
        assert_eq!(alpha, None);
    }

    #[test]
    fn sixteen_bit_narrows_to_eight() {
        let image = raw(1, 1, PixelFormat::Gray16, vec![0xff, 0xff]);
        let ImageData::Samples { color, .. } = decode(image).unwrap() else {
            panic!("not samples");
        };
        assert_eq!(color, [255]);
    }

    #[test]
    fn names_tell_sampling_apart() {
        let mut entry = ImageEntry::new(ImageData::Samples {
            width: 1,
            height: 1,
            gray: true,
            color: vec![0],
            alpha: None,
        });
        assert_eq!(
            entry.draw(ImageRef(3), Sampling::Nearest),
            Name::from("Im3")
        );
        assert_eq!(
            entry.draw(ImageRef(3), Sampling::Bilinear),
            Name::from("Im3s")
        );
        assert_eq!(entry.used, [true, true]);
    }
}
