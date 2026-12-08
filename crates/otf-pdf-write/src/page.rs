//! One scene → one page's content: every draw item of the resolved scene,
//! in paint order, as content-stream operations.

use std::collections::BTreeMap;

use otf_2d_engine_color::{ColorSpace, ProcessColor};
use otf_2d_engine_geom::{Affine, Rect};
use otf_2d_engine_scene::{
    Cap, ClipElement, DrawItem, FillRule, FontRef, Glyph, GlyphRunView, Join, OverprintMode, Paint,
    PaintColor, ResolvedScene, StrokeView,
};
use otf_pdf_syntax::{Dict, Name, Object, PdfString};

use crate::content::{Content, num};
use crate::fonts::{FontEntry, resource_name};
use crate::resources::{GraphicsState, Resources, Separation, text_string};
use crate::{Error, Result};

/// Writes pages into the writer's shared state.
pub(crate) struct PageWriter<'w> {
    pub fonts: &'w mut BTreeMap<FontRef, FontEntry>,
    pub streams: &'w mut Vec<Content>,
    pub resources: &'w mut Resources,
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
    /// Writes `resolved` as a page `height` units tall at `scale` points per
    /// unit and returns its stream index.
    pub fn write(
        &mut self,
        resolved: &ResolvedScene<'_>,
        scale: f64,
        height: f64,
    ) -> Result<usize> {
        let mut stack: Vec<(Content, Layer)> = Vec::new();
        let mut current = Content::default();
        // Scene units, y down, origin top-left → PDF points, y up.
        current.nums(b"cm", &[scale, 0.0, 0.0, -scale, 0.0, height * scale]);

        for item in resolved.items() {
            match item {
                DrawItem::Fill {
                    rule,
                    path,
                    transform,
                    paint,
                    overprint,
                    ..
                } => {
                    current.op(b"q", Vec::new());
                    let alpha = self.set_ink(&mut current, resolved, &paint, false)?;
                    self.set_state(&mut current, alpha, None, overprint, false);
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
                    let alpha = self.set_ink(&mut current, resolved, &paint, true)?;
                    self.set_state(&mut current, None, alpha, overprint, true);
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
                DrawItem::Image { .. } => return Err(Error::Unsupported("images")),
                DrawItem::BeginLayer {
                    alpha,
                    clip,
                    bounds,
                    ..
                } => {
                    let own = clip.own();
                    if alpha >= 1.0 {
                        current.op(b"q", Vec::new());
                        if let Some(own) = own {
                            apply_clip(&mut current, own);
                        }
                        // Its items keep writing to this stream; the entry
                        // only marks where the matching `Q` goes.
                        stack.push((Content::default(), Layer::Inline));
                    } else {
                        let clip = own.map(|c| match c {
                            ClipElement::Rect(r) => ClipOwned::Rect(r),
                            ClipElement::Path { path, transform } => {
                                let mut p = Content::default();
                                p.path(path.elements(), transform);
                                ClipOwned::Path(p)
                            }
                        });
                        let parent = std::mem::take(&mut current);
                        stack.push((
                            parent,
                            Layer::Group {
                                alpha,
                                bounds,
                                clip,
                            },
                        ));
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
                        let index = self.streams.len();
                        self.streams.push(group);
                        let bbox = [bounds.x0, bounds.y0, bounds.x1, bounds.y1];
                        let name = self.resources.form(index, bbox);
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
                    role, alt, lang, ..
                } => {
                    let tag = Name::from(role.unwrap_or("Span"));
                    let mut props = Dict::new();
                    if let Some(alt) = alt {
                        props.insert("Alt", text_string(alt));
                    }
                    if let Some(lang) = lang {
                        props.insert("Lang", text_string(lang));
                    }
                    if props.is_empty() {
                        current.op(b"BMC", vec![Object::Name(tag)]);
                    } else {
                        current.op(b"BDC", vec![Object::Name(tag), Object::Dict(props)]);
                    }
                }
                DrawItem::EndTag => current.op(b"EMC", Vec::new()),
                _ => return Err(Error::Unsupported("a draw item this version does not know")),
            }
        }
        if !stack.is_empty() {
            return Err(Error::Unsupported("a layer that was never closed"));
        }
        let index = self.streams.len();
        self.streams.push(current);
        Ok(index)
    }

    /// Sets the fill (or stroke) colour for `paint` and returns its alpha
    /// when it is not opaque.
    fn set_ink(
        &mut self,
        content: &mut Content,
        resolved: &ResolvedScene<'_>,
        paint: &Paint,
        stroke: bool,
    ) -> Result<Option<f32>> {
        let Paint::Solid(color) = paint else {
            return Err(match paint {
                Paint::Image { .. } => Error::Unsupported("image paints"),
                _ => Error::Unsupported("gradient paints"),
            });
        };
        let (ink, alpha) = self.ink(resolved, *color)?;
        let op =
            |fill: &'static [u8], stroke_op: &'static [u8]| if stroke { stroke_op } else { fill };
        match ink {
            Ink::Gray(g) => content.nums(op(b"g", b"G"), &[g]),
            Ink::Rgb(c) => content.nums(op(b"rg", b"RG"), &c),
            Ink::Cmyk(c) => content.nums(op(b"k", b"K"), &c),
            Ink::Spot(space, tint) => {
                content.op(op(b"cs", b"CS"), vec![Object::Name(space)]);
                content.nums(op(b"scn", b"SCN"), &[tint]);
            }
        }
        Ok((alpha < 1.0).then_some(alpha.max(0.0)))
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
                let (alt, alpha) = process_ink(alternate);
                let tint = tint.clamp(0.0, 1.0);
                // The tint transform is linear from no ink to the colour at
                // full tint, which is the alternate at this tint scaled up.
                let full = |none: f64, at: f64| {
                    if tint > 0.0 {
                        (none + (at - none) / f64::from(tint)).clamp(0.0, 1.0) as f32
                    } else {
                        none as f32
                    }
                };
                let full: Vec<f32> = match alt {
                    Ink::Cmyk(c) => c.iter().map(|v| full(0.0, *v)).collect(),
                    Ink::Rgb(c) => c.iter().map(|v| full(1.0, *v)).collect(),
                    Ink::Gray(g) => vec![full(1.0, g); 3],
                    Ink::Spot(..) => return Err(Error::Unsupported("a spot colour's alternate")),
                };
                let space = self.resources.separation(Separation {
                    name: name.to_owned(),
                    full,
                });
                (Ink::Spot(space, f64::from(tint)), alpha)
            }
        })
    }

    /// Writes `gs` for alpha and overprint, if the draw needs either.
    fn set_state(
        &mut self,
        content: &mut Content,
        fill_alpha: Option<f32>,
        stroke_alpha: Option<f32>,
        overprint: Option<OverprintMode>,
        stroke: bool,
    ) {
        let state = GraphicsState {
            fill_alpha: fill_alpha.unwrap_or(1.0).to_bits(),
            stroke_alpha: stroke_alpha.unwrap_or(1.0).to_bits(),
            fill_overprint: overprint.is_some() && !stroke,
            stroke_overprint: overprint.is_some() && stroke,
            nonzero: overprint == Some(OverprintMode::Nonzero),
        };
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
        if !run.variations().is_empty() {
            return Err(Error::Unsupported("variable font coordinates"));
        }
        let handle = run.font();
        if !self.fonts.contains_key(&handle) {
            return Err(Error::MissingFont(handle));
        }
        let glyphs: Vec<Glyph> = run.glyphs().collect();
        if glyphs.is_empty() {
            return Ok(());
        }
        let ids: Vec<u16> = glyphs
            .iter()
            .map(|g| u16::try_from(g.id).map_err(|_| Error::Unsupported("glyph IDs above 65535")))
            .collect::<Result<_>>()?;
        let options = run.options();
        let size = f64::from(run.size());

        content.op(b"q", Vec::new());
        let alpha = self.set_ink(content, resolved, paint, false)?;
        let bold = options.synthetic_bold > 0.0;
        if bold {
            self.set_ink(content, resolved, paint, true)?;
        }
        self.set_state(content, alpha, alpha.filter(|_| bold), overprint, false);
        content.concat(transform);
        content.op(b"BT", Vec::new());
        content.op(b"Tf", vec![Object::Name(resource_name(handle)), num(size)]);
        if bold {
            content.nums(b"Tr", &[2.0]);
            content.nums(b"w", &[f64::from(options.synthetic_bold) * size]);
        }

        let Some(font) = self.fonts.get_mut(&handle) else {
            return Err(Error::MissingFont(handle));
        };
        let segments = plan_text(font, &ids, run);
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
            let range = segment.start..segment.end;
            show(content, font, handle, &glyphs, &ids, range, size, skew);
            if segment.actual.is_some() {
                content.op(b"EMC", Vec::new());
            }
        }
        content.op(b"ET", Vec::new());
        content.op(b"Q", Vec::new());
        Ok(())
    }
}

