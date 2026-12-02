//! Advancing time, events and the reference-frequency update.
//!
//! Event application is an atomic netlist replacement: a structural
//! replacement is compiled on a temporary clone first and only committed when
//! the structural check passes. `advance` stops at event times, so an event is
//! always applied at a step boundary.

use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::ids::ElementId;
use crate::model::spec::ElementSpec;
use crate::model::{ElementData, ElementOp};
use crate::run::{reported_frequency, State};
use crate::scheme::Scheme;

use super::edit::{grade, GradeCtx};
use super::{DirtyLevel, World};

/// One scheduled element replacement.
#[derive(Clone, Debug)]
pub struct Event {
    /// Time of the replacement.
    pub time: f64,
    /// Element to replace.
    pub element: ElementId,
    /// New data; its terminal count must equal the element's.
    pub data: ElementData,
}

/// Summary of one `advance` / `advance_for` / `step` call.
#[derive(Clone, Debug)]
pub struct StepReport {
    /// Time after the call.
    pub t: f64,
    /// Step size of the last accepted step.
    pub dt: f64,
    /// Cumulative accepted step count.
    pub steps: u64,
    /// Cumulative rejected step count.
    pub rejected: u64,
    /// Current integration scheme.
    pub scheme: Scheme,
    /// Events applied during this call.
    pub events_applied: u32,
    /// Warnings produced during this call.
    pub warnings: Diagnostics,
}

impl World {
    /// Replaces the whole event table.
    pub fn set_events(&mut self, events: Vec<Event>) -> Result<(), Diagnostics> {
        self.ensure_not_editing()?;
        if events.len() > self.config_ref().event_capacity {
            return Err(vec![Diagnostic::error(Code::EventTableInvalid)
                .with_message("event table exceeds the configured capacity")]);
        }
        let mut diagnostics = Diagnostics::new();
        let mut previous = f64::NEG_INFINITY;
        for event in &events {
            if !event.time.is_finite() || event.time <= previous {
                diagnostics.push(
                    Diagnostic::error(Code::EventTableInvalid)
                        .with_message("event times must be finite and strictly increasing"),
                );
            }
            previous = event.time;
            let Some(element) = self.netlist().elements.get(event.element.index) else {
                diagnostics.push(
                    Diagnostic::error(Code::EventTableInvalid)
                        .with_element(event.element)
                        .with_message("event references a vacant element"),
                );
                continue;
            };
            let mut spec = ElementSpec::new();
            event.data.fill_element_spec(&mut spec);
            if spec.terminals.len() != element.terminals.len() {
                diagnostics.push(
                    Diagnostic::error(Code::EventTableInvalid)
                        .with_element(event.element)
                        .with_message("event data changes the terminal count"),
                );
            }
        }
        if has_error(&diagnostics) {
            return Err(diagnostics);
        }
        self.events_mut().clear();
        self.events_mut().extend(events);
        let cursor = self
            .events_ref()
            .iter()
            .position(|event| event.time >= self.state_ref().t)
            .unwrap_or(self.events_ref().len());
        self.set_event_cursor(cursor);
        self.set_snapshot_dirty();
        Ok(())
    }

    /// Clears the event table.
    pub fn clear_events(&mut self) {
        self.events_mut().clear();
        self.set_event_cursor(0);
        self.set_snapshot_dirty();
    }

    /// Requests an integration-scheme window starting at the current time.
    ///
    /// The core installs an implicit-Euler window automatically after every
    /// applied event. This entry point lets the upper layer request the same
    /// window for a change that is not a core event — the game's switches and
    /// grounding switches are numeric-only edits that can ring under the
    /// trapezoidal rule.
    ///
    /// A positive window under [`Scheme::ImplicitEuler`] switches every step
    /// that starts before `t + window` to implicit Euler, including the step
    /// starting exactly at `t`. [`Scheme::Trapezoidal`] or a zero window clears
    /// an active window immediately. Calling it again replaces the window from
    /// the current time. A negative or non-finite window is rejected and leaves
    /// the schedule untouched.
    ///
    /// Like the other calls that touch the run schedule, it is gated while
    /// edits are pending. It does not advance time, rebuild anything or change
    /// the scheme reported by the last accepted step.
    pub fn set_scheme_window(&mut self, scheme: Scheme, window: f64) -> Result<(), Diagnostics> {
        self.ensure_not_editing()?;
        if !window.is_finite() || window < 0.0 {
            return Err(vec![Diagnostic::error(Code::ParamOutOfRange)
                .with_message("the scheme window must be finite and non-negative")]);
        }
        let until = match scheme {
            Scheme::ImplicitEuler => self.state_ref().t + window,
            Scheme::Trapezoidal => self.state_ref().t,
        };
        if !until.is_finite() {
            return Err(vec![Diagnostic::error(Code::ParamOutOfRange)
                .with_message("the scheme window end is not representable")]);
        }
        self.set_implicit_until(until);
        Ok(())
    }

