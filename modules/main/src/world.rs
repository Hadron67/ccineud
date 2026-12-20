use std::collections::{BTreeMap, BTreeSet};

use ccineud_codec::binary::{BinaryDecoder, BinaryEncoder};
use ccineud_codec::bytes::{Read, Write};
use ccineud_codec::{Decode, Encode, Error as CodecError};
use ccineud_common::expression::{EvalScope, FormalArg, Function, ParamSource, Value as ExprValue};
use ccineud_common::proto::s2c::{DiagnosticWire, FrameTarget, Severity};
use ccineud_common::proto::DocumentIds;
use ccineud_common::registry::element::{ElementDef, ElementPrimitive, InternalNet};
use ccineud_common::world::{Element, ElementPortRef, Line, Net, World};
use ccineud_core::compile::Layout;
use ccineud_core::config::{Config, ConfigError};
use ccineud_core::diag::{Diagnostic, Diagnostics, IssueCode};
use ccineud_core::linalg::Mat;
use ccineud_core::model::{
    Channel, Element as CoreElement, ElementData, Generator, Lcc, Netlist, Node as CoreNode, Vsc,
};
use ccineud_core::run::{RunError, State};
use ccineud_core::scheme::Scheme;
use ccineud_core::world::{Circuit, CompileError, DirtyLevel, EditReport, RestoreError, StateInfo};
use ccineud_util::id::Id;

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
        WorldCircuit::assemble(world, config, step)
    }

    /// Builds a circuit and its bindings from a whole world.
    ///
    /// Shared by [`WorldCircuit::new`] and [`WorldCircuit::load`] so both paths
    /// assemble the netlist identically: nets, then elements, then lines, then
    /// one commit. The initial commit never arms the window because `primed`
    /// starts `false`.
    fn assemble(
        world: &World,
        config: Config,
        step: StepControl,
    ) -> Result<WorldCircuit, CircuitBuildError> {
        config.validate().map_err(CircuitBuildError::Config)?;
        let mut circuit = WorldCircuit {
            circuit: Circuit::new(config),
            bindings: CircuitBindings::default(),
            earth: None,
            step,
            scheme: Scheme::Trapezoidal,
            scheme_window_left: 0.0,
            primed: false,
        };
        for (index, _) in world.data.nets.iter() {
            circuit
                .new_net(Id::<Net>::new(index))
                .map_err(CircuitBuildError::Content)?;
        }
        for (index, _) in world.data.elements.iter() {
            circuit
                .new_element(world, Id::<Element>::new(index))
                .map_err(CircuitBuildError::Content)?;
        }
        for (index, _) in world.data.lines.iter() {
            circuit
                .new_line(world, Id::<Line>::new(index))
                .map_err(CircuitBuildError::Content)?;
        }
        circuit.commit().map_err(CircuitBuildError::Compile)?;
        Ok(circuit)
    }

    /// Returns the core's current run state.
    ///
    /// The core carries no absolute time; `sim.time` is main-owned. Frames do
    /// not expose the step size or integration scheme: the UI shows simulation
    /// time and circuit state only.
    pub fn state_info(&self) -> StateInfo {
        self.circuit.state()
    }

    /// Returns the core's current structural diagnostics.
    ///
    /// Runs `Circuit::check_with` with the circuit's initial-value channel
    /// flags, so the block-skip decision is the one the lived circuit uses. The
    /// check only reads the netlist and therefore also works while edits are
    /// pending. The core produces no run-time warnings; a failed advance is
    /// reported as an [`AdvanceError`] instead.
    pub fn diagnostics(&self) -> Diagnostics {
        Circuit::check_with(self.circuit.netlist(), self.circuit.config().init.channels)
    }

    /// Encodes the core configuration and run state.
    ///
    /// The netlist is rebuilt from the world, so only the configuration and the
    /// state have to be saved. The document storage writes them after the shared
    /// document part; no intermediate document struct participates.
    pub fn save<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let mut encoder = BinaryEncoder::new(sink);
        self.circuit.config().encode(&mut encoder, &mut ())?;
        self.circuit.state_ref().encode(&mut encoder, &mut ())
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
        let mut decoder = BinaryDecoder::new(source);
        let config = Config::decode(&mut decoder, &mut ()).map_err(CircuitLoadError::Codec)?;
        config.validate().map_err(CircuitLoadError::Config)?;
        let state = State::decode(&mut decoder, &mut ()).map_err(CircuitLoadError::Codec)?;
        decoder.finish().map_err(CircuitLoadError::Codec)?;
        // The netlist is derived data, so it is rebuilt from the world exactly
        // like a fresh insertion; only the run state is taken from the save.
        let built =
            WorldCircuit::assemble(world, config.clone(), step).map_err(build_error_to_restore)?;
        let netlist = built.circuit.netlist().clone();
        let circuit = Circuit::from_netlist_and_state(config, netlist, state)
            .map_err(CircuitLoadError::Core)?;
        Ok(WorldCircuit {
            circuit,
            bindings: built.bindings,
            earth: built.earth,
            step,
            scheme: Scheme::Trapezoidal,
            scheme_window_left: 0.0,
            primed: true,
        })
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
    /// Only the electrical primitive data and the grounding resistances are
    /// replaced in place: the core element handles, element-private nodes, port
    /// nodes, net bindings and earth node stay untouched, and so do the
    /// terminals of every line and other element attached to those nodes. The
    /// call is idempotent: an element without a core counterpart is installed
    /// as [`WorldCircuit::new_element`] would install it.
    ///
    /// A parameter change must not alter the primitive layout derived from the
    /// element definition (primitive count, terminal layout or grounding
    /// branch count). A plan whose layout differs from the bound core elements
    /// is rejected with a diagnostic and changes nothing; such a structural
    /// change requires removing and re-adding the element.
    pub fn update_element(
        &mut self,
        world: &World,
        element: Id<Element>,
    ) -> Result<(), Diagnostics> {
        // Evaluate and validate the whole instance before anything is written,
        // so a rejected plan leaves the circuit and the bindings as they were.
        let assembly = plan_element(world, element)?;
        if !self.bindings.elements.contains_key(&element) {
            return self.install_element(world, element, assembly);
        }
        let prim_element;
        let ground;
        {
            let binds = self
                .bindings
                .elements
                .get(&element)
                .expect("the binding was checked above");
            if binds.prim_element.len() != assembly.electrical.len()
                || binds.ground.len() != assembly.grounds.len()
            {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    "an element parameter update cannot change its electrical primitives or grounding branches; remove and re-add the element",
                ));
            }
            for (core, plan) in binds.prim_element.iter().zip(&assembly.electrical) {
                let Some(value) = self.circuit.netlist().element(*core) else {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        "a bound electrical primitive is missing from the circuit",
                    ));
                };
                if value.terminals.len() != plan.terminals.len()
                    || plan.data.terminal_count() as usize != plan.terminals.len()
                {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        "an element parameter update would change a primitive's terminals; remove and re-add the element",
                    ));
                }
                for (terminal, net) in plan.terminals.iter().enumerate() {
                    let Some(expected) = binds.net_node.get(net.index() as usize).copied() else {
                        return Err(element_diagnostic(
                            IssueCode::InvalidElement,
                            "an electrical primitive references an undeclared internal network",
                        ));
                    };
                    if self.circuit.netlist().terminal_node(*core, terminal as u32)
                        != Some(expected)
                    {
                        return Err(element_diagnostic(
                            IssueCode::InvalidElement,
                            "an electrical primitive is not on its internal network's node",
                        ));
                    }
                }
            }
            for (core, (_, net)) in binds.ground.iter().zip(&assembly.grounds) {
                let Some(value) = self.circuit.netlist().element(*core) else {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        "a bound grounding resistor is missing from the circuit",
                    ));
                };
                if value.terminals.len() != 2
                    || !matches!(&value.data, ElementData::Resistor { .. })
                {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        "a grounding branch is not a two-terminal resistor",
                    ));
                }
                let Some(expected) = binds.net_node.get(net.index() as usize).copied() else {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        "a grounding branch references an undeclared internal network",
                    ));
                };
                let Some(earth) = self.earth else {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        "a grounding branch has no earth node",
                    ));
                };
                if self.circuit.netlist().terminal_node(*core, 0) != Some(expected)
                    || self.circuit.netlist().terminal_node(*core, 1) != Some(earth)
                {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        "a grounding branch is not attached to its internal network and earth",
                    ));
                }
            }
            prim_element = binds.prim_element.clone();
            ground = binds.ground.clone();
        }
        for (core, plan) in prim_element.into_iter().zip(assembly.electrical) {
            self.circuit.modify_element(core, plan.data);
        }
        for (core, (resistance, _)) in ground.into_iter().zip(assembly.grounds) {
            self.circuit
                .modify_element(core, ElementData::resistor(resistance));
        }
        Ok(())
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
        self.sync_line_terminals(world);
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
        let mut affected: Vec<Id<Line>> = Vec::new();
        for (index, line) in world.data.lines.iter() {
            let touches = line.from_port.element == moved
                || line.to_port.element == moved
                || line
                    .waypoints
                    .iter()
                    .any(|waypoint| waypoint.element == moved);
            if touches {
                affected.push(Id::<Line>::new(index));
            }
        }
        // Slot order is stable, so the rebuild order is deterministic.
        for line in affected {
            self.update_line(world, line)?;
        }
        Ok(())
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
        let assembly = self.plan_line(world, line)?;
        self.install_line(line, assembly);
        Ok(())
    }

    /// Updates the core counterpart of one line.
    ///
    /// Used after a parameter change, an endpoint change or a waypoint change:
    /// all three can change either the characteristics or the terminal nodes.
    /// The existing branches, shunt reference nodes, grounding resistors and
    /// binding are kept; only the branch data is replaced and the endpoint
    /// terminals are moved when the endpoints changed. A line without a core
    /// counterpart is installed as [`WorldCircuit::new_line`] would install it.
    ///
    /// The line's branch layout is fixed by its definition. A bound line whose
    /// core elements do not match that layout is rejected with a diagnostic and
    /// changes nothing.
    pub fn update_line(&mut self, world: &World, line: Id<Line>) -> Result<(), Diagnostics> {
        // Evaluate and validate the whole line before anything is written, so
        // a rejected plan leaves the old branches and binding in place.
        let assembly = self.plan_line(world, line)?;
        if !self.bindings.lines.contains_key(&line) {
            self.install_line(line, assembly);
            return Ok(());
        }
        let branches;
        let ground;
        {
            let binds = self
                .bindings
                .lines
                .get(&line)
                .expect("the binding was checked above");
            if binds.branches.len() != 3 || binds.ground.len() != 2 {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    "a bound line does not have its series branch, two shunts and two grounding resistors",
                ));
            }
            for core in binds.branches.iter().chain(binds.ground.iter()) {
                let Some(value) = self.circuit.netlist().element(*core) else {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        "a bound line branch is missing from the circuit",
                    ));
                };
                if value.terminals.len() != 2 {
                    return Err(element_diagnostic(
                        IssueCode::InvalidElement,
                        "a line branch is not a two-terminal element",
                    ));
                }
            }
            let Some(reference_from) = self.circuit.netlist().terminal_node(binds.branches[1], 1)
            else {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    "the first shunt branch is not attached to its reference node",
                ));
            };
            let Some(reference_to) = self.circuit.netlist().terminal_node(binds.branches[2], 1)
            else {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    "the second shunt branch is not attached to its reference node",
                ));
            };
            let Some(earth) = self.earth else {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    "a bound line has no earth node",
                ));
            };
            if self.circuit.netlist().terminal_node(binds.ground[0], 0) != Some(reference_from)
                || self.circuit.netlist().terminal_node(binds.ground[0], 1) != Some(earth)
                || self.circuit.netlist().terminal_node(binds.ground[1], 0) != Some(reference_to)
                || self.circuit.netlist().terminal_node(binds.ground[1], 1) != Some(earth)
            {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    "a line grounding resistor is not attached to its reference node and earth",
                ));
            }
            for endpoint in assembly.endpoints {
                if self.circuit.netlist().node(endpoint).is_none() {
                    return Err(element_diagnostic(
                        IssueCode::InvalidConnection,
                        "a line endpoint node is missing from the circuit",
                    ));
                }
            }
            branches = binds.branches.clone();
            ground = binds.ground.clone();
        }
        let LineAssembly {
            series,
            shunt_capacitance,
            grounding_resistance,
            endpoints,
        } = assembly;
        if series.terminal_count() != 2 {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                "the line's series branch is not a two-terminal element",
            ));
        }
        let shunt = ElementData::capacitor_network(Mat::filled(1, 1, shunt_capacitance));
        if shunt.terminal_count() != 2 {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                "the line's shunt branch is not a two-terminal element",
            ));
        }
        self.circuit.modify_element(branches[0], series);
        self.circuit.modify_element(branches[1], shunt.clone());
        self.circuit.modify_element(branches[2], shunt);
        self.circuit
            .modify_element(ground[0], ElementData::resistor(grounding_resistance));
        self.circuit
            .modify_element(ground[1], ElementData::resistor(grounding_resistance));
        for (core, terminal, target) in [
            (branches[0], 0u32, endpoints[0]),
            (branches[0], 1, endpoints[1]),
            (branches[1], 0, endpoints[0]),
            (branches[2], 0, endpoints[1]),
        ] {
            match self.circuit.netlist().terminal_node(core, terminal) {
                Some(current) if current == target => {}
                Some(current) => {
                    self.circuit.disconnect(core, terminal, current);
                    self.circuit.connect(core, terminal, target);
                }
                None => self.circuit.connect(core, terminal, target),
            }
        }
        Ok(())
    }

    /// Removes the core counterpart of a world line that was removed.
    ///
    /// The series branch elements, the shunt capacitor networks with their
    /// private reference nodes, the grounding resistors and the binding are
    /// dropped; when the last grounding branch of the whole circuit disappears,
    /// the earth node is removed and the preference cleared. The endpoint port
    /// nodes belong to their elements and stay untouched.
    pub fn delete_line(&mut self, world: &World, line: Id<Line>) -> Result<(), Diagnostics> {
        let _ = world;
        let Some(binds) = self.bindings.lines.remove(&line) else {
            return Ok(());
        };
        // Collect the nodes the branches and grounding resistors sit on before
        // the elements disappear from the netlist.
        let mut nodes: BTreeSet<Id<CoreNode>> = BTreeSet::new();
        for core in binds.branches.iter().chain(binds.ground.iter()) {
            if let Some(value) = self.circuit.netlist().element(*core) {
                nodes.extend(value.terminals.iter().flatten().copied());
            }
            if self.circuit.netlist().element(*core).is_some() {
                self.circuit.remove_element(*core);
            }
        }
        for node in nodes {
            self.remove_node_if_orphaned(node);
        }
        self.remove_earth_if_unused();
        Ok(())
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
        self.sync_line_terminals(world);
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
        let layout = self.circuit.layout();
        let state = self.circuit.state_ref();
        let netlist = self.circuit.netlist();
        let mut slot_count = 0usize;

        // Elements first, by arena slot: one terminal per external port.
        for (index, _) in world.data.elements.iter() {
            let element = Id::<Element>::new(index);
            let Some(instance) = world.data.elements.get(index) else {
                continue;
            };
            let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    "an element's definition is not in the behavior pack",
                ));
            };
            let Some(binds) = self.bindings.elements.get(&element) else {
                return Err(element_diagnostic(
                    IssueCode::InvalidConnection,
                    "an element has no core counterpart",
                ));
            };
            if binds.port_node.len() != definition.ports.len() {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    "an element's port bindings do not match its definition",
                ));
            }
            let values = output_slot(out, slot_count, OutputTarget::Element(element));
            slot_count += 1;
            values.clear();
            // Sum every owned core terminal on the node of each port; a
            // grounding resistor contributes to the port whose node it grounds.
            let mut currents = vec![(0.0f64, 0.0f64, 0.0f64); definition.ports.len()];
            for core in binds.prim_element.iter().chain(binds.ground.iter()) {
                let Some(value) = netlist.element(*core) else {
                    continue;
                };
                let terminal_count = value.terminals.len();
                let per_terminal =
                    terminal_currents(layout, state, *core, &value.data, terminal_count);
                for (terminal, current) in per_terminal.iter().enumerate() {
                    let Some(node) = netlist.terminal_node(*core, terminal as u32) else {
                        continue;
                    };
                    for (port, bound) in binds.port_node.iter().enumerate() {
                        if *bound == node {
                            currents[port].0 += current.0;
                            currents[port].1 += current.1;
                            currents[port].2 += current.2;
                        }
                    }
                }
            }
            for (port, node) in binds.port_node.iter().enumerate() {
                let (u_dc, u_re, u_im) = node_voltage(layout, state, *node);
                values.push(u_dc);
                values.push(u_re);
                values.push(u_im);
                values.push(currents[port].0);
                values.push(currents[port].1);
                values.push(currents[port].2);
            }
        }

        // Then lines, by arena slot: one column for each endpoint.
        for (index, _) in world.data.lines.iter() {
            let line = Id::<Line>::new(index);
            let Some(binds) = self.bindings.lines.get(&line) else {
                return Err(element_diagnostic(
                    IssueCode::InvalidConnection,
                    "a line has no core counterpart",
                ));
            };
            if binds.branches.len() != 3 {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    "a line binding does not hold its series branch and two shunts",
                ));
            }
            let endpoints = self.line_endpoint_nodes(world, line)?;
            let values = output_slot(out, slot_count, OutputTarget::Line(line));
            slot_count += 1;
            values.clear();
            for endpoint in 0..2 {
                let (u_dc, u_re, u_im) = node_voltage(layout, state, endpoints[endpoint]);
                // The series branch of this side plus the input terminal of this
                // side's shunt network; the ground resistor sits on the private
                // reference node and does not enter the endpoint column.
                let series =
                    terminal_current_at(layout, state, netlist, binds.branches[0], endpoint as u32);
                let shunt =
                    terminal_current_at(layout, state, netlist, binds.branches[1 + endpoint], 0);
                values.push(u_dc);
                values.push(u_re);
                values.push(u_im);
                values.push(series.0 + shunt.0);
                values.push(series.1 + shunt.1);
                values.push(series.2 + shunt.2);
            }
        }

        out.truncate(slot_count);
        Ok(())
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
        out.clear();
        for diagnostic in diagnostics {
            out.push(DiagnosticWire {
                severity: Severity::Critical,
                code: issue_code_number(diagnostic.code),
                message: diagnostic.message.clone().into_boxed_str(),
                time,
                target: self.diagnostic_target(diagnostic, ids),
            });
        }
    }

    /// World target of one core diagnostic, resolved by a one-shot scan of the
    /// one-way bindings.
    ///
    /// A core element is attributed to the element or line that owns it; a core
    /// node is attributed to the net bound to it, then to the first element
    /// whose internal-network or port node it is. The first candidate the
    /// session's identity tables can translate wins.
    fn diagnostic_target(&self, diagnostic: &Diagnostic, ids: &DocumentIds) -> Option<FrameTarget> {
        for core in &diagnostic.elements {
            for (element, binds) in &self.bindings.elements {
                if binds.prim_element.contains(core) || binds.ground.contains(core) {
                    if let Some(identity) = ids.identity_element(*element) {
                        return Some(FrameTarget::Element(identity));
                    }
                }
            }
            for (line, binds) in &self.bindings.lines {
                if binds.branches.contains(core) || binds.ground.contains(core) {
                    if let Some(identity) = ids.identity_line(*line) {
                        return Some(FrameTarget::Line(identity));
                    }
                }
            }
        }
        for node in &diagnostic.nodes {
            for (net, bound) in &self.bindings.nets {
                if bound == node {
                    if let Some(identity) = ids.identity_net(*net) {
                        return Some(FrameTarget::Net(identity));
                    }
                }
            }
            for (element, binds) in &self.bindings.elements {
                if binds.net_node.contains(node) || binds.port_node.contains(node) {
                    if let Some(identity) = ids.identity_element(*element) {
                        return Some(FrameTarget::Element(identity));
                    }
                }
            }
        }
        None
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
        let netlist = self.circuit.netlist();

        // Every live world object is modelled.
        for (index, _) in world.data.nets.iter() {
            if !self.bindings.nets.contains_key(&Id::<Net>::new(index)) {
                return Err("a world net has no core node");
            }
        }
        for (index, _) in world.data.elements.iter() {
            if !self
                .bindings
                .elements
                .contains_key(&Id::<Element>::new(index))
            {
                return Err("a world element has no core counterpart");
            }
        }
        for (index, _) in world.data.lines.iter() {
            if !self.bindings.lines.contains_key(&Id::<Line>::new(index)) {
                return Err("a world line has no core counterpart");
            }
        }

        // Every binding points at a live world object and a live core handle.
        for (net, node) in &self.bindings.nets {
            if world.data.nets.get(net.index()).is_none() {
                return Err("a net binding names a vacant world net");
            }
            if netlist.node(*node).is_none() {
                return Err("a net binding names a vacant core node");
            }
        }
        for (element, binds) in &self.bindings.elements {
            let Some(instance) = world.data.elements.get(element.index()) else {
                return Err("an element binding names a vacant world element");
            };
            let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
                return Err("a bound element's definition is not in the behavior pack");
            };
            if binds.prim_element.len() != definition.electrical_primitive_count() {
                return Err("an element binding has the wrong electrical-primitive count");
            }
            if binds.net_node.len() != definition.internal_net_count() as usize {
                return Err("an element binding has the wrong internal-network count");
            }
            if binds.port_node.len() != definition.ports.len() {
                return Err("an element binding has the wrong port count");
            }
            let grounds = definition
                .primitives
                .iter()
                .filter(|primitive| matches!(primitive, ElementPrimitive::Ground { .. }))
                .count();
            if binds.ground.len() != grounds {
                return Err("an element binding has the wrong grounding-resistor count");
            }
            for node in binds.net_node.iter().chain(binds.port_node.iter()) {
                if netlist.node(*node).is_none() {
                    return Err("an element binding names a vacant core node");
                }
            }
            for core in binds.prim_element.iter().chain(binds.ground.iter()) {
                if !self.bound_core_element_is_live(*core) {
                    return Err("an element binding names a vacant or dangling core element");
                }
            }
        }
        for (line, binds) in &self.bindings.lines {
            if world.data.lines.get(line.index()).is_none() {
                return Err("a line binding names a vacant world line");
            }
            if binds.branches.len() != 3 {
                return Err("a line binding does not hold the series branch and two shunts");
            }
            if binds.ground.len() != 2 {
                return Err("a line binding does not hold two grounding resistors");
            }
            if !matches!(
                netlist.element(binds.branches[0]).map(|value| &value.data),
                Some(ElementData::MutualNetwork(_))
            ) {
                return Err("a line's series branch is not a mutual network");
            }
            for shunt in &binds.branches[1..] {
                if !matches!(
                    netlist.element(*shunt).map(|value| &value.data),
                    Some(ElementData::CapacitorNetwork { .. })
                ) {
                    return Err("a line's shunt branch is not a capacitor network");
                }
            }
            for core in binds.branches.iter().chain(binds.ground.iter()) {
                if !self.bound_core_element_is_live(*core) {
                    return Err("a line binding names a vacant or dangling core element");
                }
            }
            let [from, to] = self
                .line_endpoint_nodes(world, *line)
                .map_err(|_| "a line endpoint does not resolve")?;
            if netlist.terminal_node(binds.branches[0], 0) != Some(from)
                || netlist.terminal_node(binds.branches[0], 1) != Some(to)
                || netlist.terminal_node(binds.branches[1], 0) != Some(from)
                || netlist.terminal_node(binds.branches[2], 0) != Some(to)
            {
                return Err("a line terminal is not on its endpoint node");
            }
        }

        // Grounding branches and the earth node.
        let mut any_ground = false;
        for binds in self.bindings.elements.values() {
            for core in &binds.ground {
                any_ground = true;
                if !self.ground_branch_returns_to_earth(*core) {
                    return Err("an element grounding branch is not a resistor to earth");
                }
            }
        }
        for binds in self.bindings.lines.values() {
            for core in &binds.ground {
                any_ground = true;
                if !self.ground_branch_returns_to_earth(*core) {
                    return Err("a line grounding branch is not a resistor to earth");
                }
            }
        }
        match self.earth {
            Some(earth) => {
                if !any_ground {
                    return Err("the earth node exists without a grounding branch");
                }
                if netlist.node(earth).is_none() {
                    return Err("the earth node is vacant");
                }
                if !netlist.is_preferred_reference(earth) {
                    return Err("the earth node is not the preferred reference");
                }
                let preferred = netlist
                    .iter_nodes()
                    .filter(|(_, node)| node.is_prefered_reference)
                    .count();
                if preferred != 1 {
                    return Err("a node other than earth is the preferred reference");
                }
            }
            None => {
                if any_ground {
                    return Err("a grounding branch exists without the earth node");
                }
                if netlist
                    .iter_nodes()
                    .any(|(_, node)| node.is_prefered_reference)
                {
                    return Err("a preferred reference exists without the earth node");
                }
            }
        }
        Ok(())
    }

    /// Whether a bound core element exists and none of its terminals is free or
    /// sits on a vacant node.
    fn bound_core_element_is_live(&self, element: Id<CoreElement>) -> bool {
        let Some(value) = self.circuit.netlist().element(element) else {
            return false;
        };
        value.terminals.iter().all(|terminal| match terminal {
            Some(node) => self.circuit.netlist().node(*node).is_some(),
            None => false,
        })
    }

    /// Whether a grounding resistor's second terminal sits on the earth node.
    fn ground_branch_returns_to_earth(&self, element: Id<CoreElement>) -> bool {
        let Some(value) = self.circuit.netlist().element(element) else {
            return false;
        };
        if !matches!(&value.data, ElementData::Resistor { .. }) {
            return false;
        }
        value.terminals.get(1).copied().flatten() == self.earth
    }

    /// Core node of one external port, if the element is bound.
    fn port_node_of(&self, terminal: ElementPortRef) -> Option<Id<CoreNode>> {
        let binds = self.bindings.elements.get(&terminal.element)?;
        binds.port_node.get(terminal.port.index() as usize).copied()
    }

    /// Core node of each line endpoint, in `(from, to)` order.
    ///
    /// This is the single place that maps a line's endpoint ports to core
    /// nodes: `new_line`/`update_line` attach the series branch and the shunt
    /// networks with it, `outputs` reads the endpoint voltages with it, the
    /// split paths re-home the line terminals with it, and `check_invariants`
    /// compares the bound wiring against it.
    fn line_endpoint_nodes(
        &self,
        world: &World,
        line: Id<Line>,
    ) -> Result<[Id<CoreNode>; 2], Diagnostics> {
        let Some(instance) = world.data.lines.get(line.index()) else {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                "line is not in the world",
            ));
        };
        let mut nodes = [Id::<CoreNode>::new(0); 2];
        for (slot, terminal) in [instance.from_port, instance.to_port].iter().enumerate() {
            let Some(element) = world.data.elements.get(terminal.element.index()) else {
                return Err(element_diagnostic(
                    IssueCode::InvalidConnection,
                    "a line endpoint is not in the world",
                ));
            };
            let Some(definition) = world.behavior_pack().element_def.get(element.proto) else {
                return Err(element_diagnostic(
                    IssueCode::InvalidElement,
                    "a line endpoint's element definition is not in the behavior pack",
                ));
            };
            if terminal.port.index() as usize >= definition.ports.len() {
                return Err(element_diagnostic(
                    IssueCode::InvalidConnection,
                    "a line endpoint port is out of range",
                ));
            }
            let Some(node) = self.port_node_of(*terminal) else {
                return Err(element_diagnostic(
                    IssueCode::InvalidConnection,
                    "a line endpoint element has no core counterpart",
                ));
            };
            nodes[slot] = node;
        }
        Ok(nodes)
    }

    /// Shared earth node, created on first use and marked as the preferred
    /// reference.
    fn earth_node(&mut self) -> Id<CoreNode> {
        match self.earth {
            Some(node) => node,
            None => {
                let node = self.circuit.add_node();
                self.circuit.set_preferred_reference(node, true);
                self.earth = Some(node);
                node
            }
        }
    }

    /// Removes the earth node once the last grounding branch is gone.
    fn remove_earth_if_unused(&mut self) {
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
        if other_grounds_exist {
            return;
        }
        if let Some(earth) = self.earth.take() {
            if self.circuit.netlist().node(earth).is_some() {
                self.circuit.set_preferred_reference(earth, false);
                self.remove_node_if_orphaned(earth);
            }
        }
    }

    /// Evaluates one line instance without touching the circuit.
    ///
    /// The characteristics are totals: they are evaluated against the instance
    /// parameters and the derived length, and never scaled by main.
    fn plan_line(&self, world: &World, line: Id<Line>) -> Result<LineAssembly, Diagnostics> {
        let Some(instance) = world.data.lines.get(line.index()) else {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                "line is not in the world",
            ));
        };
        let Some(definition) = world.behavior_pack().line_def.get(instance.proto) else {
            return Err(element_diagnostic(
                IssueCode::InvalidElement,
                "line definition is not in the behavior pack",
            ));
        };
        let key = world
            .behavior_pack()
            .line_def
            .key_of(instance.proto)
            .unwrap_or("?");
        if definition.params.len() != instance.params.len() {
            return Err(element_diagnostic(
                IssueCode::InvalidParameter,
                format!(
                    "line `{key}` has {} parameters but the definition declares {}",
                    instance.params.len(),
                    definition.params.len()
                ),
            ));
        }
        let Some(length) = world.line_length_m(line) else {
            return Err(element_diagnostic(
                IssueCode::InvalidConnection,
                format!("line `{key}` has no derivable electrical length"),
            ));
        };
        let characteristics = &definition.characteristics;
        let mut values = [0.0f64; 4];
        for (slot, (name, function)) in [
            ("resistance", &characteristics.resistance),
            ("l", &characteristics.l),
            ("shunt_capacitance", &characteristics.shunt_capacitance),
            (
                "grounding_resistance",
                &characteristics.grounding_resistance,
            ),
        ]
        .iter()
        .enumerate()
        {
            let value = eval_line_f64(function, &instance.params, length).map_err(|message| {
                element_diagnostic(
                    IssueCode::InvalidParameter,
                    format!("line `{key}` {name}: {message}"),
                )
            })?;
            if !value.is_finite() {
                return Err(element_diagnostic(
                    IssueCode::InvalidParameter,
                    format!("line `{key}` {name} is not finite"),
                ));
            }
            values[slot] = value;
        }
        let endpoints = self.line_endpoint_nodes(world, line)?;
        let [resistance, inductance, shunt_capacitance, grounding_resistance] = values;
        Ok(LineAssembly {
            series: ElementData::mutual_network(vec![resistance], inductance, Mat::identity(1)),
            shunt_capacitance: shunt_capacitance / 2.0,
            grounding_resistance,
            endpoints,
        })
    }

    /// Installs an already evaluated line instance into the circuit.
    ///
    /// Only infallible node and element creation happens here: the series
    /// branch on the two endpoint nodes, one shunt capacitor network per
    /// endpoint on a private reference node, and one grounding resistor from
    /// each reference node to the shared earth node.
    fn install_line(&mut self, line: Id<Line>, assembly: LineAssembly) {
        let mut branches: Vec<Id<CoreElement>> = Vec::with_capacity(3);
        let mut ground: Vec<Id<CoreElement>> = Vec::with_capacity(2);
        let mut shunts: Vec<Id<CoreElement>> = Vec::with_capacity(2);
        for endpoint in 0..2 {
            let reference = self.circuit.add_node();
            let shunt = self
                .circuit
                .add_element(ElementData::capacitor_network(Mat::filled(
                    1,
                    1,
                    assembly.shunt_capacitance,
                )));
            self.circuit.connect(shunt, 0, assembly.endpoints[endpoint]);
            self.circuit.connect(shunt, 1, reference);
            shunts.push(shunt);
            let earth = self.earth_node();
            let resistor = self
                .circuit
                .add_element(ElementData::resistor(assembly.grounding_resistance));
            self.circuit.connect(resistor, 0, reference);
            self.circuit.connect(resistor, 1, earth);
            ground.push(resistor);
        }
        let series = self.circuit.add_element(assembly.series);
        self.circuit.connect(series, 0, assembly.endpoints[0]);
        self.circuit.connect(series, 1, assembly.endpoints[1]);
        branches.push(series);
        branches.extend(shunts);
        self.bindings
            .lines
            .insert(line, LineBinds { branches, ground });
    }

    /// Reconnects the endpoint terminals of every bound line to the endpoint
    /// nodes the bindings now resolve to.
    ///
    /// The zero-impedance merge path already migrates all netlist terminals;
    /// the split paths ([`WorldCircuit::detach_terminal`] and
    /// [`WorldCircuit::delete_element`]) create fresh nodes for the split-off
    /// port groups, so the line terminals that used to sit on the old node must
    /// follow their endpoint. Series and shunt input terminals are the only
    /// line-owned terminals on an endpoint node; the shunt reference terminals
    /// and the grounding resistors stay on the private reference nodes.
    fn sync_line_terminals(&mut self, world: &World) {
        let mut moves: Vec<(Id<CoreElement>, u32, Id<CoreNode>)> = Vec::new();
        for (line, binds) in &self.bindings.lines {
            if binds.branches.len() < 3 {
                continue;
            }
            let Ok([from, to]) = self.line_endpoint_nodes(world, *line) else {
                continue;
            };
            moves.push((binds.branches[0], 0, from));
            moves.push((binds.branches[0], 1, to));
            moves.push((binds.branches[1], 0, from));
            moves.push((binds.branches[2], 0, to));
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

/// Evaluated line instance, before any core edit.
struct LineAssembly {
    /// Series resistance–mutual network, one port.
    series: ElementData,
    /// Shunt capacitance of each endpoint (half the total).
    shunt_capacitance: f64,
    /// Grounding resistance of each endpoint's reference node.
    grounding_resistance: f64,
    /// Core node of each endpoint, in `(from, to)` order.
    endpoints: [Id<CoreNode>; 2],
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
            ParamSource::LineLength | ParamSource::Output(_) | ParamSource::PortGroupMerged(_) => {
                None
            }
        }
    }
}

