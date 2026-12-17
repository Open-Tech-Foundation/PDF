//! The blend space (2D-Engine D-100, DECISIONS.md D50): an sRGB scene's
//! pages and layer forms that use transparency are transparency groups
//! blending in `DeviceRGB`, so every viewer mixes translucency as the scene
//! says; a linear-light scene is written as before.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::process::Command;

use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::{Dict, Object, OpenOptions};
use otf_pdf_write::PdfWriter;
use otf_pdf_write::color::{BlendMode, BlendSpace, Color};
use otf_pdf_write::geom::{Affine, Path, Point, Rect, RectRadii, Size};
use otf_pdf_write::scene::{
    BoxShadow, ColorStop, DrawOptions, Extend, FillRule, ImageRef, OverprintMode, Paint,
    PaintColor, Sampling, Scene, SceneBuilder, SceneUnit,
};
use otf_pixels::{Image, ImageDescriptor, PixelFormat as Pixels};

const SIZE: f64 = 100.0;

fn rgba(hex: u32) -> PaintColor {
    Color::from_rgba8_hex(hex).into()
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Path {
    let mut b = Path::builder();
    b.rect(Rect::new(x, y, x + w, y + h));
    b.finish()
}

fn fill(b: &mut SceneBuilder<'_>, paint: &Paint, area: &Path) {
    b.fill(FillRule::NonZero, Affine::IDENTITY, paint, area)
        .unwrap();
}

fn scene(space: BlendSpace, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    if space == BlendSpace::Srgb {
        b.set_blend_space(space).unwrap();
    }
    build(&mut b);
    b.finish().unwrap();
    scene
}

/// A 2 × 2 RGBA image, half of it translucent.
fn translucent_image() -> Image {
    let pixels = vec![
        255, 0, 0, 255, 0, 255, 0, 128, //
        0, 0, 255, 128, 255, 255, 255, 255,
    ];
    Image::from_raw(ImageDescriptor::new(2, 2, Pixels::Rgba8).unwrap(), pixels).unwrap()
}

/// A 2 × 2 RGB image, opaque.
fn opaque_image() -> Image {
    Image::from_raw(
        ImageDescriptor::new(2, 2, Pixels::Rgb8).unwrap(),
        vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255],
    )
    .unwrap()
}

