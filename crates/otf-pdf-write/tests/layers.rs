//! Layers (optional content) end to end: what a scene puts in one is marked
//! `/OC`, the catalog says which show, poppler hides those that do not, and
//! the profiles take them or refuse them. The PDF/A and PDF/UA files are for
//! `scripts/check-verapdf.sh`, and one is for `scripts/check-pdfjs.mjs`.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    dead_code
)]

use std::path::PathBuf;
use std::process::Command;

use otf_pdf_doc::{Document, PdfA};
use otf_pdf_syntax::{Dict, Object};
use otf_pdf_write::color::BlendMode;
use otf_pdf_write::geom::{Affine, Rect};
use otf_pdf_write::scene::{ContentTag, LayerOptions, SceneBuilder};
use otf_pdf_write::{
    Annotation, AnnotationKind, Error, LAYER_ROLE, Layer, PageMode, PdfWriter, UaProfile,
};

mod report;
use report::{fill, open, save, tag, tagged, text, write, writer};

const RED: u32 = 0xff0000ff;
const BLUE: u32 = 0x0000ffff;
const GREEN: u32 = 0x00ff00ff;

fn inside(b: &mut SceneBuilder<'_>, id: &str, draw: impl FnOnce(&mut SceneBuilder<'_>)) {
    let layer = ContentTag {
        role: Some(LAYER_ROLE),
        id: Some(id),
        ..ContentTag::default()
    };
    tagged(b, layer, draw);
}

/// Three layers: `on` shows, `off` does not, `kept` shows and is locked.
fn layered(set: impl FnOnce(&mut PdfWriter)) -> PdfWriter {
    let mut w = writer(set);
    w.add_layer("on", Layer::new("Shown காட்டு")).unwrap();
    w.add_layer("off", Layer::new("Hidden").hidden()).unwrap();
    w.add_layer("kept", Layer::new("Kept").locked()).unwrap();
    w
}

/// Squares 30 a side in a row, each in the layers its place says.
fn squares(b: &mut SceneBuilder<'_>) {
    let square = |b: &mut SceneBuilder<'_>, i: u32, color| {
        let x = f64::from(i) * 40.0;
        fill(b, Rect::new(x, 0.0, x + 30.0, 30.0), color);
    };
    square(b, 0, GREEN);
    inside(b, "on", |b| square(b, 1, RED));
    inside(b, "off", |b| square(b, 2, RED));
    inside(b, "kept", |b| {
        square(b, 3, RED);
        // Hidden inside one that shows, and the other way about.
        inside(b, "off", |b| square(b, 4, RED));
        square(b, 5, BLUE);
    });
    inside(b, "off", |b| {
        inside(b, "on", |b| square(b, 6, RED));
        // A group is hidden with the layer it is in.
        let options = LayerOptions {
            blend: BlendMode::Multiply,
            alpha: 0.5,
            ..LayerOptions::default()
        };
        b.push_layer_with(&options, Affine::IDENTITY, None).unwrap();
        square(b, 7, RED);
        b.pop_layer().unwrap();
    });
    // A layer inside a group is hidden without it.
    let options = LayerOptions {
        isolated: true,
        ..LayerOptions::default()
    };
    b.push_layer_with(&options, Affine::IDENTITY, None).unwrap();
    square(b, 8, BLUE);
    inside(b, "off", |b| square(b, 9, RED));
    b.pop_layer().unwrap();
}

/// What the row of squares shows.
const SHOWN: [[u8; 3]; 10] = [
    [0, 255, 0],
    [255, 0, 0],
    [255; 3],
    [255, 0, 0],
    [255; 3],
    [0, 0, 255],
    [255; 3],
    [255; 3],
    [0, 0, 255],
    [255; 3],
];

fn properties(doc: &Document) -> Dict {
    let page = &doc.pages().unwrap()[0];
    let store = doc.store();
    let resources = store
        .resolve_dict(page.dict.get(b"Resources").unwrap())
        .unwrap();
    store
        .resolve_dict(resources.get(b"Properties").unwrap())
        .unwrap()
}

