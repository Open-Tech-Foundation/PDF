//! Loading fonts from font dictionaries (ISO 32000-2 §9.6, §9.7): simple
//! fonts (Type1, TrueType, Type3) and composite fonts (Type0 with a CIDFont).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use otf_fonts_core::Font as Program;
use otf_pdf_content::{Font, FontLoader};
use otf_pdf_doc::Store;
use otf_pdf_syntax::{Dict, Error, LimitKind, ObjId, Object, Result};

use crate::cmap::CMap;
use crate::glyphs::{encoding_by_name, glyph_to_unicode, standard_font, standard_width};
use crate::ranges::Ranges;
use crate::tables::{
    STANDARD_ENCODING, SYMBOL_ENCODING, WIN_ANSI_ENCODING, ZAPF_DINGBATS_ENCODING,
};

/// A font name without its subset tag (`ABCDEF+Name` → `Name`).
fn base_name(dict: &Dict) -> String {
    let raw = dict.get_name(b"BaseFont").unwrap_or_default();
    let name = String::from_utf8_lossy(raw).into_owned();
    match name.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => {
            rest.to_owned()
        }
        _ => name,
    }
}

/// `Ok(None)` for a damaged input the caller does without, and the error
/// itself when it is a limit: a table left out for its size would pass for
/// text the file does not have.
fn unless_limit<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e @ Error::Limit(_)) => Err(e),
        Err(_) => Ok(None),
    }
}

/// Follows references from `object`, as [`Store::resolve`] does, without
/// copying what they lead to: a table may refer to one object many times.
fn follow(store: &Store, object: &Object) -> Result<Arc<Object>> {
    let Object::Ref(id) = object else {
        return Ok(Arc::new(object.clone()));
    };
    let mut id = *id;
    for _ in 0..store.limits().max_depth {
        let Some(found) = unless_limit(store.get(id))? else {
            break;
        };
        match &*found {
            Object::Ref(next) => id = *next,
            _ => return Ok(found),
        }
    }
    Ok(Arc::new(Object::Null))
}

/// The decoded bytes of the stream `object` is, or `None`.
fn stream_data(store: &Store, object: &Object) -> Result<Option<Vec<u8>>> {
    match &*follow(store, object)? {
        Object::Stream(s) => Ok(unless_limit(store.decode_stream(s))?.map(|d| d.data)),
        _ => Ok(None),
    }
}

/// What has been read from objects, by object: fonts may share them, and
/// none is read twice.
#[derive(Debug)]
struct Memo<T>(Mutex<HashMap<ObjId, Result<T>>>);

impl<T> Default for Memo<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T: Clone> Memo<T> {
    /// What `read` makes of `object`, now or before.
    fn get(&self, object: &Object, read: impl FnOnce() -> Result<T>) -> Result<T> {
        let Some(id) = object.as_ref() else {
            return read();
        };
        if let Some(known) = self.0.lock().ok().and_then(|m| m.get(&id).cloned()) {
            return known;
        }
        let found = read();
        // A budget may be there again next time; other limits stay.
        if !matches!(found, Err(Error::Limit(LimitKind::Budget)))
            && let Ok(mut m) = self.0.lock()
        {
            m.insert(id, found.clone());
        }
        found
    }
}

/// The parts of fonts, each read once.
#[derive(Debug, Default)]
struct Parts {
    fonts: Memo<Option<Arc<dyn Font>>>,
    cmaps: Memo<Option<Arc<CMap>>>,
    descendants: Memo<Arc<Descendant>>,
    widths: Memo<Arc<Ranges<f64>>>,
    vertical_widths: Memo<Arc<Ranges<f64>>>,
    glyph_maps: Memo<Option<Arc<Vec<u16>>>>,
    /// Those under `/FontFile2`, `/FontFile3` and `/FontFile`.
    programs: [Memo<Option<Arc<Embedded>>>; 3],
}

impl Parts {
    /// The CMap in the stream `object` is, or `None`.
    fn cmap(&self, store: &Store, object: &Object) -> Result<Option<Arc<CMap>>> {
        self.cmaps.get(object, || {
            stream_data(store, object)?
                .map(|data| CMap::parse(&data, store.limits()).map(Arc::new))
                .transpose()
        })
    }

