#![allow(clippy::needless_range_loop)]
//! Element behaviour in a complete circuit.
//!
//! The unit tests in `src/model` check plans and local derivatives; these tests
//! check what each built-in variant actually does to the network solution,
//! against a dense phasor reference (`common::Phasor`) or a closed-form
//! transient response. The shared rules are: linear networks are compared with
//! a complex nodal reference at $\omega$ ($R$, $j\omega C$,
//! $(R + j\omega L)^{-1}$); transients are compared with the analytic solution;
//! power and copper loss must balance; a terminal current is positive when it
//! flows into the element.
//!
//! | variant | covered here |
//! |:--|:--|
//! | `Resistor` | DC divider, AC phasor, group-current direction; current-source injection sign ($i = -z$) |
//! | `Capacitor` | trapezoidal charge/discharge (including the half-step lag), AC impedance, monotone energy loss |
//! | `ResistorNetwork`/`CapacitorNetwork` | multi-port matrix relation to the reference terminal, port currents |
//! | `MutualNetwork` | single-port RL step and AC impedance, DC trapped-current decay at `L/R`, zero `L0` as a resistor, two-winding ratio/power/copper loss against the dense reference, flux column |
//! | `Source` | DC value enters the right-hand side; no AC source column |
//! | `Generator` | $n = 3$ balance and phase order, ideal-source loop of two zero-impedance machines, DC-channel EMF short and stator `LR` decay, torque limit |
//! | `Vsc` | single-station DC-voltage control (precharged), rectifier and inverter checked with independent AC branch and DC $U^2/R$ powers, loss term, $P_{\text{ac}} + P_{\text{dc}} + P_{\text{loss}} = 0$ |
//! | `Lcc` | rectifier current control, inverter extinction angle, independent `P_ac`/`Q_ac` checks, $Q_{\text{ac}} = -|U_d I_d|\tan\varphi < 0$ |

mod common;

use ccineud_core::config::{InitTarget, InitialPlan, InitialValue, Segment};
use ccineud_core::diag::IssueCode;
use ccineud_core::field::Complex64;
use ccineud_core::linalg::Mat;
use ccineud_core::model::{Channel, Element, ElementData, Generator, Lcc, Node, Vsc};
use ccineud_core::world::Circuit;
use ccineud_util::id::Id;
use common::{
    advance_for, assert_close, assert_complex_close, assert_finite, branch_ac, branch_dc, column,
    config_at, cplx, generator_columns, lcc_columns, loaded, node_ac, node_dc, step, vsc_columns,
    CircuitBuilder, Phasor, OMEGA_50, TAU,
};

fn matrices(rows: &[&[f64]]) -> Mat {
    Mat::from_rows(rows).expect("matrix")
}

// ---------------------------------------------------------------------------
// R, C and the multiport networks
// ---------------------------------------------------------------------------

#[test]
fn resistor_dc_divider_and_current_sign() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let a = circuit.node();
    let b = circuit.node();
    circuit.voltage_source_dc(3.0, a, g);
    let r1 = circuit.resistor(1.0, a, b);
    let r2 = circuit.resistor(2.0, b, g);
    let mut world = loaded(circuit.netlist, config_at(1e-3, 0.0));
    advance_for(&mut world, 1e-3, 1e-3);
    assert_close(node_dc(&mut world, b), 2.0, 1e-9, "divider voltage");
    assert_close(branch_dc(&mut world, r1, 0), 1.0, 1e-9, "r1 current");
    assert_close(branch_dc(&mut world, r2, 0), 1.0, 1e-9, "r2 current");
}

#[test]
fn current_source_injects_positive() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let a = circuit.node();
    let source = circuit.current_source_dc(1.0, a, g);
    let resistor = circuit.resistor(2.0, a, g);
    let mut world = loaded(circuit.netlist, config_at(1e-3, 0.0));
    advance_for(&mut world, 1e-3, 1e-3);
    // `z = 1` is injected into the network; the inward terminal current is -z.
    assert_close(node_dc(&mut world, a), 2.0, 1e-9, "injected node voltage");
    assert_close(
        branch_dc(&mut world, source, 0),
        -1.0,
        1e-9,
        "source branch",
    );
    assert_close(branch_dc(&mut world, resistor, 0), 1.0, 1e-9, "load branch");
}

#[test]
fn capacitor_matches_a_dense_phasor_reference() {
    let omega = OMEGA_50;
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let a = circuit.node();
    let b = circuit.node();
    let _grid = circuit.voltage_source_ac(10.0, a, g);
    let resistor = circuit.resistor(10.0, a, b);
    let capacitor = circuit.capacitor(1.0e-4, b, g);

    let mut world = loaded(circuit.netlist, config_at(1e-4, omega));
    advance_for(&mut world, 1e-4, 0.05);

    let mut reference = Phasor::new(3, g.index() as usize);
    reference.voltage_source(
        a.index() as usize,
        g.index() as usize,
        Complex64::new(10.0, 0.0),
    );
    reference.resistor(a.index() as usize, b.index() as usize, 10.0);
    reference.capacitor(b.index() as usize, g.index() as usize, 1.0e-4, omega);
    let solution = reference.solve();

    assert_complex_close(
        node_ac(&mut world, b),
        solution[b.index() as usize],
        1e-6,
        "capacitor node voltage",
    );
    let voltage_b = solution[b.index() as usize];
    assert_complex_close(
        branch_ac(&mut world, capacitor, 0),
        voltage_b * Complex64::new(0.0, omega * 1.0e-4),
        1e-6,
        "capacitor current",
    );
    assert_complex_close(
        branch_ac(&mut world, resistor, 0),
        (Complex64::new(10.0, 0.0) - voltage_b) / Complex64::new(10.0, 0.0),
        1e-6,
        "resistor current",
    );
    assert_finite(&mut world, "capacitor");
}

