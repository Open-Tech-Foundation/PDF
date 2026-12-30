//! Words of letter-spaced text carry their text as `/ActualText` (D66), and
//! read back whole in our extractor and poppler, whatever the spacing, with
//! every glyph where the scene put it. One file is for
//! `scripts/check-pdfjs.mjs`: pdf.js does not read `/ActualText`, so that has
//! spacing only up to where it does not take gaps for spaces. The PDF/A and
//! PDF/UA ones are for `scripts/check-verapdf.sh`.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    dead_code
)]

use std::path::{Path, PathBuf};
use std::process::Command;

use otf_fonts::{LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Document, PdfA, SaveOptions};
use otf_pdf_syntax::Object;
use otf_pdf_text::TextExtractor;
use otf_pdf_write::UaProfile;
use otf_pdf_write::geom::{Affine, Size, Vec2};
use otf_pdf_write::scene::{
    FontIdentity, FontRef, Glyph, Paint, Scene, SceneBuilder, SceneUnit, SourceText, TextRun,
};

mod report;
use report::{fonts, open, page, save, tag, tagged, write, writer};

type Run = (Vec<Glyph>, Vec<u32>);

/// Glyphs of `text` in Noto Sans with `spacing` after each, and their
/// clusters: as CSS letter spacing sets them, which adds to kerning, or
/// without kerning.
fn spaced(text: &str, size: f32, spacing: f32, kerned: bool) -> Run {
    let font = &fonts()[0];
    let shaper = [Shaper::new(font, &Variations::new()).unwrap()];
    let laid = layout(&shaper, text, &LayoutOptions::new(size)).unwrap();
    let instance = font.instance(size, &Variations::new()).unwrap();
    assert_eq!(laid.lines[0].runs.len(), 1);
    let mut pen = 0.0;
    let place = |(i, g): (usize, &otf_fonts::PositionedGlyph)| {
        let x = if kerned {
            g.x + i as f32 * spacing
        } else {
            pen
        };
        pen += instance.advance(g.id).unwrap() + spacing;
        let glyph = Glyph {
            id: g.id.0,
            x,
            y: 0.0,
        };
        (glyph, g.cluster)
    };
    let glyphs = laid.lines[0].runs[0].glyphs.iter();
    glyphs.enumerate().map(place).unzip()
}

fn run<'a>(
    text: &'a str,
    size: f32,
    at: (f64, f64),
    (glyphs, clusters): &'a Run,
    ink: &'a Paint,
) -> TextRun<'a> {
    let mut run = TextRun::new(FontRef(0), size, ink, glyphs);
    run.transform = Affine::translate(Vec2::new(at.0, at.1));
    run.text = Some(SourceText::with_clusters(text, clusters));
    run
}

fn draw(b: &mut SceneBuilder<'_>, text: &str, size: f32, at: (f64, f64), glyphs: &Run) {
    let ink = Paint::hex(0x111111ff);
    b.draw_text_run(&run(text, size, at, glyphs, &ink)).unwrap();
}

fn one_page(draw: impl FnOnce(&mut SceneBuilder<'_>)) -> Vec<u8> {
    let mut w = writer(|_| {});
    page(&mut w, draw).unwrap();
    save(w)
}

fn content(doc: &Document) -> String {
    let page = &doc.pages().unwrap()[0];
    let Object::Stream(s) = doc.store().resolve(page.dict.get(b"Contents").unwrap()) else {
        panic!("no content");
    };
    String::from_utf8_lossy(&doc.store().decode_stream(&s).unwrap().data).into_owned()
}

/// `text` as lines, blank ones left out.
fn lines(text: &str) -> Vec<&str> {
    let lines = text.lines().map(str::trim);
    lines.filter(|l| !l.is_empty()).collect()
}

/// `tool args… path after…`'s output, or `None` if it is not installed (a
/// failure under `OTF_PDF_REQUIRE_TOOLS`).
fn output(tool: &str, args: &[&str], path: &Path, after: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new(tool).args(args).arg(path).args(after).output();
    let Ok(out) = out else {
        assert!(
            std::env::var_os("OTF_PDF_REQUIRE_TOOLS").is_none(),
            "{tool} is not installed"
        );
        return None;
    };
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && errors.is_empty(),
        "{tool}: {errors}"
    );
    Some(out.stdout)
}

fn file(name: &str, bytes: &[u8]) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// The sizes and spacings, in em, of `scripts/measure-letter-spacing.py`,
/// and one that is tighter than the font.
const SIZES: [f32; 13] = [
    7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.5, 14.0, 16.0, 18.0, 20.0, 24.0, 30.0,
];
const SPACINGS: [f32; 8] = [-0.025, 0.025, 0.05, 0.1, 0.15, 0.2, 0.3, 0.4];

