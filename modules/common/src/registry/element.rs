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

use ccineud_codec::{Decode, Decoder, Error as CodecError, SemanticHash, SemanticHasher};
use ccineud_codec_macros::{
    Decode as DeriveDecode, Encode as DeriveEncode, SemanticHash as DeriveSemanticHash,
};
use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::PackError;
use ccineud_resources::node::NodeKind;
use ccineud_resources::registry::{Registry, RegistryCodec, RegistryId, RegistryType};

use crate::expression::{parameter_variables, Expected, Function, Type, Variable};
use crate::math::BoundingBox;

use super::model::Model3DDef;
use super::output::OutputDef;
use super::param::ParamDef;
use super::symbol::OneLineModelDef;
use super::tag::{TagDef, TagSet};
use super::{L10nKey, RegistryKey};

/// Index of an internal electrical network inside one element definition.
///
/// Structural primitives wire external ports and device primitives together
/// through internal networks; the casing of the device (which terminals are
/// galvanically tied) is thus expressed in content, not in main.
#[derive(
    Copy,
    Clone,
    Debug,
    Hash,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    DeriveEncode,
    DeriveDecode,
    DeriveSemanticHash,
)]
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
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, Hash, DeriveEncode, DeriveDecode, DeriveSemanticHash,
)]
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
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode, DeriveSemanticHash)]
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
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode, DeriveSemanticHash)]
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
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode, DeriveSemanticHash)]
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
/// is the device's phase count. Terminal nets are internal wiring and need not
/// appear in any external [`PortDef`]; multiple terminals may share one external
/// port (for example the neutral of a star generator), a neutral may stay
/// entirely inside the enclosure, and one terminal pair may reference the same
/// internal net on both sides (for example a generator winding).
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode, DeriveSemanticHash)]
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

