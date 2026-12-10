//! The showcase example, end to end: the two banner pages, their text in
//! Latin, Arabic and Tamil, their spot colours, bookmarks and metadata,
//! checked by `qpdf` when it is installed.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

#[allow(dead_code)] // the example's `main` is not used here
#[path = "../examples/showcase.rs"]
mod showcase;

use std::process::Command;

use otf_pdf_doc::Document;
use otf_pdf_syntax::{Object, OpenOptions};
use otf_pdf_text::TextExtractor;

const MM: f64 = 72.0 / 25.4;

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

fn page_text(doc: &Document, index: usize) -> String {
    TextExtractor::new(doc).page(index).unwrap().text()
}

/// `qpdf --check`, when it is installed.
fn qpdf(bytes: &[u8]) {
    let dir = std::env::temp_dir().join("otf-pdf-write-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("showcase-qpdf.pdf");
    std::fs::write(&path, bytes).unwrap();
    let Ok(out) = Command::new("qpdf").arg("--check").arg(&path).output() else {
        return;
    };
    assert!(
        out.status.success(),
        "qpdf --check failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The separations named in the page's `/ColorSpace` resources.
fn separations(doc: &Document, index: usize) -> Vec<String> {
    let page = &doc.pages().unwrap()[index];
    let Some(resources) = page.dict.get(b"Resources") else {
        return Vec::new();
    };
    let resources = doc.store().resolve_dict(resources).unwrap();
    let Some(spaces) = resources.get(b"ColorSpace") else {
        return Vec::new();
    };
    let spaces = doc.store().resolve_dict(spaces).unwrap();
    let mut names = Vec::new();
    for (_, space) in spaces.iter() {
        let Object::Array(space) = doc.store().resolve(space) else {
            continue;
        };
        if space.first() == Some(&Object::Name("Separation".into()))
            && let Some(Object::Name(name)) = space.get(1)
        {
            names.push(String::from_utf8_lossy(name.as_bytes()).into_owned());
        }
    }
    names.sort();
    names
}

#[test]
fn two_pages_at_their_designed_sizes() {
    let bytes = showcase::build().unwrap();
    qpdf(&bytes);
    let doc = open(&bytes);
    assert_eq!(doc.page_count().unwrap(), 2);

    let pages = doc.pages().unwrap();
    assert!((pages[0].media_box.urx - 210.0 * MM).abs() < 0.01);
    assert!((pages[0].media_box.ury - 148.0 * MM).abs() < 0.01);
    assert!((pages[1].media_box.urx - 148.0 * MM).abs() < 0.01);
    assert!((pages[1].media_box.ury - 80.0 * MM).abs() < 0.01);
}

#[test]
fn certificate_text_in_three_scripts() {
    let bytes = showcase::build().unwrap();
    let doc = open(&bytes);
    let text = page_text(&doc, 0);
    for expected in [
        "OPEN TECH FOUNDATION",
        "CERTIFICATE OF ACHIEVEMENT",
        "Sample Name",
        "Programme Director",
        "December 2026",
        "2026",
    ] {
        assert!(
            text.contains(expected),
            "{expected:?} missing from {text:?}"
        );
    }
    for expected in [showcase::NAME_ARABIC, showcase::NAME_TAMIL] {
        assert!(
            text.contains(expected),
            "{expected:?} missing from {text:?}"
        );
    }
}

#[test]
fn ticket_text_is_searchable() {
    let bytes = showcase::build().unwrap();
    let doc = open(&bytes);
    let text = page_text(&doc, 1);
    for expected in [
        "OTF SUMMIT 2026",
        "ADMIT ONE",
        "Typography \u{b7} Print \u{b7} PDF",
        "18 JUNE 2026 \u{b7} 09:00",
        "Haus der Kulturen, Berlin",
        "GATE",
        "ROW 7 \u{b7} SEAT 12",
        "NO. 0042",
        "OTF26",
    ] {
        assert!(
            text.contains(expected),
            "{expected:?} missing from {text:?}"
        );
    }
}

#[test]
fn spot_colours_are_named_separations() {
    let bytes = showcase::build().unwrap();
    let doc = open(&bytes);
    let certificate = separations(&doc, 0);
    assert!(
        certificate.iter().any(|name| name == "PANTONE 871 C"),
        "{certificate:?}"
    );
    // One registration is one separation, however many tints use it.
    assert_eq!(
        certificate
            .iter()
            .filter(|name| *name == "PANTONE 871 C")
            .count(),
        1,
        "{certificate:?}"
    );

    let ticket = separations(&doc, 1);
    assert!(
        ticket.iter().any(|name| name == "PANTONE 178 C"),
        "{ticket:?}"
    );
}

#[test]
fn bookmarks_and_metadata() {
    let bytes = showcase::build().unwrap();
    let doc = open(&bytes);

    let outline = doc.outlines().unwrap();
    let titles: Vec<&str> = outline.iter().map(|o| o.title.as_str()).collect();
    assert_eq!(titles, ["Certificate", "Event ticket"]);

    let info = doc.info();
    assert_eq!(
        info.title.as_deref(),
        Some("otf-pdf showcase: certificate and event ticket")
    );
    assert_eq!(info.author.as_deref(), Some("otf-pdf example"));
}

#[test]
fn rebuilds_byte_for_byte() {
    assert_eq!(showcase::build().unwrap(), showcase::build().unwrap());
}
