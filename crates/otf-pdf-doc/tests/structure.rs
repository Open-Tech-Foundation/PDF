//! The structure tree of tagged documents, written, saved, reopened and read
//! back, edited in files written elsewhere, and read from broken ones.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use otf_pdf_doc::{
    Document, SaveMode, SaveOptions, StructureElement, StructureNode, TableScope, name_tree,
};
use otf_pdf_syntax::{Dict, Name, ObjId, Object, OpenOptions};

fn document(n: usize) -> (Document, Vec<ObjId>) {
    let mut doc = Document::new().unwrap();
    let mut page = Dict::new();
    page.insert("MediaBox", [0i64, 0, 100, 100].map(Object::Int).to_vec());
    let ids = doc.add_pages(vec![page; n]).unwrap();
    (doc, ids)
}

fn reopen(doc: &Document, mode: SaveMode) -> Document {
    let options = SaveOptions {
        mode,
        ..Default::default()
    };
    Document::open(doc.save(&options).unwrap(), OpenOptions::default()).unwrap()
}

fn element(role: &str, children: Vec<StructureNode>) -> StructureElement {
    StructureElement {
        children,
        ..StructureElement::new(role)
    }
}

fn content(page: ObjId, mcid: u32) -> StructureNode {
    StructureNode::Content {
        page: Some(page),
        stream: None,
        mcid,
    }
}

fn root(doc: &Document) -> Dict {
    let catalog = doc.catalog();
    doc.store()
        .resolve_dict(catalog.get(b"StructTreeRoot").unwrap())
        .unwrap()
}

/// The parent tree as (key, value), values resolved.
fn parents(doc: &Document) -> Vec<(i64, Object)> {
    let tree = root(doc);
    let tree = doc
        .store()
        .resolve_dict(tree.get(b"ParentTree").unwrap())
        .unwrap();
    tree.get_array(b"Nums")
        .unwrap()
        .chunks(2)
        .map(|p| (p[0].as_int().unwrap(), p[1].clone()))
        .collect()
}

/// Object ids aside, which a full save renumbers.
fn without_ids(elements: &[StructureElement]) -> Vec<StructureElement> {
    elements
        .iter()
        .map(|e| StructureElement {
            id: None,
            children: e
                .children
                .iter()
                .map(|c| match c {
                    StructureNode::Element(e) => {
                        StructureNode::Element(without_ids(std::slice::from_ref(e)).remove(0))
                    }
                    StructureNode::Content { mcid, .. } => StructureNode::Content {
                        page: None,
                        stream: None,
                        mcid: *mcid,
                    },
                    other => other.clone(),
                })
                .collect(),
            ..e.clone()
        })
        .collect()
}

#[test]
fn a_tree_reads_back() {
    let (mut doc, pages) = document(2);
    assert!(!doc.is_tagged());
    assert_eq!(doc.structure().unwrap(), []);
    let header = StructureElement {
        scope: Some(TableScope::Column),
        col_span: Some(2),
        name: Some(b"th1".to_vec()),
        ..element("TH", vec![content(pages[0], 1)])
    };
    let figure = StructureElement {
        alt: Some("ஒரு படம்".into()),
        title: Some("Fig".into()),
        ..element("Figure", vec![content(pages[1], 0)])
    };
    // A paragraph running over both pages, its order against the pages'.
    let paragraph = StructureElement {
        lang: Some("ta-IN".into()),
        actual_text: Some("text".into()),
        ..element("P", vec![content(pages[1], 1), content(pages[0], 0)])
    };
    let tree = vec![element(
        "Document",
        vec![
            StructureNode::Element(paragraph),
            StructureNode::Element(element(
                "Table",
                vec![StructureNode::Element(element(
                    "TR",
                    vec![StructureNode::Element(header)],
                ))],
            )),
            StructureNode::Element(figure),
        ],
    )];
    doc.set_structure(&tree).unwrap();
    for doc in [
        reopen(&doc, SaveMode::Full),
        reopen(&doc, SaveMode::Incremental),
    ] {
        assert!(doc.is_tagged());
        let read = doc.structure().unwrap();
        assert_eq!(without_ids(&read), without_ids(&tree));
        let pages: Vec<ObjId> = doc.pages().unwrap().iter().map(|p| p.id.unwrap()).collect();
        let StructureNode::Element(p) = &read[0].children[0] else {
            panic!()
        };
        assert_eq!(p.children, [content(pages[1], 1), content(pages[0], 0)]);
        // The parent tree finds each element from its page and MCID.
        let tree = parents(&doc);
        assert_eq!(tree.len(), 2);
        for (i, page) in pages.iter().enumerate() {
            let page = doc.store().resolve_dict(&Object::Ref(*page)).unwrap();
            let key = page.get_int(b"StructParents").unwrap();
            let (_, list) = tree.iter().find(|(k, _)| *k == key).unwrap();
            let list = doc.store().resolve(list);
            let list = list.as_array().unwrap();
            assert_eq!(list.len(), 2);
            assert_eq!(list[i].as_ref(), p.id);
        }
        assert_eq!(root(&doc).get_int(b"ParentTreeNextKey"), Some(2));
        let ids = name_tree(doc.store(), root(&doc).get(b"IDTree").unwrap()).unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(ids[0].0, b"th1");
    }
}

