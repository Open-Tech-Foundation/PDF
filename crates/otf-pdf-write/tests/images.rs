//! Images end to end: drawn and painted from the caller's registry, saved,
//! reopened, checked in structure, and rendered by poppler (`pdftoppm`, when
//! installed) to check orientation, clipping and alpha.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::process::Command;

use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::{Dict, Object, OpenOptions, Stream};
use otf_pdf_write::geom::{Affine, Path, Point, Rect, Size};
use otf_pdf_write::scene::{
    FillRule, ImageRef, Paint, Sampling, Scene, SceneBuilder, SceneUnit, StrokeStyle, TransformRef,
};
use otf_pdf_write::{Error, PdfWriter};
use otf_pixels::{
    EncodeOptions, Format, Image, ImageDescriptor, InkInversion, PixelFormat, read_jpeg_header,
};

const SIZE: f64 = 100.0;
const IMG: ImageRef = ImageRef(0);

/// 2 × 2: red, green / blue, transparent.
fn quadrants() -> Image {
    let pixels = vec![
        255, 0, 0, 255, 0, 255, 0, 255, //
        0, 0, 255, 255, 0, 0, 0, 0,
    ];
    Image::from_raw(
        ImageDescriptor::new(2, 2, PixelFormat::Rgba8).unwrap(),
        pixels,
    )
    .unwrap()
}

/// A 16 × 16 JPEG of one colour.
fn jpeg(rgb: [u8; 3]) -> Vec<u8> {
    let pixels: Vec<u8> = (0..16 * 16).flat_map(|_| rgb).collect();
    Image::from_raw(
        ImageDescriptor::new(16, 16, PixelFormat::Rgb8).unwrap(),
        pixels,
    )
    .unwrap()
    .output(Format::Jpeg, EncodeOptions::with_quality(95).unwrap())
    .bytes()
    .unwrap()
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Path {
    let mut b = Path::builder();
    b.rect(Rect::new(x, y, x + w, y + h));
    b.finish()
}

fn page(
    add: impl FnOnce(&mut PdfWriter),
    build: impl FnOnce(&mut SceneBuilder<'_>),
) -> Result<Vec<u8>, Error> {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    build(&mut b);
    b.finish().unwrap();
    let mut w = PdfWriter::new();
    add(&mut w);
    w.add_scene(&scene, Size::new(SIZE, SIZE))?;
    Ok(w.finish()?.save(&SaveOptions::default()).unwrap())
}

fn with_quadrants(w: &mut PdfWriter) {
    w.add_image(IMG, quadrants()).unwrap();
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// The page's image XObjects, by name.
fn images(doc: &Document) -> Vec<(String, Stream)> {
    let page = &doc.pages().unwrap()[0];
    let res = doc
        .store()
        .resolve_dict(page.dict.get(b"Resources").unwrap())
        .unwrap();
    let Some(x) = res.get(b"XObject") else {
        return Vec::new();
    };
    let x: Dict = doc.store().resolve_dict(x).unwrap();
    x.iter()
        .filter_map(|(name, o)| match doc.store().resolve(o) {
            Object::Stream(s) if s.dict.get(b"Subtype") == Some(&Object::Name("Image".into())) => {
                Some((String::from_utf8_lossy(name.as_bytes()).into_owned(), s))
            }
            _ => None,
        })
        .collect()
}

struct Render {
    width: usize,
    pixels: Vec<u8>,
}

impl Render {
    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.width + x) * 3;
        [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2]]
    }
}

fn render(bytes: &[u8], name: &str) -> Option<Render> {
    let dir = std::env::temp_dir().join("otf-pdf-write-images");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(name);
    std::fs::write(&path, bytes).ok()?;
    let out = Command::new("pdftoppm")
        .args(["-r", "72", "-singlefile"])
        .arg(&path)
        .output()
        .ok()?;
    assert!(out.status.success(), "pdftoppm failed on {name}");
    let data = out.stdout;
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while data[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while !data[i].is_ascii_whitespace() {
            i += 1;
        }
        fields.push(String::from_utf8_lossy(&data[start..i]).into_owned());
    }
    Some(Render {
        width: fields[1].parse().unwrap(),
        pixels: data[i + 1..].to_vec(),
    })
}

