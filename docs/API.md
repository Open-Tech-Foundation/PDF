# otf-pdf API guide

Everything here is in the `otf-pdf` crate (`use otf_pdf::…`). Full item
documentation is on [docs.rs](https://docs.rs/otf-pdf); this guide is the
tour by task. Threading, limits and errors for hosts are in
[EMBEDDING.md](https://github.com/Open-Tech-Foundation/PDF/blob/main/docs/EMBEDDING.md).

## Open

```rust
use otf_pdf::{Document, OpenOptions, Strictness, Limits};

let doc = Document::open(bytes, OpenOptions {
    password: b"secret".to_vec(),      // tried as user, then owner password
    strictness: Strictness::Lenient,   // repair damaged files (default)
    limits: Limits::default(),         // untrusted-input bounds
})?;
```

| Call | Returns |
| --- | --- |
| `Document::open(source, options)` | Any `Source` (`Vec<u8>`, `&[u8]`, or your own random-access reader) |
| `Document::new()` | An empty document to build up (pages are appended from others) |
| `doc.version()` | `Option<Version>`: header or catalog `/Version`, whichever is later |
| `doc.diagnostics()` | `Vec<Diagnostic>`: every repair made, with kind, offset and object |
| `doc.is_encrypted()`, `doc.file().security()` | Encryption: revision, `permissions()`, `authentication()` |

`Error::InvalidPassword` means ask for a password;
`Error::UnsupportedEncryption` a certificate-encrypted file.

## Pages, metadata, outlines, attachments

| Call | Returns |
| --- | --- |
| `doc.pages()` / `doc.page_count()` | `Page { id, dict, media_box, crop_box, rotate, resources }`, inheritance resolved |
| `doc.info()` | `Info { title, author, subject, keywords, creator, producer, creation_date, mod_date, trapped }` |
| `doc.xmp_metadata()` | The XMP packet bytes |
| `doc.outlines()` | `Vec<OutlineItem { title, dest, action, open, children, extra }>` |
| `doc.named_destinations()` | `(name, destination)` pairs |
| `doc.attachments()` / `doc.attachment_data(&a)` | `Attachment { name, filename, description, mime_type, size, stream }`, and its bytes |

## Text

```rust
use otf_pdf::TextExtractor;

let ex = TextExtractor::new(&doc);          // fonts are cached across pages
let all: String = ex.text()?;               // pages separated by '\x0c'
let page = ex.page(0)?;                     // PageText
for line in &page.lines {                   // TextLine { text, bbox, chars }
    for word in line.words() { /* Word { text, bbox } */ }
}
```

Coordinates are in the displayed page (crop box origin, `/Rotate` applied,
y up, points). Reading order follows the content stream, like
`pdftotext -raw`; lines with right-to-left text (Arabic, Hebrew) are
reordered into logical order with the Unicode bidi algorithm. Annotation appearances (filled form fields) are included;
clipped and hidden text is not. A page whose content exceeds a `Limits` bound
fails with `Error::Limit` instead of reading as empty.

To reuse fonts across separate calls (one page per request), keep a
`FontCache` beside the document and pass clones of it:
`TextExtractor::with_fonts(&doc, fonts.clone())`. A cache belongs to one
document.

## Edit

All edits go into a copy-on-write overlay; the original bytes are untouched.

| Call | Does |
| --- | --- |
| `select_pages(&[usize])` | Keep these pages in this order (duplicates allowed) |
| `reorder_pages(&perm)`, `delete_pages(&[usize])` | Reorder; delete with outline and named-destination cleanup |
| `rotate_page(i, degrees)`, `set_crop_box(i, rect)`, `set_media_box(i, rect)` | Page geometry |
| `set_page_content(i, bytes)` | Replace a page's content stream (e.g. with `content::write_content` output) |
| `append_pages_from(&other, Some(&[..]))`, `extract_pages(&[..])` | Merge from / split into documents (deep copy, shared objects once) |
| `set_outlines(&[OutlineItem])` | Replace the bookmark tree |
| `structure()`, `set_structure(&[StructureElement])` | Read, edit and replace the structure tree of a tagged document; `is_tagged`, `standard_role` |
| `set_info(&Info)` | Write Info and a matching XMP packet |
| `add_attachment(name, data, &AttachmentOptions)`, `remove_attachment(name)` | Embedded files |
| `otf_pdf::sanitize(&mut doc, &SanitizeOptions)` → `SanitizeReport` | Every category: scripts, risky actions, attachments, XFA, multimedia, and per option comments, hidden annotations, metadata, thumbnails, links, navigation, Web Capture data, tagging, hidden layers and invisible text; profiles `BASIC`, `PRIVACY`, `STRICT`; save in full afterwards |
| `doc.sanitize(&SanitizeOptions)` | The document-level categories only; refuses `hidden_layers` and `invisible_text` (see `without_content()`) |
| `store_mut()` → `Store` | Low level: `get`, `set`, `add`, `delete`, `set_trailer_entry` |

## Save

```rust
use otf_pdf::{SaveOptions, SaveMode, Encryption, Permissions};

let bytes = doc.save(&SaveOptions::default())?;              // full, compact
let bytes = doc.save(&SaveOptions { mode: SaveMode::Incremental, ..Default::default() })?;
let bytes = doc.save(&SaveOptions {
    encryption: Some(Encryption {
        user_password: b"u".to_vec(), owner_password: b"o".to_vec(),
        permissions: Permissions { copy: false, ..Permissions::ALL },
        encrypt_metadata: true,
    }),
    entropy: Some(my_csprng),                                 // impl Entropy
    ..Default::default()
})?;
doc.save_to(&mut my_sink, &options)?;                        // impl Sink
```

| Option | Default | |
| --- | --- | --- |
| `mode` | `Full` | `Incremental` appends; refused with `Error::IncrementalSaveRefused` on damaged xrefs, legacy encryption or an encryption change |
| `version` | 1.7 | or 2.0 |
| `object_streams` | `true` | `false` writes a classic xref table |
| `compress` | `true` | Flate for unfiltered streams |
| `encryption` | none | AES-256 only |
| `document_id` | content hash | for reproducible IDs of your own |
| `entropy` | none | required to encrypt |

## Create

Pages are drawn as [2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine)
scenes and written by `PdfWriter` (feature `write`, on by default). Text is
shaped and laid out with [otf-fonts](https://github.com/Open-Tech-Foundation/Fonts)
and drawn as glyph runs carrying their source text, so it can be searched
and copied.

```rust
use otf_pdf::write::{PdfWriter, geom::{Affine, Size}, scene::*};

let mut scene = Scene::with_unit(SceneUnit::Millimeter);
let mut b = SceneBuilder::new(&mut scene);
// Record the face behind each handle before drawing with it (2D-Engine D-97).
b.add_font(FontRef(0), FontIdentity::new(font.fingerprint(), font.index()))?;
b.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::hex(0x1e66f5ff), &band)?;
b.draw_glyphs(FontRef(0), 5.0, at, &paint, &glyphs, GlyphOptions::default(),
              Some(SourceText::with_clusters(text, &clusters)))?;
b.finish()?;

let mut writer = PdfWriter::new();
writer.add_font(FontRef(0), font);              // the same face, for that handle
writer.add_scene(&scene, Size::new(210.0, 297.0))?; // one page, A4; another face is FontMismatch
let doc = writer.finish()?;                      // fonts subset and embedded here
let bytes = doc.save(&SaveOptions::default())?;
```

| Scene | PDF |
| --- | --- |
| Unit `Point`, `Millimeter`, `Pixel` (1/96 in) | Page size in points; `Logical` is refused |
| Fills, strokes (widths, joins, caps, dashes), curves | Path operators, curves kept as curves |
| RGB (wide gamut converted to sRGB), CMYK, spot colours | `DeviceRGB`/`DeviceGray`, `DeviceCMYK`, `Separation` |
| Alpha, overprint | `ExtGState` (`ca`/`CA`, `op`/`OP`, `OPM`) |
| Layers: clip, opacity, isolated, knockout | `q`/clip/`Q`; a transparency group (`/I`, `/K`) where they need one |
| Blend modes, all 16 | `/BM` in the layer's `ExtGState` |
| Soft masks (`push_mask`), alpha and luminosity | `/SMask` from a group; luminosity over black (`/BC`) |
| Drop shadows of any shape (`push_layer_with_shadows`) | The shadow's density, rendered by 2D-Engine, as a 150 dpi image in a soft mask, its colour filled under it |
| Tiling patterns | `PatternType 1`, coloured; an uncoloured one is written in its paint's colour |
| Text render modes, text clips | `Tr` 0 to 7; invisible text is searchable |
| Blend space `Srgb` (`SceneBuilder::set_blend_space`) | Pages and layer forms with transparency blend in `DeviceRGB` (`/Group /S /Transparency /CS /DeviceRGB`); linear-light scenes name no space |
| Linear and radial gradients: pad, repeat, reflect; RGB, CMYK or spot stops; alpha | Shading patterns; varying alpha as a soft mask. Conic gradients are refused: PDF has no shading for them |
| Images (`add_image`, `add_encoded_image`), drawn or as a fill paint | Image XObjects: JPEG as it is, others Flate with a soft mask for alpha, with a palette (`Indexed`) if that is smaller, or as a stencil (`ImageMask`) if one colour is there or not; in the ICC profile they carry (`ICCBased`), with a rendering intent (`set_image_intent`) |
| Box shadows (`SceneBuilder::box_shadow`), outer and inset | The shadow's density as a 150 dpi `DeviceGray` image in a luminosity soft mask, its colour filled under it, clipped by the box's vector path (`set_shadow_resolution`, `set_max_mask_pixels`) |
| Content tags of the role `OC` (`LAYER_ROLE`), and `add_layer` | Layers to show and hide: marked content `/OC`, `/OCProperties` with which show and which are locked |
| Annotations (`add_annotation`): note, highlight, underline, strikeout, free text, stamp, ink | Annotations with appearance streams that print; `Annot` elements when tagged |
| Glyph runs with source text | Type0 fonts, subset; `ToUnicode`, `/ActualText`, which letter-spaced words have too |
| Content tags (role, id, alt, lang) | Structure elements and marked content; everything else an artifact |

A variable font is drawn at each glyph run's variations (the font's axes in
`fvar` order, user-space: `wght` 700), each position embedded as a static
instance; CFF2 fonts are embedded as CFF, and CID-keyed CFF fonts (most CJK
OpenType fonts) as bare CFF written by CID. Not yet: image paints on strokes
and text, which return `Error::Unsupported`. `Document::add_page` and `add_pages` add pages you
build yourself.

Links and bookmarks are given in a page's scene units and resolved when the
document is finished:

```rust
use otf_pdf::write::{Bookmark, Target, geom::{Point, Rect}};

writer.add_link(0, Rect::new(20.0, 10.0, 70.0, 18.0), Target::uri("https://example.com"))?;
writer.add_link(0, area, Target::page_at(3, Point::new(0.0, 40.0)))?; // page 4, 40 units down
writer.set_bookmarks(vec![
    Bookmark::new("Summary", Target::page(0)),
    Bookmark::new("Details", Target::page(1))
        .with_children(vec![Bookmark::new("Totals", Target::page_at(2, Point::new(0.0, 120.0)))]),
]);
let mut doc = writer.finish()?;
doc.set_info(&Info { title: Some("Invoice 1042".into()), ..Info::default() })?;
```

A link has no border: the page draws what it looks like.

Page numbering, named destinations and how the document opens are set on
the writer as well. Pages and names are checked by `finish`:

```rust
use otf_pdf::write::{LabelStyle, PageLabels, PageLayout, PageMode, ViewerPreferences};

writer.set_page_labels(vec![
    PageLabels::new(0, LabelStyle::LowerRoman),                   // i, ii
    PageLabels::new(2, LabelStyle::Decimal),                      // 1, 2, 3
    PageLabels::new(9, LabelStyle::UpperLetters).with_prefix("App-"), // App-A
])?;
writer.add_named_destination("totals", 2, Some(Point::new(0.0, 120.0)))?; // file.pdf#totals
writer.add_link(0, area, Target::named("totals"))?;
writer.set_page_mode(PageMode::Outlines);      // open with the bookmarks shown
writer.set_page_layout(PageLayout::OneColumn);
writer.set_open_action(Target::page(2))?;
let mut prefs = ViewerPreferences::default();
prefs.display_doc_title = true;
writer.set_viewer_preferences(prefs)?;
```

On any `Document`, `page_label_texts` gives each page's label, and
`page_labels`, `named_destinations`, `page_mode`, `page_layout`,
`viewer_preferences` and `open_action` read the rest. The matching setters
edit an existing file. Labels go by page index, so set them after adding,
removing or reordering pages.

Content tags make a tagged PDF: a structure tree for screen readers, in the
order drawn. Tags name standard roles; everything untagged is an artifact.
A tag's ID joins what it names over pages, and lets the writer say more:

```rust
use otf_pdf::write::{TableScope, TagAttributes, UaProfile, scene::ContentTag};
use otf_pdf::write::Info;

let mut writer = PdfWriter::new();
writer.set_ua_profile(UaProfile::Ua1)?; // optional: PDF/UA-1, before any page
writer.set_info(Info { title: Some("Report".into()), ..Info::default() });
writer.set_lang("en-GB")?;

// While drawing the scene:
b.push_tag(&ContentTag { id: Some("year"), ..ContentTag::role("TH") })?;
// ... the cell's text ...
b.pop_tag()?;

// Once the page is added:
writer.set_tag_attributes("year", TagAttributes::new().scope(TableScope::Column));
writer.add_tagged_link(0, area, Target::uri("https://example.com"), "site")?;
```

With the profile, `finish` refuses a document that does not meet it
(`Error::NotAccessible`), listing every violation with its element, such as
`Figure "chart" on page 2 has no alternate text (7.3)`. On any `Document`,
`structure` reads the tree and `set_structure` writes it back edited.

For archiving, `writer.set_pdfa_profile(PdfA::A2u)?` writes PDF/A-1, -2 or -3
at level b, u (not part 1) or a, with an sRGB output intent. PDF/A-1 has no
transparency, so what uses it is refused by name, and it is saved with
`SaveOptions::for_pdfa(profile)`. It goes with the PDF/UA profile.
`finish` refuses what PDF/A forbids (`Error::NotArchival`), and so does
`save` after later edits or with encryption (`Error::NotPdfA`). Files can be
attached to PDF/A-3 with a `relationship` and a `mime_type`.

For print, give a page its trim and bleed (and crop or art) boxes, also in
scene units. Here an A4 piece has 3 mm of bleed on a 216 × 303 mm page:

```rust
use otf_pdf::write::PageBoxes;

writer.add_scene(&scene, Size::new(216.0, 303.0))?;
writer.set_page_boxes(0, PageBoxes::for_print(Rect::new(3.0, 3.0, 213.0, 300.0), 3.0))?;
``` Document info goes
on the finished `Document` with `set_info`, which also writes the XMP
metadata.

## Lower levels

| Module | For |
| --- | --- |
| `otf_pdf::content` | `run_page(store, page, &FontCache, &mut device)` with your own `Device` (glyphs, paths, images, marked content); `parse_content` for operators, `write_content` to write edited ones back |
| `File`, `Object`, `Dict`, `ObjId`, `XrefEntry`, `to_bytes` | Objects and the cross-reference table directly |