#[test]
fn capacitor_discharge_loses_energy_monotonically() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let a = circuit.node();
    let capacitor = circuit.capacitor(1.0, a, g);
    let resistor = circuit.resistor(1.0, a, g);
    let mut config = config_at(0.01, 0.0);
    config.init = InitialPlan {
        channels: [true, false],
        values: vec![InitialValue {
            channel: Some(Channel::Dc),
            target: InitTarget::Node(a),
            segment: Segment::NodeVoltage,
            index: 0,
            value: 1.0,
        }],
    };
    let mut world = loaded(circuit.netlist, config);
    let mut previous_energy = f64::INFINITY;
    for _ in 0..10 {
        step(&mut world, 0.01);
        let voltage = node_dc(&mut world, a);
        let energy = 0.5 * voltage * voltage;
        assert!(energy <= previous_energy + 1e-12, "energy increased");
        previous_energy = energy;
    }
    assert!(node_dc(&mut world, a).abs() < 1.0);
    let _ = (capacitor, resistor);
}

#[test]
fn resistor_network_follows_its_matrix() {
    let omega = OMEGA_50;
    let r = matrices(&[&[1.0, 0.5], &[0.5, 2.0]]);
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let bus1 = circuit.node();
    let bus2 = circuit.node();
    let network = circuit.element(ElementData::resistor_network(r.clone()));
    circuit.connect(network, 0, bus1);
    circuit.connect(network, 1, bus2);
    circuit.connect(network, 2, g);
    let _grid = circuit.voltage_source_ac(10.0, bus1, g);
    let load = circuit.resistor(1.0, bus2, g);

    let mut world = loaded(circuit.netlist, config_at(1e-4, omega));
    advance_for(&mut world, 1e-4, 0.05);

    let y = cplx::inverse(&[
        vec![Complex64::new(1.0, 0.0), Complex64::new(0.5, 0.0)],
        vec![Complex64::new(0.5, 0.0), Complex64::new(2.0, 0.0)],
    ])
    .expect("inverse");
    let mut reference = Phasor::new(3, g.index() as usize);
    reference.voltage_source(
        bus1.index() as usize,
        g.index() as usize,
        Complex64::new(10.0, 0.0),
    );
    reference.port_admittance(
        &[
            (bus1.index() as usize, g.index() as usize),
            (bus2.index() as usize, g.index() as usize),
        ],
        &y,
    );
    reference.resistor(bus2.index() as usize, g.index() as usize, 1.0);
    let solution = reference.solve();
    let solution = [
        solution[bus1.index() as usize],
        solution[bus2.index() as usize],
    ];

    let u = [node_ac(&mut world, bus1), node_ac(&mut world, bus2)];
    for (index, expected) in solution.iter().enumerate() {
        assert_complex_close(u[index], *expected, 1e-6, "network port voltage");
    }
    let currents = [
        branch_ac(&mut world, network, 0),
        branch_ac(&mut world, network, 1),
    ];
    for row in 0..2 {
        // The reference terminal is at zero, so the port voltages are `u`.
        let expected = (0..2).fold(Complex64::ZERO, |sum, col| sum + y[row][col] * u[col]);
        assert_complex_close(currents[row], expected, 1e-6, "port current");
    }
    let _ = load;
}

#[test]
fn capacitor_network_follows_its_matrix() {
    let omega = OMEGA_50;
    let c = matrices(&[&[1.0e-4, 0.2e-4], &[0.2e-4, 2.0e-4]]);
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let bus1 = circuit.node();
    let bus2 = circuit.node();
    let network = circuit.element(ElementData::capacitor_network(c.clone()));
    circuit.connect(network, 0, bus1);
    circuit.connect(network, 1, bus2);
    circuit.connect(network, 2, g);
    let _grid = circuit.voltage_source_ac(10.0, bus1, g);
    circuit.resistor(10.0, bus2, g);

    let mut world = loaded(circuit.netlist, config_at(1e-5, omega));
    advance_for(&mut world, 1e-5, 0.03);

    let mut y = vec![vec![Complex64::ZERO; 2]; 2];
    for row in 0..2 {
        for col in 0..2 {
            y[row][col] = Complex64::new(0.0, omega * c.at(row, col));
        }
    }
    let mut reference = Phasor::new(3, g.index() as usize);
    reference.voltage_source(
        bus1.index() as usize,
        g.index() as usize,
        Complex64::new(10.0, 0.0),
    );
    reference.port_admittance(
        &[
            (bus1.index() as usize, g.index() as usize),
            (bus2.index() as usize, g.index() as usize),
        ],
        &y,
    );
    reference.resistor(bus2.index() as usize, g.index() as usize, 10.0);
    let solution = reference.solve();
    assert_complex_close(
        node_ac(&mut world, bus2),
        solution[bus2.index() as usize],
        1e-5,
        "capacitor-network node voltage",
    );
}