/// A stretch of a run's glyphs, and the text it stands for when that has to
/// be given as `/ActualText`.
#[derive(Debug, PartialEq)]
struct Segment {
    start: usize,
    end: usize,
    actual: Option<String>,
}

/// Decides how each glyph's text reaches the PDF, recording the glyphs as
/// used. A glyph drawing a cluster alone stands for that cluster's text in
/// `ToUnicode`, unless the same glyph already stands for other text. Any
/// other cluster (several glyphs, or a glyph already taken) is wrapped in
/// `/ActualText`; so is a whole run whose clusters do not increase
/// (right-to-left), or whose text has no clusters.
fn plan_text(font: &mut FontEntry, ids: &[u16], run: &GlyphRunView<'_>) -> Vec<Segment> {
    let all = |actual: Option<String>| {
        vec![Segment {
            start: 0,
            end: ids.len(),
            actual,
        }]
    };
    let Some(source) = run.text() else {
        for id in ids {
            font.use_glyph(*id, None);
        }
        return all(None);
    };
    let text = source.text;
    let clusters = source.clusters;
    let increasing = clusters.windows(2).all(|w| w.first() <= w.get(1));
    if clusters.len() != ids.len() || !increasing {
        for id in ids {
            font.use_glyph(*id, None);
        }
        return all((!text.is_empty()).then(|| text.to_owned()));
    }

    let mut segments: Vec<Segment> = Vec::new();
    let mut start = 0;
    while start < ids.len() {
        let offset = clusters.get(start).copied().unwrap_or(0);
        let mut end = start + 1;
        while clusters.get(end) == Some(&offset) {
            end += 1;
        }
        let next = clusters.get(end).map_or(text.len(), |o| *o as usize);
        let cluster = text.get(offset as usize..next).unwrap_or("");
        let single = end - start == 1;
        let glyph = ids.get(start).copied().unwrap_or(0);
        let free =
            matches!(font.text_of(glyph), None | Some("")) || font.text_of(glyph) == Some(cluster);
        let actual = if cluster.is_empty() || (single && free) {
            if let Some(id) = ids.get(start..end) {
                for id in id {
                    font.use_glyph(*id, (!cluster.is_empty() && single).then_some(cluster));
                }
            }
            None
        } else {
            for id in ids.get(start..end).unwrap_or_default() {
                font.use_glyph(*id, None);
            }
            Some(cluster.to_owned())
        };
        match segments.last_mut() {
            // Plain clusters share one segment, so one `TJ`.
            Some(last) if last.actual.is_none() && actual.is_none() => last.end = end,
            _ => segments.push(Segment { start, end, actual }),
        }
        start = end;
    }
    segments
}

