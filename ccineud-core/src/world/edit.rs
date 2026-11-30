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

use std::collections::BTreeMap;

use crate::compile::{compile, compile_reusing};
use crate::config::InitialPlan;
use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::field::Complex64;
use crate::ids::{ElementId, NodeId};
use crate::model::spec::{
    Coefficients, ElementPlan, ElementSpec, FreqReport, InitRule, MeasureTarget, PlanCtx, StampCtx,
};
use crate::model::{Channel, ElementData, ElementOp, ModelError, Remap};
use crate::run::{validate_initial_plan_lenient, State};
use crate::scheme::Scheme;

use super::{DirtyLevel, World};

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

impl World {
    /// Adds a node.
    pub fn add_node(&mut self) -> NodeId {
        let node = self.netlist_mut().add_node();
        self.mark_edit(None, DirtyLevel::Structure);
        node
    }

    /// Removes a node without terminals.
    pub fn remove_node(&mut self, node: NodeId) -> Result<(), Diagnostics> {
        self.netlist_mut()
            .remove_node(node)
            .map_err(|error| model_error(error, None, Some(node)))?;
        self.mark_edit(None, DirtyLevel::Structure);
        Ok(())
    }

    /// Sets the reference-point preference.
    pub fn set_preferred_reference(
        &mut self,
        node: NodeId,
        preferred: bool,
    ) -> Result<(), Diagnostics> {
        let changed = self
            .netlist_mut()
            .set_preferred_reference(node, preferred)
            .map_err(|error| model_error(error, None, Some(node)))?;
        if changed {
            self.mark_edit(None, DirtyLevel::Structure);
        }
        Ok(())
    }

    /// Adds an element.
    pub fn add_element(&mut self, data: ElementData) -> Result<ElementId, Diagnostics> {
        let element = self.netlist_mut().add_element(data);
        self.mark_edit(None, DirtyLevel::Structure);
        Ok(element)
    }

    /// Removes an element and its reverse indices; events that referenced it
    /// are dropped with a warning.
    pub fn remove_element(&mut self, element: ElementId) -> Result<(), Diagnostics> {
        self.netlist_mut()
            .remove_element(element)
            .map_err(|error| model_error(error, Some(element), None))?;
        let mut dropped = Vec::new();
        let old_cursor = self.event_cursor();
        let mut new_cursor = 0usize;
        let events = self.events_mut();
        for (index, event) in events.iter().enumerate() {
            if event.element == element {
                dropped.push(index);
            } else if index < old_cursor {
                new_cursor += 1;
            }
        }
        let mut kept = Vec::with_capacity(events.len() - dropped.len());
        for (index, event) in events.drain(..).enumerate() {
            if !dropped.contains(&index) {
                kept.push(event);
            }
        }
        *self.events_mut() = kept;
        self.set_event_cursor(new_cursor);
        for _ in dropped {
            self.push_warning(
                Diagnostic::warning(Code::EventDropped)
                    .with_element(element)
                    .with_message("event dropped because its element was removed"),
            );
        }
        self.mark_edit(None, DirtyLevel::Structure);
        Ok(())
    }

    /// Replaces an element's data in place, grading the change automatically.
    pub fn modify_element(
        &mut self,
        element: ElementId,
        data: ElementData,
    ) -> Result<(), Diagnostics> {
        let old = self
            .element_data(element)
            .cloned()
            .ok_or_else(|| model_error(ModelError::ElementVacant, Some(element), None))?;
        if old.terminal_count() != data.terminal_count() {
            return Err(model_error(
                ModelError::TerminalCountChanged,
                Some(element),
                None,
            ));
        }
        let ctx = GradeCtx {
            dt: self.state_ref().dt,
            scheme: self.state_ref().scheme,
            omega: self.state_ref().omega,
            phi: self.state_ref().phi,
            t: self.state_ref().t,
        };
        let level = grade(&old, &data, &ctx);
        self.netlist_mut()
            .replace_element_data(element, data)
            .map_err(|error| model_error(error, Some(element), None))?;
        self.mark_edit(Some(element), level);
        Ok(())
    }

    /// Connects a free terminal.
    pub fn connect(
        &mut self,
        element: ElementId,
        terminal: u32,
        node: NodeId,
    ) -> Result<(), Diagnostics> {
        self.netlist_mut()
            .connect(element, terminal, node)
            .map_err(|error| model_error(error, Some(element), Some(node)))?;
        self.mark_edit(None, DirtyLevel::Structure);
        Ok(())
    }

    /// Disconnects a terminal.
    pub fn disconnect(
        &mut self,
        element: ElementId,
        terminal: u32,
        node: NodeId,
    ) -> Result<(), Diagnostics> {
        self.netlist_mut()
            .disconnect(element, terminal, node)
            .map_err(|error| model_error(error, Some(element), Some(node)))?;
        self.mark_edit(None, DirtyLevel::Structure);
        Ok(())
    }
}

