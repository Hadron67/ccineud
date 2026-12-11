//! The loop clock: the only source of time for one tick.
//!
//! Main never reads the wall clock itself. [`Host`](crate::host::Host) turns its
//! clock notification into a [`HostEvent::Clock`](crate::host::HostEvent::Clock)
//! and [`Clock`] publishes one [`TickInfo`] snapshot per loop tick. Every other
//! member reads that snapshot, so all of them see the same target rate.
//!
//! Simulation time does not come from a wall-clock accumulator: a running
//! document advances a fixed number of core steps per loop tick, with a nominal
//! step size of `1 / (target_tps * SimState::steps_per_tick)`. A tick without a
//! clock event advances no logic time at all.

use crate::host::HostEvent;

/// Initial target logic rate.
///
/// This is only the value [`TickRateManager::new`] is given by the composition
/// root; the conversion itself always reads the stored target.
pub const DEFAULT_TARGET_TPS: f32 = 10.0;

/// Upper bound of the wall-clock delta of one tick, in milliseconds.
///
/// A suspended host resumes with a large gap; clamping keeps the reported delta
/// bounded even when the loop was suspended.
pub const MAX_WALL_DT_MS: f64 = 100.0;

/// Failure to change the target logic rate.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TickRateError {
    /// The rate must be positive and finite.
    BadRate,
}

/// Time input of one tick, derived from the host clock.
///
/// All members receive the same value: [`Clock::tick`] runs first and the rest
/// of the tick reads this snapshot.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TickInfo {
    /// Number of completed loop ticks since startup.
    pub ticks: u64,
    /// Wall-clock milliseconds since the previous tick, clamped to
    /// [`MAX_WALL_DT_MS`].
    pub wall_dt_ms: f64,
    /// Target loop/logic ticks per second.
    pub target_tps: f32,
}

/// Stores the target loop rate.
#[derive(Debug)]
pub struct TickRateManager {
    /// Target logic ticks per second; positive and finite.
    target_tps: f32,
}

impl TickRateManager {
    /// Creates a manager at `target_tps`.
    pub fn new(target_tps: f32) -> TickRateManager {
        TickRateManager { target_tps }
    }

    /// Current target rate.
    pub fn target_tps(&self) -> f32 {
        self.target_tps
    }

    /// Changes the target rate.
    pub fn set_target_tps(&mut self, target_tps: f32) -> Result<(), TickRateError> {
        let _ = (self, target_tps);
        todo!("validate the rate and store it")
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
    /// Target loop rate.
    rate: TickRateManager,
}

impl Clock {
    /// An unset clock at the given target rate.
    pub fn new(rate: TickRateManager) -> Clock {
        Clock {
            ticks: 0,
            last_millis: None,
            wall_dt_ms: 0.0,
            rate,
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
    /// Only [`HostEvent::Clock`] events are consumed. The first event establishes
    /// the reference; later events update the clamped wall-clock delta. A batch
    /// without a clock event reports a zero delta.
    pub fn tick(&mut self, events: &[HostEvent]) {
        let _ = (self, events);
        todo!("apply the last clock event and clamp the wall-clock delta")
    }

    /// The current tick's time input.
    pub fn info(&self) -> TickInfo {
        TickInfo {
            ticks: self.ticks,
            wall_dt_ms: self.wall_dt_ms,
            target_tps: self.rate.target_tps(),
        }
    }
}

impl Default for Clock {
    /// An unset clock at the default target rate.
    fn default() -> Clock {
        Clock::new(TickRateManager::default())
    }
}
