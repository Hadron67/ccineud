//! Simulation state and initialization.
//!
//! `State` is the simulation progress: the two channel solutions, the
//! interface vectors, the clock, the reference phase/frequency, the run
//! schedule and the current output columns. It is the only part of a `Circuit`
//! that cannot be rebuilt from the netlist and the configuration.

use crate::compile::Compiled;
use crate::config::{Config, InitTarget, InitialPlan, Segment};
use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::field::Complex64;
use crate::model::{Channel, Element, Node, Remap, UnknownKind};
use crate::scheme::Scheme;
use ccineud_util::id::Id;

/// Simulation state.
#[derive(Clone, Debug)]
pub struct State {
    /// DC-channel solution.
    pub x_dc: Vec<f64>,
    /// AC-channel solution (one complex slot per unknown).
    pub x_ac: Vec<Complex64>,
    /// Interface unknowns.
    pub u: Vec<f64>,
    /// Interface unknowns at the end of the previous step.
    pub u_prev: Vec<f64>,
    /// Interface source values.
    pub z: Vec<f64>,
    /// Measurements at this step.
    pub y: Vec<f64>,
    /// Measurements at the previous step.
    pub y_prev: Vec<f64>,
    /// Output columns of this step.
    pub columns: Vec<f64>,
    /// Current simulation time.
    pub t: f64,
    /// Reference phase angle at `t`.
    pub phi: f64,
    /// Reference angular frequency.
    pub omega: f64,
    /// Step size of the last accepted step.
    pub dt: f64,
    /// Scheme of the last accepted step.
    pub scheme: Scheme,
    /// Accepted step counter.
    pub step_count: u64,
    /// Rejected attempt counter.
    pub rejected_steps: u64,
    /// Numeric refactorisation counter.
    pub refactorizations: u64,
    /// Time of the next reference-frequency update.
    pub next_omega_update: f64,
    /// End of the current implicit-Euler window.
    pub implicit_until: f64,
    /// Numbering version of the compiled product this state belongs to.
    pub numbering_version: u32,
    /// Whether the output column buffer needs a rebuild.
    pub columns_dirty: bool,
    /// Warnings of the last accepted step.
    pub warnings: Diagnostics,
}

impl State {
    /// Creates the initial state for a compiled product and applies the
    /// initial-value plan.
    pub fn new(
        compiled: &Compiled,
        config: &Config,
        numbering_version: u32,
    ) -> Result<State, Diagnostics> {
        let mut state = State {
            x_dc: vec![0.0; compiled.x_len(Channel::Dc) as usize],
            x_ac: vec![Complex64::ZERO; compiled.x_len(Channel::Ac) as usize],
            u: vec![0.0; compiled.layout.n_u as usize],
            u_prev: vec![0.0; compiled.layout.n_u as usize],
            z: vec![0.0; compiled.n_z as usize],
            y: vec![0.0; compiled.layout.n_y as usize],
            y_prev: vec![0.0; compiled.layout.n_y as usize],
            columns: vec![0.0; compiled.layout.n_columns as usize],
            t: 0.0,
            phi: 0.0,
            omega: config.initial_omega,
            dt: config.sorted_levels().last().copied().unwrap_or(1e-3),
            scheme: Scheme::Trapezoidal,
            step_count: 0,
            rejected_steps: 0,
            refactorizations: 0,
            next_omega_update: config.omega_update_interval,
            implicit_until: 0.0,
            numbering_version,
            columns_dirty: true,
            warnings: Vec::new(),
        };
        state.initialize(compiled, config, numbering_version, true)?;
        Ok(state)
    }

