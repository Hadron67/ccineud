//! In-crate invariants that need the compiled/numeric products.
//!
//! The integration suites only see the public API; these tests assert the
//! cross-layer contracts: channel isomorphism, skip decisions, per-block
//! rebuild scope, state carry-over and the no-panic guarantee for odd but legal
//! netlists.

use super::*;
use crate::compile::compile;
use crate::config::InitialPlan;
use crate::diag::Code;
use crate::ids::{ElementId, NodeId};
use crate::linalg::Mat;
use crate::model::{
    Channel, ElementData, ElementOp, Generator, Lcc, Netlist, PlanCtx, Vsc, Waveform,
};

/// Nominal 50 Hz line frequency in rad/s.
const OMEGA_50: f64 = std::f64::consts::TAU * 50.0;

fn reference(netlist: &mut Netlist) -> NodeId {
    let node = netlist.add_node();
    netlist.set_preferred_reference(node, true).unwrap();
    node
}

fn test_config() -> Config {
    Config {
        step_levels: vec![1e-3],
        atol: 1e-10,
        rtol: 1e-10,
        max_iter: 40,
        omega_update_interval: 0.01,
        ..Config::default()
    }
}

fn generator_circuit(omega: f64) -> (Netlist, ElementId) {
    let mut netlist = Netlist::new();
    let g = reference(&mut netlist);
    let bus = netlist.add_node();
    let generator = netlist.add_element(ElementData::generator(Generator::new(
        1, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, omega,
    )));
    netlist.connect(generator, 0, bus).unwrap();
    netlist.connect(generator, 1, g).unwrap();
    netlist.add_element(ElementData::resistor(10.0));
    let load = ElementId::new(1);
    netlist.connect(load, 0, bus).unwrap();
    netlist.connect(load, 1, g).unwrap();
    // A capacitor makes the AC `K` depend on `omega`, so a frequency update
    // must change it.
    netlist.add_element(ElementData::capacitor(1.0e-3));
    netlist.connect(ElementId::new(2), 0, bus).unwrap();
    netlist.connect(ElementId::new(2), 1, g).unwrap();
    (netlist, generator)
}

fn plan_of(data: &ElementData, spec: &crate::model::ElementSpec, channel: Channel) -> crate::model::ElementPlan {
    let mut plan = crate::model::ElementPlan::new();
    data.compile_plan(spec, PlanCtx { channel, spec }, &mut plan);
    plan
}