/// Shows glyphs `range` of a run: a text matrix at the first glyph, then a
/// `TJ` with adjustments wherever a glyph is not where the previous one's
/// advance leaves the pen, and a new text matrix where the baseline moves.
#[allow(clippy::too_many_arguments)]
fn show(
    content: &mut Content,
    font: &FontEntry,
    handle: FontRef,
    glyphs: &[Glyph],
    ids: &[u16],
    range: std::ops::Range<usize>,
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
            content.glyphs(handle, std::mem::take(array));
        }
    };
    for i in range {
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

fn apply_clip(content: &mut Content, clip: ClipElement<'_>) {
    match clip {
        ClipElement::Rect(r) => clip_rect(content, r),
        ClipElement::Path { path, transform } => {
            content.path(path.elements(), transform);
            content.op(b"W", Vec::new());
            content.op(b"n", Vec::new());
        }
    }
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
            let ch = |v: f32| f64::from(v.clamp(0.0, 1.0));
            if r == g && g == b {
                (Ink::Gray(ch(r)), a)
            } else {
                (Ink::Rgb([ch(r), ch(g), ch(b)]), a)
            }
        }
        ProcessColor::Cmyk(c) => {
            let ch = |v: f32| f64::from(v.clamp(0.0, 1.0));
            (Ink::Cmyk([ch(c.c), ch(c.m), ch(c.y), ch(c.k)]), c.a)
        }
    }
}
