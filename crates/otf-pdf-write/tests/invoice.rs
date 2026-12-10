//! The invoice example, end to end: one A4 page built from a scene, checked
//! through `qpdf`, read back with our extractor and poppler, with its link
//! annotations, bookmark and metadata inspected.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

#[allow(dead_code)] // the example's `main` is not used here
#[path = "../examples/invoice.rs"]
mod invoice;

use std::process::Command;

use otf_pdf_doc::Document;
use otf_pdf_syntax::{Dict, Object, OpenOptions};
use otf_pdf_text::TextExtractor;

const MM: f64 = 72.0 / 25.4;

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

fn page_text(doc: &Document) -> String {
    TextExtractor::new(doc).page(0).unwrap().text()
}

fn links(doc: &Document) -> Vec<Dict> {
    let page = &doc.pages().unwrap()[0];
    let Some(annots) = page.dict.get(b"Annots") else {
        return Vec::new();
    };
    let Object::Array(annots) = doc.store().resolve(annots) else {
        panic!("Annots is not an array");
    };
    annots
        .iter()
        .map(|a| doc.store().resolve_dict(a).unwrap())
        .collect()
}

fn reals(o: &Object) -> Vec<f64> {
    let Object::Array(a) = o else {
        panic!("not an array: {o:?}");
    };
    a.iter()
        .map(|v| match v {
            Object::Real(r) => *r,
            Object::Int(i) => *i as f64,
            other => panic!("not a number: {other:?}"),
        })
        .collect()
}

/// `pdftotext`, when it is installed.
fn pdftotext(bytes: &[u8]) -> Option<String> {
    let dir = std::env::temp_dir().join("otf-pdf-write-tests");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("invoice.pdf");
    std::fs::write(&path, bytes).ok()?;
    let out = Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output()
        .ok()?;
    assert!(out.status.success(), "pdftotext failed");
    Some(String::from_utf8(out.stdout).unwrap())
}

