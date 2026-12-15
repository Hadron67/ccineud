//! Registry data: the immutable behavior tables a world is compiled against,
//! and the client-owned resource tables behavior definitions refer to.
//!
//! A [`BehaviorPack`] describes *what content exists* (element and line
//! definitions, tags, tiles with their state ranges, terrain presets); it
//! contains no runtime state. `ccineud-main` obtains one only when it creates a
//! new, blank [`crate::world::World`]; that world becomes the sole authority of
//! the pack and it is immutable for the world's lifetime. Two worlds may hold
//! different behavior packs. A world's codec encodes its own behavior pack, and
//! [`crate::proto::s2c::ServerToClient::NewDocument`] carries a copy, so
//! `ccineud-render` receives the tables together with the document that uses
//! them.
//!
//! A [`ResourcePack`] holds the rendering resources: localization entries,
//! element metadata, single-line models and 3D models. It is owned globally by
//! the client, may be rebuilt or reloaded at any time, and is never part of a
//! world, a save or the server protocol. Definitions address resources through
//! [`RegistryKey`] stable keys, so a reload never invalidates a definition;
//! [`RegistryId`] indices are only valid inside one built registry. Element
//! resources use the same stable key as the element definition: the client binds
//! `element_meta`, `one_line_model` and `model` automatically, so [`ElementDef`] itself
//! stores none of them.
//!
//! Determinism contract: every table is keyed by a stable ASCII key and stored
//! in ascending key order, so the same content source always produces the same
//! [`RegistryId`] indices and the same [`ContentHash`]. Floats enter the hash by
//! bit pattern. Content that builds differently on two runs or two platforms is
//! a bug in the content source, not a valid variation.

use std::cmp::Ordering;
use std::convert::Infallible;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

pub mod element;
pub mod line;
pub mod model;
pub mod output;
pub mod param;
pub mod symbol;
pub mod tag;
pub mod tile;

use ccineud_util::io::{Decode, Encode, Error as CodecError};
use ccineud_util::str::Str;
use element::{
    ElementDef, ElementMeta, ElementPrimitive, GeneratorArgs, InternalNet, LccArgs, PortDef,
    VscArgs,
};
use line::LineDef;
use model::Model3DDef;
use symbol::OneLineModelDef;
use tag::{TagDef, TagSet};
use tile::{MapPreset, MapRegion, TileRegistry, TileSource};

use crate::expression::{Function, ParamSource, Type};

/// Version of the [`BehaviorPack`] schema. It is bumped whenever a table layout
/// or a definition changes in a way that makes old saves or message payloads
/// unreadable; a behavior pack whose schema differs is rejected while decoding
/// instead of being reinterpreted.
pub const SCHEMA_VERSION: u16 = 2;

/// A localization entry of a [`ResourcePack`].
///
/// The registry key of an entry is its identifier (for example
/// `"l10n.element.bus.name"`); the payload is the default Simplified Chinese
/// text. Renderers keep their own translation tables keyed by the same stable
/// keys, so the resource pack can be rebuilt without invalidating translations.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct L10nKey(Str);

impl L10nKey {
    /// Builds an entry from its default text.
    pub fn new(text: Str) -> Self {
        Self(text)
    }

    pub fn from_lit(text: &'static str) -> Self {
        Self(Str::Static(text))
    }

    /// Default text.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Encode for L10nKey {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.0.encode(sink)
    }
}

impl Decode for L10nKey {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(L10nKey::new(Str::decode(source)?))
    }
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

/// Stable reference to one entry of a registry by its key string.
///
/// Behavior definitions use this handle for the resources of the client's
/// [`ResourcePack`]. The key survives rebuilding or reloading the target table,
/// while a [`RegistryId`] index is only meaningful inside one built registry.
/// Equality, ordering and hashing use the text of the key, so a static key and a
/// decoded key with the same text are interchangeable.
pub struct RegistryKey<T> {
    /// Stable key string.
    key: Str,
    /// Type tag only; ownership is the registry's.
    _marker: PhantomData<T>,
}

impl<T> RegistryKey<T> {
    /// Builds a stable reference from an owned key string.
    pub fn new(key: Str) -> RegistryKey<T> {
        RegistryKey {
            key,
            _marker: PhantomData,
        }
    }

    /// Builds a stable reference to a compile-time key.
    pub fn from_lit(key: &'static str) -> RegistryKey<T> {
        RegistryKey::new(Str::Static(key))
    }

    /// Builds a stable reference from a runtime key string.
    pub fn from_str(key: &str) -> RegistryKey<T> {
        RegistryKey::new(Str::Dynamic(Box::from(key)))
    }

    /// Stable key text.
    pub fn as_str(&self) -> &str {
        self.key.as_str()
    }
}

