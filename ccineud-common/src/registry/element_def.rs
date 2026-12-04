//! Element definitions: the registry data that describes one kind of element,
//! line or prop, plus the structural/electrical primitives it is built from.

use crate::codec::{Decode, DecodeError, DecodeErrorKind, Encode, Reader};
use crate::registry::params::{Dims, DimDef, Expr, ParamDef, ParamSet, Preset, StateSet, StateSlotDef};
use crate::registry::symbol::{AnimRule, PortMark, Visuals, VisualsView};
use crate::registry::tile::Tile;
use crate::registry::{Key, L10nKey, TagSet};
use crate::wire_struct;
use ccineud_util::Id;

/// Role of an element definition. The set is closed: it decides storage and
/// host semantics, never physics.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Role {
    /// A placed electrical, structural or load element.
    Element,
    /// A line definition; the engine fixes the electrical topology.
    Line,
    /// A pure map decoration.
    Prop,
}

impl Encode for Role {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            Role::Element => 0,
            Role::Line => 1,
            Role::Prop => 2,
        });
    }
}

impl Decode for Role {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => Role::Element,
            1 => Role::Line,
            2 => Role::Prop,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// An outward-facing connection point declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct PortDef {
    /// Text key of the port name.
    pub name_key: L10nKey,
}

wire_struct!(PortDef { name_key: L10nKey });

/// A structural node (network slot) of a build spec.
#[derive(Clone, Debug, PartialEq)]
pub enum NetDef {
    /// An ordinary internal network formed by primitive terminals.
    Internal {
        /// Terminals merged into this network.
        conns: Vec<PrimTerm>,
    },
    /// The one global grounding-network node.
    WorldGround,
    /// The one global earth (reference) node; only `grounding` definitions use it.
    Earth,
}

/// A primitive terminal reference.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PrimTerm {
    /// Primitive index inside the definition.
    pub prim: u16,
    /// Terminal index inside the primitive.
    pub terminal: u16,
}

wire_struct!(PrimTerm { prim: u16, terminal: u16 });

/// Binds an outward port to a network slot.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PortBind {
    /// Port index.
    pub port: u16,
    /// Network slot index.
    pub net: u16,
}

wire_struct!(PortBind { port: u16, net: u16 });

/// A dense matrix expression: explicit row-major or symmetric upper triangle.
#[derive(Clone, Debug, PartialEq)]
pub enum MatSpec {
    /// Row-major entries, `n * n` of them.
    Explicit(Vec<Expr>),
    /// Upper triangle including the diagonal, row by row.
    Symmetric(Vec<Expr>),
}

/// A closed waveform of an independent source.
#[derive(Clone, Debug, PartialEq)]
pub enum Waveform {
    /// Constant; on the AC channel this is the real part.
    Const(f64),
    /// Single tone.
    Sine {
        /// Amplitude.
        amp: f64,
        /// Frequency in hertz.
        freq: f64,
        /// Phase offset in radians.
        phase: f64,
    },
    /// Step at `t0`.
    Step {
        /// Switch time.
        t0: f64,
        /// Value before `t0`.
        before: f64,
        /// Value from `t0` on.
        after: f64,
    },
    /// Piecewise linear; times strictly increasing.
    Pwl(Vec<(f64, f64)>),
    /// Complex envelope: real and imaginary components.
    Complex(Box<Waveform>, Box<Waveform>),
}

/// Whether a source imposes a voltage or a current.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SourceForm {
    /// Ideal voltage source.
    Voltage,
    /// Ideal current source.
    Current,
}

