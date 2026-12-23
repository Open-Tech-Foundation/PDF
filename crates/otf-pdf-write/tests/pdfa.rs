//! PDF/A output (DECISIONS.md D55, D58): the report at every level, and
//! what a profile forbids refused by name, when written and when saved.
//!
//! The files are written to `target/tmp/verapdf/`, one directory a flavour,
//! for `scripts/check-verapdf.sh` (`tsr verapdf` runs both).
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use otf_pdf_doc::{
    AttachmentOptions, Document, Encryption, PdfA, Relationship, SaveOptions, Violation,
};
use otf_pdf_syntax::{Dict, Name, Object, PdfString, Version};
use otf_pdf_text::TextExtractor;
use otf_pdf_write::color::{Cmyk, Color, ProcessColor};
use otf_pdf_write::geom::{Affine, Rect, Size};
use otf_pdf_write::scene::{
    FillRule, FontRef, Glyph, GlyphOptions, Paint, PaintColor, Scene, SceneBuilder, SceneUnit,
    SourceText,
};
use otf_pdf_write::{Error, PdfWriter, Target, UaProfile};

mod report;
use report::{fill, fonts, open, page, path, sample, save, tag, tagged, text, write, writer};

fn flavour(profile: PdfA) -> String {
    format!("{}{}", profile.part(), profile.level().to_lowercase())
}

fn to(profile: PdfA) -> impl FnOnce(&mut PdfWriter) {
    move |w| w.set_pdfa_profile(profile).unwrap()
}

/// The report, as far as `profile` allows it: part 1 has no transparency.
fn conforming(profile: PdfA) -> PdfWriter {
    report::report(to(profile), profile.part() > 1)
}

#[test]
fn the_effects_meet_every_profile_with_transparency() {
    for profile in PdfA::ALL.into_iter().filter(|p| p.part() > 1) {
        let bytes = save(report::effects(to(profile)));
        write(&flavour(profile), "pass-effects.pdf", &bytes);
        assert_eq!(open(&bytes).pdfa_violations(profile).unwrap(), []);
    }
}

/// PDF/A-1 has no transparency: whatever is, is refused by its name.
#[test]
fn transparency_is_refused_by_name_in_part_1() {
    use otf_pdf_write::color::BlendMode;
    use otf_pdf_write::geom::{Point, RectRadii, Vec2};
    use otf_pdf_write::scene::{
        BoxShadow, ColorStop, DropShadow, Extend, LayerOptions, MaskKind, Tiling, TransformRef,
    };
    type Draw = fn(&mut SceneBuilder<'_>);
    const AREA: Rect = Rect::new(9.0, 9.0, 40.0, 40.0);
    fn layer(b: &mut SceneBuilder<'_>, options: LayerOptions) {
        b.push_layer_with(&options, Affine::IDENTITY, None).unwrap();
        fill(b, AREA, 0xff);
        b.pop_layer().unwrap();
    }
    let cases: [(&str, Draw); 9] = [
        ("an opacity below 1", |b| fill(b, AREA, 0x80)),
        ("an opacity below 1", |b| {
            layer(
                b,
                LayerOptions {
                    alpha: 0.5,
                    ..LayerOptions::default()
                },
            );
        }),
        ("a blend mode", |b| {
            layer(
                b,
                LayerOptions {
                    blend: BlendMode::Multiply,
                    ..LayerOptions::default()
                },
            );
        }),
        ("an isolated or knockout group", |b| {
            layer(
                b,
                LayerOptions {
                    knockout: true,
                    ..LayerOptions::default()
                },
            );
        }),
        ("a soft mask", |b| {
            b.push_layer_with(&LayerOptions::default(), Affine::IDENTITY, None)
                .unwrap();
            fill(b, AREA, 0xff);
            b.push_mask(MaskKind::Alpha).unwrap();
            fill(b, AREA, 0xff);
            b.pop_layer().unwrap();
            b.pop_layer().unwrap();
        }),
        ("a box shadow", |b| {
            let shadow = BoxShadow {
                blur: 4.0,
                ..BoxShadow::new(AREA, RectRadii::new(0.0, 0.0, 0.0, 0.0))
            };
            let black = Color::from_srgb8(0, 0, 0, 255);
            b.box_shadow(&shadow, Affine::IDENTITY, black.into())
                .unwrap();
        }),
        ("a drop shadow", |b| {
            let shadow = DropShadow {
                offset: Vec2::new(2.0, 2.0),
                ..DropShadow::new(Color::from_srgb8(0, 0, 0, 255))
            };
            b.push_layer_with_shadows(&LayerOptions::default(), &[shadow], Affine::IDENTITY, None)
                .unwrap();
            fill(b, AREA, 0xff);
            b.pop_layer().unwrap();
        }),
        ("a gradient with varying opacity", |b| {
            let stops = [(0.0, 0xff), (1.0, 0x20)]
                .map(|(at, c)| ColorStop::new(at, Color::from_rgba8_hex(c)));
            let stops = b.intern_stops(&stops).unwrap();
            let fade = Paint::LinearGradient {
                start: Point::new(0.0, 0.0),
                end: Point::new(40.0, 0.0),
                stops,
                extend: Extend::Pad,
            };
            b.fill(FillRule::NonZero, Affine::IDENTITY, &fade, &path(AREA))
                .unwrap();
        }),
        // Inside a pattern too.
        ("an opacity below 1", |b| {
            b.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 5.0, 5.0)))
                .unwrap();
            fill(b, Rect::new(0.0, 0.0, 2.0, 5.0), 0x80);
            let pattern = b.pop_pattern().unwrap();
            let hatch = Paint::Pattern {
                pattern,
                transform: TransformRef::NONE,
                color: None,
            };
            b.fill(FillRule::NonZero, Affine::IDENTITY, &hatch, &path(AREA))
                .unwrap();
        }),
    ];
    for (feature, draw) in cases {
        let found = violations(PdfA::A1b, |b| tagged(b, tag("P", "it"), draw));
        let wanted = format!("P \"it\" on page 1 uses transparency: {feature} (6.4)");
        assert!(found.contains(&wanted), "{wanted}: {found:?}");
        assert_eq!(
            violations(PdfA::A2b, |b| tagged(b, tag("P", "it"), draw)),
            [""; 0]
        );
    }
    // The report has an image with alpha.
    let err = sample(to(PdfA::A1a)).finish().unwrap_err().to_string();
    assert!(err.contains("an image with alpha (6.4)"), "{err}");
    // What is opaque is written: a pattern, text in outline.
    assert_eq!(
        violations(PdfA::A1b, |b| fill(b, AREA, 0x336699ff)),
        [""; 0]
    );
}

