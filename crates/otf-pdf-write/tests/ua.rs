//! PDF/UA-1 output (DECISIONS.md D54): a tagged sample in Tamil and English
//! that meets the profile, and what does not meet it refused by name.
//!
//! The samples are written to `target/tmp/verapdf/ua1/`, where
//! `scripts/check-verapdf.sh` has veraPDF check them (`tsr verapdf` runs
//! both).
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::process::Command;

use otf_pdf_doc::SaveOptions;
use otf_pdf_text::TextExtractor;
use otf_pdf_write::geom::{Affine, Rect};
use otf_pdf_write::scene::{
    ContentTag, FontRef, Glyph, GlyphOptions, Paint, Scene, SceneBuilder, SceneUnit, SourceText,
};
use otf_pdf_write::{Error, PdfWriter, TableScope, TagAttributes, Target, UaProfile};

mod report;
use report::{
    PAGE, TAMIL, fill, fonts, open, page, sample, save, tag, tagged, text, write, writer,
};

fn ua(w: &mut PdfWriter) {
    w.set_ua_profile(UaProfile::Ua1).unwrap();
}

fn ua_sample() -> Vec<u8> {
    save(sample(ua))
}

#[test]
fn a_tamil_and_english_document_meets_the_profile() {
    let bytes = ua_sample();
    write("ua1", "pass-report.pdf", &bytes);
    let doc = open(&bytes);
    assert_eq!(doc.pdfua_part(), Some(1));
    assert_eq!(doc.lang().as_deref(), Some("en-GB"));
    assert!(doc.is_tagged() && doc.viewer_preferences().display_doc_title);
    let xmp = String::from_utf8(doc.xmp_metadata().unwrap().unwrap()).unwrap();
    assert!(xmp.contains("ஆண்டு அறிக்கை</rdf:li>"), "{xmp}");
    assert_eq!(ua_sample(), bytes, "the same document each time");
}

/// The control for `check-verapdf.sh`: the same kind of document claiming a
/// profile it was not checked against. veraPDF must refuse it.
#[test]
fn a_claim_alone_is_the_control() {
    let mut w = PdfWriter::new();
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    tagged(&mut b, tag("Figure", ""), |b| {
        fill(b, Rect::new(0.0, 0.0, 9.0, 9.0), 0xff);
    });
    b.finish().unwrap();
    w.add_scene(&scene, PAGE).unwrap();
    let mut doc = w.finish().unwrap();
    doc.set_pdfua_part(Some(1)).unwrap();
    let bytes = doc.save(&SaveOptions::default()).unwrap();
    write("ua1", "fail-control.pdf", &bytes);
    assert_eq!(open(&bytes).pdfua_part(), Some(1));
}

/// Mapping every glyph for the profile must not put text in twice.
#[test]
fn text_is_extracted_once() {
    let bytes = ua_sample();
    let doc = open(&bytes);
    let extractor = TextExtractor::new(&doc);
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let ours = words(&extractor.page(0).unwrap().text());
    assert!(ours.contains(&words(TAMIL)), "{ours}");
    assert!(ours.contains("Sales grew — வளர்ச்சி — again."), "{ours}");
    let path = write("ua1", "text.tmp", &bytes);
    let Ok(out) = Command::new("pdftotext").arg(&path).arg("-").output() else {
        assert!(std::env::var_os("OTF_PDF_REQUIRE_TOOLS").is_none());
        return;
    };
    let theirs = words(&String::from_utf8_lossy(&out.stdout));
    assert!(theirs.contains(&words(TAMIL)), "{theirs}");
}

