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
//! 3D model. The client looks those up through its document-level
//! [`crate::registry::bindings::ResourceBindings`], which resolves the
//! element's stable key in the resource pack's `element_meta` table and follows
//! that entry's explicit `one_line_model` and `model` references. The behavior
//! pack therefore stores no resource reference for elements and models may be
//! shared freely between element definitions.
//!
//! Invariants enforced by [`crate::registry::BehaviorPack::validate`]:
//! * every bounding box has finite corners and a positive extent on every axis;
//! * every [`ElementPrimitive`] references an [`InternalNet`] that the builder
//!   actually creates;
//! * every expression's formal arguments resolve against the definition's
//!   parameters or declared outputs, and its result type matches the field it
//!   fills.
//!
//! Resource-level checks (a referenced model exists and is structurally
//! compatible, its parameter declarations match the element definition and its
//! port and waypoint counts match) are the client's binding checks, not
//! behavior-pack validation.

use std::collections::HashSet;

use ccineud_codec::{Decode, Decoder, Error as CodecError};
use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use ccineud_resources::registry::{RegistryCodec, RegistryContext, RegistryId, RegistryType};

use crate::expression::{Expected, Function, Scope, Type};
use crate::load::ContentContext;
use crate::math::BoundingBox;

use super::output::OutputDef;
use super::param::ParamDef;
use super::tag::{TagDef, TagSet};
use super::{L10nKey, RegistryKey};

/// Index of an internal electrical network inside one element definition.
///
/// Structural primitives wire external ports and device primitives together
/// through internal networks; the casing of the device (which terminals are
/// galvanically tied) is thus expressed in content, not in main.
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord, DeriveEncode, DeriveDecode)]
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

/// Whether a source primitive drives a voltage or a current.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, DeriveEncode, DeriveDecode)]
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
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(decode_where = C: Scope)]
pub struct GeneratorArgs {
    /// Flux amplitude.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub flux: Function,
    /// Pole pairs.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::U32)))]
    pub p: Function,
    /// Rotor inertia.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub j: Function,
    /// Damping coefficient.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub d: Function,
    /// Governor droop.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub k_g: Function,
    /// Mechanical power order.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub p_m: Function,
    /// Maximum mechanical torque.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub t_max: Function,
    /// Governor reference mechanical speed.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub omega_ref: Function,
    /// Weight of this machine in the reference-frequency average.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub freq_weight: Function,
}

/// The electrical arguments of [`ElementPrimitive::Vsc`], one expression per
/// non-structural field of the core voltage-source converter.
///
/// The phase count is not an argument: it is the number of AC terminal pairs
/// the primitive declares. Every field produces an `F64` value.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(decode_where = C: Scope)]
pub struct VscArgs {
    /// Proportional gain of the DC-voltage loop.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub beta: Function,
    /// Integral gain of the DC-voltage loop.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub k_i: Function,
    /// Power-filter time constant.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub tau_i: Function,
    /// Active-power limit.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub p_max: Function,
    /// Per-phase current limit.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub i_max: Function,
    /// Converter losses.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub p_loss: Function,
    /// DC-voltage reference.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub u_dc_ref: Function,
    /// Reactive-power set point.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub q_ref: Function,
    /// Anti-windup gain.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub k_aw: Function,
}

/// The electrical arguments of [`ElementPrimitive::Lcc`], one expression per
/// non-structural field of the core line-commutated converter.
///
/// The valve-side phase count is not an argument: it is the number of AC
/// terminal pairs the primitive declares. `n_bridges` must produce a `U32`
/// value, `inverter` a `Bool` value and the remaining fields `F64` values.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(decode_where = C: Scope)]
pub struct LccArgs {
    /// Number of series bridges.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::U32)))]
    pub n_bridges: Function,
    /// Minimum firing angle.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub alpha_min: Function,
    /// Maximum firing angle.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub alpha_max: Function,
    /// Per-phase AC current limit.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub i_max: Function,
    /// Converter losses.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub p_loss: Function,
    /// Extinction-angle reference.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub gamma_ref: Function,
    /// DC current reference.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub i_d_ref: Function,
    /// Integral gain of the rectifier current loop.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub k_r: Function,
    /// Proportional gain of the rectifier current loop.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub beta_r: Function,
    /// Anti-windup gain.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
    pub k_aw: Function,
    /// Whether the converter is the inverter side.
    #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::Bool)))]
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
/// is the device's phase count. Terminal nets are internal wiring and need not
/// appear in any external [`PortDef`]; multiple terminals may share one external
/// port (for example the neutral of a star generator), a neutral may stay
/// entirely inside the enclosure, and one terminal pair may reference the same
/// internal net on both sides (for example a generator winding).
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(decode_where = C: Scope)]
pub enum ElementPrimitive {
    /// Ideal resistor between two internal ports.
    Resistor {
        /// Resistance in ohm.
        #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
        r: Function,
        /// First internal port.
        in_port: InternalNet,
        /// Second internal port.
        out_port: InternalNet,
    },
    /// Ideal capacitor between two internal ports.
    Capacitor {
        /// Capacitance in farad.
        #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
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
        #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
        l0: Function,
        /// The matrix param `L0`, in row-major.
        #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Matrix))]
        l0_mat: Function,
    },
    /// `n`-port resistor network; the same primitive `ccineud-core` exposes.
    ResistorNetwork {
        /// Internal port pairs.
        ports: Vec<(InternalNet, InternalNet)>,
        /// Resistor matrix, in row-major.
        #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Matrix))]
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
        #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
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
        #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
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
#[derive(Clone, Debug, Default, PartialEq, Eq, DeriveEncode, DeriveDecode)]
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
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, DeriveEncode, DeriveDecode,
)]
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
#[derive(Clone, Debug, PartialEq, DeriveEncode)]
pub struct ElementDef {
    /// Local-space volume occupied by the element; it need not be centred on the
    /// element origin. It is content, not a rendering boundary, and is scaled,
    /// yawed and translated with the instance.
    pub bounding_box: BoundingBox,
    /// Tags for rule and UI dispatch.
    pub tags: TagSet,
    /// External connection groups, in terminal order. Each of them connects
    /// to an internal net.
    pub ports: Vec<PortDef>,
    /// Number of waypoints lines may attach to this element.
    pub waypoint_count: u32,
    /// Parameters passed to the [`Function`]'s in this definition, in
    /// [`crate::expression::ParamSource::Param`] index order.
    pub params: Vec<ParamDef>,
    /// Electrical and structural primitives.
    pub primitives: Vec<ElementPrimitive>,
    /// Output columns declared by the definition; content metadata in the first
    /// version, not part of frame evaluation.
    pub outputs: Vec<OutputDef>,
}