#[test]
fn roles_newer_than_pdf_1_4_are_refused_in_part_1a() {
    let table = |b: &mut SceneBuilder<'_>| {
        tagged(b, tag("Table", ""), |b| {
            tagged(b, tag("THead", "head"), |b| text(b, 9.0, 9.0, 9.0, "x"));
        });
    };
    let problem = "THead \"head\" on page 1 has a role PDF 1.4 does not have; \
                   leave the tag out (6.8.3.4)";
    assert_eq!(violations(PdfA::A1a, table), [problem]);
    assert_eq!(violations(PdfA::A1b, table), [""; 0]);
    assert_eq!(violations(PdfA::A2a, table), [""; 0]);
}

#[test]
fn part_1_is_saved_as_pdf_1_4() {
    let doc = conforming(PdfA::A1a).finish().unwrap();
    let err = doc.save(&SaveOptions::default()).unwrap_err().to_string();
    assert!(err.contains("SaveOptions::for_pdfa (6.1.4)"), "{err}");
    let bytes = doc.save(&SaveOptions::for_pdfa(PdfA::A1a)).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.4"));
    assert!(
        bytes.windows(9).any(|w| w == b"\nstartxre") && bytes.windows(6).any(|w| w == b"\nxref\n")
    );
    let options = SaveOptions::for_pdfa(PdfA::A1a);
    let attach = |doc: &mut Document| {
        doc.add_attachment("a.csv", b"1", &AttachmentOptions::default())
            .unwrap();
    };
    assert!(saved(PdfA::A1b, &options, attach).contains("PDF/A-1 does not allow (6.1.11)"));
    assert_eq!(saved(PdfA::A1b, &options, |_| {}), "");
}