    /// Re-initializes the state from the initial-value plan (`reset`).
    pub fn reset(
        &mut self,
        compiled: &Compiled,
        config: &Config,
        numbering_version: u32,
    ) -> Result<(), Diagnostics> {
        self.x_dc.fill(0.0);
        self.x_ac.fill(Complex64::ZERO);
        self.u.fill(0.0);
        self.u_prev.fill(0.0);
        self.z.fill(0.0);
        self.y.fill(0.0);
        self.y_prev.fill(0.0);
        self.columns.fill(0.0);
        self.t = 0.0;
        self.phi = 0.0;
        self.omega = config.initial_omega;
        self.dt = config.sorted_levels().last().copied().unwrap_or(1e-3);
        self.scheme = Scheme::Trapezoidal;
        self.step_count = 0;
        self.rejected_steps = 0;
        self.refactorizations = 0;
        self.next_omega_update = self.t + config.omega_update_interval;
        self.implicit_until = 0.0;
        self.numbering_version = numbering_version;
        self.columns_dirty = true;
        self.warnings.clear();
        self.initialize(compiled, config, numbering_version, false)
    }

    /// Creates an all-default state without applying the initial-value plan.
    ///
    /// Used by `Circuit::new` (an empty netlist cannot satisfy a user plan) and
    /// by structural state carry-over, which must not replay the plan.
    pub fn blank(compiled: &Compiled, config: &Config, numbering_version: u32) -> State {
        let mut state = State {
            x_dc: vec![0.0; compiled.x_len(Channel::Dc) as usize],
            x_ac: vec![Complex64::ZERO; compiled.x_len(Channel::Ac) as usize],
            u: vec![0.0; compiled.layout.n_u as usize],
            u_prev: vec![0.0; compiled.layout.n_u as usize],
            z: vec![0.0; compiled.n_z as usize],
            y: vec![0.0; compiled.layout.n_y as usize],
            y_prev: vec![0.0; compiled.layout.n_y as usize],
            columns: vec![0.0; compiled.layout.n_columns as usize],
            t: 0.0,
            phi: 0.0,
            omega: config.initial_omega,
            dt: config.sorted_levels().last().copied().unwrap_or(1e-3),
            scheme: Scheme::Trapezoidal,
            step_count: 0,
            rejected_steps: 0,
            refactorizations: 0,
            next_omega_update: config.omega_update_interval,
            implicit_until: 0.0,
            numbering_version,
            columns_dirty: true,
            warnings: Vec::new(),
        };
        state.apply_interface_defaults(compiled);
        state
    }

