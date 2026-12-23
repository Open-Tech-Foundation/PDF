//! How a created document is numbered, addressed and opened (DECISIONS.md
//! D51): set on the writer, saved, read back through otf-pdf, and through
//! poppler and qpdf when installed.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::path::PathBuf;
use std::process::Command;

use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::{Object, OpenOptions};
use otf_pdf_write::geom::{Point, Rect, Size};
use otf_pdf_write::scene::{Scene, SceneUnit};
use otf_pdf_write::{
    Bookmark, Duplex, Error, LabelStyle, PageLabels, PageLayout, PageMode, PdfWriter, Target,
    ViewerPreferences,
};

/// A writer with `n` blank pages of 100 × 200 points.
fn writer(n: usize) -> PdfWriter {
    let mut w = PdfWriter::new();
    for _ in 0..n {
        w.add_scene(&Scene::with_unit(SceneUnit::Point), Size::new(100.0, 200.0))
            .unwrap();
    }
    w
}

fn save(w: PdfWriter) -> Vec<u8> {
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// Everything set at once.
fn report() -> Vec<u8> {
    let mut w = writer(5);
    w.set_page_labels(vec![
        PageLabels::new(0, LabelStyle::LowerRoman),
        PageLabels::new(2, LabelStyle::Decimal),
        PageLabels::new(4, LabelStyle::UpperLetters).with_prefix("App-"),
    ])
    .unwrap();
    w.add_named_destination("totals", 3, Some(Point::new(10.0, 50.0)))
        .unwrap();
    w.add_named_destination("appendix", 4, None).unwrap();
    w.add_named_destination("முடிவு", 1, None).unwrap();
    w.add_link(
        0,
        Rect::new(10.0, 10.0, 50.0, 20.0),
        Target::named("totals"),
    )
    .unwrap();
    w.set_bookmarks(vec![Bookmark::new("Appendix", Target::named("appendix"))]);
    let mut prefs = ViewerPreferences::default();
    prefs.display_doc_title = true;
    prefs.hide_toolbar = true;
    prefs.print_actual_size = true;
    prefs.right_to_left = true;
    prefs.duplex = Some(Duplex::FlipShortEdge);
    w.set_viewer_preferences(prefs).unwrap();
    w.set_page_mode(PageMode::Outlines);
    w.set_page_layout(PageLayout::TwoColumnRight);
    w.set_open_action(Target::page_at(2, Point::new(0.0, 40.0)))
        .unwrap();
    save(w)
}

#[test]
fn the_catalog_reads_back() {
    let doc = open(&report());
    assert_eq!(
        doc.page_label_texts().unwrap(),
        ["i", "ii", "1", "2", "App-A"]
    );
    assert_eq!(doc.page_mode(), Some(PageMode::Outlines));
    assert_eq!(doc.page_layout(), Some(PageLayout::TwoColumnRight));
    let prefs = doc.viewer_preferences();
    assert!(prefs.display_doc_title && prefs.hide_toolbar && prefs.print_actual_size);
    assert!(prefs.right_to_left && !prefs.fit_window);
    assert_eq!(prefs.duplex, Some(Duplex::FlipShortEdge));

    let pages = doc.pages().unwrap();
    let check = |dest: &Object, page: usize, x: f64, y: f64| {
        let number = |o: &Object| match o {
            Object::Int(i) => *i as f64,
            Object::Real(r) => *r,
            other => panic!("{other:?}"),
        };
        let a = dest.as_array().unwrap();
        assert_eq!(a[0], Object::Ref(pages[page].id.unwrap()), "{dest:?}");
        assert_eq!(a[1], Object::Name("XYZ".into()));
        assert_eq!((number(&a[2]), number(&a[3])), (x, y));
    };
    // 40 and 50 units down a page 200 high.
    check(&doc.open_action().unwrap(), 2, 0.0, 160.0);
    let dests = doc.named_destinations().unwrap();
    assert_eq!(dests.len(), 3);
    let totals = &dests.iter().find(|(n, _)| n == b"totals").unwrap().1;
    check(totals, 3, 10.0, 150.0);

    let Object::Array(annots) = doc.store().resolve(pages[0].dict.get(b"Annots").unwrap()) else {
        panic!("no annotations");
    };
    let link = doc.store().resolve_dict(&annots[0]).unwrap();
    let Some(Object::String(name)) = link.get(b"Dest") else {
        panic!("{link:?}");
    };
    assert_eq!(name.bytes, b"totals");
    let Some(Object::String(name)) = &doc.outlines().unwrap()[0].dest else {
        panic!("not a named destination");
    };
    assert_eq!(name.bytes, b"appendix");
}

#[test]
fn a_document_that_sets_nothing_has_none_of_it() {
    let catalog = open(&save(writer(1))).catalog();
    for key in [
        &b"PageLabels"[..],
        b"Names",
        b"ViewerPreferences",
        b"PageMode",
        b"PageLayout",
        b"OpenAction",
    ] {
        assert!(catalog.get(key).is_none(), "{}", key.escape_ascii());
    }
}

#[test]
fn opening_at_a_named_destination_is_a_goto() {
    let mut w = writer(1);
    w.add_named_destination("start", 0, None).unwrap();
    w.set_open_action(Target::named("start")).unwrap();
    let Some(Object::Dict(action)) = open(&save(w)).open_action() else {
        panic!("not an action");
    };
    assert_eq!(action.get_name(b"S"), Some(&b"GoTo"[..]));
}

#[test]
fn mistakes_are_refused() {
    let mut w = writer(1);
    assert!(matches!(
        w.add_named_destination("", 0, None),
        Err(Error::InvalidDestination(_))
    ));
    w.add_named_destination("a", 0, None).unwrap();
    assert!(matches!(
        w.add_named_destination("a", 0, None),
        Err(Error::InvalidDestination(_))
    ));
    assert!(matches!(
        w.set_open_action(Target::uri("https://example.com")),
        Err(Error::InvalidCatalog(_))
    ));
    let d = LabelStyle::Decimal;
    assert!(
        w.set_page_labels(vec![PageLabels::new(0, d).starting_at(0)])
            .is_err()
    );
    assert!(
        w.set_page_labels(vec![PageLabels::new(0, d), PageLabels::new(0, d)])
            .is_err()
    );
    let mut prefs = ViewerPreferences::default();
    prefs.after_full_screen = Some(PageMode::Attachments);
    assert!(w.set_viewer_preferences(prefs).is_err());

    // Pages and names are known only at the end.
    let finish = |change: fn(&mut PdfWriter)| {
        let mut w = writer(1);
        change(&mut w);
        w.finish().unwrap_err()
    };
    let err = finish(|w| w.add_named_destination("far", 3, None).unwrap());
    assert!(matches!(err, Error::InvalidPage(3)));
    let err = finish(|w| {
        w.set_page_labels(vec![PageLabels::new(1, LabelStyle::Decimal)])
            .unwrap();
    });
    assert!(matches!(err, Error::InvalidPage(1)));
    let err = finish(|w| w.set_open_action(Target::named("nowhere")).unwrap());
    assert!(matches!(&err, Error::UnknownDestination(n) if n == "nowhere"));
    let err = finish(|w| w.set_bookmarks(vec![Bookmark::new("x", Target::named("y"))]));
    assert_eq!(err.to_string(), "there is no destination named \"y\"");
}

/// `report()` on disk, for other tools to read.
fn report_file(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("otf-pdf-write-catalog-{name}.pdf"));
    std::fs::write(&path, report()).unwrap();
    path
}