#[test]
fn the_report_meets_every_profile() {
    for profile in PdfA::ALL {
        let bytes = save(conforming(profile));
        write(&flavour(profile), "pass-report.pdf", &bytes);
        let doc = open(&bytes);
        assert_eq!(doc.pdfa(), Some(profile));
        assert_eq!(doc.pdfa_violations(profile).unwrap(), []);
        let intents = doc
            .store()
            .resolve(doc.catalog().get(b"OutputIntents").unwrap());
        assert_eq!(intents.as_array().unwrap().len(), 1);
        let words = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let read = words(TextExtractor::new(&doc).page(0).unwrap().text());
        assert!(read.contains(report::TAMIL), "{read}");
    }
    assert_eq!(PdfA::A3u.to_string(), "PDF/A-3u");
}

#[test]
fn archival_and_accessible_at_once() {
    let bytes = save(sample(|w| {
        w.set_pdfa_profile(PdfA::A2a).unwrap();
        w.set_ua_profile(UaProfile::Ua1).unwrap();
    }));
    write("2a", "pass-accessible.pdf", &bytes);
    write("ua1", "pass-archival.pdf", &bytes);
    let mut doc = open(&bytes);
    assert_eq!((doc.pdfa(), doc.pdfua_part()), (Some(PdfA::A2a), Some(1)));
    // Both claims outlive an edit of the metadata.
    doc.set_info(&doc.info()).unwrap();
    assert_eq!((doc.pdfa(), doc.pdfua_part()), (Some(PdfA::A2a), Some(1)));
}

/// Linear-light, untagged, and with nothing else: the least that conforms.
#[test]
fn a_plain_page_meets_level_b() {
    let mut w = PdfWriter::new();
    w.set_pdfa_profile(PdfA::A2b).unwrap();
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    fill(&mut b, Rect::new(0.0, 0.0, 50.0, 50.0), 0x3366cc80);
    b.finish().unwrap();
    w.add_scene(&scene, Size::new(100.0, 100.0)).unwrap();
    let bytes = save(w);
    write("2b", "pass-plain.pdf", &bytes);
    assert!(!open(&bytes).is_tagged());
}

/// For `check-verapdf.sh`: a file that claims a profile and lacks its
/// output intent. veraPDF must refuse it.
#[test]
fn a_claim_alone_is_the_control() {
    for profile in PdfA::ALL {
        let mut doc = open(&save(conforming(profile)));
        let mut catalog = doc.catalog();
        catalog.remove(b"OutputIntents");
        let id = doc.catalog_id().unwrap();
        doc.store_mut().set(id, Object::Dict(catalog));
        // Opened, not claimed here, so it saves; it is not held to a claim
        // someone else made.
        let options = SaveOptions::for_pdfa(profile);
        let bytes = doc.save(&options).unwrap();
        write(&flavour(profile), "fail-control.pdf", &bytes);
        // Claiming it here is another matter.
        doc.set_pdfa(Some(profile)).unwrap();
        let err = doc.save(&options).unwrap_err().to_string();
        assert!(err.contains("no output intent"), "{err}");
    }
}

fn violations(profile: PdfA, draw: impl FnOnce(&mut SceneBuilder<'_>)) -> Vec<String> {
    let mut w = writer(to(profile));
    page(&mut w, draw).unwrap();
    match w.finish() {
        Ok(_) => Vec::new(),
        Err(Error::NotArchival(p, v)) => {
            assert_eq!(p, profile);
            v.iter().map(Violation::to_string).collect()
        }
        Err(other) => panic!("{other}"),
    }
}

#[test]
fn colours_outside_the_intent_are_refused() {
    let area = Rect::new(0.0, 0.0, 9.0, 9.0);
    let solid = |b: &mut SceneBuilder<'_>, paint: Paint| {
        b.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &path(area))
            .unwrap();
    };
    let cmyk = Cmyk::new(1.0, 0.0, 0.0, 0.0);
    let found = violations(PdfA::A2b, |b| {
        tagged(b, tag("P", "ad"), |b| {
            text(b, 9.0, 9.0, 9.0, "x");
            b.draw_glyphs(
                FontRef(0),
                9.0,
                Affine::IDENTITY,
                &Paint::solid(cmyk),
                &[Glyph {
                    id: 70,
                    x: 0.0,
                    y: 9.0,
                }],
                GlyphOptions::default(),
                None,
            )
            .unwrap();
        });
        solid(b, Paint::solid(cmyk));
    });
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found[0].starts_with("P \"ad\" on page 1 uses CMYK"),
        "{found:?}"
    );
    assert!(found[1].starts_with("an artifact on page 1") || found[1].starts_with("untagged"));
    let spot = |alternate: ProcessColor| {
        violations(PdfA::A2b, |b| {
            let spot = b.spot("Gold").unwrap();
            solid(
                b,
                Paint::Solid(PaintColor::Spot {
                    spot,
                    tint: 1.0,
                    alternate,
                }),
            );
        })
    };
    assert_eq!(spot(ProcessColor::Cmyk(cmyk)).len(), 1);
    assert_eq!(
        spot(ProcessColor::Rgb(Color::from_srgb8(200, 160, 0, 255))),
        [""; 0]
    );
}

