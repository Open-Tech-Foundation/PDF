//! Embedding fonts: every font a document draws with is subset by
//! `otf-fonts` to the glyphs used and written as a Type0 font with
//! `Identity-H` encoding, so content strings are two-byte codes: glyph IDs,
//! or CIDs for a CID-keyed CFF font.
//!
//! A font drawn at a variable-font position is its own face, embedded as a
//! static instance at that position (D42).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::OnceLock;

use otf_2d_engine_geom::Rect;
use otf_2d_engine_scene::{FontIdentity, FontRef, GlyphRunView, Scene};
use otf_fonts_core::{Font, GlyphId, Instance, OutlineFormat, Pen, Style, Tag, Variations};
use otf_fonts_shape::Shaper;
use otf_fonts_subset::{GlyphSet, Subset, SubsetOptions, subset};
use otf_pdf_doc::Store;
use otf_pdf_syntax::{Dict, Name, ObjId, Object, PdfString, Stream};

use crate::{Error, Result};

/// The fonts a document draws with: the caller's registry, and the faces
/// (a font at one variable-font position) its glyph runs have used.
#[derive(Debug, Default)]
pub(crate) struct Fonts {
    registry: BTreeMap<FontRef, Font>,
    faces: Vec<FontEntry>,
    index: BTreeMap<(FontRef, Vec<(Tag, u32)>), usize>,
}

impl Fonts {
    /// Sets the font for `handle`. Runs drawn before keep the font they
    /// were drawn with.
    pub fn add(&mut self, handle: FontRef, font: Font) {
        self.registry.insert(handle, font);
        self.index.retain(|(h, _), _| *h != handle);
    }

    /// Checks every font `scene`'s glyph runs name against the face the
    /// scene recorded for it (2D-Engine D-97), before anything is written:
    /// a font that was not added is [`Error::MissingFont`], and one that is
    /// not the recorded face, or a handle the scene records no face for, is
    /// [`Error::FontMismatch`], as 2D-Engine's renderers refuse it. Fonts
    /// given in another order, or from another collection, are refused
    /// instead of drawing the wrong glyphs.
    pub fn check(&self, scene: &Scene) -> Result<()> {
        let mut seen = HashSet::new();
        for run in scene.glyph_runs() {
            let handle = FontRef::new(run.font);
            if !seen.insert(handle) {
                continue;
            }
            let font = self
                .registry
                .get(&handle)
                .ok_or(Error::MissingFont(handle))?;
            let found = FontIdentity::new(font.fingerprint(), font.index());
            let expected = scene.font_identity(handle);
            if expected != Some(found) {
                return Err(Error::FontMismatch {
                    font: handle,
                    expected,
                    found,
                });
            }
        }
        Ok(())
    }

    /// The face a run naming `handle` at `coords` is drawn with: the
    /// font's axes in its `fvar` order, in user-space units (D42).
    pub fn face(&mut self, handle: FontRef, coords: &[f32]) -> Result<usize> {
        let font = self
            .registry
            .get(&handle)
            .ok_or(Error::MissingFont(handle))?;
        let location = location(font, coords).ok_or(Error::InvalidVariations(handle))?;
        let key = (
            handle,
            location
                .settings()
                .iter()
                .map(|(t, v)| (*t, v.to_bits()))
                .collect::<Vec<_>>(),
        );
        if let Some(&face) = self.index.get(&key) {
            return Ok(face);
        }
        let face = self.faces.len();
        self.faces.push(FontEntry::new(font.clone(), location));
        self.index.insert(key, face);
        Ok(face)
    }

    /// The font given for `handle`.
    pub fn font(&self, handle: FontRef) -> Option<&Font> {
        self.registry.get(&handle)
    }

