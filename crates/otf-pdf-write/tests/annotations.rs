//! Annotations end to end: each kind read back with its appearance, shown by
//! poppler and by pdf.js (`scripts/check-pdfjs.mjs`, which reads what this
//! writes to `target/tmp/acceptance/`), and held to PDF/A and PDF/UA (the
//! files are for `scripts/check-verapdf.sh` too).
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    dead_code
)]

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Command;

use otf_pdf_doc::{Document, PdfA, StructureElement, StructureNode, Violation};
use otf_pdf_syntax::{Dict, Object, Stream};
use otf_pdf_text::TextExtractor;
use otf_pdf_write::color::{BlendSpace, Color};
use otf_pdf_write::geom::{Point, Rect, Size};
use otf_pdf_write::scene::{FontIdentity, FontRef, Scene, SceneBuilder, SceneUnit};
use otf_pdf_write::{Annotation, AnnotationKind, Error, NoteIcon, PdfWriter, UaProfile};

mod report;
use report::{fill, open, save, tag, tagged, text, write, writer};

const KINDS: [&str; 7] = [
    "Text",
    "Highlight",
    "Underline",
    "StrikeOut",
    "FreeText",
    "Stamp",
    "Ink",
];

/// A scene of the caller's, with the report's fonts.
fn look(unit: SceneUnit, draw: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::with_unit(unit);
    let mut b = SceneBuilder::new(&mut scene);
    b.set_blend_space(BlendSpace::Srgb).unwrap();
    for (i, font) in report::fonts().iter().enumerate() {
        let face = FontIdentity::new(font.fingerprint(), font.index());
        b.add_font(FontRef(u32::try_from(i).unwrap()), face)
            .unwrap();
    }
    draw(&mut b);
    b.finish().unwrap();
    scene
}

fn free_text() -> Scene {
    look(SceneUnit::Point, |b| {
        fill(b, Rect::new(0.0, 0.0, 200.0, 40.0), 0xe0f0ffff);
        text(b, 12.0, 6.0, 6.0, "Please check குறிப்பு");
    })
}

fn stamp() -> Scene {
    look(SceneUnit::Point, |b| {
        fill(b, Rect::new(0.0, 0.0, 90.0, 40.0), 0xc62828ff);
        fill(b, Rect::new(4.0, 4.0, 86.0, 36.0), 0xffffffff);
        text(b, 14.0, 10.0, 10.0, "PAID");
    })
}

/// One of each kind, or without the highlight, which PDF/A-1 refuses.
fn annotate(w: &mut PdfWriter, highlight: bool) {
    let (free, stamp) = (free_text(), stamp());
    let line = |y: f64, height: f64| vec![Rect::new(40.0, y, 160.0, y + height)];
    let mut all = vec![
        Annotation::new(
            AnnotationKind::Text {
                at: Point::new(300.0, 40.0),
                icon: NoteIcon::Comment,
                open: false,
            },
            "Is this right? சரியா?",
        )
        .with_author("Reviewer"),
        Annotation::new(AnnotationKind::Underline(line(80.0, 40.0)), "Underlined"),
        Annotation::new(AnnotationKind::StrikeOut(line(120.0, 40.0)), "Struck out"),
        Annotation::new(
            AnnotationKind::FreeText {
                area: Rect::new(40.0, 160.0, 240.0, 200.0),
                scene: &free,
                font_size: 12.0,
            },
            "Please check குறிப்பு",
        ),
        Annotation::new(
            AnnotationKind::Stamp {
                area: Rect::new(260.0, 160.0, 350.0, 200.0),
                scene: &stamp,
            },
            "Paid",
        ),
        Annotation::new(
            AnnotationKind::Ink {
                strokes: vec![
                    vec![Point::new(50.0, 240.0), Point::new(150.0, 240.0)],
                    vec![Point::new(200.0, 250.0)],
                ],
                width: 8.0,
            },
            "A line and a dot",
        )
        .with_color(Color::from_srgb8(0, 0, 255, 255)),
    ];
    if highlight {
        let marked = Annotation::new(AnnotationKind::Highlight(line(40.0, 20.0)), "Marked");
        all.insert(1, marked);
    }
    for a in &all {
        w.add_annotation(0, a).unwrap();
    }
}

