//! The registry: the single source of every piece of game content.
//!
//! The registry is immutable data with a schema version and a canonical content
//! hash. `ccineud-main` validates it at boot and interprets it; `ccineud-render`
//! receives the presentation subset in `RegistryMeta`. Nothing here branches on
//! a concrete element, tile or symbol kind.

pub mod chunk;
pub mod element_def;
pub mod expr;
pub mod geometry;
pub mod line_geometry;
pub mod mapgen;
pub mod metric;
pub mod params;
pub mod rule;
pub mod symbol;
pub mod tile;

use std::collections::BTreeMap;

use ccineud_util::Id;

use crate::codec::{Decode, Encode, Reader};
use crate::wire_struct;

pub use chunk::{ChunkTerrain, PackedIntArray, PalettedArray};
pub use element_def::{
    Behavior, BuildSpec, CmpKind, ElementDef, ElementDefView, MatSpec, NetDef, PartKind, PartMeta,
    PlaceRules, PortBind, PortDef, Predicate, PrimDef, PrimTerm, Role, RoutePortDef,
    RoutePortView, SourceForm, Waveform,
};
pub use expr::{CmpOp, ExprProgram, GlobalId, Instr, LimitKind};
pub use geometry::{
    ChunkKey, ConductorType, DiagramPos, End, GeoPos, GeoPos3, GroupId, TileCell, TileRect,
};
pub use metric::{
    ElementDefNetRef, ElementDefPartRef, Metric, MetricSource, SystemQty, TagFilter, VoltageQty,
};
pub use params::{
    DimDef, Dims, Expr, ParamDef, ParamSet, ParamType, ParamValue, Preset, StateSet,
    StateSlotDef, StateType, StateValue,
};
pub use rule::{
    AggOp, AlarmLevel, AlarmRule, AlarmSubject, GroupBy, ObjectiveRule, RuleSet, StatRule,
    Thresholds, VoltageLimit,
};
pub use symbol::{
    AnimKind, AnimRule, AudioKey, Cap, Dash, DetailLevel, Hatch, Join, MapPortMark, MapPrim,
    MapShape, Paint, PortMark, Rgba, Shape, SymbolDef, SymbolVariant, ThemeSlot, Transform2D,
    VariantCond, Visuals, VisualsView,
};
pub use tile::{
    CombineOp, DiagramGrid, LayerDef, MapPreset, MapPresetView, MapSpec, SceneConnect,
    SceneEndpoint, SceneLocalId, SceneObject, SceneOp, ScenePlacement, SceneRoute, SceneRule,
    StartupPlan, StartupScene, SurfaceAppearance, Tile, TileGenerator, TilePlace, TileRule,
};

/// Schema version of the registry data structures. Bumped whenever the layout
/// changes; a save file with another schema is rejected.
pub const SCHEMA: u16 = 1;

/// Size of one tile in meters.
pub const TILE_METERS: f64 = 16.0;

/// Tiles per chunk edge.
pub const CHUNK: i32 = 32;

/// Tiles per chunk.
pub const TILES_PER_CHUNK: u32 = (CHUNK * CHUNK) as u32;

/// A stable string key.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(pub String);

impl Key {
    /// Builds a key from a string.
    pub fn new(key: &str) -> Key {
        Key(key.to_owned())
    }

    /// The key text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Encode for Key {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for Key {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(Key(String::decode(r)?))
    }
}

/// A localization key; the renderer translates it.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct L10nKey(pub String);

impl L10nKey {
    /// Builds a localization key.
    pub fn new(key: &str) -> L10nKey {
        L10nKey(key.to_owned())
    }

    /// The key text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Encode for L10nKey {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for L10nKey {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(L10nKey(String::decode(r)?))
    }
}

/// A tag declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct TagDef {
    /// The tag string.
    pub key: Key,
    /// Text key.
    pub name_key: L10nKey,
}

wire_struct!(TagDef { key: Key, name_key: L10nKey });

/// A bitset of tag ids.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TagSet(Vec<u64>);

impl TagSet {
    /// The empty set.
    pub fn new() -> TagSet {
        TagSet(Vec::new())
    }

    /// Builds a set from raw words.
    pub fn from_words(words: Vec<u64>) -> TagSet {
        let mut set = TagSet(words);
        set.trim();
        set
    }

    /// Inserts a tag.
    pub fn insert(&mut self, tag: Id<TagDef>) {
        let index = tag.index() as usize;
        let word = index / 64;
        if self.0.len() <= word {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1u64 << (index % 64);
    }

    /// Whether the tag is present.
    pub fn contains(&self, tag: Id<TagDef>) -> bool {
        let index = tag.index() as usize;
        self.0
            .get(index / 64)
            .map(|w| w & (1u64 << (index % 64)) != 0)
            .unwrap_or(false)
    }

    /// Whether every tag of `other` is present.
    pub fn contains_all(&self, other: &TagSet) -> bool {
        other
            .0
            .iter()
            .enumerate()
            .all(|(i, word)| self.0.get(i).map(|w| w & word == *word).unwrap_or(*word == 0))
    }

    /// Whether the two sets share at least one tag.
    pub fn intersects(&self, other: &TagSet) -> bool {
        let n = self.0.len().min(other.0.len());
        (0..n).any(|i| self.0[i] & other.0[i] != 0)
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }

    /// Iterates over the tag ids in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = Id<TagDef>> + '_ {
        self.0.iter().enumerate().flat_map(|(word, bits)| {
            let bits = *bits;
            (0..64).filter(move |bit| bits & (1u64 << bit) != 0).map(move |bit| {
                Id::new((word * 64 + bit) as u32)
            })
        })
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }
}

