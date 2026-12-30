//! The typography example, end to end: alignment and justification, OpenType
//! features, leading, truncation, tabs and right-to-left paragraphs.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

#[allow(dead_code)] // the example's `main` is not used here
#[path = "../examples/typography.rs"]
mod typography;

use std::collections::HashMap;
use std::process::Command;

use otf_fonts::{
    Align, Direction, Feature, Font, Layout, LayoutOptions, LineHeight, OverflowWrap, Shaper, Tag,
    Variations, layout,
};
use otf_pdf_doc::Document;
use otf_pdf_syntax::OpenOptions;
use otf_pdf_text::TextExtractor;

/// Bundled Noto Sans.
fn latin() -> Font {
    Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).unwrap()
}

/// A corpus font by file name.
fn corpus(name: &str) -> Font {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/fonts")
        .join(name);
    Font::from_bytes(std::fs::read(path).unwrap().into(), 0).unwrap()
}

fn shapers(stack: &[&Font]) -> Vec<Shaper> {
    stack
        .iter()
        .map(|font| Shaper::new(font, &Variations::new()).unwrap())
        .collect()
}

fn laid(text: &str, stack: &[&Font], options: &LayoutOptions) -> Layout {
    layout(&shapers(stack), text, options).unwrap()
}

fn with_feature(size: f32, tag: &[u8; 4], value: u32) -> LayoutOptions {
    let mut options = LayoutOptions::new(size);
    options
        .shape
        .features
        .push(Feature::new(Tag::new(tag), value));
    options
}

fn glyph_ids(laid: &Layout) -> Vec<u32> {
    laid.lines
        .iter()
        .flat_map(|line| &line.runs)
        .flat_map(|run| run.glyphs.iter().map(|glyph| glyph.id.0))
        .collect()
}

/// Whether `page` contains at least the letters and digits of `sample`, in
/// any order: right-to-left lines come back reordered and split by labels.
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

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

fn pages(bytes: &[u8]) -> Vec<String> {
    let doc = open(bytes);
    let ex = TextExtractor::new(&doc);
    (0..doc.page_count().unwrap())
        .map(|i| ex.page(i).unwrap().text())
        .collect()
}

#[test]
fn four_pages_extract_back() {
    let bytes = typography::build().unwrap();
    let doc = open(&bytes);
    assert_eq!(doc.page_count().unwrap(), 4);
    let pages = pages(&bytes);

    // Page 1: the paragraph five times, once per alignment.
    let first = &pages[0];
    assert_eq!(
        first
            .matches("Typography is the craft of arranging type so that written")
            .count(),
        5
    );
    for name in ["Start", "Center", "Right", "Justify", "End"] {
        assert!(
            first.lines().any(|line| line.trim() == name),
            "{name} label missing"
        );
    }

    // Page 2: features change the drawing, not the extracted text.
    let features = &pages[1];
    for sample in [
        "office ffi fl",
        "AVATAR To Wa Yo",
        "Small Caps 123",
        "0123456789",
        "1/2 3/4 5/8",
    ] {
        assert_eq!(
            features.matches(sample).count(),
            2,
            "{sample:?} missing from the off/on row"
        );
    }

    // Page 3: the paragraph is cut at three lines and marked with an ellipsis.
    let truncated = &pages[2];
    assert!(truncated.contains('…'), "the ellipsis is missing");
    assert!(
        !truncated.contains("overflowed into the margin"),
        "text after the cut was drawn"
    );
    assert!(truncated.contains("truncated: true"));

    // Page 4: tabs extract as tabs, and both Arabic lines come back.
    let rtl = &pages[3];
    assert!(rtl.contains("Name\tAda Lovelace"));
    assert!(rtl.contains("Born\t1815"));
    assert!(rtl.contains("Field\tMathematics"));
    assert!(contains_letters(rtl, typography::ARABIC_PARAGRAPH));
    assert!(contains_letters(rtl, typography::ARABIC_MIXED));
}

#[test]
fn features_have_visible_effects() {
    let latin = latin();
    for (tag, name, sample) in typography::FEATURES {
        let off = with_feature(7.0, tag, 0);
        let on = with_feature(7.0, tag, 1);
        let a = laid(sample, &[&latin], &off);
        let b = laid(sample, &[&latin], &on);
        let glyphs_differ = glyph_ids(&a) != glyph_ids(&b);
        let width_a = a.lines.first().map_or(0.0, |line| line.width);
        let width_b = b.lines.first().map_or(0.0, |line| line.width);
        let advances_differ = (width_a - width_b).abs() > 0.001;
        assert!(
            glyphs_differ || advances_differ,
            "{name} ({tag:?}) had no effect: the font may not support it"
        );
    }
}

#[test]
fn justification_fills_the_measure_and_other_alignments_hold() {
    let latin = latin();

    let mut justify = LayoutOptions::new(5.0)
        .width(150.0)
        .align(Align::Justify)
        .line_height(LineHeight::Fixed(6.4));
    justify.overflow_wrap = OverflowWrap::Normal;
    let block = laid(typography::PARAGRAPH, &[&latin], &justify);
    assert!(block.lines.len() >= 3);
    for line in &block.lines[..block.lines.len() - 1] {
        assert!(
            (line.width - 150.0).abs() < 0.05,
            "a justified line is {} mm wide, not 150",
            line.width
        );
    }
    assert!(block.lines.last().unwrap().width <= 150.0 + 0.05);

    let right = LayoutOptions::new(5.0).width(150.0).align(Align::Right);
    for line in &laid(typography::PARAGRAPH, &[&latin], &right).lines {
        assert!(
            (line.x + line.width - 150.0).abs() < 0.05,
            "a right-aligned line ends at {} mm, not 150",
            line.x + line.width
        );
    }

    let center = LayoutOptions::new(5.0).width(150.0).align(Align::Center);
    for line in &laid(typography::PARAGRAPH, &[&latin], &center).lines {
        let expected = (150.0 - line.width) / 2.0;
        assert!(
            (line.x - expected).abs() < 0.05,
            "a centred line starts at {} mm, not {}",
            line.x,
            expected
        );
    }
}

