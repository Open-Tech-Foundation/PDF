//! Embedding fonts: every font a document draws with is subset by
//! `otf-fonts` to the glyphs used and written as a Type0 font with
//! `Identity-H` encoding, so content strings are two-byte glyph IDs.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::sync::OnceLock;

use otf_2d_engine_scene::FontRef;
use otf_fonts_core::{Font, GlyphId, Instance, OutlineFormat, PathCommand, Style, Variations};
use otf_fonts_subset::{GlyphSet, Subset, SubsetOptions, subset};
use otf_pdf_doc::Store;
use otf_pdf_syntax::{Dict, Name, ObjId, Object, PdfString, Stream};

use crate::{Error, Result};

/// A font a document draws with, and what it has drawn so far.
#[derive(Debug)]
pub(crate) struct FontEntry {
    font: Font,
    /// Design-unit instance, for advances; `None` if the font cannot make
    /// one (it has no `head`), in which case it cannot be embedded either.
    instance: Option<Instance>,
    units_per_em: u16,
    /// The glyphs drawn, with the text each stands for where known.
    pub glyphs: GlyphSet,
    used: bool,
    /// The glyphs the font's cmap maps a character to, built when first
    /// asked.
    encoded: OnceLock<HashSet<u32>>,
}

impl FontEntry {
    pub fn new(font: Font) -> Self {
        let units_per_em = font.info().units_per_em;
        let instance = font
            .instance(f32::from(units_per_em), &Variations::new())
            .ok();
        Self {
            font,
            instance,
            units_per_em,
            glyphs: GlyphSet::new(),
            used: false,
            encoded: OnceLock::new(),
        }
    }

    /// Whether the font's cmap maps some character to `glyph`. Extractors
    /// fall back to the embedded font's cmap for a glyph `ToUnicode` does
    /// not cover, so such a glyph has text unless it is given none.
    pub fn is_encoded(&self, glyph: u16) -> bool {
        self.encoded
            .get_or_init(|| self.font.chars().map(|(_, g)| g.0).collect())
            .contains(&u32::from(glyph))
    }

    /// Whether no glyph of this font has been drawn.
    pub fn is_empty(&self) -> bool {
        !self.used
    }

    pub fn units_per_em(&self) -> f64 {
        f64::from(self.units_per_em.max(1))
    }

