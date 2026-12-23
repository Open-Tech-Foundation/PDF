//! The resources every page and form shares: graphics states, spot colour
//! spaces, gradient patterns, soft masks and layer groups. One dictionary
//! serves the whole document.

use std::collections::BTreeMap;

use otf_pdf_doc::encode_text_string;
use otf_pdf_syntax::{Dict, Name, ObjId, Object, PdfString};

/// The graphics state a draw needs beyond colour: constant alpha and
/// overprint. Keyed by bits so equal states share one `/ExtGState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct GraphicsState {
    /// Fill alpha (`ca`), as `f32` bits.
    pub fill_alpha: u32,
    /// Stroke alpha (`CA`), as `f32` bits.
    pub stroke_alpha: u32,
    /// Fill overprint (`op`).
    pub fill_overprint: bool,
    /// Stroke overprint (`OP`).
    pub stroke_overprint: bool,
    /// Overprint mode 1 (`OPM 1`, nonzero) rather than 0.
    pub nonzero: bool,
    /// A soft mask (`SMask`): an index into the masks.
    pub soft_mask: Option<u32>,
    /// The blend mode (`BM`), unless it is `Normal`.
    pub blend: Option<&'static str>,
    /// Whether the soft mask is shape rather than opacity (`AIS`), which a
    /// knockout group tells apart.
    pub mask_is_shape: bool,
}

impl GraphicsState {
    /// No alpha, no overprint: what a page starts with.
    pub const OPAQUE: GraphicsState = GraphicsState {
        fill_alpha: 0x3f80_0000, // 1.0
        stroke_alpha: 0x3f80_0000,
        fill_overprint: false,
        stroke_overprint: false,
        nonzero: false,
        soft_mask: None,
        blend: None,
        mask_is_shape: false,
    };

    /// Whether this state differs from the page's starting one.
    pub fn is_default(&self) -> bool {
        *self == Self::OPAQUE
    }

    fn to_dict(self, masks: &[Dict]) -> Dict {
        let mut d = Dict::new();
        d.insert("Type", Name::from("ExtGState"));
        d.insert(
            "ca",
            Object::Real(f64::from(f32::from_bits(self.fill_alpha))),
        );
        d.insert(
            "CA",
            Object::Real(f64::from(f32::from_bits(self.stroke_alpha))),
        );
        if self.fill_overprint || self.stroke_overprint {
            d.insert("op", self.fill_overprint);
            d.insert("OP", self.stroke_overprint);
            d.insert("OPM", i64::from(self.nonzero));
        }
        if let Some(mask) = self
            .soft_mask
            .and_then(|i| masks.get(usize::try_from(i).ok()?))
        {
            d.insert("SMask", mask.clone());
        }
        if let Some(blend) = self.blend {
            d.insert("BM", Name::from(blend));
        }
        if self.mask_is_shape {
            d.insert("AIS", true);
        }
        d
    }
}

/// A spot colour: a `/Separation` space whose tint transform runs from no
/// ink to the colour at full tint, linearly in the alternate space.
#[derive(Debug, Clone, PartialEq, PartialOrd)]
pub(crate) struct Separation {
    pub name: String,
    /// The alternate colour at full tint, in `DeviceCMYK` (4 values) or
    /// `DeviceRGB` (3).
    pub full: Vec<f32>,
}

impl Separation {
    pub(crate) fn to_object(&self) -> Object {
        let cmyk = self.full.len() == 4;
        let none: Vec<Object> = if cmyk {
            vec![Object::Real(0.0); 4]
        } else {
            vec![Object::Real(1.0); 3]
        };
        let mut f = Dict::new();
        f.insert("FunctionType", 2i64);
        f.insert("Domain", vec![Object::Real(0.0), Object::Real(1.0)]);
        f.insert("C0", none);
        f.insert(
            "C1",
            self.full
                .iter()
                .map(|v| Object::Real(f64::from(*v)))
                .collect::<Vec<_>>(),
        );
        f.insert("N", 1i64);
        Object::Array(vec![
            Object::Name(Name::from("Separation")),
            Object::Name(Name::from(self.name.as_str())),
            Object::Name(Name::from(if cmyk { "DeviceCMYK" } else { "DeviceRGB" })),
            Object::Dict(f),
        ])
    }
}

/// A layer written as a transparency group.
#[derive(Debug, Clone)]
pub(crate) struct Form {
    /// Its resource name.
    pub name: String,
    /// Index of its content stream.
    pub content: usize,
    /// Bounding box in page space (scene units).
    pub bbox: [f64; 4],
    pub group: Group,
}

/// How a transparency group composites: its `/Group` dictionary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Group {
    /// The colour space it blends in, if named (D50).
    pub space: Option<&'static str>,
    pub isolated: bool,
    pub knockout: bool,
}