pub(crate) fn finish_edits(world: &mut World) -> Result<EditReport, Diagnostics> {
    let level = world.dirty_level();
    if !world_mut_edits_pending(world) {
        return Ok(EditReport {
            topo_epoch: world.topo_epoch_value(),
            structure_changed: false,
            level: DirtyLevel::None,
        });
    }
    if level == DirtyLevel::Structure {
        let epoch = world.topo_epoch_value().wrapping_add(1);
        let version = world.numbering_version().wrapping_add(1);
        // The clusters the edit did not touch keep their symbolic
        // factorisation (CORE-013); it is still owned by the current product
        // until the commit, so no failed check can leave that product without
        // it.
        let pending = compile_reusing(
            world.netlist(),
            world.config_ref().init.channels,
            epoch,
            world.compiled_ref(),
        )?
        .with_numbering_version(version);
        let diagnostics =
            validate_initial_plan_lenient(pending.compiled(), &world.config_ref().init);
        if has_error(&diagnostics) {
            return Err(diagnostics);
        }
        // Prune events whose element vanished (defensive; removal already
        // prunes them).
        let mut warnings = Vec::new();
        let old_cursor = world.event_cursor();
        let mut new_cursor = 0usize;
        let mut kept = Vec::new();
        for (index, event) in world.events_ref().iter().enumerate() {
            if world.netlist().elements.get(event.element.index).is_some() {
                if index < old_cursor {
                    new_cursor += 1;
                }
                kept.push(event.clone());
            } else {
                warnings.push(Diagnostic::warning(Code::EventDropped).with_element(event.element));
            }
        }
        let state = State::carry_over(
            world.compiled_ref(),
            world.state_ref(),
            pending.compiled(),
            None,
            version,
        );
        // Every fallible step is done: move the unchanged clusters' symbolic LU
        // out of the old product and commit the new one.
        let compiled = pending.into_compiled(world.compiled_mut());
        world.set_compiled(compiled);
        world.set_topo_epoch(epoch);
        world.set_numbering_version(version);
        *world.state_mut() = state;
        *world.events_mut() = kept;
        world.set_event_cursor(new_cursor);
        world.resize_products();
        world.clear_dirty();
        for warning in warnings {
            world.push_warning(warning);
        }
    } else {
        // The numeric entries were recorded when the element was edited and
        // stay queued for the next `ensure_numeric`; the right-hand-side
        // entries need no rebuild, because the source values are re-read every
        // step.
        world.clear_rhs_dirty();
    }
    world.set_edits_pending(false);
    // A committed edit is a state change outside a step: the snapshot buffer
    // (which includes element columns) must be rebuilt on the next read.
    world.mark_snapshot_stale();
    Ok(EditReport {
        topo_epoch: world.topo_epoch_value(),
        structure_changed: level == DirtyLevel::Structure,
        level,
    })
}

pub(crate) fn compact(world: &mut World) -> Result<Remap, Diagnostics> {
    world.ensure_not_editing()?;
    let mut netlist = world.netlist().clone();
    let remap = netlist.compact();
    let epoch = world.topo_epoch_value().wrapping_add(1);
    let version = world.numbering_version().wrapping_add(1);
    let compiled =
        compile(&netlist, world.config_ref().init.channels, epoch)?.with_numbering_version(version);
    // Remap the initial-value plan and the event table.
    let mut config = world.config_ref().clone();
    remap_initial_plan(&mut config.init, &remap);
    let diagnostics = validate_initial_plan_lenient(&compiled, &config.init);
    if has_error(&diagnostics) {
        return Err(diagnostics);
    }
    let mut cursor = world.event_cursor();
    let events = remap_events(world.events_ref(), &mut cursor, &remap);
    let state = State::carry_over(
        world.compiled_ref(),
        world.state_ref(),
        &compiled,
        Some(&remap),
        version,
    );
    world.replace_config(config);
    world.replace_netlist(netlist);
    world.set_compiled(compiled);
    world.set_topo_epoch(epoch);
    world.set_numbering_version(version);
    *world.state_mut() = state;
    *world.events_mut() = events;
    world.set_event_cursor(cursor);
    world.resize_products();
    world.clear_dirty();
    world.set_edits_pending(false);
    Ok(remap)
}

fn world_mut_edits_pending(world: &World) -> bool {
    world.edits_pending_value()
}

fn model_error(error: ModelError, element: Option<ElementId>, node: Option<NodeId>) -> Diagnostics {
    let mut diagnostic = Diagnostic::error(error.code());
    if let Some(element) = element {
        diagnostic = diagnostic.with_element(element);
    }
    if let Some(node) = node {
        diagnostic = diagnostic.with_node(node);
    }
    vec![diagnostic]
}

/// Context the grading probe compares the coefficients in.
#[derive(Copy, Clone, Debug)]
pub(crate) struct GradeCtx {
    pub dt: f64,
    pub scheme: Scheme,
    pub omega: f64,
    pub phi: f64,
    pub t: f64,
}

/// Grades a data replacement: structure > numeric > rhs > none.
pub(crate) fn grade(old: &ElementData, new: &ElementData, ctx: &GradeCtx) -> DirtyLevel {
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
            phi: ctx.phi,
            t: ctx.t,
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
        (Some(x), Some(y)) => x.measure == y.measure && x.weight.to_bits() == y.weight.to_bits(),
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
        crate::config::InitTarget::Node(node) => match remap.node(node.index) {
            Some(node) => {
                value.target = crate::config::InitTarget::Node(node);
                true
            }
            None => false,
        },
        crate::config::InitTarget::Element(element) => match remap.element(element.index) {
            Some(element) => {
                value.target = crate::config::InitTarget::Element(element);
                true
            }
            None => false,
        },
    });
}

fn remap_events(events: &[super::Event], cursor: &mut usize, remap: &Remap) -> Vec<super::Event> {
    let old_cursor = *cursor;
    let mut new_cursor = 0usize;
    let mut result = Vec::with_capacity(events.len());
    for (index, event) in events.iter().enumerate() {
        let Some(element) = remap.element(event.element.index) else {
            continue;
        };
        if index < old_cursor {
            new_cursor += 1;
        }
        let mut event = event.clone();
        event.element = element;
        result.push(event);
    }
    *cursor = new_cursor;
    result
}
