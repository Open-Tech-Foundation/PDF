//! One scene → one page's content: every draw item of the resolved scene,
//! in paint order, as content-stream operations.

use std::collections::BTreeMap;

use otf_2d_engine_color::{BlendMode, BlendSpace, ColorSpace, ProcessColor, linear_to_srgb};
use otf_2d_engine_geom::{Affine, Path, Rect};
use otf_2d_engine_scene::{
    BoxShadow, Cap, ClipElement, DrawItem, FillRule, Glyph, GlyphRunView, ImageRef, Join,
    OverprintMode, Paint, PaintColor, ResolvedScene, Sampling, StrokeView, TextRenderMode,
};
use otf_pdf_syntax::{Dict, Name, Object, PdfString};

use crate::content::{Content, num};
use crate::fonts::{self, FontEntry, Fonts, resource_name};
use crate::gradient::{self, Alpha, GradientInk, Placement};
use crate::images::ImageEntry;
use crate::resources::{GraphicsState, Mask, MaskImage, MaskSource, Resources, text_string};
use crate::shadow::ShadowOptions;
use crate::tags::{Drawing, Marks, Note};
use crate::{Error, Result};

/// Writes pages into the writer's shared state.
pub(crate) struct PageWriter<'w> {
    pub fonts: &'w mut Fonts,
    pub images: &'w mut BTreeMap<ImageRef, ImageEntry>,
    pub streams: &'w mut Vec<Content>,
    pub resources: &'w mut Resources,
    /// How box shadows are rasterized.
    shadows: ShadowOptions,
    /// Points per scene unit; set by [`write`](Self::write).
    scale: f64,
    /// Whether the scene composites in sRGB (2D-Engine D-100), and whether
    /// the page written so far uses transparency; set by
    /// [`write`](Self::write).
    srgb: bool,
    transparent: bool,
    /// Scene units → the page's default space, and the page in scene units;
    /// set by [`write`](Self::write).
    page_base: Affine,
    page: Rect,
    /// Whether items are being written into a layer's form rather than the
    /// page stream. A pattern maps to its parent stream's space: the
    /// page's default space, or the form's, which is scene units.
    in_form: bool,
    /// The page's marked content, for the structure tree (D53).
    marks: Marks,
}

/// What a draw's paint needs from the graphics state.
#[derive(Debug, Default, Clone, Copy)]
struct InkAlpha {
    /// Constant alpha, when not opaque.
    alpha: Option<f32>,
    /// A soft mask, for a gradient whose alpha varies.
    mask: Option<u32>,
}

/// A layer open while its items are written.
enum Layer {
    /// Written in place, between `q` and `Q`.
    Inline,
    /// Written to its own stream, drawn as a transparency group when it ends.
    Group {
        alpha: f32,
        bounds: Rect,
        clip: Option<ClipOwned>,
    },
}

/// A layer's own clip, kept until the layer is drawn.
enum ClipOwned {
    Rect(Rect),
    Path(Content),
}

/// A colour as written: its operator family and operands.
enum Ink {
    Gray(f64),
    Rgb([f64; 3]),
    Cmyk([f64; 4]),
    Spot(Name, f64),
}

impl<'w> PageWriter<'w> {
    pub fn new(
        fonts: &'w mut Fonts,
        images: &'w mut BTreeMap<ImageRef, ImageEntry>,
        streams: &'w mut Vec<Content>,
        resources: &'w mut Resources,
        shadows: ShadowOptions,
        marks: Marks,
    ) -> Self {
        Self {
            fonts,
            images,
            streams,
            resources,
            shadows,
            scale: 1.0,
            srgb: false,
            transparent: false,
            page_base: Affine::IDENTITY,
            page: Rect::new(0.0, 0.0, 0.0, 0.0),
            in_form: false,
            marks,
        }
    }

    /// What the page did to the structure.
    pub fn into_marks(self) -> Marks {
        self.marks
    }

