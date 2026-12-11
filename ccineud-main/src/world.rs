use std::collections::{BTreeMap, BTreeSet};

use ccineud_common::expression::{EvalScope, FormalArg, Function, ParamSource, Value as ExprValue};
use ccineud_common::proto::s2c::DiagnosticWire;
use ccineud_common::proto::DocumentIds;
use ccineud_common::registry::element::{ElementDef, ElementPrimitive, InternalNet};
use ccineud_common::world::{Element, ElementPortRef, Line, Net, World};
use ccineud_core::config::{Config, ConfigError};
use ccineud_core::diag::{Diagnostic, Diagnostics, IssueCode};
use ccineud_core::linalg::Mat;
use ccineud_core::model::{
    Element as CoreElement, ElementData, Generator, Lcc, Netlist, Node as CoreNode, Vsc,
};
use ccineud_core::run::RunError;
use ccineud_core::scheme::Scheme;
use ccineud_core::world::{Circuit, CompileError, DirtyLevel, EditReport, RestoreError, StateInfo};
use ccineud_util::id::Id;
use ccineud_util::io::{Error as CodecError, Read, Write};

/// Core counterpart of one element instance.
///
/// The vectors are positional and follow the definition, never the arena slot:
/// `prim_element` has one entry per *electrical* primitive (structural
/// primitives such as grounding occupy no slot),
/// [`ccineud_common::registry::element::ElementDef::electrical_primitive_count`]
/// gives its length; `net_node` has one entry per internal network, indexed by
/// [`ccineud_common::registry::element::InternalNet::index`]; `port_node` has one
/// entry per external port; `ground` holds the grounding resistor each
/// structural ground primitive produces. Re-assembling the element must not
/// permute these vectors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ElementBinds {
    /// Core element of each electrical primitive, in definition order.
    pub prim_element: Vec<Id<CoreElement>>,
    /// Core node of each internal network, indexed by `InternalNet::index`.
    pub net_node: Vec<Id<CoreNode>>,
    /// Core node of each external port group.
    pub port_node: Vec<Id<CoreNode>>,
    /// Core resistor of each structural grounding primitive, in definition
    /// order. Each one connects the node of the grounded internal network to the
    /// shared earth node.
    pub ground: Vec<Id<CoreElement>>,
}

/// Core counterpart of one line instance.
///
/// A line expands into its own branch elements, including the π-model shunt
/// branches of both endpoints and their grounding resistors. Multi-conductor
/// lines are separate [`Line`] objects; there is no group handle shared between
/// them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineBinds {
    /// Core branch elements of the line: the series branch elements, then the
    /// shunt capacitor networks of the two endpoints in endpoint order.
    pub branches: Vec<Id<CoreElement>>,
    /// Core grounding resistor of each endpoint's shunt-capacitor reference
    /// node, in endpoint order (from, to).
    pub ground: Vec<Id<CoreElement>>,
}

/// Correspondence between the shared object world and the compiled circuit.
///
/// The shared world addresses objects by its local arena handles; the core
/// netlist addresses them by [`Id<CoreElement>`] and [`Id<CoreNode>`]. Main owns
/// this map because it builds both from the same
/// [`ccineud_common::world::World`]; render never sees it. A core element
/// without an entry has no world counterpart, which is legal: the compiler and
/// the runtime builder may add internal helpers. Grounding resistors are such
/// helpers, but they are still bound to the element or line that owns them
/// through [`ElementBinds::ground`] / [`LineBinds::ground`].
///
/// The map is built together with the circuit when the document is inserted, and
/// patched locally by the [`WorldCircuit`] assembly methods when one element,
/// one line or one net changes. A patch and the circuit edit it belongs to are
/// applied in the same call, so no caller observes a circuit with stale
/// bindings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CircuitBindings {
    /// Bindings of every world element the circuit models.
    pub elements: BTreeMap<Id<Element>, ElementBinds>,
    /// Bindings of every world line the circuit models.
    pub lines: BTreeMap<Id<Line>, LineBinds>,
    /// Core node of every world net.
    ///
    /// A net is one electrical node of the world model; connecting two ports
    /// merges nets, disconnecting splits one. Several world nets may map to the
    /// same core node when an element internally shorts its ports: the values of
    /// this map are allowed to repeat. Ports that share an element-private node
    /// also share the same `Id<CoreNode>` in `ElementBinds::port_node`.
    pub nets: BTreeMap<Id<Net>, Id<CoreNode>>,
}

/// One group of refreshed terminal outputs and the world object that owns them.
///
/// Values are terminal-major, six per terminal:
/// `[u_dc, u_ac_re, u_ac_im, i_dc, i_ac_re, i_ac_im]`. An element contributes
/// one terminal per external port; a line contributes its two endpoints. The
/// bindings are the only way from a core node or element back to the world
/// object, and the wire identity of that object belongs to the session, not
/// here.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputColumn {
    /// World object the values describe.
    pub target: OutputTarget,
    /// Terminal-major values, six per terminal.
    pub values: Vec<f64>,
}

/// World object one [`OutputColumn`] addresses.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OutputTarget {
    /// An element instance.
    Element(Id<Element>),
    /// A line instance.
    Line(Id<Line>),
    /// A world net; reserved for diagnostics, frames do not emit net columns.
    Net(Id<Net>),
}

/// Failure to rebuild a [`WorldCircuit`] from its saved configuration and state.
#[derive(Clone, Debug, PartialEq)]
pub enum CircuitLoadError<E> {
    /// The configuration or state bytes could not be decoded.
    Codec(CodecError<E>),
    /// The decoded configuration fails [`Config::validate`].
    Config(ConfigError),
    /// The rebuilt circuit was rejected by the core: the netlist, the
    /// initial-value plan or the saved state does not match.
    Core(RestoreError),
}

impl<E: core::fmt::Debug> core::fmt::Display for CircuitLoadError<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CircuitLoadError::Codec(error) => write!(f, "core state is malformed: {error:?}"),
            CircuitLoadError::Config(error) => {
                write!(f, "core configuration is invalid: {error}")
            }
            CircuitLoadError::Core(error) => {
                write!(f, "the core rejected the rebuilt circuit ({error})")
            }
        }
    }
}

/// Failure to build a [`WorldCircuit`] from the shared world.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CircuitBuildError {
    /// The world's content could not be assembled into the core netlist.
    Content(Diagnostics),
    /// The configuration fails [`Config::validate`].
    Config(ConfigError),
    /// The core rejected the committed netlist or the initial-value plan.
    Compile(CompileError),
}

impl core::fmt::Display for CircuitBuildError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CircuitBuildError::Content(diagnostics) => write!(
                f,
                "the world content cannot be assembled into a circuit ({} diagnostic(s))",
                diagnostics.len()
            ),
            CircuitBuildError::Config(error) => {
                write!(f, "invalid simulation configuration: {error}")
            }
            CircuitBuildError::Compile(error) => error.fmt(f),
        }
    }
}

/// Failure of one adaptive [`WorldCircuit::advance`].
///
/// `Ok` from `advance` means exactly the requested `dt` was advanced. On
/// failure the circuit is already committed at the state reached after
/// `advanced` seconds, so the caller must add that time to its own clock
/// before faulting the document.
#[derive(Clone, Debug, PartialEq)]
pub enum AdvanceError {
    /// A step failed with an error that retrying cannot fix.
    Failed {
        /// Simulation time accepted by the sub-steps before the failure.
        advanced: f64,
        /// Core error of the failed attempt.
        error: RunError,
    },
    /// The retry budget was exhausted for one segment.
    Exhausted {
        /// Simulation time accepted by the sub-steps before the failure.
        advanced: f64,
        /// Retries spent beyond the first attempt of each segment; equals
        /// [`StepControl::max_dt_attempts`].
        retries: u32,
        /// Last core error, always [`RunError::NotConverged`].
        error: RunError,
    },
}

impl core::fmt::Display for AdvanceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            AdvanceError::Failed { advanced, error } => {
                write!(f, "the step failed after {advanced} s ({error})")
            }
            AdvanceError::Exhausted {
                advanced,
                retries,
                error,
            } => write!(
                f,
                "the step failed after {retries} retr{} and {advanced} s ({error})",
                if *retries == 1 { "y" } else { "ies" }
            ),
        }
    }
}

/// Step-control knobs copied from the game-level
/// [`Settings`](crate::settings::Settings).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct StepControl {
    /// Retries allowed after a non-converged attempt (the `target/2`,
    /// `target/3`, … sequence) in one [`WorldCircuit::advance`] call; `0`
    /// disables retries.
    pub max_dt_attempts: u32,
    /// Length of the implicit-Euler window armed by a numeric or structural
    /// commit, in simulation seconds.
    ///
    /// A non-finite or non-positive value disables the window.
    pub transient_window_s: f64,
}

/// One document's compiled circuit and the bindings that map it back to the
/// shared world.
///
/// The two products are one value on purpose: the circuit is derived data, and
/// a binding is meaningful only against the compilation it was built with, so
/// neither is handed out on its own. Everything that needs both -- assembly,
/// stepping, output values, diagnostic translation and the invariant check --
/// is a method here.
///
/// The value is built from a whole [`World`] when a document is inserted or
/// loaded, then patched locally by the assembly methods while the document
/// applies authoritative updates. Assembly only reads the world: edits are
/// applied and broadcast by the owning document, so a circuit that wrote back
/// would silently fork the mirrored world.
///
/// Invariant: whenever a method returns, the bindings and the earth node
/// describe the circuit exactly as it is; a rejected assembly leaves them
/// untouched.
#[derive(Debug)]
pub struct WorldCircuit {
    circuit: Circuit,
    bindings: CircuitBindings,
    /// Common earth node shared by every grounding resistor.
    ///
    /// Created with the first grounding branch and removed with the last one;
    /// while it exists it is the only preferred reference node. `None` means the
    /// world has no grounding point, and core chooses every island's reference
    /// itself.
    earth: Option<Id<CoreNode>>,
    /// Step-control policy copied from the game-level settings.
    step: StepControl,
    /// Integration scheme of the next accepted step.
    scheme: Scheme,
    /// Remaining implicit-Euler window in simulation seconds; `0` means the
    /// window is closed and `scheme` is `Trapezoidal`.
    scheme_window_left: f64,
    /// Whether the initial build has completed. The first commit composes the
    /// circuit instead of switching it, so it never arms the window.
    primed: bool,
}

