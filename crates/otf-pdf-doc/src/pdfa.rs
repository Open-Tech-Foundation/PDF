//! PDF/A, the archival profiles (ISO 19005-1, -2 and -3): the claim in the XMP
//! metadata, and an audit of what the profiles forbid that can be seen in a
//! document's objects.
//!
//! The rules are data: a clause, what is wrong, and a test of one
//! dictionary. Page content is not read, so colours and glyphs are for
//! whoever writes it to check, as `PdfWriter` does.

use std::collections::HashSet;
use std::fmt;

use otf_pdf_syntax::{Dict, Error, ObjId, Object, Result, Version};

use crate::document::Document;
use crate::save::{SaveMode, SaveOptions};
use crate::store::Store;

/// A PDF/A profile: a part of ISO 19005 and a conformance level.
///
/// Parts 2 and 3 are the same but for attachments: part 2 takes only PDF/A
/// files, part 3 any. Part 1 is older and stricter: it is PDF 1.4 without
/// transparency, layers or attachments, saved with
/// [`SaveOptions::for_pdfa`]. Level B keeps the look of the pages, U adds that all
/// text has Unicode, and A that the document is tagged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PdfA {
    /// PDF/A-1b.
    A1b,
    /// PDF/A-1a.
    A1a,
    /// PDF/A-2b.
    A2b,
    /// PDF/A-2u.
    A2u,
    /// PDF/A-2a.
    A2a,
    /// PDF/A-3b.
    A3b,
    /// PDF/A-3u.
    A3u,
    /// PDF/A-3a.
    A3a,
}

impl PdfA {
    /// Every profile.
    pub const ALL: [PdfA; 8] = [
        PdfA::A1b,
        PdfA::A1a,
        PdfA::A2b,
        PdfA::A2u,
        PdfA::A2a,
        PdfA::A3b,
        PdfA::A3u,
        PdfA::A3a,
    ];

    /// The part of ISO 19005: 1, 2 or 3.
    pub const fn part(self) -> u32 {
        match self {
            PdfA::A1b | PdfA::A1a => 1,
            PdfA::A2b | PdfA::A2u | PdfA::A2a => 2,
            PdfA::A3b | PdfA::A3u | PdfA::A3a => 3,
        }
    }

    /// The conformance level, as the XMP metadata names it: `B`, `U` or `A`.
    pub const fn level(self) -> &'static str {
        match self {
            PdfA::A1b | PdfA::A2b | PdfA::A3b => "B",
            PdfA::A2u | PdfA::A3u => "U",
            PdfA::A1a | PdfA::A2a | PdfA::A3a => "A",
        }
    }

    /// Whether all text must have Unicode: levels U and A.
    pub const fn needs_unicode(self) -> bool {
        !matches!(self, PdfA::A1b | PdfA::A2b | PdfA::A3b)
    }

    /// Whether the document must be tagged: level A.
    pub const fn needs_tags(self) -> bool {
        matches!(self, PdfA::A1a | PdfA::A2a | PdfA::A3a)
    }

    pub(crate) fn from_claim(part: &str, level: &str) -> Option<PdfA> {
        PdfA::ALL.into_iter().find(|p| {
            part.trim().parse() == Ok(p.part()) && level.trim().eq_ignore_ascii_case(p.level())
        })
    }
}

impl fmt::Display for PdfA {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PDF/A-{}{}", self.part(), self.level().to_lowercase())
    }
}

/// One way a document falls short of a standard it is written to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The clause of the standard, such as `7.3`.
    pub clause: &'static str,
    /// What it is about: an element, as `Figure "logo" on page 2` with pages
    /// counted from 1, `object 12`, or `the document`.
    pub element: String,
    /// What is wrong with it.
    pub problem: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} ({})", self.element, self.problem, self.clause)
    }
}

/// A dictionary being checked.
struct View<'a> {
    store: &'a Store,
    dict: &'a Dict,
    /// Whether it is a stream's.
    stream: bool,
}

