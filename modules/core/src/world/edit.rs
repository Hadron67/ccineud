//! Editing, structural grading and commit.
//!
//! Edit methods only check their own local preconditions and immediately write
//! the netlist; the invalidation level is computed automatically:
//!
//! * topology edits (`add`/`remove`/`connect`/`disconnect`/reference
//!   preference) are structural;
//! * `modify_element` compares the declarations, the plan skeletons and the
//!   coefficients of the old and new data;
//! * `finish_edits` runs the structural check and commits the rebuild.
//!
//! # Grading `modify_element`
//!
//! The library, not the caller, decides the cost of a data replacement. Before
//! writing the new data it produces a local probe from both the old and the new
//! element and takes the highest level that differs:
//!
//! | level | comparison |
//! |:--|:--|
//! | `Structure` | declaration differs: terminal count, connection-group partition, extra unknowns, interface unknowns (kind and default rule), measurements, frequency report, output columns (count, order, code, unit), or either declaration overflows |
//! | `Structure` | either channel's plan differs: rows, `K`/`C` positions, source columns (row, origin, coefficient, complexity) or voltage edges |
//! | `Numeric` | same plans, but a `K` or `C` coefficient differs bitwise on either channel |
//! | `Rhs` | same `K`/`C`, but a `Data` source value differs |
//! | `None` | all of the above equal (interface-side parameters are read directly by the next evaluation) |
//!
//! The probe compares the two elements in isolation: no handles, no global
//! slots and no dependency on the current compiled product. It uses a
//! provisional context ($dt = 1$, trapezoidal scheme, the current $\omega$);
//! the next numeric build always runs with the caller's real `dt` and scheme, so
//! a probe never has to be exact for contexts that require a numeric rebuild
//! anyway. A different terminal count is rejected instead of graded: the caller
//! has to remove and re-add the element.
//!
//! Grading is conservative: any difference in the declaration or in a plan
//! skeleton must be structural, even if the difference looks numerically
//! irrelevant. Over-grading costs one extra rebuild; under-grading would solve
//! the wrong system. A numeric-level edit leaves `Compiled`, `Layout` and
//! `topo_epoch` bit-identical; only the numeric entries of the affected blocks
//! are queued.
//!
//! # Commit
//!
//! `finish_edits` is the only commit point:
//!
//! 1. a structural level recompiles with `compile_reusing` (unchanged clusters
//!    keep their symbolic LU), validates the initial-value plan, carries the
//!    surviving state values over by semantic key, and only then transfers the
//!    symbolic factorisations and installs the new product;
//! 2. a numeric or right-hand-side level keeps the compiled product; the numeric
//!    entries stay queued for the next `advance`, right-hand-side entries are
//!    dropped because source values are re-read every step;
//! 3. the output-column cache is marked dirty, and the edit gate is released.
//!
//! A failed compile, check or plan validation changes nothing: the netlist keeps
//! the edited form, `topo_epoch` and the products stay as they were, and the
//! circuit remains in the editing state so the caller can fix the netlist and
//! commit again. There is deliberately no per-edit rollback.
//!
//! `compact` is the other commit path: it compacts a clone of the netlist,
//! compiles it without reuse, remaps the initial-value plan, carries the state
//! over with the remap and installs everything only after the checks pass. Old
//! handles are invalid after it returns; the returned `Remap` is the only way to
//! translate them.

use std::collections::BTreeMap;

use crate::compile::{compile, compile_reusing};
use crate::config::InitialPlan;
use crate::field::Complex64;
use crate::model::spec::{
    Coefficients, ElementPlan, ElementSpec, FreqReport, InitRule, MeasureTarget, PlanCtx, StampCtx,
};
use crate::model::{Channel, Element, ElementData, ElementOp, Node, Remap};
use crate::run::{validate_initial_plan_lenient, State};
use crate::scheme::Scheme;
use ccineud_util::id::Id;

use super::error::{CompileError, InvalidInitialPlan};
use super::{Circuit, DirtyLevel};

/// Result of one `finish_edits`.
#[derive(Clone, Debug, PartialEq)]
pub struct EditReport {
    /// Structural version after the commit.
    pub topo_epoch: u32,
    /// Whether the commit was structural.
    pub structure_changed: bool,
    /// Highest accumulated invalidation level.
    pub level: DirtyLevel,
}

impl Circuit {
    /// Adds a node.
    ///
    /// The node has no terminals and `is_prefered_reference == false`; nothing
    /// else is required before the next `finish_edits`.
    pub fn add_node(&mut self) -> Id<Node> {
        let node = self.netlist.add_node();
        self.mark_edit(None, DirtyLevel::Structure);
        node
    }