/// The violations of a document whose one page `draw` draws, set up
/// further by `set`.
fn violations(
    draw: impl FnOnce(&mut SceneBuilder<'_>),
    set: impl FnOnce(&mut PdfWriter),
) -> Vec<String> {
    let mut w = writer(ua);
    page(&mut w, draw).unwrap();
    set(&mut w);
    match w.finish() {
        Ok(_) => Vec::new(),
        Err(Error::NotAccessible(UaProfile::Ua1, v)) => v.iter().map(|v| v.to_string()).collect(),
        Err(other) => panic!("{other}"),
    }
}

fn paragraph(b: &mut SceneBuilder<'_>) {
    tagged(b, tag("P", ""), |b| text(b, 10.0, 10.0, 10.0, "text"));
}

#[test]
fn the_document_needs_title_and_language() {
    assert_eq!(violations(paragraph, |_| {}), [""; 0]);
    let mut w = PdfWriter::new();
    w.set_ua_profile(UaProfile::Ua1).unwrap();
    page(&mut w, |b| fill(b, Rect::new(0.0, 0.0, 9.0, 9.0), 0xff)).unwrap();
    let err = w.finish().unwrap_err().to_string();
    for part in [
        "not PDF/UA-1: the document has no tagged content",
        "has no title",
        "does not show its title",
        "has no language",
    ] {
        assert!(err.contains(part), "no {part:?} in {err}");
    }
    assert!(PdfWriter::new().set_lang("not a tag").is_err());
    // Too late: the page was written without it.
    let mut w = PdfWriter::new();
    w.add_scene(&Scene::with_unit(SceneUnit::Point), PAGE)
        .unwrap();
    assert!(w.set_ua_profile(UaProfile::Ua1).is_err());
}

#[test]
fn figures_headings_and_notes_are_checked() {
    let square = |b: &mut SceneBuilder<'_>| fill(b, Rect::new(0.0, 0.0, 9.0, 9.0), 0xff);
    let found = violations(
        |b| {
            paragraph(b);
            tagged(b, tag("Figure", "logo"), square);
            let decorative = ContentTag {
                alt: Some(""),
                ..tag("Figure", "")
            };
            tagged(b, decorative, square);
            tagged(b, tag("Formula", "f"), square);
            tagged(b, tag("Note", ""), square);
        },
        |w| w.set_tag_attributes("f", TagAttributes::new().actual_text("x = 1")),
    );
    assert_eq!(
        found,
        [
            "Figure \"logo\" on page 1 has no alternate text (7.3)",
            "Figure on page 1 has no alternate text; tag a decoration as an Artifact (7.3)",
            "Note on page 1 has no ID (7.9)",
        ]
    );
    let headings = |roles: &[&str]| {
        violations(
            |b| {
                for role in roles {
                    tagged(b, tag(role, ""), square);
                }
            },
            |_| {},
        )
    };
    assert_eq!(headings(&["H1", "H2", "H3", "H1", "H2"]), [""; 0]);
    assert_eq!(headings(&["H", "H"]), [""; 0]);
    assert_eq!(
        headings(&["H1", "H3"]),
        ["H3 on page 1 follows an H1, skipping a level (7.4)"]
    );
    assert_eq!(
        headings(&["H2"]),
        ["H2 on page 1 is the first heading, which must be an H1 (7.4)"]
    );
    assert_eq!(headings(&["H1", "H"]).len(), 1);
}

/// A table of `rows`, each cell its role and spans (rows, columns).
fn table(rows: &[&[(&str, u32, u32)]]) -> Vec<String> {
    let id = |r: usize, c: usize| format!("r{r}c{c}");
    violations(
        |b| {
            tagged(b, tag("Table", "t"), |b| {
                for (r, row) in rows.iter().enumerate() {
                    tagged(b, tag("TR", ""), |b| {
                        for (c, (role, ..)) in row.iter().enumerate() {
                            tagged(b, tag(role, &id(r, c)), |b| {
                                text(b, 9.0, 9.0, 9.0, "x");
                            });
                        }
                    });
                }
            });
        },
        |w| {
            for (r, row) in rows.iter().enumerate() {
                for (c, (role, down, across)) in row.iter().enumerate() {
                    let mut a = TagAttributes::new().row_span(*down).col_span(*across);
                    if *role == "TH" {
                        a = a.scope(TableScope::Both);
                    }
                    w.set_tag_attributes(id(r, c), a);
                }
            }
        },
    )
}

#[test]
fn tables_are_checked() {
    let (h, d) = (("TH", 1, 1), ("TD", 1, 1));
    assert_eq!(table(&[&[h, h], &[d, d]]), [""; 0]);
    assert_eq!(table(&[&[("TH", 2, 1), ("TH", 1, 2)], &[d, d]]), [""; 0]);
    assert_eq!(
        table(&[&[d]]),
        ["Table \"t\" on page 1 has no header cell (TH) (7.5)"]
    );
    assert_eq!(
        table(&[&[h, h], &[d]]),
        ["TR on page 1 has 1 columns where the table's first row has 2 (7.5)"]
    );
    assert!(table(&[&[h, ("TD", 2, 1)]])[0].contains("past its last row"));
    assert!(table(&[&[h, ("TD", 2, 1), h], &[("TD", 1, 2), d]])[0].contains("overlaps"));
    let loose = violations(
        |b| {
            tagged(b, tag("Table", ""), |b| {
                tagged(b, tag("TR", ""), |b| {
                    tagged(b, tag("TH", ""), |b| text(b, 9.0, 9.0, 9.0, "x"));
                });
                paragraph(b);
            });
            tagged(b, tag("TD", ""), |b| text(b, 9.0, 9.0, 9.0, "x"));
        },
        |_| {},
    );
    assert_eq!(
        loose,
        [
            "TD on page 1 is in a Document, not in a TR (7.2)",
            "P on page 1 is in a Table, which holds only TR, THead, TBody, TFoot, Caption (7.2)",
            "TH on page 1 has no scope (PdfWriter::set_tag_attributes) (7.5)",
        ]
    );
}

#[test]
fn links_and_loose_content_are_checked() {
    let area = Rect::new(0.0, 0.0, 9.0, 9.0);
    let found = violations(
        |b| {
            tagged(b, tag("Sect", "s"), |b| text(b, 9.0, 9.0, 9.0, "loose"));
        },
        |w| w.add_link(0, area, Target::page(0)).unwrap(),
    );
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].starts_with("Sect \"s\" on page 1 has text or an image directly"));
    assert!(found[1].starts_with("Link on page 1 has no text to describe"));
}

#[test]
fn every_glyph_needs_its_text() {
    let glyph = |id: u32, source: bool| {
        move |b: &mut SceneBuilder<'_>| {
            tagged(b, tag("P", "p"), |b| {
                b.draw_glyphs(
                    FontRef(0),
                    9.0,
                    Affine::IDENTITY,
                    &Paint::hex(0xff),
                    &[Glyph { id, x: 9.0, y: 9.0 }],
                    GlyphOptions::default(),
                    source.then(|| SourceText::with_clusters("a", &[0])),
                )
                .unwrap();
            });
        }
    };
    let a = fonts()[0].glyph_id('a').unwrap().0;
    assert_eq!(violations(glyph(a, true), |_| {}), [""; 0]);
    assert_eq!(
        violations(glyph(a, false), |_| {}),
        ["P \"p\" on page 1 has glyphs drawn without their source text (7.21.7)"]
    );
    assert!(violations(glyph(0, true), |_| {})[0].contains(".notdef"));
}

#[test]
fn the_effects_are_accessible() {
    write("ua1", "pass-effects.pdf", &save(report::effects(ua)));
}
