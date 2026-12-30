# otf-pdf — Decisions

ADR-style log. New decisions are appended; superseded ones are marked, not deleted.

## D1: Standalone project, Apache-2.0
`otf-pdf` is its own repository under Open-Tech-Foundation, licensed Apache-2.0. es-runtime consumes it as `runtime:pdf`. The JSX→PDF layout project consumes it as its PDF backend.

## D2: From scratch, with a minimal dependency allowlist
No existing PDF crates. External crates are allowed only where reimplementing would be a project in its own right or a security risk:
- Fontations (`skrifa`, `read-fonts`) — superseded by `otf-fonts` (D34)
- `harfrust` — superseded by `otf-fonts` (D34)
- RustCrypto
- es-runtime's Flate crate — superseded by `otf-compress` (D33)
- `otf-pixels`

## D3: No shared crypto crate
`otf-pdf` and es-runtime both depend directly on RustCrypto, pinned through workspace dependencies to the same versions. Cargo unifies compatible versions, so a wrapper crate adds nothing.

## D4: Read everything, emit the modern subset
- Read: PDF 1.0–2.0 and encryption R2–R6 (including RC4), because real-world files use them, including files with an empty password that are encrypted only to set permissions.
- Emit: AES-256 (R6) only; xref and object streams.

## D5: Output version
PDF 1.7 is the default; it is the base for PDF/A-2/3 (e-invoicing) and PDF/UA-1, and every viewer supports it. PDF 2.0 is opt-in and is required for PDF/A-4 and UA-2. AES-256 in 1.7 output uses an extension declaration (ExtensionLevel 8).

## D6: One object model, built in layers
A lazily parsed, immutable base plus a copy-on-write overlay, with incremental and full save. Chosen over a reader/writer split (the hayro and krilla model) because editing, incremental save and signing need a single editable model, and laziness keeps large files cheap.

## D7: Interpreter → Device abstraction
One content interpreter feeds text extraction, conformance checks and rendering through a `Device` trait. Rendering is one device, which builds a scene (D59).

## D8: Signatures, full modern scope, added in phases
- Verification covers legacy formats through PAdES B-LTA, DocMDP/FieldMDP, analysis of incremental updates, and online or offline revocation.
- Signing progresses B-B → B-T → B-LT → B-LTA.
- Signer, timestamp-authority and network access are injected traits.

## D9: Image codecs
Raster work and common codecs come from `otf-pixels`. The PDF-specific decoders (JBIG2, JPX, CCITT) are needed in Phase 8 and go into `otf-pixels` too (D59).

## D10: Runs on the CPU offload tier (superseded by D22)
Heavy `runtime:pdf` operations never run on the isolate thread, unlike WebCrypto in es-runtime.

## D11: Untrusted input, no ambient I/O, deterministic output
- Resource limits are enforced everywhere; no panics on any input.
- All I/O and randomness go through injected traits.
- Output is byte-for-byte deterministic for the same input and options.

## D12: XFA is detected and reported only
No XFA form engine.

## D13: Pins for allowlisted crates es-runtime does not use
es-runtime has no `rc4`, `x509-cert` or `cms`. They are pinned to the generation es-runtime's other RustCrypto crates sit on, so no second `cipher` or `der` enters a build that links both:
- `rc4` 0.1 (`cipher` 0.4, like `aes` 0.8 / `cbc` 0.1)
- `x509-cert` 0.2 and `cms` 0.2 (`der` 0.7, like `spki` 0.7 / `pkcs8` 0.10)

Every other allowlisted crate is pinned to exactly es-runtime's version (D3). Flate is `flate2` 1.1.9 with its default pure-Rust `miniz_oxide` backend, which is what `runtime:archive` builds. Moving to the newer `der` 0.8 / `cipher` 0.5 generation happens together with es-runtime, not ahead of it.

## D14: otf-pixels from crates.io
`otf-pixels` is consumed as the published crate (0.5.0), not as a path or git dependency, so CI needs no second checkout and releases stay reproducible.

## D15: Toolchain, MSRV and CI
- Edition 2024; `rust-version` 1.88, the highest MSRV in the allowlisted set (`sha2` 0.11.1). It must stay at or below es-runtime's MSRV. (Superseded by D36: 1.98.1.)
- Every CI command is a `tsr` task in `tasks.toml`, as in Pixels and es-runtime; GitHub Actions only installs tools and calls tasks.
- Workspace lints: `unsafe_code = "forbid"`, `missing_docs = "deny"`, and clippy `unwrap_used`, `expect_used`, `panic` denied (`indexing_slicing` warned, which `-D warnings` makes binding). Tests are exempt through `clippy.toml`.

## D16: Crates join the workspace in the phase that needs them
The PLAN §3 layout is the target, not a Phase 0 deliverable. Phase 0 adds only `otf-pdf-syntax` (the `Source` trait and header detection), the `otf-pdf` facade and `otf-pdf-cli`; each other crate arrives with the phase that fills it, so merged code carries no empty stubs. The CLI parses arguments by hand because no argument-parser crate is on the allowlist.

## D17: Dev-only tooling dependencies
The allowlist governs what otf-pdf crates link. Tools that never ship are recorded here instead:
- `libfuzzer-sys` 0.4, used only by the `fuzz/` crate, which is its own workspace and is never published. It is required by cargo-fuzz (PLAN §5, Phase 0).
- Python 3 (standard library only), for `scripts/generate-malformed-corpus.py`.
- git, for `scripts/fetch-corpus.sh`.
- pikepdf (qpdf), for `scripts/generate-encrypted-corpus.py`. Its output is committed; qpdf is used because it is an independent implementation of the encryption algorithms.

## D18: Test corpus
- External sources are listed in `corpus/sources.tsv`, each pinned to a commit and fetched by `scripts/fetch-corpus.sh` with a sparse, shallow checkout into the git-ignored `corpus/external/`. CI caches it on the manifest's hash.
- pdf.js: the PDFs in `test/pdfs`. Its `.link` files point to third-party URLs, many of them dead, and are not followed.
- PDFBox: the PDFs in the repository's test resources. The larger regression set its Maven build downloads from JIRA attachments is not fetched.
- veraPDF: the whole `veraPDF-corpus` repository, which also carries the PDF Association TWG test files.
- Isartor has no download a script can reach (pdfa.org refuses non-browser requests), so it is optional: `ISARTOR_ZIP` points the script at a local copy.
- Hand-made malformed files live in `corpus/malformed`, committed. They are generated by `scripts/generate-malformed-corpus.py`, and CI fails if the committed bytes differ from its output.
- Corpus checks compare failures against a known-failure list per check in `corpus/baseline/`. A new failure fails the test, and so does a listed file that now passes, which keeps the list shrinking.

## D19: Object model details
- `Dict` is a `BTreeMap<Name, Object>`: lookups stay O(log n) on hostile dictionaries with very many keys, and iteration (so any output) is sorted and deterministic. Source key order is not preserved; a repeated key keeps its last value. A `null` value reads as absent.
- `Stream::raw` holds the bytes between `stream` and `endstream` after decryption and before filters. Decryption happens when an object is first loaded, which is when it is first accessed, and the result is cached.
- Objects are parsed from a window of the `Source` that grows on demand (4 KiB, ×4, up to `Limits::max_object_size`); stream data is read separately by length, so large streams never pass through the parser.
- A wrong xref entry or a missing object triggers one lazy whole-file scan, and its result is reused for every later lookup.

## D20: Password handling
Passwords are taken as bytes. Each one is also tried in another encoding: Latin-1 for R2–R4 (whose passwords are PDFDocEncoding), and for R5/R6 a partial SASLprep that drops characters mapped to nothing and maps non-ASCII spaces. Full SASLprep needs NFKC normalization tables, which would mean a new dependency or a large generated table; it is left out until a real file needs it. When no password matches but strings and streams use the Identity crypt filter (`/AuthEvent /EFOpen`), the file opens unauthenticated and only embedded files stay encrypted. Public-key security handlers (`Adobe.PubSec`) are not supported; they need the recipient's private key, which belongs with Phase 5's key handling.

## D21: Phase 1 acceptance
- Corpus: 3829 of 3842 external files open with every page enumerated (99.66%). Page counts are compared with poppler's (`corpus/reference/pages.tsv`); they agree wherever both readers succeed, except `Pages-tree-refs.pdf`, where poppler reports `/Count` (2) and the tree really holds one page. The 13 failures are listed in `corpus/baseline/pages.txt`: 4 public-key encrypted, 5 also unreadable by poppler, 2 with unpublished passwords, 1 Brotli-compressed (not a standard filter), 1 needing full SASLprep (D20).
- Decryption: every file in `corpus/encrypted` (R2–R6, written by qpdf) decrypts to its known plaintext with both its user and owner passwords.
- Fuzzing: `header`, `lexer`, `filters` and `document` targets, each run as a CI regression gate.
- Pages are counted from the tree, not from `/Count`, which is often wrong in damaged files.
- No `runtime:pdf` surface is added (D22); embeddability is enforced in this repository instead.

