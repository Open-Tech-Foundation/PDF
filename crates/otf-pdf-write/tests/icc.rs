//! Images in ICC profiles, end to end: written as `ICCBased` in the profile
//! they carry, with a rendering intent, rendered by poppler, and held to
//! PDF/A. The PDF/A files are for `scripts/check-verapdf.sh` too.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    dead_code
)]

use std::process::Command;

use otf_pdf_doc::{Document, PdfA, SaveOptions};
use otf_pdf_syntax::{Dict, Object, Stream};
use otf_pdf_write::geom::{Affine, Rect, Size};
use otf_pdf_write::scene::{ImageRef, Sampling, Scene, SceneBuilder, SceneUnit};
use otf_pdf_write::{Error, PdfWriter, RenderingIntent};
use otf_pixels::{EncodeOptions, Format, Image, ImageDescriptor, PixelFormat};

mod report;
use report::{fill, open, save, write};

const IMG: ImageRef = ImageRef(0);

/// Our own sRGB profile, of version 2 or 4, as a PDF/A file has it, with its
/// red and green primaries exchanged: what is red in it looks green, so a
/// reader that ignores the profile shows.
fn exchanged(version2: bool) -> Vec<u8> {
    let mut w = PdfWriter::new();
    w.set_pdfa_profile(if version2 { PdfA::A1b } else { PdfA::A2b })
        .unwrap();
    add_page(&mut w, |b| {
        fill(b, Rect::new(0.0, 0.0, 9.0, 9.0), 0x0000_00ff);
    });
    let doc = open(&save(w));
    let store = doc.store();
    let intents = store.resolve(doc.catalog().get(b"OutputIntents").unwrap());
    let intent = store.resolve_dict(&intents.as_array().unwrap()[0]).unwrap();
    let Object::Stream(s) = store.resolve(intent.get(b"DestOutputProfile").unwrap()) else {
        panic!("no profile");
    };
    let mut profile = store.decode_stream(&s).unwrap().data;
    let find = |tag: &[u8]| {
        (132..)
            .step_by(12)
            .find(|at| &profile[*at..at + 4] == tag)
            .unwrap()
    };
    let (red, green) = (find(b"rXYZ"), find(b"gXYZ"));
    profile[red..red + 4].copy_from_slice(b"gXYZ");
    profile[green..green + 4].copy_from_slice(b"rXYZ");
    profile
}

