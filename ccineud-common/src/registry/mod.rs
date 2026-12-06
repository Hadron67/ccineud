//! SCAFFOLDING ITEM
//!
//! Registry data: the immutable, deterministic content tables a world is
//! compiled against.
//!
//! The tables describe *what content exists* (element definitions, tiles, map
//! specifications, symbols, models, metrics and rules); they contain no
//! runtime state. `ccineud-main` builds the full [`Registries`] once at startup
//! from a [`crate::content::ContentSource`] (feature `content`), validates it,
//! holds the master copy and clones it into every opened document.
//! `ccineud-render` never enables `content`: it receives [`RegistryMeta`], which
//! carries the schema version, the content hash and a [`Presentation`]
//! projection of the tables it is allowed to look at.
//!
//! Determinism contract: every table is keyed by a stable ASCII key and stored
//! in ascending key order, so the same content source always produces the same
//! [`RegistryKey`] indices and the same [`ContentHash`]. Floats enter the hash
//! by bit pattern. Content that builds differently on two runs or two platforms
//! is a bug in the content source, not a valid variation.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

pub mod element;
pub mod expression;
pub mod line;
pub mod map;
pub mod model;
pub mod object;
pub mod param;
pub mod rule;
pub mod symbol;
pub mod tile;

pub use element::{
    DimDef, ElementDef, ElementPrimitive, ElementVisual, InternalNet, InternalPort, PortDef,
    SourceForm, StateVarDef, TagDef, TagSet,
};
pub use expression::{BinaryOp, EvalError, EvalScope, Expr, Func, Symbol, UnaryOp};
pub use line::{LineDef, LineGeometryStyle, LineVisual};
pub use map::{ChunkSize, MapPreset, MapSize, MapSpec, Scene, SceneOp, SceneTerminal};
pub use model::{ModelDef, ModelShape, TerminalAnchor};
pub use object::{MapObjectDef, ObjectKind, ObjectVisual, PlacementRule};
pub use param::{ParamDef, ParamSet, ParamType, Value};
pub use rule::{
    ColumnDef, DataPresetDef, DataTableDef, MetricDef, MetricKind, RuleDef, RuleTarget, Severity,
};
pub use symbol::{
    OneLineSymbolDef, SymbolAnchor, SymbolShape, SymbolText, SymbolVariant, TextAlign,
};
pub use tile::{
    LayerBlend, LayerDef, TileCategory, TileRule, TileRuleTarget, TileTypeDef, TileVisual,
};

/// SCAFFOLDING ITEM
///
/// Version of the registry schema. It is bumped whenever a table layout or a
/// definition changes in a way that makes old saves or message payloads
/// unreadable; main and render reject a peer with a different value instead of
/// reinterpreting bytes.
pub const SCHEMA_VERSION: u16 = 1;

/// SCAFFOLDING ITEM
///
/// A localization entry.
///
/// The registry key of an entry is its identifier (for example
/// `"element.transformer.name"`); the payload is the default Simplified Chinese
/// text. Renderers keep their own translation tables keyed by the same stable
/// keys, so a registry can be rebuilt without invalidating translations.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct L10nKey(String);

impl L10nKey {
    /// SCAFFOLDING ITEM
    ///
    /// Builds an entry from its default text.
    pub fn new(text: impl Into<String>) -> L10nKey {
        L10nKey(text.into())
    }

