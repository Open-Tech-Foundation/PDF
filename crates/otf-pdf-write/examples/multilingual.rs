//! A multilingual text specimen: seven scripts, font fallback inside one
//! line, right-to-left text, and a variable font at several weights.
//!
//! Run with `cargo run -p otf-pdf-write --example multilingual -- out.pdf`.
//! The optional argument is the output path (`multilingual.pdf` by default).

use std::error::Error;
use std::path::Path;

use otf_fonts::{Font, LayoutOptions, Shaper, Tag, Variations, layout};
use otf_pdf_doc::{Info, SaveOptions};
use otf_pdf_write::PdfWriter;
use otf_pdf_write::geom::{Affine, Size, Vec2};
use otf_pdf_write::scene::{
    FontIdentity, FontRef, Glyph, GlyphOptions, Paint, Scene, SceneBuilder, SceneUnit, SourceText,
};

/// A4 in millimetres.
const PAGE: Size = Size::new(210.0, 297.0);

const LATIN: usize = 0;
const TAMIL: usize = 1;
const ARABIC: usize = 2;
const DEVANAGARI: usize = 3;
const JAPANESE: usize = 4;
const VARIABLE: usize = 5;

/// The fallback stack, Latin first so spaces and punctuation come from it.
const STACK: &[usize] = &[LATIN, TAMIL, ARABIC, DEVANAGARI, JAPANESE];

/// Latin pangram, the first sample line.
pub const ENGLISH: &str = "The quick brown fox jumps over the lazy dog.";
/// Greek sample with every accent.
pub const GREEK: &str = "Ξεσκεπάζω την ψυχοφθόρα βδελυγμία.";
/// Russian sample with the alphabet in a sentence.
pub const RUSSIAN: &str = "Съешь же ещё этих мягких французских булок.";
/// Hindi sample, in the corpus' Devanagari subset.
pub const HINDI: &str = "नमस्ते दुनिया, यह एक PDF है।";
/// Tamil sample.
pub const TAMIL_TEXT: &str = "வணக்கம் உலகம், இது ஒரு PDF.";
/// Arabic sample, right to left.
pub const ARABIC_TEXT: &str = "مرحبا بالعالم، هذا ملف PDF.";
/// Japanese sample, in the corpus' CID-keyed CFF subset.
pub const JAPANESE_TEXT: &str = "日本語のテキスト、漢字とかな。";
/// One layout call covering five scripts.
pub const MIXED: &str = "Five scripts, one layout call: The quick brown fox, வணக்கம் உலகம், \
                         नमस्ते दुनिया, مرحبا بالعالم, 日本語のテキスト。";
/// A longer mix, wrapped at the column width.
pub const MIXED_LONG: &str = "Latin text wraps alongside தமிழ் words and हिन्दी words, \
                              Arabic العربية, and Japanese 日本語のテキスト、漢字とかな。 \
                              The quick brown fox jumps over the lazy dog while வணக்கம் and \
                              नमस्ते share the same line, and مرحبا بالعالم does too.";
/// An invoice line in Arabic with Western digits.
pub const ARABIC_INVOICE: &str = "فاتورة رقم 1042 — شكرا لطلبك. يرجى الدفع في غضون 30 يوما.";
/// An Arabic/English mixed line.
pub const ARABIC_MIXED: &str = "Order رقم الطلب confirmed";
/// Text the variable font subset covers.
const VF_SAMPLE: &str = "Hamburgefonstiv ÉéÀàÖöÑñ";

/// Size, optional wrap width and origin of a line, in scene units.
struct Placement {
    size: f32,
    width: Option<f32>,
    origin: (f64, f64),
}

impl Placement {
    /// A line at `origin` with no wrap limit.
    fn new(size: f32, origin: (f64, f64)) -> Self {
        Self {
            size,
            width: None,
            origin,
        }
    }

    /// The same line wrapped at `width`.
    fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
}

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
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/fonts")
        .join(name);
    Ok(Font::from_bytes(std::fs::read(path)?.into(), 0)?)
}