#[test]
fn an_object_belongs_to_its_element() {
    let (mut doc, pages) = document(1);
    let mut annot = Dict::new();
    annot.insert("Type", Name::from("Annot"));
    annot.insert("Subtype", Name::from("Link"));
    let annot = doc.store_mut().add(Object::Dict(annot)).unwrap();
    let node = StructureNode::Object {
        page: Some(pages[0]),
        object: annot,
    };
    doc.set_structure(&[element("Link", vec![node.clone()])])
        .unwrap();
    let read = doc.structure().unwrap();
    assert_eq!(read[0].children, std::slice::from_ref(&node));
    let dict = doc.store().resolve_dict(&Object::Ref(annot)).unwrap();
    let key = dict.get_int(b"StructParent").unwrap();
    assert_eq!(parents(&doc), [(key, Object::Ref(read[0].id.unwrap()))]);
    // In two places is refused.
    let twice = element("Link", vec![node.clone(), node]);
    assert!(doc.set_structure(&[twice]).is_err());
}

#[test]
fn content_in_a_form_names_its_stream() {
    let (mut doc, pages) = document(1);
    let form = doc
        .store_mut()
        .add(Object::Stream(otf_pdf_syntax::Stream {
            dict: Dict::new(),
            raw: b"".to_vec().into(),
        }))
        .unwrap();
    let kids = vec![
        content(pages[0], 0),
        StructureNode::Content {
            page: Some(pages[0]),
            stream: Some(form),
            mcid: 0,
        },
    ];
    doc.set_structure(&[element("P", kids.clone())]).unwrap();
    assert_eq!(doc.structure().unwrap()[0].children, kids);
    let form = doc.store().resolve_dict(&Object::Ref(form)).unwrap();
    assert!(form.get_int(b"StructParents").is_some());
    assert_eq!(parents(&doc).len(), 2);
}

