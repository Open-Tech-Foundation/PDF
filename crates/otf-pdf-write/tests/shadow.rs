//! Box shadows end to end (2D-Engine D-99, DECISIONS.md D49): each shadow
//! written as its density in a soft mask with its colour filled under it,
//! checked in structure, rendered by poppler (`pdftoppm`, when installed)
//! and compared with 2D-Engine's CPU render of the same scene.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::process::Command;

use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_fonts::{Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::{Dict, ObjId, Object, OpenOptions};
use otf_pdf_text::TextExtractor;
use otf_pdf_write::color::{BlendMode, BlendSpace, Cmyk, Color};
use otf_pdf_write::geom::{Affine, CornerRadii, Path, Rect, RectRadii, Size, Vec2};
use otf_pdf_write::scene::{
    BoxShadow, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, PaintColor, Scene,
    SceneBuilder, SceneUnit, SourceText,
};
use otf_pdf_write::{DEFAULT_MAX_MASK_PIXELS, Error, PdfWriter};
use otf_pixels::{EncodeOptions, Format, Image};

/// One shadow of a CSS list, in CSS pixels.
#[derive(Clone, Copy)]
struct Css {
    x: f64,
    y: f64,
    blur: f64,
    spread: f64,
    alpha: f32,
    inset: bool,
}

const fn css(x: f64, y: f64, blur: f64, spread: f64, alpha: f32) -> Css {
    Css {
        x,
        y,
        blur,
        spread,
        alpha,
        inset: false,
    }
}

/// Tailwind v4's `shadow-sm` to `shadow-2xl` and `inset-shadow-sm`, as
/// 2D-Engine's Chrome comparison writes them (`-cpu/tests/shadow.rs`).
fn tailwind() -> Vec<(&'static str, Vec<Css>)> {
    vec![
        (
            "shadow-sm",
            vec![css(0.0, 1.0, 3.0, 0.0, 0.1), css(0.0, 1.0, 2.0, -1.0, 0.1)],
        ),
        (
            "shadow-md",
            vec![css(0.0, 4.0, 6.0, -1.0, 0.1), css(0.0, 2.0, 4.0, -2.0, 0.1)],
        ),
        (
            "shadow-lg",
            vec![
                css(0.0, 10.0, 15.0, -3.0, 0.1),
                css(0.0, 4.0, 6.0, -4.0, 0.1),
            ],
        ),
        (
            "shadow-xl",
            vec![
                css(0.0, 20.0, 25.0, -5.0, 0.1),
                css(0.0, 8.0, 10.0, -6.0, 0.1),
            ],
        ),
        ("shadow-2xl", vec![css(0.0, 25.0, 50.0, -12.0, 0.25)]),
        (
            "inset-shadow-sm",
            vec![Css {
                inset: true,
                ..css(0.0, 2.0, 4.0, 0.0, 0.05)
            }],
        ),
    ]
}

/// A card of the grid: its box and its shadow list.
struct Card {
    rect: Rect,
    radius: f64,
    shadows: Vec<Css>,
}

impl Card {
    /// Draws the shadows as CSS paints them, the first in the list on top.
    fn draw(&self, b: &mut SceneBuilder<'_>, color: impl Fn(f32) -> PaintColor) {
        for s in self.shadows.iter().rev() {
            let shadow = BoxShadow {
                offset: Vec2::new(s.x, s.y),
                blur: s.blur,
                spread: s.spread,
                inset: s.inset,
                ..BoxShadow::new(self.rect, RectRadii::uniform(self.radius))
            };
            b.box_shadow(&shadow, Affine::IDENTITY, color(s.alpha))
                .unwrap();
        }
    }

    /// How far `(x, y)` is from the rounded box's outline.
    fn distance_to_box(&self, x: f64, y: f64) -> f64 {
        let r = self.rect;
        let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
        let qx = (x - cx).abs() - r.width() / 2.0 + self.radius;
        let qy = (y - cy).abs() - r.height() / 2.0 + self.radius;
        (qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - self.radius).abs()
    }
}

fn black(alpha: f32) -> PaintColor {
    Color::from_srgb8(0, 0, 0, (alpha * 255.0).round() as u8).into()
}

/// Tailwind's cards in a 3 × 2 grid of 256 × 224 CSS-pixel cells.
fn grid() -> Vec<Card> {
    tailwind()
        .into_iter()
        .enumerate()
        .map(|(i, (_, shadows))| {
            let (x, y) = ((i % 3) as f64 * 256.0, (i / 3) as f64 * 224.0);
            Card {
                rect: Rect::new(x + 80.0, y + 56.0, x + 176.0, y + 120.0),
                radius: 12.0,
                shadows,
            }
        })
        .collect()
}

const GRID: (u32, u32) = (768, 448);

/// A scene in CSS pixels, compositing in sRGB as CSS does (D-100).
fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    let mut b = SceneBuilder::new(&mut scene);
    b.set_blend_space(BlendSpace::Srgb).unwrap();
    build(&mut b);
    b.finish().unwrap();
    scene
}