impl ElementPrimitive {
    /// Loads one primitive variant record. Function fields are compiled with
    /// the owning definition's explicit variables, without line length or
    /// merge predicates.
    pub fn load(
        node: &NodeCursor<'_>,
        path: &str,
        variables: &[Variable],
    ) -> Result<ElementPrimitive, PackError> {
        let (variant, payload) = crate::load_enum_variant(node, path, "ElementPrimitive")?;
        let variant_path = format!("{path}.{variant}");
        let scalar = |node: &NodeCursor<'_>, path: &str, expected: Type| {
            Function::load(
                node,
                path,
                variables,
                false,
                false,
                Expected::Value(expected),
            )
        };
        match variant.as_ref() {
            "resistor" => {
                let (r, in_port, out_port) = record_fields!(
                    &payload,
                    &variant_path,
                    required [r, in_port, out_port],
                    optional []
                )?;
                Ok(ElementPrimitive::Resistor {
                    r: scalar(&r, &format!("{variant_path}.r"), Type::F64)?,
                    in_port: load_internal_net(&in_port, &format!("{variant_path}.in_port"))?,
                    out_port: load_internal_net(&out_port, &format!("{variant_path}.out_port"))?,
                })
            }
            "capacitor" => {
                let (c, in_port, out_port) = record_fields!(
                    &payload,
                    &variant_path,
                    required [c, in_port, out_port],
                    optional []
                )?;
                Ok(ElementPrimitive::Capacitor {
                    c: scalar(&c, &format!("{variant_path}.c"), Type::F64)?,
                    in_port: load_internal_net(&in_port, &format!("{variant_path}.in_port"))?,
                    out_port: load_internal_net(&out_port, &format!("{variant_path}.out_port"))?,
                })
            }
            "mutual_network" => {
                let (ports, l0, l0_mat) = record_fields!(
                    &payload,
                    &variant_path,
                    required [ports, l0, l0_mat],
                    optional []
                )?;
                Ok(ElementPrimitive::MutualNetwork {
                    ports: load_net_pairs(&ports, &format!("{variant_path}.ports"))?,
                    l0: scalar(&l0, &format!("{variant_path}.l0"), Type::F64)?,
                    l0_mat: Function::load(
                        &l0_mat,
                        &format!("{variant_path}.l0_mat"),
                        variables,
                        false,
                        false,
                        Expected::Matrix,
                    )?,
                })
            }
            "resistor_network" => {
                let (ports, r) =
                    record_fields!(&payload, &variant_path, required [ports, r], optional [])?;
                Ok(ElementPrimitive::ResistorNetwork {
                    ports: load_net_pairs(&ports, &format!("{variant_path}.ports"))?,
                    r: Function::load(
                        &r,
                        &format!("{variant_path}.r"),
                        variables,
                        false,
                        false,
                        Expected::Matrix,
                    )?,
                })
            }
            "source" => {
                let (form, dc, in_port, out_port) = record_fields!(
                    &payload,
                    &variant_path,
                    required [form, dc, in_port, out_port],
                    optional []
                )?;
                Ok(ElementPrimitive::Source {
                    form: SourceForm::load(&form, &format!("{variant_path}.form"))?,
                    dc: crate::load_option(&dc, &format!("{variant_path}.dc"), |node, path| {
                        Function::load(
                            node,
                            path,
                            variables,
                            false,
                            false,
                            Expected::Value(Type::F64),
                        )
                    })?,
                    in_port: load_internal_net(&in_port, &format!("{variant_path}.in_port"))?,
                    out_port: load_internal_net(&out_port, &format!("{variant_path}.out_port"))?,
                })
            }
            "generator" => {
                let (ports, args) =
                    record_fields!(&payload, &variant_path, required [ports, args], optional [])?;
                Ok(ElementPrimitive::Generator {
                    ports: load_net_pairs(&ports, &format!("{variant_path}.ports"))?,
                    args: GeneratorArgs::load(&args, &format!("{variant_path}.args"), variables)?,
                })
            }
            "vsc" => {
                let (ac_ports, dc_port, args) = record_fields!(
                    &payload,
                    &variant_path,
                    required [ac_ports, dc_port, args],
                    optional []
                )?;
                Ok(ElementPrimitive::Vsc {
                    ac_ports: load_net_pairs(&ac_ports, &format!("{variant_path}.ac_ports"))?,
                    dc_port: load_net_pair(&dc_port, &format!("{variant_path}.dc_port"))?,
                    args: VscArgs::load(&args, &format!("{variant_path}.args"), variables)?,
                })
            }
            "lcc" => {
                let (ac_ports, dc_port, args) = record_fields!(
                    &payload,
                    &variant_path,
                    required [ac_ports, dc_port, args],
                    optional []
                )?;
                Ok(ElementPrimitive::Lcc {
                    ac_ports: load_net_pairs(&ac_ports, &format!("{variant_path}.ac_ports"))?,
                    dc_port: load_net_pair(&dc_port, &format!("{variant_path}.dc_port"))?,
                    args: LccArgs::load(&args, &format!("{variant_path}.args"), variables)?,
                })
            }
            "ground" => {
                let (resistance, net) = record_fields!(
                    &payload,
                    &variant_path,
                    required [resistance, net],
                    optional []
                )?;
                Ok(ElementPrimitive::Ground {
                    resistance: scalar(
                        &resistance,
                        &format!("{variant_path}.resistance"),
                        Type::F64,
                    )?,
                    net: load_internal_net(&net, &format!("{variant_path}.net"))?,
                })
            }
            _ => Err(node.error(format!(
                "{path}: unknown variant `{variant}` of `ElementPrimitive`"
            ))),
        }
    }
}

fn load_net_pair(
    node: &NodeCursor<'_>,
    path: &str,
) -> Result<(InternalNet, InternalNet), PackError> {
    let items = crate::read_at(node, path, node.sequence())?;
    if items.len() != 2 {
        return Err(node.error(format!(
            "{path}: expected a two-element sequence of internal nets"
        )));
    }
    Ok((
        load_internal_net(&items[0], &format!("{path}[0]"))?,
        load_internal_net(&items[1], &format!("{path}[1]"))?,
    ))
}

