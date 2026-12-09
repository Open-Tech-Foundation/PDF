//! Page boxes end to end: set in scene units, written in PDF space, read
//! back through our document reader and poppler's `pdfinfo -box`, and
//! checked by `qpdf --check` when they are installed.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::process::Command;

use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::{Object, OpenOptions};
use otf_pdf_write::geom::{Rect, Size};
use otf_pdf_write::scene::{Scene, SceneUnit};
use otf_pdf_write::{Error, PageBoxes, PdfWriter};

const MM: f64 = 72.0 / 25.4;

/// A blank A4 page with 3 mm bleed: 216 × 303 mm.
fn writer() -> PdfWriter {
    let mut w = PdfWriter::new();
    w.add_scene(
        &Scene::with_unit(SceneUnit::Millimeter),
        Size::new(216.0, 303.0),
    )
    .unwrap();
    w
}

fn save(w: PdfWriter) -> Vec<u8> {
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

fn numbers(o: Option<&Object>) -> Vec<f64> {
    let Some(Object::Array(a)) = o else {
        panic!("not an array: {o:?}");
    };
    a.iter()
        .map(|v| match v {
            Object::Real(r) => *r,
            Object::Int(i) => *i as f64,
            other => panic!("{other:?}"),
        })
        .collect()
}

fn close(actual: &[f64], expected: &[f64]) -> bool {
    actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|(a, e)| (a - e).abs() < 0.01)
}

#[test]
fn print_boxes_are_written_in_points() {
    let mut w = writer();
    // A4 trimmed out of the 3 mm bleed, a crop at the bleed, and art
    // inset 20 mm from the trim.
    let boxes = PageBoxes::for_print(Rect::new(3.0, 3.0, 213.0, 300.0), 3.0)
        .crop(Rect::new(0.0, 0.0, 216.0, 303.0))
        .art(Rect::new(23.0, 23.0, 193.0, 280.0));
    w.set_page_boxes(0, boxes).unwrap();
    let bytes = save(w);

    let doc = Document::open(bytes.clone(), OpenOptions::default()).unwrap();
    let page = &doc.pages().unwrap()[0];
    let pts = |r: [f64; 4]| r.map(|v| v * MM);
    // y up in PDF space: a box `top` mm from the top starts at
    // (303 - bottom) mm.
    let trim = pts([3.0, 3.0, 213.0, 300.0]);
    let art = pts([23.0, 23.0, 193.0, 280.0]);
    let whole = pts([0.0, 0.0, 216.0, 303.0]);
    assert!(close(&numbers(page.dict.get(b"TrimBox")), &trim));
    assert!(close(&numbers(page.dict.get(b"BleedBox")), &whole));
    assert!(close(&numbers(page.dict.get(b"CropBox")), &whole));
    assert!(close(&numbers(page.dict.get(b"ArtBox")), &art));
    assert!(close(
        &[
            page.crop_box.llx,
            page.crop_box.lly,
            page.crop_box.urx,
            page.crop_box.ury
        ],
        &whole
    ));

    let dir = std::env::temp_dir().join("otf-pdf-write-boxes");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("print.pdf");
    std::fs::write(&path, &bytes).unwrap();
    if let Ok(out) = Command::new("pdfinfo").arg("-box").arg(&path).output() {
        let info = String::from_utf8_lossy(&out.stdout);
        let read = |name: &str| -> Vec<f64> {
            let line = info
                .lines()
                .find(|l| l.starts_with(name))
                .unwrap_or_else(|| panic!("no {name} in\n{info}"));
            line.split_whitespace()
                .skip(1)
                .map(|v| v.parse().unwrap())
                .collect()
        };
        assert!(close(&read("TrimBox:"), &trim), "{info}");
        assert!(close(&read("ArtBox:"), &art), "{info}");
        assert!(close(&read("BleedBox:"), &whole), "{info}");
    }
    if let Ok(out) = Command::new("qpdf").arg("--check").arg(&path).output() {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

#[test]
fn an_off_centre_trim_box_keeps_its_place() {
    // A box 10 mm from the left and 50 mm from the top, 40 × 20 mm.
    let mut w = writer();
    w.set_page_boxes(0, PageBoxes::new().trim(Rect::new(10.0, 50.0, 50.0, 70.0)))
        .unwrap();
    let doc = Document::open(save(w), OpenOptions::default()).unwrap();
    let page = &doc.pages().unwrap()[0];
    let expected = [10.0, 303.0 - 70.0, 50.0, 303.0 - 50.0].map(|v| v * MM);
    assert!(close(&numbers(page.dict.get(b"TrimBox")), &expected));
    for key in [&b"CropBox"[..], b"BleedBox", b"ArtBox"] {
        assert!(page.dict.get(key).is_none(), "unset boxes are left out");
    }
}

#[test]
fn boxes_are_replaced_and_refused() {
    let mut w = writer();
    let inside = PageBoxes::new().trim(Rect::new(3.0, 3.0, 213.0, 300.0));
    assert!(matches!(
        w.set_page_boxes(1, inside),
        Err(Error::InvalidPage(1))
    ));
    assert!(matches!(
        w.set_page_boxes(
            0,
            PageBoxes::new().bleed(Rect::new(-1.0, 0.0, 216.0, 303.0))
        ),
        Err(Error::InvalidPageBox("bleed", _))
    ));
    // A refused set leaves the earlier boxes; a later one replaces them.
    w.set_page_boxes(0, inside).unwrap();
    assert!(
        w.set_page_boxes(0, PageBoxes::new().trim(Rect::new(0.0, 0.0, 300.0, 1.0)))
            .is_err()
    );
    w.set_page_boxes(0, PageBoxes::new().art(Rect::new(10.0, 10.0, 20.0, 20.0)))
        .unwrap();
    let doc = Document::open(save(w), OpenOptions::default()).unwrap();
    let page = &doc.pages().unwrap()[0];
    assert!(page.dict.get(b"TrimBox").is_none());
    assert!(page.dict.get(b"ArtBox").is_some());
}
