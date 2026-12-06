//! Step-size control.
//!
//! The step size is chosen from a discrete ladder. A step is capped by the
//! next frequency-update boundary and by the requested end time; on a failed
//! attempt the step is halved (bounded by the smallest level) and, once halving
//! is no longer possible, the scheme switches to implicit Euler.
//!
//! The controller borrows the ladder from the configuration and evaluates the
//! extrema on demand, so constructing it on the step path does not allocate.

use crate::config::Config;
use crate::scheme::Scheme;

/// Fallback ladder level when the configuration declares none.
const FALLBACK_LEVEL: f64 = 1e-3;

/// Step-size ladder of one simulation.
#[derive(Copy, Clone, Debug)]
pub struct Controller<'a> {
    levels: &'a [f64],
}

impl<'a> Controller<'a> {
    /// Builds the controller; invalid levels are dropped on evaluation and a
    /// single fallback level is used if none remain (the config validator
    /// reports the error).
    pub fn new(config: &'a Config) -> Controller<'a> {
        Controller {
            levels: &config.step_levels,
        }
    }

    /// Whether `level` is usable.
    fn valid(level: f64) -> bool {
        level.is_finite() && level > 0.0
    }

    /// The largest (or smallest) usable level, or [`FALLBACK_LEVEL`].
    fn extreme(&self, keep: fn(f64, f64) -> f64) -> f64 {
        let mut levels = self
            .levels
            .iter()
            .copied()
            .filter(|level| Self::valid(*level));
        let Some(first) = levels.next() else {
            return FALLBACK_LEVEL;
        };
        levels.fold(first, keep)
    }

    /// Smallest allowed step.
    pub fn min_step(&self) -> f64 {
        self.extreme(f64::min)
    }

    /// Largest allowed step.
    pub fn max_step(&self) -> f64 {
        self.extreme(f64::max)
    }

    /// Proposes a step not exceeding `remaining`.
    ///
    /// The largest level that fits is chosen; the end of the requested advance
    /// truncates the step, and if the remaining span is below the smallest
    /// level the span itself is used.
    pub fn propose(&self, remaining: f64) -> f64 {
        if !(remaining > 0.0) {
            return 0.0;
        }
        let mut level: Option<f64> = None;
        for &candidate in self.levels {
            if Self::valid(candidate) && candidate <= remaining {
                level = Some(match level {
                    Some(level) => level.max(candidate),
                    None => candidate,
                });
            }
        }
        let base = level.unwrap_or_else(|| self.min_step());
        base.min(remaining)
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

    /// Starting scheme for a step: implicit Euler inside a requested window,
    /// trapezoidal otherwise.
    pub fn scheme(&self, t: f64, implicit_until: f64) -> Scheme {
        if t < implicit_until {
            Scheme::ImplicitEuler
        } else {
            Scheme::Trapezoidal
        }
    }
}