/// Every built-in variant must generate the same equation structure on both
/// channels; only the coefficients, source values and E/B columns differ.
#[test]
fn both_channels_generate_isomorphic_plans() {
    let mut variants: Vec<(&str, ElementData)> = vec![
        ("resistor", ElementData::resistor(1.0)),
        ("capacitor", ElementData::capacitor(1.0e-3)),
        (
            "resistor_network",
            ElementData::resistor_network(
                Mat::from_rows(&[&[1.0, 0.2], &[0.2, 2.0]]).unwrap(),
            ),
        ),
        (
            "capacitor_network",
            ElementData::capacitor_network(
                Mat::from_rows(&[&[1.0e-4, 0.2e-4], &[0.2e-4, 2.0e-4]]).unwrap(),
            ),
        ),
        (
            "mutual_full_rank",
            ElementData::mutual_network(
                vec![0.1, 0.2],
                0.5,
                Mat::from_rows(&[&[2.0, 0.1], &[0.1, 3.0]]).unwrap(),
            ),
        ),
        (
            "mutual_rank_one",
            ElementData::mutual_network(
                vec![0.0, 0.0],
                1.0,
                Mat::from_rows(&[&[1.0, 2.0], &[2.0, 4.0]]).unwrap(),
            ),
        ),
        (
            "mutual_zero",
            ElementData::mutual_network(
                vec![1.0, 2.0],
                0.0,
                Mat::from_rows(&[&[1.0, 0.0], &[0.0, 1.0]]).unwrap(),
            ),
        ),
        (
            "source_voltage_both",
            ElementData::voltage_source(Some(Waveform::Const(1.0)), Some(Waveform::Const(2.0))),
        ),
        (
            "source_voltage_dc",
            ElementData::voltage_source(Some(Waveform::Const(1.0)), None),
        ),
        (
            "source_voltage_ac",
            ElementData::voltage_source(None, Some(Waveform::Const(2.0))),
        ),
        (
            "source_voltage_none",
            ElementData::voltage_source(None, None),
        ),
        (
            "source_current_both",
            ElementData::current_source(Some(Waveform::Const(1.0)), Some(Waveform::Const(2.0))),
        ),
        (
            "generator_1",
            ElementData::generator(Generator::new(1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0)),
        ),
        (
            "generator_3",
            ElementData::generator(Generator::new(3, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0)),
        ),
        (
            "vsc_1",
            ElementData::vsc(Vsc {
                n: 1,
                beta: 1.0,
                k_i: 1.0,
                tau_i: 0.1,
                p_max: 5.0,
                i_max: 3.0,
                p_loss: 0.1,
                u_dc_ref: 10.0,
                q_ref: 0.0,
                k_aw: 0.1,
            }),
        ),
        (
            "vsc_3",
            ElementData::vsc(Vsc {
                n: 3,
                beta: 1.0,
                k_i: 1.0,
                tau_i: 0.1,
                p_max: 5.0,
                i_max: 3.0,
                p_loss: 0.1,
                u_dc_ref: 10.0,
                q_ref: 0.0,
                k_aw: 0.1,
            }),
        ),
        (
            "lcc_rectifier",
            ElementData::lcc(Lcc {
                n: 3,
                n_bridges: 1,
                alpha_min: 0.1,
                alpha_max: 1.4,
                i_max: 5.0,
                p_loss: 0.1,
                gamma_ref: 0.3,
                i_d_ref: 1.0,
                k_r: 2.0,
                beta_r: 0.3,
                k_aw: 0.1,
                inverter: false,
            }),
        ),
        (
            "lcc_inverter",
            ElementData::lcc(Lcc {
                n: 1,
                n_bridges: 2,
                alpha_min: 0.1,
                alpha_max: 1.4,
                i_max: 5.0,
                p_loss: 0.1,
                gamma_ref: 0.3,
                i_d_ref: 1.0,
                k_r: 2.0,
                beta_r: 0.3,
                k_aw: 0.1,
                inverter: true,
            }),
        ),
    ];
    variants.push((
        "mutual_1",
        ElementData::mutual_network(
            vec![0.0],
            0.01,
            Mat::from_rows(&[&[1.0]]).unwrap(),
        ),
    ));

    for (name, data) in variants {
        let mut spec = crate::model::ElementSpec::new();
        data.fill_element_spec(&mut spec);
        assert!(!spec.overflow, "{name}: declaration overflowed");
        let dc = plan_of(&data, &spec, Channel::Dc);
        let ac = plan_of(&data, &spec, Channel::Ac);

        assert_eq!(dc.rows, ac.rows, "{name}: row count");
        assert_eq!(dc.k_terms, ac.k_terms, "{name}: K structure");
        assert_eq!(dc.c_terms, ac.c_terms, "{name}: C structure");
        assert_eq!(dc.edges, ac.edges, "{name}: voltage edges");

        // Row accounting: one row per group current plus one per extra unknown.
        let mut groups: Vec<u32> = spec.terminals.iter().map(|t| t.connection_id).collect();
        groups.sort_unstable();
        groups.dedup();
        let expected = spec.terminals.len() as u32 - groups.len() as u32 + spec.extra_unknowns;
        assert_eq!(dc.rows, expected, "{name}: row accounting");

        // At most one source column per row, and it is an interface or data
        // column entirely within the element's rows.
        for plan in [&dc, &ac] {
            let mut rows: Vec<u32> = plan.rhs.iter().map(|column| column.row).collect();
            rows.sort_unstable();
            rows.dedup();
            assert_eq!(
                rows.len(),
                plan.rhs.len(),
                "{name}: duplicate source column on one row"
            );
            assert!(plan.rhs.iter().all(|column| column.row < plan.rows));
        }
    }
}

/// A pure AC circuit skips the DC block; declaring a DC initial value flips the
/// decision.
#[test]
fn pure_ac_circuit_skips_the_dc_block() {
    let (netlist, generator) = generator_circuit(OMEGA_50);
    let mut config = test_config();
    config.omega_ref = OMEGA_50;
    config.init = InitialPlan::default();
    let mut world = World::new(config.clone());
    let info = world.load(netlist.clone()).expect("loads");
    assert_eq!(info.blocks, 1, "only the AC block is live");
    assert_eq!(info.skipped_blocks, 1);
    let layout = world.layout().unwrap();
    // Node 1 is the generator bus (node 0 is the reference).
    assert!(layout.nodes[1].unwrap().voltage[Channel::Dc.index()].is_none());
    assert!(layout.nodes[1].unwrap().voltage[Channel::Ac.index()].is_some());

    config.init = InitialPlan {
        channels: [true, false],
        values: Vec::new(),
    };
    let mut world = World::new(config);
    let info = world.load(netlist).expect("loads");
    assert_eq!(info.blocks, 2, "the DC block is now part of the problem");
    assert_eq!(info.skipped_blocks, 0);
    let _ = generator;
}