    /// Writes `resolved` as a page `width` × `height` units at `scale`
    /// points per unit and returns its stream index, and whether the page
    /// needs a transparency group blending in sRGB (D50): an sRGB scene
    /// that uses transparency.
    pub fn write(
        &mut self,
        resolved: &ResolvedScene<'_>,
        scale: f64,
        width: f64,
        height: f64,
    ) -> Result<(usize, bool)> {
        self.srgb = resolved.blend_space() == BlendSpace::Srgb;
        self.transparent = false;
        let mut stack: Vec<(Content, Layer)> = Vec::new();
        let mut current = self.stream();
        // Scene units, y down, origin top-left → PDF points, y up.
        let base = [scale, 0.0, 0.0, -scale, 0.0, height * scale];
        current.nums(b"cm", &base);
        self.page_base = Affine::new(base);
        self.scale = scale;
        self.page = Rect::new(0.0, 0.0, width, height);
        self.in_form = false;

        for item in resolved.items() {
            match &item {
                DrawItem::Fill {
                    paint: Paint::Image { .. },
                    ..
                }
                | DrawItem::Glyphs { .. }
                | DrawItem::Image { .. } => self.marks.mark(&mut current, Drawing::TextOrImage),
                DrawItem::Fill { .. } | DrawItem::Stroke { .. } | DrawItem::Shadow { .. } => {
                    self.marks.mark(&mut current, Drawing::Shape);
                }
                // A sequence ends where a layer starts or ends, so it
                // neither crosses a `q` nor encloses a form with its own.
                DrawItem::BeginLayer { .. } | DrawItem::EndLayer { .. } => {
                    self.marks.close(&mut current);
                }
                _ => {}
            }
            match item {
                DrawItem::Fill {
                    rule,
                    path,
                    transform,
                    paint,
                    overprint,
                    ..
                } => {
                    if let Paint::Image {
                        image,
                        sampling,
                        transform: placement,
                    } = paint
                    {
                        // The image, placed in the path's space, shows
                        // through the path; nothing beyond the image.
                        current.op(b"q", Vec::new());
                        self.set_state(&mut current, None, None, None, overprint, false);
                        current.path(path.elements(), transform);
                        current.op(
                            if rule == FillRule::EvenOdd {
                                b"W*"
                            } else {
                                b"W"
                            },
                            Vec::new(),
                        );
                        current.op(b"n", Vec::new());
                        current.concat(transform);
                        current.concat(resolved.transform(placement));
                        self.image(&mut current, image, sampling)?;
                        current.op(b"Q", Vec::new());
                        continue;
                    }
                    current.op(b"q", Vec::new());
                    let ink = self.set_ink(&mut current, resolved, &paint, false, transform)?;
                    self.set_state(&mut current, ink.alpha, None, ink.mask, overprint, false);
                    current.path(path.elements(), transform);
                    current.op(
                        if rule == FillRule::EvenOdd {
                            b"f*"
                        } else {
                            b"f"
                        },
                        Vec::new(),
                    );
                    current.op(b"Q", Vec::new());
                }
                DrawItem::Stroke {
                    style,
                    path,
                    transform,
                    paint,
                    overprint,
                    ..
                } => {
                    current.op(b"q", Vec::new());
                    let ink = self.set_ink(&mut current, resolved, &paint, true, transform)?;
                    self.set_state(&mut current, None, ink.alpha, ink.mask, overprint, true);
                    current.concat(transform);
                    stroke_style(&mut current, &style);
                    current.path(path.elements(), Affine::IDENTITY);
                    current.op(b"S", Vec::new());
                    current.op(b"Q", Vec::new());
                }
                DrawItem::Glyphs {
                    run,
                    transform,
                    paint,
                    overprint,
                    ..
                } => {
                    self.glyphs(&mut current, resolved, &run, transform, &paint, overprint)?;
                }
                DrawItem::Image {
                    image,
                    transform,
                    sampling,
                    alpha,
                    ..
                } => {
                    current.op(b"q", Vec::new());
                    let alpha = (alpha < 1.0).then_some(alpha.max(0.0));
                    self.set_state(&mut current, alpha, None, None, None, false);
                    current.concat(transform);
                    self.image(&mut current, image, sampling)?;
                    current.op(b"Q", Vec::new());
                }
                DrawItem::Shadow {
                    shadow,
                    transform,
                    paint,
                    ..
                } => self.shadow(&mut current, resolved, &shadow, transform, &paint)?,
                DrawItem::BeginLayer {
                    blend,
                    alpha,
                    clip,
                    bounds,
                    isolated,
                    knockout,
                    masked,
                    mask,
                    shadows,
                    ..
                } => {
                    check_blend(blend)?;
                    if isolated || knockout || masked || mask.is_some() || !shadows.is_empty() {
                        return Err(Error::Unsupported(
                            "isolated, knockout, masked and shadowed layers",
                        ));
                    }
                    let own = clip.own();
                    if alpha >= 1.0 {
                        current.op(b"q", Vec::new());
                        if let Some(own) = own {
                            apply_clip(&mut current, own)?;
                        }
                        // Its items keep writing to this stream; the entry
                        // only marks where the matching `Q` goes.
                        stack.push((Content::default(), Layer::Inline));
                    } else {
                        let clip = match own {
                            None => None,
                            Some(ClipElement::Rect(r)) => Some(ClipOwned::Rect(r)),
                            Some(ClipElement::Path { path, transform }) => {
                                let mut p = Content::default();
                                p.path(path.elements(), transform);
                                Some(ClipOwned::Path(p))
                            }
                            Some(ClipElement::Text(_)) => return Err(TEXT_CLIP),
                        };
                        let form = self.stream();
                        let parent = std::mem::replace(&mut current, form);
                        stack.push((
                            parent,
                            Layer::Group {
                                alpha,
                                bounds,
                                clip,
                            },
                        ));
                        self.in_form = true;
                    }
                }
                DrawItem::EndLayer { .. } => match stack.pop() {
                    Some((_, Layer::Inline)) => current.op(b"Q", Vec::new()),
                    Some((
                        parent,
                        Layer::Group {
                            alpha,
                            bounds,
                            clip,
                        },
                    )) => {
                        let group = std::mem::replace(&mut current, parent);
                        self.in_form = stack
                            .iter()
                            .any(|(_, layer)| matches!(layer, Layer::Group { .. }));
                        let index = self.push_stream(group);
                        let bbox = [bounds.x0, bounds.y0, bounds.x1, bounds.y1];
                        let name = self.resources.form(index, bbox, self.srgb);
                        self.transparent = true;
                        current.op(b"q", Vec::new());
                        match clip {
                            Some(ClipOwned::Rect(r)) => clip_rect(&mut current, r),
                            Some(ClipOwned::Path(p)) => {
                                current.ops.extend(p.ops);
                                current.op(b"W", Vec::new());
                                current.op(b"n", Vec::new());
                            }
                            None => {}
                        }
                        let state = self.resources.state(GraphicsState {
                            fill_alpha: alpha.clamp(0.0, 1.0).to_bits(),
                            stroke_alpha: alpha.clamp(0.0, 1.0).to_bits(),
                            ..GraphicsState::OPAQUE
                        });
                        current.op(b"gs", vec![Object::Name(state)]);
                        current.op(b"Do", vec![Object::Name(name)]);
                        current.op(b"Q", Vec::new());
                    }
                    None => return Err(Error::Unsupported("a layer ended that was not open")),
                },
                DrawItem::BeginTag {
                    role,
                    id,
                    alt,
                    lang,
                } => self.marks.begin(&mut current, role, id, alt, lang),
                DrawItem::EndTag => self.marks.end(&mut current),
                _ => return Err(Error::Unsupported("a draw item this version does not know")),
            }
        }
        if !stack.is_empty() {
            return Err(Error::Unsupported("a layer that was never closed"));
        }
        self.marks.close(&mut current);
        let index = self.push_stream(current);
        Ok((index, self.srgb && self.transparent))
    }