fn add_page(w: &mut PdfWriter, build: impl FnOnce(&mut SceneBuilder<'_>)) {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    build(&mut b);
    b.finish().unwrap();
    w.add_scene(&scene, Size::new(100.0, 100.0)).unwrap();
}

/// 16 × 16 pixels of `pixel`, in `profile`.
fn image(format: PixelFormat, pixel: &[u8], profile: Option<Vec<u8>>) -> Image {
    let pixels = pixel.repeat(16 * 16);
    Image::from_raw(ImageDescriptor::new(16, 16, format).unwrap(), pixels)
        .unwrap()
        .with_icc_profile(profile)
}

fn encoded(image: Image, format: Format) -> Vec<u8> {
    let options = match format {
        Format::Jpeg => EncodeOptions::with_quality(95).unwrap(),
        _ => EncodeOptions::default(),
    };
    image.output(format, options).bytes().unwrap()
}

fn draw(b: &mut SceneBuilder<'_>, image: ImageRef) {
    b.draw_image(image, Affine::scale(100.0 / 16.0), Sampling::Nearest, 1.0)
        .unwrap();
}

/// A one-page file filled by the image `add` gives the writer.
fn filled(add: impl FnOnce(&mut PdfWriter)) -> Vec<u8> {
    let mut w = PdfWriter::new();
    add(&mut w);
    add_page(&mut w, |b| draw(b, IMG));
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

/// Every image of the file that is not a soft mask.
fn images(doc: &Document) -> Vec<Stream> {
    let store = doc.store();
    let page = &doc.pages().unwrap()[0];
    let res = store
        .resolve_dict(page.dict.get(b"Resources").unwrap())
        .unwrap();
    let x: Dict = store.resolve_dict(res.get(b"XObject").unwrap()).unwrap();
    x.iter()
        .filter_map(|(_, o)| match store.resolve(o) {
            Object::Stream(s) => Some(s),
            _ => None,
        })
        .collect()
}

/// The profile an image is written in, and its component count, or `None`
/// if its colour space is a device's.
fn profile_of(doc: &Document, image: &Stream) -> Option<(Vec<u8>, i64)> {
    let space = doc.store().resolve(image.dict.get(b"ColorSpace").unwrap());
    let space = space.as_array()?;
    assert_eq!(space[0], Object::Name("ICCBased".into()));
    let Object::Stream(s) = doc.store().resolve(&space[1]) else {
        panic!("no profile");
    };
    let n = s.dict.get(b"N").unwrap().as_int().unwrap();
    Some((doc.store().decode_stream(&s).unwrap().data, n))
}

/// The middle pixel of the first page, as poppler shows it, if installed.
fn middle(bytes: &[u8], name: &str) -> Option<[u8; 3]> {
    let dir = std::env::temp_dir().join("otf-pdf-write-icc");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(name);
    std::fs::write(&path, bytes).ok()?;
    let out = Command::new("pdftoppm")
        .args(["-r", "72", "-singlefile"])
        .arg(&path)
        .output()
        .ok()?;
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let pixels = &out.stdout[out.stdout.len() - 100 * 100 * 3..];
    let at = (50 * 100 + 50) * 3;
    Some([pixels[at], pixels[at + 1], pixels[at + 2]])
}

fn assert_green(bytes: &[u8], name: &str) {
    if let Some([r, g, b]) = middle(bytes, name) {
        assert!(r < 16 && g > 239 && b < 16, "{name}: {:?}", [r, g, b]);
    }
}

#[test]
fn pixels_are_written_in_the_profile_they_carry() {
    let profile = exchanged(false);
    let red = image(PixelFormat::Rgb8, &[255, 0, 0], Some(profile.clone()));
    let bytes = filled(|w| w.add_image(IMG, red).unwrap());
    let doc = open(&bytes);
    let found = images(&doc);
    assert_eq!(found.len(), 1);
    assert_eq!(profile_of(&doc, &found[0]), Some((profile, 3)));
    // Unconverted: red as it was given.
    let samples = doc.store().decode_stream(&found[0]).unwrap().data;
    assert_eq!(samples, [255, 0, 0].repeat(256));
    assert_green(&bytes, "raw.pdf");
}

#[test]
fn encoded_files_keep_their_profile() {
    let profile = exchanged(false);
    for format in [Format::Png, Format::Jpeg] {
        let file = encoded(
            image(PixelFormat::Rgb8, &[255, 0, 0], Some(profile.clone())),
            format,
        );
        let bytes = filled(|w| w.add_encoded_image(IMG, file.clone()).unwrap());
        let doc = open(&bytes);
        let found = images(&doc);
        assert_eq!(
            profile_of(&doc, &found[0]),
            Some((profile.clone(), 3)),
            "{format:?}"
        );
        if format == Format::Jpeg {
            assert_eq!(&found[0].raw[..], &file[..], "the JPEG's bytes, unchanged");
        }
        assert_green(&bytes, &format!("{format:?}.pdf"));
    }
}

#[test]
fn alpha_stays_a_device_gray_mask() {
    let half = image(
        PixelFormat::Rgba8,
        &[255, 0, 0, 128],
        Some(exchanged(false)),
    );
    let bytes = filled(|w| w.add_image(IMG, half).unwrap());
    let doc = open(&bytes);
    let found = images(&doc);
    assert!(profile_of(&doc, &found[0]).is_some());
    let Object::Stream(mask) = doc.store().resolve(found[0].dict.get(b"SMask").unwrap()) else {
        panic!("no mask");
    };
    assert_eq!(profile_of(&doc, &mask), None);
    // Half green over the white page.
    if let Some([r, g, b]) = middle(&bytes, "alpha.pdf") {
        assert!(r.abs_diff(127) < 8 && g > 239 && b.abs_diff(127) < 8);
    }
}

#[test]
fn a_profile_is_embedded_once() {
    let profile = exchanged(false);
    let mut w = PdfWriter::new();
    for (i, pixel) in [[255, 0, 0], [0, 255, 0]].iter().enumerate() {
        let i = u32::try_from(i).unwrap();
        w.add_image(
            ImageRef(i),
            image(PixelFormat::Rgb8, pixel, Some(profile.clone())),
        )
        .unwrap();
    }
    // Never drawn, so neither it nor its profile is written.
    let unused = image(PixelFormat::Rgb8, &[0; 3], Some(exchanged(true)));
    w.add_image(ImageRef(2), unused).unwrap();
    add_page(&mut w, |b| {
        draw(b, ImageRef(0));
        draw(b, ImageRef(1));
        b.draw_image(ImageRef(1), Affine::scale(2.0), Sampling::Bilinear, 1.0)
            .unwrap();
    });
    let doc = open(&save(w));
    let spaces: Vec<Object> = images(&doc)
        .iter()
        .map(|i| i.dict.get(b"ColorSpace").unwrap().clone())
        .collect();
    assert_eq!(spaces.len(), 3);
    assert!(spaces.iter().all(|s| *s == spaces[0]), "{spaces:?}");
    let profiles = doc
        .store()
        .object_ids()
        .into_iter()
        .filter(|id| {
            matches!(doc.store().get(*id), Ok(o) if o.as_stream().is_some_and(|s| s.dict.contains_key(b"N") && s.dict.contains_key(b"Alternate")))
        })
        .count();
    assert_eq!(profiles, 1);
}

#[test]
fn a_profile_that_is_not_the_pixels_is_left_out() {
    let rgb = exchanged(false);
    let mut cut = rgb.clone();
    cut.truncate(300);
    for (format, pixel, profile) in [
        (PixelFormat::Gray8, &[90][..], rgb),
        (PixelFormat::Rgb8, &[1, 2, 3], cut),
        (PixelFormat::Rgb8, &[1, 2, 3], b"nothing".to_vec()),
    ] {
        let bytes = filled(|w| {
            w.add_image(IMG, image(format, pixel, Some(profile)))
                .unwrap();
        });
        let doc = open(&bytes);
        assert_eq!(profile_of(&doc, &images(&doc)[0]), None);
        assert!(middle(&bytes, "device.pdf").is_none_or(|p| p[0] == pixel[0]));
    }
}

#[test]
fn an_intent_is_written_for_each_image() {
    for (intent, name) in [
        (RenderingIntent::Perceptual, "Perceptual"),
        (
            RenderingIntent::RelativeColorimetric,
            "RelativeColorimetric",
        ),
        (RenderingIntent::Saturation, "Saturation"),
        (
            RenderingIntent::AbsoluteColorimetric,
            "AbsoluteColorimetric",
        ),
    ] {
        let bytes = filled(|w| {
            let red = image(PixelFormat::Rgb8, &[255, 0, 0], Some(exchanged(false)));
            w.add_image(IMG, red).unwrap();
            w.set_image_intent(IMG, Some(intent)).unwrap();
        });
        let doc = open(&bytes);
        assert_eq!(
            images(&doc)[0].dict.get(b"Intent"),
            Some(&Object::Name(name.into()))
        );
        assert_green(&bytes, &format!("{name}.pdf"));
    }
    // Taken back, and none without an image.
    let bytes = filled(|w| {
        w.add_image(IMG, image(PixelFormat::Rgb8, &[0; 3], None))
            .unwrap();
        w.set_image_intent(IMG, Some(RenderingIntent::Saturation))
            .unwrap();
        w.set_image_intent(IMG, None).unwrap();
        let err = w.set_image_intent(ImageRef(7), None).unwrap_err();
        assert!(matches!(err, Error::MissingImage(ImageRef(7))));
    });
    assert!(!images(&open(&bytes))[0].dict.contains_key(b"Intent"));
}

fn archival(profile: PdfA, version2: bool) -> Result<Document, Error> {
    let mut w = PdfWriter::new();
    w.set_pdfa_profile(profile).unwrap();
    let icc = exchanged(version2);
    let red = image(PixelFormat::Rgb8, &[255, 0, 0], Some(icc.clone()));
    w.add_image(IMG, red.clone()).unwrap();
    w.set_image_intent(IMG, Some(RenderingIntent::Perceptual))
        .unwrap();
    w.add_encoded_image(ImageRef(1), encoded(red, Format::Jpeg))
        .unwrap();
    add_page(&mut w, |b| {
        draw(b, IMG);
        b.draw_image(ImageRef(1), Affine::scale(2.0), Sampling::Bilinear, 1.0)
            .unwrap();
    });
    w.finish()
}

#[test]
fn profiles_meet_pdfa() {
    for (profile, version2, flavour) in [
        (PdfA::A1b, true, "1b"),
        (PdfA::A2b, true, "2b"),
        (PdfA::A3b, false, "3b"),
    ] {
        let doc = archival(profile, version2).unwrap();
        let bytes = doc.save(&SaveOptions::for_pdfa(profile)).unwrap();
        write(flavour, "pass-icc.pdf", &bytes);
        assert_eq!(images(&open(&bytes)).len(), 2);
    }
}

#[test]
fn part_1_refuses_a_newer_profile() {
    let Err(Error::NotArchival(_, found)) = archival(PdfA::A1b, false) else {
        panic!("not refused");
    };
    assert_eq!(found.len(), 1, "{found:?}");
    let found = found[0].to_string();
    assert!(
        found.contains("on page 1 has an image in an ICC profile of a later version")
            && found.contains("6.2.3.2"),
        "{found}"
    );
}

/// A stencil, though its image has alpha, and palettes, one of them in a
/// profile (D64).
#[test]
fn stencils_and_palettes_meet_pdfa_1() {
    let mut w = PdfWriter::new();
    w.set_pdfa_profile(PdfA::A1b).unwrap();
    let hole = |i: usize| [0, 90, 200, if i.is_multiple_of(3) { 0 } else { 255 }];
    let stencil: Vec<u8> = (0..64 * 64).flat_map(hole).collect();
    let descriptor = ImageDescriptor::new(64, 64, PixelFormat::Rgba8).unwrap();
    w.add_image(IMG, Image::from_raw(descriptor, stencil).unwrap())
        .unwrap();
    let red = |icc| image(PixelFormat::Rgb8, &[255, 0, 0], icc);
    // Scrambled, so that a palette is smaller.
    let few = |i: u32| {
        let n = (i ^ 0x5bd1).wrapping_mul(0x85eb_ca6b);
        let n = (n ^ (n >> 15)).wrapping_mul(0xc2b2_ae35) >> 16;
        [u8::try_from(n % 7).unwrap() * 30, 9, 9]
    };
    let bars: Vec<u8> = (0..64 * 64).flat_map(few).collect();
    let descriptor = ImageDescriptor::new(64, 64, PixelFormat::Rgb8).unwrap();
    let bars = Image::from_raw(descriptor, bars).unwrap();
    w.add_image(ImageRef(1), bars.clone()).unwrap();
    let profiled = bars.with_icc_profile(Some(exchanged(true)));
    w.add_image(ImageRef(2), profiled).unwrap();
    w.add_image(ImageRef(3), red(None)).unwrap();
    add_page(&mut w, |b| {
        for i in 0..4 {
            draw(b, ImageRef(i));
        }
    });
    let bytes = save(w);
    write("1b", "pass-stencil.pdf", &bytes);
    let doc = open(&bytes);
    let found = images(&doc);
    assert_eq!(found[0].dict.get(b"ImageMask"), Some(&Object::Bool(true)));
    let space = found[2].dict.get(b"ColorSpace").unwrap();
    let space = space.as_array().unwrap();
    assert_eq!(space[0], Object::Name("Indexed".into()));
    let base = doc.store().resolve(&space[1]);
    assert_eq!(base.as_array().unwrap()[0], Object::Name("ICCBased".into()));
}
