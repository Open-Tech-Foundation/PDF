# Changelog

All notable changes to the `otf-pdf` crates are documented in this file. The crates
release in lockstep: one version, one tag, one set of notes. Prefix each entry with the crate it
touches.
Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
versioning: [SemVer](https://semver.org/).

## [Unreleased]

## [0.9.0] - 2026-12-30

### Changed
- **Breaking, otf-pdf-write:** moved to Pixels 0.12, whose `Image` is in the
  API. The files written are the same.

### Internal
- The lint job passes with Rust 1.101's clippy.

## [0.8.0] - 2026-12-30

### Changed
- **Breaking, otf-pdf-write:** moved to 2D-Engine 0.9, whose types are in the
  API. The files written are the same. x86-64 programs need x86-64-v3, which
  includes AVX2, as the organisation's Code Policy sets out; any 64-bit ARM
  processor is supported (D67). Build x86-64 programs with
  `-C target-cpu=x86-64-v3`: without it shadows take longer to write.

## [0.7.0] - 2026-12-30

### Added
- **otf-pdf-write:** images that carry an ICC profile are written in it, as
  `ICCBased`, each profile once (D61), and `PdfWriter::set_image_intent` sets
  an image's rendering intent (`RenderingIntent`, `/Intent`). A CMYK JPEG
  with a profile is allowed in PDF/A, where one without is not. A profile
  newer than the PDF/A part allows is a violation that names the element.
  Checked in poppler, and with veraPDF for PDF/A-1b, -2b and -3b.
- **otf-pdf-write:** annotations (`PdfWriter::add_annotation`, D62): notes,
  highlights, underlines, strikeouts, free text, stamps and ink, each with an
  appearance stream, so readers show them without `/NeedAppearances`. Free
  text and stamps look as the scenes given for them do. In tagged documents
  they are `Annot` elements, and PDF/UA wants their contents; PDF/A-1 refuses
  a highlight, which blends. Checked in poppler and pdf.js, and with veraPDF.
- **otf-pdf-write:** layers that readers can show and hide (optional content,
  D63): `PdfWriter::add_layer`, visible or hidden at first, and locked or not.
  A scene puts content in one with a content tag of the role `OC`
  (`LAYER_ROLE`), written as marked content `/OC`. Poppler and pdf.js hide
  the ones that are off. PDF/A-1 refuses them.
- **otf-pdf-write:** an image of 256 colours or fewer is written with a
  palette (`Indexed`, 1 to 8 bits a pixel) when that is smaller, and one
  whose pixels are all one colour or fully transparent as a stencil
  (`ImageMask`) painted in it, which is no transparency, so PDF/A-1 takes it
  (D64). `otf-pixels` decodes both to the pixels given.

### Changed
- **otf-pdf-write:** `add_encoded_image` no longer converts an image to sRGB
  from its profile, or ignores a JPEG's: it writes the pixels as they are, in
  that profile.
- **otf-pdf-text:** a letter-spaced word our writer wrote comes back as one
  `TextChar` holding the whole word, as any `/ActualText` does, and not one
  for each letter (D66). Code that counts or places letters by `TextChar`
  sees fewer. The text itself is the same.
- **Breaking, otf-pdf-write:** moved to 2D-Engine 0.8, Fonts 0.12 and
  Pixels 0.11, whose types are in the API; and **otf-pdf-syntax** to
  Compress 0.4. Code that sets `LayoutOptions::overflow_wrap` changes, as it
  is an `OverflowWrap` now (Fonts 0.10). Box shadows may have elliptical
  corners, and one without blur has hard edges in its mask. Conic gradients
  are refused by name, as PDF has no shading for them. Flate streams have
  different bytes, and are a little smaller, as Compress 0.4 packs them
  better; the three committed example PDFs are regenerated for that alone.
  Their objects are the same but for the `/ID` made from those bytes, and
  they render to the same pixels.

### Fixed
- **otf-pdf-write:** a CMYK JPEG without an Adobe marker is written with the
  `/Decode` that inverts it, as one with the marker is. Pixels 0.11 opens
  both as inverted, as Chrome and libvips do, so the PDF now looks like the
  image. One that stores full ink as 255, without a marker, was right before
  and is now inverted.
- **otf-pdf-syntax:** a damaged Flate or Brotli stream, read leniently, keeps
  everything that decodes before the damage. The output of the last 1 KiB of
  input before it was lost.
- **otf-pdf-write:** letter-spaced words read back whole. Poppler takes the
  gaps in them for spaces at some sizes ("INVOI CE" at 0.1 em), so each word
  carries its text as `/ActualText` (D66). Nothing moves. Text that is only
  kerned, and right-to-left text, is written as before. A run that says its
  spacing (`TextRun::letter_spacing`, 2D-Engine 0.8) is taken at its word;
  others are shaped again to tell spacing from kerning. pdf.js does not read
  `/ActualText`, and still splits words spaced by more than about 0.1 em.
- **otf-pdf-font:** a small file could keep text extraction busy for minutes
  (a 445 KB one, over a minute): the code space of a CMap was read from the
  start for every byte shown, and its CID and Unicode ranges, and `/W` and
  `/W2`, for every character. All are put in order once now, and looked up
  (D65). That file takes 0.08 s. A font written in a page's resources is
  loaded once for each content stream, not at every `Tf`, and CMaps, widths
  and font programs that several fonts share are read once.
- **Breaking, otf-pdf-font, otf-pdf-content, otf-pdf-syntax:** a font table
  over a limit is `Error::Limit`, where entries past 1,048,576 were dropped
  and a CMap too large to decode read as none. The limits are
  `Limits::max_font_entries`, `max_code_space_blocks` and `max_code_text`,
  each with its `LimitKind`. So `FontLoader::load`, `load_font` and
  `CMap::parse` return a `Result`, and `CMap::parse` takes the `Limits`.

### Internal
- `tsr measure:letter-spacing` measures how poppler and pdf.js read
  letter-spaced text (D66).
- Decided (D59): `otf-pdf-render` will turn a page into a 2D-Engine scene, not
  into pixels, and the JBIG2, JPX and CCITT decoders go into `otf-pixels`.
- **otf-pdf-write:** a test holds the pixels given to 2D-Engine to what
  `Image::from_srgb_premultiplied` (Pixels 0.10) reads back. There was no copy
  of that conversion here to replace: nothing turns premultiplied pixels into
  straight ones.
- `tsr interop` works with pikepdf 10, which renamed the call it checks files
  with, and allows a page without `/Resources`, which qpdf 12.4 warns of, if
  the file it was saved from has it.
- `cargo deny` is a gate (`tsr deny`) and a CI job (D60). Two versions of an
  otf crate are a warning, not an error.
- Every fuzz target reports how many inputs reach what it tests, and
  `tsr fuzz` fails one under 20% (D60). The targets that read PDFs damage
  valid files and build pages around their input to get there. Of the text
  target's inputs, a quarter are the content of a page and half the tables of a
  composite font, and it starts from CMaps made to be slow (D65).

## [0.6.0] - 2026-12-23

### Added
- **otf-pdf-write:** What 2D-Engine 0.5 and 0.6 scenes add (D56). All 16
  blend modes are written as `/BM`; isolated and knockout layers as
  transparency groups with `/I` and `/K`; alpha and luminosity soft masks as
  `/SMask`, luminosity over a black backdrop (`/BC`); text render modes as
  `Tr` 0 to 7, invisible text (an OCR layer) and text clips included; and
  tiling patterns as coloured `PatternType 1`, on fills, strokes and text.
  Text is read once however often it is drawn. Compared with 2D-Engine's CPU
  render in poppler and Ghostscript, and checked with qpdf.
- **otf-pdf-write:** Drop shadows of any shape (D57): text, paths, images
  with alpha, masked groups. 2D-Engine renders the shadow's density, which
  is a soft mask over its colour as for box shadows, under the same
  `set_shadow_resolution` and `set_max_mask_pixels`; over the limit is
  `Error::ShadowTooLarge` before anything of the page is written.
- **otf-pdf-doc, otf-pdf-write:** PDF/A-1b and -1a (D58): `PdfA::A1b` and
  `A1a`. Part 1 forbids transparency, and `PdfWriter::finish` refuses it
  naming the feature and its element, such as `Figure "chart" on page 2 uses
  transparency: a blend mode (6.4)`. `pdfa_violations` audits part 1's
  rules. `SaveOptions::for_pdfa` gives the options a profile needs: PDF 1.4
  without object streams for part 1. veraPDF finds no failure in a sample of
  either level.
- **otf-pdf-write:** PDF/A output (D55): PDF/A-2b, 2u, 2a, 3b, 3u and 3a,
  with `PdfWriter::set_pdfa_profile`, alone or together with PDF/UA-1. The
  document gets an output intent with an sRGB ICC profile of our own, and
  its identification in XMP. What the profile forbids is
  `Error::NotArchival`, listing every violation with its element: CMYK
  colours, `.notdef`, text without Unicode at levels U and A, untagged
  documents at level A, and page sizes and nesting past its limits.
  `tsr verapdf` checks a sample of every profile, with no failures.
- **otf-pdf-doc:** `Document::pdfa` reads the PDF/A identification and
  `set_pdfa` sets it. A document claimed so is held to it: saving it
  encrypted, as PDF 2.0, without an output intent, or with something the
  profile forbids is `Error::NotPdfA`. `pdfa_violations` is the audit it
  uses: external streams, LZW, fonts not embedded, JavaScript and other
  actions, hidden annotations, interpolated images, forms with XFA, and
  attachments.
- **otf-pdf-doc:** `AttachmentOptions::relationship` makes an attachment an
  associated file (`/AFRelationship`, `/AF`), as PDF/A-3 asks;
  `Attachment::relationship` reads it.
- **otf-pdf-write:** PDF/UA-1 output (D54). `PdfWriter::set_ua_profile`
  writes a document to the profile and says so in its XMP metadata.
  `finish` checks the rules: a title shown in the window, a language, tagged
  content, alternate text on figures and formulas, heading order, table
  structure with header cells and their scope, IDs on notes, links tied to
  their text, and text for every glyph. What breaks one is
  `Error::NotAccessible`, listing every `Violation` with its clause and
  element; nothing is put right silently. `set_info` and `set_lang` set the
  title and language on the writer, as the rules need them. `tsr verapdf`,
  a new CI job, has veraPDF check a tagged Tamil and English sample, with no
  failures, and refuse a control.
- **otf-pdf-doc:** `Document::pdfua_part` and `set_pdfua_part` read and set
  the PDF/UA identification in the XMP metadata. `is_language_tag` checks a
  BCP 47 tag.
- **otf-pdf-write:** Tagged PDF from the scenes' content tags (2D-Engine
  D-65, D53). A document whose scenes have tags with roles gets a structure
  tree, `/MarkInfo` and marked content with MCIDs, in forms too; everything
  in no element is marked as an artifact. A tag whose ID was used before,
  on any page, continues that element. Alternate text and language come
  from the tag; `PdfWriter::set_tag_attributes` adds what a tag cannot
  carry: `/ActualText`, a title, a header cell's scope, and spans.
  `add_tagged_link` puts a link in its `Link` element, with an object
  reference and a description, and tab order follows the structure. A role
  that is not a standard structure type, or an ID reused for another type,
  is `Error::InvalidTag`, naming the element, before anything of the page
  is written; an ID no scene used is `Error::UnknownTag`. Read back through
  otf-pdf, poppler (`pdfinfo -struct-text`) and qpdf; the writer fuzz target
  builds, reads and rewrites trees.