    /// Carries the surviving values of `old` into a state for `new`.
    ///
    /// Matching is by semantic key (channel + node voltage / element segment +
    /// index), never by slot; for a compaction pass `remap` translates the new
    /// handles back to the old ones. Slots that do not match take their
    /// defaults (interface unknowns) or zero, and the initial-value plan is not
    /// replayed.
    pub fn carry_over(
        old_compiled: &Compiled,
        old: &State,
        new_compiled: &Compiled,
        remap: Option<&Remap>,
        numbering_version: u32,
    ) -> State {
        let mut new = State::blank(new_compiled, &Config::default(), numbering_version);
        new.t = old.t;
        new.phi = old.phi;
        new.omega = old.omega;
        new.dt = old.dt;
        new.scheme = old.scheme;
        new.step_count = old.step_count;
        new.rejected_steps = old.rejected_steps;
        new.refactorizations = old.refactorizations;
        new.next_omega_update = old.next_omega_update;
        new.implicit_until = old.implicit_until;
        new.warnings = old.warnings.clone();
        new.columns_dirty = true;

        let node_inverse = inverse_nodes(remap);
        let element_inverse = inverse_elements(remap);

        // Node voltages, keyed by `Id<Node>`; private nodes have no key.
        for (index, node) in new_compiled.layout.nodes.iter().enumerate() {
            let Some(node) = node else { continue };
            let new_id = Id::<Node>::new(index as u32);
            let old_id = match &node_inverse {
                None => new_id,
                Some(map) => match map.get(index).copied().flatten() {
                    Some(id) => id,
                    None => continue,
                },
            };
            let Some(old_layout) = old_compiled
                .layout
                .nodes
                .get(old_id.index() as usize)
                .and_then(|value| value.as_ref())
            else {
                continue;
            };
            for channel in Channel::iter() {
                if let (Some(old_slot), Some(new_slot)) = (
                    old_layout.voltage[channel.index()],
                    node.voltage[channel.index()],
                ) {
                    copy_x(channel, old, old_slot as usize, &mut new, new_slot as usize);
                }
            }
        }

        // Group currents, extra unknowns and interface unknowns.
        for (index, element) in new_compiled.elements.iter().enumerate() {
            let Some(element) = element else { continue };
            let new_id = Id::<Element>::new(index as u32);
            let old_id = match &element_inverse {
                None => new_id,
                Some(map) => match map.get(index).copied().flatten() {
                    Some(id) => id,
                    None => continue,
                },
            };
            let Some(old_element) = old_compiled.element(old_id) else {
                continue;
            };
            for channel in Channel::iter() {
                let Some(new_slots) = element.slots.per_channel[channel.index()].as_ref() else {
                    continue;
                };
                let Some(old_slots) = old_element.slots.per_channel[channel.index()].as_ref()
                else {
                    continue;
                };
                // Group currents are keyed by `(channel, element, terminal)`:
                // the terminal-to-current map is the only stable identity when
                // the numbering of the connection groups changes. Copying by
                // offset would move a current to another terminal.
                for (terminal, new_local) in element.terminal_current_local.iter().enumerate() {
                    let Some(new_local) = new_local else { continue };
                    let Some(Some(old_local)) =
                        old_element.terminal_current_local.get(terminal).copied()
                    else {
                        continue;
                    };
                    let new_slot = new_slots.group_current.start as usize + *new_local as usize;
                    let old_slot = old_slots.group_current.start as usize + old_local as usize;
                    copy_x(channel, old, old_slot, &mut new, new_slot);
                }
                let extras = new_slots.extra.len().min(old_slots.extra.len());
                for offset in 0..extras {
                    let new_slot = new_slots.extra.start as usize + offset;
                    let old_slot = old_slots.extra.start as usize + offset;
                    copy_x(channel, old, old_slot, &mut new, new_slot);
                }
            }
            let u = element.slots.u.len().min(old_element.slots.u.len());
            for offset in 0..u {
                let new_slot = element.slots.u.start as usize + offset;
                let old_slot = old_element.slots.u.start as usize + offset;
                new.u[new_slot] = old.u[old_slot];
            }
        }
        new
    }

    fn initialize(
        &mut self,
        compiled: &Compiled,
        config: &Config,
        numbering_version: u32,
        strict: bool,
    ) -> Result<(), Diagnostics> {
        self.apply_interface_defaults(compiled);
        let diagnostics = if strict {
            validate_initial_plan(compiled, &config.init)
        } else {
            validate_initial_plan_lenient(compiled, &config.init)
        };
        if has_error(&diagnostics) {
            return Err(diagnostics);
        }
        self.apply_initial_plan(compiled, &config.init);
        self.numbering_version = numbering_version;
        Ok(())
    }

    /// Writes each interface unknown's declared default.
    fn apply_interface_defaults(&mut self, compiled: &Compiled) {
        for element in compiled.elements.iter().flatten() {
            let mut slot = element.slots.u.start as usize;
            for unknown in &element.unknowns {
                match unknown.kind {
                    UnknownKind::Real => {
                        if let Some(target) = self.u.get_mut(slot) {
                            *target = unknown.init_re.value();
                        }
                        slot += 1;
                    }
                    UnknownKind::Complex => {
                        if let Some(target) = self.u.get_mut(slot) {
                            *target = unknown.init_re.value();
                        }
                        if let Some(target) = self.u.get_mut(slot + 1) {
                            *target = unknown.init_im.value();
                        }
                        slot += 2;
                    }
                }
            }
        }
    }

