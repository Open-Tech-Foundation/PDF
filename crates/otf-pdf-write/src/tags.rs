//! Tagged PDF (DECISIONS.md D53): the scenes' content tags (2D-Engine D-65)
//! as marked content on the page and a structure tree for the document.
//!
//! While a page is written, [`Marks`] wraps each stretch of draws in one
//! marked-content sequence, for the innermost element it is in or as an
//! artifact, and notes what happened as [`TagEvent`]s. Once the page is
//! written, [`Tags`] merges them into the document's elements; a page that
//! fails adds none.

use std::collections::{BTreeMap, HashMap};

use otf_2d_engine_scene::{DrawItem, ResolvedScene};
use otf_pdf_doc::{StructureElement, StructureNode, TableScope, is_language_tag};
use otf_pdf_syntax::{Dict, Name, ObjId, Object};

use crate::content::Content;
use crate::layers::{LAYER_ROLE, Layers};
use crate::{Error, Result};

/// The standard structure types of PDF 1.7 (ISO 32000-1 §14.8.4).
const STANDARD_ROLES: &[&str] = &[
    "Document",
    "Part",
    "Art",
    "Sect",
    "Div",
    "BlockQuote",
    "Caption",
    "TOC",
    "TOCI",
    "Index",
    "NonStruct",
    "Private",
    "P",
    "H",
    "H1",
    "H2",
    "H3",
    "H4",
    "H5",
    "H6",
    "L",
    "LI",
    "Lbl",
    "LBody",
    "Table",
    "TR",
    "TH",
    "TD",
    "THead",
    "TBody",
    "TFoot",
    "Span",
    "Quote",
    "Note",
    "Reference",
    "BibEntry",
    "Code",
    "Link",
    "Annot",
    "Ruby",
    "RB",
    "RT",
    "RP",
    "Warichu",
    "WT",
    "WP",
    "Figure",
    "Formula",
    "Form",
];

/// Types that group other elements and hold no content of their own. Shapes
/// drawn directly in one (a table's rules, a section's background) are
/// decoration.
const GROUPING_ROLES: &[&str] = &[
    "Document",
    "Part",
    "Art",
    "Sect",
    "Div",
    "BlockQuote",
    "TOC",
    "TOCI",
    "Index",
    "L",
    "LI",
    "Table",
    "TR",
    "THead",
    "TBody",
    "TFoot",
];

/// How deep elements may nest, the root included: readers, ours among them,
/// stop at about this depth. A scene nests at most 256 tags, and elements
/// continued on other pages could otherwise go deeper.
const MAX_DEPTH: u32 = 200;

/// The most rows or columns a cell may span.
const MAX_SPAN: u32 = 1000;

pub(crate) fn is_grouping(role: &str) -> bool {
    GROUPING_ROLES.contains(&role)
}

/// What tagged PDF says of an element beyond what a scene's content tag
/// carries, for [`PdfWriter::set_tag_attributes`](crate::PdfWriter::set_tag_attributes).
///
/// ```
/// use otf_pdf_write::{TableScope, TagAttributes};
///
/// let header = TagAttributes::new().scope(TableScope::Column).col_span(2);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct TagAttributes {
    /// The text the element stands for, where it differs from what is drawn.
    pub actual_text: Option<String>,
    /// A title for people working with the structure.
    pub title: Option<String>,
    /// Which cells a `TH` heads.
    pub scope: Option<TableScope>,
    /// How many rows a `TH` or `TD` spans.
    pub row_span: Option<u32>,
    /// How many columns a `TH` or `TD` spans.
    pub col_span: Option<u32>,
}

impl TagAttributes {
    /// No attributes.
    pub fn new() -> TagAttributes {
        TagAttributes::default()
    }

    /// With `text` as the text the element stands for.
    pub fn actual_text(mut self, text: impl Into<String>) -> TagAttributes {
        self.actual_text = Some(text.into());
        self
    }

