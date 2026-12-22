//! PDF/UA, the accessible PDF profiles (DECISIONS.md D54): what a document
//! must have to claim one, checked before it is written.
//!
//! A profile is data: a table of [`Rule`]s, each a clause of its standard and
//! one of the [`Check`]s with its parameters. Another profile is another
//! table.

use std::fmt;

use otf_pdf_doc::{Info, ViewerPreferences};

use crate::tags::{Element, Kid, Tags, is_grouping};

/// An accessibility standard a document can be written to, for
/// [`PdfWriter::set_ua_profile`](crate::PdfWriter::set_ua_profile).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UaProfile {
    /// PDF/UA-1 (ISO 14289-1), for PDF 1.7.
    Ua1,
}

impl UaProfile {
    /// The part of ISO 14289, as the XMP metadata names it.
    pub const fn part(self) -> u32 {
        match self {
            UaProfile::Ua1 => 1,
        }
    }

    fn rules(self) -> &'static [Rule] {
        match self {
            UaProfile::Ua1 => UA1,
        }
    }
}

impl fmt::Display for UaProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PDF/UA-{}", self.part())
    }
}

/// One way a document falls short of a [`UaProfile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The clause of the standard, such as `7.3`.
    pub clause: &'static str,
    /// What it is about: an element, as `Figure "logo" on page 2` with pages
    /// counted from 1, or `the document`.
    pub element: String,
    /// What is wrong with it.
    pub problem: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} ({})", self.element, self.problem, self.clause)
    }
}

/// A requirement: the clause it comes from and how it is checked.
struct Rule {
    clause: &'static str,
    check: Check,
}

/// What a rule looks at.
enum Check {
    /// Some element holds content.
    Tagged,
    /// The document has a title.
    Title,
    /// Viewers show the title, not the file name.
    TitleShown,
    /// The document has a language.
    Language,
    /// Elements of these roles have alternate or actual text.
    Described(&'static [&'static str]),
    /// Headings start at `H1`, go one level deeper at a time, and are all
    /// numbered or all `H`.
    Headings,
    /// Tables have header cells, and header cells a scope.
    HeaderCells,
    /// Rows of a table have the same number of cells, spans counted.
    RegularTables,
    /// Elements of these roles have an ID.
    Identified(&'static [&'static str]),
    /// Elements of a role are only in elements of these.
    Parents(&'static [(&'static str, &'static [&'static str])]),
    /// Elements of a role hold only elements of these.
    Children(&'static [(&'static str, &'static [&'static str])]),
    /// Text and images are not directly in grouping elements.
    GroupsHoldNoContent,
    /// Links are in a `Link` element with a description.
    Links,
    /// Every glyph has its text, and none is `.notdef`.
    GlyphText,
}

const ROWS: &[&str] = &["Table", "THead", "TBody", "TFoot"];

/// ISO 14289-1. Fonts embedded, tab order, artifacts and the like have no
/// rule: the writer has no way not to meet them.
const UA1: &[Rule] = &[
    Rule {
        clause: "7.1",
        check: Check::Tagged,
    },
    Rule {
        clause: "7.1",
        check: Check::Title,
    },
    Rule {
        clause: "7.1",
        check: Check::TitleShown,
    },
    Rule {
        clause: "7.1",
        check: Check::GroupsHoldNoContent,
    },
    Rule {
        clause: "7.2",
        check: Check::Language,
    },
    Rule {
        clause: "7.2",
        check: Check::Parents(&[
            ("THead", &["Table"]),
            ("TBody", &["Table"]),
            ("TFoot", &["Table"]),
            ("TR", ROWS),
            ("TH", &["TR"]),
            ("TD", &["TR"]),
            ("LI", &["L"]),
            ("LBody", &["LI"]),
            ("TOCI", &["TOC"]),
        ]),
    },
    Rule {
        clause: "7.2",
        check: Check::Children(&[
            ("Table", &["TR", "THead", "TBody", "TFoot", "Caption"]),
            ("THead", &["TR"]),
            ("TBody", &["TR"]),
            ("TFoot", &["TR"]),
            ("TR", &["TH", "TD"]),
            ("L", &["L", "LI", "Caption"]),
            ("LI", &["Lbl", "LBody"]),
            ("TOC", &["TOC", "TOCI", "Caption"]),
        ]),
    },
    Rule {
        clause: "7.3",
        check: Check::Described(&["Figure"]),
    },
    Rule {
        clause: "7.4",
        check: Check::Headings,
    },
    Rule {
        clause: "7.5",
        check: Check::HeaderCells,
    },
    Rule {
        clause: "7.5",
        check: Check::RegularTables,
    },
    Rule {
        clause: "7.7",
        check: Check::Described(&["Formula"]),
    },
    Rule {
        clause: "7.9",
        check: Check::Identified(&["Note"]),
    },
    Rule {
        clause: "7.18.5",
        check: Check::Links,
    },
    Rule {
        clause: "7.21.7",
        check: Check::GlyphText,
    },
];

