//! Simulation tests: run state, stepping, frames and phase handling.
//!
//! A document advances `SimState::steps_per_tick` nominal steps per loop tick
//! while running, and one paused `Step` consumes the requested time across as
//! many ticks as it needs. Frames are transient and carry the simulation time
//! plus one terminal-major column per element and line; the mirrored run state
//! travels as `DocumentDelta::Sim`. Simulation progress never marks a document
//! dirty.

mod harness;

/// SIM-1: a new document is paused and produces a first frame.
///
/// The introduction carries `SimState` at phase `Paused`, time `0`,
/// `start_time_of_day = 6:00` and the default `steps_per_tick`; the first
/// document tick produces one frame at time `0`. Every element contributes one
/// column per external port of its definition and every line one two-terminal
/// column, each terminal carrying six finite values.
#[test]
fn a_new_document_is_paused_and_produces_a_first_frame() {
    todo!()
}

/// SIM-2: `Run` advances exactly one tick worth of steps per loop tick.
///
/// With the default target rate of 10 tps and ten steps per tick, a running
/// document advances `1 / target_tps` seconds per iteration: after `n` clock
/// iterations `sim.time` is `n / 10` and exactly one frame per iteration was
/// received, with `frame.time` equal to the mirrored simulation time and
/// non-decreasing between frames.
#[test]
fn run_advances_steps_per_tick_per_tick() {
    todo!()
}

/// SIM-3: a tick without a clock event advances no simulation time.
///
/// A running document steps only from a `HostEvent::Clock`: an iteration that
/// carries a message (or nothing at all) produces no frame and no `Sim` delta,
/// and the mirrored time is unchanged.
#[test]
fn a_tick_without_a_clock_event_does_not_advance() {
    todo!()
}

/// SIM-4: `Pause` stops the document and keeps its state.
///
/// After `Pause` the mirrored phase is `Paused` with the time reached so far;
/// later clock iterations send nothing, and a later `Run` resumes from that
/// time instead of from a recomputed wall-clock value.
#[test]
fn pause_stops_the_document_and_keeps_the_state() {
    todo!()
}

/// SIM-5: `Step` advances a paused document by the requested time.
///
/// `Step { seconds: 0.5 }` is accepted while paused; the nominal step size is
/// `1 / (target_tps * steps_per_tick) = 0.01 s`, so five iterations of ten steps
/// consume exactly the requested time and produce five frames. A request for a
/// time that is not a whole number of steps leaves the remainder pending for the
/// following iteration; the mirrored `sim.time` reaches the requested value.
#[test]
fn step_advances_a_paused_document_by_the_requested_time() {
    todo!()
}

/// SIM-6: `CancelStep` discards the unspent paused-step time.
///
/// After `Step { seconds: 1.0 }` and one iteration, `CancelStep` is applied and
/// the remaining pending time is dropped: later iterations stop at the accepted
/// amount, and no further frames are produced until another command arrives.
#[test]
fn cancel_step_discards_the_unconsumed_time() {
    todo!()
}

/// SIM-7: simulation commands are rejected in the wrong phase or with bad
/// parameters.
///
/// `Step` while running, `Run` while running, `Pause` while paused, and `Step`
/// with `0`, a negative value, `NaN` or infinity are each rejected with the
/// stable bad-parameter code; the mirrored state and the frames are unchanged by
/// the rejected command.
#[test]
fn simulation_commands_are_rejected_in_the_wrong_phase() {
    todo!()
}

/// SIM-8: the start time of day is validated, mirrored and can be queried.
///
/// `SetStartTime { seconds }` is accepted in `[0, 86400)` and echoed as a `Sim`
/// delta; a value outside that range is rejected and leaves the state untouched.
/// The time of day wraps around midnight as `sim.time` grows, so a start at
/// 23:30 plus two hours reports 01:30.
#[test]
fn start_time_of_day_is_validated_and_mirrored() {
    todo!()
}

/// SIM-9: simulation progress does not mark the document dirty.
///
/// After the edit that sets `dirty` is saved, `Run`, `Pause`, `Step`,
/// `CancelStep` and `SetStartTime` produce `Sim` deltas but no `Meta` with
/// `dirty = true`; only an edit does.
#[test]
fn simulation_progress_does_not_mark_the_document_dirty() {
    todo!()
}

/// SIM-10: every ready session receives the same frames.
///
/// Two ready sessions watching the same running document receive the same
/// sequence of `Frame` values for the same iterations, and the broadcast order
/// follows ascending connection ids. This is the delivery guarantee the render
/// replica depends on.
#[test]
fn two_ready_sessions_receive_the_same_frames() {
    todo!()
}
