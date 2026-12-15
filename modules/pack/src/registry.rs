//! Deterministic, immutable content tables and their stable handles.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

use ccineud_util::io::{Decode, Encode, Error as CodecError};

use crate::error::PackError;
use crate::loader::{Load, Loader, NodeId};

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

impl<T: Encode> Encode for Registry<T> {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let count = u32::try_from(self.keys.len()).map_err(|_| CodecError::Unsupported)?;
        count.encode(sink)?;
        for (key, value) in self.keys.iter().zip(self.elems.iter()) {
            key.as_ref().encode(sink)?;
            value.encode(sink)?;
        }
        Ok(())
    }
}

impl<T: Decode> Decode for Registry<T> {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let count = u32::decode(source)? as usize;
        let mut keys: Vec<Box<str>> = Vec::with_capacity(count.min(4096));
        let mut elems: Vec<T> = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            let key = String::decode(source)?.into_boxed_str();
            if let Some(previous) = keys.last() {
                if previous.as_ref() >= key.as_ref() {
                    return Err(CodecError::Malformed);
                }
            }
            keys.push(key);
            elems.push(T::decode(source)?);
        }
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

impl<T> Encode for RegistryId<T> {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.index.encode(sink)
    }
}

impl<T> Decode for RegistryId<T> {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(RegistryId::new(u32::decode(source)?))
    }
}

impl<C, T: Load<C>> Load<C> for Registry<T> {
    fn load(node: NodeId, loader: &mut Loader<C>) -> Result<Self, PackError> {
        let mut builder = RegistryBuilder::new();
        if loader.is_mapping(node)? {
            let entries = loader.mapping(node)?;
            for (key, value) in entries {
                let value = loader.with_key(&key, |loader| loader.load::<T>(value))?;
                builder.add(&key, value);
            }
        } else if loader.is_sequence(node)? {
            let items = loader.sequence(node)?;
            for item in items {
                let Some(path) = loader.file_ref_path(item) else {
                    return Err(
                        loader.error(item, "a registry array may contain only file references")
                    );
                };
                let file_name = path.rsplit('/').next().unwrap_or(path);
                let key = file_name.strip_suffix(".yml").unwrap_or(file_name);
                if key.is_empty() {
                    return Err(loader.error(item, "registry entry file name is empty"));
                }
                let key = Box::from(key);
                let value = loader.with_key(&key, |loader| loader.load::<T>(item))?;
                builder.add(&key, value);
            }
        } else {
            return Err(loader.error(
                node,
                "a registry is written as a mapping or as an array of file references",
            ));
        }
        builder
            .finish()
            .map_err(|error| loader.error(node, error.to_string()))
    }
}
