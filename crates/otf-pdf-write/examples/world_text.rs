//! A world-scripts specimen built from full system fonts: Latin, Greek,
//! Cyrillic, Hebrew, Devanagari, Tamil, Thai, Arabic, Korean, Japanese and
//! Chinese, plus fallback in one line and a variable font.
//!
//! Run with `cargo run -p otf-pdf-write --example world_text -- out.pdf`.
//! Fonts are looked up at the usual Linux paths; a missing one is skipped
//! with a note on stderr.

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

/// Latin pangram, the first sample line.
pub const ENGLISH: &str = "The quick brown fox jumps over the lazy dog.";
/// Greek sample with every accent.
pub const GREEK: &str = "Ξεσκεπάζω την ψυχοφθόρα βδελυγμία.";
/// Russian sample.
pub const RUSSIAN: &str = "Съешь же ещё этих мягких французских булок.";
/// Hebrew sample, right to left.
pub const HEBREW: &str = "שלום עולם, זהו קובץ PDF.";
/// Hindi sample, in full Noto Sans Devanagari.
pub const HINDI: &str = "नमस्ते दुनिया, यह एक पूरा वाक्य है। क्षत्रिय श्री द्वार हृदय";
/// Tamil sample.
pub const TAMIL_TEXT: &str = "வணக்கம் உலகம், இது ஒரு PDF.";
/// Thai sample.
pub const THAI: &str = "สวัสดีชาวโลก นี่คือไฟล์ PDF";
/// Arabic sample, right to left.
pub const ARABIC_TEXT: &str = "مرحبا بالعالم، هذا ملف PDF.";
/// Korean sample.
pub const KOREAN: &str = "안녕하세요 세계, 이것은 PDF입니다.";
/// Japanese sample, in VL Gothic.
pub const JAPANESE_TEXT: &str = "日本語のテキスト、漢字とかな。吾輩は猫である。";
/// Chinese sample, in WenQuanYi Micro Hei.
pub const CHINESE: &str = "你好世界，这是一个PDF文件。";
/// An Arabic invoice line with Western digits.
pub const ARABIC_INVOICE: &str = "فاتورة رقم 1042 — شكرا لطلبك. يرجى الدفع في غضون 30 يوما.";
/// A Hebrew invoice line with Western digits.
pub const HEBREW_INVOICE: &str = "החשבונית מספר 1042 נשלחה. נא לשלם תוך 30 יום.";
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