fn near(actual: [u8; 3], expected: [u8; 3], tolerance: u8) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= tolerance)
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255, 255, 255];

#[test]
fn an_image_keeps_its_orientation_and_alpha() {
    // Image space is [0, 2]²; scaled by 50 it covers the page.
    let bytes = page(with_quadrants, |b| {
        b.draw_image(IMG, Affine::scale(50.0), Sampling::Nearest, 1.0)
            .unwrap();
    })
    .unwrap();
    let doc = open(&bytes);
    let found = images(&doc);
    assert_eq!(found.len(), 1);
    let (name, image) = &found[0];
    assert_eq!(name, "Im0");
    assert_eq!(image.dict.get(b"Width"), Some(&Object::Int(2)));
    assert!(image.dict.get(b"SMask").is_some());
    assert!(image.dict.get(b"Interpolate").is_none());
    if let Some(r) = render(&bytes, "quadrants.pdf") {
        assert!(near(r.at(25, 25), RED, 2), "{:?}", r.at(25, 25));
        assert!(near(r.at(75, 25), GREEN, 2), "{:?}", r.at(75, 25));
        assert!(near(r.at(25, 75), BLUE, 2), "{:?}", r.at(25, 75));
        // Transparent: the white page shows.
        assert!(near(r.at(75, 75), WHITE, 2), "{:?}", r.at(75, 75));
    }
}

#[test]
fn a_jpeg_is_embedded_as_it_is() {
    let file = jpeg([200, 40, 40]);
    let bytes = page(
        |w| w.add_encoded_image(IMG, file.clone()).unwrap(),
        |b| {
            b.draw_image(IMG, Affine::scale(SIZE / 16.0), Sampling::Bilinear, 1.0)
                .unwrap();
        },
    )
    .unwrap();
    let doc = open(&bytes);
    let found = images(&doc);
    assert_eq!(found.len(), 1);
    let (name, image) = &found[0];
    assert_eq!(name, "Im0s");
    assert_eq!(
        image.dict.get(b"Filter"),
        Some(&Object::Name("DCTDecode".into()))
    );
    assert_eq!(image.dict.get(b"Interpolate"), Some(&Object::Bool(true)));
    assert_eq!(&image.raw[..], &file[..], "the JPEG's bytes, unchanged");
    if let Some(r) = render(&bytes, "jpeg.pdf") {
        assert!(near(r.at(50, 50), [200, 40, 40], 8), "{:?}", r.at(50, 50));
    }
}

/// A CMYK fixture from `corpus/images` (`scripts/generate-test-images.py`):
/// cyan, magenta (top), yellow, black (bottom).
fn cmyk_fixture(name: &str) -> Vec<u8> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/images")
        .join(name);
    std::fs::read(path).unwrap()
}

