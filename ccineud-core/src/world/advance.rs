//! One relative simulation step and the reference-frequency update.
//!
//! The core does not own absolute simulation time: the caller passes the desired
//! step size and the integration scheme, and accumulates the accepted `dt`
//! itself. The reference-frequency update is driven by a relative countdown so
//! that no unbounded clock is stored. Element data is never replaced by the core
//! on a schedule: the upper layer edits the netlist and calls `finish_edits`
//! when it wants a change to land.

use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::run::reported_frequency;
use crate::scheme::Scheme;
use crate::solve::BuildCtx;

use super::Circuit;

/// Summary of one `advance` call.
#[derive(Clone, Debug)]
pub struct StepReport {
    /// Step size of the accepted step.
    pub dt: f64,
    /// Cumulative accepted step count.
    pub steps: u64,
    /// Cumulative rejected step count.
    pub rejected: u64,
    /// Integration scheme of the accepted step.
    pub scheme: Scheme,
    /// Warnings produced during this call.
    pub warnings: Diagnostics,
}

impl Circuit {
    /// Advances exactly one step by at most `dt`.
    ///
    /// The candidate sizes are `dt`, `dt / 2`, `dt / 3`, … up to
    /// `max_attempts`. The state is committed only for a successful attempt; on
    /// failure the committed solution is untouched and the diagnostic of the
    /// last attempt is returned. `scheme` is fixed for the whole call.
    pub fn advance(
        &mut self,
        dt: f64,
        scheme: Scheme,
        max_attempts: u32,
    ) -> Result<StepReport, Diagnostics> {
        self.ensure_not_editing()?;
        self.ensure_numbering()?;
        let config_diagnostics = self.config.validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        if !dt.is_finite() || dt <= 0.0 {
            return Err(vec![Diagnostic::error(Code::ParamOutOfRange)
                .with_message("the step size must be finite and positive")]);
        }
        if max_attempts == 0 {
            return Err(vec![Diagnostic::error(Code::ParamOutOfRange)
                .with_message("the attempt limit must be positive")]);
        }

        let mut warnings = Diagnostics::new();
        let tolerance = 1e-12 * self.config.omega_update_interval;
        if self.state.omega_update_in <= tolerance {
            self.update_omega(&mut warnings);
        }
        let build = BuildCtx {
            dt,
            scheme,
            omega: self.state.omega,
        };
        self.ensure_numeric(build)?;
        let numeric = self
            .numeric
            .as_mut()
            .expect("numeric product must exist after ensure_numeric");
        let accepted = crate::run::advance(
            &self.compiled,
            &self.netlist,
            &self.config,
            dt,
            scheme,
            max_attempts,
            &mut self.state,
            numeric,
            &mut self.workspace,
            &mut warnings,
        )?;
        self.state.omega_update_in = (self.state.omega_update_in - accepted.dt).max(0.0);

        Ok(StepReport {
            dt: accepted.dt,
            steps: self.state.step_count,
            rejected: self.state.rejected_steps,
            scheme: self.state.scheme,
            warnings,
        })
    }

    /// Weighted reference-frequency update; only the AC channel is affected.
    pub(super) fn update_omega(&mut self, warnings: &mut Diagnostics) {
        match reported_frequency(&self.compiled, &self.state) {
            Some(omega) => {
                if omega != self.state.omega {
                    self.state.omega = omega;
                    // A frequency change only redoes the AC coefficients; the
                    // record lets `ensure_numeric` rebuild exactly those blocks.
                    self.mark_omega_dirty();
                }
            }
            None => warnings.push(Diagnostic::warning(Code::FrequencyUpdateSkipped)),
        }
        self.state.omega_update_in = self.config.omega_update_interval;
    }
}
