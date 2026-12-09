# otf-pdf compared with other Rust PDF crates

Surveyed **2026-12-09**. Versions and dates are from crates.io on that day. Capabilities come from each crate's published README and docs and from its published source at the version shown (grepped, not built or run). A claim we could not confirm is marked "not stated". Crates move fast: recheck a row before relying on it, and redo this survey before each release.

otf-pdf's creation features (`write`) are on `main` and **not yet released**: crates.io has otf-pdf 0.2.0 (2026-11-03), which reads, edits, saves and extracts but does not create.

## The crates compared

The five pure-Rust crates closest to ours in scope, by current use:

| Crate | Version (date) | Downloads, last 90 days | Licence | MSRV | What it is |
|---|---|---|---|---|---|
| **otf-pdf** (ours) | 0.2.0 (2026-11-03), `main` ahead | new | Apache-2.0 | 1.98.1 | Read, repair, edit, save, encrypt, sanitize, extract text, create from 2D-Engine scenes |
| [lopdf](https://crates.io/crates/lopdf) | 0.48.0 (2026-12-04) | 18.6 M | MIT | 1.88 | Object-level reading and writing; the most used PDF crate |
| [hayro](https://crates.io/crates/hayro) family | 0.10.0 (2026-12-07) | 5.8 M | MIT/Apache | 1.92 | Reading (`hayro-syntax`), interpreting (`hayro-interpret`), rasterizing (`hayro`), SVG (`hayro-svg`) |
| [krilla](https://crates.io/crates/krilla) | 0.8.2 (2026-06-04) | 3.2 M | MIT/Apache | 1.92 | High-level creation on `pdf-writer`; Typst's PDF backend |
| [printpdf](https://crates.io/crates/printpdf) | 0.13.1 (2026-12-03) | 1.9 M | MIT and BSD-3 | 1.88 | Creation, with experimental reading, HTML layout and SVG rendering; built on lopdf |
| [pdf_oxide](https://crates.io/crates/pdf_oxide) | 0.3.78 (2026-09-08) | 1.1 M | MIT/Apache | 1.88 | Fast extraction (text, Markdown), with editing, forms, creation, rendering and signatures behind features; bindings for 19 languages |

Also watched, not in the table:

- **[oxidize-pdf](https://crates.io/crates/oxidize-pdf)** 5.7.0 (MIT): parsing, generation, encryption, PDF/A validation, signature verification and RAG-oriented extraction. It doesn't rasterize pages.
- **[pdfluent](https://crates.io/crates/pdfluent)** 1.6.0, new in May 2026: a **commercial** pure-Rust SDK (signing, PDF/A, redaction, XFA), with a free validator crate, [pdf-compliance](https://crates.io/crates/pdf-compliance). It is the closest to our full plan, but not open source.
- **[pdfium-render](https://crates.io/crates/pdfium-render)** 0.9.7: bindings to Chrome's C++ PDFium. Complete, but not Rust underneath.
- **[pdf-writer](https://crates.io/crates/pdf-writer)** 0.15.0: the low-level writer under krilla.
- **[pdf-extract](https://crates.io/crates/pdf-extract)** 0.12.1: basic text extraction on lopdf.
- **[pdf](https://crates.io/crates/pdf)** (pdf-rs) 0.10.0: a reader, now slow-moving.

## Feature by feature

✅ yes · ⚠️ partial, low-level, or experimental · ❌ no · — not the crate's purpose · ❔ not stated

### Reading, repair, security

| | otf-pdf | lopdf | hayro | krilla | printpdf | pdf_oxide |
|---|---|---|---|---|---|---|
| Parse PDF 1.0–2.0, xref and object streams | ✅ | ✅ | ✅ | — | ⚠️ via lopdf | ✅ |
| Repair broken files | ✅ every repair reported as a diagnostic | ⚠️ some xref rebuilding | ✅ best effort | — | ⚠️ via lopdf | ✅ xref reconstruction |
| Decrypt RC4, AES-128, AES-256 | ✅ R2–R6, user and owner | ✅ incl. R6 | ✅ | — | ⚠️ via lopdf | ✅ |
| Encrypt on save | ✅ AES-256 only (legacy never written) | ✅ | — | ❌ | ⚠️ via lopdf | ✅ |
| Sanitize (strip JavaScript, actions, attachments, metadata…) | ✅ three profiles | ❌ | — | — | ❌ | ⚠️ redaction, not sanitizing |
| Resource limits against hostile files | ✅ | ❔ | ❔ | — | ❔ | ❔ |
| Fuzzing | ✅ 8 targets (7 reading, 1 writing) | ❔ | ❔ | ❔ | ❔ | ❔ |

### Editing and saving

| | otf-pdf | lopdf | hayro | krilla | printpdf | pdf_oxide |
|---|---|---|---|---|---|---|
| Merge, split, reorder, rotate, crop pages | ✅ | ⚠️ object-level, by hand | ❌ read-only | ⚠️ embeds existing pages (`pdf` feature) | ⚠️ | ✅ |
| Outlines, named destinations, metadata, attachments | ✅ Info and XMP kept in sync | ⚠️ by hand | — | ✅ when creating | ✅ when creating | ✅ |
| Incremental save | ✅ | ✅ `IncrementalDocument` | — | — | ❌ | ✅ |
| Byte-identical output for the same input | ✅ | ❔ | — | ❔ | ❔ | ❔ |

### Text extraction

| | otf-pdf | lopdf | hayro | krilla | printpdf | pdf_oxide |
|---|---|---|---|---|---|---|
| Lines and words with positions | ✅ | ⚠️ plain text | ❌ | — | ⚠️ experimental | ✅ plus Markdown, HTML, tables |
| CID fonts, CMaps, CJK collections | ✅ | ⚠️ | — | — | ⚠️ | ✅ |
| Right-to-left in logical order | ✅ | ❌ | — | — | ❔ | ✅ |
| Measured on a corpus | ✅ pdf.js, PDFBox, veraPDF corpora | ❔ | — | — | ❔ | ✅ 3,830 PDFs, its own benchmark |
| OCR for scanned pages | ❌ | ❌ | — | — | ❌ | ✅ feature |

### Creation

| | otf-pdf (`main`) | lopdf | hayro | krilla | printpdf | pdf_oxide |
|---|---|---|---|---|---|---|
| Drawing model | ✅ 2D-Engine scenes (shared with rasterizing) | ⚠️ write content streams yourself | — | ✅ its own surface | ✅ its own ops, plus HTML | ✅ builder plus HTML/CSS |
| Shaping, bidi and font fallback built in | ✅ otf-fonts (Indic, Arabic, CJK) | ❌ | — | ⚠️ one script, one font, no bidi (`draw_text`); otherwise bring your own (`draw_glyphs`) | ⚠️ allsorts shaping, ❔ bidi | ⚠️ harfrust and bidi present; ❔ end to end |
| Created text searchable and copyable for complex scripts | ✅ ToUnicode and `/ActualText`, checked with qpdf, poppler, pdf.js and our extractor | ❌ | — | ✅ `/ActualText` | ❔ | ❔ |
| Font subsetting | ✅ TrueType, CFF, CID-keyed CFF | ⚠️ TrueType embedding | — | ✅ | ✅ | ✅ |
| Variable fonts at any position, CFF2 | ✅ instanced by otf-fonts | ❌ | — | ✅ variable coordinates; ❔ CFF2 | ❔ | ❔ |
| Gradients, transparency, soft masks | ✅ | ⚠️ by hand | — | ✅ plus sweep gradients and blend modes | ✅ | ✅ |
| Blend modes (multiply, screen…) | ❌ waits on 2D-Engine | ⚠️ by hand | — | ✅ | ❔ | ❔ |
| CMYK, spot colours, overprint | ✅ all three | ⚠️ by hand | — | ⚠️ CMYK and spot; no overprint (its PDF/A docs say so) | ⚠️ CMYK | ⚠️ ICC; ❔ spot |
| Images | ✅ JPEG passthrough incl. CMYK, PNG with alpha | ⚠️ `embed_image` | — | ✅ | ✅ many formats | ✅ |
| Links, bookmarks, page labels | ✅ links, bookmarks; ⚠️ page labels after `finish` | ⚠️ by hand | — | ✅ | ✅ | ✅ |
| Print boxes (trim, bleed) | ✅ checked nesting | ⚠️ by hand | — | ❔ | ❔ | ❔ |
| Tagged PDF | ❌ tags are marked content only; structure tree is Phase 7 | ❌ | — | ✅ rich tag tree | ❌ says so | ✅ |
| PDF/A output | ❌ Phase 7 | ❌ | — | ✅ A-1 to A-4, checked at `finish` | ⚠️ A-1b, A-2b and X-1a identification and preflight | ✅ conversion |
| PDF/UA output | ❌ Phase 7 | ❌ | — | ✅ UA-1 | ❌ | ⚠️ validation |
| HTML or layout engine | — a separate project (planned) | ❌ | — | ❌ | ⚠️ basic HTML/CSS | ⚠️ HTML/CSS |
| No I/O or clock (embeddable) | ✅ | ⚠️ date features read the clock | ✅ | ✅ | ❔ | ❔ |

### Forms, signatures, rendering

| | otf-pdf | lopdf | hayro | krilla | printpdf | pdf_oxide |
|---|---|---|---|---|---|---|
| Read form field values | ✅ | ⚠️ by hand | — | — | ❔ | ✅ |
| Fill and flatten forms | ❌ Phase 4 | ⚠️ by hand | — | — | ❌ | ✅ fill |
| Sign | ❌ Phase 5 | ❌ | — | — | ❌ | ✅ `signatures` feature |
| Verify signatures | ❌ Phase 5 | ❌ | — | — | ❌ | ✅ |
| Render to pixels | ❌ Phase 8 | ❌ | ✅ CPU; most complete in pure Rust | — | ⚠️ SVG, experimental | ✅ `rendering` feature |

### Safety and packaging

| | otf-pdf | lopdf | hayro | krilla | printpdf | pdf_oxide |
|---|---|---|---|---|---|---|
| `unsafe` | forbidden in every crate | forbidden | `hayro` and `hayro-interpret` forbid it; `hayro-syntax` has one use, more with its `unsafe` feature | forbidden | 2 uses | forbidden in places; 62 uses (FFI, text) |
| Native code | none | none | none | none | none | optional (lcms2, OCR, GPU) |
| Other languages | through ES-Runtime (our org) | — | — | — | WASM | 19 language bindings plus WASM |

## Where otf-pdf is ahead

1. **Complex scripts when creating.** Shaping, bidi, fallback and subsetting come built in through otf-fonts. Tamil, Devanagari, Arabic and Japanese invoices read back word for word through qpdf, poppler and our extractor (D45). krilla, the strongest creator, does one script with no bidi, or leaves shaping to the caller.
2. **Print colour.** Overprint plus CMYK and spot colours, CMYK JPEGs passed through, trim and bleed boxes. krilla states it doesn't support overprint.
3. **One drawing model for screen and PDF.** Pages are 2D-Engine scenes, so the same scene can be rasterized or written as PDF. No other crate shares a scene graph with a rasterizer.
4. **Hardening.** `unsafe` is forbidden throughout, limits apply to hostile files, every repair is reported, and 8 fuzz targets cover reading and writing. Sanitizing is unique among these crates.
5. **Predictable output.** The same input gives the same bytes, and there's no I/O or clock, so it embeds in a server, a runtime or WASM.

## Where otf-pdf is behind

| Gap | Who has it | Our plan |
|---|---|---|
| Tagged PDF, PDF/UA | krilla, pdf_oxide | Phase 7: build the structure tree from 2D-Engine's content tags |
| PDF/A output (and Factur-X e-invoices on it) | krilla, pdf_oxide, printpdf (partly); pdfluent (commercial) | Phase 7 |
| Form filling and flattening | pdf_oxide, pdfium-render | Phase 4 |
| Signing and verification | pdf_oxide, pdfluent (commercial); oxidize-pdf verifies | Phase 5 |
| Rendering | hayro (strongest in pure Rust), pdf_oxide, pdfium-render | Phase 8. Needs otf-fonts to load bare CFF and Type 1. |
| Blend modes | krilla | Waits on 2D-Engine |
| Images painting strokes and text | krilla | Next in Phase 6 |
| Redaction | pdf_oxide, pdfluent | Not planned; candidate for Phase 9 |
| OCR, Markdown/RAG export | pdf_oxide, oxidize-pdf | Not planned; outside our scope |
| Releases, users, documentation | All of them | Release `write` as 0.3; get it used in the org first |

## What changed since the last look

- **pdf_oxide** (MIT/Apache, extraction first) now covers editing, forms, creation, rendering, signatures and redaction behind features. It overlaps our plan more than any other open-source crate. Its unsafe use (62 sites) and optional native code are the main differences in approach.
- **pdfluent** (May 2026) is a commercial pure-Rust SDK aimed at iText and Apryse, and has a free PDF/A and UA validator, pdf-compliance.
- **hayro** became a family (syntax, interpret, render, SVG, write, plus JBIG2, JPEG 2000 and CCITT decoders). krilla uses it to embed existing pages.
- **printpdf** gained PDF/A-1b, A-2b and X-1a output with a preflight check, and basic HTML layout.
- **lopdf** keeps leading on downloads, with incremental save, object streams and AES-256 encryption.
