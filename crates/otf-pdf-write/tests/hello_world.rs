//! The hello_world example, end to end: built through the same code the
//! example runs, saved, reopened, and read back with otf-pdf itself.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

#[allow(dead_code)] // the example's `main` is not used here
#[path = "../examples/hello_world.rs"]
mod hello_world;

use otf_pdf_doc::Document;
use otf_pdf_syntax::{Object, OpenOptions};
use otf_pdf_text::TextExtractor;

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// Link annotations on page `index`.
fn links(doc: &Document, index: usize) -> usize {
    let pages = doc.pages().unwrap();
    let Some(annots) = pages[index].dict.get(b"Annots") else {
        return 0;
    };
    let Object::Array(annots) = doc.store().resolve(annots) else {
        panic!("Annots is not an array");
    };
    annots.len()
}

/// Image XObjects on page `index`.
fn images(doc: &Document, index: usize) -> usize {
    let pages = doc.pages().unwrap();
    let Some(resources) = pages[index].resources.clone() else {
        return 0;
    };
    let Some(xobjects) = resources.get(b"XObject") else {
        return 0;
    };
    let xobjects = doc.store().resolve_dict(xobjects).unwrap();
    xobjects
        .iter()
        .filter(|(_, object)| {
            matches!(doc.store().resolve(object),
                Object::Stream(s)
                    if s.dict.get(b"Subtype") == Some(&Object::Name("Image".into())))
        })
        .count()
}

/// Decoded content stream of page `index`.
fn content(doc: &Document, index: usize) -> String {
    let pages = doc.pages().unwrap();
    let Object::Stream(stream) = doc
        .store()
        .resolve(pages[index].dict.get(b"Contents").unwrap())
    else {
        panic!("no content stream");
    };
    String::from_utf8_lossy(&doc.store().decode_stream(&stream).unwrap().data).into_owned()
}

#[test]
fn three_pages_with_text_image_links_and_bookmarks() {
    let bytes = hello_world::build().unwrap();
    let doc = open(&bytes);

    assert_eq!(doc.page_count().unwrap(), 3);

    let text = TextExtractor::new(&doc).text().unwrap();
    for expected in ["Hello, World!", "Page Two", "The End"] {
        assert!(
            text.contains(expected),
            "{expected:?} missing from {text:?}"
        );
    }

    // The cover carries the generated image and draws it; the other pages
    // have no `Do` operator. (Resources are shared, so the image object is
    // visible from every page even when only one page paints it.)
    assert_eq!(images(&doc, 0), 1);
    assert!(content(&doc, 0).contains("Do"), "{}", content(&doc, 0));
    assert!(!content(&doc, 1).contains("Do"));
    assert!(!content(&doc, 2).contains("Do"));

    // Cover: website + next page. Page two: back + forward. Page three: back.
    assert_eq!(links(&doc, 0), 2);
    assert_eq!(links(&doc, 1), 2);
    assert_eq!(links(&doc, 2), 1);

    let outline = doc.outlines().unwrap();
    let titles: Vec<&str> = outline.iter().map(|o| o.title.as_str()).collect();
    assert_eq!(titles, ["Hello", "Reading", "Open Tech Foundation"]);
    assert_eq!(outline[1].children.len(), 2);
    let children: Vec<&str> = outline[1]
        .children
        .iter()
        .map(|o| o.title.as_str())
        .collect();
    assert_eq!(children, ["Page two", "The end"]);
    assert!(
        outline[2].action.is_some(),
        "the website bookmark is a link"
    );

    assert_eq!(doc.info().title.as_deref(), Some("Hello, World!"));
}

#[test]
fn output_is_deterministic() {
    assert_eq!(hello_world::build().unwrap(), hello_world::build().unwrap());
}
