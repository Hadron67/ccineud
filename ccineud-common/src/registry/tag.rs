//! SCAFFOLDING ITEM
//!
//! Tag definitions: the coarse categories rules and the UI dispatch on.
//!
//! Tags are deliberately few and stable. A rule or an editor filter targets tags,
//! never element definitions, so adding an element with an existing tag set needs
//! no rule change. The stable key of a tag is the identifier; its payload is the
//! localized description.

use std::collections::HashSet;

use crate::registry::{L10nKey, RegistryKey};

/// SCAFFOLDING ITEM
///
/// Tag definition: a stable key plus its displayed description.
///
/// Tags are the only dispatch mechanism rules and the UI may use; the engine
/// never branches on the element type.
#[derive(Clone, Debug, PartialEq)]
pub struct TagDef {
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
}

/// SCAFFOLDING ITEM
///
/// An unordered set of tag handles.
///
/// Iteration order is insertion-defined and therefore not stable; code that
/// hashes or serializes a tag set must sort the handles by index first
/// ([`TagSet::sorted`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagSet(HashSet<RegistryKey<TagDef>>);

impl TagSet {
    /// SCAFFOLDING ITEM
    ///
    /// An empty set.
    pub fn new() -> TagSet {
        TagSet(HashSet::new())
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds a tag.
    pub fn insert(&mut self, tag: RegistryKey<TagDef>) {
        self.0.insert(tag);
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the set contains a tag.
    pub fn contains(&self, tag: RegistryKey<TagDef>) -> bool {
        self.0.contains(&tag)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Number of tags.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Handles in ascending index order, the deterministic form used by hashing,
    /// serialization and diagnostics.
    pub fn sorted(&self) -> Vec<RegistryKey<TagDef>> {
        let mut tags: Vec<RegistryKey<TagDef>> = self.0.iter().copied().collect();
        tags.sort_by_key(|tag| tag.index());
        tags
    }
}