    /// A new content stream of this page.
    fn stream(&mut self) -> Content {
        Content::numbered(self.marks.stream())
    }

    /// Adds a finished stream of this page, and returns its index.
    fn push_stream(&mut self, content: Content) -> usize {
        let index = self.streams.len();
        if let Some(slot) = self.marks.streams.get_mut(content.stream) {
            *slot = index;
        }
        self.streams.push(content);
        index
    }

    /// Sets the fill (or stroke) colour for `paint`, a draw under
    /// `transform`, and returns what it needs from the graphics state.
    fn set_ink(
        &mut self,
        content: &mut Content,
        resolved: &ResolvedScene<'_>,
        paint: &Paint,
        stroke: bool,
        transform: Affine,
    ) -> Result<InkAlpha> {
        let op =
            |fill: &'static [u8], stroke_op: &'static [u8]| if stroke { stroke_op } else { fill };
        let color = match paint {
            Paint::Solid(color) => *color,
            Paint::Image { .. } => {
                return Err(Error::Unsupported("image paints on strokes and text"));
            }
            Paint::Pattern { .. } => return Err(Error::Unsupported("tiling patterns")),
            _ => {
                let placement = Placement {
                    transform,
                    base: if self.in_form {
                        Affine::IDENTITY
                    } else {
                        self.page_base
                    },
                    page: self.page,
                };
                match gradient::gradient(resolved, paint, &placement)? {
                    GradientInk::Solid(color) => color,
                    GradientInk::Pattern { pattern, alpha, .. } => {
                        if pattern.iter().any(|(_, v)| names(v, b"DeviceCMYK")) {
                            self.marks.note(Note::Cmyk);
                        }
                        let name = self.resources.pattern(pattern);
                        content.op(op(b"cs", b"CS"), vec![Object::Name(Name::from("Pattern"))]);
                        content.op(op(b"scn", b"SCN"), vec![Object::Name(name)]);
                        return Ok(match alpha {
                            Alpha::Constant(a) => InkAlpha {
                                alpha: (a < 1.0).then_some(a.max(0.0)),
                                mask: None,
                            },
                            Alpha::Mask(shading) => InkAlpha {
                                alpha: None,
                                mask: Some(self.resources.mask(Mask {
                                    source: MaskSource::Shading(shading),
                                    transform: transform.as_coefficients(),
                                    bbox: [self.page.x0, self.page.y0, self.page.x1, self.page.y1],
                                })),
                            },
                        });
                    }
                }
            }
        };
        if let PaintColor::Process(ProcessColor::Cmyk(_))
        | PaintColor::Spot {
            alternate: ProcessColor::Cmyk(_),
            ..
        } = color
        {
            self.marks.note(Note::Cmyk);
        }
        let (ink, alpha) = self.ink(resolved, color)?;
        match ink {
            Ink::Gray(g) => content.nums(op(b"g", b"G"), &[g]),
            Ink::Rgb(c) => content.nums(op(b"rg", b"RG"), &c),
            Ink::Cmyk(c) => content.nums(op(b"k", b"K"), &c),
            Ink::Spot(space, tint) => {
                content.op(op(b"cs", b"CS"), vec![Object::Name(space)]);
                content.nums(op(b"scn", b"SCN"), &[tint]);
            }
        }
        Ok(InkAlpha {
            alpha: (alpha < 1.0).then_some(alpha.max(0.0)),
            mask: None,
        })
    }