fn element_diagnostic(code: IssueCode, message: impl Into<String>) -> Diagnostics {
    vec![Diagnostic::new(code, message)]
}

/// Maps a rebuild failure onto the load path's core-restore error.
fn build_error_to_restore<E>(error: CircuitBuildError) -> CircuitLoadError<E> {
    match error {
        CircuitBuildError::Config(error) => CircuitLoadError::Config(error),
        CircuitBuildError::Content(issues) => {
            CircuitLoadError::Core(RestoreError::InvalidNetlist(issues))
        }
        CircuitBuildError::Compile(CompileError::InvalidNetlist(issues)) => {
            CircuitLoadError::Core(RestoreError::InvalidNetlist(issues))
        }
        CircuitBuildError::Compile(CompileError::InvalidInitialPlan(error)) => {
            CircuitLoadError::Core(RestoreError::InvalidInitialPlan(error))
        }
    }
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
            ParamSource::PortGroupMerged(_) => {
                return Err(format!(
                    "formal argument {index} reads a port-group merge state, which an element expression cannot provide"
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

/// Expression scope over one line instance's parameter values and its length.
struct LineScope<'a> {
    args: &'a [FormalArg],
    params: &'a [ExprValue],
    length: f64,
}

impl EvalScope for LineScope<'_> {
    fn param(&self, index: u32) -> Option<ExprValue> {
        let arg = self.args.get(index as usize)?;
        match arg.source {
            ParamSource::Param(index) => self.params.get(index as usize).cloned(),
            ParamSource::LineLength => Some(ExprValue::F64(self.length)),
            ParamSource::Output(_) | ParamSource::PortGroupMerged(_) => None,
        }
    }
}

fn line_scope<'a>(
    function: &'a Function,
    params: &'a [ExprValue],
    length: f64,
) -> Result<LineScope<'a>, String> {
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
            ParamSource::LineLength => {}
            ParamSource::Output(output) => {
                return Err(format!(
                    "formal argument {index} reads output {output}, which a line cannot provide"
                ));
            }
            ParamSource::PortGroupMerged(_) => {
                return Err(format!(
                    "formal argument {index} reads a port-group merge state, which a line expression cannot provide"
                ));
            }
        }
    }
    Ok(LineScope {
        args: &function.typ().formal_args,
        params,
        length,
    })
}

