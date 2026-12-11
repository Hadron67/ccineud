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
//! element metadata, single-line symbols and 3D models. It is owned globally by
//! the client, may be rebuilt or reloaded at any time, and is never part of a
//! world, a save or the server protocol. Definitions address resources through
//! [`RegistryKey`] stable keys, so a reload never invalidates a definition;
//! [`RegistryId`] indices are only valid inside one built registry. Element
//! resources use the same stable key as the element definition: the client binds
//! `element_meta`, `symbol` and `model` automatically, so [`ElementDef`] itself
//! stores none of them.
//!
//! Determinism contract: every table is keyed by a stable ASCII key and stored
//! in ascending key order, so the same content source always produces the same
//! [`RegistryId`] indices and the same [`ContentHash`]. Floats enter the hash by
//! bit pattern. Content that builds differently on two runs or two platforms is
//! a bug in the content source, not a valid variation.

use std::cmp::Ordering;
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

use ccineud_util::io::{Decode, Encode};
use ccineud_util::str::Str;
use element::{ElementDef, ElementMeta};
use line::LineDef;
use model::Model3DDef;
use symbol::OneLineSymbolDef;
use tag::TagDef;
use tile::{MapPreset, TileRegistry};

/// Version of the [`BehaviorPack`] schema. It is bumped whenever a table layout
/// or a definition changes in a way that makes old saves or message payloads
/// unreadable; a behavior pack whose schema differs is rejected while decoding
/// instead of being reinterpreted.
///
/// Pre-alpha: do not bump this until first stable release.
pub const SCHEMA_VERSION: u16 = 1;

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
        todo!()
    }
}

impl<T: Decode> Decode for Registry<T> {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        todo!()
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
        let _ = (bytes, self.acc);
        todo!("fold bytes into the deterministic accumulator")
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
        todo!("encode every behavior table in slot order and fold it into a ContentHasher")
    }

    /// Cross-table validation of the behavior pack: every tag reference must
    /// exist, every tile must have at least one state, every terrain preset must
    /// have a positive, finite `tile_size_m` and non-overlapping regions whose
    /// sources reference states of the tile table, and every expression must
    /// validate locally and resolve its formal arguments against the owning
    /// definition.
    ///
    /// Element checks include: every port group is non-empty and references a
    /// declared internal net; the flattened terminals of a per-phase primitive
    /// match the port list; every [`ElementPrimitive::Ground`] references a
    /// declared net and its `resistance` produces an `F64`. The reserved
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
        todo!("walk the cross references of every behavior table")
    }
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
/// `element.bus` of `element_meta`, `symbol` and `model` belongs to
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
    /// Single-line symbols, keyed by the owning element definition's stable key.
    pub symbol: Registry<OneLineSymbolDef>,
    /// 3D map models with terminal and waypoint anchors, keyed by the owning
    /// element definition's stable key.
    pub model: Registry<Model3DDef>,
}

impl Encode for BehaviorPack {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!()
    }
}

impl Decode for BehaviorPack {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!()
    }
}

impl Encode for ResourcePack {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!()
    }
}

impl Decode for ResourcePack {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!()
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
