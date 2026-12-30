//! Images a scene draws, from the caller's registry, as PDF image XObjects.
//!
//! Decoding is `otf-pixels`' work. A JPEG whose header it reads (8-bit,
//! baseline or progressive Huffman: what every PDF reader decodes) is
//! embedded as it is (`DCTDecode`), CMYK included; it refuses 12-bit,
//! arithmetic and lossless JPEGs. Anything else is decoded to 8-bit grey or
//! RGB and compressed with Flate; alpha, which `otf-pixels` keeps straight,
//! becomes a soft mask (`/SMask`). Rows are the image's stored rows, as
//! `otf-pixels` gives them: orientation is the caller's to apply.
//!
//! Pixels that carry an ICC profile are written in it (`ICCBased`), not
//! converted (D61). One of few colours is written with a palette
//! (`Indexed`) if that is smaller, and one of a single colour that is there or
//! not as a stencil (`ImageMask`) painted in it (D64).

use std::collections::BTreeMap;
use std::sync::Arc;

use otf_2d_engine_scene::{ImageRef, Sampling};
use otf_pdf_doc::Store;
use otf_pdf_syntax::filters::flate_encode;
use otf_pdf_syntax::{Dict, Name, ObjId, Object, PdfString, Stream};
use otf_pixels::{
    EncodeOptions, Format, Image, ImageDescriptor, JpegColour, OpenOptions, PixelFormat,
    read_jpeg_header,
};

use crate::{Error, Result};

/// The colour space a JPEG is embedded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JpegSpace {
    Gray,
    Rgb,
    /// CMYK, or YCCK (the reader undoes the transform); `inverted` when
    /// `otf-pixels` takes 255 for no ink, because an Adobe marker says so or
    /// by assumption.
    Cmyk {
        inverted: bool,
    },
}

/// How a reader fits an image's colours into what it shows them on
/// (ISO 32000-1, 8.6.5.8): the image's `/Intent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RenderingIntent {
    /// Keeps the relations between colours, for photographs.
    Perceptual,
    /// Exact colours but for the white, which is the medium's: what readers
    /// do when nothing is said.
    RelativeColorimetric,
    /// Keeps colours vivid, for charts.
    Saturation,
    /// Exact colours, the white included, for proofs.
    AbsoluteColorimetric,
}

impl RenderingIntent {
    fn name(self) -> &'static str {
        match self {
            Self::Perceptual => "Perceptual",
            Self::RelativeColorimetric => "RelativeColorimetric",
            Self::Saturation => "Saturation",
            Self::AbsoluteColorimetric => "AbsoluteColorimetric",
        }
    }
}

/// `profile`, if a PDF can name it as the space of pixels with `channels`
/// colours: a well-formed header, a class of device images come from or go
/// to, and as many colours.
fn usable(profile: &[u8], channels: usize) -> bool {
    let word = |at: usize| profile.get(at..at + 4);
    let space: &[u8] = match channels {
        1 => b"GRAY",
        3 => b"RGB ",
        4 => b"CMYK",
        _ => return false,
    };
    word(36) == Some(b"acsp")
        && word(16) == Some(space)
        && matches!(word(12), Some(b"scnr" | b"mntr" | b"prtr" | b"spac"))
        && word(0)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_be_bytes)
            == u32::try_from(profile.len()).ok()
}

/// The colour of `data`'s opaque pixels, if all others are transparent and
/// it has any of those; black if none is opaque.
fn stencil(data: &ImageData) -> Option<Vec<u8>> {
    let ImageData::Samples {
        gray,
        color,
        alpha: Some(alpha),
        ..
    } = data
    else {
        return None;
    };
    let mut found: Option<&[u8]> = None;
    for (pixel, a) in color.chunks_exact(if *gray { 1 } else { 3 }).zip(alpha) {
        match a {
            0 => {}
            255 if found.is_none_or(|f| f == pixel) => found = Some(pixel),
            _ => return None,
        }
    }
    Some(found.unwrap_or(&[0]).to_vec())
}

/// Packs `values`, each of `bits` bits, high bits first, every row of `width`
/// beginning a byte.
fn pack(values: impl Iterator<Item = u8>, width: usize, bits: usize) -> Vec<u8> {
    let row = (width * bits).div_ceil(8);
    let mut out = Vec::new();
    for (i, v) in values.enumerate() {
        let bit = i % width * bits;
        if bit == 0 {
            out.resize(out.len() + row, 0);
        }
        let at = out.len() - row + bit / 8;
        if let Some(byte) = out.get_mut(at) {
            *byte |= v << (8 - bits - bit % 8);
        }
    }
    out
}

/// Pixels as indices into the colours they have.
struct Palette {
    /// The colours, one after another, in order.
    colors: Vec<u8>,
    /// Its last index.
    last: usize,
    bits: usize,
    indices: Vec<u8>,
}

