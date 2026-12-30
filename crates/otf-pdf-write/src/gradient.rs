//! Gradient paints as PDF shading patterns (ISO 32000-2 §8.7.3, §8.7.4.5).
//!
//! The scene's gradients follow 2D-Engine's D-71: stops interpolate as
//! sRGB-encoded values premultiplied by alpha, offsets are clamped into
//! `[0, 1]` and never run backwards, and a radial gradient is a two-point
//! conical one from its focal point (radius 0) to its circle, later circles
//! painting over earlier ones. PDF's axial and radial shadings have the same
//! geometry. What they lack is written around:
//!
//! * **Alpha.** A shading has no alpha. A constant alpha goes in `ca`/`CA`;
//!   one that varies goes in a luminosity soft mask holding the same shading
//!   in `DeviceGray`. Colour interpolated premultiplied is not linear in the
//!   unpremultiplied colour a shading takes when alpha varies, so such a span
//!   is split into short linear pieces.
//! * **Repeat and reflect.** A shading only pads. The ramp is repeated (or
//!   mirrored) over as many periods as it takes to cover the page, by a
//!   stitching function over a wider domain.
//! * **Mixed colour spaces.** One shading has one colour space: RGB, CMYK,
//!   or one spot colour's tints. Stops in different spaces are all drawn
//!   in RGB, converted the way the engine rasterizes them.

use otf_2d_engine_color::{ColorSpace, ProcessColor, linear_to_srgb};
use otf_2d_engine_geom::{Affine, Point, Rect};
use otf_2d_engine_scene::{ColorStop, Extend, Paint, PaintColor, ResolvedScene, SpotRef};
use otf_pdf_syntax::{Dict, Name, Object};

use crate::resources::Separation;
use crate::{Error, Result};

/// Pieces a span between two stops of different alpha is split into.
const ALPHA_PIECES: usize = 8;

/// Most periods a repeating or reflecting gradient is written out for.
const MAX_PERIODS: f64 = 4096.0;

/// How a gradient paint is written.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GradientInk {
    /// Painted as one colour: a gradient with no extent (zero length or
    /// radius), which the engine paints in its last stop's colour.
    Solid(PaintColor),
    /// A shading pattern, and its alpha.
    Pattern {
        /// The `/PatternType 2` dictionary.
        pattern: Dict,
        /// Its separation, if the colour space is a spot colour's.
        separation: Option<Separation>,
        alpha: Alpha,
    },
}

/// A gradient's alpha.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Alpha {
    /// Every stop has this alpha.
    Constant(f32),
    /// The alpha varies: a `DeviceGray` shading of it, in the gradient's
    /// own space, to draw as a luminosity mask.
    Mask(Dict),
}

/// PDF has no shading that sweeps around a point.
pub(crate) const CONIC: &str = "conic gradients";

/// Where a gradient is drawn: what maps its space to the stream's base
/// space and on to the pattern's parent space, and the area it has to
/// cover there.
pub(crate) struct Placement {
    /// The draw's transform: gradient space → scene units.
    pub transform: Affine,
    /// Scene units → the stream's pattern space (the page's default space
    /// in a page, the identity in a form).
    pub base: Affine,
    /// The page in scene units: what a repeating gradient must cover.
    pub page: Rect,
    /// In a luminosity mask, stops are drawn as their luminance: whether
    /// the scene blends in sRGB (D56).
    pub gray: Option<bool>,
}

