//! Annotations: notes and markup over a page, each with an appearance
//! stream, so every reader shows them alike and none has to make one up
//! (DECISIONS.md D62).
//!
//! What an annotation looks like is a scene, written as a page's is: one
//! built here for notes, marked text and ink, and the caller's for free text
//! and stamps, as this crate lays out no text.

use otf_2d_engine_color::{BlendMode, BlendSpace, Color, ColorSpace, linear_to_srgb};
use otf_2d_engine_geom::{Affine, Path, Point, Rect};
use otf_2d_engine_scene::{
    Cap, EncodeError, FillRule, Join, LayerOptions, Paint, Scene, SceneBuilder, SceneUnit,
    StrokeStyle,
};
use otf_pdf_syntax::{Dict, Name, Object, PdfString};

use crate::links::PageSpace;
use crate::resources::text_string;
use crate::{Error, Result};

type SceneResult = std::result::Result<(), EncodeError>;

/// The side of a note's icon, in points.
const ICON: f64 = 20.0;

/// The icon a note shows while it is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum NoteIcon {
    /// A sheet with lines of writing.
    #[default]
    Note,
    /// A speech bubble.
    Comment,
}

/// What an annotation is. Areas and points are in the page's scene units, as
/// its scene was drawn: origin at the top-left, y down.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum AnnotationKind<'s> {
    /// A note, shown as an icon 20 points a side whose top-left corner is
    /// `at`. Readers keep its size when zooming, and show its text when it is
    /// opened.
    Text {
        /// The icon's top-left corner.
        at: Point,
        /// The icon.
        icon: NoteIcon,
        /// Whether its text shows when the document opens.
        open: bool,
    },
    /// Text marked as with a highlighter: one area for each line. It
    /// multiplies with the page, so what is under it stays readable.
    Highlight(Vec<Rect>),
    /// Text underlined: one area for each line, from the top of its letters
    /// to below their descenders.
    Underline(Vec<Rect>),
    /// Text struck out: one area for each line, as for
    /// [`Underline`](Self::Underline).
    StrikeOut(Vec<Rect>),
    /// Text written on the page. `scene` draws it; the annotation's
    /// `contents` is what it says.
    FreeText {
        /// Where it is.
        area: Rect,
        /// What it looks like, from the area's top-left corner, at its own
        /// size, in its own physical unit. What is outside the area is cut
        /// off.
        scene: &'s Scene,
        /// The size of the text, in points, for a reader that writes it
        /// again when it is edited.
        font_size: f64,
    },
    /// A rubber stamp, or any drawing.
    Stamp {
        /// Where it is.
        area: Rect,
        /// What it looks like, as for [`FreeText`](Self::FreeText).
        scene: &'s Scene,
    },
    /// Lines drawn by hand, each through its points. One point is a dot.
    Ink {
        /// The lines.
        strokes: Vec<Vec<Point>>,
        /// How wide the pen is, in the page's scene units.
        width: f64,
    },
}

/// A note or markup on a page: see
/// [`PdfWriter::add_annotation`](crate::PdfWriter::add_annotation).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Annotation<'s> {
    /// What it is, and where.
    pub kind: AnnotationKind<'s>,
    /// The text of the note, or what is said about what it marks. For a
    /// drawing, a description, which PDF/UA wants of every annotation.
    pub contents: String,
    /// Who wrote it, which readers show as its title.
    pub author: Option<String>,
    /// Its colour and opacity. Unless set, notes and highlights are yellow,
    /// underlines green, strikeouts red, and ink and free text black. Free
    /// text and stamps look as their scenes do: for free text it is the
    /// colour a reader writes in when the text is edited, and a stamp has no
    /// use for it.
    pub color: Option<Color>,
}

impl<'s> Annotation<'s> {
    /// An annotation that says `contents`.
    pub fn new(kind: AnnotationKind<'s>, contents: impl Into<String>) -> Self {
        Self {
            kind,
            contents: contents.into(),
            author: None,
            color: None,
        }
    }

