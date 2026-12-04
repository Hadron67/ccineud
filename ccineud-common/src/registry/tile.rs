//! Tile types, map specifications and scene presets.

use crate::codec::{Decode, DecodeError, DecodeErrorKind, Encode, Reader};
use crate::registry::element_def::{CmpKind, Predicate};
use crate::registry::geometry::{ChunkKey, DiagramPos, GeoPos, GroupId, TileRect};
use crate::registry::params::{Dims, ParamSet, StateSet};
use crate::registry::symbol::{Paint, ThemeSlot};
use crate::registry::{Key, L10nKey, TagSet};
use crate::wire_struct;
use ccineud_util::Id;

/// How a tile surface is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceAppearance {
    /// Base color or paint.
    pub base: Paint,
    /// Optional hatch pattern.
    pub hatch: Option<Id<super::symbol::Hatch>>,
    /// Pattern scale.
    pub scale: f32,
}

wire_struct!(SurfaceAppearance {
    base: Paint,
    hatch: Option<Id<super::symbol::Hatch>>,
    scale: f32,
});

/// The placement gate of one tile type.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TilePlace {
    /// `None` = unrestricted; `Some(empty)` = nothing may be placed;
    /// `Some(non-empty)` = at least one tag must match.
    pub allow: Option<TagSet>,
    /// Placement is denied when any tag matches; takes priority over `allow`.
    pub deny: TagSet,
}

wire_struct!(TilePlace {
    allow: Option<TagSet>,
    deny: TagSet,
});

/// A tile type: surface, attribute tags and placement gate.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    /// Stable key.
    pub key: Key,
    /// Appearance.
    pub appearance: SurfaceAppearance,
    /// Attribute tags used by generation rules and placement predicates.
    pub tags: TagSet,
    /// Placement gate.
    pub place: TilePlace,
}

wire_struct!(Tile {
    key: Key,
    appearance: SurfaceAppearance,
    tags: TagSet,
    place: TilePlace,
});

impl Tile {
    /// A plain tile with a solid color and no placement restriction.
    pub fn solid(key: &str, color: crate::registry::symbol::Rgba) -> Tile {
        Tile {
            key: Key::new(key),
            appearance: SurfaceAppearance {
                base: Paint::Solid(color),
                hatch: None,
                scale: 1.0,
            },
            tags: TagSet::new(),
            place: TilePlace::default(),
        }
    }

    /// A themed tile (theme slots are resolved by the renderer).
    pub fn themed(key: &str, slot: ThemeSlot) -> Tile {
        Tile {
            key: Key::new(key),
            appearance: SurfaceAppearance {
                base: Paint::Theme(slot),
                hatch: None,
                scale: 1.0,
            },
            tags: TagSet::new(),
            place: TilePlace::default(),
        }
    }
}

/// A terrain layer: a pure function of world position and the seed.
#[derive(Clone, Debug, PartialEq)]
pub enum LayerDef {
    /// A constant value.
    Constant(f32),
    /// A per-cell hash value in `[0, 1)`.
    Hash {
        /// Salt.
        salt: u16,
        /// Scale applied to the value.
        scale: f32,
    },
    /// Fractal value noise.
    ValueNoise {
        /// Salt.
        salt: u16,
        /// Feature size in tiles.
        scale: f32,
        /// Octave count.
        octaves: u8,
        /// Amplitude gain per octave.
        gain: f32,
        /// Frequency multiplier per octave.
        lacunarity: f32,
    },
    /// Ridged noise derived from another layer.
    Ridge {
        /// Source layer.
        source: Id<LayerDef>,
        /// Sharpness.
        sharpness: f32,
    },
    /// A binary operation on two layers.
    Combine {
        /// Operation.
        op: CombineOp,
        /// First operand.
        a: Id<LayerDef>,
        /// Second operand.
        b: Id<LayerDef>,
        /// Blend factor (only for `Blend`) or selection threshold.
        k: f32,
    },
    /// Slope magnitude of a height layer.
    Slope {
        /// Height layer.
        height: Id<LayerDef>,
    },
    /// Distance to the nearest tile of the given type, normalized.
    Distance {
        /// Tile type.
        tile: Id<Tile>,
        /// Radius in tiles.
        radius: u16,
    },
}

