//! The world_text example, end to end: eleven scripts from full system
//! fonts, reopened and read back with otf-pdf (and poppler, when installed).
//! Skipped when the system fonts the example needs are not installed.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

#[allow(dead_code)] // the example's `main` is not used here
#[path = "../examples/world_text.rs"]
mod world_text;

use std::collections::HashMap;
use std::process::Command;

use otf_fonts::{Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::Document;
use otf_pdf_syntax::{Dict, Object, OpenOptions};
use otf_pdf_text::TextExtractor;

const SYSTEM_FONTS: &[&str] = &[
    "/usr/share/fonts/truetype/noto/NotoSansDevanagari-Regular.ttf",
    "/usr/share/fonts/truetype/vlgothic/VL-Gothic-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansThai-Regular.ttf",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    "/usr/share/fonts/truetype/noto/NotoSansHebrew-Regular.ttf",
];

fn available() -> bool {
    SYSTEM_FONTS
        .iter()
        .all(|path| std::path::Path::new(path).exists())
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// Letters and digits in order; punctuation and layout are ignored.
fn letters(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Whether `page` contains at least the letters and digits of `sample`, in
/// any order. Extracted right-to-left text comes back reordered and split by
/// nearby Latin labels, so exact order is not a fair check for those lines.
fn contains_letters(page: &str, sample: &str) -> bool {
    let mut counts: HashMap<char, usize> = HashMap::new();
    for c in page.chars().filter(|c| c.is_alphanumeric()) {
        *counts.entry(c).or_default() += 1;
    }
    for c in sample.chars().filter(|c| c.is_alphanumeric()) {
        match counts.get_mut(&c) {
            Some(count) if *count > 0 => *count -= 1,
            _ => return false,
        }
    }
    true
}

fn type0_fonts(doc: &Document) -> Vec<Dict> {
    doc.store()
        .object_ids()
        .into_iter()
        .filter_map(|id| match &*doc.store().get(id).unwrap() {
            Object::Dict(dict) if dict.get(b"Subtype") == Some(&Object::Name("Type0".into())) => {
                Some(dict.clone())
            }
            _ => None,
        })
        .collect()
}

fn pdftotext(bytes: &[u8]) -> Option<String> {
    let dir = std::env::temp_dir().join("otf-pdf-write-world-text");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("world-text.pdf");
    std::fs::write(&path, bytes).ok()?;
    let out = Command::new("pdftotext")
        .args(["-enc", "UTF-8"])
        .arg(&path)
        .arg("-")
        .output()
        .ok()?;
    assert!(out.status.success(), "pdftotext failed");
    Some(String::from_utf8(out.stdout).unwrap())
}

/// Every left-to-right sample drawn on `page`.
const WORLD_SAMPLES: &[&str] = &[
    world_text::ENGLISH,
    world_text::GREEK,
    world_text::RUSSIAN,
    world_text::HEBREW,
    world_text::HINDI,
    world_text::TAMIL_TEXT,
    world_text::THAI,
    world_text::ARABIC_TEXT,
];

const CJK_SAMPLES: &[&str] = &[
    world_text::KOREAN,
    world_text::JAPANESE_TEXT,
    world_text::CHINESE,
];

#[test]
fn every_script_extracts_back() {
    if !available() {
        eprintln!("skipping: full system fonts are not installed");
        return;
    }
    let bytes = world_text::build().unwrap();
    let doc = open(&bytes);
    assert_eq!(doc.page_count().unwrap(), 5);

    let ex = TextExtractor::new(&doc);
    let page = |i| ex.page(i).unwrap().text();

    // Page 1 has one line per non-CJK script.
    let world = page(0);
    for expected in WORLD_SAMPLES {
        assert!(contains_letters(&world, expected), "{expected:?} missing");
    }

    // Page 2 has the CJK scripts.
    let cjk = page(1);
    for expected in CJK_SAMPLES {
        assert!(contains_letters(&cjk, expected), "{expected:?} missing");
    }

    // Page 3 lays every script out in one call.
    let mixed = page(2);
    for expected in WORLD_SAMPLES.iter().chain(CJK_SAMPLES) {
        assert!(contains_letters(&mixed, expected), "{expected:?} lost");
    }

    // Page 4 has long right-to-left invoice lines.
    let rtl = page(3);
    assert!(contains_letters(&rtl, world_text::ARABIC_INVOICE));
    assert!(contains_letters(&rtl, world_text::HEBREW_INVOICE));

    // Page 5 has the variable font at four weights.
    assert_eq!(page(4).matches("Hamburgefonstiv").count(), 4);
}

#[test]
fn fonts_are_subset_type0_faces() {
    if !available() {
        eprintln!("skipping: full system fonts are not installed");
        return;
    }
    let bytes = world_text::build().unwrap();
    let doc = open(&bytes);
    let fonts = type0_fonts(&doc);
    // Latin, Tamil, Arabic, Devanagari, Japanese, Thai, Han, Hebrew, and
    // four variable faces.
    assert_eq!(fonts.len(), 12);
    for font in &fonts {
        assert!(font.get(b"ToUnicode").is_some());
    }
}

#[test]
fn poppler_reads_the_same_text() {
    if !available() {
        eprintln!("skipping: full system fonts are not installed");
        return;
    }
    let bytes = world_text::build().unwrap();
    let Some(text) = pdftotext(&bytes) else {
        return;
    };
    let pages: Vec<&str> = text.split('\u{c}').collect();
    assert!(pages.len() >= 5, "{} pages of text", pages.len());

    // Left-to-right scripts keep their order through poppler.
    let first = letters(pages[0]);
    for expected in [
        world_text::ENGLISH,
        world_text::GREEK,
        world_text::RUSSIAN,
        world_text::HINDI,
        world_text::TAMIL_TEXT,
        world_text::THAI,
    ] {
        assert!(
            first.contains(&letters(expected)),
            "{expected:?} missing from poppler's text"
        );
    }

    // Every script survives poppler, in whatever order it emits.
    for expected in WORLD_SAMPLES {
        assert!(
            contains_letters(pages[0], expected),
            "{expected:?} missing from poppler's first page"
        );
    }
    for expected in CJK_SAMPLES {
        assert!(
            contains_letters(pages[1], expected),
            "{expected:?} missing from poppler's CJK page"
        );
    }

    // The mixed page keeps the letters of every script, in any order.
    let expected = format!(
        "Mixed Fallback {} {} {} {} {} {} {} {} {} {} {}",
        world_text::ENGLISH,
        world_text::GREEK,
        world_text::RUSSIAN,
        world_text::HEBREW,
        world_text::HINDI,
        world_text::TAMIL_TEXT,
        world_text::THAI,
        world_text::ARABIC_TEXT,
        world_text::KOREAN,
        world_text::JAPANESE_TEXT,
        world_text::CHINESE
    );
    assert!(
        contains_letters(pages[2], &expected),
        "the mixed paragraph lost or changed text"
    );

    // Right-to-left invoice lines.
    for expected in [world_text::HEBREW_INVOICE, world_text::ARABIC_INVOICE] {
        assert!(
            contains_letters(pages[3], expected),
            "{expected:?} missing from poppler's RTL page"
        );
    }

    assert_eq!(pages[4].matches("Hamburgefonstiv").count(), 4);
}

#[test]
fn an_uncovered_script_is_reported() {
    let latin = Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).unwrap();
    let shaper = Shaper::new(&latin, &Variations::new()).unwrap();
    let text = "Hello 😀";
    let laid = layout(&[shaper], text, &LayoutOptions::new(12.0)).unwrap();
    let missing: String = laid
        .missing
        .iter()
        .flat_map(|range| text[range.clone()].chars())
        .collect();
    assert_eq!(missing, "😀");
}

#[test]
fn output_is_deterministic() {
    if !available() {
        eprintln!("skipping: full system fonts are not installed");
        return;
    }
    assert_eq!(world_text::build().unwrap(), world_text::build().unwrap());
}