    /// Applies the plan after validation.
    ///
    /// A complex `x` value is written by two consecutive entries with the same
    /// `(channel, target, segment, index)`: the first is the real part, the
    /// second the imaginary part.
    fn apply_initial_plan(&mut self, compiled: &Compiled, plan: &InitialPlan) {
        let mut index = 0usize;
        while index < plan.values.len() {
            let value = &plan.values[index];
            match value.segment {
                Segment::InterfaceUnknown => {
                    if let InitTarget::Element(element) = value.target {
                        if let Some(compiled_element) = compiled.element(element) {
                            let slot =
                                compiled_element.slots.u.start as usize + value.index as usize;
                            if let Some(target) = self.u.get_mut(slot) {
                                *target = value.value;
                            }
                        }
                    }
                }
                Segment::NodeVoltage | Segment::GroupCurrent | Segment::ExtraUnknown => {
                    let Some(channel) = value.channel else {
                        index += 1;
                        continue;
                    };
                    let Some(slot) = x_slot(compiled, channel, value) else {
                        index += 1;
                        continue;
                    };
                    match channel {
                        Channel::Dc => {
                            if let Some(target) = self.x_dc.get_mut(slot) {
                                *target = value.value;
                            }
                        }
                        Channel::Ac => {
                            let mut imag = 0.0;
                            if let Some(next) = plan.values.get(index + 1) {
                                if next.channel == value.channel
                                    && next.target == value.target
                                    && next.segment == value.segment
                                    && next.index == value.index
                                {
                                    imag = next.value;
                                    index += 1;
                                }
                            }
                            if let Some(target) = self.x_ac.get_mut(slot) {
                                *target = Complex64::new(value.value, imag);
                            }
                        }
                    }
                }
            }
            index += 1;
        }
    }

    /// Reads an `x` slot of one channel as a real value.
    pub fn x_value(&self, channel: Channel, index: usize) -> f64 {
        match channel {
            Channel::Dc => self.x_dc.get(index).copied().unwrap_or(0.0),
            Channel::Ac => self.x_ac.get(index).map(|value| value.re).unwrap_or(0.0),
        }
    }
}

/// `x` index of a node voltage / group current / extra unknown.
fn x_slot(
    compiled: &Compiled,
    channel: Channel,
    value: &crate::config::InitialValue,
) -> Option<usize> {
    match value.segment {
        Segment::NodeVoltage => {
            let InitTarget::Node(node) = value.target else {
                return None;
            };
            node_voltage_slot(compiled, node, channel)
        }
        Segment::GroupCurrent => {
            let InitTarget::Element(element) = value.target else {
                return None;
            };
            group_current_slot(compiled, element, channel, value.index)
        }
        Segment::ExtraUnknown => {
            let InitTarget::Element(element) = value.target else {
                return None;
            };
            let element = compiled.element(element)?;
            let slots = element.slots.per_channel[channel.index()].as_ref()?;
            let slot = slots.extra.start as usize + value.index as usize;
            if slot < slots.extra.end as usize {
                Some(slot)
            } else {
                None
            }
        }
        Segment::InterfaceUnknown => None,
    }
}

fn node_voltage_slot(compiled: &Compiled, node: Id<Node>, channel: Channel) -> Option<usize> {
    compiled
        .layout
        .nodes
        .get(node.index() as usize)?
        .as_ref()?
        .voltage[channel.index()]
    .map(|index| index as usize)
}

fn group_current_slot(
    compiled: &Compiled,
    element: Id<Element>,
    channel: Channel,
    terminal: u32,
) -> Option<usize> {
    let element = compiled.element(element)?;
    let local = element
        .terminal_current_local
        .get(terminal as usize)
        .copied()
        .flatten()? as usize;
    let slots = element.slots.per_channel[channel.index()].as_ref()?;
    Some(slots.group_current.start as usize + local)
}