/// The document as the rules see it.
pub(crate) struct Audit<'a> {
    pub tags: &'a Tags,
    pub info: Option<&'a Info>,
    pub lang: Option<&'a str>,
    pub viewer: &'a ViewerPreferences,
    /// Glyphs without text: where, and what is wrong.
    pub glyphs: &'a [(String, &'static str)],
}

/// Everything in `audit` that breaks a rule of `profile`, by rule and then
/// in reading order.
pub(crate) fn check(profile: UaProfile, audit: &Audit<'_>) -> Vec<Violation> {
    let order = audit.reading_order();
    let mut out = Vec::new();
    for rule in profile.rules() {
        let mut found = Vec::new();
        audit.run(&rule.check, &order, &mut found);
        out.extend(found.into_iter().map(|(element, problem)| Violation {
            clause: rule.clause,
            element,
            problem,
        }));
    }
    out
}

/// An element and the role of the one it is in.
type InOrder<'a> = (usize, &'a Element, Option<&'a Element>);

type Found = Vec<(String, String)>;

impl<'a> Audit<'a> {
    fn element(&self, index: usize) -> Option<&'a Element> {
        self.tags.elements.get(index)
    }

    /// Every element, in reading order, with its parent.
    fn reading_order(&self) -> Vec<InOrder<'a>> {
        let mut out = Vec::with_capacity(self.tags.elements.len());
        let mut stack = vec![(0usize, None)];
        while let Some((index, parent)) = stack.pop() {
            let Some(e) = self.element(index) else {
                continue;
            };
            out.push((index, e, parent));
            for kid in e.kids.iter().rev() {
                if let Kid::Element(kid) = kid {
                    stack.push((*kid, Some(e)));
                }
            }
        }
        out
    }

    fn kids(&self, e: &'a Element) -> impl Iterator<Item = (usize, &'a Element)> + '_ {
        e.kids.iter().filter_map(|k| match k {
            Kid::Element(index) => Some((*index, self.element(*index)?)),
            _ => None,
        })
    }

    fn run(&self, check: &Check, order: &[InOrder<'a>], out: &mut Found) {
        let mut document = |problem: &str| out.push(("the document".into(), problem.into()));
        match check {
            Check::Tagged => {
                let content = |e: &Element| {
                    e.kids
                        .iter()
                        .any(|k| matches!(k, Kid::Content { .. } | Kid::Link(_)))
                };
                if !order.iter().any(|(_, e, _)| content(e)) {
                    document("has no tagged content");
                }
            }
            Check::Title => {
                let title = self.info.and_then(|i| i.title.as_deref());
                if title.is_none_or(|t| t.trim().is_empty()) {
                    document("has no title (PdfWriter::set_info)");
                }
            }
            Check::TitleShown => {
                if !self.viewer.display_doc_title {
                    document(
                        "does not show its title in the window \
                         (ViewerPreferences::display_doc_title)",
                    );
                }
            }
            Check::Language => {
                if self.lang.is_none() {
                    document("has no language (PdfWriter::set_lang)");
                }
            }
            Check::Described(roles) => {
                for (_, e, _) in order.iter().filter(|(_, e, _)| roles.contains(&&*e.role)) {
                    let has = |t: &Option<String>| t.as_ref().is_some_and(|t| !t.trim().is_empty());
                    if !has(&e.alt) && !has(&e.attributes.actual_text) {
                        let decorative = if e.alt.is_some() {
                            "; tag a decoration as an Artifact"
                        } else {
                            ""
                        };
                        out.push((e.describe(), format!("has no alternate text{decorative}")));
                    }
                }
            }
            Check::Headings => headings(order, out),
            Check::HeaderCells => self.header_cells(order, out),
            Check::RegularTables => {
                for (_, table, _) in order.iter().filter(|(_, e, _)| e.role == "Table") {
                    self.regular_table(table, out);
                }
            }
            Check::Identified(roles) => {
                for (_, e, _) in order {
                    if roles.contains(&&*e.role) && e.id.is_none() {
                        out.push((e.describe(), "has no ID".into()));
                    }
                }
            }
            Check::Parents(table) => {
                for (_, e, parent) in order {
                    let Some((_, allowed)) = table.iter().find(|(role, _)| *role == e.role) else {
                        continue;
                    };
                    let parent = parent.map_or("Document", |p| &p.role);
                    if !allowed.contains(&parent) {
                        out.push((
                            e.describe(),
                            format!("is in a {parent}, not in a {}", allowed.join(" or ")),
                        ));
                    }
                }
            }
            Check::Children(table) => {
                for (_, e, parent) in order {
                    let Some(parent) = parent else { continue };
                    if let Some((role, allowed)) =
                        table.iter().find(|(role, _)| *role == parent.role)
                        && !allowed.contains(&&*e.role)
                    {
                        out.push((
                            e.describe(),
                            format!("is in a {role}, which holds only {}", allowed.join(", ")),
                        ));
                    }
                }
            }
            Check::GroupsHoldNoContent => {
                for (_, e, _) in order.iter().filter(|(_, e, _)| is_grouping(&e.role)) {
                    if e.kids.iter().any(|k| matches!(k, Kid::Content { .. })) {
                        out.push((
                            e.describe(),
                            "has text or an image directly in it, not in an element \
                             such as P or Figure"
                                .into(),
                        ));
                    }
                }
            }
            Check::Links => {
                for (index, e, _) in order {
                    if e.kids.iter().any(|k| matches!(k, Kid::Link(_)))
                        && self.tags.description(*index).is_empty()
                    {
                        out.push((
                            e.describe(),
                            "has no text to describe the link \
                             (PdfWriter::add_tagged_link ties a link to its text)"
                                .into(),
                        ));
                    }
                }
            }
            Check::GlyphText => {
                for (element, problem) in self.glyphs {
                    out.push((element.clone(), (*problem).into()));
                }
            }
        }
    }

    fn header_cells(&self, order: &[InOrder<'a>], out: &mut Found) {
        // The innermost table around each cell is what has it.
        for (_, table, _) in order.iter().filter(|(_, e, _)| e.role == "Table") {
            let mut rows = Vec::new();
            self.rows(table, &mut rows);
            let headed = rows
                .iter()
                .flat_map(|r| self.kids(r))
                .any(|(_, c)| c.role == "TH");
            if !headed {
                out.push((table.describe(), "has no header cell (TH)".into()));
            }
        }
        for (_, e, _) in order {
            if e.role == "TH" && e.attributes.scope.is_none() {
                out.push((
                    e.describe(),
                    "has no scope (PdfWriter::set_tag_attributes)".into(),
                ));
            }
        }
    }

    /// The rows of `table`, in and out of its row groups.
    fn rows(&self, table: &'a Element, out: &mut Vec<&'a Element>) {
        for (_, kid) in self.kids(table) {
            match kid.role.as_str() {
                "TR" => out.push(kid),
                "THead" | "TBody" | "TFoot" => {
                    out.extend(self.kids(kid).map(|(_, r)| r).filter(|r| r.role == "TR"));
                }
                _ => {}
            }
        }
    }

    /// Lays the cells out as a grid: every row must fill the same columns.
    fn regular_table(&self, table: &'a Element, out: &mut Found) {
        let mut rows = Vec::new();
        self.rows(table, &mut rows);
        let mut width = None;
        // For each column, how many more rows a cell above reaches into.
        let mut above: Vec<u32> = Vec::new();
        for row in &rows {
            let mut column = 0;
            for (_, cell) in self.kids(row) {
                while above.get(column).is_some_and(|n| *n > 0) {
                    column += 1;
                }
                let reach = cell.attributes.row_span.unwrap_or(1);
                for _ in 0..cell.attributes.col_span.unwrap_or(1) {
                    if above.len() <= column {
                        above.resize(column + 1, 0);
                    }
                    if let Some(n) = above.get_mut(column) {
                        if *n > 0 {
                            out.push((
                                cell.describe(),
                                "overlaps a cell spanning down from a row above".into(),
                            ));
                            return;
                        }
                        *n = reach;
                    }
                    column += 1;
                }
            }
            let filled = above.iter().filter(|n| **n > 0).count();
            let expected = *width.get_or_insert(filled);
            if filled != expected {
                out.push((
                    row.describe(),
                    format!("has {filled} columns where the table's first row has {expected}"),
                ));
                return;
            }
            for n in &mut above {
                *n = n.saturating_sub(1);
            }
        }
        if above.iter().any(|n| *n > 0) {
            out.push((
                table.describe(),
                "has a cell spanning past its last row".into(),
            ));
        }
    }
}

fn headings(order: &[InOrder<'_>], out: &mut Found) {
    let mut last = 0;
    let mut plain = false;
    for (_, e, _) in order {
        let level = match e.role.as_str() {
            "H" => {
                if last > 0 {
                    out.push((e.describe(), "is mixed with numbered headings".into()));
                }
                plain = true;
                continue;
            }
            "H1" => 1,
            "H2" => 2,
            "H3" => 3,
            "H4" => 4,
            "H5" => 5,
            "H6" => 6,
            _ => continue,
        };
        if plain {
            out.push((e.describe(), "is mixed with unnumbered headings (H)".into()));
        }
        if level > last + 1 {
            out.push((
                e.describe(),
                match last {
                    0 => "is the first heading, which must be an H1".into(),
                    _ => format!("follows an H{last}, skipping a level"),
                },
            ));
        }
        last = level;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_profile_has_rules_with_clauses() {
        assert_eq!(UaProfile::Ua1.to_string(), "PDF/UA-1");
        for rule in UaProfile::Ua1.rules() {
            assert!(rule.clause.starts_with("7."), "{}", rule.clause);
        }
    }

    #[test]
    fn violations_read_as_sentences() {
        let v = Violation {
            clause: "7.3",
            element: "Figure on page 1".into(),
            problem: "has no alternate text".into(),
        };
        assert_eq!(
            v.to_string(),
            "Figure on page 1 has no alternate text (7.3)"
        );
    }
}
