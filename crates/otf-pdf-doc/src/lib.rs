//! Document layer: the page tree, metadata, outlines and attachments on top
//! of the syntax layer's lazily parsed objects, a copy-on-write overlay for
//! edits, and full and incremental save.
#![forbid(unsafe_code)]

#[macro_use]
mod catalog;
mod document;
mod edit;
mod lang;
mod pages;
mod pdfa;
mod sanitize;
mod save;
mod store;
mod structure;
mod text;
mod xmp;

pub use catalog::{Duplex, LabelStyle, PageLabels, PageLayout, PageMode, ViewerPreferences};
pub use document::{Attachment, Document, Info, OutlineItem, name_tree};
pub use edit::{AttachmentOptions, Relationship, import};
pub use lang::is_well_formed as is_language_tag;
pub use pages::{Page, Rect};
pub use pdfa::{PdfA, Violation};
pub use sanitize::{SanitizeOptions, SanitizeReport};
pub use save::{Encryption, SaveMode, SaveOptions};
pub use store::Store;
pub use structure::{StructureElement, StructureNode, TableScope};
pub use text::{decode_text_string, encode_text_string, pdf_doc_char};