impl Encode for TagSet {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for TagSet {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(TagSet::from_words(Vec::<u64>::decode(r)?))
    }
}

/// A unit declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct UnitDef {
    /// Stable key.
    pub key: Key,
    /// Decimal places.
    pub decimals: u8,
}

wire_struct!(UnitDef { key: Key, decimals: u8 });

/// A data table: typed columns and numeric rows.
#[derive(Clone, Debug, PartialEq)]
pub struct DataTable {
    /// Stable key.
    pub key: Key,
    /// Column kinds, one tag per column.
    pub columns: Vec<u8>,
    /// Rows, each with one value per column.
    pub rows: Vec<Vec<f64>>,
}

wire_struct!(DataTable {
    key: Key,
    columns: Vec<u8>,
    rows: Vec<Vec<f64>>,
});

/// Column kinds of a data table.
pub mod column {
    /// A real number.
    pub const REAL: u8 = 0;
    /// An integer row reference.
    pub const INT: u8 = 1;
    /// An enumeration tag.
    pub const ENUM: u8 = 2;
    /// Localized text.
    pub const TEXT: u8 = 3;
}

/// The registry itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Registry {
    /// Registry schema version.
    pub schema: u16,
    /// Canonical content hash.
    pub content: u64,
    /// Element definitions, sorted by key.
    pub element_defs: Vec<ElementDef>,
    /// Element definition lookup by key.
    pub by_key: BTreeMap<Key, Id<ElementDef>>,
    /// Tile types, sorted by key.
    pub tiles: Vec<Tile>,
    /// Map specifications, sorted by key.
    pub map_specs: Vec<MapSpec>,
    /// Scene presets, sorted by key.
    pub map_presets: Vec<MapPreset>,
    /// Metrics, sorted by key.
    pub metrics: Vec<Metric>,
    /// Generic per-port metrics.
    pub port_metrics: Vec<Id<Metric>>,
    /// System-wide metrics.
    pub system_metrics: Vec<Id<Metric>>,
    /// Units, sorted by key.
    pub units: Vec<UnitDef>,
    /// Tags, sorted by key; the index is `Id<TagDef>`.
    pub tags: Vec<TagDef>,
    /// Data tables, in content order.
    pub tables: Vec<DataTable>,
    /// Expression programs, in content order; the index is `Id<ExprProgram>`.
    pub programs: Vec<ExprProgram>,
    /// Rules.
    pub rules: RuleSet,
    /// Single-line symbols, sorted by owner key.
    pub symbols: Vec<SymbolDef>,
    /// Hatch patterns, in content order.
    pub hatches: Vec<Hatch>,
}

impl Registry {
    /// An empty registry with the given schema.
    pub fn empty() -> Registry {
        let mut registry = Registry {
            schema: SCHEMA,
            content: 0,
            element_defs: Vec::new(),
            by_key: BTreeMap::new(),
            tiles: Vec::new(),
            map_specs: Vec::new(),
            map_presets: Vec::new(),
            metrics: Vec::new(),
            port_metrics: Vec::new(),
            system_metrics: Vec::new(),
            units: Vec::new(),
            tags: Vec::new(),
            tables: Vec::new(),
            programs: Vec::new(),
            rules: RuleSet::default(),
            symbols: Vec::new(),
            hatches: Vec::new(),
        };
        registry.content = registry.compute_content_hash();
        registry
    }

    /// Element definition by id.
    pub fn element_def(&self, id: Id<ElementDef>) -> Option<&ElementDef> {
        self.element_defs.get(id.index() as usize)
    }

    /// Element definition by key.
    pub fn element_def_by_key(&self, key: &Key) -> Option<&ElementDef> {
        self.by_key.get(key).and_then(|id| self.element_def(*id))
    }

    /// Tile by id.
    pub fn tile(&self, id: Id<Tile>) -> Option<&Tile> {
        self.tiles.get(id.index() as usize)
    }

    /// Tile by key.
    pub fn tile_by_key(&self, key: &Key) -> Option<&Tile> {
        self.tiles.iter().find(|t| &t.key == key)
    }

    /// Metric by id.
    pub fn metric(&self, id: Id<Metric>) -> Option<&Metric> {
        self.metrics.get(id.index() as usize)
    }

    /// Unit by id.
    pub fn unit(&self, id: Id<UnitDef>) -> Option<&UnitDef> {
        self.units.get(id.index() as usize)
    }

