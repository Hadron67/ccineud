//! Registry data: the immutable behavior tables a world is compiled against,
//! and the client-owned resource tables behavior definitions refer to.
//!
//! A [`BehaviorPack`] describes *what content exists* (element and line
//! definitions, tags, tiles with their state ranges, terrain presets); it
//! contains no runtime state. `ccineud-main` keeps the loaded packs in a
//! registry keyed by stable pack name and copies one into each new
//! [`crate::world::World`]; that world becomes the sole authority of its copy,
//! which is immutable for the world's lifetime. Two worlds may hold different
//! behavior packs, and a content reload only changes the registry. A save
//! stores the pack's stable key rather than its bytes, while
//! [`crate::proto::s2c::ServerToClient::NewDocument`] still carries a copy so
//! `ccineud-render` receives the tables together with the document that uses
//! them.
//!
//! A [`ResourcePack`] holds the rendering resources: localization entries,
//! element metadata, single-line models and 3D models. Each model value embeds
//! its own drawing or geometry. It is owned globally by the client, may be
//! rebuilt or reloaded at any time, and is never part of a world, a save or the
//! server protocol. Definitions address resources through [`RegistryKey`]
//! stable keys across containers, or through [`RegistryId`] slots inside one
//! loaded resource pack. Model tables are keyed by the stems of their SVG/GLB
//! files. Element definitions reference models only through their
//! `element_meta` entry; a document's [`bindings::ResourceBindings`] resolves
//! those references and checks compatibility.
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

pub mod bindings;
pub mod element;
pub mod line;
pub mod model;
pub mod output;
pub mod param;
pub mod symbol;
pub mod tag;
pub mod tile;

use crate::manifest::FilteredRecord;
use ccineud_codec::{
    Decode, Decoder, Encode, Encoder, Error as CodecError, SemanticHash, SemanticHasher,
};
use ccineud_codec_macros::{
    Decode as DeriveDecode, Encode as DeriveEncode, SemanticHash as DeriveSemanticHash,
};
use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::PackError;
use ccineud_resources::registry::{
    load_registry_records, Registry, RegistryCodec, RegistryId, RegistryType,
};
use ccineud_util::str::Str;
use element::{
    ElementDef, ElementMeta, ElementPrimitive, GeneratorArgs, InternalNet, LccArgs, VscArgs,
};
use line::LineDef;
use model::Model3DDef;
use symbol::OneLineModelDef;
use tag::{TagDef, TagSet};
use tile::{MapPreset, MapRegion, TileDef, TileId, TileRegistry, TileSource};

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
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, DeriveEncode, DeriveSemanticHash)]
pub struct L10nKey(Str);

impl RegistryType for L10nKey {
    const TYPE_NAME: &'static str = "L10nKey";
}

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

    /// Loads one localization entry from a string node.
    pub fn load(node: &NodeCursor<'_>) -> Result<L10nKey, PackError> {
        let text = node.string()?;
        L10nKey::finish(Str::Dynamic(Box::from(text))).map_err(|message| node.error(message))
    }

    /// Shared finish of handwritten loading and binary decoding.
    pub(crate) fn finish(text: Str) -> Result<L10nKey, Box<str>> {
        Ok(L10nKey(text))
    }
}

impl<C: ?Sized> Decode<C> for L10nKey {
    fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        let text = decoder.str()?;
        L10nKey::finish(Str::Dynamic(text.into_boxed_str())).map_err(CodecError::invalid)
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

impl<T> AsRef<str> for RegistryKey<T> {
    fn as_ref(&self) -> &str {
        self.key.as_str()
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

impl<T> SemanticHash for RegistryKey<T> {
    /// Hashes the key text only.
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        self.key.as_str().semantic_hash(state);
    }
}

impl<T> fmt::Debug for RegistryKey<T> {
    /// Prints the key text without requiring `T: Debug`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RegistryKey({:?})", self.key.as_str())
    }
}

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

impl SemanticHasher for ContentHasher {
    fn write(&mut self, bytes: &[u8]) {
        ContentHasher::write(self, bytes);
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
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(check = self.check_decode())]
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
    /// Preset used when a new document does not name one; resolved against
    /// [`BehaviorPack::map_preset`].
    pub default_preset: Option<RegistryId<MapPreset>>,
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
        hasher.write_u32(5);
        fold_encoded(&mut hasher, &self.default_preset);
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
    /// declared internal net; every primitive references declared internal
    /// networks; every ground primitive's `resistance` produces an `F64`. The
    /// reserved [`ElementPrimitive::Source`] variant is rejected until the
    /// assembler supports it, so content cannot build a pack that faults every
    /// document. Internal networks are otherwise unrestricted: a terminal may
    /// be connected only inside the element and need not appear in any port.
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

