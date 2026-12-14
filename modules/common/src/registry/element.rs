//! Element definitions: how one kind of power-grid device is built from
//! electrical primitives and structural primitives, what parameters it exposes,
//! and the metadata the client binds to it.
//!
//! A definition is *content*: `ccineud-main` interprets it, `ccineud-render` only
//! draws it. Electrical primitives name a built-in variant of `ccineud-core`;
//! structural primitives (internal networks, grounding points) are interpreted by
//! main. Main evaluates the definition's expressions, builds its fixed port
//! structure and assembles the object.
//!
//! An [`ElementDef`] carries no display name, description, single-line symbol or
//! 3D model. The client looks those up in its global
//! [`crate::registry::ResourcePack`] by the definition's stable key:
//! [`ElementMeta`] for the name and description, `symbol` and `model` tables for
//! the art. The same-name binding is automatic, so the behavior pack stores no
//! resource reference for elements.
//!
//! Invariants enforced by [`crate::registry::BehaviorPack::validate`]:
//! * every bounding box has finite corners and a positive extent on every axis;
//! * every [`ElementPrimitive`] references an [`InternalNet`] that the builder
//!   actually creates;
//! * the flattened terminal pairs of a per-phase primitive have one corresponding
//!   entry in [`ElementDef::ports`], in the same order;
//! * every expression's formal arguments resolve against the definition's
//!   parameters or declared outputs, and its result type matches the field it
//!   fills.
//!
//! Resource-level checks (the symbol and model of the element's key exist, their
//! anchor counts match `ports`, and a symbol variant is always renderable) are
//! the client's binding checks, not behavior-pack validation.

use std::collections::HashSet;

use ccineud_util::io::{Decode, Encode, Error as CodecError, Read, Write};

use crate::expression::Function;
use crate::math::Vec3;

use super::output::OutputDef;
use super::param::ParamDef;
use super::tag::TagSet;
use super::L10nKey;
use super::RegistryKey;

/// Index of an internal electrical network inside one element definition.
///
/// Structural primitives wire external ports and device primitives together
/// through internal networks; the casing of the device (which terminals are
/// galvanically tied) is thus expressed in content, not in main.
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct InternalNet(u16);

impl InternalNet {
    /// Builds an index.
    pub const fn new(index: u16) -> InternalNet {
        InternalNet(index)
    }

    /// Raw index.
    pub const fn index(self) -> u16 {
        self.0
    }
}

impl ccineud_util::io::Encode for InternalNet {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.0.encode(sink)
    }
}

impl ccineud_util::io::Decode for InternalNet {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(InternalNet(u16::decode(source)?))
    }
}

/// Whether a source primitive drives a voltage or a current.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourceForm {
    /// Ideal voltage source.
    Voltage,
    /// Ideal current source.
    Current,
}

/// The electrical arguments of [`ElementPrimitive::Generator`], one expression
/// per non-structural field of the core generator.
///
/// The fields mirror `ccineud_core::model::interface::Generator` by name and
/// unit, so the assembler maps them without carrying a positional argument
/// vector into the content layer. The phase count is not an argument: it is the
/// number of terminal pairs the primitive declares. `p` must produce a `U32`
/// value; the remaining fields produce `F64` values.
#[derive(Clone, Debug, PartialEq)]
pub struct GeneratorArgs {
    /// Flux amplitude.
    pub flux: Function,
    /// Pole pairs.
    pub p: Function,
    /// Rotor inertia.
    pub j: Function,
    /// Damping coefficient.
    pub d: Function,
    /// Governor droop.
    pub k_g: Function,
    /// Mechanical power order.
    pub p_m: Function,
    /// Maximum mechanical torque.
    pub t_max: Function,
    /// Governor reference mechanical speed.
    pub omega_ref: Function,
    /// Weight of this machine in the reference-frequency average.
    pub freq_weight: Function,
}