    /// Draws a box shadow (D49): its density, rendered by
    /// `otf_2d_engine_raster::shadow_mask`, is a soft mask, and the shadow's
    /// colour is filled under it, so the colour is written as exactly as
    /// any fill, CMYK and spot inks included. The fill is clipped to outside
    /// the box (inside it, for an inset shadow) by the box's own path, so
    /// that edge stays sharp at any zoom.
    fn shadow(
        &mut self,
        content: &mut Content,
        resolved: &ResolvedScene<'_>,
        shadow: &BoxShadow,
        transform: Affine,
        paint: &Paint,
    ) -> Result<()> {
        let Some(scale) = self.shadows.scale(transform, self.scale) else {
            // Collapsed to a line or a point: nothing shows.
            return Ok(());
        };
        let limit = self.shadows.max_pixels;
        let too_large = || Error::ShadowTooLarge {
            pixels: crate::shadow::mask_pixels(shadow, scale).unwrap_or(u64::MAX),
            limit,
        };
        let cap = usize::try_from(limit).unwrap_or(usize::MAX);
        let mask = otf_2d_engine_raster::shadow_mask(shadow, scale, cap).ok_or_else(too_large)?;
        let (bx, radii) = shadow.box_shape();
        let empty_box = bx.width() <= 0.0 || bx.height() <= 0.0;
        if mask.width == 0 || mask.height == 0 || (shadow.inset && empty_box) {
            return Ok(());
        }
        let area = mask.rect;
        let image = self.resources.mask_image(MaskImage {
            width: mask.width,
            height: mask.height,
            samples: mask.alpha,
        });
        // The unit square, first row at the top, onto the mask's area, then
        // into scene units.
        let place = Affine::new([area.width(), 0.0, 0.0, -area.height(), area.x0, area.y1]);
        let bounds = transform.transform_rect_bbox(area);
        let soft_mask = self.resources.mask(Mask {
            source: MaskSource::Image(image),
            transform: (transform * place).as_coefficients(),
            bbox: [bounds.x0, bounds.y0, bounds.x1, bounds.y1],
        });

        content.op(b"q", Vec::new());
        let ink = self.set_ink(content, resolved, paint, false, transform)?;
        self.set_state(content, ink.alpha, None, Some(soft_mask), None, false);
        // The clip: the box's path, and for an outer shadow the mask's area
        // around it, even-odd, so the shadow shows only outside the box.
        let mut clip = Path::builder();
        if !shadow.inset {
            clip.rect(area);
        }
        if !empty_box {
            clip.rounded_rect(bx, radii);
        }
        content.path(clip.finish().elements(), transform);
        let rule: &[u8] = if shadow.inset { b"W" } else { b"W*" };
        content.op(rule, Vec::new());
        content.op(b"n", Vec::new());
        let mut fill = Path::builder();
        fill.rect(area);
        content.path(fill.finish().elements(), transform);
        content.op(b"f", Vec::new());
        content.op(b"Q", Vec::new());
        Ok(())
    }