    /// SCAFFOLDING ITEM
    ///
    /// Default text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// SCAFFOLDING ITEM
///
/// Identifier of one entry of a [`Registry`].
///
/// The handle is a plain slot index tagged with the entry type; it carries no
/// generation. It addresses exactly one registry instance: cloning a registry
/// preserves the indices, rebuilding content from the same source reproduces
/// them, but a different content source may reuse an index for a different
/// entry.
pub struct RegistryKey<T> {
    /// Slot index.
    index: u32,
    /// Type tag only; ownership is the registry's.
    _maker: PhantomData<T>,
}

impl<T> RegistryKey<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Builds a handle from a raw slot index.
    pub const fn new(index: u32) -> RegistryKey<T> {
        RegistryKey {
            index,
            _maker: PhantomData,
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Raw slot index.
    pub const fn index(self) -> u32 {
        self.index
    }

    /// SCAFFOLDING ITEM
    ///
    /// Re-tags the same slot index for another entry type.
    ///
    /// Only meaningful for registries built in lockstep over the same keys
    /// (for example [`ElementDef`] and [`ElementVisual`]); the caller must
    /// guarantee that both tables have the same keys in the same order.
    pub fn cast<U>(self) -> RegistryKey<U> {
        RegistryKey {
            index: self.index,
            _maker: PhantomData,
        }
    }
}

impl<T> Clone for RegistryKey<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Handles are plain indices; cloning copies the index.
    fn clone(&self) -> RegistryKey<T> {
        *self
    }
}

impl<T> Copy for RegistryKey<T> {}

impl<T> PartialEq for RegistryKey<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Two handles are equal when their indices are equal, whatever `T` is.
    fn eq(&self, other: &RegistryKey<T>) -> bool {
        self.index == other.index
    }
}

impl<T> Eq for RegistryKey<T> {}

impl<T> PartialOrd for RegistryKey<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Orders by slot index.
    fn partial_cmp(&self, other: &RegistryKey<T>) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for RegistryKey<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Orders by slot index.
    fn cmp(&self, other: &RegistryKey<T>) -> Ordering {
        self.index.cmp(&other.index)
    }
}

impl<T> Hash for RegistryKey<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Hashes the slot index only.
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

impl<T> fmt::Debug for RegistryKey<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Prints the index without requiring `T: Debug`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RegistryKey({})", self.index)
    }
}

/// SCAFFOLDING ITEM
///
/// One immutable, deterministic content table.
///
/// Invariants:
/// * `keys` and `elems` have the same length;
/// * `keys` is strictly ascending, which fixes the slot index of every entry;
/// * a registry is never mutated after construction. Changing content means
///   building a new registry (and therefore a new content hash), never editing
///   an existing one in place.
pub struct Registry<T> {
    /// Entries, indexed by [`RegistryKey`].
    elems: Vec<T>,
    /// Stable key of each entry, sorted ascending.
    keys: Vec<Box<str>>,
}

impl<T> Registry<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Number of entries.
    pub fn len(&self) -> usize {
        self.elems.len()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the table has no entries.
    pub fn is_empty(&self) -> bool {
        self.elems.is_empty()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Entry of a handle, or `None` when the index is out of range.
    pub fn get(&self, key: RegistryKey<T>) -> Option<&T> {
        self.elems.get(key.index as usize)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Stable key of an entry.
    pub fn key_of(&self, key: RegistryKey<T>) -> Option<&str> {
        self.keys.get(key.index as usize).map(|key| key.as_ref())
    }

    /// SCAFFOLDING ITEM
    ///
    /// Looks an entry up by its stable key; `O(log n)`.
    pub fn find(&self, key: &str) -> Option<RegistryKey<T>> {
        self.keys
            .binary_search_by(|candidate| candidate.as_ref().cmp(key))
            .ok()
            .map(|index| RegistryKey::new(index as u32))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Entries in slot order, paired with their handles.
    pub fn iter(&self) -> impl Iterator<Item = (RegistryKey<T>, &T)> + '_ {
        self.elems
            .iter()
            .enumerate()
            .map(|(index, value)| (RegistryKey::new(index as u32), value))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Stable keys in slot order.
    pub fn keys(&self) -> impl Iterator<Item = &str> + '_ {
        self.keys.iter().map(|key| key.as_ref())
    }
}

impl<T: Clone> Clone for Registry<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Clones the table; slot indices and keys are preserved.
    fn clone(&self) -> Registry<T> {
        Registry {
            elems: self.elems.clone(),
            keys: self.keys.clone(),
        }
    }
}

impl<T> Default for Registry<T> {
    /// SCAFFOLDING ITEM
    ///
    /// The empty table.
    fn default() -> Registry<T> {
        Registry {
            elems: Vec::new(),
            keys: Vec::new(),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Registry<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Prints the stable keys in slot order.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for (key, value) in self.keys.iter().zip(self.elems.iter()) {
            map.entry(&key.as_ref(), value);
        }
        map.finish()
    }
}

/// SCAFFOLDING ITEM
///
/// Failure of [`RegistryBuilder::finish`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryBuildError {
    /// Two entries share one stable key.
    DuplicateKey(Box<str>),
    /// An entry has an empty stable key.
    EmptyKey,
}

impl fmt::Display for RegistryBuildError {
    /// SCAFFOLDING ITEM
    ///
    /// Human-readable description for content diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryBuildError::DuplicateKey(key) => {
                write!(f, "duplicate registry key `{key}`")
            }
            RegistryBuildError::EmptyKey => f.write_str("empty registry key"),
        }
    }
}