/// A document with a structure tree written by hand: `objects` from 4 on.
fn with_objects(objects: &[&str]) -> Document {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    let fixed = [
        "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 4 0 R /MarkInfo << /Marked true >> >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 9 9] >>",
        "<< /Type /Page /Parent 2 0 R /StructParents 7 >>",
    ];
    for body in fixed.iter().chain(objects) {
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
fn a_foreign_file_is_edited_in_place() {
    let mut doc = with_objects(&[
        "<< /Type /StructTreeRoot /K 5 0 R /ParentTree 7 0 R /RoleMap << /Kopf /H1 /A /B /B /A >> >>",
        "<< /S /Kopf /P 4 0 R /Pg 3 0 R /K [0 << /Type /MCR /MCID 2 >> 6 0 R] /C /big /E (exp) >>",
        // Two attribute objects with revisions, one for a table.
        "<< /S /TH /P 5 0 R /A [<< /O /Table /Scope /Row /Headers [(x)] >> 1 << /O /Layout /BBox [0 0 1 1] >> 2] >>",
        "<< /Nums [7 [5 0 R null 5 0 R]] >>",
    ]);
    assert!(doc.is_tagged());
    assert_eq!(doc.standard_role("Kopf"), "H1");
    assert_eq!(doc.standard_role("P"), "P");
    doc.standard_role("A"); // a loop ends
    let mut tree = doc.structure().unwrap();
    assert_eq!(tree[0].role, "Kopf");
    assert_eq!(tree[0].children.len(), 3);
    let StructureNode::Element(th) = &tree[0].children[2] else {
        panic!()
    };
    assert_eq!(th.scope, Some(TableScope::Row));

    tree[0].alt = Some("new".into());
    let heading = tree[0].id;
    doc.set_structure(&tree).unwrap();
    assert_eq!(doc.structure().unwrap(), tree);
    let saved = reopen(&doc, SaveMode::Incremental);
    let read = saved.structure().unwrap();
    assert_eq!(read[0].id, heading, "the element keeps its object");
    let dict = saved
        .store()
        .resolve_dict(&Object::Ref(heading.unwrap()))
        .unwrap();
    assert!(dict.contains_key(b"C") && dict.contains_key(b"E"));
    // The page keeps its key, the role map is kept, and the attributes too.
    assert_eq!(parents(&saved)[0].0, 7);
    assert!(root(&saved).contains_key(b"RoleMap"));
    let StructureNode::Element(th) = &read[0].children[2] else {
        panic!()
    };
    let dict = saved
        .store()
        .resolve_dict(&Object::Ref(th.id.unwrap()))
        .unwrap();
    let attributes = dict.get_array(b"A").unwrap();
    assert_eq!(attributes.len(), 4, "{attributes:?}");
    let table = attributes[0].as_dict().unwrap();
    assert!(table.contains_key(b"Scope") && table.contains_key(b"Headers"));
}

#[test]
fn broken_trees_read_as_far_as_they_go() {
    // A cycle, an element used twice, and kids of the wrong types.
    let doc = with_objects(&[
        "<< /Type /StructTreeRoot /K [5 0 R 5 0 R 99 0 R (x) 3] >>",
        "<< /S /Sect /K [6 0 R 5 0 R -4 null << /Type /OBJR >> << /Type /MCR >>] >>",
        "<< /K 5 0 R >>",
    ]);
    let tree = doc.structure().unwrap();
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0].children.len(), 1);
    // No role: reads, but is refused when written.
    let mut doc = doc;
    assert!(doc.set_structure(&tree).is_err());
}

#[test]
fn bad_trees_are_refused() {
    let (mut doc, pages) = document(1);
    let named = |n: &str| {
        StructureNode::Element(StructureElement {
            name: Some(n.into()),
            ..StructureElement::new("P")
        })
    };
    for bad in [
        element("Document", vec![named("a"), named("a")]),
        element("", vec![]),
        element("P", vec![content(pages[0], u32::MAX)]),
    ] {
        assert!(doc.set_structure(&[bad]).is_err());
        assert!(!doc.catalog().contains_key(b"StructTreeRoot"));
    }
    // An empty name is not a name: kept, and not indexed.
    doc.set_structure(&[element("Document", vec![named(""), named("")])])
        .unwrap();
    assert!(!root(&doc).contains_key(b"IDTree"));
    let mut deep = StructureElement::new("Sect");
    for _ in 0..300 {
        deep = element("Sect", vec![StructureNode::Element(deep)]);
    }
    assert!(doc.set_structure(&[deep]).is_err());
}

#[test]
fn an_empty_tree_removes_the_tags() {
    let (mut doc, _) = document(1);
    doc.set_structure(&[StructureElement::new("Document")])
        .unwrap();
    assert!(doc.is_tagged());
    doc.set_structure(&[]).unwrap();
    assert!(!doc.is_tagged());
    assert!(!doc.catalog().contains_key(b"MarkInfo"));
}
