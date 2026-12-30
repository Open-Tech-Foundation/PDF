//! One scene → one page's content: every draw item of the resolved scene,
//! in paint order, as content-stream operations.

use std::collections::BTreeMap;

use otf_2d_engine_color::{
    BlendMode, BlendSpace, Color, ColorSpace, ProcessColor, linear_to_srgb, srgb_to_linear,
};
use otf_2d_engine_geom::{Affine, Path, Rect};
use otf_2d_engine_scene::{
    BoxShadow, Cap, ClipElement, DrawItem, FillRule, Glyph, GlyphRunView, ImageRef, Join,
    LayerIndex, MaskKind, OverprintMode, Paint, PaintColor, PatternRef, ResolveParams,
    ResolvedScene, Resolver, Sampling, StrokeView, TextClip,
};
use otf_pdf_syntax::{Dict, Name, Object, PdfString};

use crate::content::{Content, num};
use crate::fonts::{self, FontEntry, Fonts, resource_name};
use crate::gradient::{self, Alpha, GradientInk, Placement};
use crate::images::ImageEntry;
use crate::letter_spacing::is_letter_spaced;
use crate::resources::{
    GraphicsState, Group, Mask, MaskImage, MaskSource, Resources, Tiling, text_string,
};
use crate::shadow::ShadowOptions;
use crate::tags::{Drawing, Marks, Note};
use crate::{Error, Result, cast};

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
    /// The layers open, innermost last.
    layers: Vec<Open>,
    /// Whether what is written is in a luminosity mask in grey: every colour
    /// is then its luminance, as 2D-Engine measures it (D56).
    gray: bool,
    /// The colour everything takes, in an uncoloured pattern.
    stencil: Option<PaintColor>,
    /// The tiling patterns this page has painted with.
    patterns: Vec<(PatternUse, Name, bool)>,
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
struct Open {
    /// The group it is written as, or none when it is written in place,
    /// between `q` and `Q`.
    group: Option<LayerGroup>,
    /// Whether it is inside another that ends with it: one scene layer may
    /// take two.
    inner: bool,
    /// Whether each element in it replaces the ones before.
    knockout: bool,
}

/// A layer written to a stream of its own, and drawn when it ends.
struct LayerGroup {
    /// The stream around it.
    parent: Content,
    alpha: f32,
    /// Its name in PDF, unless it is `Normal`.
    blend: Option<&'static str>,
    isolated: bool,
    bounds: Rect,
    /// The operators that clip it.
    clip: Option<Content>,
    soft_mask: Option<u32>,
    /// Whether `soft_mask` is its shape: text it is clipped to.
    mask_is_shape: bool,
    /// It is a soft mask itself, for the layer around it.
    mask: Option<MaskKind>,
    /// What to put back when it ends.
    in_form: bool,
    gray: bool,
}

/// One way of painting with a tiling pattern.
#[derive(Debug, Clone, PartialEq)]
struct PatternUse {
    pattern: PatternRef,
    matrix: [f64; 6],
    color: Option<PaintColor>,
    gray: bool,
}

/// What a draw overprints.
#[derive(Debug, Clone, Copy, Default)]
struct Overprint {
    mode: Option<OverprintMode>,
    fill: bool,
    stroke: bool,
}

impl Overprint {
    fn fill(mode: Option<OverprintMode>) -> Self {
        Self {
            mode,
            fill: true,
            stroke: false,
        }
    }

    fn stroke(mode: Option<OverprintMode>) -> Self {
        Self {
            mode,
            fill: false,
            stroke: true,
        }
    }
}