/// Validates an initial-value plan against a compiled product.
pub fn validate_initial_plan(compiled: &Compiled, plan: &InitialPlan) -> Diagnostics {
    let mut diagnostics = Diagnostics::new();
    // A complex value is written by at most two entries with the same key.
    let mut occurrences: std::collections::BTreeMap<(u8, u32, u32, u8), u32> =
        std::collections::BTreeMap::new();
    for value in &plan.values {
        if !value.value.is_finite() {
            diagnostics.push(
                Diagnostic::error(Code::ParamNonFinite).with_message("initial value is not finite"),
            );
            continue;
        }
        let invalid = |diagnostics: &mut Diagnostics, message: &str| {
            diagnostics.push(Diagnostic::error(Code::InitialValueInvalid).with_message(message));
        };
        match value.segment {
            Segment::InterfaceUnknown => {
                if value.channel.is_some() {
                    invalid(
                        &mut diagnostics,
                        "an interface-unknown initial value has no channel",
                    );
                    continue;
                }
                let InitTarget::Element(element) = value.target else {
                    invalid(
                        &mut diagnostics,
                        "an interface-unknown initial value must target an element",
                    );
                    continue;
                };
                let Some(compiled_element) = compiled.element(element) else {
                    invalid(
                        &mut diagnostics,
                        "initial value targets a vacant element slot",
                    );
                    continue;
                };
                if value.index as usize >= compiled_element.slots.u.len() {
                    invalid(&mut diagnostics, "interface-unknown index out of range");
                }
            }
            Segment::NodeVoltage | Segment::GroupCurrent | Segment::ExtraUnknown => {
                let Some(channel) = value.channel else {
                    invalid(&mut diagnostics, "an x initial value needs a channel");
                    continue;
                };
                if value.segment == Segment::NodeVoltage && value.index != 0 {
                    invalid(&mut diagnostics, "node-voltage index must be 0");
                }
                if x_slot(compiled, channel, value).is_none() {
                    invalid(
                        &mut diagnostics,
                        "initial value does not address an existing unknown",
                    );
                    continue;
                }
                if channel == Channel::Ac {
                    let (kind, target) = match value.target {
                        InitTarget::Node(node) => (0, node.index()),
                        InitTarget::Element(element) => (1, element.index()),
                    };
                    let segment = match value.segment {
                        Segment::NodeVoltage => 0,
                        Segment::GroupCurrent => 1,
                        Segment::ExtraUnknown => 2,
                        Segment::InterfaceUnknown => 3,
                    };
                    let count = occurrences
                        .entry((kind, target, value.index, segment))
                        .or_insert(0);
                    *count += 1;
                    if *count > 2 {
                        invalid(
                            &mut diagnostics,
                            "a complex initial value has more than two entries",
                        );
                        continue;
                    }
                }
                if value.value != 0.0 && !plan.channels[channel.index()] {
                    diagnostics.push(
                        Diagnostic::error(Code::InitialValueChannelUndeclared)
                            .with_message("non-zero initial value on an undeclared channel"),
                    );
                }
            }
        }
    }
    diagnostics
}

/// Lenient initial-plan check used after edits.
///
/// Entries whose target object disappeared are simply dropped at replay time
/// (the document requires that), so they are not errors here; surviving
/// entries are still checked for slot ranges and channel declarations.
pub fn validate_initial_plan_lenient(compiled: &Compiled, plan: &InitialPlan) -> Diagnostics {
    let mut diagnostics = Diagnostics::new();
    for value in &plan.values {
        if !value.value.is_finite() {
            diagnostics.push(
                Diagnostic::error(Code::ParamNonFinite).with_message("initial value is not finite"),
            );
            continue;
        }
        match value.segment {
            Segment::InterfaceUnknown => {
                let InitTarget::Element(element) = value.target else {
                    continue;
                };
                let Some(compiled_element) = compiled.element(element) else {
                    continue;
                };
                if value.index as usize >= compiled_element.slots.u.len() {
                    diagnostics.push(
                        Diagnostic::error(Code::InitialValueInvalid)
                            .with_message("interface-unknown index out of range"),
                    );
                }
            }
            Segment::NodeVoltage | Segment::GroupCurrent | Segment::ExtraUnknown => {
                let Some(channel) = value.channel else {
                    diagnostics.push(
                        Diagnostic::error(Code::InitialValueInvalid)
                            .with_message("an x initial value needs a channel"),
                    );
                    continue;
                };
                if x_slot(compiled, channel, value).is_none() {
                    continue;
                }
                if value.value != 0.0 && !plan.channels[channel.index()] {
                    diagnostics.push(
                        Diagnostic::error(Code::InitialValueChannelUndeclared)
                            .with_message("non-zero initial value on an undeclared channel"),
                    );
                }
            }
        }
    }
    diagnostics
}

