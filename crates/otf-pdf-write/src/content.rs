//! Building content streams as operations, written out by
//! `otf_pdf_content::write_content` once the document is finished.

use std::collections::BTreeMap;

use otf_2d_engine_geom::{Affine, PathEl, Point};
use otf_pdf_content::Operation;
use otf_pdf_syntax::{Object, PdfString};

/// One content stream under construction.
#[derive(Debug, Default)]
pub(crate) struct Content {
    pub ops: Vec<Operation>,
    /// `TJ` operations whose strings hold original glyph IDs of a face, two
    /// bytes each, to renumber once the face is subset.
    glyph_ops: Vec<(usize, usize)>,
    /// The number of this stream on its page, and of its next marked
    /// content (D53).
    pub stream: usize,
    pub next_mcid: u32,
}

/// A real number operand.
pub(crate) fn num(v: f64) -> Object {
    Object::Real(v)
}

impl Content {
    /// An empty stream, number `stream` of its page.
    pub fn numbered(stream: usize) -> Content {
        Content {
            stream,
            ..Content::default()
        }
    }

    /// How deep `q` nests.
    pub fn nesting(&self) -> usize {
        let (mut depth, mut most) = (0usize, 0);
        for op in &self.ops {
            match op.operator.as_slice() {
                b"q" => depth += 1,
                b"Q" => depth = depth.saturating_sub(1),
                _ => {}
            }
            most = most.max(depth);
        }
        most
    }

    /// Appends `operator` with `operands`.
    pub fn op(&mut self, operator: &[u8], operands: Vec<Object>) {
        self.ops.push(Operation {
            operator: operator.to_vec(),
            operands,
        });
    }

    /// Appends an operator whose operands are all numbers.
    pub fn nums(&mut self, operator: &[u8], values: &[f64]) {
        self.op(operator, values.iter().map(|v| num(*v)).collect());
    }

    /// Appends the operations of `other`.
    pub fn append(&mut self, other: Content) {
        let at = self.ops.len();
        self.glyph_ops
            .extend(other.glyph_ops.iter().map(|(i, face)| (i + at, *face)));
        self.ops.extend(other.ops);
    }

    /// Whether the two draw the same: the same operations, with the same
    /// faces' glyphs.
    pub fn draws_as(&self, other: &Content) -> bool {
        self.glyph_ops == other.glyph_ops && self.ops == other.ops
    }

    /// `cm` with `transform`.
    pub fn concat(&mut self, transform: Affine) {
        self.nums(b"cm", &transform.as_coefficients());
    }

    /// A `TJ` whose strings are glyph IDs of `font`, to be renumbered.
    pub fn glyphs(&mut self, face: usize, array: Vec<Object>) {
        self.glyph_ops.push((self.ops.len(), face));
        self.op(b"TJ", vec![Object::Array(array)]);
    }

    /// Path construction operators for `elements`, each point mapped
    /// through `transform`. Quadratic segments become cubic ones, which is
    /// all PDF has.
    pub fn path(&mut self, elements: impl Iterator<Item = PathEl>, transform: Affine) {
        let map = |p: Point| transform * p;
        let mut current = Point::new(0.0, 0.0);
        let mut start = current;
        for el in elements {
            match el {
                PathEl::MoveTo(p) => {
                    current = p;
                    start = p;
                    let q = map(p);
                    self.nums(b"m", &[q.x, q.y]);
                }
                PathEl::LineTo(p) => {
                    current = p;
                    let q = map(p);
                    self.nums(b"l", &[q.x, q.y]);
                }
                PathEl::QuadTo(c, p) => {
                    let c1 = lerp(current, c, 2.0 / 3.0);
                    let c2 = lerp(p, c, 2.0 / 3.0);
                    current = p;
                    let (c1, c2, q) = (map(c1), map(c2), map(p));
                    self.nums(b"c", &[c1.x, c1.y, c2.x, c2.y, q.x, q.y]);
                }
                PathEl::CurveTo(c1, c2, p) => {
                    current = p;
                    let (c1, c2, q) = (map(c1), map(c2), map(p));
                    self.nums(b"c", &[c1.x, c1.y, c2.x, c2.y, q.x, q.y]);
                }
                PathEl::ClosePath => {
                    current = start;
                    self.op(b"h", Vec::new());
                }
            }
        }
    }

    /// Replaces the original glyph IDs of `font` in its `TJ` strings with
    /// the subset's, through `map` (old → new; a glyph not in it becomes
    /// `.notdef`).
    pub fn renumber_glyphs(&mut self, face: usize, map: &BTreeMap<u16, u16>) {
        for (index, _) in self.glyph_ops.iter().filter(|(_, f)| *f == face) {
            let Some(op) = self.ops.get_mut(*index) else {
                continue;
            };
            for operand in &mut op.operands {
                let Object::Array(items) = operand else {
                    continue;
                };
                for item in items {
                    if let Object::String(s) = item {
                        *s = PdfString::hex(renumber(&s.bytes, map));
                    }
                }
            }
        }
    }
}

fn renumber(bytes: &[u8], map: &BTreeMap<u16, u16>) -> Vec<u8> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|pair| {
            let old = u16::from_be_bytes(*pair);
            map.get(&old).copied().unwrap_or(0).to_be_bytes()
        })
        .collect()
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operators(c: &Content) -> Vec<String> {
        c.ops
            .iter()
            .map(|op| String::from_utf8_lossy(&op.operator).into_owned())
            .collect()
    }

    #[test]
    fn quads_become_cubics() {
        let mut c = Content::default();
        let els = [
            PathEl::MoveTo(Point::new(0.0, 0.0)),
            PathEl::QuadTo(Point::new(3.0, 3.0), Point::new(6.0, 0.0)),
            PathEl::ClosePath,
        ];
        c.path(els.into_iter(), Affine::IDENTITY);
        assert_eq!(operators(&c), ["m", "c", "h"]);
        let reals: Vec<f64> = c.ops[1]
            .operands
            .iter()
            .map(|o| match o {
                Object::Real(v) => *v,
                _ => f64::NAN,
            })
            .collect();
        assert_eq!(reals, [2.0, 2.0, 4.0, 2.0, 6.0, 0.0]);
    }

    #[test]
    fn path_points_are_transformed() {
        let mut c = Content::default();
        c.path(
            [PathEl::MoveTo(Point::new(1.0, 2.0))].into_iter(),
            Affine::scale(10.0),
        );
        assert_eq!(c.ops[0].operands, [num(10.0), num(20.0)]);
    }

    #[test]
    fn renumbers_only_its_font() {
        let mut c = Content::default();
        let s = |b: &[u8]| Object::String(PdfString::hex(b.to_vec()));
        c.glyphs(0, vec![s(&[0, 5, 0, 9]), num(-20.0), s(&[0, 7])]);
        c.glyphs(1, vec![s(&[0, 5])]);
        let map = BTreeMap::from([(5, 1), (9, 2)]);
        c.renumber_glyphs(0, &map);
        let Object::Array(first) = &c.ops[0].operands[0] else {
            panic!("not an array");
        };
        assert_eq!(first[0], s(&[0, 1, 0, 2]));
        assert_eq!(first[1], num(-20.0));
        // Not in the map: .notdef.
        assert_eq!(first[2], s(&[0, 0]));
        let Object::Array(second) = &c.ops[1].operands[0] else {
            panic!("not an array");
        };
        assert_eq!(second[0], s(&[0, 5]));
    }
}