/// Has kerned pairs (AV, VA, AT, TA, TO), and a real space.
const TEXT: &str = "INVOICE AVATAR TOTAL";

/// A line of [`TEXT`] in each size.
fn sizes(b: &mut SceneBuilder<'_>, spacing: f32, kerned: bool) {
    let mut y = 40.0;
    for size in SIZES {
        let glyphs = spaced(TEXT, size, spacing * size, kerned);
        draw(b, TEXT, size, (5.0, y), &glyphs);
        y += f64::from(size) + 24.0;
    }
}

/// The replacements in the first page's content.
fn replacements(doc: &Document) -> Vec<String> {
    let content = content(doc);
    let spans = content.split("/ActualText (").skip(1);
    spans
        .map(|s| s.split(')').next().unwrap().to_owned())
        .collect()
}

#[test]
fn words_read_back_whole_at_every_size_and_spacing() {
    for (n, spacing) in SPACINGS.into_iter().enumerate() {
        for kerned in [false, true] {
            let what = format!("{spacing} em, kerned: {kerned}");
            let mut w = writer(|_| {});
            let mut scene = Scene::with_unit(SceneUnit::Point);
            let mut b = SceneBuilder::new(&mut scene);
            let font = &fonts()[0];
            b.add_font(
                FontRef(0),
                FontIdentity::new(font.fingerprint(), font.index()),
            )
            .unwrap();
            sizes(&mut b, spacing, kerned);
            b.finish().unwrap();
            w.add_scene(&scene, Size::new(1000.0, 700.0)).unwrap();
            let bytes = save(w);
            let doc = open(&bytes);
            // The words, exactly, and not the spaces.
            let words: Vec<&str> = TEXT.split(' ').collect();
            assert_eq!(replacements(&doc), words.repeat(SIZES.len()), "{what}");

            let expected = [TEXT; SIZES.len()];
            let ours = TextExtractor::new(&doc).page_text(0).unwrap();
            assert_eq!(lines(&ours), expected, "{what}: our extractor");
            let path = file(&format!("letter-spacing-{n}-{kerned}.pdf"), &bytes);
            let read = |args: &[&str]| {
                output("pdftotext", args, &path, &["-"])
                    .map(|out| String::from_utf8(out).unwrap().replace('\u{c}', ""))
            };
            if let Some(text) = read(&["-raw"]) {
                assert_eq!(lines(&text), expected, "{what}: pdftotext -raw");
            }
            // Without -raw, poppler may take wide word spaces for columns,
            // whose words it gives one below the other.
            if let Some(text) = read(&[]) {
                let mut found: Vec<&str> = text.split_whitespace().collect();
                let mut all = words.repeat(SIZES.len());
                found.sort_unstable();
                all.sort_unstable();
                assert_eq!(found, all, "{what}: pdftotext");
            }
            output("qpdf", &["--check"], &path, &[]);
        }
    }
}

/// Lines with their size and spacing in em: Tailwind's `tracking-widest`,
/// `tracking-wider` and `tracking-tight`.
const LINES: [(&str, f32, f32); 6] = [
    ("INVOICE", 12.0, 0.1),
    ("INVOICE", 30.0, 0.1),
    ("BILLED TO THE CUSTOMER", 11.0, 0.1),
    ("AVATAR TOTAL", 14.0, 0.05),
    ("Affluent offices, 30 days", 14.0, 0.05),
    ("Set tighter than usual", 14.0, -0.025),
];

fn tracked(b: &mut SceneBuilder<'_>) {
    for (i, (text, size, spacing)) in LINES.iter().enumerate() {
        let glyphs = spaced(text, *size, *spacing * *size, true);
        draw(b, text, *size, (30.0, 60.0 + 50.0 * i as f64), &glyphs);
    }
}

#[test]
fn lines_for_pdfjs() {
    let bytes = one_page(tracked);
    let ours = TextExtractor::new(&open(&bytes)).page_text(0).unwrap();
    let expected = LINES.map(|(text, ..)| text);
    assert_eq!(lines(&ours), expected);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("acceptance");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("letter-spacing.pdf"), &bytes).unwrap();
    let text = format!("ltr text\n{}\n", expected.join("\n"));
    std::fs::write(dir.join("letter-spacing.txt"), text).unwrap();
}

