//! Tag definitions: the coarse categories rules and the UI dispatch on.
//!
//! Tags are deliberately few and stable. A rule or an editor filter targets tags,
//! never element definitions, so adding an element with an existing tag set needs
//! no rule change. The stable key of a tag is the identifier; its payload is the
//! localized description.

use std::collections::HashSet;

use ccineud_codec::{Decode, Decoder, Error as CodecError, SemanticHash, SemanticHasher};
use ccineud_codec_macros::{
    Decode as DeriveDecode, Encode as DeriveEncode, SemanticHash as DeriveSemanticHash,
};
use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::PackError;
use ccineud_resources::registry::{Registry, RegistryId, RegistryType};

use crate::registry::{L10nKey, RegistryCodec, RegistryKey};

/// Tag definition: a stable key plus its displayed description.
///
/// Tags are the only dispatch mechanism rules and the UI may use; the engine
/// never branches on the element type.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveSemanticHash)]
pub struct TagDef {
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
}

impl TagDef {
    /// Loads one tag definition record.
    pub fn load(node: &NodeCursor<'_>, path: &str) -> Result<TagDef, PackError> {
        let (desc,) = record_fields!(node, path, required [desc], optional [])?;
        Ok(TagDef::finish(super::load_registry_key(
            &desc,
            &format!("{path}.desc"),
        )?))
    }

    /// Shared construction of the handwritten loader and the binary decoder.
    pub(crate) fn finish(desc: RegistryKey<L10nKey>) -> TagDef {
        TagDef { desc }
    }
}

impl<C: RegistryCodec<L10nKey> + ?Sized> Decode<C> for TagDef {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "TagDef")?;
        if !Decoder::field(decoder, "desc")? {
            return Err(CodecError::invalid("missing field `desc`"));
        }
        let desc = decoder.decode::<RegistryKey<L10nKey>, C>(ctx)?;
        Decoder::end_struct(decoder)?;
        Ok(TagDef::finish(desc))
    }
}

impl RegistryType for TagDef {
    const TYPE_NAME: &'static str = "TagDef";
}

/// An unordered set of tag handles.
///
/// Iteration order is insertion-defined and therefore not stable; code that
/// hashes or serializes a tag set must sort the handles by index first
/// ([`TagSet::sorted`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, DeriveEncode, DeriveDecode)]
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

impl SemanticHash for TagSet {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        self.sorted().semantic_hash(state);
    }
}

/// Loads a `TagSet` written as a sequence of stable tag keys.
pub(crate) fn load_tag_set(
    node: &NodeCursor<'_>,
    path: &str,
    tags: Option<&Registry<TagDef>>,
) -> Result<TagSet, PackError> {
    let items = crate::read_at(node, path, node.sequence())?;
    let mut set = TagSet::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        let id = super::load_registry_id::<TagDef>(item, &item_path, tags, "tag")?;
        set.insert(id);
    }
    Ok(set)
}