/// Writes `paint`, a gradient, for drawing at `placement`.
pub(crate) fn gradient(
    resolved: &ResolvedScene<'_>,
    paint: &Paint,
    placement: &Placement,
) -> Result<GradientInk> {
    let (geometry, stops, extend) = match *paint {
        Paint::LinearGradient {
            start,
            end,
            stops,
            extend,
        } => (Geometry::Linear { start, end }, stops, extend),
        Paint::RadialGradient {
            center,
            radius,
            focal,
            stops,
            extend,
        } => (
            Geometry::Radial {
                center,
                radius,
                focal: focal.unwrap_or(center),
            },
            stops,
            extend,
        ),
        Paint::ConicGradient { .. } => return Err(Error::Unsupported(CONIC)),
        _ => return Err(Error::Unsupported("a paint that is not a gradient")),
    };
    let stops: Vec<ColorStop> = resolved
        .stops(stops)
        .map(|stop| match placement.gray {
            Some(srgb) => ColorStop::new(stop.offset, crate::page::luminance(stop.color, srgb)),
            None => stop,
        })
        .collect();
    let Some(last) = stops.last() else {
        return Err(Error::Unsupported("a gradient without stops"));
    };
    if geometry.is_degenerate() {
        return Ok(GradientInk::Solid(last.color));
    }
    let ramp = Ramp::new(resolved, &stops)?;
    let coverage = geometry.coverage(extend, placement)?;

    let colour = ramp.function(Channel::Colour, extend, coverage.periods);
    let shading = |space: Object, function: Object| {
        let mut d = Dict::new();
        d.insert("ShadingType", geometry.shading_type());
        d.insert("ColorSpace", space);
        d.insert("Coords", reals(&coverage.coords));
        d.insert("Domain", reals(&coverage.domain));
        d.insert("Function", function);
        d.insert("Extend", vec![Object::Bool(true), Object::Bool(true)]);
        d
    };
    let mut pattern = Dict::new();
    pattern.insert("PatternType", 2i64);
    pattern.insert("Shading", shading(ramp.space.object(), colour));
    let matrix = (placement.base * placement.transform).as_coefficients();
    pattern.insert("Matrix", reals(&matrix));

    let alpha = match ramp.constant_alpha() {
        Some(a) => Alpha::Constant(a as f32),
        None => Alpha::Mask(shading(
            Object::Name(Name::from("DeviceGray")),
            ramp.function(Channel::Alpha, extend, coverage.periods),
        )),
    };
    let separation = match &ramp.space {
        Space::Spot(separation) => Some(separation.clone()),
        _ => None,
    };
    Ok(GradientInk::Pattern {
        pattern,
        separation,
        alpha,
    })
}

#[derive(Debug, Clone, Copy)]
enum Geometry {
    Linear {
        start: Point,
        end: Point,
    },
    Radial {
        center: Point,
        radius: f64,
        focal: Point,
    },
}

/// The shading's geometry and domain, and the periods its ramp repeats over
/// (`None` to pad).
struct Coverage {
    coords: Vec<f64>,
    domain: [f64; 2],
    periods: Option<(i64, i64)>,
}

impl Geometry {
    /// Whether the engine paints it as its last stop (Shape::Last there).
    fn is_degenerate(self) -> bool {
        match self {
            Geometry::Linear { start, end } => {
                let (vx, vy) = (end.x - start.x, end.y - start.y);
                let length2 = vx * vx + vy * vy;
                !length2.is_finite() || length2 <= 0.0
            }
            Geometry::Radial { radius, .. } => !radius.is_finite() || radius <= 0.0,
        }
    }

    fn shading_type(self) -> i64 {
        match self {
            Geometry::Linear { .. } => 2,
            Geometry::Radial { .. } => 3,
        }
    }

    /// The shading's coordinates for gradient parameters `t0..t1`.
    fn coords(self, t0: f64, t1: f64) -> Vec<f64> {
        match self {
            Geometry::Linear { start, end } => {
                let at = |t: f64| {
                    (
                        start.x + t * (end.x - start.x),
                        start.y + t * (end.y - start.y),
                    )
                };
                let ((x0, y0), (x1, y1)) = (at(t0), at(t1));
                vec![x0, y0, x1, y1]
            }
            Geometry::Radial {
                center,
                radius,
                focal,
            } => {
                let at = |t: f64| {
                    (
                        focal.x + t * (center.x - focal.x),
                        focal.y + t * (center.y - focal.y),
                        t * radius,
                    )
                };
                let ((x0, y0, r0), (x1, y1, r1)) = (at(t0), at(t1));
                vec![x0, y0, r0, x1, y1, r1]
            }
        }
    }