fn content(doc: &Document) -> String {
    let page = &doc.pages().unwrap()[0];
    let Object::Stream(s) = doc.store().resolve(page.dict.get(b"Contents").unwrap()) else {
        panic!("no content");
    };
    String::from_utf8_lossy(&doc.store().decode_stream(&s).unwrap().data).into_owned()
}

/// The first page at 72 dpi, or `None` without poppler.
fn render(bytes: &[u8], name: &str) -> Option<impl Fn(usize, usize) -> [u8; 3]> {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("layers");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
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
        return None;
    };
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let head: Vec<&[u8]> = out.stdout.split(u8::is_ascii_whitespace).take(4).collect();
    let width: usize = String::from_utf8_lossy(head[1]).parse().unwrap();
    let start = head.iter().map(|f| f.len() + 1).sum::<usize>();
    let pixels = out.stdout;
    Some(move |x: usize, y: usize| {
        let at = start + (y * width + x) * 3;
        [pixels[at], pixels[at + 1], pixels[at + 2]]
    })
}

fn row() -> PdfWriter {
    let mut w = layered(|_| {});
    report::page(&mut w, |b| {
        b.push_layer(BlendMode::SrcOver, 1.0, Affine::scale(0.8), None)
            .unwrap();
        b.pop_layer().unwrap();
        squares(b);
    })
    .unwrap();
    w
}

#[test]
fn poppler_hides_what_is_off() {
    let bytes = save(row());
    if let Some(at) = render(&bytes, "row.pdf") {
        for (i, color) in SHOWN.iter().enumerate() {
            assert_eq!(at(i * 40 + 15, 15), *color, "square {i}");
        }
    }
    // pdf.js too.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("acceptance");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("layers.pdf"), &bytes).unwrap();
    let lines: String = SHOWN
        .iter()
        .enumerate()
        .map(|(i, [r, g, b])| format!("{} 15 {r} {g} {b}\n", i * 40 + 15))
        .collect();
    std::fs::write(dir.join("layers.txt"), format!("ltr pixels\n{lines}")).unwrap();
}

#[test]
fn the_catalog_says_which_show() {
    let mut w = row();
    w.set_page_mode(PageMode::Layers);
    let doc = open(&save(w));
    let store = doc.store();
    let oc = store
        .resolve_dict(doc.catalog().get(b"OCProperties").unwrap())
        .unwrap();
    let all = oc.get(b"OCGs").unwrap().as_array().unwrap().to_vec();
    let names: Vec<Object> = all
        .iter()
        .map(|g| {
            let g = store.resolve_dict(g).unwrap();
            assert_eq!(g.get(b"Type"), Some(&Object::Name("OCG".into())));
            g.get(b"Name").unwrap().clone()
        })
        .collect();
    assert_eq!(names.len(), 3);
    assert!(matches!(&names[1], Object::String(s) if s.bytes == b"Hidden"));
    let default = store.resolve_dict(oc.get(b"D").unwrap()).unwrap();
    assert_eq!(default.get(b"Order").unwrap().as_array(), Some(&all[..]));
    assert_eq!(default.get(b"OFF").unwrap().as_array(), Some(&all[1..2]));
    assert_eq!(default.get(b"Locked").unwrap().as_array(), Some(&all[2..]));
    // What the content names are the same groups.
    let properties = properties(&doc);
    for (i, group) in all.iter().enumerate() {
        assert_eq!(properties.get(format!("OC{i}").as_bytes()), Some(group));
    }
}

#[test]
fn layers_alone_are_no_structure() {
    let doc = open(&save(row()));
    assert!(!doc.is_tagged());
    let content = content(&doc);
    assert_eq!(content.matches("/OC /OC").count(), 6, "{content}");
    assert_eq!(
        content.matches("BDC").count(),
        content.matches("EMC").count()
    );
    assert!(!content.contains("Artifact") && !content.contains("MCID"));
}

#[test]
fn a_document_without_layers_has_none() {
    let mut w = writer(|_| {});
    report::page(&mut w, |b| fill(b, Rect::new(0.0, 0.0, 9.0, 9.0), RED)).unwrap();
    let doc = open(&save(w));
    assert!(!doc.catalog().contains_key(b"OCProperties"));
    assert!(!content(&doc).contains("BDC"));
}