/// Checks a CMYK JPEG that `otf-pixels` takes as inverted for the reason
/// `why` is embedded unchanged in `DeviceCMYK`, with the `/Decode` that
/// inverts it, and renders in its colours.
fn check_cmyk(name: &str, why: InkInversion) {
    let file = cmyk_fixture(name);
    let header = read_jpeg_header(&file).unwrap();
    assert_eq!(header.ink_inversion(), Some(why), "{name}");
    // How `otf-pixels` opens it, by quadrant.
    let opened = Image::from_stream(std::io::Cursor::new(file.clone()))
        .unwrap()
        .output(Format::Raw, EncodeOptions::default())
        .bytes()
        .unwrap();
    let opened = &opened[opened.len() - 64 * 64 * 3..];
    let bytes = page(
        |w| w.add_encoded_image(IMG, file.clone()).unwrap(),
        |b| {
            b.draw_image(IMG, Affine::scale(SIZE / 64.0), Sampling::Nearest, 1.0)
                .unwrap();
        },
    )
    .unwrap();
    let doc = open(&bytes);
    let (_, image) = &images(&doc)[0];
    assert_eq!(
        image.dict.get(b"ColorSpace"),
        Some(&Object::Name("DeviceCMYK".into()))
    );
    assert_eq!(
        image.dict.get(b"Filter"),
        Some(&Object::Name("DCTDecode".into()))
    );
    assert_eq!(
        image.dict.get(b"Decode"),
        Some(&Object::Array(
            [1, 0, 1, 0, 1, 0, 1, 0].map(Object::Int).to_vec()
        ))
    );
    assert_eq!(&image.raw[..], &file[..], "the JPEG's bytes, unchanged");
    if let Some(r) = render(&bytes, name) {
        // Process colours, as poppler converts DeviceCMYK.
        for ((x, y), expected) in [
            ((25, 25), [0, 172, 239]),
            ((75, 25), [236, 0, 139]),
            ((25, 75), [255, 241, 0]),
            ((75, 75), [35, 31, 32]),
        ] {
            assert!(
                near(r.at(x, y), expected, 16),
                "{name} at ({x}, {y}): {:?}, not {expected:?}",
                r.at(x, y)
            );
            // Its inks are brighter, by formula, but the same ones.
            let at = (y * 64 / 100 * 64 + x * 64 / 100) * 3;
            let light = |rgb: &[u8]| -> Vec<bool> { rgb.iter().map(|v| *v > 128).collect() };
            assert_eq!(light(&opened[at..at + 3]), light(&r.at(x, y)), "{name}");
        }
    }
}

#[test]
fn an_adobe_cmyk_jpeg_is_embedded_inverted() {
    check_cmyk("cmyk-adobe.jpg", InkInversion::Marked);
}

/// Nothing in the file says its samples are inverted: it is embedded as
/// `otf-pixels` opens it, which assumes so.
#[test]
fn a_cmyk_jpeg_without_a_marker_is_embedded_inverted() {
    check_cmyk("cmyk-unmarked.jpg", InkInversion::Assumed);
}

#[test]
fn other_formats_are_decoded() {
    let png = quadrants()
        .output(Format::Png, EncodeOptions::default())
        .bytes()
        .unwrap();
    let bytes = page(
        |w| w.add_encoded_image(IMG, png).unwrap(),
        |b| {
            b.draw_image(IMG, Affine::scale(50.0), Sampling::Nearest, 1.0)
                .unwrap();
        },
    )
    .unwrap();
    let doc = open(&bytes);
    let (_, image) = &images(&doc)[0];
    assert_eq!(
        image.dict.get(b"Filter"),
        Some(&Object::Name("FlateDecode".into()))
    );
    if let Some(r) = render(&bytes, "png.pdf") {
        assert!(near(r.at(75, 25), GREEN, 2), "{:?}", r.at(75, 25));
    }
}

#[test]
fn both_samplings_share_the_samples() {
    let bytes = page(with_quadrants, |b| {
        b.draw_image(IMG, Affine::scale(10.0), Sampling::Nearest, 1.0)
            .unwrap();
        b.draw_image(IMG, Affine::scale(20.0), Sampling::Bilinear, 1.0)
            .unwrap();
    })
    .unwrap();
    let doc = open(&bytes);
    let found = images(&doc);
    let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["Im0", "Im0s"]);
    // One soft mask serves both.
    assert_eq!(found[0].1.dict.get(b"SMask"), found[1].1.dict.get(b"SMask"));
}

#[test]
fn an_image_paint_shows_through_its_path() {
    // The image at identity covers [0, 2]²; a path over [0, 1] × [0, 2]
    // shows its left column only. Scaled up to see it.
    let bytes = page(with_quadrants, |b| {
        let paint = Paint::Image {
            image: IMG,
            sampling: Sampling::Nearest,
            transform: TransformRef::NONE,
        };
        b.fill(
            FillRule::NonZero,
            Affine::scale(50.0),
            &paint,
            &rect(0.0, 0.0, 1.0, 2.0),
        )
        .unwrap();
    })
    .unwrap();
    if let Some(r) = render(&bytes, "paint.pdf") {
        assert!(near(r.at(25, 25), RED, 2), "{:?}", r.at(25, 25));
        assert!(near(r.at(25, 75), BLUE, 2), "{:?}", r.at(25, 75));
        // Green is outside the path.
        assert!(near(r.at(75, 25), WHITE, 2), "{:?}", r.at(75, 25));
    }
}