/// `qpdf --check`, when it is installed.
fn qpdf(bytes: &[u8]) {
    let dir = std::env::temp_dir().join("otf-pdf-write-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("invoice-qpdf.pdf");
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

#[test]
fn money_formats_pence_exactly() {
    for (cents, expected) in [
        (0, "\u{a3}0.00"),
        (5, "\u{a3}0.05"),
        (99, "\u{a3}0.99"),
        (100, "\u{a3}1.00"),
        (1_234_567, "\u{a3}12,345.67"),
        (100_000_000, "\u{a3}1,000,000.00"),
        (-62_700, "-\u{a3}627.00"),
        (-1, "-\u{a3}0.01"),
    ] {
        assert_eq!(invoice::money(cents), expected, "{cents}");
    }
}

#[test]
fn totals_add_up() {
    let lines: i64 = invoice::ITEMS.iter().map(|item| item.amount).sum();
    assert_eq!(lines, invoice::SUBTOTAL);
    for item in &invoice::ITEMS {
        assert_eq!(
            item.amount,
            item.unit * quantity(item.qty),
            "{}",
            item.description
        );
        assert_eq!(item.vat, 20);
    }
    // Five percent, rounded to the nearest penny.
    assert_eq!(invoice::SUBTOTAL - invoice::NET, invoice::DISCOUNT);
    assert_eq!(invoice::SUBTOTAL * 5 / 100, invoice::DISCOUNT);
    assert_eq!(invoice::NET + invoice::VAT, invoice::TOTAL);
    assert_eq!(invoice::NET * 20 / 100, invoice::VAT);
    assert_eq!(invoice::TOTAL - invoice::PAID, invoice::BALANCE);
    assert_eq!(invoice::money(invoice::BALANCE), "\u{a3}12,295.60");
}

/// The numeric part of a quantity such as `"32 h"` or `"500"`.
fn quantity(qty: &str) -> i64 {
    qty.split_whitespace().next().unwrap().parse().unwrap()
}

#[test]
fn one_a4_page_with_the_printed_text() {
    let bytes = invoice::build().unwrap();
    qpdf(&bytes);
    let doc = open(&bytes);
    assert_eq!(doc.page_count().unwrap(), 1);
    let page = &doc.pages().unwrap()[0];
    assert!((page.media_box.urx - 210.0 * MM).abs() < 0.01);
    assert!((page.media_box.ury - 297.0 * MM).abs() < 0.01);

    let text = page_text(&doc);
    for expected in [
        "Northwind Design Co.",
        "INVOICE",
        invoice::INVOICE_NO,
        "Acme Publishing Ltd.",
        "Jordan Lee",
        "Brand identity system",
        "Print production, 500 brochures",
        "Subtotal",
        "Discount (5%)",
        "VAT (20%)",
        "TOTAL",
        "Balance due",
        "\u{a3}14,295.60",
        "\u{a3}12,295.60",
        "Payable by 9 Jan 2027",
        "Thank you for your business.",
        "Page 1 of 1",
    ] {
        assert!(
            text.contains(expected),
            "{expected:?} missing from {text:?}"
        );
    }

    // Every line total appears exactly where the table puts it.
    for item in &invoice::ITEMS {
        assert!(
            text.contains(&invoice::money(item.amount)),
            "{} missing",
            item.description
        );
    }

    if let Some(poppler) = pdftotext(&bytes) {
        for expected in [
            "Northwind Design Co.",
            invoice::INVOICE_NO,
            "Acme Publishing Ltd.",
            "\u{a3}12,295.60",
        ] {
            assert!(
                poppler.contains(expected),
                "{expected:?} missing from poppler"
            );
        }
    }
}

#[test]
fn links_cover_their_areas() {
    let bytes = invoice::build().unwrap();
    let doc = open(&bytes);
    let found = links(&doc);
    assert_eq!(found.len(), 2);

    let targets: Vec<String> = found
        .iter()
        .map(|link| {
            let action = doc.store().resolve_dict(link.get(b"A").unwrap()).unwrap();
            assert_eq!(action.get(b"S"), Some(&Object::Name("URI".into())));
            let Object::String(uri) = action.get(b"URI").unwrap() else {
                panic!("no URI");
            };
            String::from_utf8(uri.bytes.clone()).unwrap()
        })
        .collect();
    assert_eq!(
        targets,
        ["mailto:hello@northwind.studio", "https://northwind.studio"]
    );

    let expected = [
        [38.0, (297.0 - 34.0), 110.0, (297.0 - 29.5)],
        [38.0, (297.0 - 40.0), 110.0, (297.0 - 35.5)],
    ];
    for (link, expected) in found.iter().zip(expected) {
        let rect = reals(link.get(b"Rect").unwrap());
        for (actual, expected) in rect.iter().zip(expected.map(|v| v * MM)) {
            assert!(
                (actual - expected).abs() < 1e-6,
                "{rect:?} is not {expected:?}"
            );
        }
        assert_eq!(link.get(b"Subtype"), Some(&Object::Name("Link".into())));
    }
}

#[test]
fn bookmark_and_metadata_name_the_invoice() {
    let bytes = invoice::build().unwrap();
    let doc = open(&bytes);
    let outline = doc.outlines().unwrap();
    assert_eq!(outline.len(), 1);
    assert_eq!(outline[0].title, format!("Invoice {}", invoice::INVOICE_NO));

    let info = doc.info();
    assert_eq!(info.title.as_deref(), Some("Invoice INV-2026-0042"));
    assert_eq!(info.author.as_deref(), Some("Northwind Design Co."));
    assert_eq!(
        info.subject.as_deref(),
        Some("Invoice for Acme Publishing Ltd.")
    );
}

#[test]
fn rebuilds_byte_for_byte() {
    let first = invoice::build().unwrap();
    let second = invoice::build().unwrap();
    assert_eq!(first, second);
}
