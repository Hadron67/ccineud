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
//! element metadata, single-line models, 3D models, SVG symbol shapes and
//! expanded model geometry. It is owned globally by the client, may be rebuilt
//! or reloaded at any time, and is never part of a world, a save or the server
//! protocol. Definitions address resources through [`RegistryKey`] stable keys
//! across containers, or through [`RegistryId`] slots inside one loaded
//! resource pack. Model tables are keyed by the stems of their SVG/GLB files
//! and codec slots point at the corresponding drawing/geometry tables. Element
//! definitions reference models only through their `element_meta` entry; a
//! document's [`bindings::ResourceBindings`] resolves those references and
//! checks compatibility.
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

use ccineud_codec::{
    Decode, Decoder, Encode, Encoder, Error as CodecError, SemanticHash, SemanticHasher,
};
use ccineud_codec_macros::{
    Decode as DeriveDecode, Encode as DeriveEncode, SemanticHash as DeriveSemanticHash,
};
use ccineud_resources::geometry::ModelGeometry;
use ccineud_resources::registry::{Registry, RegistryContext, RegistryId, RegistryType};
use ccineud_resources::shape::DrawInst;
use ccineud_util::str::Str;
use element::{
    ElementDef, ElementMeta, ElementPrimitive, GeneratorArgs, InternalNet, LccArgs, VscArgs,
};
use line::LineDef;
use model::Model3DDef;
use symbol::{OneLineModelDef, SymbolShapeEntry};
use tag::{TagDef, TagSet};
use tile::{MapPreset, MapRegion, TileRegistry, TileSource};

use crate::expression::{Function, ParamSource, Scope, Type};
use crate::load::ContentContext;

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
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    DeriveEncode,
    DeriveDecode,
    DeriveSemanticHash,
)]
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
}

/// Stable reference to one entry of a registry by its key string.
///
/// Behavior definitions use this handle for the resources of the client's
/// [`ResourcePack`]. The key survives rebuilding or reloading the target table,
/// while a [`RegistryId`] index is only meaningful inside one built registry.
/// Equality, ordering and hashing use the text of the key, so a static key and a
/// decoded key with the same text are interchangeable.
#[derive(DeriveEncode)]
#[codec(transparent)]
pub struct RegistryKey<T> {
    /// Stable key string.
    key: Str,
    /// Type tag only; ownership is the registry's.
    #[codec(skip)]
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
#[codec(encode_where = C: RegistryContext)]
#[codec(decode_where = C: RegistryContext + ContentContext)]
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
/// The resource pack is loaded from a format-3 `pack.yml` with `l10n` and
/// `element_meta` YAML tables plus the `symbol_shape` and `model_geometry`
/// asset directories. Both model tables are assembled unconditionally from
/// each SVG/GLB file's own annotations: the model key is the file stem, the
/// file declares its parameters and (for SVG) labels, ports and port groups or
/// (for GLB) port marker nodes. `element_meta` entries carry optional
/// `one_line_model`/`model` references, which must exist in those tables.
/// Resource loading never reads a behavior pack or constructs
/// [`bindings::ResourceBindings`].
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(decode_where = C: Scope + RegistryContext)]
#[codec(check = self.check_decode())]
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
    /// Drawing content parsed from SVG files, keyed by file stem.
    pub symbol_shape: Registry<SymbolShapeEntry>,
    /// Expanded meshes parsed from GLB files, keyed by file stem.
    pub model_geometry: Registry<ModelGeometry>,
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
    fn check_decode(&self) -> Result<(), &'static str> {
        let l10n_len = self.l10n.len() as u32;
        let shape_len = self.symbol_shape.len() as u32;
        let geometry_len = self.model_geometry.len() as u32;
        let l10n_ok = |id: RegistryId<L10nKey>| id.index() < l10n_len;
        let mut valid = true;
        for (_, meta) in self.element_meta.iter() {
            valid &= l10n_ok(meta.name) && l10n_ok(meta.desc);
            if let Some(key) = &meta.one_line_model {
                valid &= self.one_line_model.find(key.as_str()).is_some();
            }
            if let Some(key) = &meta.model {
                valid &= self.model.find(key.as_str()).is_some();
            }
        }
        for (_, model) in self.one_line_model.iter() {
            valid &= model.drawing.index() < shape_len;
            let Some(entry) = self.symbol_shape.get(model.drawing) else {
                valid = false;
                continue;
            };
            let shape = &entry.0;
            for (label_id, label) in &model.labels {
                let text_exists = shape.draw_insts.iter().any(|inst| {
                    matches!(inst, ccineud_resources::shape::DrawInst::Text { id: Some(id), .. } if id.as_ref() == label_id.as_ref())
                });
                valid &= text_exists;
                for part in &label.parts {
                    if let crate::registry::symbol::TextPart::L10n(id) = part {
                        valid &= l10n_ok(*id);
                    }
                }
            }
            valid &= shape.draw_insts.iter().all(|inst| match inst {
                DrawInst::BrIf { condition, .. } => {
                    usize::from(*condition) < model.port_group_def.len()
                }
                _ => true,
            });
        }
        for (_, model) in self.model.iter() {
            valid &= model.geometry.index() < geometry_len;
        }
        if !valid {
            return Err("resource pack references are inconsistent");
        }
        Ok(())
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

impl<T, C: RegistryContext + ?Sized> Decode<C> for RegistryKey<T> {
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
    use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
    use ccineud_codec::{Encode, Encoder, ErrorKind};
    use ccineud_util::math::{Rgba, Vec2};

    use super::element::InternalNet;
    use super::tile::{
        MapPreset, MapRegion, TileDef, TileId, TileRegistry, TileRegistryBuilder, TileSource,
        TileState, TileStateId,
    };
    use super::{ContentIssueCode, L10nKey, Registry, RegistryKey, TagDef};
    use crate::registry::tag::TagSet;
    use ccineud_resources::registry::{RegistryBuildError, RegistryBuilder, RegistryId};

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
    fn registry_decode_rejects_unordered_keys() {
        let mut bytes = Vec::new();
        let mut encoder = ccineud_codec::binary::BinaryEncoder::new(&mut bytes);
        encoder.begin_seq(2).unwrap();
        for key in ["b", "a"] {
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
        let error = Registry::<TagDef>::from_bytes(&bytes).expect_err("unordered keys");
        assert_eq!(error.kind(), ErrorKind::Invalid);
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
