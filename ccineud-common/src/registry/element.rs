//! SCAFFOLDING ITEM
//!
//! Element definitions: how one kind of power-grid device is built from
//! electrical primitives and structural primitives, what parameters and state it
//! exposes, and which symbol and 3D model represent it.
//!
//! A definition is *content*: `ccineud-main` interprets it, `ccineud-render` only
//! sees [`ElementVisual`]. Electrical primitives name a built-in variant of
//! `ccineud-core`; structural primitives (ports, internal networks, taps,
//! grounding points) are interpreted by main. Main compiles
//! definition × dimension table into a build plan and assembles the object.
//!
//! Invariants enforced by [`crate::registry::Registries::validate`]:
//! * every [`ElementPrimitive`] references a [`InternalPort`] declared in
//!   [`ElementDef::ports`];
//! * every expression only names parameters, state variables and dimensions
//!   declared by the same definition;
//! * `ports.len()` matches the number of symbol anchors and the number of model
//!   terminal anchors;
//! * the first variant of a symbol has no selector, so it is always renderable.

use std::collections::HashSet;

use super::expression::{Expr, Symbol};
use super::model::ModelDef;
use super::param::{ParamDef, ParamSet};
use super::symbol::OneLineSymbolDef;
pub use super::L10nKey;
use super::RegistryKey;

/// SCAFFOLDING ITEM
///
/// Index of an internal (definition-local) port, as used by
/// [`ElementPrimitive`] and [`PortDef`].
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct InternalPort(u16);