#[test]
fn draw_alpha_fades_the_image() {
    let bytes = page(with_quadrants, |b| {
        b.draw_image(IMG, Affine::scale(50.0), Sampling::Nearest, 0.5)
            .unwrap();
    })
    .unwrap();
    if let Some(r) = render(&bytes, "alpha.pdf") {
        assert!(near(r.at(25, 25), [255, 127, 127], 4), "{:?}", r.at(25, 25));
    }
}

#[test]
fn images_inside_a_translucent_layer() {
    let bytes = page(with_quadrants, |b| {
        b.push_layer(Default::default(), 0.5, Affine::IDENTITY, None)
            .unwrap();
        b.draw_image(IMG, Affine::scale(50.0), Sampling::Nearest, 1.0)
            .unwrap();
        b.pop_layer().unwrap();
    })
    .unwrap();
    if let Some(r) = render(&bytes, "layer.pdf") {
        assert!(near(r.at(75, 25), [127, 255, 127], 4), "{:?}", r.at(75, 25));
        assert!(near(r.at(25, 75), [127, 127, 255], 4), "{:?}", r.at(25, 75));
    }
}

#[test]
fn unused_images_are_not_embedded() {
    let bytes = page(with_quadrants, |_| {}).unwrap();
    assert!(images(&open(&bytes)).is_empty());
}

#[test]
fn refusals() {
    // An image that was never added.
    let err = page(
        |_| {},
        |b| {
            b.draw_image(ImageRef(7), Affine::IDENTITY, Sampling::Nearest, 1.0)
                .unwrap();
        },
    );
    assert!(
        matches!(err, Err(Error::MissingImage(ImageRef(7)))),
        "{err:?}"
    );
    // An image paint on a stroke.
    let err = page(with_quadrants, |b| {
        let paint = Paint::Image {
            image: IMG,
            sampling: Sampling::Nearest,
            transform: TransformRef::NONE,
        };
        let mut line = Path::builder();
        line.move_to(Point::new(0.0, 0.0));
        line.line_to(Point::new(10.0, 10.0));
        b.stroke(
            &StrokeStyle::new(1.0),
            Affine::IDENTITY,
            &paint,
            &line.finish(),
        )
        .unwrap();
    });
    assert!(matches!(err, Err(Error::Unsupported(_))), "{err:?}");
    // Bytes no codec reads.
    let mut w = PdfWriter::new();
    assert!(matches!(
        w.add_encoded_image(IMG, b"not an image".to_vec()),
        Err(Error::Image(_))
    ));
    // A JPEG cut off before its frame, and one cut off inside it.
    let whole = cmyk_fixture("cmyk-adobe.jpg");
    for cut in [&whole[..2], &whole[..40]] {
        assert!(matches!(
            w.add_encoded_image(IMG, cut.to_vec()),
            Err(Error::Image(_))
        ));
    }
}

// ----------------------------------------------- palettes and stencils (D64)

/// A PNG chunk with its checksum.
fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(data.len()).unwrap().to_be_bytes().to_vec();
    out.extend(kind);
    out.extend(data);
    let mut crc = u32::MAX;
    for byte in &out[4..] {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    out.extend((!crc).to_be_bytes());
    out
}