impl WorldCircuit {
    /// Builds the circuit and the bindings of a whole world.
    ///
    /// `config` is the owning document's simulation configuration and `step` is
    /// the step-control policy copied from the game-level settings. The build
    /// validates `config` first, then reuses the incremental assembly methods
    /// instead of a second netlist builder: `Circuit::new(config)` followed by
    /// `new_net` for every world net, `new_element` for every element (with its
    /// grounding resistors), `new_line` for every line (with its shunt branches
    /// and grounding resistors), and one `commit`. The order is fixed because
    /// element assembly attaches primitives to net nodes and line assembly to
    /// port nodes; the shared earth node is created by the first grounding
    /// branch and marked as the preferred reference.
    ///
    /// Errors: an invalid configuration is [`CircuitBuildError::Config`] and is
    /// rejected before a `Circuit` exists; assembly failures are
    /// [`CircuitBuildError::Content`]; a failed final commit is
    /// [`CircuitBuildError::Compile`]. The initial commit never arms the
    /// implicit-Euler window: it composes the circuit rather than switching it.
    ///
    /// A new document's `Config::init` is empty and the behavior pack cannot
    /// declare initial values yet, so the state is `Circuit::new`'s default; no
    /// init plan is replayed here.
    pub fn new(
        world: &World,
        config: Config,
        step: StepControl,
    ) -> Result<WorldCircuit, CircuitBuildError> {
        let _ = (world, config, step);
        todo!("build the circuit with the update methods, commit it and install the step control")
    }

    /// Returns the core's current run state.
    ///
    /// The core carries no absolute time; `sim.time` is main-owned. Frames do
    /// not expose the step size or integration scheme: the UI shows simulation
    /// time and circuit state only.
    pub fn state_info(&self) -> StateInfo {
        let _ = self;
        todo!("return the core run state")
    }

    /// Returns the core's current structural diagnostics.
    ///
    /// Runs `Circuit::check_with` with the circuit's initial-value channel
    /// flags, so the block-skip decision is the one the lived circuit uses. The
    /// check only reads the netlist and therefore also works while edits are
    /// pending. The core produces no run-time warnings; a failed advance is
    /// reported as an [`AdvanceError`] instead.
    pub fn diagnostics(&self) -> Diagnostics {
        let _ = self;
        todo!("run the structural check with the circuit's init channels")
    }

