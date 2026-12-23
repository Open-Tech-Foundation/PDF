//! Tagged PDF from scenes' content tags (DECISIONS.md D53): the structure
//! tree and the marked content it is made of, read back through otf-pdf, and
//! through poppler and qpdf when installed.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::path::PathBuf;
use std::process::Command;

use otf_fonts_core::Font;
use otf_pdf_content::parse_content;
use otf_pdf_doc::{Document, SaveOptions, StructureElement, StructureNode};
use otf_pdf_syntax::{Object, OpenOptions};
use otf_pdf_write::geom::{Affine, Path, Rect, Size};
use otf_pdf_write::scene::{
    ContentTag, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, Scene, SceneBuilder,
    SceneUnit, SourceText,
};
use otf_pdf_write::{Error, PdfWriter, TableScope, TagAttributes, Target};

const SIZE: Size = Size {
    width: 200.0,
    height: 200.0,
};

fn font() -> Font {
    Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).unwrap()
}

fn writer() -> PdfWriter {
    let mut w = PdfWriter::new();
    w.add_font(FontRef(0), font());
    w
}

/// Adds a page drawn by `draw`.
fn page(w: &mut PdfWriter, draw: impl FnOnce(&mut SceneBuilder<'_>)) -> Result<(), Error> {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    let font = font();
    b.add_font(
        FontRef(0),
        FontIdentity::new(font.fingerprint(), font.index()),
    )
    .unwrap();
    draw(&mut b);
    b.finish().unwrap();
    w.add_scene(&scene, SIZE)
}

fn rect(b: &mut SceneBuilder<'_>) {
    let mut p = Path::builder();
    p.rect(Rect::new(10.0, 10.0, 60.0, 30.0));
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(0x3366ccff),
        &p.finish(),
    )
    .unwrap();
}

fn text(b: &mut SceneBuilder<'_>, y: f32, text: &str) {
    let font = font();
    let mut x = 10.0;
    let glyphs: Vec<Glyph> = text
        .chars()
        .map(|c| {
            let id = font.glyph_id(c).unwrap().0;
            x += 6.0;
            Glyph { id, x: x - 6.0, y }
        })
        .collect();
    let clusters: Vec<u32> = text.char_indices().map(|(i, _)| i as u32).collect();
    b.draw_glyphs(
        FontRef(0),
        10.0,
        Affine::IDENTITY,
        &Paint::hex(0x000000ff),
        &glyphs,
        GlyphOptions::default(),
        Some(SourceText::with_clusters(text, &clusters)),
    )
    .unwrap();
}

fn tag<'t>(role: &'t str, id: &'t str) -> ContentTag<'t> {
    ContentTag {
        id: (!id.is_empty()).then_some(id),
        ..ContentTag::role(role)
    }
}

