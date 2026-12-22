//! PDF/UA-1 output (DECISIONS.md D54): a tagged sample in Tamil and English
//! that meets the profile, and what does not meet it refused by name.
//!
//! The samples are written to `target/tmp/ua/`, where
//! `scripts/check-verapdf.sh` has veraPDF check them (`tsr verapdf` runs
//! both).
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::path::PathBuf;
use std::process::Command;

use otf_fonts::{Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::OpenOptions;
use otf_pdf_text::TextExtractor;
use otf_pdf_write::color::{BlendSpace, Color};
use otf_pdf_write::geom::{Affine, Path, Point, Rect, RectRadii, Size, Vec2};
use otf_pdf_write::scene::{
    BoxShadow, ColorStop, ContentTag, Extend, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions,
    ImageRef, Paint, Sampling, Scene, SceneBuilder, SceneUnit, SourceText,
};
use otf_pdf_write::{
    Error, Info, PdfWriter, TableScope, TagAttributes, Target, UaProfile, ViewerPreferences,
};

const PAGE: Size = Size {
    width: 420.0,
    height: 595.0,
};

/// Bundled Noto Sans and the corpus' Tamil face.
fn fonts() -> Vec<Font> {
    let tamil = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/fonts/NotoSansTamil-Regular.ttf");
    vec![
        Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).unwrap(),
        Font::from_bytes(std::fs::read(tamil).unwrap().into(), 0).unwrap(),
    ]
}

/// A writer with everything the profile wants of the document itself.
fn writer() -> PdfWriter {
    let mut w = PdfWriter::new();
    w.set_ua_profile(UaProfile::Ua1).unwrap();
    for (i, font) in fonts().into_iter().enumerate() {
        w.add_font(FontRef(i as u32), font);
    }
    w.set_info(Info {
        title: Some("Annual report — ஆண்டு அறிக்கை".into()),
        author: Some("Open Tech".into()),
        ..Info::default()
    });
    w.set_lang("en-GB").unwrap();
    w.set_viewer_preferences(titled()).unwrap();
    w
}

fn titled() -> ViewerPreferences {
    let mut prefs = ViewerPreferences::default();
    prefs.display_doc_title = true;
    prefs
}

fn page(w: &mut PdfWriter, draw: impl FnOnce(&mut SceneBuilder<'_>)) -> Result<(), Error> {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    b.set_blend_space(BlendSpace::Srgb).unwrap();
    for (i, font) in fonts().iter().enumerate() {
        b.add_font(
            FontRef(i as u32),
            FontIdentity::new(font.fingerprint(), font.index()),
        )
        .unwrap();
    }
    draw(&mut b);
    b.finish().unwrap();
    w.add_scene(&scene, PAGE)
}

/// Shapes `text` in both faces and draws it at `x`, `y` (its top).
fn text(b: &mut SceneBuilder<'_>, size: f32, x: f64, y: f64, text: &str) {
    let fonts = fonts();
    let shapers: Vec<Shaper> = fonts
        .iter()
        .map(|f| Shaper::new(f, &Variations::new()).unwrap())
        .collect();
    let laid = layout(&shapers, text, &LayoutOptions::new(size).width(360.0)).unwrap();
    assert!(laid.missing.is_empty(), "{:?}", laid.missing);
    for run in laid.lines.iter().flat_map(|l| &l.runs) {
        if run.glyphs.is_empty() {
            continue;
        }
        let glyphs: Vec<Glyph> = run
            .glyphs
            .iter()
            .map(|g| Glyph {
                id: g.id.0,
                x: g.x,
                y: g.y,
            })
            .collect();
        let clusters: Vec<u32> = run
            .glyphs
            .iter()
            .map(|g| g.cluster - run.range.start as u32)
            .collect();
        b.draw_glyphs(
            FontRef(run.font as u32),
            size,
            Affine::translate(Vec2::new(x, y)),
            &Paint::hex(0x111111ff),
            &glyphs,
            GlyphOptions::default(),
            Some(SourceText::with_clusters(
                &text[run.range.clone()],
                &clusters,
            )),
        )
        .unwrap();
    }
}

fn path(r: Rect) -> Path {
    let mut p = Path::builder();
    p.rect(r);
    p.finish()
}

fn fill(b: &mut SceneBuilder<'_>, r: Rect, color: u32) {
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(color),
        &path(r),
    )
    .unwrap();
}