/// What an `Indexed` or `ImageMask` image holds, as `otf-pixels` decodes it:
/// its packed samples and its palette put in a PNG, which packs them alike.
/// A stencil is black where it paints and transparent where it does not.
fn through_pixels(doc: &Document, image: &Stream) -> Vec<u8> {
    let int = |key: &[u8]| image.dict.get(key).unwrap().as_int().unwrap();
    let (width, height, bits) = (int(b"Width"), int(b"Height"), int(b"BitsPerComponent"));
    let mut palette = vec![0; 6];
    let mut transparency = vec![255, 0];
    if image.dict.get(b"ImageMask") != Some(&Object::Bool(true)) {
        let space = doc.store().resolve(image.dict.get(b"ColorSpace").unwrap());
        let space = space.as_array().unwrap();
        assert_eq!(space[0], Object::Name("Indexed".into()));
        let Object::String(colors) = &space[3] else {
            panic!("{space:?}");
        };
        let gray = space[1] == Object::Name("DeviceGray".into());
        let channels = if gray { 1 } else { 3 };
        let last = usize::try_from(space[2].as_int().unwrap()).unwrap();
        assert_eq!(colors.bytes.len(), (last + 1) * channels);
        palette = colors
            .bytes
            .chunks(channels)
            .flat_map(|c| [c[0], c[c.len() / 2], c[c.len() - 1]])
            .collect();
        transparency = vec![255];
    }
    let samples = doc.store().decode_stream(image).unwrap().data;
    let row = usize::try_from((width * bits + 7) / 8).unwrap();
    assert_eq!(samples.len(), row * usize::try_from(height).unwrap());
    // Every row is preceded by its filter: none.
    let filtered: Vec<u8> = samples
        .chunks(row)
        .flat_map(|r| [&[0], r].concat())
        .collect();
    let mut head = Vec::new();
    for side in [width, height] {
        head.extend(u32::try_from(side).unwrap().to_be_bytes());
    }
    head.extend([u8::try_from(bits).unwrap(), 3, 0, 0, 0]);
    let packed = otf_pdf_syntax::filters::flate_encode(&filtered).unwrap();
    let png = [
        b"\x89PNG\r\n\x1a\n".to_vec(),
        chunk(b"IHDR", &head),
        chunk(b"PLTE", &palette),
        chunk(b"tRNS", &transparency),
        chunk(b"IDAT", &packed),
        chunk(b"IEND", &[]),
    ]
    .concat();
    Image::from_stream(std::io::Cursor::new(png))
        .unwrap()
        .to_pixel_format(PixelFormat::Rgba8)
        .output(Format::Raw, EncodeOptions::default())
        .bytes()
        .unwrap()
}

/// `width` × `height` pixels, each what `pixel` says for its place.
fn drawn(
    width: u32,
    height: u32,
    format: PixelFormat,
    pixel: impl Fn(u32) -> Vec<u8>,
) -> (Image, Vec<u8>) {
    let pixels: Vec<u8> = (0..width * height).flat_map(pixel).collect();
    let descriptor = ImageDescriptor::new(width, height, format).unwrap();
    (Image::from_raw(descriptor, pixels.clone()).unwrap(), pixels)
}

/// A page the image covers, one point for each pixel.
fn covered(image: Image) -> Vec<u8> {
    page(
        |w| w.add_image(IMG, image).unwrap(),
        |b| {
            b.draw_image(IMG, Affine::IDENTITY, Sampling::Nearest, 1.0)
                .unwrap();
        },
    )
    .unwrap()
}

/// The page as poppler's Cairo backend shows it, RGBA: unlike `pdftoppm`, it
/// does not resample an image that has a pixel for each of the page's.
fn cairo(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join("otf-pdf-write-images");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(name);
    std::fs::write(&path, bytes).ok()?;
    let out = Command::new("pdftocairo")
        .args(["-r", "72", "-png", "-singlefile"])
        .arg(&path)
        .arg("-")
        .output()
        .ok()?;
    assert!(out.status.success(), "pdftocairo failed on {name}");
    let image = Image::from_stream(std::io::Cursor::new(out.stdout)).unwrap();
    let rgba = image.to_pixel_format(PixelFormat::Rgba8);
    Some(
        rgba.output(Format::Raw, EncodeOptions::default())
            .bytes()
            .unwrap(),
    )
}

/// Scrambles `i`, so that nothing compresses by its order.
fn scatter(i: u32) -> u32 {
    let mut n = i.wrapping_add(0x9e37_79b9);
    for by in [0x85eb_ca6b, 0xc2b2_ae35] {
        n = (n ^ (n >> 15)).wrapping_mul(by);
    }
    n >> 16
}

