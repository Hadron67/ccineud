#![allow(clippy::needless_range_loop)]
//! Reference-frequency and phase behaviour.
//!
//! The reference frequency is the weighted average of the per-element reports;
//! only the AC blocks are refactorised, `phi` advances by the step-start
//! `omega`, and an update lands after the step that reaches the countdown, not
//! in the middle of it. The tests here fix that semantics:
//!
//! * a steady machine does not drift; two machines at different speeds give the
//!   equal-weight average; `freq_weight` changes that average; no reports leave
//!   `omega` bit-identical;
//! * a machine starting from standstill follows $p\Omega$; a stopped machine
//!   reports its zero speed and an open phase does not hide the report;
//! * an update only rebuilds the AC blocks; $\phi$ uses the step-start $\omega$;
//!   `reset` restores the rated frequency and a replay is bit-identical;
//! * an update interval shorter than one step reports the current speed on the
//!   first step;
//! * a three-phase generator-transformer-load chain keeps the reference on the
//!   rotor speed instead of drifting or going negative.
//!
//! See [`ccineud_core::run`] for the state/initialization contract and
//! [`ccineud_core::world::advance`] for the countdown.

mod common;

use ccineud_core::config::{Config, InitTarget, InitialPlan, InitialValue, Segment};
use ccineud_core::linalg::Mat;
use ccineud_core::model::{Element, ElementData, Generator, Netlist};
use ccineud_core::world::Circuit;
use ccineud_util::id::Id;
use common::{
    advance_for, assert_close, assert_finite, config_at, generator_columns, loaded, step,
    CircuitBuilder, OMEGA_50, TAU,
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
}

/// A machine starting from standstill: the reference frequency follows its
/// electrical speed, which rises with the rotor.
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
        assert!(world.state().omega.is_finite());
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
    assert_close(state.omega, 150.0, 2e-2, "average of the two reports");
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
    // (2*200 + 1*100) / 3
    assert_close(world.state().omega, 500.0 / 3.0, 2e-2, "weighted average");
}

/// A machine at standstill reports its zero speed; the reference follows it.
#[test]
fn standstill_machine_reports_zero_speed() {
    let rated = OMEGA_50;
    let (circuit, generator) = generator_circuit(rated);
    let mut config = config_at(1e-3, rated);
    config.omega_update_interval = 0.01;
    config.init = omega_plan(generator, 0.0);
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 1e-3, 0.03);
    assert_eq!(world.state().omega, 0.0);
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
    advance_for(&mut world, 1e-3, 0.05);
    assert_eq!(world.state().omega.to_bits(), before.to_bits());
}

/// $\phi$ is advanced by the step's *old* $\omega$, including across updates.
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
        // The frequency update runs after the step, so the phase increment uses
        // the omega in effect when the step started (`before.omega`).
        let expected = before.phi + before.omega * dt;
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

/// The frequency report does not depend on the stator current.
///
/// Phase zero is connected to an open bus, so its stator current is zero while
/// the rotor still turns; the reference frequency must still follow the rotor.
#[test]
fn open_phase_does_not_hide_the_report() {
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
    advance_for(&mut world, 1e-3, 0.03);
    assert_close(world.state().omega, 200.0, 1e-3, "open-phase report");
    assert_finite(&mut world, "open phase");
}

/// An update interval shorter than one step reports the current speed on the
/// first step; the report needs no history.
#[test]
fn update_interval_shorter_than_a_step_reports_the_current_speed() {
    let rated = OMEGA_50;
    let (circuit, generator) = generator_circuit(200.0);
    let mut config = config_at(0.01, rated);
    config.omega_update_interval = 0.005;
    config.init = omega_plan(generator, 200.0);
    let mut world = loaded(circuit.netlist, config);
    step(&mut world, 0.01);
    assert_close(world.state().omega, 200.0, 1e-3, "first report");
    assert_finite(&mut world, "short interval");
}

/// A three-phase generator feeding a Dyn11 transformer and three loads must
/// keep the reference frequency on the generator's electrical speed.
///
/// The transformer and the loads (48 Ω ∥ 0.1 F) make the stator current a mix
/// of modes, and the machine starts from rest with a 50 Hz reference. The
/// reference must follow the rotor without drifting or going negative.
#[test]
fn three_phase_transformer_chain_tracks_the_rotor_frequency() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let neutral = circuit.node();
    let generator = circuit.element(ElementData::generator(Generator::new(
        3, 1.0, 2, 1.0, 0.44, 0.56, 7.42, 0.0, 50.8,
    )));
    let mut primary = [neutral; 3];
    for k in 0..3u32 {
        let bus = circuit.node();
        primary[k as usize] = bus;
        circuit.connect(generator, 2 * k, bus);
        circuit.connect(generator, 2 * k + 1, neutral);
    }
    circuit.resistor(0.0, neutral, g);

    let ratio = 10.0f64;
    let leakage = 0.05;
    let referred = ratio * 3.0f64.sqrt();
    let primary_l0 = referred * referred * (1.0 + leakage);
    let secondary_l0 = 1.0 + leakage;
    let rows = [
        [primary_l0, 0.0, 0.0, referred, 0.0, 0.0],
        [0.0, primary_l0, 0.0, 0.0, referred, 0.0],
        [0.0, 0.0, primary_l0, 0.0, 0.0, referred],
        [referred, 0.0, 0.0, secondary_l0, 0.0, 0.0],
        [0.0, referred, 0.0, 0.0, secondary_l0, 0.0],
        [0.0, 0.0, referred, 0.0, 0.0, secondary_l0],
    ];
    let l0 =
        Mat::from_rows(&[&rows[0], &rows[1], &rows[2], &rows[3], &rows[4], &rows[5]]).expect("6x6");
    let transformer = circuit.element(ElementData::mutual_network(vec![0.0; 6], 1.0, l0));
    let secondary_neutral = circuit.node();
    let secondary = [circuit.node(), circuit.node(), circuit.node()];
    let pairs = [
        (primary[0], primary[1]),
        (primary[1], primary[2]),
        (primary[2], primary[0]),
        (secondary[0], secondary_neutral),
        (secondary[1], secondary_neutral),
        (secondary[2], secondary_neutral),
    ];
    for (port, (a, b)) in pairs.into_iter().enumerate() {
        circuit.connect(transformer, 2 * port as u32, a);
        circuit.connect(transformer, 2 * port as u32 + 1, b);
    }

    let load_neutral = circuit.node();
    for bus in secondary {
        circuit.resistor(48.0, bus, load_neutral);
        circuit.capacitor(0.1, bus, load_neutral);
    }

    let mut config = config_at(0.01, OMEGA_50);
    config.omega_update_interval = 0.1;
    let mut world = loaded(circuit.netlist, config);
    for _ in 0..500 {
        step(&mut world, 0.01);
        let omega = world.state().omega;
        assert!(omega.is_finite());
        assert!(
            omega >= 0.0,
            "reference frequency {omega} rad/s became negative"
        );
    }
    let (_, _, omega_e, _, _) = generator_columns(&mut world, generator);
    assert!(
        TAU * 8.8 < omega_e && omega_e < TAU * 9.2,
        "electrical speed {omega_e}"
    );
    assert_close(
        world.state().omega,
        omega_e,
        0.01,
        "reference follows the rotor",
    );
}