    /// Removes a node without terminals.
    ///
    /// There is no cascade: disconnect the terminals first. The slot returns to
    /// the netlist free list at the next commit and may be reused by a later
    /// node.
    ///
    /// # Panics
    ///
    /// Panics when the handle is vacant or the node still carries terminals;
    /// both are visible in [`Circuit::netlist`].
    pub fn remove_node(&mut self, node: Id<Node>) {
        self.netlist.remove_node(node);
        self.mark_edit(None, DirtyLevel::Structure);
    }

    /// Sets the reference-point preference.
    ///
    /// Only reference selection changes, not connectivity. A value change is
    /// structural (the reference and the numbering may move); setting the
    /// current value is a no-op and records nothing.
    ///
    /// # Panics
    ///
    /// Panics when the handle is vacant.
    pub fn set_preferred_reference(&mut self, node: Id<Node>, preferred: bool) {
        let changed = self.netlist.set_preferred_reference(node, preferred);
        if changed {
            self.mark_edit(None, DirtyLevel::Structure);
        }
    }

    /// Adds an element.
    ///
    /// The terminal count and table come from the data's declaration; every
    /// terminal starts unconnected (`None`). Neither parameter ranges nor the
    /// connection of the terminals is checked here: the declaration is
    /// re-filled and validated at `finish_edits`, and `None` becomes a private
    /// node at compile time.
    pub fn add_element(&mut self, data: ElementData) -> Id<Element> {
        let element = self.netlist.add_element(data);
        self.mark_edit(None, DirtyLevel::Structure);
        element
    }

    /// Removes an element and its reverse indices.
    ///
    /// The element's reverse entries are removed from the nodes immediately; its
    /// slots disappear from the compiled product and the state at the next
    /// `finish_edits`.
    ///
    /// # Panics
    ///
    /// Panics when the handle is vacant.
    pub fn remove_element(&mut self, element: Id<Element>) {
        self.netlist.remove_element(element);
        self.mark_edit(None, DirtyLevel::Structure);
    }

    /// Replaces an element's data in place, grading the change automatically.
    ///
    /// The invalidation level is the highest difference between the old and new
    /// data (declaration, plan skeleton, `K`/`C` values, `Data` source values);
    /// the caller does not declare it. The probe context is provisional (unit
    /// step, trapezoidal scheme, current `omega`); the next numeric build uses
    /// the real context. See the module documentation for the comparison table.
    ///
    /// # Panics
    ///
    /// Panics when the handle is vacant or the new data declares a different
    /// terminal count; both are checkable through [`Circuit::netlist`]. A
    /// terminal-count change requires `remove_element` + `add_element`.
    pub fn modify_element(&mut self, element: Id<Element>, data: ElementData) {
        let old = self
            .netlist
            .element(element)
            .unwrap_or_else(|| panic!("element {element:?} is vacant"))
            .data
            .clone();
        assert_eq!(
            old.terminal_count(),
            data.terminal_count(),
            "changing the terminal count of element {element:?} requires remove + add"
        );
        // The last accepted step context is not stored, so grading uses a
        // provisional unit step. The next advance always rebuilds with the
        // caller's actual `dt` and scheme anyway.
        let ctx = GradeCtx {
            dt: 1.0,
            scheme: Scheme::Trapezoidal,
            omega: self.state.omega,
        };
        let level = grade(&old, &data, &ctx);
        self.netlist.replace_element_data(element, data);
        self.mark_edit(Some(element), level);
    }

    /// Connects a free terminal.
    ///
    /// Writes the element-to-node direction and the node's reverse entry. Two
    /// elements are connected directly by creating a node and connecting both
    /// terminals to it; there is no special direct-connection path.
    ///
    /// # Panics
    ///
    /// Panics when a handle is vacant, the terminal is out of range, or it is
    /// already connected; all are visible in [`Circuit::netlist`].
    pub fn connect(&mut self, element: Id<Element>, terminal: u32, node: Id<Node>) {
        self.netlist.connect(element, terminal, node);
        self.mark_edit(None, DirtyLevel::Structure);
    }

    /// Disconnects a terminal.
    ///
    /// Clears both index directions and leaves the terminal `None`; the next
    /// compilation instantiates a private node for it.
    ///
    /// # Panics
    ///
    /// Panics when a handle is vacant, the terminal is out of range, or it is
    /// not connected to `node`.
    pub fn disconnect(&mut self, element: Id<Element>, terminal: u32, node: Id<Node>) {
        self.netlist.disconnect(element, terminal, node);
        self.mark_edit(None, DirtyLevel::Structure);
    }
}