/// The electrical arguments of [`ElementPrimitive::Vsc`], one expression per
/// non-structural field of the core voltage-source converter.
///
/// The phase count is not an argument: it is the number of AC terminal pairs
/// the primitive declares. Every field produces an `F64` value.
#[derive(Clone, Debug, PartialEq)]
pub struct VscArgs {
    /// Proportional gain of the DC-voltage loop.
    pub beta: Function,
    /// Integral gain of the DC-voltage loop.
    pub k_i: Function,
    /// Power-filter time constant.
    pub tau_i: Function,
    /// Active-power limit.
    pub p_max: Function,
    /// Per-phase current limit.
    pub i_max: Function,
    /// Converter losses.
    pub p_loss: Function,
    /// DC-voltage reference.
    pub u_dc_ref: Function,
    /// Reactive-power set point.
    pub q_ref: Function,
    /// Anti-windup gain.
    pub k_aw: Function,
}

/// The electrical arguments of [`ElementPrimitive::Lcc`], one expression per
/// non-structural field of the core line-commutated converter.
///
/// The valve-side phase count is not an argument: it is the number of AC
/// terminal pairs the primitive declares. `n_bridges` must produce a `U32`
/// value, `inverter` a `Bool` value and the remaining fields `F64` values.
#[derive(Clone, Debug, PartialEq)]
pub struct LccArgs {
    /// Number of series bridges.
    pub n_bridges: Function,
    /// Minimum firing angle.
    pub alpha_min: Function,
    /// Maximum firing angle.
    pub alpha_max: Function,
    /// Per-phase AC current limit.
    pub i_max: Function,
    /// Converter losses.
    pub p_loss: Function,
    /// Extinction-angle reference.
    pub gamma_ref: Function,
    /// DC current reference.
    pub i_d_ref: Function,
    /// Integral gain of the rectifier current loop.
    pub k_r: Function,
    /// Proportional gain of the rectifier current loop.
    pub beta_r: Function,
    /// Anti-windup gain.
    pub k_aw: Function,
    /// Whether the converter is the inverter side.
    pub inverter: Function,
}