fn eval_line_f64(function: &Function, params: &[ExprValue], length: f64) -> Result<f64, String> {
    let scope = line_scope(function, params, length)?;
    function
        .eval_f64(&scope)
        .map_err(|error| format!("the expression cannot be evaluated: {error}"))
}

/// Local group-current carrier index of each terminal of a core element.
///
/// Mirrors the core declaration: two-terminal elements and networks have one
/// terminal per group except the last, which is the return; a mutual network or
/// an interface device has one group per adjacent terminal pair. `None` for a
/// return terminal or for an element whose grouping main cannot know.
fn carrier_slots(data: &ElementData, terminal_count: usize) -> Option<Vec<Option<u32>>> {
    let mut slots = vec![None; terminal_count];
    match data {
        ElementData::Resistor { .. }
        | ElementData::Capacitor { .. }
        | ElementData::Source { .. } => {
            if terminal_count != 2 {
                return None;
            }
            slots[0] = Some(0);
        }
        ElementData::ResistorNetwork { .. } | ElementData::CapacitorNetwork { .. } => {
            if terminal_count < 2 {
                return None;
            }
            for (terminal, slot) in slots.iter_mut().enumerate().take(terminal_count - 1) {
                *slot = Some(terminal as u32);
            }
        }
        ElementData::MutualNetwork(_)
        | ElementData::Generator(_)
        | ElementData::Vsc(_)
        | ElementData::Lcc(_) => {
            if terminal_count % 2 != 0 {
                return None;
            }
            for group in 0..terminal_count / 2 {
                slots[2 * group] = Some(group as u32);
            }
        }
        ElementData::Dynamic(_) => return None,
    }
    Some(slots)
}