    /// Tag by id.
    pub fn tag(&self, id: Id<TagDef>) -> Option<&TagDef> {
        self.tags.get(id.index() as usize)
    }

    /// Tag id by key.
    pub fn tag_id(&self, key: &str) -> Option<Id<TagDef>> {
        self.tags
            .iter()
            .position(|t| t.key.as_str() == key)
            .map(|i| Id::new(i as u32))
    }

    /// Map spec by id.
    pub fn map_spec(&self, id: Id<MapSpec>) -> Option<&MapSpec> {
        self.map_specs.get(id.index() as usize)
    }

    /// Scene preset by id.
    pub fn map_preset(&self, id: Id<MapPreset>) -> Option<&MapPreset> {
        self.map_presets.get(id.index() as usize)
    }

    /// Data table by index.
    pub fn table(&self, index: u16) -> Option<&DataTable> {
        self.tables.get(index as usize)
    }

    /// Program by id.
    pub fn program(&self, id: Id<ExprProgram>) -> Option<&ExprProgram> {
        self.programs.get(id.index() as usize)
    }

    /// Hatch by id.
    pub fn hatch(&self, id: Id<Hatch>) -> Option<&Hatch> {
        self.hatches.get(id.index() as usize)
    }

    /// The presentation subset sent to the renderer.
    pub fn view(&self) -> RegistryView {
        RegistryView {
            element_defs: self.element_defs.iter().map(|d| d.view()).collect(),
            tiles: self.tiles.clone(),
            map_specs: self.map_specs.clone(),
            map_presets: self.map_presets.iter().map(|p| p.view()).collect(),
            units: self.units.clone(),
            tags: self.tags.clone(),
            tables: self.tables.clone(),
            metrics: self.metrics.clone(),
            port_metrics: self.port_metrics.clone(),
            system_metrics: self.system_metrics.clone(),
            symbols: self.symbols.clone(),
            rules: self.rules.clone(),
            hatches: self.hatches.clone(),
        }
    }

    /// Canonical content hash: same data, same bytes, same hash.
    pub fn compute_content_hash(&self) -> u64 {
        let mut bytes = Vec::new();
        self.schema.encode(&mut bytes);
        bytes.extend_from_slice(&(self.element_defs.len() as u32).to_le_bytes());
        for def in &self.element_defs {
            canon_element_def(def, &mut bytes);
        }
        bytes.extend_from_slice(&(self.tiles.len() as u32).to_le_bytes());
        for tile in &self.tiles {
            tile.encode(&mut bytes);
        }
        bytes.extend_from_slice(&(self.map_specs.len() as u32).to_le_bytes());
        for spec in &self.map_specs {
            spec.encode(&mut bytes);
        }
        bytes.extend_from_slice(&(self.map_presets.len() as u32).to_le_bytes());
        for preset in &self.map_presets {
            preset.key.encode(&mut bytes);
            preset.name_key.encode(&mut bytes);
            preset.map.encode(&mut bytes);
            preset.startup.encode(&mut bytes);
        }
        bytes.extend_from_slice(&(self.metrics.len() as u32).to_le_bytes());
        for metric in &self.metrics {
            metric.encode(&mut bytes);
        }
        self.port_metrics.encode(&mut bytes);
        self.system_metrics.encode(&mut bytes);
        bytes.extend_from_slice(&(self.units.len() as u32).to_le_bytes());
        for unit in &self.units {
            unit.encode(&mut bytes);
        }
        bytes.extend_from_slice(&(self.tags.len() as u32).to_le_bytes());
        for tag in &self.tags {
            tag.encode(&mut bytes);
        }
        bytes.extend_from_slice(&(self.tables.len() as u32).to_le_bytes());
        for table in &self.tables {
            table.encode(&mut bytes);
        }
        bytes.extend_from_slice(&(self.programs.len() as u32).to_le_bytes());
        for program in &self.programs {
            program.encode(&mut bytes);
        }
        self.rules.encode(&mut bytes);
        bytes.extend_from_slice(&(self.symbols.len() as u32).to_le_bytes());
        for symbol in &self.symbols {
            symbol.encode(&mut bytes);
        }
        bytes.extend_from_slice(&(self.hatches.len() as u32).to_le_bytes());
        for hatch in &self.hatches {
            hatch.encode(&mut bytes);
        }
        fnv1a(&bytes)
    }
}

/// FNV-1a 64-bit hash.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The renderer's view of the registry.
#[derive(Clone, Debug, PartialEq)]
pub struct RegistryView {
    /// Element definitions.
    pub element_defs: Vec<ElementDefView>,
    /// Tile types.
    pub tiles: Vec<Tile>,
    /// Map specifications.
    pub map_specs: Vec<MapSpec>,
    /// Scene presets.
    pub map_presets: Vec<MapPresetView>,
    /// Units.
    pub units: Vec<UnitDef>,
    /// Tags.
    pub tags: Vec<TagDef>,
    /// Data tables.
    pub tables: Vec<DataTable>,
    /// Metrics.
    pub metrics: Vec<Metric>,
    /// Per-port metrics.
    pub port_metrics: Vec<Id<Metric>>,
    /// System metrics.
    pub system_metrics: Vec<Id<Metric>>,
    /// Symbols.
    pub symbols: Vec<SymbolDef>,
    /// Rules.
    pub rules: RuleSet,
    /// Hatches.
    pub hatches: Vec<Hatch>,
}