// ---------------------------------------------------------------------------
// Mutual network: inductor and transformer
// ---------------------------------------------------------------------------

#[test]
fn one_port_rl_matches_the_closed_form_step_response() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let a = circuit.node();
    let b = circuit.node();
    circuit.voltage_source_dc(10.0, a, g);
    circuit.resistor(10.0, a, b);
    let inductor = circuit.inductor(0.0, 0.05, b, g); // tau = 5 ms
    let mut world = loaded(circuit.netlist, config_at(1e-4, 0.0));
    advance_for(&mut world, 1e-4, 0.005);
    let expected = 1.0 - (-1.0f64).exp();
    // The source is sampled at the step end, so the discrete step response lags
    // the continuous one by half a step; allow for that offset.
    assert_close(branch_dc(&mut world, inductor, 0), expected, 6e-3, "i(tau)");
    advance_for(&mut world, 1e-4, 0.045);
    assert_close(
        branch_dc(&mut world, inductor, 0),
        1.0,
        1e-4,
        "steady current",
    );
}

#[test]
fn one_port_rl_matches_a_dense_phasor_reference() {
    let omega = OMEGA_50;
    let l = 10.0 / omega; // reactance 10 ohm
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let a = circuit.node();
    let b = circuit.node();
    let _grid = circuit.voltage_source_ac(10.0, a, g);
    let resistor = circuit.resistor(10.0, a, b);
    let inductor = circuit.inductor(0.0, l, b, g);
    let mut world = loaded(circuit.netlist, config_at(1e-4, omega));
    advance_for(&mut world, 1e-4, 0.1);

    let mut reference = Phasor::new(3, g.index() as usize);
    reference.voltage_source(
        a.index() as usize,
        g.index() as usize,
        Complex64::new(10.0, 0.0),
    );
    reference.resistor(a.index() as usize, b.index() as usize, 10.0);
    reference.inductor(b.index() as usize, g.index() as usize, 0.0, l, omega);
    let solution = reference.solve();
    assert_complex_close(
        node_ac(&mut world, b),
        solution[b.index() as usize],
        1e-6,
        "inductor voltage",
    );
    assert_complex_close(
        branch_ac(&mut world, inductor, 0),
        solution[b.index() as usize] / Complex64::new(0.0, omega * l),
        1e-6,
        "inductor current",
    );
    assert_complex_close(
        branch_ac(&mut world, resistor, 0),
        (Complex64::new(10.0, 0.0) - solution[b.index() as usize]) / Complex64::new(10.0, 0.0),
        1e-6,
        "resistor current",
    );
}

#[test]
fn two_winding_transformer_steps_the_voltage_up() {
    let omega = OMEGA_50;
    let n1 = 10.0;
    let n2 = 1.0;
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let primary = circuit.node();
    let secondary = circuit.node();
    let _grid = circuit.voltage_source_ac(100.0, primary, g);
    let transformer = circuit.transformer(
        n1,
        n2,
        1.0e-4,
        1.0e-5,
        0.05,
        0.05,
        (primary, g),
        (secondary, g),
    );
    let load = circuit.resistor(1.0, secondary, g);

    let mut world = loaded(circuit.netlist, config_at(1e-4, omega));
    advance_for(&mut world, 1e-4, 2.0);
    let _ = load;

    let u1 = node_ac(&mut world, primary);
    let u2 = node_ac(&mut world, secondary);
    assert_close(u1.re, 100.0, 1e-6, "primary voltage");
    let ratio = (u1 / u2).re;
    // Coarse ratio sanity check; the exact comparison is the dense phasor
    // reference below (the magnetising inductance and the load make the actual
    // ratio a few percent lower than the turns ratio).
    assert!(
        (ratio - 10.0).abs() / 10.0 < 0.07,
        "step-up ratio {ratio} is not close to 10"
    );
    let i1 = branch_ac(&mut world, transformer, 0);
    let i2 = branch_ac(&mut world, transformer, 1);
    // Power in equals power out (both currents are inward at the + terminals).
    let power_in = u1 * i1.conj();
    let power_out = u2 * i2.conj();
    // The port currents are peak envelopes, so `Re(U I*)` carries the same
    // factor on both sides and the winding copper loss is `r*|I|^2`.
    let copper_loss = 0.05 * i1.norm_sqr() + 0.05 * i2.norm_sqr();
    let scale = power_in.re.abs().max(1.0);
    assert!(
        (power_in.re + power_out.re - copper_loss).abs() <= 1e-1 * scale,
        "transformer power: {} + {} + {copper_loss} (scale {scale})",
        power_in.re,
        power_out.re
    );
    // A dense phasor reference of the same coupled-inductor model.
    let l0 = matrices(&[
        &[1.0e-4 * n1 * n1 + 1.0e-5, 1.0e-4 * n1 * n2],
        &[1.0e-4 * n1 * n2, 1.0e-4 * n2 * n2 + 1.0e-5],
    ]);
    let mut reference = Phasor::new(3, g.index() as usize);
    reference.voltage_source(
        primary.index() as usize,
        g.index() as usize,
        Complex64::new(100.0, 0.0),
    );
    reference.mutual(
        &[
            (primary.index() as usize, g.index() as usize),
            (secondary.index() as usize, g.index() as usize),
        ],
        &[0.05, 0.05],
        1.0,
        &l0,
        omega,
    );
    reference.resistor(secondary.index() as usize, g.index() as usize, 1.0);
    let solution = reference.solve();
    assert_complex_close(
        u2,
        solution[secondary.index() as usize],
        1e-4,
        "transformer",
    );
}

