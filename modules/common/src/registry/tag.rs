//! Tag definitions: the coarse categories rules and the UI dispatch on.
//!
//! Tags are deliberately few and stable. A rule or an editor filter targets tags,
//! never element definitions, so adding an element with an existing tag set needs
//! no rule change. The stable key of a tag is the identifier; its payload is the
//! localized description.

use ccineud_resources_macros::Load as DeriveLoad;
use std::collections::HashSet;

use crate::registry::{L10nKey, RegistryKey};
use ccineud_resources::registry::RegistryId;

/// Tag definition: a stable key plus its displayed description.
///
/// Tags are the only dispatch mechanism rules and the UI may use; the engine
/// never branches on the element type.
#[derive(Clone, Debug, PartialEq, DeriveLoad)]
pub struct TagDef {
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
}

/// An unordered set of tag handles.
///
/// Iteration order is insertion-defined and therefore not stable; code that
/// hashes or serializes a tag set must sort the handles by index first
/// ([`TagSet::sorted`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagSet(HashSet<RegistryId<TagDef>>);

impl TagSet {
    /// An empty set.
    pub fn new() -> TagSet {
        TagSet(HashSet::new())
    }

    /// Adds a tag.
    pub fn insert(&mut self, tag: RegistryId<TagDef>) {
        self.0.insert(tag);
    }

    /// Whether the set contains a tag.
    pub fn contains(&self, tag: RegistryId<TagDef>) -> bool {
        self.0.contains(&tag)
    }

    /// Number of tags.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Handles in ascending index order, the deterministic form used by hashing,
    /// serialization and diagnostics.
    pub fn sorted(&self) -> Vec<RegistryId<TagDef>> {
        let mut tags: Vec<RegistryId<TagDef>> = self.0.iter().copied().collect();
        tags.sort_by_key(|tag| tag.index());
        tags
    }
}

impl ccineud_util::io::Encode for TagDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.desc.encode(sink)
    }
}

impl ccineud_util::io::Decode for TagDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(TagDef {
            desc: RegistryKey::<L10nKey>::decode(source)?,
        })
    }
}

/// Encodes [`TagSet::sorted`] so the byte form does not depend on hash
/// iteration order.
impl ccineud_util::io::Encode for TagSet {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.sorted().encode(sink)
    }
}

impl ccineud_util::io::Decode for TagSet {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let tags = Vec::<RegistryId<TagDef>>::decode(source)?;
        let mut set = TagSet::new();
        for tag in tags {
            set.insert(tag);
        }
        Ok(set)
    }
}
