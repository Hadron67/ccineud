//! Deterministic, immutable content tables and their stable handles.

use std::any::{type_name, TypeId};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error as CodecError};

use crate::error::PackError;
use crate::loader::{Loader, NodeId};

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

impl<T: Encode<C>, C: ?Sized> Encode<C> for Registry<T> {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        encoder.begin_seq(self.keys.len())?;
        for (key, value) in self.keys.iter().zip(self.elems.iter()) {
            encoder.begin_seq(2)?;
            encoder.str(key.as_ref())?;
            value.encode(encoder, ctx)?;
            encoder.end_seq()?;
        }
        encoder.end_seq()
    }
}

impl<T: Decode<C>, C: ?Sized> Decode<C> for Registry<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        let count = decoder.begin_seq()?;
        let mut keys: Vec<Box<str>> = Vec::with_capacity(count.min(4096));
        let mut elems: Vec<T> = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            let entry_len = decoder.begin_seq()?;
            if entry_len != 2 {
                return Err(CodecError::invalid(
                    "registry entry must contain a key and a value",
                ));
            }
            let key = decoder.str()?.into_boxed_str();
            if let Some(previous) = keys.last() {
                if previous.as_ref() >= key.as_ref() {
                    return Err(CodecError::invalid(
                        "registry keys are not strictly ascending",
                    ));
                }
            }
            keys.push(key);
            elems.push(decoder.decode::<T, C>(ctx)?);
            decoder.end_seq()?;
        }
        decoder.end_seq()?;
        Ok(Registry { elems, keys })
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
    Invalid(&'static str),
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

impl<T: 'static, C: RegistryContext + ?Sized> Decode<C> for RegistryId<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        ctx.decode_registry_id::<T, D>(decoder)
    }
}

impl<T: 'static, C: RegistryContext + ?Sized> Encode<C> for RegistryId<T> {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        ctx.encode_registry_id::<T, E>(encoder, *self)
    }
}

/// Context-provided decoding of registry identifiers and stable keys.
///
/// Binary decoding reads the stored index/key text directly through the unit
/// context. Structured YAML contexts parse `@key:<key>` references and resolve
/// them against the tables already collected for the parent container.
pub trait RegistryContext {
    /// Encodes one registry identifier.
    ///
    /// The default is the non-stable representation: the raw slot index as a
    /// `u32`. Stable contexts override it and write the entry's stable key text
    /// instead.
    fn encode_registry_id<T: 'static, E: Encoder>(
        &mut self,
        encoder: &mut E,
        id: RegistryId<T>,
    ) -> Result<(), CodecError<E::Source>> {
        encoder.u32(id.index())
    }

    /// Decodes one registry identifier.
    fn decode_registry_id<T: 'static, D: Decoder>(
        &mut self,
        decoder: &mut D,
    ) -> Result<RegistryId<T>, CodecError<D::Source>>;

    /// Decodes the text of one `@key:` reference (without the prefix).
    fn decode_registry_key<D: Decoder>(
        &mut self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>>;
}

/// Reads a scalar string that must carry the `@key:` prefix.
pub fn read_registry_key<D: Decoder>(decoder: &mut D) -> Result<String, CodecError<D::Source>> {
    let text = decoder.str()?;
    let Some(key) = text.strip_prefix("@key:") else {
        return Err(CodecError::invalid(format!(
            "expected a `@key:<key>` registry reference, found `{text}`"
        )));
    };
    if key.is_empty() {
        return Err(CodecError::invalid("registry reference key is empty"));
    }
    Ok(key.to_owned())
}

impl RegistryContext for () {
    fn decode_registry_id<T: 'static, D: Decoder>(
        &mut self,
        decoder: &mut D,
    ) -> Result<RegistryId<T>, CodecError<D::Source>> {
        Ok(RegistryId::new(decoder.u32()?))
    }

    fn decode_registry_key<D: Decoder>(
        &mut self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>> {
        Ok(decoder.str()?.into_boxed_str())
    }
}

impl RegistryContext for RegistryIdMap {
    fn decode_registry_id<T: 'static, D: Decoder>(
        &mut self,
        decoder: &mut D,
    ) -> Result<RegistryId<T>, CodecError<D::Source>> {
        let key = read_registry_key(decoder)?;
        match self.resolve::<T>(&key) {
            Ok(id) => Ok(id),
            Err(RegistryResolveError::UnknownTable(target)) => Err(CodecError::invalid(format!(
                "cannot resolve `@key:{key}`: no registry of type `{target}` is available in this container"
            ))),
            Err(RegistryResolveError::MissingKey { table, key }) => {
                Err(CodecError::invalid(format!(
                    "`@key:{key}` does not name an entry of registry `{table}`"
                )))
            }
        }
    }

    fn decode_registry_key<D: Decoder>(
        &mut self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>> {
        Ok(read_registry_key(decoder)?.into_boxed_str())
    }
}

/// Collects the stable keys and value nodes of one registry table without
/// loading any value.
///
/// Mapping keys and the file names of registry arrays are checked for emptiness
/// and duplicates; the result is sorted by stable key, which is the slot order
/// of the finished [`Registry`].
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

/// Stable-key to slot-index mapping for the registry tables of one parent
/// container.
#[derive(Clone, Debug, Default)]
pub struct RegistryIdMap {
    tables: BTreeMap<TypeId, RegistryTableIds>,
}

#[derive(Clone, Debug)]
struct RegistryTableIds {
    name: Box<str>,
    slots: BTreeMap<Box<str>, u32>,
}

/// Failure of resolving one `@key:` reference in a parent container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryResolveError {
    /// The context carries no registry for the target type.
    UnknownTable(&'static str),
    /// The target table exists but has no entry with the key.
    MissingKey {
        /// Name of the target table.
        table: Box<str>,
        /// Referenced stable key.
        key: Box<str>,
    },
}

impl RegistryIdMap {
    /// An empty map.
    pub fn new() -> RegistryIdMap {
        RegistryIdMap::default()
    }

    /// Registers the sorted stable keys of one target table with the given
    /// diagnostic name.
    pub fn insert<T: 'static>(&mut self, table: &str, keys: &[Box<str>]) {
        let mut slots = BTreeMap::new();
        for (index, key) in keys.iter().enumerate() {
            slots.insert(key.clone(), index as u32);
        }
        self.tables.insert(
            TypeId::of::<T>(),
            RegistryTableIds {
                name: Box::from(table),
                slots,
            },
        );
    }

    /// Resolves `key` to a slot of the table of type `T`.
    pub fn resolve<T: 'static>(&self, key: &str) -> Result<RegistryId<T>, RegistryResolveError> {
        let Some(table) = self.tables.get(&TypeId::of::<T>()) else {
            return Err(RegistryResolveError::UnknownTable(type_name::<T>()));
        };
        match table.slots.get(key) {
            Some(index) => Ok(RegistryId::new(*index)),
            None => Err(RegistryResolveError::MissingKey {
                table: table.name.clone(),
                key: Box::from(key),
            }),
        }
    }
}

/// Target-type lookup capability used by structured contexts for [`RegistryId`] fields.
pub trait RegistryResolver {
    /// Resolves a stable key to a slot of the registry holding `T`.
    fn resolve_registry<T: 'static>(
        &self,
        key: &str,
    ) -> Result<RegistryId<T>, RegistryResolveError>;
}

impl RegistryResolver for RegistryIdMap {
    fn resolve_registry<T: 'static>(
        &self,
        key: &str,
    ) -> Result<RegistryId<T>, RegistryResolveError> {
        self.resolve(key)
    }
}