impl<T> Clone for RegistryKey<T> {
    /// Clones the stable key; the handle stays equal to the original.
    fn clone(&self) -> RegistryKey<T> {
        RegistryKey {
            key: self.key.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T> PartialEq for RegistryKey<T> {
    /// Two handles are equal when their key texts are equal, whatever `T` is.
    fn eq(&self, other: &RegistryKey<T>) -> bool {
        self.key.as_str() == other.key.as_str()
    }
}

impl<T> Eq for RegistryKey<T> {}

impl<T> PartialOrd for RegistryKey<T> {
    /// Orders by key text.
    fn partial_cmp(&self, other: &RegistryKey<T>) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for RegistryKey<T> {
    /// Orders by key text.
    fn cmp(&self, other: &RegistryKey<T>) -> Ordering {
        self.key.as_str().cmp(other.key.as_str())
    }
}

impl<T> Hash for RegistryKey<T> {
    /// Hashes the key text only.
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.as_str().hash(state);
    }
}

impl<T> fmt::Debug for RegistryKey<T> {
    /// Prints the key text without requiring `T: Debug`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RegistryKey({:?})", self.key.as_str())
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
    pub fn resolve(&self, key: &RegistryKey<T>) -> Option<&T> {
        self.get(self.find(key.as_str())?)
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

/// A 256-bit behavior-pack content hash.
///
/// It identifies one built [`BehaviorPack`]: equal hashes mean the same behavior
/// tables in the same order. It is carried inside the pack that travels with a
/// world; the pack's `schema` is the decode gate, while the hash identifies the
/// content. The value is produced by [`ContentHasher`] and must be stable across
/// runs and platforms. Resource packs are not covered: they reload independently.
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    /// All-zero placeholder used while a behavior pack is still being assembled.
    pub const ZERO: ContentHash = ContentHash([0; 32]);

    /// Wraps raw bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> ContentHash {
        ContentHash(bytes)
    }

    /// Raw bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Lower-case hex encoding, the form used in logs and save headers.
    pub fn to_hex(&self) -> String {
        let mut out = String::with_capacity(64);
        for byte in self.0.iter() {
            out.push_str(&format!("{byte:02x}"));
        }
        out
    }
}

impl Default for ContentHash {
    /// The all-zero placeholder.
    fn default() -> ContentHash {
        ContentHash::ZERO
    }
}

impl fmt::Debug for ContentHash {
    /// Prints the short hex form.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentHash({})", &self.to_hex()[..16])
    }
}

impl fmt::Display for ContentHash {
    /// Prints the full hex form.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// Deterministic byte sink that folds a byte stream into a [`ContentHash`].
///
/// Contract:
/// * identical byte sequences produce identical hashes on every platform and
///   every run; the implementation must not use the standard library's randomly
///   seeded `HashMap` hasher, the wall clock or address values;
/// * the caller encodes content in a fixed order (tables in slot order, fields
///   in declaration order);
/// * floats are written through [`ContentHasher::write_f64`], which uses the
///   bit pattern after normalizing `-0.0` to `0.0`. Non-finite values are a
///   content error caught by validation, so the hasher does not special-case
///   them.
pub struct ContentHasher {
    /// Running accumulator.
    acc: [u64; 4],
}

impl Default for ContentHasher {
    /// A fresh hasher.
    fn default() -> ContentHasher {
        ContentHasher::new()
    }
}

impl ContentHasher {
    /// A fresh hasher.
    pub fn new() -> ContentHasher {
        ContentHasher {
            acc: [0x0123_4567_89ab_cdef; 4],
        }
    }

    /// Folds a byte slice into the accumulator.
    pub fn write(&mut self, bytes: &[u8]) {
        const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
        const LANE_SALT: [u64; 4] = [
            0x9e37_79b9_7f4a_7c15,
            0xc2b2_ae3d_27d4_eb4f,
            0x1656_67b1_9e37_79f9,
            0xd6e8_feb8_6659_fd93,
        ];
        for &byte in bytes {
            let value = u64::from(byte);
            for (lane, slot) in self.acc.iter_mut().enumerate() {
                *slot = (*slot ^ (value ^ LANE_SALT[lane])).wrapping_mul(FNV_PRIME);
            }
        }
    }

    /// Folds a `u32` (little-endian, independent of the platform's endianness).
    pub fn write_u32(&mut self, value: u32) {
        self.write(&value.to_le_bytes());
    }

    /// Folds a `u64` (little-endian).
    pub fn write_u64(&mut self, value: u64) {
        self.write(&value.to_le_bytes());
    }

    /// Folds an `f64` by bit pattern; `-0.0` is normalized to `0.0` so that
    /// numerically equal content hashes equally.
    pub fn write_f64(&mut self, value: f64) {
        let bits = if value == 0.0 {
            0.0f64.to_bits()
        } else {
            value.to_bits()
        };
        self.write_u64(bits);
    }

    /// Finishes the hash.
    pub fn finish(self) -> ContentHash {
        let mut bytes = [0u8; 32];
        for (chunk, word) in bytes.chunks_mut(8).zip(self.acc.iter()) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        ContentHash(bytes)
    }
}

/// The behavior tables of one [`crate::world::World`].
///
/// Each [`crate::world::World`] owns exactly one behavior pack. A new blank world
/// receives it from the main-side content provider; an opened world decodes its
/// own from the save. The pack is immutable for the lifetime of its world, and
/// different worlds may hold different packs. It is encoded by the world's own
/// codec and travels in
/// [`crate::proto::s2c::ServerToClient::NewDocument`], so `schema` and
/// `content_hash` travel with the document rather than in a separate handshake
/// message. A pack whose `schema` does not match [`SCHEMA_VERSION`] is rejected
/// while decoding.
///
/// Definitions still reference some resource entries (localization keys of
/// lines, tags, tiles, presets, parameters and outputs) through [`RegistryKey`].
/// These are opaque stable strings here: the server never resolves them against a
/// [`ResourcePack`].
#[derive(Clone, Debug, PartialEq)]
pub struct BehaviorPack {
    /// Behavior-pack schema version.
    pub schema: u16,
    /// Hash of every table below, computed after assembly.
    pub content_hash: ContentHash,
    /// Tags used by rules and by the UI.
    pub tag: Registry<TagDef>,
    /// Tile types with their flat state ranges.
    pub tiles: TileRegistry,
    /// Terrain presets offered when a new document is created.
    pub map_preset: Registry<MapPreset>,
    /// Element definitions (electrical behaviour + parameters).
    pub element_def: Registry<ElementDef>,
    /// Line (branch) definitions.
    pub line_def: Registry<LineDef>,
}

impl BehaviorPack {
    /// Recomputes the content hash over every behavior table in slot order.
    ///
    /// Called once at the end of content assembly (the tables are immutable
    /// afterwards) and by validation tests; it must not be used as a cache.
    /// Resources are not part of this hash.
    pub fn recompute_hash(&self) -> ContentHash {
        let mut hasher = ContentHasher::new();
        hasher.write_u32(u32::from(self.schema));
        hasher.write_u32(0);
        fold_encoded(&mut hasher, &self.tag);
        hasher.write_u32(1);
        fold_encoded(&mut hasher, &self.tiles);
        hasher.write_u32(2);
        fold_encoded(&mut hasher, &self.map_preset);
        hasher.write_u32(3);
        fold_encoded(&mut hasher, &self.element_def);
        hasher.write_u32(4);
        fold_encoded(&mut hasher, &self.line_def);
        hasher.finish()
    }

    /// Cross-table validation of the behavior pack: every tag reference must
    /// exist, every tile must have at least one state, every terrain preset must
    /// have a positive, finite `tile_size_m` and non-overlapping regions whose
    /// sources reference states of the tile table, and every expression must
    /// validate locally and resolve its formal arguments against the owning
    /// definition.
    ///
    /// Element checks include: every port group is non-empty and references a
    /// declared internal net; every internal net referenced by a terminal of a
    /// per-phase primitive is exposed by at least one external port; every
    /// [`ElementPrimitive::Ground`] references a declared net and its
    /// `resistance` produces an `F64`. The reserved
    /// [`ElementPrimitive::Source`] variant is rejected until the assembler
    /// supports it, so content cannot build a pack that faults every document.
    /// Line checks include the `F64` result types of the characteristics and
    /// the grounding resistance.
    ///
    /// Resource references are not checked here: localization, element metadata,
    /// symbols and models belong to the client's [`ResourcePack`], and the client
    /// reports missing resources when it binds them.
    ///
    /// Returns every issue found (not just the first) so that a content author
    /// sees the whole list at once.
    pub fn validate(&self) -> Result<(), Vec<ContentIssue>> {
        let mut issues = Vec::new();
        let tag_count = self.tag.len();

        let mut expected_state = 0u32;
        for (index, (_, tile)) in self.tiles.iter().enumerate() {
            check_tag_set(tag_count, "tile", &tile.key, &tile.def.tags, &mut issues);
            if tile.def.tile_states == 0 {
                push_issue(
                    &mut issues,
                    ContentIssueCode::BadTile,
                    format!("tile `{}`: declares no visual states", tile.key),
                );
            }
            if tile.id.index() != index as u32 {
                push_issue(
                    &mut issues,
                    ContentIssueCode::BadTile,
                    format!(
                        "tile `{}`: handle {} does not match its slot {index}",
                        tile.key,
                        tile.id.index()
                    ),
                );
            }
            if tile.first_state.index() != expected_state {
                push_issue(
                    &mut issues,
                    ContentIssueCode::BadTile,
                    format!(
                        "tile `{}`: first state {} does not continue the previous range ({expected_state})",
                        tile.key,
                        tile.first_state.index()
                    ),
                );
            }
            match expected_state.checked_add(tile.def.tile_states) {
                Some(next) => expected_state = next,
                None => {
                    push_issue(
                        &mut issues,
                        ContentIssueCode::BadTile,
                        "the total tile state count overflows u32".to_string(),
                    );
                    break;
                }
            }
        }

        for (id, preset) in self.map_preset.iter() {
            let Some(key) = self.map_preset.key_of(id) else {
                continue;
            };
            if !preset.tile_size_m.is_finite() || preset.tile_size_m <= 0.0 {
                push_issue(
                    &mut issues,
                    ContentIssueCode::BadPreset,
                    format!("preset `{key}`: `tile_size_m` must be positive and finite"),
                );
            }
            for (index, region) in preset.regions.iter().enumerate() {
                if region.size.x == 0 || region.size.y == 0 {
                    push_issue(
                        &mut issues,
                        ContentIssueCode::BadPreset,
                        format!("preset `{key}`: region {index} has a non-positive size"),
                    );
                }
                if let TileSource::Fixed(state) = &region.source {
                    if !self.tiles.contains_state(*state) {
                        push_issue(
                            &mut issues,
                            ContentIssueCode::BadPreset,
                            format!(
                                "preset `{key}`: region {index} source state {} is not in the tile table",
                                state.index()
                            ),
                        );
                    }
                }
            }
            for right in 1..preset.regions.len() {
                for left in 0..right {
                    if regions_overlap(&preset.regions[left], &preset.regions[right]) {
                        push_issue(
                            &mut issues,
                            ContentIssueCode::BadPreset,
                            format!("preset `{key}`: regions {left} and {right} overlap"),
                        );
                    }
                }
            }
        }

        for (id, def) in self.element_def.iter() {
            let Some(key) = self.element_def.key_of(id) else {
                continue;
            };
            if !def.bounding_box.is_valid() {
                push_issue(
                    &mut issues,
                    ContentIssueCode::BadBoundingBox,
                    format!("element `{key}`: bounding box must be finite with positive extents"),
                );
            }
            check_tag_set(tag_count, "element", key, &def.tags, &mut issues);
            let scope = DefinitionScope {
                table: "element",
                key,
                params: def.params.len(),
                outputs: def.outputs.len(),
                allows_line_length: false,
            };
            let net_count = def.internal_net_count();
            for (port_index, port) in def.ports.iter().enumerate() {
                if port.nets.is_empty() {
                    push_issue(
                        &mut issues,
                        ContentIssueCode::PortMismatch,
                        format!("element `{key}`: port {port_index} connects no internal net"),
                    );
                }
                for net in port.sorted_nets() {
                    check_internal_net(
                        "element",
                        key,
                        &format!("port {port_index}"),
                        net,
                        net_count,
                        &mut issues,
                    );
                }
            }
            for (index, primitive) in def.primitives.iter().enumerate() {
                let label = format!("primitive {index}");
                match primitive {
                    ElementPrimitive::Resistor {
                        r,
                        in_port,
                        out_port,
                    } => {
                        check_internal_net(
                            "element",
                            key,
                            &label,
                            *in_port,
                            net_count,
                            &mut issues,
                        );
                        check_internal_net(
                            "element",
                            key,
                            &label,
                            *out_port,
                            net_count,
                            &mut issues,
                        );
                        check_expression(
                            &scope,
                            &format!("{label} `r`"),
                            r,
                            F64_FIELD,
                            true,
                            &mut issues,
                        );
                    }
                    ElementPrimitive::Capacitor {
                        c,
                        in_port,
                        out_port,
                    } => {
                        check_internal_net(
                            "element",
                            key,
                            &label,
                            *in_port,
                            net_count,
                            &mut issues,
                        );
                        check_internal_net(
                            "element",
                            key,
                            &label,
                            *out_port,
                            net_count,
                            &mut issues,
                        );
                        check_expression(
                            &scope,
                            &format!("{label} `c`"),
                            c,
                            F64_FIELD,
                            true,
                            &mut issues,
                        );
                    }
                    ElementPrimitive::MutualNetwork { ports, l0, l0_mat } => {
                        check_net_pairs("element", key, &label, ports, net_count, &mut issues);
                        check_expression(
                            &scope,
                            &format!("{label} `l0`"),
                            l0,
                            F64_FIELD,
                            true,
                            &mut issues,
                        );
                        check_expression(
                            &scope,
                            &format!("{label} `l0_mat`"),
                            l0_mat,
                            MATRIX_FIELD,
                            true,
                            &mut issues,
                        );
                    }
                    ElementPrimitive::ResistorNetwork { ports, r } => {
                        check_net_pairs("element", key, &label, ports, net_count, &mut issues);
                        check_expression(
                            &scope,
                            &format!("{label} `r`"),
                            r,
                            MATRIX_FIELD,
                            true,
                            &mut issues,
                        );
                    }
                    ElementPrimitive::Source { .. } => {
                        push_issue(
                            &mut issues,
                            ContentIssueCode::MissingReference,
                            format!(
                                "element `{key}`: {label} uses the reserved `Source` variant, which the assembler does not support"
                            ),
                        );
                    }
                    ElementPrimitive::Generator { ports, args } => {
                        check_net_pairs("element", key, &label, ports, net_count, &mut issues);
                        check_phase_terminals(
                            key,
                            index,
                            "generator",
                            &def.ports,
                            &flatten_nets(ports, None),
                            &mut issues,
                        );
                        check_generator_args(&scope, &label, args, &mut issues);
                    }
                    ElementPrimitive::Vsc {
                        ac_ports,
                        dc_port,
                        args,
                    } => {
                        check_net_pairs("element", key, &label, ac_ports, net_count, &mut issues);
                        check_internal_net(
                            "element",
                            key,
                            &label,
                            dc_port.0,
                            net_count,
                            &mut issues,
                        );
                        check_internal_net(
                            "element",
                            key,
                            &label,
                            dc_port.1,
                            net_count,
                            &mut issues,
                        );
                        check_phase_terminals(
                            key,
                            index,
                            "VSC",
                            &def.ports,
                            &flatten_nets(ac_ports, Some(*dc_port)),
                            &mut issues,
                        );
                        check_vsc_args(&scope, &label, args, &mut issues);
                    }
                    ElementPrimitive::Lcc {
                        ac_ports,
                        dc_port,
                        args,
                    } => {
                        check_net_pairs("element", key, &label, ac_ports, net_count, &mut issues);
                        check_internal_net(
                            "element",
                            key,
                            &label,
                            dc_port.0,
                            net_count,
                            &mut issues,
                        );
                        check_internal_net(
                            "element",
                            key,
                            &label,
                            dc_port.1,
                            net_count,
                            &mut issues,
                        );
                        check_phase_terminals(
                            key,
                            index,
                            "LCC",
                            &def.ports,
                            &flatten_nets(ac_ports, Some(*dc_port)),
                            &mut issues,
                        );
                        check_lcc_args(&scope, &label, args, &mut issues);
                    }
                    ElementPrimitive::Ground { resistance, net } => {
                        check_internal_net("element", key, &label, *net, net_count, &mut issues);
                        check_expression(
                            &scope,
                            &format!("{label} `resistance`"),
                            resistance,
                            F64_FIELD,
                            true,
                            &mut issues,
                        );
                    }
                }
            }
            for (index, output) in def.outputs.iter().enumerate() {
                check_expression(
                    &scope,
                    &format!("output {index}"),
                    &output.expr,
                    ExpectedType::Scalar(output.typ),
                    false,
                    &mut issues,
                );
            }
        }

        for (id, def) in self.line_def.iter() {
            let Some(key) = self.line_def.key_of(id) else {
                continue;
            };
            check_tag_set(tag_count, "line", key, &def.tags, &mut issues);
            let scope = DefinitionScope {
                table: "line",
                key,
                params: def.params.len(),
                outputs: def.outputs.len(),
                allows_line_length: true,
            };
            for (name, function) in [
                ("resistance", &def.characteristics.resistance),
                ("l", &def.characteristics.l),
                ("shunt_capacitance", &def.characteristics.shunt_capacitance),
                (
                    "grounding_resistance",
                    &def.characteristics.grounding_resistance,
                ),
            ] {
                check_expression(
                    &scope,
                    &format!("characteristic `{name}`"),
                    function,
                    F64_FIELD,
                    true,
                    &mut issues,
                );
            }
            for (index, output) in def.outputs.iter().enumerate() {
                check_expression(
                    &scope,
                    &format!("output {index}"),
                    &output.expr,
                    ExpectedType::Scalar(output.typ),
                    false,
                    &mut issues,
                );
            }
        }

        if issues.is_empty() {
            Ok(())
        } else {
            Err(issues)
        }
    }
}

/// A [`ccineud_util::io::Write`] sink that folds everything written into a
/// [`ContentHasher`], so a table can be hashed without materializing its bytes.
struct HashSink<'a> {
    hasher: &'a mut ContentHasher,
}

impl ccineud_util::io::Write for HashSink<'_> {
    type Err = Infallible;

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), Infallible> {
        self.hasher.write(bytes);
        Ok(())
    }
}

