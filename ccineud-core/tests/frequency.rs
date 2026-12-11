#![allow(clippy::needless_range_loop)]
//! Reference-frequency and phase behaviour.
//!
//! These tests follow `doc/ccineud-core.md` §「时间、步长与事件」 and the
//! frequency invariants: the reference frequency is the weighted average of the
//! per-element reports, only the AC blocks are refactorised, `phi` is advanced
//! by the step's old `omega`, and an update lands exactly on a step boundary.

mod common;

use ccineud_core::config::{Config, InitTarget, InitialPlan, InitialValue, Segment};
use ccineud_core::diag::WarningKind;
use ccineud_core::model::{Element, ElementData, Generator, Netlist};
use ccineud_core::world::Circuit;
use ccineud_util::id::Id;
use common::{
    advance_for, assert_close, assert_finite, config_at, generator_columns, loaded, step,
    CircuitBuilder, OMEGA_50,
};

fn omega_plan(generator: Id<Element>, omega: f64) -> InitialPlan {
    InitialPlan {
        channels: [false, false],
        values: vec![InitialValue {
            channel: None,
            target: InitTarget::Element(generator),
            segment: Segment::InterfaceUnknown,
            index: 1,
            value: omega,
        }],
    }
}

/// One generator directly on a resistive bus.
fn generator_circuit(omega: f64) -> (CircuitBuilder, Id<Element>) {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let bus = circuit.node();
    let generator = circuit.element(ElementData::generator(Generator::new(
        1, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, omega,
    )));
    circuit.connect(generator, 0, bus);
    circuit.connect(generator, 1, g);
    circuit.resistor(1.0, bus, g);
    (circuit, generator)
}

#[test]
fn steady_generator_keeps_the_reference_frequency() {
    let omega = OMEGA_50;
    let (circuit, generator) = generator_circuit(omega);
    let mut config = config_at(1e-3, omega);
    config.omega_update_interval = 0.01;
    config.init = omega_plan(generator, omega);
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 1e-3, 0.05);
    let state = world.state();
    assert!(state.omega > 0.0 && state.omega.is_finite());
    let (_, rotor_omega, omega_e, _, _) = generator_columns(&mut world, generator);
    assert_close(rotor_omega, omega, 1e-5, "rotor speed");
    assert_close(omega_e, omega, 1e-5, "electrical speed");
    assert_close(state.omega, omega_e, 1e-5, "reference frequency");
    assert_eq!(state.frequencies.len(), 1);
    let sample = state.frequencies[0];
    assert_eq!(sample.element, generator);
    assert_eq!(sample.weight, 1.0);
    assert_close(sample.frequency, omega_e, 1e-5, "reported frequency");
    // No saturation warnings for a zero-power machine.
    assert!(!world
        .state_ref()
        .warnings
        .iter()
        .any(|warning| warning.kind == WarningKind::LimitSaturated));
}

/// A machine starting from standstill: the reference frequency must follow the
/// measured stator frequency, which rises with the rotor.
///
/// The rated frequency is deliberately close to the machine's no-load speed so
/// that the per-step envelope derivative is not dominated by the frame
/// rotation: the estimator assumes a slowly varying envelope.
#[test]
fn generator_startup_moves_the_reference_frequency() {
    let rated = 5.0;
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let bus = circuit.node();
    let generator = circuit.element(ElementData::generator(Generator::new(
        1, 1.0, 1, 0.1, 0.0, 0.0, 10.0, 10.0, rated,
    )));
    circuit.connect(generator, 0, bus);
    circuit.connect(generator, 1, g);
    circuit.resistor(1.0, bus, g);

    let mut config = config_at(1e-4, rated);
    config.omega_update_interval = 0.01;
    let mut world = loaded(circuit.netlist, config);

    let mut previous_rotor = 0.0;
    let mut saw_rise = false;
    for _ in 0..6000 {
        step(&mut world, 1e-4);
        let (_, rotor_omega, _, _, _) = generator_columns(&mut world, generator);
        assert!(rotor_omega.is_finite());
        assert!(
            rotor_omega + 1e-9 >= previous_rotor,
            "rotor speed decreased"
        );
        if rotor_omega > previous_rotor + 1e-6 {
            saw_rise = true;
        }
        previous_rotor = rotor_omega;
        let state = world.state();
        if let Some(sample) = state.frequencies.first().copied() {
            if rotor_omega > 1.0 {
                assert_close(sample.frequency, rotor_omega, 1e-1, "startup report");
            }
        }
        assert!(state.omega.is_finite());
    }
    assert!(saw_rise, "the machine never accelerated");
    let (_, rotor_omega, _, _, _) = generator_columns(&mut world, generator);
    let state = world.state();
    assert!(
        rotor_omega > 3.0,
        "rotor should have reached a useful speed: {rotor_omega}"
    );
    assert_close(
        state.omega,
        rotor_omega,
        2e-2,
        "settled reference frequency",
    );
    assert!(
        state.omega <= rated * 1.1,
        "reference frequency {} should stay near the machine speed {rotor_omega}",
        state.omega
    );
    assert_finite(&mut world, "startup");
}

