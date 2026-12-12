#![allow(clippy::needless_range_loop)]
//! Realistic circuits: the chains a game builds out of the primitives.
//!
//! * a single-phase transmission chain (generator core -> stator `R`/`X` ->
//!   step-up transformer -> pi line -> step-down transformer -> load), compared
//!   node by node with the dense phasor reference, with generator `P_e` matching
//!   the load plus stator/line/transformer copper loss and `omega` settling at
//!   the machine frequency;
//! * an LCC inverter fed by a stiff DC source with internal resistance through
//!   reversed-polarity DC terminals, checking `gamma`, the DC current and the
//!   AC power balance $P_{\text{ac}} = -U_d I_d - P_{\text{loss}}$;
//! * splitting a tie line: the structural rebuild separates two islands, each
//!   with its own reference and machine; both stay finite and near the rated
//!   frequency.

mod common;

use ccineud_core::config::{InitTarget, InitialPlan, InitialValue, Segment};
use ccineud_core::field::Complex64;
use ccineud_core::model::{ElementData, Generator, Lcc};
use common::{
    advance_for, assert_close, assert_complex_close, assert_finite, branch_ac, config_at,
    generator_columns, lcc_columns, loaded, node_ac, CircuitBuilder, Phasor, OMEGA_50,
};

/// Single-phase transmission chain:
/// generator core -> stator R/X -> step-up transformer -> π line -> step-down
/// transformer -> load.
#[test]
fn single_phase_transformer_line_chain_matches_a_phasor_reference() {
    let omega = OMEGA_50;
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let internal = circuit.node();
    let mid = circuit.node();
    let bus1 = circuit.node();
    let bus2 = circuit.node();
    let bus3 = circuit.node();
    let bus4 = circuit.node();

    let generator = circuit.element(ElementData::generator(Generator::new(
        1, 1.0, 1, 1.0e6, 0.0, 0.0, 0.0, 0.0, omega,
    )));
    circuit.connect(generator, 0, internal);
    circuit.connect(generator, 1, g);
    // Stator resistance and transient reactance in series.
    circuit.resistor(0.5, internal, mid);
    circuit.inductor(0.0, 0.01, mid, bus1);
    // Step-up transformer (10:1).
    let step_up = circuit.transformer(1.0, 10.0, 1.0e-2, 1.0e-5, 0.01, 0.01, (bus1, g), (bus2, g));
    // Pi line: series RL plus shunt capacitors.
    let line = circuit.inductor(1.0, 0.02, bus2, bus3);
    circuit.capacitor(1.0e-6, bus2, g);
    circuit.capacitor(1.0e-6, bus3, g);
    // Step-down transformer (10:1).
    let step_down =
        circuit.transformer(10.0, 1.0, 1.0e-2, 1.0e-5, 0.01, 0.01, (bus3, g), (bus4, g));
    let load = circuit.resistor(10.0, bus4, g);

    let mut config = config_at(2e-4, omega);
    config.omega_update_interval = 0.05;
    config.init = InitialPlan {
        channels: [false, false],
        values: vec![InitialValue {
            channel: None,
            target: InitTarget::Element(generator),
            segment: Segment::InterfaceUnknown,
            index: 1,
            value: omega,
        }],
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 2e-4, 0.5);
    assert_finite(&mut world, "chain");

    // Steady state should be close to the dense phasor solution of the same
    // (linear) network, driven by the generator EMF at the sampled instant.
    let (delta, rotor, _, p_e, _q_e) = generator_columns(&mut world, generator);
    let emf = Complex64::from_polar(rotor * 1.0, delta);
    let state = world.state();
    assert_close(rotor, omega, 5e-3, "rotor speed");
    assert_close(state.omega, omega, 5e-3, "reference frequency");

    let l0_up = matrices(&[
        &[1.0e-2 + 1.0e-5, 1.0e-2 * 10.0],
        &[1.0e-2 * 10.0, 1.0e-2 * 100.0 + 1.0e-5],
    ]);
    let l0_down = matrices(&[
        &[1.0e-2 * 100.0 + 1.0e-5, 1.0e-2 * 10.0],
        &[1.0e-2 * 10.0, 1.0e-2 + 1.0e-5],
    ]);
    let mut reference = Phasor::new(7, g.index() as usize);
    reference.voltage_source(internal.index() as usize, g.index() as usize, emf);
    reference.resistor(internal.index() as usize, mid.index() as usize, 0.5);
    reference.inductor(
        mid.index() as usize,
        bus1.index() as usize,
        0.0,
        0.01,
        omega,
    );
    reference.mutual(
        &[
            (bus1.index() as usize, g.index() as usize),
            (bus2.index() as usize, g.index() as usize),
        ],
        &[0.01, 0.01],
        1.0,
        &l0_up,
        omega,
    );
    reference.inductor(
        bus2.index() as usize,
        bus3.index() as usize,
        1.0,
        0.02,
        omega,
    );
    reference.capacitor(bus2.index() as usize, g.index() as usize, 1.0e-6, omega);
    reference.capacitor(bus3.index() as usize, g.index() as usize, 1.0e-6, omega);
    reference.mutual(
        &[
            (bus3.index() as usize, g.index() as usize),
            (bus4.index() as usize, g.index() as usize),
        ],
        &[0.01, 0.01],
        1.0,
        &l0_down,
        omega,
    );
    reference.resistor(bus4.index() as usize, g.index() as usize, 10.0);
    let solution = reference.solve();

    for (node, label) in [
        (internal, "internal emf"),
        (mid, "stator midpoint"),
        (bus1, "stator bus"),
        (bus2, "line sending end"),
        (bus3, "line receiving end"),
        (bus4, "load bus"),
    ] {
        assert_complex_close(
            node_ac(&mut world, node),
            solution[node.index() as usize],
            2e-2,
            label,
        );
    }

    // Energy: the machine output equals the load power plus the copper losses
    // of the stator, the line and the two transformer windings.
    let load_voltage = node_ac(&mut world, bus4);
    let load_power = 0.5 * load_voltage.norm_sqr() / 10.0;
    let stator_current = branch_ac(&mut world, generator, 0);
    let line_current = branch_ac(&mut world, line, 0);
    let up_primary = branch_ac(&mut world, step_up, 0);
    let up_secondary = branch_ac(&mut world, step_up, 1);
    let down_primary = branch_ac(&mut world, step_down, 0);
    let down_secondary = branch_ac(&mut world, step_down, 1);
    let copper = 0.5
        * (0.5 * stator_current.norm_sqr()
            + 1.0 * line_current.norm_sqr()
            + 0.01 * (up_primary.norm_sqr() + up_secondary.norm_sqr())
            + 0.01 * (down_primary.norm_sqr() + down_secondary.norm_sqr()));
    assert!(
        p_e > 0.0,
        "the generator should deliver active power: {p_e} W"
    );
    assert_close(p_e, load_power + copper, 0.1, "generator power balance");
    let _ = (load,);
}