    /// What the embedded font program says of its text, if there is one.
    fn program(&self, store: &Store, descriptor: Option<&Dict>) -> Result<Option<Arc<Embedded>>> {
        let keys = [&b"FontFile2"[..], b"FontFile3", b"FontFile"];
        for (key, memo) in keys.into_iter().zip(&self.programs) {
            let Some(file) = descriptor.and_then(|d| d.get(key)) else {
                continue;
            };
            let found = memo.get(file, || {
                let stream = follow(store, file)?;
                let Object::Stream(s) = &*stream else {
                    return Ok(None);
                };
                let data = unless_limit(store.decode_stream(s))?.map(|d| d.data);
                let data = data.unwrap_or_default();
                Ok(Some(Arc::new(match key {
                    b"FontFile" => Embedded {
                        encoding: crate::type1::builtin_encoding(&data),
                        ..Embedded::default()
                    },
                    b"FontFile3" if s.dict.get_name(b"Subtype") != Some(b"OpenType") => {
                        Embedded::default()
                    }
                    _ => Embedded::new(&data),
                })))
            })?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }
}

/// What an embedded font program says of its text.
#[derive(Debug, Default)]
struct Embedded {
    /// Glyph id → Unicode, from its cmap.
    glyphs: HashMap<u32, char>,
    /// Code → Unicode, from its cmap, for symbolic fonts without names.
    codes: HashMap<u32, char>,
    /// A Type 1 program's own encoding.
    encoding: Option<Vec<Option<String>>>,
}

impl Embedded {
    /// Of a TrueType or OpenType program, through `otf-fonts`. One it cannot
    /// load reads as having no cmap.
    fn new(data: &[u8]) -> Self {
        let Ok(font) = Program::from_bytes(data.into(), 0) else {
            return Self::default();
        };
        let glyphs = reverse_cmap(&font);
        let map = |code: u32| char::from_u32(code).and_then(|c| font.glyph_id(c));
        let codes = (0u32..256)
            .filter_map(|code| {
                let gid = map(code).or_else(|| map(0xf000 + code))?;
                let c = *glyphs.get(&gid.0)?;
                (u32::from(c) != code + 0xf000).then_some((code, c))
            })
            .collect();
        Self {
            glyphs,
            codes,
            encoding: None,
        }
    }
}

/// Glyph id → Unicode from an embedded TrueType/OpenType font's cmap.
fn reverse_cmap(font: &Program) -> HashMap<u32, char> {
    let mut out = HashMap::new();
    for (ch, gid) in font.chars() {
        out.entry(gid.0).or_insert(ch);
    }
    out
}

/// A simple font: one byte per code.
#[derive(Debug)]
struct SimpleFont {
    name: String,
    names: Vec<Option<String>>,
    widths: Vec<f64>,
    to_unicode: Option<Arc<CMap>>,
    program: Option<Arc<Embedded>>,
    dingbats: bool,
    symbolic: bool,
}

impl Font for SimpleFont {
    fn codes(&self, bytes: &[u8]) -> Vec<(u32, usize)> {
        bytes.iter().map(|&b| (u32::from(b), 1)).collect()
    }

    fn width(&self, code: u32) -> f64 {
        self.widths.get(code as usize).copied().unwrap_or(0.0)
    }

    fn unicode(&self, code: u32) -> Option<String> {
        if let Some(s) = self.to_unicode.as_ref().and_then(|c| c.unicode(code)) {
            return Some(s);
        }
        if let Some(s) = self
            .names
            .get(code as usize)
            .and_then(Option::as_ref)
            .and_then(|n| glyph_to_unicode(n, self.dingbats))
        {
            return Some(s);
        }
        if let Some(c) = self.program.as_ref().and_then(|p| p.codes.get(&code)) {
            return Some(c.to_string());
        }
        // Nothing better: printable codes read as Latin-1 (what most simple
        // fonts without an encoding mean).
        let c = char::from_u32(code)?;
        (!self.symbolic && (' '..='~').contains(&c) || (!self.symbolic && code >= 0xa0))
            .then(|| c.to_string())
    }