/// One electrical primitive of an element definition.
///
/// The variant set mirrors `ccineud-core::ElementData`; the net indices refer
/// to [`BuildSpec::nets`].
#[derive(Clone, Debug, PartialEq)]
pub enum PrimDef {
    /// A resistor.
    Resistor {
        /// Resistance expression (ohm).
        r: Expr,
        /// First net.
        a: u16,
        /// Second net.
        b: u16,
    },
    /// A capacitor.
    Capacitor {
        /// Capacitance expression (farad).
        c: Expr,
        /// First net.
        a: u16,
        /// Second net.
        b: u16,
    },
    /// An `n`-port resistor network; the last terminal is the reference.
    ResistorNetwork {
        /// Resistance matrix.
        r: MatSpec,
        /// Nets in terminal order.
        ports: Vec<u16>,
    },
    /// An `n`-port capacitor network; the last terminal is the reference.
    CapacitorNetwork {
        /// Capacitance matrix.
        c: MatSpec,
        /// Nets in terminal order.
        ports: Vec<u16>,
    },
    /// A resistance–mutual network.
    MutualNetwork {
        /// Per-port series resistances (ohm).
        r: Vec<Expr>,
        /// Static inductance scale.
        l0: Expr,
        /// Inductance matrix (henry), scaled by `l0`.
        l0_mat: MatSpec,
        /// Port nets, input then return per port.
        ports: Vec<u16>,
    },
    /// An independent source.
    Source {
        /// Voltage or current.
        form: SourceForm,
        /// DC-channel waveform.
        dc: Option<Waveform>,
        /// AC-channel waveform.
        ac: Option<Waveform>,
        /// Positive net.
        a: u16,
        /// Negative net.
        b: u16,
    },
    /// A synchronous generator.
    Generator {
        /// Phase count dimension.
        n: Id<DimDef>,
        /// Flux amplitude.
        phi: Expr,
        /// Mechanical power order.
        pm: Expr,
        /// Pole pairs.
        p: Expr,
        /// Rotor inertia.
        j: Expr,
        /// Damping.
        d: Expr,
        /// Governor droop.
        kg: Expr,
        /// Maximum mechanical torque.
        t_max: Expr,
        /// Reference mechanical speed.
        freq_w: Expr,
        /// Stator nets, one per phase plus a neutral (last).
        ports: Vec<u16>,
    },
    /// A voltage-source converter.
    Vsc {
        /// Phase count dimension.
        n: Id<DimDef>,
        /// DC-voltage loop proportional gain.
        beta: Expr,
        /// DC-voltage loop integral gain.
        k_i: Expr,
        /// Power-filter time constant.
        tau_i: Expr,
        /// Active-power limit.
        p_max: Expr,
        /// Per-phase current limit.
        i_max: Expr,
        /// Converter losses.
        p_loss: Expr,
        /// DC-voltage reference.
        u_dc_ref: Expr,
        /// Reactive-power set point.
        q_ref: Expr,
        /// Anti-windup gain.
        k_aw: Expr,
        /// AC nets.
        ports: Vec<u16>,
    },
    /// A line-commutated converter.
    Lcc {
        /// Valve-side phase count dimension.
        n: Id<DimDef>,
        /// Number of series bridges.
        n_bridges: Expr,
        /// Minimum firing angle.
        alpha_min: Expr,
        /// Maximum firing angle.
        alpha_max: Expr,
        /// Per-phase AC current limit.
        i_max: Expr,
        /// Converter losses.
        p_loss: Expr,
        /// Extinction-angle reference.
        gamma_ref: Expr,
        /// DC current reference.
        i_d_ref: Expr,
        /// Rectifier current-loop integral gain.
        k_r: Expr,
        /// Rectifier current-loop proportional gain.
        beta_r: Expr,
        /// Anti-windup gain.
        k_aw: Expr,
        /// Whether this is the inverter side.
        inverter: bool,
        /// AC nets.
        ports: Vec<u16>,
    },
}

/// The primitive graph of an element definition.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuildSpec {
    /// Primitive instances; the index is the stable part number.
    pub prims: Vec<PrimDef>,
    /// Network slots.
    pub nets: Vec<NetDef>,
    /// Port bindings, one per fixed port.
    pub port_binds: Vec<PortBind>,
}

/// A closed state behavior; the first version only injects power.
#[derive(Clone, Debug, PartialEq)]
pub enum Behavior {
    /// Constant-power injection: active and reactive power expressions.
    Injection {
        /// Source primitive index.
        prim: u16,
        /// Active power (W).
        p: Expr,
        /// Reactive power (var).
        q: Expr,
    },
}

/// A part's kind, used by metrics and diagnostics.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PartKind {
    /// A resistor.
    Resistor,
    /// A capacitor.
    Capacitor,
    /// A resistor network.
    ResistorNetwork,
    /// A capacitor network.
    CapacitorNetwork,
    /// A mutual network.
    MutualNetwork,
    /// An independent source.
    Source,
    /// A generator.
    Generator,
    /// A VSC.
    Vsc,
    /// An LCC.
    Lcc,
}

impl Encode for PartKind {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(self.index());
    }
}