- **otf-pdf-doc:** The structure tree of tagged documents (D52).
  `Document::structure` reads it as a tree of `StructureElement`: role,
  name, title, alternate and actual text, language, table scope and spans,
  and the content each holds (`StructureNode`), on pages, in forms and
  annotations. `set_structure` writes a tree, new or edited, with its parent
  tree, ID tree, `/MarkInfo` and `/StructParent(s)` keys, keeping elements'
  objects and the entries it has no field for. `is_tagged` and
  `standard_role` (through `/RoleMap`) read the rest. Every file of the
  external corpus reads, and all but one, which repeats an ID on purpose,
  read the same after being written back.
- **otf-pdf-write, otf-pdf-doc:** How a document is numbered, addressed and
  opened (D51), set on `PdfWriter` or on a `Document`: page labels
  (`set_page_labels`), named destinations (`add_named_destination`, and
  `Target::Named` for links, bookmarks and the open action), viewer
  preferences, page mode, page layout, and an open action. `Document` reads
  each back; `page_label_texts` gives every page's label. The writer
  refuses, by name, a missing page or destination
  (`Error::UnknownDestination`), a destination without a name or added
  twice (`Error::InvalidDestination`), and labels, preferences or an open
  action PDF does not allow (`Error::InvalidCatalog`). Checked with
  poppler and qpdf; the writer fuzz target sets them.