    /// Encodes the core configuration and run state.
    ///
    /// The netlist is rebuilt from the world, so only the configuration and the
    /// state have to be saved. The document storage writes them after the shared
    /// document part; no intermediate document struct participates.
    pub fn save<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = (self, sink);
        todo!("encode the core configuration and run state")
    }

    /// Decodes the core configuration and run state and rebuilds the circuit.
    ///
    /// This is the open path used by the document storage: it reads exactly what
    /// [`WorldCircuit::save`] wrote, validates the decoded configuration
    /// (`CircuitLoadError::Config`), rebuilds the netlist and bindings from
    /// `world` with the same update methods as [`WorldCircuit::new`] (same order,
    /// one `commit`), then clones the netlist and passes it to
    /// [`Circuit::from_netlist_and_state`] so the run state is installed as-is.
    /// The core carries no absolute time: `sim.time` is main-owned and comes
    /// from the saved shared document part, not from the circuit. Handles do not
    /// move, so the bindings and the earth node stay valid.
    ///
    /// A codec failure, an invalid configuration or a rebuilt circuit the core
    /// rejects ([`RestoreError`]) is returned; the caller never receives a
    /// half-built circuit. The [`StepControl`] is taken from the current
    /// game-level settings and is not part of the save; the restored circuit
    /// starts in the trapezoidal scheme with the window closed.
    pub fn load<R: Read + ?Sized>(
        world: &World,
        source: &mut R,
        step: StepControl,
    ) -> Result<WorldCircuit, CircuitLoadError<R::Err>> {
        let _ = (world, source, step);
        todo!("decode and validate the configuration, rebuild the netlist and install the state")
    }

    /// Adds the core counterpart of a newly added world element.
    ///
    /// The world already holds the instance and every net it is attached to. One
    /// core node is created per element-private node slot, one core element per
    /// electrical primitive, and every primitive terminal is connected to the
    /// node of the internal network it declares. Each structural
    /// [`ccineud_common::registry::element::ElementPrimitive::Ground`] primitive
    /// produces one core resistor between the node of its internal network and
    /// the shared earth node; the earth node is created by the first such
    /// resistor and marked as the preferred reference. The resistance expression
    /// is evaluated against the instance parameters, and a zero value is an ideal
    /// contact. A port group that is already connected joins the core node of its
    /// net, which may merge two zero-impedance components; a free port group
    /// keeps a node of its own.
    pub fn new_element(&mut self, world: &World, element: Id<Element>) -> Result<(), Diagnostics> {
        let assembly = plan_element(world, element)?;
        self.install_element(world, element, assembly)
    }

    /// Updates the core counterpart of one element after its parameters
    /// changed.
    ///
    /// A parameter change may add, remove or reshape the electrical primitives,
    /// so the old primitives, nodes, grounding resistors and bindings are dropped
    /// before the instance is assembled again. The earth node is created or
    /// removed as the resulting set of grounding branches requires. The call is
    /// idempotent: it ends in exactly the state [`WorldCircuit::new_element`]
    /// would have produced for the same world.
    pub fn update_element(
        &mut self,
        world: &World,
        element: Id<Element>,
    ) -> Result<(), Diagnostics> {
        // Evaluate the whole instance before the old one is dropped, so a
        // rejected re-assembly leaves the circuit and the bindings as they were.
        let assembly = plan_element(world, element)?;
        self.delete_element(world, element)?;
        self.install_element(world, element, assembly)
    }

    /// Removes the core counterpart of a world element that was removed.
    ///
    /// Every primitive, node, grounding resistor and binding owned by the
    /// instance is dropped. Its grounding branches are removed with it; when the
    /// last grounding branch of the whole circuit disappears, the earth node is
    /// removed and the preference cleared. A net that shared a core node with one
    /// of its port groups survives: it moves to a representative node of its
    /// remaining component, so no live net keeps a dangling node.
    pub fn delete_element(
        &mut self,
        world: &World,
        element: Id<Element>,
    ) -> Result<(), Diagnostics> {
        if !self.bindings.elements.contains_key(&element) {
            return Ok(());
        }
        // Resolve every bound core terminal before anything is dropped, so the
        // re-homing below cannot fail halfway.
        let terminal_plans = self.plan_all_core_terminals(world, Some(element))?;
        let Some(binds) = self.bindings.elements.remove(&element) else {
            return Ok(());
        };
        for core in binds.prim_element.iter().chain(binds.ground.iter()) {
            if self.circuit.netlist().element(*core).is_some() {
                self.circuit.remove_element(*core);
            }
        }
        // A net or another port group may share a node this element used to
        // short: recompute each such component so the remaining world objects
        // keep exactly the connectivity the world still has.
        let mut candidates: BTreeSet<Id<CoreNode>> = BTreeSet::new();
        candidates.extend(binds.net_node.iter().copied());
        candidates.extend(binds.port_node.iter().copied());
        let mut bindings = self.bindings.clone();
        for node in &candidates {
            self.rehome_core_node(world, *node, &mut bindings);
        }
        self.bindings = bindings;
        self.apply_terminal_moves(&terminal_plans, Some(element));
        for node in candidates {
            self.remove_node_if_orphaned(node);
        }

        let other_grounds_exist = self
            .bindings
            .elements
            .values()
            .any(|binds| !binds.ground.is_empty())
            || self
                .bindings
                .lines
                .values()
                .any(|binds| !binds.ground.is_empty());
        if !other_grounds_exist {
            if let Some(earth) = self.earth.take() {
                if self.circuit.netlist().node(earth).is_some() {
                    self.circuit.set_preferred_reference(earth, false);
                    self.remove_node_if_orphaned(earth);
                }
            }
        }
        Ok(())
    }

    /// Rebinds the lines whose route goes through a moved element.
    ///
    /// Moving the element, or changing which waypoint a line uses, changes the
    /// polyline and therefore the electrical length of every line that touches
    /// it; each such line is rebuilt through [`WorldCircuit::update_line`].
    /// Rebuilding a line includes its shunt branches and grounding resistors, so
    /// a grounding resistance that depends on the geometric length follows the
    /// moved element.
    pub fn move_element(&mut self, world: &World, moved: Id<Element>) -> Result<(), Diagnostics> {
        let _ = (self, world, moved);
        todo!("rebuild every line attached to the moved element")
    }

    /// Adds the core counterpart of a newly added world line.
    ///
    /// The definition's characteristics are evaluated against the instance
    /// parameters and the geometric length of the route. Each characteristic
    /// function may bind `ParamSource::LineLength` to
    /// [`World::line_length_m`] in metres and returns a total R/L/C value; main
    /// does not multiply or divide by the length or by 1000. The line also gets
    /// one shunt capacitor network per endpoint (half the total shunt
    /// capacitance each) on a private reference node.
    /// Each reference node is a grounding point: it is connected through a
    /// grounding resistor (the characteristics' grounding resistance) to the
    /// shared earth node, which is created on demand and marked as the preferred
    /// reference. The series branches attach to the core nodes of the two
    /// endpoint ports.
    ///
    /// The length comes from [`World::line_length_m`], which uses the element
    /// transforms and the world's own behavior pack; the client resource pack
    /// plays no part.
    pub fn new_line(&mut self, world: &World, line: Id<Line>) -> Result<(), Diagnostics> {
        let _ = (self, world, line);
        todo!("build one line's branch element and record its bindings")
    }

    /// Updates the core counterpart of one line.
    ///
    /// Used after a parameter change, an endpoint change or a waypoint change:
    /// all three can change either the characteristics or the terminal nodes.
    /// The old branches, the shunt branches with their private reference nodes,
    /// the grounding resistors and the binding are dropped first.
    pub fn update_line(&mut self, world: &World, line: Id<Line>) -> Result<(), Diagnostics> {
        let _ = (self, world, line);
        todo!("drop and re-build one line's branch element")
    }

    /// Removes the core counterpart of a world line that was removed.
    ///
    /// The series branch elements, the shunt capacitor networks with their
    /// private reference nodes, the grounding resistors and the binding are
    /// dropped; when the last grounding branch of the whole circuit disappears,
    /// the earth node is removed and the preference cleared. The endpoint port
    /// nodes belong to their elements and stay untouched.
    pub fn delete_line(&mut self, world: &World, line: Id<Line>) -> Result<(), Diagnostics> {
        let _ = (self, world, line);
        todo!("remove one line's branch elements and binding")
    }

    /// Creates the core node of a new, still empty world net.
    pub fn new_net(&mut self, net: Id<Net>) -> Result<(), Diagnostics> {
        if self.bindings.nets.contains_key(&net) {
            return Ok(());
        }
        let node = self.circuit.add_node();
        self.bindings.nets.insert(net, node);
        Ok(())
    }

    /// Removes the core node of a world net that was removed.
    ///
    /// The net is empty by the time the update reaches this point:
    /// [`WorldCircuit::detach_terminal`] has already given every former terminal
    /// its own node, so the node can be dropped without touching an element.
    pub fn delete_net(&mut self, net: Id<Net>) -> Result<(), Diagnostics> {
        let Some(node) = self.bindings.nets.remove(&net) else {
            return Ok(());
        };
        // Several world nets may share one core node, and a port group or an
        // internal network may still resolve to it; only the last reference may
        // drop it.
        self.remove_node_if_orphaned(node);
        Ok(())
    }

    /// Whether any binding still resolves to a core node.
    fn node_referenced(&self, node: Id<CoreNode>) -> bool {
        self.bindings.nets.values().any(|bound| *bound == node)
            || self
                .bindings
                .elements
                .values()
                .any(|binds| binds.net_node.contains(&node) || binds.port_node.contains(&node))
            || Some(node) == self.earth
    }

    /// Removes a core node once nothing references it and no terminal sits on it.
    fn remove_node_if_orphaned(&mut self, node: Id<CoreNode>) {
        if self.node_referenced(node) {
            return;
        }
        let Some(value) = self.circuit.netlist().node(node) else {
            return;
        };
        if !value.terminals.is_empty() {
            return;
        }
        self.circuit.remove_node(node);
    }

    /// Moves every core terminal of `absorbed` to `keep` and drops it.
    ///
    /// The scan covers the whole netlist on purpose: every terminal of the
    /// merged zero-impedance component migrates, including the grounding
    /// resistors and the line branches that the bindings only store by handle.
    fn merge_core_node(&mut self, keep: Id<CoreNode>, absorbed: Id<CoreNode>) {
        if keep == absorbed || self.circuit.netlist().node(absorbed).is_none() {
            return;
        }
        let mut moved: Vec<(Id<CoreElement>, u32)> = Vec::new();
        for (element, value) in self.circuit.netlist().iter_elements() {
            for (terminal, node) in value.terminals.iter().enumerate() {
                if *node == Some(absorbed) {
                    moved.push((element, terminal as u32));
                }
            }
        }
        for (element, terminal) in moved {
            self.circuit.disconnect(element, terminal, absorbed);
            self.circuit.connect(element, terminal, keep);
        }
        self.circuit.remove_node(absorbed);
    }

    /// Mirrors a terminal attachment into one or more core nodes.
    ///
    /// Attaching a port to a net merges zero-impedance components: every terminal
    /// of the merged component is migrated to one representative core node, and
    /// the affected [`CircuitBindings::nets`], [`ElementBinds::port_node`] and
    /// [`ElementBinds::net_node`] entries are rewritten to it. Duplicate node
    /// values are the normal result when a port group shorts several nets.
    /// Grounding resistors and line branch terminals are ordinary terminals of
    /// the merged component and migrate with it; their bindings store core
    /// element handles, so only the core connections change.
    pub fn attach_terminal(
        &mut self,
        world: &World,
        terminal: ElementPortRef,
    ) -> Result<(), Diagnostics> {
        let port = terminal.port.index() as usize;
        let Some(instance) = world.data.elements.get(terminal.element.index()) else {
            return Err(element_diagnostic(
                IssueCode::InvalidConnection,
                "the terminal's element is not in the world",
            ));
        };
        let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                "the terminal's element definition is not in the behavior pack",
            ));
        };
        let Some(binds) = self.bindings.elements.get(&terminal.element) else {
            return Err(element_diagnostic(
                IssueCode::InvalidConnection,
                "the terminal's element has no core counterpart",
            ));
        };
        if port >= definition.ports.len() || port >= binds.port_node.len() {
            return Err(element_diagnostic(
                IssueCode::InvalidConnection,
                "the terminal's port is out of range",
            ));
        }
        // The world has already attached the port; a still-free slot means the
        // caller is replaying an update that changes nothing.
        let Some(net) = instance.nets.get(port).copied().flatten() else {
            return Ok(());
        };
        let absorbed = binds.port_node[port];
        let Some(keep) = self.bindings.nets.get(&net).copied() else {
            // The net was never assembled into the circuit: the port group's
            // node *is* its node.
            self.bindings.nets.insert(net, absorbed);
            return Ok(());
        };
        if absorbed == keep {
            return Ok(());
        }
        // Attaching only adds an edge, so the two components become one; the net
        // node survives and the port group's node is absorbed.
        self.merge_core_node(keep, absorbed);
        let mut bindings = self.bindings.clone();
        for bound in bindings.nets.values_mut() {
            if *bound == absorbed {
                *bound = keep;
            }
        }
        for binds in bindings.elements.values_mut() {
            for bound in binds.net_node.iter_mut().chain(binds.port_node.iter_mut()) {
                if *bound == absorbed {
                    *bound = keep;
                }
            }
        }
        self.bindings = bindings;
        Ok(())
    }

    /// Mirrors a terminal detachment into one or more core nodes.
    ///
    /// Detaching a port splits its zero-impedance component: the port group takes
    /// a node of its own again, shared by every internal network of that group,
    /// while the net keeps its node. The affected bindings are rewritten.
    /// Grounding and line-branch terminals on the split-off group move to its new
    /// node as well.
    pub fn detach_terminal(
        &mut self,
        world: &World,
        terminal: ElementPortRef,
    ) -> Result<(), Diagnostics> {
        let port = terminal.port.index() as usize;
        let Some(instance) = world.data.elements.get(terminal.element.index()) else {
            return Err(element_diagnostic(
                IssueCode::InvalidConnection,
                "the terminal's element is not in the world",
            ));
        };
        let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                "the terminal's element definition is not in the behavior pack",
            ));
        };
        let Some(binds) = self.bindings.elements.get(&terminal.element) else {
            return Err(element_diagnostic(
                IssueCode::InvalidConnection,
                "the terminal's element has no core counterpart",
            ));
        };
        if port >= definition.ports.len() || port >= binds.port_node.len() {
            return Err(element_diagnostic(
                IssueCode::InvalidConnection,
                "the terminal's port is out of range",
            ));
        }
        let affected = binds.port_node[port];
        // Resolve every bound core terminal before a node is created, so the
        // re-homing below cannot fail halfway.
        let terminal_plans = self.plan_all_core_terminals(world, None)?;
        let mut bindings = self.bindings.clone();
        self.rehome_core_node(world, affected, &mut bindings);
        self.bindings = bindings;
        self.apply_terminal_moves(&terminal_plans, None);
        Ok(())
    }

    /// Commits the core edits accumulated by the assembly methods.
    ///
    /// A successful batch of updates is applied with one commit at its end, never
    /// one per step. The document path may also commit an already applied prefix
    /// before reporting a later step's failure; that is the non-transactional
    /// edit contract.
    ///
    /// On success the circuit is usable again for stepping and output reads. A
    /// numeric or structural level arms the implicit-Euler window for
    /// [`StepControl::transient_window_s`] simulation seconds, so a switching
    /// operation does not ring under the trapezoidal rule; a later commit inside
    /// the window restarts it. The first commit after construction composes the
    /// circuit and never arms the window.
    ///
    /// On failure the core keeps the pending-edit gate closed: `layout`,
    /// `output_columns` and `advance` keep rejecting calls until a later
    /// successful commit or a reload, while the netlist stays in step with the
    /// world. The caller faults the document.
    pub fn commit(&mut self) -> Result<EditReport, CompileError> {
        let report = self.circuit.finish_edits()?;
        if self.primed
            && report.level >= DirtyLevel::Numeric
            && self.step.transient_window_s.is_finite()
            && self.step.transient_window_s > 0.0
        {
            self.scheme = Scheme::ImplicitEuler;
            self.scheme_window_left = self.step.transient_window_s;
        }
        self.primed = true;
        Ok(report)
    }

    /// Advances the circuit by `dt` simulation seconds.
    ///
    /// Framework note: this function is implemented here, since it's too specific. Delete this line when implementing the framework
    ///
    /// One call covers exactly `dt` on success: it first attempts the whole
    /// remaining target (clamped to the active implicit-Euler window), and on
    /// every [`RunError::NotConverged`] retries `target/2`, `target/3`, … A
    /// successful sub-step is committed and the next segment continues from the
    /// remaining time, preferring the accepted step size; the retry budget
    /// [`StepControl::max_dt_attempts`] is shared by the whole call and counts
    /// every attempt after the first of a segment. Other [`RunError`] values are
    /// not retried.
    ///
    /// The scheme is chosen internally: trapezoidal normally, implicit Euler
    /// while the window armed by [`WorldCircuit::commit`] lasts. The window and
    /// the remaining time decrease by the accepted sub-steps only, so failed
    /// attempts cost no simulation time.
    ///
    /// On failure the accepted sub-steps are already committed and the returned
    /// [`AdvanceError`] carries the `advanced` time; the caller must add it to
    /// `shared.world.sim` before faulting the document, because core has no
    /// rollback.
    ///
    /// # Panics
    ///
    /// Panics when `dt` is not finite or not positive, when edits are pending,
    /// or when the state and the compiled numbering disagree — the core asserts
    /// all three. The document guarantees them by committing before stepping and
    /// by deriving a positive `dt` from the tick rate and `steps_per_tick`.
    pub fn advance(&mut self, dt: f64) -> Result<(), AdvanceError> {
        assert!(
            dt.is_finite() && dt > 0.0,
            "the step size must be finite and positive"
        );
        let mut remaining = dt;
        let mut advanced = 0.0;
        // Step size accepted by a retry, preferred for the next segment. A
        // window-clamped step does not update it, so leaving the window does not
        // leave the circuit stuck on the window's last fragment size.
        let mut preferred: Option<f64> = None;
        // Attempts beyond the first of a segment, shared by the whole call.
        let mut retries = 0u32;

        while remaining > 0.0 {
            let target = preferred.map_or(remaining, |size| size.min(remaining));
            let window_clamped = self.scheme_window_left > 0.0 && self.scheme_window_left < target;
            let base = if window_clamped {
                self.scheme_window_left
            } else {
                target
            };
            let mut divisor = 1u32;
            loop {
                let actual = base / f64::from(divisor);
                match self.circuit.advance(actual, self.scheme) {
                    Ok(()) => {
                        advanced += actual;
                        remaining -= actual;
                        if !window_clamped {
                            preferred = Some(actual);
                        }
                        if self.scheme_window_left > 0.0 {
                            self.scheme_window_left -= actual;
                            if self.scheme_window_left <= 0.0 {
                                self.scheme = Scheme::Trapezoidal;
                                self.scheme_window_left = 0.0;
                            }
                        }
                        break;
                    }
                    Err(error @ RunError::NotConverged { .. }) => {
                        if retries >= self.step.max_dt_attempts {
                            return Err(AdvanceError::Exhausted {
                                advanced,
                                retries,
                                error,
                            });
                        }
                        retries += 1;
                        divisor += 1;
                    }
                    Err(error) => return Err(AdvanceError::Failed { advanced, error }),
                }
            }
        }
        Ok(())
    }

    /// Refreshes the terminal values into `out`, grouped by world object.
    ///
    /// `out` is overwritten, not appended, and its slots and the capacity of
    /// their `values` are reused: the caller keeps one buffer per document, so a
    /// steady-state frame allocates nothing.
    ///
    /// The values are computed on demand from the definition and the one-way
    /// bindings; no per-terminal reverse table is stored. For every element the
    /// electrical primitives and the structural `Ground` primitives are walked
    /// in definition order: a `Ground` primitive contributes its two-terminal
    /// grounding resistor, whose grounded terminal sits on the internal net's
    /// node and whose other terminal sits on the shared earth node. For every
    /// core element the per-terminal current is read from the group-current
    /// slots (a return terminal's current is the negated sum of its group's
    /// carriers), and a terminal is attributed to every external port whose
    /// `port_node` equals the terminal's node. Port voltage is the node voltage.
    /// A line sums the line-owned core terminals on each endpoint node (series
    /// branch and shunt-capacitor terminals); its grounding resistors sit on the
    /// private reference nodes and do not enter the endpoint columns. Elements
    /// without core primitives report zero current.
    ///
    /// Grounding resistors therefore do not emit a separate column, but their
    /// voltage and current are read and included wherever their node is an
    /// external port. The slot order relies on core numbering group currents by
    /// (element, terminal) with the return terminal unnumbered (CORE-016).
    ///
    /// Requires no pending edits: the read goes through the core `Layout` and
    /// `State`, which assert the edit gate. The document calls it only after a
    /// successful [`WorldCircuit::commit`].
    pub fn outputs(
        &mut self,
        world: &World,
        out: &mut Vec<OutputColumn>,
    ) -> Result<(), Diagnostics> {
        let _ = (self, world, out);
        todo!("compute the terminal values from the definition and the bindings")
    }

    /// Converts core diagnostics into wire diagnostics, overwriting `out`.
    ///
    /// The reverse lookup (core handle to world handle) is a one-shot scan of the
    /// one-way bindings, not a cached table. A diagnostic on an internal helper
    /// such as a grounding resistor is attributed to the element or line that
    /// owns it. The world handle is then translated with the session's identity
    /// tables; a diagnostic whose target no longer exists keeps only its code,
    /// message and time.
    ///
    /// Core diagnostics carry no severity: every one of them is a structural
    /// problem that blocks simulation, so main reports them as
    /// [`ccineud_common::proto::s2c::Severity::Critical`]. The wire code is the
    /// coarse [`ccineud_core::diag::IssueCode`] category, numbered in declaration
    /// order: `InvalidParameter = 1`, `InvalidElement = 2`,
    /// `InvalidConnection = 3`, `InvalidTopology = 4`,
    /// `InvalidInitialValue = 5`, `UndeclaredChannel = 6`. The client localizes
    /// by that code and uses the English `message` as the fallback.
    pub fn diagnostics_to_wire(
        &self,
        diagnostics: &Diagnostics,
        ids: &DocumentIds,
        time: f64,
        out: &mut Vec<DiagnosticWire>,
    ) {
        let _ = (self, diagnostics, ids, time, out);
        todo!("translate the core diagnostics and overwrite the output list")
    }

    /// Checks the circuit against the bindings and the bindings against the
    /// world.
    ///
    /// Read-only and non-recursive: the circuit shape must match the bindings,
    /// the bindings must cover exactly the elements, lines, nets and grounding
    /// branches the circuit models, and every bound handle must still be live.
    /// The earth node is `Some` exactly when at least one grounding branch
    /// exists; while it exists it is a live node, the only preferred reference,
    /// and every grounding branch returns to it. Returns the violated invariant.
    pub fn check_invariants(&self, world: &World) -> Result<(), &'static str> {
        let _ = (self, world);
        todo!("compare circuit shape and binding coverage")
    }

    /// Installs an already evaluated element instance into the circuit.
    ///
    /// All fallible expression evaluation and definition checking happened in
    /// [`plan_element`]; this only builds the node plan -- including the merges
    /// an internally shorted element forces between world nets -- and commits it.
    /// Nothing here can fail after the first write, so a rejected assembly never
    /// leaves a half-bound element behind.
    fn install_element(
        &mut self,
        world: &World,
        element: Id<Element>,
        assembly: ElementAssembly,
    ) -> Result<(), Diagnostics> {
        let Some(instance) = world.data.elements.get(element.index()) else {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                "element is not in the world",
            ));
        };
        let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                "element definition is not in the behavior pack",
            ));
        };
        let key = world
            .behavior_pack()
            .element_def
            .key_of(instance.proto)
            .unwrap_or("?");
        if definition.internal_net_count() as usize != instance.internal_nets.len() {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                format!("element `{key}` does not carry one slot per declared internal network"),
            ));
        }
        if definition.ports.len() != instance.nets.len() {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                format!("element `{key}` does not carry one slot per declared port"),
            ));
        }
        if definition.electrical_primitive_count() != assembly.electrical.len() {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                format!("element `{key}` was assembled with the wrong electrical primitives"),
            ));
        }
        if instance
            .internal_nets
            .iter()
            .any(|slot| slot.node.index() as usize >= instance.node_count as usize)
        {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                format!("element `{key}` addresses a node outside its node range"),
            ));
        }
        if assembly.electrical.iter().any(|plan| {
            plan.terminals
                .iter()
                .any(|net| net.index() as usize >= instance.internal_nets.len())
        }) || assembly
            .grounds
            .iter()
            .any(|(_, net)| net.index() as usize >= instance.internal_nets.len())
        {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                format!("element `{key}` references an undeclared internal network"),
            ));
        }

        let node_count = instance.node_count as usize;
        let mut port_group_node: Vec<u16> = Vec::with_capacity(definition.ports.len());
        for port in 0..definition.ports.len() {
            let Some(node) = group_node_id(definition, instance, port) else {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    format!("element `{key}` port {port} spans several element-private nodes"),
                ));
            };
            port_group_node.push(node);
        }

        // One unit per element-private node and one per net the element joins,
        // unioned through every attached port.
        let mut attached: Vec<(u16, Id<Net>)> = Vec::new();
        for (port, net) in instance.nets.iter().enumerate() {
            if let Some(net) = net {
                attached.push((port_group_node[port], *net));
            }
        }
        let mut net_set: BTreeSet<Id<Net>> = BTreeSet::new();
        for (_, net) in &attached {
            net_set.insert(*net);
        }
        let nets: Vec<Id<Net>> = net_set.into_iter().collect();
        let net_slots: BTreeMap<Id<Net>, usize> = nets
            .iter()
            .enumerate()
            .map(|(slot, net)| (*net, slot))
            .collect();
        let mut union = UnionFind::new(node_count + nets.len());
        for (node, net) in &attached {
            union.union(*node as usize, node_count + net_slots[net]);
        }
        let mut grouped: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for unit in 0..node_count + nets.len() {
            grouped.entry(union.find(unit)).or_default().push(unit);
        }
        let component_units: Vec<Vec<usize>> = grouped.into_values().collect();

        // First pass: the nets and the already assembled core nodes of every
        // component. A component without any assembled net gets a fresh node.
        let mut component_nets: Vec<Vec<Id<Net>>> = Vec::with_capacity(component_units.len());
        let mut component_existing: Vec<Vec<Id<CoreNode>>> =
            Vec::with_capacity(component_units.len());
        let mut node_slots: BTreeMap<Id<CoreNode>, usize> = BTreeMap::new();
        let mut node_ids: Vec<Id<CoreNode>> = Vec::new();
        for units in &component_units {
            let nets_in_component: Vec<Id<Net>> = units
                .iter()
                .filter(|unit| **unit >= node_count)
                .map(|unit| nets[*unit - node_count])
                .collect();
            let existing: Vec<Id<CoreNode>> = nets_in_component
                .iter()
                .filter_map(|net| self.bindings.nets.get(net).copied())
                .collect();
            for node in &existing {
                if !node_slots.contains_key(node) {
                    node_slots.insert(*node, node_ids.len());
                    node_ids.push(*node);
                }
            }
            component_nets.push(nets_in_component);
            component_existing.push(existing);
        }
        // Two nets the element shorts may already live on different core nodes;
        // merging one component can therefore absorb a node another component
        // also references. Resolve that with a node-level forest.
        let mut node_union = UnionFind::new(node_ids.len());
        for existing in &component_existing {
            if let Some(first) = existing.first() {
                for node in existing.iter().skip(1) {
                    node_union.union(node_slots[first], node_slots[node]);
                }
            }
        }
        let mut component_rep: Vec<Id<CoreNode>> = Vec::with_capacity(component_units.len());
        for existing in &component_existing {
            let representative = match existing.first() {
                Some(node) => node_ids[node_union.find(node_slots[node])],
                None => self.circuit.add_node(),
            };
            component_rep.push(representative);
        }

        let mut merges: Vec<(Id<CoreNode>, Id<CoreNode>)> = Vec::new();
        for slot in 0..node_ids.len() {
            let root = node_union.find(slot);
            if root != slot {
                merges.push((node_ids[slot], node_ids[root]));
            }
        }
        let mut node_rep: Vec<Id<CoreNode>> = vec![Id::<CoreNode>::new(0); node_count];
        let mut rewritten: Vec<(Id<Net>, Id<CoreNode>)> = Vec::new();
        for (index, units) in component_units.iter().enumerate() {
            let representative = component_rep[index];
            for net in &component_nets[index] {
                rewritten.push((*net, representative));
            }
            for unit in units {
                if *unit < node_count {
                    node_rep[*unit] = representative;
                }
            }
        }

        let mut bindings = self.bindings.clone();
        for (absorbed, keep) in &merges {
            for node in bindings.nets.values_mut() {
                if *node == *absorbed {
                    *node = *keep;
                }
            }
            for binds in bindings.elements.values_mut() {
                for node in binds.net_node.iter_mut().chain(binds.port_node.iter_mut()) {
                    if *node == *absorbed {
                        *node = *keep;
                    }
                }
            }
        }
        for (net, node) in &rewritten {
            bindings.nets.insert(*net, *node);
        }
        for (absorbed, keep) in merges {
            self.merge_core_node(keep, absorbed);
        }

        let mut net_node: Vec<Id<CoreNode>> = Vec::with_capacity(instance.internal_nets.len());
        for slot in &instance.internal_nets {
            net_node.push(node_rep[slot.node.index() as usize]);
        }
        let mut port_node: Vec<Id<CoreNode>> = Vec::with_capacity(definition.ports.len());
        for node in &port_group_node {
            port_node.push(node_rep[*node as usize]);
        }

        let mut prim_element: Vec<Id<CoreElement>> = Vec::with_capacity(assembly.electrical.len());
        for plan in assembly.electrical {
            let core = self.circuit.add_element(plan.data);
            for (terminal, net) in plan.terminals.iter().enumerate() {
                self.circuit
                    .connect(core, terminal as u32, net_node[net.index() as usize]);
            }
            prim_element.push(core);
        }
        let mut ground: Vec<Id<CoreElement>> = Vec::with_capacity(assembly.grounds.len());
        for (resistance, net) in assembly.grounds {
            let earth = match self.earth {
                Some(node) => node,
                None => {
                    let node = self.circuit.add_node();
                    self.circuit.set_preferred_reference(node, true);
                    self.earth = Some(node);
                    node
                }
            };
            let core = self.circuit.add_element(ElementData::resistor(resistance));
            self.circuit
                .connect(core, 0, net_node[net.index() as usize]);
            self.circuit.connect(core, 1, earth);
            ground.push(core);
        }

        bindings.elements.insert(
            element,
            ElementBinds {
                prim_element,
                net_node,
                port_node,
                ground,
            },
        );
        self.bindings = bindings;
        Ok(())
    }

    /// Plans the core terminal of every bound element, for a node re-homing.
    ///
    /// Fallible (it resolves the world definitions), so callers run it before
    /// they create any node.
    fn plan_all_core_terminals(
        &self,
        world: &World,
        skip: Option<Id<Element>>,
    ) -> Result<ElementTerminalPlans, Diagnostics> {
        let mut plans = Vec::with_capacity(self.bindings.elements.len());
        for (element, binds) in &self.bindings.elements {
            if skip == Some(*element) {
                continue;
            }
            plans.push((
                *element,
                plan_core_terminals(world, self.circuit.netlist(), *element, binds)?,
            ));
        }
        Ok(plans)
    }

    /// Partitions the zero-impedance component that still lives on `node` after
    /// a world edit and assigns one core node per component.
    ///
    /// Membership is recomputed from the world: a component joins a world net
    /// with every port group the world still attaches to it. The component of
    /// the smallest net keeps `node`, every other component gets a fresh node.
    /// All world lookups are best-effort here because
    /// [`WorldCircuit::plan_all_core_terminals`] has already validated them.
    ///
    /// Line branch terminals are not re-homed: the line assembly path owns them.
    fn rehome_core_node(
        &mut self,
        world: &World,
        node: Id<CoreNode>,
        bindings: &mut CircuitBindings,
    ) {
        if self.circuit.netlist().node(node).is_none() {
            return;
        }
        let nets: Vec<Id<Net>> = bindings
            .nets
            .iter()
            .filter(|(_, bound)| **bound == node)
            .map(|(net, _)| *net)
            .collect();
        let mut groups: BTreeSet<(u32, u16)> = BTreeSet::new();
        for (element, element_binds) in &bindings.elements {
            let Some(instance) = world.data.elements.get(element.index()) else {
                continue;
            };
            let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
                continue;
            };
            for port in 0..element_binds.port_node.len() {
                if element_binds.port_node[port] != node {
                    continue;
                }
                if let Some(group) = group_node_id(definition, instance, port) {
                    groups.insert((element.index(), group));
                }
            }
        }
        if nets.is_empty() && groups.is_empty() {
            return;
        }

        let net_slots: BTreeMap<Id<Net>, usize> = nets
            .iter()
            .enumerate()
            .map(|(slot, net)| (*net, slot))
            .collect();
        let mut union = UnionFind::new(nets.len() + groups.len());
        for (index, (element_index, group)) in groups.iter().enumerate() {
            let Some(instance) = world.data.elements.get(*element_index) else {
                continue;
            };
            let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
                continue;
            };
            for (port, net) in instance.nets.iter().enumerate() {
                let Some(net) = net else {
                    continue;
                };
                let Some(slot) = net_slots.get(net) else {
                    continue;
                };
                if group_node_id(definition, instance, port) == Some(*group) {
                    union.union(nets.len() + index, *slot);
                }
            }
        }

        let mut components: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for unit in 0..nets.len() + groups.len() {
            components.entry(union.find(unit)).or_default().push(unit);
        }
        let primary = union.find(0);
        let mut representatives: BTreeMap<usize, Id<CoreNode>> = BTreeMap::new();
        for root in components.keys() {
            let representative = if *root == primary {
                node
            } else {
                self.circuit.add_node()
            };
            representatives.insert(*root, representative);
        }

        for (slot, net) in nets.iter().enumerate() {
            let representative = representatives[&union.find(slot)];
            bindings.nets.insert(*net, representative);
        }
        for (index, (element_index, group)) in groups.iter().enumerate() {
            let representative = representatives[&union.find(nets.len() + index)];
            let element = Id::<Element>::new(*element_index);
            let Some(instance) = world.data.elements.get(*element_index) else {
                continue;
            };
            let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
                continue;
            };
            let Some(element_binds) = bindings.elements.get_mut(&element) else {
                continue;
            };
            for (slot, internal) in instance.internal_nets.iter().enumerate() {
                if internal.node.index() == *group {
                    if let Some(bound) = element_binds.net_node.get_mut(slot) {
                        *bound = representative;
                    }
                }
            }
            for port in 0..definition.ports.len() {
                if group_node_id(definition, instance, port) == Some(*group) {
                    if let Some(bound) = element_binds.port_node.get_mut(port) {
                        *bound = representative;
                    }
                }
            }
        }
    }

    /// Reconnects the element-owned core terminals to the nodes the bindings now
    /// resolve them to.
    ///
    /// The plans come from [`WorldCircuit::plan_all_core_terminals`] and only
    /// describe terminal structure, so they stay valid after the bindings are
    /// rewritten. A core element that no longer exists (the deleted element's
    /// own) is skipped.
    fn apply_terminal_moves(&mut self, plans: &ElementTerminalPlans, skip: Option<Id<Element>>) {
        let mut moves: Vec<(Id<CoreElement>, u32, Id<CoreNode>)> = Vec::new();
        for (element, element_plans) in plans {
            if skip == Some(*element) {
                continue;
            }
            let Some(binds) = self.bindings.elements.get(element) else {
                continue;
            };
            for plan in element_plans {
                if self.circuit.netlist().element(plan.element).is_none() {
                    continue;
                }
                for (terminal, net) in plan.terminals.iter().enumerate() {
                    let target = match net {
                        Some(index) => binds.net_node.get(*index as usize).copied(),
                        None => self.earth,
                    };
                    let Some(target) = target else {
                        continue;
                    };
                    if self
                        .circuit
                        .netlist()
                        .terminal_node(plan.element, terminal as u32)
                        != Some(target)
                    {
                        moves.push((plan.element, terminal as u32, target));
                    }
                }
            }
        }
        for (core, terminal, target) in moves {
            match self.circuit.netlist().terminal_node(core, terminal) {
                Some(current) if current == target => {}
                Some(current) => {
                    self.circuit.disconnect(core, terminal, current);
                    self.circuit.connect(core, terminal, target);
                }
                None => self.circuit.connect(core, terminal, target),
            }
        }
    }
}

