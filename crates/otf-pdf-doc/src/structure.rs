//! The logical structure of a tagged document (§14.7, §14.8): the tree of
//! elements under `/StructTreeRoot`, read as a tree of [`StructureElement`]
//! and written back with everything that has to agree with it, the parent
//! tree, the ID tree, `/MarkInfo` and the `/StructParent(s)` keys.

use std::collections::{BTreeMap, HashSet};

use otf_pdf_syntax::{Dict, Error, LimitKind, Name, ObjId, Object, PdfString, Result};

use crate::document::{Document, tree_entries};
use crate::edit::text;
use crate::text::decode_text_string;

name_enum! {
    /// Which cells a table header cell (`TH`) heads.
    TableScope {
        /// The rest of its row.
        Row = "Row",
        /// The rest of its column.
        Column = "Column",
        /// Both.
        Both = "Both",
    }
}

/// One element of a tagged document's structure: a paragraph, a heading, a
/// table cell, with what it contains in reading order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StructureElement {
    /// The element's object. Kept when the tree is written back, so that
    /// what refers to it (a bookmark's `/SE`, say) still does; `None` for a
    /// new element.
    pub id: Option<ObjId>,
    /// `/S`, the structure type as written: `P`, `H1`, `Table`.
    /// [`Document::standard_role`] maps a type of the document's own.
    pub role: String,
    /// `/ID`: a name unique in the document.
    pub name: Option<Vec<u8>>,
    /// `/T`: a title for people working with the structure.
    pub title: Option<String>,
    /// `/Alt`: what a figure shows, in words.
    pub alt: Option<String>,
    /// `/ActualText`: the text the content stands for.
    pub actual_text: Option<String>,
    /// `/Lang`, where it differs from what the element is in.
    pub lang: Option<String>,
    /// A header cell's scope, from its `Table` attributes.
    pub scope: Option<TableScope>,
    /// How many rows a cell spans, if written.
    pub row_span: Option<u32>,
    /// How many columns a cell spans, if written.
    pub col_span: Option<u32>,
    /// What it contains, in reading order.
    pub children: Vec<StructureNode>,
    /// Other entries of the element (`/A` attributes not covered above,
    /// `/C`, `/E`, `/NS`), kept so that writing the tree back preserves them.
    pub extra: Dict,
}

/// Something a [`StructureElement`] contains.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum StructureNode {
    /// An element nested in it.
    Element(StructureElement),
    /// A marked-content sequence: a stretch of drawing.
    Content {
        /// The page it is drawn on.
        page: Option<ObjId>,
        /// The form XObject whose stream holds it; `None` for the page's
        /// own content.
        stream: Option<ObjId>,
        /// Its `/MCID` in that stream.
        mcid: u32,
    },
    /// A whole object: an annotation or an XObject.
    Object {
        /// The page it is on.
        page: Option<ObjId>,
        /// The object.
        object: ObjId,
    },
}

impl StructureElement {
    /// An empty element of type `role`.
    pub fn new(role: impl Into<String>) -> StructureElement {
        StructureElement {
            role: role.into(),
            ..StructureElement::default()
        }
    }

    /// The elements directly inside this one.
    pub fn elements(&self) -> impl Iterator<Item = &StructureElement> {
        self.children.iter().filter_map(|c| match c {
            StructureNode::Element(e) => Some(e),
            _ => None,
        })
    }
}

/// The entries [`StructureElement`] has fields for, or that are rebuilt.
const MODELLED: [&[u8]; 10] = [
    b"Type",
    b"S",
    b"P",
    b"Pg",
    b"K",
    b"ID",
    b"T",
    b"Alt",
    b"ActualText",
    b"Lang",
];

/// The highest `/MCID` the parent tree is written for: its arrays are
/// indexed by it, so a huge one in a damaged file would cost its size.
const MAX_MCID: u32 = 1 << 20;

/// The highest `/StructParent(s)` key kept as it is; higher are renumbered.
const MAX_KEY: i64 = 1 << 30;

impl Document {
    /// Whether the document says it is tagged: `/MarkInfo /Marked` is true
    /// and there is a structure tree.
    pub fn is_tagged(&self) -> bool {
        let catalog = self.catalog();
        catalog.contains_key(b"StructTreeRoot")
            && catalog
                .get(b"MarkInfo")
                .and_then(|m| self.store().resolve_dict(m))
                .and_then(|m| m.get(b"Marked").map(|v| self.store().resolve(v)))
                .and_then(|v| v.as_bool())
                == Some(true)
    }