/// Binary operations of [`LayerDef::Combine`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CombineOp {
    /// Addition.
    Add,
    /// Multiplication.
    Mul,
    /// Minimum.
    Min,
    /// Maximum.
    Max,
    /// Linear blend by `k`.
    Blend,
    /// Selects `a` when the mask `b` is positive.
    Select,
}

impl Encode for CombineOp {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            CombineOp::Add => 0,
            CombineOp::Mul => 1,
            CombineOp::Min => 2,
            CombineOp::Max => 3,
            CombineOp::Blend => 4,
            CombineOp::Select => 5,
        });
    }
}

impl Decode for CombineOp {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => CombineOp::Add,
            1 => CombineOp::Mul,
            2 => CombineOp::Min,
            3 => CombineOp::Max,
            4 => CombineOp::Blend,
            5 => CombineOp::Select,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

impl Encode for LayerDef {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            LayerDef::Constant(v) => {
                out.push(0);
                v.encode(out);
            }
            LayerDef::Hash { salt, scale } => {
                out.push(1);
                salt.encode(out);
                scale.encode(out);
            }
            LayerDef::ValueNoise {
                salt,
                scale,
                octaves,
                gain,
                lacunarity,
            } => {
                out.push(2);
                salt.encode(out);
                scale.encode(out);
                octaves.encode(out);
                gain.encode(out);
                lacunarity.encode(out);
            }
            LayerDef::Ridge { source, sharpness } => {
                out.push(3);
                source.encode(out);
                sharpness.encode(out);
            }
            LayerDef::Combine { op, a, b, k } => {
                out.push(4);
                op.encode(out);
                a.encode(out);
                b.encode(out);
                k.encode(out);
            }
            LayerDef::Slope { height } => {
                out.push(5);
                height.encode(out);
            }
            LayerDef::Distance { tile, radius } => {
                out.push(6);
                tile.encode(out);
                radius.encode(out);
            }
        }
    }
}

impl Decode for LayerDef {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => LayerDef::Constant(f32::decode(r)?),
            1 => LayerDef::Hash {
                salt: u16::decode(r)?,
                scale: f32::decode(r)?,
            },
            2 => LayerDef::ValueNoise {
                salt: u16::decode(r)?,
                scale: f32::decode(r)?,
                octaves: u8::decode(r)?,
                gain: f32::decode(r)?,
                lacunarity: f32::decode(r)?,
            },
            3 => LayerDef::Ridge {
                source: Id::<LayerDef>::decode(r)?,
                sharpness: f32::decode(r)?,
            },
            4 => LayerDef::Combine {
                op: CombineOp::decode(r)?,
                a: Id::<LayerDef>::decode(r)?,
                b: Id::<LayerDef>::decode(r)?,
                k: f32::decode(r)?,
            },
            5 => LayerDef::Slope {
                height: Id::<LayerDef>::decode(r)?,
            },
            6 => LayerDef::Distance {
                tile: Id::<Tile>::decode(r)?,
                radius: u16::decode(r)?,
            },
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// How a map is generated.
#[derive(Clone, Debug, PartialEq)]
pub enum TileGenerator {
    /// The whole map is a single tile type.
    Uniform(Id<Tile>),
    /// Seeded generation from the layers and tile rules.
    Seed(u64),
}

impl Encode for TileGenerator {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            TileGenerator::Uniform(tile) => {
                out.push(0);
                tile.encode(out);
            }
            TileGenerator::Seed(seed) => {
                out.push(1);
                seed.encode(out);
            }
        }
    }
}