impl GeneratorArgs {
    /// Loads one generator argument record.
    pub fn load(
        node: &NodeCursor<'_>,
        path: &str,
        variables: &[Variable],
    ) -> Result<GeneratorArgs, PackError> {
        let (flux, p, j, d, k_g, p_m, t_max, omega_ref, freq_weight) = record_fields!(
            node,
            path,
            required [flux, p, j, d, k_g, p_m, t_max, omega_ref, freq_weight],
            optional []
        )?;
        let f64_field = |node: &NodeCursor<'_>, name: &str| {
            Function::load(
                node,
                &format!("{path}.{name}"),
                variables,
                false,
                false,
                Expected::Value(Type::F64),
            )
        };
        Ok(GeneratorArgs {
            flux: f64_field(&flux, "flux")?,
            p: Function::load(
                &p,
                &format!("{path}.p"),
                variables,
                false,
                false,
                Expected::Value(Type::U32),
            )?,
            j: f64_field(&j, "j")?,
            d: f64_field(&d, "d")?,
            k_g: f64_field(&k_g, "k_g")?,
            p_m: f64_field(&p_m, "p_m")?,
            t_max: f64_field(&t_max, "t_max")?,
            omega_ref: f64_field(&omega_ref, "omega_ref")?,
            freq_weight: f64_field(&freq_weight, "freq_weight")?,
        })
    }
}

impl VscArgs {
    /// Loads one VSC argument record.
    pub fn load(
        node: &NodeCursor<'_>,
        path: &str,
        variables: &[Variable],
    ) -> Result<VscArgs, PackError> {
        let (beta, k_i, tau_i, p_max, i_max, p_loss, u_dc_ref, q_ref, k_aw) = record_fields!(
            node,
            path,
            required [beta, k_i, tau_i, p_max, i_max, p_loss, u_dc_ref, q_ref, k_aw],
            optional []
        )?;
        let field = |node: &NodeCursor<'_>, name: &str| {
            Function::load(
                node,
                &format!("{path}.{name}"),
                variables,
                false,
                false,
                Expected::Value(Type::F64),
            )
        };
        Ok(VscArgs {
            beta: field(&beta, "beta")?,
            k_i: field(&k_i, "k_i")?,
            tau_i: field(&tau_i, "tau_i")?,
            p_max: field(&p_max, "p_max")?,
            i_max: field(&i_max, "i_max")?,
            p_loss: field(&p_loss, "p_loss")?,
            u_dc_ref: field(&u_dc_ref, "u_dc_ref")?,
            q_ref: field(&q_ref, "q_ref")?,
            k_aw: field(&k_aw, "k_aw")?,
        })
    }
}

impl LccArgs {
    /// Loads one LCC argument record.
    pub fn load(
        node: &NodeCursor<'_>,
        path: &str,
        variables: &[Variable],
    ) -> Result<LccArgs, PackError> {
        let (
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
        ) = record_fields!(
            node,
            path,
            required [
                n_bridges, alpha_min, alpha_max, i_max, p_loss, gamma_ref, i_d_ref, k_r, beta_r,
                k_aw, inverter
            ],
            optional []
        )?;
        let f64_field = |node: &NodeCursor<'_>, name: &str| {
            Function::load(
                node,
                &format!("{path}.{name}"),
                variables,
                false,
                false,
                Expected::Value(Type::F64),
            )
        };
        Ok(LccArgs {
            n_bridges: Function::load(
                &n_bridges,
                &format!("{path}.n_bridges"),
                variables,
                false,
                false,
                Expected::Value(Type::U32),
            )?,
            alpha_min: f64_field(&alpha_min, "alpha_min")?,
            alpha_max: f64_field(&alpha_max, "alpha_max")?,
            i_max: f64_field(&i_max, "i_max")?,
            p_loss: f64_field(&p_loss, "p_loss")?,
            gamma_ref: f64_field(&gamma_ref, "gamma_ref")?,
            i_d_ref: f64_field(&i_d_ref, "i_d_ref")?,
            k_r: f64_field(&k_r, "k_r")?,
            beta_r: f64_field(&beta_r, "beta_r")?,
            k_aw: f64_field(&k_aw, "k_aw")?,
            inverter: Function::load(
                &inverter,
                &format!("{path}.inverter"),
                variables,
                false,
                false,
                Expected::Value(Type::Bool),
            )?,
        })
    }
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