fn write(scene: &Scene, size: (u32, u32)) -> Vec<u8> {
    let mut w = PdfWriter::new();
    w.add_scene(scene, Size::new(f64::from(size.0), f64::from(size.1)))
        .unwrap();
    save(w)
}

fn save(w: PdfWriter) -> Vec<u8> {
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// 2D-Engine's CPU render on white at `k` pixels per CSS pixel, as RGB.
fn reference(scene: &Scene, size: (u32, u32), k: u32) -> Vec<u8> {
    let (w, h) = (size.0 * k, size.1 * k);
    let mut pixmap = Pixmap::new(w, h, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(w, h);
    params.base_color = Color::WHITE;
    params.transform = Affine::scale(f64::from(k));
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .unwrap();
    pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect()
}

/// The poppler renderers the shadows are checked in.
#[derive(Clone, Copy, Debug)]
enum Poppler {
    /// `pdftocairo`: Cairo, which filters the mask well when it shrinks it.
    Cairo,
    /// `pdftoppm`: Splash, checked where it enlarges the mask (D49).
    Splash,
}

/// `bytes` rendered by poppler at `k` pixels per CSS pixel, as RGB;
/// `None` when the tool is not installed, unless tools are required.
fn poppler(bytes: &[u8], name: &str, with: Poppler, k: u32) -> Option<(u32, u32, Vec<u8>)> {
    let dir = std::env::temp_dir().join("otf-pdf-write-shadows");
    std::fs::create_dir_all(&dir).ok()?;
    let pdf = dir.join(format!("{name}.pdf"));
    std::fs::write(&pdf, bytes).ok()?;
    let stem = dir.join(format!("{name}-{with:?}-{k}"));
    let dpi = (96 * k).to_string();
    let (tool, args, file) = match with {
        Poppler::Cairo => ("pdftocairo", ["-png", "-singlefile"], "png"),
        Poppler::Splash => ("pdftoppm", ["-png", "-singlefile"], "png"),
    };
    let out = match Command::new(tool)
        .args(args)
        .args(["-r", &dpi])
        .arg(&pdf)
        .arg(&stem)
        .output()
    {
        Ok(out) => out,
        Err(_) if std::env::var_os("OTF_PDF_REQUIRE_TOOLS").is_none() => return None,
        Err(e) => panic!("{tool}: {e}"),
    };
    assert!(out.status.success(), "{tool} failed on {name}");
    assert!(
        out.stderr.is_empty(),
        "{tool} warned on {name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let image = Image::open(stem.with_extension(file)).unwrap();
    let d = image.descriptor().unwrap();
    let rgb = image
        .to_pixel_format(otf_pixels::PixelFormat::Rgb8)
        .output(Format::Raw, EncodeOptions::default())
        .bytes()
        .unwrap();
    Some((d.width, d.height, rgb))
}

/// The largest difference of any channel between two renders at `k`
/// pixels per CSS pixel, among the pixels `keep` selects (given each
/// pixel's centre in CSS pixels), and where it is.
fn largest_difference(
    a: &[u8],
    b: &[u8],
    width: u32,
    k: u32,
    keep: impl Fn(f64, f64) -> bool,
) -> (u8, (f64, f64)) {
    assert_eq!(a.len(), b.len());
    let k = f64::from(k);
    let mut worst = (0, (0.0, 0.0));
    let (a, b) = (a.as_chunks::<3>().0, b.as_chunks::<3>().0);
    for (i, (pa, pb)) in a.iter().zip(b).enumerate() {
        let (x, y) = (i as u32 % width, i as u32 / width);
        let at = ((f64::from(x) + 0.5) / k, (f64::from(y) + 0.5) / k);
        if !keep(at.0, at.1) {
            continue;
        }
        for (ca, cb) in pa.iter().zip(pb) {
            let d = ca.abs_diff(*cb);
            if d > worst.0 {
                worst = (d, at);
            }
        }
    }
    worst
}

/// Bounds on how far a poppler render may differ from the engine's.
struct Bounds {
    /// More than one and a half device pixels from any box's edge.
    interior: u8,
    /// Anywhere, the antialiased edge included.
    edge: u8,
}

/// Renders `bytes` with `with` at `k` and compares it with the engine's
/// render of `scene`; skipped without poppler.
#[allow(clippy::too_many_arguments)]
fn compare(
    scene: &Scene,
    bytes: &[u8],
    size: (u32, u32),
    cards: &[Card],
    name: &str,
    with: Poppler,
    k: u32,
    bounds: &Bounds,
) {
    let Some((w, h, ours)) = poppler(bytes, name, with, k) else {
        return;
    };
    assert_eq!((w, h), (size.0 * k, size.1 * k));
    let engine = reference(scene, size, k);
    let edge_width = 1.5 / f64::from(k);
    let away = |x: f64, y: f64| cards.iter().all(|c| c.distance_to_box(x, y) > edge_width);
    let (interior, at) = largest_difference(&ours, &engine, w, k, away);
    assert!(
        interior <= bounds.interior,
        "{name}, {with:?} at {k}×: {interior} codes at {at:?}, away from the edge"
    );
    let (edge, at) = largest_difference(&ours, &engine, w, k, |_, _| true);
    assert!(
        edge <= bounds.edge,
        "{name}, {with:?} at {k}×: {edge} codes at {at:?}"
    );
}

/// The page's resources, resolved.
fn resources(doc: &Document) -> Dict {
    let page = &doc.pages().unwrap()[0];
    doc.store()
        .resolve_dict(page.dict.get(b"Resources").unwrap())
        .unwrap()
}

/// The page's content stream, decoded.
fn content(bytes: &[u8]) -> String {
    let doc = open(bytes);
    let page = &doc.pages().unwrap()[0];
    let Object::Stream(s) = doc.store().resolve(page.dict.get(b"Contents").unwrap()) else {
        panic!("no content");
    };
    String::from_utf8_lossy(&doc.store().decode_stream(&s).unwrap().data).into_owned()
}

/// A soft mask's image: its object, and its width and height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MaskImage {
    id: ObjId,
    width: i64,
    height: i64,
}

/// The image of every soft mask the page's graphics states set, checking
/// that each is a luminosity mask whose `DeviceGray` group draws one
/// `DeviceGray` image.
fn mask_images(doc: &Document) -> Vec<MaskImage> {
    let store = doc.store();
    let Some(states) = resources(doc).get(b"ExtGState").cloned() else {
        return Vec::new();
    };
    let states = store.resolve_dict(&states).unwrap();
    let mut out = Vec::new();
    for (_, state) in states.iter() {
        let state = store.resolve_dict(state).unwrap();
        let Some(mask) = state.get(b"SMask") else {
            continue;
        };
        let mask = store.resolve_dict(mask).unwrap();
        assert_eq!(mask.get(b"S"), Some(&Object::Name("Luminosity".into())));
        let Object::Stream(group) = store.resolve(mask.get(b"G").unwrap()) else {
            panic!("the mask's group is not a stream");
        };
        let g = store
            .resolve_dict(group.dict.get(b"Group").unwrap())
            .unwrap();
        assert_eq!(g.get(b"CS"), Some(&Object::Name("DeviceGray".into())));
        let res = store
            .resolve_dict(group.dict.get(b"Resources").unwrap())
            .unwrap();
        let xobjects = store.resolve_dict(res.get(b"XObject").unwrap()).unwrap();
        let Some(Object::Ref(id)) = xobjects.get(b"Im0") else {
            panic!("the mask image is not a reference");
        };
        let Object::Stream(image) = store.resolve(&Object::Ref(*id)) else {
            panic!("the mask image is not a stream");
        };
        let d = &image.dict;
        assert_eq!(d.get(b"Subtype"), Some(&Object::Name("Image".into())));
        assert_eq!(
            d.get(b"ColorSpace"),
            Some(&Object::Name("DeviceGray".into()))
        );
        let int = |k: &[u8]| match d.get(k) {
            Some(Object::Int(v)) => *v,
            other => panic!("{other:?}"),
        };
        out.push(MaskImage {
            id: *id,
            width: int(b"Width"),
            height: int(b"Height"),
        });
    }
    out
}

/// Poppler's Cairo backend at one pixel per CSS pixel: as close as the
/// engine's own antialiasing.
const CAIRO: Bounds = Bounds {
    interior: 2,
    edge: 6,
};

/// Poppler's Splash at two pixels per CSS pixel, enlarging the 150 dpi
/// mask.
const SPLASH: Bounds = Bounds {
    interior: 4,
    edge: 12,
};

/// `bounds` for a dense shadow, a quarter black or more where it meets
/// the box: there the two renderers' antialiasing of the clip differs by
/// more, as in 2D-Engine's own comparison with Chrome.
const fn dense(bounds: Bounds) -> Bounds {
    Bounds {
        interior: bounds.interior,
        edge: 16,
    }
}

#[test]
fn tailwind_shadows_render_as_the_engine_draws_them() {
    let cards = grid();
    let scene = scene(|b| {
        for card in &cards {
            card.draw(b, black);
        }
    });
    let bytes = write(&scene, GRID);
    // Ten shadows (four cards have two), ten masks: none of them alike.
    assert_eq!(mask_images(&open(&bytes)).len(), 10);
    compare(
        &scene,
        &bytes,
        GRID,
        &cards,
        "tailwind",
        Poppler::Cairo,
        1,
        &CAIRO,
    );
    compare(
        &scene,
        &bytes,
        GRID,
        &cards,
        "tailwind",
        Poppler::Splash,
        2,
        &SPLASH,
    );
}

#[test]
fn the_box_edge_is_a_vector_path() {
    // The clip is the box's own rounded rectangle: curves in the content,
    // whatever the mask's resolution.
    let card = Card {
        rect: Rect::new(20.0, 20.0, 120.0, 80.0),
        radius: 12.0,
        shadows: vec![css(0.0, 4.0, 6.0, -1.0, 0.1)],
    };
    let scene = scene(|b| card.draw(b, black));
    let ops = content(&write(&scene, (140, 110)));
    assert!(
        ops.contains(" c\n") || ops.contains(" c "),
        "no curves: {ops}"
    );
    assert!(ops.contains("W*"), "an outer shadow clips even-odd: {ops}");
    assert!(ops.contains(" gs"), "{ops}");
}

/// `border-radius: 50%` on wide boxes (2D-Engine D-119): the shadow and the
/// clip that keeps it out of the box, or in it, are ellipses.
#[test]
fn elliptical_corners_render_as_the_engine_draws_them() {
    let size = (300, 110);
    let boxes = [
        (Rect::new(20.0, 25.0, 130.0, 75.0), false),
        (Rect::new(170.0, 25.0, 280.0, 75.0), true),
    ];
    let scene = scene(|b| {
        for (rect, inset) in boxes {
            let half = Vec2::new(rect.width() / 2.0, rect.height() / 2.0);
            let shadow = BoxShadow {
                offset: Vec2::new(0.0, 6.0),
                blur: 10.0,
                inset,
                ..BoxShadow::new(rect, CornerRadii::uniform(half))
            };
            b.box_shadow(&shadow, Affine::IDENTITY, black(0.3)).unwrap();
        }
    });
    let bytes = write(&scene, size);
    let Some((w, _, ours)) = poppler(&bytes, "elliptical", Poppler::Cairo, 1) else {
        return;
    };
    let engine = reference(&scene, size, 1);
    // Off an ellipse's edge by more than a pixel and a half.
    let away = |x: f64, y: f64| {
        boxes.iter().all(|(r, _)| {
            let (a, b) = (r.width() / 2.0, r.height() / 2.0);
            let (dx, dy) = ((x - r.x0 - a) / a, (y - r.y0 - b) / b);
            (dx.hypot(dy) - 1.0).abs() * b > 1.5
        })
    };
    let (interior, at) = largest_difference(&ours, &engine, w, 1, away);
    assert!(interior <= CAIRO.interior, "{interior} codes at {at:?}");
    let (edge, at) = largest_difference(&ours, &engine, w, 1, |_, _| true);
    assert!(edge <= dense(CAIRO).edge, "{edge} codes at {at:?}");
    // The corner of the wide box is outside the ellipse, so in shadow only
    // as far as that is round: a square corner would be dark here.
    let red = |x: u32, y: u32| ours[((y * w + x) * 3) as usize];
    assert!(red(75, 80) < 215, "{}", red(75, 80));
    assert_eq!(red(75, 50), 255, "the box itself is clear");
    assert!(red(22, 73) > 235, "{}", red(22, 73));
}

#[test]
fn a_zero_blur_shadow_is_a_sharp_offset_copy() {
    // `box-shadow: 8px 8px 0 rgb(0 0 0 / 0.5)`: no blur, so the mask is
    // the moved box, with hard edges (2D-Engine D-120).
    let card = Card {
        rect: Rect::new(24.0, 24.0, 104.0, 84.0),
        radius: 0.0,
        shadows: vec![css(8.0, 8.0, 0.0, 0.0, 0.5)],
    };
    let size = (140, 120);
    let scene = scene(|b| card.draw(b, black));
    let bytes = write(&scene, size);
    let images = mask_images(&open(&bytes));
    assert_eq!(images.len(), 1);
    // 150 dpi is 1.5625 mask pixels per CSS pixel; the mask covers the box
    // and its moved copy, 88 × 68 CSS pixels, and a pixel or two of tail.
    let image = images[0];
    assert!(
        (138..=141).contains(&image.width) && (107..=109).contains(&image.height),
        "{image:?}"
    );
    // With no blur the copy's own outline is a hard edge too, drawn from a
    // 150 dpi mask: an edge, like the box's. Its corner pixel, half-covered
    // both ways at a step of 127 codes, is 38 codes from the engine's, which
    // is hard there: the mask's pixels do not line up with the page's.
    let copy = Card {
        rect: Rect::new(32.0, 32.0, 112.0, 92.0),
        radius: 0.0,
        shadows: Vec::new(),
    };
    let sharp = Bounds {
        interior: 2,
        edge: 40,
    };
    compare(
        &scene,
        &bytes,
        size,
        &[card, copy],
        "zero-blur",
        Poppler::Cairo,
        1,
        &sharp,
    );
    if let Some((w, _, ours)) = poppler(&bytes, "zero-blur-px", Poppler::Cairo, 1) {
        let at = |x: u32, y: u32| ours[((y * w + x) * 3) as usize];
        // Half black inside the copy's corner, white beside it and in the
        // box, which the clip keeps clear.
        assert!(at(108, 88).abs_diff(128) <= 2, "{}", at(108, 88));
        assert_eq!(at(116, 100), 255);
        assert_eq!(at(60, 50), 255);
    }
}

#[test]
fn a_shadow_past_the_page_edge_is_cut_by_the_page() {
    // A card in the page's corner, its shadow reaching off the page on two
    // sides and its box partly off it: the mask is whole, the page shows
    // what lies on it.
    let cards = vec![
        Card {
            rect: Rect::new(-30.0, -20.0, 70.0, 50.0),
            radius: 12.0,
            shadows: vec![css(0.0, 25.0, 50.0, -12.0, 0.25)],
        },
        Card {
            rect: Rect::new(130.0, 90.0, 230.0, 160.0),
            radius: 12.0,
            shadows: vec![Css {
                inset: true,
                ..css(0.0, 2.0, 4.0, 0.0, 0.3)
            }],
        },
    ];
    let size = (200, 140);
    let scene = scene(|b| {
        for card in &cards {
            card.draw(b, black);
        }
    });
    let bytes = write(&scene, size);
    assert_eq!(mask_images(&open(&bytes)).len(), 2);
    // The inset shadow is 30% black, darkest at the box's edge.
    compare(
        &scene,
        &bytes,
        size,
        &cards,
        "page-edge",
        Poppler::Cairo,
        1,
        &dense(CAIRO),
    );
    compare(
        &scene,
        &bytes,
        size,
        &cards,
        "page-edge",
        Poppler::Splash,
        2,
        &dense(SPLASH),
    );
}

#[test]
fn a_shadow_in_a_translucent_layer_is_masked_in_the_layers_space() {
    // A layer at 60% opacity is its own form; the shadow's soft mask is set
    // inside it and must land where the shadow is.
    let cards = vec![Card {
        rect: Rect::new(40.0, 30.0, 140.0, 90.0),
        radius: 12.0,
        shadows: vec![css(0.0, 10.0, 15.0, -3.0, 0.5)],
    }];
    let size = (180, 140);
    let scene = scene(|b| {
        b.push_layer(BlendMode::SrcOver, 0.6, Affine::IDENTITY, None)
            .unwrap();
        cards[0].draw(b, black);
        b.pop_layer().unwrap();
    });
    let bytes = write(&scene, size);
    assert_eq!(mask_images(&open(&bytes)).len(), 1);
    // Half black under 60%: dense at the box's edge.
    compare(
        &scene,
        &bytes,
        size,
        &cards,
        "layer",
        Poppler::Cairo,
        1,
        &dense(CAIRO),
    );
    compare(
        &scene,
        &bytes,
        size,
        &cards,
        "layer",
        Poppler::Splash,
        2,
        &dense(SPLASH),
    );
}

#[test]
fn equal_shadows_share_one_mask_image() {
    let at = |x: f64| Card {
        rect: Rect::new(x, 20.0, x + 60.0, 60.0),
        radius: 8.0,
        shadows: vec![css(0.0, 4.0, 6.0, -1.0, 0.1)],
    };
    let scene = scene(|b| {
        at(20.0).draw(b, black);
        at(120.0).draw(b, black);
    });
    let images = mask_images(&open(&write(&scene, (200, 100))));
    assert_eq!(images.len(), 2, "one soft mask per place");
    assert_eq!(images[0].id, images[1].id, "one image for both");
}

#[test]
fn cmyk_and_spot_shadows_keep_their_inks() {
    let card = |x: f64| Card {
        rect: Rect::new(x, 20.0, x + 60.0, 60.0),
        radius: 8.0,
        shadows: vec![css(0.0, 6.0, 12.0, 0.0, 1.0)],
    };
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    let mut b = SceneBuilder::new(&mut scene);
    card(20.0).draw(&mut b, |_| Cmyk::new(0.1, 0.2, 0.3, 0.7).into());
    let ink = b.spot("Shadow Blue").unwrap();
    card(120.0).draw(&mut b, |_| PaintColor::Spot {
        spot: ink,
        tint: 0.65,
        alternate: Cmyk::new(1.0, 0.6, 0.0, 0.2).into(),
    });
    b.finish().unwrap();
    let bytes = write(&scene, (200, 100));
    let ops = content(&bytes);
    // Filled under the mask in their own colour spaces, values exact.
    assert!(ops.contains("0.1 0.2 0.3 0.7 k"), "{ops}");
    assert!(ops.contains("0.65 scn"), "{ops}");
    let doc = open(&bytes);
    let spaces = doc
        .store()
        .resolve_dict(resources(&doc).get(b"ColorSpace").unwrap())
        .unwrap();
    let (_, cs) = spaces.iter().next().unwrap();
    let Object::Array(cs) = doc.store().resolve(cs) else {
        panic!("not an array");
    };
    assert_eq!(cs[0], Object::Name("Separation".into()));
    assert_eq!(cs[1], Object::Name("Shadow Blue".into()));
    assert_eq!(mask_images(&doc).len(), 2);
}

#[test]
fn the_resolution_is_the_writers_and_scales_with_the_page() {
    let card = Card {
        rect: Rect::new(10.0, 10.0, 90.0, 50.0),
        radius: 8.0,
        shadows: vec![css(0.0, 4.0, 6.0, 0.0, 0.2)],
    };
    let scene = scene(|b| card.draw(b, black));
    let width_at = |dpi: Option<f64>| {
        let mut w = PdfWriter::new();
        if let Some(dpi) = dpi {
            w.set_shadow_resolution(dpi).unwrap();
        }
        w.add_scene(&scene, Size::new(100.0, 70.0)).unwrap();
        mask_images(&open(&save(w)))[0].width
    };
    let default = width_at(None);
    let fine = width_at(Some(300.0));
    // 150 dpi of a 104-pixel extent (80 and 4σ of 3 each side) is 1.5625
    // per pixel; twice that at 300.
    assert!((162..=164).contains(&default), "{default}");
    assert!((fine - 2 * default).abs() <= 1, "{fine} against {default}");
    for bad in [0.0, -72.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            PdfWriter::new().set_shadow_resolution(bad),
            Err(Error::InvalidResolution)
        ));
    }
}