pub(super) fn finish_edits(world: &mut Circuit) -> Result<EditReport, CompileError> {
    let level = world.dirty.level();
    if !world.edits_pending {
        return Ok(EditReport {
            topo_epoch: world.topo_epoch,
            structure_changed: false,
            level: DirtyLevel::None,
        });
    }
    if level == DirtyLevel::Structure {
        let epoch = world.topo_epoch.wrapping_add(1);
        let version = world.numbering_version.wrapping_add(1);
        // The clusters the edit did not touch keep their symbolic
        // factorisation (CORE-013); it is still owned by the current product
        // until the commit, so no failed check can leave that product without
        // it.
        let pending = compile_reusing(
            &world.netlist,
            world.config.init.channels,
            epoch,
            &world.compiled,
        )
        .map_err(CompileError::InvalidNetlist)?
        .with_numbering_version(version);
        let issues = validate_initial_plan_lenient(pending.compiled(), &world.config.init);
        if !issues.is_empty() {
            return Err(InvalidInitialPlan(issues).into());
        }
        let state = State::carry_over(&world.compiled, &world.state, pending.compiled(), None);
        // Every fallible step is done: move the unchanged clusters' symbolic LU
        // out of the old product and commit the new one.
        let compiled = pending.into_compiled(&mut world.compiled);
        world.commit_recompiled(compiled, state);
    } else {
        // The numeric entries were recorded when the element was edited and
        // stay queued for the next `ensure_numeric`; the right-hand-side
        // entries need no rebuild, because the source values are re-read every
        // step.
        world.dirty.clear_rhs();
        world.edits_pending = false;
        // A committed edit is a state change outside a step: the element-column
        // buffer must be rebuilt on the next read.
        world.workspace.columns_dirty = true;
    }
    Ok(EditReport {
        topo_epoch: world.topo_epoch,
        structure_changed: level == DirtyLevel::Structure,
        level,
    })
}

pub(super) fn compact(world: &mut Circuit) -> Result<Remap, CompileError> {
    world.ensure_not_editing();
    let mut netlist = world.netlist.clone();
    let remap = netlist.compact();
    let epoch = world.topo_epoch.wrapping_add(1);
    let version = world.numbering_version.wrapping_add(1);
    let compiled = compile(&netlist, world.config.init.channels, epoch)
        .map_err(CompileError::InvalidNetlist)?
        .with_numbering_version(version);
    // Remap the initial-value plan.
    let mut config = world.config.clone();
    remap_initial_plan(&mut config.init, &remap);
    let issues = validate_initial_plan_lenient(&compiled, &config.init);
    if !issues.is_empty() {
        return Err(InvalidInitialPlan(issues).into());
    }
    let state = State::carry_over(&world.compiled, &world.state, &compiled, Some(&remap));
    world.config = config;
    world.netlist = netlist;
    world.commit_recompiled(compiled, state);
    Ok(remap)
}

/// Context the grading probe compares the coefficients in.
#[derive(Copy, Clone, Debug)]
struct GradeCtx {
    pub dt: f64,
    pub scheme: Scheme,
    pub omega: f64,
}