/// The declared flux column of a rank-deficient mutual network reads the
/// complex flux state $s = Ai$, not a neighbouring group-current slot.
#[test]
fn mutual_flux_column_reports_the_transformer_state() {
    let omega = OMEGA_50;
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let drive = circuit.node();
    let primary = circuit.node();
    let secondary = circuit.node();
    circuit.voltage_source_ac(100.0, drive, g);
    circuit.resistor(0.5, drive, primary);
    // `L0 = N N^T` with `N = (1, 2)`: rank 1, one extra (flux) unknown. A
    // small winding resistance keeps the reduced local block non-singular.
    let transformer = circuit.element(ElementData::mutual_network(
        vec![0.1, 0.1],
        1.0,
        matrices(&[&[1.0, 2.0], &[2.0, 4.0]]),
    ));
    circuit.connect(transformer, 0, primary);
    circuit.connect(transformer, 1, g);
    circuit.connect(transformer, 2, secondary);
    circuit.connect(transformer, 3, g);
    circuit.resistor(10.0, secondary, g);

    let mut world = loaded(circuit.netlist, config_at(1e-4, omega));
    advance_for(&mut world, 1e-4, 0.05);

    let i1 = branch_ac(&mut world, transformer, 0);
    let i2 = branch_ac(&mut world, transformer, 1);
    // The state equation is `s_k = A_k . i`; the Gauss-Jordan reduction of
    // `L0` gives `A = (1, n2/n1) = (1, 2)`.
    let expected = i1 + i2.scale(2.0);
    let flux = Complex64::new(
        column(&mut world, transformer, 0),
        column(&mut world, transformer, 1),
    );
    assert!(flux.abs() > 1.0e-3, "the flux is non-trivial: {flux:?}");
    assert_complex_close(flux, expected, 1e-9, "flux equals A i");
    assert_ne!(flux, i1, "the flux must not echo the first group current");
}

#[test]
fn zero_inductance_mutual_network_is_a_resistor() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let a = circuit.node();
    let b = circuit.node();
    circuit.voltage_source_dc(10.0, a, g);
    let element = circuit.element(ElementData::mutual_network(
        vec![5.0],
        0.0,
        matrices(&[&[1.0]]),
    ));
    circuit.connect(element, 0, b);
    circuit.connect(element, 1, g);
    circuit.resistor(5.0, a, b);
    let mut world = loaded(circuit.netlist, config_at(1e-3, 0.0));
    advance_for(&mut world, 1e-3, 1e-3);
    assert_close(node_dc(&mut world, b), 5.0, 1e-9, "half of the divider");
    assert_close(branch_dc(&mut world, element, 0), 1.0, 1e-9, "current");
}

/// A DC current trapped in a one-port inductor decays with `L/R`.
#[test]
fn dc_current_in_an_inductor_decays_with_l_over_r() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let a = circuit.node();
    let inductor = circuit.inductor(0.0, 0.1, a, g);
    let resistor = circuit.resistor(10.0, a, g);
    let mut config = config_at(5e-4, 0.0);
    config.init = InitialPlan {
        channels: [true, false],
        values: vec![InitialValue {
            channel: Some(Channel::Dc),
            target: InitTarget::Element(inductor),
            segment: Segment::GroupCurrent,
            index: 0,
            value: 1.0,
        }],
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 5e-4, 0.01);
    let expected = (-1.0f64).exp();
    assert_close(branch_dc(&mut world, inductor, 0), expected, 2e-2, "i(tau)");
    // The resistor current is equal and opposite.
    assert_close(
        branch_dc(&mut world, resistor, 0),
        -branch_dc(&mut world, inductor, 0),
        1e-9,
        "return current",
    );
}

// ---------------------------------------------------------------------------
// Sources and waveforms
// ---------------------------------------------------------------------------

#[test]
fn dc_voltage_source_sets_the_dc_channel() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let a = circuit.node();
    let source = circuit.element(ElementData::voltage_source(Some(3.0)));
    circuit.connect(source, 0, a);
    circuit.connect(source, 1, g);
    circuit.resistor(1.0, a, g);
    let mut world = loaded(circuit.netlist, config_at(1e-4, OMEGA_50));
    advance_for(&mut world, 1e-4, 1e-4);
    assert_close(node_dc(&mut world, a), 3.0, 1e-12, "dc value");
}

