//! Two hero pages for the README banner: a certificate and an event ticket.
//!
//! Both are designed to read at thumbnail size: big shapes, few words, and
//! colour that survives downscaling. They are not test sheets.
//!
//! 1. **Certificate** — A5 landscape, cream field, pine rules, a gold spot
//!    colour, and a name set in Latin, Arabic and Tamil.
//! 2. **Ticket** — 148 × 80 mm, teal card, a coral spot colour, a vector
//!    barcode and a perforated stub.
//!
//! Run with `cargo run -p otf-pdf-write --example showcase -- out.pdf`.
//! The optional argument is the output path (`showcase.pdf` by default).

use std::error::Error;

use otf_fonts::{Align, Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Info, SaveOptions};
use otf_pdf_write::color::Color;
use otf_pdf_write::geom::{Affine, Path, Point, Rect, Size, Vec2};
use otf_pdf_write::scene::{
    Dash, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, PaintColor, Scene,
    SceneBuilder, SceneUnit, SourceText, SpotRef, StrokeStyle,
};
use otf_pdf_write::{Bookmark, PdfWriter, Target};

const PINE: u32 = 0x0f3d3eff;
const TEAL: u32 = 0x0b3b3cff;
const CREAM: u32 = 0xfdf6e3ff;
const INK: u32 = 0x2b2b33ff;
const GREY: u32 = 0x6c6f85ff;
const SHELL: u32 = 0xf3e3d3ff;
const CORAL: u32 = 0xf26b4eff;
/// The sRGB rendering of the certificate's metallic gold.
const GOLD: u32 = 0xc9a227ff;

/// The certificate placeholder, in the three scripts used on the page.
pub const NAME_LATIN: &str = "Sample Name";
/// Arabic for "sample name", right to left.
pub const NAME_ARABIC: &str = "\u{627}\u{633}\u{645} \u{62a}\u{62c}\u{631}\u{64a}\u{628}\u{64a}";
/// Tamil for "sample name".
pub const NAME_TAMIL: &str =
    "\u{bae}\u{bbe}\u{ba4}\u{bbf}\u{bb0}\u{bbf} \u{baa}\u{bc7}\u{baf}\u{bb0}\u{bcd}";
/// The award line under the name.
pub const AWARD: &str = "For outstanding contribution to open-source typography.";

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

fn diamond(cx: f64, cy: f64, radius: f64) -> Path {
    let mut p = Path::builder();
    p.move_to(Point::new(cx, cy - radius));
    p.line_to(Point::new(cx + radius, cy));
    p.line_to(Point::new(cx, cy + radius));
    p.line_to(Point::new(cx - radius, cy));
    p.close();
    p.finish()
}

fn star(cx: f64, cy: f64, radius: f64) -> Path {
    let mut p = Path::builder();
    for k in 0..10i32 {
        let r = if k % 2 == 0 { radius } else { radius * 0.42 };
        let angle = -std::f64::consts::FRAC_PI_2 + k as f64 * std::f64::consts::PI / 5.0;
        let point = Point::new(cx + r * angle.cos(), cy + r * angle.sin());
        if k == 0 {
            p.move_to(point);
        } else {
            p.line_to(point);
        }
    }
    p.close();
    p.finish()
}

fn fill_rect(b: &mut SceneBuilder<'_>, area: Rect, paint: &Paint) -> Result<(), Box<dyn Error>> {
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        paint,
        &rect(area.x0, area.y0, area.x1, area.y1),
    )?;
    Ok(())
}

fn fill_path(b: &mut SceneBuilder<'_>, paint: &Paint, path: &Path) -> Result<(), Box<dyn Error>> {
    b.fill(FillRule::NonZero, Affine::IDENTITY, paint, path)?;
    Ok(())
}

fn stroke_rect(
    b: &mut SceneBuilder<'_>,
    area: Rect,
    width: f32,
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    b.stroke(
        &StrokeStyle::new(width),
        Affine::IDENTITY,
        paint,
        &rect(area.x0, area.y0, area.x1, area.y1),
    )?;
    Ok(())
}

fn rule(
    b: &mut SceneBuilder<'_>,
    from: (f64, f64),
    to: (f64, f64),
    width: f32,
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    let mut line = Path::builder();
    line.move_to(Point::new(from.0, from.1));
    line.line_to(Point::new(to.0, to.1));
    b.stroke(
        &StrokeStyle::new(width),
        Affine::IDENTITY,
        paint,
        &line.finish(),
    )?;
    Ok(())
}