    fn name(&self) -> &str {
        &self.name
    }
}

/// A composite (Type0) font: a CMap and a CIDFont.
#[derive(Debug)]
struct CompositeFont {
    name: String,
    cmap: Arc<CMap>,
    to_unicode: Option<Arc<CMap>>,
    descendant: Arc<Descendant>,
}

/// A CIDFont: what a composite font says of its CIDs.
#[derive(Debug)]
struct Descendant {
    /// By CID, from `/W`.
    widths: Arc<Ranges<f64>>,
    default_width: f64,
    /// Vertical advances by CID, from `/W2`, and `/DW2`'s.
    vertical_widths: Arc<Ranges<f64>>,
    default_vertical: f64,
    /// CID → Unicode via the embedded font's cmap (for Identity mappings).
    program: Option<Arc<Embedded>>,
    cid_to_gid: Option<Arc<Vec<u16>>>,
    /// CID → Unicode for an Adobe CJK collection (`/CIDSystemInfo`).
    collection: Option<&'static [(u32, u32, u16)]>,
}

/// The code point for `cid` in a collection table.
fn collection_unicode(table: &[(u32, u32, u16)], cid: u32) -> Option<char> {
    let i = table
        .partition_point(|(start, _, _)| *start <= cid)
        .checked_sub(1)?;
    let (start, cp, len) = *table.get(i)?;
    (cid < start + u32::from(len))
        .then(|| char::from_u32(cp + (cid - start)))
        .flatten()
}

impl Font for CompositeFont {
    fn codes(&self, bytes: &[u8]) -> Vec<(u32, usize)> {
        self.cmap.codes(bytes)
    }

    fn width(&self, code: u32) -> f64 {
        let d = &self.descendant;
        let given = self.cmap.cid(code).and_then(|cid| d.widths.get(cid));
        given.map_or(d.default_width, |(_, w)| *w) / 1000.0
    }

    fn is_vertical(&self) -> bool {
        self.cmap.vertical
    }

    fn vertical_advance(&self, code: u32) -> f64 {
        let cid = self.cmap.cid(code).unwrap_or(code);
        let d = &self.descendant;
        let given = d.vertical_widths.get(cid);
        given.map_or(d.default_vertical, |(_, w)| *w) / 1000.0
    }

    fn unicode(&self, code: u32) -> Option<String> {
        if let Some(s) = self.to_unicode.as_ref().and_then(|c| c.unicode(code)) {
            return Some(s);
        }
        if let Some(s) = self.cmap.unicode(code) {
            return Some(s);
        }
        let cid = self.cmap.cid(code)?;
        if let Some(c) = self
            .descendant
            .collection
            .and_then(|t| collection_unicode(t, cid))
        {
            return Some(c.to_string());
        }
        let gid = match &self.descendant.cid_to_gid {
            Some(map) => u32::from(*map.get(cid as usize)?),
            None => cid,
        };
        let program = self.descendant.program.as_ref()?;
        program.glyphs.get(&gid).map(|c| c.to_string())
    }