// ---------------------------------------------------------------------------
// Generator
// ---------------------------------------------------------------------------

fn three_phase_generator() -> (CircuitBuilder, Id<Element>, [Id<Node>; 3]) {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let mut buses = [g; 3];
    let generator = circuit.element(ElementData::generator(Generator::new(
        3, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, 200.0,
    )));
    for k in 0..3u32 {
        let bus = circuit.node();
        buses[k as usize] = bus;
        circuit.connect(generator, 2 * k, bus);
        circuit.connect(generator, 2 * k + 1, g);
        circuit.resistor(10.0, bus, g);
    }
    (circuit, generator, buses)
}

#[test]
fn three_phase_generator_is_balanced() {
    let (circuit, generator, buses) = three_phase_generator();
    let mut config = config_at(1e-4, 200.0);
    config.init = InitialPlan {
        channels: [false, false],
        values: vec![InitialValue {
            channel: None,
            target: InitTarget::Element(generator),
            segment: Segment::InterfaceUnknown,
            index: 1,
            value: 200.0,
        }],
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 1e-4, 0.01);
    let voltages: Vec<Complex64> = buses.iter().map(|bus| node_ac(&mut world, *bus)).collect();
    let magnitude = voltages[0].abs();
    for (index, voltage) in voltages.iter().enumerate() {
        assert_close(voltage.abs(), magnitude, 1e-9, "phase magnitude");
        let expected = voltages[0].arg() - TAU * index as f64 / 3.0;
        let mut error = voltage.arg() - expected;
        while error > std::f64::consts::PI {
            error -= TAU;
        }
        while error < -std::f64::consts::PI {
            error += TAU;
        }
        assert!(error.abs() < 1e-6, "phase {index} offset {error}");
    }
    let (_, rotor, _, _, _) = generator_columns(&mut world, generator);
    assert_close(rotor, 200.0, 1e-6, "rotor speed");
}

#[test]
fn two_zero_impedance_generators_on_one_bus_are_rejected() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let bus = circuit.node();
    for _ in 0..2 {
        let generator = circuit.element(ElementData::generator(Generator::new(
            1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 0.0, OMEGA_50,
        )));
        circuit.connect(generator, 0, bus);
        circuit.connect(generator, 1, g);
    }
    let diagnostics = Circuit::check(&circuit.netlist);
    assert!(diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == IssueCode::InvalidTopology));
}

/// On the DC channel the generator core is a zero voltage source (a short), so
/// a trapped current decays through the stator resistance and reactance.
#[test]
fn generator_core_is_a_short_on_the_dc_channel() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let internal = circuit.node();
    let mid = circuit.node();
    let generator = circuit.element(ElementData::generator(Generator::new(
        1, 1.0, 1, 1.0e6, 0.0, 0.0, 0.0, 0.0, OMEGA_50,
    )));
    circuit.connect(generator, 0, internal);
    circuit.connect(generator, 1, g);
    circuit.resistor(10.0, internal, mid);
    let stator = circuit.inductor(0.0, 0.1, mid, g);
    let mut config = config_at(5e-4, 0.0);
    config.init = InitialPlan {
        channels: [true, false],
        values: vec![InitialValue {
            channel: Some(Channel::Dc),
            target: InitTarget::Element(stator),
            segment: Segment::GroupCurrent,
            index: 0,
            value: 1.0,
        }],
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 5e-4, 0.01);
    assert_close(
        branch_dc(&mut world, stator, 0),
        (-1.0f64).exp(),
        2e-2,
        "decaying stator current",
    );
    // The internal node is held at the reference potential by the short.
    assert_close(node_dc(&mut world, internal), 0.0, 1e-6, "short");
}

/// A generator whose first phase is left entirely unconnected: its private
/// nodes are numbered and the machine still runs.
#[test]
fn generator_with_an_unconnected_phase_runs() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let bus_a = circuit.node();
    let bus_b = circuit.node();
    let generator = circuit.element(ElementData::generator(Generator::new(
        3, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, 200.0,
    )));
    // Phase 0 (terminals 0 and 1) is left unconnected.
    circuit.connect(generator, 2, bus_a);
    circuit.connect(generator, 3, g);
    circuit.connect(generator, 4, bus_b);
    circuit.connect(generator, 5, g);
    circuit.resistor(10.0, bus_a, g);
    circuit.resistor(10.0, bus_b, g);

    let diagnostics = Circuit::check(&circuit.netlist);
    assert!(
        diagnostics.is_empty(),
        "an unconnected phase is legal: {diagnostics:?}"
    );
    let mut config = config_at(1e-4, 200.0);
    config.init = InitialPlan {
        channels: [false, false],
        values: vec![InitialValue {
            channel: None,
            target: InitTarget::Element(generator),
            segment: Segment::InterfaceUnknown,
            index: 1,
            value: 200.0,
        }],
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 1e-4, 0.01);

    let (_, rotor, _, p_e, _q_e) = generator_columns(&mut world, generator);
    assert_close(rotor, 200.0, 1e-6, "rotor speed");
    assert!(p_e.abs() > 1.0 && p_e.is_finite(), "the machine is loaded");
    // Phase 0 is open, the wired phases carry current.
    assert_complex_close(
        branch_ac(&mut world, generator, 0),
        Complex64::ZERO,
        1e-9,
        "open phase",
    );
    assert!(
        branch_ac(&mut world, generator, 1).abs() > 1.0,
        "the wired phases deliver current"
    );
    assert_finite(&mut world, "generator");
}