### Changed
- **otf-pdf-write:** `otf-2d-engine-cpu` is now a dependency, not only of
  the tests: it renders drop shadows' density.
- **Breaking, otf-pdf-write:** moved to 2D-Engine 0.6, Fonts 0.9 and
  Pixels 0.9, whose types are in the API: `add_font` takes the 0.9 `Font`,
  `add_scene` the 0.6 `Scene`, `add_image` the 0.9 `Image`. The tree holds
  one copy of each otf crate; `otf-compress` 0.2 is gone.
- **otf-pdf-syntax, otf-pdf-doc:** `Error` has a new variant, `NotPdfA`, and
  `AttachmentOptions` and `Attachment` a new field, `relationship`. Code
  that matches or builds them in full needs the addition.
- **otf-pdf-write:** Content tags are no longer written as nested marked
  content with `/Alt` and `/Lang` on the page: those are on the structure
  tree's elements now. A tag with only an ID writes nothing, where it wrote
  an empty `/Span`. Roles that are not PDF 1.7 structure types, written as
  they were before, are refused.

### Fixed
- **otf-pdf-write:** A repeating gradient placed extremely far from the page
  overflowed an integer: a panic in debug builds. It is
  `Error::Unsupported` now. Found by the writer fuzz target, which so far
  had most of its pages refused for their size; it now draws full pages and
  starts from longer inputs.

