//! The loop clock: the only source of time for one tick.
//!
//! Main never reads the wall clock itself. [`Host`](crate::host::Host) turns its
//! clock notification into a [`HostEvent::Clock`](crate::host::HostEvent::Clock)
//! and [`Clock`] derives the per-tick budget from the event sequence. Every other
//! member reads the resulting [`TickInfo`], so all of them see one time value per
//! tick, even when they execute in a different order.

use crate::host::HostEvent;

/// Time input of one tick, derived from the host clock.
///
/// All members receive the same value: [`Clock::tick`] runs first and the rest of
/// the tick reads this snapshot. `max_steps` is the per-document step budget;
/// the simulation consumes it together with the document's speed factor.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TickInfo {
    /// Number of completed ticks since startup.
    pub ticks: u64,
    /// Wall-clock milliseconds since the previous tick, clamped to
    /// `MAX_WALL_DT_MS`.
    pub wall_dt_ms: f64,
    /// Maximum number of simulation steps one document may take this tick.
    pub max_steps: u32,
}

/// Upper bound of the wall-clock delta of one tick, in milliseconds.
///
/// A suspended host resumes with a large gap; clamping keeps the loop from
/// running a burst of simulation steps (or from spending a whole tick there).
pub const MAX_WALL_DT_MS: f64 = 100.0;

/// Upper bound of simulation steps one document may take in one tick.
pub const MAX_STEPS_PER_TICK: u32 = 64;

/// Loop clock.
///
/// The first clock event only establishes the reference, so the first tick's
/// `wall_dt_ms` is zero. Later events are applied in arrival order: only the last
/// value of a batch matters, and the difference is clamped to
/// [`MAX_WALL_DT_MS`].
#[derive(Debug)]
pub struct Clock {
    /// Completed ticks.
    ticks: u64,
    /// Previous host time, or `None` before the first clock event.
    last_millis: Option<u64>,
    /// Wall-clock delta of the current tick.
    wall_dt_ms: f64,
}

impl Clock {
    /// An unset clock: the next clock event establishes the reference.
    pub fn new() -> Clock {
        Clock::default()
    }

    /// Advances the clock by the batch of events.
    ///
    /// Only [`HostEvent::Clock`] events are consumed; every other event is
    /// ignored. A batch without a clock event keeps the previous delta, so a
    /// tick driven only by I/O completions does not advance simulation time by
    /// itself. The result is read back with [`Clock::info`].
    pub fn tick(&mut self, events: &[HostEvent]) {
        let _ = (self, events);
        todo!("apply the last clock event, clamp the delta and increment the counter")
    }

    /// The current tick's time input.
    pub fn info(&self) -> TickInfo {
        let _ = self;
        todo!("snapshot the tick counter, the clamped delta and the step budget")
    }
}

impl Default for Clock {
    /// An unset clock.
    fn default() -> Clock {
        Clock {
            ticks: 0,
            last_millis: None,
            wall_dt_ms: 0.0,
        }
    }
}