    /// The structure tree: its top elements, usually one `Document`. Empty
    /// for a document without one.
    ///
    /// An element met twice is read once, where it is met first, so a tree
    /// with cycles is still a tree here.
    pub fn structure(&self) -> Result<Vec<StructureElement>> {
        let Some(kids) = self
            .catalog()
            .get(b"StructTreeRoot")
            .and_then(|r| self.store().resolve_dict(r))
            .and_then(|r| r.get(b"K").cloned())
        else {
            return Ok(Vec::new());
        };
        let mut walk = Walk {
            seen: HashSet::new(),
            budget: self.store().limits().max_objects as usize,
        };
        let nodes = self.structure_kids(&kids, None, 0, &mut walk)?;
        Ok(nodes
            .into_iter()
            .filter_map(|n| match n {
                StructureNode::Element(e) => Some(e),
                _ => None,
            })
            .collect())
    }

    fn structure_kids(
        &self,
        kids: &Object,
        page: Option<ObjId>,
        depth: u32,
        walk: &mut Walk,
    ) -> Result<Vec<StructureNode>> {
        if depth > self.store().limits().max_depth {
            return Err(Error::Limit(LimitKind::Depth));
        }
        let list = match self.store().resolve(kids) {
            Object::Array(items) => items,
            Object::Null => return Ok(Vec::new()),
            _ => vec![kids.clone()],
        };
        let mut out = Vec::new();
        for kid in list {
            walk.budget = walk
                .budget
                .checked_sub(1)
                .ok_or(Error::Limit(LimitKind::Objects))?;
            self.store().limits().charge(1)?;
            let id = kid.as_ref();
            let dict = match self.store().resolve(&kid) {
                Object::Int(mcid) => {
                    if let Ok(mcid) = u32::try_from(mcid) {
                        out.push(StructureNode::Content {
                            page,
                            stream: None,
                            mcid,
                        });
                    }
                    continue;
                }
                Object::Dict(dict) => dict,
                _ => continue,
            };
            let own_page = dict.get_ref(b"Pg").or(page);
            if dict.is_type(b"MCR") {
                if let Some(mcid) = self.unsigned(&dict, b"MCID") {
                    out.push(StructureNode::Content {
                        page: own_page,
                        stream: dict.get_ref(b"Stm"),
                        mcid,
                    });
                }
            } else if dict.is_type(b"OBJR") {
                if let Some(object) = dict.get_ref(b"Obj") {
                    out.push(StructureNode::Object {
                        page: own_page,
                        object,
                    });
                }
            } else {
                if id.is_some_and(|id| !walk.seen.insert(id)) {
                    continue;
                }
                let element = self.structure_element(id, dict, depth, walk)?;
                out.push(StructureNode::Element(element));
            }
        }
        Ok(out)
    }

    fn structure_element(
        &self,
        id: Option<ObjId>,
        dict: Dict,
        depth: u32,
        walk: &mut Walk,
    ) -> Result<StructureElement> {
        let string = |key: &[u8]| match self.store().resolve(dict.get(key)?) {
            Object::String(s) => Some(s.bytes),
            _ => None,
        };
        let decoded = |key: &[u8]| string(key).map(|b| decode_text_string(&b));
        let role = match dict.get(b"S").map(|s| self.store().resolve(s)) {
            Some(Object::Name(n)) => String::from_utf8_lossy(n.as_bytes()).into_owned(),
            _ => String::new(),
        };
        let children = match dict.get(b"K") {
            Some(kids) => self.structure_kids(kids, dict.get_ref(b"Pg"), depth + 1, walk)?,
            None => Vec::new(),
        };
        let mut element = StructureElement {
            id,
            role,
            name: string(b"ID"),
            title: decoded(b"T"),
            alt: decoded(b"Alt"),
            actual_text: decoded(b"ActualText"),
            lang: decoded(b"Lang"),
            children,
            extra: dict,
            ..StructureElement::default()
        };
        for key in MODELLED {
            element.extra.remove(key);
        }
        self.take_table_attributes(&mut element);
        Ok(element)
    }

