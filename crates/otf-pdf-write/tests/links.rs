//! Links and bookmarks end to end: added in scene units, written when the
//! document is finished, saved, reopened and read back.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::{Dict, Name, Object, OpenOptions};
use otf_pdf_write::geom::{Point, Rect, Size};
use otf_pdf_write::scene::{Scene, SceneUnit};
use otf_pdf_write::{Bookmark, Error, PdfWriter, Target};

/// A writer with `n` blank A4 pages in millimetres.
fn writer(n: usize) -> PdfWriter {
    let mut w = PdfWriter::new();
    for _ in 0..n {
        let scene = Scene::with_unit(SceneUnit::Millimeter);
        w.add_scene(&scene, Size::new(210.0, 297.0)).unwrap();
    }
    w
}

fn roundtrip(w: PdfWriter) -> Document {
    let bytes = w.finish().unwrap().save(&SaveOptions::default()).unwrap();
    Document::open(bytes, OpenOptions::default()).unwrap()
}

/// The link annotations of page `index`.
fn links(doc: &Document, index: usize) -> Vec<Dict> {
    let page = &doc.pages().unwrap()[index];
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

const MM: f64 = 72.0 / 25.4;

#[test]
fn a_uri_link_covers_its_area() {
    let mut w = writer(1);
    // 20 mm in, 10 mm down from the top, 50 × 8 mm.
    w.add_link(
        0,
        Rect::new(20.0, 10.0, 70.0, 18.0),
        Target::uri("https://example.com/நன்றி?q=a b"),
    )
    .unwrap();
    let doc = roundtrip(w);
    let found = links(&doc, 0);
    assert_eq!(found.len(), 1);
    let link = &found[0];
    assert_eq!(
        link.get(b"Subtype"),
        Some(&Object::Name(Name::from("Link")))
    );
    let rect = reals(link.get(b"Rect").unwrap());
    let expected = [
        20.0 * MM,
        (297.0 - 18.0) * MM,
        70.0 * MM,
        (297.0 - 10.0) * MM,
    ];
    for (r, e) in rect.iter().zip(expected) {
        assert!((r - e).abs() < 1e-6, "{rect:?}");
    }
    let action = doc.store().resolve_dict(link.get(b"A").unwrap()).unwrap();
    assert_eq!(action.get(b"S"), Some(&Object::Name(Name::from("URI"))));
    let Some(Object::String(uri)) = action.get(b"URI") else {
        panic!("no URI");
    };
    assert!(uri.bytes.is_ascii());
    assert!(uri.bytes.starts_with(b"https://example.com/%E0%AE"));
    assert!(uri.bytes.ends_with(b"?q=a%20b"));
}

#[test]
fn a_page_link_goes_to_its_point() {
    let mut w = writer(2);
    w.add_link(
        0,
        Rect::new(0.0, 0.0, 10.0, 10.0),
        Target::page_at(1, Point::new(0.0, 100.0)),
    )
    .unwrap();
    w.add_link(1, Rect::new(0.0, 0.0, 10.0, 10.0), Target::page(0))
        .unwrap();
    let doc = roundtrip(w);
    let pages = doc.pages().unwrap();
    let to_second = &links(&doc, 0)[0];
    let Some(Object::Array(dest)) = to_second.get(b"Dest") else {
        panic!("no destination");
    };
    assert_eq!(dest[0], Object::Ref(pages[1].id.unwrap()));
    assert_eq!(dest[1], Object::Name(Name::from("XYZ")));
    assert!((reals(&Object::Array(dest[2..4].to_vec()))[1] - 197.0 * MM).abs() < 1e-6);
    assert_eq!(dest[4], Object::Null);
    let back = &links(&doc, 1)[0];
    let Some(Object::Array(dest)) = back.get(b"Dest") else {
        panic!("no destination");
    };
    assert_eq!(dest[0], Object::Ref(pages[0].id.unwrap()));
    assert_eq!(dest[1], Object::Name(Name::from("Fit")));
}

#[test]
fn bookmarks_nest_and_go_to_their_pages() {
    let mut w = writer(3);
    w.set_bookmarks(vec![
        Bookmark::new("Cover", Target::page(0)),
        Bookmark::new(
            "Chapter 1 — தொடக்கம்",
            Target::page_at(1, Point::new(0.0, 0.0)),
        )
        .with_children(vec![
            Bookmark::new("1.1", Target::page_at(1, Point::new(0.0, 150.0))),
            Bookmark::new("1.2", Target::page(2)),
        ]),
        Bookmark::new("Website", Target::uri("https://example.com")),
    ]);
    let doc = roundtrip(w);
    let pages = doc.pages().unwrap();
    let outline = doc.outlines().unwrap();
    let titles: Vec<&str> = outline.iter().map(|o| o.title.as_str()).collect();
    assert_eq!(titles, ["Cover", "Chapter 1 — தொடக்கம்", "Website"]);
    let chapter = &outline[1];
    assert!(chapter.open);
    assert_eq!(chapter.children.len(), 2);
    let Some(Object::Array(dest)) = &chapter.children[1].dest else {
        panic!("no destination");
    };
    assert_eq!(dest[0], Object::Ref(pages[2].id.unwrap()));
    let web = &outline[2];
    assert!(web.dest.is_none());
    assert!(web.action.is_some());
}

#[test]
fn bookmarks_may_name_pages_added_later() {
    let mut w = writer(0);
    w.set_bookmarks(vec![Bookmark::new("Last", Target::page(1))]);
    let scene = Scene::with_unit(SceneUnit::Point);
    w.add_scene(&scene, Size::new(100.0, 100.0)).unwrap();
    w.add_scene(&scene, Size::new(100.0, 100.0)).unwrap();
    let doc = roundtrip(w);
    assert_eq!(doc.outlines().unwrap().len(), 1);
}

#[test]
fn refusals() {
    // A link on a page not added yet.
    let mut w = writer(1);
    let area = Rect::new(0.0, 0.0, 10.0, 10.0);
    assert!(matches!(
        w.add_link(1, area, Target::page(0)),
        Err(Error::InvalidPage(1))
    ));
    // An empty or non-finite area.
    assert!(matches!(
        w.add_link(0, Rect::new(5.0, 5.0, 5.0, 10.0), Target::page(0)),
        Err(Error::InvalidLink(_))
    ));
    assert!(matches!(
        w.add_link(0, Rect::new(0.0, 0.0, f64::INFINITY, 1.0), Target::page(0)),
        Err(Error::InvalidLink(_))
    ));
    // A target page that never comes.
    w.add_link(0, area, Target::page(4)).unwrap();
    assert!(matches!(w.finish(), Err(Error::InvalidPage(4))));
    let mut w = writer(1);
    w.set_bookmarks(vec![Bookmark::new("Nowhere", Target::page(2))]);
    assert!(matches!(w.finish(), Err(Error::InvalidPage(2))));
}

#[test]
fn links_are_deterministic() {
    let build = || {
        let mut w = writer(2);
        w.add_link(0, Rect::new(0.0, 0.0, 10.0, 10.0), Target::page(1))
            .unwrap();
        w.set_bookmarks(vec![Bookmark::new("Two", Target::page(1))]);
        w.finish().unwrap().save(&SaveOptions::default()).unwrap()
    };
    assert_eq!(build(), build());
}