    /// The gradient parameter at `p` (gradient space); `None` where it has
    /// none (outside a conical gradient's cone).
    fn t_at(self, p: Point) -> Option<f64> {
        match self {
            Geometry::Linear { start, end } => {
                let (vx, vy) = (end.x - start.x, end.y - start.y);
                Some(((p.x - start.x) * vx + (p.y - start.y) * vy) / (vx * vx + vy * vy))
            }
            Geometry::Radial {
                center,
                radius,
                focal,
            } => {
                let axis = (center.x - focal.x, center.y - focal.y);
                let a = axis.0 * axis.0 + axis.1 * axis.1 - radius * radius;
                conical_t(p.x - focal.x, p.y - focal.y, axis, a)
            }
        }
    }

    /// What the shading covers: `[0, 1]` padded, or whole periods spanning
    /// the page for a repeating or reflecting gradient.
    fn coverage(self, extend: Extend, placement: &Placement) -> Result<Coverage> {
        if extend == Extend::Pad {
            return Ok(Coverage {
                coords: self.coords(0.0, 1.0),
                domain: [0.0, 1.0],
                periods: None,
            });
        }
        if let Geometry::Radial {
            center,
            radius,
            focal,
        } = self
        {
            let (ax, ay) = (center.x - focal.x, center.y - focal.y);
            if ax * ax + ay * ay >= radius * radius {
                return Err(Error::Unsupported(
                    "a repeating radial gradient whose focal point is not inside its circle",
                ));
            }
        }
        // The gradient parameter is affine (linear) or convex (radial,
        // focal point inside), so its range over the page is reached at the
        // page's corners.
        let inverse = placement
            .transform
            .inverse()
            .ok_or(Error::Unsupported("a gradient under a singular transform"))?;
        let page = placement.page;
        let corners = [
            Point::new(page.x0, page.y0),
            Point::new(page.x1, page.y0),
            Point::new(page.x0, page.y1),
            Point::new(page.x1, page.y1),
        ];
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for corner in corners {
            if let Some(t) = self.t_at(inverse * corner) {
                low = low.min(t);
                high = high.max(t);
            }
        }
        if let Geometry::Radial { .. } = self {
            // Circles start at the focal point; there is nothing before it.
            low = 0.0;
        }
        if !(low.is_finite() && high.is_finite()) {
            return Err(Error::Unsupported("a gradient the page cannot place"));
        }
        let first = low.floor();
        let last = high.ceil().max(first + 1.0);
        // So far from the page that its periods cannot be told apart.
        const FAR: f64 = 4_503_599_627_370_496.0; // 2^52
        if first.abs() > FAR || last.abs() > FAR {
            return Err(Error::Unsupported("a gradient the page cannot place"));
        }
        if last - first > MAX_PERIODS {
            return Err(Error::Unsupported(
                "a gradient repeating more than 4096 times across the page",
            ));
        }
        Ok(Coverage {
            coords: self.coords(first, last),
            domain: [first, last],
            periods: Some((first as i64, last as i64)),
        })
    }
}

/// `t` on the two-point conical gradient for `p − focal`, as the engine
/// computes it: the larger root with a non-negative radius.
fn conical_t(px: f64, py: f64, axis: (f64, f64), a: f64) -> Option<f64> {
    let b = px * axis.0 + py * axis.1;
    let c = px * px + py * py;
    if a == 0.0 {
        if b > 0.0 {
            return Some(c / (2.0 * b));
        }
        return (c == 0.0).then_some(0.0);
    }
    let discriminant = b * b - a * c;
    if discriminant < 0.0 {
        return None;
    }
    let root = discriminant.sqrt();
    let (t0, t1) = ((b + root) / a, (b - root) / a);
    let (high, low) = if t0 > t1 { (t0, t1) } else { (t1, t0) };
    if high >= 0.0 {
        Some(high)
    } else if low >= 0.0 {
        Some(low)
    } else {
        None
    }
}