    /// Draws `image` over its image space, `[0, w] × [0, h]` with rows going
    /// down (2D-Engine D-85), under the current transform. A PDF image
    /// fills the unit square with its first row at the top.
    fn image(&mut self, content: &mut Content, image: ImageRef, sampling: Sampling) -> Result<()> {
        let entry = self
            .images
            .get_mut(&image)
            .ok_or(Error::MissingImage(image))?;
        let (w, h) = entry.size();
        let (w, h) = (f64::from(w), f64::from(h));
        self.transparent |= entry.has_alpha();
        if entry.is_cmyk() {
            self.marks.note(Note::Cmyk);
        }
        let name = entry.draw(image, sampling);
        content.nums(b"cm", &[w, 0.0, 0.0, -h, 0.0, h]);
        content.op(b"Do", vec![Object::Name(name)]);
        Ok(())
    }

    /// A solid colour as PDF writes it, and its alpha.
    fn ink(&mut self, resolved: &ResolvedScene<'_>, color: PaintColor) -> Result<(Ink, f32)> {
        Ok(match color {
            PaintColor::Process(process) => process_ink(process),
            PaintColor::Spot {
                spot,
                tint,
                alternate,
            } => {
                let name = resolved
                    .spot_name(spot)
                    .ok_or(Error::Unsupported("a spot colour without a name"))?;
                let (_, alpha) = process_ink(alternate);
                let tint = if tint.is_nan() {
                    0.0
                } else {
                    tint.clamp(0.0, 1.0)
                };
                let space = self
                    .resources
                    .separation(gradient::separation(name, tint, alternate)?);
                (Ink::Spot(space, f64::from(tint)), alpha)
            }
        })
    }

    /// Writes `gs` for alpha, a soft mask and overprint, if the draw needs
    /// any.
    fn set_state(
        &mut self,
        content: &mut Content,
        fill_alpha: Option<f32>,
        stroke_alpha: Option<f32>,
        soft_mask: Option<u32>,
        overprint: Option<OverprintMode>,
        stroke: bool,
    ) {
        let state = GraphicsState {
            fill_alpha: fill_alpha.unwrap_or(1.0).to_bits(),
            stroke_alpha: stroke_alpha.unwrap_or(1.0).to_bits(),
            fill_overprint: overprint.is_some() && !stroke,
            stroke_overprint: overprint.is_some() && stroke,
            nonzero: overprint == Some(OverprintMode::Nonzero),
            soft_mask,
        };
        if state.fill_alpha != GraphicsState::OPAQUE.fill_alpha
            || state.stroke_alpha != GraphicsState::OPAQUE.stroke_alpha
            || state.soft_mask.is_some()
        {
            self.transparent = true;
        }
        if !state.is_default() {
            let name = self.resources.state(state);
            content.op(b"gs", vec![Object::Name(name)]);
        }
    }

    /// Writes a glyph run as text, with its source text attached so that it
    /// extracts as written: through `ToUnicode` where each glyph is its own
    /// cluster, and through `/ActualText` where it is not.
    fn glyphs(
        &mut self,
        content: &mut Content,
        resolved: &ResolvedScene<'_>,
        run: &GlyphRunView<'_>,
        transform: Affine,
        paint: &Paint,
        overprint: Option<OverprintMode>,
    ) -> Result<()> {
        if run.mode() != TextRenderMode::Fill {
            return Err(Error::Unsupported("text render modes"));
        }
        let handle = run.font();
        let face = self.fonts.face(handle, run.variations())?;
        let glyphs: Vec<Glyph> = run.glyphs().collect();
        if glyphs.is_empty() {
            return Ok(());
        }
        let ids: Vec<u16> = glyphs
            .iter()
            .map(|g| u16::try_from(g.id).map_err(|_| Error::Unsupported("glyph IDs above 65535")))
            .collect::<Result<_>>()?;
        if let Some(source) = run.text() {
            self.marks.text(source.text);
        }
        let options = run.options();
        let size = f64::from(run.size());

        content.op(b"q", Vec::new());
        let ink = self.set_ink(content, resolved, paint, false, transform)?;
        let bold = options.synthetic_bold > 0.0;
        if bold {
            self.set_ink(content, resolved, paint, true, transform)?;
        }
        self.set_state(
            content,
            ink.alpha,
            ink.alpha.filter(|_| bold),
            ink.mask,
            overprint,
            false,
        );
        content.concat(transform);
        content.op(b"BT", Vec::new());
        content.op(b"Tf", vec![Object::Name(resource_name(face)), num(size)]);
        if bold {
            content.nums(b"Tr", &[2.0]);
            content.nums(b"w", &[f64::from(options.synthetic_bold) * size]);
        }

        let Some(font) = self.fonts.get_mut(face) else {
            return Err(Error::MissingFont(handle));
        };
        let (segments, notes) = plan_text(font, &ids, run, self.marks.every_glyph());
        for note in notes {
            self.marks.note(note);
        }
        let skew = f64::from(options.synthetic_skew);
        for segment in segments {
            if let Some(text) = &segment.actual {
                let mut props = Dict::new();
                props.insert("ActualText", text_string(text));
                content.op(
                    b"BDC",
                    vec![Object::Name(Name::from("Span")), Object::Dict(props)],
                );
            }
            show(
                content,
                font,
                face,
                &glyphs,
                &ids,
                &segment.glyphs,
                size,
                skew,
            );
            if segment.actual.is_some() {
                content.op(b"EMC", Vec::new());
            }
        }
        content.op(b"ET", Vec::new());
        content.op(b"Q", Vec::new());
        Ok(())
    }
}