impl PartKind {
    /// Stable index.
    pub fn index(self) -> u8 {
        match self {
            PartKind::Resistor => 0,
            PartKind::Capacitor => 1,
            PartKind::ResistorNetwork => 2,
            PartKind::CapacitorNetwork => 3,
            PartKind::MutualNetwork => 4,
            PartKind::Source => 5,
            PartKind::Generator => 6,
            PartKind::Vsc => 7,
            PartKind::Lcc => 8,
        }
    }
}

impl Decode for PartKind {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => PartKind::Resistor,
            1 => PartKind::Capacitor,
            2 => PartKind::ResistorNetwork,
            3 => PartKind::CapacitorNetwork,
            4 => PartKind::MutualNetwork,
            5 => PartKind::Source,
            6 => PartKind::Generator,
            7 => PartKind::Vsc,
            8 => PartKind::Lcc,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Stable metadata of one primitive instance.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PartMeta {
    /// Primitive index.
    pub prim: u16,
    /// Sub-index for primitives that expand into several core elements.
    pub sub: u16,
    /// Kind of the expanded core element.
    pub kind: PartKind,
}

wire_struct!(PartMeta {
    prim: u16,
    sub: u16,
    kind: PartKind,
});

/// A structural anchor for an overhead line on a structure element.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutePortDef {
    /// Stable key inside the definition.
    pub key: Key,
    /// Text key of the anchor name.
    pub name_key: L10nKey,
    /// Circuit number used by auto-towering tools; not interpreted by the engine.
    pub circuit: u16,
    /// Phase number used by three-phase tools.
    pub phase: u8,
    /// Local x offset (meters, unrotated).
    pub pos_x: Expr,
    /// Local y offset (meters, unrotated).
    pub pos_y: Expr,
    /// Height above ground (meters).
    pub height: Expr,
}

/// The renderer's view of a route port: geometry expressions stripped.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutePortView {
    /// Stable key.
    pub key: Key,
    /// Text key.
    pub name_key: L10nKey,
    /// Circuit number.
    pub circuit: u16,
    /// Phase number.
    pub phase: u8,
}

wire_struct!(RoutePortView {
    key: Key,
    name_key: L10nKey,
    circuit: u16,
    phase: u8,
});

/// A placement predicate leaf.
#[derive(Clone, Debug, PartialEq)]
pub enum Predicate {
    /// Compares a layer value.
    LayerCmp {
        /// Layer.
        layer: Id<super::tile::LayerDef>,
        /// Comparison operator.
        op: CmpKind,
        /// Threshold.
        value: f32,
    },
    /// The current tile type carries the tag.
    CellHasTag(Id<super::TagDef>),
    /// Compares elevation.
    Elevation {
        /// Comparison operator.
        op: CmpKind,
        /// Threshold in meters.
        value: f32,
    },
    /// Compares slope.
    Slope {
        /// Comparison operator.
        op: CmpKind,
        /// Threshold in degrees.
        value: f32,
    },
    /// The footprint is free of elements and props.
    Free,
    /// Some tile of the given type is within `within` tiles.
    NearTile {
        /// Tile type.
        tile: Id<Tile>,
        /// Radius in tiles.
        within: u16,
    },
    /// Constant check: a tile type carries a tag.
    TileHasTag {
        /// Tile type.
        tile: Id<Tile>,
        /// Tag.
        tag: Id<super::TagDef>,
    },
    /// All children hold.
    All(Vec<Predicate>),
    /// Any child holds.
    Any(Vec<Predicate>),
    /// The child does not hold.
    Not(Box<Predicate>),
}

/// Comparison operator used by predicates and map rules.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CmpKind {
    /// Less than.
    Lt,
    /// Less than or equal.
    Le,
    /// Greater than.
    Gt,
    /// Greater than or equal.
    Ge,
}

impl Encode for CmpKind {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            CmpKind::Lt => 0,
            CmpKind::Le => 1,
            CmpKind::Gt => 2,
            CmpKind::Ge => 3,
        });
    }
}