/// One primitive of an element definition.
///
/// Electrical variants mirror the built-in variants of `ccineud-core` and are
/// turned into one core element each; the expression parameters are evaluated
/// when the object is placed and when a parameter changes. Structural variants
/// are interpreted by main and occupy no electrical-primitive slot; a
/// [`ElementPrimitive::Ground`] additionally produces one grounding resistor,
/// which main connects to the circuit-wide earth node.
///
/// There is no separate constant-power load variant: a load is content built
/// from the RLC primitives. [`ElementPrimitive::Source`] is a reserved variant
/// that the assembler rejects for now; `BehaviorPack::validate` rejects it at
/// load time so content cannot build a pack that faults every document. The
/// first-version sources are synchronous generators.
///
/// Every primitive that touches the outside world must go through a declared
/// [`PortDef`]; a primitive that references an undeclared internal net is a
/// content error.
///
/// The per-phase variants ([`ElementPrimitive::Generator`],
/// [`ElementPrimitive::Vsc`] and [`ElementPrimitive::Lcc`]) declare one
/// internal-net pair per terminal pair. The pairs flatten in the core's terminal
/// order, the first net of a pair being the non-return terminal, and their count
/// is the device's phase count; the definition's external [`PortDef`] list must
/// expose the flattened terminals in that same order.
#[derive(Clone, Debug, PartialEq)]
pub enum ElementPrimitive {
    /// Ideal resistor between two internal ports.
    Resistor {
        /// Resistance in ohm.
        r: Function,
        /// First internal port.
        in_port: InternalNet,
        /// Second internal port.
        out_port: InternalNet,
    },
    /// Ideal capacitor between two internal ports.
    Capacitor {
        /// Capacitance in farad.
        c: Function,
        /// First internal port.
        in_port: InternalNet,
        /// Second internal port.
        out_port: InternalNet,
    },
    /// Resistance–mutual network; the same primitive `ccineud-core` exposes.
    MutualNetwork {
        /// Internal port pairs.
        ports: Vec<(InternalNet, InternalNet)>,
        /// The param `l0`.
        l0: Function,
        /// The matrix param `L0`, in row-major.
        l0_mat: Function,
    },
    /// `n`-port resistor network; the same primitive `ccineud-core` exposes.
    ResistorNetwork {
        /// Internal port pairs.
        ports: Vec<(InternalNet, InternalNet)>,
        /// Resistor matrix, in row-major.
        r: Function,
    },
    /// Independent source.
    ///
    /// A core independent source carries a value on the DC channel only: a
    /// constant AC envelope would describe a source locked to the reference
    /// frequency, which is a gauge choice rather than a physical excitation.
    /// AC excitation comes from the interface elements (generators and
    /// converters) and from AC initial values; time-varying excitation is an
    /// upper-layer edit at a step boundary.
    Source {
        /// Voltage or current.
        form: SourceForm,
        /// DC-channel value expression; absent means a zero right-hand side.
        dc: Option<Function>,
        /// Positive internal port.
        in_port: InternalNet,
        /// Return internal port.
        out_port: InternalNet,
    },
    /// Synchronous generator interface device.
    Generator {
        /// Stator phase terminals, one internal-net pair per phase, in core
        /// terminal order.
        ports: Vec<(InternalNet, InternalNet)>,
        /// Electrical arguments, one expression per electrical core field.
        args: GeneratorArgs,
    },
    /// Voltage-source converter interface device.
    Vsc {
        /// AC phase terminals, one internal-net pair per phase, in core terminal
        /// order.
        ac_ports: Vec<(InternalNet, InternalNet)>,
        /// DC terminals (non-return, return).
        dc_port: (InternalNet, InternalNet),
        /// Electrical arguments, one expression per electrical core field.
        args: VscArgs,
    },
    /// Line-commutated converter interface device.
    Lcc {
        /// AC phase terminals, one internal-net pair per phase, in core terminal
        /// order.
        ac_ports: Vec<(InternalNet, InternalNet)>,
        /// DC terminals (non-return, return).
        dc_port: (InternalNet, InternalNet),
        /// Electrical arguments, one expression per electrical core field.
        args: LccArgs,
    },
    /// Structural: grounding point of an internal network.
    ///
    /// Main builds one grounding resistor per primitive between the node of
    /// `net` and the circuit-wide earth node, and marks that earth node as the
    /// preferred reference. Grounding points and reference nodes are distinct
    /// concepts: the grounded network is not the reference itself.
    Ground {
        /// Grounding resistance in ohm; `0` is an ideal contact.
        ///
        /// The expression produces an `F64`; out-of-range values are rejected
        /// when the primitive is expanded.
        resistance: Function,
        /// Internal network being grounded.
        net: InternalNet,
    },
}

/// One external connection group of an element: the set of internal networks that
/// are galvanically tied together at one terminal.
///
/// The order of [`ElementDef::ports`] is the terminal order used by the
/// simulation, the symbol anchors and the model anchors. A group with a single
/// internal net is the common case; a group with several nets models a device
/// whose phases share a casing node.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortDef {
    /// Internal networks shorted together at this terminal.
    pub nets: HashSet<InternalNet>,
}

impl PortDef {
    /// Internal networks in ascending index order, the deterministic form used
    /// by hashing, serialization and diagnostics.
    pub fn sorted_nets(&self) -> Vec<InternalNet> {
        let mut nets: Vec<InternalNet> = self.nets.iter().copied().collect();
        nets.sort_by_key(|net| net.index());
        nets
    }
}

/// Index of one external port of an [`ElementDef`], in declaration order.
///
/// The same index addresses the net slot of an element instance, the symbol anchor
/// and the model external port; content must keep the three lists in the same
/// order.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementPort(u16);

impl ElementPort {
    /// Builds an index.
    pub const fn new(index: u16) -> ElementPort {
        ElementPort(index)
    }

    /// Raw index.
    pub const fn index(self) -> u16 {
        self.0
    }
}

impl ccineud_util::io::Encode for ElementPort {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.0.encode(sink)
    }
}

impl ccineud_util::io::Decode for ElementPort {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(ElementPort(u16::decode(source)?))
    }
}