/// Encodes one behavior table and folds the bytes into `hasher`.
///
/// Encoding a table into this sink cannot fail at the I/O level; the marker byte
/// only keeps the outcome deterministic if a length does not fit the wire layout.
fn fold_encoded<T: Encode + ?Sized>(hasher: &mut ContentHasher, value: &T) {
    let outcome = {
        let mut sink = HashSink { hasher };
        value.encode(&mut sink)
    };
    if outcome.is_err() {
        hasher.write(b"encode-error");
    }
}

/// Static result type an expression is expected to produce.
#[derive(Copy, Clone)]
enum ExpectedType {
    /// A scalar field type, matched with the numeric widening rules.
    Scalar(Type),
    /// Any single-output real matrix.
    Matrix,
}

const F64_FIELD: ExpectedType = ExpectedType::Scalar(Type::F64);
const U32_FIELD: ExpectedType = ExpectedType::Scalar(Type::U32);
const BOOL_FIELD: ExpectedType = ExpectedType::Scalar(Type::Bool);
const MATRIX_FIELD: ExpectedType = ExpectedType::Matrix;

/// The definition an expression belongs to, used to resolve its formal
/// arguments and to prefix diagnostics.
struct DefinitionScope<'a> {
    table: &'a str,
    key: &'a str,
    params: usize,
    outputs: usize,
    allows_line_length: bool,
}

