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
//! * every [`ElementPrimitive`] references an [`InternalNet`] that the builder
//!   actually creates;
//! * every expression's formal arguments resolve against the definition's
//!   parameters or declared outputs, and its result type matches the field it
//!   fills.
//!
//! Resource-level checks (the symbol and model of the element's key exist, their
//! anchor counts match `ports`, and a symbol variant is always renderable) are
//! the client's binding checks, not behavior-pack validation.

use std::collections::HashSet;

use crate::expression::Function;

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

/// One primitive of an element definition.
///
/// Electrical variants mirror the built-in variants of `ccineud-core` and are
/// turned into one core element each; the expression parameters are evaluated
/// when the object is placed and when a parameter changes. Structural variants
/// are interpreted by main and never reach the core as elements.
///
/// Every primitive that touches the outside world must go through a declared
/// [`PortDef`]; a primitive that references an undeclared internal net is a
/// content error.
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
    Source {
        /// Voltage or current.
        form: SourceForm,
        /// DC-channel waveform expression, if any.
        dc: Option<Function>,
        /// AC-channel waveform expression, if any.
        ac: Option<Function>,
        /// Positive internal port.
        in_port: InternalNet,
        /// Return internal port.
        out_port: InternalNet,
    },
    /// Synchronous generator interface device.
    Generator {
        /// Input port.
        input_port: InternalNet,
        /// Output port.
        output_port: InternalNet,
        /// Positional electrical arguments.
        args: Function,
    },
    /// Voltage-source converter interface device.
    Vsc {
        /// Input port.
        in_port: InternalNet,
        /// Output port.
        out_port: InternalNet,
        /// Positional electrical arguments.
        args: Function,
    },
    /// Line-commutated converter interface device.
    Lcc {
        /// Input port.
        in_port: InternalNet,
        /// Output port.
        out_port: InternalNet,
        /// Positional electrical arguments.
        args: Function,
    },
    /// Constant-power load between two internal ports.
    ///
    /// The active and reactive powers are expression programs over the
    /// definition's parameters. The game layer adapts this primitive to a core
    /// dynamic element, so the load stays constant-power when its terminal
    /// voltage changes.
    Load {
        /// Active power in watt.
        p: Function,
        /// Reactive power in var; positive is inductive.
        q: Function,
        /// First internal port.
        in_port: InternalNet,
        /// Second internal port.
        out_port: InternalNet,
    },
    /// Structural: grounding point of an internal network.
    Ground {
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

/// One element definition.
///
/// Instances are placed by referencing this definition, filling in the parameter
/// values and connecting the external ports.
///
/// The port list is fixed by the definition: there is no dimension table or
/// per-instance port count. A device with a different terminal count or phase
/// count is a different definition, and a bus that needs more taps is built by
/// chaining several fixed-port bus elements with wires or a tie breaker.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementDef {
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
    /// Output columns in frame order.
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
        let _ = self;
        todo!("scan the primitives and the port groups for the largest internal net index")
    }

    /// Number of electrical primitives, i.e. the length of the core binding
    /// vector of one instance.
    ///
    /// Structural primitives ([`ElementPrimitive::Ground`]) are interpreted by
    /// main and produce no core element, so they do not occupy a binding slot.
    pub fn electrical_primitive_count(&self) -> usize {
        let _ = self;
        todo!("count the non-structural primitives")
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