    /// Moves the table attributes that have fields out of `extra`'s `/A`.
    fn take_table_attributes(&self, element: &mut StructureElement) {
        let Some(attributes) = element.extra.remove(b"A") else {
            return;
        };
        let list = match self.store().resolve(&attributes) {
            Object::Array(items) => items,
            _ => vec![attributes],
        };
        let mut kept: Vec<Object> = Vec::new();
        let mut dropped = false;
        for item in list {
            // An attribute object may be followed by its revision number.
            if matches!(item, Object::Int(_)) {
                if !dropped {
                    kept.push(item);
                }
                continue;
            }
            dropped = false;
            let Some(mut dict) = self
                .store()
                .resolve_dict(&item)
                .filter(|d| d.get_name(b"O") == Some(b"Table"))
            else {
                kept.push(item);
                continue;
            };
            let before = dict.len();
            if let Some(Object::Name(n)) = dict.get(b"Scope").map(|s| self.store().resolve(s))
                && let Some(scope) = TableScope::from_name(n.as_bytes())
            {
                element.scope = Some(scope);
                dict.remove(b"Scope");
            }
            if let Some(n) = self.unsigned(&dict, b"RowSpan") {
                element.row_span = Some(n);
                dict.remove(b"RowSpan");
            }
            if let Some(n) = self.unsigned(&dict, b"ColSpan") {
                element.col_span = Some(n);
                dict.remove(b"ColSpan");
            }
            if dict.len() == before {
                kept.push(item);
            } else if dict.len() > 1 {
                kept.push(Object::Dict(dict));
            } else {
                dropped = true;
            }
        }
        if !kept.is_empty() {
            element.extra.insert("A", kept);
        }
    }

    fn unsigned(&self, dict: &Dict, key: &[u8]) -> Option<u32> {
        let value = self.store().resolve(dict.get(key)?).as_int()?;
        u32::try_from(value).ok()
    }

    /// The standard structure type `role` stands for, through the
    /// document's `/RoleMap`; `role` itself if it is not mapped.
    pub fn standard_role(&self, role: &str) -> String {
        let map = self
            .catalog()
            .get(b"StructTreeRoot")
            .and_then(|r| self.store().resolve_dict(r))
            .and_then(|r| self.store().resolve_dict(r.get(b"RoleMap")?))
            .unwrap_or_default();
        let mut role = role.to_owned();
        // A map may chain, and a broken one loop.
        for _ in 0..map.len() {
            match map.get(role.as_bytes()).map(|n| self.store().resolve(n)) {
                Some(Object::Name(n)) => {
                    role = String::from_utf8_lossy(n.as_bytes()).into_owned();
                }
                _ => break,
            }
        }
        role
    }

    /// Replaces the structure tree with `elements` and marks the document
    /// as tagged; with none, removes the tree and the mark.
    ///
    /// The parent tree and the `/StructParent(s)` keys of the pages, forms
    /// and annotations the tree names are rewritten to match, as is the ID
    /// tree; the root's other entries (`/RoleMap`, `/ClassMap`) are kept.
    /// Marked content itself is not touched: an `/MCID` left out of the
    /// tree stays in its page, belonging to no element.
    ///
    /// Two elements with one name (`/ID`), an element without a role and
    /// an object in two elements are refused, and the document is left as
    /// it was. An empty name, which files do carry, is kept but not in the
    /// ID tree.
    pub fn set_structure(&mut self, elements: &[StructureElement]) -> Result<()> {
        let mut catalog = self.catalog();
        if elements.is_empty() {
            catalog.remove(b"StructTreeRoot");
            catalog.remove(b"MarkInfo");
            return self.set_catalog(catalog);
        }
        let mut check = Check {
            max_depth: self.store().limits().max_depth,
            names: HashSet::new(),
            objects: HashSet::new(),
        };
        for element in elements {
            check.element(element, 0)?;
        }

        let old_root = catalog.get(b"StructTreeRoot").cloned();
        let mut root = old_root
            .as_ref()
            .and_then(|r| self.store().resolve_dict(r))
            .unwrap_or_default();
        let old_keys = match root.get(b"ParentTree") {
            Some(tree) => tree_entries(self.store(), tree, b"Nums")?,
            None => Vec::new(),
        };
        let next = old_keys
            .iter()
            .filter_map(|(k, _)| k.as_int())
            .filter(|k| (0..MAX_KEY).contains(k))
            .max()
            .map_or(0, |k| k + 1);
        let root_id = match old_root.and_then(|r| r.as_ref()) {
            Some(id) => id,
            None => self.store_mut().allocate()?,
        };

        let mut out = Written::default();
        let mut kids = Vec::with_capacity(elements.len());
        for element in elements {
            kids.push(Object::Ref(self.write_element(element, root_id, &mut out)?));
        }

        // Each owner's key into the parent tree: its own where it has one,
        // so untouched objects stay as they are.
        let mut keys: BTreeMap<i64, Object> = BTreeMap::new();
        let mut next = next;
        for (owner, claims) in &out.streams {
            let len = claims.keys().next_back().map_or(0, |m| m + 1);
            let mut parents = vec![Object::Null; len as usize];
            for (mcid, element) in claims {
                if let Some(slot) = parents.get_mut(*mcid as usize) {
                    *slot = Object::Ref(*element);
                }
            }
            let parents = self.store_mut().add(Object::Array(parents))?;
            self.own(*owner, "StructParents", &mut keys, &mut next, parents)?;
        }
        for (object, element) in &out.objects {
            self.own(*object, "StructParent", &mut keys, &mut next, *element)?;
        }
        let mut nums = Vec::with_capacity(keys.len() * 2);
        for (key, value) in keys {
            nums.push(Object::Int(key));
            nums.push(value);
        }
        let mut tree = Dict::new();
        tree.insert("Nums", nums);
        let tree = self.store_mut().add(Object::Dict(tree))?;

        root.insert("Type", Name::from("StructTreeRoot"));
        root.insert("K", kids);
        root.insert("ParentTree", tree);
        root.insert("ParentTreeNextKey", next);
        root.remove(b"IDTree");
        if !out.names.is_empty() {
            let mut flat = Vec::with_capacity(out.names.len() * 2);
            for (name, id) in out.names {
                flat.push(Object::String(PdfString::literal(name)));
                flat.push(Object::Ref(id));
            }
            let mut names = Dict::new();
            names.insert("Names", flat);
            let names = self.store_mut().add(Object::Dict(names))?;
            root.insert("IDTree", names);
        }
        self.store_mut().set(root_id, Object::Dict(root));

        let mut mark = catalog
            .get(b"MarkInfo")
            .and_then(|m| self.store().resolve_dict(m))
            .unwrap_or_default();
        mark.insert("Marked", true);
        catalog.insert("MarkInfo", mark);
        catalog.insert("StructTreeRoot", root_id);
        self.set_catalog(catalog)
    }