/// Evaluated electrical primitive, before any core edit.
struct PrimitivePlan {
    /// Core data of the primitive.
    data: ElementData,
    /// Internal network of each core terminal, in the core's terminal order.
    terminals: Vec<InternalNet>,
}

/// Evaluated element instance, before any core edit.
struct ElementAssembly {
    /// Electrical primitives in definition order.
    electrical: Vec<PrimitivePlan>,
    /// One `(resistance, grounded internal network)` per structural ground, in
    /// definition order.
    grounds: Vec<(f64, InternalNet)>,
}

/// Terminal structure of every bound element, keyed by its world handle.
type ElementTerminalPlans = Vec<(Id<Element>, Vec<CoreTerminalPlan>)>;

/// One bound core element and the internal network of each of its terminals.
///
/// `None` marks the shared earth terminal of a grounding resistor.
struct CoreTerminalPlan {
    /// Core element the terminals belong to.
    element: Id<CoreElement>,
    /// Internal network index of each terminal, in terminal order.
    terminals: Vec<Option<u16>>,
}

/// Disjoint-set forest over small indices; iterative, so no stack depth limit.
struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(len: usize) -> UnionFind {
        UnionFind {
            parent: (0..len).collect(),
        }
    }

    fn find(&mut self, unit: usize) -> usize {
        let mut root = unit;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        let mut current = unit;
        while self.parent[current] != root {
            let next = self.parent[current];
            self.parent[current] = root;
            current = next;
        }
        root
    }

    fn union(&mut self, a: usize, b: usize) {
        let (left, right) = (self.find(a), self.find(b));
        if left != right {
            self.parent[right] = left;
        }
    }
}