/// Tags and layers inside each other, and a stamp with a hidden part.
fn tagged_page(w: &mut PdfWriter) {
    report::page(w, |b| {
        tagged(b, tag("P", "one"), |b| {
            text(b, 12.0, 40.0, 40.0, "Always.");
            inside(b, "off", |b| text(b, 12.0, 40.0, 60.0, "Hidden."));
        });
        inside(b, "on", |b| {
            tagged(b, tag("P", "two"), |b| {
                text(b, 12.0, 40.0, 80.0, "Shown.");
            });
            fill(b, Rect::new(40.0, 100.0, 80.0, 140.0), RED);
        });
    })
    .unwrap();
}

#[test]
fn structure_and_layers_go_together() {
    let ua = |w: &mut PdfWriter| w.set_ua_profile(UaProfile::Ua1).unwrap();
    for (flavour, profile) in [
        ("ua1", None),
        ("2a", Some(PdfA::A2a)),
        ("3b", Some(PdfA::A3b)),
    ] {
        let mut w = layered(|w| match profile {
            None => ua(w),
            Some(p) => w.set_pdfa_profile(p).unwrap(),
        });
        tagged_page(&mut w);
        let bytes = save(w);
        write(flavour, "pass-layers.pdf", &bytes);
        let doc = open(&bytes);
        let content = content(&doc);
        assert_eq!(content.matches("BDC").count(), 5, "{content}");
        // Two sequences of the first paragraph, one of the second.
        assert_eq!(content.matches("/MCID").count(), 3, "{content}");
        if let Some(at) = render(&bytes, &format!("{flavour}.pdf")) {
            assert_eq!(at(60, 120), [255, 0, 0]);
            // Nothing of the hidden line.
            let hidden = (40..90).flat_map(|x| (60..75).map(move |y| (x, y)));
            assert!(hidden.into_iter().all(|(x, y)| at(x, y) == [255; 3]));
        }
    }
}

#[test]
fn an_annotation_may_have_layers() {
    let mut scene = otf_pdf_write::scene::Scene::with_unit(otf_pdf_write::scene::SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    fill(&mut b, Rect::new(0.0, 0.0, 40.0, 40.0), GREEN);
    inside(&mut b, "off", |b| {
        fill(b, Rect::new(0.0, 0.0, 20.0, 40.0), RED);
    });
    b.finish().unwrap();
    let kind = AnnotationKind::Stamp {
        area: Rect::new(0.0, 0.0, 40.0, 40.0),
        scene: &scene,
    };
    let stamp = Annotation::new(kind, "Stamp");
    let mut w = layered(|_| {});
    report::page(&mut w, |_| {}).unwrap();
    w.add_annotation(0, &stamp).unwrap();
    if let Some(at) = render(&save(w), "stamp.pdf") {
        assert_eq!(at(10, 20), [0, 255, 0]);
    }
    // The layer must be the writer's.
    let mut w = writer(|_| {});
    report::page(&mut w, |_| {}).unwrap();
    let err = w.add_annotation(0, &stamp).unwrap_err();
    assert!(matches!(err, Error::UnknownLayer(id) if id == "off"));
}

#[test]
fn refusals() {
    let mut w = layered(|_| {});
    for (id, name) in [("", "x"), ("x", ""), ("on", "Again")] {
        let err = w.add_layer(id, Layer::new(name)).unwrap_err();
        assert!(matches!(err, Error::InvalidCatalog(_)), "{id:?} {name:?}");
    }
    let err = report::page(&mut w, |b| inside(b, "nowhere", |_| {})).unwrap_err();
    assert_eq!(err.to_string(), "there is no layer with the ID \"nowhere\"");
    let nameless = ContentTag::role(LAYER_ROLE);
    let err = report::page(&mut w, |b| tagged(b, nameless, |_| {})).unwrap_err();
    assert!(matches!(err, Error::UnknownLayer(id) if id.is_empty()));
    // PDF 1.4, and so PDF/A-1, has no layers.
    let mut w = layered(|w| w.set_pdfa_profile(PdfA::A1b).unwrap());
    report::page(&mut w, |_| {}).unwrap();
    let err = w.finish().unwrap_err().to_string();
    assert!(err.contains("has optional content (layers)"), "{err}");
}