    fn name(&self) -> &str {
        &self.name
    }
}

fn number(o: &Object) -> Option<f64> {
    o.as_f64().filter(|v| v.is_finite())
}

/// Parses `/W` (`c [w1 w2 …]` and `cfirst clast w`) or, with `triple`,
/// `/W2` (`c [w1y vx vy …]`, `cfirst clast w1y vx vy`), keeping the first
/// number of each entry. More entries than [`Limits::max_font_entries`]
/// (each number, and each range) is an error.
///
/// [`Limits::max_font_entries`]: otf_pdf_syntax::Limits::max_font_entries
fn cid_widths(store: &Store, table: Option<&Object>, triple: bool) -> Result<Ranges<f64>> {
    let step = if triple { 3 } else { 1 };
    let mut out = Vec::new();
    let Some(table) = table else {
        return Ok(Ranges::default());
    };
    let table = follow(store, table)?;
    let array = table.as_array().unwrap_or_default();
    let mut entries = 0u64;
    let mut count = |more: usize| {
        entries += more as u64;
        if entries > u64::from(store.limits().max_font_entries) {
            return Err(Error::Limit(LimitKind::FontEntries));
        }
        Ok(())
    };
    let mut i = 0;
    while let Some(first) = array.get(i).and_then(Object::as_int) {
        let first = first.clamp(0, i64::from(u32::MAX)) as u32;
        let Some(second) = array.get(i + 1) else {
            break;
        };
        let second = follow(store, second)?;
        if let Object::Array(ws) = &*second {
            count(ws.len().div_ceil(step).max(1))?;
            for (k, chunk) in ws.chunks(step).enumerate() {
                if let Some(w) = chunk.first().and_then(number) {
                    let cid = first.saturating_add(k as u32);
                    out.push((cid, cid, w));
                }
            }
            i += 2;
        } else {
            count(1)?;
            let last = second.as_int().unwrap_or(0).clamp(0, i64::from(u32::MAX)) as u32;
            if let Some(w) = array.get(i + 2).and_then(number) {
                out.push((first, last, w));
            }
            i += 2 + step;
        }
    }
    Ok(Ranges::new(out))
}

fn load_simple(store: &Store, dict: &Dict, parts: &Parts) -> Result<SimpleFont> {
    let name = base_name(dict);
    let subtype = dict.get_name(b"Subtype").unwrap_or_default();
    let descriptor = dict
        .get(b"FontDescriptor")
        .and_then(|d| store.resolve_dict(d));
    let flags = descriptor
        .as_ref()
        .and_then(|d| d.get_int(b"Flags"))
        .unwrap_or(0);
    let standard = standard_font(&name);
    let symbol_like = matches!(standard, Some("Symbol" | "ZapfDingbats"));
    let symbolic = (flags & 4 != 0 && flags & 32 == 0) || symbol_like;
    let program = parts.program(store, descriptor.as_ref())?;

    // Base encoding: named, built into the program, or the default.
    let encoding = dict.get(b"Encoding").map(|e| store.resolve(e));
    let named_base = match &encoding {
        Some(Object::Name(n)) => encoding_by_name(n.as_bytes()),
        Some(Object::Dict(d)) => d.get_name(b"BaseEncoding").and_then(encoding_by_name),
        _ => None,
    };
    let builtin = program.as_ref().and_then(|p| p.encoding.as_ref());
    let mut names: Vec<Option<String>> = vec![None; 256];
    let fallback: &[&str; 256] = match standard {
        Some("Symbol") => &SYMBOL_ENCODING,
        Some("ZapfDingbats") => &ZAPF_DINGBATS_ENCODING,
        _ if subtype == b"TrueType" && !symbolic => &WIN_ANSI_ENCODING,
        _ => &STANDARD_ENCODING,
    };
    for (code, slot) in names.iter_mut().enumerate() {
        let from_builtin = builtin
            .filter(|_| named_base.is_none())
            .and_then(|b| b.get(code).cloned().flatten());
        let base = named_base.unwrap_or(fallback);
        *slot = from_builtin.or_else(|| {
            base.get(code)
                .filter(|n| !n.is_empty())
                .map(|n| (*n).to_owned())
        });
        // Codes StandardEncoding leaves empty usually mean WinAnsi.
        if slot.is_none() && named_base.is_none() && builtin.is_none() && !symbolic {
            *slot = WIN_ANSI_ENCODING
                .get(code)
                .filter(|n| !n.is_empty())
                .map(|n| (*n).to_owned());
        }
    }
    if let Some(Object::Dict(enc)) = &encoding
        && let Some(diffs) = enc.get_array(b"Differences")
    {
        let mut code = 0usize;
        for item in diffs {
            match item {
                Object::Int(n) => code = (*n).clamp(0, 255) as usize,
                Object::Name(n) => {
                    if let Some(slot) = names.get_mut(code) {
                        *slot = Some(String::from_utf8_lossy(n.as_bytes()).into_owned());
                    }
                    code += 1;
                }
                _ => {}
            }
        }
    }

    // Widths: /Widths, else the standard 14 metrics, else /MissingWidth.
    let font_matrix_scale = if subtype == b"Type3" {
        dict.get_array(b"FontMatrix")
            .and_then(|m| m.first())
            .and_then(number)
            .unwrap_or(0.001)
    } else {
        0.001
    };
    let missing = descriptor
        .as_ref()
        .and_then(|d| d.get(b"MissingWidth"))
        .and_then(number)
        .unwrap_or(0.0);
    let first = dict.get_int(b"FirstChar").unwrap_or(0).clamp(0, 255) as usize;
    let declared = dict.get(b"Widths").map(|w| store.resolve(w));
    let mut widths = vec![missing * font_matrix_scale; 256];
    match declared.as_ref().and_then(Object::as_array) {
        Some(ws) => {
            for (slot, w) in widths.iter_mut().skip(first).zip(ws) {
                if let Some(w) = number(&*follow(store, w)?) {
                    *slot = w * font_matrix_scale;
                }
            }
        }
        None => {
            let std = standard.unwrap_or("Helvetica");
            for (code, slot) in widths.iter_mut().enumerate() {
                if let Some(w) = names
                    .get(code)
                    .and_then(Option::as_ref)
                    .and_then(|n| standard_width(std, n))
                {
                    *slot = w / 1000.0;
                } else if *slot == 0.0 {
                    *slot = 0.5;
                }
            }
        }
    }

    Ok(SimpleFont {
        dingbats: standard == Some("ZapfDingbats"),
        name,
        names,
        widths,
        to_unicode: to_unicode(store, dict, parts)?,
        program,
        symbolic,
    })
}

fn to_unicode(store: &Store, dict: &Dict, parts: &Parts) -> Result<Option<Arc<CMap>>> {
    let Some(given) = dict.get(b"ToUnicode") else {
        return Ok(None);
    };
    match &*follow(store, given)? {
        Object::Stream(_) => Ok(parts.cmap(store, given)?.filter(|c| c.has_unicode())),
        // `/Identity-H` as a ToUnicode name: codes are UTF-16.
        Object::Name(n) if n.as_bytes().starts_with(b"Identity") => {
            Ok(Some(Arc::new(CMap::predefined(b"UniGB-UCS2-H"))))
        }
        _ => Ok(None),
    }
}

fn load_composite(store: &Store, dict: &Dict, parts: &Parts) -> Result<CompositeFont> {
    let encoding = dict.get(b"Encoding").unwrap_or(&Object::Null);
    let cmap = match &*follow(store, encoding)? {
        Object::Name(n) => Some(Arc::new(CMap::predefined(n.as_bytes()))),
        Object::Stream(_) => parts.cmap(store, encoding)?.filter(|c| c.has_codespace()),
        _ => None,
    };
    let descendants = follow(store, dict.get(b"DescendantFonts").unwrap_or(&Object::Null))?;
    let descendant = descendants.as_array().and_then(<[Object]>::first);
    let descendant = descendant.unwrap_or(&Object::Null);
    Ok(CompositeFont {
        name: base_name(dict),
        cmap: cmap.unwrap_or_else(|| Arc::new(CMap::predefined(b"Identity-H"))),
        to_unicode: to_unicode(store, dict, parts)?,
        descendant: parts.descendants.get(descendant, || {
            load_descendant(store, descendant, parts).map(Arc::new)
        })?,
    })
}

fn load_descendant(store: &Store, font: &Object, parts: &Parts) -> Result<Descendant> {
    let font = follow(store, font)?;
    let none = Dict::new();
    let descendant = font.as_dict().unwrap_or(&none);
    let descriptor = descendant
        .get(b"FontDescriptor")
        .and_then(|d| store.resolve_dict(d));
    let table = |key: &[u8], memo: &Memo<Arc<Ranges<f64>>>, triple| {
        let given = descendant.get(key);
        memo.get(given.unwrap_or(&Object::Null), || {
            cid_widths(store, given, triple).map(Arc::new)
        })
    };
    let default_vertical = descendant
        .get_array(b"DW2")
        .and_then(|a| a.get(1))
        .and_then(number)
        .unwrap_or(-1000.0);
    let cid_to_gid = match descendant.get(b"CIDToGIDMap") {
        Some(map) => parts.glyph_maps.get(map, || {
            let data = stream_data(store, map)?;
            Ok(data.map(|d| {
                let pairs = d.as_chunks::<2>().0;
                Arc::new(pairs.iter().map(|c| u16::from_be_bytes(*c)).collect())
            }))
        })?,
        None => None,
    };
    let collection = descendant
        .get(b"CIDSystemInfo")
        .and_then(|i| store.resolve_dict(i))
        .and_then(
            |info| match info.get(b"Ordering").map(|o| store.resolve(o)) {
                Some(Object::String(s)) => Some(s.bytes),
                _ => None,
            },
        )
        .and_then(|ordering| match ordering.as_slice() {
            b"Japan1" => Some(crate::cid_tables::JAPAN1),
            b"GB1" => Some(crate::cid_tables::GB1),
            b"CNS1" => Some(crate::cid_tables::CNS1),
            b"Korea1" | b"KR" => Some(crate::cid_tables::KOREA1),
            _ => None,
        });
    Ok(Descendant {
        collection,
        widths: table(b"W", &parts.widths, false)?,
        default_width: descendant.get(b"DW").and_then(number).unwrap_or(1000.0),
        vertical_widths: table(b"W2", &parts.vertical_widths, true)?,
        default_vertical,
        program: parts.program(store, descriptor.as_ref())?,
        cid_to_gid,
    })
}

/// Loads a font from its dictionary. What is damaged is done without; what
/// goes over a limit is [`Error::Limit`]. A [`FontCache`] is for more than
/// one font: it reads what they share once.
pub fn load_font(store: &Store, dict: &Dict) -> Result<Arc<dyn Font>> {
    load(store, dict, &Parts::default())
}

fn load(store: &Store, dict: &Dict, parts: &Parts) -> Result<Arc<dyn Font>> {
    Ok(match dict.get_name(b"Subtype") {
        Some(b"Type0") => Arc::new(load_composite(store, dict, parts)?),
        _ => Arc::new(load_simple(store, dict, parts)?),
    })
}

/// A [`FontLoader`] that caches fonts by object id, so a font used on many
/// pages is loaded once. So are CMaps, width tables and font programs that
/// several fonts share, and a limit one of them goes over.
///
/// Cloning is cheap and shares the cache: a host that holds a document
/// keeps one `FontCache` beside it and hands a clone to each extractor, so
/// separate calls reuse the fonts already loaded. Fonts are keyed by object
/// number, so a cache belongs to one document; start a new one for another
/// document, or after editing a font, or anything it refers to, in place.
#[derive(Debug, Default, Clone)]
pub struct FontCache {
    parts: Arc<Parts>,
}

impl FontCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many fonts are cached.
    pub fn len(&self) -> usize {
        let fonts = self.parts.fonts.0.lock();
        fonts.map_or(0, |m| {
            m.values().filter(|f| matches!(f, Ok(Some(_)))).count()
        })
    }

