//! Advancing time and the reference-frequency update.
//!
//! `advance` stops at frequency-update boundaries so an update always lands on
//! a step boundary. Element data is never replaced by the core on a schedule:
//! the upper layer edits the netlist and calls `finish_edits` when it wants a
//! change to land.

use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::run::reported_frequency;
use crate::scheme::Scheme;

use super::Circuit;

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
    /// Warnings produced during this call.
    pub warnings: Diagnostics,
}

impl Circuit {
    /// Requests an integration-scheme window starting at the current time.
    ///
    /// The core does not install implicit-Euler windows on its own; this entry
    /// point lets the upper layer request one for a change that is not part of
    /// the step trajectory — the game's switches and grounding switches are
    /// numeric-only edits that can ring under the trapezoidal rule.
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
        self.state_mut().implicit_until = until;
        Ok(())
    }

    /// Advances to the absolute time `until`.
    pub fn advance(&mut self, until: f64) -> Result<StepReport, Diagnostics> {
        self.ensure_not_editing()?;
        self.ensure_numbering()?;
        let config_diagnostics = self.config_ref().validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        let mut warnings = Diagnostics::new();
        while self.state_ref().t < until {
            if self.state_ref().t
                >= self.state_ref().next_omega_update - 1e-12 * (1.0 + self.state_ref().t.abs())
            {
                self.update_omega(&mut warnings);
            }
            self.ensure_numeric()?;
            // The step is truncated at the next frequency-update boundary so
            // the update lands exactly on a step boundary.
            let mut stop = until;
            if self.state_ref().next_omega_update < stop {
                stop = self.state_ref().next_omega_update;
            }
            if stop <= self.state_ref().t {
                stop = until;
            }
            let scheme = if self.state_ref().t < self.state_ref().implicit_until {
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
                &mut warnings,
            )?;
        }
        Ok(StepReport {
            t: self.state_ref().t,
            dt: self.state_ref().dt,
            steps: self.state_ref().step_count,
            rejected: self.state_ref().rejected_steps,
            scheme: self.state_ref().scheme,
            warnings,
        })
    }

    /// Advances by a relative amount.
    pub fn advance_for(&mut self, dt: f64) -> Result<StepReport, Diagnostics> {
        self.advance(self.state_ref().t + dt)
    }

    /// Performs one step (or applies one frequency update).
    pub fn step(&mut self) -> Result<StepReport, Diagnostics> {
        self.ensure_not_editing()?;
        self.ensure_numbering()?;
        let config_diagnostics = self.config_ref().validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        let mut warnings = Diagnostics::new();
        if self.state_ref().t
            >= self.state_ref().next_omega_update - 1e-12 * (1.0 + self.state_ref().t.abs())
        {
            self.update_omega(&mut warnings);
        }
        self.ensure_numeric()?;
        let max_step = self.config.step_levels.iter().copied().fold(0.0, f64::max);
        let mut stop = self.state_ref().t + max_step;
        if self.state_ref().next_omega_update < stop {
            stop = self.state_ref().next_omega_update;
        }
        let scheme = if self.state_ref().t < self.state_ref().implicit_until {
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
            &mut warnings,
        )?;
        Ok(StepReport {
            t: self.state_ref().t,
            dt: self.state_ref().dt,
            steps: self.state_ref().step_count,
            rejected: self.state_ref().rejected_steps,
            scheme: self.state_ref().scheme,
            warnings,
        })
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
        let mut next = self.state_ref().next_omega_update;
        let now = self.state_ref().t;
        let tolerance = 1e-12 * (1.0 + now.abs());
        while next <= now + tolerance {
            next += interval;
        }
        self.state_mut().next_omega_update = next;
    }
}
