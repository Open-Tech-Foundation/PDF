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
use otf_pixels::{EncodeOptions, Format, Image, ImageDescriptor, PixelFormat};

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

/// Checks a CMYK JPEG is embedded unchanged in `DeviceCMYK`, with
/// `decode` as its `/Decode`, and renders in its colours.
fn check_cmyk(name: &str, decode: Option<Vec<Object>>) {
    let file = cmyk_fixture(name);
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
        decode.map(Object::Array).as_ref()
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
        }
    }
}

#[test]
fn an_adobe_cmyk_jpeg_is_embedded_inverted() {
    let one_zero = [1, 0, 1, 0, 1, 0, 1, 0].map(Object::Int).to_vec();
    check_cmyk("cmyk-adobe.jpg", Some(one_zero));
}

#[test]
fn a_plain_cmyk_jpeg_is_embedded_as_stored() {
    check_cmyk("cmyk-plain.jpg", None);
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