/// Voltage of one core node: `(dc, ac_re, ac_im)`.
fn node_voltage(layout: &Layout, state: &State, node: Id<CoreNode>) -> (f64, f64, f64) {
    let Some(value) = layout
        .nodes
        .get(node.index() as usize)
        .and_then(Option::as_ref)
    else {
        return (0.0, 0.0, 0.0);
    };
    let dc = value.voltage[Channel::Dc.index()]
        .and_then(|index| state.x_dc.get(index as usize))
        .copied()
        .unwrap_or(0.0);
    let ac = value.voltage[Channel::Ac.index()]
        .and_then(|index| state.x_ac.get(index as usize))
        .copied()
        .unwrap_or_default();
    (dc, ac.re, ac.im)
}

/// Terminal current of one core element: `(dc, ac_re, ac_im)` per terminal.
///
/// A carrier terminal reads its group-current slot; a return terminal is the
/// negated sum of its group's carriers. An element whose block is skipped on a
/// channel has no slots there, so that channel's current is zero.
fn terminal_currents(
    layout: &Layout,
    state: &State,
    element: Id<CoreElement>,
    data: &ElementData,
    terminal_count: usize,
) -> Vec<(f64, f64, f64)> {
    let mut currents = vec![(0.0, 0.0, 0.0); terminal_count];
    let Some(slots) = carrier_slots(data, terminal_count) else {
        return currents;
    };
    let layout_value = layout
        .elements
        .get(element.index() as usize)
        .and_then(Option::as_ref);
    let dc_range = layout_value.and_then(|value| value.group_current[Channel::Dc.index()].clone());
    let ac_range = layout_value.and_then(|value| value.group_current[Channel::Ac.index()].clone());
    for (terminal, slot) in slots.iter().enumerate() {
        let Some(local) = slot else {
            continue;
        };
        let dc = dc_range
            .as_ref()
            .and_then(|range| state.x_dc.get((range.start + local) as usize))
            .copied()
            .unwrap_or(0.0);
        let ac = ac_range
            .as_ref()
            .and_then(|range| state.x_ac.get((range.start + local) as usize))
            .copied()
            .unwrap_or_default();
        currents[terminal] = (dc, ac.re, ac.im);
    }
    let negate = |value: (f64, f64, f64)| (-value.0, -value.1, -value.2);
    // Return terminals: the negated sum of their group's carriers.
    match data {
        ElementData::Resistor { .. }
        | ElementData::Capacitor { .. }
        | ElementData::Source { .. } => {
            currents[1] = negate(currents[0]);
        }
        ElementData::ResistorNetwork { .. } | ElementData::CapacitorNetwork { .. } => {
            if let Some(last) = currents.len().checked_sub(1) {
                let mut sum = (0.0, 0.0, 0.0);
                for value in &currents[..last] {
                    sum.0 += value.0;
                    sum.1 += value.1;
                    sum.2 += value.2;
                }
                currents[last] = negate(sum);
            }
        }
        _ => {
            for group in 0..terminal_count / 2 {
                let carrier = 2 * group;
                if carrier + 1 < terminal_count {
                    currents[carrier + 1] = negate(currents[carrier]);
                }
            }
        }
    }
    currents
}