        if let Some(preset) = self.default_preset {
            if self.map_preset.get(preset).is_none() {
                push_issue(
                    &mut issues,
                    ContentIssueCode::MissingReference,
                    format!(
                        "default preset handle {} is not in the map preset table",
                        preset.index()
                    ),
                );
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
            check_param_names("element", key, &def.params, &mut issues);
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
            check_param_names("line", key, &def.params, &mut issues);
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

/// A byte sink that folds everything written into a [`ContentHasher`], so a
/// table can be hashed without materializing its bytes.
struct HashSink<'a> {
    hasher: &'a mut ContentHasher,
}

impl ccineud_codec::bytes::Write for HashSink<'_> {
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
fn fold_encoded<T: Encode<()> + ?Sized>(hasher: &mut ContentHasher, value: &T) {
    let outcome = {
        let mut sink = HashSink { hasher };
        let mut encoder = ccineud_codec::binary::BinaryEncoder::new(&mut sink);
        value.encode(&mut encoder, &mut ())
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

fn check_param_names(
    table: &str,
    key: &str,
    params: &[crate::registry::param::ParamDef],
    issues: &mut Vec<ContentIssue>,
) {
    let mut names: Vec<&str> = Vec::with_capacity(params.len());
    for param in params {
        let name = param.name.as_str();
        if names.contains(&name) {
            push_issue(
                issues,
                ContentIssueCode::DuplicateParameter,
                format!("{table} `{key}`: duplicate parameter name `{name}`"),
            );
        } else {
            names.push(name);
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
/// The resource pack holds four content tables: `l10n`, `element_meta`,
/// `one_line_model` and `model`. Both model tables are assembled from each
/// SVG/GLB file's own contents; each model value directly owns its drawing or
/// geometry, parameters and ports. `element_meta` entries carry optional
/// `one_line_model`/`model` references, which must exist in those tables.
/// Resource loading never reads a behavior pack or constructs
/// [`bindings::ResourceBindings`].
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

impl BehaviorPack {
    fn check_decode(&self) -> Result<(), &'static str> {
        if self.schema != SCHEMA_VERSION {
            return Err("behavior pack schema version does not match");
        }
        let tag_count = self.tag.len() as u32;
        let tags_ok = |set: &TagSet| set.sorted().iter().all(|id| id.index() < tag_count);
        let mut valid = self.tiles.iter().all(|(_, tile)| tags_ok(&tile.def.tags));
        valid &= self
            .element_def
            .iter()
            .all(|(_, element)| tags_ok(&element.tags));
        valid &= self.line_def.iter().all(|(_, line)| tags_ok(&line.tags));
        let state_count = self.tiles.state_count();
        for (_, preset) in self.map_preset.iter() {
            for region in &preset.regions {
                if let TileSource::Fixed(state) = region.source {
                    valid &= state.index() < state_count;
                }
            }
        }
        if let Some(preset) = self.default_preset {
            valid &= self.map_preset.get(preset).is_some();
        }
        if !valid {
            return Err("behavior pack references are inconsistent");
        }
        Ok(())
    }
}

impl ResourcePack {
    /// Loads one resource pack from the manifest-filtered package record.
    ///
    /// Field order in the manifest does not matter; the loader reads the four
    /// tables in dependency order (`l10n` before models and metadata). Each
    /// table may be a mapping, an `@file:` record or an `@dir:` record.
    pub fn load(record: &FilteredRecord<'_>) -> Result<ResourcePack, PackError> {
        let (l10n, one_line_model, model, element_meta) = record!(record.node(), record.fields(), {
            l10n => |field| load_l10n_table(field),
            one_line_model => |field| load_one_line_model_table(field, &l10n),
            model => |field| load_model_table(field),
            element_meta => |field| load_element_meta_table(field, &l10n, &one_line_model, &model),
        });
        ResourcePack::finish(l10n, element_meta, one_line_model, model)
            .map_err(|message| record.node().error(message))
    }

    /// Shared finish of handwritten loading and binary decoding: constructs the
    /// pack from its four tables and runs the cross-table checks.
    pub(crate) fn finish(
        l10n: Registry<L10nKey>,
        element_meta: Registry<ElementMeta>,
        one_line_model: Registry<OneLineModelDef>,
        model: Registry<Model3DDef>,
    ) -> Result<ResourcePack, Box<str>> {
        let pack = ResourcePack {
            l10n,
            element_meta,
            one_line_model,
            model,
        };
        pack.check()?;
        Ok(pack)
    }

    fn check(&self) -> Result<(), Box<str>> {
        for (id, meta) in self.element_meta.iter() {
            let key = self
                .element_meta
                .key_of(id)
                .ok_or_else(|| Box::from("element_meta entry has no key"))?;
            meta.check(&self.l10n, &self.one_line_model, &self.model)
                .map_err(|(field, message)| check_error("element_meta", key, field, message))?;
        }
        for (id, model) in self.one_line_model.iter() {
            let key = self
                .one_line_model
                .key_of(id)
                .ok_or_else(|| Box::from("one_line_model entry has no key"))?;
            model
                .check_decode()
                .map_err(|message| check_error("one_line_model", key, None, Box::from(message)))?;
            model
                .check_references(&self.l10n)
                .map_err(|(field, message)| check_error("one_line_model", key, field, message))?;
        }
        for (id, model) in self.model.iter() {
            let key = self
                .model
                .key_of(id)
                .ok_or_else(|| Box::from("model entry has no key"))?;
            model
                .check_decode()
                .map_err(|message| check_error("model", key, None, Box::from(message)))?;
        }
        Ok(())
    }
}

fn check_error(table: &str, key: &str, field: Option<&str>, message: Box<str>) -> Box<str> {
    let mut text = format!("{table} `{key}`: ");
    if let Some(field) = field {
        text.push_str(&format!("field `{field}`: "));
    }
    text.push_str(&message);
    text.into_boxed_str()
}

fn load_resource_table<T>(
    node: &NodeCursor<'_>,
    table: &'static str,
    mut load: impl FnMut(&NodeCursor<'_>) -> Result<T, PackError>,
) -> Result<Registry<T>, PackError> {
    load_registry_records(node, |key, value| {
        load(&value).map_err(|mut error| {
            error.message = format!("{table} `{key}`: {}", error.message).into_boxed_str();
            error
        })
    })
}

fn load_l10n_table(node: &NodeCursor<'_>) -> Result<Registry<L10nKey>, PackError> {
    load_resource_table(node, "l10n", |value| L10nKey::load(value))
}

fn load_one_line_model_table(
    node: &NodeCursor<'_>,
    l10n: &Registry<L10nKey>,
) -> Result<Registry<OneLineModelDef>, PackError> {
    load_resource_table(node, "one_line_model", |value| {
        OneLineModelDef::load(value, l10n)
    })
}

fn load_model_table(node: &NodeCursor<'_>) -> Result<Registry<Model3DDef>, PackError> {
    load_resource_table(node, "model", |value| Model3DDef::load(value))
}

fn load_element_meta_table(
    node: &NodeCursor<'_>,
    l10n: &Registry<L10nKey>,
    one_line_model: &Registry<OneLineModelDef>,
    model: &Registry<Model3DDef>,
) -> Result<Registry<ElementMeta>, PackError> {
    load_resource_table(node, "element_meta", |value| {
        ElementMeta::load(value, l10n, one_line_model, model)
    })
}

struct ResourceEncodeContext<'a> {
    pack: &'a ResourcePack,
}

struct ResourceDecodeContext {
    l10n: Option<Registry<L10nKey>>,
    element_meta: Option<Registry<ElementMeta>>,
    one_line_model: Option<Registry<OneLineModelDef>>,
    model: Option<Registry<Model3DDef>>,
}

impl ResourceDecodeContext {
    fn new() -> ResourceDecodeContext {
        ResourceDecodeContext {
            l10n: None,
            element_meta: None,
            one_line_model: None,
            model: None,
        }
    }
}

macro_rules! impl_resource_encode_context {
    ($ty:ty) => {
        impl RegistryCodec<$ty> for ResourceEncodeContext<'_> {
            fn encode_registry_key<E: Encoder>(
                &self,
                encoder: &mut E,
                key: &str,
            ) -> Result<(), CodecError<E::Source>> {
                <ResourcePack as RegistryCodec<$ty>>::encode_registry_key(self.pack, encoder, key)
            }

            fn encode_registry_id<E: Encoder>(
                &self,
                encoder: &mut E,
                id: RegistryId<$ty>,
            ) -> Result<(), CodecError<E::Source>> {
                <ResourcePack as RegistryCodec<$ty>>::encode_registry_id(self.pack, encoder, id)
            }

            fn decode_registry_key<D: Decoder>(
                &self,
                decoder: &mut D,
            ) -> Result<Box<str>, CodecError<D::Source>> {
                <ResourcePack as RegistryCodec<$ty>>::decode_registry_key(self.pack, decoder)
            }

            fn decode_registry_id<D: Decoder>(
                &self,
                decoder: &mut D,
            ) -> Result<RegistryId<$ty>, CodecError<D::Source>> {
                <ResourcePack as RegistryCodec<$ty>>::decode_registry_id(self.pack, decoder)
            }
        }
    };
}

macro_rules! impl_resource_decode_context {
    ($ty:ty, $field:ident) => {
        impl RegistryCodec<$ty> for ResourceDecodeContext {
            fn decode_registry_id<D: Decoder>(
                &self,
                decoder: &mut D,
            ) -> Result<RegistryId<$ty>, CodecError<D::Source>> {
                let key = decoder.str()?;
                let table = self.$field.as_ref().ok_or_else(|| {
                    CodecError::<D::Source>::unsupported(format!(
                        "the `{}` table is not loaded yet",
                        <$ty as RegistryType>::TYPE_NAME
                    ))
                })?;
                table.find(&key).ok_or_else(|| {
                    CodecError::unsupported(format!(
                        "`{key}` is not an entry of the `{}` registry",
                        <$ty as RegistryType>::TYPE_NAME
                    ))
                })
            }
        }
    };
}

impl_resource_encode_context!(L10nKey);
impl_resource_encode_context!(ElementMeta);
impl_resource_encode_context!(OneLineModelDef);
impl_resource_encode_context!(Model3DDef);
impl_resource_decode_context!(L10nKey, l10n);
impl_resource_decode_context!(ElementMeta, element_meta);
impl_resource_decode_context!(OneLineModelDef, one_line_model);
impl_resource_decode_context!(Model3DDef, model);

impl<C: ?Sized> Encode<C> for ResourcePack {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        _ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        let mut ctx = ResourceEncodeContext { pack: self };
        encoder.begin_struct("ResourcePack")?;
        encoder.field("l10n")?;
        self.l10n.encode(encoder, &mut ctx)?;
        encoder.field("element_meta")?;
        self.element_meta.encode(encoder, &mut ctx)?;
        encoder.field("one_line_model")?;
        self.one_line_model.encode(encoder, &mut ctx)?;
        encoder.field("model")?;
        self.model.encode(encoder, &mut ctx)?;
        encoder.end_struct()
    }
}

impl<C: ?Sized> Decode<C> for ResourcePack {
    fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        let mut ctx = ResourceDecodeContext::new();
        Decoder::begin_struct(decoder, "ResourcePack")?;
        if !Decoder::field(decoder, "l10n")? {
            return Err(CodecError::invalid("missing field `l10n`"));
        }
        let l10n = decoder.decode::<Registry<L10nKey>, _>(&mut ctx)?;
        ctx.l10n = Some(l10n);
        if !Decoder::field(decoder, "element_meta")? {
            return Err(CodecError::invalid("missing field `element_meta`"));
        }
        let element_meta = decoder.decode::<Registry<ElementMeta>, _>(&mut ctx)?;
        ctx.element_meta = Some(element_meta);
        if !Decoder::field(decoder, "one_line_model")? {
            return Err(CodecError::invalid("missing field `one_line_model`"));
        }
        let one_line_model = decoder.decode::<Registry<OneLineModelDef>, _>(&mut ctx)?;
        ctx.one_line_model = Some(one_line_model);
        if !Decoder::field(decoder, "model")? {
            return Err(CodecError::invalid("missing field `model`"));
        }
        let model = decoder.decode::<Registry<Model3DDef>, _>(&mut ctx)?;
        ctx.model = Some(model);
        Decoder::end_struct(decoder)?;
        let l10n = ctx
            .l10n
            .ok_or_else(|| CodecError::<D::Source>::invalid("missing `l10n` table"))?;
        let element_meta = ctx
            .element_meta
            .ok_or_else(|| CodecError::<D::Source>::invalid("missing `element_meta` table"))?;
        let one_line_model = ctx
            .one_line_model
            .ok_or_else(|| CodecError::<D::Source>::invalid("missing `one_line_model` table"))?;
        let model = ctx
            .model
            .ok_or_else(|| CodecError::<D::Source>::invalid("missing `model` table"))?;
        ResourcePack::finish(l10n, element_meta, one_line_model, model).map_err(CodecError::invalid)
    }
}

macro_rules! impl_pack_registry_table {
    ($ctx:ty, $ty:ty, $field:ident) => {
        impl RegistryCodec<$ty> for $ctx {
            fn encode_registry_id<E: Encoder>(
                &self,
                encoder: &mut E,
                id: RegistryId<$ty>,
            ) -> Result<(), CodecError<E::Source>> {
                let key = self.$field.key_of(id).ok_or_else(|| {
                    CodecError::unsupported(format!(
                        "registry id {} of `{}` is not in `{}`",
                        id.index(),
                        <$ty as RegistryType>::TYPE_NAME,
                        stringify!($ctx)
                    ))
                })?;
                encoder.str(key)
            }

            fn decode_registry_id<D: Decoder>(
                &self,
                decoder: &mut D,
            ) -> Result<RegistryId<$ty>, CodecError<D::Source>> {
                let key = decoder.str()?;
                self.$field.find(&key).ok_or_else(|| {
                    CodecError::unsupported(format!(
                        "`{key}` is not an entry of the `{}` registry",
                        <$ty as RegistryType>::TYPE_NAME
                    ))
                })
            }
        }
    };
}

impl_pack_registry_table!(BehaviorPack, TagDef, tag);
impl_pack_registry_table!(BehaviorPack, MapPreset, map_preset);
impl_pack_registry_table!(BehaviorPack, ElementDef, element_def);
impl_pack_registry_table!(BehaviorPack, LineDef, line_def);
impl_pack_registry_table!(ResourcePack, L10nKey, l10n);
impl_pack_registry_table!(ResourcePack, ElementMeta, element_meta);
impl_pack_registry_table!(ResourcePack, OneLineModelDef, one_line_model);
impl_pack_registry_table!(ResourcePack, Model3DDef, model);

impl RegistryCodec<TileDef> for BehaviorPack {
    fn encode_registry_id<E: Encoder>(
        &self,
        encoder: &mut E,
        id: RegistryId<TileDef>,
    ) -> Result<(), CodecError<E::Source>> {
        let tile = self.tiles.get(TileId::new(id.index())).ok_or_else(|| {
            CodecError::unsupported(format!(
                "registry id {} of `TileDef` is not in the behavior pack",
                id.index()
            ))
        })?;
        encoder.str(&tile.key)
    }

    fn decode_registry_id<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<RegistryId<TileDef>, CodecError<D::Source>> {
        let key = decoder.str()?;
        self.tiles
            .find(&key)
            .map(|tile| RegistryId::new(tile.index()))
            .ok_or_else(|| {
                CodecError::unsupported(format!(
                    "`{key}` is not an entry of the `TileDef` registry"
                ))
            })
    }
}

impl RegistryCodec<L10nKey> for BehaviorPack {
    fn encode_registry_id<E: Encoder>(
        &self,
        _encoder: &mut E,
        _id: RegistryId<L10nKey>,
    ) -> Result<(), CodecError<E::Source>> {
        Err(CodecError::unsupported(
            "the behavior pack has no `L10nKey` table",
        ))
    }

    fn decode_registry_id<D: Decoder>(
        &self,
        _decoder: &mut D,
    ) -> Result<RegistryId<L10nKey>, CodecError<D::Source>> {
        Err(CodecError::unsupported(
            "the behavior pack has no `L10nKey` table",
        ))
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
    /// An element has an external port that connects no internal net.
    PortMismatch,
    /// An expression is malformed, or one of its formal arguments does not
    /// resolve against the owning definition.
    BadExpression,
    /// A parameter default violates its own type or bounds.
    BadDefault,
    /// A definition declares two parameters with the same name.
    DuplicateParameter,
    /// An element's bounding box has non-finite corners or no positive extent.
    BadBoundingBox,
    /// A tile has no states, or a state range is inconsistent.
    BadTile,
    /// A terrain preset has an invalid tile size, region geometry or tile state.
    BadPreset,
    /// The content hash does not match a freshly recomputed one.
    HashMismatch,
}

impl<T: RegistryType, C: RegistryCodec<T> + ?Sized> Encode<C> for RegistryKey<T> {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        ctx.encode_registry_key(encoder, self.key.as_str())
    }
}

impl<T: RegistryType, C: RegistryCodec<T> + ?Sized> Decode<C> for RegistryKey<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        let key = ctx.decode_registry_key(decoder)?;
        Ok(RegistryKey::new(Str::Dynamic(key)))
    }
}

impl<C: ?Sized> Encode<C> for ContentHash {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        _ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        encoder.bytes(self.0.as_slice())
    }
}

impl<C: ?Sized> Decode<C> for ContentHash {
    fn decode<D: Decoder>(decoder: &mut D, _ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        let bytes = decoder.bytes()?;
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| CodecError::invalid("content hash must be 32 bytes"))?;
        Ok(ContentHash(bytes))
    }
}

