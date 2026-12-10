//! Gradients end to end: scene gradients written as shading patterns, saved,
//! reopened, checked in structure, and rendered by poppler (`pdftoppm`, when
//! installed) to check that colours land where the engine puts them.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::process::Command;

use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::{Dict, Object, OpenOptions};
use otf_pdf_write::PdfWriter;
use otf_pdf_write::color::{Cmyk, Color};
use otf_pdf_write::geom::{Affine, Path, Point, Rect, Size, Vec2};
use otf_pdf_write::scene::{
    ColorStop, Extend, FillRule, Paint, PaintColor, Scene, SceneBuilder, SceneUnit, StrokeStyle,
};

const SIZE: f64 = 100.0;

fn rect(x: f64, y: f64, w: f64, h: f64) -> Path {
    let mut b = Path::builder();
    b.rect(Rect::new(x, y, x + w, y + h));
    b.finish()
}

fn page(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Vec<u8> {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    build(&mut b);
    b.finish().unwrap();
    let mut w = PdfWriter::new();
    w.add_scene(&scene, Size::new(SIZE, SIZE)).unwrap();
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

fn rgb(hex: u32) -> PaintColor {
    Color::from_rgba8_hex(hex).into()
}

/// A linear gradient from `start` to `end` through `stops`.
fn linear(
    b: &mut SceneBuilder<'_>,
    start: (f64, f64),
    end: (f64, f64),
    stops: &[(f32, PaintColor)],
    extend: Extend,
) -> Paint {
    let stops: Vec<ColorStop> = stops.iter().map(|(o, c)| ColorStop::new(*o, *c)).collect();
    Paint::LinearGradient {
        start: Point::new(start.0, start.1),
        end: Point::new(end.0, end.1),
        stops: b.intern_stops(&stops).unwrap(),
        extend,
    }
}

fn fill_page(b: &mut SceneBuilder<'_>, paint: &Paint) {
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        paint,
        &rect(0.0, 0.0, SIZE, SIZE),
    )
    .unwrap();
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// The shared resource dictionary's `key` sub-dictionary, resolved.
fn resource(doc: &Document, key: &[u8]) -> Option<Dict> {
    let page = &doc.pages().unwrap()[0];
    let res = doc.store().resolve_dict(page.dict.get(b"Resources")?)?;
    doc.store().resolve_dict(res.get(key)?)
}

/// The only pattern's dictionary and its shading.
fn only_pattern(doc: &Document) -> (Dict, Dict) {
    let patterns = resource(doc, b"Pattern").expect("a /Pattern resource");
    assert_eq!(patterns.iter().count(), 1);
    let (_, pattern) = patterns.iter().next().unwrap();
    let pattern = doc.store().resolve_dict(pattern).unwrap();
    let shading = doc
        .store()
        .resolve_dict(pattern.get(b"Shading").unwrap())
        .unwrap();
    (pattern, shading)
}

fn reals(o: &Object) -> Vec<f64> {
    let Object::Array(a) = o else {
        panic!("not an array: {o:?}");
    };
    a.iter()
        .map(|v| match v {
            Object::Real(r) => *r,
            Object::Int(i) => *i as f64,
            other => panic!("not a number: {other:?}"),
        })
        .collect()
}

fn content(bytes: &[u8]) -> String {
    let doc = open(bytes);
    let page = &doc.pages().unwrap()[0];
    let Object::Stream(s) = doc.store().resolve(page.dict.get(b"Contents").unwrap()) else {
        panic!("no content");
    };
    String::from_utf8_lossy(&doc.store().decode_stream(&s).unwrap().data).into_owned()
}

/// The page rendered by poppler at 72 dpi (one pixel per point), as RGB
/// rows top to bottom, if `pdftoppm` is installed.
struct Render {
    width: usize,
    pixels: Vec<u8>,
}

impl Render {
    /// The colour at scene point `(x, y)` (y down, like the scene).
    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.width + x) * 3;
        [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2]]
    }
}

fn render(bytes: &[u8], name: &str) -> Option<Render> {
    let dir = std::env::temp_dir().join("otf-pdf-write-gradients");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(name);
    std::fs::write(&path, bytes).ok()?;
    let out = Command::new("pdftoppm")
        .args(["-r", "72", "-singlefile"])
        .arg(&path)
        .output()
        .ok()?;
    assert!(out.status.success(), "pdftoppm failed on {name}");
    // Binary PPM: "P6\n<w> <h>\n255\n" then RGB.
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
    assert_eq!(fields[0], "P6");
    let width: usize = fields[1].parse().unwrap();
    Some(Render {
        width,
        pixels: data[i + 1..].to_vec(),
    })
}

