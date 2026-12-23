//! Catalog entries that say how a document is numbered, addressed and
//! opened (ISO 32000-2 §7.7.2): page labels, named destinations, viewer
//! preferences, page mode and layout, and the open action.
//!
//! Readers are lenient, as the rest of the crate is: a value of the wrong
//! type, or a name this version does not know, reads as absent. Setters
//! refuse what the specification does not allow.

use std::collections::HashSet;

use otf_pdf_syntax::{Dict, Error, Name, Object, Result};

use crate::document::{Document, tree_entries};
use crate::edit::text;
use crate::text::decode_text_string;

/// An enum written as a PDF name, one variant per name.
macro_rules! name_enum {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = $pdf:literal,)+ }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name { $($(#[$vdoc])* $variant,)+ }

        impl $name {
            /// The name PDF writes it as.
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $pdf,)+ }
            }

            pub(crate) fn from_name(name: &[u8]) -> Option<Self> {
                $(if name == $pdf.as_bytes() { return Some(Self::$variant); })+
                None
            }
        }
    };
}

name_enum! {
    /// How the numbers of a range of page labels are written.
    LabelStyle {
        /// 1, 2, 3.
        Decimal = "D",
        /// I, II, III.
        UpperRoman = "R",
        /// i, ii, iii.
        LowerRoman = "r",
        /// A to Z, then AA to ZZ.
        UpperLetters = "A",
        /// a to z, then aa to zz.
        LowerLetters = "a",
    }
}

name_enum! {
    /// What a viewer shows beside the page when the document opens.
    PageMode {
        /// Nothing: the default.
        None = "UseNone",
        /// The bookmarks.
        Outlines = "UseOutlines",
        /// Page thumbnails.
        Thumbnails = "UseThumbs",
        /// The page alone, full screen.
        FullScreen = "FullScreen",
        /// The layers (optional content) panel.
        Layers = "UseOC",
        /// The attachments.
        Attachments = "UseAttachments",
    }
}

name_enum! {
    /// How a viewer lays pages out when the document opens.
    PageLayout {
        /// One page at a time: the default.
        SinglePage = "SinglePage",
        /// One continuous column.
        OneColumn = "OneColumn",
        /// Two continuous columns, odd pages on the left.
        TwoColumnLeft = "TwoColumnLeft",
        /// Two continuous columns, odd pages on the right.
        TwoColumnRight = "TwoColumnRight",
        /// Two pages at a time, odd pages on the left.
        TwoPageLeft = "TwoPageLeft",
        /// Two pages at a time, odd pages on the right, as a book opens.
        TwoPageRight = "TwoPageRight",
    }
}

name_enum! {
    /// Which sides of the paper a print dialog starts with.
    Duplex {
        /// One side.
        Simplex = "Simplex",
        /// Both sides, turned on the short edge.
        FlipShortEdge = "DuplexFlipShortEdge",
        /// Both sides, turned on the long edge.
        FlipLongEdge = "DuplexFlipLongEdge",
    }
}

/// How the pages from one page on are labelled, until the next range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageLabels {
    /// The first page of the range, by index (0-based).
    pub start: usize,
    /// How the number is written; `None` leaves only the prefix.
    pub style: Option<LabelStyle>,
    /// Text before the number, such as `A-`.
    pub prefix: String,
    /// The number of the range's first page; at least 1.
    pub first: u32,
}

impl PageLabels {
    /// Pages from `start` on, numbered from 1 in `style`.
    pub fn new(start: usize, style: LabelStyle) -> PageLabels {
        PageLabels {
            start,
            style: Some(style),
            prefix: String::new(),
            first: 1,
        }
    }

    /// With `prefix` before each number.
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> PageLabels {
        self.prefix = prefix.into();
        self
    }

    /// With the first page numbered `first`.
    pub fn starting_at(mut self, first: u32) -> PageLabels {
        self.first = first;
        self
    }

    /// The label of the page `offset` pages into the range.
    fn label(&self, offset: usize) -> String {
        let number = u64::from(self.first).saturating_add(offset as u64);
        let number = match self.style {
            None => String::new(),
            Some(LabelStyle::Decimal) => number.to_string(),
            Some(LabelStyle::UpperRoman) => roman(number),
            Some(LabelStyle::LowerRoman) => roman(number).to_lowercase(),
            Some(LabelStyle::UpperLetters) => letters(number),
            Some(LabelStyle::LowerLetters) => letters(number).to_lowercase(),
        };
        format!("{}{number}", self.prefix)
    }
}