#[test]
fn glyphs_and_tags_are_held_to_the_level() {
    let glyph = |id: u32, source: Option<&'static str>| {
        move |b: &mut SceneBuilder<'_>| {
            tagged(b, tag("P", ""), |b| {
                b.draw_glyphs(
                    FontRef(0),
                    9.0,
                    Affine::IDENTITY,
                    &Paint::hex(0xff),
                    &[Glyph { id, x: 9.0, y: 9.0 }],
                    GlyphOptions::default(),
                    source.map(|s| SourceText::with_clusters(s, &[0])),
                )
                .unwrap();
            });
        }
    };
    let a = fonts()[0].glyph_id('a').unwrap().0;
    assert_eq!(violations(PdfA::A2b, glyph(a, None)), [""; 0]);
    for profile in [PdfA::A2u, PdfA::A3a] {
        assert_eq!(
            violations(profile, glyph(a, None)),
            ["P on page 1 has glyphs drawn without their source text (6.2.11.7.2)"]
        );
    }
    assert!(violations(PdfA::A2b, glyph(0, Some("a")))[0].ends_with("(6.2.11.8)"));
    assert_eq!(violations(PdfA::A2u, glyph(a, Some("\u{e001}"))), [""; 0]);
    assert!(violations(PdfA::A2a, glyph(a, Some("\u{e001}")))[0].ends_with("(6.2.11.7.3)"));
    let square = |b: &mut SceneBuilder<'_>| fill(b, Rect::new(0.0, 0.0, 9.0, 9.0), 0xff);
    assert_eq!(violations(PdfA::A2u, square), [""; 0]);
    assert_eq!(
        violations(PdfA::A2a, square),
        ["the document has no tagged content (6.7)"]
    );
}

#[test]
fn limits_are_checked() {
    let nested = |n: usize| {
        violations(PdfA::A2b, |b| {
            let area = path(Rect::new(0.0, 0.0, 9.0, 9.0));
            for _ in 0..n {
                b.push_layer(Default::default(), 1.0, Affine::IDENTITY, Some(&area))
                    .unwrap();
            }
            fill(b, Rect::new(0.0, 0.0, 9.0, 9.0), 0xff);
            for _ in 0..n {
                b.pop_layer().unwrap();
            }
        })
    };
    assert_eq!(nested(27), [""; 0]);
    assert!(nested(28)[0].contains("over 28 deep"));
    let mut w = PdfWriter::new();
    w.set_pdfa_profile(PdfA::A2b).unwrap();
    w.add_scene(&Scene::with_unit(SceneUnit::Point), Size::new(100.0, 2.0))
        .unwrap();
    let err = w.finish().unwrap_err().to_string();
    assert!(
        err.starts_with("not PDF/A-2b: page 1 is not between"),
        "{err}"
    );
    let mut w = PdfWriter::new();
    w.add_scene(&Scene::with_unit(SceneUnit::Point), Size::new(100.0, 100.0))
        .unwrap();
    assert!(w.set_pdfa_profile(PdfA::A2b).is_err());
}

struct Fixed;

impl otf_pdf_syntax::Entropy for Fixed {
    fn fill(&self, buf: &mut [u8]) {
        buf.fill(7);
    }
}

/// The finished document, edited by `edit`, saved with `options`.
fn saved(profile: PdfA, options: &SaveOptions, edit: impl FnOnce(&mut Document)) -> String {
    let mut doc = conforming(profile).finish().unwrap();
    edit(&mut doc);
    match doc.save(options) {
        Ok(_) => String::new(),
        Err(e) => e.to_string(),
    }
}