/// Grades a data replacement: structure > numeric > rhs > none.
fn grade(old: &ElementData, new: &ElementData, ctx: &GradeCtx) -> DirtyLevel {
    let mut old_spec = ElementSpec::new();
    old.fill_element_spec(&mut old_spec);
    let mut new_spec = ElementSpec::new();
    new.fill_element_spec(&mut new_spec);
    if old_spec.overflow || new_spec.overflow {
        return DirtyLevel::Structure;
    }
    if !same_declaration(&old_spec, &new_spec) {
        return DirtyLevel::Structure;
    }

    let mut old_plans: [Option<ElementPlan>; 2] = [None, None];
    let mut new_plans: [Option<ElementPlan>; 2] = [None, None];
    for channel in Channel::iter() {
        let mut plan_old = ElementPlan::new();
        old.compile_plan(
            &old_spec,
            PlanCtx {
                channel,
                spec: &old_spec,
            },
            &mut plan_old,
        );
        let mut plan_new = ElementPlan::new();
        new.compile_plan(
            &new_spec,
            PlanCtx {
                channel,
                spec: &new_spec,
            },
            &mut plan_new,
        );
        if plan_old != plan_new {
            return DirtyLevel::Structure;
        }
        old_plans[channel.index()] = Some(plan_old);
        new_plans[channel.index()] = Some(plan_new);
    }

    let mut rhs_changed = false;
    for channel in Channel::iter() {
        let plan_old = old_plans[channel.index()].as_ref().expect("filled");
        let plan_new = new_plans[channel.index()].as_ref().expect("filled");
        let stamp = StampCtx {
            channel,
            dt: ctx.dt,
            scheme: ctx.scheme,
            omega: if channel.is_ac() { ctx.omega } else { 0.0 },
        };
        let mut old_coefficients = Coefficients::new();
        old.fill_coefficients(stamp, plan_old, &mut old_coefficients);
        let mut new_coefficients = Coefficients::new();
        new.fill_coefficients(stamp, plan_new, &mut new_coefficients);
        if !complex_bits_equal(&old_coefficients.k, &new_coefficients.k)
            || !complex_bits_equal(&old_coefficients.c, &new_coefficients.c)
        {
            return DirtyLevel::Numeric;
        }
        if !complex_bits_equal(&old_coefficients.e, &new_coefficients.e) {
            rhs_changed = true;
        }
    }
    if rhs_changed {
        DirtyLevel::Rhs
    } else {
        DirtyLevel::None
    }
}

fn complex_bits_equal(a: &[Complex64], b: &[Complex64]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.re.to_bits() == y.re.to_bits() && x.im.to_bits() == y.im.to_bits())
}

fn same_declaration(a: &ElementSpec, b: &ElementSpec) -> bool {
    if a.terminals.len() != b.terminals.len() || a.extra_unknowns != b.extra_unknowns {
        return false;
    }
    if partition_signature(a.terminals.iter().map(|terminal| terminal.connection_id))
        != partition_signature(b.terminals.iter().map(|terminal| terminal.connection_id))
    {
        return false;
    }
    if a.unknowns.len() != b.unknowns.len() {
        return false;
    }
    for (left, right) in a.unknowns.iter().zip(&b.unknowns) {
        if left.kind != right.kind
            || !same_init(left.init_re, right.init_re)
            || !same_init(left.init_im, right.init_im)
        {
            return false;
        }
    }
    if a.measures.len() != b.measures.len() {
        return false;
    }
    for (left, right) in a.measures.iter().zip(&b.measures) {
        if left.channel != right.channel
            || left.complex != right.complex
            || !same_measure_target(left.target, right.target)
        {
            return false;
        }
    }
    if !same_freq(a.freq, b.freq) {
        return false;
    }
    if a.snapshot.len() != b.snapshot.len() {
        return false;
    }
    for (left, right) in a.snapshot.iter().zip(&b.snapshot) {
        if left.code != right.code || left.kind != right.kind || left.unit != right.unit {
            return false;
        }
    }
    true
}

fn same_init(a: InitRule, b: InitRule) -> bool {
    match (a, b) {
        (InitRule::Zero, InitRule::Zero) => true,
        (InitRule::Const(x), InitRule::Const(y)) => x.to_bits() == y.to_bits(),
        _ => false,
    }
}

fn same_measure_target(a: MeasureTarget, b: MeasureTarget) -> bool {
    a == b
}

fn same_freq(a: Option<FreqReport>, b: Option<FreqReport>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.slot == y.slot
                && x.scale.to_bits() == y.scale.to_bits()
                && x.weight.to_bits() == y.weight.to_bits()
        }
        _ => false,
    }
}

/// Canonical partition signature: the first occurrence of each id becomes
/// `0, 1, ...`, so raw ids do not matter, only the grouping.
fn partition_signature(ids: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut mapping: BTreeMap<u32, u32> = BTreeMap::new();
    let mut next = 0u32;
    ids.map(|id| {
        *mapping.entry(id).or_insert_with(|| {
            let value = next;
            next += 1;
            value
        })
    })
    .collect()
}

fn remap_initial_plan(plan: &mut InitialPlan, remap: &Remap) {
    plan.values.retain_mut(|value| match value.target {
        crate::config::InitTarget::Node(node) => match remap.node(node.index()) {
            Some(node) => {
                value.target = crate::config::InitTarget::Node(node);
                true
            }
            None => false,
        },
        crate::config::InitTarget::Element(element) => match remap.element(element.index()) {
            Some(element) => {
                value.target = crate::config::InitTarget::Element(element);
                true
            }
            None => false,
        },
    });
}