#[cfg(test)]
mod tests {
    use ccineud_codec::binary::{BinaryDecode, BinaryDecoder, BinaryEncode, BinaryEncoder};
    use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error as CodecError, ErrorKind};
    use ccineud_util::math::{Rgba, Vec2};

    use super::element::InternalNet;
    use super::tile::{
        MapPreset, MapRegion, TileDef, TileId, TileRegistry, TileRegistryBuilder, TileSource,
        TileState, TileStateId,
    };
    use super::{ContentIssueCode, L10nKey, Registry, RegistryKey, TagDef};
    use crate::registry::tag::TagSet;
    use ccineud_resources::archive::NodeTree;
    use ccineud_resources::registry::{
        load_registry_records, RegistryBuildError, RegistryBuilder, RegistryCodec, RegistryId,
        RegistryType,
    };
    use ccineud_resources::zip::write_stored;

    use crate::registry::{BehaviorPack, ContentHash};

    fn rebuild_registry<T: Clone>(
        registry: &Registry<T>,
        mut edit: impl FnMut(&str, &mut T),
    ) -> Registry<T> {
        let mut builder = RegistryBuilder::new();
        for (id, value) in registry.iter() {
            let key = registry.key_of(id).expect("entry key").to_owned();
            let mut value = value.clone();
            edit(&key, &mut value);
            builder.add(&key, value);
        }
        builder.finish().expect("rebuilt registry is valid")
    }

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
    fn registry_map_codec_round_trips_and_sorts_unordered_entries() {
        let mut builder = RegistryBuilder::new();
        builder.add("b", 2u32);
        builder.add("a", 1u32);
        builder.add("c", 3u32);
        let registry = builder.finish().expect("registry builds");
        let bytes = registry.to_bytes().expect("registry encodes");

        let mut source = bytes.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        assert_eq!(decoder.begin_map().expect("map"), 3);
        for (key, value) in [("a", 1u32), ("b", 2u32), ("c", 3u32)] {
            assert_eq!(decoder.next_entry().expect("entry key"), key);
            assert_eq!(decoder.u32().expect("entry value"), value);
        }
        decoder.end_map().expect("map end");

        let mut unordered = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut unordered);
        encoder.begin_map(3).expect("map");
        for (key, value) in [("c", 3u32), ("a", 1u32), ("b", 2u32)] {
            encoder.field(key).expect("key");
            encoder.u32(value).expect("value");
        }
        encoder.end_map().expect("map end");
        let decoded = Registry::<u32>::from_bytes(&unordered).expect("unordered map decodes");
        assert_eq!(decoded.keys().collect::<Vec<_>>(), vec!["a", "b", "c"]);
        assert_eq!(decoded.get(RegistryId::new(0)), Some(&1));
        assert_eq!(decoded.get(RegistryId::new(1)), Some(&2));
        assert_eq!(decoded.get(RegistryId::new(2)), Some(&3));
    }

    #[test]
    fn registry_decode_rejects_old_entry_sequence() {
        let mut bytes = Vec::new();
        let mut encoder = ccineud_codec::binary::BinaryEncoder::new(&mut bytes);
        encoder.begin_seq(2).unwrap();
        for key in ["a", "b"] {
            encoder.begin_seq(2).unwrap();
            encoder.str(key).unwrap();
            TagDef {
                desc: RegistryKey::<L10nKey>::from_lit("l10n.test"),
            }
            .encode(&mut encoder, &mut ())
            .unwrap();
            encoder.end_seq().unwrap();
        }
        encoder.end_seq().unwrap();
        let error = Registry::<TagDef>::from_bytes(&bytes).expect_err("old sequence form");
        assert!(matches!(
            error.kind(),
            ErrorKind::Invalid | ErrorKind::Backend
        ));
    }

    #[test]
    fn registry_decode_rejects_empty_and_duplicate_map_keys() {
        let mut empty = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut empty);
        encoder.begin_map(1).unwrap();
        let _ = encoder.field("");
        drop(encoder);
        // The binary map encoder rejects an empty key before it writes bytes;
        // a malformed wire map must be rejected by the registry decoder too.
        let mut raw = Vec::new();
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&7u32.to_le_bytes());
        assert_eq!(
            Registry::<u32>::from_bytes(&raw)
                .expect_err("empty key")
                .kind(),
            ErrorKind::Invalid
        );

        let mut duplicate = Vec::new();
        duplicate.extend_from_slice(&2u32.to_le_bytes());
        for value in [1u32, 2u32] {
            duplicate.extend_from_slice(&1u32.to_le_bytes());
            duplicate.push(b'a');
            duplicate.extend_from_slice(&value.to_le_bytes());
        }
        assert_eq!(
            Registry::<u32>::from_bytes(&duplicate)
                .expect_err("duplicate key")
                .kind(),
            ErrorKind::Invalid
        );

        let mut builder = RegistryBuilder::new();
        builder.add("", 1u32);
        assert_eq!(builder.finish().unwrap_err(), RegistryBuildError::EmptyKey);
        let mut builder = RegistryBuilder::new();
        builder.add("a", 1u32);
        builder.add("a", 2u32);
        assert_eq!(
            builder.finish().unwrap_err(),
            RegistryBuildError::DuplicateKey(Box::from("a"))
        );
    }

    #[test]
    fn tile_state_codec_uses_unit_flat_and_pack_stable_forms() {
        let mut pack = crate::testing::builtin_behavior_pack();
        let state = TileStateId::new(0);

        let mut flat = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut flat);
        state.encode(&mut encoder, &mut ()).unwrap();
        assert_eq!(flat, 0u32.to_le_bytes());
        let mut source = flat.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        assert_eq!(TileStateId::decode(&mut decoder, &mut ()).unwrap(), state);

        let mut stable = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut stable);
        state.encode(&mut encoder, &mut pack).unwrap();
        assert_ne!(stable, flat);
        let mut source = stable.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        assert_eq!(TileStateId::decode(&mut decoder, &mut pack).unwrap(), state);

        let mut source = stable.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        let mut other = crate::testing::builtin_behavior_pack();
        let mut tiles = TileRegistryBuilder::new();
        tiles.add("tile.other", tile_def(3));
        other.tiles = tiles.finish().expect("tile table");
        assert_eq!(
            TileStateId::decode(&mut decoder, &mut other)
                .expect_err("stable state without its tile table")
                .kind(),
            ErrorKind::Unsupported
        );
    }

    #[test]
    fn tile_source_round_trips_flat_and_stable() {
        let mut pack = crate::testing::builtin_behavior_pack();
        for source in [
            TileSource::Fixed(TileStateId::new(1)),
            TileSource::Procedural { seed: 9 },
        ] {
            let mut bytes = Vec::new();
            let mut encoder = BinaryEncoder::new(&mut bytes);
            source.encode(&mut encoder, &mut ()).unwrap();
            let mut input = bytes.as_slice();
            let mut decoder = BinaryDecoder::new(&mut input);
            let decoded = TileSource::decode(&mut decoder, &mut ()).unwrap();
            assert_eq!(decoded, source);

            let mut bytes = Vec::new();
            let mut encoder = BinaryEncoder::new(&mut bytes);
            source.encode(&mut encoder, &mut pack).unwrap();
            let mut input = bytes.as_slice();
            let mut decoder = BinaryDecoder::new(&mut input);
            let decoded = TileSource::decode(&mut decoder, &mut pack).unwrap();
            assert_eq!(decoded, source);
        }
    }

    #[test]
    fn behavior_pack_context_encodes_stable_keys_and_ids() {
        let mut pack = crate::testing::builtin_behavior_pack();
        let key = pack
            .tiles
            .iter()
            .next()
            .map(|(_, tile)| tile.key.to_string())
            .expect("builtin tile");
        let key_bytes = {
            let mut bytes = Vec::new();
            let mut encoder = BinaryEncoder::new(&mut bytes);
            encoder.str(&key).unwrap();
            bytes
        };
        let mut source = key_bytes.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        let id = RegistryId::<TileDef>::decode(&mut decoder, &mut pack).unwrap();
        let mut encoded = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut encoded);
        id.encode(&mut encoder, &mut pack).unwrap();
        assert_eq!(&encoded[4..], key.as_bytes());

        let mut missing = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut missing);
        encoder.str("tile.missing").unwrap();
        let mut source = missing.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        let error =
            RegistryId::<TileDef>::decode(&mut decoder, &mut pack).expect_err("missing tile id");
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert!(error.message().contains("tile.missing"));

        let mut source = missing.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        let key = RegistryKey::<TileDef>::decode(&mut decoder, &mut pack)
            .expect("keys do not query the table");
        assert_eq!(key.as_str(), "tile.missing");

        let mut source = missing.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        let error = RegistryId::<L10nKey>::decode(&mut decoder, &mut pack)
            .expect_err("behavior pack has no localization table");
        assert_eq!(error.kind(), ErrorKind::Unsupported);
    }

    #[test]
    fn stable_tile_registry_encodes_only_defs_and_round_trips() {
        let mut pack = crate::testing::builtin_behavior_pack();
        let mut tags = TagSet::new();
        tags.insert(RegistryId::new(0));
        let entries = [
            ("tile.b", "l10n.tile.b", 2u32),
            ("tile.a", "l10n.tile.a", 1),
        ];
        let mut builder = TileRegistryBuilder::new();
        let mut defs_builder = RegistryBuilder::new();
        for (key, name, states) in entries {
            let def = TileDef {
                display_name: RegistryKey::<L10nKey>::from_str(name),
                color: Rgba::rgb(1, 2, 3),
                tile_states: states,
                tags: tags.clone(),
            };
            builder.add(key, def.clone());
            defs_builder.add(key, def);
        }
        let tiles = builder.finish().expect("tile table");
        let defs = defs_builder.finish().expect("defs table");

        let mut tile_bytes = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut tile_bytes);
        tiles.encode(&mut encoder, &mut pack).unwrap();
        let mut def_bytes = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut def_bytes);
        defs.encode(&mut encoder, &mut pack).unwrap();
        assert_eq!(tile_bytes, def_bytes);

        let mut source = tile_bytes.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        let decoded = TileRegistry::decode(&mut decoder, &mut pack).unwrap();
        assert_eq!(decoded, tiles);
        assert_eq!(decoded.state_count(), 3);
        assert_eq!(decoded.find("tile.b"), Some(TileId::new(1)));
    }

    fn archive_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
        write_stored(files).expect("test archive")
    }

    fn field<'a>(
        cursor: &ccineud_resources::archive::NodeCursor<'a>,
        name: &str,
    ) -> ccineud_resources::archive::NodeCursor<'a> {
        cursor
            .records()
            .expect("record")
            .into_iter()
            .find(|(key, _)| key.as_ref() == name)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field `{name}`"))
    }

    #[test]
    fn handwritten_registry_loads_mapping_file_and_dir_records() {
        let bytes = archive_bytes(&[
            (
                "pack.yml",
                b"map:\n  b: 2\n  a: 1\nfile: \"@file:table.yml\"\ndir: \"@dir:entries\"\nempty:\n  \"\": 1\nseq: \"@file:list.yml\"\n",
            ),
            ("table.yml", b"c: 3\n"),
            ("entries/x.yml", b"10\n"),
            ("entries/y.yml", b"20\n"),
            ("list.yml", b"- 1\n"),
        ]);
        let tree = NodeTree::load(&bytes).expect("archive loads");
        let root = tree.root();

        let map = load_registry_records(&field(&root, "map"), |_, value| value.u32())
            .expect("mapping table");
        assert_eq!(map.keys().collect::<Vec<_>>(), vec!["a", "b"]);
        assert_eq!(map.resolve("a"), Some(&1));
        assert_eq!(map.resolve("b"), Some(&2));

        let file = load_registry_records(&field(&root, "file"), |_, value| value.u32())
            .expect("@file table");
        assert_eq!(file.keys().collect::<Vec<_>>(), vec!["c"]);

        let dir = load_registry_records(&field(&root, "dir"), |_, value| value.u32())
            .expect("@dir table");
        assert_eq!(dir.keys().collect::<Vec<_>>(), vec!["x", "y"]);
        assert_eq!(dir.resolve("x"), Some(&10));
        assert_eq!(dir.resolve("y"), Some(&20));

        let empty = load_registry_records(&field(&root, "empty"), |_, value| value.u32())
            .expect_err("empty key");
        assert!(empty.message.contains("empty"));
        assert!(empty.location.is_some());

        let seq = load_registry_records(&field(&root, "seq"), |_, value| value.u32())
            .expect_err("sequence is not a registry record");
        assert!(seq.location.is_some());
    }

    #[test]
    fn handwritten_strings_are_plain_or_typed_without_key_prefix() {
        #[derive(Clone, Debug, PartialEq)]
        struct Note {
            text: Box<str>,
            key: RegistryKey<Note>,
            link: Option<RegistryId<Note>>,
        }
        impl RegistryType for Note {
            const TYPE_NAME: &'static str = "Note";
        }

        let bytes = archive_bytes(&[(
            "pack.yml",
            b"notes:\n  a:\n    text: \"@key:literal\"\n    key: \"a\"\n  b:\n    text: \"plain\"\n    key: \"a\"\n",
        )]);
        let tree = NodeTree::load(&bytes).expect("archive loads");
        let notes_node = field(&tree.root(), "notes");
        let mut loaded: Option<Registry<Note>> = None;
        let notes = load_registry_records(&notes_node, |_, entry| {
            let text = field(&entry, "text").string()?;
            let key = field(&entry, "key").string()?;
            let link = entry
                .records()?
                .into_iter()
                .find(|(name, _)| name.as_ref() == "link")
                .map(|(_, cursor)| cursor.string())
                .transpose()?
                .map(|api_key| match &loaded {
                    Some(table) => table
                        .find(api_key)
                        .ok_or_else(|| entry.error(format!("unknown note `{api_key}`"))),
                    None => Err(entry.error("the note table is not loaded yet")),
                })
                .transpose()?;
            Ok(Note {
                text: Box::from(text),
                key: RegistryKey::from_str(key),
                link,
            })
        })
        .expect("notes load");
        assert_eq!(notes.resolve("a").expect("a").text.as_ref(), "@key:literal");
        assert_eq!(notes.resolve("b").expect("b").key.as_str(), "a");
        assert!(notes.keys().all(|key| key != "@key:a"));
        loaded = Some(notes);
        assert!(loaded.is_some());
    }

    #[test]
    fn registry_ids_require_a_loaded_target_table_while_keys_do_not() {
        #[derive(Clone, Debug, PartialEq)]
        struct Link {
            key: RegistryKey<Link>,
            target: Option<RegistryId<Link>>,
        }
        impl RegistryType for Link {
            const TYPE_NAME: &'static str = "Link";
        }
        impl<C: RegistryCodec<Link> + ?Sized> Decode<C> for Link {
            fn decode<D: Decoder>(
                decoder: &mut D,
                ctx: &mut C,
            ) -> Result<Self, CodecError<D::Source>> {
                Decoder::begin_struct(decoder, "Link")?;
                if !Decoder::field(decoder, "key")? {
                    return Err(CodecError::invalid("missing field `key`"));
                }
                let key = decoder.decode::<RegistryKey<Link>, C>(ctx)?;
                if !Decoder::field(decoder, "target")? {
                    return Err(CodecError::invalid("missing field `target`"));
                }
                let target = decoder.decode::<Option<RegistryId<Link>>, C>(ctx)?;
                Decoder::end_struct(decoder)?;
                Ok(Link { key, target })
            }
        }
        struct TableContext {
            table: Option<Registry<Link>>,
        }
        impl RegistryCodec<Link> for TableContext {
            fn decode_registry_id<D: Decoder>(
                &self,
                decoder: &mut D,
            ) -> Result<RegistryId<Link>, CodecError<D::Source>> {
                let key = decoder.str()?;
                let table = self
                    .table
                    .as_ref()
                    .ok_or_else(|| CodecError::invalid("the `Link` table is not loaded"))?;
                table
                    .find(&key)
                    .ok_or_else(|| CodecError::invalid(format!("unknown link `{key}`")))
            }
        }

        let mut record = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut record);
        encoder.begin_struct("Link").unwrap();
        encoder.field("key").unwrap();
        encoder.str("self").unwrap();
        encoder.field("target").unwrap();
        encoder.begin_enum("Option").unwrap();
        encoder.variant(1, "some").unwrap();
        encoder.str("self").unwrap();
        encoder.end_enum().unwrap();
        encoder.end_struct().unwrap();
        let mut source = record.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        let key = RegistryKey::<Link>::decode(&mut decoder, &mut TableContext { table: None })
            .expect("key does not query the target table");
        assert_eq!(key.as_str(), "self");

        let mut source = record.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        let error = RegistryId::<Link>::decode(&mut decoder, &mut TableContext { table: None })
            .expect_err("target table is not loaded");
        assert!(error.message().contains("not loaded"));

        let mut map = Vec::new();
        let mut encoder = BinaryEncoder::new(&mut map);
        encoder.begin_map(1).unwrap();
        encoder.field("self").unwrap();
        drop(encoder);
        map.extend_from_slice(&record);
        let mut source = map.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        let error = Registry::<Link>::decode(&mut decoder, &mut TableContext { table: None })
            .expect_err("decoding a table does not load its own key set");
        assert!(error.message().contains("not loaded"));

        let mut builder = RegistryBuilder::new();
        builder.add(
            "self",
            Link {
                key: RegistryKey::from_str("self"),
                target: None,
            },
        );
        let table = builder.finish().unwrap();
        let mut source = record.as_slice();
        let mut decoder = BinaryDecoder::new(&mut source);
        let id = RegistryId::<Link>::decode(&mut decoder, &mut TableContext { table: Some(table) })
            .expect("loaded table resolves the id");
        assert_eq!(id.index(), 0);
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

    #[test]
    fn builtin_pack_builds_validates_and_round_trips() {
        let pack = crate::testing::builtin_behavior_pack();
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

    #[test]
    fn builtin_pack_hash_is_deterministic() {
        let first = crate::testing::builtin_behavior_pack();
        let second = crate::testing::builtin_behavior_pack();
        assert_eq!(first.content_hash, second.content_hash);
        assert_ne!(first.content_hash, ContentHash::ZERO);
    }

    #[test]
    fn behavior_pack_decode_rejects_another_schema() {
        let pack = crate::testing::builtin_behavior_pack();
        let mut bytes = pack.to_bytes().expect("behavior pack encodes");
        bytes[..2].copy_from_slice(&(super::SCHEMA_VERSION + 1).to_le_bytes());
        let error = BehaviorPack::from_bytes(&bytes).expect_err("schema mismatch");
        assert_eq!(error.kind(), ErrorKind::Invalid);
    }

    #[test]
    fn validate_reports_invalid_content() {
        use super::ContentIssueCode;
        use crate::expression::{FormalArg, Function, FunctionType, Inst, ParamSource, Type};
        use crate::registry::element::{ElementPrimitive, SourceForm};

        let mut pack = crate::testing::builtin_behavior_pack();

        pack.map_preset = rebuild_registry(&pack.map_preset, |key, preset| {
            if key == "preset.flat" {
                preset.regions[0].source = TileSource::Fixed(TileStateId::new(99));
            }
        });
        pack.element_def = rebuild_registry(&pack.element_def, |key, def| match key {
            "element.bus" => {
                def.ports[0].nets.clear();
                def.bounding_box.upper.x = def.bounding_box.lower.x;
            }
            "element.load" => {
                if let ElementPrimitive::Resistor { r, .. } = &mut def.primitives[0] {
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
            }
            "element.breaker" => {
                def.primitives.push(ElementPrimitive::Source {
                    form: SourceForm::Voltage,
                    dc: None,
                    in_port: InternalNet::new(0),
                    out_port: InternalNet::new(1),
                });
            }
            _ => {}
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

    #[test]
    fn the_default_preset_is_part_of_the_content_hash() {
        let mut pack = crate::testing::builtin_behavior_pack();
        let without_default = pack.recompute_hash();
        pack.default_preset = Some(RegistryId::new(0));
        assert_ne!(pack.recompute_hash(), without_default);
    }

    #[test]
    fn validate_rejects_duplicate_parameter_names() {
        let mut pack = crate::testing::builtin_behavior_pack();
        pack.element_def = rebuild_registry(&pack.element_def, |key, definition| {
            if key == "element.breaker" {
                let mut duplicate = definition.params[0].clone();
                duplicate.display_name = RegistryKey::<L10nKey>::from_lit("l10n.param.duplicate");
                definition.params.push(duplicate);
            }
        });
        let issues = pack.validate().expect_err("duplicate names are invalid");
        assert!(issues
            .iter()
            .any(|issue| issue.code == ContentIssueCode::DuplicateParameter));
    }

    #[test]
    fn validate_accepts_a_phase_terminal_on_an_internal_only_net() {
        use super::element::ElementPrimitive;

        let mut pack = crate::testing::builtin_behavior_pack();
        // Removing the ground primitive leaves the star point referenced only
        // by the generator windings: neither a port nor a ground primitive uses it.
        pack.element_def = rebuild_registry(&pack.element_def, |key, def| {
            if key == "element.generator.workshop" {
                def.primitives
                    .retain(|primitive| !matches!(primitive, ElementPrimitive::Ground { .. }));
            }
        });

        pack.validate()
            .expect("an internal-only terminal network is legal content");
    }

    #[test]
    fn workshop_generator_grounds_an_internal_star_point() {
        use super::element::ElementPrimitive;

        let pack = crate::testing::builtin_behavior_pack();
        pack.validate().expect("built-in behavior pack is valid");
        assert!(pack.element_def.resolve("element.generator.star").is_none());
        let def = pack
            .element_def
            .resolve("element.generator.workshop")
            .expect("workshop generator exists");
        assert_eq!(def.ports.len(), 3);
        for port in &def.ports {
            assert!(!port.nets.contains(&InternalNet::new(3)));
        }
        let generator_ports = def
            .primitives
            .iter()
            .find_map(|primitive| match primitive {
                ElementPrimitive::Generator { ports, .. } => Some(ports),
                _ => None,
            })
            .expect("generator primitive");
        assert_eq!(
            generator_ports.as_slice(),
            &[
                (InternalNet::new(0), InternalNet::new(3)),
                (InternalNet::new(1), InternalNet::new(3)),
                (InternalNet::new(2), InternalNet::new(3)),
            ]
        );
        assert!(def.primitives.iter().any(|primitive| matches!(
            primitive,
            ElementPrimitive::Ground { net, .. } if *net == InternalNet::new(3)
        )));
    }

    #[test]
    fn port_defs_and_tag_sets_round_trip_with_sorted_wire_order() {
        use super::element::{InternalNet, PortDef};
        use ccineud_resources::registry::RegistryId;

        let mut port = PortDef::default();
        port.nets.insert(InternalNet::new(5));
        port.nets.insert(InternalNet::new(1));
        let bytes = port.to_bytes().expect("port encodes");
        assert_eq!(PortDef::from_bytes(&bytes).expect("port decodes"), port);

        let mut tags = TagSet::new();
        tags.insert(RegistryId::new(4));
        tags.insert(RegistryId::new(0));
        let bytes = tags.to_bytes().expect("tags encode");
        assert_eq!(TagSet::from_bytes(&bytes).expect("tags decode"), tags);
        assert_eq!(bytes, vec![2, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0]);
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
