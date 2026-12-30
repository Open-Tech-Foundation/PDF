//! PDF creation for otf-pdf (PLAN Phase 6, DECISIONS.md D35 and D37).
//!
//! Drawing is described by 2D-Engine scenes; this crate writes them as PDF
//! pages. It owns no shape, paint or colour model of its own: everything a
//! page shows comes from a [`Scene`], read through 2D-Engine's vector
//! interface, with curves kept as curves, CMYK and spot colours kept as they
//! were, and source text carried to the PDF so that it can be searched and
//! copied.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use otf_pdf_write::PdfWriter;
//! use otf_pdf_write::scene::{FontRef, Scene, SceneUnit};
//! use otf_pdf_write::geom::Size;
//!
//! # let font_bytes: Vec<u8> = Vec::new();
//! let font = otf_fonts_core::Font::from_bytes(font_bytes.into(), 0)?;
//! let scene = Scene::with_unit(SceneUnit::Millimeter);
//! // ... draw into `scene` with a `SceneBuilder`, glyph runs using FontRef(0)
//!
//! let mut writer = PdfWriter::new();
//! writer.add_font(FontRef(0), font);
//! writer.add_scene(&scene, Size::new(210.0, 297.0))?; // an A4 page
//! let doc = writer.finish()?;
//! let bytes = doc.save(&otf_pdf_doc::SaveOptions::default())?;
//! # Ok(()) }
//! ```
//!
//! Fonts are subset and embedded when the document is finished. Gradients
//! become shading patterns (D39). Images come from the caller's registry
//! through [`PdfWriter::add_image`] or [`PdfWriter::add_encoded_image`]
//! (D40). Links and bookmarks are added with [`PdfWriter::add_link`] and
//! [`PdfWriter::set_bookmarks`] (D41); page boxes for print with
//! [`PdfWriter::set_page_boxes`] (D46). Page labels, named destinations and
//! how the document opens are set on the writer too (D51). Content tags make
//! a tagged PDF (D53), to PDF/UA-1 with [`PdfWriter::set_ua_profile`] (D54); [`PdfWriter::set_pdfa_profile`]
//! writes PDF/A (D55, D58). Box and drop shadows are images of their
//! density used as soft masks, at [`PdfWriter::set_shadow_resolution`]
//! (D49, D57). Blend modes, groups, soft masks, text render modes and
//! tiling patterns are PDF's own (D56). Variable fonts are drawn at each
//! run's position and CFF2 fonts embedded as CFF (D42). Document info
//! and language are set with [`PdfWriter::set_info`] and
//! [`PdfWriter::set_lang`], or on the finished [`Document`]. What this version cannot
//! write, such as image paints on strokes, is refused with
//! [`Error::Unsupported`] rather than drawn wrong.

mod annotations;
mod boxes;
mod cast;
mod content;
mod fonts;
mod gradient;
mod icc;
mod images;
mod layers;
mod letter_spacing;
mod links;
mod page;
mod resources;
mod shadow;
mod tags;
mod ua;

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use otf_2d_engine_color::BlendSpace;
use otf_2d_engine_geom::{Point, Rect, Size};
use otf_2d_engine_scene::{
    FontIdentity, FontRef, ImageRef, ResolveParams, ResolvedScene, Resolver, Scene, SceneUnit,
    VectorParams,
};
use otf_pdf_content::write_content;
use otf_pdf_doc::Document;
use otf_pdf_syntax::{Dict, Name, ObjId, Object, Stream};

use crate::annotations::Look;
pub use crate::annotations::{Annotation, AnnotationKind, NoteIcon};
pub use crate::boxes::PageBoxes;
use crate::content::Content;
use crate::fonts::Fonts;
use crate::images::ImageEntry;
pub use crate::images::RenderingIntent;
use crate::layers::Layers;
pub use crate::layers::{LAYER_ROLE, Layer};
pub use crate::links::{Bookmark, Target};
use crate::links::{Destination, Link, PageSpace, Places};
use crate::resources::{Group, MaskSource, Resources};
use crate::shadow::ShadowOptions;
pub use crate::shadow::{DEFAULT_MAX_MASK_PIXELS, DEFAULT_SHADOW_RESOLUTION};
pub use crate::tags::TagAttributes;
use crate::tags::{Marks, Note, Tags, Wants};
pub use crate::ua::UaProfile;

/// The document's title, author and the like, for [`PdfWriter::set_info`].
pub use otf_pdf_doc::Info;
/// Which cells a table header heads, for [`TagAttributes`].
pub use otf_pdf_doc::TableScope;
/// How the document is numbered and opened, for [`PdfWriter`]'s catalog
/// setters.
pub use otf_pdf_doc::{Duplex, LabelStyle, PageLabels, PageLayout, PageMode, ViewerPreferences};
/// The PDF/A profiles, for [`PdfWriter::set_pdfa_profile`], and how a
/// document falls short of one, or of a [`UaProfile`].
pub use otf_pdf_doc::{PdfA, Violation};

/// The 2D-Engine colour types scenes are painted with, re-exported so that a
/// caller uses the same version this crate reads.
pub use otf_2d_engine_color as color;
/// The 2D-Engine geometry types scenes are built from.
pub use otf_2d_engine_geom as geom;
/// The 2D-Engine scene: build pages with its `SceneBuilder`.
pub use otf_2d_engine_scene as scene;
/// `otf-pixels`, the version images are given to the writer in.
pub use otf_pixels as pixels;

