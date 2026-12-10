//! The multilingual example, end to end: seven scripts, font fallback,
//! right-to-left text and a variable font, reopened and read back with
//! otf-pdf (and poppler, when installed).
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

#[allow(dead_code)] // the example's `main` is not used here
#[path = "../examples/multilingual.rs"]
mod multilingual;

use std::process::Command;

use otf_fonts::{Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::Document;
use otf_pdf_syntax::{Dict, Object, OpenOptions};
use otf_pdf_text::TextExtractor;

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// Letters and digits in order: punctuation and line breaks are layout, and
/// poppler places punctuation next to numbers by rules of its own in a
/// right-to-left line.
fn letters(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Every Type0 font in the file.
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

fn base_font(dict: &Dict) -> String {
    let Some(Object::Name(name)) = dict.get(b"BaseFont") else {
        panic!("Type0 font without BaseFont");
    };
    String::from_utf8_lossy(name.as_bytes()).into_owned()
}

/// The same letters and digits, ignoring order: poppler may emit the
/// segments of a right-to-left line in visual order.
fn same_letters(a: &str, b: &str) -> bool {
    let mut a: Vec<char> = letters(a).chars().collect();
    let mut b: Vec<char> = letters(b).chars().collect();
    a.sort_unstable();
    b.sort_unstable();
    a == b
}

/// The first line of `page` that contains Arabic letters.
fn arabic_line(page: &str) -> &str {
    page.lines()
        .find(|line| line.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c)))
        .unwrap_or("")
}

fn pdftotext(bytes: &[u8]) -> Option<String> {
    let dir = std::env::temp_dir().join("otf-pdf-write-multilingual");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("multilingual.pdf");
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

#[test]
fn every_script_extracts_back() {
    let bytes = multilingual::build().unwrap();
    let doc = open(&bytes);
    assert_eq!(doc.page_count().unwrap(), 4);

    let ex = TextExtractor::new(&doc);
    let page = |i| ex.page(i).unwrap().text();

    // Page 1: each sample line, in its own script and font.
    let specimen = letters(&page(0));
    for expected in [
        multilingual::ENGLISH,
        multilingual::GREEK,
        multilingual::RUSSIAN,
        multilingual::HINDI,
        multilingual::TAMIL_TEXT,
        multilingual::ARABIC_TEXT,
        multilingual::JAPANESE_TEXT,
    ] {
        let needle = letters(expected);
        assert!(specimen.contains(&needle), "{expected:?} missing");
    }

    // Page 2: fallback inside one layout call, across wrapped lines.
    let mixed = letters(&page(1));
    for needle in [
        letters(multilingual::MIXED),
        letters(multilingual::MIXED_LONG),
    ] {
        assert!(mixed.contains(&needle), "mixed paragraph lost text");
    }

    // Page 3: right-to-left, read back in logical order.
    let rtl = letters(&page(2));
    assert!(rtl.contains(&letters(multilingual::ARABIC_INVOICE)));
    assert!(rtl.contains(&letters(multilingual::ARABIC_MIXED)));

    // Page 4: the variable font at four weights.
    assert_eq!(page(3).matches("Hamburgefonstiv").count(), 4);
}

#[test]
fn fonts_are_subset_type0_faces() {
    let bytes = multilingual::build().unwrap();
    let doc = open(&bytes);
    let fonts = type0_fonts(&doc);
    // Latin, Tamil, Arabic, Devanagari, Japanese, and four variable faces.
    assert_eq!(fonts.len(), 9);
    for font in &fonts {
        assert!(font.get(b"ToUnicode").is_some(), "{}", base_font(font));
    }
    // The variable page draws four instances: wght 400 is the face's
    // default position and keeps its plain name; the moved positions are
    // named. The bundled Latin face shares that plain name, hence two.
    let names: Vec<String> = fonts.iter().map(base_font).collect();
    let plain = names
        .iter()
        .filter(|name| name.ends_with("+NotoSans-Regular"))
        .count();
    assert_eq!(plain, 2, "{names:?}");
    for weight in [200, 700, 900] {
        let needle = format!("_wght{weight}");
        assert!(
            names.iter().any(|name| name.contains(&needle)),
            "no face for {needle}: {names:?}"
        );
    }
}

#[test]
fn poppler_reads_the_same_text() {
    let bytes = multilingual::build().unwrap();
    let Some(text) = pdftotext(&bytes) else {
        return;
    };
    let pages: Vec<&str> = text.split('\u{c}').collect();
    assert!(pages.len() >= 4, "{} pages of text", pages.len());
    for (index, expected) in [
        (0, multilingual::HINDI),
        (0, multilingual::TAMIL_TEXT),
        (0, multilingual::JAPANESE_TEXT),
        (1, multilingual::MIXED),
        (1, multilingual::MIXED_LONG),
        (2, multilingual::ARABIC_MIXED),
    ] {
        assert!(
            letters(pages[index]).contains(&letters(expected)),
            "page {index}: {expected:?} missing from poppler's text"
        );
    }
    // Pure right-to-left lines: the same letters, in poppler's own order.
    for (index, expected) in [
        (0, multilingual::ARABIC_TEXT),
        (2, multilingual::ARABIC_INVOICE),
    ] {
        assert!(
            same_letters(arabic_line(pages[index]), expected),
            "page {index}: {expected:?} missing from poppler's text"
        );
    }
    assert_eq!(pages[3].matches("Hamburgefonstiv").count(), 4);
}

#[test]
fn an_uncovered_script_is_reported() {
    // No bundled or corpus font has Thai, so layout names the text rather
    // than silently drawing nothing.
    let latin = Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).unwrap();
    let shaper = Shaper::new(&latin, &Variations::new()).unwrap();
    let laid = layout(&[shaper], "สวัสดี", &LayoutOptions::new(12.0)).unwrap();
    let missing: String = laid
        .missing
        .iter()
        .flat_map(|range| "สวัสดี"[range.clone()].chars())
        .collect();
    assert_eq!(missing, "สวัสดี");
}

#[test]
fn output_is_deterministic() {
    assert_eq!(
        multilingual::build().unwrap(),
        multilingual::build().unwrap()
    );
}