/// A tagged page with a black bar under where the highlight goes.
fn page(set: impl FnOnce(&mut PdfWriter)) -> PdfWriter {
    let mut w = writer(set);
    report::page(&mut w, |b| {
        tagged(b, tag("P", ""), |b| text(b, 12.0, 40.0, 10.0, "A page."));
        fill(b, Rect::new(40.0, 40.0, 80.0, 60.0), 0x000000ff);
    })
    .unwrap();
    w
}

fn annotated(set: impl FnOnce(&mut PdfWriter), highlight: bool) -> PdfWriter {
    let mut w = page(set);
    annotate(&mut w, highlight);
    w
}

/// The page's annotations.
fn annotations(doc: &Document) -> Vec<Dict> {
    let page = &doc.pages().unwrap()[0];
    let Some(list) = page.dict.get(b"Annots") else {
        return Vec::new();
    };
    let list = doc.store().resolve(list);
    let list = list.as_array().unwrap();
    list.iter()
        .map(|a| doc.store().resolve_dict(a).unwrap())
        .collect()
}

fn subtype(a: &Dict) -> String {
    let Some(Object::Name(n)) = a.get(b"Subtype") else {
        panic!("no subtype");
    };
    String::from_utf8_lossy(n.as_bytes()).into_owned()
}

fn numbers(o: &Object) -> Vec<f64> {
    let list = o.as_array().unwrap();
    list.iter().map(|v| v.as_f64().unwrap()).collect()
}

fn appearance(doc: &Document, a: &Dict) -> Stream {
    let looks = doc.store().resolve_dict(a.get(b"AP").unwrap()).unwrap();
    assert_eq!(looks.len(), 1, "a normal appearance alone");
    match doc.store().resolve(looks.get(b"N").unwrap()) {
        Object::Stream(s) => s,
        other => panic!("{other:?}"),
    }
}

/// Where the page shows what: x and y in points from the top left, and the
/// colour there.
const SHOWN: [(usize, usize, [u8; 3]); 16] = [
    // The highlight: yellow over the page, and black where it was.
    (120, 50, [255, 235, 59]),
    (60, 50, [0, 0, 0]),
    (165, 50, [255, 255, 255]),
    // The underline and the strikeout, and beside them.
    (100, 116, [46, 125, 50]),
    (100, 90, [255, 255, 255]),
    (100, 142, [211, 32, 47]),
    (100, 124, [255, 255, 255]),
    // Free text and the stamp, in their own colours.
    (230, 190, [224, 240, 255]),
    (262, 180, [198, 40, 40]),
    (340, 190, [255, 255, 255]),
    // Ink: its line, its dot, and between them.
    (100, 240, [0, 0, 255]),
    (200, 250, [0, 0, 255]),
    (175, 240, [255, 255, 255]),
    // The note: its sheet, a line on it, and its corner.
    (303, 50, [255, 216, 66]),
    (318, 58, [255, 255, 255]),
    (301, 58, [255, 255, 255]),
];

#[test]
fn every_kind_is_read_back() {
    let doc = open(&save(annotated(|_| {}, true)));
    let page_id = doc.pages().unwrap()[0].id.unwrap();
    let found = annotations(&doc);
    assert_eq!(found.iter().map(subtype).collect::<Vec<_>>(), KINDS);
    for a in &found {
        let kind = subtype(a);
        assert_eq!(a.get(b"F").unwrap().as_int().unwrap() & 4, 4, "{kind}");
        assert_eq!(a.get(b"P"), Some(&Object::Ref(page_id)), "{kind}");
        assert!(a.contains_key(b"Contents"), "{kind}");
        // The appearance fills the rectangle, unscaled.
        let look = appearance(&doc, a);
        let (rect, bbox) = (
            numbers(a.get(b"Rect").unwrap()),
            numbers(look.dict.get(b"BBox").unwrap()),
        );
        assert!((rect[2] - rect[0] - bbox[2]).abs() < 1e-3, "{kind}");
        assert!((rect[3] - rect[1] - bbox[3]).abs() < 1e-3, "{kind}");
        assert_eq!(&bbox[..2], [0.0, 0.0], "{kind}");
        assert!(!doc.store().decode_stream(&look).unwrap().data.is_empty());
    }
    // The page is as tall as A4 or whatever the report has: measure it.
    let height = numbers(doc.pages().unwrap()[0].dict.get(b"MediaBox").unwrap())[3];
    assert_eq!(
        numbers(found[1].get(b"QuadPoints").unwrap()),
        [
            40.0,
            height - 40.0,
            160.0,
            height - 40.0,
            40.0,
            height - 60.0,
            160.0,
            height - 60.0
        ]
    );
    let ink = doc.store().resolve(found[6].get(b"InkList").unwrap());
    let ink = ink.as_array().unwrap();
    assert_eq!(numbers(&ink[1]), [200.0, height - 250.0]);
    assert_eq!(found[0].get(b"Open"), Some(&Object::Bool(false)));
    assert!(found[0].contains_key(b"T"));
    assert!(found[4].contains_key(b"DA"));
    // No form, so nothing asks readers to make appearances.
    assert!(!doc.catalog().contains_key(b"AcroForm"));
}