/// Local-space volume occupied by an element.
///
/// The box is aligned with the element's local axes and spans from `lower` to
/// `upper`; it need not be centred on the element origin. It is content, not a
/// rendering boundary, and is scaled, yawed and translated with the instance.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BoundingBox {
    /// Minimum corner in element-local coordinates.
    pub lower: Vec3<f32>,
    /// Maximum corner in element-local coordinates.
    pub upper: Vec3<f32>,
}

impl BoundingBox {
    /// Whether the box has finite corners and a positive extent on every axis.
    pub fn is_valid(&self) -> bool {
        let finite =
            |value: Vec3<f32>| value.x.is_finite() && value.y.is_finite() && value.z.is_finite();
        finite(self.lower)
            && finite(self.upper)
            && self.lower.x < self.upper.x
            && self.lower.y < self.upper.y
            && self.lower.z < self.upper.z
    }
}

/// One element definition.
///
/// Instances are placed by referencing this definition, filling in the parameter
/// values and connecting the external ports.
///
/// The port list is fixed by the definition: there is no dimension table or
/// per-instance port count. A device with a different terminal count or phase
/// count is a different definition; the phase count of a per-phase primitive is
/// the number of terminal pairs it declares. A bus that needs more taps is built
/// by chaining several fixed-port bus elements with wires or a tie breaker.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementDef {
    /// Space occupied by the element in local coordinates.
    pub bounding_box: BoundingBox,
    /// Tags for rule and UI dispatch.
    pub tags: TagSet,
    /// External connection groups, in terminal order. Each of them connects
    /// to an internal net.
    pub ports: Vec<PortDef>,
    /// Number of waypoints lines may attach to this element.
    pub waypoint_count: u32,
    /// Electrical and structural primitives.
    pub primitives: Vec<ElementPrimitive>,
    /// Parameters passed to the [`Function`]'s in this definition, in
    /// [`crate::expression::ParamSource::Param`] index order.
    pub params: Vec<ParamDef>,
    /// Output columns declared by the definition; content metadata in the first
    /// version, not part of frame evaluation.
    pub outputs: Vec<OutputDef>,
}

impl ElementDef {
    /// Number of internal networks the definition declares.
    ///
    /// Internal networks are indexed by [`InternalNet`] but not listed
    /// separately, so the count is one past the largest index referenced by a
    /// primitive or a port group. An instance keeps exactly that many
    /// [`crate::world::ElementInternalNet`] slots, which keeps the definition
    /// index and the instance index aligned even for unreferenced networks.
    pub fn internal_net_count(&self) -> u32 {
        let mut count = 0u32;
        let mut observe = |net: InternalNet| {
            count = count.max(u32::from(net.index()) + 1);
        };
        for port in &self.ports {
            for net in &port.nets {
                observe(*net);
            }
        }
        for primitive in &self.primitives {
            match primitive {
                ElementPrimitive::Resistor {
                    in_port, out_port, ..
                }
                | ElementPrimitive::Capacitor {
                    in_port, out_port, ..
                }
                | ElementPrimitive::Source {
                    in_port, out_port, ..
                } => {
                    observe(*in_port);
                    observe(*out_port);
                }
                ElementPrimitive::MutualNetwork { ports, .. }
                | ElementPrimitive::ResistorNetwork { ports, .. }
                | ElementPrimitive::Generator { ports, .. } => {
                    for (first, second) in ports {
                        observe(*first);
                        observe(*second);
                    }
                }
                ElementPrimitive::Vsc {
                    ac_ports, dc_port, ..
                }
                | ElementPrimitive::Lcc {
                    ac_ports, dc_port, ..
                } => {
                    for (first, second) in ac_ports {
                        observe(*first);
                        observe(*second);
                    }
                    observe(dc_port.0);
                    observe(dc_port.1);
                }
                ElementPrimitive::Ground { net, .. } => observe(*net),
            }
        }
        count
    }

