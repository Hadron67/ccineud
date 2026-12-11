use std::collections::BTreeMap;

use ccineud_common::proto::s2c::DiagnosticWire;
use ccineud_common::proto::DocumentIds;
use ccineud_common::world::{Element, ElementPortRef, Line, Net, World};
use ccineud_core::config::{Config, ConfigError};
use ccineud_core::diag::Diagnostics;
use ccineud_core::model::{Element as CoreElement, Node as CoreNode};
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
        let _ = (self, world, element);
        todo!("assemble one element instance and record its bindings")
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
        let _ = (self, world, element);
        todo!("drop and re-assemble one element instance")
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
        let _ = (self, world, element);
        todo!("remove one element's core counterparts and re-home the nets it held")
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
        let _ = (self, net);
        todo!("create the core node of one world net")
    }

    /// Removes the core node of a world net that was removed.
    ///
    /// The net is empty by the time the update reaches this point:
    /// [`WorldCircuit::detach_terminal`] has already given every former terminal
    /// its own node, so the node can be dropped without touching an element.
    pub fn delete_net(&mut self, net: Id<Net>) -> Result<(), Diagnostics> {
        let _ = (self, net);
        todo!("remove the core node and the binding of one world net")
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
        let _ = (self, world, terminal);
        todo!("recompute the zero-impedance component of one attached terminal")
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
        let _ = (self, world, terminal);
        todo!("recompute the zero-impedance component of one detached terminal")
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
}