fn tag<'t>(role: &'t str, id: &'t str) -> ContentTag<'t> {
    ContentTag {
        id: (!id.is_empty()).then_some(id),
        ..ContentTag::role(role)
    }
}

fn tagged(b: &mut SceneBuilder<'_>, t: ContentTag<'_>, draw: impl FnOnce(&mut SceneBuilder<'_>)) {
    b.push_tag(&t).unwrap();
    draw(b);
    b.pop_tag().unwrap();
}

const TAMIL: &str = "இந்த அறிக்கை கடந்த ஆண்டின் விற்பனையையும் செலவுகளையும் விளக்குகிறது. \
                     நன்றி, வணக்கம்; க்ஷேத்திரம் ஸ்ரீ கொள்கை.";

/// Two pages with everything the writer draws and tags.
fn sample() -> Vec<u8> {
    let mut w = writer();
    let mut pixels = vec![0u8; 4 * 4 * 4];
    for (i, p) in pixels.iter_mut().enumerate() {
        *p = (i * 4) as u8;
    }
    w.add_image(
        ImageRef(0),
        otf_pdf_write::pixels::Image::from_raw(
            otf_pdf_write::pixels::ImageDescriptor::new(
                4,
                4,
                otf_pdf_write::pixels::PixelFormat::Rgba8,
            )
            .unwrap(),
            pixels,
        )
        .unwrap(),
    )
    .unwrap();
    page(&mut w, |b| {
        fill(b, Rect::new(0.0, 0.0, 420.0, 12.0), 0x224488ff);
        tagged(b, tag("Sect", ""), |b| {
            tagged(b, tag("H1", ""), |b| {
                text(b, 20.0, 30.0, 25.0, "Annual report");
            });
            let tamil = ContentTag {
                lang: Some("ta"),
                ..tag("P", "summary")
            };
            tagged(b, tamil, |b| text(b, 11.0, 30.0, 60.0, TAMIL));
            tagged(b, tag("P", ""), |b| {
                text(b, 11.0, 30.0, 110.0, "Sales grew — வளர்ச்சி — again. See ");
                tagged(b, tag("Link", "site"), |b| {
                    text(b, 11.0, 30.0, 128.0, "the full figures");
                });
                // A translucent layer: its text is in a form.
                b.push_layer(Default::default(), 0.6, Affine::IDENTITY, None)
                    .unwrap();
                text(b, 11.0, 30.0, 146.0, "Provisional. தற்காலிகம்.");
                b.pop_layer().unwrap();
                tagged(b, tag("Note", "n1"), |b| {
                    text(b, 8.0, 30.0, 164.0, "1. Before tax.");
                });
            });
            tagged(b, tag("H2", ""), |b| {
                text(b, 15.0, 30.0, 185.0, "Highlights")
            });
            tagged(b, tag("L", ""), |b| {
                for (i, item) in ["Two new shops", "புதிய கிளை"].iter().enumerate()
                {
                    let y = 210.0 + 18.0 * i as f64;
                    tagged(b, tag("LI", ""), |b| {
                        tagged(b, tag("Lbl", ""), |b| text(b, 11.0, 30.0, y, "•"));
                        tagged(b, tag("LBody", ""), |b| text(b, 11.0, 42.0, y, item));
                    });
                }
            });
            let chart = ContentTag {
                alt: Some("Bar chart: sales rose from 4 to 7 million"),
                ..tag("Figure", "chart")
            };
            tagged(b, chart, |b| {
                let stops = b
                    .intern_stops(&[
                        ColorStop::new(0.0, Color::from_rgba8_hex(0x3366ccff)),
                        ColorStop::new(1.0, Color::from_rgba8_hex(0x3366cc33)),
                    ])
                    .unwrap();
                let shadow = BoxShadow {
                    blur: 6.0,
                    ..BoxShadow::new(
                        Rect::new(30.0, 260.0, 130.0, 320.0),
                        RectRadii::new(4.0, 4.0, 4.0, 4.0),
                    )
                };
                b.box_shadow(
                    &shadow,
                    Affine::IDENTITY,
                    Color::from_srgb8(0, 0, 0, 80).into(),
                )
                .unwrap();
                b.fill(
                    FillRule::NonZero,
                    Affine::IDENTITY,
                    &Paint::LinearGradient {
                        start: Point::new(30.0, 260.0),
                        end: Point::new(130.0, 320.0),
                        stops,
                        extend: Extend::Pad,
                    },
                    &path(Rect::new(30.0, 260.0, 130.0, 320.0)),
                )
                .unwrap();
                b.draw_image(
                    ImageRef(0),
                    Affine::translate(Vec2::new(150.0, 270.0)).then(Affine::IDENTITY),
                    Sampling::Nearest,
                    1.0,
                )
                .unwrap();
            });
            let formula = ContentTag {
                alt: Some("growth equals 7 over 4"),
                ..tag("Formula", "")
            };
            tagged(b, formula, |b| text(b, 11.0, 200.0, 280.0, "g = 7/4"));
        });
        tagged(b, tag("Artifact", ""), |b| text(b, 8.0, 200.0, 575.0, "1"));
    })
    .unwrap();
    page(&mut w, |b| {
        tagged(b, tag("P", "summary"), |b| {
            text(b, 11.0, 30.0, 25.0, "தொடர்ச்சி இங்கே.");
        });
        tagged(b, tag("Table", ""), |b| {
            fill(b, Rect::new(30.0, 60.0, 330.0, 61.0), 0x000000ff);
            tagged(b, tag("Caption", ""), |b| {
                text(b, 11.0, 30.0, 42.0, "Sales by year");
            });
            tagged(b, tag("THead", ""), |b| {
                tagged(b, tag("TR", ""), |b| {
                    tagged(b, tag("TH", "year"), |b| text(b, 11.0, 30.0, 65.0, "ஆண்டு"));
                    tagged(b, tag("TH", "sales"), |b| {
                        text(b, 11.0, 130.0, 65.0, "Sales")
                    });
                });
            });
            tagged(b, tag("TBody", ""), |b| {
                for (i, row) in [["2024", "4", "home"], ["2025", "7", "abroad"]]
                    .iter()
                    .enumerate()
                {
                    let y = 85.0 + 18.0 * i as f64;
                    tagged(b, tag("TR", ""), |b| {
                        let id = format!("y{i}");
                        tagged(b, tag("TH", &id), |b| text(b, 11.0, 30.0, y, row[0]));
                        tagged(b, tag("TD", ""), |b| text(b, 11.0, 130.0, y, row[1]));
                        tagged(b, tag("TD", ""), |b| text(b, 11.0, 230.0, y, row[2]));
                    });
                }
            });
        });
        tagged(b, tag("Artifact", ""), |b| text(b, 8.0, 200.0, 575.0, "௨"));
    })
    .unwrap();
    w.add_tagged_link(
        0,
        Rect::new(30.0, 128.0, 120.0, 143.0),
        Target::uri("https://example.com/figures"),
        "site",
    )
    .unwrap();
    w.set_tag_attributes("year", TagAttributes::new().scope(TableScope::Column));
    w.set_tag_attributes(
        "sales",
        TagAttributes::new().scope(TableScope::Column).col_span(2),
    );
    for id in ["y0", "y1"] {
        w.set_tag_attributes(id, TagAttributes::new().scope(TableScope::Row));
    }
    save(w)
}

fn save(w: PdfWriter) -> Vec<u8> {
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// Where `scripts/check-verapdf.sh` looks.
fn write(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ua");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn a_tamil_and_english_document_meets_the_profile() {
    let bytes = sample();
    write("pass-report.pdf", &bytes);
    let doc = open(&bytes);
    assert_eq!(doc.pdfua_part(), Some(1));
    assert_eq!(doc.lang().as_deref(), Some("en-GB"));
    assert!(doc.is_tagged() && doc.viewer_preferences().display_doc_title);
    let xmp = String::from_utf8(doc.xmp_metadata().unwrap().unwrap()).unwrap();
    assert!(xmp.contains("ஆண்டு அறிக்கை</rdf:li>"), "{xmp}");
    assert_eq!(sample(), bytes, "the same document each time");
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
    write("fail-control.pdf", &bytes);
    assert_eq!(open(&bytes).pdfua_part(), Some(1));
}

/// Mapping every glyph for the profile must not put text in twice.
#[test]
fn text_is_extracted_once() {
    let bytes = sample();
    let doc = open(&bytes);
    let extractor = TextExtractor::new(&doc);
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let ours = words(&extractor.page(0).unwrap().text());
    assert!(ours.contains(&words(TAMIL)), "{ours}");
    assert!(ours.contains("Sales grew — வளர்ச்சி — again."), "{ours}");
    let path = write("text.tmp", &bytes);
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
    let mut w = writer();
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