/// Whether the name `name` is in `object`.
fn names(object: &Object, name: &[u8]) -> bool {
    match object {
        Object::Name(n) => n.as_bytes() == name,
        Object::Array(items) => items.iter().any(|i| names(i, name)),
        Object::Dict(d) => d.iter().any(|(_, v)| names(v, name)),
        _ => false,
    }
}

/// Glyphs of a run (indices, in drawing order), and the text they stand for
/// when that has to be given as `/ActualText`.
#[derive(Debug, PartialEq)]
struct Segment {
    glyphs: Vec<usize>,
    actual: Option<String>,
}

impl Segment {
    /// Appends `glyphs`, joining the last segment when both are plain, so
    /// plain glyphs share one `TJ`.
    fn push(segments: &mut Vec<Segment>, glyphs: Vec<usize>, actual: Option<String>) {
        if glyphs.is_empty() {
            return;
        }
        match segments.last_mut() {
            Some(last) if last.actual.is_none() && actual.is_none() => last.glyphs.extend(glyphs),
            _ => segments.push(Segment { glyphs, actual }),
        }
    }
}

const NO_TEXT: Note = Note::NoText("has glyphs that stand for no text");

/// Decides how each glyph's text reaches the PDF, and the order glyphs are
/// drawn in, recording the glyphs as used.
///
/// Within a cluster, the glyphs with an advance are its bases and the rest
/// (combining marks) carry no text and are drawn after them: extractors
/// place text by where its glyphs start and end, and a mark, often drawn
/// first in right-to-left order and off the baseline, would misplace it.
/// Marks the font encodes are wrapped in an empty `/ActualText`.
/// A cluster with one base gives it the cluster's text in `ToUnicode`,
/// unless that glyph already stands for other text; any other cluster
/// wraps its bases in `/ActualText`. Right-to-left runs (clusters
/// decreasing) are drawn in visual order like any other, and read back in
/// logical order by extractors' bidi reordering. A run whose text has no
/// clusters, or whose clusters neither rise nor fall, is wrapped in
/// `/ActualText` whole.
///
/// With `every_glyph` (D54), every mark is wrapped and every glyph under an
/// `/ActualText` gets a stand-in for `ToUnicode`. Also returns what leaves
/// a glyph without text even so.
fn plan_text(
    font: &mut FontEntry,
    ids: &[u16],
    run: &GlyphRunView<'_>,
    every_glyph: bool,
) -> (Vec<Segment>, Vec<Note>) {
    let mut notes = Vec::new();
    if ids.contains(&0) {
        notes.push(Note::Notdef);
    }
    let all = |actual: Option<String>| {
        vec![Segment {
            glyphs: (0..ids.len()).collect(),
            actual,
        }]
    };
    let Some(source) = run.text() else {
        for id in ids {
            font.use_glyph(*id, None);
        }
        notes.push(Note::NoText("has glyphs drawn without their source text"));
        return (all(None), notes);
    };
    let text = source.text;
    let clusters = source.clusters;
    if text.chars().any(fonts::is_private_use) {
        notes.push(Note::PrivateUse);
    }
    let increasing = clusters.windows(2).all(|w| w.first() <= w.get(1));
    let decreasing = clusters.windows(2).all(|w| w.first() >= w.get(1));
    if clusters.len() != ids.len() || !(increasing || decreasing) {
        for (i, id) in ids.iter().enumerate() {
            font.use_glyph(*id, None);
            if every_glyph {
                font.stand_in(*id, (i == 0).then_some(text));
            }
        }
        if text.is_empty() {
            notes.push(NO_TEXT);
        }
        return (all((!text.is_empty()).then(|| text.to_owned())), notes);
    }

    // A cluster's text runs to the next cluster in logical order.
    let mut offsets: Vec<u32> = clusters.to_vec();
    offsets.sort_unstable();
    offsets.dedup();
    let cluster_end = |offset: u32| {
        let i = offsets.partition_point(|o| *o <= offset);
        offsets.get(i).map_or(text.len(), |o| *o as usize)
    };
    let id_of = |i: &usize| ids.get(*i).copied().unwrap_or(0);
    let mut segments: Vec<Segment> = Vec::new();
    let mut start = 0;
    while start < ids.len() {
        let offset = clusters.get(start).copied().unwrap_or(0);
        let mut end = start + 1;
        while clusters.get(end) == Some(&offset) {
            end += 1;
        }
        let cluster = text.get(offset as usize..cluster_end(offset)).unwrap_or("");
        let (mut bases, mut marks): (Vec<usize>, Vec<usize>) =
            (start..end).partition(|i| font.advance(id_of(i)) > 0.0);
        if bases.is_empty() {
            bases = std::mem::take(&mut marks);
        }
        for i in &marks {
            font.use_glyph(id_of(i), None);
            if every_glyph {
                font.stand_in(id_of(i), None);
            }
        }
        if cluster.is_empty() {
            notes.push(NO_TEXT);
        } else if cluster.contains(['\0', '\u{feff}', '\u{fffe}']) {
            notes.push(Note::NoText("has a glyph for a character that is not text"));
        }
        let actual = match bases.as_slice() {
            _ if cluster.is_empty() => None,
            [base] if matches!(font.text_of(id_of(base)), None | Some("")) => None,
            [base] if font.text_of(id_of(base)) == Some(cluster) => None,
            _ => Some(cluster.to_owned()),
        };
        for (n, i) in bases.iter().enumerate() {
            if every_glyph && actual.is_some() {
                font.stand_in(id_of(i), (n == 0).then_some(cluster));
            }
            let text = (actual.is_none() && !cluster.is_empty()).then_some(cluster);
            font.use_glyph(id_of(i), text);
        }
        Segment::push(&mut segments, bases, actual);
        // A mark the font encodes (a vowel sign, say) would get its
        // character back from the font's cmap; an empty replacement says
        // it stands for none, its text being in its base's.
        let (encoded, plain): (Vec<usize>, Vec<usize>) = marks
            .into_iter()
            .partition(|i| !cluster.is_empty() && (every_glyph || font.is_encoded(id_of(i))));
        Segment::push(&mut segments, encoded, Some(String::new()));
        Segment::push(&mut segments, plain, None);
        start = end;
    }
    (segments, notes)
}

