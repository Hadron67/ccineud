//! Simulation state and initialization.
//!
//! `State` is the simulation progress: the two channel solutions, the
//! interface vectors, the clock, the reference phase/frequency and the current
//! snapshot columns. It is the only part of a `World` that cannot be rebuilt
//! from the netlist and the configuration.

use crate::compile::Compiled;
use crate::config::{Config, InitTarget, InitialPlan, Segment};
use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::field::Complex64;
use crate::ids::{ElementId, NodeId};
use crate::model::{Channel, UnknownKind};
use crate::scheme::Scheme;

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
    /// Snapshot columns of this step.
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
    /// Numbering version of the compiled product this state belongs to.
    pub numbering_version: u32,
    /// Whether the snapshot column buffer needs a rebuild.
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
            omega: config.omega_ref,
            dt: config.sorted_levels().last().copied().unwrap_or(1e-3),
            scheme: Scheme::Trapezoidal,
            step_count: 0,
            rejected_steps: 0,
            refactorizations: 0,
            numbering_version,
            columns_dirty: true,
            warnings: Vec::new(),
        };
        state.initialize(compiled, config, numbering_version)?;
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
        self.omega = config.omega_ref;
        self.dt = config.sorted_levels().last().copied().unwrap_or(1e-3);
        self.scheme = Scheme::Trapezoidal;
        self.step_count = 0;
        self.rejected_steps = 0;
        self.refactorizations = 0;
        self.numbering_version = numbering_version;
        self.columns_dirty = true;
        self.warnings.clear();
        self.initialize(compiled, config, numbering_version)
    }

    fn initialize(
        &mut self,
        compiled: &Compiled,
        config: &Config,
        numbering_version: u32,
    ) -> Result<(), Diagnostics> {
        self.apply_interface_defaults(compiled);
        let diagnostics = validate_initial_plan(compiled, &config.init);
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

fn node_voltage_slot(compiled: &Compiled, node: NodeId, channel: Channel) -> Option<usize> {
    compiled
        .layout
        .nodes
        .get(node.index as usize)?
        .as_ref()?
        .voltage[channel.index()]
    .map(|index| index as usize)
}

fn group_current_slot(
    compiled: &Compiled,
    element: ElementId,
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
                        InitTarget::Node(node) => (0, node.index),
                        InitTarget::Element(element) => (1, element.index),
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

/// Weighted reference-frequency update from the frequency reports.
///
/// Returns the new angular frequency, or `None` when no element reports (the
/// frequency then stays unchanged).
pub fn reported_frequency(compiled: &Compiled, state: &State) -> Option<f64> {
    let dt = state.dt;
    if !(dt > 0.0) {
        return None;
    }
    let mut total_weight = 0.0f64;
    let mut total = 0.0f64;
    for element in compiled.elements.iter().flatten() {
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
        total += frequency * report.weight;
        total_weight += report.weight;
    }
    if total_weight <= 0.0 {
        return None;
    }
    Some(total / total_weight)
}