impl Decode for TileGenerator {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => TileGenerator::Uniform(Id::<Tile>::decode(r)?),
            1 => TileGenerator::Seed(u64::decode(r)?),
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// An ordered tile rule: the first matching rule wins.
#[derive(Clone, Debug, PartialEq)]
pub struct TileRule {
    /// Condition.
    pub when: Predicate,
    /// Tile type.
    pub tile: Id<Tile>,
}

wire_struct!(TileRule { when: Predicate, tile: Id<Tile> });

/// Terrain specification.
#[derive(Clone, Debug, PartialEq)]
pub struct MapSpec {
    /// Stable key.
    pub key: Key,
    /// Generator.
    pub generator: TileGenerator,
    /// Layers, in dependency order.
    pub layers: Vec<LayerDef>,
    /// Elevation layer.
    pub elevation: Option<Id<LayerDef>>,
    /// Tile rules, first match wins.
    pub tiles: Vec<TileRule>,
    /// Fallback tile type.
    pub fallback: Option<Id<Tile>>,
}

wire_struct!(MapSpec {
    key: Key,
    generator: TileGenerator,
    layers: Vec<LayerDef>,
    elevation: Option<Id<LayerDef>>,
    tiles: Vec<TileRule>,
    fallback: Option<Id<Tile>>,
});

/// Grid along which a scene rule places diagram symbols.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagramGrid {
    /// Top-left position.
    pub origin: DiagramPos,
    /// Step between instances.
    pub step: DiagramPos,
    /// Column count.
    pub columns: u16,
    /// Rotation.
    pub rotation: u8,
}

wire_struct!(DiagramGrid {
    origin: DiagramPos,
    step: DiagramPos,
    columns: u16,
    rotation: u8,
});

/// A programmatic startup placement rule.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneRule {
    /// Condition over the candidate cell.
    pub when: Predicate,
    /// Element or prop definition.
    pub def: Id<super::element_def::ElementDef>,
    /// Preset index.
    pub preset: u16,
    /// Minimum spacing between instances, in tiles.
    pub spacing: u16,
    /// Density in `[0, 1]`.
    pub density: f32,
    /// Optional instance cap.
    pub max_count: Option<u32>,
    /// Whether 90° rotation is allowed.
    pub rotate: bool,
    /// Diagram grid; required for definitions with an electrical side.
    pub diagram: Option<DiagramGrid>,
}

wire_struct!(SceneRule {
    when: Predicate,
    def: Id<super::element_def::ElementDef>,
    preset: u16,
    spacing: u16,
    density: f32,
    max_count: Option<u32>,
    rotate: bool,
    diagram: Option<DiagramGrid>,
});

/// Local object id inside an authored scene fixture.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SceneLocalId(pub u16);

impl Encode for SceneLocalId {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for SceneLocalId {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(SceneLocalId(u16::decode(r)?))
    }
}

/// One precisely authored scene object.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneObject {
    /// Local id.
    pub id: SceneLocalId,
    /// Element or prop definition.
    pub def: Id<super::element_def::ElementDef>,
    /// Preset index.
    pub preset: u16,
    /// Dimensions.
    pub dims: Dims,
    /// Parameters.
    pub params: ParamSet,
    /// States.
    pub states: StateSet,
    /// Map placement.
    pub map: (TileRect, u8),
    /// Diagram placement.
    pub diagram: Option<(DiagramPos, u8)>,
    /// Single-line grouping.
    pub group: Option<GroupId>,
}

wire_struct!(SceneObject {
    id: SceneLocalId,
    def: Id<super::element_def::ElementDef>,
    preset: u16,
    dims: Dims,
    params: ParamSet,
    states: StateSet,
    map: (TileRect, u8),
    diagram: Option<(DiagramPos, u8)>,
    group: Option<GroupId>,
});

/// One end of an authored connection.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneEndpoint {
    /// Local object id.
    pub obj: SceneLocalId,
    /// Port index.
    pub port: u16,
}

wire_struct!(SceneEndpoint { obj: SceneLocalId, port: u16 });

/// One route node of an authored connection.
#[derive(Clone, Debug, PartialEq)]
pub enum SceneRoute {
    /// A waypoint.
    Waypoint(GeoPos),
    /// A tower anchor.
    Tower {
        /// Local object id of the tower.
        obj: SceneLocalId,
        /// Anchor index.
        route_port: u16,
    },
}

impl Encode for SceneRoute {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            SceneRoute::Waypoint(pos) => {
                out.push(0);
                pos.encode(out);
            }
            SceneRoute::Tower { obj, route_port } => {
                out.push(1);
                obj.encode(out);
                route_port.encode(out);
            }
        }
    }
}

