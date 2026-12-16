//! Phase 6 acceptance (PLAN.md): invoices in Tamil + English, Devanagari,
//! Arabic and Japanese, each built from a scene, checked by `qpdf --check`,
//! read back exactly through our extractor and poppler's `pdftotext`, and
//! rebuilt byte for byte. Each tool's check runs when it is installed; with
//! `OTF_PDF_REQUIRE_TOOLS` set (`tsr accept`, CI) a missing tool fails.
//!
//! The PDFs and their text are also written to
//! `target/tmp/acceptance/` for `scripts/check-pdfjs.mjs`, which reads them
//! with pdf.js (`tsr accept` runs both).
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path as FsPath, PathBuf};
use std::process::Command;

use otf_fonts::{Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::OpenOptions;
use otf_pdf_text::TextExtractor;
use otf_pdf_write::PdfWriter;
use otf_pdf_write::color::Cmyk;
use otf_pdf_write::geom::{Affine, Path, Point, Rect, Size, Vec2};
use otf_pdf_write::scene::{
    FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, Scene, SceneBuilder, SceneUnit,
    SourceText, StrokeStyle,
};

const LATIN: usize = 0;
const TAMIL: usize = 1;
const ARABIC: usize = 2;
const DEVANAGARI: usize = 3;
const JAPANESE: usize = 4;

/// Bundled Noto Sans, then the corpus' Tamil, Arabic, Devanagari and
/// Japanese faces, in the order of the constants above.
fn fonts() -> Vec<Font> {
    let mut fonts = vec![Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).unwrap()];
    for name in [
        "NotoSansTamil-Regular.ttf",
        "NotoSansArabic-Regular.ttf",
        "NotoSansDevanagari-Subset.ttf",
        "NotoSansJP-Subset.otf",
    ] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/fonts")
            .join(name);
        fonts.push(Font::from_bytes(std::fs::read(path).unwrap().into(), 0).unwrap());
    }
    fonts
}

/// One acceptance sample: an invoice's text and the fonts it is set in.
struct Sample {
    name: &'static str,
    text: &'static str,
    stack: &'static [usize],
    rtl: bool,
    /// Whether pdf.js must also give the text back. Its text layer reads
    /// neither `/ActualText` spans nor right-to-left order, so complex
    /// scripts come out garbled from every producer (Chromium and
    /// LibreOffice files too); those are checked to render only (D45).
    pdfjs_text: bool,
}

const SAMPLES: &[Sample] = &[
    Sample {
        name: "invoice-tamil",
        text: "Invoice 1042 — வணக்கம். Thank you for your order — நன்றி. \
               Payment is due in 30 days: தயவுசெய்து செலுத்தவும்.",
        stack: &[LATIN, TAMIL],
        rtl: false,
        pdfjs_text: false,
    },
    Sample {
        name: "invoice-devanagari",
        text: "चालान संख्या १०४२ — आपके ऑर्डर के लिए धन्यवाद। \
               कृपया ३० दिनों में भुगतान करें। क्षत्रिय श्री द्वार हृदय",
        stack: &[DEVANAGARI, LATIN],
        rtl: false,
        pdfjs_text: false,
    },
    Sample {
        // No lam-alef: poppler reverses that ligature's letters whoever
        // wrote the file (D38).
        name: "invoice-arabic",
        text: "فاتورة رقم 1042 — شكرا لطلبك. يرجى الدفع في غضون 30 يوما.",
        stack: &[ARABIC, LATIN],
        rtl: true,
        pdfjs_text: false,
    },
    Sample {
        name: "invoice-japanese",
        text: "Invoice 1042 — 日本語のテキスト、漢字とかな。",
        stack: &[JAPANESE, LATIN],
        rtl: false,
        pdfjs_text: true,
    },
];

/// Lays `text` out with `stack` and draws it into `b` at `origin`, with its
/// source text and clusters.
fn draw_text(
    b: &mut SceneBuilder<'_>,
    fonts: &[Font],
    sample: &Sample,
    size: f32,
    width: f32,
    origin: (f64, f64),
) {
    let shapers: Vec<Shaper> = sample
        .stack
        .iter()
        .map(|i| Shaper::new(&fonts[*i], &Variations::new()).unwrap())
        .collect();
    let laid = layout(
        &shapers,
        sample.text,
        &LayoutOptions::new(size).width(width),
    )
    .unwrap();
    assert!(
        laid.missing.is_empty(),
        "{}: uncovered text {:?}",
        sample.name,
        laid.missing
    );
    let at = Affine::translate(Vec2::new(origin.0, origin.1));
    let ink = Paint::solid(Cmyk::new(0.0, 0.0, 0.0, 1.0));
    for run in laid.lines.iter().flat_map(|l| &l.runs) {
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
            FontRef(sample.stack[run.font] as u32),
            size,
            at,
            &ink,
            &glyphs,
            GlyphOptions::default(),
            Some(SourceText::with_clusters(
                &sample.text[run.range.clone()],
                &clusters,
            )),
        )
        .unwrap();
    }
}