fn write(scene: &Scene) -> Vec<u8> {
    let mut w = PdfWriter::new();
    w.add_image(ImageRef(0), translucent_image()).unwrap();
    w.add_image(ImageRef(1), opaque_image()).unwrap();
    w.add_scene(scene, Size::new(SIZE, SIZE)).unwrap();
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// The page's `/Group`, resolved.
fn page_group(doc: &Document) -> Option<Dict> {
    let page = &doc.pages().unwrap()[0];
    doc.store().resolve_dict(page.dict.get(b"Group")?)
}

/// Every layer form's `/Group`, resolved.
fn form_groups(doc: &Document) -> Vec<Dict> {
    let page = &doc.pages().unwrap()[0];
    let store = doc.store();
    let res = store
        .resolve_dict(page.dict.get(b"Resources").unwrap())
        .unwrap();
    let Some(xobjects) = res.get(b"XObject") else {
        return Vec::new();
    };
    let xobjects = store.resolve_dict(xobjects).unwrap();
    xobjects
        .iter()
        .filter_map(|(_, x)| {
            let Object::Stream(s) = store.resolve(x) else {
                return None;
            };
            (s.dict.get(b"Subtype") == Some(&Object::Name("Form".into())))
                .then(|| store.resolve_dict(s.dict.get(b"Group").unwrap()).unwrap())
        })
        .collect()
}

/// Whether `group` is a transparency group blending in `DeviceRGB`.
fn blends_in_srgb(group: &Dict) -> bool {
    group.get(b"S") == Some(&Object::Name("Transparency".into()))
        && group.get(b"CS") == Some(&Object::Name("DeviceRGB".into()))
}

/// The centre pixel's red, rendered by `tool` (`pdftoppm` or
/// `pdftocairo`) at 72 dpi; `None` without it.
fn rendered_centre(bytes: &[u8], name: &str, tool: &str) -> Option<u8> {
    let dir = std::env::temp_dir().join("otf-pdf-write-blend-space");
    std::fs::create_dir_all(&dir).ok()?;
    let pdf = dir.join(format!("{name}.pdf"));
    std::fs::write(&pdf, bytes).ok()?;
    let stem = dir.join(format!("{name}-{tool}"));
    let out = match Command::new(tool)
        .args(["-png", "-singlefile", "-r", "72"])
        .arg(&pdf)
        .arg(&stem)
        .output()
    {
        Ok(out) => out,
        Err(_) if std::env::var_os("OTF_PDF_REQUIRE_TOOLS").is_none() => return None,
        Err(e) => panic!("{tool}: {e}"),
    };
    assert!(out.status.success(), "{tool} failed on {name}");
    let image = Image::open(stem.with_extension("png")).unwrap();
    let d = image.descriptor().unwrap();
    let rgb = image
        .to_pixel_format(Pixels::Rgb8)
        .output(otf_pixels::Format::Raw, Default::default())
        .bytes()
        .unwrap();
    let (x, y) = (d.width / 2, d.height / 2);
    Some(rgb[((y * d.width + x) * 3) as usize])
}

/// The engine's own render of the centre pixel's red.
fn engine_centre(scene: &Scene) -> u8 {
    let mut pixmap = Pixmap::new(100, 100, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(100, 100);
    params.base_color = Color::WHITE;
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .unwrap();
    pixmap.pixel(50, 50).unwrap()[0]
}

/// 60% white over black, the page's whole area.
fn sixty_over_black(space: BlendSpace) -> Scene {
    scene(space, |b| {
        let page = rect(0.0, 0.0, SIZE, SIZE);
        fill(b, &Paint::hex(0x000000ff), &page);
        fill(b, &Paint::hex(0xffffff99), &page);
    })
}

#[test]
fn sixty_percent_white_over_black_is_153_in_an_srgb_scene() {
    let scene = sixty_over_black(BlendSpace::Srgb);
    // The engine composites it so, as Chrome does (D-100).
    assert!(engine_centre(&scene).abs_diff(153) <= 1);
    let bytes = write(&scene);
    let doc = open(&bytes);
    assert!(blends_in_srgb(&page_group(&doc).expect("a page group")));
    for tool in ["pdftoppm", "pdftocairo"] {
        if let Some(red) = rendered_centre(&bytes, "srgb", tool) {
            assert!(red.abs_diff(153) <= 1, "{tool}: {red}");
        }
    }
}

#[test]
fn a_linear_light_scene_keeps_its_documented_difference() {
    // D-62: the engine mixes a linear-light scene in linear light, 60% white
    // over black at 203; PDF's DeviceRGB mixes encoded values, 153. The
    // writer leaves the page as before, with no group naming a space.
    let scene = sixty_over_black(BlendSpace::LinearLight);
    assert!(engine_centre(&scene).abs_diff(203) <= 1);
    let bytes = write(&scene);
    assert!(page_group(&open(&bytes)).is_none());
    for tool in ["pdftoppm", "pdftocairo"] {
        if let Some(red) = rendered_centre(&bytes, "linear", tool) {
            assert!(red.abs_diff(153) <= 1, "{tool}: {red}");
        }
    }
}

/// Each way a page can use transparency, and some that look like it but
/// do not: (name, uses transparency, draws).
type Case = (&'static str, bool, fn(&mut SceneBuilder<'_>));

fn cases() -> Vec<Case> {
    vec![
        ("opaque fill", false, |b| {
            fill(b, &Paint::hex(0x336699ff), &rect(10.0, 10.0, 50.0, 50.0));
        }),
        ("translucent fill", true, |b| {
            fill(b, &Paint::hex(0x33669980), &rect(10.0, 10.0, 50.0, 50.0));
        }),
        ("translucent stroke", true, |b| {
            b.stroke(
                &otf_pdf_write::scene::StrokeStyle::new(3.0),
                Affine::IDENTITY,
                &Paint::hex(0x33669980),
                &rect(10.0, 10.0, 50.0, 50.0),
            )
            .unwrap();
        }),
        ("overprint", false, |b| {
            b.fill_with(
                FillRule::NonZero,
                Affine::IDENTITY,
                &Paint::hex(0x336699ff),
                &rect(10.0, 10.0, 50.0, 50.0),
                &DrawOptions::overprint(OverprintMode::Nonzero),
            )
            .unwrap();
        }),
        ("opaque layer with a clip", false, |b| {
            let clip = rect(0.0, 0.0, 40.0, 40.0);
            b.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&clip))
                .unwrap();
            fill(b, &Paint::hex(0x336699ff), &rect(10.0, 10.0, 50.0, 50.0));
            b.pop_layer().unwrap();
        }),
        ("translucent layer", true, |b| {
            b.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
                .unwrap();
            fill(b, &Paint::hex(0x336699ff), &rect(10.0, 10.0, 50.0, 50.0));
            b.pop_layer().unwrap();
        }),
        ("opaque image", false, |b| {
            b.draw_image(ImageRef(1), Affine::scale(20.0), Sampling::Nearest, 1.0)
                .unwrap();
        }),
        ("image with alpha", true, |b| {
            b.draw_image(ImageRef(0), Affine::scale(20.0), Sampling::Nearest, 1.0)
                .unwrap();
        }),
        ("translucent image", true, |b| {
            b.draw_image(ImageRef(1), Affine::scale(20.0), Sampling::Nearest, 0.5)
                .unwrap();
        }),
        ("opaque gradient", false, |b| {
            let stops = b
                .intern_stops(&[
                    ColorStop::new(0.0, rgba(0xff0000ff)),
                    ColorStop::new(1.0, rgba(0x0000ffff)),
                ])
                .unwrap();
            let paint = Paint::LinearGradient {
                start: Point::new(0.0, 0.0),
                end: Point::new(SIZE, 0.0),
                stops,
                extend: Extend::Pad,
            };
            fill(b, &paint, &rect(0.0, 0.0, SIZE, SIZE));
        }),
        ("gradient with varying alpha", true, |b| {
            let stops = b
                .intern_stops(&[
                    ColorStop::new(0.0, rgba(0xff0000ff)),
                    ColorStop::new(1.0, rgba(0x0000ff00)),
                ])
                .unwrap();
            let paint = Paint::LinearGradient {
                start: Point::new(0.0, 0.0),
                end: Point::new(SIZE, 0.0),
                stops,
                extend: Extend::Pad,
            };
            fill(b, &paint, &rect(0.0, 0.0, SIZE, SIZE));
        }),
        ("box shadow", true, |b| {
            let shadow = BoxShadow {
                blur: 6.0,
                ..BoxShadow::new(Rect::new(20.0, 20.0, 80.0, 60.0), RectRadii::uniform(6.0))
            };
            b.box_shadow(
                &shadow,
                Affine::IDENTITY,
                Color::from_rgba8_hex(0x0000001a).into(),
            )
            .unwrap();
        }),
    ]
}