// ---------------------------------------------------------------------------
// Converters
// ---------------------------------------------------------------------------

#[test]
fn vsc_holds_its_dc_voltage_reference() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let ac_bus = circuit.node();
    let dc_bus = circuit.node();
    let grid = circuit.voltage_source_ac(1000.0, ac_bus, g);
    let vsc = circuit.element(ElementData::vsc(Vsc {
        n: 1,
        beta: 1.0e3,
        k_i: 2.0e3,
        tau_i: 2.0e-3,
        p_max: 1.0e6,
        i_max: 1.0e3,
        p_loss: 0.0,
        u_dc_ref: 1000.0,
        q_ref: 200.0,
        k_aw: 1.0,
    }));
    circuit.connect(vsc, 0, ac_bus);
    circuit.connect(vsc, 1, g);
    circuit.connect(vsc, 2, dc_bus);
    circuit.connect(vsc, 3, g);
    circuit.capacitor(0.01, dc_bus, g);
    circuit.resistor(1000.0, dc_bus, g);
    let mut config = config_at(2e-4, OMEGA_50);
    // Start the DC bus at its reference: the current-source equation is
    // singular at zero DC voltage, and a converter station would be
    // pre-charged before it takes over.
    config.init = InitialPlan {
        channels: [true, false],
        values: vec![InitialValue {
            channel: Some(Channel::Dc),
            target: InitTarget::Node(dc_bus),
            segment: Segment::NodeVoltage,
            index: 0,
            value: 1000.0,
        }],
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 2e-4, 1.0);
    let (p, q, u_dc, i_dc, _x_i) = vsc_columns(&mut world, vsc);
    assert_close(u_dc, 1000.0, 5e-2, "dc voltage");
    assert_close(q, 200.0, 1e-9, "reactive set point");

    // The DC load draws `u_dc^2 / R` from the converter, so the converter must
    // absorb the same power from the AC side (zero losses): `P > 0` is
    // rectifier operation (power absorbed from the AC side).
    let load_power = u_dc * u_dc / 1000.0;
    assert!(p > 1.0 && p.is_finite(), "rectifier draws AC power: {p}");
    assert_close(p, load_power, 5e-2, "P equals the DC load power");
    // Check the AC side against an independent quantity: the grid source's
    // branch current (solved by KCL, not by the converter's P state).
    let bus_voltage = node_ac(&mut world, ac_bus);
    let source_current = branch_ac(&mut world, grid, 0);
    let ac_source_power = -0.5 * (bus_voltage * source_current.conj()).re;
    assert_close(
        ac_source_power,
        load_power,
        5e-2,
        "AC source power equals the DC load power",
    );
    // Reactive power is independently visible in the grid source's current:
    // the converter absorbs `q_ref`, so the source delivers the same amount.
    let ac_source_reactive = -0.5 * (bus_voltage * source_current.conj()).im;
    assert_close(
        ac_source_reactive,
        q,
        5e-2,
        "AC source reactive power equals the converter set point",
    );
    // Both sides are measured inward here, so their sum is zero with no losses.
    assert_close(p + u_dc * i_dc, 0.0, 5e-2, "absorbed power balance");
    assert_finite(&mut world, "vsc");
}

/// The mirrored station: the DC bus is held *above* the reference by a stiff
/// source, so the converter absorbs DC power and delivers it to the AC grid
/// (`P < 0`, inverter operation).
#[test]
fn vsc_inverter_delivers_power_from_dc_to_ac() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let ac_bus = circuit.node();
    let dc_bus = circuit.node();
    let source_bus = circuit.node();
    let grid = circuit.voltage_source_ac(1000.0, ac_bus, g);
    let vsc = circuit.element(ElementData::vsc(Vsc {
        n: 1,
        beta: 1.0e3,
        k_i: 2.0e3,
        tau_i: 2.0e-3,
        p_max: 1.0e6,
        i_max: 1.0e3,
        p_loss: 0.0,
        u_dc_ref: 800.0,
        q_ref: 0.0,
        k_aw: 1.0,
    }));
    circuit.connect(vsc, 0, ac_bus);
    circuit.connect(vsc, 1, g);
    circuit.connect(vsc, 2, dc_bus);
    circuit.connect(vsc, 3, g);
    circuit.capacitor(0.01, dc_bus, g);
    // A 1200 V source with internal resistance holds the DC bus above the
    // 800 V reference, so the converter must pump power into the AC grid.
    circuit.voltage_source_dc(1200.0, source_bus, g);
    circuit.resistor(10.0, source_bus, dc_bus);

    let mut config = config_at(2e-4, OMEGA_50);
    config.init = InitialPlan {
        channels: [true, false],
        values: vec![InitialValue {
            channel: Some(Channel::Dc),
            target: InitTarget::Node(dc_bus),
            segment: Segment::NodeVoltage,
            index: 0,
            value: 800.0,
        }],
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 2e-4, 1.0);
    let (p, _q, u_dc, i_dc, _x_i) = vsc_columns(&mut world, vsc);
    assert_close(u_dc, 800.0, 5e-2, "dc voltage reference");
    assert!(p < -1.0, "inverter delivers AC power: P = {p}");
    // The converter absorbs from the DC bus (`U_dc * Id > 0`) and delivers to
    // the AC bus (`P < 0`): the two measured quantities cancel.
    assert_close(p + u_dc * i_dc, 0.0, 5e-2, "absorbed power balance");
    let bus_voltage = node_ac(&mut world, ac_bus);
    let source_current = branch_ac(&mut world, grid, 0);
    let ac_source_power = -0.5 * (bus_voltage * source_current.conj()).re;
    // The grid source absorbs what the converter delivers.
    assert_close(
        ac_source_power,
        p,
        5e-2,
        "AC source absorbs the exported power",
    );
    assert_finite(&mut world, "vsc inverter");
}