impl DefinitionScope<'_> {
    fn prefix(&self) -> String {
        format!("{} `{}`", self.table, self.key)
    }
}

fn push_issue(issues: &mut Vec<ContentIssue>, code: ContentIssueCode, message: String) {
    issues.push(ContentIssue {
        code,
        message: message.into_boxed_str(),
    });
}

fn check_tag_set(
    tag_count: usize,
    table: &str,
    key: &str,
    tags: &TagSet,
    issues: &mut Vec<ContentIssue>,
) {
    for tag in tags.sorted() {
        if tag.index() as usize >= tag_count {
            push_issue(
                issues,
                ContentIssueCode::MissingReference,
                format!(
                    "{table} `{key}`: tag {} does not exist in table `tag`",
                    tag.index()
                ),
            );
        }
    }
}

fn check_internal_net(
    table: &str,
    key: &str,
    label: &str,
    net: InternalNet,
    net_count: u32,
    issues: &mut Vec<ContentIssue>,
) {
    if u32::from(net.index()) >= net_count {
        push_issue(
            issues,
            ContentIssueCode::MissingReference,
            format!(
                "{table} `{key}`: {label} references internal net {} which the definition does not declare",
                net.index()
            ),
        );
    }
}

fn check_net_pairs(
    table: &str,
    key: &str,
    label: &str,
    pairs: &[(InternalNet, InternalNet)],
    net_count: u32,
    issues: &mut Vec<ContentIssue>,
) {
    for (index, (first, second)) in pairs.iter().enumerate() {
        let pair_label = format!("{label} pair {index}");
        check_internal_net(table, key, &pair_label, *first, net_count, issues);
        check_internal_net(table, key, &pair_label, *second, net_count, issues);
    }
}