impl SemanticHash for PortDef {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        self.sorted_nets().semantic_hash(state);
    }
}

impl PortDef {
    /// Loads one port record. `nets` is a sequence of internal-net indices.
    pub fn load(node: &NodeCursor<'_>, path: &str) -> Result<PortDef, PackError> {
        let (nets,) = record_fields!(node, path, required [nets], optional [])?;
        let nets_path = format!("{path}.nets");
        let items = crate::read_at(&nets, &nets_path, nets.sequence())?;
        let mut set = HashSet::new();
        for (index, item) in items.iter().enumerate() {
            let item_path = format!("{nets_path}[{index}]");
            set.insert(load_internal_net(item, &item_path)?);
        }
        Ok(PortDef { nets: set })
    }
}

impl SourceForm {
    /// Loads one source form variant name.
    pub fn load(node: &NodeCursor<'_>, path: &str) -> Result<SourceForm, PackError> {
        let text = crate::read_at(node, path, node.string())?;
        match text {
            "voltage" => Ok(SourceForm::Voltage),
            "current" => Ok(SourceForm::Current),
            _ => Err(node.error(format!("{path}: unknown variant `{text}` of `SourceForm`"))),
        }
    }
}

fn load_internal_net(node: &NodeCursor<'_>, path: &str) -> Result<InternalNet, PackError> {
    Ok(InternalNet::new(crate::read_at(node, path, node.u16())?))
}

fn load_net_pairs(
    node: &NodeCursor<'_>,
    path: &str,
) -> Result<Vec<(InternalNet, InternalNet)>, PackError> {
    let items = crate::read_at(node, path, node.sequence())?;
    let mut pairs = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        let pair = crate::read_at(item, &item_path, item.sequence())?;
        if pair.len() != 2 {
            return Err(item.error(format!(
                "{item_path}: expected a two-element sequence of internal nets"
            )));
        }
        pairs.push((
            load_internal_net(&pair[0], &format!("{item_path}[0]"))?,
            load_internal_net(&pair[1], &format!("{item_path}[1]"))?,
        ));
    }
    Ok(pairs)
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
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveSemanticHash)]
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