#[test]
fn few_colours_are_written_with_a_palette() {
    // A width no number of bits fills, so that rows end inside a byte.
    let (width, height) = (97, 90);
    for (count, bits) in [
        (1, 1),
        (2, 1),
        (3, 2),
        (4, 2),
        (5, 4),
        (16, 4),
        (17, 8),
        (256, 8),
    ] {
        let color = |i: u32| {
            let n = u8::try_from(scatter(i) % count).unwrap();
            vec![n.wrapping_mul(37), 255 - n, n]
        };
        let (image, pixels) = drawn(width, height, PixelFormat::Rgb8, color);
        let bytes = covered(image);
        let doc = open(&bytes);
        let (_, image) = &images(&doc)[0];
        assert_eq!(
            image.dict.get(b"BitsPerComponent"),
            Some(&Object::Int(bits)),
            "{count} colours"
        );
        let expected: Vec<u8> = pixels
            .chunks(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
        assert!(through_pixels(&doc, image) == expected, "{count} colours");
        // Smaller than the samples themselves, palette and all.
        let plain = otf_pdf_syntax::filters::flate_encode(&pixels).unwrap();
        assert!(image.raw.len() < plain.len(), "{count} colours");
        if let Some(shown) = cairo(&bytes, &format!("palette-{count}.pdf")) {
            for (y, row) in expected.chunks(width as usize * 4).enumerate() {
                assert!(shown[y * 400..].starts_with(row), "{count}, row {y}");
            }
        }
    }
}

#[test]
fn few_greys_take_fewer_bits() {
    let grey = |i: u32| vec![[10u8, 90, 200][scatter(i) as usize % 3]];
    let (image, pixels) = drawn(97, 90, PixelFormat::Gray8, grey);
    let doc = open(&covered(image));
    let (_, image) = &images(&doc)[0];
    assert_eq!(image.dict.get(b"BitsPerComponent"), Some(&Object::Int(2)));
    let expected: Vec<u8> = pixels.iter().flat_map(|p| [*p, *p, *p, 255]).collect();
    assert!(through_pixels(&doc, image) == expected);
}

#[test]
fn a_palette_must_be_smaller() {
    let device = |image: Image, space: &str| {
        let doc = open(&covered(image));
        let (_, image) = &images(&doc)[0];
        assert_eq!(
            image.dict.get(b"ColorSpace"),
            Some(&Object::Name(space.into()))
        );
        assert_eq!(image.dict.get(b"BitsPerComponent"), Some(&Object::Int(8)));
    };
    // 257 colours; too few pixels to pay for a palette; and as many greys as
    // take all eight bits anyway.
    let colors = |i: u32| {
        let n = u16::try_from(i % 257).unwrap().to_be_bytes();
        vec![n[0], n[1], 7]
    };
    device(drawn(97, 90, PixelFormat::Rgb8, colors).0, "DeviceRGB");
    let few = |i: u32| vec![u8::try_from(i).unwrap(), 1, 2];
    device(drawn(3, 2, PixelFormat::Rgb8, few).0, "DeviceRGB");
    let greys = |i: u32| vec![u8::try_from(scatter(i) % 17).unwrap()];
    device(drawn(97, 90, PixelFormat::Gray8, greys).0, "DeviceGray");
}

#[test]
fn a_palette_keeps_its_soft_mask() {
    let faded = |i: u32| {
        let n = scatter(i);
        let color = if n.is_multiple_of(2) {
            [255, 0, 0]
        } else {
            [0, 0, 255]
        };
        [&color[..], &[u8::try_from(n % 200).unwrap()]].concat()
    };
    let (image, pixels) = drawn(97, 90, PixelFormat::Rgba8, faded);
    let doc = open(&covered(image));
    let (_, image) = &images(&doc)[0];
    assert_eq!(image.dict.get(b"BitsPerComponent"), Some(&Object::Int(1)));
    let Object::Stream(mask) = doc.store().resolve(image.dict.get(b"SMask").unwrap()) else {
        panic!("no mask");
    };
    let alpha = doc.store().decode_stream(&mask).unwrap().data;
    for ((was, is), a) in pixels
        .chunks(4)
        .zip(through_pixels(&doc, image).chunks(4))
        .zip(alpha)
    {
        assert_eq!((&was[..3], was[3]), (&is[..3], a));
    }
}

/// Pixels there or not, all of one colour: a glyph's bitmap, a signature.
fn holes(i: u32) -> Vec<u8> {
    if scatter(i).is_multiple_of(3) {
        vec![0, 128, 255, 255]
    } else {
        // Whatever is under a hole is not seen.
        vec![u8::try_from(i % 256).unwrap(), 9, 9, 0]
    }
}

#[test]
fn one_colour_with_holes_is_a_stencil() {
    let (image, pixels) = drawn(97, 90, PixelFormat::Rgba8, holes);
    let bytes = covered(image);
    let doc = open(&bytes);
    let (_, image) = &images(&doc)[0];
    assert_eq!(image.dict.get(b"ImageMask"), Some(&Object::Bool(true)));
    assert!(image.dict.get(b"SMask").is_none() && image.dict.get(b"ColorSpace").is_none());
    let decoded = through_pixels(&doc, image);
    for (was, is) in pixels.chunks(4).zip(decoded.chunks(4)) {
        assert_eq!(was[3], is[3]);
    }
    // No transparency: PDF/A-1 would take it, and the page needs no group.
    let page = &doc.pages().unwrap()[0];
    assert!(page.dict.get(b"Group").is_none());
    if let Some(r) = render(&bytes, "stencil.pdf") {
        for y in 0..90 {
            for x in 0..97 {
                let p = &pixels[(y * 97 + x) * 4..][..4];
                let expected = if p[3] == 255 {
                    [p[0], p[1], p[2]]
                } else {
                    WHITE
                };
                assert!(near(r.at(x, y), expected, 1), "at {x}, {y}");
            }
        }
    }
}

#[test]
fn what_is_not_a_stencil_keeps_a_soft_mask() {
    let masked = |image: Image| {
        let doc = open(&covered(image));
        let (_, image) = &images(&doc)[0];
        assert!(image.dict.get(b"SMask").is_some() && image.dict.get(b"ImageMask").is_none());
    };
    // Two colours, and one colour that is partly there.
    masked(quadrants());
    let soft = |i: u32| vec![0, 0, 0, if i == 5 { 128 } else { 255 }];
    masked(drawn(4, 4, PixelFormat::Rgba8, soft).0);
}

#[test]
fn a_stencil_with_nothing_in_it_draws_nothing() {
    let (image, _) = drawn(20, 20, PixelFormat::GrayA8, |_| vec![0, 0]);
    let bytes = covered(image);
    let doc = open(&bytes);
    assert!(images(&doc)[0].1.dict.get(b"ImageMask").is_some());
    if let Some(r) = render(&bytes, "nothing.pdf") {
        assert!(near(r.at(10, 10), WHITE, 0));
    }
}

#[test]
fn a_stencil_fades_and_fills_paths() {
    let (image, _) = drawn(2, 2, PixelFormat::GrayA8, |i| {
        vec![0, if i < 2 { 255 } else { 0 }]
    });
    let bytes = page(
        |w| w.add_image(IMG, image).unwrap(),
        |b| {
            b.draw_image(IMG, Affine::scale(20.0), Sampling::Nearest, 0.5)
                .unwrap();
            let paint = Paint::Image {
                image: IMG,
                transform: TransformRef::NONE,
                sampling: Sampling::Nearest,
            };
            let at = Affine::translate(otf_pdf_write::geom::Vec2::new(50.0, 0.0));
            let scaled = at * Affine::scale(20.0);
            b.fill(FillRule::NonZero, scaled, &paint, &rect(0.0, 0.0, 1.0, 2.0))
                .unwrap();
        },
    )
    .unwrap();
    if let Some(r) = render(&bytes, "faded.pdf") {
        assert!(near(r.at(20, 10), [127; 3], 2), "{:?}", r.at(20, 10));
        assert!(near(r.at(20, 30), WHITE, 0));
        assert!(near(r.at(60, 10), [0; 3], 0));
        assert!(near(r.at(80, 10), WHITE, 0));
    }
}