fn near(actual: [u8; 3], expected: [u8; 3], tolerance: u8) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= tolerance)
}

#[test]
fn linear_rgb_runs_left_to_right() {
    let bytes = page(|b| {
        let paint = linear(
            b,
            (0.0, 0.0),
            (SIZE, 0.0),
            &[(0.0, rgb(0xff0000ff)), (1.0, rgb(0x0000ffff))],
            Extend::Pad,
        );
        fill_page(b, &paint);
    });
    let doc = open(&bytes);
    let (pattern, shading) = only_pattern(&doc);
    assert_eq!(pattern.get(b"PatternType"), Some(&Object::Int(2)));
    assert_eq!(shading.get(b"ShadingType"), Some(&Object::Int(2)));
    assert_eq!(
        shading.get(b"ColorSpace"),
        Some(&Object::Name("DeviceRGB".into()))
    );
    assert_eq!(
        reals(shading.get(b"Coords").unwrap()),
        [0.0, 0.0, SIZE, 0.0]
    );
    // Scene space (y down) to the page (y up).
    assert_eq!(
        reals(pattern.get(b"Matrix").unwrap()),
        [1.0, 0.0, 0.0, -1.0, 0.0, SIZE]
    );
    assert!(content(&bytes).contains("/Pattern cs"));
    if let Some(r) = render(&bytes, "linear.pdf") {
        assert!(near(r.at(1, 50), [255, 0, 0], 12), "{:?}", r.at(1, 50));
        assert!(near(r.at(98, 50), [0, 0, 255], 12), "{:?}", r.at(98, 50));
        // The middle is the sRGB mix, not a linear-light one (D-71).
        assert!(near(r.at(50, 50), [127, 0, 127], 12), "{:?}", r.at(50, 50));
    }
}

#[test]
fn hex_stops_are_written_as_srgb() {
    // The scene's colours are linear-light; a PDF shading's RGB function is
    // sRGB-encoded, so each stop is encoded on the way out.
    let start = [30.0 / 255.0, 102.0 / 255.0, 245.0 / 255.0];
    let end = [245.0 / 255.0, 208.0 / 255.0, 255.0 / 255.0];
    let bytes = page(|b| {
        let paint = linear(
            b,
            (0.0, 0.0),
            (SIZE, 0.0),
            &[(0.0, rgb(0x1e66f5ff)), (1.0, rgb(0xf5d0ffff))],
            Extend::Pad,
        );
        fill_page(b, &paint);
    });
    let doc = open(&bytes);
    let (_, shading) = only_pattern(&doc);
    assert_eq!(
        shading.get(b"ColorSpace"),
        Some(&Object::Name("DeviceRGB".into()))
    );
    let function = doc
        .store()
        .resolve_dict(shading.get(b"Function").unwrap())
        .unwrap();
    let c0 = reals(function.get(b"C0").unwrap());
    let c1 = reals(function.get(b"C1").unwrap());
    for (actual, expected) in c0.iter().zip(start) {
        assert!((actual - expected).abs() < 1e-3, "{c0:?} is not {start:?}");
    }
    for (actual, expected) in c1.iter().zip(end) {
        assert!((actual - expected).abs() < 1e-3, "{c1:?} is not {end:?}");
    }
    if let Some(r) = render(&bytes, "srgb-stops.pdf") {
        let at_start = [30, 102, 245];
        let at_end = [245, 208, 255];
        assert!(near(r.at(1, 50), at_start, 12), "{:?}", r.at(1, 50));
        assert!(near(r.at(98, 50), at_end, 12), "{:?}", r.at(98, 50));
    }
}

#[test]
fn vertical_gradients_keep_their_direction() {
    // Top red to bottom blue in scene space (y down): the page's y flip
    // must not turn it upside down.
    let bytes = page(|b| {
        let paint = linear(
            b,
            (0.0, 0.0),
            (0.0, SIZE),
            &[(0.0, rgb(0xff0000ff)), (1.0, rgb(0x0000ffff))],
            Extend::Pad,
        );
        fill_page(b, &paint);
    });
    if let Some(r) = render(&bytes, "vertical.pdf") {
        assert!(near(r.at(50, 1), [255, 0, 0], 12), "{:?}", r.at(50, 1));
        assert!(near(r.at(50, 98), [0, 0, 255], 12), "{:?}", r.at(50, 98));
    }
}