/// What can go wrong while writing a PDF.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Building the PDF objects failed.
    Pdf(otf_pdf_syntax::Error),
    /// A font could not be read.
    Font(otf_fonts_core::Error),
    /// A font could not be subset, or forbids embedding.
    Subset(otf_fonts_subset::Error),
    /// The scene is in [`SceneUnit::Logical`] units, so its size on paper is
    /// unknown. Build it with a physical unit.
    UnitRequired,
    /// A glyph run uses a font that was not given to
    /// [`PdfWriter::add_font`].
    MissingFont(FontRef),
    /// The page size is zero, negative or not finite.
    InvalidPageSize,
    /// An image could not be read or decoded.
    Image(otf_pixels::PixelsError),
    /// A glyph run has more variation coordinates than its font has axes.
    InvalidVariations(FontRef),
    /// A link or bookmark names a page the document does not have.
    InvalidPage(usize),
    /// A link, bookmark or open action names a destination that was not
    /// added with [`PdfWriter::add_named_destination`].
    UnknownDestination(String),
    /// A named destination has no name, or one already taken.
    InvalidDestination(&'static str),
    /// Page labels, viewer preferences or an open action PDF does not allow.
    InvalidCatalog(&'static str),
    /// A link's area or point is not finite, or the area is empty.
    InvalidLink(&'static str),
    /// A scene puts content in a layer, named by its ID, that was not added
    /// with [`PdfWriter::add_layer`].
    UnknownLayer(String),
    /// An annotation cannot be shown: its area is not finite or is empty, or
    /// there is nothing to draw.
    InvalidAnnotation(&'static str),
    /// A page box (named) is not finite, is empty, or reaches past the page
    /// or a box it must lie in.
    InvalidPageBox(&'static str, &'static str),
    /// An image draw or paint uses an image that was not given to
    /// [`PdfWriter::add_image`] or [`PdfWriter::add_encoded_image`].
    MissingImage(ImageRef),
    /// The font given to [`PdfWriter::add_font`] for a handle is not the
    /// face the scene recorded for it with `SceneBuilder::add_font`
    /// (2D-Engine D-97): fonts given in another order, or from another
    /// collection. `expected` is `None` when the scene records no face for
    /// the handle. Nothing of the scene is written.
    FontMismatch {
        /// The handle.
        font: FontRef,
        /// The face the scene records, as (fingerprint, index).
        expected: Option<FontIdentity>,
        /// The face given to the writer.
        found: FontIdentity,
    },
    /// A shadow's mask, a box's or a layer's, would have more pixels than the writer's limit
    /// ([`PdfWriter::set_max_mask_pixels`]). Nothing of the scene is
    /// written; lower the shadow resolution or raise the limit.
    ShadowTooLarge {
        /// The pixels the mask would have.
        pixels: u64,
        /// The limit.
        limit: u64,
    },
    /// A shadow resolution that is not finite and positive.
    InvalidResolution,
    /// A content tag, or attributes given for one, that tagged PDF does not
    /// allow. Nothing of a scene with one is written.
    InvalidTag {
        /// The element, as `TH "price" on page 2`, pages counted from 1.
        element: String,
        /// What is wrong with it.
        why: &'static str,
    },
    /// A link or attributes name a content tag ID no scene has given an
    /// element.
    UnknownTag(String),
    /// The document does not meet the profile set with
    /// [`PdfWriter::set_ua_profile`]: everything found, each naming its
    /// element.
    NotAccessible(UaProfile, Vec<Violation>),
    /// The document does not meet the profile set with
    /// [`PdfWriter::set_pdfa_profile`]: everything found, each naming its
    /// element or page.
    NotArchival(PdfA, Vec<Violation>),
    /// The scene uses something this version cannot write yet.
    Unsupported(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Pdf(e) => write!(f, "PDF: {e}"),
            Error::Font(e) => write!(f, "font: {e}"),
            Error::Subset(e) => write!(f, "font subset: {e}"),
            Error::UnitRequired => {
                write!(f, "the scene has no physical unit; PDF pages need one")
            }
            Error::MissingFont(font) => write!(f, "font {} was not added", font.index()),
            Error::InvalidPageSize => write!(f, "the page size must be positive and finite"),
            Error::Image(e) => write!(f, "image: {e}"),
            Error::InvalidPage(page) => write!(f, "there is no page {page}"),
            Error::InvalidVariations(font) => write!(
                f,
                "a glyph run gives font {} more variation coordinates than it has axes",
                font.index()
            ),
            Error::InvalidLink(why)
            | Error::InvalidDestination(why)
            | Error::InvalidCatalog(why) => f.write_str(why),
            Error::UnknownLayer(id) => write!(f, "there is no layer with the ID {id:?}"),
            Error::InvalidAnnotation(why) => write!(f, "an annotation {why}"),
            Error::UnknownDestination(name) => {
                write!(f, "there is no destination named {name:?}")
            }
            Error::InvalidPageBox(name, why) => write!(f, "the {name} box {why}"),
            Error::MissingImage(image) => write!(f, "image {} was not added", image.index()),
            Error::FontMismatch { font, expected, .. } => match expected {
                Some(_) => write!(
                    f,
                    "font {} is not the face the scene was built with",
                    font.index()
                ),
                None => write!(f, "the scene records no face for font {}", font.index()),
            },
            Error::ShadowTooLarge { pixels, limit } => write!(
                f,
                "a shadow's mask needs {pixels} pixels, over the limit of {limit}"
            ),
            Error::InvalidResolution => {
                write!(f, "the shadow resolution must be positive and finite")
            }
            Error::InvalidTag { element, why } => write!(f, "{element} {why}"),
            Error::UnknownTag(id) => write!(f, "no element has the tag ID {id:?}"),
            Error::NotAccessible(profile, violations) => list(f, profile, violations),
            Error::NotArchival(profile, violations) => list(f, profile, violations),
            Error::Unsupported(what) => write!(f, "not supported yet: {what}"),
        }
    }
}

fn list(
    f: &mut fmt::Formatter<'_>,
    profile: &dyn fmt::Display,
    violations: &[Violation],
) -> fmt::Result {
    write!(f, "not {profile}: ")?;
    for (i, v) in violations.iter().enumerate() {
        if i > 0 {
            f.write_str("; ")?;
        }
        write!(f, "{v}")?;
    }
    Ok(())
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Pdf(e) => Some(e),
            Error::Font(e) => Some(e),
            Error::Subset(e) => Some(e),
            Error::Image(e) => Some(e),
            _ => None,
        }
    }
}

impl From<otf_pdf_syntax::Error> for Error {
    fn from(e: otf_pdf_syntax::Error) -> Self {
        Error::Pdf(e)
    }
}

impl From<otf_fonts_core::Error> for Error {
    fn from(e: otf_fonts_core::Error) -> Self {
        Error::Font(e)
    }
}

impl From<otf_fonts_subset::Error> for Error {
    fn from(e: otf_fonts_subset::Error) -> Self {
        Error::Subset(e)
    }
}

impl From<otf_pixels::PixelsError> for Error {
    fn from(e: otf_pixels::PixelsError) -> Self {
        Error::Image(e)
    }
}

impl From<otf_2d_engine_scene::UnitRequired> for Error {
    fn from(_: otf_2d_engine_scene::UnitRequired) -> Self {
        Error::UnitRequired
    }
}

/// A `Result` with this crate's [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// One page written so far.
#[derive(Debug)]
struct PageRecord {
    /// Index into [`PdfWriter::streams`].
    content: usize,
    /// Width and height in points.
    size: (f64, f64),
    /// How its scene units map to it, for links, bookmarks and boxes.
    space: PageSpace,
    /// Its crop, bleed, trim and art boxes.
    boxes: PageBoxes,
    /// A transparency group blending in sRGB (D50).
    srgb_group: bool,
    /// The space its scene blends in.
    blend: BlendSpace,
    /// Whether its content is marked. A page that is not, in a tagged
    /// document, is an artifact whole.
    marked: bool,
}