/// An `omega` update refactorises only the AC blocks and leaves the DC
/// coefficients untouched.
#[test]
fn omega_update_rebuilds_only_the_ac_block() {
    let (netlist, generator) = generator_circuit(OMEGA_50);
    let mut config = test_config();
    config.omega_ref = OMEGA_50;
    // Keep the DC block alive so the test can compare it with the AC block.
    config.init = InitialPlan {
        channels: [true, false],
        values: vec![crate::config::InitialValue {
            channel: None,
            target: crate::config::InitTarget::Element(generator),
            segment: crate::config::Segment::InterfaceUnknown,
            index: 1,
            value: OMEGA_50,
        }],
    };
    let mut world = World::new(config);
    world.load(netlist).expect("loads");
    world.advance_for(0.01).expect("reach the boundary");
    let numeric = world.numeric.as_ref().expect("numeric");
    let dc_before = numeric.clusters[0]
        .k_dc
        .as_ref()
        .expect("dc block")
        .values()
        .to_vec();
    let ac_before = numeric.clusters[0]
        .k_ac
        .as_ref()
        .expect("ac block")
        .values()
        .to_vec();
    let rebuilds_before = numeric.clusters[0].rebuilds;
    let refactorizations_before = world.state.refactorizations;

    world.step().expect("update and step");
    let numeric = world.numeric.as_ref().expect("numeric");
    let dc_after = numeric.clusters[0].k_dc.as_ref().unwrap().values();
    let ac_after = numeric.clusters[0].k_ac.as_ref().unwrap().values();
    assert_eq!(dc_before, dc_after, "DC coefficients changed");
    assert_ne!(ac_before, ac_after, "AC coefficients did not change");
    assert_eq!(
        numeric.clusters[0].rebuilds[Channel::Dc.index()],
        rebuilds_before[Channel::Dc.index()],
        "the DC block was rebuilt"
    );
    assert!(
        numeric.clusters[0].rebuilds[Channel::Ac.index()]
            > rebuilds_before[Channel::Ac.index()],
        "the AC block was not rebuilt"
    );
    assert!(world.state.refactorizations > refactorizations_before);
}

/// A structural edit carries the interface unknowns and the extra unknowns
/// (the transformer flux state) to the new numbering.
#[test]
fn structural_edit_carries_interface_and_extra_unknowns() {
    let omega = OMEGA_50;
    let mut netlist = Netlist::new();
    // Island A: a generator.
    let g1 = reference(&mut netlist);
    let bus1 = netlist.add_node();
    let generator = netlist.add_element(ElementData::generator(Generator::new(
        1, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, omega,
    )));
    netlist.connect(generator, 0, bus1).unwrap();
    netlist.connect(generator, 1, g1).unwrap();
    netlist.add_element(ElementData::resistor(10.0));
    netlist.connect(ElementId::new(1), 0, bus1).unwrap();
    netlist.connect(ElementId::new(1), 1, g1).unwrap();
    // Island B: an ideal (rank deficient) transformer, so it owns an extra
    // unknown for its flux state.
    let g2 = netlist.add_node();
    netlist.set_preferred_reference(g2, true).unwrap();
    let primary = netlist.add_node();
    let secondary = netlist.add_node();
    let transformer = netlist.add_element(ElementData::mutual_network(
        vec![0.1, 0.1],
        1.0,
        Mat::from_rows(&[&[1.0, 2.0], &[2.0, 4.0]]).unwrap(),
    ));
    netlist.connect(transformer, 0, primary).unwrap();
    netlist.connect(transformer, 1, g2).unwrap();
    netlist.connect(transformer, 2, secondary).unwrap();
    netlist.connect(transformer, 3, g2).unwrap();
    let source = netlist.add_element(ElementData::voltage_source(
        None,
        Some(Waveform::Const(10.0)),
    ));
    netlist.connect(source, 0, primary).unwrap();
    netlist.connect(source, 1, g2).unwrap();
    netlist.add_element(ElementData::resistor(2.0));
    netlist.connect(ElementId::new(4), 0, secondary).unwrap();
    netlist.connect(ElementId::new(4), 1, g2).unwrap();

    let mut config = test_config();
    config.omega_ref = omega;
    config.init = InitialPlan {
        channels: [false, false],
        values: vec![crate::config::InitialValue {
            channel: None,
            target: crate::config::InitTarget::Element(generator),
            segment: crate::config::Segment::InterfaceUnknown,
            index: 1,
            value: omega,
        }],
    };
    let mut world = World::new(config);
    world.load(netlist).expect("loads");
    world.advance_for(0.01).expect("advance");

    let extra_before = {
        let range = world.compiled.layout.elements[transformer.index as usize]
            .as_ref()
            .unwrap()
            .extra[Channel::Ac.index()]
            .clone()
            .expect("flux extra unknown");
        world.state.x_ac[range.start as usize..range.end as usize].to_vec()
    };
    assert_eq!(extra_before.len(), 1);
    let u_before = world.state.u.clone();
    assert!(u_before.iter().any(|value| *value != 0.0));

    // Structural edit in island A only.
    let extra = world
        .add_element(ElementData::resistor(1000.0))
        .expect("add");
    world.connect(extra, 0, bus1).expect("connect");
    world.connect(extra, 1, g1).expect("connect");
    let report = world.finish_edits().expect("commit");
    assert!(report.structure_changed);

    assert_eq!(world.state.u, u_before, "interface unknowns moved");
    let extra_after = {
        let range = world.compiled.layout.elements[transformer.index as usize]
            .as_ref()
            .unwrap()
            .extra[Channel::Ac.index()]
            .clone()
            .expect("flux extra unknown");
        world.state.x_ac[range.start as usize..range.end as usize].to_vec()
    };
    assert_eq!(extra_before, extra_after, "flux state moved");
}