/// Shows glyphs `indices` of a run: a text matrix at the first glyph, then a
/// `TJ` with adjustments wherever a glyph is not where the previous one's
/// advance leaves the pen, and a new text matrix where the baseline moves.
#[allow(clippy::too_many_arguments)]
fn show(
    content: &mut Content,
    font: &FontEntry,
    face: usize,
    glyphs: &[Glyph],
    ids: &[u16],
    indices: &[usize],
    size: f64,
    skew: f64,
) {
    let upem = font.units_per_em();
    let mut array: Vec<Object> = Vec::new();
    let mut string: Vec<u8> = Vec::new();
    let mut pen: Option<(f64, f64)> = None;
    let flush = |content: &mut Content, array: &mut Vec<Object>, string: &mut Vec<u8>| {
        if !string.is_empty() {
            array.push(Object::String(PdfString::hex(std::mem::take(string))));
        }
        if !array.is_empty() {
            content.glyphs(face, std::mem::take(array));
        }
    };
    for &i in indices {
        let (Some(glyph), Some(id)) = (glyphs.get(i), ids.get(i)) else {
            continue;
        };
        let (x, y) = (f64::from(glyph.x), f64::from(glyph.y));
        match pen {
            Some((px, py)) if (py - y).abs() < 1e-6 => {
                let gap = x - px;
                if gap.abs() > 1e-4 * size {
                    if !string.is_empty() {
                        array.push(Object::String(PdfString::hex(std::mem::take(&mut string))));
                    }
                    array.push(num(-gap * 1000.0 / size));
                }
            }
            _ => {
                flush(content, &mut array, &mut string);
                // Text space is y up; the run's space is y down.
                content.nums(b"Tm", &[1.0, 0.0, skew, -1.0, x, y]);
            }
        }
        string.extend_from_slice(&id.to_be_bytes());
        pen = Some((x + font.advance(*id) * size / upem, y));
    }
    flush(content, &mut array, &mut string);
}