/// Writes scenes as the pages of a new PDF.
///
/// Add the fonts the scenes' glyph runs name, add one scene per page, then
/// [`finish`](Self::finish) to get a [`Document`] to save. Nothing is
/// subset or embedded until then, so a font used on many pages is embedded
/// once, with just the glyphs drawn.
#[derive(Debug, Default)]
pub struct PdfWriter {
    fonts: Fonts,
    images: BTreeMap<ImageRef, ImageEntry>,
    links: Vec<Link>,
    annotations: Vec<annotations::Record>,
    layers: Layers,
    bookmarks: Vec<Bookmark>,
    destinations: BTreeMap<String, Destination>,
    page_labels: Vec<PageLabels>,
    viewer_preferences: ViewerPreferences,
    page_mode: Option<PageMode>,
    page_layout: Option<PageLayout>,
    open_action: Option<Target>,
    /// Page and form content, in the order they were written.
    streams: Vec<Content>,
    pages: Vec<PageRecord>,
    resources: Resources,
    shadows: ShadowOptions,
    tags: Tags,
    info: Option<Info>,
    lang: Option<String>,
    ua: Option<UaProfile>,
    pdfa: Option<PdfA>,
    /// What the profiles want noted of what was drawn, and where.
    notes: Vec<(String, Note)>,
}

impl PdfWriter {
    /// A writer with no pages.
    pub fn new() -> Self {
        Self::default()
    }

    /// The font that glyph runs naming `handle` are drawn with: the same
    /// handle the caller's font registry gave the scene. Replaces a font
    /// added before under the same handle for runs drawn from now on.
    ///
    /// A variable font is drawn at each run's variations: the font's axes
    /// in `fvar` order, in user-space units (`wght` 700). Each position a
    /// document uses is embedded as its own static instance (D42).
    ///
    /// It must be the face the scene recorded for `handle` with
    /// `SceneBuilder::add_font`, the same `font.fingerprint()` and
    /// `font.index()` (2D-Engine D-97); a scene drawn with another face is
    /// refused with [`Error::FontMismatch`] when it is written.
    pub fn add_font(&mut self, handle: FontRef, font: otf_fonts_core::Font) {
        self.fonts.add(handle, font);
    }

    /// The resolution box shadows' masks are rendered at, in pixels per
    /// inch on the page: [`DEFAULT_SHADOW_RESOLUTION`] (150) unless set.
    /// It applies to pages added from now on. A shadow's edge against its
    /// box is a vector path at any resolution; this sets how finely the
    /// blur is sampled. [`Error::InvalidResolution`] for a value that is
    /// not finite and positive.
    pub fn set_shadow_resolution(&mut self, dpi: f64) -> Result<()> {
        if !(dpi.is_finite() && dpi > 0.0) {
            return Err(Error::InvalidResolution);
        }
        self.shadows.dpi = dpi;
        Ok(())
    }

    /// The most pixels one box shadow's mask may have:
    /// [`DEFAULT_MAX_MASK_PIXELS`] (2²⁴) unless set. A page with a shadow
    /// whose mask would have more is refused with
    /// [`Error::ShadowTooLarge`], never drawn without its shadow.
    pub fn set_max_mask_pixels(&mut self, pixels: u64) {
        self.shadows.max_pixels = pixels;
    }

    /// The image that image draws and image paints naming `handle` show:
    /// the same handle the caller's image registry gave the scene. It is
    /// decoded now, to 8-bit grey or RGB with any alpha as a soft mask, and
    /// embedded once, when a page draws it. Replaces an image added before
    /// under the same handle.
    ///
    /// Rows are taken as `image` gives them: apply an orientation first
    /// ([`otf_pixels::Image::orient`]) if the scene expects it applied.
    ///
    /// Pixels in an ICC profile ([`otf_pixels::Image::icc_profile`]) are
    /// written in it, not converted. `otf-pixels` converts to sRGB when it
    /// opens a file, unless told not to (`OpenOptions::to_srgb`). A profile
    /// that is damaged or of another colour model than the pixels is left
    /// out.
    pub fn add_image(&mut self, handle: ImageRef, image: otf_pixels::Image) -> Result<()> {
        self.images.insert(handle, images::from_image(image)?);
        Ok(())
    }

    /// As [`add_image`](Self::add_image), from an encoded file. A JPEG that
    /// `otf-pixels` reads as 8-bit grey or RGB is embedded as it is, without
    /// decoding and re-encoding it; any other image is decoded, with the
    /// codecs the build of `otf-pixels` includes. Either keeps the ICC
    /// profile in the file.
    pub fn add_encoded_image(&mut self, handle: ImageRef, bytes: Vec<u8>) -> Result<()> {
        self.images.insert(handle, images::read_encoded(bytes)?);
        Ok(())
    }

    /// How readers fit the colours of the image added under `handle` into
    /// what they show it on, or `None` to leave it to them. It matters for an
    /// image in an ICC profile. Adding another image under the handle
    /// forgets it. [`Error::MissingImage`] if there is none.
    pub fn set_image_intent(
        &mut self,
        handle: ImageRef,
        intent: Option<RenderingIntent>,
    ) -> Result<()> {
        let entry = self
            .images
            .get_mut(&handle)
            .ok_or(Error::MissingImage(handle))?;
        entry.intent = intent;
        Ok(())
    }

    /// Makes `area` of page `page` (0-based, already added) a link to
    /// `target`. The area is in that page's scene units, as its scene was
    /// drawn: origin at the top-left, y down. The link has no border; the
    /// page draws what it looks like.
    ///
    /// In a tagged document, use [`add_tagged_link`](Self::add_tagged_link):
    /// a link added here gets a `Link` element of its own, after everything
    /// else and without a description.
    pub fn add_link(&mut self, page: usize, area: Rect, target: Target) -> Result<()> {
        self.push_link(page, area, target, None)
    }

    /// As [`add_link`](Self::add_link), for a tagged document: the link
    /// belongs to the `Link` element whose content tag has the ID `tag`, so
    /// a screen reader follows it where its text is read. A link broken over
    /// lines is several calls with one ID. The link is described
    /// (`/Contents`) by the element's alternate text, or by the text in it.
    ///
    /// The tag may be on a page not added yet; when the document is
    /// finished, an ID no scene has used is [`Error::UnknownTag`], and one
    /// of an element that is not a `Link` is [`Error::InvalidTag`].
    pub fn add_tagged_link(
        &mut self,
        page: usize,
        area: Rect,
        target: Target,
        tag: impl Into<String>,
    ) -> Result<()> {
        self.push_link(page, area, target, Some(tag.into()))
    }

    fn push_link(
        &mut self,
        page: usize,
        area: Rect,
        target: Target,
        tag: Option<String>,
    ) -> Result<()> {
        if page >= self.pages.len() {
            return Err(Error::InvalidPage(page));
        }
        links::check_area(area)?;
        self.links.push(Link {
            page,
            area,
            target,
            tag,
        });
        Ok(())
    }

    /// Says more of the element whose content tag has the ID `tag` than the
    /// tag itself can: a header cell's scope, a cell's spans, the text it
    /// stands for, a title. Replaces any set before for that ID.
    ///
    /// Checked when the document is finished: an ID no scene has used is
    /// [`Error::UnknownTag`], and an attribute the element cannot have (a
    /// scope on anything but a `TH`) is [`Error::InvalidTag`].
    pub fn set_tag_attributes(&mut self, tag: impl Into<String>, attributes: TagAttributes) {
        self.tags.set_attributes(tag.into(), attributes);
    }