impl Group {
    pub fn to_dict(self) -> Dict {
        let mut d = Dict::new();
        d.insert("Type", Name::from("Group"));
        d.insert("S", Name::from("Transparency"));
        if let Some(space) = self.space {
            d.insert("CS", Name::from(space));
        }
        if self.isolated {
            d.insert("I", true);
        }
        if self.knockout {
            d.insert("K", true);
        }
        d
    }
}

/// A tiling pattern (D56).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Tiling {
    /// Its dictionary, but for its resources.
    pub dict: Dict,
    /// Index of its content stream.
    pub content: usize,
}

/// A pattern: a shading's dictionary, or a tiling pattern (an index).
#[derive(Debug, Clone, PartialEq)]
enum Pattern {
    Shading(Dict),
    Tiling(usize),
}

/// A soft mask: a transparency group, drawn over the page, whose alpha or
/// luminosity (a shading's or an image's grey, say) is the mask.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mask {
    /// What the group draws.
    pub source: MaskSource,
    /// The source's space → the space the mask is set in (scene units).
    pub transform: [f64; 6],
    /// The group's bounding box, in scene units.
    pub bbox: [f64; 4],
}

/// What a soft mask's group draws.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MaskSource {
    /// A shading of a gradient's alpha, in the gradient's own space.
    Shading(Dict),
    /// A mask image (an index into [`Resources::mask_images`]) over the
    /// unit square, its first row at the top: a box shadow's density (D49).
    Image(u32),
    /// Drawn content: a scene's own mask, or text to clip to (D56).
    Content {
        /// Index of its content stream.
        content: usize,
        /// Whether its alpha masks, rather than its luminosity.
        alpha: bool,
        /// The colour space of its group.
        space: Option<&'static str>,
    },
}

/// A `DeviceGray` image a soft mask draws: 8-bit, rows top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MaskImage {
    pub width: u32,
    pub height: u32,
    pub samples: Vec<u8>,
}

/// The shared resource dictionary under construction.
#[derive(Debug, Default)]
pub(crate) struct Resources {
    states: BTreeMap<GraphicsState, String>,
    separations: Vec<(Separation, String)>,
    patterns: Vec<(Pattern, String)>,
    tilings: Vec<Tiling>,
    masks: Vec<Mask>,
    mask_images: Vec<MaskImage>,
    forms: Vec<Form>,
}

impl Resources {
    /// The `/ExtGState` name for `state`.
    pub fn state(&mut self, state: GraphicsState) -> Name {
        let next = self.states.len();
        Name::from(
            self.states
                .entry(state)
                .or_insert_with(|| format!("GS{next}"))
                .as_str(),
        )
    }

    /// The `/ColorSpace` name for `separation`.
    pub fn separation(&mut self, separation: Separation) -> Name {
        if let Some((_, name)) = self.separations.iter().find(|(s, _)| *s == separation) {
            return Name::from(name.as_str());
        }
        let name = format!("CS{}", self.separations.len());
        self.separations.push((separation, name.clone()));
        Name::from(name.as_str())
    }

    /// The `/Pattern` name for the shading pattern `dict`; equal patterns
    /// share one.
    pub fn pattern(&mut self, dict: Dict) -> Name {
        self.name_pattern(Pattern::Shading(dict))
    }

    /// The `/Pattern` name for `tiling`.
    pub fn tiling(&mut self, tiling: Tiling) -> Name {
        self.tilings.push(tiling);
        self.name_pattern(Pattern::Tiling(self.tilings.len() - 1))
    }

    /// The name of the tiling pattern with this dictionary and a content
    /// `same` accepts, if there is one.
    pub fn find_tiling(&self, dict: &Dict, same: impl Fn(usize) -> bool) -> Option<Name> {
        let index = self
            .tilings
            .iter()
            .position(|t| t.dict == *dict && same(t.content))?;
        let (_, name) = self
            .patterns
            .iter()
            .find(|(p, _)| *p == Pattern::Tiling(index))?;
        Some(Name::from(name.as_str()))
    }

    pub fn tilings(&self) -> &[Tiling] {
        &self.tilings
    }

    fn name_pattern(&mut self, pattern: Pattern) -> Name {
        if let Some((_, name)) = self.patterns.iter().find(|(p, _)| *p == pattern) {
            return Name::from(name.as_str());
        }
        let name = format!("P{}", self.patterns.len());
        self.patterns.push((pattern, name.clone()));
        Name::from(name.as_str())
    }