/// The page has the pixels it has with each glyph placed by itself.
#[test]
fn nothing_moves() {
    let runs: Vec<(f32, Run)> = LINES
        .iter()
        .map(|(text, size, spacing)| (*size, spaced(text, *size, *spacing * *size, true)))
        .collect();
    let apart = one_page(|b| {
        for (i, (size, glyphs)) in runs.iter().enumerate() {
            for g in &glyphs.0 {
                let ink = Paint::hex(0x111111ff);
                let mut one = TextRun::new(FontRef(0), *size, &ink, std::slice::from_ref(g));
                one.transform = Affine::translate(Vec2::new(30.0, 60.0 + 50.0 * i as f64));
                b.draw_text_run(&one).unwrap();
            }
        }
    });
    let render = |bytes: &[u8], name: &str| {
        let args = ["-r", "144", "-singlefile"];
        output("pdftoppm", &args, &file(name, bytes), &[])
    };
    if let (Some(a), Some(b)) = (
        render(&one_page(tracked), "letter-spacing-together.pdf"),
        render(&apart, "letter-spacing-apart.pdf"),
    ) {
        assert_eq!(a.len(), b.len());
        // Poppler draws a glyph at quarters of a pixel, and rounding may
        // fall on the other side of one.
        let differ = a
            .iter()
            .zip(&b)
            .filter(|(a, b)| a.abs_diff(**b) > 96)
            .count();
        assert!(differ * 5000 < a.len(), "{differ} of {} differ", a.len());
    }
}

/// Only letter spacing is wrapped: not kerning, not the spaces of justified
/// text, and not a word that has no gaps in it.
#[test]
fn what_is_not_letter_spacing_is_as_it_was() {
    let replaced = |text: &str, glyphs: &Run| {
        replacements(&open(&one_page(|b| {
            draw(b, text, 20.0, (30.0, 60.0), glyphs);
        })))
    };
    let none: [&str; 0] = [];
    // AV alone is one kerned pair: as even as spacing would be.
    for text in ["AV", "AVATAR", "To Wa Yo AVATAR", "office", "PLAIN"] {
        for kerned in [false, true] {
            assert_eq!(
                replaced(text, &spaced(text, 20.0, 0.0, kerned)),
                none,
                "{text}"
            );
        }
    }
    for text in ["AV", "AVATAR"] {
        for kerned in [false, true] {
            assert_eq!(replaced(text, &spaced(text, 20.0, 1.0, kerned)), [text]);
        }
    }
    // Justified: the words move apart. With letter spacing too, they are
    // still letter-spaced.
    for (spacing, words) in [(0.0, &[][..]), (2.0, &["TWO", "WORDS"][..])] {
        let mut glyphs = spaced("TWO WORDS", 20.0, spacing, true);
        for g in &mut glyphs.0[4..] {
            g.x += 7.0;
        }
        assert_eq!(replaced("TWO WORDS", &glyphs), words);
    }
    // Uneven inside a word is not spacing.
    let mut uneven = spaced("UNEVEN", 20.0, 2.0, true);
    uneven.0[3].x += 0.5;
    assert_eq!(replaced("UNEVEN", &uneven), none);
    // One letter to a word: spaces are all there is between them.
    assert_eq!(replaced("A B C", &spaced("A B C", 20.0, 2.0, true)), none);
    assert_eq!(replaced("A BC", &spaced("A BC", 20.0, 2.0, true)), ["BC"]);
}

/// A run that says its letter spacing is taken at its word: what shaping
/// would find, or could not, does not matter.
#[test]
fn a_run_that_says_its_spacing_is_believed() {
    let replaced = |text: &str, glyphs: &Run, spacing: Option<f32>| {
        let ink = Paint::hex(0x111111ff);
        replacements(&open(&one_page(|b| {
            let mut run = run(text, 20.0, (30.0, 60.0), glyphs, &ink);
            run.letter_spacing = spacing;
            b.draw_text_run(&run).unwrap();
        })))
    };
    let none: [&str; 0] = [];
    let even = spaced("TWO WORDS", 20.0, 2.0, true);
    let words = ["TWO", "WORDS"];
    assert_eq!(replaced("TWO WORDS", &even, None), words);
    assert_eq!(replaced("TWO WORDS", &even, Some(2.0)), words);
    assert_eq!(replaced("TWO WORDS", &even, Some(-0.5)), words);
    // Said to be something else that moves the glyphs: tracking in the font.
    assert_eq!(replaced("TWO WORDS", &even, Some(0.0)), none);
    // Where shaping cannot tell: steps that are not even, and glyphs the
    // font does not give for the text, as small capitals are.
    let mut uneven = spaced("UNEVEN", 20.0, 2.0, true);
    uneven.0[3].x += 0.5;
    let others = spaced("CAPS", 20.0, 2.0, true);
    for (text, glyphs) in [("UNEVEN", &uneven), ("caps", &others)] {
        assert_eq!(replaced(text, glyphs, None), none, "{text}");
        assert_eq!(replaced(text, glyphs, Some(0.0)), none, "{text}");
        assert_eq!(replaced(text, glyphs, Some(2.0)), [text]);
    }
    // One letter has no gap in it.
    let letters = spaced("A B C", 20.0, 2.0, true);
    assert_eq!(replaced("A B C", &letters, Some(2.0)), none);
    // Right-to-left text stays letter by letter.
    let (glyphs, mut clusters) = spaced("ABCD", 20.0, 2.0, false);
    clusters.iter_mut().for_each(|c| *c *= 2);
    clusters.reverse();
    let hebrew = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    assert_eq!(replaced(hebrew, &(glyphs, clusters), Some(2.0)), none);
}