    /// Sets the crop, bleed, trim and art boxes of page `page` (0-based,
    /// already added), replacing any set before. They are in the page's
    /// scene units, as its scene was drawn (origin at the top-left, y
    /// down); each must lie inside the page and inside the larger boxes
    /// given (trim and art inside bleed, all inside crop), or it is
    /// [`Error::InvalidPageBox`]. Without boxes a page is its media box.
    pub fn set_page_boxes(&mut self, page: usize, boxes: PageBoxes) -> Result<()> {
        let record = self.pages.get_mut(page).ok_or(Error::InvalidPage(page))?;
        let width = record.size.0 / record.space.scale;
        boxes.check(width, record.space.height)?;
        record.boxes = boxes;
        Ok(())
    }

    /// Sets the document's bookmarks (its outline), replacing any set
    /// before. Pages they go to are checked when the document is finished,
    /// so bookmarks may name pages not added yet.
    pub fn set_bookmarks(&mut self, bookmarks: Vec<Bookmark>) {
        self.bookmarks = bookmarks;
    }

    /// Names a place in the document: `at` on page `page` (0-based, in that
    /// page's scene units), or the whole page with `None`. Links, bookmarks
    /// and the open action go to it with [`Target::Named`], and a web link
    /// to the file does with `#name`. The page is checked when the document
    /// is finished, so it may not be added yet. An empty name, or one
    /// already used, is [`Error::InvalidDestination`].
    pub fn add_named_destination(
        &mut self,
        name: impl Into<String>,
        page: usize,
        at: Option<Point>,
    ) -> Result<()> {
        let name = name.into();
        if name.is_empty() {
            return Err(Error::InvalidDestination("a destination needs a name"));
        }
        if self.destinations.contains_key(&name) {
            return Err(Error::InvalidDestination(
                "a destination of that name was already added",
            ));
        }
        self.destinations.insert(name, Destination { page, at });
        Ok(())
    }

    /// Sets how pages are numbered in viewers (`i`, `ii`, `1`, `A-1`), each
    /// range running from its first page to the next range. Pages before the
    /// first range are numbered from 1. Replaces any set before; ranges are
    /// checked against the pages when the document is finished
    /// ([`Error::InvalidPage`]). Two ranges at one page, or one numbered
    /// from 0, is [`Error::InvalidCatalog`].
    pub fn set_page_labels(&mut self, labels: Vec<PageLabels>) -> Result<()> {
        if labels.iter().any(|r| r.first == 0) {
            return Err(Error::InvalidCatalog(
                "page labels are numbered from 1 or more",
            ));
        }
        let mut starts: Vec<usize> = labels.iter().map(|r| r.start).collect();
        starts.sort_unstable();
        starts.dedup();
        if starts.len() != labels.len() {
            return Err(Error::InvalidCatalog(
                "two page label ranges start at one page",
            ));
        }
        self.page_labels = labels;
        Ok(())
    }

    /// Sets how a viewer should present the document, such as showing its
    /// title in the title bar. An `after_full_screen` of full screen or
    /// attachments is [`Error::InvalidCatalog`].
    pub fn set_viewer_preferences(&mut self, prefs: ViewerPreferences) -> Result<()> {
        if matches!(
            prefs.after_full_screen,
            Some(PageMode::FullScreen | PageMode::Attachments)
        ) {
            return Err(Error::InvalidCatalog(
                "not a page mode to show after full screen",
            ));
        }
        self.viewer_preferences = prefs;
        Ok(())
    }

    /// Sets what a viewer shows beside the page when the document opens,
    /// such as its bookmarks.
    pub fn set_page_mode(&mut self, mode: PageMode) {
        self.page_mode = Some(mode);
    }

    /// Sets how a viewer lays pages out when the document opens.
    pub fn set_page_layout(&mut self, layout: PageLayout) {
        self.page_layout = Some(layout);
    }

    /// Sets the place the document opens at: a page, a point on one, or a
    /// named destination, checked when the document is finished. A URI is
    /// [`Error::InvalidCatalog`]: a document does not open a web page by
    /// being opened.
    pub fn set_open_action(&mut self, target: Target) -> Result<()> {
        if matches!(target, Target::Uri(_)) {
            return Err(Error::InvalidCatalog(
                "the document opens at a place in itself, not a URI",
            ));
        }
        self.open_action = Some(target);
        Ok(())
    }

    /// Sets the document's title, author and the like, written as
    /// [`Document::set_info`] does, with matching XMP metadata.
    pub fn set_info(&mut self, info: Info) {
        self.info = Some(info);
    }

    /// Sets the document's language, a BCP 47 tag such as `en-GB` or `ta`.
    /// Content in another gives its own on its content tag. A tag that is
    /// empty or not well formed is [`Error::InvalidCatalog`].
    pub fn set_lang(&mut self, lang: impl Into<String>) -> Result<()> {
        let lang = lang.into();
        if !otf_pdf_doc::is_language_tag(&lang) {
            return Err(Error::InvalidCatalog("the language is not a BCP 47 tag"));
        }
        self.lang = Some(lang);
        Ok(())
    }

    /// Writes the document to `profile`, PDF/UA-1, and says so in its XMP
    /// metadata. Set it before adding pages, or it is
    /// [`Error::InvalidCatalog`]: it changes how text is written.
    ///
    /// [`finish`](Self::finish) then checks the profile's rules, and what
    /// breaks one is [`Error::NotAccessible`], listing every violation with
    /// its element; nothing is put right silently. The document needs a
    /// title ([`set_info`](Self::set_info)) that viewers show
    /// (`ViewerPreferences::display_doc_title`), a language
    /// ([`set_lang`](Self::set_lang)), alternate text on figures and
    /// formulas, headings in order, tables with header cells that have a
    /// scope, links tied to their text
    /// ([`add_tagged_link`](Self::add_tagged_link)), and source text for
    /// every glyph.
    ///
    /// Software can check only this much. Whether alternate text says what
    /// a figure shows, or the order drawn is the order to read, takes a
    /// person.
    pub fn set_ua_profile(&mut self, profile: UaProfile) -> Result<()> {
        if !self.pages.is_empty() {
            return Err(Error::InvalidCatalog(
                "a PDF/UA profile is set before pages are added",
            ));
        }
        self.ua = Some(profile);
        Ok(())
    }