    /// The bounds of a run's glyphs in its own space, emboldening and slant
    /// included; `None` when its font cannot be measured.
    pub fn run_bounds(&self, run: &GlyphRunView<'_>) -> Option<Rect> {
        let font = self.registry.get(&run.font())?;
        let options = run.options();
        let instance = font
            .instance(run.size(), &location(font, run.variations())?)
            .ok()?;
        let mut measured: HashMap<u32, Option<Rect>> = HashMap::new();
        let mut all: Option<Rect> = None;
        for glyph in run.glyphs() {
            let own = measured.entry(glyph.id).or_insert_with(|| {
                let mut pen = Measure::default();
                instance.outline(GlyphId(glyph.id), &mut pen).ok()?;
                pen.0.bounds()
            });
            let Some(b) = *own else { continue };
            let slant = f64::from(options.synthetic_skew).abs() * b.y0.abs().max(b.y1.abs());
            let bold = f64::from(options.synthetic_bold) * f64::from(run.size());
            let (x, y) = (f64::from(glyph.x), f64::from(glyph.y));
            // Outlines are y up, the run y down.
            let placed = Rect::new(x + b.x0 - slant, y - b.y1, x + b.x1 + slant, y - b.y0)
                .inflate(bold.max(0.0));
            all = Some(all.map_or(placed, |a| a.union(placed)));
        }
        Some(all.unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0)))
    }

    pub fn get_mut(&mut self, face: usize) -> Option<&mut FontEntry> {
        self.faces.get_mut(face)
    }

    /// Every face, by index.
    pub fn faces(&self) -> &[FontEntry] {
        &self.faces
    }
}

/// Collects an outline's points; a curve lies within its own.
#[derive(Default)]
struct Measure(crate::cast::Points);