#[test]
fn a_mask_over_the_limit_is_an_error_and_writes_nothing() {
    let card = Card {
        rect: Rect::new(10.0, 10.0, 90.0, 50.0),
        radius: 8.0,
        shadows: vec![css(0.0, 4.0, 6.0, 0.0, 0.2)],
    };
    let scene = scene(|b| card.draw(b, black));
    let mut w = PdfWriter::new();
    w.set_max_mask_pixels(10_000);
    let err = w.add_scene(&scene, Size::new(100.0, 70.0)).unwrap_err();
    let Error::ShadowTooLarge { pixels, limit } = err else {
        panic!("{err}");
    };
    assert_eq!(limit, 10_000);
    assert!(pixels > limit, "{pixels}");
    assert!(err_text(pixels, limit).contains("over the limit"));
    // Nothing of the page was written: raised, the limit lets it through.
    assert_eq!(w.page_count(), 0);
    w.set_max_mask_pixels(DEFAULT_MAX_MASK_PIXELS);
    w.add_scene(&scene, Size::new(100.0, 70.0)).unwrap();
    let doc = open(&save(w));
    assert_eq!(doc.pages().unwrap().len(), 1);
    assert_eq!(mask_images(&doc).len(), 1);
}

fn err_text(pixels: u64, limit: u64) -> String {
    Error::ShadowTooLarge { pixels, limit }.to_string()
}