#[test]
fn truncation_keeps_three_lines_and_marks_the_cut() {
    let latin = latin();
    let options = LayoutOptions::new(4.6)
        .width(150.0)
        .line_height(LineHeight::Fixed(6.4))
        .max_lines(3, "…");
    let block = laid(typography::LONG_PARAGRAPH, &[&latin], &options);

    assert!(block.truncated);
    assert_eq!(block.lines.len(), 3);
    let last = block.lines.last().unwrap();
    assert!(last.ellipsis);
    assert!(last.content.end < typography::LONG_PARAGRAPH.len());
    assert!(block.width <= 150.0 + 0.05);
}

#[test]
fn tabs_land_on_the_same_stop() {
    let latin = latin();
    let mut options = LayoutOptions::new(6.0);
    options.tab_size = 20.0;
    let block = laid(typography::TABLE, &[&latin], &options);
    assert_eq!(block.lines.len(), 3);

    let mut starts = Vec::new();
    for line in &block.lines {
        let glyphs: Vec<_> = line.runs.iter().flat_map(|run| &run.glyphs).collect();
        let tab = glyphs
            .iter()
            .position(|glyph| {
                typography::TABLE
                    .get(glyph.cluster as usize..)
                    .and_then(|rest| rest.chars().next())
                    == Some('\t')
            })
            .expect("the line has no tab");
        let next = glyphs.get(tab + 1).expect("a tab ends its line");
        starts.push(next.x);
    }

    let first = starts[0];
    assert!(first > 0.0);
    for start in &starts {
        assert!((start - first).abs() < 0.01, "tab stops differ: {starts:?}");
    }
}

#[test]
fn right_to_left_lines_are_laid_right_aligned() {
    let latin = latin();
    let arabic = corpus("NotoSansArabic-Regular.ttf");

    let mut right = LayoutOptions::new(5.6)
        .width(150.0)
        .align(Align::Right)
        .line_height(LineHeight::Fixed(7.6));
    right.shape.direction = Some(Direction::RightToLeft);
    let block = laid(typography::ARABIC_PARAGRAPH, &[&arabic, &latin], &right);
    assert!(block.lines.len() >= 2);
    for line in &block.lines {
        assert_eq!(line.direction, Direction::RightToLeft);
        assert!(
            (line.x + line.width - 150.0).abs() < 0.1,
            "an RTL line ends at {} mm, not 150",
            line.x + line.width
        );
    }

    let mut justify = LayoutOptions::new(5.6)
        .width(150.0)
        .align(Align::Justify)
        .line_height(LineHeight::Fixed(7.6));
    justify.shape.direction = Some(Direction::RightToLeft);
    let block = laid(typography::ARABIC_PARAGRAPH, &[&arabic, &latin], &justify);
    for line in &block.lines[..block.lines.len() - 1] {
        assert!(
            (line.width - 150.0).abs() < 0.05,
            "an RTL justified line is {} mm wide, not 150",
            line.width
        );
    }
}

#[test]
fn poppler_reads_the_same_text() {
    let bytes = typography::build().unwrap();
    let dir = std::env::temp_dir().join("otf-pdf-write-typography");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("typography.pdf");
    std::fs::write(&path, &bytes).unwrap();
    let Ok(out) = Command::new("pdftotext")
        .args(["-enc", "UTF-8"])
        .arg(&path)
        .arg("-")
        .output()
    else {
        return;
    };
    assert!(out.status.success(), "pdftotext failed");
    let text = String::from_utf8(out.stdout).unwrap();
    let pages: Vec<&str> = text.split('\u{c}').collect();
    assert!(pages.len() >= 4, "{} pages of text", pages.len());

    assert_eq!(
        pages[0]
            .matches("Typography is the craft of arranging type so that written")
            .count(),
        5
    );

    // ActualText keeps ligatures, small caps, figures and fractions as the
    // original text.
    for sample in [
        "office ffi fl",
        "AVATAR To Wa Yo",
        "Small Caps 123",
        "0123456789",
        "1/2 3/4 5/8",
    ] {
        assert_eq!(
            pages[1].matches(sample).count(),
            2,
            "{sample:?} missing from poppler's feature page"
        );
    }

    assert!(pages[2].contains('…'));
    assert!(!pages[2].contains("overflowed into the margin"));

    // Poppler turns tabs into line breaks; the characters still round-trip.
    assert!(contains_letters(pages[3], typography::TABLE));
    assert!(contains_letters(pages[3], typography::ARABIC_PARAGRAPH));
    assert!(contains_letters(pages[3], typography::ARABIC_MIXED));
}

#[test]
fn output_is_deterministic() {
    assert_eq!(typography::build().unwrap(), typography::build().unwrap());
}