/// What PDF/A-1 calls transparency, as its violations say it.
mod transparency {
    pub const OPACITY: &str = "uses transparency: an opacity below 1";
    pub const GRADIENT: &str = "uses transparency: a gradient with varying opacity";
    pub const IMAGE: &str = "uses transparency: an image with alpha";
    pub const BOX_SHADOW: &str = "uses transparency: a box shadow";
    pub const DROP_SHADOW: &str = "uses transparency: a drop shadow";
    pub const BLEND: &str = "uses transparency: a blend mode";
    pub const MASK: &str = "uses transparency: a soft mask";
    pub const GROUP: &str = "uses transparency: an isolated or knockout group";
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
            layers: Vec::new(),
            gray: false,
            stencil: None,
            patterns: Vec::new(),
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
        // Scene units, y down, origin top-left → PDF points, y up.
        let base = [scale, 0.0, 0.0, -scale, 0.0, height * scale];
        self.page_base = Affine::new(base);
        self.scale = scale;
        self.page = Rect::new(0.0, 0.0, width, height);
        self.in_form = false;
        let mut content = self.stream();
        content.nums(b"cm", &base);
        let content = self.items(resolved, content)?;
        let index = self.push_stream(content);
        Ok((index, self.srgb && self.transparent))
    }

    /// Writes every item of `resolved` to `current`.
    fn items(&mut self, resolved: &ResolvedScene<'_>, mut current: Content) -> Result<Content> {
        let around = std::mem::take(&mut self.layers);
        let items: Vec<DrawItem<'_>> = resolved.items().collect();
        // The layer that a run already written has clipped for.
        let mut clipped: Option<usize> = None;
        for (at, item) in items.iter().enumerate() {
            let clips = self.clips_for(&items, at);
            if clips.is_some() {
                // The clip lasts until this `Q`, at the layer's end.
                self.marks.close(&mut current);
                current.op(b"q", Vec::new());
                clipped = clips;
            }
            match item {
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
            match *item {
                DrawItem::Fill {
                    rule,
                    path,
                    transform,
                    paint,
                    overprint,
                    ..
                } => {
                    let over = Overprint::fill(overprint);
                    if let Paint::Image {
                        image,
                        sampling,
                        transform: placement,
                    } = paint
                    {
                        // The image, placed in the path's space, shows
                        // through the path; nothing beyond the image.
                        current.op(b"q", Vec::new());
                        self.set_state(&mut current, None, None, None, over);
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
                    self.set_state(&mut current, ink.alpha, None, ink.mask, over);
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
                    let over = Overprint::stroke(overprint);
                    self.set_state(&mut current, None, ink.alpha, ink.mask, over);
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
                    let text = Text {
                        run: &run,
                        transform,
                        paint: &paint,
                        overprint,
                        clips: clips.is_some(),
                    };
                    self.glyphs(&mut current, resolved, &text)?;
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
                    self.set_state(&mut current, alpha, None, None, Overprint::default());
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
                DrawItem::BeginLayer { .. } => {
                    let written = clipped.take_if(|c| *c == at).is_some();
                    self.begin_layer(&mut current, resolved, &items, at, written)?;
                }
                DrawItem::EndLayer { .. } => self.end_layer(&mut current)?,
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
        if !self.layers.is_empty() {
            return Err(Error::Unsupported("a layer that was never closed"));
        }
        self.layers = around;
        self.marks.close(&mut current);
        Ok(current)
    }

    /// Whether the innermost layer is a knockout group.
    fn in_knockout(&self) -> bool {
        self.layers.last().is_some_and(|l| l.knockout)
    }

    /// The colour space a group blends in, if it names one (D50).
    fn space(&self) -> Option<&'static str> {
        if self.gray {
            Some("DeviceGray")
        } else {
            self.srgb.then_some("DeviceRGB")
        }
    }

    /// The layer clipped to text that the run at `at` can clip for as it is
    /// drawn, with PDF's modes 4 to 7: the next thing drawn, clipped to that
    /// run alone, written in place, by a run that leaves nothing else in the
    /// graphics state. Any other clip shows the text once more, as a clip
    /// only.
    fn clips_for(&self, items: &[DrawItem<'_>], at: usize) -> Option<usize> {
        let DrawItem::Glyphs {
            run,
            transform,
            paint,
            overprint: None,
            ..
        } = items.get(at)?
        else {
            return None;
        };
        let mode = run.mode();
        let opaque = |paint: &Paint| matches!(paint, Paint::Solid(c) if alpha_of(*c) >= 1.0);
        if !mode.clips()
            || run.is_empty()
            || run.options().synthetic_bold > 0.0
            || transform.inverse().is_none()
            || (mode.fills() && !opaque(paint))
            || run.stroke().is_some_and(|(_, paint)| !opaque(&paint))
        {
            return None;
        }
        let (next, item) = items
            .iter()
            .enumerate()
            .skip(at + 1)
            // Where one of them could be hidden without the other, a reader
            // would lose the clip with the text.
            .find(|(_, i)| {
                self.marks.has_layers()
                    || !matches!(i, DrawItem::BeginTag { .. } | DrawItem::EndTag)
            })?;
        let DrawItem::BeginLayer {
            blend: BlendMode::SrcOver,
            alpha,
            isolated: false,
            knockout: false,
            masked: false,
            mask: None,
            shadows,
            clip,
            ..
        } = item
        else {
            return None;
        };
        let Some(ClipElement::Text(text)) = clip.own() else {
            return None;
        };
        let alone = text.runs().eq([(*run, *transform)]);
        (alone && *alpha >= 1.0 && shadows.is_empty() && !self.in_knockout()).then_some(next)
    }

    /// Opens the layer at `at`. `written` when its clip already is.
    fn begin_layer(
        &mut self,
        current: &mut Content,
        resolved: &ResolvedScene<'_>,
        items: &[DrawItem<'_>],
        at: usize,
        written: bool,
    ) -> Result<()> {
        let Some(&DrawItem::BeginLayer {
            layer,
            blend,
            alpha,
            mixes,
            isolated,
            knockout,
            masked,
            mask,
            shadows,
            clip,
            bounds,
        }) = items.get(at)
        else {
            return Ok(());
        };
        let new = |parent: Content| LayerGroup {
            parent,
            alpha: 1.0,
            blend: None,
            isolated: false,
            bounds,
            clip: None,
            soft_mask: None,
            mask_is_shape: false,
            mask: None,
            in_form: false,
            gray: false,
        };
        if mask.is_some() {
            // Never shown, so no element's: an artifact.
            self.marks.begin_artifact(current);
            let gray = mask == Some(MaskKind::Luminosity) && !blends_inside(resolved, layer);
            let group = LayerGroup {
                mask,
                isolated: true,
                ..new(Content::default())
            };
            self.open_group(current, group, false, knockout);
            self.gray = gray;
            return Ok(());
        }
        let own = clip.own();
        if written {
            self.layers.push(Open {
                group: None,
                inner: false,
                knockout: false,
            });
            return Ok(());
        }
        let alpha = alpha.clamp(0.0, 1.0);
        let blend = blend_name(blend)?;
        if !shadows.is_empty() {
            // The shadows and the content over them, as one group with the
            // layer's opacity and blend. The clip and the mask are the
            // content's: a shadow leaves them.
            let group = LayerGroup {
                alpha,
                blend,
                isolated: true,
                ..new(Content::default())
            };
            self.open_group(current, group, false, false);
            // Its element casts them, though they are an artifact.
            self.marks
                .note(Note::Transparency(transparency::DROP_SHADOW));
            self.marks.begin_artifact(current);
            self.marks.mark(current, Drawing::Shape);
            self.cast_shadows(current, resolved, items, at)?;
            self.marks.end(current);
            let clip = own.map(|c| self.clip(c)).transpose()?;
            if masked || mixes || knockout {
                let content = usize::try_from(layer)
                    .ok()
                    .and_then(|i| resolved.layers().get(i))
                    .map_or(bounds, |l| l.content);
                let group = LayerGroup {
                    isolated: true,
                    bounds: content,
                    clip,
                    ..new(Content::default())
                };
                self.open_group(current, group, true, knockout);
            } else {
                self.open_inline(current, clip, true);
            }
            return Ok(());
        }
        let mut inner = false;
        let clip = match own {
            // PDF clips to a glyph's own outline. One that is emboldened is
            // wider, so there its drawing is the clip, as a mask.
            Some(ClipElement::Text(text)) if is_bold(&text) => {
                let soft_mask = Some(self.text_mask(&text, bounds)?);
                let group = LayerGroup {
                    soft_mask,
                    mask_is_shape: true,
                    ..new(Content::default())
                };
                self.open_group(current, group, false, false);
                inner = true;
                None
            }
            own => own.map(|c| self.clip(c)).transpose()?,
        };
        let grouped =
            alpha < 1.0 || blend.is_some() || isolated || knockout || masked || self.in_knockout();
        if grouped {
            let group = LayerGroup {
                alpha,
                blend,
                isolated,
                clip,
                ..new(Content::default())
            };
            self.open_group(current, group, inner, knockout);
        } else {
            self.open_inline(current, clip, inner);
        }
        Ok(())
    }

    fn open_inline(&mut self, current: &mut Content, clip: Option<Content>, inner: bool) {
        current.op(b"q", Vec::new());
        if let Some(clip) = clip {
            current.append(clip);
        }
        self.layers.push(Open {
            group: None,
            inner,
            knockout: false,
        });
    }

    fn open_group(
        &mut self,
        current: &mut Content,
        mut group: LayerGroup,
        inner: bool,
        knockout: bool,
    ) {
        let form = self.stream();
        group.parent = std::mem::replace(current, form);
        group.in_form = std::mem::replace(&mut self.in_form, true);
        group.gray = self.gray;
        self.layers.push(Open {
            group: Some(group),
            inner,
            knockout,
        });
    }

    /// Closes the innermost layer.
    fn end_layer(&mut self, current: &mut Content) -> Result<()> {
        loop {
            let Open {
                group,
                inner,
                knockout,
            } = self
                .layers
                .pop()
                .ok_or(Error::Unsupported("a layer ended that was not open"))?;
            match group {
                None => current.op(b"Q", Vec::new()),
                Some(group) => self.end_group(current, group, knockout),
            }
            if !inner {
                return Ok(());
            }
        }
    }

    fn end_group(&mut self, current: &mut Content, group: LayerGroup, knockout: bool) {
        let drawn = std::mem::replace(current, group.parent);
        let content = self.push_stream(drawn);
        let b = group.bounds;
        let bbox = [b.x0, b.y0, b.x1, b.y1];
        if let Some(kind) = group.mask {
            let space = match kind {
                MaskKind::Alpha => self.space(),
                MaskKind::Luminosity if self.gray => Some("DeviceGray"),
                MaskKind::Luminosity => Some("DeviceRGB"),
            };
            let mask = self.resources.mask(Mask {
                source: MaskSource::Content {
                    content,
                    alpha: kind == MaskKind::Alpha,
                    space,
                },
                transform: Affine::IDENTITY.as_coefficients(),
                bbox,
            });
            self.in_form = group.in_form;
            self.gray = group.gray;
            self.marks.end(current);
            if let Some(masked) = self.layers.last_mut().and_then(|l| l.group.as_mut()) {
                masked.soft_mask = Some(mask);
            }
            return;
        }
        self.in_form = group.in_form;
        self.gray = group.gray;
        let dict = Group {
            space: self.space(),
            isolated: group.isolated,
            knockout,
        };
        let name = self.resources.form(content, bbox, dict);
        self.transparent = true;
        for (used, feature) in [
            (group.blend.is_some(), transparency::BLEND),
            (group.alpha < 1.0, transparency::OPACITY),
            (group.soft_mask.is_some(), transparency::MASK),
            (group.isolated || knockout, transparency::GROUP),
        ] {
            if used {
                self.marks.note(Note::Transparency(feature));
            }
        }
        current.op(b"q", Vec::new());
        if let Some(clip) = group.clip {
            current.append(clip);
        }
        let state = GraphicsState {
            fill_alpha: group.alpha.to_bits(),
            stroke_alpha: group.alpha.to_bits(),
            soft_mask: group.soft_mask,
            mask_is_shape: group.mask_is_shape,
            blend: group.blend,
            ..GraphicsState::OPAQUE
        };
        if !state.is_default() {
            let state = self.resources.state(state);
            current.op(b"gs", vec![Object::Name(state)]);
        }
        current.op(b"Do", vec![Object::Name(name)]);
        current.op(b"Q", Vec::new());
    }

    /// The operators that clip to `clip`.
    fn clip(&mut self, clip: ClipElement<'_>) -> Result<Content> {
        let mut content = Content::default();
        match clip {
            ClipElement::Rect(r) => clip_rect(&mut content, r),
            ClipElement::Path { path, transform } => {
                content.path(path.elements(), transform);
                content.op(b"W", Vec::new());
                content.op(b"n", Vec::new());
            }
            ClipElement::Text(text) => {
                if text.runs().all(|(run, _)| run.is_empty()) {
                    clip_rect(&mut content, Rect::new(0.0, 0.0, 0.0, 0.0));
                    return Ok(content);
                }
                // One text object, so the runs clip to their union.
                self.begin_silent(&mut content);
                content.op(b"BT", Vec::new());
                content.nums(b"Tr", &[7.0]);
                for (run, transform) in text.runs() {
                    self.show_run(&mut content, &run, transform)?;
                }
                content.op(b"ET", Vec::new());
                self.end_silent(&mut content);
                content.nums(b"Tr", &[0.0]);
            }
        }
        Ok(content)
    }

    /// A soft mask of the glyphs of `text`, emboldened as they are drawn.
    fn text_mask(&mut self, text: &TextClip<'_>, bounds: Rect) -> Result<u32> {
        let mut content = Content::numbered(usize::MAX);
        self.begin_silent(&mut content);
        for (run, transform) in text.runs().filter(|(run, _)| !run.is_empty()) {
            let bold = f64::from(run.options().synthetic_bold);
            content.op(b"q", Vec::new());
            content.concat(transform);
            content.op(b"BT", Vec::new());
            if bold > 0.0 {
                content.nums(b"Tr", &[2.0]);
                content.nums(b"w", &[bold * f64::from(run.size())]);
            }
            self.show_run(&mut content, &run, Affine::IDENTITY)?;
            content.op(b"ET", Vec::new());
            content.op(b"Q", Vec::new());
        }
        self.end_silent(&mut content);
        let content = self.push_stream(content);
        Ok(self.resources.mask(Mask {
            source: MaskSource::Content {
                content,
                alpha: true,
                space: self.space(),
            },
            transform: Affine::IDENTITY.as_coefficients(),
            bbox: [bounds.x0, bounds.y0, bounds.x1, bounds.y1],
        }))
    }

    /// Starts text that repeats text already in the page: it stands for
    /// none, and is no element's.
    fn begin_silent(&self, content: &mut Content) {
        if self.marks.is_active() {
            content.op(b"BMC", vec![Object::Name(Name::from("Artifact"))]);
        }
        begin_actual_text(content, "");
    }

    fn end_silent(&self, content: &mut Content) {
        content.op(b"EMC", Vec::new());
        if self.marks.is_active() {
            content.op(b"EMC", Vec::new());
        }
    }

    /// Selects a run's font and shows its glyphs under `transform`, in an
    /// open text object.
    fn show_run(
        &mut self,
        content: &mut Content,
        run: &GlyphRunView<'_>,
        transform: Affine,
    ) -> Result<()> {
        let handle = run.font();
        let face = self.fonts.face(handle, run.variations())?;
        let glyphs: Vec<Glyph> = run.glyphs().collect();
        let ids = glyph_ids(&glyphs)?;
        let size = f64::from(run.size());
        content.op(b"Tf", vec![Object::Name(resource_name(face)), num(size)]);
        let font = self.fonts.get_mut(face).ok_or(Error::MissingFont(handle))?;
        for id in &ids {
            font.use_glyph(*id, None);
        }
        let place = TextPlace {
            size,
            skew: f64::from(run.options().synthetic_skew),
            transform,
        };
        let all: Vec<usize> = (0..ids.len()).collect();
        show(content, font, face, &glyphs, &ids, &all, &place);
        Ok(())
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
            Paint::Pattern {
                pattern,
                transform: placement,
                color,
            } => {
                let matrix = transform * resolved.transform(*placement);
                let name = self.pattern(resolved, *pattern, matrix, *color)?;
                content.op(op(b"cs", b"CS"), vec![Object::Name(Name::from("Pattern"))]);
                content.op(op(b"scn", b"SCN"), vec![Object::Name(name)]);
                let alpha = color.map_or(1.0, alpha_of);
                return Ok(InkAlpha {
                    alpha: (alpha < 1.0).then_some(alpha.max(0.0)),
                    mask: None,
                });
            }
            Paint::Image { .. } => {
                return Err(Error::Unsupported("image paints on strokes and text"));
            }
            _ => {
                let placement = Placement {
                    transform,
                    base: if self.in_form {
                        Affine::IDENTITY
                    } else {
                        self.page_base
                    },
                    page: self.page,
                    gray: self.gray.then_some(self.srgb),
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
                            Alpha::Mask(shading) => {
                                self.marks.note(Note::Transparency(transparency::GRADIENT));
                                InkAlpha {
                                    alpha: None,
                                    mask: Some(self.resources.mask(Mask {
                                        source: MaskSource::Shading(shading),
                                        transform: transform.as_coefficients(),
                                        bbox: [
                                            self.page.x0,
                                            self.page.y0,
                                            self.page.x1,
                                            self.page.y1,
                                        ],
                                    })),
                                }
                            }
                        });
                    }
                }
            }
        };
        let alpha = alpha_of(color);
        let mut color = self.stencil.unwrap_or(color);
        if self.gray {
            color = PaintColor::from(luminance(color, self.srgb));
        }
        if let PaintColor::Process(ProcessColor::Cmyk(_))
        | PaintColor::Spot {
            alternate: ProcessColor::Cmyk(_),
            ..
        } = color
        {
            self.marks.note(Note::Cmyk);
        }
        match self.ink(resolved, color)? {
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
        // The clip: the box's path, and for an outer shadow the mask's area
        // around it, even-odd, so the shadow shows only outside the box.
        let mut clip = Path::builder();
        if !shadow.inset {
            clip.rect(mask.rect);
        }
        if !empty_box {
            crate::shadow::rounded_rect(&mut clip, bx, radii);
        }
        let mut clipping = Content::default();
        clipping.path(clip.finish().elements(), transform);
        let rule: &[u8] = if shadow.inset { b"W" } else { b"W*" };
        clipping.op(rule, Vec::new());
        clipping.op(b"n", Vec::new());
        self.marks
            .note(Note::Transparency(transparency::BOX_SHADOW));
        let area = mask.rect;
        let image = MaskImage {
            width: mask.width,
            height: mask.height,
            samples: mask.alpha,
        };
        self.density(
            content,
            resolved,
            image,
            area,
            transform,
            paint,
            Some(clipping),
        )
    }

    /// Fills `area` with `paint` as thick as `image`, a shadow's density
    /// over it, says; under `transform`, and clipped by `clip`.
    #[allow(clippy::too_many_arguments)]
    fn density(
        &mut self,
        content: &mut Content,
        resolved: &ResolvedScene<'_>,
        image: MaskImage,
        area: Rect,
        transform: Affine,
        paint: &Paint,
        clip: Option<Content>,
    ) -> Result<()> {
        let image = self.resources.mask_image(image);
        // The unit square, first row at the top, onto the mask's area, then
        // into scene units.
        let place = Affine::new([area.width(), 0.0, 0.0, -area.height(), area.x0, area.y1]);
        let bounds = transform.transform_rect_bbox(area);
        let bbox = [bounds.x0, bounds.y0, bounds.x1, bounds.y1];
        let soft_mask = self.resources.mask(Mask {
            source: MaskSource::Image(image),
            transform: (transform * place).as_coefficients(),
            bbox,
        });
        let mut fill = Path::builder();
        fill.rect(area);
        let fill = fill.finish();

        content.op(b"q", Vec::new());
        if self.layers.iter().any(|l| l.knockout) {
            // In a knockout group a shadow replaces what is under it by its
            // density, not by the whole area filled: the mask is its shape.
            // Its colour's opacity is not, so that goes in a group inside.
            let mut form = Content::numbered(usize::MAX);
            let in_form = std::mem::replace(&mut self.in_form, true);
            let ink = self.set_ink(&mut form, resolved, paint, false, transform)?;
            self.set_state(&mut form, ink.alpha, None, ink.mask, Overprint::default());
            form.path(fill.elements(), transform);
            form.op(b"f", Vec::new());
            self.in_form = in_form;
            let state = GraphicsState {
                soft_mask: Some(soft_mask),
                mask_is_shape: true,
                ..GraphicsState::OPAQUE
            };
            let state = self.resources.state(state);
            content.op(b"gs", vec![Object::Name(state)]);
            if let Some(clip) = clip {
                content.append(clip);
            }
            self.draw_form(content, form, bbox);
            content.op(b"Q", Vec::new());
            return Ok(());
        }
        let ink = self.set_ink(content, resolved, paint, false, transform)?;
        self.set_state(
            content,
            ink.alpha,
            None,
            Some(soft_mask),
            Overprint::default(),
        );
        if let Some(clip) = clip {
            content.append(clip);
        }
        content.path(fill.elements(), transform);
        content.op(b"f", Vec::new());
        content.op(b"Q", Vec::new());
        Ok(())
    }

    /// Draws `form` as one object: a group, neither isolated nor knockout.
    fn draw_form(&mut self, content: &mut Content, form: Content, bbox: [f64; 4]) {
        let form = self.push_stream(form);
        let group = Group {
            space: self.space(),
            ..Group::default()
        };
        let name = self.resources.form(form, bbox, group);
        self.transparent = true;
        content.op(b"Do", vec![Object::Name(name)]);
    }

    /// Draws the shadows the layer at `at` casts (D57), the last beneath.
    fn cast_shadows(
        &mut self,
        content: &mut Content,
        resolved: &ResolvedScene<'_>,
        items: &[DrawItem<'_>],
        at: usize,
    ) -> Result<()> {
        let Some(DrawItem::BeginLayer { shadows, .. }) = items.get(at) else {
            return Ok(());
        };
        let Some(scale) = self.shadows.scale(Affine::IDENTITY, self.scale) else {
            return Ok(());
        };
        for shadow in shadows.iter().rev() {
            let window = cast::window(resolved, items, at, &shadow, scale, self.fonts, self.images);
            let Some(window) = window else {
                continue;
            };
            self.shadows.check(window.pixels())?;
            let cast = cast::density(
                resolved,
                items,
                at,
                &shadow,
                scale,
                &window,
                self.fonts,
                self.images,
            )?;
            if let Some((image, area)) = cast {
                let paint = Paint::Solid(shadow.color);
                let place = Affine::IDENTITY;
                self.density(content, resolved, image, area, place, &paint, None)?;
            }
        }
        Ok(())
    }

    /// The `/Pattern` name for painting with `pattern` through `matrix`
    /// (pattern space to scene units), in `color` if it is uncoloured
    /// (D56).
    fn pattern(
        &mut self,
        resolved: &ResolvedScene<'_>,
        pattern: PatternRef,
        matrix: Affine,
        color: Option<PaintColor>,
    ) -> Result<Name> {
        let tiling = resolved
            .scene()
            .pattern(pattern)
            .ok_or(Error::Unsupported("a pattern the scene does not hold"))?;
        let base = if self.in_form {
            Affine::IDENTITY
        } else {
            self.page_base
        };
        let placed = base * matrix;
        if placed.inverse().is_none() {
            return Err(Error::Unsupported("a pattern under a singular transform"));
        }
        let used = PatternUse {
            pattern,
            matrix: placed.as_coefficients(),
            color,
            gray: self.gray,
        };
        if let Some((_, name, transparent)) = self.patterns.iter().find(|(u, _, _)| *u == used) {
            self.transparent |= *transparent;
            return Ok(name.clone());
        }

        // The cell is a page of its own: its parent space, what it covers
        // and what it is scaled by are the pattern's.
        let marking = self.marks.pause();
        let outer = (
            std::mem::replace(&mut self.in_form, true),
            std::mem::replace(&mut self.page, tiling.rect),
            self.scale,
            std::mem::replace(&mut self.stencil, color),
            std::mem::replace(&mut self.transparent, false),
        );
        self.scale *= matrix.max_scale();
        let mut resolver = Resolver::new();
        let params = ResolveParams::new(tiling.rect).without_culling();
        let cell = resolver.resolve_pattern(resolved.scene(), pattern, &params);
        let mut content = self.items(&cell, Content::numbered(usize::MAX))?;
        let r = tiling.rect;
        let bbox = [r.x0, r.y0, r.x1, r.y1];
        if cell.layers().iter().any(|l| l.blend != BlendMode::SrcOver) {
            // A blend in the cell sees the cell, not the page under it.
            let index = self.push_stream(content);
            let group = Group {
                space: self.space(),
                isolated: true,
                knockout: false,
            };
            let name = self.resources.form(index, bbox, group);
            content = Content::numbered(usize::MAX);
            content.op(b"Do", vec![Object::Name(name)]);
        }
        let transparent = self.transparent;
        (
            self.in_form,
            self.page,
            self.scale,
            self.stencil,
            self.transparent,
        ) = outer;
        self.transparent |= transparent;
        self.marks.resume(marking);

        let reals = |v: &[f64]| v.iter().map(|v| num(*v)).collect::<Vec<_>>();
        let mut dict = Dict::new();
        dict.insert("Type", Name::from("Pattern"));
        dict.insert("PatternType", 1i64);
        dict.insert("PaintType", 1i64);
        dict.insert("TilingType", 1i64);
        dict.insert("BBox", reals(&bbox));
        dict.insert("XStep", num(tiling.x_step));
        dict.insert("YStep", num(tiling.y_step));
        dict.insert("Matrix", reals(&used.matrix));
        // The same hatch on another page is the same pattern.
        let streams = &*self.streams;
        let same = |i: usize| streams.get(i).is_some_and(|c| c.draws_as(&content));
        let name = match self.resources.find_tiling(&dict, same) {
            Some(name) => name,
            None => {
                let content = self.push_stream(content);
                self.resources.tiling(Tiling { dict, content })
            }
        };
        self.patterns.push((used, name.clone(), transparent));
        Ok(name)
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
        if let Some(color) = entry.stencil() {
            // Paint through holes: no transparency.
            let color: Vec<f64> = color.iter().map(|v| f64::from(*v) / 255.0).collect();
            content.nums(if color.len() == 1 { b"g" } else { b"rg" }, &color);
        } else if entry.has_alpha() {
            self.transparent = true;
            self.marks.note(Note::Transparency(transparency::IMAGE));
        }
        if entry.is_cmyk() {
            self.marks.note(Note::Cmyk);
        }
        if entry
            .profile_version()
            .is_some_and(|v| self.marks.too_new(v))
        {
            self.marks.note(Note::NewerIcc);
        }
        let name = entry.draw(image, sampling);
        content.nums(b"cm", &[w, 0.0, 0.0, -h, 0.0, h]);
        content.op(b"Do", vec![Object::Name(name)]);
        Ok(())
    }

    /// A solid colour as PDF writes it, without its alpha.
    fn ink(&mut self, resolved: &ResolvedScene<'_>, color: PaintColor) -> Result<Ink> {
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
                let tint = if tint.is_nan() {
                    0.0
                } else {
                    tint.clamp(0.0, 1.0)
                };
                let space = self
                    .resources
                    .separation(gradient::separation(name, tint, alternate)?);
                Ink::Spot(space, f64::from(tint))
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
        over: Overprint,
    ) {
        let state = GraphicsState {
            fill_alpha: fill_alpha.unwrap_or(1.0).to_bits(),
            stroke_alpha: stroke_alpha.unwrap_or(1.0).to_bits(),
            fill_overprint: over.mode.is_some() && over.fill,
            stroke_overprint: over.mode.is_some() && over.stroke,
            nonzero: over.mode == Some(OverprintMode::Nonzero),
            soft_mask,
            ..GraphicsState::OPAQUE
        };
        let translucent = state.fill_alpha != GraphicsState::OPAQUE.fill_alpha
            || state.stroke_alpha != GraphicsState::OPAQUE.stroke_alpha;
        if translucent {
            self.marks.note(Note::Transparency(transparency::OPACITY));
        }
        self.transparent |= translucent || state.soft_mask.is_some();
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
        text: &Text<'_>,
    ) -> Result<()> {
        let run = text.run;
        let handle = run.font();
        let face = self.fonts.face(handle, run.variations())?;
        let glyphs: Vec<Glyph> = run.glyphs().collect();
        if glyphs.is_empty() {
            return Ok(());
        }
        let ids = glyph_ids(&glyphs)?;
        if let Some(source) = run.text() {
            self.marks.text(source.text);
        }
        let Some(font) = self.fonts.get_mut(face) else {
            return Err(Error::MissingFont(handle));
        };
        let (segments, notes) = plan_text(font, &glyphs, &ids, run, self.marks.every_glyph());
        for note in notes {
            self.marks.note(note);
        }
        let shown = Shown {
            face,
            glyphs,
            ids,
            segments,
        };

        let mode = run.mode();
        let bold = run.options().synthetic_bold > 0.0;
        let passes: &[Pass] = match (mode.fills(), run.stroke()) {
            (false, None) => &[Pass::Nothing],
            (true, None) => &[Pass::Fill],
            (false, Some(_)) => &[Pass::Stroke],
            // Filled and stroked at once, PDF knocks the fill out under a
            // translucent stroke, where the scene paints over it; and one
            // state has one soft mask and one emboldened outline.
            (true, Some((_, stroke))) => {
                let together = !bold
                    && constant_alpha(resolved, text.paint).is_some()
                    && constant_alpha(resolved, &stroke).is_some_and(|a| a >= 1.0);
                if together {
                    &[Pass::Both]
                } else {
                    &[Pass::Fill, Pass::Stroke]
                }
            }
        };
        if passes.len() > 1 && self.in_knockout() {
            // One element, so its stroke does not knock out its fill.
            let mut form = Content::numbered(usize::MAX);
            let in_form = std::mem::replace(&mut self.in_form, true);
            for (i, pass) in passes.iter().enumerate() {
                self.glyph_pass(&mut form, resolved, text, &shown, *pass, i == 0)?;
            }
            self.in_form = in_form;
            let p = self.page;
            self.draw_form(content, form, [p.x0, p.y0, p.x1, p.y1]);
            return Ok(());
        }
        for (i, pass) in passes.iter().enumerate() {
            self.glyph_pass(content, resolved, text, &shown, *pass, i == 0)?;
        }
        Ok(())
    }

    /// Shows a run once. Only the `first` time does it stand for its text.
    fn glyph_pass(
        &mut self,
        content: &mut Content,
        resolved: &ResolvedScene<'_>,
        text: &Text<'_>,
        shown: &Shown,
        pass: Pass,
        first: bool,
    ) -> Result<()> {
        let Text {
            run,
            transform,
            paint,
            overprint,
            clips,
        } = *text;
        let options = run.options();
        let size = f64::from(run.size());
        let bold = options.synthetic_bold > 0.0;
        if !clips {
            content.op(b"q", Vec::new());
        }
        let stroke = run
            .stroke()
            .filter(|_| matches!(pass, Pass::Stroke | Pass::Both));
        match (pass, &stroke) {
            (Pass::Fill, _) => {
                let ink = self.set_ink(content, resolved, paint, false, transform)?;
                if bold {
                    self.set_ink(content, resolved, paint, true, transform)?;
                }
                self.set_state(
                    content,
                    ink.alpha,
                    ink.alpha.filter(|_| bold),
                    ink.mask,
                    Overprint::fill(overprint),
                );
            }
            (Pass::Stroke, Some((_, paint))) => {
                let ink = self.set_ink(content, resolved, paint, true, transform)?;
                let over = Overprint::stroke(overprint);
                self.set_state(content, None, ink.alpha, ink.mask, over);
            }
            (Pass::Both, Some((_, stroke))) => {
                let ink = self.set_ink(content, resolved, paint, false, transform)?;
                self.set_ink(content, resolved, stroke, true, transform)?;
                let over = Overprint {
                    mode: overprint,
                    fill: true,
                    stroke: true,
                };
                self.set_state(content, ink.alpha, None, None, over);
            }
            _ => {}
        }
        content.concat(transform);
        if let Some((style, _)) = &stroke {
            stroke_style(content, style);
        }
        content.op(b"BT", Vec::new());
        content.op(
            b"Tf",
            vec![Object::Name(resource_name(shown.face)), num(size)],
        );
        let emboldened = bold && matches!(pass, Pass::Fill);
        let mode = match pass {
            _ if clips => run.mode() as u8,
            Pass::Fill if emboldened => 2,
            Pass::Fill => 0,
            Pass::Stroke => 1,
            Pass::Both => 2,
            Pass::Nothing => 3,
        };
        if mode != 0 {
            content.nums(b"Tr", &[f64::from(mode)]);
        }
        if emboldened {
            content.nums(b"w", &[f64::from(options.synthetic_bold) * size]);
        }

        let Some(font) = self.fonts.get_mut(shown.face) else {
            return Err(Error::MissingFont(run.font()));
        };
        let place = TextPlace {
            size,
            skew: f64::from(options.synthetic_skew),
            transform: Affine::IDENTITY,
        };
        let again = [Segment {
            glyphs: (0..shown.ids.len()).collect(),
            actual: Some(String::new()),
        }];
        let segments = if first { &shown.segments } else { &again[..] };
        for segment in segments {
            if let Some(text) = &segment.actual {
                begin_actual_text(content, text);
            }
            show(
                content,
                font,
                shown.face,
                &shown.glyphs,
                &shown.ids,
                &segment.glyphs,
                &place,
            );
            if segment.actual.is_some() {
                content.op(b"EMC", Vec::new());
            }
        }
        content.op(b"ET", Vec::new());
        if !clips {
            content.op(b"Q", Vec::new());
            return Ok(());
        }
        // The clip stays for the layer that follows; nothing else does.
        content.nums(b"Tr", &[0.0]);
        if stroke.is_some() {
            content.op(b"d", vec![Object::Array(Vec::new()), num(0.0)]);
            content.nums(b"J", &[0.0]);
            content.nums(b"j", &[0.0]);
            content.nums(b"M", &[10.0]);
        }
        if let Some(back) = transform.inverse() {
            content.concat(back);
        }
        Ok(())
    }
}

/// A glyph run to write, with what it is drawn with.
#[derive(Clone, Copy)]
struct Text<'a> {
    run: &'a GlyphRunView<'a>,
    transform: Affine,
    paint: &'a Paint,
    overprint: Option<OverprintMode>,
    /// It clips what follows, as it is drawn ([`PageWriter::clips_for`]).
    clips: bool,
}

/// A run's glyphs, and how their text reaches the PDF.
struct Shown {
    face: usize,
    glyphs: Vec<Glyph>,
    ids: Vec<u16>,
    segments: Vec<Segment>,
}

/// What showing a run once draws.
#[derive(Debug, Clone, Copy)]
enum Pass {
    Fill,
    Stroke,
    Both,
    /// Nothing: invisible text, or text that only clips.
    Nothing,
}

/// How glyphs are placed in a text object.
struct TextPlace {
    size: f64,
    skew: f64,
    /// The run's space → the space of the text object.
    transform: Affine,
}

fn glyph_ids(glyphs: &[Glyph]) -> Result<Vec<u16>> {
    glyphs
        .iter()
        .map(|g| u16::try_from(g.id).map_err(|_| Error::Unsupported("glyph IDs above 65535")))
        .collect()
}

fn begin_actual_text(content: &mut Content, text: &str) {
    let mut props = Dict::new();
    props.insert("ActualText", text_string(text));
    content.op(
        b"BDC",
        vec![Object::Name(Name::from("Span")), Object::Dict(props)],
    );
}

fn is_bold(text: &TextClip<'_>) -> bool {
    text.runs()
        .any(|(run, _)| !run.is_empty() && run.options().synthetic_bold > 0.0)
}

/// Whether a layer in `layer`, at any depth, has a blend mode.
fn blends_inside(resolved: &ResolvedScene<'_>, layer: LayerIndex) -> bool {
    let Some(outer) = usize::try_from(layer)
        .ok()
        .and_then(|i| resolved.layers().get(i))
    else {
        return false;
    };
    let draws = outer.first_draw..outer.first_draw.saturating_add(outer.draw_len);
    resolved
        .layers()
        .iter()
        .any(|l| draws.contains(&l.first_draw) && l.blend != BlendMode::SrcOver)
}

fn alpha_of(color: PaintColor) -> f32 {
    match color.process() {
        ProcessColor::Rgb(c) => c.a,
        ProcessColor::Cmyk(c) => c.a,
    }
}

/// The one alpha `paint` has everywhere, if it has one.
fn constant_alpha(resolved: &ResolvedScene<'_>, paint: &Paint) -> Option<f32> {
    match paint {
        Paint::Solid(color) => Some(alpha_of(*color)),
        Paint::Pattern { color, .. } => Some(color.map_or(1.0, alpha_of)),
        Paint::LinearGradient { stops, .. }
        | Paint::RadialGradient { stops, .. }
        | Paint::ConicGradient { stops, .. } => {
            let mut alphas = resolved.stops(*stops).map(|s| alpha_of(s.color));
            let first = alphas.next()?;
            alphas.all(|a| a == first).then_some(first)
        }
        Paint::Image { .. } => None,
    }
}

/// The grey whose value in the PDF is how light `color` is to a luminosity
/// mask: its Rec. 709 luminance in the blend space, as 2D-Engine measures it
/// (D-109). PDF's own weights for `DeviceRGB` are others (0.30, 0.59, 0.11).
/// Its alpha is kept.
pub(crate) fn luminance(color: PaintColor, srgb: bool) -> Color {
    let rgb = color.to_rgb(None).convert_to(ColorSpace::Srgb);
    let [r, g, b, a] = rgb.to_straight();
    let at = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        if srgb { linear_to_srgb(v) } else { v }
    };
    let y = 0.2126 * at(r) + 0.7152 * at(g) + 0.0722 * at(b);
    let y = srgb_to_linear(y);
    Color::from_premul_f32(y * a, y * a, y * a, a, ColorSpace::Srgb)
}

/// The name PDF has for `blend`; none for the one it starts with.
fn blend_name(blend: BlendMode) -> Result<Option<&'static str>> {
    Ok(Some(match blend {
        BlendMode::SrcOver => return Ok(None),
        BlendMode::Multiply => "Multiply",
        BlendMode::Screen => "Screen",
        BlendMode::Overlay => "Overlay",
        BlendMode::Darken => "Darken",
        BlendMode::Lighten => "Lighten",
        BlendMode::ColorDodge => "ColorDodge",
        BlendMode::ColorBurn => "ColorBurn",
        BlendMode::HardLight => "HardLight",
        BlendMode::SoftLight => "SoftLight",
        BlendMode::Difference => "Difference",
        BlendMode::Exclusion => "Exclusion",
        BlendMode::Hue => "Hue",
        BlendMode::Saturation => "Saturation",
        BlendMode::Color => "Color",
        BlendMode::Luminosity => "Luminosity",
        _ => return Err(Error::Unsupported("a blend mode PDF does not have")),
    }))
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
/// A word of letter-spaced text (D66) is wrapped in `/ActualText` whole too,
/// as readers may take the gaps in it for spaces. Not in a right-to-left run:
/// poppler reads a replacement of several letters there backwards.
///
/// With `every_glyph` (D54), every mark is wrapped and every glyph under an
/// `/ActualText` gets a stand-in for `ToUnicode`. Also returns what leaves
/// a glyph without text even so.
fn plan_text(
    font: &mut FontEntry,
    glyphs: &[Glyph],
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
    let cluster_text = |offset: u32| text.get(offset as usize..cluster_end(offset)).unwrap_or("");
    let in_word = |offset: u32| {
        let cluster = cluster_text(offset);
        !cluster.is_empty() && !cluster.contains(char::is_whitespace)
    };
    // What the scene says of its spacing; else it is found by shaping.
    let spaced = increasing
        && run.letter_spacing().map_or_else(
            || is_letter_spaced(font, glyphs, text, clusters, f64::from(run.size())),
            |spacing| spacing != 0.0,
        );
    // Whether the last segment is a word that may go on.
    let mut word_open = false;
    let mut segments: Vec<Segment> = Vec::new();
    let mut start = 0;
    while start < ids.len() {
        let offset = clusters.get(start).copied().unwrap_or(0);
        let mut end = start + 1;
        while clusters.get(end) == Some(&offset) {
            end += 1;
        }
        let cluster = cluster_text(offset);
        // A word of one cluster has no gaps in it.
        let goes_on = clusters.get(end).is_some_and(|next| in_word(*next));
        let word = spaced && in_word(offset) && (word_open || goes_on);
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
        if word {
            if !word_open {
                segments.push(Segment {
                    glyphs: Vec::new(),
                    actual: Some(String::new()),
                });
            }
            if let Some(Segment {
                glyphs,
                actual: Some(actual),
            }) = segments.last_mut()
            {
                glyphs.extend(bases.into_iter().chain(marks));
                actual.push_str(cluster);
            }
            word_open = goes_on;
            start = end;
            continue;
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

/// Gaps up to this fraction of the font size are rounding, not placement.
pub(crate) const NO_GAP: f64 = 1e-4;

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
    place: &TextPlace,
) {
    let size = place.size;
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
                if gap.abs() > NO_GAP * size {
                    if !string.is_empty() {
                        array.push(Object::String(PdfString::hex(std::mem::take(&mut string))));
                    }
                    array.push(num(-gap * 1000.0 / size));
                }
            }
            _ => {
                flush(content, &mut array, &mut string);
                // Text space is y up; the run's space is y down.
                let matrix = [1.0, 0.0, place.skew, -1.0, x, y];
                if place.transform == Affine::IDENTITY {
                    content.nums(b"Tm", &matrix);
                } else {
                    let matrix = place.transform * Affine::new(matrix);
                    content.nums(b"Tm", &matrix.as_coefficients());
                }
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

fn clip_rect(content: &mut Content, r: Rect) {
    content.nums(b"re", &[r.x0, r.y0, r.x1 - r.x0, r.y1 - r.y0]);
    content.op(b"W", Vec::new());
    content.op(b"n", Vec::new());
}

/// A process colour as PDF writes it, straight and without its alpha. Wide-gamut RGB is converted to sRGB.
fn process_ink(color: ProcessColor) -> Ink {
    match color {
        ProcessColor::Rgb(c) => {
            let c = if c.space == ColorSpace::Srgb {
                c
            } else {
                c.convert_to(ColorSpace::Srgb)
            };
            let [r, g, b, _] = c.to_straight();
            // The scene is linear-light; PDF's device RGB and gray are
            // sRGB-encoded. Encode at the edge, as images and gradients do.
            let ch = |v: f32| f64::from(linear_to_srgb(v.clamp(0.0, 1.0)));
            let (r, g, b) = (ch(r), ch(g), ch(b));
            if r == g && g == b {
                Ink::Gray(r)
            } else {
                Ink::Rgb([r, g, b])
            }
        }
        ProcessColor::Cmyk(c) => {
            let ch = |v: f32| f64::from(v.clamp(0.0, 1.0));
            Ink::Cmyk([ch(c.c), ch(c.m), ch(c.y), ch(c.k)])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_blend_mode_has_its_name() {
        // PDF's names are CSS's, in capitals and without hyphens.
        for blend in BlendMode::ALL {
            let css: String = blend
                .css_name()
                .split('-')
                .flat_map(|w| {
                    let (head, tail) = w.split_at(1);
                    [head.to_uppercase(), tail.to_owned()]
                })
                .collect();
            assert_eq!(blend_name(blend).unwrap().unwrap_or("Normal"), css);
        }
    }

    #[test]
    fn luminance_is_rec_709_in_the_blend_space() {
        let red = PaintColor::from(Color::from_srgb8(255, 0, 0, 128));
        for srgb in [true, false] {
            let Ink::Gray(y) = process_ink(ProcessColor::Rgb(luminance(red, srgb))) else {
                panic!("not grey");
            };
            assert!((y - 0.2126).abs() < 1e-3, "{y}");
        }
        assert!((luminance(red, true).a - 128.0 / 255.0).abs() < 1e-6);
        // Mid grey: its code in sRGB, its light in linear.
        let grey = PaintColor::from(Color::from_srgb8(128, 128, 128, 255));
        let y = |srgb| match process_ink(ProcessColor::Rgb(luminance(grey, srgb))) {
            Ink::Gray(y) => y,
            _ => f64::NAN,
        };
        assert!((y(true) - 128.0 / 255.0).abs() < 1e-3);
        assert!((y(false) - 0.2159).abs() < 1e-3);
    }
}