    /// Time of the next pending event, if any.
    pub fn next_event_time(&self) -> Option<f64> {
        self.events_ref()
            .get(self.event_cursor())
            .map(|event| event.time)
    }

    /// Advances to the absolute time `until`.
    pub fn advance(&mut self, until: f64) -> Result<StepReport, Diagnostics> {
        self.ensure_not_editing()?;
        self.ensure_numbering()?;
        let config_diagnostics = self.config_ref().validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        let mut events_applied = 0u32;
        let mut warnings = Diagnostics::new();
        while self.state_ref().t < until {
            // A due event is applied before the next step.
            if let Some(time) = self.next_event_time() {
                if due(time, self.state_ref().t) {
                    self.apply_event()?;
                    events_applied += 1;
                    continue;
                }
            }
            if self.state_ref().t
                >= self.next_omega_update() - 1e-12 * (1.0 + self.state_ref().t.abs())
            {
                self.update_omega(&mut warnings);
            }
            self.ensure_numeric()?;
            // The step is truncated at the next event or frequency-update
            // boundary, so both land exactly on a step boundary.
            let mut stop = until;
            if let Some(time) = self.next_event_time() {
                if time < stop {
                    stop = time;
                }
            }
            if self.next_omega_update() < stop {
                stop = self.next_omega_update();
            }
            if stop <= self.state_ref().t {
                stop = until;
            }
            let scheme = if self.state_ref().t < self.implicit_until() {
                Scheme::ImplicitEuler
            } else {
                Scheme::Trapezoidal
            };
            let numeric = self
                .numeric
                .as_mut()
                .expect("numeric product must exist after ensure_numeric");
            crate::run::tick(
                &self.compiled,
                &self.netlist,
                &self.config,
                scheme,
                stop,
                &mut self.state,
                numeric,
                &mut self.workspace,
                &mut self.pending_warnings,
            )?;
            self.set_snapshot_dirty();
        }
        warnings.extend(self.take_pending_warnings());
        Ok(StepReport {
            t: self.state_ref().t,
            dt: self.state_ref().dt,
            steps: self.state_ref().step_count,
            rejected: self.state_ref().rejected_steps,
            scheme: self.state_ref().scheme,
            events_applied,
            warnings,
        })
    }

    /// Advances by a relative amount.
    pub fn advance_for(&mut self, dt: f64) -> Result<StepReport, Diagnostics> {
        self.advance(self.state_ref().t + dt)
    }

    /// Performs one step (or applies one due event / frequency update).
    pub fn step(&mut self) -> Result<StepReport, Diagnostics> {
        self.ensure_not_editing()?;
        self.ensure_numbering()?;
        let config_diagnostics = self.config_ref().validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        let mut events_applied = 0u32;
        let mut warnings = Diagnostics::new();
        if let Some(time) = self.next_event_time() {
            if due(time, self.state_ref().t) {
                self.apply_event()?;
                events_applied += 1;
                warnings.extend(self.take_pending_warnings());
                return Ok(StepReport {
                    t: self.state_ref().t,
                    dt: 0.0,
                    steps: self.state_ref().step_count,
                    rejected: self.state_ref().rejected_steps,
                    scheme: self.state_ref().scheme,
                    events_applied,
                    warnings,
                });
            }
        }
        if self.state_ref().t >= self.next_omega_update() - 1e-12 * (1.0 + self.state_ref().t.abs())
        {
            self.update_omega(&mut warnings);
        }
        self.ensure_numeric()?;
        let max_step = self.config.step_levels.iter().copied().fold(0.0, f64::max);
        let mut stop = self.state_ref().t + max_step;
        if let Some(time) = self.next_event_time() {
            if time < stop {
                stop = time;
            }
        }
        if self.next_omega_update() < stop {
            stop = self.next_omega_update();
        }
        let scheme = if self.state_ref().t < self.implicit_until() {
            Scheme::ImplicitEuler
        } else {
            Scheme::Trapezoidal
        };
        let numeric = self
            .numeric
            .as_mut()
            .expect("numeric product must exist after ensure_numeric");
        crate::run::tick(
            &self.compiled,
            &self.netlist,
            &self.config,
            scheme,
            stop,
            &mut self.state,
            numeric,
            &mut self.workspace,
            &mut self.pending_warnings,
        )?;
        self.set_snapshot_dirty();
        warnings.extend(self.take_pending_warnings());
        Ok(StepReport {
            t: self.state_ref().t,
            dt: self.state_ref().dt,
            steps: self.state_ref().step_count,
            rejected: self.state_ref().rejected_steps,
            scheme: self.state_ref().scheme,
            events_applied,
            warnings,
        })
    }