    /// With `title`.
    pub fn title(mut self, title: impl Into<String>) -> TagAttributes {
        self.title = Some(title.into());
        self
    }

    /// Heading the cells of `scope`.
    pub fn scope(mut self, scope: TableScope) -> TagAttributes {
        self.scope = Some(scope);
        self
    }

    /// Spanning `rows` rows.
    pub fn row_span(mut self, rows: u32) -> TagAttributes {
        self.row_span = Some(rows);
        self
    }

    /// Spanning `columns` columns.
    pub fn col_span(mut self, columns: u32) -> TagAttributes {
        self.col_span = Some(columns);
        self
    }
}

/// What kind of element a content tag is.
enum Kind<'a> {
    /// An element of this role.
    Element(&'a str),
    /// Not content: `Artifact`.
    Artifact,
    /// A layer (D63): no structure either, but content to write.
    Layer,
    /// An ID alone, which is SVG's: no structure.
    Transparent,
}

fn kind<'a>(role: Option<&'a str>, alt: Option<&str>, lang: Option<&str>) -> Kind<'a> {
    match role {
        Some("Artifact") => Kind::Artifact,
        Some(LAYER_ROLE) => Kind::Layer,
        // An empty role is none.
        Some(role) if !role.is_empty() => Kind::Element(role),
        _ if alt.is_some() || lang.is_some() => Kind::Element("Span"),
        _ => Kind::Transparent,
    }
}

/// Whether `resolved` has a tag that is an element or an artifact.
pub(crate) fn is_tagged(resolved: &ResolvedScene<'_>) -> bool {
    resolved.items().any(|item| match item {
        DrawItem::BeginTag {
            role, alt, lang, ..
        } => !matches!(kind(role, alt, lang), Kind::Transparent | Kind::Layer),
        _ => false,
    })
}

// ------------------------------------------------------------ on the page

/// One thing that happened to the structure while a page was written.
#[derive(Debug)]
pub(crate) enum TagEvent {
    Open {
        role: String,
        id: Option<String>,
        alt: Option<String>,
        lang: Option<String>,
    },
    Close,
    /// A marked-content sequence of the innermost element. `stream` counts
    /// the page's own content (0) and its layers' forms.
    Content {
        stream: usize,
        mcid: u32,
    },
    /// Text drawn in a link, for its description.
    Text(String),
}

/// What a draw is, for whom it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Drawing {
    Shape,
    TextOrImage,
}

#[derive(Debug)]
enum Open {
    Element {
        role: String,
        id: Option<String>,
        grouping: bool,
    },
    Artifact,
    Transparent,
}

/// Marks a page's content as it is written. Sequences never nest: each holds
/// the draws of one element, or an artifact, up to the next tag or layer
/// boundary.
#[derive(Debug, Default)]
pub(crate) struct Marks {
    /// Whether to mark at all: untagged scenes are written without.
    active: bool,
    pub events: Vec<TagEvent>,
    stack: Vec<Open>,
    /// The sequence open in the current stream: whether an artifact's.
    open: Option<bool>,
    /// The writer's stream index of each stream of the page.
    pub streams: Vec<usize>,
    /// The page's index, for naming its elements.
    page: usize,
    /// What the document's profiles want noted, and what was.
    wants: Wants,
    pub notes: Vec<(String, Note)>,
    layers: Layers,
    /// For each open tag, whether it is a layer.
    in_layer: Vec<bool>,
}