/// The colour space a ramp's stops are written in.
#[derive(Debug, Clone, PartialEq)]
enum Space {
    Rgb,
    Cmyk,
    Spot(Separation),
}

impl Space {
    fn object(&self) -> Object {
        match self {
            Space::Rgb => Object::Name(Name::from("DeviceRGB")),
            Space::Cmyk => Object::Name(Name::from("DeviceCMYK")),
            Space::Spot(separation) => separation.to_object(),
        }
    }
}

/// A stop, prepared: offset clamped as the engine clamps it, components in
/// the ramp's space (unpremultiplied), and alpha.
#[derive(Debug, Clone, PartialEq)]
struct Stop {
    offset: f64,
    color: Vec<f64>,
    alpha: f64,
}

/// What a function interpolates.
#[derive(Clone, Copy, PartialEq)]
enum Channel {
    Colour,
    Alpha,
}

/// A gradient's stops in one colour space.
struct Ramp {
    space: Space,
    stops: Vec<Stop>,
}

impl Ramp {
    fn new(resolved: &ResolvedScene<'_>, stops: &[ColorStop]) -> Result<Ramp> {
        let first_spot = stops.iter().find_map(|s| match s.color {
            PaintColor::Spot { spot, .. } => Some(spot),
            PaintColor::Process(_) => None,
        });
        let all = |f: &dyn Fn(&PaintColor) -> bool| stops.iter().all(|s| f(&s.color));
        let space = if all(&|c| matches!(c, PaintColor::Process(ProcessColor::Rgb(_)))) {
            Kind::Rgb
        } else if all(&|c| matches!(c, PaintColor::Process(ProcessColor::Cmyk(_)))) {
            Kind::Cmyk
        } else if let Some(spot) = first_spot
            && all(&|c| matches!(c, PaintColor::Spot { spot: s, .. } if *s == spot))
        {
            Kind::Spot(spot)
        } else {
            Kind::Rgb
        };

        let mut floor = 0.0f64;
        let mut prepared = Vec::with_capacity(stops.len());
        for stop in stops {
            let offset = if stop.offset.is_nan() {
                floor
            } else {
                f64::from(stop.offset).clamp(floor, 1.0)
            };
            floor = offset;
            let (color, alpha) = match (space, stop.color) {
                (Kind::Cmyk, PaintColor::Process(ProcessColor::Cmyk(c))) => (
                    [c.c, c.m, c.y, c.k].iter().map(|v| unit(*v)).collect(),
                    unit(c.a),
                ),
                (
                    Kind::Spot(_),
                    PaintColor::Spot {
                        tint, alternate, ..
                    },
                ) => (vec![unit(tint)], unit(process_alpha(alternate))),
                (_, color) => {
                    let [r, g, b, a] = color
                        .to_rgb(None)
                        .convert_to(ColorSpace::Srgb)
                        .to_straight();
                    // Stops interpolate in sRGB-encoded space (D-71); the
                    // scene holds linear light, so encode before writing.
                    let ch = |v: f32| unit(linear_to_srgb(v));
                    (vec![ch(r), ch(g), ch(b)], unit(a))
                }
            };
            prepared.push(Stop {
                offset,
                color,
                alpha,
            });
        }

        let space = match space {
            Kind::Rgb => Space::Rgb,
            Kind::Cmyk => Space::Cmyk,
            Kind::Spot(spot) => {
                let name = resolved
                    .spot_name(spot)
                    .ok_or(Error::Unsupported("a spot colour without a name"))?;
                // The stop with the most ink describes full tint best.
                let strongest = stops
                    .iter()
                    .filter_map(|s| match s.color {
                        PaintColor::Spot {
                            tint, alternate, ..
                        } => Some((tint, alternate)),
                        PaintColor::Process(_) => None,
                    })
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                    .ok_or(Error::Unsupported("a spot gradient without spot stops"))?;
                Space::Spot(separation(name, strongest.0, strongest.1)?)
            }
        };
        Ok(Ramp {
            space,
            stops: prepared,
        })
    }