    /// Writes the document to `profile`, for archiving: PDF/A-2 or -3, at
    /// level B, U or A. It is given an sRGB output intent with a colour
    /// profile, and says what it is in its XMP metadata. Set it before
    /// adding pages, or it is [`Error::InvalidCatalog`]: it changes how they
    /// are written. It goes together with a PDF/UA profile.
    ///
    /// [`finish`](Self::finish) then checks what the profile forbids, and
    /// refuses with [`Error::NotArchival`], listing every violation: colours
    /// in CMYK (or a spot colour's CMYK alternate), which an sRGB intent
    /// does not cover, `.notdef` glyphs, and at levels U and A glyphs
    /// without source text. Level A needs a tagged document too. Smooth
    /// images are written without `/Interpolate`, which PDF/A forbids, so
    /// viewers choose how to scale them.
    ///
    /// PDF/A-1 has no transparency: whatever is, is a violation that names
    /// it, such as a blend mode or a drop shadow. Save such a document with
    /// [`SaveOptions::for_pdfa`](otf_pdf_doc::SaveOptions::for_pdfa).
    ///
    /// The finished [`Document`] is held to the profile as well: saving it
    /// encrypted, or after an edit the profile forbids, is refused.
    pub fn set_pdfa_profile(&mut self, profile: PdfA) -> Result<()> {
        if !self.pages.is_empty() {
            return Err(Error::InvalidCatalog(
                "a PDF/A profile is set before pages are added",
            ));
        }
        self.pdfa = Some(profile);
        Ok(())
    }

    /// Whether the document is PDF/A-1.
    fn first_part(&self) -> bool {
        self.pdfa.is_some_and(|p| p.part() == 1)
    }

    /// What the profiles set want of the pages.
    fn wants(&self) -> Wants {
        let ua = self.ua.is_some();
        let pdfa = |test: fn(PdfA) -> bool| self.pdfa.is_some_and(test);
        Wants {
            marked: ua || pdfa(PdfA::needs_tags),
            every_glyph: ua || pdfa(PdfA::needs_unicode),
            notdef: ua || pdfa(|p| p.part() > 1),
            private_use: pdfa(|p| p.needs_tags() && p.part() > 1),
            cmyk: self.pdfa.is_some(),
            // Part 1 is PDF 1.4, which has ICC version 2; the others have 4.
            newest_icc: self.pdfa.map(|p| if p.part() == 1 { 2 } else { 4 }),
            transparency: self.first_part(),
        }
    }

    /// What `profile` forbids that only the writer sees.
    fn archival_violations(&self, profile: PdfA) -> Vec<Violation> {
        let mut out = Vec::new();
        let mut report = |clause, element: String, problem: &str| {
            out.push(Violation {
                clause,
                element,
                problem: problem.to_owned(),
            });
        };
        let part1 = profile.part() == 1;
        // Part 1 numbers its clauses its own way.
        let (color, unicode, limits, tagging) = if part1 {
            ("6.2.3.3", "6.3.8", "6.1.12", "6.8")
        } else {
            ("6.2.4.3", "6.2.11.7.2", "6.1.13", "6.7")
        };
        for (element, note) in &self.notes {
            let clause = match note {
                Note::Cmyk => color,
                Note::NewerIcc if part1 => "6.2.3.2",
                Note::NewerIcc => "6.2.4.2",
                Note::NoText(_) if profile.needs_unicode() => unicode,
                Note::Notdef if !part1 => "6.2.11.8",
                Note::PrivateUse if !part1 => "6.2.11.7.3",
                Note::Transparency(_) if part1 => "6.4",
                // Asked for by another profile.
                _ => continue,
            };
            report(clause, element.clone(), note.problem());
        }
        for (i, page) in self.pages.iter().enumerate() {
            let side = 3.0..=14400.0;
            if part1 {
                break; // It has no limit.
            }
            if !side.contains(&page.size.0) || !side.contains(&page.size.1) {
                report(
                    "6.1.13",
                    format!("page {}", i + 1),
                    "is not between 3 and 14400 points on each side",
                );
            }
        }
        if self.streams.iter().any(|s| s.nesting() > MAX_STATE_DEPTH) {
            report(
                limits,
                "the document".into(),
                "nests layers so that graphics states are over 28 deep",
            );
        }
        if part1 && profile.needs_tags() {
            for element in &self.tags.elements {
                if LATER_ROLES.contains(&element.role.as_str()) {
                    report(
                        "6.8.3.4",
                        element.describe(),
                        "has a role PDF 1.4 does not have; leave the tag out",
                    );
                }
            }
        }
        if profile.needs_tags() && !self.tags.has_content() {
            report(tagging, "the document".into(), "has no tagged content");
        }
        out
    }

    /// How many pages have been added.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Writes `scene` as a new page of `extent` (width and height, in the
    /// scene's unit). The scene's origin is the page's top-left corner and
    /// its y axis points down, as in 2D-Engine.
    ///
    /// Content tags with a role make the document a tagged one (D53): each
    /// is an element of its structure tree, in the order drawn, under one
    /// `Document`. Roles are PDF 1.7's standard structure types, or
    /// `Artifact`; another is [`Error::InvalidTag`]. A tag whose ID an
    /// earlier one had, on this page or another, continues that element.
    /// Whatever is in no element is marked as an artifact.
    pub fn add_scene(&mut self, scene: &Scene, extent: Size) -> Result<()> {
        let mut resolver = Resolver::new();
        let target = Rect::new(0.0, 0.0, extent.width, extent.height);
        let resolved = resolver.resolve(scene, &ResolveParams::new(target).without_culling());
        self.add_resolved(&resolved, &VectorParams::new(extent))
    }

