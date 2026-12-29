//! A typography specimen: alignment and justification, OpenType features,
//! leading, truncation, tabs and right-to-left paragraphs.
//!
//! Run with `cargo run -p otf-pdf-write --example typography -- typography.pdf`.
//! It uses bundled Noto Sans and the corpus' Arabic face, so it runs anywhere.

use std::error::Error;

use otf_fonts::{
    Align, Direction, Feature, Font, LayoutOptions, LineHeight, OverflowWrap, Shaper, Tag,
    Variations, layout,
};
use otf_pdf_doc::{Info, SaveOptions};
use otf_pdf_write::PdfWriter;
use otf_pdf_write::geom::{Affine, Path, Point, Rect, Size, Vec2};
use otf_pdf_write::scene::{
    FontIdentity, FontRef, Glyph, GlyphOptions, Paint, Scene, SceneBuilder, SceneUnit, SourceText,
    StrokeStyle,
};

/// A4 in millimetres.
const PAGE: Size = Size::new(210.0, 297.0);

const LATIN: usize = 0;
const ARABIC: usize = 1;

/// The paragraph set five ways on the first page.
pub const PARAGRAPH: &str = "Typography is the craft of arranging type so that written language \
     becomes readable and pleasant. Good composition balances the measure, the leading, and the \
     alignment of every line.";

/// A longer paragraph, cut with an ellipsis on the third page.
pub const LONG_PARAGRAPH: &str = "This paragraph is deliberately too long for the three lines it \
     is allowed. The layout keeps the first three lines, cuts the rest, and marks the cut with an \
     ellipsis, so a caller can build a preview or a fixed-height card without measuring the text \
     itself. The remaining words are dropped, not overflowed into the margin.";

/// A tab-separated list whose first column is short enough to share a stop.
pub const TABLE: &str = "Name\tAda Lovelace\nBorn\t1815\nField\tMathematics";

/// An Arabic paragraph, right to left.
pub const ARABIC_PARAGRAPH: &str = "الطباعة هي فن ترتيب النص ليصبح واضحا وسهلا للقراءة. \
     التوازن بين عرض السطر والتباعد والمحاذاة هو جوهر التكوين الجيد.";

/// An Arabic invoice line with Western digits.
pub const ARABIC_MIXED: &str = "فاتورة رقم 1042 — شكرا لطلبك. يرجى الدفع في غضون 30 يوما.";

/// Feature rows: tag, name and sample text.
pub const FEATURES: [(&[u8; 4], &str, &str); 5] = [
    (b"liga", "Ligatures", "office ffi fl"),
    (b"kern", "Kerning", "AVATAR To Wa Yo"),
    (b"smcp", "Small caps", "Small Caps 123"),
    (b"onum", "Old-style figures", "0123456789"),
    (b"frac", "Fractions", "1/2 3/4 5/8"),
];

/// Bundled Noto Sans: Latin, Greek, Cyrillic and Devanagari. The other
/// bundled fonts are symbol subsets, so scripts come from the corpus.
fn noto_sans() -> Result<Font, Box<dyn Error>> {
    let font = otf_fonts_bundled::FONTS
        .first()
        .ok_or("otf-fonts-bundled ships no fonts")?;
    Ok(Font::from_bytes(font.data.into(), 0)?)
}

/// A corpus font by file name.
fn corpus(name: &str) -> Result<Font, Box<dyn Error>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/fonts")
        .join(name);
    Ok(Font::from_bytes(std::fs::read(path)?.into(), 0)?)
}

