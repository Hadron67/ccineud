//! The loop clock: the only source of time for one tick.
//!
//! Main never reads the wall clock itself. [`Host`](crate::host::Host) turns its
//! clock notification into a [`HostEvent::Clock`](crate::host::HostEvent::Clock)
//! and [`Clock`] derives the per-tick budget from the event sequence. Every other
//! member reads the resulting [`TickInfo`], so all of them see one time value per
//! tick, even when they execute in a different order.
//!
//! The logic rate is not a constant in the tick math: [`TickRateManager`] stores
//! the target ticks per second and converts a wall-clock delta into a whole
//! number of logic ticks plus a remainder. A tick without a clock event advances
//! no logic time at all.

use crate::host::HostEvent;

/// Initial target logic rate.
///
/// This is only the value [`TickRateManager::new`] is given by the composition
/// root; the conversion itself always reads the stored target.
pub const DEFAULT_TARGET_TPS: f32 = 10.0;

/// Upper bound of the wall-clock delta of one tick, in milliseconds.
///
/// A suspended host resumes with a large gap; clamping keeps the loop from
/// running a burst of simulation steps (or from spending a whole tick there).
pub const MAX_WALL_DT_MS: f64 = 100.0;

/// Failure to change the target logic rate.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TickRateError {
    /// The rate must be positive and finite.
    BadRate,
}

/// Time input of one tick, derived from the host clock.
///
/// All members receive the same value: [`Clock::tick`] runs first and the rest of
/// the tick reads this snapshot.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TickInfo {
    /// Number of completed loop ticks since startup.
    pub ticks: u64,
    /// Wall-clock milliseconds since the previous tick, clamped to
    /// `MAX_WALL_DT_MS`.
    pub wall_dt_ms: f64,
    /// Number of whole logic ticks due in this loop tick.
    pub logic_ticks: u32,
    /// Duration of one logic tick in seconds, derived from the target rate.
    pub logic_dt_s: f64,
    /// Wall-clock milliseconds carried into the next loop tick.
    pub remainder_ms: f64,
}

/// Converts wall-clock time into whole logic ticks at a configurable target rate.
#[derive(Debug)]
pub struct TickRateManager {
    /// Target logic ticks per second; positive and finite.
    target_tps: f32,
    /// Seconds accumulated but not yet emitted as a whole logic tick.
    accumulator_s: f64,
}

impl TickRateManager {
    /// Creates a manager at `target_tps`.
    pub fn new(target_tps: f32) -> TickRateManager {
        TickRateManager {
            target_tps,
            accumulator_s: 0.0,
        }
    }

    /// Current target rate.
    pub fn target_tps(&self) -> f32 {
        self.target_tps
    }

    /// Changes the target rate, keeping the accumulated remainder.
    pub fn set_target_tps(&mut self, target_tps: f32) -> Result<(), TickRateError> {
        let _ = target_tps;
        todo!("validate the rate and store it without losing the remainder")
    }

    /// Duration of one logic tick in seconds.
    pub fn logic_dt_s(&self) -> f64 {
        f64::from(self.target_tps).recip()
    }

    /// Adds one wall-clock delta and returns the whole logic ticks due plus the
    /// remaining milliseconds.
    pub fn advance(&mut self, wall_dt_ms: f64) -> (u32, f64) {
        let _ = (self, wall_dt_ms);
        todo!("accumulate the clamped delta and emit whole logic ticks")
    }
}

impl Default for TickRateManager {
    fn default() -> TickRateManager {
        TickRateManager::new(DEFAULT_TARGET_TPS)
    }
}

/// Loop clock.
///
/// The first clock event only establishes the reference, so the first tick's
/// `wall_dt_ms` is zero. Later events are applied in arrival order: only the last
/// value of a batch matters, and the difference is clamped to
/// [`MAX_WALL_DT_MS`].
#[derive(Debug)]
pub struct Clock {
    /// Completed loop ticks.
    ticks: u64,
    /// Previous host time, or `None` before the first clock event.
    last_millis: Option<u64>,
    /// Wall-clock delta of the current tick.
    wall_dt_ms: f64,
    /// Logic-rate conversion.
    rate: TickRateManager,
    /// Logic ticks emitted by the current tick.
    logic_ticks: u32,
    /// Time carried into the next tick, in milliseconds.
    remainder_ms: f64,
}

impl Clock {
    /// An unset clock at the given target rate.
    pub fn new(rate: TickRateManager) -> Clock {
        Clock {
            ticks: 0,
            last_millis: None,
            wall_dt_ms: 0.0,
            rate,
            logic_ticks: 0,
            remainder_ms: 0.0,
        }
    }

    /// Changes the target logic rate.
    pub fn set_target_tps(&mut self, target_tps: f32) -> Result<(), TickRateError> {
        self.rate.set_target_tps(target_tps)
    }

    /// Current target logic rate.
    pub fn target_tps(&self) -> f32 {
        self.rate.target_tps()
    }

    /// Advances the clock by the batch of events.
    ///
    /// Only [`HostEvent::Clock`] events are consumed. A batch without one keeps
    /// the previous wall delta for input but emits zero logic ticks, so a tick
    /// driven only by I/O completions cannot double-advance simulation time.
    pub fn tick(&mut self, events: &[HostEvent]) {
        let _ = (self, events);
        todo!("apply the last clock event, clamp the delta and derive logic ticks")
    }

    /// The current tick's time input.
    pub fn info(&self) -> TickInfo {
        TickInfo {
            ticks: self.ticks,
            wall_dt_ms: self.wall_dt_ms,
            logic_ticks: self.logic_ticks,
            logic_dt_s: self.rate.logic_dt_s(),
            remainder_ms: self.remainder_ms,
        }
    }
}

impl Default for Clock {
    /// An unset clock at the default target rate.
    fn default() -> Clock {
        Clock::new(TickRateManager::default())
    }
}