fn tagged(b: &mut SceneBuilder<'_>, tag: ContentTag<'_>, draw: impl FnOnce(&mut SceneBuilder<'_>)) {
    b.push_tag(&tag).unwrap();
    draw(b);
    b.pop_tag().unwrap();
}

fn save(w: PdfWriter) -> Vec<u8> {
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// The tree as indented lines: role and ID, content as `#`, objects as `@`.
fn outline(elements: &[StructureElement]) -> String {
    fn line(e: &StructureElement, depth: usize, out: &mut String) {
        let id = e
            .name
            .as_ref()
            .map(|n| format!("={}", String::from_utf8_lossy(n)))
            .unwrap_or_default();
        let kids: String = e
            .children
            .iter()
            .map(|c| match c {
                StructureNode::Content { stream: None, .. } => '#',
                StructureNode::Content { .. } => 'f',
                StructureNode::Object { .. } => '@',
                _ => '+',
            })
            .collect();
        out.push_str(&format!("{}{}{id} {kids}\n", " ".repeat(depth), e.role));
        for e in e.elements() {
            line(e, depth + 1, out);
        }
    }
    let mut out = String::new();
    for e in elements {
        line(e, 0, &mut out);
    }
    out
}

/// Every stream drawn on page `index`, as operators.
fn streams(doc: &Document, index: usize) -> Vec<Vec<otf_pdf_content::Operation>> {
    let store = doc.store();
    let page = &doc.pages().unwrap()[index];
    let Object::Stream(s) = store.resolve(page.dict.get(b"Contents").unwrap()) else {
        panic!()
    };
    let mut out =
        vec![parse_content(&store.decode_stream(&s).unwrap().data, store.limits()).unwrap()];
    let resources = store
        .resolve_dict(page.dict.get(b"Resources").unwrap())
        .unwrap();
    if let Some(forms) = resources
        .get(b"XObject")
        .and_then(|x| store.resolve_dict(x))
    {
        for (_, form) in forms.iter() {
            if let Object::Stream(s) = store.resolve(form)
                && s.dict.get_name(b"Subtype") == Some(b"Form")
            {
                out.push(
                    parse_content(&store.decode_stream(&s).unwrap().data, store.limits()).unwrap(),
                );
            }
        }
    }
    out
}

/// Checks that everything painted is in exactly one sequence that is an
/// artifact or has an MCID, and counts both.
fn check_marked(ops: &[otf_pdf_content::Operation]) -> (usize, usize) {
    let mut stack: Vec<bool> = Vec::new();
    let (mut artifacts, mut content) = (0, 0);
    let mut last = None;
    for op in ops {
        match op.operator.as_slice() {
            b"BMC" | b"BDC" => {
                let name = op.operands[0].as_name().unwrap();
                let mcid = op
                    .operands
                    .get(1)
                    .and_then(|p| p.as_dict())
                    .and_then(|d| d.get_int(b"MCID"));
                let owner = name == b"Artifact" || mcid.is_some();
                assert!(!(owner && stack.contains(&true)), "nested sequences");
                if name == b"Artifact" {
                    artifacts += 1;
                }
                if mcid.is_some() {
                    assert!(mcid > last, "MCIDs rise");
                    last = mcid;
                    content += 1;
                }
                stack.push(owner);
            }
            b"EMC" => {
                stack.pop().unwrap();
            }
            b"f" | b"f*" | b"S" | b"TJ" | b"Tj" | b"sh" => {
                assert!(stack.contains(&true), "unmarked {:?}", op.operator);
            }
            // A form marks its own content.
            b"Do" if op.operands[0].as_name().unwrap().starts_with(b"Fm") => {
                assert!(!stack.contains(&true), "a form in a sequence");
            }
            _ => {}
        }
    }
    assert!(stack.is_empty());
    (artifacts, content)
}

/// A page of every kind of content, and a second that continues it.
fn report() -> Vec<u8> {
    let mut w = writer();
    page(&mut w, |b| {
        rect(b); // a background: in no tag
        tagged(b, tag("Sect", "s1"), |b| {
            rect(b); // the section's decoration
            tagged(b, tag("H1", ""), |b| text(b, 20.0, "Report"));
            tagged(b, tag("P", "p1"), |b| {
                text(b, 40.0, "First ");
                b.push_layer(Default::default(), 0.5, Affine::IDENTITY, None)
                    .unwrap();
                text(b, 40.0, "faded");
                b.pop_layer().unwrap();
                text(b, 50.0, "then ");
                tagged(b, tag("Link", "home"), |b| text(b, 60.0, "our site"));
                text(b, 70.0, "last");
            });
            tagged(b, tag("Table", ""), |b| {
                rect(b); // the table's rules
                tagged(b, tag("TR", ""), |b| {
                    tagged(b, tag("TH", "c1"), |b| text(b, 90.0, "Name"));
                });
            });
            let figure = ContentTag {
                alt: Some("A chart, ஒரு விளக்கப்படம்"),
                lang: Some("en-GB"),
                ..tag("Figure", "f1")
            };
            tagged(b, figure, |b| {
                rect(b);
                text(b, 120.0, "x");
            });
        });
        tagged(b, tag("Artifact", ""), |b| {
            tagged(b, tag("P", "page-number"), |b| text(b, 190.0, "1"));
        });
    })
    .unwrap();
    page(&mut w, |b| {
        tagged(b, tag("P", "p1"), |b| text(b, 20.0, "goes on"));
        // An ID alone is SVG's, and transparent.
        tagged(b, ContentTag::id("group"), |b| {
            tagged(b, tag("P", ""), |b| text(b, 40.0, "Second"));
        });
    })
    .unwrap();
    w.set_tag_attributes(
        "c1",
        TagAttributes::new().scope(TableScope::Column).col_span(2),
    );
    w.set_tag_attributes(
        "f1",
        TagAttributes::new().title("Chart").actual_text("chart"),
    );
    let area = Rect::new(10.0, 50.0, 60.0, 62.0);
    w.add_tagged_link(0, area, Target::uri("https://example.com"), "home")
        .unwrap();
    w.add_link(1, area, Target::page(0)).unwrap();
    save(w)
}

#[test]
fn tags_become_a_structure_tree() {
    let doc = open(&report());
    assert!(doc.is_tagged());
    let tree = doc.structure().unwrap();
    assert_eq!(
        outline(&tree),
        "\
Document +++
 Sect=s1 ++++
  H1 #
  P=p1 #f#+##
   Link=home #@
  Table +
   TR +
    TH=c1 #
  Figure=f1 #
 P #
 Link @
"
    );
    let sect = tree[0].elements().next().unwrap();
    let find = |role: &str| sect.elements().find(|e| e.role == role).unwrap();
    let figure = find("Figure");
    assert_eq!(figure.alt.as_deref(), Some("A chart, ஒரு விளக்கப்படம்"));
    assert_eq!(figure.lang.as_deref(), Some("en-GB"));
    assert_eq!(figure.title.as_deref(), Some("Chart"));
    assert_eq!(figure.actual_text.as_deref(), Some("chart"));
    let th = find("Table")
        .elements()
        .next()
        .unwrap()
        .elements()
        .next()
        .unwrap();
    assert_eq!((th.scope, th.col_span), (Some(TableScope::Column), Some(2)));

    // The paragraph's content is on both pages, in reading order.
    let pages: Vec<_> = doc.pages().unwrap().iter().map(|p| p.id).collect();
    let on: Vec<_> = find("P")
        .children
        .iter()
        .filter_map(|c| match c {
            StructureNode::Content { page, .. } => Some(*page),
            _ => None,
        })
        .collect();
    assert_eq!(on, [pages[0], pages[0], pages[0], pages[0], pages[1]]);
}

#[test]
fn everything_drawn_is_marked() {
    let doc = open(&report());
    let first = streams(&doc, 0);
    // The backgrounds (one sequence, broken by the tag), the table's rules
    // and the page number.
    assert_eq!(check_marked(&first[0]), (4, 7));
    assert_eq!(check_marked(&first[1]), (0, 1), "the layer's form");
    assert_eq!(check_marked(&streams(&doc, 1)[0]), (0, 2));
}

#[test]
fn links_belong_to_their_element() {
    let doc = open(&report());
    let pages = doc.pages().unwrap();
    let annot = |page: usize| {
        let list = doc
            .store()
            .resolve(pages[page].dict.get(b"Annots").unwrap());
        doc.store()
            .resolve_dict(&list.as_array().unwrap()[0])
            .unwrap()
    };
    let tied = annot(0);
    assert!(tied.get_int(b"StructParent").is_some());
    let Some(Object::String(contents)) = tied.get(b"Contents") else {
        panic!("no description")
    };
    assert_eq!(contents.bytes, b"our site");
    let own = annot(1);
    assert!(own.get_int(b"StructParent").is_some() && !own.contains_key(b"Contents"));
    for p in pages.iter() {
        assert_eq!(p.dict.get_name(b"Tabs"), Some(&b"S"[..]));
    }
}

#[test]
fn an_untagged_page_is_an_artifact_in_a_tagged_document() {
    let mut w = writer();
    page(&mut w, |b| {
        rect(b);
        text(b, 20.0, "cover");
    })
    .unwrap();
    page(&mut w, |b| {
        tagged(b, tag("P", ""), |b| text(b, 20.0, "body"));
    })
    .unwrap();
    let doc = open(&save(w));
    assert_eq!(check_marked(&streams(&doc, 0)[0]), (1, 0));
    assert_eq!(outline(&doc.structure().unwrap()), "Document +\n P #\n");
}

#[test]
fn a_document_without_roles_is_not_tagged() {
    let draw = |ids: bool| {
        let mut w = writer();
        page(&mut w, |b| {
            if ids {
                tagged(b, ContentTag::id("a"), rect);
            } else {
                rect(b);
            }
        })
        .unwrap();
        save(w)
    };
    let bytes = draw(true);
    assert_eq!(bytes, draw(false), "an ID alone writes nothing");
    let doc = open(&bytes);
    assert!(!doc.is_tagged());
    assert!(!doc.pages().unwrap()[0].dict.contains_key(b"Tabs"));
}

#[test]
fn a_document_tag_is_the_root() {
    let mut w = writer();
    for n in ["one", "two"] {
        page(&mut w, |b| {
            let document = ContentTag {
                lang: Some("ta"),
                ..tag("Document", "")
            };
            tagged(b, document, |b| {
                tagged(b, tag("P", ""), |b| text(b, 20.0, n));
            });
        })
        .unwrap();
    }
    let tree = open(&save(w)).structure().unwrap();
    assert_eq!(outline(&tree), "Document ++\n P #\n P #\n");
    assert_eq!(tree[0].lang.as_deref(), Some("ta"));
}

#[test]
fn bad_tags_are_refused_by_name() {
    let refused = |tags: &[ContentTag<'_>]| {
        let mut w = writer();
        page(&mut w, |b| tagged(b, tag("P", "taken"), rect)).unwrap();
        let err = page(&mut w, |b| {
            for t in tags {
                b.push_tag(t).unwrap();
            }
            rect(b);
            for _ in tags {
                b.pop_tag().unwrap();
            }
        })
        .unwrap_err();
        // Nothing of the page is in the document.
        assert_eq!(w.page_count(), 1);
        assert_eq!(
            outline(&open(&save(w)).structure().unwrap()),
            "Document +\n P=taken \n".replace("P=taken ", "P=taken #")
        );
        err.to_string()
    };
    assert_eq!(
        refused(&[tag("Paragraph", "x")]),
        "Paragraph \"x\" on page 2 is not a standard structure type"
    );
    assert_eq!(
        refused(&[tag("H1", "taken")]),
        "H1 \"taken\" on page 2 has the ID of an element of another type"
    );
    let lang = ContentTag {
        lang: Some("not a tag"),
        ..tag("P", "")
    };
    assert!(refused(&[lang]).starts_with("P on page 2 has a language"));
    let deep = vec![tag("Div", ""); 220];
    assert!(refused(&deep).ends_with("is nested too deep"));
}

#[test]
fn attributes_and_links_need_their_element() {
    let finish = |set: &dyn Fn(&mut PdfWriter)| {
        let mut w = writer();
        page(&mut w, |b| tagged(b, tag("P", "p"), rect)).unwrap();
        set(&mut w);
        w.finish().unwrap_err()
    };
    let area = Rect::new(0.0, 0.0, 9.0, 9.0);
    let unknown = finish(&|w| w.set_tag_attributes("q", TagAttributes::new()));
    assert!(matches!(unknown, Error::UnknownTag(id) if id == "q"));
    let unknown = finish(&|w| {
        w.add_tagged_link(0, area, Target::page(0), "q").unwrap();
    });
    assert!(matches!(unknown, Error::UnknownTag(id) if id == "q"));
    for wrong in [
        finish(&|w| w.set_tag_attributes("p", TagAttributes::new().scope(TableScope::Row))),
        finish(&|w| w.set_tag_attributes("p", TagAttributes::new().row_span(2))),
        finish(&|w| {
            w.add_tagged_link(0, area, Target::page(0), "p").unwrap();
        }),
    ] {
        assert!(
            matches!(&wrong, Error::InvalidTag { element, .. } if element == "P \"p\" on page 1")
        );
    }
    let mut w = writer();
    page(&mut w, |b| tagged(b, tag("TD", "c"), rect)).unwrap();
    w.set_tag_attributes("c", TagAttributes::new().col_span(0));
    assert!(w.finish().is_err());
}

/// Runs a tool on the report; `None` when it is not installed.
fn run(tool: &str, args: &[&str], name: &str) -> Option<(bool, String)> {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, report()).unwrap();
    match Command::new(tool).args(args).arg(&path).output() {
        Ok(out) => Some((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
        )),
        Err(e) => {
            assert!(
                std::env::var_os("OTF_PDF_REQUIRE_TOOLS").is_none(),
                "{tool}: {e}"
            );
            eprintln!("{tool} not installed; skipped");
            None
        }
    }
}

#[test]
fn poppler_reads_the_structure() {
    let Some((ok, info)) = run("pdfinfo", &[], "tags-info.pdf") else {
        return;
    };
    assert!(ok, "{info}");
    assert!(
        info.lines()
            .any(|l| l.starts_with("Tagged:") && l.ends_with("yes")),
        "{info}"
    );
    let (ok, tree) = run("pdfinfo", &["-struct-text"], "tags-struct.pdf").unwrap();
    assert!(ok, "{tree}");
    for part in [
        "Document",
        "H1",
        "\"Report\"",
        "\"First \"",
        "\"faded\"",
        "TH",
        "\"goes on\"",
    ] {
        assert!(tree.contains(part), "no {part} in\n{tree}");
    }
    let (ok, _) = run("qpdf", &["--check"], "tags-qpdf.pdf").unwrap_or((true, String::new()));
    assert!(ok);
}