#[test]
fn text_in_appearances_is_searchable() {
    let doc = open(&save(annotated(|_| {}, true)));
    let page = TextExtractor::new(&doc).page(0).unwrap();
    let text = page.text();
    assert!(
        text.contains("Please check குறிப்பு") && text.contains("PAID"),
        "{text}"
    );
}

#[test]
fn poppler_and_pdfjs_show_them() {
    let bytes = save(annotated(|_| {}, true));
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("acceptance");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("annotations.pdf");
    std::fs::write(&path, &bytes).unwrap();
    let mut expected = String::from("ltr pixels\n");
    for (x, y, [r, g, b]) in SHOWN {
        writeln!(expected, "{x} {y} {r} {g} {b}").unwrap();
    }
    std::fs::write(dir.join("annotations.txt"), expected).unwrap();

    let required = std::env::var_os("OTF_PDF_REQUIRE_TOOLS").is_some();
    if let Ok(out) = Command::new("qpdf").arg("--check").arg(&path).output() {
        assert!(out.status.success(), "{out:?}");
    } else {
        assert!(!required, "qpdf is not installed");
    }
    let Ok(out) = Command::new("pdftoppm")
        .args(["-r", "72", "-singlefile"])
        .arg(&path)
        .output()
    else {
        assert!(!required, "pdftoppm is not installed");
        return;
    };
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    // `P6`, width, height, 255, then the pixels.
    let head: Vec<&[u8]> = out.stdout.split(u8::is_ascii_whitespace).take(4).collect();
    let width: usize = String::from_utf8_lossy(head[1]).parse().unwrap();
    let start = head.iter().map(|f| f.len() + 1).sum::<usize>();
    for (x, y, color) in SHOWN {
        let at = start + (y * width + x) * 3;
        let got = &out.stdout[at..at + 3];
        assert!(
            got.iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 12),
            "at {x}, {y}: {got:?}, not {color:?}"
        );
    }
}

#[test]
fn a_look_keeps_its_own_unit_and_size() {
    // A page in millimetres, and a stamp in points on it.
    let mut scene = Scene::with_unit(SceneUnit::Millimeter);
    SceneBuilder::new(&mut scene).finish().unwrap();
    let mut w = writer(|_| {});
    w.add_scene(&scene, Size::new(100.0, 100.0)).unwrap();
    let stamp = stamp();
    let area = Rect::new(10.0, 10.0, 35.4, 22.7);
    let kind = AnnotationKind::Stamp {
        area,
        scene: &stamp,
    };
    w.add_annotation(0, &Annotation::new(kind, "Paid")).unwrap();
    let doc = open(&save(w));
    let look = appearance(&doc, &annotations(&doc)[0]);
    let bbox = numbers(look.dict.get(b"BBox").unwrap());
    // One inch by half: the area in points, not the stamp's 90 by 40.
    assert!((bbox[2] - 72.0).abs() < 1e-6 && (bbox[3] - 36.0).abs() < 1e-6);
    let content = doc.store().decode_stream(&look).unwrap().data;
    let content = String::from_utf8_lossy(&content);
    assert!(content.starts_with("1 0 0 -1 0 36 cm"), "{content:.60}");
}

