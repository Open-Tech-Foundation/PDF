//! Page labels, named destinations and viewer entries of the catalog, set,
//! saved, reopened and read back, and read from files written elsewhere.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use otf_pdf_doc::{
    Document, Duplex, LabelStyle, PageLabels, PageLayout, PageMode, SaveMode, SaveOptions,
    ViewerPreferences,
};
use otf_pdf_syntax::{Dict, Name, Object, OpenOptions};

/// A document of `n` blank pages.
fn document(n: usize) -> Document {
    let mut doc = Document::new().unwrap();
    let mut page = Dict::new();
    page.insert("MediaBox", [0i64, 0, 100, 100].map(Object::Int).to_vec());
    doc.add_pages(vec![page; n]).unwrap();
    doc
}

fn reopen(doc: &Document, mode: SaveMode) -> Document {
    let options = SaveOptions {
        mode,
        ..Default::default()
    };
    Document::open(doc.save(&options).unwrap(), OpenOptions::default()).unwrap()
}

/// A document whose catalog has `entries`, written by hand.
fn with_catalog(entries: &str) -> Document {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for body in [
        format!("<< /Type /Catalog /Pages 2 0 R {entries} >>"),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 /MediaBox [0 0 9 9] >>".into(),
        "<< /Type /Page /Parent 2 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R >>".into(),
        // A number tree with kids, one of them the tree itself.
        "<< /Kids [7 0 R 6 0 R 8 0 R] >>".into(),
        "<< /Nums [0 << /S /r /St 4 >>] /Limits [0 0] >>".into(),
        "<< /Nums [2 << /P (App-) /S /A >>] /Limits [2 2] >>".into(),
    ] {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{body}\nendobj\n", offsets.len()).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).bytes());
    for o in &offsets {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        )
        .bytes(),
    );
    Document::open(out, OpenOptions::default()).unwrap()
}

#[test]
fn page_labels_round_trip() {
    let mut doc = document(7);
    let ranges = vec![
        PageLabels::new(0, LabelStyle::LowerRoman),
        PageLabels::new(2, LabelStyle::Decimal),
        PageLabels::new(4, LabelStyle::UpperLetters)
            .with_prefix("Añexo-")
            .starting_at(26),
        PageLabels {
            style: None,
            ..PageLabels::new(6, LabelStyle::Decimal).with_prefix("Back")
        },
    ];
    // Given in any order.
    let mut shuffled = ranges.clone();
    shuffled.reverse();
    doc.set_page_labels(&shuffled).unwrap();
    for mode in [SaveMode::Full, SaveMode::Incremental] {
        let again = reopen(&doc, mode);
        assert_eq!(again.page_labels().unwrap(), ranges, "{mode:?}");
        assert_eq!(
            again.page_label_texts().unwrap(),
            ["i", "ii", "1", "2", "Añexo-Z", "Añexo-AA", "Back"]
        );
    }
    doc.set_page_labels(&[]).unwrap();
    let again = reopen(&doc, SaveMode::Full);
    assert!(again.catalog().get(b"PageLabels").is_none());
    assert_eq!(again.page_label_texts().unwrap()[6], "7");
}

#[test]
fn pages_before_the_first_range_are_numbered_from_one() {
    let mut doc = document(3);
    doc.set_page_labels(&[PageLabels::new(2, LabelStyle::UpperRoman)])
        .unwrap();
    // The tree labels page 0, as the specification requires.
    assert_eq!(doc.page_labels().unwrap()[0].start, 0);
    assert_eq!(doc.page_label_texts().unwrap(), ["1", "2", "I"]);
}

#[test]
fn bad_page_labels_are_refused_and_change_nothing() {
    let mut doc = document(2);
    let good = [PageLabels::new(0, LabelStyle::LowerRoman)];
    doc.set_page_labels(&good).unwrap();
    let d = LabelStyle::Decimal;
    for bad in [
        vec![PageLabels::new(2, d)],
        vec![PageLabels::new(1, d), PageLabels::new(1, d)],
        vec![PageLabels::new(0, d).starting_at(0)],
    ] {
        assert!(doc.set_page_labels(&bad).is_err(), "{bad:?}");
        assert_eq!(doc.page_labels().unwrap(), good);
    }
}

#[test]
fn labels_written_elsewhere_are_read() {
    let doc = with_catalog("/PageLabels 6 0 R");
    assert_eq!(doc.page_label_texts().unwrap(), ["iv", "v", "App-A"]);
    // Nonsense reads as no labels.
    for entries in [
        "/PageLabels 7",
        "/PageLabels << /Nums [(a) << >> -1 << >> 1] >>",
    ] {
        let doc = with_catalog(entries);
        assert_eq!(doc.page_label_texts().unwrap(), ["1", "2", "3"]);
    }
}