/// Expression scope over one element instance's parameter values.
struct ElementScope<'a> {
    args: &'a [FormalArg],
    params: &'a [ExprValue],
}

impl EvalScope for ElementScope<'_> {
    fn param(&self, index: u32) -> Option<ExprValue> {
        let arg = self.args.get(index as usize)?;
        match arg.source {
            ParamSource::Param(index) => self.params.get(index as usize).cloned(),
            ParamSource::LineLength | ParamSource::Output(_) => None,
        }
    }
}

fn element_diagnostic(code: IssueCode, message: impl Into<String>) -> Diagnostics {
    vec![Diagnostic::new(code, message)]
}

/// Element-private node of one external port group.
///
/// A group whose internal networks disagree (or that declares none) has no
/// single node.
fn group_node_id(definition: &ElementDef, instance: &Element, port: usize) -> Option<u16> {
    let port_def = definition.ports.get(port)?;
    let mut node: Option<u16> = None;
    for net in port_def.sorted_nets() {
        let slot = instance.internal_nets.get(net.index() as usize)?;
        let value = slot.node.index();
        match node {
            None => node = Some(value),
            Some(existing) if existing == value => {}
            Some(_) => return None,
        }
    }
    node
}

/// Evaluates and checks one element instance without touching the circuit.
fn plan_element(world: &World, element: Id<Element>) -> Result<ElementAssembly, Diagnostics> {
    let Some(instance) = world.data.elements.get(element.index()) else {
        return Err(element_diagnostic(
            IssueCode::InvalidElement,
            "element is not in the world",
        ));
    };
    let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
        return Err(element_diagnostic(
            IssueCode::InvalidElement,
            "element definition is not in the behavior pack",
        ));
    };
    let key = world
        .behavior_pack()
        .element_def
        .key_of(instance.proto)
        .unwrap_or("?");
    if definition.internal_net_count() as usize != instance.internal_nets.len() {
        return Err(element_diagnostic(
            IssueCode::InvalidElement,
            format!("element `{key}` does not carry one slot per declared internal network"),
        ));
    }
    if definition.params.len() != instance.params.len() {
        return Err(element_diagnostic(
            IssueCode::InvalidParameter,
            format!(
                "element `{key}` has {} parameters but the definition declares {}",
                instance.params.len(),
                definition.params.len()
            ),
        ));
    }
    if definition.ports.len() != instance.nets.len() {
        return Err(element_diagnostic(
            IssueCode::InvalidElement,
            format!("element `{key}` does not carry one slot per declared port"),
        ));
    }

    let mut electrical = Vec::with_capacity(definition.electrical_primitive_count());
    let mut grounds = Vec::new();
    for (index, primitive) in definition.primitives.iter().enumerate() {
        match primitive {
            ElementPrimitive::Ground { resistance, net } => {
                if net.index() as usize >= instance.internal_nets.len() {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        format!(
                            "element `{key}` primitive {index} grounds an undeclared internal network"
                        ),
                    ));
                }
                let resistance =
                    eval_element_f64(resistance, &instance.params).map_err(|message| {
                        element_diagnostic(
                            IssueCode::InvalidParameter,
                            format!("element `{key}` primitive {index}: {message}"),
                        )
                    })?;
                grounds.push((resistance, *net));
            }
            ElementPrimitive::Source { .. } => {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    format!(
                        "element `{key}` primitive {index} uses the reserved `Source` variant, which the assembler does not support"
                    ),
                ));
            }
            primitive => {
                let data = build_primitive(primitive, &instance.params).map_err(|message| {
                    element_diagnostic(
                        IssueCode::InvalidParameter,
                        format!("element `{key}` primitive {index}: {message}"),
                    )
                })?;
                let terminals = primitive_terminals(primitive, &data).map_err(|message| {
                    element_diagnostic(
                        IssueCode::InvalidElement,
                        format!("element `{key}` primitive {index}: {message}"),
                    )
                })?;
                if terminals
                    .iter()
                    .any(|net| net.index() as usize >= instance.internal_nets.len())
                {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        format!(
                            "element `{key}` primitive {index} references an undeclared internal network"
                        ),
                    ));
                }
                electrical.push(PrimitivePlan { data, terminals });
            }
        }
    }
    Ok(ElementAssembly {
        electrical,
        grounds,
    })
}