#[test]
fn refusals_add_nothing() {
    let mut w = page(|_| {});
    let note = |x: f64| {
        let at = Point::new(x, 0.0);
        let (icon, open) = (NoteIcon::Note, true);
        AnnotationKind::Text { at, icon, open }
    };
    let flat = Rect::new(5.0, 5.0, 50.0, 5.0);
    let scene = stamp();
    let area = Rect::new(0.0, 0.0, 9.0, 9.0);
    let ink = |strokes, width| AnnotationKind::Ink { strokes, width };
    let dot = |x| vec![vec![Point::new(1.0, 1.0), Point::new(x, 1.0)]];
    for kind in [
        note(f64::NAN),
        AnnotationKind::Highlight(vec![]),
        AnnotationKind::Underline(vec![area, flat]),
        AnnotationKind::StrikeOut(vec![Rect::new(0.0, 0.0, f64::INFINITY, 1.0)]),
        AnnotationKind::Stamp {
            area: flat,
            scene: &scene,
        },
        AnnotationKind::FreeText {
            area,
            scene: &scene,
            font_size: 0.0,
        },
        ink(vec![], 1.0),
        ink(vec![vec![]], 1.0),
        ink(dot(2.0), 0.0),
        ink(dot(f64::NAN), 1.0),
    ] {
        let err = w
            .add_annotation(0, &Annotation::new(kind.clone(), "x"))
            .unwrap_err();
        assert!(
            matches!(err, Error::InvalidAnnotation(_)),
            "{kind:?}: {err}"
        );
    }
    let err = w.add_annotation(3, &Annotation::new(note(1.0), "x"));
    assert!(matches!(err, Err(Error::InvalidPage(3))));
    let unitless = look(SceneUnit::Logical, |_| {});
    let kind = AnnotationKind::Stamp {
        area,
        scene: &unitless,
    };
    let err = w.add_annotation(0, &Annotation::new(kind, "x"));
    assert!(matches!(err, Err(Error::UnitRequired)));
    assert!(annotations(&open(&save(w))).is_empty());
}

#[test]
fn they_meet_pdfa() {
    for (profile, flavour) in [
        (PdfA::A1b, "1b"),
        (PdfA::A1a, "1a"),
        (PdfA::A2b, "2b"),
        (PdfA::A2a, "2a"),
        (PdfA::A3a, "3a"),
    ] {
        let highlight = profile.part() > 1;
        let w = annotated(|w| w.set_pdfa_profile(profile).unwrap(), highlight);
        write(flavour, "pass-annotations.pdf", &save(w));
    }
}

#[test]
fn part_1_refuses_a_highlight_by_name() {
    let w = annotated(|w| w.set_pdfa_profile(PdfA::A1b).unwrap(), true);
    let Err(Error::NotArchival(_, found)) = w.finish() else {
        panic!("not refused");
    };
    let found: Vec<String> = found.iter().map(Violation::to_string).collect();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("an annotation on page 1 uses transparency: a blend mode"),
        "{found:?}"
    );
}

/// Every element of the tree, outermost first.
fn roles(e: &StructureElement, out: &mut Vec<(String, usize)>) {
    let objects = e
        .children
        .iter()
        .filter(|c| matches!(c, StructureNode::Object { .. }))
        .count();
    out.push((e.role.clone(), objects));
    for c in &e.children {
        if let StructureNode::Element(e) = c {
            roles(e, out);
        }
    }
}

#[test]
fn they_are_in_the_structure_and_meet_pdfua() {
    let ua = |w: &mut PdfWriter| w.set_ua_profile(UaProfile::Ua1).unwrap();
    let bytes = save(annotated(ua, true));
    write("ua1", "pass-annotations.pdf", &bytes);
    let doc = open(&bytes);
    let mut found = Vec::new();
    for e in doc.structure().unwrap() {
        roles(&e, &mut found);
    }
    let annots = found.iter().filter(|(r, n)| r == "Annot" && *n == 1);
    assert_eq!(annots.count(), 7, "{found:?}");
    assert!(
        annotations(&doc)
            .iter()
            .all(|a| a.contains_key(b"StructParent"))
    );

    // One without contents is refused, by name.
    let mut w = page(ua);
    let area = vec![Rect::new(0.0, 0.0, 9.0, 9.0)];
    let silent = Annotation::new(AnnotationKind::Underline(area), "");
    w.add_annotation(0, &silent).unwrap();
    let Err(Error::NotAccessible(_, found)) = w.finish() else {
        panic!("not refused");
    };
    assert_eq!(found.len(), 1, "{found:?}");
    let found = found[0].to_string();
    assert!(
        found.contains("an annotation on page 1 has no contents") && found.contains("7.18.1"),
        "{found}"
    );
}