/// Bundled Noto Sans as font 0, recorded on the scene and given to the
/// writer.
fn latin() -> Font {
    Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).unwrap()
}

/// A page of text on cards, with or without the cards' shadows.
fn text_page(shadows: bool) -> Vec<u8> {
    let font = latin();
    let cards = grid();
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    let mut b = SceneBuilder::new(&mut scene);
    b.set_blend_space(BlendSpace::Srgb).unwrap();
    b.add_font(
        FontRef(0),
        FontIdentity::new(font.fingerprint(), font.index()),
    )
    .unwrap();
    let shaper = Shaper::new(&font, &Variations::new()).unwrap();
    for (card, (name, _)) in cards.iter().zip(tailwind()) {
        if shadows {
            card.draw(&mut b, black);
        }
        b.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(Color::WHITE.into()),
            &{
                let mut p = Path::builder();
                p.rounded_rect(card.rect, RectRadii::uniform(card.radius));
                p.finish()
            },
        )
        .unwrap();
        let text = format!("A card with {name}");
        let laid = layout(
            std::slice::from_ref(&shaper),
            &text,
            &LayoutOptions::new(11.0),
        )
        .unwrap();
        for line in &laid.lines {
            for run in &line.runs {
                let glyphs: Vec<Glyph> = run
                    .glyphs
                    .iter()
                    .map(|g| Glyph {
                        id: g.id.0,
                        x: g.x,
                        y: g.y,
                    })
                    .collect();
                let clusters: Vec<u32> = run.glyphs.iter().map(|g| g.cluster).collect();
                b.draw_glyphs(
                    FontRef(0),
                    11.0,
                    Affine::translate(Vec2::new(card.rect.x0 + 6.0, card.rect.y0 + 20.0)),
                    &Paint::hex(0x111827ff),
                    &glyphs,
                    GlyphOptions::default(),
                    Some(SourceText::with_clusters(
                        &text[run.range.clone()],
                        &clusters,
                    )),
                )
                .unwrap();
            }
        }
    }
    b.finish().unwrap();
    let mut w = PdfWriter::new();
    w.add_font(FontRef(0), font);
    w.add_scene(&scene, Size::new(f64::from(GRID.0), f64::from(GRID.1)))
        .unwrap();
    save(w)
}

#[test]
fn shadows_leave_the_text_as_it_was() {
    let plain = text_page(false);
    let shadowed = text_page(true);
    assert_eq!(mask_images(&open(&plain)).len(), 0);
    assert_eq!(mask_images(&open(&shadowed)).len(), 10);
    let text = |bytes: &[u8]| TextExtractor::new(&open(bytes)).text().unwrap();
    assert_eq!(text(&shadowed), text(&plain));
    assert!(
        text(&plain).contains("A card with shadow-2xl"),
        "{}",
        text(&plain)
    );
    // And through poppler, when installed.
    let pdftotext = |bytes: &[u8], name: &str| {
        let path = std::env::temp_dir().join(format!("otf-pdf-write-shadows-{name}.pdf"));
        std::fs::write(&path, bytes).unwrap();
        Command::new("pdftotext")
            .arg(&path)
            .arg("-")
            .output()
            .ok()
            .map(|o| String::from_utf8(o.stdout).unwrap())
    };
    if let (Some(a), Some(b)) = (pdftotext(&plain, "plain"), pdftotext(&shadowed, "shadowed")) {
        assert_eq!(b, a);
    }
}