wire_struct!(RegistryView {
    element_defs: Vec<ElementDefView>,
    tiles: Vec<Tile>,
    map_specs: Vec<MapSpec>,
    map_presets: Vec<MapPresetView>,
    units: Vec<UnitDef>,
    tags: Vec<TagDef>,
    tables: Vec<DataTable>,
    metrics: Vec<Metric>,
    port_metrics: Vec<Id<Metric>>,
    system_metrics: Vec<Id<Metric>>,
    symbols: Vec<SymbolDef>,
    rules: RuleSet,
    hatches: Vec<Hatch>,
});

// ---------------------------------------------------------------------------
// Canonical encoding of types that carry expressions (they are not wire types,
// but the content hash must cover them).
// ---------------------------------------------------------------------------

fn canon_expr(expr: &params::Expr, out: &mut Vec<u8>) {
    // Iterative pre-order walk: emit the tag, then push children in reverse so
    // they are visited left to right. No recursion.
    let mut stack: Vec<&params::Expr> = vec![expr];
    while let Some(node) = stack.pop() {
        match node {
            params::Expr::Lit(v) => {
                out.push(0);
                v.encode(out);
            }
            params::Expr::Int(v) => {
                out.push(1);
                v.encode(out);
            }
            params::Expr::Bool(v) => {
                out.push(2);
                v.encode(out);
            }
            params::Expr::Param(id) => {
                out.push(3);
                id.encode(out);
            }
            params::Expr::State(id) => {
                out.push(4);
                id.encode(out);
            }
            params::Expr::Dim(id) => {
                out.push(5);
                id.encode(out);
            }
            params::Expr::Global(g) => {
                out.push(6);
                g.encode(out);
            }
            params::Expr::Add(a, b) => {
                out.push(7);
                stack.push(b);
                stack.push(a);
            }
            params::Expr::Sub(a, b) => {
                out.push(8);
                stack.push(b);
                stack.push(a);
            }
            params::Expr::Mul(a, b) => {
                out.push(9);
                stack.push(b);
                stack.push(a);
            }
            params::Expr::Div(a, b) => {
                out.push(10);
                stack.push(b);
                stack.push(a);
            }
            params::Expr::Min(a, b) => {
                out.push(11);
                stack.push(b);
                stack.push(a);
            }
            params::Expr::Max(a, b) => {
                out.push(12);
                stack.push(b);
                stack.push(a);
            }
            params::Expr::Neg(a) => {
                out.push(13);
                stack.push(a);
            }
            params::Expr::Cmp(op, a, b) => {
                out.push(14);
                op.encode(out);
                stack.push(b);
                stack.push(a);
            }
            params::Expr::And(a, b) => {
                out.push(15);
                stack.push(b);
                stack.push(a);
            }
            params::Expr::Or(a, b) => {
                out.push(16);
                stack.push(b);
                stack.push(a);
            }
            params::Expr::Not(a) => {
                out.push(17);
                stack.push(a);
            }
            params::Expr::Select(cond, a, b) => {
                out.push(18);
                stack.push(b);
                stack.push(a);
                stack.push(cond);
            }
            params::Expr::Table { table, row, col } => {
                out.push(19);
                table.encode(out);
                col.encode(out);
                stack.push(row);
            }
        }
    }
}

fn canon_mat(spec: &MatSpec, out: &mut Vec<u8>) {
    match spec {
        MatSpec::Explicit(items) => {
            out.push(0);
            for item in items {
                canon_expr(item, out);
            }
        }
        MatSpec::Symmetric(items) => {
            out.push(1);
            for item in items {
                canon_expr(item, out);
            }
        }
    }
}