    /// Number of electrical primitives, i.e. the length of the per-instance
    /// binding vector of electrical primitives.
    ///
    /// Structural primitives ([`ElementPrimitive::Ground`]) do not occupy this
    /// vector. Each of them still produces one core grounding resistor, which
    /// main binds separately.
    pub fn electrical_primitive_count(&self) -> usize {
        self.primitives
            .iter()
            .filter(|primitive| !matches!(primitive, ElementPrimitive::Ground { .. }))
            .count()
    }
}

/// Display metadata of one element definition.
///
/// Stored in the client's [`crate::registry::ResourcePack`], keyed by the stable
/// key of the [`ElementDef`] it describes. The behavior pack stores no reference
/// to this entry: the client binds the element's definition, metadata, symbol and
/// model by that same stable key.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementMeta {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
}

impl ccineud_util::io::Encode for SourceForm {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            SourceForm::Voltage => 0u8.encode(sink),
            SourceForm::Current => 1u8.encode(sink),
        }
    }
}

impl ccineud_util::io::Decode for SourceForm {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(SourceForm::Voltage),
            1 => Ok(SourceForm::Current),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// Encoded in declaration order: `flux`, `p`, `j`, `d`, `k_g`, `p_m`, `t_max`,
/// `omega_ref`, `freq_weight`.
impl ccineud_util::io::Encode for GeneratorArgs {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.flux.encode(sink)?;
        self.p.encode(sink)?;
        self.j.encode(sink)?;
        self.d.encode(sink)?;
        self.k_g.encode(sink)?;
        self.p_m.encode(sink)?;
        self.t_max.encode(sink)?;
        self.omega_ref.encode(sink)?;
        self.freq_weight.encode(sink)
    }
}

impl ccineud_util::io::Decode for GeneratorArgs {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(GeneratorArgs {
            flux: Function::decode(source)?,
            p: Function::decode(source)?,
            j: Function::decode(source)?,
            d: Function::decode(source)?,
            k_g: Function::decode(source)?,
            p_m: Function::decode(source)?,
            t_max: Function::decode(source)?,
            omega_ref: Function::decode(source)?,
            freq_weight: Function::decode(source)?,
        })
    }
}

/// Encoded in declaration order: `beta`, `k_i`, `tau_i`, `p_max`, `i_max`,
/// `p_loss`, `u_dc_ref`, `q_ref`, `k_aw`.
impl ccineud_util::io::Encode for VscArgs {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.beta.encode(sink)?;
        self.k_i.encode(sink)?;
        self.tau_i.encode(sink)?;
        self.p_max.encode(sink)?;
        self.i_max.encode(sink)?;
        self.p_loss.encode(sink)?;
        self.u_dc_ref.encode(sink)?;
        self.q_ref.encode(sink)?;
        self.k_aw.encode(sink)
    }
}

impl ccineud_util::io::Decode for VscArgs {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(VscArgs {
            beta: Function::decode(source)?,
            k_i: Function::decode(source)?,
            tau_i: Function::decode(source)?,
            p_max: Function::decode(source)?,
            i_max: Function::decode(source)?,
            p_loss: Function::decode(source)?,
            u_dc_ref: Function::decode(source)?,
            q_ref: Function::decode(source)?,
            k_aw: Function::decode(source)?,
        })
    }
}

/// Encoded in declaration order: `n_bridges`, `alpha_min`, `alpha_max`,
/// `i_max`, `p_loss`, `gamma_ref`, `i_d_ref`, `k_r`, `beta_r`, `k_aw`,
/// `inverter`.
impl ccineud_util::io::Encode for LccArgs {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.n_bridges.encode(sink)?;
        self.alpha_min.encode(sink)?;
        self.alpha_max.encode(sink)?;
        self.i_max.encode(sink)?;
        self.p_loss.encode(sink)?;
        self.gamma_ref.encode(sink)?;
        self.i_d_ref.encode(sink)?;
        self.k_r.encode(sink)?;
        self.beta_r.encode(sink)?;
        self.k_aw.encode(sink)?;
        self.inverter.encode(sink)
    }
}