/// Width, joins, caps and dashes. PDF has one cap per path; a stroke whose
/// ends differ takes its start cap.
fn stroke_style(content: &mut Content, style: &StrokeView<'_>) {
    content.nums(b"w", &[f64::from(style.width())]);
    let cap = match style.start_cap() {
        Cap::Round => 1.0,
        Cap::Square => 2.0,
        _ => 0.0,
    };
    content.nums(b"J", &[cap]);
    match style.join() {
        Join::Miter { limit } => {
            content.nums(b"j", &[0.0]);
            content.nums(b"M", &[f64::from(limit.max(1.0))]);
        }
        Join::Bevel => content.nums(b"j", &[2.0]),
        _ => content.nums(b"j", &[1.0]),
    }
    if let Some((pattern, offset)) = style.dash()
        && !pattern.is_empty()
    {
        content.op(
            b"d",
            vec![
                Object::Array(pattern.iter().map(|v| num(f64::from(*v))).collect()),
                num(f64::from(offset)),
            ],
        );
    }
}

const TEXT_CLIP: Error = Error::Unsupported("clips to text");

fn apply_clip(content: &mut Content, clip: ClipElement<'_>) -> Result<()> {
    match clip {
        ClipElement::Text(_) => return Err(TEXT_CLIP),
        ClipElement::Rect(r) => clip_rect(content, r),
        ClipElement::Path { path, transform } => {
            content.path(path.elements(), transform);
            content.op(b"W", Vec::new());
            content.op(b"n", Vec::new());
        }
    }
    Ok(())
}

fn clip_rect(content: &mut Content, r: Rect) {
    content.nums(b"re", &[r.x0, r.y0, r.x1 - r.x0, r.y1 - r.y0]);
    content.op(b"W", Vec::new());
    content.op(b"n", Vec::new());
}

/// A process colour as PDF writes it (straight, not premultiplied, alpha),
/// and its alpha. Wide-gamut RGB is converted to sRGB.
fn process_ink(color: ProcessColor) -> (Ink, f32) {
    match color {
        ProcessColor::Rgb(c) => {
            let c = if c.space == ColorSpace::Srgb {
                c
            } else {
                c.convert_to(ColorSpace::Srgb)
            };
            let [r, g, b, a] = c.to_straight();
            // The scene is linear-light; PDF's device RGB and gray are
            // sRGB-encoded. Encode at the edge, as images and gradients do.
            let ch = |v: f32| f64::from(linear_to_srgb(v.clamp(0.0, 1.0)));
            let (r, g, b) = (ch(r), ch(g), ch(b));
            if r == g && g == b {
                (Ink::Gray(r), a)
            } else {
                (Ink::Rgb([r, g, b]), a)
            }
        }
        ProcessColor::Cmyk(c) => {
            let ch = |v: f32| f64::from(v.clamp(0.0, 1.0));
            (Ink::Cmyk([ch(c.c), ch(c.m), ch(c.y), ch(c.k)]), c.a)
        }
    }
}

/// What [`check_blend`] refuses with, named so a test can hold it.
const BLEND_UNSUPPORTED: &str = "blend mode other than source-over";

/// Lets through the blend modes a layer can be written with. Source-over is
/// PDF's default (`/BM /Normal`), so it needs nothing in the content; any
/// other mode is refused rather than silently drawn as source-over.
///
/// 2D-Engine T6.3 (separable blend modes) adds modes to [`BlendMode`]. It
/// must add `/BM` here, through the layer's graphics state, in the same
/// release window, so that a new mode is written, not refused.
fn check_blend(blend: BlendMode) -> Result<()> {
    match blend {
        BlendMode::SrcOver => Ok(()),
        _ => Err(Error::Unsupported(BLEND_UNSUPPORTED)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_over_layers_are_written() {
        assert!(check_blend(BlendMode::SrcOver).is_ok());
        assert!(check_blend(BlendMode::default()).is_ok());
    }

    #[test]
    fn other_blend_modes_are_refused_by_name() {
        // `BlendMode` has no other variant yet, so the refusal cannot be
        // reached through a scene; this pins the error it will give.
        let err = Error::Unsupported(BLEND_UNSUPPORTED);
        assert!(matches!(err, Error::Unsupported(what) if what.starts_with("blend mode")));
        assert_eq!(
            err.to_string(),
            "not supported yet: blend mode other than source-over"
        );
    }
}