fn canon_prim(prim: &PrimDef, out: &mut Vec<u8>) {
    match prim {
        PrimDef::Resistor { r, a, b } => {
            out.push(0);
            canon_expr(r, out);
            a.encode(out);
            b.encode(out);
        }
        PrimDef::Capacitor { c, a, b } => {
            out.push(1);
            canon_expr(c, out);
            a.encode(out);
            b.encode(out);
        }
        PrimDef::ResistorNetwork { r, ports } => {
            out.push(2);
            canon_mat(r, out);
            ports.encode(out);
        }
        PrimDef::CapacitorNetwork { c, ports } => {
            out.push(3);
            canon_mat(c, out);
            ports.encode(out);
        }
        PrimDef::MutualNetwork { r, l0, l0_mat, ports } => {
            out.push(4);
            for item in r {
                canon_expr(item, out);
            }
            canon_expr(l0, out);
            canon_mat(l0_mat, out);
            ports.encode(out);
        }
        PrimDef::Source {
            form,
            dc,
            ac,
            a,
            b,
        } => {
            out.push(5);
            out.push(u8::from(*form == SourceForm::Current));
            encode_waveform(dc, out);
            encode_waveform(ac, out);
            a.encode(out);
            b.encode(out);
        }
        PrimDef::Generator {
            n,
            phi,
            pm,
            p,
            j,
            d,
            kg,
            t_max,
            freq_w,
            ports,
        } => {
            out.push(6);
            n.encode(out);
            for item in [phi, pm, p, j, d, kg, t_max, freq_w] {
                canon_expr(item, out);
            }
            ports.encode(out);
        }
        PrimDef::Vsc {
            n,
            beta,
            k_i,
            tau_i,
            p_max,
            i_max,
            p_loss,
            u_dc_ref,
            q_ref,
            k_aw,
            ports,
        } => {
            out.push(7);
            n.encode(out);
            for item in [beta, k_i, tau_i, p_max, i_max, p_loss, u_dc_ref, q_ref, k_aw] {
                canon_expr(item, out);
            }
            ports.encode(out);
        }
        PrimDef::Lcc {
            n,
            n_bridges,
            alpha_min,
            alpha_max,
            i_max,
            p_loss,
            gamma_ref,
            i_d_ref,
            k_r,
            beta_r,
            k_aw,
            inverter,
            ports,
        } => {
            out.push(8);
            n.encode(out);
            for item in [
                n_bridges,
                alpha_min,
                alpha_max,
                i_max,
                p_loss,
                gamma_ref,
                i_d_ref,
                k_r,
                beta_r,
                k_aw,
            ] {
                canon_expr(item, out);
            }
            out.push(u8::from(*inverter));
            ports.encode(out);
        }
    }
}

fn encode_waveform(wave: &Option<Waveform>, out: &mut Vec<u8>) {
    match wave {
        None => out.push(0),
        Some(Waveform::Const(v)) => {
            out.push(1);
            v.encode(out);
        }
        Some(Waveform::Sine { amp, freq, phase }) => {
            out.push(2);
            amp.encode(out);
            freq.encode(out);
            phase.encode(out);
        }
        Some(Waveform::Step { t0, before, after }) => {
            out.push(3);
            t0.encode(out);
            before.encode(out);
            after.encode(out);
        }
        Some(Waveform::Pwl(points)) => {
            out.push(4);
            points.encode(out);
        }
        Some(Waveform::Complex(real, imag)) => {
            out.push(5);
            encode_waveform(&Some((**real).clone()), out);
            encode_waveform(&Some((**imag).clone()), out);
        }
    }
}

fn canon_element_def(def: &ElementDef, out: &mut Vec<u8>) {
    def.key.encode(out);
    def.role.encode(out);
    def.name_key.encode(out);
    def.tags.encode(out);
    for preset in &def.presets {
        preset.encode(out);
    }
    for dim in &def.dims {
        dim.encode(out);
    }
    for param in &def.params {
        param.encode(out);
    }
    for state in &def.states {
        state.encode(out);
    }
    for prim in &def.build.prims {
        canon_prim(prim, out);
    }
    for net in &def.build.nets {
        match net {
            NetDef::Internal { conns } => {
                out.push(0);
                for conn in conns {
                    conn.encode(out);
                }
            }
            NetDef::WorldGround => out.push(1),
            NetDef::Earth => out.push(2),
        }
    }
    for bind in &def.build.port_binds {
        bind.encode(out);
    }
    for behavior in &def.behaviors {
        match behavior {
            element_def::Behavior::Injection { prim, p, q } => {
                out.push(0);
                prim.encode(out);
                canon_expr(p, out);
                canon_expr(q, out);
            }
        }
    }
    for port in &def.ports {
        port.encode(out);
    }
    def.taps.encode(out);
    for route in &def.route_ports {
        route.key.encode(out);
        route.name_key.encode(out);
        route.circuit.encode(out);
        route.phase.encode(out);
        canon_expr(&route.pos_x, out);
        canon_expr(&route.pos_y, out);
        canon_expr(&route.height, out);
    }
    def.metrics.encode(out);
    def.conductor_table.encode(out);
    def.visuals.symbol.encode(out);
    def.visuals.map.encode(out);
    def.visuals.ports.encode(out);
    for mark in &def.visuals.map_ports {
        canon_expr(&mark.x, out);
        canon_expr(&mark.y, out);
        canon_expr(&mark.z, out);
    }
    def.visuals.size.encode(out);
    def.visuals.audio.encode(out);
    def.place.encode(out);
    for anim in &def.anim {
        anim.encode(out);
    }
}

/// A mutable registry builder.
///
/// The builder assigns dense ids in insertion order and sorts by stable key when
/// [`RegistryBuilder::build`] is called, remapping every reference. It performs
/// no semantic validation: `Game` validates the registry it receives, so the
/// integration-test fixtures can build deliberately invalid registries with the
/// same builder.
#[derive(Clone, Debug)]
pub struct RegistryBuilder {
    tags: Vec<TagDef>,
    units: Vec<UnitDef>,
    tables: Vec<DataTable>,
    programs: Vec<ExprProgram>,
    symbols: Vec<SymbolDef>,
    metrics: Vec<Metric>,
    element_defs: Vec<ElementDef>,
    tiles: Vec<Tile>,
    map_specs: Vec<MapSpec>,
    map_presets: Vec<MapPreset>,
    hatches: Vec<Hatch>,
    port_metrics: Vec<Id<Metric>>,
    system_metrics: Vec<Id<Metric>>,
    rules: RuleSet,
    schema: u16,
}