/// Evaluates one electrical primitive into its core data.
fn build_primitive(
    primitive: &ElementPrimitive,
    params: &[ExprValue],
) -> Result<ElementData, String> {
    match primitive {
        ElementPrimitive::Resistor { r, .. } => {
            Ok(ElementData::resistor(eval_element_f64(r, params)?))
        }
        ElementPrimitive::Capacitor { c, .. } => {
            Ok(ElementData::capacitor(eval_element_f64(c, params)?))
        }
        ElementPrimitive::MutualNetwork { l0, l0_mat, .. } => {
            let l0 = eval_element_f64(l0, params)?;
            let matrix = eval_element_matrix(l0_mat, params)?;
            let windings = vec![0.0; matrix.nrows()];
            Ok(ElementData::mutual_network(windings, l0, matrix))
        }
        ElementPrimitive::ResistorNetwork { r, .. } => Ok(ElementData::resistor_network(
            eval_element_matrix(r, params)?,
        )),
        ElementPrimitive::Source { .. } => {
            Err("the reserved `Source` primitive is not supported".to_string())
        }
        ElementPrimitive::Generator { ports, args } => {
            let n = u32::try_from(ports.len())
                .map_err(|_| "the generator declares too many phases".to_string())?;
            let generator = Generator::new(
                n,
                eval_element_f64(&args.flux, params)?,
                eval_element_u32(&args.p, params)?,
                eval_element_f64(&args.j, params)?,
                eval_element_f64(&args.d, params)?,
                eval_element_f64(&args.k_g, params)?,
                eval_element_f64(&args.p_m, params)?,
                eval_element_f64(&args.t_max, params)?,
                eval_element_f64(&args.omega_ref, params)?,
            )
            .with_freq_weight(eval_element_f64(&args.freq_weight, params)?);
            Ok(ElementData::generator(generator))
        }
        ElementPrimitive::Vsc { ac_ports, args, .. } => {
            let n = u32::try_from(ac_ports.len())
                .map_err(|_| "the converter declares too many phases".to_string())?;
            Ok(ElementData::vsc(Vsc {
                n,
                beta: eval_element_f64(&args.beta, params)?,
                k_i: eval_element_f64(&args.k_i, params)?,
                tau_i: eval_element_f64(&args.tau_i, params)?,
                p_max: eval_element_f64(&args.p_max, params)?,
                i_max: eval_element_f64(&args.i_max, params)?,
                p_loss: eval_element_f64(&args.p_loss, params)?,
                u_dc_ref: eval_element_f64(&args.u_dc_ref, params)?,
                q_ref: eval_element_f64(&args.q_ref, params)?,
                k_aw: eval_element_f64(&args.k_aw, params)?,
            }))
        }
        ElementPrimitive::Lcc { ac_ports, args, .. } => {
            let n = u32::try_from(ac_ports.len())
                .map_err(|_| "the converter declares too many phases".to_string())?;
            Ok(ElementData::lcc(Lcc {
                n,
                n_bridges: eval_element_u32(&args.n_bridges, params)?,
                alpha_min: eval_element_f64(&args.alpha_min, params)?,
                alpha_max: eval_element_f64(&args.alpha_max, params)?,
                i_max: eval_element_f64(&args.i_max, params)?,
                p_loss: eval_element_f64(&args.p_loss, params)?,
                gamma_ref: eval_element_f64(&args.gamma_ref, params)?,
                i_d_ref: eval_element_f64(&args.i_d_ref, params)?,
                k_r: eval_element_f64(&args.k_r, params)?,
                beta_r: eval_element_f64(&args.beta_r, params)?,
                k_aw: eval_element_f64(&args.k_aw, params)?,
                inverter: eval_element_bool(&args.inverter, params)?,
            }))
        }
        ElementPrimitive::Ground { .. } => {
            Err("a structural grounding primitive has no core element".to_string())
        }
    }
}

/// Internal network of each core terminal of a primitive, in terminal order.
///
/// The order is the one the `*_fill_spec` implementations of `ccineud-core`
/// declare: `[in, out]` for the two-terminal primitives, the flattened
/// (non-return, return) pairs for mutual networks and per-phase devices, and the
/// inputs followed by the shared reference terminal for resistor networks.
fn primitive_terminals(
    primitive: &ElementPrimitive,
    data: &ElementData,
) -> Result<Vec<InternalNet>, String> {
    let expected = data.terminal_count() as usize;
    let mut nets: Vec<InternalNet> = Vec::new();
    match primitive {
        ElementPrimitive::Resistor {
            in_port, out_port, ..
        }
        | ElementPrimitive::Capacitor {
            in_port, out_port, ..
        } => {
            nets.push(*in_port);
            nets.push(*out_port);
        }
        ElementPrimitive::MutualNetwork { ports, .. } => {
            let ElementData::MutualNetwork(network) = data else {
                return Err("the primitive did not build a mutual network".to_string());
            };
            let matrix = network.l0m();
            if matrix.nrows() != matrix.ncols() || matrix.is_empty() {
                return Err("the L0 matrix must be non-empty and square".to_string());
            }
            if ports.len() != matrix.nrows() {
                return Err(format!(
                    "the L0 matrix has {} ports but the primitive declares {} pairs",
                    matrix.nrows(),
                    ports.len()
                ));
            }
            for (first, second) in ports {
                nets.push(*first);
                nets.push(*second);
            }
        }
        ElementPrimitive::ResistorNetwork { ports, .. } => {
            let ElementData::ResistorNetwork { r } = data else {
                return Err("the primitive did not build a resistor network".to_string());
            };
            if r.nrows() != r.ncols() || r.is_empty() {
                return Err("the resistance matrix must be non-empty and square".to_string());
            }
            if ports.len() != r.nrows() {
                return Err(format!(
                    "the resistance matrix has {} ports but the primitive declares {} pairs",
                    r.nrows(),
                    ports.len()
                ));
            }
            let Some((_, reference)) = ports.first() else {
                return Err("a resistor network needs at least one port".to_string());
            };
            for (first, second) in ports {
                if second != reference {
                    return Err(
                        "every port pair of a resistor network must name the same return network"
                            .to_string(),
                    );
                }
                nets.push(*first);
            }
            nets.push(*reference);
        }
        ElementPrimitive::Source { .. } => {
            return Err("the reserved `Source` primitive is not supported".to_string());
        }
        ElementPrimitive::Generator { ports, .. } => {
            if ports.is_empty() {
                return Err("the generator declares no phase terminals".to_string());
            }
            for (first, second) in ports {
                nets.push(*first);
                nets.push(*second);
            }
        }
        ElementPrimitive::Vsc {
            ac_ports, dc_port, ..
        }
        | ElementPrimitive::Lcc {
            ac_ports, dc_port, ..
        } => {
            if ac_ports.is_empty() {
                return Err("the converter declares no AC phase terminals".to_string());
            }
            for (first, second) in ac_ports {
                nets.push(*first);
                nets.push(*second);
            }
            nets.push(dc_port.0);
            nets.push(dc_port.1);
        }
        ElementPrimitive::Ground { .. } => {
            return Err("a structural grounding primitive has no core element".to_string());
        }
    }
    if nets.len() != expected {
        return Err(format!(
            "the primitive maps {} terminals but its core element expands to {expected}",
            nets.len()
        ));
    }
    Ok(nets)
}

