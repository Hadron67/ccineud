use ccineud_common::registry::Registries;
use ccineud_util::{id::Id, slab::Slab, str::Str};

use crate::world::ServerWorld;

/// SCAFFOLDING ITEM
pub trait RegistryProvider {
    fn registries(&self) -> Registries;
}

/// SCAFFOLDING ITEM
pub struct Document {
    world: ServerWorld,
    name: Str,
}

/// SCAFFOLDING ITEM
pub struct Workspace {
    docs: Slab<Document>,
    opened_doc: Option<Id<Document>>,
}

/// SCAFFOLDING ITEM
pub struct Game<'a> {
    registry_source: &'a dyn RegistryProvider,
    workspace: Workspace,
}