/// Bundled Latin, then Tamil, Arabic, Devanagari, Japanese and the
/// variable Latin face from the corpus.
fn fonts() -> Result<Vec<Font>, Box<dyn Error>> {
    Ok(vec![
        noto_sans()?,
        corpus("NotoSansTamil-Regular.ttf")?,
        corpus("NotoSansArabic-Regular.ttf")?,
        corpus("NotoSansDevanagari-Subset.ttf")?,
        corpus("NotoSansJP-Subset.otf")?,
        corpus("NotoSansVF-Subset.ttf")?,
    ])
}

/// Lays `text` out with `stack` and draws every shaped run into `b`, with its
/// source text and clusters so it extracts back exactly.
fn draw_text(
    b: &mut SceneBuilder<'_>,
    fonts: &[Font],
    stack: &[usize],
    text: &str,
    placement: &Placement,
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    let mut shapers = Vec::with_capacity(stack.len());
    for &index in stack {
        let font = fonts
            .get(index)
            .ok_or("font stack names a font that was not loaded")?;
        shapers.push(Shaper::new(font, &Variations::new())?);
    }
    let mut options = LayoutOptions::new(placement.size);
    options.width = placement.width;
    let laid = layout(&shapers, text, &options)?;
    if !laid.missing.is_empty() {
        let missing: String = laid
            .missing
            .iter()
            .flat_map(|range| text[range.clone()].chars())
            .collect();
        return Err(format!("font stack does not cover: {missing:?}").into());
    }
    let at = Affine::translate(Vec2::new(placement.origin.0, placement.origin.1));
    for run in laid.lines.iter().flat_map(|line| &line.runs) {
        if run.ellipsis || run.glyphs.is_empty() {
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
        b.draw_glyphs(
            FontRef(reference as u32),
            placement.size,
            at,
            paint,
            &glyphs,
            GlyphOptions::default(),
            Some(SourceText::with_clusters(
                &text[run.range.clone()],
                &clusters,
            )),
        )?;
    }
    Ok(())
}

/// Draws the variable font at `wght`, embedding a static instance for it.
fn draw_variable(
    b: &mut SceneBuilder<'_>,
    font: &Font,
    weight: f32,
    text: &str,
    size: f32,
    origin: (f64, f64),
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    let variations = Variations::new().set(Tag::new(b"wght"), weight);
    let shaper = Shaper::new(font, &variations)?;
    let laid = layout(&[shaper], text, &LayoutOptions::new(size))?;
    if !laid.missing.is_empty() {
        return Err(format!("variable font does not cover {text:?}").into());
    }
    let coords: Vec<f32> = font
        .info()
        .axes
        .iter()
        .map(|axis| {
            if axis.tag == Tag::new(b"wght") {
                weight
            } else {
                axis.default
            }
        })
        .collect();
    let interned = b.intern_variations(&coords)?;
    let at = Affine::translate(Vec2::new(origin.0, origin.1));
    for run in laid.lines.iter().flat_map(|line| &line.runs) {
        if run.ellipsis || run.glyphs.is_empty() {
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
        let clusters: Vec<u32> = run
            .glyphs
            .iter()
            .map(|g| g.cluster - run.range.start as u32)
            .collect();
        b.draw_glyphs(
            FontRef(VARIABLE as u32),
            size,
            at,
            paint,
            &glyphs,
            GlyphOptions {
                variations: interned,
                ..GlyphOptions::default()
            },
            Some(SourceText::with_clusters(
                &text[run.range.clone()],
                &clusters,
            )),
        )?;
    }
    Ok(())
}

/// Adds a millimetre-sized page drawn by `draw`.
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
    let fonts = fonts()?;
    let variable = fonts
        .get(VARIABLE)
        .ok_or("the variable font was not loaded")?;
    let mut writer = PdfWriter::new();
    for (i, font) in fonts.iter().enumerate() {
        writer.add_font(FontRef(i as u32), font.clone());
    }

    let blue = Paint::hex(0x1e66f5ff);
    let ink = Paint::hex(0x1c1c1cff);
    let grey = Paint::hex(0x6c6f85ff);

    // Page 1: one sample line per script, each in its own font.
    add_page(&mut writer, &fonts, |b| {
        draw_text(
            b,
            &fonts,
            &[LATIN],
            "Script Specimen",
            &Placement::new(10.0, (20.0, 20.0)),
            &blue,
        )?;
        let rows = [
            ("English", ENGLISH, LATIN),
            ("Greek", GREEK, LATIN),
            ("Russian", RUSSIAN, LATIN),
            ("Hindi", HINDI, DEVANAGARI),
            ("Tamil", TAMIL_TEXT, TAMIL),
            ("Arabic", ARABIC_TEXT, ARABIC),
            ("Japanese", JAPANESE_TEXT, JAPANESE),
        ];
        for (i, (label, sample, face)) in rows.into_iter().enumerate() {
            let y = 48.0 + i as f64 * 20.0;
            draw_text(
                b,
                &fonts,
                &[LATIN],
                label,
                &Placement::new(4.5, (20.0, y)),
                &grey,
            )?;
            draw_text(
                b,
                &fonts,
                &[face, LATIN],
                sample,
                &Placement::new(6.0, (46.0, y)),
                &ink,
            )?;
        }
        Ok(())
    })?;

    // Page 2: fallback inside one layout call, then a wrapped paragraph.
    add_page(&mut writer, &fonts, |b| {
        draw_text(
            b,
            &fonts,
            &[LATIN],
            "Mixed Fallback",
            &Placement::new(10.0, (20.0, 20.0)),
            &blue,
        )?;
        draw_text(
            b,
            &fonts,
            STACK,
            MIXED,
            &Placement::new(6.0, (20.0, 50.0)).width(170.0),
            &ink,
        )?;
        draw_text(
            b,
            &fonts,
            STACK,
            MIXED_LONG,
            &Placement::new(5.5, (20.0, 110.0)).width(170.0),
            &ink,
        )?;
        Ok(())
    })?;

    // Page 3: right-to-left text with digits, and a mixed line.
    add_page(&mut writer, &fonts, |b| {
        draw_text(
            b,
            &fonts,
            &[LATIN],
            "Right to Left",
            &Placement::new(10.0, (20.0, 20.0)),
            &blue,
        )?;
        draw_text(
            b,
            &fonts,
            &[ARABIC, LATIN],
            ARABIC_INVOICE,
            &Placement::new(6.5, (20.0, 50.0)).width(170.0),
            &ink,
        )?;
        draw_text(
            b,
            &fonts,
            &[LATIN, ARABIC],
            ARABIC_MIXED,
            &Placement::new(6.0, (20.0, 100.0)),
            &ink,
        )?;
        draw_text(
            b,
            &fonts,
            &[LATIN],
            "Stored in logical order, drawn in visual order.",
            &Placement::new(4.5, (20.0, 120.0)),
            &grey,
        )?;
        Ok(())
    })?;

    // Page 4: one variable font at four weights.
    add_page(&mut writer, &fonts, |b| {
        draw_text(
            b,
            &fonts,
            &[LATIN],
            "Variable Font",
            &Placement::new(10.0, (20.0, 20.0)),
            &blue,
        )?;
        for (i, weight) in [200.0_f32, 400.0, 700.0, 900.0].into_iter().enumerate() {
            let y = 55.0 + i as f64 * 30.0;
            draw_text(
                b,
                &fonts,
                &[LATIN],
                &format!("wght {weight}"),
                &Placement::new(4.5, (20.0, y)),
                &grey,
            )?;
            draw_variable(b, variable, weight, VF_SAMPLE, 9.0, (52.0, y), &ink)?;
        }
        draw_text(
            b,
            &fonts,
            &[LATIN],
            "Four static faces, subset and embedded from one variable file.",
            &Placement::new(4.5, (20.0, 185.0)),
            &grey,
        )?;
        Ok(())
    })?;

    let mut doc = writer.finish()?;
    doc.set_info(&Info {
        title: Some("Multilingual Text Specimen".to_string()),
        author: Some("otf-pdf example".to_string()),
        subject: Some("Seven scripts, fallback, bidi and a variable font".to_string()),
        creator: Some("otf-pdf example".to_string()),
        ..Info::default()
    })?;
    Ok(doc.save(&SaveOptions::default())?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "multilingual.pdf".to_string());
    let bytes = build()?;
    std::fs::write(&out, &bytes)?;
    println!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}