/// `color` with a palette, if it has 256 colours or fewer and that takes
/// fewer bits for each pixel.
fn palette(color: &[u8], width: u32, channels: usize) -> Option<Palette> {
    let mut colors = BTreeMap::new();
    let mut last: &[u8] = &[];
    for pixel in color.chunks_exact(channels) {
        if pixel != last {
            colors.insert(pixel, 0u8);
            last = pixel;
            if colors.len() > 256 {
                return None;
            }
        }
    }
    let bits = match colors.len() {
        0..=2 => 1,
        3..=4 => 2,
        5..=16 => 4,
        _ => 8,
    };
    if bits >= channels * 8 {
        return None;
    }
    for (index, place) in colors.values_mut().enumerate() {
        *place = u8::try_from(index).ok()?;
    }
    let pixels = color.chunks_exact(channels);
    Some(Palette {
        last: colors.len().checked_sub(1)?,
        bits,
        indices: pack(
            pixels.map(|p| colors.get(p).copied().unwrap_or(0)),
            width as usize,
            bits,
        ),
        colors: colors.into_keys().flatten().copied().collect(),
    })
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
    /// The ICC profile its colours are in, if not the device's.
    icc: Option<Arc<[u8]>>,
    pub intent: Option<RenderingIntent>,
    /// The one colour of its opaque pixels, if the others are transparent:
    /// it is a stencil. Grey is one value, RGB three.
    stencil: Option<Vec<u8>>,
    /// Drawn nearest (`/Interpolate false`), and drawn smooth.
    pub used: [bool; 2],
}

impl ImageEntry {
    /// `profile` is left out if it cannot be the pixels': one that is
    /// damaged, or of another colour model.
    pub fn new(data: ImageData, profile: Option<Vec<u8>>) -> Self {
        let channels = match &data {
            ImageData::Jpeg { space, .. } => match space {
                JpegSpace::Gray => 1,
                JpegSpace::Rgb => 3,
                JpegSpace::Cmyk { .. } => 4,
            },
            ImageData::Samples { gray, .. } => {
                if *gray {
                    1
                } else {
                    3
                }
            }
        };
        let icc: Option<Arc<[u8]>> = profile.filter(|p| usable(p, channels)).map(Arc::from);
        Self {
            // The colour of a stencil is the page's to set, in a device's
            // space.
            stencil: if icc.is_none() { stencil(&data) } else { None },
            data,
            icc,
            intent: None,
            used: [false; 2],
        }
    }

    /// The colour to paint it in, if it is written as a stencil.
    pub fn stencil(&self) -> Option<&[u8]> {
        self.stencil.as_deref()
    }