/// Two islands at different speeds: the reference frequency is their average.
#[test]
fn two_generators_average_their_frequencies() {
    let rated = OMEGA_50;
    let mut circuit = CircuitBuilder::new();
    let list = [(200.0, 1.0), (100.0, 1.0)];
    let mut generators = Vec::new();
    for (speed, weight) in list {
        let g = circuit.ground();
        let bus = circuit.node();
        let generator = circuit.element(ElementData::generator(
            Generator::new(1, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, speed).with_freq_weight(weight),
        ));
        circuit.connect(generator, 0, bus);
        circuit.connect(generator, 1, g);
        circuit.resistor(10.0, bus, g);
        generators.push((generator, speed));
    }
    let mut config = config_at(1e-3, rated);
    config.omega_update_interval = 0.01;
    config.init = InitialPlan {
        channels: [false, false],
        values: generators
            .iter()
            .map(|(generator, speed)| InitialValue {
                channel: None,
                target: InitTarget::Element(*generator),
                segment: Segment::InterfaceUnknown,
                index: 1,
                value: *speed,
            })
            .collect(),
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 1e-3, 0.05);

    let state = world.state();
    assert_eq!(state.frequencies.len(), 2);
    // Each report is the machine's own speed, not a blend: map the sample back
    // to its generator and compare with the injected initial speed.
    for (generator, speed) in &generators {
        let sample = state
            .frequencies
            .iter()
            .find(|sample| sample.element == *generator)
            .expect("one report per machine");
        assert_close(sample.frequency, *speed, 2e-2, "per-machine frequency");
        assert_close(sample.weight, 1.0, 1e-12, "per-machine weight");
    }
    let average = state
        .frequencies
        .iter()
        .map(|sample| sample.frequency * sample.weight)
        .sum::<f64>()
        / state
            .frequencies
            .iter()
            .map(|sample| sample.weight)
            .sum::<f64>();
    assert_close(average, 150.0, 2e-2, "average of the two reports");
    assert_close(state.omega, 150.0, 2e-2, "reference frequency");
}

/// The `freq_weight` parameter is exposed and used by the average.
#[test]
fn frequency_weights_shift_the_average() {
    let rated = OMEGA_50;
    let mut circuit = CircuitBuilder::new();
    let specs = [(200.0, 2.0), (100.0, 1.0)];
    let mut generators = Vec::new();
    for (speed, weight) in specs {
        let g = circuit.ground();
        let bus = circuit.node();
        let generator = circuit.element(ElementData::generator(
            Generator::new(1, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, speed).with_freq_weight(weight),
        ));
        circuit.connect(generator, 0, bus);
        circuit.connect(generator, 1, g);
        circuit.resistor(10.0, bus, g);
        generators.push((generator, speed, weight));
    }
    let mut config = config_at(1e-3, rated);
    config.omega_update_interval = 0.01;
    config.init = InitialPlan {
        channels: [false, false],
        values: generators
            .iter()
            .map(|(generator, speed, _)| InitialValue {
                channel: None,
                target: InitTarget::Element(*generator),
                segment: Segment::InterfaceUnknown,
                index: 1,
                value: *speed,
            })
            .collect(),
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 1e-3, 0.05);
    let state = world.state();
    assert_eq!(state.frequencies.len(), 2);
    assert!(state.frequencies.iter().any(|sample| sample.weight == 2.0));
    // (2*200 + 1*100) / 3
    assert_close(state.omega, 500.0 / 3.0, 2e-2, "weighted average");
}

/// A machine at standstill has a zero envelope: there is nothing to measure, so
/// the reference frequency stays where it was and a warning is emitted.
#[test]
fn zero_envelope_is_skipped_with_a_warning() {
    let rated = OMEGA_50;
    let (circuit, generator) = generator_circuit(rated);
    let mut config = config_at(1e-3, rated);
    config.omega_update_interval = 0.01;
    config.init = omega_plan(generator, 0.0);
    let mut world = loaded(circuit.netlist, config);
    let report = advance_for(&mut world, 1e-3, 0.03);
    assert_eq!(world.state().omega, rated);
    assert!(report
        .warnings
        .iter()
        .any(|warning| warning.kind == WarningKind::FrequencyUpdateSkipped));
    assert_finite(&mut world, "standstill");
}

/// Without any reporting element the frequency never changes.
#[test]
fn no_reports_leave_omega_bit_identical() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let a = circuit.node();
    circuit.voltage_source_dc(1.0, a, g);
    circuit.resistor(2.0, a, g);
    let config = Config {
        omega_update_interval: 0.01,
        ..config_at(1e-3, OMEGA_50)
    };
    let mut world = loaded(circuit.netlist, config);
    let before = world.state().omega;
    let report = advance_for(&mut world, 1e-3, 0.05);
    assert_eq!(world.state().omega.to_bits(), before.to_bits());
    assert!(report
        .warnings
        .iter()
        .any(|warning| warning.kind == WarningKind::FrequencyUpdateSkipped));
}