#[test]
fn poppler_lists_the_named_destinations() {
    let Ok(out) = Command::new("pdfinfo")
        .arg("-dests")
        .arg(report_file("dests"))
        .output()
    else {
        return;
    };
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let line = |name: &str| {
        text.lines()
            .find(|l| l.contains(&format!("\"{name}\"")))
            .unwrap_or_else(|| panic!("no {name} in {text}"))
            .to_owned()
    };
    let totals = line("totals");
    assert!(totals.trim_start().starts_with('4'), "{totals}");
    assert!(totals.contains("XYZ") && totals.contains("150"), "{totals}");
    assert!(line("appendix").trim_start().starts_with('5'));
}

/// What poppler-glib, which viewers such as Evince read documents with,
/// makes of the catalog. Exits 77 without it.
const GLIB: &str = r#"
import sys
try:
    import gi
    gi.require_version("Poppler", "0.18")
    from gi.repository import Poppler, GLib
except Exception:
    sys.exit(77)
d = Poppler.Document.new_from_file(GLib.filename_to_uri(sys.argv[1], None), None)
print(",".join(d.get_page(i).get_label() for i in range(d.get_n_pages())))
print(d.get_page_mode().value_nick)
print(d.get_page_layout().value_nick)
print(d.get_print_scaling().value_nick, d.get_print_duplex().value_nick)
dest = d.find_dest("totals")
print(dest.page_num, dest.left, dest.top)
"#;

#[test]
fn poppler_reads_labels_modes_and_preferences() {
    let Ok(out) = Command::new("python3")
        .args(["-c", GLIB])
        .arg(report_file("glib"))
        .output()
    else {
        return;
    };
    if out.status.code() == Some(77) {
        return;
    }
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "i,ii,1,2,App-A");
    assert_eq!(lines[1], "use-outlines");
    assert_eq!(lines[2], "two-column-right");
    // The rest of the preferences poppler-glib does not report: its
    // `viewer-preferences` property is always unset.
    assert_eq!(lines[3], "none duplex-flip-short-edge");
    assert_eq!(lines[4], "4 10.0 150.0");
}

#[test]
fn qpdf_finds_nothing_wrong() {
    let Ok(out) = Command::new("qpdf")
        .arg("--check")
        .arg(report_file("qpdf"))
        .output()
    else {
        return;
    };
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
