//! Extraction through the public API on small built files: limits surface as
//! errors, and a shared font cache carries across extractors.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use otf_pdf_doc::Document;
use otf_pdf_font::FontCache;
use otf_pdf_syntax::{Error, LimitKind, Limits, OpenOptions};
use otf_pdf_text::TextExtractor;

/// Two pages drawing "Hello" in Helvetica (object 5, shared). Page 1's
/// content is unfiltered; page 2's is ASCIIHex-encoded, so only it counts
/// against `max_decoded_size`.
fn two_pages() -> Vec<u8> {
    let content = "BT /F1 12 Tf 10 10 Td (Hello) Tj ET";
    let hex: String = content
        .bytes()
        .map(|b| format!("{b:02X}"))
        .chain([">".to_owned()])
        .collect();
    let page = |n: u32, contents: u32| {
        format!(
            "{n} 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 50] \
             /Contents {contents} 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n"
        )
    };
    let mut out = String::from(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >> endobj\n",
    );
    out.push_str(&page(3, 6));
    out.push_str(&page(4, 7));
    out.push_str("5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n");
    out.push_str(&format!(
        "6 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n",
        content.len()
    ));
    out.push_str(&format!(
        "7 0 obj << /Filter /ASCIIHexDecode /Length {} >> stream\n{hex}\nendstream endobj\n",
        hex.len()
    ));
    out.into_bytes()
}

fn open(max_decoded_size: u64) -> Document {
    let options = OpenOptions {
        limits: Limits {
            max_decoded_size,
            ..Limits::default()
        },
        ..OpenOptions::default()
    };
    Document::open(two_pages(), options).unwrap()
}

#[test]
fn both_pages_read_within_limits() {
    let doc = open(1 << 20);
    let ex = TextExtractor::new(&doc);
    assert_eq!(ex.page_text(0).unwrap(), "Hello\n");
    assert_eq!(ex.page_text(1).unwrap(), "Hello\n");
    assert_eq!(ex.text().unwrap(), "Hello\n\x0cHello\n\x0c");
}

#[test]
fn page_over_a_limit_is_an_error_not_empty_text() {
    let doc = open(8);
    let ex = TextExtractor::new(&doc);
    // The unfiltered page is unaffected.
    assert_eq!(ex.page_text(0).unwrap(), "Hello\n");
    assert_eq!(ex.page_text(1), Err(Error::Limit(LimitKind::DecodedSize)));
    assert_eq!(ex.page(1), Err(Error::Limit(LimitKind::DecodedSize)));
    // The whole-document text stops too, rather than dropping the page.
    assert_eq!(ex.text(), Err(Error::Limit(LimitKind::DecodedSize)));
}

#[test]
fn font_cache_is_shared_across_extractors() {
    let doc = open(1 << 20);
    let fonts = FontCache::new();
    // Separate calls, as a host answering one page per request makes them.
    let first = TextExtractor::with_fonts(&doc, fonts.clone())
        .page_text(0)
        .unwrap();
    assert_eq!(fonts.len(), 1);
    let ex = TextExtractor::with_fonts(&doc, fonts.clone());
    assert_eq!(ex.page_text(1).unwrap(), first);
    // Page 2 uses the same font object: nothing new was loaded.
    assert_eq!(fonts.len(), 1);
    assert_eq!(ex.fonts().len(), 1);
    // `new` keeps its own cache, separate from the shared one.
    let own = TextExtractor::new(&doc);
    assert!(own.fonts().is_empty());
    own.page_text(0).unwrap();
    assert_eq!(own.fonts().len(), 1);
}

#[test]
fn rewritten_page_content_drops_text_end_to_end() {
    use otf_pdf_content::{page_content, parse_content, write_content};
    use otf_pdf_doc::SaveOptions;
    use otf_pdf_syntax::{Object, PdfString};

    let mut doc = open(1 << 20);
    let page = doc.pages().unwrap()[0].clone();
    let content = page_content(doc.store(), &page).unwrap();
    let mut ops = parse_content(&content, doc.store().limits()).unwrap();
    // Replace the shown string, as a redaction or sanitizer pass would.
    for op in &mut ops {
        if op.operator == b"Tj" {
            op.operands = vec![Object::String(PdfString::literal("Bye"))];
        }
    }
    doc.set_page_content(0, write_content(&ops).unwrap())
        .unwrap();
    let saved = doc.save(&SaveOptions::default()).unwrap();
    let again = Document::open(saved, OpenOptions::default()).unwrap();
    let ex = TextExtractor::new(&again);
    assert_eq!(ex.page_text(0).unwrap(), "Bye\n");
    // The other page, sharing the font, is untouched.
    assert_eq!(ex.page_text(1).unwrap(), "Hello\n");
}

/// One page drawing `content` with Helvetica whose `A` has no advance (a
/// stand-in for a combining mark) and whose other capitals are 600 wide.
fn page_with(content: &str) -> Document {
    let widths: String = (b'A'..=b'Z')
        .map(|c| if c == b'A' { "0 " } else { "600 " })
        .collect();
    let pdf = format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 50] \
         /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n\
         4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
         5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
         /FirstChar 65 /LastChar 90 /Widths [{widths}] >> endobj\n",
        content.len()
    );
    Document::open(pdf.into_bytes(), OpenOptions::default()).unwrap()
}

#[test]
fn a_mark_drawn_first_in_actual_text_keeps_the_line_whole() {
    // Q, then a span whose first glyph is a raised zero-width mark (A)
    // before its base (B), then Z: one line, read as written.
    let doc = page_with(
        "BT /F1 12 Tf 10 20 Td (Q) Tj \
         /Span << /ActualText (xy) >> BDC 1 0 0 1 17.2 23 Tm (A) Tj \
         1 0 0 1 17.2 20 Tm (B) Tj EMC (Z) Tj ET",
    );
    let page = TextExtractor::new(&doc).page(0).unwrap();
    assert_eq!(page.lines.len(), 1, "{page:?}");
    assert_eq!(page.lines[0].text, "QxyZ");
}

#[test]
fn a_span_of_marks_alone_is_still_read() {
    let doc = page_with("BT /F1 12 Tf 10 20 Td /Span << /ActualText (m) >> BDC (AA) Tj EMC ET");
    assert_eq!(TextExtractor::new(&doc).page_text(0).unwrap(), "m\n");
}

#[test]
fn an_empty_actual_text_stands_for_nothing() {
    // Zero-width glyphs inside (marks): no text, and the word stays whole.
    let doc = page_with(
        "BT /F1 12 Tf 10 20 Td (QB) Tj /Span << /ActualText () >> BDC (AA) Tj EMC (Z) Tj ET",
    );
    let page = TextExtractor::new(&doc).page(0).unwrap();
    assert_eq!(page.text(), "QBZ\n");
    assert_eq!(page.words().len(), 1);
    // Wide glyphs inside leave a gap, read as a space like any other.
    let doc = page_with(
        "BT /F1 12 Tf 10 20 Td (QB) Tj /Span << /ActualText () >> BDC (CD) Tj EMC (Z) Tj ET",
    );
    assert_eq!(TextExtractor::new(&doc).page_text(0).unwrap(), "QB Z\n");
}
