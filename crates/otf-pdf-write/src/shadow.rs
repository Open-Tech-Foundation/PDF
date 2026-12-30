//! Box shadows (2D-Engine D-99, DECISIONS.md D49), as Chrome prints them:
//! the shadow's density as an image, used as a soft mask, with the shadow's
//! colour filled under it and clipped by the box's vector path.
//!
//! The mask is `otf_2d_engine_raster::shadow_mask`, the function the CPU
//! renderer evaluates, rendered at the writer's resolution at the page's
//! scale. A mask over the writer's pixel limit is an error, checked before
//! anything of the page is written.

use std::collections::{BTreeMap, HashSet};

use otf_2d_engine_geom::{Affine, CornerRadii, PathBuilder, Rect};
use otf_2d_engine_scene::{
    BoxShadow, DrawItem, ImageRef, Paint, PatternRef, ResolveParams, ResolvedScene, Resolver,
};

use crate::fonts::Fonts;
use crate::images::ImageEntry;
use crate::{Error, Result, cast};

/// Resolution 150 DPI: what a shadow's mask is rendered at unless the
/// writer is told otherwise.
pub const DEFAULT_SHADOW_RESOLUTION: f64 = 150.0;

/// The most pixels one shadow's mask may have unless the writer is told
/// otherwise: 2²⁴, a 4096 × 4096 mask, 16 MiB of samples.
pub const DEFAULT_MAX_MASK_PIXELS: u64 = 1 << 24;

/// How shadows are rasterized.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ShadowOptions {
    /// Mask pixels per inch on the page.
    pub dpi: f64,
    /// The most pixels one mask may have.
    pub max_pixels: u64,
}

impl Default for ShadowOptions {
    fn default() -> Self {
        Self {
            dpi: DEFAULT_SHADOW_RESOLUTION,
            max_pixels: DEFAULT_MAX_MASK_PIXELS,
        }
    }
}

impl ShadowOptions {
    /// Mask pixels per local unit of a shadow drawn under `transform` on a
    /// page of `points_per_unit`: the resolution along the transform's
    /// longer axis, so no direction is drawn coarser than asked. `None`
    /// when the transform collapses the shadow, which then shows nothing.
    pub fn scale(&self, transform: Affine, points_per_unit: f64) -> Option<f64> {
        let scale = self.dpi / 72.0 * points_per_unit * transform.max_scale();
        (scale.is_finite() && scale > 0.0 && transform.determinant() != 0.0).then_some(scale)
    }
}

impl ShadowOptions {
    /// Refuses a mask of `pixels` pixels if it is over the limit.
    pub fn check(&self, pixels: u64) -> Result<()> {
        if pixels > self.max_pixels {
            return Err(Error::ShadowTooLarge {
                pixels,
                limit: self.max_pixels,
            });
        }
        Ok(())
    }
}

/// How far a cubic's handles reach along a quarter of a circle of radius 1.
const ARC_HANDLE: f64 = 0.552_284_749_830_793_4;

/// Adds a rectangle whose corners may be elliptical, clamped as CSS clamps
/// them. `PathBuilder::rounded_rect` takes circular ones only; for those
/// this is the same path.
pub(crate) fn rounded_rect(path: &mut PathBuilder, rect: Rect, radii: CornerRadii) {
    let r = rect.normalized();
    let radii = radii.clamped_to(r);
    if radii == CornerRadii::ZERO {
        path.rect(r);
        return;
    }
    let k = ARC_HANDLE;
    let (x0, y0, x1, y1) = (r.x0, r.y0, r.x1, r.y1);
    let (tl, tr) = (radii.top_left, radii.top_right);
    let (br, bl) = (radii.bottom_right, radii.bottom_left);
    path.move_to((x0 + tl.x, y0));
    path.line_to((x1 - tr.x, y0));
    if tr.x > 0.0 {
        path.curve_to(
            ((x1 - tr.x + k * tr.x).min(x1), y0),
            (x1, (y0 + tr.y - k * tr.y).max(y0)),
            (x1, y0 + tr.y),
        );
    }
    path.line_to((x1, y1 - br.y));
    if br.x > 0.0 {
        path.curve_to(
            (x1, (y1 - br.y + k * br.y).min(y1)),
            ((x1 - br.x + k * br.x).min(x1), y1),
            (x1 - br.x, y1),
        );
    }
    path.line_to((x0 + bl.x, y1));
    if bl.x > 0.0 {
        path.curve_to(
            ((x0 + bl.x - k * bl.x).max(x0), y1),
            (x0, (y1 - bl.y + k * bl.y).min(y1)),
            (x0, y1 - bl.y),
        );
    }
    path.line_to((x0, y0 + tl.y));
    if tl.x > 0.0 {
        path.curve_to(
            (x0, (y0 + tl.y - k * tl.y).max(y0)),
            ((x0 + tl.x - k * tl.x).max(x0), y0),
            (x0 + tl.x, y0),
        );
    }
    path.close();
}