    /// The advance of `glyph` in design units; `0` if the font has none.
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

/// The resource name of the font drawn for `handle`.
pub(crate) fn resource_name(handle: FontRef) -> Name {
    Name::from(format!("F{}", handle.index()).as_str())
}

/// An embedded font: its `/Type0` object and how its glyphs were renumbered.
pub(crate) struct Embedded {
    pub id: ObjId,
    /// Original glyph ID → subset glyph ID.
    pub glyph_map: BTreeMap<u16, u16>,
}

/// Subsets `entry` to the glyphs drawn and writes its objects to `store`.
pub(crate) fn embed(store: &mut Store, entry: &FontEntry) -> Result<Embedded> {
    let info = entry.font.info();
    let kind = match info.outline_format {
        OutlineFormat::TrueType => Kind::TrueType,
        OutlineFormat::Cff => Kind::Cff,
        OutlineFormat::Cff2 => return Err(Error::Unsupported("CFF2 fonts")),
        _ => return Err(Error::Unsupported("fonts without outlines")),
    };
    let sub = subset(&entry.font, &entry.glyphs, &SubsetOptions::default())?;
    let scale = 1000.0 / f64::from(sub.units_per_em.max(1));

    let glyph_map: BTreeMap<u16, u16> = sub
        .glyph_map()
        .iter()
        .filter_map(|(old, new)| Some((u16::try_from(old.0).ok()?, u16::try_from(new.0).ok()?)))
        .collect();
    let base_font = format!(
        "{}+{}",
        subset_tag(&sub, &glyph_map),
        postscript_name(info.postscript_name.as_deref())
    );

    // The font program.
    let mut file_dict = Dict::new();
    let file_key = match kind {
        Kind::TrueType => {
            file_dict.insert("Length1", sub.data.len() as i64);
            "FontFile2"
        }
        Kind::Cff => {
            file_dict.insert("Subtype", Name::from("OpenType"));
            "FontFile3"
        }
    };
    let file = store.add(Object::Stream(Stream {
        dict: file_dict,
        raw: sub.data.clone().into(),
    }))?;

    // The descriptor.
    let metrics = entry.font.metrics(f32::from(sub.units_per_em.max(1))).ok();
    let mut descriptor = Dict::new();
    descriptor.insert("Type", Name::from("FontDescriptor"));
    descriptor.insert("FontName", Name::from(base_font.as_str()));
    let mut flags = 4i64; // Symbolic: glyphs are addressed by ID, not by a standard encoding.
    if info.is_monospace {
        flags |= 1;
    }
    if !matches!(info.style, Style::Normal) {
        flags |= 64;
    }
    descriptor.insert("Flags", flags);
    let bbox = glyph_bbox(entry, &glyph_map).map(|b| b.map(|v| (v * scale).round()));
    descriptor.insert(
        "FontBBox",
        bbox.unwrap_or([0.0, 0.0, 0.0, 0.0])
            .iter()
            .map(|v| Object::Real(*v))
            .collect::<Vec<_>>(),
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
    // Not in the font: the usual estimate from its weight.
    let stem = 50.0 + (f64::from(info.weight) / 65.0).powi(2);
    descriptor.insert("StemV", Object::Real(stem.round()));
    descriptor.insert(file_key, file);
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
    let widths: Vec<Object> = sub
        .widths()
        .iter()
        .map(|w| Object::Real((f64::from(*w) * scale).round()))
        .collect();
    cid.insert("W", vec![Object::Int(0), Object::Array(widths)]);
    if kind == Kind::TrueType {
        cid.insert("CIDToGIDMap", Name::from("Identity"));
    }
    let cid = store.add(Object::Dict(cid))?;

    let to_unicode = store.add(Object::Stream(Stream {
        dict: Dict::new(),
        raw: to_unicode_cmap(&sub).into_bytes().into(),
    }))?;

    let mut font = Dict::new();
    font.insert("Type", Name::from("Font"));
    font.insert("Subtype", Name::from("Type0"));
    font.insert("BaseFont", Name::from(base_font.as_str()));
    font.insert("Encoding", Name::from("Identity-H"));
    font.insert("DescendantFonts", vec![Object::Ref(cid)]);
    font.insert("ToUnicode", to_unicode);
    let id = store.add(Object::Dict(font))?;
    Ok(Embedded { id, glyph_map })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    TrueType,
    Cff,
}

/// The union of the drawn glyphs' outline bounds, in design units.
fn glyph_bbox(entry: &FontEntry, glyph_map: &BTreeMap<u16, u16>) -> Option<[f64; 4]> {
    let instance = entry.instance.as_ref()?;
    let mut bounds: Option<[f64; 4]> = None;
    for old in glyph_map.keys() {
        let Ok(path) = instance.path(GlyphId(u32::from(*old))) else {
            continue;
        };
        for (x, y) in path.commands.iter().flat_map(points) {
            let (x, y) = (f64::from(x), f64::from(y));
            bounds = Some(match bounds {
                None => [x, y, x, y],
                Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
            });
        }
    }
    bounds
}

/// A path command's points, control points included (a slightly larger box
/// than the outline's is still a valid `FontBBox`).
fn points(command: &PathCommand) -> Vec<(f32, f32)> {
    match *command {
        PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => vec![(x, y)],
        PathCommand::QuadTo(x1, y1, x, y) => vec![(x1, y1), (x, y)],
        PathCommand::CurveTo(x1, y1, x2, y2, x, y) => vec![(x1, y1), (x2, y2), (x, y)],
        _ => Vec::new(),
    }
}

/// Six capital letters naming this subset (ISO 32000-2 §9.9.2), derived
/// from the font and its glyphs, so the same input gives the same tag.
fn subset_tag(sub: &Subset, glyph_map: &BTreeMap<u16, u16>) -> String {
    // FNV-1a, 64-bit.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(&sub.data);
    for old in glyph_map.keys() {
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

/// The `ToUnicode` CMap: each subset glyph ID to the text it stands for.
fn to_unicode_cmap(sub: &Subset) -> String {
    let entries: Vec<(u32, &str)> = sub
        .to_unicode()
        .filter(|(g, text)| g.0 <= 0xffff && !text.is_empty())
        .map(|(g, text)| (g.0, text))
        .collect();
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
    fn control_points_count_toward_bounds() {
        assert_eq!(
            points(&PathCommand::QuadTo(1.0, 2.0, 3.0, 4.0)),
            [(1.0, 2.0), (3.0, 4.0)]
        );
        assert_eq!(points(&PathCommand::Close), []);
    }
}