impl ccineud_util::io::Decode for LccArgs {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(LccArgs {
            n_bridges: Function::decode(source)?,
            alpha_min: Function::decode(source)?,
            alpha_max: Function::decode(source)?,
            i_max: Function::decode(source)?,
            p_loss: Function::decode(source)?,
            gamma_ref: Function::decode(source)?,
            i_d_ref: Function::decode(source)?,
            k_r: Function::decode(source)?,
            beta_r: Function::decode(source)?,
            k_aw: Function::decode(source)?,
            inverter: Function::decode(source)?,
        })
    }
}

/// Variants are numbered in declaration order:
/// `Resistor = 0`, `Capacitor = 1`, `MutualNetwork = 2`,
/// `ResistorNetwork = 3`, `Source = 4`, `Generator = 5`, `Vsc = 6`,
/// `Lcc = 7`, `Ground = 8`.
impl ccineud_util::io::Encode for ElementPrimitive {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            ElementPrimitive::Resistor {
                r,
                in_port,
                out_port,
            } => {
                0u8.encode(sink)?;
                r.encode(sink)?;
                in_port.encode(sink)?;
                out_port.encode(sink)
            }
            ElementPrimitive::Capacitor {
                c,
                in_port,
                out_port,
            } => {
                1u8.encode(sink)?;
                c.encode(sink)?;
                in_port.encode(sink)?;
                out_port.encode(sink)
            }
            ElementPrimitive::MutualNetwork { ports, l0, l0_mat } => {
                2u8.encode(sink)?;
                encode_net_pairs(ports, sink)?;
                l0.encode(sink)?;
                l0_mat.encode(sink)
            }
            ElementPrimitive::ResistorNetwork { ports, r } => {
                3u8.encode(sink)?;
                encode_net_pairs(ports, sink)?;
                r.encode(sink)
            }
            ElementPrimitive::Source {
                form,
                dc,
                in_port,
                out_port,
            } => {
                4u8.encode(sink)?;
                form.encode(sink)?;
                dc.encode(sink)?;
                in_port.encode(sink)?;
                out_port.encode(sink)
            }
            ElementPrimitive::Generator { ports, args } => {
                5u8.encode(sink)?;
                encode_net_pairs(ports, sink)?;
                args.encode(sink)
            }
            ElementPrimitive::Vsc {
                ac_ports,
                dc_port,
                args,
            } => {
                6u8.encode(sink)?;
                encode_net_pairs(ac_ports, sink)?;
                dc_port.0.encode(sink)?;
                dc_port.1.encode(sink)?;
                args.encode(sink)
            }
            ElementPrimitive::Lcc {
                ac_ports,
                dc_port,
                args,
            } => {
                7u8.encode(sink)?;
                encode_net_pairs(ac_ports, sink)?;
                dc_port.0.encode(sink)?;
                dc_port.1.encode(sink)?;
                args.encode(sink)
            }
            ElementPrimitive::Ground { resistance, net } => {
                8u8.encode(sink)?;
                resistance.encode(sink)?;
                net.encode(sink)
            }
        }
    }
}