    /// Applies the next due event.
    fn apply_event(&mut self) -> Result<(), Diagnostics> {
        let cursor = self.event_cursor();
        let Some(event) = self.events_ref().get(cursor).cloned() else {
            return Ok(());
        };
        let Some(old) = self
            .netlist()
            .elements
            .get(event.element.index)
            .map(|value| value.data.clone())
        else {
            // The element disappeared; drop the event with a warning.
            self.set_event_cursor(cursor + 1);
            self.push_warning(
                Diagnostic::warning(Code::EventDropped)
                    .with_element(event.element)
                    .with_message("event dropped: element vanished"),
            );
            return Ok(());
        };
        let mut spec = ElementSpec::new();
        event.data.fill_element_spec(&mut spec);
        if spec.terminals.len() != old.terminal_count() as usize {
            return Err(vec![Diagnostic::error(Code::EventTableInvalid)
                .with_element(event.element)
                .with_message("event data changes the terminal count")]);
        }
        let grade_ctx = GradeCtx {
            dt: self.state_ref().dt,
            scheme: self.state_ref().scheme,
            omega: self.state_ref().omega,
            phi: self.state_ref().phi,
            t: self.state_ref().t,
        };
        let level = grade(&old, &event.data, &grade_ctx);
        if level == DirtyLevel::Structure {
            // Compile a temporary netlist first: no write on failure.
            let mut netlist = self.netlist().clone();
            netlist
                .replace_element_data(event.element, event.data.clone())
                .map_err(|error| {
                    vec![Diagnostic::error(error.code()).with_element(event.element)]
                })?;
            let epoch = self.topo_epoch_value().wrapping_add(1);
            let version = self.numbering_version().wrapping_add(1);
            let pending = crate::compile::compile_reusing(
                &netlist,
                self.config.init.channels,
                epoch,
                self.compiled_ref(),
            )?
            .with_numbering_version(version);
            let diagnostics =
                crate::run::validate_initial_plan_lenient(pending.compiled(), &self.config.init);
            if has_error(&diagnostics) {
                return Err(diagnostics);
            }
            let state = State::carry_over(
                self.compiled_ref(),
                self.state_ref(),
                pending.compiled(),
                None,
                version,
            );
            // The event is accepted: hand the unchanged clusters' symbolic LU
            // over, then commit the recompiled product.
            let compiled = pending.into_compiled(self.compiled_mut());
            self.replace_netlist(netlist);
            self.set_compiled(compiled);
            self.set_topo_epoch(epoch);
            self.set_numbering_version(version);
            *self.state_mut() = state;
            self.resize_products();
        } else {
            self.netlist
                .replace_element_data(event.element, event.data.clone())
                .map_err(|error| {
                    vec![Diagnostic::error(error.code()).with_element(event.element)]
                })?;
            // Record the event's invalidation on the element's blocks; the next
            // `ensure_numeric` consumes it. The edit gate stays untouched.
            self.mark_element_dirty(event.element, level);
        }
        self.set_event_cursor(cursor + 1);
        // A window of implicit Euler follows every event.
        let until = self.state_ref().t + self.config.implicit_euler_window;
        self.set_implicit_until(until);
        Ok(())
    }

    /// Weighted reference-frequency update; only the AC channel is affected.
    pub(crate) fn update_omega(&mut self, warnings: &mut Diagnostics) {
        match reported_frequency(self.compiled_ref(), self.state_ref()) {
            Some(omega) => {
                if omega != self.state_ref().omega {
                    self.state_mut().omega = omega;
                    // A frequency change only redoes the AC coefficients; the
                    // record lets `ensure_numeric` rebuild exactly those blocks.
                    self.mark_omega_dirty();
                }
            }
            None => warnings.push(Diagnostic::warning(Code::FrequencyUpdateSkipped)),
        }
        let interval = self.config.omega_update_interval;
        let mut next = self.next_omega_update();
        let now = self.state_ref().t;
        let tolerance = 1e-12 * (1.0 + now.abs());
        while next <= now + tolerance {
            next += interval;
        }
        self.set_next_omega_update(next);
    }
}

/// Due-time test tolerant of floating-point step accumulation.
fn due(event_time: f64, t: f64) -> bool {
    event_time <= t + 1e-12 * (1.0 + t.abs())
}