impl View<'_> {
    fn get(&self, key: &[u8]) -> Option<Object> {
        match self.store.resolve(self.dict.get(key)?) {
            Object::Null => None,
            value => Some(value),
        }
    }

    fn name(&self, key: &[u8]) -> Option<Vec<u8>> {
        match self.get(key)? {
            Object::Name(n) => Some(n.as_bytes().to_vec()),
            _ => None,
        }
    }

    fn is(&self, key: &[u8], values: &[&[u8]]) -> bool {
        self.name(key).is_some_and(|n| values.contains(&&*n))
    }

    fn has(&self, keys: &[&[u8]]) -> bool {
        keys.iter().any(|k| self.get(k).is_some())
    }

    fn is_true(&self, key: &[u8]) -> bool {
        self.get(key).and_then(|v| v.as_bool()) == Some(true)
    }

    fn is_annotation(&self) -> bool {
        self.is(b"Type", &[b"Annot"])
            || (self.dict.contains_key(b"Rect") && self.dict.contains_key(b"Subtype"))
    }

    /// Whether it is an action of a kind in `kinds`. Structure elements
    /// have an `/S` too.
    fn is_action(&self, kinds: &[&[u8]]) -> bool {
        !self.is(b"Type", &[b"StructElem"]) && self.is(b"S", kinds)
    }

    /// Whether one of the stream's filters is in `filters`.
    fn filtered_by(&self, filters: &[&[u8]]) -> bool {
        let named = |o: &Object| o.as_name().is_some_and(|n| filters.contains(&n));
        match self.get(b"Filter") {
            Some(Object::Array(items)) => items.iter().any(|i| named(&self.store.resolve(i))),
            Some(other) => named(&other),
            None => false,
        }
    }
}