## D22: Embeddable library; no host bindings here
Supersedes D10 and the `runtime:pdf` deliverables in PLAN §5, §6 and §8. This repository ships a library that hosts embed, as otf-pixels does; it adds no `runtime:pdf` module, here or in es-runtime. What makes it embeddable:
- A synchronous API with no global state and no thread pool; the caller picks the thread (a host's offload tier, for example).
- Public types are `Send + Sync`, enforced by a compile-time test in the facade.
- No I/O, clock or randomness of its own: input through `Source`, and later entropy, timestamps and network through injected traits.
- Every resource bounded by `Limits`, with a `Budget` hook for the host's own work allowance.
- docs/EMBEDDING.md documents threading, input, limits, diagnostics and errors for host authors.

## D23: XMP is regenerated, not edited
`Document::set_info` writes the Info dictionary and a fresh XMP packet with the same fields (dc:title, dc:creator, dc:description, pdf:Keywords, pdf:Producer, xmp:CreatorTool, xmp:CreateDate, xmp:ModifyDate; PDF dates converted to ISO 8601). Editing the old packet in place needs an XML parser, which is not on the allowlist. Properties outside that set are dropped, except the PDF/A (`pdfaid:*`) and PDF/UA (`pdfuaid:*`) identification, which is carried over because losing it would silently break a conformance claim. Phase 7 (conformance) needs full XMP handling; revisit this then.

## D24: Save policies
- **Full save** writes only objects reachable from the trailer's `/Root` and `/Info`, renumbered densely in breadth-first order, so output is deterministic. Byte-identical streams are written once. Unfiltered streams of 32 bytes or more are Flate-compressed, except XMP metadata, which stays readable as PDF/A requires. Non-stream objects go into object streams of 100, indexed by an xref stream; `object_streams: false` writes a classic table instead.
- A page tree that needed repair (pages recovered by scanning, cycles, broken nodes) is replaced on full save by one flat `/Pages` node, with inherited attributes written into each page. The same flattening is how page edits rewrite the tree.
- A full save of an encrypted input writes it decrypted unless `encryption` is set, which re-encrypts with AES-256 (R6). Output version 1.7 with AES-256 declares Adobe extension level 8 (D5).
- **Incremental save** copies the input byte for byte and appends the overlay (changed, added and freed objects) plus a section in the newest section's format (table or stream), with `/Prev` set to the file's own `startxref` value. In a file with junk before the header whose offsets count from the header, appended offsets follow the same convention. It is refused, with `Error::IncrementalSaveRefused` (whose message says to save in full), when the xref needed any repair, when the input uses RC4 or AES-128 (never written, D4), or when `encryption` asks for a change. Changed objects in an AES-256 file are encrypted with its key.
- The document ID defaults to an MD5 of the bytes written (for an incremental save, of the appended bytes, as `/ID[1]`), so it changes with the content without a clock or randomness. `document_id` overrides it.
- Interop: `scripts/check-interop.py` (task `interop`, its own CI job) has every save mode's output read by qpdf and poppler; any qpdf problem or page-count disagreement fails it, apart from damage an incremental save carries over from the original bytes.

## D25: Phase 2 acceptance
- Round trip: every one of the 3832 external corpus files that opens survives open → full save → open with each page's decoded content bytes identical (`corpus/baseline/roundtrip.txt` lists only the 10 files that do not open). Where an incremental save is made, the original bytes are an exact prefix of the output.
- Interop: 695 files written by full, classic-xref, AES-256, incremental and merged saves of the committed corpora and a 1-in-25 external sample have no qpdf problems and the right page count in qpdf and poppler.
- Acrobat was not available for a manual spot check.

## D26: Sanitize
`Document::sanitize` removes, per `SanitizeOptions`: JavaScript (document scripts, `/OpenAction`, `/AA` triggers, JavaScript actions), external actions (Launch, SubmitForm, ImportData, GoToE, Rendition, RichMediaExecute), optionally links (URI, GoToR), attachments (EmbeddedFiles, FileAttachment annotations, `/AF`, portfolios), XFA, multimedia annotations, and optionally metadata (Info, XMP, PieceInfo). An action is removed with its whole `/Next` chain if any part of it is removed; a link annotation stays without its action. Removed objects become unreachable, so only a full save takes them out of the file; the CLI refuses `sanitize --incremental`. The default keeps links and metadata, which are usually wanted; `SanitizeOptions::ALL` removes them too.

## D27: Text extraction (Phase 3)
- The interpreter (`otf-pdf-content`) needs fonts only through its `Font` and `FontLoader` traits, so the plan's order holds: `content` sits below `font` and `text`.
- Reading order is the content stream's, joining glyphs that continue a baseline and inserting a space where the gap exceeds 0.2 em, which is what `pdftotext -raw` does. No column or block analysis, no bidirectional reordering (right-to-left text comes out in visual order; reordered since D38), and Indic text is extracted as ToUnicode gives it (some shaped forms come out in visual order). These are candidates for later work, not regressions to guard.
- Annotation appearances are run after the page, as viewers draw them and `pdftotext` extracts them. Hidden and NoView annotations and popups are skipped. Glyphs outside the clip, approximated by its page-space bounding box, are dropped.
- Unicode comes from, in order: ToUnicode; the CMap (Unicode CMaps); the Adobe collection tables (CID fonts); glyph names (Adobe Glyph List, `uniXXXX`, `uXXXXX`, suffixes, ligatures); the embedded TrueType/OpenType cmap (via skrifa; `otf-fonts-core` since D34); Latin-1 for non-symbolic simple fonts. Predefined legacy CJK CMaps (Shift-JIS, EUC, GBK, Big5) split codes by a one-or-two-byte rule but have no code → CID data, so those files rely on ToUnicode.
- Acceptance, measured as character error rate with whitespace ignored. Labelled subset of the external corpus against poppler's `pdftotext -raw` (40 Latin, 2 CJK files; the corpus has no Indic text poppler extracts): Latin 0.35%, CJK 0.0%. Indic and CJK fixtures printed by Chromium and LibreOffice (Hindi, Bengali, Tamil, Telugu, Chinese, Japanese, Korean) against their source text: 0.0%. Thresholds per group: Latin and CJK 2%, Indic 3%. Every external file that opens extracts without error (`corpus/baseline/text.txt` lists only the 10 that do not open).

## D28: Font data tables
The standard 14 metrics, Adobe Glyph List, predefined encodings and font name aliases are generated from pdf.js (Apache-2.0) by `scripts/generate-font-tables.py`. The CID → Unicode tables for the four Adobe CJK collections are inverted from Adobe's cmap-resources (BSD-3-Clause) by `scripts/generate-cid-tables.py`, preferring unified ideographs over radical and compatibility forms. Both are generated, never hand-edited (task `fonts:tables` checks them, with network), attributed in NOTICE, and add about 2.2 MB of source, roughly 0.8 MB compiled. A compressed binary encoding would shrink that and can come later if binary size matters.

## D29: es-runtime ships `runtime:pdf`
Amends D22. This repository still ships only the library and adds no host bindings; es-runtime builds `runtime:pdf` on the published facade itself (es-runtime DECISIONS D190), as it builds `runtime:images` on otf-pixels. D22's "no `runtime:pdf` module, here or in es-runtime" is withdrawn for es-runtime: the bindings live in that repository, and the API they expose is decided there. What this repository owes them is unchanged: the embedding contract in docs/EMBEDDING.md.

## D30: Sanitize profiles
Amends D26. `SanitizeOptions` stays one switch per category, and adds `comments` (markup annotations and popups; `/Redact` marks are kept, since removing one would look like the redaction was done), `hidden_annotations` (Hidden or NoView, except form widgets and popups), `thumbnails`, `navigation` (outline, named destinations, threads and beads, page labels), `web_capture` (`/SpiderInfo`, the `/IDS` and `/URLS` trees, pages' content-set `/ID`) and `structure` (the structure tree, `/MarkInfo`, `/StructParent(s)`); `metadata` also covers `/LastModified`. Three profiles are named values of those switches, each removing everything the one before it does:
- `BASIC`, for ordinary sharing: everything that can run or carry files, plus metadata, comments and hidden annotations. Links, form widgets, navigation and tagging stay.
- `PRIVACY`, for confidential documents: `BASIC` plus thumbnails and Web Capture data. Earlier revisions are dropped by the full save sanitizing already requires (D26). Invisible text (OCR layers) is kept, so scans stay searchable.
- `STRICT`, for sensitive or untrusted documents: every category, including links, navigation and the structure tree. Form widgets and invisible text are still kept.

A profile promises its purpose, not a fixed list: a release that adds a category serving a profile turns it on there, as a new feature listed in the changelog rather than a breaking change. Callers who need a fixed set spell out the fields, from `SanitizeOptions::NONE`. `Default` is unchanged from D26, and `ALL` is every category (today the same as `STRICT`). The CLI takes `sanitize --profile basic|privacy|strict`.

Not covered yet, by design order: optional-content (hidden layer) removal, invisible and hidden text removal and content normalization need a content-stream writer; an `inspect` report needs the same visits without the removal; the trailer `/ID` is already replaced by every full save (D24); rasterizing needs the renderer (Phase 8); form field values need the forms layer (Phase 4).

## D31: Content-stream writer
`write_content` (otf-pdf-content) is the inverse of `parse_content`: one operation per line, operands then operator, through the object serializer, so a page can be parsed, edited and written back (`Document::set_page_content`). Its contract is that the output parses back to the same operations, up to the serializer's six-decimal reals and its literal-or-hex choice for strings. To keep that, it refuses rather than writes anything that would read back differently: an empty operator, one containing whitespace or a delimiter, one that reads as a number, `true`, `false`, `null`, `R`, `ID` or `EI`, a stream in the operands, or a malformed `BI`. Junk the parser kept as an operator (binary bytes) is written as it was; dropping junk is the caller's decision, not the writer's. Inline-image data that a reader could mistake for its closing `EI` is written ASCIIHex-encoded with `/AHx` prepended to its filters (parameters shifted to match), so it always reads back whole. Acceptance: every page of the external corpus round-trips except one fuzzed file whose content has a stray `)` the parser keeps as an operator (`corpus/baseline/content.txt`).

## D32: Hidden layers and invisible text
Amends D30. Two sanitize categories rewrite page content: `hidden_layers` and `invisible_text`. Content parsing and font widths sit above `otf-pdf-doc`, so `otf_pdf::sanitize(&mut doc, &options)` (implemented as `otf_pdf_content::sanitize`, with a fresh `FontCache`) runs them and then `Document::sanitize` for the rest. `Document::sanitize` refuses the two with `Error::WrongType` rather than skip them silently; `SanitizeOptions::without_content()` gives what it accepts.
- **Hidden layers** are the optional content groups off in the default configuration (`/D`: `/BaseState` with `/ON` and `/OFF`; alternate configurations and usage-based states are not consulted). Membership dictionaries follow `/VE` when present, else `/OCGs` with `/P`; anything not clearly hidden is visible. Inside a hidden `/OC` section, drawing is cut (text, painted paths, `sh`, inline images, `Do`) while state operators stay, since state carries past the section; a path that ends in a clip keeps its clip. XObjects whose `/OC` is hidden are not drawn, annotations whose `/OC` is hidden are removed (form widgets are kept, D30), and XObjects drawn only where they were cut are dropped from every `/XObject` resource dictionary so the full save leaves them out. Page content, Form XObjects and annotation appearance streams are all rewritten. Last, `/OCProperties` is removed, so the remaining layers become ordinary content. A document without `/OCProperties` is left alone: its `/OC` entries mean nothing.
- **Invisible text** is text shown in rendering mode 3 (mode 7 is left: it clips). Every removed text-showing operation becomes a `TJ` of numbers only that moves the text position by the same advance, computed from the font as the interpreter computes it, so text after it in the same text object stays in place; `'` and `"` keep their line move and spacing. It is off in every profile, so scans stay searchable; `SanitizeOptions::ALL` includes it.
- `PRIVACY` (and so `STRICT`) now includes `hidden_layers`; `ALL` is `STRICT` plus `invisible_text`.
- Acceptance: every external corpus file that opens sanitizes with `ALL`, saves, reopens with the same page count and extracts text on every page it did before (`corpus/baseline/sanitize.txt` is empty); the passes removed something from 154 of them. Known gap: an XObject cut from a hidden layer is also removed from pattern and Type 3 resources, which are not walked, so a visible use there is lost.

## D33: Compression from otf-compress
Amends D2 and D13. `otf-compress` (the ecosystem's compression crate, pure Rust, every decoder bounded by an output limit) replaces `flate2`. `otf-pdf-syntax` uses its `deflate`, `runlength` and `brotli` features; `otf-pdf-doc` compresses through `filters::flate_encode`, so only the syntax crate names it.
- Flate is decoded with its streaming zlib and raw-deflate decoders, fed 1 KiB of input at a time so `max_decoded_size` and `max_compression_ratio` are checked as output grows, and so a corrupt stream keeps what decoded before the failing piece (lenient mode, as before). Data after the zlib trailer is ignored, as before.
- LZW and RunLength use its one-shot decoders, which cannot be checked as output grows; each is given the smaller of `max_decoded_size` and what `max_compression_ratio` allows for the input, so a bomb stops before it allocates and reports the limit it hit. A RunLength run cut off by the end of the data, or an invalid LZW code, is now an error without the decoded start, rare cases the old decoders salvaged.
- `/BrotliDecode` (the PDF Association's extension, read only) uses its Brotli decoder, which wraps Dropbox's `brotli-decompressor`; that crate enters our tree through `otf-compress` and is accepted with it. Predictors apply as for Flate.
- LZW, including `/EarlyChange 0`, comes from `otf-compress` 0.3 (`LzwDecoder::tiff().with_early_change`).
- Saved output changes once, because the encoder differs; it stays deterministic. es-runtime's `flate2` pin no longer constrains this project.

## D34: Fonts from otf-fonts
Amends D2. The ecosystem's font project, `otf-fonts`, is the only project that depends on Fontations and HarfRust, so a build that links PDF, 2D-Engine and Pixels carries one `read-fonts`. `skrifa`, `read-fonts` and `harfrust` leave the allowlist; the `otf-fonts-*` crates join it. Today `otf-pdf-font` uses `otf-fonts-core` for embedded TrueType/OpenType cmaps; creation will use its shaping, layout and subsetting (D35). Anything font-related that `otf-fonts` lacks is added there, not here.

## D35: Creation draws with 2D-Engine and writes here
Amends PLAN Phase 6. 2D-Engine stays generic: it owns the scene (paths, paints, strokes, transforms, clips, layers, glyph runs) and rasterization, and knows no file formats. Output formats live in the projects that own them, as readers already do (2D-Engine D-60): this project turns scenes into PDF, the SVG project into SVG. So this project defines no shape, paint or colour API; it provides a page writer (operators and resources, also used for form and signature appearances), font embedding through `otf-fonts`, scene → PDF, and the document-level features a scene does not carry (pages, links, outlines, metadata, attachments, tags). Phase 6 may run before Phases 4 and 5, since forms and signature appearances reuse the page writer.

## D36: One Rust version across the ecosystem
Amends D15. Every project in the ecosystem (PDF, Fonts, Compress, Pixels, 2D-Engine, ES-Runtime) declares the same `rust-version`: 1.98.1, the toolchain es-runtime pins. All consumers of these crates are our own projects, so there is no older toolchain to keep supporting, and one version means no project can break another's MSRV build. The version is raised together across projects; es-runtime moves first or in the same round, because its MSRV build compiles every library it uses. The `msrv` task checks the workspace on exactly this version.

## D37: Scene → PDF, first version
`otf-pdf-write` reads a resolved scene through 2D-Engine's vector interface (`otf-2d-engine-scene` 0.1, D35) and writes one page per scene.
- **Coordinates.** The scene's origin is the page's top-left and its y axis points down; one `cm` maps it to PDF space. Units: `Point`, `Millimeter`, and `Pixel` as a CSS pixel (1/96 in). `Logical` is refused, as D-19 asks of vector writers. Fill and clip paths are written with their transform applied to the points; strokes under their transform (`cm`), so the pen scales with it. Quadratic segments become cubic ones.
- **Colours.** sRGB as `DeviceRGB` (`DeviceGray` when neutral); Display P3 and Rec.2020 are converted to sRGB until output intents arrive (Phase 7); CMYK as `DeviceCMYK`. A spot colour becomes a `/Separation` whose tint transform runs linearly from no ink to its alternate at full tint, derived from the alternate the scene carries at the drawn tint (D-64). Alpha and overprint go in one shared `ExtGState` per distinct state. Colours are unpremultiplied.
- **Layers and clips.** Clips come only from layers (2D-Engine D-61), so a layer's own clip is applied where it opens and items carry none. An opaque layer is `q` … `Q`; a translucent one is a transparency-group Form XObject drawn with its alpha. 2D-Engine 0.1 has only source-over blending.
- **Text.** Each font is one Type0 font with `Identity-H`: `CIDFontType2` with `FontFile2` for TrueType outlines, `CIDFontType0` with `FontFile3`/`OpenType` for CFF; CFF2 is refused (embedded as CFF since D42). Content is written with the original glyph IDs and renumbered when `finish` subsets each font once for the whole document (`otf-fonts-subset`), so a font used on many pages is embedded once. Glyphs are placed with a text matrix and `TJ` adjustments where the scene's positions differ from the advances. `W`, the descriptor metrics and the subset tag come from the subset and the font; the tag is a hash of the subset, so output stays deterministic. `FontBBox` is the union of the drawn glyphs' outline bounds (`otf-fonts` reports no `head` box; the subset's `head` box since D42). `StemV` is estimated from the weight.
- **Text extraction.** Glyphs are drawn in visual order, right-to-left runs included, as extractors expect; they reorder with bidi (ours since D38). In a cluster, glyphs with an advance are its bases; marks (zero advance) carry no text and are drawn after the bases, because extractors place text by where its first glyph starts and its last ends, and a mark (drawn first in right-to-left order, often off the baseline) split words in poppler. A cluster with one base gives it the cluster's text in `ToUnicode` unless that glyph already stands for other text; otherwise its bases are wrapped in `/Span << /ActualText … >>`. A mark the font's cmap encodes (a vowel sign) is wrapped in an empty `/ActualText`, since extractors would otherwise fall back to the cmap and read its character twice. A run whose clusters neither rise nor fall, or with whole-run text only, is wrapped in `/ActualText` whole.
- **Right-to-left limits** (seen in poppler, inherent to visual order):
  - poppler reverses the letters of a multi-letter unit in a right-to-left line (a letter with its vowel sign, or the lam-alef ligature), reading `ToUnicode` and `/ActualText` text as visual. The spec makes that text logical, and that is what is written; our extractor reads it exactly.
  - poppler places the spaces around a number in a right-to-left line by its own rules.
  - Visual order cannot tell apart logical texts that display the same: `Invoice رقم 1042` and `Invoice 1042 رقم` look identical, so an extractor returns one of them.
- **Tags.** Content tags become marked content with their role (`/Span` without one) and `/Alt` and `/Lang`; no structure tree yet (Phase 7).
- **Refused for now** with `Error::Unsupported`: image paints on strokes and text (gradients since D39, images since D40), variable-font coordinates (`otf-fonts` subsets keep the default instance; drawn since D42), glyph IDs above 65535. A stroke whose ends have different caps takes its start cap.
- **Known gap:** a CID-keyed CFF font (most CJK OpenType/CFF fonts) needs its CIDs, not glyph IDs, in the content; `otf-fonts` does not report them yet. TrueType and name-keyed CFF are right.
- Acceptance so far: a Tamil + English invoice in CMYK extracts exactly through our extractor and `pdftotext`; Arabic (with digits, Latin, dotted letters and vowel signs) exactly through ours, and through `pdftotext` up to the limits above; output is byte-identical across runs; `qpdf --check` waits for the interop job.

## D38: Bidi reordering in text extraction
Amends D27. A line holding right-to-left text is put into logical order after lines are built. Bidi comes from `otf-fonts-shape` (UAX #9 levels and rule L2), not a copy of our own (org rule: no duplicate work).
- **Units.** Each extracted character, `/ActualText` replacement or multi-letter `ToUnicode` mapping is one unit, kept whole, at the level of its first letter. Rule L2 applied to the drawn (visual) sequence gives back the logical one; separators inside a unit count as spaces so a line stays one paragraph.
- **Direction.** A line is right to left when more of its letters resolve to right-to-left levels than are left-to-right letters. Lines with no character in a right-to-left block skip the analysis.
- **Marks.** Inside `/ActualText`, a glyph with no advance does not set the replacement's extent while another glyph can: a combining mark drawn first and raised used to tilt the extent's baseline and split the line. An empty `/ActualText` stands for no text.
- **Not covered.** Right-to-left text drawn glyph by glyph from right to left (logical order) still breaks into one line per glyph, as before: lines join only glyphs that move forward. Ambiguous visual orders (D37) read one way.

## D39: Gradients as shading patterns
Scene gradients (2D-Engine D-71) are written as `/PatternType 2` shading patterns: axial (`ShadingType 2`) for linear, radial (`ShadingType 3`) from the focal point at radius 0 to the circle, which is the engine's two-point conical rule. A pattern, not `sh` inside a clip, so fills, strokes and text all take one.
- **Space.** A pattern maps to its parent stream's default space: the page's for page content, the form's (scene units) inside a translucent layer. Its matrix is the draw's transform, followed by the page's scene-to-points flip in page content only.
- **Ramp.** Offsets are clamped as the engine clamps them. The ramp is a type 3 stitching function of type 2 linear pieces covering `[0, 1]`, holding the end stops' colours outside them, with a hard edge where stops share an offset. The engine interpolates premultiplied sRGB. With equal alphas that is linear in the colour; with differing alphas it is not, and each span is split into 8 linear pieces. Where one end is transparent the colour is the other end's throughout, with no grey fringe.
- **Alpha.** A constant alpha goes in `ca`/`CA`. A varying one goes in a luminosity soft mask: a `DeviceGray` group over the page drawing the same geometry with the alpha ramp, set under the same space as the draw.
- **Colour.** All stops RGB → `DeviceRGB` (sRGB); all CMYK → `DeviceCMYK`, interpolated as CMYK as a print workflow expects, where the engine's preview goes through RGB; all one spot colour → its `/Separation`, tints interpolated, the full-tint alternate taken from the stop with the most ink. Any mix → RGB, converted as the engine rasterizes it.
- **Repeat and reflect.** Shadings only pad, so the ramp is repeated over whole periods: an outer stitching function over a wider domain, with each period encoded `[0 1]`, or `[1 0]` for odd periods when reflecting. Enough periods are written to cover the page, measured at its corners in gradient space, up to 4096; more is refused rather than cut short. A repeating radial gradient whose focal point is not inside its circle has no such cover and is refused.
- **Degenerate gradients** (zero length or radius) are painted in their last stop's colour, as the engine paints them.
- **Checked by rendering.** The end-to-end tests render pages with poppler (`pdftoppm`, when installed) and check pixel colours for direction, transforms, layers, masks, repeat and reflect. A wrong pattern matrix still produces a valid file, so structure checks alone would miss it.

## D40: Images
Images reach the writer like fonts: the caller gives each `ImageRef` its image, with `PdfWriter::add_image` (an `otf-pixels` image, decoded then) or `add_encoded_image` (a file). Decoding is `otf-pixels`' work (org rule: no duplicate work); the writer depends on it with only its raw and JPEG codecs, and a caller's own `otf-pixels` features add the codecs it decodes with.
- **JPEG as it is.** A JPEG that `otf-pixels` reads as 8-bit grey or RGB is embedded unchanged (`DCTDecode`). Its decoder refuses CMYK, 12-bit, arithmetic and lossless JPEGs, so one it opens is one every reader can; no JPEG parsing here. A CMYK JPEG is refused, as `otf-pixels` refuses it (embedded since D43).
- **Everything else** is decoded to 8-bit grey or RGB (16-bit and float narrowed) and Flate-compressed. Alpha, straight in `otf-pixels`, becomes a soft-mask image, dropped when every pixel is opaque.
- **Placement** follows 2D-Engine D-85: the image covers `[0, w] × [0, h]` in image space, rows going down. A PDF image fills the unit square with its first row at the top, so a draw writes its transform, then `[w 0 0 −h 0 h]`, then `Do`. (Its vector interface docs still say "unit square"; D-85 and the CPU renderer are pixel space.) Draw alpha goes in `ca`.
- **Sampling.** Bilinear is `/Interpolate true`, nearest leaves it unset. That is a property of the image object, so an image drawn both ways is written twice, sharing its soft mask.
- **Image paints** on fills clip to the path and draw the image placed in the path's space (paint placement, then draw transform), so nothing shows beyond the image, as D-85 says. On strokes and text they are refused. The published scene (0.1) cannot name a paint's placement yet (`intern_transform` is unreleased), so it is the identity until then.
- **Embedded once**, at `finish`, and only images a page drew. Rows are the image's stored rows: orientation is the caller's to apply (`Image::orient`).
- Checked by rendering with poppler: orientation by quadrant, alpha, a JPEG's bytes kept and its colour shown, clipping by a paint, layers.

## D41: Links and bookmarks
The scene stays pure drawing (D35): links and bookmarks are given to the writer, not carried in scenes. `PdfWriter::add_link(page, area, target)` makes an area of an added page a link; `set_bookmarks` sets the outline. Both are in the page's scene units, as it was drawn (origin top-left, y down), and name pages by index.
- **Resolved at `finish`**, when page objects exist: a link becomes a `/Link` annotation on its page with `/Border [0 0 0]`, since the page draws what the link looks like; a bookmark becomes an outline item through the document's `set_outlines`, which already writes the tree. Pages are checked then, so bookmarks may name pages added later; a page that never comes is `Error::InvalidPage`.
- **Targets.** A URI is a `/URI` action, percent-encoded to ASCII as PDF URIs are. A page is a `/Dest`: `/XYZ` at a point (top-left of the window, zoom unchanged) or `/Fit` for the whole page.
- **Areas** are axis-aligned rectangles; an empty or non-finite one is `Error::InvalidLink`. Rotated areas (`/QuadPoints`) can come later.
- **Document info** needs nothing new: `Document::set_info` on the finished document writes the Info dictionary and XMP.
- If an HTML/CSS layout project later wants links to follow content, a link target on 2D-Engine content tags is the way, read by the writer as these are; not needed until then.

## D42: Variable fonts, CFF2 and CIDs from Fonts 0.2
`otf-fonts` 0.2 added what D37 waited for (its D26, D27): instancing a variable font when subsetting, the CIDs of a CID-keyed CFF subset, and the `head` box.
- **Faces.** A font drawn at a variable-font position is its own face: subset to the glyphs drawn there and embedded as a static instance (`SubsetOptions::instance`), with advances, metrics and `StemV` at that position. Faces are found by position: axes at their default are left out and values clamped to the axis, so no coordinates, the defaults written out, and an out-of-range value at its limit are one face. Each face is a resource (`F0`, `F1`, … in first-use order) and its `BaseFont` names its position (`NotoSans-Regular_wght900`), as viewers may share fonts by name. A font replaced with `add_font` keeps drawing earlier runs with the old one.
- **What a run's coordinates mean.** 2D-Engine's scene stores them as bare numbers. We read them as the font's axes in `fvar` order, in user-space units (through `Variations::from_coordinates` since D44), as its own tests write them (`[400.0, 100.0]`) and as `otf-fonts`' `Variations` are; more coordinates than axes is `Error::InvalidVariations`. Asked of 2D-Engine to document.
- **CFF2** is always instanced, at the default if no position is given, which makes it CID-keyed CFF that PDF can embed.
- **CIDs.** Codes in a CID-keyed CFF subset are its CIDs (`Subset::cid`), with `W` and `ToUnicode` keyed by them, as the spec says. But poppler (Evince, Okular, `pdftoppm`) reads an OpenType-wrapped CFF font (`FontFile3 /OpenType`) by glyph ID, while Ghostscript reads it by CID: with CIDs, Ghostscript draws the Japanese test page right and poppler draws nothing; with glyph IDs, the reverse. Only bare CFF (`FontFile3 /CIDFontType0C`) is read by CID everywhere, and getting the CFF table out of the font is Fonts' work. Until `otf-fonts` provides it, a CID-keyed subset whose CIDs are not its glyph IDs (most CJK OpenType/CFF fonts) is refused at `finish` (embedded since D44); one whose CIDs are its glyph IDs (instanced CFF2) is embedded, as both readers agree on it. Asked of Fonts.
- **`FontBBox`** is the subset's `head` box (`Subset::bounds`): the font's own, or the instancer's, recomputed from the kept glyphs. The outline pass that computed it is gone.
- Checked by rendering each face with poppler next to the same glyphs filled as outlines from `otf-fonts` at that position (a 1-pixel shift allowed for text placement). Writing the default instance for a bold run fails it on half the inked pixels. The test fonts are Fonts' (`corpus/fonts`).

## D43: CMYK JPEGs
`otf-pixels` 0.7 reads a JPEG's header without decoding it (`read_jpeg_header`), as asked. A JPEG whose header it reads (8-bit, baseline or progressive Huffman: what every PDF reader decodes) is embedded as it is; 12-bit, arithmetic and lossless JPEGs are refused by it, as before. Its colour model gives the space: grey, RGB (YCbCr or RGB), or `DeviceCMYK` for CMYK and YCCK (the reader undoes YCCK's transform). A four-component JPEG with an Adobe `APP14` marker stores its samples inverted, as Adobe applications and Pillow write them, so it gets `/Decode [1 0 1 0 1 0 1 0]`, which is how poppler and pdf.js read such files. Since Pixels 0.11 so does one without the marker: Pixels takes it as inverted too, as libvips and Chrome do (its ADR-0025, `JpegHeader::ink_inversion`), and the PDF is to look like the image it opens. Such a file that does store full ink as 255 comes out inverted, there as here. Checked by rendering both kinds (`corpus/images`, from `scripts/generate-test-images.py`) in their four process colours; leaving out the `/Decode` fails either.

## D44: CID-keyed CFF as bare CFF
`otf-fonts` 0.3 gives a subset's bare CFF (`Subset::cff`, its D30), as asked in D42.
- **CID-keyed CFF** (most CJK OpenType fonts, and instanced CFF2) is embedded as `FontFile3 /CIDFontType0C` with CID codes. Every reader looks it up by CID through its charset. The D42 refusal is gone.
- **Name-keyed CFF** stays wrapped (`FontFile3 /OpenType`), addressed by glyph ID, which readers agree on.
- **Coordinates** are read by `Variations::from_coordinates` (its D31), which states the same positional rule D42 used; the face key still leaves out defaults and clamps, so equal positions share a face.
- Checked by rendering the Japanese test font in both poppler and Ghostscript against its outlines, which agree now. Writing glyph IDs instead of CIDs fails the check on a third of the inked pixels. Every font test now renders in both, when installed.

## D45: Creation acceptance
Phase 6's acceptance runs as `tsr accept` and a CI job of its own, like `interop`: it needs qpdf, poppler and Node. `tests/acceptance.rs` builds A4 invoices in Tamil + English, Devanagari, Arabic and Japanese from scenes, and checks:
- `qpdf --check`;
- text through our extractor and `pdftotext`, word for word;
- a poppler render with ink and no warnings;
- identical bytes on a rebuild.

It writes each PDF and its text to `target/tmp/acceptance/`, and `scripts/check-pdfjs.mjs` reads them with pdf.js, pinned in `scripts/pdfjs/package.json` as a dev tool. Under `tsr test` the test skips a missing tool; with `OTF_PDF_REQUIRE_TOOLS` set, as `tsr accept` sets it, a missing tool fails.
- **Right-to-left in poppler** is compared on letters and digits in order. Poppler places punctuation next to numbers by rules of its own: `1042 —` comes out `— 1042`, for files Chromium and LibreOffice print of the same text too. Our extractor gives the logical order, word for word. The Arabic sample avoids lam-alef, whose letters poppler reverses for every producer (D38).
- **pdf.js** must load and render every sample with no warning and ink drawn: an embedded font it could not parse would warn. Its text layer reads neither `/ActualText` spans (only a structure tree's) nor right-to-left order, so Tamil, Devanagari and Arabic come out garbled from Chromium and LibreOffice files as from ours. Those samples are render-only. Japanese, one glyph per character, must also give its text back. Our glyphs that carry no text (parts of a cluster whose text is in `/ActualText`) appear in pdf.js's text as stray characters: their raw codes. Mapping such glyphs in `ToUnicode` would put duplicate text into poppler and our extractor, so it is left as pdf.js's limit.
- **The Devanagari font** is a subset of Fonts' pinned Noto Sans Devanagari with its layout tables, so conjuncts and reph shape (`corpus/fonts`).

## D46: Page boxes
Print needs more than the media box: where the piece is trimmed, and how far its printing bleeds. `PdfWriter::set_page_boxes(page, PageBoxes)` sets a page's `/CropBox`, `/BleedBox`, `/TrimBox` and `/ArtBox`, each optional. Like links (D41), they are in the page's scene units as it was drawn, and are written in PDF space at `finish`; the media box stays the page's extent. `PageBoxes::for_print(trim, bleed)` gives the usual pair: draw on a page as large as the trim plus its bleed.
- **Checked when set:** a box must be finite, not empty, and inside the page. It must also lie inside the larger boxes given: trim and art inside bleed, all of them inside crop. PDF/X requires this nesting, and readers intersect boxes that break it, so a bad box is refused (`Error::InvalidPageBox`, naming the box) rather than silently changed. A box whose corners are given reversed is normalised.
- Unset boxes are left out, so readers take their defaults (crop is the media box; bleed, trim and art are the crop box).
- Checked through our document reader and poppler's `pdfinfo -box`, with an off-centre box to catch a wrong y flip, and by `qpdf --check`.

## D47: Fuzzing the writer
The six reading targets fuzz what a PDF file feeds us. The writer's inputs are the caller's: scenes, fonts, encoded images, links and boxes. `fuzz/fuzz_targets/write.rs` builds them from arbitrary bytes with a small interpreter. The bytes choose operations (fills, dashed strokes, linear and radial gradients with any stops, layers with clips and opacity, tags, glyph runs with whole or clustered source text, images) and their numbers. NaN, infinities and values at the ends of the range are mixed in on purpose.
- Glyph runs use a bundled font. They also name a font the scene records but the writer was never given, which must be refused, and glyph ids past the font's end. The scene mostly records handle 0 as the face the writer has, and sometimes as another, which must be refused as a mismatch (D48).
- The encoded image is arbitrary bytes, so JPEG passthrough and `otf-pixels` decoding see broken input through the writer.
- Links and page boxes name pages that may not exist.
- **Property:** nothing panics, and any document `finish` returns saves and reopens with exactly the pages added. Errors are fine: refusing input is the writer's job.
- No `arbitrary` derive: the scene types are 2D-Engine's, so the target decodes bytes itself rather than asking 2D-Engine to implement a fuzzing trait. `otf-fonts-core` and `otf-fonts-bundled` join the fuzz crate's dependencies at the workspace's versions. `scripts/fuzz.sh` runs it with the other targets.

## D48: Font identity
2D-Engine 0.3 scenes record which face each font handle stands for, as (`Font::fingerprint`, `Font::index`) (its D-97), and its renderers refuse a lent font that is not that face. `PdfWriter` does the same: before a scene is written, each font its glyph runs name is compared with the record, and a mismatch is `Error::FontMismatch`. Without it, fonts given to `add_font` in another order, or from another collection with as many faces, would embed the wrong font and draw the wrong glyphs, with text that still extracts as if it were right.
- **Checked up front,** in `add_resolved` before the page writer starts, so a refused scene adds no page, no font use and no resources. The writer can be given the right fonts and the same scene written again.
- **Per handle used,** as 2D-Engine's SVG writer checks it: a recorded face no glyph run names is not checked. A run whose handle the scene records no face for (only the low-level encoder can make one) is a mismatch with `expected: None`.
- A font not given to the writer is still `Error::MissingFont`, checked first.
- The fingerprint is of the font file's bytes, so the same file loaded twice is the same face. It catches mistakes; it is not an integrity check.


## D49: Box shadows
2D-Engine 0.4 scenes draw box shadows (its D-99), for Tailwind's `shadow-*` and `inset-shadow-*`. PDF has no blur, so a shadow is written as Chrome prints one: an image of its density under a vector clip.
- **The mask** is `otf_2d_engine_raster::shadow_mask`, the function 2D-Engine's CPU renderer evaluates, so the two agree by construction. It is an 8-bit `DeviceGray` image over the shadow's extent, Flate-compressed and marked `/Interpolate`. A luminosity soft mask (`/SMask` in an `ExtGState`) draws it, in a `DeviceGray` transparency group, in the shadow's local space. Equal masks share one image, so a grid of identical cards embeds it once.
- **The colour is a fill, not image samples.** The shadow's colour is filled over the mask's area, under the soft mask, with the same operators as any fill: RGB exact rather than quantised to 8 bits, and CMYK and spot inks pass through as themselves. Constant alpha is the state's `ca`.
- **The box's edge is a vector path.** An outer shadow is clipped to the mask's area minus the box (even-odd), an inset one to the box, with the box's rounded corners as curves. Only the blur is sampled, so the edge stays sharp at any zoom or print resolution.
- **Resolution** is a writer option: `set_shadow_resolution`, 150 dpi by default, at the page's scale (points per unit × the transform's longer axis), for pages added afterwards.
- **Limit.** `set_max_mask_pixels`, 2²⁴ by default. A mask over it is `Error::ShadowTooLarge`, checked for every shadow before anything of the page is written: a shadow is never dropped or drawn coarser to fit.
- **Checked** against 2D-Engine's CPU render of the same sRGB scene, Tailwind's `shadow-sm` to `shadow-2xl` and `inset-shadow-sm`, a zero-blur shadow, shadows past the page's edge, and a shadow in a translucent layer. Poppler's Cairo backend at 96 dpi is within 2 codes away from the box's edge and 6 on it (16 for dense shadows). Poppler's Splash and Ghostscript, shrinking the 150 dpi mask to 96 dpi, sample it about a pixel off, which darkens small shadows by up to 15 codes next to the box. Both match from 192 dpi up, where they enlarge the mask, so the test checks Splash at 192 dpi. That is how those renderers scale soft masks, not the file. Text extraction is unchanged by shadows, through our extractor and `pdftotext`.
- **Since 2D-Engine 0.8** a box may have elliptical corners (its D-119), and its clip has the same ellipses; a shadow without blur has a hard edge in the mask (its D-120), where the least blur was. At 96 dpi the corner pixel of such a shadow is up to 38 codes from the engine's, as the mask's pixels do not line up with the page's.
- The writer fuzz target draws shadows with arbitrary values, resolution and limit (D47).

## D50: Blend space
2D-Engine 0.4 lets a scene declare that it composites in gamma-encoded sRGB, as CSS, Canvas 2D and PDF specify (its D-100); linear light stays its default. PDF mixes translucency in the blending colour space of the transparency group it is in. A page that names none leaves the choice to the viewer, which may pick a CMYK output intent or its own working space.
- **An sRGB scene** names it: every page of one that uses transparency gets `/Group << /Type /Group /S /Transparency /CS /DeviceRGB >>`, and so does every layer form it writes (forms exist only for translucent layers). Viewers then mix as the scene says: 60% white over black is 153, as the engine renders it and as Chrome does. The page-level group is also one of the cheap wins an external review listed.
- **Transparency** means what changes how colours mix: a fill or stroke alpha below 1 (solids, gradients' constant alpha, images drawn translucent), a soft mask (gradients with varying alpha, box shadows, D49), a translucent layer, or an image with alpha. Overprint, clips and opaque layers are not. A page with none is written byte for byte as a linear-light one, as before.
- **A linear-light scene** is written as before, with no page group and its forms' groups naming no space. Its translucency renders as encoded-sRGB mixing in viewers (153 where the engine gives 203), the difference D-62 leaves to the writer. Writing linear light faithfully would need every translucent region rasterized; a caller who wants the browser's result declares sRGB.
- The group is the page's: a document can mix pages of either space.
- Checked with poppler's Splash and Cairo (153 ± 1 for 60% white over black in both spaces, with the engine at 153 and 203), the groups' presence for each kind of transparency and its absence otherwise, and byte-identical output for opaque pages. The writer fuzz target sets either space.

## D51: Page labels, destinations and how a document opens
The catalog's entries for numbering, addressing and opening a document were missing from creation. They live in `otf-pdf-doc` as typed setters and readers on `Document`, so an existing file can be edited too, and `PdfWriter` exposes the same types, because pages, and so destinations, are known there by index and scene units.
- **`PdfWriter` checks what it can at once and the rest in `finish`,** as bookmarks do (D41): a destination or label may name a page not added yet. A missing page or name is an error, not a dead link.
- **Named destinations** go in the `/Names /Dests` name tree, keyed by the name as a text string. A name added twice is refused: links already made to it would silently go elsewhere. On a `Document`, adding a name replaces it, in the old `/Dests` dictionary too.
- **The open action** is a place in the document. The writer refuses a URI: opening a file should not open a web page. `Document::set_open_action` takes any action, for callers who edit files.
- **Page labels** always cover page 0, as the tree must; pages before the first range given are numbered from 1. They go by index and do not follow pages moved later.
- **Reading is lenient:** an unknown name or a wrong type is as if absent. A label's number is written in digits past 9 999 in Roman numerals or 100 letters, so a hostile start value cannot ask for millions of characters.
- **Viewer preferences** at their default are not written, and entries `ViewerPreferences` does not cover are kept.
- Checked by reading back, `pdfinfo -dests`, `qpdf --check`, and poppler-glib (labels, page mode and layout, print scaling, duplex, finding a destination). poppler-glib does not report the other preferences, so those are checked by our reader only.

## D52: The structure tree as a tree of values
Tagged PDF (Phase 7) needs the logical structure read, edited and written. `Document::structure` and `set_structure` treat it as `outlines` and `set_outlines` treat bookmarks: a tree of plain values read whole and written whole, so nothing that indexes it can fall out of step.
- **One writer.** The parent tree, the ID tree, `/MarkInfo` and the `/StructParent(s)` keys are derived from the tree in `set_structure` alone. `PdfWriter` builds the same `StructureElement`s and calls it, so created and edited files are tagged by the same code.
- **Editing keeps what it does not know.** An element keeps its object, so a bookmark's `/SE` still finds it. Entries without a field stay in `extra`; other attributes stay beside the table ones that have fields. The root's `/RoleMap` and `/ClassMap` stay, as do owners' keys in the parent tree, so untouched pages are not rewritten.
- **Reading is lenient, writing is not.** A cycle or an element met twice is read once, and wrong types are skipped. Two elements with one `/ID`, an element without a role, and an annotation in two elements are refused. An empty `/ID`, which real files carry, is kept and not indexed.
- **Limits:** nesting by `max_depth`, count by `max_objects`, and an `/MCID` over 2²⁰ is refused when writing, as the parent tree's arrays are as long as the highest one.
- Page edits do not touch the tree: elements of a deleted page stay until the caller edits them out.
- Checked on the external corpus (`corpus/baseline/structure.txt`): all 3,842 files read, and each tree is the same after being written back, but for one test file whose fault is a repeated ID.

## D53: Tagged PDF from content tags
Amends D37's tags. A scene's content tags (2D-Engine D-65) become the document's structure tree. A document is tagged when any of its scenes has a tag with a role (or with alternate text or a language, which makes a `Span`); one without is written byte for byte as before.
- **One root.** Every element is under one `Document`, in the order drawn, pages in order. A `Document` tag at the top of a page is that root, not another.
- **IDs join.** A tag whose ID an earlier one had continues that element, on the same page or a later one: a paragraph over a page break is one `P`, a table one `Table`. The ID is written as the element's `/ID`. The same ID with another role is a mistake and refused. An ID with no role is SVG's and transparent.
- **Marked content is flat.** Each sequence belongs to the innermost element and ends at the next tag or layer boundary. Sequences are never nested, since an artifact inside content, or content inside an artifact, is forbidden. A translucent layer's form marks its own content (`/Stm` references), and its `Do` is in no sequence, as a form in one could not have content of other elements.
- **Artifacts.** What is in no element is `/Artifact`: a page's background, an `Artifact` tag's content, all of an untagged page in a tagged document. So are shapes drawn directly in a grouping element (a table's rules, a section's background). Text or an image there is content, kept with that element.
- **Roles** are PDF 1.7's standard types; others would need a role map to mean anything to a reader, so they are refused.
- **What a tag cannot carry** is PDF's own and stays here rather than in the scene: `set_tag_attributes(id, …)` gives `/ActualText`, a title, scope and spans, by ID.
- **Links** are annotations the scene does not know, so `add_tagged_link` names their `Link` tag. The description (`/Contents`) is the element's text. A link tied to none gets a `Link` element at the end of the document: reachable, but without a description.
- **Refused scenes** change nothing: tags are checked before writing, and merged into the document once the page is written. Elements nest at most 200 deep, as readers (ours at 256) stop following beyond that.
- Checked by reading back, `pdfinfo` (`Tagged: yes`, and `-struct-text` for the tree), `qpdf --check`, and that every painting operator is in exactly one sequence.

## D54: PDF/UA-1 output
`PdfWriter::set_ua_profile(UaProfile::Ua1)` writes a document that conforms, or none. `finish` checks every rule before building anything and returns all violations at once, each with the standard's clause and the element by role, ID and page. Nothing is put right silently: a missing title bar setting or a scope left out is an error, as the author must know what the document claims.
- **Rules are data:** a table of clauses and checks with their parameters (`ua.rs`). PDF/UA-2 is another table over the same checks, with new checks where it asks for something new. What the writer always does (fonts embedded, tab order, artifacts, no nested sequences) has no rule.
- **Where the standard is met by more than one means,** any passes: a figure's `/Alt` or `/ActualText`. An empty alternate text is a violation that says to tag a decoration as an artifact.
- **Stricter than veraPDF:** a table must have a header cell, and every `TH` a scope. veraPDF cannot tell a table without headers from one whose headers are mistagged; we would rather ask. `/Headers` is not offered, so a table too irregular for scopes cannot be written yet.
- **Set on the writer:** title and language are rules, so `set_info` and `set_lang` exist there too. Changing them on the finished `Document` is the caller's to answer for.
- **Unicode for every glyph.** Tamil and other clusters carry their text in `/ActualText`, and their parts had no `ToUnicode` entry on purpose, since text extractors would read it twice. PDF/UA wants an entry for each. So under the profile every glyph without text of its own is drawn under an `/ActualText`, which replaces it, and `ToUnicode` gets a stand-in: the character the font has it for, else the cluster's text for its first base, else a zero-width space. Text still extracts once, through our extractor and `pdftotext`. This changes how pages are written, so the profile is set before the first page.
- A glyph without source text, or `.notdef`, is a violation naming its element, artifacts included.
- **The claim** (`pdfuaid:part`) is in the XMP packet, and `set_info` keeps it (D23). `Document::set_pdfua_part` makes the claim alone, without checks, for callers who edit files.
- **veraPDF** (`tsr verapdf`, its own CI job, image pinned at 1.30.4) finds no failure in a two-page sample in Tamil and English with every kind of content and element. A document that only claims to conform must fail, so a check that passes everything is noticed. Taking the stand-ins out makes the sample fail 7.21.7.
- Software checks only this much. Whether alternate text says what a figure shows, and whether the order drawn is the order to read, takes a person.

## D55: PDF/A-2 and PDF/A-3 output
`PdfWriter::set_pdfa_profile(PdfA)` writes PDF/A-2 or -3 at level B, U or A, alone or with PDF/UA-1 (D54). As there, a document conforms or is refused with every violation listed, and the rules are data.
- **Two places check.** The writer checks what only it sees: colours, glyphs, tags, page sizes, how deep `q` nests. `Document::pdfa_violations` audits objects, with a table of clauses and tests of one dictionary.
- **The finished document is held to its claim.** After `finish` a caller can still attach files, set actions or ask for encryption, so `save` runs the audit again and refuses with `Error::NotPdfA`. Only a claim made in the session holds: a file opened with a claim saves as before, since it was not our claim. `set_pdfa(None)` lifts it.
- **Colour.** The output intent is sRGB, which covers DeviceRGB and DeviceGray. It does not cover DeviceCMYK, so CMYK ink, a CMYK JPEG and a spot colour's CMYK alternate are refused rather than converted. A CMYK output intent needs a press profile, whose licence is the caller's: not offered yet.
- **The ICC profile is ours** (`icc.rs`, under 700 bytes): built from the published primaries and curve of IEC 61966-2-1, so no licence comes with it. No sibling project makes one.
- **Interpolation.** PDF/A forbids `/Interpolate`. Shadow masks and smooth images are written without it under the profile, so a viewer chooses how to scale them. This is the one thing the profile changes in how a page may look.
- **Unicode** (levels U and A) uses D54's stand-ins. Level A refuses private-use characters, which would need an `/ActualText` that says what they mean.
- **PDF/A and PDF/UA together:** PDF/A does not know the PDF/UA identification, so the XMP packet describes its schema.
- **Attachments.** PDF/A-2 takes only PDF/A files, which we cannot validate, so it takes none. PDF/A-3 takes any that say how they relate to the document (`AttachmentOptions::relationship`) and have a MIME type. Factur-X builds on this.
- **Links** get the Print flag, as every annotation must.
- **The audit** reads no page content. It reports a font that is not embedded even if nothing is drawn with it, which the standard lets be: 8 of veraPDF's conforming files, listed in `corpus/baseline/pdfa.txt`. It finds nothing in any other conforming file of parts 2 and 3 there, and where it reports a non-conforming file its clause numbers agree with the file's.
- Checked with veraPDF (`tsr verapdf`): the D54 sample at all six profiles, one file that is PDF/A-2a and PDF/UA-1 at once, a plain untagged page, and an attachment in PDF/A-3b, with no failure. The same samples without their output intent must fail.

## D56: Blend modes, groups, soft masks, text modes and patterns
2D-Engine 0.6 scenes say these things in PDF's own terms, so each is written as PDF has it, not flattened.
- **Layers.** A layer is a transparency group when it has opacity, a blend mode, a mask or shadows, is isolated or knockout, or is an element of a knockout group. Any other is `q`, its clip and `Q`, as before. The group's space is D50's: `DeviceRGB` for an sRGB scene, none named for a linear-light one.
- **Knockout.** In a knockout group each draw replaces the last by its shape. A fill and stroke in two passes is therefore put in one form, and a shadow's density is marked as shape (`/AIS`) with its colour's opacity in a form inside. poppler blends wrongly inside a knockout group that is not isolated, in both backends, so that case is compared with Ghostscript, which agrees with the engine exactly.
- **Luminosity masks.** The engine weighs colours by Rec. 709 over black; PDF's weights for `DeviceRGB` are 0.30, 0.59 and 0.11. So in such a mask solids and gradient stops are written as the grey of their luminance, in a `DeviceGray` group. Two cases keep PDF's weights: images with colour, and a mask with a blend mode in it, which needs its colours.
- **Text modes.** `Tr` 0 to 7. Fill and stroke are one `Tr 2` only if the stroke is opaque; PDF knocks the fill out under a translucent one where the engine paints over it, so then it is two passes. Emboldened text widens its fill with a stroke, so its outline is a second pass as well.
- **Text clips.** The run that asks for the clip clips as it is drawn (`Tr` 4 to 7) if it is one opaque run and the layer follows at once. Otherwise the clip shows its runs again in one text object in `Tr 7`. PDF clips to a glyph's own outline, so emboldened text clips through an alpha mask of its drawing.
- **Text is read once.** Any second showing has an empty `/ActualText`, and in a tagged document is an artifact.
- **Patterns** are `PatternType 1`, `PaintType 1`. An uncoloured pattern is written in its paint's colour rather than as `PaintType 2`: it may paint with opacity and shadows, and the same pattern in one colour is written once in a document. A cell with a blend mode is an isolated group, as in the engine. A pattern under a singular transform is refused.
- **Not isolated from the page.** The page group is isolated, so a blend over bare page sees nothing, as in the engine on a transparent target.
- **Checked** against 2D-Engine's CPU render away from edges (where antialiasing differs by reader): blend modes, groups, text modes, patterns and masks within 2 codes in Cairo or Ghostscript; Splash within 4 for blends and 2 for text modes and masks, and 28 at a thin join of a patterned letter. Text clips differ by up to 13 on the rims of letters. The scenes are read back, and `qpdf --check` is clean.
- The writer fuzz target draws all of it. It had been refusing nearly all its pages, whose size it read after the input had run out; it now finishes documents, and `scripts/fuzz.sh` starts it from long seeded inputs.

## D57: Drop shadows of any shape
A layer's shadows (2D-Engine D-110) are blurs of whatever it draws. They go the way of box shadows (D49): the density as a `DeviceGray` image in a luminosity soft mask, the colour filled under it.
- **The engine renders the density.** The layer is recorded into a scene of its own with one black shadow and drawn by `otf-2d-engine-cpu`, with the layer moved out of the window so that the shadow alone is in it. The CPU renderer is thereby a dependency of `otf-pdf-write`. A second blur here could disagree with the engine's; a function in the engine giving a layer's shadow mask would make the recording unnecessary.
- **Order.** The shadows and then the content are one group with the layer's opacity and blend; the clip and mask are the content's, and a shadow leaves them. The content stays vectors and text.
- **Tags.** A shadow is an artifact.
- **Limits** are D49's and cover shadows in patterns. The window is known before drawing: glyphs and images are measured, since a scene knows neither's size.
- **Checked:** within 6 codes of the engine away from edges in Cairo at 96 dpi. At 192 dpi, enlarging the 150 dpi mask, thin letters' shadows are up to 20 off next to the letters; a higher `set_shadow_resolution` narrows that.

## D58: PDF/A-1
D55 left part 1 out. It is the one part that forbids transparency, which D56 adds a good deal of, and archives still ask for it.
- **Transparency is refused by name:** an opacity below 1, a gradient with varying opacity, an image with alpha, a box or drop shadow, a blend mode, a soft mask, an isolated or knockout group. Each names its element. Nothing is flattened.
- **PDF 1.4.** `save` refuses other than PDF 1.4 with a classic cross-reference table, which `SaveOptions::for_pdfa` gives; incremental saving is refused, as it keeps the file's structure. The ICC profile is version 2, with the curve as a table, and CID fonts have a `/CIDSet`.
- **Refused as well:** at level A the roles PDF 1.4 does not have (`THead`, `TBody`, `TFoot`, ruby and warichu), which veraPDF fails too; attachments, layers, OpenType font files (a name-keyed CFF font), JPEG 2000.
- **The audit** has part 1's clause for each shared rule, and rules of its own. On veraPDF's files for 1a and 1b it reports three conforming ones, for objects that nothing uses, now in `corpus/baseline/pdfa.txt`.
- Checked with veraPDF: the report sample without transparency at 1b and 1a. A page of every D56 and D57 feature passes 2b, 2u, 2a, 3b, 3u, 3a and PDF/UA-1.

## D59: Rendering a page gives a 2D-Engine scene
Phase 8 was planned as a raster device drawing into `otf-pixels` buffers, beside an SVG device. It is one device instead: `otf-pdf-render` turns a page into a 2D-Engine scene.
- **One result, many uses.** A scene can be shown by the browser, rendered to an image by the engine's backends, and written as SVG by `otf-2d-engine-svg`. It can also be written back as PDF by `otf-pdf-write`.
- **PDF keeps no rasterizer.** Coverage, blending, groups, masks and filters are the engine's, where they are tested and made fast once. The writer already describes pages by scenes (D35), so reading and writing meet in the same model.
- **Image codecs go into `otf-pixels`:** JBIG2 (generic, symbol and halftone regions), JPX (JPEG 2000) and CCITT G3/G4. They are image formats with uses beyond PDF, and Pixels has the fuzzing and limits for decoders. This closes the question D9 left open.
- **Needed from 2D-Engine,** as a scene cannot say them yet:
  - mesh shadings: free-form and lattice-form Gouraud triangles, Coons and tensor-product patches (PDF types 4 to 7). Function-based shadings (type 1) are not in this list; how to draw them is decided in Phase 8;
  - colour through ICC profiles, CMYK as the output intent or a profile defines it, and Lab.
- Until the engine has these, a page that uses them is reported by a diagnostic rather than drawn wrong without a word.

## D60: Supply-chain and fuzz-reach gates
As in Fonts, 2D-Engine and Pixels.
- **`tsr deny`** and a CI job run `cargo deny check`: advisories, yanked crates, licences and sources. The licences are the ecosystem's four. BSD-3-Clause is excepted for `brotli` and `alloc-no-stdlib` by name: they are the encoder our tests make streams with, and no published crate of ours has them.
- **One copy** of `read-fonts` and `skrifa` is required, as two would put two kinds of font in one program. Two versions of any other crate, the otf ones included, are allowed: `cargo deny` warns of them and passes.
- **Reach.** A fuzz target that refuses its inputs early finds nothing and still passes, as the writer's did until 0.6. Each target now says at its top what counts as reaching what it tests, reports how many inputs did, and `tsr fuzz` fails one under 20%. The readers get there with files damaged in up to four bytes, and pages made around the input; the writer with long seeded inputs.

## D61: Images in ICC profiles
- **As they are.** An image that carries an ICC profile is written in it (`ICCBased`), its pixels unconverted, a JPEG byte for byte. Converting to sRGB would clip what sRGB lacks, and a JPEG would have to be decoded and encoded again. A caller who wants sRGB opens the image with `otf-pixels`, which converts by default, and uses `add_image`.
- **sRGB profiles too.** They are written like any other: which profiles are sRGB in all but name is `otf-pixels`' judgement, not ours, and one is embedded once however many images use it.
- **A profile that cannot be the pixels'** (damaged, a device link, another colour model) is left out, as browsers and `otf-pixels` do, and the image is in the device's space.
- **PDF/A.** Part 1 allows ICC version 2 only, the others up to 4. A newer one is a violation naming the element, not a conversion.
- **Intent.** Set for each image (`/Intent`). Everything else a scene draws is in device or spot colours, for which an intent says nothing, so there is no `ri` operator.
- Drop shadows and masks, which 2D-Engine renders, take the pixels converted to sRGB.

## D62: Annotations are drawn by scenes
- **An appearance is a scene**, written by the same code as a page's. Those of notes, marked text and ink are built here. Free text and stamps take the caller's scene: this crate lays out no text (D35), and otf-fonts already does.
- **At its own size.** A caller's scene is drawn from the top-left corner of its area in its own unit, not stretched to it, and cut off outside.
- **Highlights multiply** with the page, so the text under them stays readable. PDF/A-1 has no transparency and refuses them by name; an opaque highlight would hide the text.
- **Quadrilaterals** are written top left, top right, bottom left, bottom right, as Acrobat does and readers expect, not counterclockwise as ISO 32000-1 has it.
- **They print**, which PDF/A asks for, and notes neither zoom nor turn.
- **Tagged**, each is an `Annot` element after everything else (`Span` in PDF/A-1a, as PDF 1.4 has no `Annot`). PDF/UA-1 refuses one without contents.
- No dates are written: the same input gives the same bytes.
- Editing the annotations of an existing file is Phase 4's.

## D63: Layers are content tags
- **A tag of the role `OC`**, whose ID is the layer's, puts what it holds in a layer, written as marked content `/OC`. Scenes have no word for optional content, and need none: tags already nest strictly with scene layers, are never drawn, and are for vector writers. The role is PDF's own for it, and no structure type has the name.
- **Outside the structure.** Such a tag is no element, and does not make a document tagged.
- **Added first.** `add_layer` gives a layer its name and state, and a scene that names another is refused, so a misspelt ID is an error and not content that always shows.
- **One configuration**, named, listing every layer, without automatic states, as PDF/A-2 and PDF/UA-1 ask. So no separate state for printing.
- **A text clip** is drawn with the text it repeats (D56) only if no tag is between them in a document with layers: a reader that skips hidden text skips its clip too.
- **A drop shadow** is one image for its whole group, so a layer hidden inside it keeps its shadow.

## D64: Palettes and stencils
- **Palette.** An image of 256 colours or fewer, that would take fewer bits a pixel, is compressed both ways, and written as `Indexed` when that and its palette are smaller. Greys gain only below 8 bits. The colours are in order of value, so the same image gives the same bytes. Its soft mask, if it has one, and its ICC profile (the palette's base) stay.
- **Stencil.** An image whose pixels are each opaque in one colour or fully transparent is an `ImageMask` of one bit, painted in that colour. It needs no soft mask, and so is no transparency: PDF/A-1 takes it, and its page needs no blending group.
- **Not stencils:** an image in an ICC profile, as the colour a page sets is in a device's space, and one with partly transparent edges, which a stencil would make hard.
- Smooth sampling is still asked for with `/Interpolate`. A stencil's edges stay harder than a soft mask's when it is enlarged, in readers that do not smooth stencils.
- JPEGs are kept as they are, whatever they show.

## D65: Font tables are looked up, not read through
- **Cause.** `CMap::codes` compared each byte shown with every code space range, once for each code length: 99,000 ranges and 2,000,000 bytes are 8 × 10¹¹ comparisons, from a file of 445 KB. Stack samples of that file were all in that loop. CIDs, `ToUnicode`, `/W` and `/W2` had the same loop for each character, over their own ranges.
- **Ranges** (`Ranges`) are sorted once into pieces that do not overlap, each with the range that wins there, the last given, as before. There are at most twice as many pieces as ranges, whatever overlaps, and no range is expanded. A lookup is a binary search.
- **Code space** (`CodeSpace`). A range is a block: each byte has its own bounds, so `<8140> <9FFC>` is not one run of numbers. Those that are one run are sorted, merged and searched. For the others there is one bit for each block, place and byte value; a code is in the space if some block's bit is set for all its bytes.
- **Limits, as errors.** Blocks cost time for every character still, one step for 64, so there may be 256 (`max_code_space_blocks`); real CMaps have fewer than ten. `max_font_entries` replaces a cut-off that dropped the rest in silence. `max_code_text` is ISO 32000-2's 512 bytes for a code's text, as that text is copied for every character. A font over a limit fails the page: `FontLoader::load` returns a `Result` for it.
- **Loading.** Font dictionaries that are no objects are kept for the content stream that names them, and the parts fonts share for the document, so that many small fonts cannot each read one large table again.
- The output still grows with the characters shown, each up to 512 bytes of text. `max_decoded_size` bounds the characters; hosts that take uploads should lower it.

## D66: Letter-spaced words carry their text
Amends D37's text extraction. `scripts/measure-letter-spacing.py` (`tsr measure:letter-spacing`) gives the numbers here, from poppler 25.03.0 and pdf.js 6.5.438.
- **Why.** Readers find words by the gaps between glyphs, and letter spacing is gaps. Typeset's "INVOICE" at 0.1 em (`tracking-widest`) came back from `pdftotext` as "INVOI CE". At exactly 0.1 em rounding decides: of 13 sizes, 4 read back whole.
- **Not `Tc`.** The idea was that readers count character spacing into each glyph's advance. They do not: written as `Tc`, 3 of the 13 read back whole, and elsewhere it is as gaps are, or worse (0.15 em with `-raw`: 9 against 13).
- **`/ActualText`.** Each word is in a `/Span` whose `/ActualText` is its characters. Poppler gives all 13 sizes whole at every spacing measured, 0.025 to 0.4 em, with `-raw` and without. Glyphs keep their places and their `ToUnicode`. Spaces are glyphs between the spans, and a word of one cluster has no gaps, so needs no span.
- **What is letter-spaced.** Since 2D-Engine 0.8 a run can say (`TextRun::letter_spacing`, its D-121), and is believed: any spacing but zero is letter spacing, and zero is none, whatever the positions are. Nothing is shaped. `None` says the producer did not tell; then the writer finds out from the positions, which do not say why glyphs are where they are. It shapes the run's text in its own font (`otf-fonts-shape`, as letter-spaced text is shaped: without optional ligatures; else with them; else without kerning) and takes the first that gives the run's glyphs and clusters and leaves one step. The step is what each cluster in a word is moved by beyond that shaping, and has to be the same for all, to 1/10,000 em, under which the writer takes positions for rounding. If it is zero the text is plain, kerned or not; if not, it is letter-spaced. Steps next to a space do not count, as justification and word spacing add to them. Runs in which no glyph in a word is off its advance are plain without shaping.
- **Where shaping cannot tell,** the run is written as before: glyphs that default shaping does not give (small capitals, say), or uneven steps. Kerning that depends on a language the scene does not name could pass for spacing only if it moved every pair in the run alike; the span would still say the right text. A producer that sets `letter_spacing` avoids all of this, and the cost of shaping.
- **Runs without source text or clusters** are not looked at: a run without text has none to give, and one with its text whole is in one `/ActualText` already.
- **Right-to-left runs stay letter by letter.** Poppler reads a replacement of several letters there backwards (D37), so a span would turn a Hebrew word that reads right today around.
- **In tagged documents** the spans are inside the element's marked content, and have no MCID. ISO 32000-2, 14.6 lets marked content nest. veraPDF passes it for PDF/UA-1 and every PDF/A profile, and pdf.js reads each element whole. Poppler's structure mode (`pdfinfo -struct-text`) does not: it takes the end of any marked content inside an element's, a `/Lang` span too, for the end of the element's. Tamil and other clusters in `/ActualText` have met that since D53. `pdftotext` is not affected.
- **pdf.js** does not read `/ActualText`, so it still splits words spaced by more than about 0.1 em: at 0.15 em none of the 13 is whole, however written. Up to 0.1 em all are.
- In our extractor a letter-spaced word is one `TextChar`, as other replacements are.

## D67: Supported processors
The organisation's [Code Policy](https://opentechf.org/policies/code-policy) supports x86-64-v3 and any 64-bit ARM processor, and 2D-Engine 0.9 needs it (its D-124): its pixel loops, which draw our shadow masks, are plain Rust vectorized for the processor the program is built for.
- **We state it and set nothing for users.** The READMEs say what is supported; whoever builds the program passes `-C target-cpu=x86-64-v3`. Without it the bytes written are the same.
- **Our own tasks** build with it, in the `RUSTFLAGS` of `tasks.toml`.