/// Lays `text` out with `stack` and draws every shaped run, with its source
/// text and clusters so it extracts back exactly. Returns the layout so a
/// caller can show its metrics.
fn draw_block(
    b: &mut SceneBuilder<'_>,
    fonts: &[Font],
    stack: &[usize],
    text: &str,
    options: &LayoutOptions,
    origin: (f64, f64),
    paint: &Paint,
) -> Result<otf_fonts::Layout, Box<dyn Error>> {
    let mut shapers = Vec::with_capacity(stack.len());
    for &index in stack {
        let font = fonts
            .get(index)
            .ok_or("font stack names a font that was not loaded")?;
        shapers.push(Shaper::new(font, &Variations::new())?);
    }
    let laid = layout(&shapers, text, options)?;
    if !laid.missing.is_empty() {
        let missing: String = laid
            .missing
            .iter()
            .flat_map(|range| text[range.clone()].chars())
            .collect();
        return Err(format!("font stack does not cover: {missing:?}").into());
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
        // An ellipsis is not part of the paragraph: its range is empty, and
        // its glyph's own ToUnicode entry says what it is.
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
    Ok(laid)
}

/// Draws a single line at `origin`.
fn label(
    b: &mut SceneBuilder<'_>,
    fonts: &[Font],
    text: &str,
    size: f32,
    origin: (f64, f64),
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    draw_block(
        b,
        fonts,
        &[LATIN],
        text,
        &LayoutOptions::new(size),
        origin,
        paint,
    )?;
    Ok(())
}

/// Draws a thin rule between two points.
fn rule(
    b: &mut SceneBuilder<'_>,
    from: (f64, f64),
    to: (f64, f64),
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    let mut path = Path::builder();
    path.move_to(Point::new(from.0, from.1));
    path.line_to(Point::new(to.0, to.1));
    b.stroke(
        &StrokeStyle::new(0.15),
        Affine::IDENTITY,
        paint,
        &path.finish(),
    )?;
    Ok(())
}

/// Draws an outlined rectangle.
fn outline(b: &mut SceneBuilder<'_>, rect: Rect, paint: &Paint) -> Result<(), Box<dyn Error>> {
    let mut path = Path::builder();
    path.rect(rect);
    b.stroke(
        &StrokeStyle::new(0.2),
        Affine::IDENTITY,
        paint,
        &path.finish(),
    )?;
    Ok(())
}

/// A layout with one explicit OpenType feature value.
fn with_feature(size: f32, tag: &[u8; 4], value: u32) -> LayoutOptions {
    let mut options = LayoutOptions::new(size);
    options
        .shape
        .features
        .push(Feature::new(Tag::new(tag), value));
    options
}

/// Adds a page drawn by `draw`.
fn add_page(
    writer: &mut PdfWriter,
    fonts: &[Font],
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
    writer.add_scene(&scene, PAGE)?;
    Ok(())
}

/// Builds the whole document and returns its bytes.
pub fn build() -> Result<Vec<u8>, Box<dyn Error>> {
    let fonts = vec![noto_sans()?, corpus("NotoSansArabic-Regular.ttf")?];

    let mut writer = PdfWriter::new();
    for (i, font) in fonts.iter().enumerate() {
        writer.add_font(FontRef(i as u32), font.clone());
    }

    let blue = Paint::hex(0x1e66f5ff);
    let ink = Paint::hex(0x1c1c1cff);
    let grey = Paint::hex(0x6c6f85ff);
    let faint = Paint::hex(0xd0d4ddff);

    // Page 1: the same paragraph in every alignment.
    add_page(&mut writer, &fonts, |b| {
        label(
            b,
            &fonts,
            "Alignment & Justification",
            10.0,
            (20.0, 20.0),
            &blue,
        )?;
        label(
            b,
            &fonts,
            "One paragraph, one 150 mm measure, five alignments.",
            4.5,
            (20.0, 32.0),
            &grey,
        )?;

        // The measure and its centre line.
        rule(b, (20.0, 41.0), (20.0, 268.0), &faint)?;
        rule(b, (170.0, 41.0), (170.0, 268.0), &faint)?;
        rule(b, (95.0, 41.0), (95.0, 268.0), &faint)?;

        let variants = [
            (Align::Start, "Start"),
            (Align::Center, "Center"),
            (Align::Right, "Right"),
            (Align::Justify, "Justify"),
            (Align::End, "End"),
        ];
        for (i, (align, name)) in variants.into_iter().enumerate() {
            let y = 46.0 + i as f64 * 44.0;
            let mut options = LayoutOptions::new(5.0)
                .width(150.0)
                .align(align)
                .line_height(LineHeight::Fixed(6.4));
            if align == Align::Justify {
                options.overflow_wrap = OverflowWrap::Normal;
            }
            label(b, &fonts, name, 4.0, (20.0, y), &grey)?;
            draw_block(
                b,
                &fonts,
                &[LATIN],
                PARAGRAPH,
                &options,
                (20.0, y + 6.0),
                &ink,
            )?;
        }

        label(
            b,
            &fonts,
            "Measure 150 mm · size 5 mm · leading 6.4 mm · End follows the paragraph direction.",
            3.8,
            (20.0, 272.0),
            &grey,
        )?;
        Ok(())
    })?;

    // Page 2: one OpenType feature off and on.
    add_page(&mut writer, &fonts, |b| {
        label(b, &fonts, "OpenType Features", 10.0, (20.0, 20.0), &blue)?;
        label(
            b,
            &fonts,
            "The same string with one feature switched off, then on.",
            4.5,
            (20.0, 32.0),
            &grey,
        )?;
        for (i, (tag, name, sample)) in FEATURES.into_iter().enumerate() {
            let y = 42.0 + i as f64 * 40.0;
            let heading = format!("{name} — {}", std::str::from_utf8(tag)?);
            label(b, &fonts, &heading, 4.2, (20.0, y), &grey)?;
            label(b, &fonts, "off", 3.6, (20.0, y + 7.0), &faint)?;
            label(b, &fonts, "on", 3.6, (110.0, y + 7.0), &faint)?;
            draw_block(
                b,
                &fonts,
                &[LATIN],
                sample,
                &with_feature(7.0, tag, 0),
                (20.0, y + 13.0),
                &ink,
            )?;
            draw_block(
                b,
                &fonts,
                &[LATIN],
                sample,
                &with_feature(7.0, tag, 1),
                (110.0, y + 13.0),
                &ink,
            )?;
        }
        label(
            b,
            &fonts,
            "Ligatures and kerning are on by default; the other rows turn a feature on.",
            3.8,
            (20.0, 258.0),
            &grey,
        )?;
        Ok(())
    })?;

    // Page 3: leading, a fixed number of lines, and an ellipsis.
    add_page(&mut writer, &fonts, |b| {
        label(b, &fonts, "Leading & Truncation", 10.0, (20.0, 20.0), &blue)?;
        label(
            b,
            &fonts,
            "Line height changes the rhythm; max_lines cuts and marks the cut.",
            4.5,
            (20.0, 32.0),
            &grey,
        )?;

        let leadings = [
            (LineHeight::Normal, "Normal leading"),
            (LineHeight::Relative(1.2), "Relative 1.2"),
            (LineHeight::Fixed(8.0), "Fixed 8 mm"),
        ];
        for (i, (height, name)) in leadings.into_iter().enumerate() {
            let y = 42.0 + i as f64 * 52.0;
            label(b, &fonts, name, 4.0, (20.0, y), &grey)?;
            let options = LayoutOptions::new(4.6).width(150.0).line_height(height);
            draw_block(
                b,
                &fonts,
                &[LATIN],
                PARAGRAPH,
                &options,
                (20.0, y + 6.0),
                &ink,
            )?;
        }

        let y = 206.0;
        label(b, &fonts, "max_lines(3, \"…\")", 4.0, (20.0, y), &grey)?;
        let options = LayoutOptions::new(4.6)
            .width(150.0)
            .line_height(LineHeight::Fixed(6.4))
            .max_lines(3, "…");
        let laid = draw_block(
            b,
            &fonts,
            &[LATIN],
            LONG_PARAGRAPH,
            &options,
            (20.0, y + 6.0),
            &ink,
        )?;
        outline(
            b,
            Rect::new(19.0, y + 4.0, 171.0, y + f64::from(laid.height) + 10.0),
            &faint,
        )?;
        label(
            b,
            &fonts,
            &format!(
                "{} lines · {:.1} mm wide · {:.1} mm high · truncated: {}",
                laid.lines.len(),
                laid.width,
                laid.height,
                laid.truncated
            ),
            3.8,
            (20.0, y + laid.height as f64 + 12.0),
            &grey,
        )?;
        Ok(())
    })?;

    // Page 4: tabs and right-to-left alignment.
    add_page(&mut writer, &fonts, |b| {
        label(b, &fonts, "Tabs & Right-to-Left", 10.0, (20.0, 20.0), &blue)?;

        label(b, &fonts, "Tabs every 20 spaces", 4.2, (20.0, 38.0), &grey)?;
        let mut tabs = LayoutOptions::new(6.0);
        tabs.tab_size = 20.0;
        draw_block(b, &fonts, &[LATIN], TABLE, &tabs, (20.0, 44.0), &ink)?;

        label(b, &fonts, "Arabic, Align::Right", 4.2, (20.0, 92.0), &grey)?;
        let mut right = LayoutOptions::new(5.6)
            .width(150.0)
            .align(Align::Right)
            .line_height(LineHeight::Fixed(7.6));
        right.shape.direction = Some(Direction::RightToLeft);
        draw_block(
            b,
            &fonts,
            &[ARABIC, LATIN],
            ARABIC_PARAGRAPH,
            &right,
            (20.0, 98.0),
            &ink,
        )?;

        label(
            b,
            &fonts,
            "Arabic, Align::Justify",
            4.2,
            (20.0, 148.0),
            &grey,
        )?;
        let mut justify = LayoutOptions::new(5.6)
            .width(150.0)
            .align(Align::Justify)
            .line_height(LineHeight::Fixed(7.6));
        justify.shape.direction = Some(Direction::RightToLeft);
        draw_block(
            b,
            &fonts,
            &[ARABIC, LATIN],
            ARABIC_PARAGRAPH,
            &justify,
            (20.0, 154.0),
            &ink,
        )?;

        label(
            b,
            &fonts,
            "Mixed direction with Western digits",
            4.2,
            (20.0, 204.0),
            &grey,
        )?;
        let mut mixed = LayoutOptions::new(6.0).width(150.0).align(Align::Right);
        mixed.shape.direction = Some(Direction::RightToLeft);
        draw_block(
            b,
            &fonts,
            &[ARABIC, LATIN],
            ARABIC_MIXED,
            &mixed,
            (20.0, 210.0),
            &ink,
        )?;

        label(
            b,
            &fonts,
            "Text is stored in logical order and drawn in visual order; both readers recover it.",
            3.8,
            (20.0, 240.0),
            &grey,
        )?;
        Ok(())
    })?;

    let mut doc = writer.finish()?;
    doc.set_info(&Info {
        title: Some("Typography Specimen".to_string()),
        author: Some("otf-pdf example".to_string()),
        subject: Some("Alignment, features, leading, truncation, tabs and bidi".to_string()),
        creator: Some("otf-pdf example".to_string()),
        ..Info::default()
    })?;
    Ok(doc.save(&SaveOptions::default())?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "typography.pdf".to_string());
    let bytes = build()?;
    std::fs::write(&out, &bytes)?;
    println!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}