    /// Written by `author`.
    pub fn with_author(mut self, author: impl Into<String>) -> Self {
        self.author = Some(author.into());
        self
    }

    /// In `color`, whose alpha is its opacity.
    pub fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }
}

/// An annotation waiting for its page object.
#[derive(Debug)]
pub(crate) struct Record {
    pub page: usize,
    /// Everything but the page and the appearance.
    pub dict: Dict,
    /// The stream it is drawn in, and whether that blends in sRGB (D50).
    pub content: usize,
    pub srgb_group: bool,
    /// Its size in points, and where that is on the page.
    pub size: (f64, f64),
    pub rect: [f64; 4],
}

/// What it looks like: a scene built here, or the caller's.
pub(crate) enum Look<'s> {
    Own(Box<Scene>),
    Given(&'s Scene),
}

/// Its dictionary, but for the page and appearance, its rectangle in points
/// from the page's top-left corner, and its look. A look built here blends in
/// `blend`, the page's own space.
pub(crate) fn prepare<'s>(
    annotation: &Annotation<'s>,
    space: PageSpace,
    blend: BlendSpace,
) -> Result<(Dict, Rect, Look<'s>)> {
    let color = |default: u32| {
        annotation
            .color
            .unwrap_or_else(|| Color::from_rgba8_hex(default))
    };
    let mut d = Dict::new();
    d.insert("Type", Name::from("Annot"));
    // Printed, as PDF/A asks; an annotation is part of what a page says.
    let mut flags = 4i64;
    let mut shown = None;
    let scaled = |r: Rect| {
        Rect::new(
            r.x0.min(r.x1) * space.scale,
            r.y0.min(r.y1) * space.scale,
            r.x0.max(r.x1) * space.scale,
            r.y0.max(r.y1) * space.scale,
        )
    };
    let (subtype, rect, look) = match &annotation.kind {
        AnnotationKind::Text { at, icon, open } => {
            let (x, y) = (at.x * space.scale, at.y * space.scale);
            let rect = check(Rect::new(x, y, x + ICON, y + ICON))?;
            // Neither zoomed nor turned with the page.
            flags |= 8 | 16;
            d.insert(
                "Name",
                Name::from(match icon {
                    NoteIcon::Note => "Note",
                    NoteIcon::Comment => "Comment",
                }),
            );
            d.insert("Open", *open);
            let color = color(0xffd8_42ff);
            shown = Some(color);
            let scene = build(blend, |b| note(b, *icon, color))?;
            ("Text", rect, Look::Own(Box::new(scene)))
        }
        AnnotationKind::Highlight(areas)
        | AnnotationKind::Underline(areas)
        | AnnotationKind::StrikeOut(areas) => {
            let lines: Vec<Rect> = areas
                .iter()
                .map(|r| check(scaled(*r)))
                .collect::<Result<_>>()?;
            let rect = lines
                .iter()
                .copied()
                .reduce(|a, b| a.union(b))
                .ok_or(Error::InvalidAnnotation("marks no text"))?;
            // As readers take them, whatever ISO 32000-1 says: the corners
            // left to right, the top ones first.
            let mut quads = Vec::with_capacity(lines.len() * 8);
            for r in &lines {
                for (x, y) in [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1), (r.x1, r.y1)] {
                    quads.extend([x, space.height * space.scale - y].map(Object::Real));
                }
            }
            d.insert("QuadPoints", quads);
            let (subtype, color) = match annotation.kind {
                AnnotationKind::Highlight(_) => ("Highlight", color(0xffeb_3bff)),
                AnnotationKind::Underline(_) => ("Underline", color(0x2e7d_32ff)),
                _ => ("StrikeOut", color(0xd320_2fff)),
            };
            shown = Some(color);
            let paint = Paint::solid(color);
            let scene = build(blend, |b| {
                let highlight = subtype == "Highlight";
                if highlight {
                    b.push_layer_with(
                        &LayerOptions {
                            blend: BlendMode::Multiply,
                            ..LayerOptions::default()
                        },
                        Affine::IDENTITY,
                        None,
                    )?;
                }
                for r in &lines {
                    let (x0, x1) = (r.x0 - rect.x0, r.x1 - rect.x0);
                    let (top, height) = (r.y0 - rect.y0, r.y1 - r.y0);
                    // Where a line of text with these bounds has them, near
                    // enough for any font: its baseline is about four fifths
                    // down.
                    let (y, thick) = match subtype {
                        "Highlight" => (top, height),
                        "Underline" => (top + height * 0.88, height * 0.06),
                        _ => (top + height * 0.53, height * 0.06),
                    };
                    fill(b, &paint, &rectangle(x0, y, x1 - x0, thick))?;
                }
                if highlight {
                    b.pop_layer()?;
                }
                Ok(())
            })?;
            (subtype, rect, Look::Own(Box::new(scene)))
        }
        AnnotationKind::FreeText {
            area,
            scene,
            font_size,
        } => {
            if !(font_size.is_finite() && *font_size > 0.0) {
                return Err(Error::InvalidAnnotation("has text of no size"));
            }
            let color = color(0x0000_00ff);
            let [r, g, b] = rgb(color);
            let look = format!("{r:.4} {g:.4} {b:.4} rg /Helv {font_size} Tf");
            d.insert("DA", PdfString::literal(look));
            ("FreeText", check(scaled(*area))?, Look::Given(scene))
        }
        AnnotationKind::Stamp { area, scene } => {
            // Not one of the standard names, whose looks are readers' own.
            d.insert("Name", Name::from("Custom"));
            ("Stamp", check(scaled(*area))?, Look::Given(scene))
        }
        AnnotationKind::Ink { strokes, width } => {
            let width = width * space.scale;
            if !(width.is_finite() && width > 0.0) {
                return Err(Error::InvalidAnnotation("has a pen of no width"));
            }
            let points = |s: &Vec<Point>| -> Vec<Point> {
                s.iter()
                    .map(|p| Point::new(p.x * space.scale, p.y * space.scale))
                    .collect()
            };
            let strokes: Vec<Vec<Point>> = strokes
                .iter()
                .map(points)
                .filter(|s| !s.is_empty())
                .collect();
            let all = strokes.iter().flatten();
            let around = all
                .map(|p| {
                    let half = width / 2.0;
                    Rect::new(p.x - half, p.y - half, p.x + half, p.y + half)
                })
                .reduce(|a, b| {
                    // Not `f64::min`, which loses a NaN.
                    if a.is_finite() && b.is_finite() {
                        a.union(b)
                    } else {
                        Rect::new(f64::NAN, 0.0, 0.0, 0.0)
                    }
                })
                .ok_or(Error::InvalidAnnotation("has no lines"))?;
            let rect = check(around)?;
            let list: Vec<Object> = strokes
                .iter()
                .map(|s| {
                    let height = space.height * space.scale;
                    let flat = s.iter().flat_map(|p| [p.x, height - p.y]);
                    Object::Array(flat.map(Object::Real).collect())
                })
                .collect();
            d.insert("InkList", list);
            let mut border = Dict::new();
            border.insert("W", Object::Real(width));
            d.insert("BS", border);
            let color = color(0x0000_00ff);
            shown = Some(color);
            let scene = build(blend, |b| {
                let mut path = Path::builder();
                for s in &strokes {
                    for (i, p) in s.iter().enumerate() {
                        let p = Point::new(p.x - rect.x0, p.y - rect.y0);
                        if i == 0 {
                            path.move_to(p);
                        }
                        // A line to itself too: with round ends, a dot.
                        if i > 0 || s.len() == 1 {
                            path.line_to(p);
                        }
                    }
                }
                let pen = StrokeStyle {
                    width: width as f32,
                    join: Join::Round,
                    start_cap: Cap::Round,
                    end_cap: Cap::Round,
                    dash: None,
                };
                b.stroke(&pen, Affine::IDENTITY, &Paint::solid(color), &path.finish())
            })?;
            ("Ink", rect, Look::Own(Box::new(scene)))
        }
    };
    d.insert("Subtype", Name::from(subtype));
    d.insert("F", flags);
    if let Some(color) = shown {
        d.insert("C", rgb(color).map(Object::Real).to_vec());
        let alpha = f64::from(color.to_straight()[3]);
        if alpha < 1.0 {
            d.insert("CA", Object::Real(alpha));
        }
    }
    if !annotation.contents.is_empty() {
        d.insert("Contents", text_string(&annotation.contents));
    }
    if let Some(author) = &annotation.author {
        d.insert("T", text_string(author));
    }
    Ok((d, rect, look))
}

