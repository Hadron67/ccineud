//! The client-owned resource pack.
//!
//! The resource pack is not part of the world and never reaches main. It is
//! replaced as a whole when the host reloads resources; lookups borrow from the
//! current pack and the view never keeps a borrow across frames.

use ccineud_common::registry::element::ElementMeta;
use ccineud_common::registry::model::Model3DDef;
use ccineud_common::registry::symbol::OneLineSymbolDef;
use ccineud_common::registry::{L10nKey, RegistryKey, ResourcePack};

/// The current resource pack.
pub struct Resources {
    pack: ResourcePack,
}

impl Resources {
    /// Wraps a resource pack.
    pub fn new(pack: ResourcePack) -> Resources {
        todo!()
    }

    /// Replaces the whole pack; no incremental update is attempted.
    pub fn replace(&mut self, pack: ResourcePack) {
        todo!()
    }

    /// Localized text of `key`.
    pub fn text(&self, key: &RegistryKey<L10nKey>) -> Option<&str> {
        todo!()
    }

    /// Display metadata of the element definition named by its stable key.
    pub fn element_meta(&self, key: &str) -> Option<&ElementMeta> {
        todo!()
    }

    /// Single-line symbol of the element definition named by its stable key.
    pub fn symbol(&self, key: &str) -> Option<&OneLineSymbolDef> {
        todo!()
    }

    /// 3D model of the element definition named by its stable key.
    pub fn model(&self, key: &str) -> Option<&Model3DDef> {
        todo!()
    }
}