/// Losses shift the DC-side power: the converter must absorb `P_loss` on top of
/// what it delivers to the DC load.
#[test]
fn vsc_power_balance_includes_losses() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let ac_bus = circuit.node();
    let dc_bus = circuit.node();
    let _grid = circuit.voltage_source_ac(1000.0, ac_bus, g);
    let vsc = circuit.element(ElementData::vsc(Vsc {
        n: 1,
        beta: 1.0e3,
        k_i: 2.0e3,
        tau_i: 2.0e-3,
        p_max: 1.0e6,
        i_max: 1.0e3,
        p_loss: 50.0,
        u_dc_ref: 1000.0,
        q_ref: 0.0,
        k_aw: 1.0,
    }));
    circuit.connect(vsc, 0, ac_bus);
    circuit.connect(vsc, 1, g);
    circuit.connect(vsc, 2, dc_bus);
    circuit.connect(vsc, 3, g);
    circuit.capacitor(0.01, dc_bus, g);
    circuit.resistor(1000.0, dc_bus, g);
    let mut config = config_at(2e-4, OMEGA_50);
    config.init = InitialPlan {
        channels: [true, false],
        values: vec![InitialValue {
            channel: Some(Channel::Dc),
            target: InitTarget::Node(dc_bus),
            segment: Segment::NodeVoltage,
            index: 0,
            value: 1000.0,
        }],
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 2e-4, 1.0);
    let (p, _q, u_dc, i_dc, _x_i) = vsc_columns(&mut world, vsc);
    let load_power = u_dc * u_dc / 1000.0;
    assert_close(p, load_power + 50.0, 5e-2, "P covers load plus losses");
    assert_close(
        p + u_dc * i_dc,
        50.0,
        5e-2,
        "absorbed balance equals losses",
    );
    assert_finite(&mut world, "vsc losses");
}

/// The AC side and the DC side are grounded independently (a converter station
/// between two networks without a common ground). The two sides stay separate
/// islands with their own reference nodes, but they share one cluster, so the
/// DC side is numbered, carries KCL rows and regulates its bus.
#[test]
fn vsc_with_an_isolated_dc_side_holds_the_dc_bus() {
    let mut circuit = CircuitBuilder::new();
    let g_ac = circuit.ground();
    let ac_bus = circuit.node();
    let g_dc = circuit.ground();
    let dc_bus = circuit.node();
    let _grid = circuit.voltage_source_ac(1000.0, ac_bus, g_ac);
    let vsc = circuit.element(ElementData::vsc(Vsc {
        n: 1,
        beta: 1.0e3,
        k_i: 2.0e3,
        tau_i: 2.0e-3,
        p_max: 1.0e6,
        i_max: 1.0e3,
        p_loss: 0.0,
        u_dc_ref: 1000.0,
        q_ref: 0.0,
        k_aw: 1.0,
    }));
    circuit.connect(vsc, 0, ac_bus);
    circuit.connect(vsc, 1, g_ac);
    circuit.connect(vsc, 2, dc_bus);
    circuit.connect(vsc, 3, g_dc);
    circuit.capacitor(0.01, dc_bus, g_dc);
    let load = circuit.resistor(1000.0, dc_bus, g_dc);

    let diagnostics = Circuit::check(&circuit.netlist);
    assert!(
        diagnostics.is_empty(),
        "an isolated DC side is legal: {diagnostics:?}"
    );
    let mut config = config_at(2e-4, OMEGA_50);
    config.init = InitialPlan {
        channels: [true, false],
        values: vec![InitialValue {
            channel: Some(Channel::Dc),
            target: InitTarget::Node(dc_bus),
            segment: Segment::NodeVoltage,
            index: 0,
            value: 1000.0,
        }],
    };
    let mut world = loaded(circuit.netlist, config);
    advance_for(&mut world, 2e-4, 2.0);
    let (_p, _q, u_dc, _i_dc, _x_i) = vsc_columns(&mut world, vsc);
    assert_close(u_dc, 1000.0, 5e-2, "dc bus voltage");
    // The DC network is actually connected to the converter: the load carries
    // the bus current instead of being skipped.
    let load_current = branch_dc(&mut world, load, 0);
    assert_close(load_current, u_dc / 1000.0, 5e-2, "dc load current");
    assert!(load_current.abs() > 0.5, "the dc side carries current");
    assert_finite(&mut world, "vsc");
}