/// A spot colour paint, with an sRGB alternate for viewers and proofs that
/// do not know the separation.
fn spot_paint(spot: SpotRef, tint: f32, alternate: u32) -> Paint {
    Paint::solid(PaintColor::Spot {
        spot,
        tint,
        alternate: Color::from_rgba8_hex(alternate).into(),
    })
}

/// Lays `text` out with a fallback stack and draws every shaped run, carrying
/// its source text and clusters so the page extracts back exactly.
#[allow(clippy::too_many_arguments)]
fn draw(
    b: &mut SceneBuilder<'_>,
    fonts: &[Font],
    stack: &[usize],
    text: &str,
    options: &LayoutOptions,
    origin: (f64, f64),
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    let mut shapers = Vec::with_capacity(stack.len());
    for &index in stack {
        let font = fonts
            .get(index)
            .ok_or("font stack names a font that was not loaded")?;
        shapers.push(Shaper::new(font, &Variations::new())?);
    }
    let laid = layout(&shapers, text, options)?;
    if !laid.missing.is_empty() {
        return Err(format!("font stack does not cover {text:?}").into());
    }
    let at = Affine::translate(Vec2::new(origin.0, origin.1));
    for run in laid.lines.iter().flat_map(|line| &line.runs) {
        if run.glyphs.is_empty() {
            continue;
        }
        let reference = *stack
            .get(run.font)
            .ok_or("a run names a font outside the stack")?;
        let glyphs: Vec<Glyph> = run
            .glyphs
            .iter()
            .map(|g| Glyph {
                id: g.id.0,
                x: g.x,
                y: g.y,
            })
            .collect();
        let clusters: Vec<u32> = run
            .glyphs
            .iter()
            .map(|g| g.cluster - run.range.start as u32)
            .collect();
        let source = if run.ellipsis {
            None
        } else {
            Some(SourceText::with_clusters(
                &text[run.range.clone()],
                &clusters,
            ))
        };
        b.draw_glyphs(
            FontRef(reference as u32),
            options.shape.size,
            at,
            paint,
            &glyphs,
            GlyphOptions::default(),
            source,
        )?;
    }
    Ok(())
}

/// A single line at `origin`.
fn line(
    b: &mut SceneBuilder<'_>,
    fonts: &[Font],
    stack: &[usize],
    text: &str,
    size: f32,
    origin: (f64, f64),
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    draw(
        b,
        fonts,
        stack,
        text,
        &LayoutOptions::new(size),
        origin,
        paint,
    )
}

/// A line centred in `width` starting at `left`.
#[allow(clippy::too_many_arguments)]
fn centred(
    b: &mut SceneBuilder<'_>,
    fonts: &[Font],
    stack: &[usize],
    text: &str,
    size: f32,
    left: f64,
    width: f64,
    y: f64,
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    draw(
        b,
        fonts,
        stack,
        text,
        &LayoutOptions::new(size)
            .width(width as f32)
            .align(Align::Center),
        (left, y),
        paint,
    )
}

/// A deterministic barcode: guard bars at both ends and pseudo-random bars
/// between them. The bytes are not a real symbology, but the shape reads as
/// one at banner size and rebuilds byte for byte.
fn barcode(x: f64, y: f64, width: f64, height: f64) -> Path {
    let mut p = Path::builder();
    let mut state = 0x9e37_79b9u32;
    let mut at = x;
    while at + 1.2 < x + width {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let bar = 0.25 + f64::from(state % 5) * 0.18;
        let gap = 0.25 + f64::from((state >> 8) % 4) * 0.14;
        if at + bar > x + width {
            break;
        }
        p.rect(Rect::new(at, y, at + bar, y + height));
        at += bar + gap;
    }
    p.rect(Rect::new(x, y, x + 0.9, y + height));
    p.rect(Rect::new(x + width - 0.9, y, x + width, y + height));
    p.finish()
}