fn flatten_nets(
    pairs: &[(InternalNet, InternalNet)],
    dc: Option<(InternalNet, InternalNet)>,
) -> Vec<InternalNet> {
    let mut nets = Vec::with_capacity(pairs.len() * 2 + dc.map_or(0, |_| 2));
    for (first, second) in pairs {
        nets.push(*first);
        nets.push(*second);
    }
    if let Some((first, second)) = dc {
        nets.push(first);
        nets.push(second);
    }
    nets
}

fn check_phase_terminals(
    key: &str,
    primitive_index: usize,
    primitive_name: &str,
    ports: &[PortDef],
    terminals: &[InternalNet],
    issues: &mut Vec<ContentIssue>,
) {
    for (terminal, net) in terminals.iter().enumerate() {
        if !ports.iter().any(|port| port.nets.contains(net)) {
            push_issue(
                issues,
                ContentIssueCode::PortMismatch,
                format!(
                    "element `{key}`: primitive {primitive_index} ({primitive_name}) terminal {terminal} is internal net {} which no external port exposes",
                    net.index()
                ),
            );
        }
    }
}

fn result_matches(actual: Type, expected: ExpectedType) -> bool {
    match expected {
        ExpectedType::Matrix => matches!(actual, Type::Matrix { .. }),
        ExpectedType::Scalar(declared) => {
            actual == declared || (declared == Type::F64 && actual.is_numeric())
        }
    }
}

fn expected_name(expected: ExpectedType) -> String {
    match expected {
        ExpectedType::Matrix => "a matrix".to_string(),
        ExpectedType::Scalar(typ) => format!("{typ:?}"),
    }
}

fn check_expression(
    scope: &DefinitionScope<'_>,
    label: &str,
    function: &Function,
    expected: ExpectedType,
    allow_output_source: bool,
    issues: &mut Vec<ContentIssue>,
) {
    let prefix = format!("{}: {label}", scope.prefix());
    if let Err(error) = function.validate() {
        push_issue(
            issues,
            ContentIssueCode::BadExpression,
            format!("{prefix} is invalid: {error}"),
        );
        return;
    }
    for (index, formal) in function.typ().formal_args.iter().enumerate() {
        let resolved = match &formal.source {
            ParamSource::Param(param) => (*param as usize) < scope.params,
            ParamSource::Output(output) => {
                allow_output_source && (*output as usize) < scope.outputs
            }
            ParamSource::LineLength => scope.allows_line_length,
            ParamSource::PortGroupMerged(_) => false,
        };
        if !resolved {
            push_issue(
                issues,
                ContentIssueCode::BadExpression,
                format!(
                    "{prefix}: formal argument {index} does not resolve against the definition"
                ),
            );
            return;
        }
    }
    let outputs = &function.typ().outputs;
    if outputs.len() != 1 {
        push_issue(
            issues,
            ContentIssueCode::BadExpression,
            format!(
                "{prefix}: declares {} results but the field takes exactly one",
                outputs.len()
            ),
        );
        return;
    }
    if !result_matches(outputs[0], expected) {
        push_issue(
            issues,
            ContentIssueCode::BadExpression,
            format!(
                "{prefix}: result type {:?} does not match {}",
                outputs[0],
                expected_name(expected)
            ),
        );
    }
}