    /// Whether no font is cached yet.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl FontLoader for FontCache {
    fn load(&self, store: &Store, font: &Object) -> Result<Option<Arc<dyn Font>>> {
        self.parts.fonts.get(font, || {
            let found = follow(store, font)?;
            let dict = found.as_dict().or(found.as_stream().map(|s| &s.dict));
            dict.map(|d| load(store, d, &self.parts)).transpose()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collections() {
        // Adobe-Japan1 CID 843 is HIRAGANA LETTER A (U+3042).
        assert_eq!(
            collection_unicode(crate::cid_tables::JAPAN1, 843),
            Some('あ')
        );
        // CID 34 is "A" in Adobe-Japan1.
        assert_eq!(collection_unicode(crate::cid_tables::JAPAN1, 34), Some('A'));
        assert_eq!(
            collection_unicode(crate::cid_tables::JAPAN1, u32::MAX),
            None
        );
        assert_eq!(collection_unicode(&[], 5), None);
    }

    #[test]
    fn clones_share_one_cache() {
        let bytes = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
            2 0 obj << /Type /Pages /Kids [] /Count 0 >> endobj\n\
            3 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n"
            .to_vec();
        let doc = otf_pdf_doc::Document::open(bytes, Default::default()).unwrap();
        let font = Object::Ref(ObjId::new(3, 0));
        let cache = FontCache::new();
        assert!(cache.is_empty());
        let first = cache.load(doc.store(), &font).unwrap().unwrap();
        let shared = cache.clone();
        assert_eq!(shared.len(), 1);
        // The clone serves the font the original loaded, not a new load.
        let again = shared.load(doc.store(), &font).unwrap().unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        // A fresh cache shares nothing.
        let fresh = FontCache::new();
        assert!(fresh.is_empty());
        assert!(!Arc::ptr_eq(
            &first,
            &fresh.load(doc.store(), &font).unwrap().unwrap()
        ));
        // Direct (unreferenced) fonts have no id to cache under.
        let direct = Object::Dict(doc.store().resolve_dict(&font).unwrap());
        assert!(shared.load(doc.store(), &direct).unwrap().is_some());
        assert_eq!(cache.len(), 1);
    }
}