/// How many pixels `shadow`'s mask has at `scale`, as `shadow_mask`
/// sizes it; `None` when the shadow is invalid or the scale is not.
pub(crate) fn mask_pixels(shadow: &BoxShadow, scale: f64) -> Option<u64> {
    if !shadow.is_valid() {
        return None;
    }
    let sigma = shadow.render_sigma(Affine::scale(scale))?;
    let extent = shadow.extent(sigma);
    let width = (extent.width() * scale).ceil().max(0.0);
    let height = (extent.height() * scale).ceil().max(0.0);
    let pixels = width * height;
    // Saturates: anything past u64 is over every limit.
    pixels.is_finite().then_some(pixels as u64)
}

/// Checks that every shadow of a scene fits the pixel limit, before the page
/// is written: boxes', layers', and those in patterns.
pub(crate) struct Check<'a> {
    pub options: &'a ShadowOptions,
    pub fonts: &'a Fonts,
    pub images: &'a BTreeMap<ImageRef, ImageEntry>,
    /// Patterns checked, each at a scale.
    seen: HashSet<(PatternRef, u64)>,
}

impl<'a> Check<'a> {
    pub fn new(
        options: &'a ShadowOptions,
        fonts: &'a Fonts,
        images: &'a BTreeMap<ImageRef, ImageEntry>,
    ) -> Self {
        Self {
            options,
            fonts,
            images,
            seen: HashSet::new(),
        }
    }

