//! The resources every page and form shares: graphics states, spot colour
//! spaces and layer groups. One dictionary serves the whole document.

use std::collections::BTreeMap;

use otf_pdf_doc::encode_text_string;
use otf_pdf_syntax::{Dict, Name, Object, PdfString};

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
}

impl GraphicsState {
    /// No alpha, no overprint: what a page starts with.
    pub const OPAQUE: GraphicsState = GraphicsState {
        fill_alpha: 0x3f80_0000, // 1.0
        stroke_alpha: 0x3f80_0000,
        fill_overprint: false,
        stroke_overprint: false,
        nonzero: false,
    };

    /// Whether this state differs from the page's starting one.
    pub fn is_default(&self) -> bool {
        *self == Self::OPAQUE
    }

    fn to_dict(self) -> Dict {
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
    fn to_object(&self) -> Object {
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
}

/// The shared resource dictionary under construction.
#[derive(Debug, Default)]
pub(crate) struct Resources {
    states: BTreeMap<GraphicsState, String>,
    separations: Vec<(Separation, String)>,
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

    /// Registers a layer group and returns its `/XObject` name.
    pub fn form(&mut self, content: usize, bbox: [f64; 4]) -> Name {
        let name = format!("X{}", self.forms.len());
        self.forms.push(Form {
            name: name.clone(),
            content,
            bbox,
        });
        Name::from(name.as_str())
    }

    pub fn forms(&self) -> &[Form] {
        &self.forms
    }

    /// The resource dictionary, with the fonts and forms already made.
    pub fn to_dict(&self, fonts: Dict, xobjects: Dict) -> Dict {
        let mut d = Dict::new();
        if !fonts.is_empty() {
            d.insert("Font", fonts);
        }
        if !self.states.is_empty() {
            let mut states = Dict::new();
            for (state, name) in &self.states {
                states.insert(name.as_str(), state.to_dict());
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
        let plain = GraphicsState::OPAQUE.to_dict();
        assert!(plain.get(b"op").is_none());
        let over = GraphicsState {
            fill_overprint: true,
            nonzero: true,
            ..GraphicsState::OPAQUE
        }
        .to_dict();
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
        let dict = r.to_dict(Dict::new(), Dict::new());
        assert!(dict.get(b"ColorSpace").is_some());
        assert!(dict.get(b"Font").is_none());
    }
}