impl RegistryBuilder {
    /// A builder whose tag ids are already fixed: `tags` are sorted by key and
    /// deduplicated, so tag bitsets are final from the start.
    pub fn new(tags: &[&str]) -> RegistryBuilder {
        let mut keys: Vec<String> = tags.iter().map(|t| (*t).to_owned()).collect();
        keys.sort();
        keys.dedup();
        RegistryBuilder {
            tags: keys
                .into_iter()
                .map(|key| TagDef {
                    name_key: L10nKey::new(&format!("tag.{}", key)),
                    key: Key(key),
                })
                .collect(),
            units: Vec::new(),
            tables: Vec::new(),
            programs: Vec::new(),
            symbols: Vec::new(),
            metrics: Vec::new(),
            element_defs: Vec::new(),
            tiles: Vec::new(),
            map_specs: Vec::new(),
            map_presets: Vec::new(),
            hatches: Vec::new(),
            port_metrics: Vec::new(),
            system_metrics: Vec::new(),
            rules: RuleSet::default(),
            schema: SCHEMA,
        }
    }

    /// An empty builder with no tags.
    pub fn empty() -> RegistryBuilder {
        RegistryBuilder::new(&[])
    }

    /// Sets the schema version (fixtures only).
    pub fn set_schema(&mut self, schema: u16) {
        self.schema = schema;
    }

    /// Tag id by key.
    pub fn tag(&self, key: &str) -> Option<Id<TagDef>> {
        self.tags
            .iter()
            .position(|t| t.key.as_str() == key)
            .map(|i| Id::new(i as u32))
    }

    /// Builds a tag set; unknown keys are ignored (validation reports them).
    pub fn tags(&self, keys: &[&str]) -> TagSet {
        let mut set = TagSet::new();
        for key in keys {
            if let Some(id) = self.tag(key) {
                set.insert(id);
            }
        }
        set
    }

    /// Pushes a unit.
    pub fn push_unit(&mut self, unit: UnitDef) -> Id<UnitDef> {
        let id = Id::new(self.units.len() as u32);
        self.units.push(unit);
        id
    }

    /// Pushes a data table.
    pub fn push_table(&mut self, table: DataTable) -> u16 {
        let id = self.tables.len() as u16;
        self.tables.push(table);
        id
    }

    /// Pushes a program.
    pub fn push_program(&mut self, program: ExprProgram) -> Id<ExprProgram> {
        let id = Id::new(self.programs.len() as u32);
        self.programs.push(program);
        id
    }

    /// Pushes a hatch pattern.
    pub fn push_hatch(&mut self, hatch: Hatch) -> Id<Hatch> {
        let id = Id::new(self.hatches.len() as u32);
        self.hatches.push(hatch);
        id
    }

    /// Pushes a symbol.
    pub fn push_symbol(&mut self, symbol: SymbolDef) -> Id<SymbolDef> {
        let id = Id::new(self.symbols.len() as u32);
        self.symbols.push(symbol);
        id
    }

    /// Pushes a metric.
    pub fn push_metric(&mut self, metric: Metric) -> Id<Metric> {
        let id = Id::new(self.metrics.len() as u32);
        self.metrics.push(metric);
        id
    }

    /// Pushes an element definition.
    pub fn push_element_def(&mut self, def: ElementDef) -> Id<ElementDef> {
        let id = Id::new(self.element_defs.len() as u32);
        self.element_defs.push(def);
        id
    }

    /// Pushes a tile type.
    pub fn push_tile(&mut self, tile: Tile) -> Id<Tile> {
        let id = Id::new(self.tiles.len() as u32);
        self.tiles.push(tile);
        id
    }

    /// Pushes a map specification.
    pub fn push_map_spec(&mut self, spec: MapSpec) -> Id<MapSpec> {
        let id = Id::new(self.map_specs.len() as u32);
        self.map_specs.push(spec);
        id
    }

    /// Pushes a scene preset.
    pub fn push_map_preset(&mut self, preset: MapPreset) -> Id<MapPreset> {
        let id = Id::new(self.map_presets.len() as u32);
        self.map_presets.push(preset);
        id
    }

    /// Sets the generic per-port metrics.
    pub fn set_port_metrics(&mut self, metrics: Vec<Id<Metric>>) {
        self.port_metrics = metrics;
    }

    /// Sets the system metrics.
    pub fn set_system_metrics(&mut self, metrics: Vec<Id<Metric>>) {
        self.system_metrics = metrics;
    }

    /// Sets the rules.
    pub fn set_rules(&mut self, rules: RuleSet) {
        self.rules = rules;
    }

    /// Access to the rules while building.
    pub fn rules_mut(&mut self) -> &mut RuleSet {
        &mut self.rules
    }