/// Poppler reads a replacement of several letters backwards in right-to-left
/// text, so there it is letter by letter, as without spacing.
#[test]
fn right_to_left_text_is_as_it_was() {
    let word = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    let (glyphs, mut clusters) = spaced("ABCD", 20.0, 2.0, false);
    clusters.iter_mut().for_each(|c| *c *= 2);
    clusters.reverse();
    let bytes = one_page(|b| draw(b, word, 20.0, (30.0, 60.0), &(glyphs, clusters)));
    assert!(replacements(&open(&bytes)).is_empty());
    let ours = TextExtractor::new(&open(&bytes)).page_text(0).unwrap();
    assert_eq!(lines(&ours), [word]);
    let path = file("letter-spacing-rtl.pdf", &bytes);
    if let Some(out) = output("pdftotext", &[], &path, &["-"]) {
        let text = String::from_utf8(out).unwrap();
        let letters: String = text.chars().filter(|c| c.is_alphabetic()).collect();
        assert_eq!(letters, word);
    }
}

/// In a tagged document the spans are inside the content of its elements:
/// each still has its own, in order, and the text is read once.
fn structured(b: &mut SceneBuilder<'_>) {
    tagged(b, tag("H1", "title"), |b| {
        draw(
            b,
            "INVOICE",
            24.0,
            (30.0, 60.0),
            &spaced("INVOICE", 24.0, 2.4, true),
        );
    });
    tagged(b, tag("P", "text"), |b| {
        for (i, text) in ["BILLED TO AVATAR", "AMOUNT DUE"].into_iter().enumerate() {
            let glyphs = spaced(text, 11.0, 1.1, true);
            draw(b, text, 11.0, (30.0, 100.0 + 20.0 * i as f64), &glyphs);
        }
        let plain = spaced("Paid AVATAR", 11.0, 0.0, true);
        draw(b, "Paid AVATAR", 11.0, (30.0, 140.0), &plain);
    });
}

#[test]
fn spans_nest_in_the_structure() {
    let mut w = writer(|w| w.set_ua_profile(UaProfile::Ua1).unwrap());
    page(&mut w, structured).unwrap();
    let bytes = save(w);
    write("ua1", "pass-letter-spacing.pdf", &bytes);
    let doc = open(&bytes);
    // What opens and closes, with how deep: each span is in an element's
    // content, which has a number of its own.
    let mut depth = 0;
    let mut found = Vec::new();
    for line in content(&doc).lines() {
        if line.ends_with("BDC") || line.ends_with("BMC") {
            let span = line.contains("/ActualText");
            assert_eq!(depth, usize::from(span), "{line}");
            assert_ne!(line.contains("/MCID"), span, "{line}");
            found.push(if span { "span" } else { "element" });
            depth += 1;
        } else if line.ends_with("EMC") {
            depth -= 1;
        }
    }
    assert_eq!(depth, 0);
    assert_eq!(
        found,
        [
            "element", "span", "element", "span", "span", "span", "span", "span"
        ]
    );
    let expected = ["INVOICE", "BILLED TO AVATAR", "AMOUNT DUE", "Paid AVATAR"];
    let ours = TextExtractor::new(&doc).page_text(0).unwrap();
    assert_eq!(lines(&ours), expected);
    let path = file("letter-spacing-tagged.pdf", &bytes);
    if let Some(out) = output("pdftotext", &["-raw"], &path, &["-"]) {
        let text = String::from_utf8(out).unwrap().replace('\u{c}', "");
        assert_eq!(lines(&text), expected);
    }
    // Not `pdfinfo -struct-text`: poppler takes the end of any marked content
    // inside an element's for the end of the element's (D66).
}

#[test]
fn every_pdfa_profile_takes_it() {
    for (profile, name) in [
        (PdfA::A1b, "1b"),
        (PdfA::A1a, "1a"),
        (PdfA::A2b, "2b"),
        (PdfA::A2u, "2u"),
        (PdfA::A2a, "2a"),
        (PdfA::A3b, "3b"),
        (PdfA::A3u, "3u"),
        (PdfA::A3a, "3a"),
    ] {
        let mut w = writer(|w| w.set_pdfa_profile(profile).unwrap());
        page(&mut w, structured).unwrap();
        let bytes = w
            .finish()
            .unwrap()
            .save(&SaveOptions::for_pdfa(profile))
            .unwrap();
        write(name, "pass-letter-spacing.pdf", &bytes);
    }
}
