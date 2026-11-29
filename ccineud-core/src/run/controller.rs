//! Step-size control.
//!
//! The step size is chosen from a discrete ladder. A step is capped by the
//! next event time and by the requested end time; on a failed attempt the step
//! is halved (bounded by the smallest level) and, once halving is no longer
//! possible, the scheme switches to implicit Euler.

use crate::config::Config;
use crate::scheme::Scheme;

/// Step-size ladder of one simulation.
#[derive(Clone, Debug)]
pub struct Controller {
    levels: Vec<f64>,
}

impl Controller {
    /// Builds the controller; invalid levels are dropped and a single fallback
    /// level is used if none remain (the config validator reports the error).
    pub fn new(config: &Config) -> Controller {
        let mut levels: Vec<f64> = config
            .step_levels
            .iter()
            .copied()
            .filter(|level| level.is_finite() && *level > 0.0)
            .collect();
        levels.sort_by(f64::total_cmp);
        if levels.is_empty() {
            levels.push(1e-3);
        }
        Controller { levels }
    }

    /// Smallest allowed step.
    pub fn min_step(&self) -> f64 {
        self.levels[0]
    }

    /// Largest allowed step.
    pub fn max_step(&self) -> f64 {
        self.levels[self.levels.len() - 1]
    }

    /// Proposes a step not exceeding `remaining`.
    ///
    /// The largest level that fits is chosen; an event (or the end of the
    /// requested advance) truncates the step, and if the remaining span is
    /// below the smallest level the span itself is used.
    pub fn propose(&self, remaining: f64) -> f64 {
        if !(remaining > 0.0) {
            return 0.0;
        }
        let level = self
            .levels
            .iter()
            .rev()
            .find(|level| **level <= remaining)
            .copied()
            .unwrap_or(self.min_step());
        level.min(remaining)
    }

    /// Halves a step, bounded below by the smallest level.
    ///
    /// Returns `None` when the step is already at the bound.
    pub fn halve(&self, dt: f64) -> Option<f64> {
        if dt <= self.min_step() {
            return None;
        }
        Some((dt * 0.5).max(self.min_step()))
    }

    /// Starting scheme for a step: implicit Euler inside an event window,
    /// trapezoidal otherwise.
    pub fn scheme(&self, t: f64, implicit_until: f64) -> Scheme {
        if t < implicit_until {
            Scheme::ImplicitEuler
        } else {
            Scheme::Trapezoidal
        }
    }
}
