//! Drop shadows of any shape (2D-Engine D-110, DECISIONS.md D57): the
//! density of the shadow a layer casts, as an image for a soft mask.
//!
//! The engine blurs. The casting layer is recorded into a scene of its own,
//! with the one shadow in black, and drawn by 2D-Engine's CPU renderer into
//! a window onto the shadow; the layer itself is moved out of the window, so
//! what the window holds is the shadow alone. The two cannot disagree, and
//! there is no second blur to maintain.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use otf_2d_engine_color::{BlendMode, Color, ProcessColor};
use otf_2d_engine_cpu::{
    CpuRenderer, FontRegistry, ImageSource, ImageView, PixelFormat, Pixmap, RenderParams,
};
use otf_2d_engine_geom::{Affine, Path, Point, Rect, Vec2};
use otf_2d_engine_scene::{
    DrawItem, DrawOptions, DropShadow, EncodeError, FillRule, FontRef, ImageRef, LayerOptions,
    MaskKind, Paint, PaintColor, PatternRef, ResolveParams, ResolvedScene, Resolver, Scene,
    SceneBuilder, SourceText, TextRun, TransformRef,
};

use crate::fonts::Fonts;
use crate::gradient::CONIC;
use crate::images::ImageEntry;
use crate::resources::MaskImage;
use crate::{Error, Result};

/// The window onto a shadow: pixels of the mask grid, `scale` to a scene
/// unit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Window {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    /// How far the content is moved left, in pixels, to be out of it.
    aside: f64,
}

impl Window {
    /// How many pixels it has.
    pub fn pixels(&self) -> u64 {
        (self.width * self.height) as u64
    }
}

