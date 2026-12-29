//! Layers a reader can show and hide: optional content (DECISIONS.md D63).
//!
//! A scene says what is in one with a content tag of the role
//! [`LAYER_ROLE`], whose ID is the layer's. Such a tag is not in the
//! structure: it is written as marked content `/OC`.

use std::collections::BTreeMap;

use otf_2d_engine_scene::{DrawItem, ResolvedScene};
use otf_pdf_doc::Store;
use otf_pdf_syntax::{Dict, Name, Object};

use crate::resources::text_string;
use crate::{Error, Result};

/// The role of a content tag that puts what it holds in a layer: `OC`. The
/// tag's ID is the layer's, as given to
/// [`PdfWriter::add_layer`](crate::PdfWriter::add_layer).
pub const LAYER_ROLE: &str = "OC";

/// A layer of the document, which readers list by name and let people show
/// and hide: see [`PdfWriter::add_layer`](crate::PdfWriter::add_layer).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Layer {
    /// The name readers show.
    pub name: String,
    /// Whether it shows when the document opens.
    pub visible: bool,
    /// Whether readers keep people from changing that.
    pub locked: bool,
}

impl Layer {
    /// A layer called `name`, visible and not locked.
    pub fn new(name: impl Into<String>) -> Layer {
        Layer {
            name: name.into(),
            visible: true,
            locked: false,
        }
    }

    /// Hidden until someone shows it.
    pub fn hidden(mut self) -> Layer {
        self.visible = false;
        self
    }

    /// Kept as it is by readers.
    pub fn locked(mut self) -> Layer {
        self.locked = true;
        self
    }
}

/// The document's layers, in the order they are listed.
#[derive(Debug, Clone, Default)]
pub(crate) struct Layers {
    list: Vec<Layer>,
    /// Each one's place in the list, by ID.
    by_id: BTreeMap<String, usize>,
}

impl Layers {
    pub fn add(&mut self, id: String, layer: Layer) -> Result<()> {
        if id.is_empty() || layer.name.is_empty() {
            return Err(Error::InvalidCatalog("a layer needs an ID and a name"));
        }
        if self.by_id.contains_key(&id) {
            return Err(Error::InvalidCatalog(
                "a layer with that ID was already added",
            ));
        }
        self.by_id.insert(id, self.list.len());
        self.list.push(layer);
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The name of the layer `id` among the resources.
    pub fn resource(&self, id: &str) -> Option<String> {
        self.by_id.get(id).map(|i| resource_name(*i))
    }

    /// Checks that every layer `resolved` names was added.
    pub fn check(&self, resolved: &ResolvedScene<'_>) -> Result<()> {
        for item in resolved.items() {
            if let DrawItem::BeginTag { role, id, .. } = item
                && role == Some(LAYER_ROLE)
            {
                let id = id.unwrap_or_default();
                if !self.by_id.contains_key(id) {
                    return Err(Error::UnknownLayer(id.to_owned()));
                }
            }
        }
        Ok(())
    }

    /// Writes the layers, and returns the resources' `/Properties` and the
    /// catalog's `/OCProperties`, or nothing if there are none.
    pub fn write(&self, store: &mut Store) -> Result<Option<(Dict, Dict)>> {
        if self.list.is_empty() {
            return Ok(None);
        }
        let mut properties = Dict::new();
        let (mut all, mut off, mut locked) = (Vec::new(), Vec::new(), Vec::new());
        for (i, layer) in self.list.iter().enumerate() {
            let mut group = Dict::new();
            group.insert("Type", Name::from("OCG"));
            group.insert("Name", text_string(&layer.name));
            let id = store.add(Object::Dict(group))?;
            properties.insert(resource_name(i).as_str(), id);
            all.push(Object::Ref(id));
            if !layer.visible {
                off.push(Object::Ref(id));
            }
            if layer.locked {
                locked.push(Object::Ref(id));
            }
        }
        let mut default = Dict::new();
        // PDF/A and PDF/UA want the configuration to have a name, and PDF/A
        // every layer in its order.
        default.insert("Name", text_string("Layers"));
        default.insert("Order", all.clone());
        if !off.is_empty() {
            default.insert("OFF", off);
        }
        if !locked.is_empty() {
            default.insert("Locked", locked);
        }
        let mut oc = Dict::new();
        oc.insert("OCGs", all);
        oc.insert("D", default);
        Ok(Some((properties, oc)))
    }
}

fn resource_name(index: usize) -> String {
    format!("OC{index}")
}