#[test]
fn a_finished_document_is_held_to_its_profile() {
    let plain = SaveOptions::default();
    assert_eq!(saved(PdfA::A2b, &plain, |_| {}), "");
    let encrypted = SaveOptions {
        encryption: Some(Encryption {
            user_password: Vec::new(),
            owner_password: b"owner".to_vec(),
            permissions: Default::default(),
            encrypt_metadata: true,
        }),
        entropy: Some(std::sync::Arc::new(Fixed)),
        ..SaveOptions::default()
    };
    assert!(saved(PdfA::A2b, &encrypted, |_| {}).contains("is encrypted (6.1.3)"));
    // Withdrawing the claim lifts the hold.
    assert_eq!(
        saved(PdfA::A2b, &encrypted, |doc| doc.set_pdfa(None).unwrap()),
        ""
    );
    let two = SaveOptions {
        version: Version::V2_0,
        ..SaveOptions::default()
    };
    assert!(saved(PdfA::A2b, &two, |_| {}).contains("not 1.7"));

    let script = |doc: &mut Document| {
        let mut action = Dict::new();
        action.insert("S", Name::from("JavaScript"));
        action.insert("JS", Object::String(PdfString::literal("app.alert(1)")));
        doc.set_open_action(Some(Object::Dict(action))).unwrap();
    };
    assert!(saved(PdfA::A3u, &plain, script).contains("JavaScript"));
    let external = |doc: &mut Document| {
        let mut dict = Dict::new();
        dict.insert("F", Object::String(PdfString::literal("other.bin")));
        let id = doc
            .store_mut()
            .add(Object::Stream(otf_pdf_syntax::Stream {
                dict,
                raw: Vec::new().into(),
            }))
            .unwrap();
        let mut catalog = doc.catalog();
        catalog.insert("Extra", id);
        let root = doc.catalog_id().unwrap();
        doc.store_mut().set(root, Object::Dict(catalog));
    };
    assert!(saved(PdfA::A2b, &plain, external).contains("in another file (6.1.7.1)"));
    let unembedded = |doc: &mut Document| {
        let mut font = Dict::new();
        font.insert("Type", Name::from("Font"));
        font.insert("Subtype", Name::from("Type1"));
        font.insert("BaseFont", Name::from("Helvetica"));
        let mut catalog = doc.catalog();
        catalog.insert("Extra", font);
        let root = doc.catalog_id().unwrap();
        doc.store_mut().set(root, Object::Dict(catalog));
    };
    assert!(saved(PdfA::A2b, &plain, unembedded).contains("a font that is not embedded"));
    let untagged = |doc: &mut Document| doc.set_structure(&[]).unwrap();
    assert!(saved(PdfA::A2a, &plain, untagged).contains("is not tagged"));
}

#[test]
fn attachments_are_for_part_3() {
    let options = AttachmentOptions {
        mime_type: Some("text/csv".into()),
        relationship: Some(Relationship::Data),
        ..AttachmentOptions::default()
    };
    let attach = |options: AttachmentOptions| {
        move |doc: &mut Document| {
            doc.add_attachment("sales.csv", b"year,sales\n2025,7\n", &options)
                .unwrap();
        }
    };
    let plain = SaveOptions::default();
    assert!(saved(PdfA::A2b, &plain, attach(options.clone())).contains("PDF/A-3 takes any"));
    assert_eq!(saved(PdfA::A3b, &plain, attach(options.clone())), "");
    let bare = saved(PdfA::A3b, &plain, attach(AttachmentOptions::default()));
    assert!(
        bare.contains("how it relates") && bare.contains("MIME type"),
        "{bare}"
    );

    let mut doc = sample(to(PdfA::A3b)).finish().unwrap();
    // Twice: the second replaces the first, in /AF too.
    attach(options.clone())(&mut doc);
    attach(options)(&mut doc);
    let bytes = doc.save(&plain).unwrap();
    write("3b", "pass-attachment.pdf", &bytes);
    let mut doc = open(&bytes);
    let files = doc.attachments().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].relationship, Some(Relationship::Data));
    let associated = |doc: &Document| {
        doc.catalog()
            .get(b"AF")
            .map(|a| doc.store().resolve(a).as_array().unwrap().len())
    };
    assert_eq!(associated(&doc), Some(1));
    doc.remove_attachment("sales.csv").unwrap();
    assert_eq!(associated(&doc), None);
}

#[test]
fn links_print() {
    let mut w = writer(to(PdfA::A2b));
    page(&mut w, |b| fill(b, Rect::new(0.0, 0.0, 9.0, 9.0), 0xff)).unwrap();
    w.add_link(0, Rect::new(0.0, 0.0, 9.0, 9.0), Target::page(0))
        .unwrap();
    assert!(w.finish().is_ok());
}