impl RegistryType for ElementDef {
    const TYPE_NAME: &'static str = "ElementDef";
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
/// key of the [`ElementDef`] it describes. It is loaded from the resource pack's
/// `element-meta.yml` table; each entry has the following fields, all written
/// as YAML:
///
/// * `name` (required): `@key:` reference to a localization entry;
/// * `desc` (required): `@key:` reference to a localization entry;
/// * `one_line_model` (optional; absent decodes as `None`, a present value uses
///   the `Option` `some` branch with a `@key:` reference): reference to the
///   single-line model table; the reference must name an existing SVG model;
/// * `model` (optional; absent decodes as `None`, a present value uses the
///   `Option` `some` branch with a `@key:` reference): reference to the 3D
///   model table; the reference must name an existing GLB model.
///
/// References are validated when the resource pack is loaded; parameter, port
/// and waypoint compatibility is checked only when a document's
/// [`crate::registry::bindings::ResourceBindings`] is built.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct ElementMeta {
    /// Displayed name.
    pub name: RegistryId<L10nKey>,
    /// Displayed description.
    pub desc: RegistryId<L10nKey>,
    /// Referenced single-line model key, when this element has one.
    #[codec(default = None)]
    pub one_line_model: Option<RegistryKey<super::symbol::OneLineModelDef>>,
    /// Referenced 3D model key, when this element has one.
    #[codec(default = None)]
    pub model: Option<RegistryKey<super::model::Model3DDef>>,
}

impl RegistryType for ElementMeta {
    const TYPE_NAME: &'static str = "ElementMeta";
}

/// Variants are numbered in declaration order:
/// `Resistor = 0`, `Capacitor = 1`, `MutualNetwork = 2`,
/// `ResistorNetwork = 3`, `Source = 4`, `Generator = 5`, `Vsc = 6`,
/// `Lcc = 7`, `Ground = 8`.

/// Encodes the internal networks through [`PortDef::sorted_nets`] so the byte
/// form does not depend on hash iteration order.

impl<C: RegistryContext + ContentContext + RegistryCodec<TagDef> + ?Sized> Decode<C>
    for ElementDef
{
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "ElementDef")?;
        if !Decoder::field(decoder, "bounding_box")? {
            return Err(CodecError::invalid("missing field `bounding_box`"));
        }
        let bounding_box = decoder.decode::<BoundingBox, C>(ctx)?;
        if !Decoder::field(decoder, "tags")? {
            return Err(CodecError::invalid("missing field `tags`"));
        }
        let tags = decoder.decode::<TagSet, C>(ctx)?;
        if !Decoder::field(decoder, "ports")? {
            return Err(CodecError::invalid("missing field `ports`"));
        }
        let ports = decoder.decode::<Vec<PortDef>, C>(ctx)?;
        if !Decoder::field(decoder, "waypoint_count")? {
            return Err(CodecError::invalid("missing field `waypoint_count`"));
        }
        let waypoint_count = decoder.decode::<u32, C>(ctx)?;
        if !Decoder::field(decoder, "params")? {
            return Err(CodecError::invalid("missing field `params`"));
        }
        let params = decoder.decode::<Vec<ParamDef>, C>(ctx)?;
        let saved = ctx.replace_params_scope(&params, true);
        let result =
            (|| -> Result<(Vec<ElementPrimitive>, Vec<OutputDef>), CodecError<D::Source>> {
                if !Decoder::field(decoder, "primitives")? {
                    return Err(CodecError::invalid("missing field `primitives`"));
                }
                let primitives = decoder.decode::<Vec<ElementPrimitive>, C>(ctx)?;
                if !Decoder::field(decoder, "outputs")? {
                    return Err(CodecError::invalid("missing field `outputs`"));
                }
                let outputs = decoder.decode::<Vec<OutputDef>, C>(ctx)?;
                Ok((primitives, outputs))
            })();
        ctx.restore_scope(saved);
        let (primitives, outputs) = result?;
        Decoder::end_struct(decoder)?;
        Ok(ElementDef {
            bounding_box,
            tags,
            ports,
            waypoint_count,
            params,
            primitives,
            outputs,
        })
    }
}