/// Current of one terminal of one core element.
fn terminal_current_at(
    layout: &Layout,
    state: &State,
    netlist: &Netlist,
    element: Id<CoreElement>,
    terminal: u32,
) -> (f64, f64, f64) {
    let Some(value) = netlist.element(element) else {
        return (0.0, 0.0, 0.0);
    };
    let terminal_count = value.terminals.len();
    terminal_currents(layout, state, element, &value.data, terminal_count)
        .get(terminal as usize)
        .copied()
        .unwrap_or((0.0, 0.0, 0.0))
}

/// Reserves one output slot and returns its reusable value buffer.
///
/// Slots and their capacity are kept across calls, so a steady-state frame does
/// not allocate.
fn output_slot<'a>(
    out: &'a mut Vec<OutputColumn>,
    index: usize,
    target: OutputTarget,
) -> &'a mut Vec<f64> {
    if index == out.len() {
        out.push(OutputColumn {
            target,
            values: Vec::new(),
        });
    } else {
        out[index].target = target;
    }
    &mut out[index].values
}

/// Declaration-order number of an [`IssueCode`], as the wire protocol expects.
fn issue_code_number(code: IssueCode) -> u16 {
    match code {
        IssueCode::InvalidParameter => 1,
        IssueCode::InvalidElement => 2,
        IssueCode::InvalidConnection => 3,
        IssueCode::InvalidTopology => 4,
        IssueCode::InvalidInitialValue => 5,
        IssueCode::UndeclaredChannel => 6,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use ccineud_common::expression::{Function, FunctionType, Inst, Type, Value};
    use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
    use ccineud_common::proto::s2c::{FrameTarget, Severity};
    use ccineud_common::proto::{DocumentIds, ObjId};
    use ccineud_common::registry::element::{
        ElementDef, ElementPort, ElementPrimitive, InternalNet, PortDef,
    };
    use ccineud_common::registry::tag::TagSet;
    use ccineud_common::registry::tile::TileRegistry;
    use ccineud_common::registry::{BehaviorPack, ContentHash, SCHEMA_VERSION};
    use ccineud_common::world::{Element, ElementPortRef, Line, World};
    use ccineud_core::config::Config;
    use ccineud_core::diag::{Diagnostic, IssueCode};
    use ccineud_core::model::ElementData;
    use ccineud_core::scheme::Scheme;
    use ccineud_core::world::Circuit;
    use ccineud_resources::registry::RegistryBuilder;
    use ccineud_util::id::Id;

    use super::{CircuitBindings, OutputTarget, StepControl, WorldCircuit};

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
        World::new(crate::test_support::builtin_behavior_pack())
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
        let breaker_primitive = breaker_binds.prim_element[0];

        let load_binds = &circuit.bindings.elements[&load];
        assert_eq!(load_binds.prim_element.len(), 2);
        assert_eq!(load_binds.net_node, vec![node2, node1]);
        assert_eq!(load_binds.port_node, vec![node2, node1]);

        // A parameter change replaces the primitive data in place and keeps
        // every handle, node and binding.
        world
            .set_element_param_at(breaker, 0, Value::Bool(false))
            .expect("breaker opens");
        circuit
            .update_element(&world, breaker)
            .expect("breaker rebuild");
        circuit.commit().expect("the updated circuit compiles");
        assert!(!circuit.circuit.state().edits_pending);
        let rebuilt = &circuit.bindings.elements[&breaker];
        assert_eq!(rebuilt.prim_element, vec![breaker_primitive]);
        assert_eq!(rebuilt.prim_element.len(), 1);
        assert_eq!(rebuilt.net_node, vec![node1, node2]);
        assert_eq!(rebuilt.port_node, vec![node1, node2]);
        assert_eq!(circuit.bindings.nets[&n1], node1);
        assert_eq!(circuit.bindings.nets[&n2], node2);
        assert!(matches!(
            circuit
                .circuit
                .netlist()
                .element(breaker_primitive)
                .expect("the primitive still exists")
                .data,
            ElementData::Resistor { r } if r > 1.0e9
        ));

        // Deleting the load keeps both nets and their nodes.
        circuit.delete_element(&world, load).expect("load removal");
        circuit.commit().expect("the reduced circuit compiles");
        assert!(!circuit.bindings.elements.contains_key(&load));
        assert_eq!(circuit.bindings.nets[&n1], node1);
        assert_eq!(circuit.bindings.nets[&n2], node2);
    }

    #[test]
    fn updating_an_element_keeps_its_line_connected() {
        let mut world = builtin_world();
        let from = element(&mut world, "element.breaker");
        let to = element(&mut world, "element.breaker");
        world
            .move_element(from, Transform::at(Vec3::new(0.0, 0.0, 0.0)))
            .expect("from placement");
        world
            .move_element(to, Transform::at(Vec3::new(12.0, 0.0, 0.0)))
            .expect("to placement");
        let n1 = world.add_net();
        let n2 = world.add_net();
        // Only the far ports join world nets; the line endpoints live on the
        // breakers' free port groups, which the old rebuild used to replace.
        world.attach_terminal(port(from, 1), n1).expect("from out");
        world.attach_terminal(port(to, 1), n2).expect("to out");
        let proto = world
            .behavior_pack()
            .line_def
            .find("line.overhead")
            .expect("`line.overhead` is in the builtin pack");
        let line = world
            .add_line(proto, port(from, 0), port(to, 0), Vec::new(), Vec::new())
            .expect("line placement");

        let mut circuit =
            WorldCircuit::new(&world, Config::default(), zero_step()).expect("line world compiles");
        let element_before = circuit.bindings.elements[&from].clone();
        let line_before = circuit.bindings.lines[&line].clone();
        let nets_before = circuit.bindings.nets.clone();
        let endpoints = circuit
            .line_endpoint_nodes(&world, line)
            .expect("line endpoints resolve");

        world
            .set_element_param_at(from, 0, Value::Bool(false))
            .expect("breaker opens");
        circuit
            .update_element(&world, from)
            .expect("breaker update");
        circuit.commit().expect("the updated circuit compiles");

        assert_eq!(circuit.bindings.elements[&from], element_before);
        assert_eq!(circuit.bindings.lines[&line], line_before);
        assert_eq!(circuit.bindings.nets, nets_before);
        assert_eq!(
            circuit
                .line_endpoint_nodes(&world, line)
                .expect("line endpoints still resolve"),
            endpoints
        );
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(line_before.branches[0], 0),
            Some(endpoints[0])
        );
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(line_before.branches[0], 1),
            Some(endpoints[1])
        );
        assert_eq!(circuit.check_invariants(&world), Ok(()));
        assert!(matches!(
            circuit
                .circuit
                .netlist()
                .element(element_before.prim_element[0])
                .expect("the primitive still exists")
                .data,
            ElementData::Resistor { r } if r > 1.0e9
        ));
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
    fn a_rejected_element_update_leaves_the_core_element_alone() {
        let mut world = builtin_world();
        let breaker = element(&mut world, "element.breaker");
        let mut circuit = circuit();
        circuit
            .new_element(&world, breaker)
            .expect("breaker assembly");
        circuit.commit().expect("the breaker circuit compiles");
        let bindings_before = circuit.bindings.clone();
        let primitive = bindings_before.elements[&breaker].prim_element[0];
        let resistance_before = match &circuit
            .circuit
            .netlist()
            .element(primitive)
            .expect("breaker primitive")
            .data
        {
            ElementData::Resistor { r } => *r,
            other => panic!("the breaker primitive is not a resistor: {other:?}"),
        };

        let (_pack, data) = world.behavior_pack_and_data_mut();
        data.elements
            .get_mut(breaker.index())
            .expect("breaker")
            .params[0] = Value::F64(1.0);

        let diagnostics = circuit
            .update_element(&world, breaker)
            .expect_err("a rejected plan must fail the update");
        assert!(!diagnostics.is_empty());
        assert_eq!(circuit.bindings, bindings_before);
        let resistance_after = match &circuit
            .circuit
            .netlist()
            .element(primitive)
            .expect("breaker primitive")
            .data
        {
            ElementData::Resistor { r } => *r,
            other => panic!("the breaker primitive is not a resistor: {other:?}"),
        };
        assert_eq!(resistance_before.to_bits(), resistance_after.to_bits());
        assert!(!circuit.circuit.state().edits_pending);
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

    #[test]
    fn workshop_generator_grounds_its_internal_neutral_node() {
        let mut world = builtin_world();
        let workshop = element(&mut world, "element.generator.workshop");
        let mut circuit = circuit();
        circuit
            .new_element(&world, workshop)
            .expect("workshop assembly");
        circuit.commit().expect("the workshop circuit compiles");

        let binds = &circuit.bindings.elements[&workshop];
        assert_eq!(binds.port_node.len(), 3);
        assert_eq!(binds.net_node.len(), 4);
        assert_eq!(binds.prim_element.len(), 1);
        assert_eq!(binds.ground.len(), 1);

        let neutral = binds.net_node[3];
        assert!(binds.port_node.iter().all(|node| *node != neutral));
        let earth = circuit.earth.expect("the neutral ground creates earth");
        assert!(circuit.circuit.netlist().is_preferred_reference(earth));
        assert_eq!(
            circuit.circuit.netlist().terminal_node(binds.ground[0], 0),
            Some(neutral)
        );
        assert_eq!(
            circuit.circuit.netlist().terminal_node(binds.ground[0], 1),
            Some(earth)
        );
        let before = binds.clone();
        world
            .set_element_param_at(workshop, 0, Value::F64(2.0))
            .expect("flux changes");
        circuit
            .update_element(&world, workshop)
            .expect("workshop update");
        circuit.commit().expect("the updated workshop compiles");
        assert_eq!(circuit.bindings.elements[&workshop], before);
        assert_eq!(circuit.earth, Some(earth));
        assert_eq!(circuit.check_invariants(&world), Ok(()));
    }

    /// Two buses joined by a builtin overhead line, placed ten metres apart.
    fn line_world() -> (World, Id<Element>, Id<Element>, Id<Line>) {
        let mut world = builtin_world();
        let from = element(&mut world, "element.bus");
        let to = element(&mut world, "element.bus");
        world
            .move_element(from, Transform::at(Vec3::new(0.0, 0.0, 0.0)))
            .expect("from placement");
        world
            .move_element(to, Transform::at(Vec3::new(12.0, 0.0, 0.0)))
            .expect("to placement");
        let n1 = world.add_net();
        let n2 = world.add_net();
        world.attach_terminal(port(from, 0), n1).expect("from tap");
        world.attach_terminal(port(to, 0), n2).expect("to tap");
        let proto = world
            .behavior_pack()
            .line_def
            .find("line.overhead")
            .expect("`line.overhead` is in the builtin pack");
        let line = world
            .add_line(proto, port(from, 0), port(to, 0), Vec::new(), Vec::new())
            .expect("line placement");
        (world, from, to, line)
    }

    fn zero_step() -> StepControl {
        StepControl {
            max_dt_attempts: 0,
            transient_window_s: 0.0,
        }
    }

    fn series_inductance(circuit: &WorldCircuit, line: Id<Line>) -> f64 {
        let core = circuit.bindings.lines[&line].branches[0];
        match &circuit
            .circuit
            .netlist()
            .element(core)
            .expect("series branch")
            .data
        {
            ElementData::MutualNetwork(network) => network.l0(),
            other => panic!("the series branch is not a mutual network: {other:?}"),
        }
    }

    #[test]
    fn a_builtin_line_assembles_reports_and_round_trips() {
        let (world, from, to, line) = line_world();
        let mut circuit =
            WorldCircuit::new(&world, Config::default(), zero_step()).expect("line world compiles");
        assert!(!circuit.circuit.state().edits_pending);

        // `line.overhead` declares zero shunt capacitance and zero grounding
        // resistance; both are legal values and must assemble, not be skipped.
        assert!(circuit.earth.is_some(), "the line grounds its shunt nodes");
        let binds = &circuit.bindings.lines[&line];
        assert_eq!(binds.branches.len(), 3);
        assert_eq!(binds.ground.len(), 2);
        assert_eq!(circuit.bindings.elements.len(), 2);
        assert_eq!(circuit.bindings.nets.len(), 2);
        assert!(series_inductance(&circuit, line) > 0.0);
        assert_eq!(circuit.check_invariants(&world), Ok(()));

        let mut out = Vec::new();
        circuit.outputs(&world, &mut out).expect("outputs");
        assert_eq!(out.len(), 3, "two elements and one line");
        assert_eq!(out[0].target, OutputTarget::Element(from));
        assert_eq!(out[1].target, OutputTarget::Element(to));
        assert_eq!(out[2].target, OutputTarget::Line(line));
        for column in &out {
            let expected = match column.target {
                OutputTarget::Line(_) => 12,
                OutputTarget::Element(_) => 12,
                OutputTarget::Net(_) => 0,
            };
            assert_eq!(column.values.len(), expected);
            assert!(column.values.iter().all(|value| value.is_finite()));
        }

        assert!(circuit.diagnostics().is_empty());
        let info = circuit.state_info();
        assert_eq!(info.omega, Config::default().initial_omega);
        assert!(!info.edits_pending);

        // Advance once so the save carries a non-trivial run state.
        circuit.advance(0.001).expect("one step converges");

        // Save and load must reproduce the run state and the bindings.
        let mut bytes = Vec::new();
        circuit.save(&mut bytes).expect("save");
        let mut source = &bytes[..];
        let restored = WorldCircuit::load(&world, &mut source, zero_step()).expect("load");
        assert_eq!(restored.check_invariants(&world), Ok(()));
        assert_eq!(restored.bindings, circuit.bindings);
        assert_eq!(
            restored.circuit.state_ref().x_dc,
            circuit.circuit.state_ref().x_dc
        );
        assert_eq!(
            restored.circuit.state_ref().x_ac,
            circuit.circuit.state_ref().x_ac
        );

        // Diagnostic translation: a core branch is attributed to its line, a
        // core node to the net bound to it.
        let series = circuit.bindings.lines[&line].branches[0];
        let net = *circuit.bindings.nets.keys().next().expect("a bound net");
        let diagnostics = vec![
            Diagnostic::new(IssueCode::InvalidTopology, "boom").with_element(series),
            Diagnostic::new(IssueCode::InvalidParameter, "net")
                .with_node(circuit.bindings.nets[&net]),
        ];
        let mut ids = DocumentIds::new();
        ids.lines.bind(line, ObjId::new(1));
        ids.nets.bind(net, ObjId::new(2));
        let mut wire = Vec::new();
        circuit.diagnostics_to_wire(&diagnostics, &ids, 3.5, &mut wire);
        assert_eq!(wire.len(), 2);
        assert_eq!(wire[0].severity, Severity::Critical);
        assert_eq!(wire[0].code, 4);
        assert_eq!(wire[0].time, 3.5);
        assert_eq!(wire[0].target, Some(FrameTarget::Line(ObjId::new(1))));
        assert_eq!(wire[1].code, 1);
        assert_eq!(wire[1].target, Some(FrameTarget::Net(ObjId::new(2))));
    }

    #[test]
    fn a_zero_length_line_assembles() {
        // Both buses sit at the origin, so the derived characteristics are
        // `r = 0` and `l = 0`; the core treats the series branch as an ideal
        // contact but must still compile it.
        let mut world = builtin_world();
        let from = element(&mut world, "element.bus");
        let to = element(&mut world, "element.bus");
        let a = world.add_net();
        let b = world.add_net();
        world.attach_terminal(port(from, 0), a).expect("tap a");
        world.attach_terminal(port(to, 0), b).expect("tap b");
        let proto = world
            .behavior_pack()
            .line_def
            .find("line.overhead")
            .expect("builtin line");
        let line = world
            .add_line(proto, port(from, 0), port(to, 0), Vec::new(), Vec::new())
            .expect("line placement");
        assert_eq!(world.line_length_m(line), Some(0.0));

        let mut circuit =
            WorldCircuit::new(&world, Config::default(), zero_step()).expect("zero line compiles");
        assert_eq!(series_inductance(&circuit, line), 0.0);
        assert_eq!(circuit.check_invariants(&world), Ok(()));
        let mut out = Vec::new();
        circuit.outputs(&world, &mut out).expect("outputs");
        assert!(out
            .iter()
            .flat_map(|column| &column.values)
            .all(|value| value.is_finite()));
    }

    #[test]
    fn moving_an_endpoint_rebuilds_the_line() {
        let (mut world, _from, to, line) = line_world();
        let mut circuit =
            WorldCircuit::new(&world, Config::default(), zero_step()).expect("line world compiles");
        let before = series_inductance(&circuit, line);
        let binds_before = circuit.bindings.lines[&line].clone();
        let reference_from = circuit
            .circuit
            .netlist()
            .terminal_node(binds_before.branches[1], 1)
            .expect("first shunt reference node");
        let reference_to = circuit
            .circuit
            .netlist()
            .terminal_node(binds_before.branches[2], 1)
            .expect("second shunt reference node");

        world
            .move_element(to, Transform::at(Vec3::new(30.0, 0.0, 0.0)))
            .expect("endpoint moves");
        circuit.move_element(&world, to).expect("line rebuild");
        circuit.commit().expect("the rebuilt circuit compiles");

        // The series branch is re-evaluated in place: the longer route carries
        // more inductance and every line handle and reference node survives.
        assert!(series_inductance(&circuit, line) > before);
        assert_eq!(circuit.bindings.lines[&line], binds_before);
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(binds_before.branches[1], 1),
            Some(reference_from)
        );
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(binds_before.branches[2], 1),
            Some(reference_to)
        );
        assert_eq!(circuit.check_invariants(&world), Ok(()));
        let mut out = Vec::new();
        circuit.outputs(&world, &mut out).expect("outputs");
        assert_eq!(out.len(), 3);
        assert!(out
            .iter()
            .flat_map(|column| &column.values)
            .all(|value| value.is_finite()));
    }

    #[test]
    fn moving_a_line_endpoint_keeps_its_branches_and_reference_nodes() {
        let mut world = builtin_world();
        let from = element(&mut world, "element.bus");
        let to = element(&mut world, "element.bus");
        let other = element(&mut world, "element.bus");
        world
            .move_element(to, Transform::at(Vec3::new(12.0, 0.0, 0.0)))
            .expect("to placement");
        world
            .move_element(other, Transform::at(Vec3::new(24.0, 0.0, 0.0)))
            .expect("other placement");
        let n1 = world.add_net();
        let n2 = world.add_net();
        let n3 = world.add_net();
        world.attach_terminal(port(from, 0), n1).expect("from tap");
        world.attach_terminal(port(to, 0), n2).expect("to tap");
        world
            .attach_terminal(port(other, 0), n3)
            .expect("other tap");
        let proto = world
            .behavior_pack()
            .line_def
            .find("line.overhead")
            .expect("`line.overhead` is in the builtin pack");
        let line = world
            .add_line(proto, port(from, 0), port(to, 0), Vec::new(), Vec::new())
            .expect("line placement");

        let mut circuit =
            WorldCircuit::new(&world, Config::default(), zero_step()).expect("line world compiles");
        let binds_before = circuit.bindings.lines[&line].clone();
        let references = [
            circuit
                .circuit
                .netlist()
                .terminal_node(binds_before.branches[1], 1)
                .expect("first shunt reference node"),
            circuit
                .circuit
                .netlist()
                .terminal_node(binds_before.branches[2], 1)
                .expect("second shunt reference node"),
        ];
        let old_to_node = circuit.bindings.elements[&to].port_node[0];

        world
            .attach_line_end(line, port(other, 0))
            .expect("line endpoint moves");
        circuit.update_line(&world, line).expect("line update");
        circuit.commit().expect("the updated circuit compiles");

        assert_eq!(circuit.bindings.lines[&line], binds_before);
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(binds_before.branches[1], 1),
            Some(references[0])
        );
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(binds_before.branches[2], 1),
            Some(references[1])
        );
        assert_eq!(circuit.bindings.elements[&to].port_node[0], old_to_node);
        let endpoints = circuit
            .line_endpoint_nodes(&world, line)
            .expect("line endpoints resolve");
        assert!(endpoints.contains(&circuit.bindings.elements[&other].port_node[0]));
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(binds_before.branches[0], 0),
            Some(endpoints[0])
        );
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(binds_before.branches[0], 1),
            Some(endpoints[1])
        );
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(binds_before.branches[1], 0),
            Some(endpoints[0])
        );
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(binds_before.branches[2], 0),
            Some(endpoints[1])
        );
        assert_eq!(circuit.check_invariants(&world), Ok(()));
    }

    #[test]
    fn a_split_keeps_line_terminals_on_their_endpoint() {
        let mut world = builtin_world();
        let from = element(&mut world, "element.bus");
        let to = element(&mut world, "element.bus");
        world
            .move_element(to, Transform::at(Vec3::new(9.0, 0.0, 0.0)))
            .expect("to placement");
        let a = world.add_net();
        let b = world.add_net();
        let c = world.add_net();
        world.attach_terminal(port(from, 0), a).expect("tap a");
        world.attach_terminal(port(from, 1), b).expect("tap b");
        world.attach_terminal(port(to, 0), c).expect("tap c");
        let proto = world
            .behavior_pack()
            .line_def
            .find("line.overhead")
            .expect("builtin line");
        let line = world
            .add_line(proto, port(from, 0), port(to, 0), Vec::new(), Vec::new())
            .expect("line placement");

        let mut circuit =
            WorldCircuit::new(&world, Config::default(), zero_step()).expect("line world compiles");
        let node = circuit.bindings.nets[&b];
        assert_eq!(circuit.bindings.nets[&a], node);

        // Detaching the smaller net leaves the bus port group on the larger
        // one, so the group takes a fresh core node; the line terminal must
        // follow it.
        world.detach_terminal(port(from, 0)).expect("world detach");
        circuit
            .detach_terminal(&world, port(from, 0))
            .expect("core split");
        circuit.commit().expect("the split circuit compiles");
        assert_ne!(circuit.bindings.nets[&a], circuit.bindings.nets[&b]);
        let endpoint = circuit.bindings.elements[&from].port_node[0];
        assert_eq!(
            circuit
                .circuit
                .netlist()
                .terminal_node(circuit.bindings.lines[&line].branches[0], 0),
            Some(endpoint)
        );
        assert_eq!(circuit.check_invariants(&world), Ok(()));
    }

    #[test]
    fn deleting_a_line_drops_its_branches_and_earth() {
        let (mut world, _from, _to, line) = line_world();
        let mut circuit =
            WorldCircuit::new(&world, Config::default(), zero_step()).expect("line world compiles");
        let earth = circuit.earth.expect("the line creates earth");
        world.remove_line(line).expect("world line removal");
        circuit.delete_line(&world, line).expect("line removal");
        assert!(circuit.bindings.lines.is_empty());
        assert_eq!(circuit.earth, None);
        assert!(circuit.circuit.netlist().node(earth).is_none());
        circuit.commit().expect("the reduced circuit compiles");
        assert_eq!(circuit.check_invariants(&world), Ok(()));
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
            default_preset: None,
            element_def: elements.finish().expect("element table"),
            line_def: RegistryBuilder::new().finish().expect("empty lines"),
        }
    }

    fn grounded_pack() -> BehaviorPack {
        let mut elements: RegistryBuilder<ElementDef> = RegistryBuilder::new();
        elements.add(
            "element.grounded",
            ElementDef {
                bounding_box: ccineud_common::math::BoundingBox {
                    lower: ccineud_common::math::Vec3::new(-0.05, -0.05, -0.05),
                    upper: ccineud_common::math::Vec3::new(0.05, 0.05, 0.05),
                },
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
                bounding_box: ccineud_common::math::BoundingBox {
                    lower: ccineud_common::math::Vec3::new(-0.05, -0.05, -0.05),
                    upper: ccineud_common::math::Vec3::new(0.05, 0.05, 0.05),
                },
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
                bounding_box: ccineud_common::math::BoundingBox {
                    lower: ccineud_common::math::Vec3::new(-0.05, -0.05, -0.05),
                    upper: ccineud_common::math::Vec3::new(0.05, 0.05, 0.05),
                },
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