    /// Writes `element` and those in it, and returns its object.
    fn write_element(
        &mut self,
        element: &StructureElement,
        parent: ObjId,
        out: &mut Written,
    ) -> Result<ObjId> {
        let id = match element.id {
            Some(id) if out.used.insert(id) => id,
            _ => self.store_mut().allocate()?,
        };
        // Content on the element's own page is written as a bare number.
        let page = element.children.iter().find_map(|c| match c {
            StructureNode::Content { page, .. } | StructureNode::Object { page, .. } => *page,
            StructureNode::Element(_) => None,
        });
        let mut kids = Vec::with_capacity(element.children.len());
        for child in &element.children {
            match child {
                StructureNode::Element(e) => {
                    kids.push(Object::Ref(self.write_element(e, id, out)?));
                }
                StructureNode::Content {
                    page: on,
                    stream,
                    mcid,
                } => {
                    if let Some(owner) = stream.or(*on) {
                        let claims = out.streams.entry(owner).or_default();
                        claims.entry(*mcid).or_insert(id);
                    }
                    if stream.is_none() && *on == page {
                        kids.push(Object::Int(i64::from(*mcid)));
                        continue;
                    }
                    let mut dict = Dict::new();
                    dict.insert("Type", Name::from("MCR"));
                    if let Some(on) = on {
                        dict.insert("Pg", *on);
                    }
                    if let Some(stream) = stream {
                        dict.insert("Stm", *stream);
                    }
                    dict.insert("MCID", i64::from(*mcid));
                    kids.push(Object::Dict(dict));
                }
                StructureNode::Object { page: on, object } => {
                    out.objects.entry(*object).or_insert(id);
                    let mut dict = Dict::new();
                    dict.insert("Type", Name::from("OBJR"));
                    if let Some(on) = on {
                        dict.insert("Pg", *on);
                    }
                    dict.insert("Obj", *object);
                    kids.push(Object::Dict(dict));
                }
            }
        }
        let mut dict = element.extra.clone();
        for key in MODELLED {
            dict.remove(key);
        }
        dict.insert("Type", Name::from("StructElem"));
        dict.insert("S", Name::from(element.role.as_str()));
        dict.insert("P", parent);
        if let Some(page) = page {
            dict.insert("Pg", page);
        }
        if let Some(name) = &element.name {
            dict.insert("ID", Object::String(PdfString::literal(name.clone())));
            if !name.is_empty() {
                out.names.insert(name.clone(), id);
            }
        }
        for (key, value) in [
            ("T", &element.title),
            ("Alt", &element.alt),
            ("ActualText", &element.actual_text),
            ("Lang", &element.lang),
        ] {
            if let Some(value) = value {
                dict.insert(key, text(value));
            }
        }
        self.put_table_attributes(element, &mut dict);
        if !kids.is_empty() {
            dict.insert("K", kids);
        }
        self.store_mut().set(id, Object::Dict(dict));
        Ok(id)
    }