/// Something drawn that a profile may not allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Note {
    /// Glyphs whose text is not known, and why.
    NoText(&'static str),
    /// The missing-character glyph.
    Notdef,
    /// Text in a private use area.
    PrivateUse,
    /// A colour in `DeviceCMYK`.
    Cmyk,
    /// An image in an ICC profile of a version the profile's PDF lacks.
    NewerIcc,
    /// An annotation without contents.
    Undescribed,
    /// Transparency, and what brings it.
    Transparency(&'static str),
}

impl Note {
    pub fn problem(self) -> &'static str {
        match self {
            Note::NoText(why) => why,
            Note::Notdef => "draws .notdef, a character its font does not have",
            Note::PrivateUse => "has private-use characters, which stand for no known text",
            Note::Cmyk => {
                "uses CMYK, or a spot colour with a CMYK alternate; \
                 the output intent is sRGB"
            }
            Note::NewerIcc => {
                "has an image in an ICC profile of a later version than \
                 the PDF/A part allows; convert it to sRGB"
            }
            Note::Undescribed => "has no contents to say what it is",
            Note::Transparency(feature) => feature,
        }
    }
}

/// Which [`Note`]s the document's profiles ask for (D54, D55).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Wants {
    /// Mark everything, tagged or not.
    pub marked: bool,
    /// Text for every glyph.
    pub every_glyph: bool,
    pub notdef: bool,
    pub private_use: bool,
    pub cmyk: bool,
    /// The newest major version of ICC profile allowed, if there is one.
    pub newest_icc: Option<u8>,
    pub transparency: bool,
}

impl Marks {
    pub fn new(active: bool, wants: Wants, page: usize, layers: Layers) -> Marks {
        Marks {
            active,
            wants,
            page,
            layers,
            ..Marks::default()
        }
    }

    /// Whether an ICC profile of major version `version` is too new.
    pub fn too_new(&self, version: u8) -> bool {
        self.wants.newest_icc.is_some_and(|newest| version > newest)
    }

    /// Whether every glyph must have its text.
    pub fn every_glyph(&self) -> bool {
        self.wants.every_glyph
    }

    /// Notes something the innermost element draws, if a profile asks.
    pub fn note(&mut self, note: Note) {
        let wanted = match note {
            Note::NoText(_) => self.wants.every_glyph,
            Note::Notdef => self.wants.notdef,
            Note::PrivateUse => self.wants.private_use,
            Note::Cmyk => self.wants.cmyk,
            Note::NewerIcc => self.wants.newest_icc.is_some(),
            // The writer's own to note.
            Note::Undescribed => false,
            Note::Transparency(_) => self.wants.transparency,
        };
        if !wanted {
            return;
        }
        let element = self
            .stack
            .iter()
            .rev()
            .find_map(|o| match o {
                Open::Element { role, id, .. } => Some(describe(role, id.as_deref(), self.page)),
                Open::Artifact => Some(describe("an artifact", None, self.page)),
                Open::Transparent => None,
            })
            .unwrap_or_else(|| describe("untagged content", None, self.page));
        let found = (element, note);
        if !self.notes.contains(&found) {
            self.notes.push(found);
        }
    }

    /// Stops marking, for the content of a tiling pattern: it stands in
    /// many places at once, and belongs to what is painted with it. Returns
    /// what [`resume`](Self::resume) takes.
    pub fn pause(&mut self) -> (bool, Option<bool>) {
        (std::mem::replace(&mut self.active, false), self.open.take())
    }

    pub fn resume(&mut self, (active, open): (bool, Option<bool>)) {
        self.active = active;
        self.open = open;
    }

    /// Whether the document has layers to put content in.
    pub fn has_layers(&self) -> bool {
        !self.layers.is_empty()
    }

    /// Whether content is being marked.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Makes what follows an artifact, until [`end`](Self::end): a mask's
    /// content, which is never shown.
    pub fn begin_artifact(&mut self, content: &mut Content) {
        if self.active {
            self.close(content);
            self.stack.push(Open::Artifact);
        }
        self.in_layer.push(false);
    }

    /// Numbers a new stream of the page. One that is not marked has none.
    pub fn stream(&mut self) -> usize {
        if !self.active {
            return usize::MAX;
        }
        self.streams.push(usize::MAX);
        self.streams.len() - 1
    }