/// Records each of `fonts` under the handle it is given to the writer as
/// (2D-Engine D-97): handle `i` is `fonts[i]`.
fn record_fonts(b: &mut SceneBuilder<'_>, fonts: &[Font]) {
    for (i, font) in fonts.iter().enumerate() {
        b.add_font(
            FontRef(i as u32),
            FontIdentity::new(font.fingerprint(), font.index()),
        )
        .unwrap();
    }
}

/// An A4 invoice page: a CMYK header band, a dashed rule, then the text in
/// a 170 mm column.
fn build(fonts: &[Font], sample: &Sample) -> Vec<u8> {
    let mut scene = Scene::with_unit(SceneUnit::Millimeter);
    let mut b = SceneBuilder::new(&mut scene);
    record_fonts(&mut b, fonts);
    let mut band = Path::builder();
    band.rect(Rect::new(0.0, 0.0, 210.0, 25.0));
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::solid(Cmyk::new(0.8, 0.3, 0.0, 0.1)),
        &band.finish(),
    )
    .unwrap();
    let mut style = StrokeStyle::new(0.3);
    style.dash = Some(otf_pdf_write::scene::Dash::new(&[2.0, 1.0], 0.0));
    let mut rule = Path::builder();
    rule.move_to(Point::new(15.0, 40.0));
    rule.line_to(Point::new(195.0, 40.0));
    b.stroke(
        &style,
        Affine::IDENTITY,
        &Paint::hex(0x333333ff),
        &rule.finish(),
    )
    .unwrap();
    draw_text(&mut b, fonts, sample, 6.0, 170.0, (20.0, 50.0));
    b.finish().unwrap();

    let mut w = PdfWriter::new();
    for (i, font) in fonts.iter().enumerate() {
        w.add_font(FontRef(i as u32), font.clone());
    }
    w.add_scene(&scene, Size::new(210.0, 297.0)).unwrap();
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

/// Whitespace collapsed to single spaces: line breaks are layout, not text.
fn words(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Letters and digits, in order: in a right-to-left line poppler places
/// spaces and punctuation next to numbers by rules of its own (`1042 —`
/// comes out `— 1042`), for files from Chromium and LibreOffice too, and
/// marks the line with bidi controls (D38).
fn letters(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Where the samples are written for pdf.js.
fn out_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("acceptance");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `tool args… path after…`'s output, or `None` if the tool is not
/// installed (a failure under `OTF_PDF_REQUIRE_TOOLS`).
fn run(tool: &str, args: &[&str], path: &FsPath, after: &[&str]) -> Option<std::process::Output> {
    let out = Command::new(tool)
        .args(args)
        .arg(path)
        .args(after)
        .output()
        .ok();
    assert!(
        out.is_some() || std::env::var_os("OTF_PDF_REQUIRE_TOOLS").is_none(),
        "{tool} is not installed"
    );
    out
}

#[test]
fn invoices_pass_every_reader() {
    let fonts = fonts();
    let dir = out_dir();
    for sample in SAMPLES {
        let name = sample.name;
        let bytes = build(&fonts, sample);
        assert_eq!(bytes, build(&fonts, sample), "{name}: not byte-identical");
        let path = dir.join(format!("{name}.pdf"));
        std::fs::write(&path, &bytes).unwrap();
        std::fs::write(
            dir.join(format!("{name}.txt")),
            format!(
                "{} {}\n{}\n",
                if sample.rtl { "rtl" } else { "ltr" },
                if sample.pdfjs_text {
                    "text"
                } else {
                    "render-only"
                },
                sample.text
            ),
        )
        .unwrap();

        // Our extractor: the text, whatever the line breaks.
        let doc = Document::open(bytes.clone(), OpenOptions::default()).unwrap();
        let ours = TextExtractor::new(&doc).text().unwrap();
        assert_eq!(words(&ours), words(sample.text), "{name}: our extractor");

        // qpdf: no structural problems.
        if let Some(out) = run("qpdf", &["--check"], &path, &[]) {
            let report = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && report.contains("No syntax or stream encoding errors"),
                "{name}: qpdf --check\n{report}{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }

        // poppler: the same text, and a page with ink on it.
        if let Some(out) = run("pdftotext", &["-enc", "UTF-8"], &path, &["-"]) {
            assert!(out.status.success(), "{name}: pdftotext failed");
            let text = String::from_utf8(out.stdout).unwrap();
            if sample.rtl {
                assert_eq!(letters(&text), letters(sample.text), "{name}: pdftotext");
            } else {
                assert_eq!(words(&text), words(sample.text), "{name}: pdftotext");
            }
        }
        if let Some(out) = run(
            "pdftoppm",
            &["-r", "36", "-gray", "-singlefile"],
            &path,
            &[],
        ) {
            assert!(out.status.success(), "{name}: pdftoppm failed");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(stderr.trim().is_empty(), "{name}: poppler warns: {stderr}");
            let ink = out
                .stdout
                .iter()
                .rev()
                .take(200_000)
                .filter(|v| **v < 96)
                .count();
            assert!(ink > 200, "{name}: almost nothing drawn");
        }
    }
}
