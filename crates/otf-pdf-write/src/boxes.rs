//! Page boxes besides the media box (ISO 32000-2 §14.11.2): where a viewer
//! crops the page, how far printing bleeds, where the finished piece is
//! trimmed, and where its meaningful content lies. Given in the page's
//! scene units, as it was drawn (origin top-left, y down), like links.

use otf_2d_engine_geom::Rect;
use otf_pdf_syntax::{Dict, Object};

use crate::links::PageSpace;
use crate::{Error, Result};

/// A page's crop, bleed, trim and art boxes, each optional, in the page's
/// scene units. Each must lie inside the page, and inside the larger boxes
/// that are given: trim and art inside bleed, all of them inside crop.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub struct PageBoxes {
    /// What a viewer shows and prints (`/CropBox`).
    pub crop: Option<Rect>,
    /// How far printed content runs past the trim, to be cut off
    /// (`/BleedBox`).
    pub bleed: Option<Rect>,
    /// The finished piece's edges after trimming (`/TrimBox`).
    pub trim: Option<Rect>,
    /// The meaningful content, for placing the page elsewhere (`/ArtBox`).
    pub art: Option<Rect>,
}

impl PageBoxes {
    /// No boxes: the page is its media box.
    pub fn new() -> Self {
        Self::default()
    }

    /// A printed piece trimmed to `trim`, with `bleed` scene units of bleed
    /// around it: the trim and bleed boxes. The page must be large enough
    /// to hold the bleed.
    pub fn for_print(trim: Rect, bleed: f64) -> Self {
        let trim = trim.normalized();
        Self {
            bleed: Some(Rect::new(
                trim.x0 - bleed,
                trim.y0 - bleed,
                trim.x1 + bleed,
                trim.y1 + bleed,
            )),
            trim: Some(trim),
            ..Self::default()
        }
    }

    /// With `/CropBox` set to `crop`.
    pub fn crop(mut self, crop: Rect) -> Self {
        self.crop = Some(crop);
        self
    }

    /// With `/BleedBox` set to `bleed`.
    pub fn bleed(mut self, bleed: Rect) -> Self {
        self.bleed = Some(bleed);
        self
    }

    /// With `/TrimBox` set to `trim`.
    pub fn trim(mut self, trim: Rect) -> Self {
        self.trim = Some(trim);
        self
    }

    /// With `/ArtBox` set to `art`.
    pub fn art(mut self, art: Rect) -> Self {
        self.art = Some(art);
        self
    }

    /// Checks the boxes against a page of `width` × `height` scene units.
    pub(crate) fn check(&self, width: f64, height: f64) -> Result<()> {
        let page = Rect::new(0.0, 0.0, width, height);
        let boxes = [
            ("crop", self.crop),
            ("bleed", self.bleed),
            ("trim", self.trim),
            ("art", self.art),
        ];
        for (name, b) in boxes {
            let Some(b) = b else { continue };
            let finite = [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite());
            let b = b.normalized();
            if !finite || b.x0 == b.x1 || b.y0 == b.y1 {
                return Err(Error::InvalidPageBox(name, "is not finite or is empty"));
            }
            if !inside(b, page) {
                return Err(Error::InvalidPageBox(name, "reaches past the page"));
            }
        }
        // The nesting print workflows rely on.
        let within = |inner: Option<Rect>, outer: Option<Rect>| match (inner, outer) {
            (Some(i), Some(o)) => inside(i.normalized(), o.normalized()),
            _ => true,
        };
        for (name, b) in [
            ("bleed", self.bleed),
            ("trim", self.trim),
            ("art", self.art),
        ] {
            if !within(b, self.crop) {
                return Err(Error::InvalidPageBox(name, "reaches past the crop box"));
            }
        }
        for (name, b) in [("trim", self.trim), ("art", self.art)] {
            if !within(b, self.bleed) {
                return Err(Error::InvalidPageBox(name, "reaches past the bleed box"));
            }
        }
        Ok(())
    }

    /// Adds the boxes given to a page dictionary, in PDF space.
    pub(crate) fn write(&self, dict: &mut Dict, space: PageSpace) {
        for (key, b) in [
            ("CropBox", self.crop),
            ("BleedBox", self.bleed),
            ("TrimBox", self.trim),
            ("ArtBox", self.art),
        ] {
            if let Some(b) = b {
                let r = space.rect(b);
                dict.insert(key, r.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>());
            }
        }
    }
}

/// Whether `inner` lies within `outer` (both normalised), allowing for
/// rounding.
fn inside(inner: Rect, outer: Rect) -> bool {
    const SLACK: f64 = 1e-9;
    inner.x0 >= outer.x0 - SLACK
        && inner.y0 >= outer.y0 - SLACK
        && inner.x1 <= outer.x1 + SLACK
        && inner.y1 <= outer.y1 + SLACK
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f64 = 216.0;
    const H: f64 = 303.0;

    #[test]
    fn for_print_puts_the_bleed_around_the_trim() {
        let b = PageBoxes::for_print(Rect::new(3.0, 3.0, 213.0, 300.0), 3.0);
        assert_eq!(b.trim, Some(Rect::new(3.0, 3.0, 213.0, 300.0)));
        assert_eq!(b.bleed, Some(Rect::new(0.0, 0.0, 216.0, 303.0)));
        assert!(b.check(W, H).is_ok());
    }

    #[test]
    fn boxes_must_fit_the_page_and_each_other() {
        let page_too_small = PageBoxes::for_print(Rect::new(3.0, 3.0, 213.0, 300.0), 5.0);
        assert!(matches!(
            page_too_small.check(W, H),
            Err(Error::InvalidPageBox("bleed", _))
        ));
        let empty = PageBoxes::new().trim(Rect::new(10.0, 10.0, 10.0, 50.0));
        assert!(matches!(
            empty.check(W, H),
            Err(Error::InvalidPageBox("trim", _))
        ));
        let nan = PageBoxes::new().art(Rect::new(0.0, 0.0, f64::NAN, 1.0));
        assert!(matches!(
            nan.check(W, H),
            Err(Error::InvalidPageBox("art", _))
        ));
        let trim_past_bleed = PageBoxes::new()
            .bleed(Rect::new(10.0, 10.0, 100.0, 100.0))
            .trim(Rect::new(5.0, 10.0, 100.0, 100.0));
        assert!(matches!(
            trim_past_bleed.check(W, H),
            Err(Error::InvalidPageBox("trim", _))
        ));
        let bleed_past_crop = PageBoxes::new()
            .crop(Rect::new(10.0, 10.0, 100.0, 100.0))
            .bleed(Rect::new(0.0, 0.0, 100.0, 100.0));
        assert!(matches!(
            bleed_past_crop.check(W, H),
            Err(Error::InvalidPageBox("bleed", _))
        ));
        // Reversed corners are a box all the same.
        let reversed = PageBoxes::new().crop(Rect::new(100.0, 100.0, 10.0, 10.0));
        assert!(reversed.check(W, H).is_ok());
    }

    #[test]
    fn boxes_are_written_in_pdf_space() {
        let space = PageSpace {
            scale: 2.0,
            height: 100.0,
        };
        let mut dict = Dict::new();
        PageBoxes::new()
            .trim(Rect::new(10.0, 20.0, 30.0, 40.0))
            .write(&mut dict, space);
        let r = |v: f64| Object::Real(v);
        assert_eq!(
            dict.get(b"TrimBox"),
            Some(&Object::Array(vec![r(20.0), r(120.0), r(60.0), r(160.0)]))
        );
        assert!(dict.get(b"BleedBox").is_none());
    }
}