#[test]
fn a_gradient_follows_its_draw_transform() {
    // The gradient is in the shape's own space: a square scaled 0.5 about
    // the origin carries a gradient that ends half way across the page.
    let bytes = page(|b| {
        let paint = linear(
            b,
            (0.0, 0.0),
            (SIZE, 0.0),
            &[(0.0, rgb(0x000000ff)), (1.0, rgb(0xffffffff))],
            Extend::Pad,
        );
        b.fill(
            FillRule::NonZero,
            Affine::scale(0.5),
            &paint,
            &rect(0.0, 0.0, SIZE, SIZE),
        )
        .unwrap();
    });
    let doc = open(&bytes);
    let (pattern, _) = only_pattern(&doc);
    assert_eq!(
        reals(pattern.get(b"Matrix").unwrap()),
        [0.5, 0.0, 0.0, -0.5, 0.0, SIZE]
    );
    if let Some(r) = render(&bytes, "transform.pdf") {
        assert!(
            near(r.at(48, 25), [255, 255, 255], 16),
            "{:?}",
            r.at(48, 25)
        );
        assert!(
            near(r.at(25, 25), [127, 127, 127], 16),
            "{:?}",
            r.at(25, 25)
        );
        // Outside the scaled square: the white page.
        assert!(near(r.at(75, 75), [255, 255, 255], 2));
    }
}

#[test]
fn radial_cmyk_with_a_focal_point() {
    let bytes = page(|b| {
        let stops = b
            .intern_stops(&[
                ColorStop::new(0.0, Cmyk::new(0.0, 0.0, 0.0, 0.0)),
                ColorStop::new(1.0, Cmyk::new(0.0, 0.0, 0.0, 1.0)),
            ])
            .unwrap();
        let paint = Paint::RadialGradient {
            center: Point::new(50.0, 50.0),
            radius: 40.0,
            focal: Some(Point::new(40.0, 50.0)),
            stops,
            extend: Extend::Pad,
        };
        fill_page(b, &paint);
    });
    let doc = open(&bytes);
    let (_, shading) = only_pattern(&doc);
    assert_eq!(shading.get(b"ShadingType"), Some(&Object::Int(3)));
    assert_eq!(
        shading.get(b"ColorSpace"),
        Some(&Object::Name("DeviceCMYK".into()))
    );
    // From the focal point at radius 0 to the circle.
    assert_eq!(
        reals(shading.get(b"Coords").unwrap()),
        [40.0, 50.0, 0.0, 50.0, 50.0, 40.0]
    );
    if let Some(r) = render(&bytes, "radial.pdf") {
        // White at the focal point, black beyond the circle (padded).
        assert!(
            near(r.at(40, 50), [255, 255, 255], 24),
            "{:?}",
            r.at(40, 50)
        );
        assert!(near(r.at(2, 2), [0, 0, 0], 40), "{:?}", r.at(2, 2));
    }
}

#[test]
fn varying_alpha_becomes_a_soft_mask() {
    // Red fading out to the right over the white page.
    let bytes = page(|b| {
        let paint = linear(
            b,
            (0.0, 0.0),
            (SIZE, 0.0),
            &[(0.0, rgb(0xff0000ff)), (1.0, rgb(0xff000000))],
            Extend::Pad,
        );
        fill_page(b, &paint);
    });
    let doc = open(&bytes);
    let states = resource(&doc, b"ExtGState").expect("an ExtGState");
    let mask = states
        .iter()
        .find_map(|(_, s)| {
            let s = doc.store().resolve_dict(s).unwrap();
            s.get(b"SMask").cloned()
        })
        .expect("a soft mask");
    let mask = doc.store().resolve_dict(&mask).unwrap();
    assert_eq!(mask.get(b"S"), Some(&Object::Name("Luminosity".into())));
    let Object::Stream(group) = doc.store().resolve(mask.get(b"G").unwrap()) else {
        panic!("no mask group");
    };
    let g = doc
        .store()
        .resolve_dict(group.dict.get(b"Group").unwrap())
        .unwrap();
    assert_eq!(g.get(b"CS"), Some(&Object::Name("DeviceGray".into())));
    let ops =
        String::from_utf8_lossy(&doc.store().decode_stream(&group).unwrap().data).into_owned();
    assert!(ops.contains("sh"), "{ops}");
    if let Some(r) = render(&bytes, "fade.pdf") {
        assert!(near(r.at(1, 50), [255, 0, 0], 12), "{:?}", r.at(1, 50));
        // Half transparent red over white: pink, not grey.
        assert!(
            near(r.at(50, 50), [255, 127, 127], 16),
            "{:?}",
            r.at(50, 50)
        );
        assert!(
            near(r.at(98, 50), [255, 255, 255], 12),
            "{:?}",
            r.at(98, 50)
        );
    }
}