    /// Access to the metrics while building.
    pub fn metrics_mut(&mut self) -> &mut Vec<Metric> {
        &mut self.metrics
    }

    /// Access to the tags.
    pub fn tag_defs(&self) -> &[TagDef] {
        &self.tags
    }

    /// Finalises the registry: sorts by stable key, remaps references and
    /// computes the content hash.
    pub fn build(self) -> Registry {
        let mut registry = Registry {
            schema: self.schema,
            content: 0,
            element_defs: self.element_defs,
            by_key: BTreeMap::new(),
            tiles: self.tiles,
            map_specs: self.map_specs,
            map_presets: self.map_presets,
            metrics: self.metrics,
            port_metrics: self.port_metrics,
            system_metrics: self.system_metrics,
            units: self.units,
            tags: self.tags,
            tables: self.tables,
            programs: self.programs,
            rules: self.rules,
            symbols: self.symbols,
            hatches: self.hatches,
        };
        let unit_map = sort_by_key(&mut registry.units, |u| &u.key);
        let tile_map = sort_by_key(&mut registry.tiles, |t| &t.key);
        let metric_map = sort_by_key(&mut registry.metrics, |m| &m.key);
        let symbol_order: Vec<usize> = {
            let mut order: Vec<usize> = (0..registry.symbols.len()).collect();
            order.sort_by(|a, b| registry.symbols[*a].owner.cmp(&registry.symbols[*b].owner));
            order
        };
        let symbol_map = apply_order(&mut registry.symbols, &symbol_order);
        let spec_map = sort_by_key(&mut registry.map_specs, |s| &s.key);
        sort_by_key(&mut registry.map_presets, |p| &p.key);
        let def_map = sort_by_key(&mut registry.element_defs, |d| &d.key);

        registry.by_key = registry
            .element_defs
            .iter()
            .enumerate()
            .map(|(i, def)| (def.key.clone(), Id::new(i as u32)))
            .collect();

        // Remap element definition references.
        for def in &mut registry.element_defs {
            for metric in &mut def.metrics {
                if let Some(new) = metric_map.get(metric.index() as usize) {
                    *metric = Id::new(*new as u32);
                }
            }
            for param in &mut def.params {
                if let Some(unit) = param.unit.as_mut() {
                    if let Some(new) = unit_map.get(unit.index() as usize) {
                        *unit = Id::new(*new as u32);
                    }
                }
            }
            if let Some(new) = symbol_map.get(def.visuals.symbol.index() as usize) {
                def.visuals.symbol = Id::new(*new as u32);
            }
            remap_predicate_tiles(&mut def.place.predicate, &tile_map);
            if let Some(map) = def.visuals.map.as_mut() {
                for prim in &mut map.extras {
                    if let symbol::MapPrim::Billboard { symbol, .. } = prim {
                        if let Some(new) = symbol_map.get(symbol.index() as usize) {
                            *symbol = Id::new(*new as u32);
                        }
                    }
                }
            }
        }

        // Remap tile references in map specs.
        for spec in &mut registry.map_specs {
            match &mut spec.generator {
                TileGenerator::Uniform(tile) => {
                    if let Some(new) = tile_map.get(tile.index() as usize) {
                        *tile = Id::new(*new as u32);
                    }
                }
                TileGenerator::Seed(_) => {}
            }
            for layer in &mut spec.layers {
                if let LayerDef::Distance { tile, .. } = layer {
                    if let Some(new) = tile_map.get(tile.index() as usize) {
                        *tile = Id::new(*new as u32);
                    }
                }
            }
            for rule in &mut spec.tiles {
                if let Some(new) = tile_map.get(rule.tile.index() as usize) {
                    rule.tile = Id::new(*new as u32);
                }
                remap_predicate_tiles(&mut rule.when, &tile_map);
            }
            if let Some(fallback) = spec.fallback.as_mut() {
                if let Some(new) = tile_map.get(fallback.index() as usize) {
                    *fallback = Id::new(*new as u32);
                }
            }
        }

        // Remap metric and unit references inside metrics.
        for metric in &mut registry.metrics {
            if let Some(new) = unit_map.get(metric.unit.index() as usize) {
                metric.unit = Id::new(*new as u32);
            }
            metric::remap_sources(&mut metric.source, &metric_map);
        }
        for id in &mut registry.port_metrics {
            if let Some(new) = metric_map.get(id.index() as usize) {
                *id = Id::new(*new as u32);
            }
        }
        for id in &mut registry.system_metrics {
            if let Some(new) = metric_map.get(id.index() as usize) {
                *id = Id::new(*new as u32);
            }
        }
        for rule in &mut registry.rules.alarms {
            for arg in &mut rule.args {
                if let Some(new) = metric_map.get(arg.index() as usize) {
                    *arg = Id::new(*new as u32);
                }
            }
        }
        for stat in &mut registry.rules.stats {
            if let Some(new) = metric_map.get(stat.metric.index() as usize) {
                stat.metric = Id::new(*new as u32);
            }
        }
        for objective in &mut registry.rules.objectives {
            for arg in &mut objective.args {
                if let Some(new) = metric_map.get(arg.index() as usize) {
                    *arg = Id::new(*new as u32);
                }
            }
        }

        // Remap preset references and their startup scenes.
        for preset in &mut registry.map_presets {
            if let Some(new) = spec_map.get(preset.map.index() as usize) {
                preset.map = Id::new(*new as u32);
            }
            for rule in &mut preset.startup.rules {
                if let Some(new) = def_map.get(rule.def.index() as usize) {
                    rule.def = Id::new(*new as u32);
                }
                remap_predicate_tiles(&mut rule.when, &tile_map);
            }
            for op in &mut preset.startup.fixture {
                match op {
                    SceneOp::Place(obj) => {
                        if let Some(new) = def_map.get(obj.def.index() as usize) {
                            obj.def = Id::new(*new as u32);
                        }
                    }
                    SceneOp::Connect(connect) => {
                        if let Some(new) = def_map.get(connect.line.index() as usize) {
                            connect.line = Id::new(*new as u32);
                        }
                    }
                }
            }
        }

        registry.content = registry.compute_content_hash();
        registry
    }
}