/// Where layer openings and their closings are in a list of items.
fn end_of(items: &[DrawItem<'_>], at: usize) -> usize {
    let mut depth = 0usize;
    for (i, item) in items.iter().enumerate().skip(at) {
        match item {
            DrawItem::BeginLayer { .. } => depth += 1,
            DrawItem::EndLayer { .. } => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    items.len()
}

/// The extent of what the layer at `at` draws, in scene units. The scene
/// knows no fonts and no images, so to it text and images are boundless;
/// here they are measured.
fn extent(
    items: &[DrawItem<'_>],
    at: usize,
    content: Rect,
    fonts: &Fonts,
    images: &BTreeMap<ImageRef, ImageEntry>,
) -> Rect {
    let mut all: Option<Rect> = None;
    let mut add = |r: Rect| all = Some(all.map_or(r, |a| a.union(r)));
    let body = items.get(at..end_of(items, at)).unwrap_or_default();
    for (i, item) in body.iter().enumerate() {
        match item {
            DrawItem::Fill {
                path, transform, ..
            } => add(transform.transform_rect_bbox(path.bounds())),
            DrawItem::Stroke {
                style,
                path,
                transform,
                ..
            } => {
                let reach = stroke_reach(style) * transform.max_scale();
                add(transform.transform_rect_bbox(path.bounds()).inflate(reach));
            }
            DrawItem::Glyphs { run, transform, .. } => {
                let Some(bounds) = fonts.run_bounds(run) else {
                    return content;
                };
                let stroke = run.stroke().map_or(0.0, |(style, _)| stroke_reach(&style));
                add(transform.transform_rect_bbox(bounds.inflate(stroke)));
            }
            DrawItem::Image {
                image, transform, ..
            } => {
                let Some(entry) = images.get(image) else {
                    return content;
                };
                let (w, h) = entry.size();
                add(transform.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(w), f64::from(h))));
            }
            DrawItem::Shadow {
                shadow, transform, ..
            } => add(transform.transform_rect_bbox(shadow.extent(shadow.sigma()))),
            // A shadow inside reaches past what casts it.
            DrawItem::BeginLayer { shadows, .. } if i > 0 && !shadows.is_empty() => return content,
            _ => {}
        }
    }
    // A pixel or so for antialiased rims.
    all.map_or(Rect::new(0.0, 0.0, 0.0, 0.0), |a| {
        a.inflate(1.0).intersect(content)
    })
}

fn stroke_reach(style: &otf_2d_engine_scene::StrokeView<'_>) -> f64 {
    let miter = match style.join() {
        otf_2d_engine_scene::Join::Miter { limit } => f64::from(limit),
        _ => 1.0,
    };
    f64::from(style.width()) / 2.0 * miter.max(1.5)
}

/// Where the shadow `shadow` of the layer at `at` shows, at `scale` mask
/// pixels a scene unit; `None` when it shows nowhere.
#[allow(clippy::too_many_arguments)]
pub(crate) fn window(
    resolved: &ResolvedScene<'_>,
    items: &[DrawItem<'_>],
    at: usize,
    shadow: &DropShadow,
    scale: f64,
    fonts: &Fonts,
    images: &BTreeMap<ImageRef, ImageEntry>,
) -> Option<Window> {
    let DrawItem::BeginLayer {
        layer,
        bounds,
        shadows,
        ..
    } = items.get(at)?
    else {
        return None;
    };
    let layer = resolved.layers().get(usize::try_from(*layer).ok()?)?;
    let content = extent(items, at, layer.content, fonts, images);
    if content.is_empty() || !content.is_finite() {
        return None;
    }
    let area = shadow
        .on_device(shadows.transform())
        .of(content)
        .intersect(*bounds);
    if area.is_empty() || !area.is_finite() || !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    let (x, y) = ((area.x0 * scale).floor(), (area.y0 * scale).floor());
    Some(Window {
        x,
        y,
        width: (area.x1 * scale).ceil() - x,
        height: (area.y1 * scale).ceil() - y,
        aside: ((content.x1 * scale).ceil() - x + 2.0).max(0.0),
    })
}

/// Renders the density of the shadow in `window`, trimmed to where there is
/// any, and where that lies in scene units.
#[allow(clippy::too_many_arguments)]
pub(crate) fn density(
    resolved: &ResolvedScene<'_>,
    items: &[DrawItem<'_>],
    at: usize,
    shadow: &DropShadow,
    scale: f64,
    window: &Window,
    fonts: &Fonts,
    images: &BTreeMap<ImageRef, ImageEntry>,
) -> Result<Option<(MaskImage, Rect)>> {
    let Some(DrawItem::BeginLayer { shadows, .. }) = items.get(at) else {
        return Ok(None);
    };
    let too_large = || Error::Unsupported("a drop shadow too large to render");
    let side = |v: f64| {
        (v >= 1.0 && v <= f64::from(u32::MAX))
            .then_some(v as u32)
            .ok_or_else(too_large)
    };
    let (width, height) = (side(window.width)?, side(window.height)?);

    // The shadow in scene units, moved back into the window by as much as
    // the content is moved out of it. Its two deviations go in the layer's
    // transform; none is a very small one.
    let device = shadow.on_device(shadows.transform());
    let (sx, sy) = (device.sigma.x.max(1e-9), device.sigma.y.max(1e-9));
    let offset = Vec2::new(
        (device.offset.x + window.aside / scale) / sx,
        device.offset.y / sy,
    );
    let black = DropShadow {
        offset,
        sigma: 1.0,
        ..DropShadow::new(Color::BLACK)
    };

    let body = items.get(at..end_of(items, at)).unwrap_or_default();
    // Colours decide a luminosity mask; elsewhere only alpha counts.
    let lit = body.iter().any(|item| {
        matches!(
            item,
            DrawItem::BeginLayer {
                mask: Some(MaskKind::Luminosity),
                ..
            }
        )
    });
    let mut scene = Scene::with_unit(resolved.unit());
    let pixels = {
        let mut recorder = Recorder {
            builder: SceneBuilder::new(&mut scene),
            images,
            lit,
            patterns: HashMap::new(),
            pixels: Pixels::default(),
        };
        recorder.builder.set_blend_space(resolved.blend_space())?;
        recorder.builder.push_layer_with_shadows(
            &LayerOptions::default(),
            &[black],
            Affine::scale_non_uniform(sx, sy),
            None,
        )?;
        for (i, item) in body.iter().enumerate() {
            recorder.item(resolved, item, i == 0)?;
        }
        recorder.builder.pop_layer()?;
        recorder.builder.pop_layer()?;
        let Recorder {
            builder, pixels, ..
        } = recorder;
        builder.finish()?;
        pixels
    };

    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.transform =
        Affine::translate(Vec2::new(-window.x - window.aside, -window.y)) * Affine::scale(scale);
    let registry = Registry(fonts);
    params.fonts = Some(&registry);
    params.images = Some(&pixels);
    CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .map_err(|e| match e {
            otf_2d_engine_cpu::RenderError::LayerTooLarge { .. } => too_large(),
            _ => Error::Unsupported("a drop shadow 2D-Engine cannot render"),
        })?;

    // Trimmed: a line of text is known only roughly beforehand.
    let alpha: Vec<u8> = pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[3])
        .collect();
    let row = width as usize;
    let shown = |line: &[u8]| line.iter().any(|a| *a > 0);
    let rows: Vec<&[u8]> = alpha.chunks_exact(row).collect();
    let (Some(top), Some(bottom)) = (
        rows.iter().position(|r| shown(r)),
        rows.iter().rposition(|r| shown(r)),
    ) else {
        return Ok(None);
    };
    let rows = rows.get(top..=bottom).unwrap_or_default();
    let left = rows
        .iter()
        .filter_map(|r| r.iter().position(|a| *a > 0))
        .min()
        .unwrap_or(0);
    let right = rows
        .iter()
        .filter_map(|r| r.iter().rposition(|a| *a > 0))
        .max()
        .unwrap_or(0);
    let samples: Vec<u8> = rows
        .iter()
        .flat_map(|r| r.get(left..=right).unwrap_or_default())
        .copied()
        .collect();
    let x = |px: usize| (window.x + px as f64) / scale;
    let y = |px: usize| (window.y + px as f64) / scale;
    let area = Rect::new(x(left), y(top), x(right + 1), y(bottom + 1));
    let size = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    Ok(Some((
        MaskImage {
            width: size(right + 1 - left),
            height: size(bottom + 1 - top),
            samples,
        },
        area,
    )))
}

/// The writer's fonts, lent to the renderer.
struct Registry<'a>(&'a Fonts);

impl FontRegistry for Registry<'_> {
    fn font(&self, font: FontRef) -> Option<Cow<'_, otf_fonts_core::Font>> {
        self.0.font(font).map(Cow::Borrowed)
    }
}