/// Terminal-to-internal-network map recovered from a bound core element.
///
/// Unlike [`primitive_terminals`] this reads the core terminal count instead of
/// evaluating the definition, so re-homing a node does not re-evaluate content.
fn electrical_terminal_nets(primitive: &ElementPrimitive, terminal_count: u32) -> Option<Vec<u16>> {
    let expected = terminal_count as usize;
    let mut nets: Vec<u16> = Vec::new();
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
            nets.push(in_port.index());
            nets.push(out_port.index());
        }
        ElementPrimitive::MutualNetwork { ports, .. }
        | ElementPrimitive::Generator { ports, .. } => {
            for (first, second) in ports {
                nets.push(first.index());
                nets.push(second.index());
            }
        }
        ElementPrimitive::Vsc {
            ac_ports, dc_port, ..
        }
        | ElementPrimitive::Lcc {
            ac_ports, dc_port, ..
        } => {
            for (first, second) in ac_ports {
                nets.push(first.index());
                nets.push(second.index());
            }
            nets.push(dc_port.0.index());
            nets.push(dc_port.1.index());
        }
        ElementPrimitive::ResistorNetwork { ports, .. } => {
            if expected == 0 || ports.len() + 1 != expected {
                return None;
            }
            let reference = ports.first()?.1.index();
            for (first, second) in ports {
                if second.index() != reference {
                    return None;
                }
                nets.push(first.index());
            }
            nets.push(reference);
        }
        ElementPrimitive::Ground { .. } => return None,
    }
    if nets.len() != expected {
        return None;
    }
    Some(nets)
}

/// Plans the core terminals of one bound element from its definition order.
fn plan_core_terminals(
    world: &World,
    netlist: &Netlist,
    element: Id<Element>,
    binds: &ElementBinds,
) -> Result<Vec<CoreTerminalPlan>, Diagnostics> {
    let Some(instance) = world.data.elements.get(element.index()) else {
        return Err(element_diagnostic(
            IssueCode::InvalidConnection,
            "a bound element is not in the world",
        ));
    };
    let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
        return Err(element_diagnostic(
            IssueCode::InvalidElement,
            "a bound element's definition is not in the behavior pack",
        ));
    };
    let key = world
        .behavior_pack()
        .element_def
        .key_of(instance.proto)
        .unwrap_or("?");
    let mut plans = Vec::new();
    let mut electrical = 0usize;
    let mut ground = 0usize;
    for (index, primitive) in definition.primitives.iter().enumerate() {
        match primitive {
            ElementPrimitive::Ground { net, .. } => {
                let Some(handle) = binds.ground.get(ground) else {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        format!(
                            "element `{key}` is bound to fewer grounding resistors than the definition declares"
                        ),
                    ));
                };
                ground += 1;
                if net.index() as usize >= binds.net_node.len() {
                    return Err(vec![Diagnostic::new(
                        IssueCode::InvalidElement,
                        format!(
                            "element `{key}` primitive {index} grounds an undeclared internal network"
                        ),
                    )
                    .with_element(*handle)]);
                }
                plans.push(CoreTerminalPlan {
                    element: *handle,
                    terminals: vec![Some(net.index()), None],
                });
            }
            primitive => {
                let Some(handle) = binds.prim_element.get(electrical) else {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        format!(
                            "element `{key}` is bound to fewer electrical primitives than the definition declares"
                        ),
                    ));
                };
                electrical += 1;
                let Some(core) = netlist.element(*handle) else {
                    return Err(vec![Diagnostic::new(
                        IssueCode::InvalidElement,
                        "a bound core element is vacant",
                    )
                    .with_element(*handle)]);
                };
                let Some(nets) = electrical_terminal_nets(primitive, core.terminal_count()) else {
                    return Err(vec![Diagnostic::new(
                        IssueCode::InvalidElement,
                        format!(
                            "element `{key}` primitive {index} does not match its core counterpart"
                        ),
                    )
                    .with_element(*handle)]);
                };
                plans.push(CoreTerminalPlan {
                    element: *handle,
                    terminals: nets.into_iter().map(Some).collect(),
                });
            }
        }
    }
    if electrical != binds.prim_element.len() || ground != binds.ground.len() {
        return Err(element_diagnostic(
            IssueCode::InvalidElement,
            format!("element `{key}` has more core primitives than the definition declares"),
        ));
    }
    Ok(plans)
}

fn element_scope<'a>(
    function: &'a Function,
    params: &'a [ExprValue],
) -> Result<ElementScope<'a>, String> {
    for (index, arg) in function.typ().formal_args.iter().enumerate() {
        match arg.source {
            ParamSource::Param(param) => {
                if param as usize >= params.len() {
                    return Err(format!(
                        "formal argument {index} reads parameter {param}, but the instance has {}",
                        params.len()
                    ));
                }
            }
            ParamSource::LineLength => {
                return Err(format!(
                    "formal argument {index} reads the line length, which an element cannot provide"
                ));
            }
            ParamSource::Output(output) => {
                return Err(format!(
                    "formal argument {index} reads output {output}, which an element cannot provide"
                ));
            }
        }
    }
    Ok(ElementScope {
        args: &function.typ().formal_args,
        params,
    })
}

fn eval_element_f64(function: &Function, params: &[ExprValue]) -> Result<f64, String> {
    let scope = element_scope(function, params)?;
    function
        .eval_f64(&scope)
        .map_err(|error| format!("the expression cannot be evaluated: {error}"))
}

fn eval_element_u32(function: &Function, params: &[ExprValue]) -> Result<u32, String> {
    let scope = element_scope(function, params)?;
    let value = function
        .eval(&scope)
        .map_err(|error| format!("the expression cannot be evaluated: {error}"))?;
    match value {
        ExprValue::U32(value) => Ok(value),
        other => Err(format!("expected a U32 result, found {:?}", other.ty())),
    }
}

fn eval_element_bool(function: &Function, params: &[ExprValue]) -> Result<bool, String> {
    let scope = element_scope(function, params)?;
    function
        .eval_bool(&scope)
        .map_err(|error| format!("the expression cannot be evaluated: {error}"))
}