    /// Whether any of it is not opaque.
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
            ImageData::Samples {
                width,
                height,
                gray,
                color,
                alpha,
            } if colours && self.icc.is_some() => {
                let pixel = if *gray {
                    PixelFormat::Gray8
                } else {
                    PixelFormat::Rgb8
                };
                let image =
                    Image::from_raw(ImageDescriptor::new(*width, *height, pixel)?, color.clone())?
                        .with_icc_profile(self.icc.as_deref().map(<[u8]>::to_vec))
                        .to_srgb();
                let ImageData::Samples { gray, color, .. } = decode(image)? else {
                    return Err(Error::Unsupported("an image that does not decode"));
                };
                decoded = ImageData::Samples {
                    width: *width,
                    height: *height,
                    gray,
                    color,
                    alpha: alpha.clone(),
                };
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

    /// The major version of the ICC profile it is written in.
    pub fn profile_version(&self) -> Option<u8> {
        self.icc.as_ref()?.get(8).copied()
    }

    /// Whether its samples are CMYK, of no particular device.
    pub fn is_cmyk(&self) -> bool {
        self.icc.is_none()
            && matches!(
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

/// The entry for `image`, decoded, in the profile it carries.
pub(crate) fn from_image(image: Image) -> Result<ImageEntry> {
    let profile = image.icc_profile().map(<[u8]>::to_vec);
    Ok(ImageEntry::new(decode(image)?, profile))
}

/// Reads an encoded image: a JPEG `otf-pixels` reads as 8-bit grey or RGB is
/// kept as it is; anything else is decoded. Neither is converted from the
/// profile it carries.
pub(crate) fn read_encoded(bytes: Vec<u8>) -> Result<ImageEntry> {
    let stored = OpenOptions::default().with_to_srgb(false);
    if bytes.starts_with(&[0xff, 0xd8]) {
        // A JPEG: embedded as it is when its header reads, else refused
        // with the reason `otf-pixels` gives.
        let header = read_jpeg_header(&bytes)?;
        let space = match (header.colour, header.components) {
            (JpegColour::Gray, 1) => JpegSpace::Gray,
            (JpegColour::YCbCr | JpegColour::Rgb, 3) => JpegSpace::Rgb,
            (JpegColour::Cmyk | JpegColour::Ycck, 4) => JpegSpace::Cmyk {
                inverted: header.ink_inversion().is_some(),
            },
            _ => return Err(Error::Unsupported("a JPEG with an unusual colour model")),
        };
        if header.bits_per_sample != 8 || header.width == 0 || header.height == 0 {
            return Err(Error::Unsupported("a JPEG that is not 8-bit or is empty"));
        }
        // The header read, so this does too; it decodes no pixels.
        let profile = Image::from_stream_with(std::io::Cursor::new(bytes.clone()), stored)
            .ok()
            .and_then(|image| image.icc_profile().map(<[u8]>::to_vec));
        let data = ImageData::Jpeg {
            width: header.width,
            height: header.height,
            space,
            bytes,
        };
        return Ok(ImageEntry::new(data, profile));
    }
    from_image(Image::from_stream_with(
        std::io::Cursor::new(bytes),
        stored,
    )?)
}

/// The ICC profiles a document holds, each once.
pub(crate) type Profiles = BTreeMap<Arc<[u8]>, ObjId>;

/// The `ICCBased` space of `profile`, whose device space is `device`.
fn icc_based(
    store: &mut Store,
    profiles: &mut Profiles,
    profile: &Arc<[u8]>,
    device: &str,
) -> Result<Object> {
    let id = match profiles.get(profile) {
        Some(id) => *id,
        None => {
            let mut dict = Dict::new();
            let n = match device {
                "DeviceGray" => 1i64,
                "DeviceCMYK" => 4,
                _ => 3,
            };
            dict.insert("N", n);
            dict.insert("Alternate", Name::from(device));
            dict.insert("Filter", Name::from("FlateDecode"));
            let id = store.add(Object::Stream(Stream {
                dict,
                raw: flate_encode(profile)?.into(),
            }))?;
            profiles.insert(Arc::clone(profile), id);
            id
        }
    };
    Ok(Object::Array(vec![
        Object::Name(Name::from("ICCBased")),
        Object::Ref(id),
    ]))
}

/// Writes the XObjects `entry` was drawn as and returns them by name.
pub(crate) fn embed(
    store: &mut Store,
    handle: ImageRef,
    entry: &ImageEntry,
    interpolate: bool,
    profiles: &mut Profiles,
) -> Result<Vec<(String, ObjId)>> {
    let mut out = Vec::new();
    if entry.used == [false; 2] {
        return Ok(out);
    }
    // The samples (and mask) are shared by both sampling variants.
    let mut indexed = None;
    let (mut base, raw, mask) = match &entry.data {
        ImageData::Samples {
            width,
            height,
            alpha: Some(alpha),
            ..
        } if entry.stencil.is_some() => {
            let mut d = header(*width, *height, "DeviceGray");
            d.remove(b"ColorSpace");
            d.insert("ImageMask", true);
            d.insert("BitsPerComponent", 1i64);
            d.insert("Filter", Name::from("FlateDecode"));
            // A stencil paints where it is 0.
            let holes = alpha.iter().map(|a| u8::from(*a == 0));
            (d, flate_encode(&pack(holes, *width as usize, 1))?, None)
        }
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
            let mut raw = flate_encode(color)?;
            if let Some(p) = palette(color, *width, if *gray { 1 } else { 3 }) {
                let packed = flate_encode(&p.indices)?;
                // The palette is written in hexadecimal, in an array.
                if packed.len() + 2 * p.colors.len() + "[/Indexed  255 <>]".len() < raw.len() {
                    raw = packed;
                    d.insert("BitsPerComponent", i64::try_from(p.bits).unwrap_or(8));
                    indexed = Some((p.last, p.colors));
                }
            }
            (d, raw, mask)
        }
    };
    if let Some(mask) = mask {
        base.insert("SMask", mask);
    }
    if let Some(profile) = &entry.icc
        && let Some(Object::Name(device)) = base.get(b"ColorSpace")
    {
        let device = String::from_utf8_lossy(device.as_bytes()).into_owned();
        let space = icc_based(store, profiles, profile, &device)?;
        base.insert("ColorSpace", space);
    }
    if let Some((last, colors)) = indexed
        && let Some(space) = base.get(b"ColorSpace").cloned()
    {
        base.insert(
            "ColorSpace",
            vec![
                Object::Name(Name::from("Indexed")),
                space,
                Object::Int(i64::try_from(last).unwrap_or(255)),
                Object::String(PdfString::hex(colors)),
            ],
        );
    }
    if let Some(intent) = entry.intent.filter(|_| entry.stencil.is_none()) {
        base.insert("Intent", Name::from(intent.name()));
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
        let entry = from_image(raw(256, 1, PixelFormat::Rgba8, straight.clone())).unwrap();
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
    fn a_profile_must_fit_the_pixels() {
        let profile = crate::icc::srgb(false);
        assert!(usable(&profile, 3));
        // Of other colour models, cut short, and not a profile.
        assert!(!usable(&profile, 1) && !usable(&profile, 4) && !usable(&profile, 2));
        assert!(!usable(&profile[..200], 3));
        assert!(!usable(b"not a profile", 3) && !usable(&[], 3));
        // A device link is a class no image is in.
        let mut link = profile;
        link[12..16].copy_from_slice(b"link");
        assert!(!usable(&link, 3));
    }

    #[test]
    fn names_tell_sampling_apart() {
        let mut entry = ImageEntry::new(
            ImageData::Samples {
                width: 1,
                height: 1,
                gray: true,
                color: vec![0],
                alpha: None,
            },
            None,
        );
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
