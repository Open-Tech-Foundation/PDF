//! Open arbitrary bytes and extract the text of every page: interpreter,
//! fonts, CMaps and layout. The property is that nothing panics.
//!
//! An input reaches the target if a page of it has words. Of those that are no
//! file, a quarter are the content of a page and half the tables of a composite
//! font, as damage to a file often costs it its text. So is a file
//! left without pages.
#![no_main]

use libfuzzer_sys::fuzz_target;
use otf_pdf_doc::Document;
use otf_pdf_fuzz::{composite, page, pdf, record};
use otf_pdf_syntax::{Limits, OpenOptions};
use otf_pdf_text::TextExtractor;

fuzz_target!(|data: &[u8]| {
    let options = OpenOptions {
        limits: Limits {
            max_decoded_size: 1 << 22,
            max_object_size: 1 << 20,
            max_pages: 100,
            ..Limits::default()
        },
        ..OpenOptions::default()
    };
    let file = match data {
        _ if data.starts_with(b"%PDF-") => pdf(data),
        [kind, rest @ ..] if kind % 4 == 1 => page(rest),
        [kind, rest @ ..] if kind % 4 > 1 => composite(rest),
        _ => pdf(data),
    };
    // A file too damaged to have pages is a font's tables instead.
    let opened = Document::open(file, options.clone())
        .ok()
        .filter(|doc| doc.page_count().is_ok_and(|n| n > 0));
    let Some(doc) = opened.or_else(|| Document::open(composite(data), options).ok()) else {
        return record(false);
    };
    let ex = TextExtractor::new(&doc);
    let mut read = false;
    for i in 0..doc.page_count().unwrap_or(0).min(20) {
        if let Ok(page) = ex.page(i) {
            read |= !page.words().is_empty();
        }
    }
    record(read);
});