/// One element's frequency report at the current step.
///
/// `StateInfo::frequencies` exposes these to the boundary layer, so tests and
/// the UI can see which element contributed what to the reference-frequency
/// average instead of only the blended `omega`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FreqSample {
    /// Element that declared the report.
    pub element: Id<Element>,
    /// Index into the element's measurements.
    pub measure: u32,
    /// Extrapolated absolute angular frequency of the measurement.
    pub frequency: f64,
    /// Weight of this report in the weighted average.
    pub weight: f64,
}

/// Collects the per-element frequency reports of the current step.
///
/// A report is skipped when its measurement envelope is (numerically) zero —
/// its frequency is then undefined — or when the extrapolated frequency or the
/// weight is not finite. The list is ordered by `Id<Element>`.
pub fn frequency_samples(compiled: &Compiled, state: &State) -> Vec<FreqSample> {
    let mut samples = Vec::new();
    let dt = state.dt;
    if !(dt > 0.0) {
        return samples;
    }
    for (index, element) in compiled.elements.iter().enumerate() {
        let Some(element) = element else { continue };
        let Some(report) = element.freq else {
            continue;
        };
        let Some(offset) = element
            .measure_y_offsets
            .get(report.measure as usize)
            .copied()
        else {
            continue;
        };
        let slot = element.slots.y.start as usize + offset as usize;
        let current = Complex64::new(
            state.y.get(slot).copied().unwrap_or(0.0),
            state.y.get(slot + 1).copied().unwrap_or(0.0),
        );
        let previous = Complex64::new(
            state.y_prev.get(slot).copied().unwrap_or(0.0),
            state.y_prev.get(slot + 1).copied().unwrap_or(0.0),
        );
        if current.abs() < 1e-12 {
            continue;
        }
        let derivative = (current - previous).scale(1.0 / dt);
        let frequency = state.omega + (derivative / current).im;
        if !frequency.is_finite() || !report.weight.is_finite() {
            continue;
        }
        samples.push(FreqSample {
            element: Id::<Element>::new(index as u32),
            measure: report.measure,
            frequency,
            weight: report.weight,
        });
    }
    samples
}

/// Weighted average of the frequency reports.
pub fn weighted_frequency(samples: &[FreqSample]) -> Option<f64> {
    let mut total_weight = 0.0f64;
    let mut total = 0.0f64;
    for sample in samples {
        total += sample.frequency * sample.weight;
        total_weight += sample.weight;
    }
    if total_weight <= 0.0 {
        return None;
    }
    Some(total / total_weight)
}

/// Weighted reference-frequency update from the frequency reports.
///
/// Returns the new angular frequency, or `None` when no element reports (the
/// frequency then stays unchanged).
pub fn reported_frequency(compiled: &Compiled, state: &State) -> Option<f64> {
    weighted_frequency(&frequency_samples(compiled, state))
}

/// New node index -> old handle, when compacting.
fn inverse_nodes(remap: Option<&Remap>) -> Option<Vec<Option<Id<Node>>>> {
    let remap = remap?;
    let mut map: Vec<Option<Id<Node>>> = vec![None; remap.nodes.len()];
    for (old, new) in remap.nodes.iter().enumerate() {
        if let Some(new) = new {
            if (new.index() as usize) < map.len() {
                map[new.index() as usize] = Some(Id::<Node>::new(old as u32));
            }
        }
    }
    Some(map)
}

/// New element index -> old handle, when compacting.
fn inverse_elements(remap: Option<&Remap>) -> Option<Vec<Option<Id<Element>>>> {
    let remap = remap?;
    let mut map: Vec<Option<Id<Element>>> = vec![None; remap.elements.len()];
    for (old, new) in remap.elements.iter().enumerate() {
        if let Some(new) = new {
            if (new.index() as usize) < map.len() {
                map[new.index() as usize] = Some(Id::<Element>::new(old as u32));
            }
        }
    }
    Some(map)
}

fn copy_x(channel: Channel, old: &State, old_slot: usize, new: &mut State, new_slot: usize) {
    match channel {
        Channel::Dc => {
            new.x_dc[new_slot] = old.x_dc[old_slot];
        }
        Channel::Ac => {
            new.x_ac[new_slot] = old.x_ac[old_slot];
        }
    }
}
