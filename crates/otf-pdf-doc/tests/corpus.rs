//! Phase 1 acceptance over the external corpus: every file opens and its
//! pages are enumerated, and the page count matches poppler's
//! (`corpus/reference/pages.tsv`) wherever poppler has one. Failures are
//! tracked in `corpus/baseline/pages.txt`, which may only shrink.
// Helpers here are test code too; clippy only exempts `#[test]` bodies.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::fs;

use otf_pdf_doc::Document;
use otf_pdf_syntax::OpenOptions;

#[path = "../../otf-pdf-syntax/tests/support/mod.rs"]
mod support;
use support::{against_baseline, corpus, passwords};

fn reference_counts() -> HashMap<String, usize> {
    fs::read_to_string(corpus().join("reference/pages.tsv"))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let (key, count) = l.split_once('\t')?;
            Some((key.to_owned(), count.parse().ok()?))
        })
        .collect()
}

#[test]
fn external_corpus_pages() {
    let passwords = passwords();
    let reference = reference_counts();
    against_baseline("pages", |key, bytes| {
        let options = OpenOptions {
            password: passwords
                .get(key)
                .map(|p| p.as_bytes().to_vec())
                .unwrap_or_default(),
            ..OpenOptions::default()
        };
        let Ok(doc) = Document::open(bytes.to_vec(), options) else {
            return false;
        };
        let Ok(count) = doc.page_count() else {
            return false;
        };
        match reference.get(key) {
            Some(&expected) => count == expected,
            None => count > 0,
        }
    });
}

/// Every page's decoded content, or `None` if any of it cannot be decoded.
fn page_contents(doc: &Document) -> Option<Vec<Vec<u8>>> {
    use otf_pdf_syntax::Object;
    let store = doc.store();
    doc.pages()
        .ok()?
        .iter()
        .map(|p| {
            let contents = store.resolve(p.dict.get(b"Contents").unwrap_or(&Object::Null));
            let parts: Vec<Object> = match contents {
                Object::Array(items) => items.iter().map(|i| store.resolve(i)).collect(),
                other => vec![other],
            };
            let mut bytes = Vec::new();
            for part in parts {
                if let Object::Stream(s) = part {
                    bytes.extend(store.decode_stream(&s).ok()?.data);
                }
            }
            Some(bytes)
        })
        .collect()
}

/// Phase 2 acceptance: open → full save → open keeps the page count and
/// every page's content bytes; an incremental save (where allowed) keeps the
/// original bytes as an exact prefix.
#[test]
fn external_corpus_round_trip() {
    use otf_pdf_doc::{SaveMode, SaveOptions};
    let passwords = passwords();
    against_baseline("roundtrip", |key, bytes| {
        let open = |b: Vec<u8>| {
            Document::open(
                b,
                OpenOptions {
                    password: passwords
                        .get(key)
                        .map(|p| p.as_bytes().to_vec())
                        .unwrap_or_default(),
                    ..OpenOptions::default()
                },
            )
        };
        let Ok(doc) = open(bytes.to_vec()) else {
            return false;
        };
        let before = page_contents(&doc);
        let Ok(saved) = doc.save(&SaveOptions::default()) else {
            return false;
        };
        let Ok(again) = Document::open(saved, OpenOptions::default()) else {
            return false;
        };
        // Content that cannot be decoded (corrupt streams) is compared by
        // page count; the raw bytes are carried over unchanged either way.
        let same = match &before {
            Some(b) => page_contents(&again).as_ref() == Some(b),
            None => again.page_count().ok() == doc.page_count().ok(),
        };
        if !same {
            return false;
        }
        // An incremental save is refused for damaged xrefs and legacy
        // encryption; when it is made, the original must be its prefix.
        let options = SaveOptions {
            mode: SaveMode::Incremental,
            ..SaveOptions::default()
        };
        !matches!(doc.save(&options), Ok(out) if !out.starts_with(bytes))
    });
}

/// A structure tree's shape: roles, names, texts and content, object ids
/// aside.
fn shape(nodes: &[otf_pdf_doc::StructureNode], out: &mut Vec<String>) {
    use otf_pdf_doc::StructureNode;
    for node in nodes {
        match node {
            StructureNode::Element(e) => {
                out.push(format!(
                    "{} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
                    e.role, e.name, e.alt, e.actual_text, e.lang, e.scope, e.row_span, e.col_span
                ));
                shape(&e.children, out);
                out.push("end".into());
            }
            other => out.push(format!("{other:?}")),
        }
    }
}

/// Every file's structure tree reads, and one that can be written back (its
/// elements have roles and unique names) reads the same afterwards.
#[test]
fn external_corpus_structure() {
    use otf_pdf_doc::StructureNode;
    let passwords = passwords();
    against_baseline("structure", |key, bytes| {
        let options = OpenOptions {
            password: passwords
                .get(key)
                .map(|p| p.as_bytes().to_vec())
                .unwrap_or_default(),
            ..OpenOptions::default()
        };
        // Files that do not open are the `pages` baseline's.
        let Ok(mut doc) = Document::open(bytes.to_vec(), options) else {
            return true;
        };
        let Ok(tree) = doc.structure() else {
            return false;
        };
        if tree.is_empty() {
            return true;
        }
        if doc.set_structure(&tree).is_err() {
            return false;
        }
        let Ok(again) = doc.structure() else {
            return false;
        };
        let flat = |tree: Vec<_>| {
            let nodes: Vec<StructureNode> = tree.into_iter().map(StructureNode::Element).collect();
            let mut out = Vec::new();
            shape(&nodes, &mut out);
            out
        };
        flat(tree) == flat(again)
    });
}

/// veraPDF's PDF/A-2 and -3 files, named for the clause they test and
/// whether they conform: the audit finds nothing in one that does, but for
/// fonts that draw nothing, which the baseline lists. (It does not find
/// everything in one that does not, as it reads no page content.)
#[test]
fn external_corpus_pdfa() {
    use otf_pdf_doc::PdfA;
    against_baseline("pdfa", |key, bytes| {
        let profile = [
            ("PDF_A-1b/", PdfA::A1b),
            ("PDF_A-1a/", PdfA::A1a),
            ("PDF_A-2b/", PdfA::A2b),
            ("PDF_A-2u/", PdfA::A2u),
            ("PDF_A-2a/", PdfA::A2a),
            ("PDF_A-3b/", PdfA::A3b),
        ]
        .into_iter()
        .find(|(dir, _)| key.contains(dir));
        let Some((_, profile)) = profile else {
            return true;
        };
        let Ok(doc) = Document::open(bytes.to_vec(), OpenOptions::default()) else {
            return true;
        };
        let Ok(found) = doc.pdfa_violations(profile) else {
            return false;
        };
        let name = key.rsplit('/').next().unwrap_or(key);
        for v in &found {
            println!("pdfa\t{name}\t{v}");
        }
        !name.contains("-pass-") || found.is_empty()
    });
}