/// An LCC inverter fed by a stiff DC source (with its internal resistance):
/// it absorbs DC power and delivers it to the AC grid.
#[test]
fn lcc_inverter_feeds_the_ac_grid_from_a_dc_source() {
    let omega = OMEGA_50;
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let ac_bus = circuit.node();
    let dc_bus = circuit.node();
    let source_bus = circuit.node();

    let grid = circuit.voltage_source_ac(1000.0, ac_bus, g);
    let inverter = circuit.element(ElementData::lcc(Lcc {
        n: 1,
        n_bridges: 1,
        alpha_min: 0.1,
        alpha_max: 1.5,
        i_max: 1.0e3,
        p_loss: 0.0,
        gamma_ref: 0.98,
        i_d_ref: 1.0,
        k_r: 20.0,
        beta_r: 0.1,
        k_aw: 1.0,
        inverter: true,
    }));
    circuit.connect(inverter, 0, ac_bus);
    circuit.connect(inverter, 1, g);
    // The inverter reports `Ud = -Ud0 cos(gamma)`, so the line side is its
    // negative terminal.
    circuit.connect(inverter, 2, g);
    circuit.connect(inverter, 3, dc_bus);

    // A 600 V DC source with 10 ohm internal resistance (the "stiff" end).
    circuit.voltage_source_dc(600.0, source_bus, g);
    circuit.resistor(10.0, source_bus, dc_bus);

    let mut world = loaded(circuit.netlist, config_at(2e-4, omega));
    advance_for(&mut world, 2e-4, 1.0);
    assert_finite(&mut world, "lcc inverter");

    let (alpha, gamma, u_d, i_d, p_ac, q_ac) = lcc_columns(&mut world, inverter);
    assert_close(gamma, 0.98, 1e-9, "extinction angle");
    // Constant-extinction-angle control degenerates to an algebraic firing
    // angle: `alpha = pi - gamma`, with `Ud = -Ud0 cos(gamma)`.
    assert_close(
        alpha,
        std::f64::consts::PI - gamma,
        1e-12,
        "firing angle from the extinction angle",
    );
    assert!(alpha > 0.0 && alpha < std::f64::consts::PI);
    assert!(i_d > 0.1, "the inverter draws DC current: {i_d}");
    assert!(p_ac > 0.0, "the inverter delivers AC power: {p_ac}");
    // The line-side bus voltage is `-Ud` because the inverter's positive DC
    // terminal is grounded; the source's internal resistance drops the rest.
    let dc_bus_voltage = -u_d;
    let expected_current = (600.0 - dc_bus_voltage) / 10.0;
    assert_close(i_d, expected_current, 5e-2, "dc source current");
    // `-Ud * Id` is the DC-side power; it enters the AC side as `P_ac`.
    assert_close(-u_d * i_d, p_ac, 5e-2, "inverter power balance");
    // Independent AC check: the grid source is the only other AC branch, so
    // the converter's injected complex power is `U_bus * conj(I_source)/2`.
    let bus_voltage = node_ac(&mut world, ac_bus);
    let source_current = branch_ac(&mut world, grid, 0);
    let s_injected = (bus_voltage * source_current.conj()).scale(0.5);
    assert_close(p_ac, s_injected.re, 5e-2, "inverter active power from AC");
    assert_close(q_ac, s_injected.im, 5e-2, "inverter reactive power from AC");
    // A converter absorbs reactive power in both directions, so the inverter's
    // `Q_ac` is negative even though `Ud * Id < 0`.
    let expected_reactive = -(u_d * i_d).abs() * gamma.tan();
    assert_close(q_ac, expected_reactive, 5e-6, "Q_ac = -|Ud Id| tan(gamma)");
    assert!(q_ac < 0.0, "the inverter absorbs reactive power: {q_ac}");
}