    /// Registers a soft mask and returns its index, for
    /// [`GraphicsState::soft_mask`]; equal masks share one.
    pub fn mask(&mut self, mask: Mask) -> u32 {
        let index = self
            .masks
            .iter()
            .position(|m| *m == mask)
            .unwrap_or_else(|| {
                self.masks.push(mask);
                self.masks.len() - 1
            });
        u32::try_from(index).unwrap_or(u32::MAX)
    }

    pub fn masks(&self) -> &[Mask] {
        &self.masks
    }

    /// Registers a mask image and returns its index, for
    /// [`MaskSource::Image`]; equal images share one, so equal shadows
    /// drawn in many places embed their mask once.
    pub fn mask_image(&mut self, image: MaskImage) -> u32 {
        let index = self
            .mask_images
            .iter()
            .position(|m| *m == image)
            .unwrap_or_else(|| {
                self.mask_images.push(image);
                self.mask_images.len() - 1
            });
        u32::try_from(index).unwrap_or(u32::MAX)
    }

    pub fn mask_images(&self) -> &[MaskImage] {
        &self.mask_images
    }

    /// Registers a layer group and returns its `/XObject` name.
    pub fn form(&mut self, content: usize, bbox: [f64; 4], group: Group) -> Name {
        let name = format!("X{}", self.forms.len());
        self.forms.push(Form {
            name: name.clone(),
            content,
            bbox,
            group,
        });
        Name::from(name.as_str())
    }

    pub fn forms(&self) -> &[Form] {
        &self.forms
    }

    /// The resource dictionary, with the fonts, forms, soft masks and tiling
    /// patterns already made.
    pub fn to_dict(&self, fonts: Dict, xobjects: Dict, masks: &[Dict], tilings: &[ObjId]) -> Dict {
        let mut d = Dict::new();
        if !fonts.is_empty() {
            d.insert("Font", fonts);
        }
        if !self.states.is_empty() {
            let mut states = Dict::new();
            for (state, name) in &self.states {
                states.insert(name.as_str(), state.to_dict(masks));
            }
            d.insert("ExtGState", states);
        }
        if !self.separations.is_empty() {
            let mut spaces = Dict::new();
            for (separation, name) in &self.separations {
                spaces.insert(name.as_str(), separation.to_object());
            }
            d.insert("ColorSpace", spaces);
        }
        if !self.patterns.is_empty() {
            let mut patterns = Dict::new();
            for (pattern, name) in &self.patterns {
                match pattern {
                    Pattern::Shading(dict) => patterns.insert(name.as_str(), dict.clone()),
                    Pattern::Tiling(index) => match tilings.get(*index) {
                        Some(id) => patterns.insert(name.as_str(), *id),
                        None => continue,
                    },
                };
            }
            d.insert("Pattern", patterns);
        }
        if !xobjects.is_empty() {
            d.insert("XObject", xobjects);
        }
        d
    }
}

/// A text string object (PDFDocEncoding or UTF-16BE).
pub(crate) fn text_string(s: &str) -> Object {
    Object::String(PdfString::literal(encode_text_string(s)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_states_share_a_name() {
        let mut r = Resources::default();
        let half = GraphicsState {
            fill_alpha: 0.5f32.to_bits(),
            ..GraphicsState::OPAQUE
        };
        let a = r.state(half);
        let b = r.state(GraphicsState::OPAQUE);
        assert_eq!(r.state(half), a);
        assert_ne!(a, b);
        assert!(GraphicsState::OPAQUE.is_default());
        assert!(!half.is_default());
    }

    #[test]
    fn overprint_keys_only_when_set() {
        let plain = GraphicsState::OPAQUE.to_dict(&[]);
        assert!(plain.get(b"op").is_none());
        let over = GraphicsState {
            fill_overprint: true,
            nonzero: true,
            ..GraphicsState::OPAQUE
        }
        .to_dict(&[]);
        assert_eq!(over.get(b"op"), Some(&Object::Bool(true)));
        assert_eq!(over.get(b"OP"), Some(&Object::Bool(false)));
        assert_eq!(over.get(b"OPM"), Some(&Object::Int(1)));
    }

    #[test]
    fn separations_dedupe_and_describe_their_tint() {
        let mut r = Resources::default();
        let gold = Separation {
            name: "Gold".into(),
            full: vec![0.0, 0.2, 0.8, 0.1],
        };
        let a = r.separation(gold.clone());
        assert_eq!(r.separation(gold.clone()), a);
        let Object::Array(cs) = gold.to_object() else {
            panic!("not an array");
        };
        assert_eq!(cs[1], Object::Name(Name::from("Gold")));
        assert_eq!(cs[2], Object::Name(Name::from("DeviceCMYK")));
        let dict = r.to_dict(Dict::new(), Dict::new(), &[], &[]);
        assert!(dict.get(b"ColorSpace").is_some());
        assert!(dict.get(b"Font").is_none());
    }
}