/// The A5 landscape certificate.
fn certificate(b: &mut SceneBuilder<'_>, fonts: &[Font]) -> Result<(), Box<dyn Error>> {
    let stack = &[0usize, 1, 2];
    fill_rect(b, Rect::new(0.0, 0.0, 210.0, 148.0), &Paint::hex(CREAM))?;

    let gold = spot_paint(b.spot("PANTONE 871 C")?, 1.0, GOLD);

    // Double rule: a heavy navy frame inside a hairline of gold.
    stroke_rect(b, Rect::new(8.0, 8.0, 202.0, 140.0), 0.9, &Paint::hex(PINE))?;
    stroke_rect(b, Rect::new(10.5, 10.5, 199.5, 137.5), 0.28, &gold)?;
    for (x, y) in [(8.0, 8.0), (202.0, 8.0), (8.0, 140.0), (202.0, 140.0)] {
        fill_path(b, &gold, &diamond(x, y, 1.6))?;
    }

    centred(
        b,
        fonts,
        stack,
        "OPEN TECH FOUNDATION",
        3.2,
        0.0,
        210.0,
        23.0,
        &Paint::hex(GREY),
    )?;
    rule(b, (63.0, 31.0), (97.0, 31.0), 0.3, &gold)?;
    rule(b, (113.0, 31.0), (147.0, 31.0), 0.3, &gold)?;
    fill_path(b, &gold, &diamond(105.0, 31.0, 1.5))?;

    centred(
        b,
        fonts,
        stack,
        "CERTIFICATE OF ACHIEVEMENT",
        6.3,
        0.0,
        210.0,
        39.0,
        &Paint::hex(PINE),
    )?;
    centred(
        b,
        fonts,
        stack,
        NAME_LATIN,
        17.0,
        0.0,
        210.0,
        54.0,
        &Paint::hex(PINE),
    )?;
    centred(
        b,
        fonts,
        stack,
        NAME_ARABIC,
        8.5,
        0.0,
        210.0,
        76.0,
        &Paint::hex(INK),
    )?;
    centred(
        b,
        fonts,
        stack,
        NAME_TAMIL,
        8.5,
        0.0,
        210.0,
        92.0,
        &Paint::hex(INK),
    )?;
    centred(
        b,
        fonts,
        stack,
        AWARD,
        4.2,
        0.0,
        210.0,
        105.0,
        &Paint::hex(GREY),
    )?;

    // Seal: a gold disc, a navy rim, a star and the year.
    fill_path(b, &gold, &circle(105.0, 117.5, 7.0))?;
    b.stroke(
        &StrokeStyle::new(0.3),
        Affine::IDENTITY,
        &Paint::hex(PINE),
        &circle(105.0, 117.5, 6.0),
    )?;
    fill_path(b, &Paint::hex(PINE), &star(105.0, 115.2, 1.9))?;
    centred(
        b,
        fonts,
        stack,
        "2026",
        2.6,
        98.0,
        14.0,
        119.0,
        &Paint::hex(PINE),
    )?;

    // The signature rules and labels sit clear of the inner gold frame: the
    // labels used to cross it at the bottom edge.
    for (from, to, label) in [
        ((30.0, 126.5), (74.0, 126.5), "Programme Director"),
        ((136.0, 126.5), (180.0, 126.5), "December 2026"),
    ] {
        rule(b, from, to, 0.3, &Paint::hex(PINE))?;
        centred(
            b,
            fonts,
            stack,
            label,
            3.0,
            from.0,
            to.0 - from.0,
            131.0,
            &Paint::hex(GREY),
        )?;
    }

    Ok(())
}