#[test]
fn constant_alpha_needs_no_mask() {
    let bytes = page(|b| {
        let paint = linear(
            b,
            (0.0, 0.0),
            (SIZE, 0.0),
            &[(0.0, rgb(0xff000080)), (1.0, rgb(0x0000ff80))],
            Extend::Pad,
        );
        fill_page(b, &paint);
    });
    let doc = open(&bytes);
    let states = resource(&doc, b"ExtGState").expect("an ExtGState");
    for (_, s) in states.iter() {
        let s = doc.store().resolve_dict(s).unwrap();
        assert!(s.get(b"SMask").is_none());
        assert!(matches!(s.get(b"ca"), Some(Object::Real(a)) if (*a - 0.502).abs() < 0.01));
    }
}

#[test]
fn repeat_and_reflect_cover_the_page() {
    for (extend, name) in [
        (Extend::Repeat, "repeat.pdf"),
        (Extend::Reflect, "reflect.pdf"),
    ] {
        // A black-to-white ramp 20 wide, starting at x = 10.
        let bytes = page(|b| {
            let paint = linear(
                b,
                (10.0, 0.0),
                (30.0, 0.0),
                &[(0.0, rgb(0x000000ff)), (1.0, rgb(0xffffffff))],
                extend,
            );
            fill_page(b, &paint);
        });
        let doc = open(&bytes);
        let (_, shading) = only_pattern(&doc);
        // Periods −1 to 5: t from −0.5 (x = 0) to 4.5 (x = 100), widened to
        // whole periods.
        assert_eq!(reals(shading.get(b"Domain").unwrap()), [-1.0, 5.0]);
        if let Some(r) = render(&bytes, name) {
            // x = 55 is a quarter into period 2 (even, never mirrored); x = 65
            // three quarters into period 2.
            let quarter = r.at(55, 50)[0];
            let three_quarters = r.at(65, 50)[0];
            assert!(quarter < three_quarters, "{quarter} {three_quarters}");
            // Period 1 (x 30..50): a repeat starts dark again, a reflection
            // runs back from light.
            let early = r.at(32, 50)[0];
            match extend {
                Extend::Repeat => assert!(early < 64, "{early}"),
                _ => assert!(early > 192, "{early}"),
            }
        }
    }
}

#[test]
fn spot_gradients_use_the_separation() {
    let bytes = page(|b| {
        let gold = b.spot("Gold").unwrap();
        let tint = |t: f32| PaintColor::Spot {
            spot: gold,
            tint: t,
            alternate: Cmyk::new(0.0, 0.2 * t, 0.8 * t, 0.1 * t).into(),
        };
        let paint = linear(
            b,
            (0.0, 0.0),
            (SIZE, 0.0),
            &[(0.0, tint(0.0)), (1.0, tint(1.0))],
            Extend::Pad,
        );
        fill_page(b, &paint);
    });
    let doc = open(&bytes);
    let (_, shading) = only_pattern(&doc);
    let Some(Object::Array(cs)) = shading.get(b"ColorSpace") else {
        panic!("no separation");
    };
    assert_eq!(cs[0], Object::Name("Separation".into()));
    assert_eq!(cs[1], Object::Name("Gold".into()));
}

#[test]
fn a_spot_rgb_alternate_is_written_as_srgb() {
    // Tint 1 is the alternate itself: #df8e1d is (223, 142, 29) in sRGB.
    let bytes = page(|b| {
        let spot = b.spot("Orange").unwrap();
        let colour = PaintColor::Spot {
            spot,
            tint: 1.0,
            alternate: Color::from_rgba8_hex(0xdf8e1dff).into(),
        };
        fill_page(b, &Paint::solid(colour));
    });
    let doc = open(&bytes);
    let spaces = resource(&doc, b"ColorSpace").expect("a ColorSpace resource");
    let (_, space) = spaces.iter().next().unwrap();
    let Object::Array(space) = doc.store().resolve(space) else {
        panic!("not a separation array");
    };
    assert_eq!(space[0], Object::Name("Separation".into()));
    assert_eq!(space[2], Object::Name("DeviceRGB".into()));
    let function = doc.store().resolve_dict(&space[3]).unwrap();
    let c1 = reals(function.get(b"C1").unwrap());
    for (actual, expected) in c1.iter().zip([223.0 / 255.0, 142.0 / 255.0, 29.0 / 255.0]) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "{c1:?} is not sRGB #df8e1d"
        );
    }
}

