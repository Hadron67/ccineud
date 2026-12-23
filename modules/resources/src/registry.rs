//! Deterministic, immutable content tables and their stable handles.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

use ccineud_codec::{
    Decode, Decoder, Encode, Encoder, Error as CodecError, SemanticHash, SemanticHasher,
};

use crate::archive::NodeCursor;
use crate::error::PackError;
use crate::loader::{Loader, NodeId};

/// Type-level identity of one registry entry type.
///
/// [`TYPE_NAME`](RegistryType::TYPE_NAME) is only used in diagnostic text; it
/// never determines type equality, table lookup or hashing.
pub trait RegistryType {
    /// Diagnostic name of the entry type.
    const TYPE_NAME: &'static str;
}

/// Identifier of one entry of a [`Registry`].
///
/// The handle is a plain slot index tagged with the entry type; it carries no
/// generation. It addresses exactly one registry instance: cloning a registry
/// preserves the indices, rebuilding content from the same source reproduces
/// them, but a different content source may reuse an index for a different
/// entry.
pub struct RegistryId<T> {
    /// Slot index.
    index: u32,
    /// Type tag only; ownership is the registry's.
    _marker: PhantomData<T>,
}

impl<T> RegistryId<T> {
    /// Builds a handle from a raw slot index.
    pub const fn new(index: u32) -> RegistryId<T> {
        RegistryId {
            index,
            _marker: PhantomData,
        }
    }

    /// Raw slot index.
    pub const fn index(self) -> u32 {
        self.index
    }
}

impl<T> Clone for RegistryId<T> {
    /// Handles are plain indices; cloning copies the index.
    fn clone(&self) -> RegistryId<T> {
        *self
    }
}

impl<T> Copy for RegistryId<T> {}

impl<T> PartialEq for RegistryId<T> {
    /// Two handles are equal when their indices are equal, whatever `T` is.
    fn eq(&self, other: &RegistryId<T>) -> bool {
        self.index == other.index
    }
}

impl<T> Eq for RegistryId<T> {}

impl<T> PartialOrd for RegistryId<T> {
    /// Orders by slot index.
    fn partial_cmp(&self, other: &RegistryId<T>) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for RegistryId<T> {
    /// Orders by slot index.
    fn cmp(&self, other: &RegistryId<T>) -> Ordering {
        self.index.cmp(&other.index)
    }
}

impl<T> Hash for RegistryId<T> {
    /// Hashes the slot index only.
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

impl<T> fmt::Debug for RegistryId<T> {
    /// Prints the index without requiring `T: Debug`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RegistryId({})", self.index)
    }
}

impl<T: SemanticHash> SemanticHash for Registry<T> {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        state.write(&(self.elems.len() as u64).to_le_bytes());
        for (key, value) in self.keys.iter().zip(self.elems.iter()) {
            key.as_ref().semantic_hash(state);
            value.semantic_hash(state);
        }
    }
}

impl<T> SemanticHash for RegistryId<T> {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        self.index.semantic_hash(state);
    }
}

impl<T: Encode<C>, C: ?Sized> Encode<C> for Registry<T> {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        encoder.begin_map(self.keys.len())?;
        for (key, value) in self.keys.iter().zip(self.elems.iter()) {
            encoder.field(key.as_ref())?;
            value.encode(encoder, ctx)?;
        }
        encoder.end_map()
    }
}

impl<T: Decode<C>, C: ?Sized> Decode<C> for Registry<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        let count = decoder.begin_map()?;
        let mut builder = RegistryBuilder::with_capacity(count.min(4096));
        for _ in 0..count {
            let key = decoder.next_entry()?;
            let value = decoder.decode::<T, C>(ctx)?;
            builder.add(&key, value);
        }
        decoder.end_map()?;
        builder
            .finish()
            .map_err(|error| CodecError::invalid(error.to_string()))
    }
}

/// One immutable, deterministic table.
///
/// Invariants:
/// * `keys` and `elems` have the same length;
/// * `keys` is strictly ascending, which fixes the slot index of every entry;
/// * a registry is never mutated after construction. Changing content means
///   building a new registry (and therefore a new content hash), never editing
///   an existing one in place.
pub struct Registry<T> {
    /// Entries, indexed by [`RegistryId`].
    elems: Vec<T>,
    /// Stable key of each entry, sorted ascending.
    keys: Vec<Box<str>>,
}

impl<T> Registry<T> {
    /// Number of entries.
    pub fn len(&self) -> usize {
        self.elems.len()
    }

    /// Whether the table has no entries.
    pub fn is_empty(&self) -> bool {
        self.elems.is_empty()
    }