impl Decode for CmpKind {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => CmpKind::Lt,
            1 => CmpKind::Le,
            2 => CmpKind::Gt,
            3 => CmpKind::Ge,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

impl Encode for Predicate {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Predicate::LayerCmp { layer, op, value } => {
                out.push(0);
                layer.encode(out);
                op.encode(out);
                value.encode(out);
            }
            Predicate::CellHasTag(tag) => {
                out.push(1);
                tag.encode(out);
            }
            Predicate::Elevation { op, value } => {
                out.push(2);
                op.encode(out);
                value.encode(out);
            }
            Predicate::Slope { op, value } => {
                out.push(3);
                op.encode(out);
                value.encode(out);
            }
            Predicate::Free => out.push(4),
            Predicate::NearTile { tile, within } => {
                out.push(5);
                tile.encode(out);
                within.encode(out);
            }
            Predicate::TileHasTag { tile, tag } => {
                out.push(6);
                tile.encode(out);
                tag.encode(out);
            }
            Predicate::All(items) => {
                out.push(7);
                items.encode(out);
            }
            Predicate::Any(items) => {
                out.push(8);
                items.encode(out);
            }
            Predicate::Not(inner) => {
                out.push(9);
                inner.encode(out);
            }
        }
    }
}

impl Decode for Predicate {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => Predicate::LayerCmp {
                layer: Id::<super::tile::LayerDef>::decode(r)?,
                op: CmpKind::decode(r)?,
                value: f32::decode(r)?,
            },
            1 => Predicate::CellHasTag(Id::<super::TagDef>::decode(r)?),
            2 => Predicate::Elevation {
                op: CmpKind::decode(r)?,
                value: f32::decode(r)?,
            },
            3 => Predicate::Slope {
                op: CmpKind::decode(r)?,
                value: f32::decode(r)?,
            },
            4 => Predicate::Free,
            5 => Predicate::NearTile {
                tile: Id::<Tile>::decode(r)?,
                within: u16::decode(r)?,
            },
            6 => Predicate::TileHasTag {
                tile: Id::<Tile>::decode(r)?,
                tag: Id::<super::TagDef>::decode(r)?,
            },
            7 => Predicate::All(Vec::<Predicate>::decode(r)?),
            8 => Predicate::Any(Vec::<Predicate>::decode(r)?),
            9 => Predicate::Not(Box::new(Predicate::decode(r)?)),
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Footprint, placement predicate and rotation policy.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceRules {
    /// Footprint in tiles (width, height).
    pub footprint: (u16, u16),
    /// Extra placement predicate.
    pub predicate: Predicate,
    /// Whether the element may be rotated.
    pub rotate: bool,
}

wire_struct!(PlaceRules {
    footprint: (u16, u16),
    predicate: Predicate,
    rotate: bool,
});

/// One kind of element, line or prop.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementDef {
    /// Stable key.
    pub key: Key,
    /// Role.
    pub role: Role,
    /// Text key of the display name.
    pub name_key: L10nKey,
    /// Content tags; also the input of the tile placement gate.
    pub tags: TagSet,
    /// Presets.
    pub presets: Vec<Preset>,
    /// Structural dimensions.
    pub dims: Vec<DimDef>,
    /// Build parameters.
    pub params: Vec<ParamDef>,
    /// Runtime state slots.
    pub states: Vec<StateSlotDef>,
    /// Primitive graph.
    pub build: BuildSpec,
    /// Closed behaviors.
    pub behaviors: Vec<Behavior>,
    /// Outward ports; the order is stable and shared by assembly, binding and
    /// the scene table.
    pub ports: Vec<PortDef>,
    /// Internal networks that accept taps.
    pub taps: Vec<u16>,
    /// Overhead line anchors (structure elements only).
    pub route_ports: Vec<RoutePortDef>,
    /// Display metrics declared by this definition.
    pub metrics: Vec<Id<super::metric::Metric>>,
    /// Lines needed by line roles: conductor data-table index.
    pub conductor_table: Option<u16>,
    /// Presentation.
    pub visuals: Visuals,
    /// Placement rules.
    pub place: PlaceRules,
    /// Animations.
    pub anim: Vec<AnimRule>,
}

impl ElementDef {
    /// Whether the definition is a structure element: no ports, taps or
    /// primitives, but at least one route port.
    pub fn is_structure(&self) -> bool {
        self.role == Role::Element
            && self.build.prims.is_empty()
            && self.ports.is_empty()
            && self.taps.is_empty()
    }

    /// Whether the definition has an electrical side.
    pub fn is_electrical(&self) -> bool {
        !self.build.prims.is_empty() || !self.ports.is_empty()
    }
}