struct Rule {
    /// The clause in parts 2 and 3; none if they allow it.
    clause: Option<&'static str>,
    /// The clause in part 1; none if it says nothing of it.
    first: Option<&'static str>,
    problem: &'static str,
    broken: fn(&View<'_>) -> bool,
}

/// What the parts forbid of any dictionary. The clauses are the same in parts
/// 2 and 3.
const RULES: &[Rule] = &[
    Rule {
        clause: Some("6.1.7.1"),
        first: Some("6.1.7"),
        problem: "keeps its data in another file",
        broken: |v| v.stream && v.has(&[b"F", b"FFilter", b"FDecodeParms"]),
    },
    Rule {
        clause: Some("6.1.7.2"),
        first: Some("6.1.10"),
        problem: "is compressed with LZW or has a Crypt filter",
        broken: |v| v.stream && v.filtered_by(&[b"LZWDecode", b"LZW", b"Crypt"]),
    },
    Rule {
        clause: Some("6.2.5"),
        first: Some("6.2.8"),
        problem: "has a transfer function or a halftone phase",
        broken: |v| {
            v.is(b"Type", &[b"ExtGState"])
                && (v.has(&[b"TR", b"HTP"]) || (v.has(&[b"TR2"]) && !v.is(b"TR2", &[b"Default"])))
        },
    },
    Rule {
        clause: Some("6.2.5"),
        first: None,
        problem: "is a halftone with a name, or not of type 1 or 5",
        broken: |v| {
            v.get(b"HalftoneType")
                .is_some_and(|t| !matches!(t.as_int(), Some(1 | 5)) || v.has(&[b"HalftoneName"]))
        },
    },
    Rule {
        clause: Some("6.2.8"),
        first: Some("6.2.4"),
        problem: "is an image with interpolation, alternates or OPI data",
        broken: |v| {
            v.stream
                && v.is(b"Subtype", &[b"Image"])
                && (v.is_true(b"Interpolate") || v.has(&[b"Alternates", b"OPI"]))
        },
    },
    Rule {
        clause: Some("6.2.9"),
        first: Some("6.2.5"),
        problem: "is PostScript or refers to another file's page",
        broken: |v| {
            v.stream
                && (v.is(b"Subtype", &[b"PS"])
                    || v.is(b"Subtype2", &[b"PS"])
                    || (v.is(b"Subtype", &[b"Form"]) && v.has(&[b"Ref", b"OPI", b"PS"])))
        },
    },
    Rule {
        clause: Some("6.2.11.4"),
        first: Some("6.3.4"),
        problem: "is a font that is not embedded",
        broken: |v| {
            v.is(b"Type", &[b"Font"])
                && v.is(
                    b"Subtype",
                    &[
                        b"Type1",
                        b"MMType1",
                        b"TrueType",
                        b"CIDFontType0",
                        b"CIDFontType2",
                    ],
                )
                && !v
                    .get(b"FontDescriptor")
                    .and_then(|d| d.as_dict().cloned())
                    .is_some_and(|d| {
                        [&b"FontFile"[..], b"FontFile2", b"FontFile3"]
                            .iter()
                            .any(|k| {
                                matches!(
                                    d.get(k).map(|f| v.store.resolve(f)),
                                    Some(Object::Stream(_))
                                )
                            })
                    })
        },
    },
    Rule {
        clause: Some("6.3.1"),
        first: Some("6.5.2"),
        problem: "is an annotation with sound, video or 3D content",
        broken: |v| {
            v.is_annotation()
                && v.is(
                    b"Subtype",
                    &[b"3D", b"Sound", b"Screen", b"Movie", b"RichMedia"],
                )
        },
    },
    Rule {
        clause: Some("6.3.2"),
        first: Some("6.5.3"),
        problem: "is an annotation that is hidden or does not print",
        broken: |v| {
            const HIDDEN: i64 = 1 | 2 | 32 | 256; // Invisible, Hidden, NoView, ToggleNoView
            const PRINT: i64 = 4;
            v.is_annotation()
                && !v.is(b"Subtype", &[b"Popup"])
                && v.get(b"F")
                    .and_then(|f| f.as_int())
                    .is_none_or(|f| f & PRINT == 0 || f & HIDDEN != 0)
        },
    },
    Rule {
        clause: Some("6.4"),
        first: Some("6.9"),
        problem: "is a form with XFA or without appearances",
        broken: |v| {
            v.dict.contains_key(b"Fields") && (v.has(&[b"XFA"]) || v.is_true(b"NeedAppearances"))
        },
    },
    Rule {
        clause: Some("6.5.1"),
        first: Some("6.6.1"),
        problem: "is JavaScript or another action that is not allowed",
        broken: |v| {
            v.is_action(&[
                b"JavaScript",
                b"Launch",
                b"Sound",
                b"Movie",
                b"ResetForm",
                b"ImportData",
                b"Hide",
                b"SetOCGState",
                b"Rendition",
                b"Trans",
                b"GoTo3DView",
                // Obsolete, and named by the standard.
                b"SetState",
                b"NOP",
            ]) || (v.is_action(&[b"Named"])
                && !v.is(b"N", &[b"NextPage", b"PrevPage", b"FirstPage", b"LastPage"]))
        },
    },
    Rule {
        clause: Some("6.5.2"),
        first: Some("6.6.2"),
        problem: "has actions run by events (/AA)",
        broken: |v| !v.stream && v.has(&[b"AA"]),
    },
    Rule {
        clause: Some("6.10"),
        first: None,
        problem: "has alternate presentations or presentation steps",
        broken: |v| v.has(&[b"AlternatePresentations", b"PresSteps"]),
    },
    Rule {
        clause: None,
        first: Some("6.4"),
        problem: "is a graphics state with a soft mask, which is transparency",
        broken: |v| {
            v.is(b"Type", &[b"ExtGState"]) && v.has(&[b"SMask"]) && !v.is(b"SMask", &[b"None"])
        },
    },
    Rule {
        clause: None,
        first: Some("6.4"),
        problem: "is a graphics state with a blend mode, which is transparency",
        broken: |v| {
            v.is(b"Type", &[b"ExtGState"])
                && v.has(&[b"BM"])
                && !v.is(b"BM", &[b"Normal", b"Compatible"])
        },
    },
    Rule {
        clause: None,
        first: Some("6.4"),
        problem: "is a graphics state with an opacity below 1, which is transparency",
        broken: |v| {
            v.is(b"Type", &[b"ExtGState"])
                && [&b"CA"[..], b"ca"].iter().any(|k| {
                    v.get(k)
                        .and_then(|a| a.as_f64())
                        .is_some_and(|a| (a - 1.0).abs() > 1e-6)
                })
        },
    },
    Rule {
        clause: None,
        first: Some("6.4"),
        problem: "is an image with a soft mask, which is transparency",
        broken: |v| v.stream && v.has(&[b"SMask"]),
    },
    Rule {
        clause: None,
        first: Some("6.4"),
        problem: "is a transparency group",
        broken: |v| v.is(b"S", &[b"Transparency"]) && !v.is(b"Type", &[b"StructElem"]),
    },
    Rule {
        clause: None,
        first: Some("6.1.11"),
        problem: "is or holds an attachment, which PDF/A-1 does not allow",
        broken: |v| v.has(&[b"EF", b"EmbeddedFiles"]),
    },
    Rule {
        clause: None,
        first: Some("6.1.13"),
        problem: "has optional content (layers)",
        broken: |v| v.has(&[b"OCProperties"]),
    },
    Rule {
        clause: None,
        first: Some("6.5.2"),
        problem: "is an annotation of a kind PDF/A-1 does not have",
        broken: |v| {
            v.is(b"Type", &[b"Annot"])
                && !v.is(
                    b"Subtype",
                    &[
                        b"Text",
                        b"Link",
                        b"FreeText",
                        b"Line",
                        b"Square",
                        b"Circle",
                        b"Highlight",
                        b"Underline",
                        b"Squiggly",
                        b"StrikeOut",
                        b"Stamp",
                        b"Ink",
                        b"Popup",
                        b"Widget",
                        b"PrinterMark",
                        b"TrapNet",
                    ],
                )
        },
    },
    Rule {
        clause: None,
        first: Some("6.1.1"),
        problem: "is an OpenType font file or a JPEG 2000 image, which PDF 1.4 does not have",
        broken: |v| {
            v.stream && (v.is(b"Subtype", &[b"OpenType"]) || v.filtered_by(&[b"JPXDecode"]))
        },
    },
    Rule {
        clause: None,
        first: Some("6.3.5"),
        problem: "is a subset of a CID font without the list of its glyphs (/CIDSet)",
        broken: |v| {
            v.is(b"Subtype", &[b"CIDFontType0", b"CIDFontType2"])
                && v.name(b"BaseFont").is_some_and(|n| n.get(6) == Some(&b'+'))
                && v.get(b"FontDescriptor")
                    .is_some_and(|d| d.as_dict().is_some_and(|d| !d.contains_key(b"CIDSet")))
        },
    },
];

/// The longest name allowed, in bytes.
const MAX_NAME: usize = 127;

/// What the limits of an implementation (Annex C of PDF 1.4) allow in part
/// 1: entries of an array, of a dictionary, and the size of a real.
const MAX_ARRAY: usize = 8191;
const MAX_DICT: usize = 4095;
const MAX_REAL: f64 = 32767.0;

impl Document {
    /// The PDF/A profile the document's XMP metadata claims, if it is one
    /// of [`PdfA`]'s.
    pub fn pdfa(&self) -> Option<PdfA> {
        crate::xmp::pdfa(&self.xmp_metadata().ok()??)
    }