    pub fn begin(
        &mut self,
        content: &mut Content,
        role: Option<&str>,
        id: Option<&str>,
        alt: Option<&str>,
        lang: Option<&str>,
    ) {
        self.close(content);
        // Layers are marked whether the structure is or not.
        let layer = matches!(kind(role, alt, lang), Kind::Layer)
            .then(|| self.layers.resource(id.unwrap_or_default()))
            .flatten();
        self.in_layer.push(layer.is_some());
        if let Some(name) = layer {
            let names = [LAYER_ROLE, name.as_str()];
            content.op(b"BDC", names.map(|n| Object::Name(Name::from(n))).to_vec());
        }
        if !self.active {
            return;
        }
        let in_artifact = self.stack.iter().any(|o| matches!(o, Open::Artifact));
        let open = match kind(role, alt, lang) {
            Kind::Transparent | Kind::Layer => Open::Transparent,
            _ if in_artifact => Open::Artifact,
            Kind::Artifact => Open::Artifact,
            Kind::Element(role) => {
                self.events.push(TagEvent::Open {
                    role: role.to_owned(),
                    id: id.filter(|i| !i.is_empty()).map(str::to_owned),
                    alt: alt.map(str::to_owned),
                    lang: lang.map(str::to_owned),
                });
                Open::Element {
                    grouping: is_grouping(role),
                    role: role.to_owned(),
                    id: id.filter(|i| !i.is_empty()).map(str::to_owned),
                }
            }
        };
        self.stack.push(open);
    }

    pub fn end(&mut self, content: &mut Content) {
        self.close(content);
        if self.in_layer.pop() == Some(true) {
            content.op(b"EMC", Vec::new());
        }
        if !self.active {
            return;
        }
        if let Some(Open::Element { .. }) = self.stack.pop() {
            self.events.push(TagEvent::Close);
        }
    }

    /// Called before each draw: opens the sequence it belongs in, unless it
    /// is the one open.
    pub fn mark(&mut self, content: &mut Content, drawing: Drawing) {
        if !self.active {
            return;
        }
        let owner = self
            .stack
            .iter()
            .rev()
            .find(|o| !matches!(o, Open::Transparent));
        let role = match owner {
            Some(Open::Element { grouping, role, .. })
                if !(*grouping && drawing == Drawing::Shape) =>
            {
                Some(role)
            }
            _ => None,
        };
        if self.open == Some(role.is_none()) {
            return;
        }
        if self.open.is_some() {
            content.op(b"EMC", Vec::new());
        }
        self.open = Some(role.is_none());
        match role {
            None => content.op(b"BMC", vec![Object::Name(Name::from("Artifact"))]),
            Some(role) => {
                let mcid = content.next_mcid;
                content.next_mcid += 1;
                let mut props = Dict::new();
                props.insert("MCID", i64::from(mcid));
                content.op(
                    b"BDC",
                    vec![Object::Name(Name::from(role.as_str())), Object::Dict(props)],
                );
                self.events.push(TagEvent::Content {
                    stream: content.stream,
                    mcid,
                });
            }
        }
    }

    /// Ends the open sequence, if any: at tag and layer boundaries.
    pub fn close(&mut self, content: &mut Content) {
        if self.open.take().is_some() {
            content.op(b"EMC", Vec::new());
        }
    }

    /// Notes `text` as drawn, where a description may need it.
    pub fn text(&mut self, text: &str) {
        let in_link = self
            .stack
            .iter()
            .any(|o| matches!(o, Open::Element { role, .. } if role == "Link"));
        if in_link && !self.stack.iter().any(|o| matches!(o, Open::Artifact)) {
            self.events.push(TagEvent::Text(text.to_owned()));
        }
    }
}

// --------------------------------------------------------- in the document

/// Something in an element, in reading order.
#[derive(Debug)]
pub(crate) enum Kid {
    Element(usize),
    /// Marked content of stream `stream` of the writer's, on page `page`.
    Content {
        page: usize,
        stream: usize,
        mcid: u32,
    },
    Text(String),
    /// A link annotation: an index into the writer's links.
    Link(usize),
    /// Another annotation: an index into the writer's.
    Annotation(usize),
}