fn sort_by_key<T, F>(items: &mut Vec<T>, key: F) -> Vec<usize>
where
    F: Fn(&T) -> &Key,
{
    let order: Vec<usize> = {
        let mut order: Vec<usize> = (0..items.len()).collect();
        order.sort_by(|a, b| key(&items[*a]).cmp(key(&items[*b])));
        order
    };
    apply_order(items, &order)
}

fn apply_order<T>(items: &mut Vec<T>, order: &[usize]) -> Vec<usize> {
    let old = std::mem::take(items);
    let mut taken: Vec<Option<T>> = old.into_iter().map(Some).collect();
    let mut mapping = vec![0usize; order.len()];
    for (new_index, old_index) in order.iter().enumerate() {
        mapping[*old_index] = new_index;
        let value = taken[*old_index].take();
        debug_assert!(value.is_some(), "sort order must be a permutation");
        if let Some(value) = value {
            items.push(value);
        }
    }
    // Any items not covered by `order` (should not happen) keep their relative
    // order at the end; the debug assertion above catches programmer errors.
    for slot in taken {
        if let Some(value) = slot {
            items.push(value);
        }
    }
    mapping
}

fn remap_predicate_tiles(predicate: &mut element_def::Predicate, mapping: &[usize]) {
    match predicate {
        element_def::Predicate::NearTile { tile, .. } => {
            if let Some(new) = mapping.get(tile.index() as usize) {
                *tile = Id::new(*new as u32);
            }
        }
        element_def::Predicate::TileHasTag { tile, .. } => {
            if let Some(new) = mapping.get(tile.index() as usize) {
                *tile = Id::new(*new as u32);
            }
        }
        element_def::Predicate::All(items) | element_def::Predicate::Any(items) => {
            for item in items {
                remap_predicate_tiles(item, mapping);
            }
        }
        element_def::Predicate::Not(inner) => remap_predicate_tiles(inner, mapping),
        _ => {}
    }
}

/// Re-exports for content authors.
pub mod prelude {
    pub use super::element_def::{
        Behavior, BuildSpec, CmpKind, ElementDef, MatSpec, NetDef, PlaceRules, PortBind, PortDef,
        Predicate, PrimDef, PrimTerm, Role, RoutePortDef, SourceForm, Waveform,
    };
    pub use super::expr::{CmpOp, ExprProgram, GlobalId, Instr, LimitKind};
    pub use super::geometry::{
        ConductorType, DiagramPos, End, GeoPos, GeoPos3, GroupId, TileCell, TileRect,
    };
    pub use super::metric::{
        ElementDefNetRef, ElementDefPartRef, Metric, MetricSource, SystemQty, TagFilter, VoltageQty,
    };
    pub use super::params::{
        DimDef, Dims, Expr, ParamDef, ParamSet, ParamType, ParamValue, Preset, StateSet,
        StateSlotDef, StateType, StateValue,
    };
    pub use super::rule::{
        AggOp, AlarmLevel, AlarmRule, AlarmSubject, GroupBy, ObjectiveRule, RuleSet, StatRule,
        Thresholds, VoltageLimit,
    };
    pub use super::symbol::{
        AnimKind, AnimRule, AudioKey, Cap, Dash, Hatch, Join, MapPortMark, MapPrim, MapShape, Paint,
        PortMark, Pt, Rect, Rgba, Shape, SymbolDef, SymbolVariant, ThemeSlot, Transform2D,
        VariantCond, Visuals,
    };
    pub use super::tile::{
        CombineOp, DiagramGrid, LayerDef, MapPreset, MapSpec, SceneConnect, SceneEndpoint,
        SceneLocalId, SceneObject, SceneOp, SceneRoute, SceneRule, StartupScene,
        SurfaceAppearance, Tile, TileGenerator, TilePlace, TileRule,
    };
    pub use super::{Key, L10nKey, Registry, RegistryBuilder, TagDef, TagSet, UnitDef};
    pub use ccineud_util::Id;
}
