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
        if !target_tps.is_finite() || target_tps <= 0.0 {
            return Err(TickRateError::BadRate);
        }
        self.target_tps = target_tps;
        Ok(())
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
        self.ticks += 1;
        let mut latest = None;
        for event in events {
            if let HostEvent::Clock { now_millis } = event {
                latest = Some(*now_millis);
            }
        }
        let Some(now_millis) = latest else {
            self.wall_dt_ms = 0.0;
            return;
        };
        self.wall_dt_ms = match self.last_millis {
            Some(previous) => (now_millis.saturating_sub(previous) as f64).min(MAX_WALL_DT_MS),
            None => 0.0,
        };
        self.last_millis = Some(now_millis);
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

#[cfg(test)]
mod tests {
    use super::{Clock, TickRateError, TickRateManager, MAX_WALL_DT_MS};
    use crate::host::HostEvent;

    fn clock_event(now_millis: u64) -> HostEvent {
        HostEvent::Clock { now_millis }
    }

    #[test]
    fn the_first_clock_event_only_establishes_the_reference() {
        let mut clock = Clock::default();
        clock.tick(&[clock_event(1_000)]);
        assert_eq!(clock.info().ticks, 1);
        assert_eq!(clock.info().wall_dt_ms, 0.0);

        clock.tick(&[clock_event(1_040)]);
        assert_eq!(clock.info().ticks, 2);
        assert_eq!(clock.info().wall_dt_ms, 40.0);
    }

    #[test]
    fn the_last_clock_event_of_a_batch_wins() {
        let mut clock = Clock::default();
        clock.tick(&[clock_event(1_000), clock_event(1_010), clock_event(1_025)]);
        assert_eq!(clock.info().wall_dt_ms, 0.0);

        clock.tick(&[clock_event(1_030), clock_event(1_070)]);
        assert_eq!(clock.info().wall_dt_ms, 45.0);
    }

    #[test]
    fn a_long_gap_is_clamped_and_a_backward_clock_reports_zero() {
        let mut clock = Clock::default();
        clock.tick(&[clock_event(10_000)]);
        clock.tick(&[clock_event(10_000 + 4 * MAX_WALL_DT_MS as u64)]);
        assert_eq!(clock.info().wall_dt_ms, MAX_WALL_DT_MS);

        clock.tick(&[clock_event(5)]);
        assert_eq!(clock.info().wall_dt_ms, 0.0);
    }

    #[test]
    fn a_batch_without_a_clock_event_reports_zero_and_still_counts_the_tick() {
        let mut clock = Clock::default();
        clock.tick(&[clock_event(1_000)]);
        clock.tick(&[clock_event(1_100)]);
        clock.tick(&[]);
        assert_eq!(clock.info().wall_dt_ms, 0.0);
        assert_eq!(clock.info().ticks, 3);
    }

    #[test]
    fn the_target_rate_must_be_positive_and_finite() {
        let mut rates = TickRateManager::new(10.0);
        assert_eq!(rates.set_target_tps(0.0), Err(TickRateError::BadRate));
        assert_eq!(rates.set_target_tps(-5.0), Err(TickRateError::BadRate));
        assert_eq!(rates.set_target_tps(f32::NAN), Err(TickRateError::BadRate));
        assert_eq!(
            rates.set_target_tps(f32::INFINITY),
            Err(TickRateError::BadRate)
        );
        assert_eq!(rates.target_tps(), 10.0);

        rates.set_target_tps(30.0).expect("30 tps is valid");
        assert_eq!(rates.target_tps(), 30.0);
    }
}