/// An element of the document.
#[derive(Debug)]
pub(crate) struct Element {
    pub role: String,
    pub id: Option<String>,
    pub alt: Option<String>,
    pub lang: Option<String>,
    pub attributes: TagAttributes,
    /// The page it starts on.
    pub page: usize,
    pub kids: Vec<Kid>,
    depth: u32,
}

/// The document's elements; the first is the `Document` all others are in.
#[derive(Debug)]
pub(crate) struct Tags {
    pub elements: Vec<Element>,
    by_id: HashMap<String, usize>,
    attributes: BTreeMap<String, TagAttributes>,
}

const ROOT: usize = 0;

impl Default for Tags {
    fn default() -> Self {
        Tags {
            elements: vec![Element {
                role: "Document".into(),
                id: None,
                alt: None,
                lang: None,
                attributes: TagAttributes::default(),
                page: 0,
                kids: Vec::new(),
                depth: 0,
            }],
            by_id: HashMap::new(),
            attributes: BTreeMap::new(),
        }
    }
}

/// How an element is named in errors: `TH "price" on page 2`, pages counted
/// from 1.
pub(crate) fn describe(role: &str, id: Option<&str>, page: usize) -> String {
    match id {
        Some(id) => format!("{role} {id:?} on page {}", page + 1),
        None => format!("{role} on page {}", page + 1),
    }
}

impl Element {
    pub fn describe(&self) -> String {
        describe(&self.role, self.id.as_deref(), self.page)
    }
}

impl Tags {
    pub fn set_attributes(&mut self, id: String, attributes: TagAttributes) {
        self.attributes.insert(id, attributes);
    }

    /// Whether any element holds content or a link.
    pub fn has_content(&self) -> bool {
        self.elements.iter().any(|e| {
            e.kids
                .iter()
                .any(|k| matches!(k, Kid::Content { .. } | Kid::Link(_) | Kid::Annotation(_)))
        })
    }