/// The first candidate path that loads, appended to `fonts`; `None` means
/// no system font for that script was found.
fn push_system(fonts: &mut Vec<Font>, label: &str, candidates: &[(&str, u32)]) -> Option<usize> {
    for (path, index) in candidates {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let Ok(font) = Font::from_bytes(bytes.into(), *index) else {
            continue;
        };
        fonts.push(font);
        return Some(fonts.len() - 1);
    }
    eprintln!("skipping {label}: none of {candidates:?} loaded");
    None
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
    reference: usize,
    weight: f32,
    text: &str,
    placement: &Placement,
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    let size = placement.size;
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
    let at = Affine::translate(Vec2::new(placement.origin.0, placement.origin.1));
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
            FontRef(reference as u32),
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
    let mut fonts = vec![
        noto_sans()?,
        corpus("NotoSansTamil-Regular.ttf")?,
        corpus("NotoSansArabic-Regular.ttf")?,
    ];
    let devanagari = push_system(
        &mut fonts,
        "Devanagari",
        &[
            (
                "/usr/share/fonts/truetype/noto/NotoSansDevanagari-Regular.ttf",
                0,
            ),
            (
                "/usr/share/fonts/opentype/noto/NotoSansDevanagari-Regular.ttf",
                0,
            ),
        ],
    );
    let japanese = push_system(
        &mut fonts,
        "Japanese",
        &[
            (
                "/usr/share/fonts/truetype/vlgothic/VL-Gothic-Regular.ttf",
                0,
            ),
            (
                "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
                0,
            ),
        ],
    );
    let thai = push_system(
        &mut fonts,
        "Thai",
        &[
            ("/usr/share/fonts/truetype/noto/NotoSansThai-Regular.ttf", 0),
            ("/usr/share/fonts/opentype/noto/NotoSansThai-Regular.ttf", 0),
        ],
    );
    // One face covers Korean and Chinese here.
    let han = push_system(
        &mut fonts,
        "Korean and Chinese",
        &[
            ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0),
            (
                "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
                0,
            ),
        ],
    );
    let hebrew = push_system(
        &mut fonts,
        "Hebrew",
        &[
            (
                "/usr/share/fonts/truetype/noto/NotoSansHebrew-Regular.ttf",
                0,
            ),
            (
                "/usr/share/fonts/opentype/noto/NotoSansHebrew-Regular.ttf",
                0,
            ),
        ],
    );
    fonts.push(corpus("NotoSansVF-Subset.ttf")?);
    let variable = fonts.len() - 1;

    let mut writer = PdfWriter::new();
    for (i, font) in fonts.iter().enumerate() {
        writer.add_font(FontRef(i as u32), font.clone());
    }

    let blue = Paint::hex(0x1e66f5ff);
    let ink = Paint::hex(0x1c1c1cff);
    let grey = Paint::hex(0x6c6f85ff);

    // Page 1: one line per non-CJK script, each in its own font.
    add_page(&mut writer, &fonts, |b| {
        draw_text(
            b,
            &fonts,
            &[LATIN],
            "World Scripts",
            &Placement::new(10.0, (20.0, 20.0)),
            &blue,
        )?;
        let rows = [
            ("English", ENGLISH, Some(LATIN)),
            ("Greek", GREEK, Some(LATIN)),
            ("Russian", RUSSIAN, Some(LATIN)),
            ("Hebrew", HEBREW, hebrew),
            ("Hindi", HINDI, devanagari),
            ("Tamil", TAMIL_TEXT, Some(TAMIL)),
            ("Thai", THAI, thai),
            ("Arabic", ARABIC_TEXT, Some(ARABIC)),
        ];
        for (i, (label, sample, face)) in rows.into_iter().enumerate() {
            let Some(face) = face else { continue };
            let y = 45.0 + i as f64 * 22.0;
            draw_text(
                b,
                &fonts,
                &[LATIN],
                label,
                &Placement::new(4.5, (20.0, y)),
                &grey,
            )?;
            // Devanagari is the one script the bundled Latin face also
            // covers, so put the system face first to show it is used.
            let mut stack = vec![LATIN, face];
            if Some(face) == devanagari {
                stack.swap(0, 1);
            }
            draw_text(
                b,
                &fonts,
                &stack,
                sample,
                &Placement::new(6.0, (46.0, y)),
                &ink,
            )?;
        }
        Ok(())
    })?;

    // Page 2: the CJK scripts, larger.
    add_page(&mut writer, &fonts, |b| {
        draw_text(
            b,
            &fonts,
            &[LATIN],
            "CJK",
            &Placement::new(10.0, (20.0, 20.0)),
            &blue,
        )?;
        for (i, (label, sample, face)) in [
            ("Korean", KOREAN, han),
            ("Japanese", JAPANESE_TEXT, japanese),
            ("Chinese", CHINESE, han),
        ]
        .into_iter()
        .enumerate()
        {
            let Some(face) = face else { continue };
            let y = 60.0 + i as f64 * 45.0;
            draw_text(
                b,
                &fonts,
                &[LATIN],
                label,
                &Placement::new(5.0, (20.0, y)),
                &grey,
            )?;
            draw_text(
                b,
                &fonts,
                &[LATIN, face],
                sample,
                &Placement::new(8.0, (20.0, y + 10.0)).width(170.0),
                &ink,
            )?;
        }
        Ok(())
    })?;

    // Page 3: every available script in one layout call, wrapped.
    let mut stack = vec![LATIN, TAMIL, ARABIC];
    for face in [devanagari, thai, hebrew, han].into_iter().flatten() {
        stack.push(face);
    }
    let mut mixed = String::from("Scripts in one layout call: ");
    for sample in [
        ENGLISH,
        GREEK,
        RUSSIAN,
        HEBREW,
        HINDI,
        TAMIL_TEXT,
        THAI,
        ARABIC_TEXT,
        KOREAN,
        JAPANESE_TEXT,
        CHINESE,
    ] {
        mixed.push_str(sample);
        mixed.push(' ');
    }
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
            &stack,
            &mixed,
            &Placement::new(5.5, (20.0, 50.0)).width(170.0),
            &ink,
        )?;
        Ok(())
    })?;

    // Page 4: right-to-left text with digits.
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
            &[LATIN, ARABIC],
            ARABIC_INVOICE,
            &Placement::new(6.5, (20.0, 50.0)).width(170.0),
            &ink,
        )?;
        if let Some(face) = hebrew {
            draw_text(
                b,
                &fonts,
                &[LATIN, face],
                HEBREW_INVOICE,
                &Placement::new(6.5, (20.0, 90.0)).width(170.0),
                &ink,
            )?;
        }
        draw_text(
            b,
            &fonts,
            &[LATIN],
            "Stored in logical order, drawn in visual order.",
            &Placement::new(4.5, (20.0, 130.0)),
            &grey,
        )?;
        Ok(())
    })?;

    // Page 5: one variable font at four weights.
    add_page(&mut writer, &fonts, |b| {
        draw_text(
            b,
            &fonts,
            &[LATIN],
            "Variable Font",
            &Placement::new(10.0, (20.0, 20.0)),
            &blue,
        )?;
        let font = fonts
            .get(variable)
            .ok_or("the variable font was not loaded")?;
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
            draw_variable(
                b,
                font,
                variable,
                weight,
                VF_SAMPLE,
                &Placement::new(9.0, (52.0, y)),
                &ink,
            )?;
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
        title: Some("World Text Specimen".to_string()),
        author: Some("otf-pdf example".to_string()),
        subject: Some("Eleven scripts from full system fonts".to_string()),
        creator: Some("otf-pdf example".to_string()),
        ..Info::default()
    })?;
    Ok(doc.save(&SaveOptions::default())?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "world-text.pdf".to_string());
    let bytes = build()?;
    std::fs::write(&out, &bytes)?;
    println!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}