    /// Entry of a handle, or `None` when the index is out of range.
    pub fn get(&self, id: RegistryId<T>) -> Option<&T> {
        self.elems.get(id.index as usize)
    }

    /// Stable key of an entry.
    pub fn key_of(&self, id: RegistryId<T>) -> Option<&str> {
        self.keys.get(id.index as usize).map(|key| key.as_ref())
    }

    /// Looks an entry up by its stable key; `O(log n)`.
    pub fn find(&self, key: &str) -> Option<RegistryId<T>> {
        self.keys
            .binary_search_by(|candidate| candidate.as_ref().cmp(key))
            .ok()
            .map(|index| RegistryId::new(index as u32))
    }

    /// Entry addressed by its stable key, independent of slot order.
    pub fn resolve<K: AsRef<str> + ?Sized>(&self, key: &K) -> Option<&T> {
        self.get(self.find(key.as_ref())?)
    }

    /// Entries in slot order, paired with their handles.
    pub fn iter(&self) -> impl Iterator<Item = (RegistryId<T>, &T)> + '_ {
        self.elems
            .iter()
            .enumerate()
            .map(|(index, value)| (RegistryId::new(index as u32), value))
    }

    /// Stable keys in slot order.
    pub fn keys(&self) -> impl Iterator<Item = &str> + '_ {
        self.keys.iter().map(|key| key.as_ref())
    }
}

impl<T: Clone> Clone for Registry<T> {
    /// Clones the table; slot indices and keys are preserved.
    fn clone(&self) -> Registry<T> {
        Registry {
            elems: self.elems.clone(),
            keys: self.keys.clone(),
        }
    }
}

impl<T: PartialEq> PartialEq for Registry<T> {
    /// Two tables are equal when they hold equal entries under equal keys in the
    /// same order.
    fn eq(&self, other: &Registry<T>) -> bool {
        self.elems == other.elems && self.keys == other.keys
    }
}

impl<T> Default for Registry<T> {
    /// The empty table.
    fn default() -> Registry<T> {
        Registry {
            elems: Vec::new(),
            keys: Vec::new(),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Registry<T> {
    /// Prints the stable keys in slot order.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for (key, value) in self.keys.iter().zip(self.elems.iter()) {
            map.entry(&key.as_ref(), value);
        }
        map.finish()
    }
}

/// Failure of [`RegistryBuilder::finish`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryBuildError {
    /// Two entries share one stable key.
    DuplicateKey(Box<str>),
    /// An entry has an empty stable key.
    EmptyKey,
    /// A table-specific invariant was violated (for example a tile without
    /// states, or a state range that overflows).
    Invalid(Box<str>),
}

impl fmt::Display for RegistryBuildError {
    /// Human-readable description for content diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryBuildError::DuplicateKey(key) => {
                write!(f, "duplicate registry key `{key}`")
            }
            RegistryBuildError::EmptyKey => f.write_str("empty registry key"),
            RegistryBuildError::Invalid(reason) => write!(f, "invalid table entry: {reason}"),
        }
    }
}

/// Collects entries by stable key and seals them into a [`Registry`].
///
/// The builder does not hand out [`RegistryId`] handles: indices are only
/// defined once `finish` has sorted the entries. Cross-table references within
/// one behavior pack are therefore resolved by looking the stable key up in an
/// already finished registry (`Registry::find`), which is also what keeps
/// content construction phase-ordered and deterministic. References to the
/// client's resource pack use the durable [`RegistryKey`] text and need no
/// resource table at build time.
pub struct RegistryBuilder<T> {
    /// Pending entries in insertion order.
    entries: Vec<(Box<str>, T)>,
}

impl<T> Default for RegistryBuilder<T> {
    /// An empty builder.
    fn default() -> RegistryBuilder<T> {
        RegistryBuilder::new()
    }
}

impl<T> RegistryBuilder<T> {
    /// An empty builder.
    pub fn new() -> RegistryBuilder<T> {
        RegistryBuilder {
            entries: Vec::new(),
        }
    }

    /// An empty builder with room for `capacity` entries.
    pub fn with_capacity(capacity: usize) -> RegistryBuilder<T> {
        RegistryBuilder {
            entries: Vec::with_capacity(capacity),
        }
    }

    /// Adds one entry; duplicates are detected by [`RegistryBuilder::finish`].
    pub fn add(&mut self, key: &str, value: T) -> &mut RegistryBuilder<T> {
        self.entries.push((Box::from(key), value));
        self
    }