/// A multi-terminal element whose terminal group forms a private-node island:
/// the island joins the element's cluster, so the unwired phase is numbered and
/// its KCL row is stamped instead of the compiler rejecting the netlist.
#[test]
fn an_unwired_terminal_group_stays_in_its_element_cluster() {
    let mut netlist = Netlist::new();
    let g = reference(&mut netlist);
    let bus1 = netlist.add_node();
    let bus2 = netlist.add_node();
    let generator = netlist.add_element(ElementData::generator(Generator::new(
        3, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, OMEGA_50,
    )));
    // Phase 0 (terminals 0 and 1) is left unconnected: its private nodes form
    // an island of the generator's cluster.
    netlist.connect(generator, 2, bus1).unwrap();
    netlist.connect(generator, 3, g).unwrap();
    netlist.connect(generator, 4, bus2).unwrap();
    netlist.connect(generator, 5, g).unwrap();
    let load1 = netlist.add_element(ElementData::resistor(10.0));
    netlist.connect(load1, 0, bus1).unwrap();
    netlist.connect(load1, 1, g).unwrap();
    let load2 = netlist.add_element(ElementData::resistor(10.0));
    netlist.connect(load2, 0, bus2).unwrap();
    netlist.connect(load2, 1, g).unwrap();

    assert!(World::check(&netlist).is_empty(), "the netlist is legal");
    let mut config = test_config();
    config.init = InitialPlan {
        channels: [false, false],
        values: vec![crate::config::InitialValue {
            channel: None,
            target: crate::config::InitTarget::Element(generator),
            segment: crate::config::Segment::InterfaceUnknown,
            index: 1,
            value: OMEGA_50,
        }],
    };
    let mut world = World::new(config);
    world.load(netlist).expect("loads");
    world.advance(1e-3).expect("advances");
    let snapshot = world.snapshot().expect("snapshot");
    assert!(snapshot.nodes_dc.iter().all(|value| value.is_finite()));
    assert!(snapshot.nodes_ac_re.iter().all(|value| value.is_finite()));
    assert!(snapshot.nodes_ac_im.iter().all(|value| value.is_finite()));
}

/// The generator's torque limiter is reported as a `LimitSaturated` warning.
#[test]
fn generator_torque_limiter_is_reported() {
    let mut netlist = Netlist::new();
    let g = reference(&mut netlist);
    let bus = netlist.add_node();
    let generator = netlist.add_element(ElementData::generator(Generator::new(
        1, 1.0, 1, 0.1, 0.0, 0.0, 10.0, 1.0, OMEGA_50,
    )));
    netlist.connect(generator, 0, bus).unwrap();
    netlist.connect(generator, 1, g).unwrap();
    let load = netlist.add_element(ElementData::resistor(1.0));
    netlist.connect(load, 0, bus).unwrap();
    netlist.connect(load, 1, g).unwrap();
    let mut world = World::new(test_config());
    world.load(netlist).expect("loads");
    world.step().expect("step");
    let snapshot = world.snapshot().expect("snapshot");
    assert!(snapshot
        .warnings
        .iter()
        .any(|warning| warning.code == Code::LimitSaturated));
}

/// The compiled product is a function of `(netlist, config)` only: compiling
/// the same circuit twice gives identical structural data.
#[test]
fn compile_is_deterministic() {
    let (netlist, _) = generator_circuit(OMEGA_50);
    let a = compile(&netlist, [false, false], 7).expect("compiles");
    let b = compile(&netlist, [false, false], 7).expect("compiles");
    assert_eq!(a.x_len, b.x_len);
    assert_eq!(a.row_len, b.row_len);
    assert_eq!(a.n_z, b.n_z);
    assert_eq!(a.blocks.len(), b.blocks.len());
    assert_eq!(a.skipped_blocks, b.skipped_blocks);
    assert_eq!(a.layout.n_nodes, b.layout.n_nodes);
    assert_eq!(a.layout.n_branches, b.layout.n_branches);
    assert_eq!(a.layout.n_columns, b.layout.n_columns);
}