    /// Writes a scene the caller has already resolved as a new page of
    /// `params.extent`. Resolve without culling
    /// ([`ResolveParams::without_culling`]) and with a target covering the
    /// page, or culled draws are missing from it.
    pub fn add_resolved(
        &mut self,
        resolved: &ResolvedScene<'_>,
        params: &VectorParams,
    ) -> Result<()> {
        let unit = resolved.physical_unit()?;
        let scale = points_per_unit(unit).ok_or(Error::UnitRequired)?;
        let (width, height) = (params.extent.width, params.extent.height);
        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
            return Err(Error::InvalidPageSize);
        }
        self.fonts.check(resolved.scene())?;
        shadow::Check::new(&self.shadows, &self.fonts, &self.images).scene(resolved, scale)?;
        let page = self.pages.len();
        self.tags.check(resolved, page)?;
        self.layers.check(resolved)?;
        let wants = self.wants();
        let marked = wants.marked || tags::is_tagged(resolved);
        let mut writer = page::PageWriter::new(
            &mut self.fonts,
            &mut self.images,
            &mut self.streams,
            &mut self.resources,
            self.shadows,
            Marks::new(marked, wants, page, self.layers.clone()),
        );
        let (content, srgb_group) = writer.write(resolved, scale, width, height)?;
        let mut marks = writer.into_marks();
        self.notes.append(&mut marks.notes);
        self.tags.merge(page, marks);
        self.pages.push(PageRecord {
            content,
            size: (width * scale, height * scale),
            space: PageSpace { scale, height },
            boxes: PageBoxes::default(),
            srgb_group,
            blend: resolved.blend_space(),
            marked,
        });
        Ok(())
    }

    /// Adds a layer that readers list, by its name, and let people show and
    /// hide. What a scene draws inside a content tag of the role
    /// [`LAYER_ROLE`] (`OC`) with the ID `id` is in it, on any page and in
    /// any annotation added from now on. Layers may be used inside each
    /// other: what is in two shows when both do. Readers list them in the
    /// order they are added.
    ///
    /// The tag says nothing of the structure: a scene with no other tags is
    /// still untagged. A layer hidden inside a group that casts a drop
    /// shadow keeps its shadow, which is one image for the whole group.
    ///
    /// An empty ID or name, or an ID already added, is
    /// [`Error::InvalidCatalog`]; a scene that names a layer that was not
    /// added is [`Error::UnknownLayer`]. PDF/A-1 has no layers and refuses
    /// them.
    ///
    /// ```
    /// use otf_pdf_write::scene::ContentTag;
    /// use otf_pdf_write::{LAYER_ROLE, Layer, PdfWriter};
    ///
    /// let mut writer = PdfWriter::new();
    /// writer.add_layer("dimensions", Layer::new("Dimensions").hidden())?;
    /// // In the scene, around what the layer holds:
    /// let tag = ContentTag {
    ///     role: Some(LAYER_ROLE),
    ///     id: Some("dimensions"),
    ///     ..ContentTag::default()
    /// };
    /// # let _ = tag;
    /// # Ok::<(), otf_pdf_write::Error>(())
    /// ```
    pub fn add_layer(&mut self, id: impl Into<String>, layer: Layer) -> Result<()> {
        self.layers.add(id.into(), layer)
    }

    /// Puts a note or markup on page `page` (0-based, already added), over
    /// what the page draws and the annotations added before. It has an
    /// appearance stream, so every reader shows it as it is, and it prints.
    ///
    /// The scene of free text or a stamp is written as a page's is, with the
    /// writer's fonts and images, and fails as a page does; its content tags
    /// are not kept. An area or point that is not finite, an empty area, or
    /// nothing to draw is [`Error::InvalidAnnotation`], and nothing is added.
    ///
    /// In a tagged document it is an `Annot` element after everything else.
    /// PDF/UA wants [`contents`](Annotation::contents). A highlight blends
    /// with the page, so PDF/A-1, which has no transparency, refuses it.
    pub fn add_annotation(&mut self, page: usize, annotation: &Annotation<'_>) -> Result<()> {
        let record = self.pages.get(page).ok_or(Error::InvalidPage(page))?;
        let (space, blend) = (record.space, record.blend);
        let (dict, rect, look) = annotations::prepare(annotation, space, blend)?;
        let own;
        let scene = match look {
            Look::Own(scene) => {
                own = scene;
                &own
            }
            Look::Given(scene) => scene,
        };
        let size = (rect.x1 - rect.x0, rect.y1 - rect.y0);
        let mut resolver = Resolver::new();
        // The target is only for culling, which is off.
        let target = Rect::new(0.0, 0.0, size.0, size.1);
        let resolved = resolver.resolve(scene, &ResolveParams::new(target).without_culling());
        let scale = points_per_unit(resolved.physical_unit()?).ok_or(Error::UnitRequired)?;
        self.fonts.check(resolved.scene())?;
        self.layers.check(&resolved)?;
        shadow::Check::new(&self.shadows, &self.fonts, &self.images).scene(&resolved, scale)?;
        // Not marked: an annotation is in the structure as an object.
        let marks = Marks::new(false, self.wants(), page, self.layers.clone());
        let mut writer = page::PageWriter::new(
            &mut self.fonts,
            &mut self.images,
            &mut self.streams,
            &mut self.resources,
            self.shadows,
            marks,
        );
        let (content, srgb_group) =
            writer.write(&resolved, scale, size.0 / scale, size.1 / scale)?;
        let element = tags::describe("an annotation", None, page);
        let mut notes: Vec<Note> = Vec::new();
        for (_, note) in writer.into_marks().notes {
            if !notes.contains(&note) {
                notes.push(note);
            }
        }
        if annotation.contents.is_empty() {
            notes.push(Note::Undescribed);
        }
        self.notes
            .extend(notes.into_iter().map(|note| (element.clone(), note)));
        if let Some(record) = self.pages.get_mut(page) {
            // The page blends with it in the page's own space (D50).
            record.srgb_group |= srgb_group && blend == BlendSpace::Srgb;
        }
        self.annotations.push(annotations::Record {
            page,
            dict,
            content,
            srgb_group,
            size,
            rect: space.points_rect(rect),
        });
        Ok(())
    }

    /// Embeds the fonts and returns the document, ready to save. Its
    /// metadata, outlines and the like are set on the [`Document`].
    pub fn finish(mut self) -> Result<Document> {
        let tagged = self.pages.iter().any(|p| p.marked);
        self.tags.apply_attributes()?;
        for (index, link) in self.links.iter().enumerate() {
            if tagged || link.tag.is_some() {
                self.tags.add_link(index, link.page, link.tag.as_deref())?;
            }
        }
        if tagged {
            let pdf14 = self.first_part();
            for (index, annotation) in self.annotations.iter().enumerate() {
                self.tags.add_annotation(index, annotation.page, pdf14);
            }
        }

        if let Some(profile) = self.ua {
            let violations = ua::check(
                profile,
                &ua::Audit {
                    tags: &self.tags,
                    info: self.info.as_ref(),
                    lang: self.lang.as_deref(),
                    viewer: &self.viewer_preferences,
                    notes: &self.notes,
                },
            );
            if !violations.is_empty() {
                return Err(Error::NotAccessible(profile, violations));
            }
        }
        if let Some(profile) = self.pdfa {
            let violations = self.archival_violations(profile);
            if !violations.is_empty() {
                return Err(Error::NotArchival(profile, violations));
            }
        }
        // PDF/A forbids interpolation hints.
        let interpolate = self.pdfa.is_none();

        let mut doc = Document::new()?;
        let store = doc.store_mut();

        // Fonts first: subsetting renumbers glyphs, and the content streams
        // are rewritten with the new numbers.
        let mut font_objects = Dict::new();
        for (face, entry) in self.fonts.faces().iter().enumerate() {
            if entry.is_empty() {
                continue;
            }
            let embedded = fonts::embed(store, entry, self.first_part())?;
            for stream in &mut self.streams {
                stream.renumber_glyphs(face, &embedded.codes);
            }
            font_objects.insert(fonts::resource_name(face), embedded.id);
        }

        let resources_id = store.allocate()?;
        let form_ids: Vec<ObjId> = self
            .resources
            .forms()
            .iter()
            .map(|_| store.allocate())
            .collect::<std::result::Result<_, _>>()?;
        let form_of: HashMap<usize, ObjId> = self
            .resources
            .forms()
            .iter()
            .map(|f| f.content)
            .zip(form_ids.iter().copied())
            .collect();
        let mut xobjects = Dict::new();
        for (form, id) in self.resources.forms().iter().zip(&form_ids) {
            let content = self
                .streams
                .get(form.content)
                .ok_or(Error::Unsupported("a layer without content"))?;
            let mut dict = Dict::new();
            dict.insert("Type", Name::from("XObject"));
            dict.insert("Subtype", Name::from("Form"));
            dict.insert("BBox", rect_array(form.bbox));
            dict.insert("Group", form.group.to_dict());
            dict.insert("Resources", resources_id);
            let raw = write_content(&content.ops)?;
            store.set(
                *id,
                Object::Stream(Stream {
                    dict,
                    raw: raw.into(),
                }),
            );
            xobjects.insert(form.name.as_str(), *id);
        }
        // Mask images, each embedded once however many masks draw it.
        let mut mask_image_ids = Vec::with_capacity(self.resources.mask_images().len());
        for image in self.resources.mask_images() {
            let mut dict = Dict::new();
            dict.insert("Type", Name::from("XObject"));
            dict.insert("Subtype", Name::from("Image"));
            dict.insert("Width", i64::from(image.width));
            dict.insert("Height", i64::from(image.height));
            dict.insert("ColorSpace", Name::from("DeviceGray"));
            dict.insert("BitsPerComponent", 8i64);
            if interpolate {
                dict.insert("Interpolate", true);
            }
            dict.insert("Filter", Name::from("FlateDecode"));
            let raw = otf_pdf_syntax::filters::flate_encode(&image.samples)?;
            mask_image_ids.push(store.add(Object::Stream(Stream {
                dict,
                raw: raw.into(),
            }))?);
        }
        // Soft masks: a transparency group whose luminosity, or alpha, is
        // the mask, drawn in the space the mask is set in.
        let mut masks = Vec::with_capacity(self.resources.masks().len());
        for mask in self.resources.masks() {
            let mut group = Group {
                space: Some("DeviceGray"),
                ..Group::default()
            };
            let mut soft_mask = Dict::new();
            soft_mask.insert("Type", Name::from("Mask"));
            let (raw, resources) = if let MaskSource::Content {
                content,
                alpha,
                space,
            } = mask.source
            {
                group.space = space;
                group.isolated = true;
                soft_mask.insert("S", Name::from(if alpha { "Alpha" } else { "Luminosity" }));
                if !alpha {
                    // Over black, so what it does not cover hides.
                    let parts = if space == Some("DeviceGray") { 1 } else { 3 };
                    soft_mask.insert("BC", vec![Object::Int(0); parts]);
                }
                let content = self
                    .streams
                    .get(content)
                    .ok_or(Error::Unsupported("a soft mask without content"))?;
                (write_content(&content.ops)?, Object::Ref(resources_id))
            } else {
                soft_mask.insert("S", Name::from("Luminosity"));
                let mut content = Content::default();
                content.op(b"q", Vec::new());
                content.nums(b"cm", &mask.transform);
                let mut resources = Dict::new();
                match &mask.source {
                    MaskSource::Shading(shading) => {
                        content.op(b"sh", vec![Object::Name(Name::from("Sh0"))]);
                        let mut shadings = Dict::new();
                        shadings.insert("Sh0", shading.clone());
                        resources.insert("Shading", shadings);
                    }
                    MaskSource::Image(index) => {
                        let id = usize::try_from(*index)
                            .ok()
                            .and_then(|i| mask_image_ids.get(i))
                            .ok_or(Error::Unsupported("a soft mask without its image"))?;
                        content.op(b"Do", vec![Object::Name(Name::from("Im0"))]);
                        let mut images = Dict::new();
                        images.insert("Im0", *id);
                        resources.insert("XObject", images);
                    }
                    MaskSource::Content { .. } => {}
                }
                content.op(b"Q", Vec::new());
                (write_content(&content.ops)?, Object::Dict(resources))
            };
            let mut dict = Dict::new();
            dict.insert("Type", Name::from("XObject"));
            dict.insert("Subtype", Name::from("Form"));
            dict.insert("BBox", rect_array(mask.bbox));
            dict.insert("Group", group.to_dict());
            dict.insert("Resources", resources);
            let id = store.add(Object::Stream(Stream {
                dict,
                raw: raw.into(),
            }))?;
            soft_mask.insert("G", id);
            masks.push(soft_mask);
        }
        let mut tilings = Vec::with_capacity(self.resources.tilings().len());
        for tiling in self.resources.tilings() {
            let content = self
                .streams
                .get(tiling.content)
                .ok_or(Error::Unsupported("a pattern without content"))?;
            let mut dict = tiling.dict.clone();
            dict.insert("Resources", resources_id);
            tilings.push(store.add(Object::Stream(Stream {
                dict,
                raw: write_content(&content.ops)?.into(),
            }))?);
        }
        let mut profiles = images::Profiles::new();
        for (handle, entry) in &self.images {
            for (name, id) in images::embed(store, *handle, entry, interpolate, &mut profiles)? {
                xobjects.insert(name.as_str(), id);
            }
        }
        let mut resources = self
            .resources
            .to_dict(font_objects, xobjects, &masks, &tilings);
        let layers = self.layers.write(store)?;
        if let Some((properties, _)) = &layers {
            resources.insert("Properties", properties.clone());
        }
        store.set(resources_id, Object::Dict(resources));

        let mut pages = Vec::with_capacity(self.pages.len());
        for page in &self.pages {
            let content = self
                .streams
                .get(page.content)
                .ok_or(Error::Unsupported("a page without content"))?;
            let mut raw = write_content(&content.ops)?;
            if tagged && !page.marked {
                raw.splice(0..0, *b"/Artifact BMC\n");
                raw.extend_from_slice(b"\nEMC\n");
            }
            let contents = store.add(Object::Stream(Stream {
                dict: Dict::new(),
                raw: raw.into(),
            }))?;
            let mut dict = Dict::new();
            dict.insert("MediaBox", rect_array([0.0, 0.0, page.size.0, page.size.1]));
            page.boxes.write(&mut dict, page.space);
            if page.srgb_group {
                let group = Group {
                    space: Some("DeviceRGB"),
                    ..Group::default()
                };
                dict.insert("Group", group.to_dict());
            }
            dict.insert("Resources", resources_id);
            dict.insert("Contents", contents);
            if tagged {
                // Tab through links in the order they are read.
                dict.insert("Tabs", Name::from("S"));
            }
            pages.push(dict);
        }
        let ids = doc.add_pages(pages)?;

        // Links and bookmarks need the page objects, which exist only now.
        let spaces: Vec<PageSpace> = self.pages.iter().map(|p| p.space).collect();
        let places = Places {
            pages: &ids,
            spaces: &spaces,
            names: &self.destinations,
        };
        let mut annots: Vec<Vec<Object>> = vec![Vec::new(); ids.len()];
        let mut link_objects = Vec::with_capacity(self.links.len());
        for link in &self.links {
            let (Some(&page), Some(space), Some(list)) = (
                ids.get(link.page),
                spaces.get(link.page),
                annots.get_mut(link.page),
            ) else {
                return Err(Error::InvalidPage(link.page));
            };
            let target = links::resolve(&link.target, &places)?;
            let mut annot = links::annotation(page, space.rect(link.area), target);
            let element = link.tag.as_deref().and_then(|id| self.tags.element(id));
            let contents = element.map(|e| self.tags.description(e));
            if let Some(contents) = contents.filter(|c| !c.is_empty()) {
                annot.insert("Contents", resources::text_string(&contents));
            }
            if self.pdfa.is_some() {
                annot.insert("F", 4i64); // Print, which PDF/A asks for.
            }
            let id = doc.store_mut().add(Object::Dict(annot))?;
            link_objects.push((link.page, id));
            list.push(Object::Ref(id));
        }
        let mut annotation_objects = Vec::with_capacity(self.annotations.len());
        for a in &self.annotations {
            let (Some(&page), Some(list), Some(content)) = (
                ids.get(a.page),
                annots.get_mut(a.page),
                self.streams.get(a.content),
            ) else {
                return Err(Error::InvalidPage(a.page));
            };
            let mut form = Dict::new();
            form.insert("Type", Name::from("XObject"));
            form.insert("Subtype", Name::from("Form"));
            form.insert("BBox", rect_array([0.0, 0.0, a.size.0, a.size.1]));
            if a.srgb_group {
                let group = Group {
                    space: Some("DeviceRGB"),
                    ..Group::default()
                };
                form.insert("Group", group.to_dict());
            }
            form.insert("Resources", resources_id);
            let look = doc.store_mut().add(Object::Stream(Stream {
                dict: form,
                raw: write_content(&content.ops)?.into(),
            }))?;
            let mut looks = Dict::new();
            looks.insert("N", look);
            let mut dict = a.dict.clone();
            dict.insert("Rect", rect_array(a.rect));
            dict.insert("P", page);
            dict.insert("AP", looks);
            let id = doc.store_mut().add(Object::Dict(dict))?;
            annotation_objects.push((a.page, id));
            list.push(Object::Ref(id));
        }
        for (id, list) in ids.iter().zip(annots) {
            if list.is_empty() {
                continue;
            }
            let Object::Dict(mut dict) = (*doc.store().get(*id)?).clone() else {
                return Err(Error::Unsupported("a page that is not a dictionary"));
            };
            dict.insert("Annots", list);
            doc.store_mut().set(*id, Object::Dict(dict));
        }
        if tagged {
            let tree = self
                .tags
                .tree(&ids, &form_of, &link_objects, &annotation_objects);
            doc.set_structure(&[tree])?;
        }
        if let Some((_, properties)) = layers {
            let id = doc
                .catalog_id()
                .ok_or(Error::Unsupported("a document without a catalog"))?;
            let mut catalog = doc.catalog();
            catalog.insert("OCProperties", properties);
            doc.store_mut().set(id, Object::Dict(catalog));
        }
        if !self.bookmarks.is_empty() {
            let items = links::outline(&self.bookmarks, &places)?;
            doc.set_outlines(&items)?;
        }
        if !self.destinations.is_empty() {
            doc.add_named_destinations(links::destinations(&places)?)?;
        }
        if let Some(range) = self.page_labels.iter().find(|r| r.start >= ids.len()) {
            return Err(Error::InvalidPage(range.start));
        }
        if !self.page_labels.is_empty() {
            doc.set_page_labels(&self.page_labels)?;
        }
        if self.viewer_preferences != ViewerPreferences::default() {
            doc.set_viewer_preferences(&self.viewer_preferences)?;
        }
        if self.page_mode.is_some() {
            doc.set_page_mode(self.page_mode)?;
        }
        if self.page_layout.is_some() {
            doc.set_page_layout(self.page_layout)?;
        }
        if let Some(target) = &self.open_action {
            doc.set_open_action(Some(links::open_action(target, &places)?))?;
        }
        if let Some(info) = &self.info {
            doc.set_info(info)?;
        }
        if self.lang.is_some() {
            doc.set_lang(self.lang.as_deref())?;
        }
        if let Some(profile) = self.ua {
            doc.set_pdfua_part(Some(profile.part()))?;
        }
        if let Some(profile) = self.pdfa {
            add_output_intent(&mut doc, profile)?;
            doc.set_pdfa(Some(profile))?;
            let violations = doc.pdfa_violations(profile)?;
            if !violations.is_empty() {
                return Err(Error::NotArchival(profile, violations));
            }
        }
        Ok(doc)
    }
}

