//! Links and bookmarks: what the document adds around its pages' drawing.
//!
//! Both are given in a page's own scene units, as the scene was drawn (origin
//! top-left, y down), and point at pages by index. Page objects only exist
//! when the document is finished, so they are resolved then: link
//! annotations go on their pages, and bookmarks become the outline through
//! [`Document::set_outlines`](otf_pdf_doc::Document::set_outlines).

use std::collections::BTreeMap;

use otf_2d_engine_geom::{Point, Rect};
use otf_pdf_doc::encode_text_string;
use otf_pdf_syntax::{Dict, Name, ObjId, Object, PdfString};

use crate::{Error, Result};

/// Where a link or bookmark goes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Target {
    /// A web address or other URI. Characters outside ASCII are
    /// percent-encoded, as PDF URIs are ASCII.
    Uri(String),
    /// A page of this document, by index (0-based).
    Page {
        /// The page.
        page: usize,
        /// The point to show at the window's top-left corner, in that page's
        /// scene units; `None` shows the whole page.
        at: Option<Point>,
    },
    /// A destination added with
    /// [`PdfWriter::add_named_destination`](crate::PdfWriter::add_named_destination),
    /// by name.
    Named(String),
}

impl Target {
    /// A link to `uri`.
    pub fn uri(uri: impl Into<String>) -> Target {
        Target::Uri(uri.into())
    }

    /// A link to the whole of page `page`.
    pub fn page(page: usize) -> Target {
        Target::Page { page, at: None }
    }

    /// A link to `at` on page `page`.
    pub fn page_at(page: usize, at: Point) -> Target {
        Target::Page { page, at: Some(at) }
    }

    /// A link to the destination named `name`.
    pub fn named(name: impl Into<String>) -> Target {
        Target::Named(name.into())
    }
}

/// One bookmark (outline entry) and those nested under it.
#[derive(Debug, Clone, PartialEq)]
pub struct Bookmark {
    /// The title shown.
    pub title: String,
    /// Where it goes.
    pub target: Target,
    /// Whether its children show when the document opens.
    pub open: bool,
    /// Bookmarks nested under it, in order.
    pub children: Vec<Bookmark>,
}

impl Bookmark {
    /// A bookmark with no children, shown closed.
    pub fn new(title: impl Into<String>, target: Target) -> Bookmark {
        Bookmark {
            title: title.into(),
            target,
            open: false,
            children: Vec::new(),
        }
    }

    /// With `children` nested under it, shown open.
    pub fn with_children(mut self, children: Vec<Bookmark>) -> Bookmark {
        self.children = children;
        self.open = true;
        self
    }
}

/// A link waiting for its page objects.
#[derive(Debug, Clone)]
pub(crate) struct Link {
    pub page: usize,
    pub area: Rect,
    pub target: Target,
    /// The ID of the `Link` element it is in, if it was given one.
    pub tag: Option<String>,
}

/// How a page's scene units map to its PDF space.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PageSpace {
    /// Points per scene unit.
    pub scale: f64,
    /// The page's height in scene units.
    pub height: f64,
}

impl PageSpace {
    /// A scene point in PDF page space (points, y up).
    pub fn point(self, p: Point) -> (f64, f64) {
        (p.x * self.scale, (self.height - p.y) * self.scale)
    }

    /// A rectangle in points from the page's top-left corner as a PDF one.
    pub fn points_rect(self, r: Rect) -> [f64; 4] {
        let height = self.height * self.scale;
        [r.x0, height - r.y1, r.x1, height - r.y0]
    }

    /// A scene rectangle as a PDF rectangle, normalised.
    pub fn rect(self, r: Rect) -> [f64; 4] {
        let (x0, y0) = self.point(Point::new(r.x0, r.y0));
        let (x1, y1) = self.point(Point::new(r.x1, r.y1));
        [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
    }
}

/// Checks a link area: finite, with some extent.
pub(crate) fn check_area(area: Rect) -> Result<()> {
    let finite = [area.x0, area.y0, area.x1, area.y1]
        .iter()
        .all(|v| v.is_finite());
    if finite && area.x0 != area.x1 && area.y0 != area.y1 {
        Ok(())
    } else {
        Err(Error::InvalidLink(
            "a link area must be finite and not empty",
        ))
    }
}

/// A named destination waiting for its page objects.
#[derive(Debug, Clone)]
pub(crate) struct Destination {
    pub page: usize,
    pub at: Option<Point>,
}

/// What targets are resolved against once the pages are written.
pub(crate) struct Places<'a> {
    /// Each page's object.
    pub pages: &'a [ObjId],
    /// How each page's scene units map to it.
    pub spaces: &'a [PageSpace],
    /// The document's named destinations.
    pub names: &'a BTreeMap<String, Destination>,
}

/// The name tree's entries for `places`' named destinations.
pub(crate) fn destinations(places: &Places<'_>) -> Result<Vec<(Vec<u8>, Object)>> {
    places
        .names
        .iter()
        .map(|(name, d)| {
            let dest = explicit(d.page, d.at, places)?;
            Ok((encode_text_string(name), dest))
        })
        .collect()
}

/// `/OpenAction` for `target`: a destination array, or a `GoTo` action for
/// a named one, as the entry takes no bare name.
pub(crate) fn open_action(target: &Target, places: &Places<'_>) -> Result<Object> {
    Ok(match resolve(target, places)? {
        Resolved::Dest(Object::String(name)) => {
            let mut action = Dict::new();
            action.insert("Type", Name::from("Action"));
            action.insert("S", Name::from("GoTo"));
            action.insert("D", Object::String(name));
            Object::Dict(action)
        }
        Resolved::Dest(dest) => dest,
        Resolved::Action(action) => Object::Dict(action),
    })
}

