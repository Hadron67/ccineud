//! The loop clock and the target logic rate.
//!
//! Main never reads the wall clock itself. [`Host`](crate::host::Host) turns its
//! clock notification into a [`HostEvent::Clock`]
//! and [`TickRateManager`] decides when the loop owes a logic tick: the first
//! notification ticks immediately, later ones only once `1000 / target_tps`
//! milliseconds have elapsed since the previous tick, and the remainder is
//! carried so the average rate is the target rate while the host may notify the
//! loop at any cadence. A notification never advances more than one tick, so a
//! suspended host resumes without a catch-up burst.
//!
//! The manager also publishes the [`TickInfo`] snapshot a tick consumes. Every
//! other member reads that snapshot, so all of them see the same target rate.
//!
//! Simulation time does not come from a wall-clock accumulator: a running
//! document advances a fixed number of core steps per logic tick, with a nominal
//! step size of `1 / (target_tps * SimState::steps_per_tick)`. A loop iteration
//! that does not schedule a tick advances no logic time at all.

use crate::host::HostEvent;

/// Initial target logic rate.
///
/// This is only the value [`TickRateManager::default`] starts at; the conversion
/// from wall time to ticks always reads the stored target.
pub const DEFAULT_TARGET_TPS: f32 = 10.0;

/// Upper bound of the wall-clock delta of one tick, in milliseconds.
///
/// A suspended host resumes with a large gap; clamping keeps the reported delta
/// bounded even when the loop was suspended.
pub const MAX_WALL_DT_MS: f64 = 100.0;

/// Tolerance of the wall-clock comparison that schedules a tick, in
/// milliseconds.
///
/// The period of a non-integer target rate is a fraction, so the comparison must
/// not lose a tick that is a thousandth of a millisecond late.
const TICK_EPSILON_MS: f64 = 1e-6;

/// Failure to change the target logic rate.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TickRateError {
    /// The rate must be positive and finite.
    BadRate,
}

/// Time input of one tick, derived from the host clock.
///
/// All members receive the same value: [`TickRateManager::tick`] runs first and
/// the rest of the tick reads this snapshot.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TickInfo {
    /// Number of completed logic ticks since startup.
    pub ticks: u64,
    /// Wall-clock milliseconds since the previous tick, clamped to
    /// [`MAX_WALL_DT_MS`].
    pub wall_dt_ms: f64,
    /// Target loop/logic ticks per second.
    pub target_tps: f32,
}

/// The loop clock and the target logic rate.
///
/// The composition root owns exactly one instance: [`TickRateManager::due`]
/// decides whether a host clock notification owes a logic tick,
/// [`TickRateManager::tick`] publishes the time input of that tick, and every
/// member reads the same [`TickInfo`] snapshot from it.
#[derive(Debug)]
pub struct TickRateManager {
    /// Target logic ticks per second; positive and finite.
    target_tps: f32,
    /// Completed logic ticks.
    ticks: u64,
    /// Host time of the previous logic tick, or `None` before the first one.
    last_millis: Option<u64>,
    /// Wall-clock delta of the current tick.
    wall_dt_ms: f64,
    /// Host time at which the next logic tick becomes due, or `None` before the
    /// first clock notification.
    next_millis: Option<f64>,
}

impl TickRateManager {
    /// Creates a manager at `target_tps` with no completed tick.
    pub fn new(target_tps: f32) -> TickRateManager {
        TickRateManager {
            target_tps,
            ticks: 0,
            last_millis: None,
            wall_dt_ms: 0.0,
            next_millis: None,
        }
    }

    /// Current target rate.
    pub fn target_tps(&self) -> f32 {
        self.target_tps
    }

    /// Changes the target rate.
    ///
    /// The next scheduled tick keeps the date it got at the previous
    /// notification; the new period applies from the following one.
    pub fn set_target_tps(&mut self, target_tps: f32) -> Result<(), TickRateError> {
        if !target_tps.is_finite() || target_tps <= 0.0 {
            return Err(TickRateError::BadRate);
        }
        self.target_tps = target_tps;
        Ok(())
    }

    /// Accounts one host clock notification and reports whether the loop owes a
    /// logic tick now.
    ///
    /// The first notification ticks immediately, so startup does not wait for a
    /// full period. Later ones tick once the target period has elapsed; the
    /// remainder is carried, so the average rate is the target rate even when
    /// the host notifies at another cadence. At most one tick is scheduled per
    /// notification: after a long gap the schedule is rebased on `now` instead
    /// of replaying the missed ticks.
    pub fn due(&mut self, now_millis: u64) -> bool {
        let now = now_millis as f64;
        let period_ms = 1000.0 / f64::from(self.target_tps);
        let Some(next) = self.next_millis else {
            self.next_millis = Some(now + period_ms);
            return true;
        };
        if now + TICK_EPSILON_MS < next {
            return false;
        }
        let carried = next + period_ms;
        self.next_millis = Some(if carried > now {
            carried
        } else {
            now + period_ms
        });
        true
    }

    /// Publishes the time input of one logic tick from the batch of events.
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
            target_tps: self.target_tps,
        }
    }
}