impl ccineud_util::io::Decode for ElementPrimitive {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(ElementPrimitive::Resistor {
                r: Function::decode(source)?,
                in_port: InternalNet::decode(source)?,
                out_port: InternalNet::decode(source)?,
            }),
            1 => Ok(ElementPrimitive::Capacitor {
                c: Function::decode(source)?,
                in_port: InternalNet::decode(source)?,
                out_port: InternalNet::decode(source)?,
            }),
            2 => Ok(ElementPrimitive::MutualNetwork {
                ports: decode_net_pairs(source)?,
                l0: Function::decode(source)?,
                l0_mat: Function::decode(source)?,
            }),
            3 => Ok(ElementPrimitive::ResistorNetwork {
                ports: decode_net_pairs(source)?,
                r: Function::decode(source)?,
            }),
            4 => Ok(ElementPrimitive::Source {
                form: SourceForm::decode(source)?,
                dc: Option::<Function>::decode(source)?,
                in_port: InternalNet::decode(source)?,
                out_port: InternalNet::decode(source)?,
            }),
            5 => Ok(ElementPrimitive::Generator {
                ports: decode_net_pairs(source)?,
                args: GeneratorArgs::decode(source)?,
            }),
            6 => Ok(ElementPrimitive::Vsc {
                ac_ports: decode_net_pairs(source)?,
                dc_port: (InternalNet::decode(source)?, InternalNet::decode(source)?),
                args: VscArgs::decode(source)?,
            }),
            7 => Ok(ElementPrimitive::Lcc {
                ac_ports: decode_net_pairs(source)?,
                dc_port: (InternalNet::decode(source)?, InternalNet::decode(source)?),
                args: LccArgs::decode(source)?,
            }),
            8 => Ok(ElementPrimitive::Ground {
                resistance: Function::decode(source)?,
                net: InternalNet::decode(source)?,
            }),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// Encodes the internal networks through [`PortDef::sorted_nets`] so the byte
/// form does not depend on hash iteration order.
impl ccineud_util::io::Encode for PortDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.sorted_nets().encode(sink)
    }
}

impl ccineud_util::io::Decode for PortDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let nets = Vec::<InternalNet>::decode(source)?;
        let mut set = HashSet::with_capacity(nets.len());
        for net in nets {
            set.insert(net);
        }
        Ok(PortDef { nets: set })
    }
}

/// Encoded in declaration order: `bounding_box`, `tags`, `ports`,
/// `waypoint_count`, `primitives`, `params`, `outputs`.
impl ccineud_util::io::Encode for ElementDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.bounding_box.lower.encode(sink)?;
        self.bounding_box.upper.encode(sink)?;
        self.tags.encode(sink)?;
        self.ports.encode(sink)?;
        self.waypoint_count.encode(sink)?;
        self.primitives.encode(sink)?;
        self.params.encode(sink)?;
        self.outputs.encode(sink)
    }
}

impl ccineud_util::io::Decode for ElementDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(ElementDef {
            bounding_box: BoundingBox {
                lower: Vec3::decode(source)?,
                upper: Vec3::decode(source)?,
            },
            tags: TagSet::decode(source)?,
            ports: Vec::<PortDef>::decode(source)?,
            waypoint_count: u32::decode(source)?,
            primitives: Vec::<ElementPrimitive>::decode(source)?,
            params: Vec::<ParamDef>::decode(source)?,
            outputs: Vec::<OutputDef>::decode(source)?,
        })
    }
}

/// Encoded in declaration order: `name`, `desc`.
impl ccineud_util::io::Encode for ElementMeta {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.name.encode(sink)?;
        self.desc.encode(sink)
    }
}

impl ccineud_util::io::Decode for ElementMeta {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(ElementMeta {
            name: RegistryKey::<L10nKey>::decode(source)?,
            desc: RegistryKey::<L10nKey>::decode(source)?,
        })
    }
}

/// Encodes a `Vec<(InternalNet, InternalNet)>`: a `u32` count followed by the
/// pairs in order. Like the other tuple vectors it has no tuple codec in
/// `ccineud_util`, so the layout is spelled out here.
fn encode_net_pairs<W: Write + ?Sized>(
    pairs: &[(InternalNet, InternalNet)],
    sink: &mut W,
) -> Result<(), CodecError<W::Err>> {
    let count = u32::try_from(pairs.len()).map_err(|_| CodecError::Unsupported)?;
    count.encode(sink)?;
    for (first, second) in pairs {
        first.encode(sink)?;
        second.encode(sink)?;
    }
    Ok(())
}

/// Reads a pair vector written by [`encode_net_pairs`].
fn decode_net_pairs<R: Read + ?Sized>(
    source: &mut R,
) -> Result<Vec<(InternalNet, InternalNet)>, CodecError<R::Err>> {
    let count = u32::decode(source)? as usize;
    let mut pairs = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        pairs.push((InternalNet::decode(source)?, InternalNet::decode(source)?));
    }
    Ok(pairs)
}