fn check_generator_args(
    scope: &DefinitionScope<'_>,
    label: &str,
    args: &GeneratorArgs,
    issues: &mut Vec<ContentIssue>,
) {
    check_expression(
        scope,
        &format!("{label} `flux`"),
        &args.flux,
        F64_FIELD,
        true,
        issues,
    );
    check_expression(
        scope,
        &format!("{label} `p`"),
        &args.p,
        U32_FIELD,
        true,
        issues,
    );
    check_expression(
        scope,
        &format!("{label} `j`"),
        &args.j,
        F64_FIELD,
        true,
        issues,
    );
    check_expression(
        scope,
        &format!("{label} `d`"),
        &args.d,
        F64_FIELD,
        true,
        issues,
    );
    check_expression(
        scope,
        &format!("{label} `k_g`"),
        &args.k_g,
        F64_FIELD,
        true,
        issues,
    );
    check_expression(
        scope,
        &format!("{label} `p_m`"),
        &args.p_m,
        F64_FIELD,
        true,
        issues,
    );
    check_expression(
        scope,
        &format!("{label} `t_max`"),
        &args.t_max,
        F64_FIELD,
        true,
        issues,
    );
    check_expression(
        scope,
        &format!("{label} `omega_ref`"),
        &args.omega_ref,
        F64_FIELD,
        true,
        issues,
    );
    check_expression(
        scope,
        &format!("{label} `freq_weight`"),
        &args.freq_weight,
        F64_FIELD,
        true,
        issues,
    );
}

fn check_vsc_args(
    scope: &DefinitionScope<'_>,
    label: &str,
    args: &VscArgs,
    issues: &mut Vec<ContentIssue>,
) {
    for (name, function) in [
        ("beta", &args.beta),
        ("k_i", &args.k_i),
        ("tau_i", &args.tau_i),
        ("p_max", &args.p_max),
        ("i_max", &args.i_max),
        ("p_loss", &args.p_loss),
        ("u_dc_ref", &args.u_dc_ref),
        ("q_ref", &args.q_ref),
        ("k_aw", &args.k_aw),
    ] {
        check_expression(
            scope,
            &format!("{label} `{name}`"),
            function,
            F64_FIELD,
            true,
            issues,
        );
    }
}

fn check_lcc_args(
    scope: &DefinitionScope<'_>,
    label: &str,
    args: &LccArgs,
    issues: &mut Vec<ContentIssue>,
) {
    check_expression(
        scope,
        &format!("{label} `n_bridges`"),
        &args.n_bridges,
        U32_FIELD,
        true,
        issues,
    );
    for (name, function) in [
        ("alpha_min", &args.alpha_min),
        ("alpha_max", &args.alpha_max),
        ("i_max", &args.i_max),
        ("p_loss", &args.p_loss),
        ("gamma_ref", &args.gamma_ref),
        ("i_d_ref", &args.i_d_ref),
        ("k_r", &args.k_r),
        ("beta_r", &args.beta_r),
        ("k_aw", &args.k_aw),
    ] {
        check_expression(
            scope,
            &format!("{label} `{name}`"),
            function,
            F64_FIELD,
            true,
            issues,
        );
    }
    check_expression(
        scope,
        &format!("{label} `inverter`"),
        &args.inverter,
        BOOL_FIELD,
        true,
        issues,
    );
}

/// Whether two preset rectangles share at least one cell; touching edges do not
/// overlap.
fn regions_overlap(left: &MapRegion, right: &MapRegion) -> bool {
    let left_min_x = i64::from(left.origin.x);
    let left_max_x = left_min_x + i64::from(left.size.x);
    let left_min_y = i64::from(left.origin.y);
    let left_max_y = left_min_y + i64::from(left.size.y);
    let right_min_x = i64::from(right.origin.x);
    let right_max_x = right_min_x + i64::from(right.size.x);
    let right_min_y = i64::from(right.origin.y);
    let right_max_y = right_min_y + i64::from(right.size.y);
    left_min_x < right_max_x
        && right_min_x < left_max_x
        && left_min_y < right_max_y
        && right_min_y < left_max_y
}

/// Rendering resources shared by every [`BehaviorPack`] on the client.
///
/// A resource pack is global to the client and may be reloaded at any time; it
/// never enters a [`crate::world::World`], a save or the server protocol.
/// Behavior definitions address its entries through [`RegistryKey`] stable keys,
/// so a reload invalidates no reference even though the local [`RegistryId`]
/// indices change.
///
/// Element resources use the stable key of the element definition: entry
/// `element.bus` of `element_meta`, `one_line_model` and `model` belongs to
/// `BehaviorPack::element_def["element.bus"]`. The client resolves all three
/// automatically.
#[derive(Clone, Debug, PartialEq)]
pub struct ResourcePack {
    /// Localization entries referenced by behavior definitions and element
    /// metadata.
    pub l10n: Registry<L10nKey>,
    /// Display name and description of each element definition, keyed by the
    /// element definition's stable key.
    pub element_meta: Registry<ElementMeta>,
    /// Single-line diagram models, keyed by the owning element definition's
    /// stable key.
    pub one_line_model: Registry<OneLineModelDef>,
    /// 3D map models with terminal and waypoint anchors, keyed by the owning
    /// element definition's stable key.
    pub model: Registry<Model3DDef>,
}

impl Encode for BehaviorPack {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.schema.encode(sink)?;
        self.content_hash.encode(sink)?;
        self.tag.encode(sink)?;
        self.tiles.encode(sink)?;
        self.map_preset.encode(sink)?;
        self.element_def.encode(sink)?;
        self.line_def.encode(sink)
    }
}