    /// Checks `resolved`, drawn at `points_per_unit`.
    pub fn scene(&mut self, resolved: &ResolvedScene<'_>, points_per_unit: f64) -> Result<()> {
        let items: Vec<DrawItem<'_>> = resolved.items().collect();
        for (at, item) in items.iter().enumerate() {
            match item {
                DrawItem::Shadow {
                    shadow, transform, ..
                } => {
                    if let Some(scale) = self.options.scale(*transform, points_per_unit) {
                        self.options
                            .check(mask_pixels(shadow, scale).unwrap_or(u64::MAX))?;
                    }
                }
                DrawItem::BeginLayer { shadows, .. } => {
                    let Some(scale) = self.options.scale(Affine::IDENTITY, points_per_unit) else {
                        continue;
                    };
                    for shadow in shadows.iter() {
                        let window = cast::window(
                            resolved,
                            &items,
                            at,
                            &shadow,
                            scale,
                            self.fonts,
                            self.images,
                        );
                        self.options.check(window.map_or(0, |w| w.pixels()))?;
                    }
                }
                DrawItem::Fill {
                    paint, transform, ..
                }
                | DrawItem::Stroke {
                    paint, transform, ..
                } => self.paint(resolved, paint, *transform, points_per_unit)?,
                DrawItem::Glyphs {
                    run,
                    paint,
                    transform,
                    ..
                } => {
                    self.paint(resolved, paint, *transform, points_per_unit)?;
                    if let Some((_, paint)) = run.stroke() {
                        self.paint(resolved, &paint, *transform, points_per_unit)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn paint(
        &mut self,
        resolved: &ResolvedScene<'_>,
        paint: &Paint,
        transform: Affine,
        points_per_unit: f64,
    ) -> Result<()> {
        let Paint::Pattern {
            pattern,
            transform: placement,
            ..
        } = paint
        else {
            return Ok(());
        };
        let scale = points_per_unit * (transform * resolved.transform(*placement)).max_scale();
        let Some(tiling) = resolved.scene().pattern(*pattern) else {
            return Ok(());
        };
        if !self.seen.insert((*pattern, scale.to_bits())) {
            return Ok(());
        }
        let mut resolver = Resolver::new();
        let params = ResolveParams::new(tiling.rect).without_culling();
        let cell = resolver.resolve_pattern(resolved.scene(), *pattern, &params);
        self.scene(&cell, scale)
    }
}

#[cfg(test)]
mod tests {
    use otf_2d_engine_geom::{Path, RectRadii, Vec2};

    use super::*;

    fn card(blur: f64) -> BoxShadow {
        BoxShadow {
            blur,
            ..BoxShadow::new(Rect::new(0.0, 0.0, 100.0, 50.0), RectRadii::uniform(8.0))
        }
    }

    #[test]
    fn the_count_is_the_mask_shadow_mask_makes() {
        for (blur, scale) in [(0.0, 1.0), (6.0, 2.083), (50.0, 0.37), (3.0, 4.0)] {
            let shadow = card(blur);
            let mask = otf_2d_engine_raster::shadow_mask(&shadow, scale, usize::MAX)
                .unwrap_or_else(|| panic!("no mask for blur {blur} at {scale}"));
            assert_eq!(
                mask_pixels(&shadow, scale),
                Some(u64::from(mask.width) * u64::from(mask.height)),
                "blur {blur} at {scale}"
            );
        }
    }

    #[test]
    fn the_scale_follows_the_resolution_the_page_and_the_transform() {
        let options = ShadowOptions::default();
        // A point page at 150 DPI: 150/72 pixels per point.
        let s = options.scale(Affine::IDENTITY, 1.0).unwrap_or(0.0);
        assert!((s - 150.0 / 72.0).abs() < 1e-12);
        // Millimetres, scaled 2 along one axis: the longer axis counts.
        let mm = 72.0 / 25.4;
        let s = options
            .scale(Affine::scale_non_uniform(2.0, 0.5), mm)
            .unwrap_or(0.0);
        assert!((s - 150.0 / 25.4 * 2.0).abs() < 1e-9);
        // A transform that collapses the shadow draws nothing.
        assert_eq!(
            options.scale(Affine::scale_non_uniform(1.0, 0.0), 1.0),
            None
        );
    }

    /// With circular corners it is the engine's path, to the bit, and with
    /// others it stays in the rectangle and meets its sides at the radii.
    #[test]
    fn rounded_rectangles() {
        let rect = Rect::new(3.0, 5.0, 103.7, 45.1);
        for radii in [
            RectRadii::uniform(0.0),
            RectRadii::uniform(8.0),
            RectRadii::uniform(500.0),
            RectRadii::new(1.0, 0.0, 30.0, 7.5),
        ] {
            let mut ours = Path::builder();
            rounded_rect(&mut ours, rect, radii.into());
            let mut engines = Path::builder();
            engines.rounded_rect(rect, radii);
            let (ours, engines) = (ours.finish(), engines.finish());
            assert_eq!(ours.points(), engines.points(), "{radii:?}");
            assert_eq!(ours.verbs(), engines.verbs(), "{radii:?}");
        }
        // `border-radius: 50%`: an ellipse, through the middle of each side.
        let mut path = Path::builder();
        let half = Vec2::new(rect.width() / 2.0, rect.height() / 2.0);
        rounded_rect(&mut path, rect, CornerRadii::uniform(half));
        let path = path.finish();
        for p in path.points() {
            assert!(p.x >= rect.x0 && p.x <= rect.x1 && p.y >= rect.y0 && p.y <= rect.y1);
        }
        assert_eq!(path.points()[0].x, rect.x0 + half.x);
    }
}