#[test]
fn groups_are_written_exactly_when_an_srgb_page_uses_transparency() {
    for (name, transparent, draw) in cases() {
        let doc = open(&write(&scene(BlendSpace::Srgb, draw)));
        let group = page_group(&doc);
        assert_eq!(group.is_some(), transparent, "{name}: the page's group");
        if let Some(group) = group {
            assert!(blends_in_srgb(&group), "{name}: {group:?}");
        }
        for form in form_groups(&doc) {
            assert!(blends_in_srgb(&form), "{name}: a form's group {form:?}");
        }
    }
}

#[test]
fn a_linear_light_page_names_no_blend_space() {
    for (name, _, draw) in cases() {
        let doc = open(&write(&scene(BlendSpace::LinearLight, draw)));
        assert!(page_group(&doc).is_none(), "{name}");
        for form in form_groups(&doc) {
            assert_eq!(form.get(b"CS"), None, "{name}: a form's group {form:?}");
            assert_eq!(
                form.get(b"S"),
                Some(&Object::Name("Transparency".into())),
                "{name}"
            );
        }
    }
}

#[test]
fn a_page_without_transparency_is_written_as_before() {
    // Linear-light output is today's output (every other test and the
    // committed example PDFs check it). An sRGB page with no transparency
    // has nothing to blend, so it is the same bytes.
    for (name, transparent, draw) in cases() {
        if transparent {
            continue;
        }
        assert_eq!(
            write(&scene(BlendSpace::Srgb, draw)),
            write(&scene(BlendSpace::LinearLight, draw)),
            "{name}"
        );
    }
}

#[test]
fn a_document_mixes_pages_of_either_space() {
    // The group is the page's, not the document's: an sRGB page and a
    // linear-light one, both translucent, and an opaque sRGB page.
    let draw = |b: &mut SceneBuilder<'_>| {
        fill(b, &Paint::hex(0x33669980), &rect(10.0, 10.0, 50.0, 50.0));
    };
    let opaque = |b: &mut SceneBuilder<'_>| {
        fill(b, &Paint::hex(0x336699ff), &rect(10.0, 10.0, 50.0, 50.0));
    };
    let mut w = PdfWriter::new();
    for scene in [
        scene(BlendSpace::Srgb, draw),
        scene(BlendSpace::LinearLight, draw),
        scene(BlendSpace::Srgb, opaque),
    ] {
        w.add_scene(&scene, Size::new(SIZE, SIZE)).unwrap();
    }
    let doc = open(&w.finish().unwrap().save(&SaveOptions::default()).unwrap());
    let groups: Vec<bool> = doc
        .pages()
        .unwrap()
        .iter()
        .map(|p| p.dict.get(b"Group").is_some())
        .collect();
    assert_eq!(groups, [true, false, false]);
}