/// `n` in Roman numerals. From 10 000, which would only be a longer row of
/// Ms, it is written in digits, so a hostile file cannot ask for a label of
/// millions of characters.
fn roman(mut n: u64) -> String {
    if n >= 10_000 {
        return n.to_string();
    }
    let mut out = String::new();
    for (value, digits) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while n >= value {
            out.push_str(digits);
            n -= value;
        }
    }
    out
}

/// `n` in letters as PDF counts them: A to Z, AA to ZZ, AAA to ZZZ. In
/// digits past 100 letters, as for [`roman`].
fn letters(n: u64) -> String {
    let Some(index) = n.checked_sub(1) else {
        return String::new();
    };
    let repeat = index / 26 + 1;
    if repeat > 100 {
        return n.to_string();
    }
    let letter = char::from(b'A' + (index % 26) as u8);
    (0..repeat).map(|_| letter).collect()
}

/// How a viewer should present the document (§12.2). The default asks for
/// nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ViewerPreferences {
    /// Hide the viewer's tool bars.
    pub hide_toolbar: bool,
    /// Hide the viewer's menu bar.
    pub hide_menubar: bool,
    /// Hide scroll bars and navigation controls, leaving the page.
    pub hide_window_ui: bool,
    /// Resize the window to fit the first page.
    pub fit_window: bool,
    /// Centre the window on the screen.
    pub center_window: bool,
    /// Show the document's title in the title bar, not its file name.
    pub display_doc_title: bool,
    /// Pages read right to left: side-by-side pages are placed so.
    pub right_to_left: bool,
    /// Print at actual size: the print dialog starts with no scaling.
    pub print_actual_size: bool,
    /// What to show on leaving full screen, for [`PageMode::FullScreen`]:
    /// nothing, outlines, thumbnails or layers.
    pub after_full_screen: Option<PageMode>,
    /// The sides the print dialog starts with.
    pub duplex: Option<Duplex>,
}

impl Document {
    // ---- Page labels -------------------------------------------------------

    /// The document's page label ranges (`/PageLabels`), in page order;
    /// empty when it has none.
    pub fn page_labels(&self) -> Result<Vec<PageLabels>> {
        let store = self.store();
        let Some(root) = self.catalog().get(b"PageLabels").cloned() else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for (key, value) in tree_entries(store, &root, b"Nums")? {
            let (Object::Int(start), Some(dict)) = (key, store.resolve_dict(&value)) else {
                continue;
            };
            let Ok(start) = usize::try_from(start) else {
                continue;
            };
            let get = |key: &[u8]| dict.get(key).map(|v| store.resolve(v));
            out.push(PageLabels {
                start,
                style: match get(b"S") {
                    Some(Object::Name(n)) => LabelStyle::from_name(n.as_bytes()),
                    _ => None,
                },
                prefix: match get(b"P") {
                    Some(Object::String(s)) => decode_text_string(&s.bytes),
                    _ => String::new(),
                },
                first: match get(b"St") {
                    Some(Object::Int(n)) => u32::try_from(n).unwrap_or(1).max(1),
                    _ => 1,
                },
            });
        }
        out.sort_by_key(|r| r.start);
        Ok(out)
    }

    /// The label of every page, in order: `i`, `ii`, `1`, `A-1`. Without
    /// `/PageLabels`, and before its first range, pages are numbered from 1.
    pub fn page_label_texts(&self) -> Result<Vec<String>> {
        let ranges = self.page_labels()?;
        let mut ranges = ranges.iter().peekable();
        let mut current = &PageLabels::new(0, LabelStyle::Decimal);
        Ok((0..self.page_count()?)
            .map(|page| {
                while let Some(next) = ranges.next_if(|r| r.start <= page) {
                    current = next;
                }
                current.label(page - current.start)
            })
            .collect())
    }

    /// Replaces the document's page labels; an empty list removes them.
    /// Pages before the first range are numbered from 1.
    ///
    /// Ranges are by page index and stay where they are when pages are
    /// added, removed or moved later: label pages last. A range past the
    /// last page, two at the same page, or one numbered from 0 is refused.
    pub fn set_page_labels(&mut self, ranges: &[PageLabels]) -> Result<()> {
        let mut catalog = self.catalog();
        if ranges.is_empty() {
            catalog.remove(b"PageLabels");
            return self.set_catalog(catalog);
        }
        let mut ranges = ranges.to_vec();
        ranges.sort_by_key(|r| r.start);
        // The tree must label page 0 (§12.4.2).
        if ranges.first().is_some_and(|r| r.start > 0) {
            ranges.insert(0, PageLabels::new(0, LabelStyle::Decimal));
        }
        let pages = self.page_count()?;
        let mut nums = Vec::with_capacity(ranges.len() * 2);
        let mut previous = None;
        for range in &ranges {
            if range.start >= pages {
                return Err(Error::syntax(0, "page labels start past the last page"));
            }
            if previous.replace(range.start) == Some(range.start) {
                return Err(Error::syntax(0, "two page label ranges start at one page"));
            }
            if range.first == 0 {
                return Err(Error::syntax(0, "page labels are numbered from 1 or more"));
            }
            let mut dict = Dict::new();
            if let Some(style) = range.style {
                dict.insert("S", Name::from(style.as_str()));
            }
            if !range.prefix.is_empty() {
                dict.insert("P", text(&range.prefix));
            }
            if range.first != 1 {
                dict.insert("St", i64::from(range.first));
            }
            nums.push(Object::Int(range.start as i64));
            nums.push(Object::Dict(dict));
        }
        let mut root = Dict::new();
        root.insert("Nums", nums);
        catalog.insert("PageLabels", root);
        self.set_catalog(catalog)
    }