impl InternalPort {
    /// SCAFFOLDING ITEM
    ///
    /// Builds an index.
    pub const fn new(index: u16) -> InternalPort {
        InternalPort(index)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Raw index.
    pub const fn index(self) -> u16 {
        self.0
    }
}

/// SCAFFOLDING ITEM
///
/// Index of an internal electrical network inside one element definition.
///
/// Structural primitives wire external ports and device primitives together
/// through internal networks; the casing of the device (which terminals are
/// galvanically tied) is thus expressed in content, not in main.
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct InternalNet(u16);

impl InternalNet {
    /// SCAFFOLDING ITEM
    ///
    /// Builds an index.
    pub const fn new(index: u16) -> InternalNet {
        InternalNet(index)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Raw index.
    pub const fn index(self) -> u16 {
        self.0
    }
}

/// SCAFFOLDING ITEM
///
/// Whether a source primitive drives a voltage or a current.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourceForm {
    /// Ideal voltage source.
    Voltage,
    /// Ideal current source.
    Current,
}

/// SCAFFOLDING ITEM
///
/// One primitive of an element definition.
///
/// Electrical variants mirror the built-in variants of `ccineud-core` and are
/// turned into one core element each; the expression parameters are evaluated
/// when the object is placed and when a parameter changes. Structural variants
/// are interpreted by main and never reach the core as elements.
///
/// Every primitive that touches the outside world must go through a declared
/// [`PortDef`]; a primitive that references an undeclared port is a content
/// error.
#[derive(Clone, Debug, PartialEq)]
pub enum ElementPrimitive {
    /// Ideal resistor between two internal ports.
    Resistor {
        /// Resistance in ohm.
        r: Expr,
        /// First internal port.
        in_port: InternalPort,
        /// Second internal port.
        out_port: InternalPort,
    },
    /// Ideal capacitor between two internal ports.
    Capacitor {
        /// Capacitance in farad.
        c: Expr,
        /// First internal port.
        in_port: InternalPort,
        /// Second internal port.
        out_port: InternalPort,
    },
    /// Resistance–mutual network; the same primitive `ccineud-core` exposes.
    ///
    /// The positional argument list is interpreted in the order documented by
    /// the core variant (winding resistances, `L0`, mutual matrix).
    MutualNetwork {
        /// First internal port.
        in_ports: InternalPort,
        /// Second internal port.
        out_port: InternalPort,
        /// Positional electrical arguments.
        args: Vec<Expr>,
    },
    /// Independent source.
    Source {
        /// Voltage or current.
        form: SourceForm,
        /// DC-channel waveform expression, if any.
        dc: Option<Expr>,
        /// AC-channel waveform expression, if any.
        ac: Option<Expr>,
        /// Positive internal port.
        in_port: InternalPort,
        /// Return internal port.
        out_port: InternalPort,
    },
    /// Synchronous generator interface device.
    Generator {
        /// Internal network the device is attached to.
        net: InternalNet,
        /// Positional electrical arguments.
        args: Vec<Expr>,
    },
    /// Voltage-source converter interface device.
    Vsc {
        /// Internal network the device is attached to.
        net: InternalNet,
        /// Positional electrical arguments.
        args: Vec<Expr>,
    },
    /// Line-commutated converter interface device.
    Lcc {
        /// Internal network the device is attached to.
        net: InternalNet,
        /// Positional electrical arguments.
        args: Vec<Expr>,
    },
    /// Structural: exposes one internal port as an external connection group.
    Port {
        /// Internal port being exposed.
        port: InternalPort,
        /// Internal network it belongs to.
        net: InternalNet,
    },
    /// Structural: ties a set of internal ports into one internal network.
    Net {
        /// Internal network.
        net: InternalNet,
        /// Ports tied together.
        ports: Vec<InternalPort>,
    },
    /// Structural: fixed-ratio tap between two internal networks.
    Tap {
        /// Internal port on the primary side.
        port: InternalPort,
        /// Internal network on the secondary side.
        net: InternalNet,
        /// Voltage ratio, primary over secondary.
        ratio: Expr,
    },
    /// Structural: grounding point of an internal network.
    Ground {
        /// Internal network being grounded.
        net: InternalNet,
    },
}

/// SCAFFOLDING ITEM
///
/// Tag definition: a stable key plus its displayed description.
///
/// Tags are the only dispatch mechanism rules and the UI may use; the engine
/// never branches on the element type.
#[derive(Clone, Debug, PartialEq)]
pub struct TagDef {
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
}

/// SCAFFOLDING ITEM
///
/// An unordered set of tag handles.
///
/// Iteration order is insertion-defined and therefore not stable; code that
/// hashes or serializes a tag set must sort the handles by index first
/// ([`TagSet::sorted`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagSet(HashSet<RegistryKey<TagDef>>);

impl TagSet {
    /// SCAFFOLDING ITEM
    ///
    /// An empty set.
    pub fn new() -> TagSet {
        TagSet(HashSet::new())
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds a tag.
    pub fn insert(&mut self, tag: RegistryKey<TagDef>) {
        self.0.insert(tag);
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the set contains a tag.
    pub fn contains(&self, tag: RegistryKey<TagDef>) -> bool {
        self.0.contains(&tag)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Number of tags.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Handles in ascending index order, the deterministic form used by hashing,
    /// serialization and diagnostics.
    pub fn sorted(&self) -> Vec<RegistryKey<TagDef>> {
        let mut tags: Vec<RegistryKey<TagDef>> = self.0.iter().copied().collect();
        tags.sort_by_key(|tag| tag.index());
        tags
    }
}

/// SCAFFOLDING ITEM
///
/// One external connection group of an element: the set of internal ports that
/// are galvanically tied together.
///
/// The order of [`ElementDef::ports`] is the terminal order used by the
/// simulation, the symbol anchors and the model anchors. A group with a single
/// internal port is the common case; a group with several ports models a device
/// whose phases share a casing node.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortDef(HashSet<InternalPort>);

impl PortDef {
    /// SCAFFOLDING ITEM
    ///
    /// An empty group.
    pub fn new() -> PortDef {
        PortDef(HashSet::new())
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds an internal port to the group.
    pub fn insert(&mut self, port: InternalPort) {
        self.0.insert(port);
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the group contains the internal port.
    pub fn contains(&self, port: InternalPort) -> bool {
        self.0.contains(&port)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Number of internal ports in the group.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the group is empty (a degenerate but representable definition).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Members in ascending index order (deterministic form).
    pub fn sorted(&self) -> Vec<InternalPort> {
        let mut ports: Vec<InternalPort> = self.0.iter().copied().collect();
        ports.sort_by_key(|port| port.index());
        ports
    }
}

/// SCAFFOLDING ITEM
///
/// A dimension of an element definition: a small integer that scales the
/// structure, for example the number of generator poles or windings.
///
/// Main expands definition × dimension into the build plan; the dimension value
/// is also readable from expressions through [`Expr::Dim`].
#[derive(Clone, Debug, PartialEq)]
pub struct DimDef {
    /// Stable key.
    pub key: Symbol,
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Default value of a freshly placed object.
    pub default: u32,
    /// Smallest legal value.
    pub min: u32,
    /// Largest legal value.
    pub max: u32,
}

/// SCAFFOLDING ITEM
///
/// A state variable: a value derived from the object's parameters and from the
/// simulation snapshot, exposed to rules, to symbol variant selectors and to the
/// UI.
///
/// State values are recomputed by main after every accepted step; render never
/// evaluates them, it only reads the resulting values from the snapshot (the
/// symbol variant selector is the one expression render evaluates, against those
/// values).
#[derive(Clone, Debug, PartialEq)]
pub struct StateVarDef {
    /// Stable key.
    pub key: Symbol,
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Expression computing the value.
    pub expr: Expr,
    /// Unit symbol, for example `"kV"`; presentation only.
    pub unit: Option<Box<str>>,
}

/// SCAFFOLDING ITEM
///
/// One element definition.
///
/// Instances are placed by referencing this definition, filling in the
/// parameter values and connecting the external ports.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Tags for rule and UI dispatch.
    pub tags: TagSet,
    /// External connection groups, in terminal order.
    pub ports: Vec<PortDef>,
    /// Electrical and structural primitives.
    pub primitives: Vec<ElementPrimitive>,
    /// Parameters.
    pub params: Vec<ParamDef>,
    /// Derived state variables.
    pub state: Vec<StateVarDef>,
    /// Structural dimensions.
    pub dims: Vec<DimDef>,
    /// Single-line symbol.
    pub symbol: RegistryKey<OneLineSymbolDef>,
    /// 3D model.
    pub model: RegistryKey<ModelDef>,
}

impl ElementDef {
    /// SCAFFOLDING ITEM
    ///
    /// Number of external connection groups, i.e. how many terminals an instance
    /// exposes to the net model.
    pub fn port_count(&self) -> u32 {
        self.ports.len() as u32
    }

    /// SCAFFOLDING ITEM
    ///
    /// Parameter declaration by stable key.
    pub fn param(&self, key: &Symbol) -> Option<&ParamDef> {
        self.params.iter().find(|param| &param.key == key)
    }

    /// SCAFFOLDING ITEM
    ///
    /// State variable declaration by stable key.
    pub fn state_var(&self, key: &Symbol) -> Option<&StateVarDef> {
        self.state.iter().find(|state| &state.key == key)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Dimension declaration by stable key.
    pub fn dim(&self, key: &Symbol) -> Option<&DimDef> {
        self.dims.iter().find(|dim| &dim.key == key)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Default parameter set of a freshly placed instance.
    pub fn default_params(&self) -> ParamSet {
        ParamSet::defaults(&self.params)
    }

    /// SCAFFOLDING ITEM
    ///
    /// The render-facing projection.
    pub fn visual(&self) -> ElementVisual {
        ElementVisual {
            name: self.name,
            desc: self.desc,
            tags: self.tags.clone(),
            ports: self.ports.clone(),
            symbol: self.symbol,
            model: self.model,
        }
    }
}

/// SCAFFOLDING ITEM
///
/// The part of an [`ElementDef`] that render is allowed to see.
///
/// Built in lockstep with [`crate::registry::Registries::element_def`], so
/// `RegistryKey::<ElementDef>::cast::<ElementVisual>()` addresses the matching
/// entry.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementVisual {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Tags for UI grouping and filtering.
    pub tags: TagSet,
    /// External connection groups, used to lay out connection previews.
    pub ports: Vec<PortDef>,
    /// Single-line symbol.
    pub symbol: RegistryKey<OneLineSymbolDef>,
    /// 3D model.
    pub model: RegistryKey<ModelDef>,
}