    /// The alpha every stop shares, if they share one.
    fn constant_alpha(&self) -> Option<f64> {
        let first = self.stops.first()?.alpha;
        self.stops
            .iter()
            .all(|s| (s.alpha - first).abs() < 1e-6)
            .then_some(first)
    }

    /// The ramp over `[0, 1]` as linear pieces `(from, to, start, end)`,
    /// covering it exactly, holding the end stops' values before the first
    /// stop and after the last, with a hard edge where two stops share an
    /// offset.
    fn pieces(&self, channel: Channel) -> Vec<(f64, f64, Vec<f64>, Vec<f64>)> {
        let value = |s: &Stop| match channel {
            Channel::Colour => s.color.clone(),
            Channel::Alpha => vec![s.alpha],
        };
        let mut pieces = Vec::new();
        let (Some(first), Some(last)) = (self.stops.first(), self.stops.last()) else {
            return pieces;
        };
        if first.offset > 0.0 {
            pieces.push((0.0, first.offset, value(first), value(first)));
        }
        for pair in self.stops.windows(2) {
            let [from, to] = pair else { continue };
            if to.offset <= from.offset {
                continue;
            }
            if channel == Channel::Alpha || (from.alpha - to.alpha).abs() < 1e-6 {
                pieces.push((from.offset, to.offset, value(from), value(to)));
                continue;
            }
            // Premultiplied interpolation, unpremultiplied: rational in the
            // position, so written as short linear pieces. Where one end is
            // transparent the colour is the other end's throughout.
            let colour_at = |f: f64| -> Vec<f64> {
                let (wa, wb) = (from.alpha * (1.0 - f), to.alpha * f);
                let total = wa + wb;
                if total <= 0.0 {
                    return if from.alpha > 0.0 {
                        from.color.clone()
                    } else {
                        to.color.clone()
                    };
                }
                from.color
                    .iter()
                    .zip(&to.color)
                    .map(|(a, b)| (a * wa + b * wb) / total)
                    .collect()
            };
            let span = to.offset - from.offset;
            for i in 0..ALPHA_PIECES {
                let (f0, f1) = (
                    i as f64 / ALPHA_PIECES as f64,
                    (i + 1) as f64 / ALPHA_PIECES as f64,
                );
                // Sampled just inside a transparent end, where the colour is
                // the limit, not undefined.
                let inside = |f: f64| f.clamp(1e-9, 1.0 - 1e-9);
                pieces.push((
                    from.offset + f0 * span,
                    from.offset + f1 * span,
                    colour_at(inside(f0)),
                    colour_at(inside(f1)),
                ));
            }
        }
        if last.offset < 1.0 {
            pieces.push((last.offset, 1.0, value(last), value(last)));
        }
        if pieces.is_empty() {
            // Every stop at 0 or at 1, none between: one colour throughout.
            pieces.push((0.0, 1.0, value(last), value(last)));
        }
        pieces
    }