/// Images' pixels as the renderer takes them.
#[derive(Default)]
struct Pixels(HashMap<ImageRef, (Vec<u8>, u32, u32)>);

impl ImageSource for Pixels {
    fn image(&self, image: ImageRef) -> Option<ImageView<'_>> {
        let (pixels, width, height) = self.0.get(&image)?;
        Some(ImageView::new(
            pixels,
            *width,
            *height,
            PixelFormat::Rgba8Premul,
        ))
    }
}

/// Records resolved items into a scene again.
struct Recorder<'b, 's> {
    builder: SceneBuilder<'s>,
    images: &'b BTreeMap<ImageRef, ImageEntry>,
    /// Whether colours matter.
    lit: bool,
    patterns: HashMap<PatternRef, PatternRef>,
    pixels: Pixels,
}

impl From<EncodeError> for Error {
    fn from(_: EncodeError) -> Self {
        // It was recorded once already; only the layer put around it can
        // be one too many.
        Error::Unsupported("a layer that casts a shadow and nests this deep")
    }
}

impl Recorder<'_, '_> {
    fn item(&mut self, from: &ResolvedScene<'_>, item: &DrawItem<'_>, first: bool) -> Result<()> {
        match *item {
            DrawItem::Fill {
                rule,
                path,
                transform,
                paint,
                ..
            } => {
                let paint = self.paint(from, &paint)?;
                self.builder
                    .fill(rule, transform, &paint, &path.to_path())?;
            }
            DrawItem::Stroke {
                style,
                path,
                transform,
                paint,
                ..
            } => {
                let paint = self.paint(from, &paint)?;
                self.builder
                    .stroke(&style.to_style(), transform, &paint, &path.to_path())?;
            }
            DrawItem::Glyphs {
                run,
                transform,
                paint,
                ..
            } => {
                let font = run.font();
                if let Some(identity) = from.scene().font_identity(font) {
                    self.builder.add_font(font, identity)?;
                }
                let paint = self.paint(from, &paint)?;
                let stroke = match run.stroke() {
                    Some((style, paint)) => Some((style.to_style(), self.paint(from, &paint)?)),
                    None => None,
                };
                let mut options = run.options();
                options.variations = self.builder.intern_variations(run.variations())?;
                let glyphs: Vec<_> = run.glyphs().collect();
                self.builder.draw_text_run(&TextRun {
                    font,
                    size: run.size(),
                    transform,
                    paint: &paint,
                    glyphs: &glyphs,
                    options,
                    text: None::<SourceText<'_>>,
                    letter_spacing: None,
                    draw: DrawOptions::default(),
                    mode: run.mode(),
                    stroke: stroke.as_ref().map(|(style, paint)| (style, paint)),
                })?;
            }
            DrawItem::Image {
                image,
                transform,
                sampling,
                alpha,
                ..
            } => {
                let entry = self.images.get(&image).ok_or(Error::MissingImage(image))?;
                if !self.lit && !entry.has_alpha() {
                    // Opaque, whatever its pixels: its rectangle.
                    let (w, h) = entry.size();
                    let mut path = Path::builder();
                    path.rect(Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
                    let paint = Paint::solid(Color::from_rgba_f32(1.0, 1.0, 1.0, alpha));
                    self.builder
                        .fill(FillRule::NonZero, transform, &paint, &path.finish())?;
                } else {
                    self.pixels(image)?;
                    self.builder.draw_image(image, transform, sampling, alpha)?;
                }
            }
            DrawItem::Shadow {
                shadow,
                transform,
                paint,
                ..
            } => {
                let Paint::Solid(color) = paint else {
                    return Ok(());
                };
                let color = self.color(from, color)?;
                self.builder.box_shadow(&shadow, transform, color)?;
            }
            DrawItem::BeginLayer {
                layer,
                blend,
                alpha,
                isolated,
                knockout,
                mask,
                shadows,
                clip,
                ..
            } => {
                if let Some(kind) = mask {
                    self.builder.push_mask(kind)?;
                    return Ok(());
                }
                if let Some(otf_2d_engine_scene::ClipElement::Text(_)) = clip.own() {
                    self.builder.push_text_clip()?;
                    return Ok(());
                }
                let record = usize::try_from(layer)
                    .ok()
                    .and_then(|i| from.layers().get(i));
                let path = record
                    .and_then(|l| from.scene().path(l.clip_path))
                    .map(|p| p.to_path());
                // Opacity, blend and shadows of the casting layer come
                // after its shadow is cast.
                let options = LayerOptions {
                    blend: if first { BlendMode::SrcOver } else { blend },
                    alpha: if first { 1.0 } else { alpha },
                    isolated: isolated || first,
                    knockout,
                };
                let mut casts = Vec::new();
                for shadow in shadows.iter().filter(|_| !first) {
                    casts.push(DropShadow {
                        color: self.color(from, shadow.color)?,
                        ..shadow
                    });
                }
                self.builder.push_layer_with_shadows(
                    &options,
                    &casts,
                    shadows.transform(),
                    path.as_ref(),
                )?;
            }
            DrawItem::EndLayer { .. } => self.builder.pop_layer()?,
            // Never drawn.
            DrawItem::BeginTag { .. } | DrawItem::EndTag => {}
            _ => return Err(Error::Unsupported("a draw item this version does not know")),
        }
        Ok(())
    }

    fn color(&mut self, from: &ResolvedScene<'_>, color: PaintColor) -> Result<PaintColor> {
        Ok(match color {
            PaintColor::Spot {
                spot,
                tint,
                alternate,
            } => PaintColor::Spot {
                spot: self.builder.spot(from.spot_name(spot).unwrap_or("spot"))?,
                tint,
                alternate,
            },
            PaintColor::Process(ProcessColor::Rgb(_) | ProcessColor::Cmyk(_)) => color,
        })
    }

    fn stops(
        &mut self,
        from: &ResolvedScene<'_>,
        stops: otf_2d_engine_scene::StopsRef,
    ) -> Result<otf_2d_engine_scene::StopsRef> {
        let mut own = Vec::new();
        for stop in from.stops(stops) {
            own.push(otf_2d_engine_scene::ColorStop {
                color: self.color(from, stop.color)?,
                ..stop
            });
        }
        Ok(self.builder.intern_stops(&own)?)
    }

    fn transform(
        &mut self,
        from: &ResolvedScene<'_>,
        transform: TransformRef,
    ) -> Result<TransformRef> {
        Ok(self.builder.intern_transform(from.transform(transform))?)
    }

    fn paint(&mut self, from: &ResolvedScene<'_>, paint: &Paint) -> Result<Paint> {
        Ok(match *paint {
            Paint::Solid(color) => Paint::Solid(self.color(from, color)?),
            Paint::LinearGradient {
                start,
                end,
                stops,
                extend,
            } => Paint::LinearGradient {
                start,
                end,
                stops: self.stops(from, stops)?,
                extend,
            },
            Paint::RadialGradient {
                center,
                radius,
                focal,
                stops,
                extend,
            } => Paint::RadialGradient {
                center,
                radius,
                focal,
                stops: self.stops(from, stops)?,
                extend,
            },
            Paint::ConicGradient { .. } => return Err(Error::Unsupported(CONIC)),
            Paint::Image {
                image,
                sampling,
                transform,
            } => {
                self.pixels(image)?;
                Paint::Image {
                    image,
                    sampling,
                    transform: self.transform(from, transform)?,
                }
            }
            Paint::Pattern {
                pattern,
                transform,
                color,
            } => Paint::Pattern {
                pattern: self.pattern(from, pattern)?,
                transform: self.transform(from, transform)?,
                color: match color {
                    Some(color) => Some(self.color(from, color)?),
                    None => None,
                },
            },
        })
    }

    fn pattern(&mut self, from: &ResolvedScene<'_>, pattern: PatternRef) -> Result<PatternRef> {
        if let Some(done) = self.patterns.get(&pattern) {
            return Ok(*done);
        }
        let tiling = from
            .scene()
            .pattern(pattern)
            .ok_or(Error::Unsupported("a pattern the scene does not hold"))?;
        let mut resolver = Resolver::new();
        let params = ResolveParams::new(tiling.rect).without_culling();
        let content = resolver.resolve_pattern(from.scene(), pattern, &params);
        self.builder.push_pattern(&tiling)?;
        for item in content.items() {
            self.item(&content, &item, false)?;
        }
        let done = self.builder.pop_pattern()?;
        self.patterns.insert(pattern, done);
        Ok(done)
    }

    fn pixels(&mut self, image: ImageRef) -> Result<()> {
        if !self.pixels.0.contains_key(&image) {
            let entry = self.images.get(&image).ok_or(Error::MissingImage(image))?;
            let (w, h) = entry.size();
            self.pixels
                .0
                .insert(image, (entry.premultiplied(self.lit)?, w, h));
        }
        Ok(())
    }
}

/// The bounds of points, for measuring glyphs.
#[derive(Debug, Default)]
pub(crate) struct Points(Option<Rect>);

impl Points {
    pub fn add(&mut self, x: f64, y: f64) {
        let at = Point::new(x, y);
        self.0 = Some(match self.0 {
            Some(r) => r.union_point(at),
            None => Rect::new(x, y, x, y),
        });
    }

    pub fn bounds(self) -> Option<Rect> {
        self.0
    }
}