#[test]
fn mixed_stop_spaces_are_drawn_in_rgb() {
    let bytes = page(|b| {
        let paint = linear(
            b,
            (0.0, 0.0),
            (SIZE, 0.0),
            &[
                (0.0, rgb(0xff0000ff)),
                (1.0, Cmyk::new(1.0, 0.0, 0.0, 0.0).into()),
            ],
            Extend::Pad,
        );
        fill_page(b, &paint);
    });
    let (_, shading) = only_pattern(&open(&bytes));
    assert_eq!(
        shading.get(b"ColorSpace"),
        Some(&Object::Name("DeviceRGB".into()))
    );
}

#[test]
fn degenerate_gradients_paint_their_last_stop() {
    let bytes = page(|b| {
        let paint = linear(
            b,
            (50.0, 50.0),
            (50.0, 50.0),
            &[(0.0, rgb(0xff0000ff)), (1.0, rgb(0x00ff00ff))],
            Extend::Pad,
        );
        fill_page(b, &paint);
    });
    assert!(resource(&open(&bytes), b"Pattern").is_none());
    assert!(content(&bytes).contains("0 1 0 rg"), "{}", content(&bytes));
}

#[test]
fn gradients_inside_a_translucent_layer() {
    // In a layer's form the pattern maps to the form's space, which is
    // scene units: no page flip in its matrix.
    let bytes = page(|b| {
        b.push_layer(Default::default(), 0.5, Affine::IDENTITY, None)
            .unwrap();
        let paint = linear(
            b,
            (0.0, 0.0),
            (SIZE, 0.0),
            &[(0.0, rgb(0xff0000ff)), (1.0, rgb(0x0000ffff))],
            Extend::Pad,
        );
        fill_page(b, &paint);
        b.pop_layer().unwrap();
    });
    let doc = open(&bytes);
    let (pattern, _) = only_pattern(&doc);
    assert_eq!(
        reals(pattern.get(b"Matrix").unwrap()),
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    );
    if let Some(r) = render(&bytes, "layer.pdf") {
        // Half-transparent red over white at the left, blue at the right.
        assert!(near(r.at(1, 50), [255, 127, 127], 16), "{:?}", r.at(1, 50));
        assert!(
            near(r.at(98, 50), [127, 127, 255], 16),
            "{:?}",
            r.at(98, 50)
        );
    }
}

#[test]
fn strokes_take_gradients() {
    let bytes = page(|b| {
        let paint = linear(
            b,
            (0.0, 0.0),
            (SIZE, 0.0),
            &[(0.0, rgb(0xff0000ff)), (1.0, rgb(0x0000ffff))],
            Extend::Pad,
        );
        let mut line = Path::builder();
        line.move_to(Point::new(0.0, 50.0));
        line.line_to(Point::new(SIZE, 50.0));
        b.stroke(
            &StrokeStyle::new(10.0),
            Affine::IDENTITY,
            &paint,
            &line.finish(),
        )
        .unwrap();
    });
    let ops = content(&bytes);
    assert!(ops.contains("/Pattern CS") && ops.contains("SCN"), "{ops}");
    if let Some(r) = render(&bytes, "stroke.pdf") {
        assert!(near(r.at(2, 50), [255, 0, 0], 16), "{:?}", r.at(2, 50));
        assert!(near(r.at(97, 50), [0, 0, 255], 16), "{:?}", r.at(97, 50));
        assert!(near(r.at(50, 20), [255, 255, 255], 2));
    }
}

#[test]
fn repeated_gradients_share_one_pattern() {
    let bytes = page(|b| {
        for i in 0..3 {
            let paint = linear(
                b,
                (0.0, 0.0),
                (SIZE, 0.0),
                &[(0.0, rgb(0xff0000ff)), (1.0, rgb(0x0000ffff))],
                Extend::Pad,
            );
            let y = f64::from(i) * 30.0;
            b.fill(
                FillRule::NonZero,
                Affine::translate(Vec2::new(0.0, 0.0)),
                &paint,
                &rect(0.0, y, SIZE, 20.0),
            )
            .unwrap();
        }
    });
    let _ = only_pattern(&open(&bytes));
}