impl Pen for Measure {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.add(f64::from(x), f64::from(y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.move_to(x, y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.move_to(cx, cy);
        self.move_to(x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.move_to(cx0, cy0);
        self.move_to(cx1, cy1);
        self.move_to(x, y);
    }
    fn close(&mut self) {}
}

/// `coords` as a location (read by `otf-fonts`: the font's axes in `fvar`
/// order, user-space), with axes at their default left out and values
/// clamped to their axis, so equal positions are one face; `None` when
/// `otf-fonts` refuses the coordinates (more than the font has axes).
fn location(font: &Font, coords: &[f32]) -> Option<Variations> {
    let given = Variations::from_coordinates(font, coords).ok()?;
    let axes = font.info().axes;
    Some(
        given
            .settings()
            .iter()
            .filter_map(|(tag, value)| {
                let axis = axes.iter().find(|a| a.tag == *tag)?;
                let value = value.clamp(axis.min.min(axis.max), axis.max.max(axis.min));
                (value != axis.default).then_some((*tag, value))
            })
            .collect(),
    )
}

/// A font at one variable-font position, and what it has drawn so far.
#[derive(Debug)]
pub(crate) struct FontEntry {
    font: Font,
    /// Where on its axes it is drawn; empty for the default.
    location: Variations,
    /// Design-unit instance at that position, for advances; `None` if the
    /// font cannot make one (it has no `head`), in which case it cannot be
    /// embedded either.
    instance: Option<Instance>,
    units_per_em: u16,
    /// The glyphs drawn, with the text each stands for where known.
    pub glyphs: GlyphSet,
    used: bool,
    /// The glyphs the font's cmap maps a character to, with the first such
    /// character, built when first asked.
    encoded: OnceLock<HashMap<u32, char>>,
    /// Shapes text in this face, made when first asked; `None` if it cannot.
    shaper: OnceLock<Option<Shaper>>,
    /// What `ToUnicode` gives glyphs whose text is in `/ActualText` alone,
    /// where a profile wants every glyph mapped (D54).
    stand_ins: BTreeMap<u16, String>,
}

impl FontEntry {
    fn new(font: Font, location: Variations) -> Self {
        let units_per_em = font.info().units_per_em;
        let instance = font.instance(f32::from(units_per_em), &location).ok();
        Self {
            font,
            location,
            instance,
            units_per_em,
            glyphs: GlyphSet::new(),
            used: false,
            encoded: OnceLock::new(),
            shaper: OnceLock::new(),
            stand_ins: BTreeMap::new(),
        }
    }

    /// Shapes text in this face, if the font can be shaped with.
    pub fn shaper(&self) -> Option<&Shaper> {
        self.shaper
            .get_or_init(|| Shaper::new(&self.font, &self.location).ok())
            .as_ref()
    }

    /// Whether the font's cmap maps some character to `glyph`. Extractors
    /// fall back to the embedded font's cmap for a glyph `ToUnicode` does
    /// not cover, so such a glyph has text unless it is given none.
    pub fn is_encoded(&self, glyph: u16) -> bool {
        self.character(glyph).is_some()
    }

    /// The first character the font's cmap maps to `glyph`.
    fn character(&self, glyph: u16) -> Option<char> {
        self.encoded
            .get_or_init(|| {
                let mut map = HashMap::new();
                for (c, g) in self.font.chars() {
                    map.entry(g.0).or_insert(c);
                }
                map
            })
            .get(&u32::from(glyph))
            .copied()
    }

    /// Gives `glyph`, drawn under `/ActualText`, a `ToUnicode` entry for
    /// readers that want one of every glyph: the character the font has it
    /// for, or else `text`, or for a part of a cluster that stands for
    /// nothing alone, a zero-width space. Text it has on its own comes
    /// first.
    pub fn stand_in(&mut self, glyph: u16, text: Option<&str>) {
        if self.stand_ins.contains_key(&glyph) {
            return;
        }
        let text = match self.character(glyph).filter(|c| !is_private_use(*c)) {
            Some(c) => c.to_string(),
            None => text.unwrap_or("\u{200b}").to_owned(),
        };
        self.stand_ins.insert(glyph, text);
    }

    /// Whether no glyph of this face has been drawn.
    pub fn is_empty(&self) -> bool {
        !self.used
    }

    pub fn units_per_em(&self) -> f64 {
        f64::from(self.units_per_em.max(1))
    }

    /// The advance of `glyph` in design units at this face's position; `0`
    /// if the font has none.
    pub fn advance(&self, glyph: u16) -> f64 {
        self.instance
            .as_ref()
            .and_then(|i| i.advance(GlyphId(u32::from(glyph))))
            .map_or(0.0, f64::from)
    }

    /// Records `glyph` as drawn, standing for `text` if given.
    pub fn use_glyph(&mut self, glyph: u16, text: Option<&str>) {
        self.used = true;
        let id = GlyphId(u32::from(glyph));
        match text {
            Some(text) => self.glyphs.insert_text(id, text),
            None => self.glyphs.insert(id),
        }
    }

    /// The text `glyph` already stands for, if any.
    pub fn text_of(&self, glyph: u16) -> Option<&str> {
        self.glyphs.text(GlyphId(u32::from(glyph)))
    }
}

/// Whether `c` is in a private use area, where it means what one font says.
pub(crate) fn is_private_use(c: char) -> bool {
    matches!(u32::from(c), 0xE000..=0xF8FF | 0xF0000..)
}

/// The resource name of face `face`.
pub(crate) fn resource_name(face: usize) -> Name {
    Name::from(format!("F{face}").as_str())
}

/// An embedded font: its `/Type0` object and the code each original glyph
/// is written with.
pub(crate) struct Embedded {
    pub id: ObjId,
    /// Original glyph ID → code: the subset glyph ID, or its CID in a
    /// CID-keyed CFF subset.
    pub codes: BTreeMap<u16, u16>,
}

/// Subsets `entry` to the glyphs drawn and writes its objects to `store`.
pub(crate) fn embed(store: &mut Store, entry: &FontEntry, cid_set: bool) -> Result<Embedded> {
    let info = entry.font.info();
    let mut options = SubsetOptions::default();
    // A position other than the default is pinned; so is a CFF2 font at
    // its default, which PDF cannot embed as it is (instancing makes it
    // CID-keyed CFF).
    if !entry.location.settings().is_empty() || info.outline_format == OutlineFormat::Cff2 {
        options = options.instance(&entry.location);
    }
    let sub = subset(&entry.font, &entry.glyphs, &options)?;
    let kind = match sub.outline_format {
        OutlineFormat::TrueType => Kind::TrueType,
        OutlineFormat::Cff => Kind::Cff,
        OutlineFormat::Cff2 => return Err(Error::Unsupported("CFF2 fonts")),
        _ => return Err(Error::Unsupported("fonts without outlines")),
    };
    let scale = 1000.0 / f64::from(sub.units_per_em.max(1));

    // The code each new glyph is written with.
    let code = |new: GlyphId| -> Option<u16> {
        let code = if sub.is_cid_keyed() {
            sub.cid(new)?
        } else {
            new.0
        };
        u16::try_from(code).ok()
    };
    let mut codes = BTreeMap::new();
    for (old, new) in sub.glyph_map() {
        let (Ok(old), Some(c)) = (u16::try_from(old.0), code(*new)) else {
            return Err(Error::Unsupported("glyph codes above 65535"));
        };
        codes.insert(old, c);
    }
    let base_font = format!(
        "{}+{}{}",
        subset_tag(&sub, &codes),
        postscript_name(info.postscript_name.as_deref()),
        location_suffix(&entry.location),
    );

    // The font program. A CID-keyed CFF font is embedded as bare CFF
    // (`CIDFontType0C`), which every reader looks up by CID; readers
    // disagree on it wrapped in OpenType (D44). A name-keyed one stays
    // wrapped, addressed by glyph ID as every reader does.
    let mut file_dict = Dict::new();
    let (file_key, program) = match kind {
        Kind::TrueType => {
            file_dict.insert("Length1", sub.data.len() as i64);
            ("FontFile2", sub.data.as_slice())
        }
        Kind::Cff if sub.is_cid_keyed() => {
            let cff = sub
                .cff()
                .ok_or(Error::Unsupported("a CID-keyed font without a CFF table"))?;
            file_dict.insert("Subtype", Name::from("CIDFontType0C"));
            ("FontFile3", cff)
        }
        Kind::Cff => {
            file_dict.insert("Subtype", Name::from("OpenType"));
            ("FontFile3", sub.data.as_slice())
        }
    };
    let file = store.add(Object::Stream(Stream {
        dict: file_dict,
        raw: program.to_vec().into(),
    }))?;

    // The descriptor, with metrics at the face's position.
    let metrics = entry.instance.as_ref().and_then(|i| i.metrics().ok());
    let mut descriptor = Dict::new();
    descriptor.insert("Type", Name::from("FontDescriptor"));
    descriptor.insert("FontName", Name::from(base_font.as_str()));
    let mut flags = 4i64; // Symbolic: glyphs are addressed by code, not by a standard encoding.
    if info.is_monospace {
        flags |= 1;
    }
    if !matches!(info.style, Style::Normal) {
        flags |= 64;
    }
    descriptor.insert("Flags", flags);
    let bbox = sub
        .bounds()
        .map_or([0.0; 4], |b| b.map(|v| (f64::from(v) * scale).round()));
    descriptor.insert(
        "FontBBox",
        bbox.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
    );
    let m = |v: Option<f32>| Object::Real((f64::from(v.unwrap_or(0.0)) * scale).round());
    descriptor.insert(
        "ItalicAngle",
        Object::Real(f64::from(metrics.as_ref().map_or(0.0, |m| m.italic_angle))),
    );
    descriptor.insert("Ascent", m(metrics.as_ref().map(|m| m.ascent)));
    descriptor.insert("Descent", m(metrics.as_ref().map(|m| -m.descent.abs())));
    descriptor.insert(
        "CapHeight",
        m(metrics
            .as_ref()
            .and_then(|m| m.cap_height)
            .or(metrics.as_ref().map(|m| m.ascent))),
    );
    // Not in the font: the usual estimate from its weight, at its `wght`
    // when it has one.
    let weight = entry
        .location
        .settings()
        .iter()
        .find(|(t, _)| *t == Tag::new(b"wght"))
        .map_or(f64::from(info.weight), |(_, v)| f64::from(*v));
    let stem = 50.0 + (weight / 65.0).powi(2);
    descriptor.insert("StemV", Object::Real(stem.round()));
    descriptor.insert(file_key, file);
    if cid_set {
        // One bit a CID, the first the highest.
        let mut bits = Vec::new();
        for new in 0..sub.widths().len() {
            let Some(cid) = u32::try_from(new).ok().and_then(|n| code(GlyphId(n))) else {
                continue;
            };
            let at = usize::from(cid / 8);
            if bits.len() <= at {
                bits.resize(at + 1, 0u8);
            }
            if let Some(byte) = bits.get_mut(at) {
                *byte |= 0x80 >> (cid % 8);
            }
        }
        let set = store.add(Object::Stream(Stream {
            dict: Dict::new(),
            raw: bits.into(),
        }))?;
        descriptor.insert("CIDSet", set);
    }
    let descriptor = store.add(Object::Dict(descriptor))?;

    // The CID font.
    let mut system = Dict::new();
    system.insert("Registry", Object::String(PdfString::literal("Adobe")));
    system.insert("Ordering", Object::String(PdfString::literal("Identity")));
    system.insert("Supplement", 0i64);
    let mut cid = Dict::new();
    cid.insert("Type", Name::from("Font"));
    cid.insert(
        "Subtype",
        Name::from(match kind {
            Kind::TrueType => "CIDFontType2",
            Kind::Cff => "CIDFontType0",
        }),
    );
    cid.insert("BaseFont", Name::from(base_font.as_str()));
    cid.insert("CIDSystemInfo", system);
    cid.insert("FontDescriptor", descriptor);
    let widths: BTreeMap<u16, f64> = sub
        .widths()
        .iter()
        .enumerate()
        .filter_map(|(new, w)| {
            let new = GlyphId(u32::try_from(new).ok()?);
            Some((code(new)?, (f64::from(*w) * scale).round()))
        })
        .collect();
    cid.insert("W", width_array(&widths));
    if kind == Kind::TrueType {
        cid.insert("CIDToGIDMap", Name::from("Identity"));
    }
    let cid = store.add(Object::Dict(cid))?;

    let mut texts: BTreeMap<u16, &str> = sub
        .to_unicode()
        .filter(|(_, t)| !t.is_empty())
        .filter_map(|(g, t)| Some((code(g)?, t)))
        .collect();
    for (old, text) in &entry.stand_ins {
        if let Some(c) = codes.get(old) {
            texts.entry(*c).or_insert(text);
        }
    }
    let to_unicode = store.add(Object::Stream(Stream {
        dict: Dict::new(),
        raw: to_unicode_cmap(texts.iter().map(|(c, t)| (*c, *t)))
            .into_bytes()
            .into(),
    }))?;

    let mut font = Dict::new();
    font.insert("Type", Name::from("Font"));
    font.insert("Subtype", Name::from("Type0"));
    font.insert("BaseFont", Name::from(base_font.as_str()));
    font.insert("Encoding", Name::from("Identity-H"));
    font.insert("DescendantFonts", vec![Object::Ref(cid)]);
    font.insert("ToUnicode", to_unicode);
    let id = store.add(Object::Dict(font))?;
    Ok(Embedded { id, codes })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    TrueType,
    Cff,
}

/// The `/W` array: one `c [w …]` entry per run of consecutive codes.
fn width_array(widths: &BTreeMap<u16, f64>) -> Vec<Object> {
    let mut out = Vec::new();
    let mut run: Option<(u16, Vec<Object>)> = None;
    let mut next = 0u32;
    for (&c, &w) in widths {
        match &mut run {
            Some((_, ws)) if u32::from(c) == next => ws.push(Object::Real(w)),
            _ => {
                if let Some((start, ws)) = run.take() {
                    out.push(Object::Int(i64::from(start)));
                    out.push(Object::Array(ws));
                }
                run = Some((c, vec![Object::Real(w)]));
            }
        }
        next = u32::from(c) + 1;
    }
    if let Some((start, ws)) = run {
        out.push(Object::Int(i64::from(start)));
        out.push(Object::Array(ws));
    }
    out
}

/// What a face's name says of its position: `_wght700_wdth75`; empty at
/// the default. Faces of one font at different positions differ in name,
/// as viewers may share fonts by name.
fn location_suffix(location: &Variations) -> String {
    let mut out = String::new();
    for (tag, value) in location.settings() {
        let tag: String = tag
            .to_bytes()
            .iter()
            .filter(|b| b.is_ascii_alphanumeric())
            .map(|b| char::from(*b))
            .collect();
        let value = format!("{value}").replace('-', "m").replace('.', "p");
        let _ = write!(out, "_{tag}{value}");
    }
    out
}

/// Six capital letters naming this subset (ISO 32000-2 §9.9.2), derived
/// from the font and its glyphs, so the same input gives the same tag.
fn subset_tag(sub: &Subset, codes: &BTreeMap<u16, u16>) -> String {
    // FNV-1a, 64-bit.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(&sub.data);
    for old in codes.keys() {
        feed(&old.to_be_bytes());
    }
    (0..6)
        .map(|i| {
            let letter = (hash >> (i * 10)) % 26;
            char::from(b'A' + u8::try_from(letter).unwrap_or(0))
        })
        .collect()
}

/// The font's PostScript name, kept to the characters a name allows
/// unescaped; `Font` if it has none.
fn postscript_name(name: Option<&str>) -> String {
    let clean: String = name
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_graphic() && !"()<>[]{}/%#".contains(*c))
        .collect();
    if clean.is_empty() {
        "Font".to_owned()
    } else {
        clean
    }
}

/// The `ToUnicode` CMap: each code to the text it stands for, in code
/// order.
fn to_unicode_cmap<'a>(entries: impl Iterator<Item = (u16, &'a str)>) -> String {
    let mut entries: Vec<(u16, &str)> = entries.filter(|(_, text)| !text.is_empty()).collect();
    entries.sort_by_key(|(c, _)| *c);
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    for chunk in entries.chunks(100) {
        let _ = writeln!(out, "{} beginbfchar", chunk.len());
        for (glyph, text) in chunk {
            let utf16: String = text.encode_utf16().map(|u| format!("{u:04X}")).collect();
            let _ = writeln!(out, "<{glyph:04X}> <{utf16}>");
        }
        out.push_str("endbfchar\n");
    }
    out.push_str(
        "endcmap\n\
         CMapName currentdict /CMap defineresource pop\n\
         end\n\
         end\n",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postscript_names_are_cleaned() {
        assert_eq!(
            postscript_name(Some("NotoSans-Regular")),
            "NotoSans-Regular"
        );
        assert_eq!(postscript_name(Some("Bad Name(1)/x")), "BadName1x");
        assert_eq!(postscript_name(None), "Font");
        assert_eq!(postscript_name(Some("  ")), "Font");
    }

    #[test]
    fn widths_group_consecutive_codes() {
        let widths: BTreeMap<u16, f64> =
            [(0, 500.0), (1, 600.0), (5, 700.0), (6, 800.0), (9, 0.0)].into();
        let r = |v: f64| Object::Real(v);
        assert_eq!(
            width_array(&widths),
            [
                Object::Int(0),
                Object::Array(vec![r(500.0), r(600.0)]),
                Object::Int(5),
                Object::Array(vec![r(700.0), r(800.0)]),
                Object::Int(9),
                Object::Array(vec![r(0.0)]),
            ]
        );
        assert!(width_array(&BTreeMap::new()).is_empty());
    }

    #[test]
    fn positions_name_their_face() {
        assert_eq!(location_suffix(&Variations::new()), "");
        let at = Variations::new()
            .set(Tag::new(b"wght"), 700.0)
            .set(Tag::new(b"slnt"), -10.5);
        assert_eq!(location_suffix(&at), "_wght700_slntm10p5");
    }

    #[test]
    fn to_unicode_is_in_code_order() {
        let cmap = to_unicode_cmap([(7u16, "b"), (3, "a"), (9, "")].into_iter());
        let a = cmap.find("<0003> <0061>").unwrap();
        let b = cmap.find("<0007> <0062>").unwrap();
        assert!(a < b);
        assert!(cmap.contains("2 beginbfchar"));
    }
}
