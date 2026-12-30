//! The fonts one content stream names.

use std::collections::HashMap;
use std::sync::Arc;

use otf_pdf_doc::Store;
use otf_pdf_syntax::{Dict, Result};

use crate::device::{Font, FontLoader};

/// Each font a content stream has named, looked up once: `Tf` may come
/// before every string, and a font dictionary that is not an object of its
/// own is one no loader can recognise.
#[derive(Default)]
pub(crate) struct NamedFonts {
    dict: Option<Dict>,
    named: HashMap<Vec<u8>, Option<Arc<dyn Font>>>,
}

impl NamedFonts {
    pub fn get(
        &mut self,
        name: &[u8],
        resources: &Dict,
        store: &Store,
        loader: &dyn FontLoader,
    ) -> Result<Option<Arc<dyn Font>>> {
        if let Some(font) = self.named.get(name) {
            return Ok(font.clone());
        }
        let dict = self.dict.get_or_insert_with(|| {
            resources
                .get(b"Font")
                .and_then(|f| store.resolve_dict(f))
                .unwrap_or_default()
        });
        let font = match dict.get(name) {
            Some(font) => loader.load(store, font)?,
            None => None,
        };
        self.named.insert(name.to_vec(), font.clone());
        Ok(font)
    }
}