impl Decode for BehaviorPack {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let schema = u16::decode(source)?;
        if schema != SCHEMA_VERSION {
            return Err(CodecError::Malformed);
        }
        Ok(BehaviorPack {
            schema,
            content_hash: ContentHash::decode(source)?,
            tag: Registry::<TagDef>::decode(source)?,
            tiles: TileRegistry::decode(source)?,
            map_preset: Registry::<MapPreset>::decode(source)?,
            element_def: Registry::<ElementDef>::decode(source)?,
            line_def: Registry::<LineDef>::decode(source)?,
        })
    }
}

impl Encode for ResourcePack {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.l10n.encode(sink)?;
        self.element_meta.encode(sink)?;
        self.one_line_model.encode(sink)?;
        self.model.encode(sink)
    }
}

impl Decode for ResourcePack {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(ResourcePack {
            l10n: Registry::<L10nKey>::decode(source)?,
            element_meta: Registry::<ElementMeta>::decode(source)?,
            one_line_model: Registry::<OneLineModelDef>::decode(source)?,
            model: Registry::<Model3DDef>::decode(source)?,
        })
    }
}

/// One cross-table validation failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentIssue {
    /// Machine-readable category.
    pub code: ContentIssueCode,
    /// Table and stable key the issue belongs to, plus a human-readable
    /// explanation.
    pub message: Box<str>,
}

/// Categories of [`ContentIssue`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ContentIssueCode {
    /// A definition references a key that is not in the target table.
    MissingReference,
    /// An element's external ports cannot be matched to the anchors of its
    /// same-named resource symbol or model; checked by the client when it binds a
    /// behavior pack to its resource pack.
    PortMismatch,
    /// An expression is malformed, or one of its formal arguments does not
    /// resolve against the owning definition.
    BadExpression,
    /// A parameter default violates its own type or bounds.
    BadDefault,
    /// An element's bounding box has non-finite corners or no positive extent.
    BadBoundingBox,
    /// A tile has no states, or a state range is inconsistent.
    BadTile,
    /// A terrain preset has an invalid tile size, region geometry or tile state.
    BadPreset,
    /// The content hash does not match a freshly recomputed one.
    HashMismatch,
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

impl<T> Encode for RegistryKey<T> {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.key.encode(sink)
    }
}

impl<T> Decode for RegistryKey<T> {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(RegistryKey::new(Str::decode(source)?))
    }
}

impl Encode for ContentHash {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        sink.write_all(self.0.as_slice())?;
        Ok(())
    }
}

impl Decode for ContentHash {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let mut bytes = [0u8; 32];
        source.read_exact(&mut bytes)?;
        Ok(ContentHash(bytes))
    }
}

#[cfg(test)]
mod tests {
    use ccineud_util::io::{Decode, Encode, Error as CodecError};
    use ccineud_util::math::{Rgba, Vec2};

    use super::element::InternalNet;
    use super::tile::{
        MapPreset, MapRegion, TileDef, TileId, TileRegistry, TileRegistryBuilder, TileSource,
        TileState, TileStateId,
    };
    use super::{L10nKey, Registry, RegistryBuildError, RegistryKey, TagDef};
    use crate::registry::tag::TagSet;

    #[cfg(feature = "content")]
    use crate::content::{BuiltinContent, ContentSource};
    #[cfg(feature = "content")]
    use crate::registry::{BehaviorPack, ContentHash};

    fn tile_def(states: u32) -> TileDef {
        TileDef {
            display_name: RegistryKey::<L10nKey>::from_lit("l10n.test.tile"),
            color: Rgba::rgb(0, 0, 0),
            tile_states: states,
            tags: TagSet::new(),
        }
    }