    /// The function for `channel`: the ramp over `[0, 1]`, or repeated or
    /// mirrored over `periods`.
    fn function(&self, channel: Channel, extend: Extend, periods: Option<(i64, i64)>) -> Object {
        let ramp = stitch(self.pieces(channel));
        let Some((first, last)) = periods else {
            return ramp;
        };
        let count = usize::try_from(last - first).unwrap_or(0);
        let mut encode = Vec::with_capacity(count * 2);
        for period in first..last {
            let mirrored = extend == Extend::Reflect && period.rem_euclid(2) == 1;
            encode.extend(if mirrored { [1.0, 0.0] } else { [0.0, 1.0] });
        }
        let bounds: Vec<f64> = (first + 1..last).map(|p| p as f64).collect();
        let mut d = Dict::new();
        d.insert("FunctionType", 3i64);
        d.insert("Domain", reals(&[first as f64, last as f64]));
        d.insert("Functions", vec![ramp; count]);
        d.insert("Bounds", reals(&bounds));
        d.insert("Encode", reals(&encode));
        Object::Dict(d)
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Rgb,
    Cmyk,
    Spot(SpotRef),
}

/// Linear pieces covering `[0, 1]` as one function: a type 2 for one piece,
/// otherwise a type 3 stitching them.
fn stitch(pieces: Vec<(f64, f64, Vec<f64>, Vec<f64>)>) -> Object {
    let linear = |c0: Vec<f64>, c1: Vec<f64>| {
        let mut d = Dict::new();
        d.insert("FunctionType", 2i64);
        d.insert("Domain", reals(&[0.0, 1.0]));
        d.insert("C0", reals(&c0));
        d.insert("C1", reals(&c1));
        d.insert("N", 1i64);
        Object::Dict(d)
    };
    if let [(_, _, c0, c1)] = pieces.as_slice() {
        return linear(c0.clone(), c1.clone());
    }
    let bounds: Vec<f64> = pieces.iter().skip(1).map(|p| p.0).collect();
    let encode: Vec<f64> = pieces.iter().flat_map(|_| [0.0, 1.0]).collect();
    let functions: Vec<Object> = pieces
        .into_iter()
        .map(|(_, _, c0, c1)| linear(c0, c1))
        .collect();
    let mut d = Dict::new();
    d.insert("FunctionType", 3i64);
    d.insert("Domain", reals(&[0.0, 1.0]));
    d.insert("Functions", functions);
    d.insert("Bounds", reals(&bounds));
    d.insert("Encode", reals(&encode));
    Object::Dict(d)
}

/// The `/Separation` for spot colour `name`, from the alternate the scene
/// gives at `tint`: its tint transform runs linearly from no ink to that
/// alternate scaled up to full tint.
pub(crate) fn separation(name: &str, tint: f32, alternate: ProcessColor) -> Result<Separation> {
    let tint = if tint.is_nan() {
        0.0
    } else {
        tint.clamp(0.0, 1.0)
    };
    let full = |none: f32, at: f32| {
        if tint > 0.0 {
            (none + (at - none) / tint).clamp(0.0, 1.0)
        } else {
            none
        }
    };
    let full: Vec<f32> = match alternate {
        ProcessColor::Cmyk(c) => [c.c, c.m, c.y, c.k].iter().map(|v| full(0.0, *v)).collect(),
        ProcessColor::Rgb(color) => {
            let [r, g, b, _] = color.convert_to(ColorSpace::Srgb).to_straight();
            [r, g, b]
                .iter()
                .map(|v| full(1.0, linear_to_srgb(*v)))
                .collect()
        }
    };
    Ok(Separation {
        name: name.to_owned(),
        full,
    })
}

fn process_alpha(color: ProcessColor) -> f32 {
    match color {
        ProcessColor::Cmyk(c) => c.a,
        ProcessColor::Rgb(c) => c.to_straight()[3],
    }
}

/// A component clamped into `[0, 1]`, NaN as 0.
fn unit(v: f32) -> f64 {
    if v.is_nan() {
        0.0
    } else {
        f64::from(v.clamp(0.0, 1.0))
    }
}

fn reals(values: &[f64]) -> Object {
    Object::Array(values.iter().map(|v| Object::Real(*v)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(offset: f64, color: &[f64], alpha: f64) -> Stop {
        Stop {
            offset,
            color: color.to_vec(),
            alpha,
        }
    }

    fn ramp(stops: Vec<Stop>) -> Ramp {
        Ramp {
            space: Space::Rgb,
            stops,
        }
    }

    #[test]
    fn pieces_cover_the_unit_interval_with_held_ends() {
        let r = ramp(vec![
            stop(0.25, &[1.0, 0.0, 0.0], 1.0),
            stop(0.75, &[0.0, 0.0, 1.0], 1.0),
        ]);
        let pieces = r.pieces(Channel::Colour);
        let spans: Vec<(f64, f64)> = pieces.iter().map(|p| (p.0, p.1)).collect();
        assert_eq!(spans, [(0.0, 0.25), (0.25, 0.75), (0.75, 1.0)]);
        assert_eq!(pieces[0].2, pieces[0].3);
        assert_eq!(pieces[2].3, vec![0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_shared_offset_is_a_hard_edge() {
        let r = ramp(vec![
            stop(0.0, &[1.0, 0.0, 0.0], 1.0),
            stop(0.5, &[1.0, 0.0, 0.0], 1.0),
            stop(0.5, &[0.0, 1.0, 0.0], 1.0),
            stop(1.0, &[0.0, 1.0, 0.0], 1.0),
        ]);
        let spans: Vec<(f64, f64)> = r
            .pieces(Channel::Colour)
            .iter()
            .map(|p| (p.0, p.1))
            .collect();
        assert_eq!(spans, [(0.0, 0.5), (0.5, 1.0)]);
    }

    #[test]
    fn stops_all_at_one_offset_paint_one_colour() {
        let r = ramp(vec![
            stop(0.0, &[1.0, 0.0, 0.0], 1.0),
            stop(0.0, &[0.0, 1.0, 0.0], 1.0),
        ]);
        let pieces = r.pieces(Channel::Colour);
        assert_eq!(pieces.len(), 1);
        assert_eq!((pieces[0].0, pieces[0].1), (0.0, 1.0));
        assert_eq!(pieces[0].2, vec![0.0, 1.0, 0.0]);
    }

    #[test]
    fn fading_to_transparent_keeps_its_colour() {
        // Premultiplied: red fading out stays red, with no grey fringe.
        let r = ramp(vec![
            stop(0.0, &[1.0, 0.0, 0.0], 1.0),
            stop(1.0, &[0.0, 0.0, 0.0], 0.0),
        ]);
        let pieces = r.pieces(Channel::Colour);
        assert_eq!(pieces.len(), ALPHA_PIECES);
        for (_, _, c0, c1) in &pieces {
            assert!(
                (c0[0] - 1.0).abs() < 1e-6 && (c1[0] - 1.0).abs() < 1e-6,
                "{c0:?} {c1:?}"
            );
        }
        assert_eq!(r.constant_alpha(), None);
        let alpha = r.pieces(Channel::Alpha);
        assert_eq!(alpha, vec![(0.0, 1.0, vec![1.0], vec![0.0])]);
    }

    #[test]
    fn premultiplied_midpoint() {
        // White at alpha 1 to black at alpha 0.5: at the middle the
        // premultiplied mix is (0.5 + 0) / (0.5 + 0.25) = 2/3.
        let r = ramp(vec![stop(0.0, &[1.0; 3], 1.0), stop(1.0, &[0.0; 3], 0.5)]);
        let pieces = r.pieces(Channel::Colour);
        let middle = &pieces[ALPHA_PIECES / 2];
        assert!((middle.2[0] - 2.0 / 3.0).abs() < 1e-6, "{:?}", middle.2);
    }

    #[test]
    fn repeat_and_reflect_encode_each_period() {
        let r = ramp(vec![stop(0.0, &[0.0], 1.0), stop(1.0, &[1.0], 1.0)]);
        let encode = |extend| {
            let Object::Dict(d) = r.function(Channel::Colour, extend, Some((-1, 2))) else {
                panic!("not a dict");
            };
            assert_eq!(d.get(b"Bounds"), Some(&reals(&[0.0, 1.0])));
            d.get(b"Encode").cloned()
        };
        assert_eq!(
            encode(Extend::Repeat),
            Some(reals(&[0.0, 1.0, 0.0, 1.0, 0.0, 1.0]))
        );
        // Period -1 is odd: mirrored.
        assert_eq!(
            encode(Extend::Reflect),
            Some(reals(&[1.0, 0.0, 0.0, 1.0, 1.0, 0.0]))
        );
    }

    #[test]
    fn conical_t_matches_the_circles() {
        // Centred: t is distance over radius.
        let t = conical_t(3.0, 4.0, (0.0, 0.0), -100.0).unwrap();
        assert!((t - 0.5).abs() < 1e-12);
        // Focal point at the origin, circle of radius 10 about (5, 0): the
        // far side of the circle, (15, 0), is t = 1.
        let t = conical_t(15.0, 0.0, (5.0, 0.0), 25.0 - 100.0).unwrap();
        assert!((t - 1.0).abs() < 1e-12);
    }

    #[test]
    fn repeating_coverage_spans_the_page() {
        let g = Geometry::Linear {
            start: Point::new(0.0, 0.0),
            end: Point::new(10.0, 0.0),
        };
        let placement = Placement {
            transform: Affine::IDENTITY,
            base: Affine::IDENTITY,
            page: Rect::new(-5.0, 0.0, 95.0, 50.0),
            gray: None,
        };
        let c = g.coverage(Extend::Repeat, &placement).unwrap();
        assert_eq!(c.domain, [-1.0, 10.0]);
        assert_eq!(c.coords, vec![-10.0, 0.0, 100.0, 0.0]);
        // A tiny period over a large page is refused rather than cut short.
        let tiny = Geometry::Linear {
            start: Point::new(0.0, 0.0),
            end: Point::new(0.001, 0.0),
        };
        assert!(tiny.coverage(Extend::Repeat, &placement).is_err());
        // So is one so far away that its periods are beyond counting.
        for x in [1e20, -1e300] {
            let far = Placement {
                transform: Affine::translate(otf_2d_engine_geom::Vec2::new(x, 0.0)),
                ..placement
            };
            assert!(g.coverage(Extend::Repeat, &far).is_err());
        }
        // Padding needs no coverage.
        let c = g.coverage(Extend::Pad, &placement).unwrap();
        assert_eq!(c.domain, [0.0, 1.0]);
        assert_eq!(c.periods, None);
    }

    #[test]
    fn repeating_radial_needs_its_focal_point_inside() {
        let placement = Placement {
            transform: Affine::IDENTITY,
            base: Affine::IDENTITY,
            page: Rect::new(0.0, 0.0, 100.0, 100.0),
            gray: None,
        };
        let outside = Geometry::Radial {
            center: Point::new(50.0, 50.0),
            radius: 10.0,
            focal: Point::new(0.0, 0.0),
        };
        assert!(outside.coverage(Extend::Reflect, &placement).is_err());
        let centred = Geometry::Radial {
            center: Point::new(50.0, 50.0),
            radius: 10.0,
            focal: Point::new(50.0, 50.0),
        };
        let c = centred.coverage(Extend::Repeat, &placement).unwrap();
        // The far corner is 50·√2 ≈ 70.7 away: 8 periods of 10.
        assert_eq!(c.domain, [0.0, 8.0]);
        assert_eq!(c.coords, vec![50.0, 50.0, 0.0, 50.0, 50.0, 80.0]);
    }

    #[test]
    fn spot_separation_scales_the_alternate_to_full_tint() {
        let s = separation(
            "Gold",
            0.5,
            ProcessColor::Cmyk(otf_2d_engine_color::Cmyk::new(0.0, 0.1, 0.4, 0.05)),
        )
        .unwrap();
        let expected = [0.0, 0.2, 0.8, 0.1];
        for (v, e) in s.full.iter().zip(expected) {
            assert!((v - e).abs() < 1e-6);
        }
    }
}