/// `rect`, if a reader can show an annotation there.
fn check(rect: Rect) -> Result<Rect> {
    let finite = [rect.x0, rect.y0, rect.x1, rect.y1]
        .iter()
        .all(|v| v.is_finite());
    if finite && rect.x1 > rect.x0 && rect.y1 > rect.y0 {
        Ok(rect)
    } else {
        Err(Error::InvalidAnnotation(
            "has an area that is not finite, or is empty",
        ))
    }
}

/// `color` as PDF's device RGB, without its alpha.
fn rgb(color: Color) -> [f64; 3] {
    let [r, g, b, _] = color.convert_to(ColorSpace::Srgb).to_straight();
    [r, g, b].map(|v| f64::from(linear_to_srgb(v.clamp(0.0, 1.0))))
}

fn build(
    blend: BlendSpace,
    draw: impl FnOnce(&mut SceneBuilder<'_>) -> SceneResult,
) -> Result<Scene> {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut builder = SceneBuilder::new(&mut scene);
    builder
        .set_blend_space(blend)
        .and_then(|()| draw(&mut builder))
        .and_then(|()| builder.finish())
        .map_err(|_| Error::InvalidAnnotation("has numbers too large to draw"))?;
    Ok(scene)
}

fn fill(b: &mut SceneBuilder<'_>, paint: &Paint, path: &Path) -> SceneResult {
    b.fill(FillRule::NonZero, Affine::IDENTITY, paint, path)
}

fn rectangle(x: f64, y: f64, w: f64, h: f64) -> Path {
    let mut path = Path::builder();
    path.rect(Rect::new(x, y, x + w, y + h));
    path.finish()
}

/// Draws `icon`, [`ICON`] points a side: a sheet or a bubble in `color`, with
/// a dark edge and lines.
fn note(b: &mut SceneBuilder<'_>, icon: NoteIcon, color: Color) -> SceneResult {
    let corners: &[(f64, f64)] = match icon {
        // A sheet with its lower right corner folded.
        NoteIcon::Note => &[
            (2.5, 1.5),
            (17.5, 1.5),
            (17.5, 13.5),
            (12.5, 18.5),
            (2.5, 18.5),
        ],
        NoteIcon::Comment => &[
            (1.5, 2.5),
            (18.5, 2.5),
            (18.5, 13.5),
            (9.5, 13.5),
            (5.5, 18.0),
            (5.5, 13.5),
            (1.5, 13.5),
        ],
    };
    let mut outline = Path::builder();
    for (i, (x, y)) in corners.iter().enumerate() {
        if i == 0 {
            outline.move_to(Point::new(*x, *y));
        } else {
            outline.line_to(Point::new(*x, *y));
        }
    }
    outline.close();
    let outline = outline.finish();
    fill(b, &Paint::solid(color), &outline)?;
    let dark = Paint::solid(Color::from_srgb8(60, 60, 60, color.to_srgb8()[3]));
    let edge = StrokeStyle {
        join: Join::Round,
        ..StrokeStyle::default()
    };
    b.stroke(&edge, Affine::IDENTITY, &dark, &outline)?;
    for y in [5.5, 8.5] {
        fill(b, &dark, &rectangle(5.5, y, 9.0, 1.0))?;
    }
    Ok(())
}