/// The standard structure types newer than PDF 1.4, and so than PDF/A-1.
const LATER_ROLES: [&str; 11] = [
    "THead", "TBody", "TFoot", "Annot", "Ruby", "RB", "RT", "RP", "Warichu", "WT", "WP",
];

/// How deep `q` may nest in PDF/A (6.1.13).
const MAX_STATE_DEPTH: usize = 28;

/// Says the document's device colours are sRGB, with the profile embedded.
fn add_output_intent(doc: &mut Document, pdfa: PdfA) -> Result<()> {
    let mut dict = Dict::new();
    dict.insert("N", 3i64);
    let profile = doc.store_mut().add(Object::Stream(Stream {
        dict,
        raw: icc::srgb(pdfa.part() == 1).into(),
    }))?;
    let name = resources::text_string("sRGB IEC61966-2.1");
    let mut intent = Dict::new();
    intent.insert("Type", Name::from("OutputIntent"));
    intent.insert("S", Name::from("GTS_PDFA1"));
    intent.insert("OutputConditionIdentifier", name.clone());
    intent.insert("Info", name);
    intent.insert("DestOutputProfile", profile);
    let intent = doc.store_mut().add(Object::Dict(intent))?;
    let id = doc
        .catalog_id()
        .ok_or(Error::Unsupported("a document without a catalog"))?;
    let mut catalog = doc.catalog();
    catalog.insert("OutputIntents", vec![Object::Ref(intent)]);
    doc.store_mut().set(id, Object::Dict(catalog));
    Ok(())
}

/// Points per scene unit, or `None` for a unit with no physical size.
fn points_per_unit(unit: SceneUnit) -> Option<f64> {
    match unit {
        SceneUnit::Point => Some(1.0),
        SceneUnit::Millimeter => Some(72.0 / 25.4),
        // A CSS pixel: 1/96 inch.
        SceneUnit::Pixel => Some(0.75),
        _ => None,
    }
}

fn rect_array(r: [f64; 4]) -> Object {
    Object::Array(r.iter().map(|v| Object::Real(*v)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<PdfWriter>();
        check::<Error>();
    }

    #[test]
    fn units() {
        assert_eq!(points_per_unit(SceneUnit::Point), Some(1.0));
        assert_eq!(points_per_unit(SceneUnit::Pixel), Some(0.75));
        assert_eq!(points_per_unit(SceneUnit::Logical), None);
        let mm = points_per_unit(SceneUnit::Millimeter).unwrap_or(0.0);
        assert!((mm * 210.0 - 595.2756).abs() < 1e-3);
    }
}