/// The explicit destination array for `at` on page `page`.
fn explicit(page: usize, at: Option<Point>, places: &Places<'_>) -> Result<Object> {
    let (Some(id), Some(space)) = (places.pages.get(page), places.spaces.get(page)) else {
        return Err(Error::InvalidPage(page));
    };
    Ok(Object::Array(match at {
        Some(p) if p.x.is_finite() && p.y.is_finite() => {
            let (x, y) = space.point(p);
            vec![
                Object::Ref(*id),
                Object::Name(Name::from("XYZ")),
                Object::Real(x),
                Object::Real(y),
                Object::Null,
            ]
        }
        Some(_) => return Err(Error::InvalidLink("a link point must be finite")),
        None => vec![Object::Ref(*id), Object::Name(Name::from("Fit"))],
    }))
}

/// The destination or action for `target`.
pub(crate) fn resolve(target: &Target, places: &Places<'_>) -> Result<Resolved> {
    match target {
        Target::Uri(uri) => {
            let mut action = Dict::new();
            action.insert("Type", Name::from("Action"));
            action.insert("S", Name::from("URI"));
            action.insert("URI", Object::String(PdfString::literal(ascii_uri(uri))));
            Ok(Resolved::Action(action))
        }
        Target::Page { page, at } => Ok(Resolved::Dest(explicit(*page, *at, places)?)),
        Target::Named(name) => {
            if !places.names.contains_key(name) {
                return Err(Error::UnknownDestination(name.clone()));
            }
            Ok(Resolved::Dest(Object::String(PdfString::literal(
                encode_text_string(name),
            ))))
        }
    }
}

/// A target, resolved.
pub(crate) enum Resolved {
    /// `/Dest`: a page in this document, or a named destination.
    Dest(Object),
    /// `/A`: an action.
    Action(Dict),
}

/// A link annotation over `rect` (PDF space) on page `page`.
pub(crate) fn annotation(page: ObjId, rect: [f64; 4], target: Resolved) -> Dict {
    let mut d = Dict::new();
    d.insert("Type", Name::from("Annot"));
    d.insert("Subtype", Name::from("Link"));
    d.insert(
        "Rect",
        rect.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
    );
    // No border: the page draws what the link looks like.
    d.insert(
        "Border",
        vec![Object::Int(0), Object::Int(0), Object::Int(0)],
    );
    d.insert("P", page);
    match target {
        Resolved::Dest(dest) => d.insert("Dest", dest),
        Resolved::Action(action) => d.insert("A", action),
    };
    d
}

/// The outline items for `bookmarks`.
pub(crate) fn outline(
    bookmarks: &[Bookmark],
    places: &Places<'_>,
) -> Result<Vec<otf_pdf_doc::OutlineItem>> {
    bookmarks
        .iter()
        .map(|b| {
            let (dest, action) = match resolve(&b.target, places)? {
                Resolved::Dest(dest) => (Some(dest), None),
                Resolved::Action(action) => (None, Some(action)),
            };
            Ok(otf_pdf_doc::OutlineItem {
                id: None,
                title: b.title.clone(),
                dest,
                action,
                open: b.open,
                children: outline(&b.children, places)?,
                extra: Dict::new(),
            })
        })
        .collect()
}

/// `uri` as ASCII: bytes outside printable ASCII, and spaces, are
/// percent-encoded.
fn ascii_uri(uri: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(uri.len());
    for b in uri.bytes() {
        if b.is_ascii_graphic() {
            out.push(b);
        } else {
            out.extend(format!("%{b:02X}").bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_are_ascii() {
        assert_eq!(
            ascii_uri("https://example.com/a b"),
            b"https://example.com/a%20b"
        );
        assert_eq!(
            ascii_uri("https://ex.com/நன்றி").len(),
            "https://ex.com/".len() + 3 * 15
        );
        assert!(ascii_uri("https://ex.com/நன்றி").is_ascii());
    }

    #[test]
    fn scene_points_map_to_the_page() {
        let space = PageSpace {
            scale: 2.0,
            height: 100.0,
        };
        assert_eq!(space.point(Point::new(10.0, 0.0)), (20.0, 200.0));
        assert_eq!(
            space.rect(Rect::new(10.0, 20.0, 30.0, 40.0)),
            [20.0, 120.0, 60.0, 160.0]
        );
    }

    #[test]
    fn areas_must_have_extent() {
        assert!(check_area(Rect::new(0.0, 0.0, 1.0, 1.0)).is_ok());
        assert!(check_area(Rect::new(0.0, 0.0, 0.0, 1.0)).is_err());
        assert!(check_area(Rect::new(0.0, 0.0, f64::NAN, 1.0)).is_err());
    }

    #[test]
    fn page_targets_resolve_or_fail() {
        let pages = [ObjId {
            num: 5,
            generation: 0,
        }];
        let spaces = [PageSpace {
            scale: 1.0,
            height: 50.0,
        }];
        let places = Places {
            pages: &pages,
            spaces: &spaces,
            names: &BTreeMap::new(),
        };
        let Resolved::Dest(Object::Array(dest)) =
            resolve(&Target::page_at(0, Point::new(3.0, 10.0)), &places).unwrap()
        else {
            panic!("not a destination");
        };
        assert_eq!(
            dest[0],
            Object::Ref(ObjId {
                num: 5,
                generation: 0
            })
        );
        assert_eq!(dest[1], Object::Name(Name::from("XYZ")));
        assert_eq!(
            (dest[2].clone(), dest[3].clone()),
            (Object::Real(3.0), Object::Real(40.0))
        );
        assert!(matches!(
            resolve(&Target::page(1), &places),
            Err(Error::InvalidPage(1))
        ));
    }
}