    /// Writes the table attributes that have fields into `dict`'s `/A`,
    /// beside any others of `Table`'s there.
    fn put_table_attributes(&self, element: &StructureElement, dict: &mut Dict) {
        let mut own = Dict::new();
        if let Some(scope) = element.scope {
            own.insert("Scope", Name::from(scope.as_str()));
        }
        if let Some(n) = element.row_span {
            own.insert("RowSpan", i64::from(n));
        }
        if let Some(n) = element.col_span {
            own.insert("ColSpan", i64::from(n));
        }
        if own.is_empty() {
            return;
        }
        let mut list = match dict.remove(b"A") {
            None => Vec::new(),
            Some(a) => match self.store().resolve(&a) {
                Object::Array(items) => items,
                _ => vec![a],
            },
        };
        let table = list.iter_mut().find_map(|item| match item {
            Object::Dict(d) if d.get_name(b"O") == Some(b"Table") => Some(d),
            _ => None,
        });
        match table {
            Some(table) => {
                for (key, value) in own.iter() {
                    table.insert(key.clone(), value.clone());
                }
            }
            None => {
                own.insert("O", Name::from("Table"));
                list.push(Object::Dict(own));
            }
        }
        dict.insert("A", list);
    }

    /// Gives `owner` an entry `value` in the parent tree, under the key it
    /// has in `entry` if that is free, or a new one.
    fn own(
        &mut self,
        owner: ObjId,
        entry: &str,
        keys: &mut BTreeMap<i64, Object>,
        next: &mut i64,
        value: ObjId,
    ) -> Result<()> {
        // A tree read from a file may name objects that are not there; the
        // elements keep them, as they were, but there is nothing to key.
        let Ok(object) = self.store().get(owner) else {
            return Ok(());
        };
        let mut object = (*object).clone();
        let dict = match &mut object {
            Object::Dict(d) => d,
            Object::Stream(s) => &mut s.dict,
            _ => return Ok(()),
        };
        let old = dict
            .get_int(entry.as_bytes())
            .filter(|k| (0..MAX_KEY).contains(k) && !keys.contains_key(k));
        let key = match old {
            Some(key) => key,
            None => {
                while keys.contains_key(next) {
                    *next += 1;
                }
                *next
            }
        };
        *next = (*next).max(key + 1);
        keys.insert(key, Object::Ref(value));
        if old.is_none() {
            dict.insert(entry, key);
            self.store_mut().set(owner, object);
        }
        Ok(())
    }
}

/// What reading a tree has met.
struct Walk {
    seen: HashSet<ObjId>,
    budget: usize,
}

/// What writing a tree collects for the trees that index it.
#[derive(Default)]
struct Written {
    used: HashSet<ObjId>,
    /// Page or form → its MCIDs → the element each is in.
    streams: BTreeMap<ObjId, BTreeMap<u32, ObjId>>,
    /// Annotation or XObject → the element it is in.
    objects: BTreeMap<ObjId, ObjId>,
    names: BTreeMap<Vec<u8>, ObjId>,
}

/// Checks a tree before any of it is written.
struct Check<'a> {
    max_depth: u32,
    names: HashSet<&'a [u8]>,
    objects: HashSet<ObjId>,
}

impl<'a> Check<'a> {
    fn element(&mut self, element: &'a StructureElement, depth: u32) -> Result<()> {
        if depth >= self.max_depth {
            return Err(Error::Limit(LimitKind::Depth));
        }
        if element.role.is_empty() {
            return Err(Error::syntax(0, "a structure element needs a role"));
        }
        if let Some(name) = &element.name
            && !name.is_empty()
            && !self.names.insert(name)
        {
            return Err(Error::syntax(0, "structure element names must be unique"));
        }
        for child in &element.children {
            match child {
                StructureNode::Element(e) => self.element(e, depth + 1)?,
                StructureNode::Content { mcid, .. } if *mcid >= MAX_MCID => {
                    return Err(Error::Limit(LimitKind::Objects));
                }
                StructureNode::Object { object, .. } if !self.objects.insert(*object) => {
                    return Err(Error::syntax(0, "an object is in two structure elements"));
                }
                _ => {}
            }
        }
        Ok(())
    }
}