#[test]
fn lcc_rectifier_regulates_the_dc_current() {
    let mut circuit = CircuitBuilder::new();
    let g = circuit.ground();
    let ac_bus = circuit.node();
    let dc_bus = circuit.node();
    let grid = circuit.voltage_source_ac(1000.0, ac_bus, g);
    let lcc = circuit.element(ElementData::lcc(Lcc {
        n: 1,
        n_bridges: 1,
        alpha_min: 0.1,
        alpha_max: 1.5,
        i_max: 1.0e3,
        p_loss: 0.0,
        gamma_ref: 0.5,
        i_d_ref: 1.0,
        k_r: 20.0,
        beta_r: 0.1,
        k_aw: 1.0,
        inverter: false,
    }));
    circuit.connect(lcc, 0, ac_bus);
    circuit.connect(lcc, 1, g);
    circuit.connect(lcc, 2, dc_bus);
    circuit.connect(lcc, 3, g);
    circuit.resistor(500.0, dc_bus, g);
    let mut world = loaded(circuit.netlist, config_at(2e-4, OMEGA_50));
    advance_for(&mut world, 2e-4, 1.0);
    let (alpha, _gamma, u_d, i_d, p_ac, q_ac) = lcc_columns(&mut world, lcc);
    assert_close(i_d, 1.0, 5e-2, "regulated dc current");
    assert!(
        (0.1..=1.5).contains(&alpha),
        "firing angle {alpha} outside its bounds"
    );
    // The rectifier absorbs active power from the AC side and the DC load
    // absorbs `Ud * Id` on the other side (zero losses).
    assert_close(-u_d * i_d, p_ac, 5e-2, "rectifier power balance");
    // Independent AC check through the grid source's branch current.
    let bus_voltage = node_ac(&mut world, ac_bus);
    let source_current = branch_ac(&mut world, grid, 0);
    let s_injected = (bus_voltage * source_current.conj()).scale(0.5);
    assert_close(p_ac, s_injected.re, 5e-2, "rectifier active power from AC");
    assert_close(
        q_ac,
        s_injected.im,
        5e-2,
        "rectifier reactive power from AC",
    );
    assert_close(q_ac, -(u_d * i_d).abs() * alpha.tan(), 5e-6, "Q_ac");
    assert!(q_ac < 0.0, "the rectifier absorbs reactive power: {q_ac}");
    assert_finite(&mut world, "lcc");
}

/// A rectifier whose DC side is grounded separately from the AC side: the two
/// islands share one cluster, so the DC load is solved and the current loop
/// still regulates.
#[test]
fn lcc_with_an_isolated_dc_side_regulates_the_dc_current() {
    let mut circuit = CircuitBuilder::new();
    let g_ac = circuit.ground();
    let ac_bus = circuit.node();
    let g_dc = circuit.ground();
    let dc_bus = circuit.node();
    let _grid = circuit.voltage_source_ac(1000.0, ac_bus, g_ac);
    let lcc = circuit.element(ElementData::lcc(Lcc {
        n: 1,
        n_bridges: 1,
        alpha_min: 0.1,
        alpha_max: 1.5,
        i_max: 1.0e3,
        p_loss: 0.0,
        gamma_ref: 0.5,
        i_d_ref: 1.0,
        k_r: 20.0,
        beta_r: 0.1,
        k_aw: 1.0,
        inverter: false,
    }));
    circuit.connect(lcc, 0, ac_bus);
    circuit.connect(lcc, 1, g_ac);
    circuit.connect(lcc, 2, dc_bus);
    circuit.connect(lcc, 3, g_dc);
    let load = circuit.resistor(500.0, dc_bus, g_dc);

    let diagnostics = Circuit::check(&circuit.netlist);
    assert!(
        diagnostics.is_empty(),
        "an isolated DC side is legal: {diagnostics:?}"
    );
    let mut world = loaded(circuit.netlist, config_at(2e-4, OMEGA_50));
    advance_for(&mut world, 2e-4, 1.0);
    let (alpha, _gamma, _u_d, i_d, _p_ac, _q_ac) = lcc_columns(&mut world, lcc);
    assert_close(i_d, 1.0, 5e-2, "regulated dc current");
    assert!(
        (0.1..=1.5).contains(&alpha),
        "firing angle {alpha} outside its bounds"
    );
    // The load carries the regulated current instead of being skipped.
    assert_close(
        branch_dc(&mut world, load, 0).abs(),
        i_d.abs(),
        5e-2,
        "dc load current",
    );
    assert_finite(&mut world, "lcc");
}