    // ---- Named destinations ------------------------------------------------

    /// Adds named destinations to the `/Names /Dests` name tree, replacing
    /// any of the same name; the others are kept. Each value is an explicit
    /// destination array (`[page /Fit]`) or a dictionary with one under
    /// `/D`. An empty name, or another kind of value, is refused.
    pub fn add_named_destinations(&mut self, dests: Vec<(Vec<u8>, Object)>) -> Result<()> {
        if dests.iter().any(|(name, _)| name.is_empty()) {
            return Err(Error::syntax(0, "a destination name is empty"));
        }
        if dests.iter().any(|(_, dest)| {
            !matches!(
                self.store().resolve(dest),
                Object::Array(_) | Object::Dict(_)
            )
        }) {
            return Err(Error::syntax(
                0,
                "a destination is not an array or dictionary",
            ));
        }
        let new: HashSet<Vec<u8>> = dests.iter().map(|(name, _)| name.clone()).collect();
        self.remove_named_destinations(&new)?;
        let catalog = self.catalog();
        let mut entries = match catalog
            .get(b"Names")
            .and_then(|n| self.store().resolve_dict(n))
            .and_then(|n| n.get(b"Dests").cloned())
        {
            Some(tree) => crate::document::name_tree(self.store(), &tree)?,
            None => Vec::new(),
        };
        entries.extend(dests);
        let catalog = self.with_name_tree(catalog, b"Dests", entries)?;
        self.set_catalog(catalog)
    }

    // ---- Viewer ------------------------------------------------------------

    /// The catalog entry `key` as a name, passed through `parse`.
    fn catalog_name<T>(&self, key: &[u8], parse: fn(&[u8]) -> Option<T>) -> Option<T> {
        match self.store().resolve(self.catalog().get(key)?) {
            Object::Name(n) => parse(n.as_bytes()),
            _ => None,
        }
    }

    fn set_catalog_name(&mut self, key: &str, value: Option<&str>) -> Result<()> {
        let mut catalog = self.catalog();
        match value {
            Some(v) => {
                catalog.insert(key, Name::from(v));
            }
            None => {
                catalog.remove(key.as_bytes());
            }
        }
        self.set_catalog(catalog)
    }

    /// What a viewer shows beside the page (`/PageMode`), if the document
    /// says.
    pub fn page_mode(&self) -> Option<PageMode> {
        self.catalog_name(b"PageMode", PageMode::from_name)
    }

    /// Sets `/PageMode`, or removes it with `None`.
    pub fn set_page_mode(&mut self, mode: Option<PageMode>) -> Result<()> {
        self.set_catalog_name("PageMode", mode.map(PageMode::as_str))
    }

    /// How a viewer lays pages out (`/PageLayout`), if the document says.
    pub fn page_layout(&self) -> Option<PageLayout> {
        self.catalog_name(b"PageLayout", PageLayout::from_name)
    }

    /// Sets `/PageLayout`, or removes it with `None`.
    pub fn set_page_layout(&mut self, layout: Option<PageLayout>) -> Result<()> {
        self.set_catalog_name("PageLayout", layout.map(PageLayout::as_str))
    }

    fn viewer_preferences_dict(&self) -> Dict {
        self.catalog()
            .get(b"ViewerPreferences")
            .and_then(|v| self.store().resolve_dict(v))
            .unwrap_or_default()
    }