## [0.5.0] - 2026-12-17

### Added
- **otf-pdf-write:** Box shadows (2D-Engine D-99, D49), for Tailwind's
  `shadow-*` and `inset-shadow-*`. Each shadow is written as Chrome prints
  one: its density, rendered by `otf_2d_engine_raster::shadow_mask`, is a
  `DeviceGray` image in a luminosity soft mask, and the shadow's colour is
  filled under it, so RGB stays exact and CMYK and spot inks pass through.
  An outer shadow is clipped to outside its box and an inset one to inside
  it by the box's vector path, so the edge stays sharp. Equal masks share
  one image. `PdfWriter::set_shadow_resolution` sets the mask's resolution
  (150 dpi at the page's scale by default) and `set_max_mask_pixels` its
  limit (2²⁴ by default); a mask over the limit is the new
  `Error::ShadowTooLarge`, before anything of the page is written. A
  resolution that is not finite and positive is `Error::InvalidResolution`.
  Compared with 2D-Engine's CPU render in poppler: Tailwind's `shadow-sm` to
  `shadow-2xl` and `inset-shadow-sm`, a zero-blur shadow, shadows past the
  page's edge and in a translucent layer; text extraction is unchanged. The
  writer fuzz target draws shadows.
- **otf-pdf-write:** The blend space (2D-Engine D-100, D50). A page of a
  scene that composites in sRGB (`SceneBuilder::set_blend_space(
  BlendSpace::Srgb)`) and uses transparency is a transparency group
  blending in `DeviceRGB` (`/Group << /S /Transparency /CS /DeviceRGB >>`),
  and so is each translucent layer's form, so viewers mix translucency as
  the scene says rather than in a space of their own: 60% white over black
  renders 153, as the engine and Chrome draw it. Transparency is alpha
  below 1, a soft mask, a translucent layer or an image with alpha; a page
  without it is written byte for byte as before. Linear-light scenes, the
  default, are written as before: their translucency still renders as
  sRGB mixing in viewers (153 where the engine gives 203), the difference
  2D-Engine's D-62 leaves to writers. The writer fuzz target sets either
  space.

### Changed
- **Breaking:** Moved to 2D-Engine 0.4 (`otf-2d-engine-geom`, `-color`,
  `-scene`; was 0.3) and `otf-pixels` 0.8 (was 0.7). **otf-pdf-write:**
  `add_scene` takes the 0.4 `Scene`, whose byte format is version 6; no
  scene here is stored as bytes, so no fixture needed re-recording. A build
  linking `otf-pdf` and Pixels 0.8, such as ES-Runtime, now carries one
  copy of `otf-pixels`. Every test passes unchanged, and the committed
  example PDFs and README banner regenerate byte-identical.

## [0.4.0] - 2026-12-16

### Added
- **otf-pdf-write:** Seven creation examples with end-to-end tests:
  `hello_world` (text, links and metadata), `multilingual` (seven scripts,
  fallback and bidi), `world_text` (script coverage), `typography`
  (alignment, wrapping and variable fonts), `vector_print` (paths, gradients,
  alpha, spot colours, print boxes and images), `invoice` (a one-page A4
  invoice with a manual table, links, a bookmark and exact pence totals) and
  `showcase` (an A5 certificate and an event ticket). The tests cover
  structure, text extraction through our extractor and poppler, rendering,
  and deterministic rebuilds.
- **otf-pdf-doc:** The document language. `Document::set_lang` sets the
  catalog's `/Lang` to a BCP 47 tag, written as a text string, or removes
  it with `None`; `Document::lang` reads it back. An empty tag, or one that
  is not well-formed by RFC 5646's grammar, is refused and leaves the
  document unchanged; subtags are not checked against the IANA registry.
  A document made by `otf-pdf-write` takes its language the same way as
  its info, on the finished `Document`.
- **otf-pdf-write:** Font identity checks (2D-Engine D-97). Before a scene
  is written, each font its glyph runs name is compared with the face the
  scene recorded for that handle, as (`Font::fingerprint`, `Font::index`).
  A font given to `add_font` that is not that face, such as fonts given in
  another order or from another collection, or a handle the scene records
  no face for, is the new `Error::FontMismatch`, matching 2D-Engine's
  `FontMismatch`. Nothing of the refused scene is written, so the wrong
  glyphs are never drawn.
- `corpus/fonts/NotoSansTamil-Regular.ttf` and
  `NotoSansArabic-Regular.ttf`, copied from the Fonts corpus: the same
  files `otf-fonts-bundled` 0.3 bundled, for the examples and tests that
  set Tamil and Arabic.
- A README banner (`docs/assets/readme-banner.png`) rendered from the
  `invoice`, `vector_print` and `showcase` examples by
  `scripts/generate-readme-banner.py`, with the source pages committed under
  `docs/assets/pdfs` and linked from the README. `tsr readme:banner`
  regenerates them (needs poppler and Pillow) and `tsr readme:assets`, part of
  `ci`, checks their presence, dimensions, completeness and size.

### Changed
- **Breaking:** Moved to Fonts 0.7 (`otf-fonts-core`, `-subset`, `-shape`,
  and for tests `otf-fonts` and `otf-fonts-bundled`; was 0.3) and to
  2D-Engine 0.3 (`otf-2d-engine-geom`, `-color`, `-scene`; was 0.1).
  **otf-pdf-write:** `PdfWriter::add_font` takes the 0.7
  `otf_fonts_core::Font` and `add_scene` the 0.3 `Scene`, the types Typeset
  hands over. Scenes that draw text must record each font with
  `SceneBuilder::add_font` before drawing with it, or the scene builder
  refuses the run with `UnknownFont`; the examples and tests now do.
- **otf-pdf-write:** `otf-fonts-bundled` 0.7 bundles Noto Sans and symbol
  subsets in place of Noto Sans Tamil and Arabic, so the examples and tests
  that set those scripts take them from `corpus/fonts`, by name rather than
  by bundle position. Noto Sans itself is byte-identical.
- **otf-pdf-write:** Example output under Fonts 0.7's layout. A line set
  wholly in a fallback face now takes its line box from the stack's first
  font (Fonts 0.6 and 0.7). In `showcase` the certificate's Tamil line sits
  about 1.7 mm lower, so `docs/assets/pdfs/showcase.pdf` and
  `docs/assets/readme-banner.png` are regenerated. `world_text` moves
  likewise, and `typography` by float rounding; neither is committed.
  `hello_world`, `multilingual`, `vector_print` and `invoice` are
  byte-identical.
- The `otf-fonts` dev-dependency is built without its default `woff`
  feature. Nothing here reads WOFF, and `otf-fonts-woff` 0.7 pins
  `otf-compress` 0.2, a second copy beside this project's 0.3. The tree now
  has one copy of each `otf-*` crate.

### Fixed
- **otf-pdf-write:** Linear-light scene colours are encoded as sRGB when
  written to PDF `DeviceRGB` and `DeviceGray`: solids (fills, strokes and
  text), gradient stops, and RGB spot alternates. The linear values had been
  written straight into the content stream, so colours rendered too dark.
- **otf-pdf-write:** A layer's blend mode is no longer ignored. Source-over
  is written as before; any other mode is refused with
  `Error::Unsupported("blend mode other than source-over")` instead of being
  drawn as source-over. 2D-Engine T6.3 (separable blend modes) must add
  `/BM` to the writer in the same release window.

## [0.3.0] - 2026-12-09

### Added
- **otf-pdf-syntax:** The `/BrotliDecode` filter (the PDF Association's Brotli
  extension), with predictors as for Flate. `Brotli-Prototype-FileA.pdf` now
  opens.
- **otf-pdf-syntax:** `filters::flate_encode`, the Flate compression full
  saves use.

- **otf-pdf-write:** New crate: `PdfWriter` writes 2D-Engine scenes as PDF
  pages (D35, D37). Fills and strokes with curves kept, RGB, CMYK and spot
  colours, alpha and overprint, clipped and translucent layers, content
  tags as marked content, and glyph runs as subset Type0 fonts with
  `ToUnicode` and `/ActualText`, so text extracts as written. Linear and
  radial gradients (pad, repeat, reflect; RGB, CMYK or spot stops) become
  shading patterns, with a soft mask where their alpha varies (D39), on
  fills, strokes and text. Images, from `add_image` (an `otf-pixels` image)
  or `add_encoded_image` (a file; JPEGs, CMYK included, embedded as they
  are), are drawn or used as fill paints, with alpha as a soft mask (D40,
  D43). Links (`add_link`: URIs and pages) and bookmarks
  (`set_bookmarks`), given in scene units and resolved when the document
  is finished (D41). Crop, bleed, trim and art boxes for print
  (`set_page_boxes`, `PageBoxes::for_print`), in scene units (D46).
  Variable fonts are drawn at each run's position, each
  position embedded as a static instance, and CFF2 fonts as CFF (D42).
  CID-keyed CFF fonts (most CJK OpenType fonts) are embedded as bare CFF
  and written by CID (D44). Image paints on strokes and text return
  `Error::Unsupported`.
- `docs/COMPARISON.md`: otf-pdf compared with lopdf, hayro, krilla, printpdf
  and pdf_oxide (and oxidize-pdf, pdfluent, pdfium-render) as of
  2026-12-09, from their published docs and source.
- A `write` fuzz target: scenes driven by arbitrary bytes (shapes, dashed
  strokes, gradients, layers with clips, tags, glyph runs with source text,
  encoded images, links, page boxes) must not panic, and any document
  `finish` returns must save and reopen with all its pages (D47).
- Phase 6 acceptance (`tsr accept`, CI job `accept`): Tamil + English,
  Devanagari, Arabic and Japanese invoices pass `qpdf --check`, extract
  exactly through `pdftotext` and our extractor, render in poppler and
  pdf.js (pinned in `scripts/pdfjs`), and rebuild byte for byte (D45).
- **otf-pdf:** The `write` module (feature `write`, on by default), with
  `otf-pixels` re-exported as `write::pixels`, and `PageBoxes`, `Bookmark`
  and `Target`.
- **otf-pdf-doc:** `Document::add_page` and `Document::add_pages`.

- **otf-pdf-text:** Right-to-left text (Arabic, Hebrew) is read in logical
  order: lines are reordered with the Unicode bidi algorithm from
  `otf-fonts` (D38). An empty `/ActualText` reads as no text.

### Changed
- **otf-pdf-write:** Right-to-left runs are drawn in visual order with
  `ToUnicode` per glyph instead of one `/ActualText` per run, and combining
  marks are drawn after their base with no text, so poppler reads them in
  logical order too (D37).
- **otf-pdf-text:** A combining mark drawn first inside `/ActualText` no
  longer splits the line.
- **otf-pdf-syntax:** Flate, raw deflate, LZW and RunLength are decoded by
  `otf-compress` 0.3 instead of `flate2` and our own LZW and RunLength
  decoders (D33). Limits and lenient repair are unchanged, except that a
  RunLength stream cut off inside a run, or an LZW stream with an invalid
  code, is now an error without its decoded start. The one-shot LZW and
  RunLength decoders are given a limit that already includes the
  compression-ratio cap, so a bomb stops before it allocates.
- **otf-pdf-doc:** Full saves compress with `otf-compress`. The compressed
  bytes differ from 0.2.0's, so output changes once; it is still
  deterministic.
- **otf-pdf-font:** Embedded TrueType/OpenType cmaps are read through
  `otf-fonts-core` instead of `skrifa` (D34). Fonts in a `.ttc` collection
  now load (the first font is used).
- `otf-fonts-*` 0.3 and `otf-pixels` 0.7.
- The workspace no longer declares the 12 signature-phase crypto crates
  (`rsa`, `p256`, `x509-cert`, `cms`, …) that no crate uses yet; Phase 5 adds
  them back at the versions noted in `Cargo.toml`.
- `skrifa`, `read-fonts`, `harfrust` and `flate2` are no longer
  dependencies; `otf-compress` and `otf-fonts-core` are (D33, D34).
- The minimum supported Rust version is 1.98.1, the same across the
  ecosystem's projects (D36).

## [0.2.0] - 2026-11-03

### Added
- **otf-pdf-syntax:** `Error::IncrementalSaveRefused`, so a refused
  incremental save has its own variant instead of being told apart by its
  message.
- **otf-pdf-font:** `FontCache` clones share one cache; `len` and `is_empty`.
- **otf-pdf-text:** `TextExtractor::with_fonts` and `TextExtractor::fonts`,
  so separate extraction calls on one document reuse loaded fonts.
- **otf-pdf:** `FontCache` re-exported at the top level.
- **otf-pdf-doc:** Sanitize categories `comments`, `hidden_annotations`,
  `thumbnails`, `navigation`, `web_capture` and `structure`, each counted in
  `SanitizeReport`; `metadata` also removes `/LastModified`.
- **otf-pdf-doc:** Sanitize profiles `SanitizeOptions::BASIC`, `PRIVACY` and
  `STRICT`, and `NONE` to build single categories from (D30).
- **otf-pdf-cli:** `sanitize --profile basic|privacy|strict`.
- **otf-pdf-content:** Content-stream writer `write_content` and
  `write_operation`, the inverse of `parse_content`; it refuses operations
  that would not read back as themselves and hex-encodes inline images whose
  data could be mistaken for `EI` (D31).
- **otf-pdf-doc:** `Document::set_page_content` replaces a page's content.
- **otf-pdf:** `content::write_content` and `content::write_operation`.
- **otf-pdf-doc:** Sanitize categories `hidden_layers` and `invisible_text`,
  with `SanitizeOptions::without_content` and `rewrites_content`;
  `PRIVACY` and `STRICT` include hidden layers, and only `ALL` removes
  invisible (OCR) text (D32).
- **otf-pdf-content:** `sanitize`, which cuts hidden optional content and
  invisible text from page content, Form XObjects and appearances without
  moving the visible text, then runs the document-level pass.
- **otf-pdf:** `otf_pdf::sanitize`, the full sanitizer.
- Decision D29: es-runtime builds `runtime:pdf` on the published facade
  in its own repository, amending D22.

### Changed
- **otf-pdf-doc:** Incremental-save refusals (damaged xref, no `startxref`,
  RC4/AES-128 input, an encryption change) return
  `Error::IncrementalSaveRefused` instead of `Syntax` or
  `UnsupportedEncryption`.
- **otf-pdf-doc:** `SanitizeOptions` and `SanitizeReport` gain fields, so
  struct literals must name them or use `..` from a profile or `NONE`.
  `SanitizeOptions::ALL` now also covers the new categories.
- **otf-pdf-doc:** `Document::sanitize` refuses `hidden_layers` and
  `invisible_text` with `Error::WrongType`; use `otf_pdf::sanitize`.
- **otf-pdf-cli:** `sanitize` runs the full sanitizer, so `--profile
  privacy|strict` and `--all` also cut hidden layers (and `--all` invisible
  text).

### Fixed
- **otf-pdf-content:** A page content stream, Form XObject or annotation
  appearance that exceeds a `Limits` bound fails the page with
  `Error::Limit` instead of being skipped, so the page no longer reads as
  empty.

## [0.1.0] - 2026-10-27

### Added
- **otf-pdf-syntax:** Object model (`Object`, `Dict`, `Name`, `PdfString`, `Stream`, `ObjId`)
  with names and strings kept as bytes, and a deterministic serializer.
- **otf-pdf-syntax:** `Source` and `Sink` traits for input and output; no I/O of its own.
- **otf-pdf-syntax:** Header detection tolerating leading junk.
- **otf-pdf-syntax:** Lenient lexer and parser with `Strictness` and a `Diagnostic` for every
  repair; configurable `Limits` and a CPU `Budget` hook.
- **otf-pdf-syntax:** Filters: Flate (also raw deflate) with PNG/TIFF predictors, LZW, ASCII85,
  ASCIIHex, RunLength; image codecs passed through encoded.
- **otf-pdf-syntax:** `File`: classic and stream xrefs, hybrid files, `/Prev` chains, object
  streams, lazy cached object loading, and repair by whole-file scan.
- **otf-pdf-syntax:** Standard security handler R2–R6 for reading (RC4, AES-128, AES-256,
  Latin-1 and partial SASLprep password variants, embedded-files-only
  encryption), and AES-256 (R6) writing with `Permissions` and an injected
  `Entropy`.
- **otf-pdf-content:** Content-stream tokenizer, including inline images.
- **otf-pdf-content:** Interpreter tracking the graphics and text state, Form XObjects (cycle-
  and depth-limited), annotation appearances, marked content and the clip.
- **otf-pdf-content:** `Device`, `Font` and `FontLoader` traits; `Matrix`.
- **otf-pdf-font:** Simple fonts (Type1 with built-in encodings, TrueType, Type3) and Type0/CID
  fonts, implementing the content layer's `Font`.
- **otf-pdf-font:** Predefined, Differences and built-in encodings; embedded and predefined
  CMaps; ToUnicode; glyph-name and embedded-cmap fallbacks.
- **otf-pdf-font:** Standard 14 font metrics and the Adobe Glyph List (from pdf.js) and
  Adobe-Japan1, GB1, CNS1 and Korea1 CID → Unicode tables (from Adobe
  cmap-resources).
- **otf-pdf-font:** `FontCache`, loading each font once.
- **otf-pdf-doc:** `Document`: page tree with inherited attributes and recovery of broken
  trees, version, Info, XMP, outlines, named destinations and attachments.
- **otf-pdf-doc:** Copy-on-write `Store` overlay for edits.
- **otf-pdf-doc:** Full save (garbage collection, deterministic renumbering, compression,
  object and xref streams, stream deduplication, page-tree rebuild) and
  incremental save (original bytes kept as a prefix), with AES-256
  encryption.
- **otf-pdf-doc:** Page operations: select, reorder, delete (with outline and named
  destination cleanup), rotate, crop and media boxes; merge and extract
  across documents.
- **otf-pdf-doc:** Outline writing, Info editing with a matching XMP packet, attachments,
  and `sanitize` (scripts, risky actions, attachments, XFA, multimedia,
  optionally links and metadata).
- **otf-pdf-doc:** Text-string encoding and decoding.
- **otf-pdf-text:** `TextExtractor`: page text, `PageText` lines and words with positions in
  displayed page space, `/ActualText`, invisible OCR text, clipped text
  dropped.
- **otf-pdf:** The public API: reading, editing, saving, encryption, sanitizing and text
  extraction, re-exported from the `otf-pdf-*` crates; the `content` module
  for custom devices.