/// SCAFFOLDING ITEM
///
/// Collects entries by stable key and seals them into a [`Registry`].
///
/// The builder does not hand out [`RegistryKey`] handles: indices are only
/// defined once `finish` has sorted the entries. Cross-table references are
/// therefore resolved by looking the stable key up in an already finished
/// registry (`Registry::find`), which is also what keeps content construction
/// phase-ordered and deterministic.
pub struct RegistryBuilder<T> {
    /// Pending entries in insertion order.
    entries: Vec<(Box<str>, T)>,
}

impl<T> Default for RegistryBuilder<T> {
    /// SCAFFOLDING ITEM
    ///
    /// An empty builder.
    fn default() -> RegistryBuilder<T> {
        RegistryBuilder::new()
    }
}

impl<T> RegistryBuilder<T> {
    /// SCAFFOLDING ITEM
    ///
    /// An empty builder.
    pub fn new() -> RegistryBuilder<T> {
        RegistryBuilder {
            entries: Vec::new(),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// An empty builder with room for `capacity` entries.
    pub fn with_capacity(capacity: usize) -> RegistryBuilder<T> {
        RegistryBuilder {
            entries: Vec::with_capacity(capacity),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds one entry; duplicates are detected by [`RegistryBuilder::finish`].
    pub fn add(&mut self, key: &str, value: T) -> &mut RegistryBuilder<T> {
        self.entries.push((Box::from(key), value));
        self
    }

    /// SCAFFOLDING ITEM
    ///
    /// Number of pending entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether no entries are pending.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// SCAFFOLDING ITEM
    ///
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

/// SCAFFOLDING ITEM
///
/// Projects one table into another while preserving its stable keys and slot
/// order. Used to derive every presentation table from its definition table, so
/// that [`RegistryKey::cast`] stays valid between the two.
fn project<A, B>(table: &Registry<A>, mut f: impl FnMut(&A) -> B) -> Registry<B> {
    let mut builder = RegistryBuilder::with_capacity(table.len());
    for (key, value) in table.iter() {
        if let Some(stable) = table.key_of(key) {
            builder.add(stable, f(value));
        }
    }
    builder
        .finish()
        .expect("projection preserves the stable keys of its source table")
}

/// SCAFFOLDING ITEM
///
/// A 256-bit content hash.
///
/// It identifies one built registry: equal hashes mean the same tables in the
/// same order. Saves and messages carry it; a mismatch is rejected instead of
/// being reconciled. The value is produced by [`ContentHasher`] and must be
/// stable across runs and platforms.
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    /// SCAFFOLDING ITEM
    ///
    /// All-zero placeholder used while a registry is still being assembled.
    pub const ZERO: ContentHash = ContentHash([0; 32]);

    /// SCAFFOLDING ITEM
    ///
    /// Wraps raw bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> ContentHash {
        ContentHash(bytes)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Raw bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// SCAFFOLDING ITEM
    ///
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
    /// SCAFFOLDING ITEM
    ///
    /// The all-zero placeholder.
    fn default() -> ContentHash {
        ContentHash::ZERO
    }
}

impl fmt::Debug for ContentHash {
    /// SCAFFOLDING ITEM
    ///
    /// Prints the short hex form.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentHash({})", &self.to_hex()[..16])
    }
}

impl fmt::Display for ContentHash {
    /// SCAFFOLDING ITEM
    ///
    /// Prints the full hex form.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// SCAFFOLDING ITEM
///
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
    /// SCAFFOLDING ITEM
    ///
    /// A fresh hasher.
    fn default() -> ContentHasher {
        ContentHasher::new()
    }
}

impl ContentHasher {
    /// SCAFFOLDING ITEM
    ///
    /// A fresh hasher.
    pub fn new() -> ContentHasher {
        ContentHasher {
            acc: [0x0123_4567_89ab_cdef; 4],
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Folds a byte slice into the accumulator.
    pub fn write(&mut self, bytes: &[u8]) {
        let _ = (bytes, self.acc);
        todo!("fold bytes into the deterministic accumulator")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Folds a `u32` (little-endian, independent of the platform's endianness).
    pub fn write_u32(&mut self, value: u32) {
        self.write(&value.to_le_bytes());
    }

    /// SCAFFOLDING ITEM
    ///
    /// Folds a `u64` (little-endian).
    pub fn write_u64(&mut self, value: u64) {
        self.write(&value.to_le_bytes());
    }

    /// SCAFFOLDING ITEM
    ///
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

    /// SCAFFOLDING ITEM
    ///
    /// Finishes the hash.
    pub fn finish(self) -> ContentHash {
        let mut bytes = [0u8; 32];
        for (chunk, word) in bytes.chunks_mut(8).zip(self.acc.iter()) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        ContentHash(bytes)
    }
}

/// SCAFFOLDING ITEM
///
/// The full content registry held by `ccineud-main`.
///
/// One process builds one instance (or none, before content is loaded) and
/// clones it per document. `schema` and `content_hash` travel with every save
/// and every message; a mismatch is rejected, never repaired. The presentation
/// projection handed to render is [`Registries::presentation`].
#[derive(Clone, Debug)]
pub struct Registries {
    /// Registry schema version.
    pub schema: u16,
    /// Hash of every table below, computed after assembly.
    pub content_hash: ContentHash,
    /// Element definitions (electrical behaviour + parameters).
    pub element_def: Registry<ElementDef>,
    /// Tags used by rules and by the UI.
    pub tag: Registry<TagDef>,
    /// Metrics (measured quantities).
    pub metric: Registry<MetricDef>,
    /// Alarm, statistic and goal rules.
    pub rule: Registry<RuleDef>,
    /// Data tables (parameter catalogues).
    pub table: Registry<DataTableDef>,
    /// Preset rows of data tables.
    pub data_preset: Registry<DataPresetDef>,
    /// Single-line symbols.
    pub symbol: Registry<OneLineSymbolDef>,
    /// 3D map models with terminal anchors.
    pub model: Registry<ModelDef>,
    /// Map object definitions (buildings, equipment, decoration).
    pub object_def: Registry<MapObjectDef>,
    /// Line (branch) definitions.
    pub line_def: Registry<LineDef>,
    /// Tile types.
    pub tile_type: Registry<TileTypeDef>,
    /// Map specifications.
    pub map_spec: Registry<MapSpec>,
    /// Scene presets: a map specification plus its starting scene.
    pub map_preset: Registry<MapPreset>,
    /// Localization entries.
    pub l10n: Registry<L10nKey>,
}

impl Registries {
    /// SCAFFOLDING ITEM
    ///
    /// Recomputes the content hash over every table in slot order.
    ///
    /// Called once at the end of content assembly (the tables are immutable
    /// afterwards) and by validation tests; it must not be used as a cache.
    pub fn recompute_hash(&self) -> ContentHash {
        todo!("encode every table in slot order and fold it into a ContentHasher")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Cross-table validation: every referenced key must exist, every element
    /// must have one symbol anchor per external port, every symbol variant must
    /// expose the ports its element declares, rule expressions must only use
    /// declared names, and table rows must match their column schema.
    ///
    /// Returns every issue found (not just the first) so that a content author
    /// sees the whole list at once.
    pub fn validate(&self) -> Result<(), Vec<ContentIssue>> {
        todo!("walk the cross references of every table")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Projects the render-facing subset. Cloning is a one-time startup cost;
    /// render never keeps the electrical tables.
    pub fn presentation(&self) -> Presentation {
        Presentation {
            l10n: self.l10n.clone(),
            element: project(&self.element_def, ElementDef::visual),
            line: project(&self.line_def, LineDef::visual),
            object: project(&self.object_def, MapObjectDef::visual),
            tile: project(&self.tile_type, TileTypeDef::visual),
            symbol: self.symbol.clone(),
            model: self.model.clone(),
            map_spec: self.map_spec.clone(),
            map_preset: self.map_preset.clone(),
            table: self.table.clone(),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Header plus presentation projection, the payload of the startup
    /// handshake to render.
    pub fn meta(&self) -> RegistryMeta {
        RegistryMeta {
            schema: self.schema,
            content_hash: self.content_hash,
            presentation: self.presentation(),
        }
    }
}

/// SCAFFOLDING ITEM
///
/// The render-facing registry projection.
///
/// Tables that render needs are cloned as whole tables; tables that render must
/// not interpret (electrical definitions, rule predicates) are projected down to
/// their visual part:
/// * `element`, `line`, `object` and `tile` are built in lockstep with the
///   corresponding definition tables, so `RegistryKey::cast` converts between
///   the two;
/// * `table` and `map_preset` are carried as-is because the UI renders them;
/// * every type here is presentation-only: the only expressions it carries are
///   the symbol variant selectors, evaluated against the values in a
///   [`crate::proto::Snapshot`].
#[derive(Clone, Debug, Default)]
pub struct Presentation {
    /// Localization entries.
    pub l10n: Registry<L10nKey>,
    /// Visual part of the element definitions.
    pub element: Registry<ElementVisual>,
    /// Visual part of the line definitions.
    pub line: Registry<LineVisual>,
    /// Visual part of the map object definitions.
    pub object: Registry<ObjectVisual>,
    /// Visual part of the tile types.
    pub tile: Registry<TileVisual>,
    /// Single-line symbols.
    pub symbol: Registry<OneLineSymbolDef>,
    /// 3D map models.
    pub model: Registry<ModelDef>,
    /// Map specifications (palette, layers and rules).
    pub map_spec: Registry<MapSpec>,
    /// Scene presets, for the start page and the new-document dialog.
    pub map_preset: Registry<MapPreset>,
    /// Data tables rendered by the parameter UI.
    pub table: Registry<DataTableDef>,
}

/// SCAFFOLDING ITEM
///
/// Startup handshake payload: schema version, content hash and the presentation
/// projection. Main sends it to render exactly once per content load; render
/// rejects messages that carry a different schema or hash.
#[derive(Clone, Debug, Default)]
pub struct RegistryMeta {
    /// Registry schema version.
    pub schema: u16,
    /// Content hash of the full registry.
    pub content_hash: ContentHash,
    /// Presentation projection.
    pub presentation: Presentation,
}

impl PartialEq for RegistryMeta {
    /// SCAFFOLDING ITEM
    ///
    /// Two projections are interchangeable exactly when they carry the same
    /// schema and the same content hash: the projection is a pure function of
    /// the full registry, so the hash already determines it.
    fn eq(&self, other: &RegistryMeta) -> bool {
        self.schema == other.schema && self.content_hash == other.content_hash
    }
}

/// SCAFFOLDING ITEM
///
/// One cross-table validation failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentIssue {
    /// Machine-readable category.
    pub code: ContentIssueCode,
    /// Table and stable key the issue belongs to, plus a human-readable
    /// explanation.
    pub message: Box<str>,
}

/// SCAFFOLDING ITEM
///
/// Categories of [`ContentIssue`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ContentIssueCode {
    /// A definition references a key that is not in the target table.
    MissingReference,
    /// An element's external ports cannot be matched to its symbol or model
    /// anchors.
    PortMismatch,
    /// An expression names a parameter, state or dimension the definition does
    /// not declare.
    UnboundSymbol,
    /// A parameter default violates its own type or bounds.
    BadDefault,
    /// A data table row does not match its column schema.
    BadRow,
    /// A map palette, layer or rule references content of the wrong kind.
    BadMapRule,
    /// The content hash does not match a freshly recomputed one.
    HashMismatch,
}