    /// The document's viewer preferences; the default where it has none.
    pub fn viewer_preferences(&self) -> ViewerPreferences {
        let dict = self.viewer_preferences_dict();
        let get = |key: &[u8]| dict.get(key).map(|v| self.store().resolve(v));
        let flag = |key: &[u8]| get(key) == Some(Object::Bool(true));
        let name = |key: &[u8]| match get(key) {
            Some(Object::Name(n)) => Some(n.as_bytes().to_vec()),
            _ => None,
        };
        ViewerPreferences {
            hide_toolbar: flag(b"HideToolbar"),
            hide_menubar: flag(b"HideMenubar"),
            hide_window_ui: flag(b"HideWindowUI"),
            fit_window: flag(b"FitWindow"),
            center_window: flag(b"CenterWindow"),
            display_doc_title: flag(b"DisplayDocTitle"),
            right_to_left: name(b"Direction").as_deref() == Some(b"R2L"),
            print_actual_size: name(b"PrintScaling").as_deref() == Some(b"None"),
            after_full_screen: name(b"NonFullScreenPageMode").and_then(|n| PageMode::from_name(&n)),
            duplex: name(b"Duplex").and_then(|n| Duplex::from_name(&n)),
        }
    }

    /// Sets the document's viewer preferences. Entries at their default are
    /// removed, as is a dictionary left empty; entries
    /// [`ViewerPreferences`] does not cover are kept. An
    /// `after_full_screen` that §12.2 does not allow (full screen or
    /// attachments) is refused.
    pub fn set_viewer_preferences(&mut self, prefs: &ViewerPreferences) -> Result<()> {
        if matches!(
            prefs.after_full_screen,
            Some(PageMode::FullScreen | PageMode::Attachments)
        ) {
            return Err(Error::syntax(
                0,
                "not a page mode to show after full screen",
            ));
        }
        let mut dict = self.viewer_preferences_dict();
        let flag = |on: bool| on.then_some(Object::Bool(true));
        let name = |v: Option<&str>| v.map(|v| Object::Name(Name::from(v)));
        for (key, value) in [
            ("HideToolbar", flag(prefs.hide_toolbar)),
            ("HideMenubar", flag(prefs.hide_menubar)),
            ("HideWindowUI", flag(prefs.hide_window_ui)),
            ("FitWindow", flag(prefs.fit_window)),
            ("CenterWindow", flag(prefs.center_window)),
            ("DisplayDocTitle", flag(prefs.display_doc_title)),
            ("Direction", name(prefs.right_to_left.then_some("R2L"))),
            (
                "PrintScaling",
                name(prefs.print_actual_size.then_some("None")),
            ),
            (
                "NonFullScreenPageMode",
                name(prefs.after_full_screen.map(PageMode::as_str)),
            ),
            ("Duplex", name(prefs.duplex.map(Duplex::as_str))),
        ] {
            match value {
                Some(v) => {
                    dict.insert(key, v);
                }
                None => {
                    dict.remove(key.as_bytes());
                }
            }
        }
        let mut catalog = self.catalog();
        if dict.is_empty() {
            catalog.remove(b"ViewerPreferences");
        } else {
            catalog.insert("ViewerPreferences", dict);
        }
        self.set_catalog(catalog)
    }

    /// What happens when the document opens (`/OpenAction`), resolved: a
    /// destination array or an action dictionary.
    pub fn open_action(&self) -> Option<Object> {
        match self.store().resolve(self.catalog().get(b"OpenAction")?) {
            action @ (Object::Array(_) | Object::Dict(_)) => Some(action),
            _ => None,
        }
    }

    /// Sets `/OpenAction` to a destination array or an action dictionary,
    /// or removes it with `None`. Anything else is refused; a named
    /// destination goes in a `GoTo` action.
    pub fn set_open_action(&mut self, action: Option<Object>) -> Result<()> {
        let mut catalog = self.catalog();
        match action {
            Some(action) => {
                if !matches!(
                    self.store().resolve(&action),
                    Object::Array(_) | Object::Dict(_)
                ) {
                    return Err(Error::syntax(
                        0,
                        "an open action is a destination array or an action",
                    ));
                }
                catalog.insert("OpenAction", action);
            }
            None => {
                catalog.remove(b"OpenAction");
            }
        }
        self.set_catalog(catalog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_in_each_style() {
        for (n, expected) in [
            (1, "I"),
            (4, "IV"),
            (9, "IX"),
            (1994, "MCMXCIV"),
            (3999, "MMMCMXCIX"),
            (10_000, "10000"),
        ] {
            assert_eq!(roman(n), expected);
        }
        for (n, expected) in [
            (0, ""),
            (1, "A"),
            (26, "Z"),
            (27, "AA"),
            (52, "ZZ"),
            (53, "AAA"),
        ] {
            assert_eq!(letters(n), expected);
        }
    }

    #[test]
    fn a_huge_number_makes_a_short_label() {
        for style in [LabelStyle::UpperRoman, LabelStyle::LowerLetters] {
            let range = PageLabels::new(0, style).starting_at(u32::MAX);
            assert_eq!(range.label(1), "4294967296");
        }
    }
}