    pub fn element(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    /// Checks `resolved`'s tags before anything of page `page` is written:
    /// every role standard, languages well formed, elements continued with
    /// the role they have, and nesting within what readers take.
    pub fn check(&self, resolved: &ResolvedScene<'_>, page: usize) -> Result<()> {
        // Elements this page opens, by id: role and depth.
        let mut new: HashMap<&str, (&str, u32)> = HashMap::new();
        // Each open tag's depth, and whether it is in an artifact.
        let mut stack: Vec<(u32, bool)> = vec![(0, false)];
        for item in resolved.items() {
            match item {
                DrawItem::BeginTag {
                    role,
                    id,
                    alt,
                    lang,
                } => {
                    let (depth, artifact) = stack.last().copied().unwrap_or_default();
                    let role = match kind(role, alt, lang) {
                        Kind::Element(role) if !artifact => role,
                        Kind::Transparent | Kind::Layer => {
                            stack.push((depth, artifact));
                            continue;
                        }
                        _ => {
                            stack.push((depth, true));
                            continue;
                        }
                    };
                    let id = id.filter(|i| !i.is_empty());
                    let refuse = |why| {
                        Err(Error::InvalidTag {
                            element: describe(role, id, page),
                            why,
                        })
                    };
                    if !STANDARD_ROLES.contains(&role) {
                        return refuse("is not a standard structure type");
                    }
                    if lang.is_some_and(|l| !l.is_empty() && !is_language_tag(l)) {
                        return refuse("has a language that is not a BCP 47 tag");
                    }
                    let known = id.and_then(|id| {
                        new.get(id).copied().or_else(|| {
                            let e = self.elements.get(*self.by_id.get(id)?)?;
                            Some((e.role.as_str(), e.depth))
                        })
                    });
                    let depth = match known {
                        Some((other, _)) if other != role => {
                            return refuse("has the ID of an element of another type");
                        }
                        Some((_, depth)) => depth,
                        None if role == "Document" && depth == 0 => 0,
                        None => depth + 1,
                    };
                    if depth > MAX_DEPTH {
                        return refuse("is nested too deep");
                    }
                    if let Some(id) = id {
                        new.insert(id, (role, depth));
                    }
                    stack.push((depth, false));
                }
                DrawItem::EndTag => {
                    stack.pop();
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Adds what page `page` did, checked before by [`check`](Self::check).
    pub fn merge(&mut self, page: usize, marks: Marks) {
        let mut stack = vec![ROOT];
        for event in marks.events {
            let current = stack.last().copied().unwrap_or(ROOT);
            let kid = match event {
                TagEvent::Open {
                    role,
                    id,
                    alt,
                    lang,
                } => {
                    let element = self.open(current, page, role, id);
                    if let Some(e) = self.elements.get_mut(element) {
                        e.alt = e.alt.take().or(alt);
                        e.lang = e.lang.take().or(lang);
                    }
                    stack.push(element);
                    continue;
                }
                TagEvent::Close => {
                    stack.pop();
                    continue;
                }
                TagEvent::Content { stream, mcid } => {
                    let Some(&stream) = marks.streams.get(stream) else {
                        continue;
                    };
                    Kid::Content { page, stream, mcid }
                }
                TagEvent::Text(text) => Kid::Text(text),
            };
            if let Some(e) = self.elements.get_mut(current) {
                e.kids.push(kid);
            }
        }
    }

    /// The element a tag opens: the one its ID names, the root for a
    /// `Document` at the top, or a new one.
    fn open(&mut self, parent: usize, page: usize, role: String, id: Option<String>) -> usize {
        if let Some(&known) = id.as_ref().and_then(|id| self.by_id.get(id)) {
            return known;
        }
        let element = if role == "Document" && parent == ROOT {
            if let Some(root) = self.elements.first_mut() {
                root.id = root.id.take().or_else(|| id.clone());
            }
            ROOT
        } else {
            self.add(parent, page, role, id.clone())
        };
        if let Some(id) = id {
            self.by_id.insert(id, element);
        }
        element
    }

    fn add(&mut self, parent: usize, page: usize, role: String, id: Option<String>) -> usize {
        let index = self.elements.len();
        let depth = self.elements.get(parent).map_or(0, |p| p.depth) + 1;
        self.elements.push(Element {
            role,
            id,
            alt: None,
            lang: None,
            attributes: TagAttributes::default(),
            page,
            kids: Vec::new(),
            depth,
        });
        if let Some(p) = self.elements.get_mut(parent) {
            p.kids.push(Kid::Element(index));
        }
        index
    }

    /// Puts link `link` in the element named `id`, or in a `Link` of its own
    /// at the end of the document without one.
    pub fn add_link(&mut self, link: usize, page: usize, id: Option<&str>) -> Result<()> {
        let element = match id {
            None => self.add(ROOT, page, "Link".into(), None),
            Some(id) => self
                .element(id)
                .ok_or_else(|| Error::UnknownTag(id.to_owned()))?,
        };
        let Some(e) = self.elements.get_mut(element) else {
            return Ok(());
        };
        if e.role != "Link" {
            return Err(Error::InvalidTag {
                element: e.describe(),
                why: "is not a Link, which a link must be in",
            });
        }
        e.kids.push(Kid::Link(link));
        Ok(())
    }

    /// Puts annotation `annotation` in an element of its own at the end of
    /// the document: an `Annot`, or a `Span` where PDF 1.4 has none.
    pub fn add_annotation(&mut self, annotation: usize, page: usize, pdf14: bool) {
        let role = if pdf14 { "Span" } else { "Annot" };
        let element = self.add(ROOT, page, role.into(), None);
        if let Some(e) = self.elements.get_mut(element) {
            e.kids.push(Kid::Annotation(annotation));
        }
    }

    /// Gives elements the attributes set for their IDs.
    pub fn apply_attributes(&mut self) -> Result<()> {
        for (id, attributes) in std::mem::take(&mut self.attributes) {
            let Some(element) = self.by_id.get(&id).copied() else {
                return Err(Error::UnknownTag(id));
            };
            let Some(e) = self.elements.get_mut(element) else {
                continue;
            };
            let refuse = |why| {
                Err(Error::InvalidTag {
                    element: e.describe(),
                    why,
                })
            };
            if attributes.scope.is_some() && e.role != "TH" {
                return refuse("has a scope, which only a TH has");
            }
            let spans = [attributes.row_span, attributes.col_span];
            if spans.iter().any(Option::is_some) && !matches!(e.role.as_str(), "TH" | "TD") {
                return refuse("has a span, which only a TH or TD has");
            }
            if spans.iter().flatten().any(|s| !(1..=MAX_SPAN).contains(s)) {
                return refuse("spans no cells, or more than 1000");
            }
            e.attributes = attributes;
        }
        Ok(())
    }

    /// What an element is in words: its alternate text, or the text in it.
    /// Kept for links; empty for other elements without an alternate.
    pub fn description(&self, element: usize) -> String {
        let mut out = String::new();
        self.describe_into(element, &mut out);
        out.trim().to_owned()
    }

    fn describe_into(&self, element: usize, out: &mut String) {
        let Some(e) = self.elements.get(element) else {
            return;
        };
        if let Some(text) = e.attributes.actual_text.as_ref().or(e.alt.as_ref()) {
            out.push_str(text);
            return;
        }
        for kid in &e.kids {
            match kid {
                Kid::Text(text) => out.push_str(text),
                Kid::Element(index) => self.describe_into(*index, out),
                _ => {}
            }
        }
    }

    /// The structure tree, with `pages`, `forms` (writer stream → form) and
    /// `links` and `annotations` as objects, with their pages.
    pub fn tree(
        &self,
        pages: &[ObjId],
        forms: &HashMap<usize, ObjId>,
        links: &[(usize, ObjId)],
        annotations: &[(usize, ObjId)],
    ) -> StructureElement {
        self.build(ROOT, pages, forms, links, annotations)
    }

    fn build(
        &self,
        element: usize,
        pages: &[ObjId],
        forms: &HashMap<usize, ObjId>,
        links: &[(usize, ObjId)],
        annotations: &[(usize, ObjId)],
    ) -> StructureElement {
        let Some(e) = self.elements.get(element) else {
            return StructureElement::default();
        };
        let children = e
            .kids
            .iter()
            .filter_map(|kid| {
                Some(match kid {
                    Kid::Element(index) => {
                        StructureNode::Element(self.build(*index, pages, forms, links, annotations))
                    }
                    Kid::Content { page, stream, mcid } => StructureNode::Content {
                        page: pages.get(*page).copied(),
                        stream: forms.get(stream).copied(),
                        mcid: *mcid,
                    },
                    Kid::Link(link) => {
                        let (page, object) = *links.get(*link)?;
                        StructureNode::Object {
                            page: pages.get(page).copied(),
                            object,
                        }
                    }
                    Kid::Annotation(annotation) => {
                        let (page, object) = *annotations.get(*annotation)?;
                        StructureNode::Object {
                            page: pages.get(page).copied(),
                            object,
                        }
                    }
                    Kid::Text(_) => return None,
                })
            })
            .collect();
        let mut out = StructureElement::new(e.role.as_str());
        out.name = e.id.as_ref().map(|id| id.as_bytes().to_vec());
        out.title = e.attributes.title.clone();
        out.alt = e.alt.clone();
        out.actual_text = e.attributes.actual_text.clone();
        out.lang = e.lang.clone();
        out.scope = e.attributes.scope;
        out.row_span = e.attributes.row_span;
        out.col_span = e.attributes.col_span;
        out.children = children;
        out
    }
}
