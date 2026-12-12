//! One relative simulation step and the reference-frequency update.
//!
//! The core does not own absolute simulation time: the caller passes the desired
//! step size and the integration scheme. The reference-frequency update is
//! driven by a relative countdown so that no unbounded clock is stored. Element
//! data is never replaced by the core on a schedule: the upper layer edits the
//! netlist and calls `finish_edits` when it wants a change to land.
//!
//! One call attempts exactly one step:
//!
//! 1. assert that no edit is pending, the numbering matches and `dt` is finite
//!    and positive;
//! 2. ensure the numeric product matches `(dt, scheme, omega)`, rebuilding only
//!    the stale blocks;
//! 3. run the step kernel, which commits all of its writes or none;
//! 4. decrement the frequency countdown by `dt` and clamp it at zero; when it is
//!    due (within `1e-12 * interval`), compute the weighted reference frequency
//!    from the committed measurements, install it, mark the AC blocks numeric,
//!    and re-arm the countdown.
//!
//! `phi` is advanced inside the kernel by the `omega` at the start of the step.
//! A frequency update therefore affects the next step, not the one that
//! triggered it. `omega` never changes the numbering or triggers a compile.
//!
//! A failed step leaves `x`, `u`, `phi` and `omega` at the last committed values
//! and does not consume the countdown. There is no automatic step reduction and
//! no retry; the caller decides how to continue.

use crate::run::reported_frequency;
use crate::scheme::Scheme;
use crate::solve::BuildCtx;

use super::RunError;

use super::Circuit;

impl Circuit {
    /// Advances exactly one step of `dt`.
    ///
    /// A single attempt is made: on failure the committed solution is untouched
    /// and the error is returned. `scheme` is fixed for the call.
    ///
    /// # Panics
    ///
    /// Panics when edits are pending, the state does not match the compiled
    /// numbering, or `dt` is invalid. The caller checks all three beforehand.
    pub fn advance(&mut self, dt: f64, scheme: Scheme) -> Result<(), RunError> {
        self.ensure_not_editing();
        self.ensure_numbering();
        assert!(
            dt.is_finite() && dt > 0.0,
            "the step size must be finite and positive"
        );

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
        crate::run::advance(
            &self.compiled,
            &self.netlist,
            &self.config,
            dt,
            scheme,
            &mut self.state,
            numeric,
            &mut self.workspace,
        )?;
        self.state.omega_update_in = (self.state.omega_update_in - dt).max(0.0);
        let tolerance = 1e-12 * self.config.omega_update_interval;
        if self.state.omega_update_in <= tolerance {
            self.update_omega(dt);
        }
        Ok(())
    }

    /// Weighted reference-frequency update; only the AC channel is affected.
    pub(super) fn update_omega(&mut self, dt: f64) {
        if let Some(omega) = reported_frequency(
            &self.compiled,
            &self.workspace.y_scratch,
            &self.workspace.y_prev,
            self.state.omega,
            dt,
        ) {
            if omega != self.state.omega {
                self.state.omega = omega;
                // A frequency change only redoes the AC coefficients; the
                // record lets `ensure_numeric` rebuild exactly those blocks.
                self.mark_omega_dirty();
            }
        }
        self.state.omega_update_in = self.config.omega_update_interval;
    }
}