/// The renderer's view of an element definition: no build spec, behaviors,
/// expressions or map port anchors.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementDefView {
    /// Stable key.
    pub key: Key,
    /// Role.
    pub role: Role,
    /// Text key of the display name.
    pub name_key: L10nKey,
    /// Tags.
    pub tags: TagSet,
    /// Presets.
    pub presets: Vec<Preset>,
    /// Dimension declarations.
    pub dims: Vec<DimDef>,
    /// Parameter schema.
    pub params: Vec<ParamDef>,
    /// State slots.
    pub states: Vec<StateSlotDef>,
    /// Ports.
    pub ports: Vec<PortDef>,
    /// Tap-capable networks.
    pub taps: Vec<u16>,
    /// Route ports.
    pub route_ports: Vec<RoutePortView>,
    /// Metrics.
    pub metrics: Vec<Id<super::metric::Metric>>,
    /// Presentation.
    pub visuals: VisualsView,
    /// Placement rules.
    pub place: PlaceRules,
    /// Animations.
    pub anim: Vec<AnimRule>,
}

wire_struct!(ElementDefView {
    key: Key,
    role: Role,
    name_key: L10nKey,
    tags: TagSet,
    presets: Vec<Preset>,
    dims: Vec<DimDef>,
    params: Vec<ParamDef>,
    states: Vec<StateSlotDef>,
    ports: Vec<PortDef>,
    taps: Vec<u16>,
    route_ports: Vec<RoutePortView>,
    metrics: Vec<Id<super::metric::Metric>>,
    visuals: VisualsView,
    place: PlaceRules,
    anim: Vec<AnimRule>,
});

impl ElementDef {
    /// The wire-format subset used by `RegistryMeta`.
    pub fn view(&self) -> ElementDefView {
        ElementDefView {
            key: self.key.clone(),
            role: self.role,
            name_key: self.name_key.clone(),
            tags: self.tags.clone(),
            presets: self.presets.clone(),
            dims: self.dims.clone(),
            params: self.params.clone(),
            states: self.states.clone(),
            ports: self.ports.clone(),
            taps: self.taps.clone(),
            route_ports: self
                .route_ports
                .iter()
                .map(|p| RoutePortView {
                    key: p.key.clone(),
                    name_key: p.name_key.clone(),
                    circuit: p.circuit,
                    phase: p.phase,
                })
                .collect(),
            metrics: self.metrics.clone(),
            visuals: VisualsView {
                symbol: self.visuals.symbol,
                map: self.visuals.map.clone(),
                ports: self.visuals.ports.clone(),
                size: self.visuals.size,
                audio: self.visuals.audio,
            },
            place: self.place.clone(),
            anim: self.anim.clone(),
        }
    }

    /// Default dimensions of the definition.
    pub fn default_dims(&self) -> Dims {
        Dims::new(self.dims.iter().map(|d| d.default.max(1)).collect())
    }

    /// Default parameter set of the definition (first preset, or zeroes).
    pub fn default_params(&self) -> ParamSet {
        if let Some(preset) = self.presets.first() {
            return preset.params.clone();
        }
        ParamSet::from_values(
            self.params
                .iter()
                .map(|p| match p.ty {
                    crate::registry::params::ParamType::Real => {
                        crate::registry::params::ParamValue::Real(0.0)
                    }
                    crate::registry::params::ParamType::Int => {
                        crate::registry::params::ParamValue::Int(0)
                    }
                    crate::registry::params::ParamType::Bool => {
                        crate::registry::params::ParamValue::Bool(false)
                    }
                    crate::registry::params::ParamType::Enum => {
                        crate::registry::params::ParamValue::Enum(0)
                    }
                    crate::registry::params::ParamType::Table => {
                        crate::registry::params::ParamValue::Table(0)
                    }
                    crate::registry::params::ParamType::Text => {
                        crate::registry::params::ParamValue::Text(String::new())
                    }
                })
                .collect(),
        )
    }

    /// Default state set of the definition (first preset, or slot defaults).
    pub fn default_states(&self) -> StateSet {
        if let Some(preset) = self.presets.first() {
            return preset.states.clone();
        }
        StateSet::from_values(self.states.iter().map(|s| s.default.clone()).collect())
    }

    /// Default single-line port marks.
    pub fn port_marks(&self) -> &[PortMark] {
        &self.visuals.ports
    }

    /// Map spec references of a line definition: the conductor data table.
    pub fn conductor_table(&self) -> Option<u16> {
        self.conductor_table
    }
}
