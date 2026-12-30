//! Small files whose fonts have tables made to be slow to look up (D65).
//! Extraction has to take time in proportion to the file, and to refuse, not
//! cut short, what goes over a limit.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use otf_pdf_doc::Document;
use otf_pdf_syntax::{Error, LimitKind, Limits, OpenOptions, Result};
use otf_pdf_text::TextExtractor;

/// Entries in each table, and characters shown: enough for reading the table
/// for each character to take minutes.
const ENTRIES: u32 = 50_000;
const SHOWN: usize = 50_000;

/// What a file's composite font has; what is empty is left out.
#[derive(Default)]
struct Font {
    encoding: String,
    to_unicode: String,
    /// More of the CIDFont's dictionary.
    descendant: String,
    /// The hexadecimal string shown.
    shown: String,
    /// Whether the font is written in the page's resources, not as an
    /// object, and is chosen this many times.
    direct: usize,
}

impl Font {
    fn file(&self) -> Vec<u8> {
        let encoding = if self.encoding.is_empty() {
            "/Identity-H"
        } else {
            "6 0 R"
        };
        let dict = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /A /Encoding {encoding} \
             /ToUnicode 8 0 R /DescendantFonts [7 0 R] >>"
        );
        let font = if self.direct > 0 { &dict } else { "5 0 R" };
        let chosen = "/F1 9 Tf ".repeat(self.direct.max(1));
        let content = format!("BT {chosen}<{}> Tj ET", self.shown);
        let stream = |s: &str| format!("<< /Length {} >> stream\n{s}\nendstream", s.len());
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents 4 0 R \
                 /Resources << /Font << /F1 {font} >> >> >>"
            ),
            stream(&content),
            dict.clone(),
            stream(&self.encoding),
            format!(
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /A {} >>",
                self.descendant
            ),
            stream(&self.to_unicode),
        ];
        let mut out = String::from("%PDF-1.7\n");
        for (i, object) in objects.iter().enumerate() {
            writeln!(out, "{} 0 obj {object} endobj", i + 1).unwrap();
        }
        out.push_str("trailer << /Size 9 /Root 1 0 R >>\n");
        out.into_bytes()
    }

    fn text(&self, limits: Limits) -> Result<String> {
        let options = OpenOptions {
            limits,
            ..OpenOptions::default()
        };
        let doc = Document::open(self.file(), options)?;
        TextExtractor::new(&doc).page_text(0)
    }

    /// The text, which has to be there in well under a second even without
    /// optimisation and with other tests running.
    fn quick_text(&self) -> String {
        let file = self.file();
        let start = Instant::now();
        let doc = Document::open(file, OpenOptions::default()).unwrap();
        let text = TextExtractor::new(&doc).page_text(0).unwrap();
        let took = start.elapsed();
        assert!(took < Duration::from_millis(900), "took {took:?}");
        text
    }
}

/// A CMap section with a line for each number.
fn section(kind: &str, numbers: impl Iterator<Item = u32>, line: impl Fn(u32) -> String) -> String {
    let lines: String = numbers.map(line).collect();
    format!("1 begin{kind}\n{lines}end{kind}\n")
}

const TWO_BYTES: &str = "1 begincodespacerange <0000> <ffff> endcodespacerange\n";

/// The file this was found with, smaller: a code space of single codes of
/// three bytes, and a string of bytes that begin none.
#[test]
fn a_code_space_of_many_ranges() {
    let font = Font {
        encoding: section("codespacerange", 1..ENTRIES, |i| {
            format!("<{:06x}> <{:06x}>\n", i * 2, i * 2)
        }),
        shown: "ff".repeat(SHOWN),
        ..Font::default()
    };
    font.quick_text();
}

#[test]
fn to_unicode_of_many_entries() {
    // The code shown is the first, so the last to be found from the back.
    for (kind, line) in [
        (
            "bfchar",
            (|i| format!("<{i:04x}> <0041>\n")) as fn(u32) -> String,
        ),
        ("bfrange", |i| format!("<{i:04x}> <{i:04x}> <0041>\n")),
        ("bfrange", |i| format!("<{i:04x}> <{i:04x}> [<0041>]\n")),
    ] {
        let font = Font {
            to_unicode: format!("{TWO_BYTES}{}", section(kind, 1..ENTRIES, line)),
            shown: "0001".repeat(SHOWN / 2),
            ..Font::default()
        };
        let text = font.quick_text();
        assert_eq!(text.matches('A').count(), SHOWN / 2, "{kind}");
    }
}