    /// Number of pending entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no entries are pending.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Seals the table: sorts by stable key, rejects empty and duplicate keys
    /// and freezes the slot indices.
    pub fn finish(self) -> Result<Registry<T>, RegistryBuildError> {
        let mut entries = self.entries;
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for entry in &entries {
            if entry.0.is_empty() {
                return Err(RegistryBuildError::EmptyKey);
            }
        }
        for pair in entries.windows(2) {
            if pair[0].0 == pair[1].0 {
                return Err(RegistryBuildError::DuplicateKey(pair[0].0.clone()));
            }
        }
        let (keys, elems) = entries.into_iter().unzip();
        Ok(Registry { elems, keys })
    }
}

impl<T: RegistryType, C: RegistryCodec<T> + ?Sized> Decode<C> for RegistryId<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        ctx.decode_registry_id(decoder)
    }
}

impl<T: RegistryType, C: RegistryCodec<T> + ?Sized> Encode<C> for RegistryId<T> {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        ctx.encode_registry_id(encoder, *self)
    }
}

/// Per-entry-type registry reference codec implemented by a context.
///
/// The default implementation is the non-stable slot representation: stable
/// keys and identifiers are reference text, and identifiers are `u32` slot
/// indices. Stable contexts override the identifier methods for the entry types
/// whose tables they carry and resolve them against those tables; that choice
/// is made by trait implementation, not by inspecting `T` at run time.
pub trait RegistryCodec<T: RegistryType> {
    /// Encodes the stable key text of one reference.
    fn encode_registry_key<E: Encoder>(
        &self,
        encoder: &mut E,
        key: &str,
    ) -> Result<(), CodecError<E::Source>> {
        encoder.str(key)
    }

    /// Decodes the stable key text of one reference.
    fn decode_registry_key<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>> {
        Ok(decoder.str()?.into_boxed_str())
    }

    /// Encodes one registry identifier.
    fn encode_registry_id<E: Encoder>(
        &self,
        encoder: &mut E,
        id: RegistryId<T>,
    ) -> Result<(), CodecError<E::Source>> {
        encoder.u32(id.index())
    }

    /// Decodes one registry identifier.
    fn decode_registry_id<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<RegistryId<T>, CodecError<D::Source>> {
        Ok(RegistryId::new(decoder.u32()?))
    }
}

impl<T: RegistryType> RegistryCodec<T> for () {}

/// A borrowed context keeps the representation of the context it borrows.
impl<T: RegistryType, C: RegistryCodec<T> + ?Sized> RegistryCodec<T> for &C {
    fn encode_registry_key<E: Encoder>(
        &self,
        encoder: &mut E,
        key: &str,
    ) -> Result<(), CodecError<E::Source>> {
        <C as RegistryCodec<T>>::encode_registry_key(*self, encoder, key)
    }

    fn decode_registry_key<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>> {
        <C as RegistryCodec<T>>::decode_registry_key(*self, decoder)
    }

    fn encode_registry_id<E: Encoder>(
        &self,
        encoder: &mut E,
        id: RegistryId<T>,
    ) -> Result<(), CodecError<E::Source>> {
        <C as RegistryCodec<T>>::encode_registry_id(*self, encoder, id)
    }

    fn decode_registry_id<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<RegistryId<T>, CodecError<D::Source>> {
        <C as RegistryCodec<T>>::decode_registry_id(*self, decoder)
    }
}

/// Loads one registry table from a node record.
///
/// Every record field becomes one entry whose stable key is the field name and
/// whose value is loaded by `load_entry`. The helper does not collect or scan
/// keys ahead of the values and does not interpret the keys or values: a plain
/// mapping, a `@file:` target that is a mapping and a `@dir:` record all load
/// the same way, and the closure decides what a plain string field means. Empty
/// keys are rejected at the record edge, duplicate keys and ordering are handled
/// by [`RegistryBuilder`].
pub fn load_registry_records<'a, T>(
    node: &NodeCursor<'a>,
    mut load_entry: impl FnMut(&str, NodeCursor<'a>) -> Result<T, PackError>,
) -> Result<Registry<T>, PackError> {
    let records = node.records()?;
    let mut builder = RegistryBuilder::with_capacity(records.len());
    for (key, value) in records {
        if key.is_empty() {
            return Err(value.error("registry key is empty"));
        }
        let loaded = load_entry(&key, value)?;
        builder.add(&key, loaded);
    }
    builder
        .finish()
        .map_err(|error| node.error(error.to_string()))
}