    /// Claims conformance with `profile` in the XMP metadata, or withdraws
    /// the claim with `None`.
    ///
    /// While this document claims a profile set here, it is saved only if
    /// [`pdfa_violations`](Self::pdfa_violations) finds nothing and the
    /// save options are allowed (no encryption, PDF 1.7; for part 1 those of
    /// [`SaveOptions::for_pdfa`]) and there is an
    /// output intent with a colour profile, since nothing here can tell that
    /// the pages do without: otherwise saving is [`Error::NotPdfA`]. That catches edits made after the claim. A
    /// document opened with a claim is not held to it.
    ///
    /// It does not make a document conform: colours, fonts' glyphs and
    /// whatever else is in page content are not checked.
    /// `PdfWriter::set_pdfa_profile` in `otf-pdf-write` checks those too.
    pub fn set_pdfa(&mut self, profile: Option<PdfA>) -> Result<()> {
        let info = self.info();
        self.write_xmp(
            &info,
            &crate::xmp::Claims {
                pdfa: Some(profile),
                ..Default::default()
            },
        )?;
        self.pdfa = profile;
        Ok(())
    }

    /// What in the document's objects `profile` forbids: content kept in
    /// other files, fonts not embedded, JavaScript and other actions,
    /// hidden annotations and attachments the part does not take, and in
    /// part 1 transparency. Page
    /// content is not read, so nothing found is not proof, and a font that
    /// is there but draws nothing, which PDF/A lets be, is reported.
    pub fn pdfa_violations(&self, profile: PdfA) -> Result<Vec<Violation>> {
        let store = self.store();
        let mut found = Vec::new();
        let part1 = profile.part() == 1;
        let (tagging, limits, longest) = if part1 {
            ("6.8", "6.1.12", 65535)
        } else {
            ("6.7", "6.1.13", 32767)
        };
        let mut report = |clause, element: String, problem: &str| {
            found.push(Violation {
                clause,
                element,
                problem: problem.to_owned(),
            });
        };
        if profile.needs_tags() && !self.is_tagged() {
            report(tagging, "the document".into(), "is not tagged");
        }

        // Every object reachable, each once. `at` is the object something
        // direct is in.
        let mut seen: HashSet<ObjId> = HashSet::new();
        let mut attached: Vec<Option<ObjId>> = Vec::new();
        let mut associated: HashSet<ObjId> = HashSet::new();
        let mut stack: Vec<(Option<ObjId>, Object)> = [&b"Root"[..], b"Info"]
            .iter()
            .filter_map(|k| Some((None, store.trailer().get(k)?.clone())))
            .collect();
        while let Some((at, object)) = stack.pop() {
            let named = |at: Option<ObjId>| match at {
                Some(id) => format!("object {}", id.num),
                None => "the document".to_owned(),
            };
            let (dict, stream) = match object {
                Object::Ref(id) => {
                    if seen.insert(id)
                        && let Ok(object) = store.get(id)
                    {
                        store.limits().charge(1)?;
                        stack.push((Some(id), (*object).clone()));
                    }
                    continue;
                }
                Object::Array(items) => {
                    if part1 && items.len() > MAX_ARRAY {
                        report(limits, named(at), "has an array of over 8191 entries");
                    }
                    stack.extend(items.into_iter().map(|i| (at, i)));
                    continue;
                }
                Object::String(s) if s.bytes.len() > longest => {
                    let problem = format!("has a string over {longest} bytes");
                    report(limits, named(at), &problem);
                    continue;
                }
                Object::Name(n) if n.as_bytes().len() > MAX_NAME => {
                    report(limits, named(at), "has a name over 127 bytes");
                    continue;
                }
                Object::Real(r) if part1 && r.abs() > MAX_REAL => {
                    report(limits, named(at), "has a number beyond 32767");
                    continue;
                }
                Object::Dict(d) => (d, false),
                Object::Stream(s) => (s.dict, true),
                _ => continue,
            };
            let view = View {
                store,
                dict: &dict,
                stream,
            };
            for rule in RULES {
                let clause = if part1 { rule.first } else { rule.clause };
                if let Some(clause) = clause
                    && (rule.broken)(&view)
                {
                    report(clause, named(at), rule.problem);
                }
            }
            if part1 && dict.len() > MAX_DICT {
                report(limits, named(at), "has over 4095 entries");
            }
            if let Some(files) = dict.get(b"AF") {
                match store.resolve(files) {
                    Object::Array(items) => {
                        associated.extend(items.iter().filter_map(|i| i.as_ref()))
                    }
                    _ => associated.extend(files.as_ref()),
                }
            }
            if !part1 && view.has(&[b"EF"]) {
                if profile.part() == 2 {
                    report(
                        "6.8",
                        named(at),
                        "is an attachment, which PDF/A-2 allows only of PDF/A files; \
                         PDF/A-3 takes any",
                    );
                } else if !view.has(&[b"AFRelationship"]) {
                    report(
                        "6.8",
                        named(at),
                        "is an attachment that does not say how it relates to the \
                         document (AttachmentOptions::relationship)",
                    );
                } else {
                    attached.push(at);
                }
            }
            if !part1 && view.is(b"Type", &[b"EmbeddedFile"]) && !view.has(&[b"Subtype"]) {
                report(
                    "6.8",
                    named(at),
                    "is an attachment without a MIME type (AttachmentOptions::mime_type)",
                );
            }
            stack.extend(dict.iter().map(|(_, v)| (at, v.clone())));
            if dict.iter().any(|(k, _)| k.as_bytes().len() > MAX_NAME) {
                report(limits, named(at), "has a name over 127 bytes");
            }
        }
        for at in attached {
            if at.is_none_or(|id| !associated.contains(&id)) {
                report(
                    "6.8",
                    at.map_or("the document".into(), |id| format!("object {}", id.num)),
                    "is an attachment nothing in the document is associated with (/AF)",
                );
            }
        }
        Ok(found)
    }