/// The 148 × 80 mm event ticket.
fn ticket(b: &mut SceneBuilder<'_>, fonts: &[Font]) -> Result<(), Box<dyn Error>> {
    let stack = &[0usize];
    fill_rect(b, Rect::new(0.0, 0.0, 148.0, 80.0), &Paint::hex(TEAL))?;

    let coral = spot_paint(b.spot("PANTONE 178 C")?, 1.0, CORAL);

    // A bleed-like coral edge and a small live badge.
    fill_rect(b, Rect::new(0.0, 0.0, 3.0, 80.0), &coral)?;
    fill_rect(b, Rect::new(74.0, 7.0, 92.0, 14.0), &coral)?;
    centred(
        b,
        fonts,
        stack,
        "LIVE",
        2.6,
        74.0,
        18.0,
        8.6,
        &Paint::hex(CREAM),
    )?;

    line(b, fonts, stack, "OTF SUMMIT 2026", 3.4, (10.0, 9.0), &coral)?;
    line(
        b,
        fonts,
        stack,
        "ADMIT ONE",
        12.5,
        (9.0, 27.0),
        &Paint::hex(CREAM),
    )?;
    rule(b, (10.0, 42.0), (94.0, 42.0), 0.5, &coral)?;
    line(
        b,
        fonts,
        stack,
        "Typography \u{b7} Print \u{b7} PDF",
        4.0,
        (10.0, 47.0),
        &Paint::hex(SHELL),
    )?;
    line(
        b,
        fonts,
        stack,
        "18 JUNE 2026 \u{b7} 09:00",
        3.2,
        (10.0, 57.0),
        &Paint::hex(CREAM),
    )?;
    line(
        b,
        fonts,
        stack,
        "Haus der Kulturen, Berlin",
        3.2,
        (10.0, 62.0),
        &Paint::hex(GREY),
    )?;
    fill_path(b, &Paint::hex(CREAM), &barcode(10.0, 67.0, 42.0, 8.0))?;
    line(
        b,
        fonts,
        stack,
        "NO. 0042",
        2.6,
        (56.0, 73.0),
        &Paint::hex(SHELL),
    )?;

    // Perforation and stub.
    let mut perforation = StrokeStyle::new(0.4);
    perforation.dash = Some(Dash::new(&[2.0, 2.0], 0.0));
    b.stroke(
        &perforation,
        Affine::IDENTITY,
        &Paint::hex(0x4e6e6bff),
        &rect(104.0, 5.0, 104.0, 75.0),
    )?;

    line(
        b,
        fonts,
        stack,
        "GATE",
        2.6,
        (110.0, 14.0),
        &Paint::hex(GREY),
    )?;
    line(b, fonts, stack, "A", 10.0, (110.0, 27.0), &coral)?;
    line(
        b,
        fonts,
        stack,
        "ROW 7 \u{b7} SEAT 12",
        2.9,
        (124.0, 24.0),
        &Paint::hex(CREAM),
    )?;
    fill_path(b, &Paint::hex(CREAM), &barcode(110.0, 44.0, 30.0, 9.0))?;
    line(
        b,
        fonts,
        stack,
        "ADMIT ONE",
        2.8,
        (110.0, 60.0),
        &Paint::hex(SHELL),
    )?;
    line(
        b,
        fonts,
        stack,
        "OTF26",
        2.4,
        (110.0, 66.0),
        &Paint::hex(GREY),
    )?;

    Ok(())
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

/// Builds both pages and returns the document bytes.
pub fn build() -> Result<Vec<u8>, Box<dyn Error>> {
    // Bundled Noto Sans for Latin; Tamil and Arabic from the corpus, since
    // otf-fonts-bundled no longer ships them.
    let latin = otf_fonts_bundled::FONTS
        .first()
        .ok_or("otf-fonts-bundled ships no fonts")?;
    let mut fonts = vec![Font::from_bytes(latin.data.into(), 0)?];
    for name in ["NotoSansTamil-Regular.ttf", "NotoSansArabic-Regular.ttf"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/fonts")
            .join(name);
        fonts.push(Font::from_bytes(std::fs::read(path)?.into(), 0)?);
    }

    let mut writer = PdfWriter::new();
    for (index, font) in fonts.iter().enumerate() {
        writer.add_font(FontRef(index as u32), font.clone());
    }
    add_page(&mut writer, &fonts, Size::new(210.0, 148.0), |b| {
        certificate(b, &fonts)
    })?;
    add_page(&mut writer, &fonts, Size::new(148.0, 80.0), |b| {
        ticket(b, &fonts)
    })?;
    writer.set_bookmarks(vec![
        Bookmark::new("Certificate", Target::page(0)),
        Bookmark::new("Event ticket", Target::page(1)),
    ]);

    let mut doc = writer.finish()?;
    doc.set_info(&Info {
        title: Some("otf-pdf showcase: certificate and event ticket".to_string()),
        author: Some("otf-pdf example".to_string()),
        subject: Some("Spot colours, multilingual names and vector artwork".to_string()),
        creator: Some("otf-pdf example".to_string()),
        ..Info::default()
    })?;
    Ok(doc.save(&SaveOptions::default())?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "showcase.pdf".to_string());
    let bytes = build()?;
    std::fs::write(&out, &bytes)?;
    println!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}