/// Ranges one inside the other: a table that cuts each at every other would
/// be the square of the file.
#[test]
fn ranges_within_ranges() {
    let font = Font {
        to_unicode: section("bfrange", 0..ENTRIES / 2, |i| {
            format!("<{i:08x}> <{:08x}> <0041>\n", u32::MAX - i)
        }),
        encoding: format!(
            "{TWO_BYTES}{}",
            section("cidrange", 0..ENTRIES / 2, |i| {
                format!("<{i:08x}> <{:08x}> 0\n", u32::MAX - i)
            })
        ),
        shown: "0000".repeat(SHOWN / 4),
        ..Font::default()
    };
    assert_eq!(font.quick_text().matches('A').count(), SHOWN / 4);
}

#[test]
fn cids_and_widths_of_many_entries() {
    let widths: String = (1..ENTRIES).map(|i| format!("{i} {i} 500 ")).collect();
    let font = Font {
        encoding: format!(
            "{TWO_BYTES}{}",
            section("cidchar", 1..ENTRIES, |i| format!("<{i:04x}> {i}\n"))
        ),
        to_unicode: "1 beginbfchar <0001> <0041> endbfchar".to_owned(),
        descendant: format!("/W [{widths}]"),
        shown: "0001".repeat(SHOWN / 4),
        ..Font::default()
    };
    assert_eq!(font.quick_text().matches('A').count(), SHOWN / 4);
}

/// A font that is no object of its own has no number to be kept under.
#[test]
fn a_direct_font_chosen_many_times() {
    let font = Font {
        to_unicode: section("bfchar", 1..ENTRIES / 2, |i| format!("<{i:04x}> <0041>\n")),
        shown: "0001".to_owned(),
        direct: 20_000,
        ..Font::default()
    };
    assert_eq!(font.quick_text(), "A\n");
}

#[test]
fn going_over_a_limit_is_an_error() {
    let over = |font: &Font, limits: Limits, kind| {
        assert_eq!(font.text(limits), Err(Error::Limit(kind)));
        assert!(font.text(Limits::default()).is_ok(), "{kind}");
    };
    let few = |max_font_entries| Limits {
        max_font_entries,
        ..Limits::default()
    };
    let shown = || "0001".to_owned();
    // As the ToUnicode CMap, as the encoding, and as widths.
    let entries = section("bfchar", 1..12, |i| format!("<{i:04x}> <0041>\n"));
    let to_unicode = Font {
        to_unicode: entries.clone(),
        shown: shown(),
        ..Font::default()
    };
    over(&to_unicode, few(10), LimitKind::FontEntries);
    assert_eq!(to_unicode.text(few(11)).unwrap(), "A\n");
    let encoding = Font {
        encoding: format!("{TWO_BYTES}{entries}"),
        shown: shown(),
        ..Font::default()
    };
    over(&encoding, few(11), LimitKind::FontEntries);
    for table in [
        "/W [1 [1 2 3 4 5 6]]",
        "/W2 [1 [1 2 3 4 5 6 7 8 9 1 2 3 4 5 6]]",
    ] {
        let widths = Font {
            descendant: table.to_owned(),
            shown: shown(),
            ..Font::default()
        };
        over(&widths, few(4), LimitKind::FontEntries);
    }
    let blocks = Font {
        encoding: section("codespacerange", 1..12, |i| {
            format!("<{i:02x}40> <{:02x}fc>\n", i + 1)
        }),
        shown: shown(),
        ..Font::default()
    };
    let limits = Limits {
        max_code_space_blocks: 10,
        ..Limits::default()
    };
    over(&blocks, limits, LimitKind::CodeSpaceBlocks);
    let long = Font {
        to_unicode: format!("1 beginbfchar <0001> <{}> endbfchar", "0041".repeat(6)),
        shown: shown(),
        ..Font::default()
    };
    let limits = Limits {
        max_code_text: 10,
        ..Limits::default()
    };
    over(&long, limits, LimitKind::CodeText);
}