    fn has_pdfa_intent(&self) -> bool {
        let store = self.store();
        let Some(Object::Array(intents)) = self
            .catalog()
            .get(b"OutputIntents")
            .map(|i| store.resolve(i))
        else {
            return false;
        };
        intents.iter().any(|i| {
            store.resolve_dict(i).is_some_and(|d| {
                d.get_name(b"S") == Some(b"GTS_PDFA1")
                    && matches!(
                        d.get(b"DestOutputProfile").map(|p| store.resolve(p)),
                        Some(Object::Stream(_))
                    )
            })
        })
    }

    /// Refuses to save a document that claims, by [`set_pdfa`](Self::set_pdfa),
    /// what it would not be.
    pub(crate) fn check_pdfa(&self, options: &SaveOptions) -> Result<()> {
        let Some(profile) = self.pdfa else {
            return Ok(());
        };
        let mut problems: Vec<String> = self
            .pdfa_violations(profile)?
            .iter()
            .map(Violation::to_string)
            .collect();
        if !self.has_pdfa_intent() {
            problems
                .push("the document has no output intent with a colour profile (6.2.4.3)".into());
        }
        let full = matches!(options.mode, SaveMode::Full);
        if options.encryption.is_some() || (!full && self.is_encrypted()) {
            problems.push("the document is encrypted (6.1.3)".into());
        }
        if profile.part() == 1 {
            if !full {
                problems.push(
                    "the document is saved incrementally, which keeps the file structure \
                     it had (6.1.4)"
                        .into(),
                );
            } else if options.object_streams || options.version > Version::new(1, 4) {
                problems.push(
                    "the document is PDF 1.4 without object streams only when saved with \
                     SaveOptions::for_pdfa (6.1.4)"
                        .into(),
                );
            }
        } else if full && options.version > Version::V1_7 {
            problems.push(format!(
                "the document is PDF {}, not 1.7 (6.1.2)",
                options.version
            ));
        }
        if problems.is_empty() {
            return Ok(());
        }
        Err(Error::NotPdfA(format!(
            "not {profile}: {}",
            problems.join("; ")
        )))
    }
}