impl Decode for SceneRoute {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => SceneRoute::Waypoint(GeoPos::decode(r)?),
            1 => SceneRoute::Tower {
                obj: SceneLocalId::decode(r)?,
                route_port: u16::decode(r)?,
            },
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A precisely authored connection.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneConnect {
    /// First end.
    pub a: SceneEndpoint,
    /// Second end.
    pub b: SceneEndpoint,
    /// Line definition.
    pub line: Id<super::element_def::ElementDef>,
    /// Conductor type.
    pub conductor: super::geometry::ConductorType,
    /// Route.
    pub route: Vec<SceneRoute>,
    /// Advanced parameters.
    pub params: ParamSet,
}

wire_struct!(SceneConnect {
    a: SceneEndpoint,
    b: SceneEndpoint,
    line: Id<super::element_def::ElementDef>,
    conductor: super::geometry::ConductorType,
    route: Vec<SceneRoute>,
    params: ParamSet,
});

/// One authored scene operation.
#[derive(Clone, Debug, PartialEq)]
pub enum SceneOp {
    /// A precise object.
    Place(SceneObject),
    /// A precise connection.
    Connect(SceneConnect),
}

impl Encode for SceneOp {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            SceneOp::Place(obj) => {
                out.push(0);
                obj.encode(out);
            }
            SceneOp::Connect(connect) => {
                out.push(1);
                connect.encode(out);
            }
        }
    }
}

impl Decode for SceneOp {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => SceneOp::Place(SceneObject::decode(r)?),
            1 => SceneOp::Connect(SceneConnect::decode(r)?),
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// The finite startup region and the rules that populate it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StartupScene {
    /// Finite region in tiles; empty skips the programmatic scene.
    pub region: TileRect,
    /// Programmatic rules, in declaration order.
    pub rules: Vec<SceneRule>,
    /// Authored objects and connections.
    pub fixture: Vec<SceneOp>,
}

wire_struct!(StartupScene {
    region: TileRect,
    rules: Vec<SceneRule>,
    fixture: Vec<SceneOp>,
});

/// One complete starting scenario: terrain plus startup scene.
#[derive(Clone, Debug, PartialEq)]
pub struct MapPreset {
    /// Stable key.
    pub key: Key,
    /// Text key of the display name.
    pub name_key: L10nKey,
    /// Terrain specification.
    pub map: Id<MapSpec>,
    /// Startup scene.
    pub startup: StartupScene,
}

impl MapPreset {
    /// The wire-format subset used by `RegistryMeta`.
    pub fn view(&self) -> MapPresetView {
        MapPresetView {
            key: self.key.clone(),
            name_key: self.name_key.clone(),
            map: self.map,
        }
    }
}

/// The renderer's view of a scene preset: no startup scene.
#[derive(Clone, Debug, PartialEq)]
pub struct MapPresetView {
    /// Stable key.
    pub key: Key,
    /// Text key.
    pub name_key: L10nKey,
    /// Terrain specification.
    pub map: Id<MapSpec>,
}

wire_struct!(MapPresetView {
    key: Key,
    name_key: L10nKey,
    map: Id<MapSpec>,
});

/// Output of `mapgen::build_startup_scene`: apply places, then rule
/// placements, then connects.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StartupPlan {
    /// Authored objects.
    pub fixture_places: Vec<SceneObject>,
    /// Programmatic placements.
    pub rule_placements: Vec<ScenePlacement>,
    /// Authored connections.
    pub fixture_connects: Vec<SceneConnect>,
}

/// A programmatic placement emitted by a scene rule.
#[derive(Clone, Debug, PartialEq)]
pub struct ScenePlacement {
    /// Element or prop definition.
    pub def: Id<super::element_def::ElementDef>,
    /// Preset index.
    pub preset: u16,
    /// Dimensions.
    pub dims: Dims,
    /// Parameters.
    pub params: ParamSet,
    /// States.
    pub states: StateSet,
    /// Map placement.
    pub map: (TileRect, u8),
    /// Diagram placement.
    pub diagram: Option<(DiagramPos, u8)>,
}

/// One cell of an authored or rule placement, after the map position is known.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SceneCell {
    /// Tile x.
    pub x: i32,
    /// Tile y.
    pub y: i32,
}

/// Keeps `ChunkKey` referenced: scene generation iterates chunks.
#[allow(dead_code)]
fn _scene_chunk_import(_: ChunkKey) {}

/// Comparison helper imported for predicate visitors.
#[allow(dead_code)]
fn _cmp_import(_: CmpKind) {}