fn eval_element_matrix(function: &Function, params: &[ExprValue]) -> Result<Mat, String> {
    let scope = element_scope(function, params)?;
    let value = function
        .eval(&scope)
        .map_err(|error| format!("the expression cannot be evaluated: {error}"))?;
    match value {
        ExprValue::Matrix { rows, cols, data } => {
            Mat::try_new(u32::from(rows), u32::from(cols), data)
                .ok_or_else(|| "the matrix payload does not match its shape".to_string())
        }
        other => Err(format!("expected a matrix result, found {:?}", other.ty())),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use ccineud_common::content::{BuiltinContent, ContentSource};
    use ccineud_common::expression::{Function, FunctionType, Inst, Type, Value};
    use ccineud_common::math::{SchematicPlacement, Transform};
    use ccineud_common::registry::element::{
        ElementDef, ElementPort, ElementPrimitive, InternalNet, PortDef,
    };
    use ccineud_common::registry::tag::TagSet;
    use ccineud_common::registry::tile::TileRegistry;
    use ccineud_common::registry::{BehaviorPack, ContentHash, RegistryBuilder, SCHEMA_VERSION};
    use ccineud_common::world::{ElementPortRef, World};
    use ccineud_core::config::Config;
    use ccineud_core::scheme::Scheme;
    use ccineud_core::world::Circuit;
    use ccineud_util::id::Id;

    use super::{CircuitBindings, StepControl, WorldCircuit};

    /// Module-private construction: the whole point is the incremental assembly,
    /// not `WorldCircuit::new` (which belongs to the next stage).
    fn circuit() -> WorldCircuit {
        WorldCircuit {
            circuit: Circuit::new(Config::default()),
            bindings: CircuitBindings::default(),
            earth: None,
            step: StepControl {
                max_dt_attempts: 0,
                transient_window_s: 0.0,
            },
            scheme: Scheme::Trapezoidal,
            scheme_window_left: 0.0,
            primed: false,
        }
    }

    fn builtin_world() -> World {
        World::new(BuiltinContent::new().build().expect("builtin content"))
    }

    fn port(element: Id<ccineud_common::world::Element>, index: u16) -> ElementPortRef {
        ElementPortRef {
            element,
            port: ElementPort::new(index),
        }
    }

    fn element(world: &mut World, key: &str) -> Id<ccineud_common::world::Element> {
        let proto = world
            .behavior_pack()
            .element_def
            .find(key)
            .unwrap_or_else(|| panic!("`{key}` is in the builtin pack"));
        world
            .add_element(proto, Transform::IDENTITY, SchematicPlacement::IDENTITY)
            .expect("element placement")
    }

    #[test]
    fn elements_nodes_and_terminals_assemble() {
        let mut world = builtin_world();
        let bus = element(&mut world, "element.bus");
        let breaker = element(&mut world, "element.breaker");
        let load = element(&mut world, "element.load");
        let n1 = world.add_net();
        let n2 = world.add_net();
        world.attach_terminal(port(bus, 0), n1).expect("bus tap");
        world.attach_terminal(port(bus, 1), n1).expect("bus tap");
        world
            .attach_terminal(port(breaker, 0), n1)
            .expect("breaker in");
        world
            .attach_terminal(port(breaker, 1), n2)
            .expect("breaker out");
        world.attach_terminal(port(load, 0), n2).expect("load in");
        world.attach_terminal(port(load, 1), n1).expect("load out");

        let mut circuit = circuit();
        circuit.new_net(n1).expect("net 1");
        circuit.new_net(n2).expect("net 2");
        circuit.new_element(&world, bus).expect("bus assembly");
        circuit
            .new_element(&world, breaker)
            .expect("breaker assembly");
        circuit.new_element(&world, load).expect("load assembly");
        circuit.commit().expect("the assembled circuit compiles");
        assert!(!circuit.circuit.state().edits_pending);

        let node1 = circuit.bindings.nets[&n1];
        let node2 = circuit.bindings.nets[&n2];
        let bus_binds = &circuit.bindings.elements[&bus];
        assert!(bus_binds.prim_element.is_empty());
        assert_eq!(bus_binds.net_node.len(), 1);
        assert_eq!(bus_binds.port_node.len(), 2);
        assert_eq!(bus_binds.port_node[0], bus_binds.port_node[1]);
        assert_eq!(bus_binds.port_node[0], node1);

        let breaker_binds = &circuit.bindings.elements[&breaker];
        assert_eq!(breaker_binds.prim_element.len(), 1);
        assert_eq!(breaker_binds.net_node, vec![node1, node2]);
        assert_eq!(breaker_binds.port_node, vec![node1, node2]);

        let load_binds = &circuit.bindings.elements[&load];
        assert_eq!(load_binds.prim_element.len(), 2);
        assert_eq!(load_binds.net_node, vec![node2, node1]);
        assert_eq!(load_binds.port_node, vec![node2, node1]);

        // A parameter change re-assembles the instance without reshaping it.
        world
            .set_element_param_at(breaker, 0, Value::Bool(false))
            .expect("breaker opens");
        circuit
            .update_element(&world, breaker)
            .expect("breaker rebuild");
        circuit.commit().expect("the rebuilt circuit compiles");
        assert!(!circuit.circuit.state().edits_pending);
        let rebuilt = &circuit.bindings.elements[&breaker];
        assert_eq!(rebuilt.prim_element.len(), 1);
        assert_eq!(rebuilt.net_node, vec![node1, node2]);
        assert_eq!(rebuilt.port_node, vec![node1, node2]);
        assert_eq!(circuit.bindings.nets[&n1], node1);
        assert_eq!(circuit.bindings.nets[&n2], node2);

        // Deleting the load keeps both nets and their nodes.
        circuit.delete_element(&world, load).expect("load removal");
        circuit.commit().expect("the reduced circuit compiles");
        assert!(!circuit.bindings.elements.contains_key(&load));
        assert_eq!(circuit.bindings.nets[&n1], node1);
        assert_eq!(circuit.bindings.nets[&n2], node2);
    }

    #[test]
    fn a_shorted_element_merges_nets_and_splits_on_detach() {
        let mut world = builtin_world();
        let bus = element(&mut world, "element.bus");
        let a = world.add_net();
        let b = world.add_net();
        world.attach_terminal(port(bus, 0), a).expect("tap a");
        world.attach_terminal(port(bus, 1), b).expect("tap b");

        let mut circuit = circuit();
        circuit.new_net(a).expect("net a");
        circuit.new_net(b).expect("net b");
        circuit.new_element(&world, bus).expect("bus assembly");
        let merged = circuit.bindings.nets[&a];
        assert_eq!(circuit.bindings.nets[&b], merged);
        assert_eq!(
            circuit.bindings.elements[&bus].port_node,
            vec![merged, merged]
        );

        world.detach_terminal(port(bus, 0)).expect("tap a detaches");
        circuit
            .detach_terminal(&world, port(bus, 0))
            .expect("zero-impedance split");
        circuit.commit().expect("the split circuit compiles");
        let node_a = circuit.bindings.nets[&a];
        let node_b = circuit.bindings.nets[&b];
        assert_ne!(node_a, node_b);
        assert_eq!(
            circuit.bindings.elements[&bus].port_node,
            vec![node_b, node_b]
        );

        world
            .attach_terminal(port(bus, 0), a)
            .expect("tap a reattaches");
        circuit
            .attach_terminal(&world, port(bus, 0))
            .expect("zero-impedance merge");
        circuit.commit().expect("the merged circuit compiles");
        assert_eq!(circuit.bindings.nets[&a], circuit.bindings.nets[&b]);
        assert_eq!(
            circuit.bindings.elements[&bus].port_node,
            vec![circuit.bindings.nets[&a]; 2]
        );
    }

    #[test]
    fn deleting_a_shorting_element_splits_its_nets_again() {
        let mut world = builtin_world();
        let bus = element(&mut world, "element.bus");
        let a = world.add_net();
        let b = world.add_net();
        world.attach_terminal(port(bus, 0), a).expect("tap a");
        world.attach_terminal(port(bus, 1), b).expect("tap b");

        let mut circuit = circuit();
        circuit.new_net(a).expect("net a");
        circuit.new_net(b).expect("net b");
        circuit.new_element(&world, bus).expect("bus assembly");
        assert_eq!(circuit.bindings.nets[&a], circuit.bindings.nets[&b]);

        world.remove_element(bus).expect("bus removal");
        circuit
            .delete_element(&world, bus)
            .expect("bus core removal");
        assert!(circuit.bindings.elements.is_empty());
        assert_ne!(circuit.bindings.nets[&a], circuit.bindings.nets[&b]);
        circuit.commit().expect("the split circuit compiles");
    }

    #[test]
    fn a_rejected_assembly_leaves_the_bindings_alone() {
        let mut world = builtin_world();
        let breaker = element(&mut world, "element.breaker");
        let (_pack, data) = world.behavior_pack_and_data_mut();
        data.elements
            .get_mut(breaker.index())
            .expect("breaker")
            .params[0] = Value::F64(1.0);

        let mut circuit = circuit();
        let diagnostics = circuit
            .new_element(&world, breaker)
            .expect_err("a boolean parameter must not accept a float");
        assert!(!diagnostics.is_empty());
        assert!(circuit.bindings.elements.is_empty());
        assert_eq!(circuit.circuit.netlist().node_count(), 0);
        assert_eq!(circuit.circuit.netlist().element_count(), 0);
    }

    #[test]
    fn a_component_that_absorbs_a_shared_node_rewrites_every_reference() {
        let mut world = World::new(shorted_pack());
        let bus_proto = world
            .behavior_pack()
            .element_def
            .find("element.bus")
            .expect("bus");
        let shorted_proto = world
            .behavior_pack()
            .element_def
            .find("element.shorted")
            .expect("shorted element");
        let bus = world
            .add_element(bus_proto, Transform::IDENTITY, SchematicPlacement::IDENTITY)
            .expect("bus");
        let shorted = world
            .add_element(
                shorted_proto,
                Transform::IDENTITY,
                SchematicPlacement::IDENTITY,
            )
            .expect("shorted element");
        let a = world.add_net();
        let b = world.add_net();
        let c = world.add_net();
        // The bus already puts `b` and `c` on one node.
        world.attach_terminal(port(bus, 0), b).expect("bus tap b");
        world.attach_terminal(port(bus, 1), c).expect("bus tap c");
        // The shorted element then joins `a` with `b` through one port group
        // and `c` through another, so its first component absorbs the node the
        // second component still references.
        world.attach_terminal(port(shorted, 0), a).expect("short a");
        world.attach_terminal(port(shorted, 1), b).expect("short b");
        world.attach_terminal(port(shorted, 2), c).expect("short c");

        let mut circuit = circuit();
        circuit.new_net(a).expect("net a");
        circuit.new_net(b).expect("net b");
        circuit.new_net(c).expect("net c");
        circuit.new_element(&world, bus).expect("bus assembly");
        circuit
            .new_element(&world, shorted)
            .expect("shorted assembly");
        let merged = circuit.bindings.nets[&a];
        assert_eq!(circuit.bindings.nets[&b], merged);
        assert_eq!(circuit.bindings.nets[&c], merged);
        circuit.commit().expect("the merged circuit compiles");
    }

    #[test]
    fn grounding_branches_share_the_earth_node() {
        let mut world = World::new(grounded_pack());
        let proto = world
            .behavior_pack()
            .element_def
            .find("element.grounded")
            .expect("grounded element");
        let first = world
            .add_element(proto, Transform::IDENTITY, SchematicPlacement::IDENTITY)
            .expect("first grounded element");
        let second = world
            .add_element(proto, Transform::IDENTITY, SchematicPlacement::IDENTITY)
            .expect("second grounded element");

        let mut circuit = circuit();
        circuit.new_element(&world, first).expect("first assembly");
        let earth = circuit.earth.expect("the first ground creates earth");
        assert!(circuit.circuit.netlist().is_preferred_reference(earth));
        assert_eq!(circuit.bindings.elements[&first].ground.len(), 1);

        circuit
            .new_element(&world, second)
            .expect("second assembly");
        assert_eq!(circuit.earth, Some(earth));
        circuit.commit().expect("the grounded circuit compiles");

        circuit
            .delete_element(&world, first)
            .expect("first removal");
        assert_eq!(circuit.earth, Some(earth));
        circuit.commit().expect("the remaining circuit compiles");

        circuit
            .delete_element(&world, second)
            .expect("second removal");
        assert_eq!(circuit.earth, None);
        assert!(circuit.circuit.netlist().node(earth).is_none());
        circuit.commit().expect("the empty circuit compiles");
    }

    fn constant(value: f64) -> Function {
        Function::new(
            FunctionType {
                formal_args: Vec::new(),
                outputs: vec![Type::F64],
            },
            vec![Inst::PushF64(value)],
        )
    }

    fn pack_with(elements: RegistryBuilder<ElementDef>) -> BehaviorPack {
        BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: RegistryBuilder::new().finish().expect("empty tag table"),
            tiles: TileRegistry::default(),
            map_preset: RegistryBuilder::new().finish().expect("empty presets"),
            element_def: elements.finish().expect("element table"),
            line_def: RegistryBuilder::new().finish().expect("empty lines"),
        }
    }

    fn grounded_pack() -> BehaviorPack {
        let mut elements: RegistryBuilder<ElementDef> = RegistryBuilder::new();
        elements.add(
            "element.grounded",
            ElementDef {
                tags: TagSet::new(),
                ports: vec![PortDef {
                    nets: HashSet::from([InternalNet::new(0)]),
                }],
                waypoint_count: 0,
                primitives: vec![
                    ElementPrimitive::Resistor {
                        r: constant(1.0),
                        in_port: InternalNet::new(0),
                        out_port: InternalNet::new(1),
                    },
                    ElementPrimitive::Ground {
                        resistance: constant(0.5),
                        net: InternalNet::new(0),
                    },
                ],
                params: Vec::new(),
                outputs: Vec::new(),
            },
        );
        pack_with(elements)
    }

    /// A bus (one internal conductor, two taps) plus an element whose first two
    /// ports share one internal node group (`0` and `1`) and whose third port
    /// exposes a second group (`2`).
    fn shorted_pack() -> BehaviorPack {
        let mut elements: RegistryBuilder<ElementDef> = RegistryBuilder::new();
        elements.add(
            "element.bus",
            ElementDef {
                tags: TagSet::new(),
                ports: vec![
                    PortDef {
                        nets: HashSet::from([InternalNet::new(0)]),
                    },
                    PortDef {
                        nets: HashSet::from([InternalNet::new(0)]),
                    },
                ],
                waypoint_count: 0,
                primitives: Vec::new(),
                params: Vec::new(),
                outputs: Vec::new(),
            },
        );
        elements.add(
            "element.shorted",
            ElementDef {
                tags: TagSet::new(),
                ports: vec![
                    PortDef {
                        nets: HashSet::from([InternalNet::new(0), InternalNet::new(1)]),
                    },
                    PortDef {
                        nets: HashSet::from([InternalNet::new(0), InternalNet::new(1)]),
                    },
                    PortDef {
                        nets: HashSet::from([InternalNet::new(2)]),
                    },
                ],
                waypoint_count: 0,
                primitives: vec![ElementPrimitive::Resistor {
                    r: constant(1.0),
                    in_port: InternalNet::new(0),
                    out_port: InternalNet::new(2),
                }],
                params: Vec::new(),
                outputs: Vec::new(),
            },
        );
        pack_with(elements)
    }
}