    #[test]
    fn tile_state_ranges_resolve() {
        let mut builder = TileRegistryBuilder::new();
        builder.add("tile.a", tile_def(2));
        builder.add("tile.b", tile_def(1));
        let tiles = builder.finish().expect("tile table builds");

        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles.state_count(), 3);
        assert_eq!(
            tiles.resolve(TileStateId::new(0)),
            Some(TileState {
                tile: TileId::new(0),
                variant: 0
            })
        );
        assert_eq!(
            tiles.resolve(TileStateId::new(1)),
            Some(TileState {
                tile: TileId::new(0),
                variant: 1
            })
        );
        assert_eq!(
            tiles.resolve(TileStateId::new(2)),
            Some(TileState {
                tile: TileId::new(1),
                variant: 0
            })
        );
        assert_eq!(tiles.resolve(TileStateId::new(3)), None);
    }

    #[test]
    fn tile_without_states_is_rejected() {
        let mut builder = TileRegistryBuilder::new();
        builder.add("tile.a", tile_def(0));
        assert!(matches!(
            builder.finish(),
            Err(RegistryBuildError::Invalid(_))
        ));
    }

    #[test]
    fn procedural_source_is_stable_and_in_range() {
        let mut builder = TileRegistryBuilder::new();
        builder.add("tile.a", tile_def(3));
        let tiles = builder.finish().expect("tile table builds");
        let source = TileSource::Procedural { seed: 7 };
        let first = source.state_at(&tiles, Vec2::new(12, -3));
        let second = source.state_at(&tiles, Vec2::new(12, -3));
        assert_eq!(first, second);
        assert!(first.index() < tiles.state_count());

        let empty = TileRegistry::default();
        assert_eq!(
            source.state_at(&empty, Vec2::new(0, 0)),
            TileStateId::new(0)
        );
    }

    #[test]
    fn registry_decode_rejects_unordered_keys() {
        let mut bytes = Vec::new();
        2u32.encode(&mut bytes).unwrap();
        for key in ["b", "a"] {
            key.encode(&mut bytes).unwrap();
            TagDef {
                desc: RegistryKey::<L10nKey>::from_lit("l10n.test"),
            }
            .encode(&mut bytes)
            .unwrap();
        }
        assert!(matches!(
            Registry::<TagDef>::from_bytes(&bytes),
            Err(CodecError::Malformed)
        ));
    }

    #[test]
    fn tile_pairs_round_trip_through_element_primitives() {
        use super::element::ElementPrimitive;
        use crate::expression::{Function, FunctionType, Inst, Type};

        let function = Function::new(
            FunctionType {
                formal_args: Vec::new(),
                outputs: vec![Type::F64],
            },
            vec![Inst::PushF64(1.0)],
        );
        let primitive = ElementPrimitive::MutualNetwork {
            ports: vec![(InternalNet::new(0), InternalNet::new(1))],
            l0: function.clone(),
            l0_mat: function,
        };
        let bytes = primitive.to_bytes().expect("primitive encodes");
        assert_eq!(
            ElementPrimitive::from_bytes(&bytes).expect("primitive decodes"),
            primitive
        );
    }

    #[cfg(feature = "content")]
    #[test]
    fn builtin_pack_builds_validates_and_round_trips() {
        let pack = BuiltinContent::new()
            .build()
            .expect("built-in content builds");
        assert_eq!(pack.content_hash, pack.recompute_hash());
        assert_eq!(pack.validate(), Ok(()));

        let bytes = pack.to_bytes().expect("behavior pack encodes");
        let decoded = BehaviorPack::from_bytes(&bytes).expect("behavior pack decodes");
        // Static and dynamic strings share one wire form, so the round trip is
        // canonical rather than structurally identical.
        assert_eq!(decoded.to_bytes().expect("re-encodes"), bytes);
        assert_eq!(decoded.content_hash, decoded.recompute_hash());
        assert_eq!(decoded.validate(), Ok(()));
    }

    #[cfg(feature = "content")]
    #[test]
    fn builtin_pack_hash_is_deterministic() {
        let first = BuiltinContent::new()
            .build()
            .expect("built-in content builds");
        let second = BuiltinContent::new()
            .build()
            .expect("built-in content builds");
        assert_eq!(first.content_hash, second.content_hash);
        assert_ne!(first.content_hash, ContentHash::ZERO);
    }

    #[cfg(feature = "content")]
    #[test]
    fn behavior_pack_decode_rejects_another_schema() {
        let pack = BuiltinContent::new()
            .build()
            .expect("built-in content builds");
        let mut bytes = pack.to_bytes().expect("behavior pack encodes");
        bytes[..2].copy_from_slice(&(super::SCHEMA_VERSION + 1).to_le_bytes());
        assert!(matches!(
            BehaviorPack::from_bytes(&bytes),
            Err(CodecError::Malformed)
        ));
    }

    #[cfg(feature = "content")]
    #[test]
    fn validate_reports_invalid_content() {
        use super::ContentIssueCode;
        use crate::expression::{FormalArg, Function, FunctionType, Inst, ParamSource, Type};
        use crate::registry::element::{ElementPrimitive, SourceForm};

        let mut pack = BuiltinContent::new()
            .build()
            .expect("built-in content builds");

        let preset = pack.map_preset.find("preset.flat").expect("preset exists");
        pack.map_preset.elems[preset.index() as usize].regions[0].source =
            TileSource::Fixed(TileStateId::new(99));

        let bus = pack.element_def.find("element.bus").expect("bus exists");
        pack.element_def.elems[bus.index() as usize].ports[0]
            .nets
            .clear();
        pack.element_def.elems[bus.index() as usize]
            .bounding_box
            .upper
            .x = pack.element_def.elems[bus.index() as usize]
            .bounding_box
            .lower
            .x;

        let load = pack.element_def.find("element.load").expect("load exists");
        let load = &mut pack.element_def.elems[load.index() as usize];
        if let ElementPrimitive::Resistor { r, .. } = &mut load.primitives[0] {
            *r = Function::new(
                FunctionType {
                    formal_args: vec![FormalArg {
                        typ: Type::F64,
                        source: ParamSource::Param(4),
                    }],
                    outputs: vec![Type::F64],
                },
                vec![Inst::Param(0)],
            );
        }

        let breaker = pack
            .element_def
            .find("element.breaker")
            .expect("breaker exists");
        pack.element_def.elems[breaker.index() as usize]
            .primitives
            .push(ElementPrimitive::Source {
                form: SourceForm::Voltage,
                dc: None,
                in_port: InternalNet::new(0),
                out_port: InternalNet::new(1),
            });

        let issues = pack.validate().expect_err("content is invalid");
        for code in [
            ContentIssueCode::BadPreset,
            ContentIssueCode::BadBoundingBox,
            ContentIssueCode::PortMismatch,
            ContentIssueCode::BadExpression,
            ContentIssueCode::MissingReference,
        ] {
            assert!(
                issues.iter().any(|issue| issue.code == code),
                "missing {code:?} in {issues:?}"
            );
        }
    }

    #[cfg(feature = "content")]
    #[test]
    fn validate_rejects_a_phase_terminal_without_an_exposing_port() {
        use super::ContentIssueCode;

        let mut pack = BuiltinContent::new()
            .build()
            .expect("built-in content builds");
        let star = pack
            .element_def
            .find("element.generator.star")
            .expect("star generator exists");
        // Dropping the neutral port leaves the shared neutral terminal net
        // referenced by the generator but exposed by no external port.
        pack.element_def.elems[star.index() as usize].ports.pop();

        let issues = pack.validate().expect_err("the neutral net is unexposed");
        assert!(
            issues.iter().any(|issue| {
                issue.code == ContentIssueCode::PortMismatch
                    && issue.message.contains("no external port exposes")
            }),
            "missing unexposed-terminal issue in {issues:?}"
        );
    }

    #[test]
    fn map_preset_round_trips() {
        let preset = MapPreset {
            name: RegistryKey::<L10nKey>::from_lit("l10n.test.preset"),
            tile_size_m: 2.5,
            regions: vec![MapRegion {
                origin: Vec2::new(-4, 7),
                size: Vec2::new(3, 9),
                source: TileSource::Fixed(TileStateId::new(5)),
            }],
        };
        let bytes = preset.to_bytes().expect("preset encodes");
        assert_eq!(
            MapPreset::from_bytes(&bytes).expect("preset decodes"),
            preset
        );
    }
}