impl Default for TickRateManager {
    /// An unset loop clock at the default target rate.
    fn default() -> TickRateManager {
        TickRateManager::new(DEFAULT_TARGET_TPS)
    }
}

#[cfg(test)]
mod tests {
    use super::{TickRateError, TickRateManager, MAX_WALL_DT_MS};
    use crate::host::HostEvent;

    fn clock_event(now_millis: u64) -> HostEvent {
        HostEvent::Clock { now_millis }
    }

    #[test]
    fn the_first_clock_event_only_establishes_the_reference() {
        let mut clock = TickRateManager::default();
        clock.tick(&[clock_event(1_000)]);
        assert_eq!(clock.info().ticks, 1);
        assert_eq!(clock.info().wall_dt_ms, 0.0);

        clock.tick(&[clock_event(1_040)]);
        assert_eq!(clock.info().ticks, 2);
        assert_eq!(clock.info().wall_dt_ms, 40.0);
    }

    #[test]
    fn the_last_clock_event_of_a_batch_wins() {
        let mut clock = TickRateManager::default();
        clock.tick(&[clock_event(1_000), clock_event(1_010), clock_event(1_025)]);
        assert_eq!(clock.info().wall_dt_ms, 0.0);

        clock.tick(&[clock_event(1_030), clock_event(1_070)]);
        assert_eq!(clock.info().wall_dt_ms, 45.0);
    }

    #[test]
    fn a_long_gap_is_clamped_and_a_backward_clock_reports_zero() {
        let mut clock = TickRateManager::default();
        clock.tick(&[clock_event(10_000)]);
        clock.tick(&[clock_event(10_000 + 4 * MAX_WALL_DT_MS as u64)]);
        assert_eq!(clock.info().wall_dt_ms, MAX_WALL_DT_MS);

        clock.tick(&[clock_event(5)]);
        assert_eq!(clock.info().wall_dt_ms, 0.0);
    }

    #[test]
    fn a_batch_without_a_clock_event_reports_zero_and_still_counts_the_tick() {
        let mut clock = TickRateManager::default();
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

    #[test]
    fn the_first_notification_ticks_and_later_ones_wait_for_the_period() {
        let mut clock = TickRateManager::default();
        assert!(clock.due(1_000));
        clock.tick(&[clock_event(1_000)]);
        assert!(!clock.due(1_050));
        assert!(!clock.due(1_099));
        assert!(clock.due(1_100));
        clock.tick(&[clock_event(1_100)]);

        assert_eq!(clock.info().ticks, 2);
        assert_eq!(clock.info().wall_dt_ms, 100.0);
    }

    #[test]
    fn the_remainder_is_carried_so_the_average_rate_is_the_target() {
        // A host notifying every 16 ms at 10 tps still produces ten ticks in one
        // second, because the leftover of each period is not dropped.
        let mut clock = TickRateManager::default();
        let mut ticks = 0;
        for step in 0..=62u64 {
            let now = step * 16;
            if clock.due(now) {
                clock.tick(&[clock_event(now)]);
                ticks += 1;
            }
        }
        assert_eq!(ticks, 10);
    }

    #[test]
    fn a_long_gap_schedules_one_tick_and_does_not_catch_up() {
        let mut clock = TickRateManager::default();
        assert!(clock.due(0));
        clock.tick(&[clock_event(0)]);
        assert!(clock.due(15_000), "the loop resumed and owes one tick");
        clock.tick(&[clock_event(15_000)]);
        assert!(!clock.due(15_001), "the missed ticks are not replayed");
        assert!(clock.due(15_100), "the following tick waits a full period");
    }

    #[test]
    fn a_backward_clock_schedules_no_tick() {
        let mut clock = TickRateManager::default();
        assert!(clock.due(1_000));
        clock.tick(&[clock_event(1_000)]);
        assert!(!clock.due(500));
    }

    #[test]
    fn a_fractional_period_is_carried_to_the_next_notification() {
        // 3 tps is a 333.33 ms period; 100 ms notifications tick at the first
        // notification at or after each due date.
        let mut clock = TickRateManager::new(3.0);
        assert!(clock.due(0));
        clock.tick(&[clock_event(0)]);
        assert!(!clock.due(100));
        assert!(!clock.due(200));
        assert!(!clock.due(300));
        assert!(clock.due(400));
        clock.tick(&[clock_event(400)]);
        assert!(!clock.due(500));
        assert!(!clock.due(600));
        assert!(clock.due(700));
        clock.tick(&[clock_event(700)]);
        assert!(!clock.due(800));
        assert!(clock.due(1_000));
    }

    #[test]
    fn a_target_rate_change_applies_from_the_next_schedule() {
        let mut clock = TickRateManager::default();
        assert!(clock.due(0));
        clock.tick(&[clock_event(0)]);

        clock.set_target_tps(20.0).expect("20 tps is valid");
        assert!(!clock.due(50), "the pending due date keeps the old period");
        assert!(clock.due(100));
        clock.tick(&[clock_event(100)]);
        assert!(!clock.due(140));
        assert!(clock.due(150), "the new period applies from here on");
    }
}
