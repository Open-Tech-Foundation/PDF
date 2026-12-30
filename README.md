<div align="center">

# PDF

***Read, edit, encrypt, sanitize, extract text from and create PDFs: pure Rust, built for untrusted input***

[crates.io](https://crates.io/crates/otf-pdf) | [Docs](https://docs.rs/otf-pdf) | [API guide](https://github.com/Open-Tech-Foundation/PDF/blob/main/docs/API.md) | [Embedding guide](https://github.com/Open-Tech-Foundation/PDF/blob/main/docs/EMBEDDING.md)

</div>

<div align="right">

*An [Open Tech Foundation](https://opentechf.org/) project*

</div>

<p align="center">
  <img src="https://raw.githubusercontent.com/Open-Tech-Foundation/PDF/main/docs/assets/readme-banner.png"
       alt="Five PDF pages created with otf-pdf: a certificate with a name in Latin, Arabic and Tamil, an invoice, an event ticket with a spot colour and barcode, a print sheet with bleed and crop marks, and a vector chart"
       width="100%">
</p>

<p align="center">
  <sub>The pages above, as PDFs: <a href="docs/assets/pdfs/invoice.pdf">invoice</a> · <a href="docs/assets/pdfs/showcase.pdf">certificate and ticket</a> · <a href="docs/assets/pdfs/vector_print.pdf">print sheet and chart</a></sub>
</p>

> A PDF is opened lazily: objects are parsed on first use, damaged files are
> repaired (and every repair reported), and edits go into a copy-on-write
> overlay, so a save can rewrite the file cleanly or append just the changes.

```rust
use otf_pdf::{Document, OpenOptions, SaveOptions, TextExtractor};

let doc = Document::open(std::fs::read("in.pdf")?, OpenOptions::default())?;
println!("{} pages, title {:?}", doc.page_count()?, doc.info().title);
println!("{}", TextExtractor::new(&doc).page_text(0)?);

let mut doc = doc;
doc.delete_pages(&[0])?;
std::fs::write("out.pdf", doc.save(&SaveOptions::default())?)?;
```

> [!NOTE]
> **Pre-1.0.** The API can change between minor versions; see the
> [changelog](https://github.com/Open-Tech-Foundation/PDF/blob/main/CHANGELOG.md).

## What it does

| Area | |
| --- | --- |
| 📖 **Read** | PDF 1.0–2.0; classic and stream xrefs, Flate, LZW, RunLength and Brotli streams, object streams, incremental updates; page tree with inheritance; Info and XMP metadata, outlines, attachments |
| 🔐 **Decrypt** | Standard security handler R2–R6 (RC4, AES-128, AES-256), user and owner passwords; empty passwords open automatically |
| 🩹 **Repair** | Rebuilds broken xrefs, recovers trailers, catalogs and page trees, fixes wrong stream lengths; every repair is a reported diagnostic |
| ✏️ **Edit** | Merge, split, extract, reorder, delete, rotate and crop pages; outlines, named destinations, metadata (Info and XMP kept in sync), attachments |
| 💾 **Save** | Full save (garbage-collected, compressed, object streams) or incremental save (original bytes kept as a prefix); deterministic output |
| 🔒 **Encrypt** | AES-256 (R6) with permissions; legacy RC4/AES-128 are read, never written |
| 🧹 **Sanitize** | Remove JavaScript, launch/submit actions, attachments, XFA and multimedia, and optionally comments, hidden annotations, metadata, thumbnails, hidden layers, invisible text, links and more; basic, privacy and strict profiles |
| 🖨️ **Create** | Pages from [2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine) scenes: paths, strokes, gradients, images, links and bookmarks, print boxes (trim, bleed), RGB/CMYK/spot colours, overprint, transparency layers, box shadows; text shaped by [otf-fonts](https://github.com/Open-Tech-Foundation/Fonts), subset-embedded (variable fonts at any position), searchable and copyable |
| 🔤 **Extract text** | Lines and words with positions; Type1, TrueType, Type3 and CID fonts, ToUnicode, CMaps, Adobe CJK collections; right-to-left text in logical order; form field text |

Not yet: rendering, forms filling,
signatures, PDF/A. See the [plan](https://github.com/Open-Tech-Foundation/PDF/blob/main/docs/PLAN.md),
and how it compares with other Rust PDF crates in
[docs/COMPARISON.md](https://github.com/Open-Tech-Foundation/PDF/blob/main/docs/COMPARISON.md).

## Why

| Need | How it is met |
| --- | --- |
| 🦀 **Pure Rust** | No C libraries; built from scratch on a small, pinned dependency set (RustCrypto, and the ecosystem's own `otf-compress` and `otf-fonts`) |
| 🛡️ **Safe on hostile input** | `unsafe` is forbidden; malformed files are errors or repairs, never panics; every resource has a limit and a CPU budget hook; seven fuzz targets |
| 🧪 **Checked against references** | 3,842 real-world test files; files we write are verified by qpdf and poppler; text extraction scored against poppler and known source text |
| 🔌 **Embeddable** | No I/O, clock, randomness or global state of its own; input through a `Source` trait, output through a `Sink`, entropy injected; types are `Send + Sync` |

## Quality, measured

| Check | Result |
| --- | --- |
| Open with every page enumerated | 3,833 of 3,842 corpus files; page counts match poppler |
| Open → save → open, page content identical | Every file that opens |
| Files written, checked by qpdf and poppler | 695 files, 0 problems |
| Decryption, known plaintext (qpdf-encrypted, R2–R6) | 11 of 11 |
| Text: character error rate vs poppler (Latin, CJK) | 0.35%, 0.0% |
| Text: character error rate vs source (Hindi, Bengali, Tamil, Telugu, Chinese, Japanese, Korean) | 0.0% |

## Install

```toml
[dependencies]
otf-pdf = "0.1"
```

Rust 1.98.1 or later. The `otf-pdf-cli` crate in the repository is a
development tool (`otf-pdf info|pages|text|save|merge|sanitize …`), not
published.

Supported processors: on x86, x86-64-v3, which includes AVX2 (Intel Core from
2013, AMD from 2015); on ARM, any 64-bit processor. Nothing checks for this.
Build x86-64 programs with `-C target-cpu=x86-64-v3` (in `RUSTFLAGS`, or
`build.rustflags` in Cargo's configuration): without it the output is the same,
but shadows take longer to write. In a virtual machine, use the host's
processor type, as others can hide AVX2.

## License

Apache-2.0. See
[NOTICE](https://github.com/Open-Tech-Foundation/PDF/blob/main/NOTICE) for the
font data from pdf.js and Adobe.
