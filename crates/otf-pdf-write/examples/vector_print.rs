//! The other half of PDF creation: vector graphics and print production.
//!
//! Four pages on a millimetre grid:
//!
//! 1. **Chart** — paths, cubic curves, dashed axes, round joins and caps,
//!    gradients per bar, and the same pentagram filled with both fill rules.
//! 2. **Paint** — linear gradients in pad/repeat/reflect mode, a radial
//!    gradient with a focal point, a gradient with alpha, a clipped layer,
//!    translucent overlaps, device CMYK, a named spot colour and overprint.
//! 3. **Print** — an A4 page with 3 mm bleed on a 216 × 303 mm media box,
//!    crop marks, and crop/bleed/trim/art boxes.
//! 4. **Images** — an RGBA image drawn, faded and painted through a star.
//!
//! Run with `cargo run -p otf-pdf-write --example vector_print -- out.pdf`.
//! The optional argument is the output path (`vector-print.pdf` by default).

use std::error::Error;
use std::f64::consts::{PI, TAU};

use otf_fonts::{Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Info, SaveOptions};
use otf_pdf_write::geom::{Affine, Path, Point, Rect, Size, Vec2};
use otf_pdf_write::scene::{
    Cap, ColorStop, Dash, DrawOptions, Extend, FillRule, FontIdentity, FontRef, Glyph,
    GlyphOptions, ImageRef, Join, OverprintMode, Paint, PaintColor, Sampling, Scene, SceneBuilder,
    SceneUnit, SourceText, StrokeStyle, TransformRef,
};
use otf_pdf_write::{PageBoxes, PdfWriter};
use otf_pixels::{Image, ImageDescriptor, PixelFormat};

use otf_pdf_write::color::{Cmyk, Color};

/// A4 in millimetres.
const A4: Size = Size::new(210.0, 297.0);
/// A4 plus 3 mm bleed on every side.
const BLEED: Size = Size::new(216.0, 303.0);
/// The printed piece inside the bleed.
const TRIM: Rect = Rect::new(3.0, 3.0, 213.0, 300.0);
/// The image, in pixels.
const IMAGE_PX: u32 = 128;

const INK: u32 = 0x1c1c1cff;
const GREY: u32 = 0x6c6f85ff;
const FAINT: u32 = 0xffffffe0;
const NAVY: u32 = 0x1e1b4bff;
const CREAM: u32 = 0xfdf6e3ff;