impl ElementDef {
    /// Loads one element definition record. Parameter declarations are read
    /// before expressions so the expression variables follow declaration
    /// order regardless of the written field order.
    pub fn load(
        node: &NodeCursor<'_>,
        path: &str,
        tags: Option<&Registry<TagDef>>,
    ) -> Result<ElementDef, PackError> {
        let (bounding_box, tag_set, ports, waypoint_count, params, primitives, outputs) = record_fields!(
            node,
            path,
            required [
                bounding_box,
                tags,
                ports,
                waypoint_count,
                params,
                primitives,
                outputs
            ],
            optional []
        )?;
        let bounding_box = BoundingBox::load(&bounding_box, &format!("{path}.bounding_box"))?;
        let tags = super::tag::load_tag_set(&tag_set, &format!("{path}.tags"), tags)?;
        let port_nodes = crate::read_at(&ports, &format!("{path}.ports"), ports.sequence())?;
        let mut loaded_ports = Vec::with_capacity(port_nodes.len());
        for (index, item) in port_nodes.iter().enumerate() {
            loaded_ports.push(PortDef::load(item, &format!("{path}.ports[{index}]"))?);
        }
        let waypoint_count = crate::read_at(
            &waypoint_count,
            &format!("{path}.waypoint_count"),
            waypoint_count.u32(),
        )?;
        let param_nodes = crate::read_at(&params, &format!("{path}.params"), params.sequence())?;
        let mut loaded_params = Vec::with_capacity(param_nodes.len());
        for (index, item) in param_nodes.iter().enumerate() {
            loaded_params.push(ParamDef::load(item, &format!("{path}.params[{index}]"))?);
        }
        let variables = parameter_variables(
            loaded_params
                .iter()
                .map(|param| (param.name.as_str(), param.typ)),
        );
        let primitive_nodes = crate::read_at(
            &primitives,
            &format!("{path}.primitives"),
            primitives.sequence(),
        )?;
        let mut loaded_primitives = Vec::with_capacity(primitive_nodes.len());
        for (index, item) in primitive_nodes.iter().enumerate() {
            loaded_primitives.push(ElementPrimitive::load(
                item,
                &format!("{path}.primitives[{index}]"),
                &variables,
            )?);
        }
        let output_nodes =
            crate::read_at(&outputs, &format!("{path}.outputs"), outputs.sequence())?;
        let mut loaded_outputs = Vec::with_capacity(output_nodes.len());
        for (index, item) in output_nodes.iter().enumerate() {
            loaded_outputs.push(OutputDef::load(
                item,
                &format!("{path}.outputs[{index}]"),
                &variables,
                false,
            )?);
        }
        Ok(ElementDef {
            bounding_box,
            tags,
            ports: loaded_ports,
            waypoint_count,
            params: loaded_params,
            primitives: loaded_primitives,
            outputs: loaded_outputs,
        })
    }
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
#[derive(Clone, Debug, PartialEq, DeriveEncode)]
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

impl<
        C: RegistryCodec<L10nKey>
            + RegistryCodec<OneLineModelDef>
            + RegistryCodec<Model3DDef>
            + ?Sized,
    > Decode<C> for ElementMeta
{
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "ElementMeta")?;
        if !Decoder::field(decoder, "name")? {
            return Err(CodecError::invalid("missing field `name`"));
        }
        let name = decoder.decode::<RegistryId<L10nKey>, C>(ctx)?;
        if !Decoder::field(decoder, "desc")? {
            return Err(CodecError::invalid("missing field `desc`"));
        }
        let desc = decoder.decode::<RegistryId<L10nKey>, C>(ctx)?;
        let one_line_model = if Decoder::field(decoder, "one_line_model")? {
            decoder.decode::<Option<RegistryKey<OneLineModelDef>>, C>(ctx)?
        } else {
            None
        };
        let model = if Decoder::field(decoder, "model")? {
            decoder.decode::<Option<RegistryKey<Model3DDef>>, C>(ctx)?
        } else {
            None
        };
        Decoder::end_struct(decoder)?;
        ElementMeta::finish(name, desc, one_line_model, model).map_err(CodecError::invalid)
    }
}

impl ElementMeta {
    /// Loads one element metadata entry from a record node.
    pub fn load(
        node: &NodeCursor<'_>,
        path: &str,
        l10n: &Registry<L10nKey>,
        one_line_model: &Registry<OneLineModelDef>,
        model: &Registry<Model3DDef>,
    ) -> Result<ElementMeta, PackError> {
        let (name_node, desc_node, one_line_model_node, model_node) = record_fields!(
            node,
            path,
            required [name, desc],
            optional [one_line_model, model]
        )?;
        let name = super::load_registry_id::<L10nKey>(
            &name_node,
            &format!("{path}.name"),
            Some(l10n),
            "l10n",
        )?;
        let desc = super::load_registry_id::<L10nKey>(
            &desc_node,
            &format!("{path}.desc"),
            Some(l10n),
            "l10n",
        )?;
        let one_line_model_key = match &one_line_model_node {
            Some(cursor) => load_optional_model_key(cursor, &format!("{path}.one_line_model"))?,
            None => None,
        };
        let model_key = match &model_node {
            Some(cursor) => load_optional_model_key(cursor, &format!("{path}.model"))?,
            None => None,
        };
        let meta = ElementMeta::finish(name, desc, one_line_model_key, model_key)
            .map_err(|message| node.error(format!("{path}: {message}")))?;
        if let Err((field, message)) = meta.check(l10n, one_line_model, model) {
            let message = match field {
                Some(field) => format!("{path}.{field}: {message}"),
                None => format!("{path}: {message}"),
            };
            let error_node = match field {
                Some("name") => Some(&name_node),
                Some("desc") => Some(&desc_node),
                Some("one_line_model") => one_line_model_node.as_ref(),
                Some("model") => model_node.as_ref(),
                _ => None,
            };
            return Err(match error_node {
                Some(cursor) => cursor.error(message),
                None => node.error(message),
            });
        }
        Ok(meta)
    }