/// `phi` is advanced by the step's *old* `omega`, including across updates.
#[test]
fn phi_accumulates_with_the_step_start_omega() {
    let omega = OMEGA_50;
    let (circuit, generator) = generator_circuit(omega);
    let mut config = config_at(1e-3, omega);
    config.omega_update_interval = 0.01;
    config.init = omega_plan(generator, omega);
    let mut world = loaded(circuit.netlist, config);
    for _ in 0..40 {
        let before = world.state();
        step(&mut world, 1e-3);
        let after = world.state();
        let dt = 1e-3;
        assert!((after.dt - dt).abs() < 1e-12);
        // A due update runs at the top of the step, before the integration, so
        // the increment uses the omega in effect for the step (`after.omega`).
        let expected = before.phi + after.omega * dt;
        assert!(
            (after.phi - expected).abs() < 1e-9,
            "phi {} vs expected {} (dt {dt}, omega {})",
            after.phi,
            expected,
            after.omega
        );
    }
}

/// `reset` returns to the rated frequency and a replay matches a fresh world.
#[test]
fn reset_and_replay_restore_the_reference_frequency() {
    let rated = OMEGA_50;
    let (circuit, generator) = generator_circuit(150.0);
    let mut config = config_at(1e-3, rated);
    config.omega_update_interval = 0.01;
    config.init = omega_plan(generator, 150.0);
    let mut world = loaded(circuit.netlist.clone(), config.clone());
    advance_for(&mut world, 1e-3, 0.05);
    assert!((world.state().omega - rated).abs() > 1.0);
    world.reset().expect("reset");
    assert_eq!(world.state().omega, rated);
    assert_eq!(world.state().phi, 0.0);

    let mut fresh = world_from(circuit.netlist, config);
    advance_for(&mut world, 1e-3, 0.05);
    advance_for(&mut fresh, 1e-3, 0.05);
    assert_eq!(world.state().omega.to_bits(), fresh.state().omega.to_bits());
    assert_eq!(world.state().phi.to_bits(), fresh.state().phi.to_bits());
    assert_eq!(world.state_ref().x_ac, fresh.state_ref().x_ac);
}

fn world_from(netlist: Netlist, config: Config) -> Circuit {
    let mut world = Circuit::new(config);
    world.load(netlist).expect("loads");
    world
}

/// An open phase zero hides the reported measurement; the update is skipped.
///
/// Phase zero is still connected to its own (load-free) bus and to the neutral,
/// so the machine keeps one island; only its stator current is zero.
#[test]
fn open_reported_phase_skips_the_update() {
    let rated = OMEGA_50;
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let bus0 = circuit.node();
    let bus1 = circuit.node();
    let bus2 = circuit.node();
    let generator = circuit.element(ElementData::generator(Generator::new(
        3, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, 200.0,
    )));
    // Phase 0 drives an open bus; phases 1 and 2 drive loads.
    circuit.connect(generator, 0, bus0);
    circuit.connect(generator, 1, g);
    circuit.connect(generator, 2, bus1);
    circuit.connect(generator, 3, g);
    circuit.connect(generator, 4, bus2);
    circuit.connect(generator, 5, g);
    circuit.resistor(10.0, bus1, g);
    circuit.resistor(10.0, bus2, g);

    let mut config = config_at(1e-3, rated);
    config.omega_update_interval = 0.01;
    config.init = omega_plan(generator, 200.0);
    let mut world = loaded(circuit.netlist, config);
    let report = advance_for(&mut world, 1e-3, 0.03);
    assert_eq!(world.state().omega, rated);
    assert!(report
        .warnings
        .iter()
        .any(|warning| warning.kind == WarningKind::FrequencyUpdateSkipped));
    assert_finite(&mut world, "open phase");
}

/// An update interval shorter than one step still behaves: the first report has
/// no phase history, so it returns the pre-update reference frequency.
#[test]
fn update_interval_shorter_than_a_step_is_degenerate_but_safe() {
    let rated = OMEGA_50;
    let (circuit, generator) = generator_circuit(200.0);
    let mut config = config_at(0.01, rated);
    config.omega_update_interval = 0.005;
    config.init = omega_plan(generator, 200.0);
    let mut world = loaded(circuit.netlist, config);
    let before = world.state().omega;
    step(&mut world, 0.01);
    let after = world.state().omega;
    assert!(
        (after - before).abs() < 1e-9,
        "a one-step interval must not invent a frequency: {before} -> {after}"
    );
    // After a few steps the phase drift is measurable and the report is good.
    step(&mut world, 0.01);
    step(&mut world, 0.01);
    assert_close(world.state().omega, 200.0, 0.15, "third report");
}