#[test]
fn named_destinations_are_added_beside_those_there() {
    let mut doc = with_catalog(
        "/Dests << /old [3 0 R /Fit] /moved [3 0 R /Fit] >> \
         /Names << /Dests << /Names [(kept) [4 0 R /Fit]] >> >>",
    );
    let page = Object::Ref(doc.pages().unwrap()[2].id.unwrap());
    let fit = |page: &Object| Object::Array(vec![page.clone(), Object::Name(Name::from("Fit"))]);
    doc.add_named_destinations(vec![
        (b"new".to_vec(), fit(&page)),
        (b"moved".to_vec(), fit(&page)),
    ])
    .unwrap();
    let mut dests = reopen(&doc, SaveMode::Incremental)
        .named_destinations()
        .unwrap();
    dests.sort_by(|a, b| a.0.cmp(&b.0));
    let names: Vec<&[u8]> = dests.iter().map(|(n, _)| n.as_slice()).collect();
    assert_eq!(names, [&b"kept"[..], b"moved", b"new", b"old"]);
    assert_eq!(dests[1].1, fit(&page), "replaced, not doubled");
    for bad in [(Vec::new(), fit(&page)), (b"x".to_vec(), Object::Int(1))] {
        assert!(doc.add_named_destinations(vec![bad]).is_err());
    }
}

#[test]
fn viewer_entries_round_trip() {
    let mut doc = document(1);
    assert_eq!(doc.viewer_preferences(), ViewerPreferences::default());
    let mut prefs = ViewerPreferences::default();
    prefs.hide_toolbar = true;
    prefs.hide_menubar = true;
    prefs.hide_window_ui = true;
    prefs.fit_window = true;
    prefs.center_window = true;
    prefs.display_doc_title = true;
    prefs.right_to_left = true;
    prefs.print_actual_size = true;
    prefs.after_full_screen = Some(PageMode::Outlines);
    prefs.duplex = Some(Duplex::FlipLongEdge);
    doc.set_viewer_preferences(&prefs).unwrap();
    doc.set_page_mode(Some(PageMode::FullScreen)).unwrap();
    doc.set_page_layout(Some(PageLayout::TwoPageRight)).unwrap();
    let again = reopen(&doc, SaveMode::Full);
    assert_eq!(again.viewer_preferences(), prefs);
    assert_eq!(again.page_mode(), Some(PageMode::FullScreen));
    assert_eq!(again.page_layout(), Some(PageLayout::TwoPageRight));

    let mut bad = prefs;
    bad.after_full_screen = Some(PageMode::FullScreen);
    assert!(doc.set_viewer_preferences(&bad).is_err());
    assert_eq!(doc.viewer_preferences(), prefs);

    // Back to the defaults leaves nothing behind.
    doc.set_viewer_preferences(&ViewerPreferences::default())
        .unwrap();
    doc.set_page_mode(None).unwrap();
    doc.set_page_layout(None).unwrap();
    for key in [&b"ViewerPreferences"[..], b"PageMode", b"PageLayout"] {
        assert!(doc.catalog().get(key).is_none());
    }
}

#[test]
fn unknown_viewer_entries_are_kept_and_nonsense_is_absent() {
    let mut doc = with_catalog(
        "/PageMode /Sideways /PageLayout 3 /OpenAction (x) \
         /ViewerPreferences << /NumCopies 2 /HideToolbar 1 /FitWindow true /Duplex /Maybe >>",
    );
    assert_eq!(doc.page_mode(), None);
    assert_eq!(doc.page_layout(), None);
    assert_eq!(doc.open_action(), None);
    let mut expected = ViewerPreferences::default();
    expected.fit_window = true;
    assert_eq!(doc.viewer_preferences(), expected);
    doc.set_viewer_preferences(&ViewerPreferences::default())
        .unwrap();
    let kept = doc
        .store()
        .resolve_dict(doc.catalog().get(b"ViewerPreferences").unwrap());
    assert_eq!(kept.unwrap().get(b"NumCopies"), Some(&Object::Int(2)));
}

#[test]
fn an_open_action_is_a_destination_or_an_action() {
    let mut doc = document(1);
    let page = doc.pages().unwrap()[0].id.unwrap();
    let dest = Object::Array(vec![Object::Ref(page), Object::Name(Name::from("Fit"))]);
    doc.set_open_action(Some(dest.clone())).unwrap();
    assert_eq!(
        reopen(&doc, SaveMode::Incremental).open_action(),
        Some(dest)
    );
    assert!(doc.set_open_action(Some(Object::Int(3))).is_err());
    assert!(doc.open_action().is_some());
    doc.set_open_action(None).unwrap();
    assert_eq!(doc.open_action(), None);
}