    /// Shared construction and derived-field finish of one metadata entry.
    pub(crate) fn finish(
        name: RegistryId<L10nKey>,
        desc: RegistryId<L10nKey>,
        one_line_model: Option<RegistryKey<OneLineModelDef>>,
        model: Option<RegistryKey<Model3DDef>>,
    ) -> Result<ElementMeta, Box<str>> {
        Ok(ElementMeta {
            name,
            desc,
            one_line_model,
            model,
        })
    }

    /// Shared cross-table check of the localization slots and model
    /// references. The field names identify where a handwritten loader should
    /// attach the error.
    pub(crate) fn check(
        &self,
        l10n: &Registry<L10nKey>,
        one_line_model: &Registry<OneLineModelDef>,
        model: &Registry<Model3DDef>,
    ) -> Result<(), (Option<&'static str>, Box<str>)> {
        if l10n.get(self.name).is_none() {
            return Err((
                Some("name"),
                format!(
                    "localization slot {} is outside the l10n table",
                    self.name.index()
                )
                .into_boxed_str(),
            ));
        }
        if l10n.get(self.desc).is_none() {
            return Err((
                Some("desc"),
                format!(
                    "localization slot {} is outside the l10n table",
                    self.desc.index()
                )
                .into_boxed_str(),
            ));
        }
        if let Some(key) = &self.one_line_model {
            if one_line_model.find(key.as_str()).is_none() {
                return Err((
                    Some("one_line_model"),
                    format!("missing single-line model `{}`", key.as_str()).into_boxed_str(),
                ));
            }
        }
        if let Some(key) = &self.model {
            if model.find(key.as_str()).is_none() {
                return Err((
                    Some("model"),
                    format!("missing 3D model `{}`", key.as_str()).into_boxed_str(),
                ));
            }
        }
        Ok(())
    }
}

fn load_optional_model_key<T>(
    node: &NodeCursor<'_>,
    path: &str,
) -> Result<Option<RegistryKey<T>>, PackError> {
    match node.kind() {
        NodeKind::Str => {
            let text = super::load_string(node, path)?;
            if text == "none" {
                Ok(None)
            } else if text.is_empty() {
                Err(node.error(format!("{path}: registry key is empty")))
            } else {
                Ok(Some(RegistryKey::from_str(text)))
            }
        }
        NodeKind::Records => {
            let (variant, payload) = crate::load_enum_variant(node, path, "Option")?;
            match variant.as_ref() {
                "some" => Ok(Some(super::load_registry_key(
                    &payload,
                    &format!("{path}.some"),
                )?)),
                "none" => Ok(None),
                other => Err(node.error(format!("{path}: unknown variant `{other}` of `Option`"))),
            }
        }
        _ => Err(node.error(format!(
            "{path}: expected a model key string, `none` or a single-key `Option` mapping"
        ))),
    }
}

/// Variants are numbered in declaration order:
/// `Resistor = 0`, `Capacitor = 1`, `MutualNetwork = 2`,
/// `ResistorNetwork = 3`, `Source = 4`, `Generator = 5`, `Vsc = 6`,
/// `Lcc = 7`, `Ground = 8`.

/// Encodes the internal networks through [`PortDef::sorted_nets`] so the byte
/// form does not depend on hash iteration order.

impl<C: RegistryCodec<TagDef> + RegistryCodec<L10nKey> + ?Sized> Decode<C> for ElementDef {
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
        if !Decoder::field(decoder, "primitives")? {
            return Err(CodecError::invalid("missing field `primitives`"));
        }
        let primitives = decoder.decode::<Vec<ElementPrimitive>, C>(ctx)?;
        if !Decoder::field(decoder, "outputs")? {
            return Err(CodecError::invalid("missing field `outputs`"));
        }
        let outputs = decoder.decode::<Vec<OutputDef>, C>(ctx)?;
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