/// Collects the stable keys and value nodes of one legacy registry table
/// without loading any value.
pub fn collect_registry_entries(
    loader: &mut Loader,
    node: NodeId,
) -> Result<Vec<(Box<str>, NodeId)>, PackError> {
    let mut entries: Vec<(Box<str>, NodeId)> = Vec::new();
    if loader.is_mapping(node)? {
        for (key, value) in loader.mapping(node)? {
            if key.is_empty() {
                return Err(loader.error(value, "registry key is empty"));
            }
            entries.push((key, value));
        }
    } else if loader.is_sequence(node)? {
        for item in loader.sequence(node)? {
            let Some(path) = loader.file_ref_path(item) else {
                return Err(loader.error(item, "a registry array may contain only file references"));
            };
            let file_name = path.rsplit('/').next().unwrap_or(path);
            let key = file_name.strip_suffix(".yml").unwrap_or(file_name);
            if key.is_empty() {
                return Err(loader.error(item, "registry entry file name is empty"));
            }
            entries.push((Box::from(key), item));
        }
    } else {
        return Err(loader.error(
            node,
            "a registry is written as a mapping or as an array of file references",
        ));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for pair in entries.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(loader.error(pair[1].1, format!("duplicate registry key `{}`", pair[0].0)));
        }
    }
    Ok(entries)
}

/// Loads the values of entries collected by [`collect_registry_entries`] into
/// a sorted registry. `origin` locates table-wide errors such as a duplicate
/// key found while sealing the table.
pub fn load_registry_entries<C: ?Sized, T: Decode<C>>(
    loader: &mut Loader,
    entries: Vec<(Box<str>, NodeId)>,
    ctx: &mut C,
    origin: NodeId,
) -> Result<Registry<T>, PackError> {
    let mut builder = RegistryBuilder::with_capacity(entries.len());
    for (key, value) in entries {
        let value = loader.with_key(&key, |loader| loader.decode::<T, C>(value, ctx))?;
        builder.add(&key, value);
    }
    builder
        .finish()
        .map_err(|error| loader.error(origin, error.to_string()))
}

/// Collects and loads one registry table.
pub fn load_registry<C: ?Sized, T: Decode<C>>(
    loader: &mut Loader,
    node: NodeId,
    ctx: &mut C,
) -> Result<Registry<T>, PackError> {
    let entries = collect_registry_entries(loader, node)?;
    load_registry_entries(loader, entries, ctx, node)
}

/// Loads one registry table and checks that its actual key set still equals
/// the keys collected during parent-container precollection.
pub fn load_registry_checked<C: ?Sized, T: Decode<C>>(
    loader: &mut Loader,
    node: NodeId,
    ctx: &mut C,
    expected_keys: &[Box<str>],
) -> Result<Registry<T>, PackError> {
    let registry = load_registry(loader, node, ctx)?;
    check_registry_keys(loader, node, &registry, expected_keys)?;
    Ok(registry)
}

/// Verifies that a loaded table's stable keys equal the precollected keys in
/// order.
pub fn check_registry_keys<T>(
    loader: &Loader,
    node: NodeId,
    registry: &Registry<T>,
    expected_keys: &[Box<str>],
) -> Result<(), PackError> {
    let same = registry.len() == expected_keys.len()
        && registry
            .keys()
            .zip(expected_keys.iter())
            .all(|(actual, expected)| actual == expected.as_ref());
    if same {
        Ok(())
    } else {
        Err(loader.error(node, "the registry key set changed after precollection"))
    }
}

/// Stable-key to slot-index mapping for one registry table.
#[derive(Clone, Debug)]
pub struct RegistryTableIds {
    name: Box<str>,
    slots: BTreeMap<Box<str>, u32>,
}

/// Failure of resolving one `@key:` reference in a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryResolveError {
    /// The target table exists but has no entry with the key.
    MissingKey {
        /// Name of the target table.
        table: Box<str>,
        /// Referenced stable key.
        key: Box<str>,
    },
}

impl RegistryTableIds {
    /// Builds the mapping of the sorted stable keys of one target table.
    ///
    /// `table` is only the diagnostic name used when a key is missing.
    pub fn new(table: &str, keys: &[Box<str>]) -> RegistryTableIds {
        let mut slots = BTreeMap::new();
        for (index, key) in keys.iter().enumerate() {
            slots.insert(key.clone(), index as u32);
        }
        RegistryTableIds {
            name: Box::from(table),
            slots,
        }
    }

    /// Resolves `key` to a slot of the table of type `T`.
    pub fn resolve<T>(&self, key: &str) -> Result<RegistryId<T>, RegistryResolveError> {
        match self.slots.get(key) {
            Some(index) => Ok(RegistryId::new(*index)),
            None => Err(RegistryResolveError::MissingKey {
                table: self.name.clone(),
                key: Box::from(key),
            }),
        }
    }
}