fn rgb(hex: u32) -> PaintColor {
    Color::from_rgba8_hex(hex).into()
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Path {
    let mut p = Path::builder();
    p.rect(Rect::new(x0, y0, x1, y1));
    p.finish()
}

fn circle(cx: f64, cy: f64, radius: f64) -> Path {
    let mut p = Path::builder();
    p.circle(Point::new(cx, cy), radius);
    p.finish()
}

/// A pentagram, the self-intersecting five-point star whose centre is
/// filled by the non-zero rule and hollow under even-odd.
fn pentagram(cx: f64, cy: f64, radius: f64) -> Path {
    let mut p = Path::builder();
    for k in 0..5 {
        let corner = (k * 2) % 5;
        let angle = -PI / 2.0 + corner as f64 * TAU / 5.0;
        let point = Point::new(cx + radius * angle.cos(), cy + radius * angle.sin());
        if k == 0 {
            p.move_to(point);
        } else {
            p.line_to(point);
        }
    }
    p.close();
    p.finish()
}

fn linear(
    b: &mut SceneBuilder<'_>,
    start: Point,
    end: Point,
    stops: &[(f32, PaintColor)],
    extend: Extend,
) -> Result<Paint, Box<dyn Error>> {
    let stops: Vec<ColorStop> = stops.iter().map(|(o, c)| ColorStop::new(*o, *c)).collect();
    Ok(Paint::LinearGradient {
        start,
        end,
        stops: b.intern_stops(&stops)?,
        extend,
    })
}

fn radial(
    b: &mut SceneBuilder<'_>,
    center: Point,
    radius: f64,
    focal: Option<Point>,
    stops: &[(f32, PaintColor)],
    extend: Extend,
) -> Result<Paint, Box<dyn Error>> {
    let stops: Vec<ColorStop> = stops.iter().map(|(o, c)| ColorStop::new(*o, *c)).collect();
    Ok(Paint::RadialGradient {
        center,
        radius,
        focal,
        stops: b.intern_stops(&stops)?,
        extend,
    })
}

/// Fills `path` with `paint` under `transform`.
fn fill_path(
    b: &mut SceneBuilder<'_>,
    rule: FillRule,
    transform: Affine,
    paint: &Paint,
    path: &Path,
) -> Result<(), Box<dyn Error>> {
    b.fill(rule, transform, paint, path)?;
    Ok(())
}

/// Fills a rectangle with a solid colour.
fn fill_rect(b: &mut SceneBuilder<'_>, area: Rect, colour: u32) -> Result<(), Box<dyn Error>> {
    fill_path(
        b,
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(colour),
        &rect(area.x0, area.y0, area.x1, area.y1),
    )
}

/// Lays `text` out at `size` scene units and draws every shaped run, carrying
/// its source text so it can be searched and copied. An ellipsis run has no
/// source range; its glyphs are drawn without one.
fn draw_text(
    b: &mut SceneBuilder<'_>,
    font: &Font,
    text: &str,
    size: f32,
    origin: (f64, f64),
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    let shaper = Shaper::new(font, &Variations::new())?;
    let laid = layout(&[shaper], text, &LayoutOptions::new(size))?;
    if !laid.missing.is_empty() {
        return Err(format!("font does not cover: {:?}", laid.missing).into());
    }
    let at = Affine::translate(Vec2::new(origin.0, origin.1));
    for run in laid.lines.iter().flat_map(|line| &line.runs) {
        if run.glyphs.is_empty() {
            continue;
        }
        let glyphs: Vec<Glyph> = run
            .glyphs
            .iter()
            .map(|g| Glyph {
                id: g.id.0,
                x: g.x,
                y: g.y,
            })
            .collect();
        if run.ellipsis {
            b.draw_glyphs(
                FontRef(0),
                size,
                at,
                paint,
                &glyphs,
                GlyphOptions::default(),
                None,
            )?;
            continue;
        }
        let source = &text[run.range.clone()];
        let clusters: Vec<u32> = run
            .glyphs
            .iter()
            .map(|g| g.cluster - run.range.start as u32)
            .collect();
        b.draw_glyphs(
            FontRef(0),
            size,
            at,
            paint,
            &glyphs,
            GlyphOptions::default(),
            Some(SourceText::with_clusters(source, &clusters)),
        )?;
    }
    Ok(())
}

/// A 128 × 128 RGBA image: three opaque colour quadrants and one
/// semi-transparent black quadrant, so alpha survives the round trip.
fn quadrants() -> Result<Image, Box<dyn Error>> {
    let mut pixels = Vec::with_capacity((IMAGE_PX * IMAGE_PX * 4) as usize);
    for y in 0..IMAGE_PX {
        for x in 0..IMAGE_PX {
            let (r, g, b, a) = if x < IMAGE_PX / 2 && y < IMAGE_PX / 2 {
                (245, 130, 32, 255) // orange
            } else if x >= IMAGE_PX / 2 && y < IMAGE_PX / 2 {
                (0, 150, 136, 255) // teal
            } else if x < IMAGE_PX / 2 {
                (211, 15, 57, 255) // magenta
            } else {
                (0, 0, 0, 160) // translucent black
            };
            pixels.extend([r, g, b, a]);
        }
    }
    let descriptor = ImageDescriptor::new(IMAGE_PX, IMAGE_PX, PixelFormat::Rgba8)?;
    Ok(Image::from_raw(descriptor, pixels)?)
}

fn add_page(
    writer: &mut PdfWriter,
    fonts: &[Font],
    extent: Size,
    draw: impl FnOnce(&mut SceneBuilder<'_>) -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    let mut scene = Scene::with_unit(SceneUnit::Millimeter);
    let mut b = SceneBuilder::new(&mut scene);
    // Record each font the writer is given, under the same handle, so the
    // scene names the faces it was built with (2D-Engine D-97).
    for (i, font) in fonts.iter().enumerate() {
        b.add_font(
            FontRef(i as u32),
            FontIdentity::new(font.fingerprint(), font.index()),
        )?;
    }
    draw(&mut b)?;
    b.finish()?;
    writer.add_scene(&scene, extent)?;
    Ok(())
}

fn header(
    b: &mut SceneBuilder<'_>,
    font: &Font,
    title: &str,
    subtitle: &str,
) -> Result<(), Box<dyn Error>> {
    fill_rect(b, Rect::new(0.0, 0.0, 210.0, 32.0), NAVY)?;
    draw_text(b, font, title, 9.5, (20.0, 12.0), &Paint::hex(0xffffffff))?;
    draw_text(b, font, subtitle, 4.2, (20.0, 24.0), &Paint::hex(FAINT))?;
    Ok(())
}

fn chart_page(b: &mut SceneBuilder<'_>, font: &Font) -> Result<(), Box<dyn Error>> {
    header(
        b,
        font,
        "Vector chart",
        "paths, cubic curves, dashed axes, gradients and two fill rules",
    )?;
    let plot = Rect::new(35.0, 65.0, 190.0, 155.0);

    // A dashed grid, every quarter of the range.
    let mut grid = StrokeStyle::new(0.15);
    grid.dash = Some(Dash::new(&[2.0, 2.0], 0.0));
    for step in 0..=4 {
        let value = f64::from(step) / 4.0;
        let y = plot.y1 - value * (plot.y1 - plot.y0);
        let mut line = Path::builder();
        line.move_to(Point::new(plot.x0, y));
        line.line_to(Point::new(plot.x1, y));
        b.stroke(
            &grid,
            Affine::IDENTITY,
            &Paint::hex(0x9ca0b0ff),
            &line.finish(),
        )?;
        draw_text(
            b,
            font,
            &format!("{}%", (value * 100.0).round() as i32),
            2.8,
            (16.0, y + 1.0),
            &Paint::hex(GREY),
        )?;
    }

    // The axes themselves, solid and heavier than the grid.
    let mut axes = Path::builder();
    axes.move_to(Point::new(plot.x0, plot.y0));
    axes.line_to(Point::new(plot.x0, plot.y1));
    axes.line_to(Point::new(plot.x1, plot.y1));
    b.stroke(
        &StrokeStyle::new(0.3),
        Affine::IDENTITY,
        &Paint::hex(INK),
        &axes.finish(),
    )?;

    // Four bars, each with its own vertical gradient.
    let values = [0.42, 0.66, 0.55, 0.84];
    let colours = [
        (0x1e66f5ff, 0x8fb3ffff),
        (0xd20f39ff, 0xf29aafff),
        (0x40a02bff, 0xa6d98fff),
        (0xdf8e1dff, 0xf8d08fff),
    ];
    for (i, (value, (base, light))) in values.iter().zip(colours).enumerate() {
        let x = 50.0 + i as f64 * 32.0;
        let top = plot.y1 - value * (plot.y1 - plot.y0);
        let paint = linear(
            b,
            Point::new(x, plot.y1),
            Point::new(x, top),
            &[(0.0, rgb(base)), (1.0, rgb(light))],
            Extend::Pad,
        )?;
        fill_path(
            b,
            FillRule::NonZero,
            Affine::IDENTITY,
            &paint,
            &rect(x, top, x + 18.0, plot.y1),
        )?;
        draw_text(
            b,
            font,
            &format!("Q{}", i + 1),
            3.2,
            (x + 5.0, plot.y1 + 5.0),
            &Paint::hex(GREY),
        )?;
    }

    // A cubic data line through the bar centres, with round caps and joins.
    let line_values = [0.52, 0.60, 0.72, 0.90];
    let points: Vec<Point> = line_values
        .iter()
        .enumerate()
        .map(|(i, value)| {
            let x = 59.0 + i as f64 * 32.0;
            Point::new(x, plot.y1 - value * (plot.y1 - plot.y0))
        })
        .collect();
    let mut line = Path::builder();
    if let Some(first) = points.first() {
        line.move_to(*first);
    }
    for pair in points.windows(2) {
        let [a, c] = pair else { continue };
        let dx = (c.x - a.x) * 0.45;
        line.curve_to(Point::new(a.x + dx, a.y), Point::new(c.x - dx, c.y), *c);
    }
    let mut curve = StrokeStyle::new(0.8)
        .with_join(Join::Round)
        .with_caps(Cap::Round);
    curve.start_cap = Cap::Round;
    curve.end_cap = Cap::Round;
    b.stroke(
        &curve,
        Affine::IDENTITY,
        &Paint::hex(0xd20f39ff),
        &line.finish(),
    )?;
    for point in &points {
        fill_path(
            b,
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0xffffffff),
            &circle(point.x, point.y, 1.5),
        )?;
        b.stroke(
            &StrokeStyle::new(0.6),
            Affine::IDENTITY,
            &Paint::hex(0xd20f39ff),
            &circle(point.x, point.y, 1.5),
        )?;
    }

    draw_text(
        b,
        font,
        "Bars: vertical gradients. Line: cubic Bezier segments, round joins and caps.",
        3.0,
        (35.0, 166.0),
        &Paint::hex(GREY),
    )?;

    // One pentagram, filled twice: non-zero fills the centre, even-odd
    // leaves it open. Same geometry, different rule.
    let solid = pentagram(52.0, 220.0, 22.0);
    let solid_paint = linear(
        b,
        Point::new(52.0, 198.0),
        Point::new(52.0, 242.0),
        &[(0.0, rgb(0x1e66f5ff)), (1.0, rgb(0x8fb3ffff))],
        Extend::Pad,
    )?;
    fill_path(b, FillRule::NonZero, Affine::IDENTITY, &solid_paint, &solid)?;
    b.stroke(
        &StrokeStyle::new(0.4),
        Affine::IDENTITY,
        &Paint::hex(NAVY),
        &solid,
    )?;
    draw_text(
        b,
        font,
        "NonZero: the centre is inside",
        3.2,
        (22.0, 252.0),
        &Paint::hex(INK),
    )?;

    let hollow = pentagram(112.0, 220.0, 22.0);
    fill_path(
        b,
        FillRule::EvenOdd,
        Affine::IDENTITY,
        &Paint::hex(0xdf8e1dff),
        &hollow,
    )?;
    b.stroke(
        &StrokeStyle::new(0.4),
        Affine::IDENTITY,
        &Paint::hex(NAVY),
        &hollow,
    )?;
    draw_text(
        b,
        font,
        "EvenOdd: the centre is a hole",
        3.2,
        (84.0, 252.0),
        &Paint::hex(INK),
    )?;

    draw_text(
        b,
        font,
        "Same points, same order;",
        2.8,
        (140.0, 218.0),
        &Paint::hex(GREY),
    )?;
    draw_text(
        b,
        font,
        "only the fill rule differs.",
        2.8,
        (140.0, 225.0),
        &Paint::hex(GREY),
    )?;

    draw_text(
        b,
        font,
        "Curves are written as PDF cubic operators; dashes, caps and joins are graphics state.",
        2.8,
        (20.0, 283.0),
        &Paint::hex(GREY),
    )?;
    Ok(())
}

fn paint_page(b: &mut SceneBuilder<'_>, font: &Font) -> Result<(), Box<dyn Error>> {
    header(
        b,
        font,
        "Paint",
        "gradients, alpha, clipping, CMYK, a spot colour and overprint",
    )?;

    // The same short gradient ramp, held, repeated and reflected.
    let bands = [
        ("Pad", Extend::Pad),
        ("Repeat", Extend::Repeat),
        ("Reflect", Extend::Reflect),
    ];
    for (i, (name, extend)) in bands.iter().enumerate() {
        let y = 45.0 + i as f64 * 25.0;
        let period = if i == 0 { 160.0 } else { 32.0 };
        let paint = linear(
            b,
            Point::new(25.0, y),
            Point::new(25.0 + period, y),
            &[(0.0, rgb(0x1e66f5ff)), (1.0, rgb(0xf5d0ffff))],
            *extend,
        )?;
        fill_path(
            b,
            FillRule::NonZero,
            Affine::IDENTITY,
            &paint,
            &rect(25.0, y, 185.0, y + 16.0),
        )?;
        draw_text(
            b,
            font,
            &format!("{name}: a {:.0} mm ramp", period),
            3.0,
            (25.0, y + 18.0),
            &Paint::hex(GREY),
        )?;
    }

    // A radial gradient with an off-centre focal point.
    let radial_paint = radial(
        b,
        Point::new(60.0, 167.0),
        35.0,
        Some(Point::new(49.0, 158.0)),
        &[(0.0, rgb(0xffffffff)), (1.0, rgb(0x8839efff))],
        Extend::Pad,
    )?;
    fill_path(
        b,
        FillRule::NonZero,
        Affine::IDENTITY,
        &radial_paint,
        &rect(25.0, 132.0, 95.0, 202.0),
    )?;
    draw_text(
        b,
        font,
        "Radial, focal point at (49, 158)",
        3.0,
        (25.0, 205.0),
        &Paint::hex(GREY),
    )?;

    // A blue field with red fading out across it: the gradient's alpha
    // becomes a luminosity soft mask.
    fill_rect(b, Rect::new(110.0, 132.0, 185.0, 168.0), 0x1e66f5ff)?;
    let fade = linear(
        b,
        Point::new(110.0, 150.0),
        Point::new(185.0, 150.0),
        &[(0.0, rgb(0xd20f39ff)), (1.0, rgb(0xd20f3900))],
        Extend::Pad,
    )?;
    fill_path(
        b,
        FillRule::NonZero,
        Affine::IDENTITY,
        &fade,
        &rect(110.0, 132.0, 185.0, 168.0),
    )?;
    draw_text(
        b,
        font,
        "Alpha ramp over blue: red fades out",
        3.0,
        (110.0, 171.0),
        &Paint::hex(GREY),
    )?;

    // A clipped, slightly translucent layer: the gradient is composited as
    // a group, not shape by shape.
    let clip = circle(148.0, 198.0, 23.0);
    b.push_layer(Default::default(), 0.92, Affine::IDENTITY, Some(&clip))?;
    let inside = linear(
        b,
        Point::new(118.0, 164.0),
        Point::new(180.0, 228.0),
        &[
            (0.0, rgb(0x40a02bff)),
            (0.5, rgb(0xdf8e1dff)),
            (1.0, rgb(0xd20f39ff)),
        ],
        Extend::Pad,
    )?;
    fill_path(
        b,
        FillRule::NonZero,
        Affine::IDENTITY,
        &inside,
        &rect(114.0, 160.0, 182.0, 232.0),
    )?;
    b.pop_layer()?;
    b.stroke(
        &StrokeStyle::new(0.3),
        Affine::IDENTITY,
        &Paint::hex(NAVY),
        &clip,
    )?;
    draw_text(
        b,
        font,
        "Clipped 92% layer: the gradient only inside the circle",
        3.0,
        (104.0, 226.0),
        &Paint::hex(GREY),
    )?;

    // Three translucent squares: the overlaps are a third colour.
    for (i, colour) in [0xd20f3999, 0x40a02b99, 0x1e66f599].into_iter().enumerate() {
        fill_rect(
            b,
            Rect::new(30.0 + i as f64 * 14.0, 244.0, 52.0 + i as f64 * 14.0, 266.0),
            colour,
        )?;
    }
    draw_text(
        b,
        font,
        "60% alpha overlaps",
        3.0,
        (30.0, 272.0),
        &Paint::hex(GREY),
    )?;

    // Device CMYK, a named separation, and overprint.
    fill_path(
        b,
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::solid(Cmyk::new(1.0, 0.0, 0.0, 0.0)),
        &rect(110.0, 244.0, 132.0, 266.0),
    )?;
    let gold = b.spot("PANTONE 123 C")?;
    let spot = PaintColor::Spot {
        spot: gold,
        tint: 0.85,
        alternate: Cmyk::new(0.0, 0.18, 0.75, 0.0).into(),
    };
    fill_path(
        b,
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::Solid(spot),
        &rect(138.0, 244.0, 160.0, 266.0),
    )?;
    fill_path(
        b,
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::solid(Cmyk::new(1.0, 0.0, 0.0, 0.0)),
        &rect(166.0, 244.0, 188.0, 266.0),
    )?;
    b.fill_with(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::Solid(spot),
        &circle(177.0, 255.0, 8.0),
        &DrawOptions::overprint(OverprintMode::Nonzero),
    )?;
    for (x, text) in [
        (110.0, "Cyan, device CMYK"),
        (138.0, "PANTONE 123 C"),
        (166.0, "Spot over cyan"),
    ] {
        draw_text(b, font, text, 2.8, (x, 272.0), &Paint::hex(GREY))?;
    }

    draw_text(
        b,
        font,
        "Solid alpha is a graphics state; varying alpha becomes a soft mask; a spot is a /Separation.",
        2.8,
        (20.0, 286.0),
        &Paint::hex(GREY),
    )?;
    Ok(())
}

fn print_page(b: &mut SceneBuilder<'_>, font: &Font) -> Result<(), Box<dyn Error>> {
    // Full-bleed background and a band across the top. Both run to the
    // media edge, so trimming leaves no white sliver.
    fill_rect(b, Rect::new(0.0, 0.0, 216.0, 303.0), CREAM)?;
    fill_rect(b, Rect::new(0.0, 0.0, 216.0, 62.0), NAVY)?;
    fill_path(
        b,
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(0xdf8e1dff),
        &circle(204.0, 274.0, 38.0),
    )?;

    // Trim and art boxes, drawn as guides on the page.
    let mut trim_style = StrokeStyle::new(0.2);
    trim_style.dash = Some(Dash::new(&[2.0, 1.5], 0.0));
    b.stroke(
        &trim_style,
        Affine::IDENTITY,
        &Paint::hex(0xd20f39ff),
        &rect(TRIM.x0, TRIM.y0, TRIM.x1, TRIM.y1),
    )?;
    let art = Rect::new(23.0, 72.0, 193.0, 280.0);
    let mut art_style = StrokeStyle::new(0.2);
    art_style.dash = Some(Dash::new(&[1.5, 1.5], 0.0));
    b.stroke(
        &art_style,
        Affine::IDENTITY,
        &Paint::hex(0x1e66f5ff),
        &rect(art.x0, art.y0, art.x1, art.y1),
    )?;

    // Crop marks in the bleed, clear of the trim edge.
    let mut marks = Path::builder();
    for (a, c) in [
        ((0.0, 3.0), (2.0, 3.0)),
        ((3.0, 0.0), (3.0, 2.0)),
        ((214.0, 3.0), (216.0, 3.0)),
        ((213.0, 0.0), (213.0, 2.0)),
        ((0.0, 300.0), (2.0, 300.0)),
        ((3.0, 301.0), (3.0, 303.0)),
        ((214.0, 300.0), (216.0, 300.0)),
        ((213.0, 301.0), (213.0, 303.0)),
    ] {
        marks.move_to(Point::new(a.0, a.1));
        marks.line_to(Point::new(c.0, c.1));
    }
    b.stroke(
        &StrokeStyle::new(0.15),
        Affine::IDENTITY,
        &Paint::hex(0x000000ff),
        &marks.finish(),
    )?;

    draw_text(
        b,
        font,
        "Print production",
        11.0,
        (22.0, 18.0),
        &Paint::hex(0xffffffff),
    )?;
    draw_text(
        b,
        font,
        "A4 trimmed from a 3 mm bleed",
        4.5,
        (22.0, 34.0),
        &Paint::hex(FAINT),
    )?;

    draw_text(
        b,
        font,
        "A4, trimmed from a 3 mm bleed.",
        6.5,
        (26.0, 78.0),
        &Paint::hex(INK),
    )?;
    for (i, line) in [
        "Media box: 216 x 303 mm",
        "Bleed box: 216 x 303 mm (media edge)",
        "Trim box: 210 x 297 mm",
        "Art box: 170 x 208 mm",
    ]
    .into_iter()
    .enumerate()
    {
        draw_text(
            b,
            font,
            line,
            4.2,
            (26.0, 94.0 + i as f64 * 10.0),
            &Paint::hex(INK),
        )?;
    }
    draw_text(
        b,
        font,
        "Dashed magenta: trim. Dashed blue: art. Crop marks sit in the bleed.",
        3.2,
        (26.0, 142.0),
        &Paint::hex(GREY),
    )?;
    draw_text(
        b,
        font,
        "The cream field, navy band and orange disc all reach the media edge,",
        3.2,
        (26.0, 152.0),
        &Paint::hex(GREY),
    )?;
    draw_text(
        b,
        font,
        "so a 3 mm trim has ink to cut into.",
        3.2,
        (26.0, 158.0),
        &Paint::hex(GREY),
    )?;

    draw_text(
        b,
        font,
        "Boxes are written in points, y up; guides are page content and print.",
        2.8,
        (20.0, 294.0),
        &Paint::hex(GREY),
    )?;
    Ok(())
}

fn image_page(b: &mut SceneBuilder<'_>, font: &Font) -> Result<(), Box<dyn Error>> {
    header(
        b,
        font,
        "Images",
        "RGBA with alpha, drawn opaque, faded, and painted through a star",
    )?;

    // Image space is [0, 128]²; scaling by 80/128 makes an 80 mm square.
    let scale = 80.0 / f64::from(IMAGE_PX);
    let left = Affine::scale(scale).then_translate(Vec2::new(20.0, 46.0));
    b.draw_image(ImageRef(0), left, Sampling::Bilinear, 1.0)?;
    draw_text(
        b,
        font,
        "Opaque: three colour quadrants, one at 63% alpha",
        3.2,
        (20.0, 132.0),
        &Paint::hex(GREY),
    )?;

    // The same image at 35% opacity, over the page.
    let faded = Affine::scale(scale).then_translate(Vec2::new(110.0, 46.0));
    b.draw_image(ImageRef(0), faded, Sampling::Bilinear, 0.35)?;
    draw_text(
        b,
        font,
        "The same image drawn at 35% alpha",
        3.2,
        (110.0, 132.0),
        &Paint::hex(GREY),
    )?;

    // The image as a fill paint, clipped by a pentagram. The paint's image
    // space and the path share the fill transform.
    let painted = Affine::scale(0.5).then_translate(Vec2::new(110.0, 152.0));
    let star = pentagram(64.0, 64.0, 60.0);
    b.fill(
        FillRule::NonZero,
        painted,
        &Paint::Image {
            image: ImageRef(0),
            sampling: Sampling::Bilinear,
            transform: TransformRef::NONE,
        },
        &star,
    )?;
    b.stroke(&StrokeStyle::new(0.5), painted, &Paint::hex(NAVY), &star)?;
    draw_text(
        b,
        font,
        "Image paint through a pentagram",
        3.2,
        (110.0, 232.0),
        &Paint::hex(GREY),
    )?;

    // The translucent quadrant over a colour field, to show the alpha is
    // real and not baked into the samples.
    fill_rect(b, Rect::new(24.0, 212.0, 88.0, 244.0), 0x1e66f5ff)?;
    b.draw_image(
        ImageRef(0),
        Affine::scale(0.5).then_translate(Vec2::new(24.0, 180.0)),
        Sampling::Nearest,
        1.0,
    )?;
    draw_text(
        b,
        font,
        "Alpha over blue: the translucent quadrant lets blue through",
        3.2,
        (20.0, 254.0),
        &Paint::hex(GREY),
    )?;

    draw_text(
        b,
        font,
        "An RGBA image becomes a base image plus an /SMask; draw alpha is a graphics state.",
        2.8,
        (20.0, 286.0),
        &Paint::hex(GREY),
    )?;
    Ok(())
}

/// Builds the whole document and returns its bytes.
pub fn build() -> Result<Vec<u8>, Box<dyn Error>> {
    let bundled = otf_fonts_bundled::FONTS
        .first()
        .ok_or("otf-fonts-bundled ships no fonts")?;
    let font = Font::from_bytes(bundled.data.into(), 0)?;

    let mut writer = PdfWriter::new();
    writer.add_font(FontRef(0), font.clone());
    writer.add_image(ImageRef(0), quadrants()?)?;

    add_page(&mut writer, std::slice::from_ref(&font), A4, |b| {
        chart_page(b, &font)
    })?;
    add_page(&mut writer, std::slice::from_ref(&font), A4, |b| {
        paint_page(b, &font)
    })?;
    add_page(&mut writer, std::slice::from_ref(&font), BLEED, |b| {
        print_page(b, &font)
    })?;
    add_page(&mut writer, std::slice::from_ref(&font), A4, |b| {
        image_page(b, &font)
    })?;

    writer.set_page_boxes(
        2,
        PageBoxes::for_print(TRIM, 3.0)
            .crop(Rect::new(0.0, 0.0, 216.0, 303.0))
            .art(Rect::new(23.0, 72.0, 193.0, 280.0)),
    )?;

    writer.set_bookmarks(vec![
        otf_pdf_write::Bookmark::new("Chart", otf_pdf_write::Target::page(0)),
        otf_pdf_write::Bookmark::new("Paint", otf_pdf_write::Target::page(1)),
        otf_pdf_write::Bookmark::new("Print production", otf_pdf_write::Target::page(2)),
        otf_pdf_write::Bookmark::new("Images", otf_pdf_write::Target::page(3)),
    ]);

    let mut doc = writer.finish()?;
    doc.set_info(&Info {
        title: Some("Vector graphics and print production".to_string()),
        author: Some("otf-pdf example".to_string()),
        subject: Some("Paths, gradients, alpha, spot colours, print boxes and images".to_string()),
        creator: Some("otf-pdf example".to_string()),
        ..Info::default()
    })?;
    Ok(doc.save(&SaveOptions::default())?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "vector-print.pdf".to_string());
    let bytes = build()?;
    std::fs::write(&out, &bytes)?;
    println!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}