/// Splitting a tie line forms two islands; both keep a reference and stay
/// finite.
#[test]
fn opening_a_tie_line_splits_the_islands() {
    let rated = OMEGA_50;
    let mut circuit = CircuitBuilder::new();
    let g1 = circuit.ground();
    let g2 = circuit.ground();
    let bus1 = circuit.node();
    let bus2 = circuit.node();

    let mut generators = Vec::new();
    for (g, bus) in [(g1, bus1), (g2, bus2)] {
        let generator = circuit.element(ElementData::generator(Generator::new(
            1, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, rated,
        )));
        circuit.connect(generator, 0, bus);
        circuit.connect(generator, 1, g);
        circuit.resistor(10.0, bus, g);
        generators.push(generator);
    }
    let tie = circuit.resistor(1.0, bus1, bus2);

    let mut config = config_at(1e-4, rated);
    config.omega_update_interval = 0.01;
    config.init = InitialPlan {
        channels: [false, false],
        values: generators
            .iter()
            .map(|generator| InitialValue {
                channel: None,
                target: InitTarget::Element(*generator),
                segment: Segment::InterfaceUnknown,
                index: 1,
                value: rated,
            })
            .collect(),
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 1e-4, 0.02);
    let epoch = world.state().topo_epoch;

    world.disconnect(tie, 0, bus1);
    let report = world.finish_edits().expect("commit");
    assert!(report.structure_changed);
    assert!(report.topo_epoch > epoch);
    advance_for(&mut world, 1e-4, 0.02);
    assert_finite(&mut world, "split islands");
    // Both islands still carry their machines: the average stays at the rated
    // frequency.
    assert_close(world.state().omega, rated, 1e-3, "reference frequency");
    assert!(node_ac(&mut world, bus1).abs() > 1.0);
    assert!(node_ac(&mut world, bus2).abs() > 1.0);
}

fn matrices(rows: &[&[f64]]) -> ccineud_core::linalg::Mat {
    ccineud_core::linalg::Mat::from_rows(rows).expect("matrix")
}
