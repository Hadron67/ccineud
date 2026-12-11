//! In-crate invariants that need the compiled/numeric products.
//!
//! The integration suites only see the public API; these tests assert the
//! cross-layer contracts: channel isomorphism, skip decisions, per-block
//! rebuild scope, state carry-over and the no-panic guarantee for odd but legal
//! netlists.

use super::{Circuit, Config, Diagnostics, DirtyLevel};
use crate::compile::compile;
use crate::config::InitialPlan;
use crate::diag::Code;
use crate::field::Complex64;
use crate::linalg::Mat;
use crate::model::test_support::AcVoltageSource;
use crate::model::{
    Channel, Element, ElementData, ElementOp, Generator, Lcc, Netlist, Node, PlanCtx, Vsc,
};
use crate::scheme::Scheme;
use ccineud_util::id::Id;

/// Nominal 50 Hz line frequency in rad/s.
const OMEGA_50: f64 = std::f64::consts::TAU * 50.0;

fn advance_for_1e3(world: &mut Circuit, duration: f64) {
    let mut remaining = duration;
    while remaining > 1e-12 {
        let dt = remaining.min(1e-3);
        let accepted = world.advance(dt, Scheme::Trapezoidal, 8).expect("advance");
        remaining -= accepted.dt;
    }
}

fn reference(netlist: &mut Netlist) -> Id<Node> {
    let node = netlist.add_node();
    netlist.set_preferred_reference(node, true).unwrap();
    node
}

fn test_config() -> Config {
    Config {
        atol: 1e-10,
        rtol: 1e-10,
        max_iter: 40,
        omega_update_interval: 0.01,
        ..Config::default()
    }
}

fn generator_circuit(omega: f64) -> (Netlist, Id<Element>) {
    let mut netlist = Netlist::new();
    let g = reference(&mut netlist);
    let bus = netlist.add_node();
    let generator = netlist.add_element(ElementData::generator(Generator::new(
        1, 1.0, 1, 1.0e4, 0.0, 0.0, 0.0, 0.0, omega,
    )));
    netlist.connect(generator, 0, bus).unwrap();
    netlist.connect(generator, 1, g).unwrap();
    netlist.add_element(ElementData::resistor(10.0));
    let load = Id::<Element>::new(1);
    netlist.connect(load, 0, bus).unwrap();
    netlist.connect(load, 1, g).unwrap();
    // A capacitor makes the AC `K` depend on `omega`, so a frequency update
    // must change it.
    netlist.add_element(ElementData::capacitor(1.0e-3));
    netlist.connect(Id::<Element>::new(2), 0, bus).unwrap();
    netlist.connect(Id::<Element>::new(2), 1, g).unwrap();
    (netlist, generator)
}

fn plan_of(
    data: &ElementData,
    spec: &crate::model::ElementSpec,
    channel: Channel,
) -> crate::model::ElementPlan {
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
            ElementData::resistor_network(Mat::from_rows(&[&[1.0, 0.2], &[0.2, 2.0]]).unwrap()),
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
        ("source_voltage_dc", ElementData::voltage_source(Some(1.0))),
        ("source_voltage_none", ElementData::voltage_source(None)),
        ("source_current_dc", ElementData::current_source(Some(1.0))),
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
        ElementData::mutual_network(vec![0.0], 0.01, Mat::from_rows(&[&[1.0]]).unwrap()),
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
    config.initial_omega = OMEGA_50;
    config.init = InitialPlan::default();
    let mut world = Circuit::new(config.clone());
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
    let mut world = Circuit::new(config);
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
    config.initial_omega = OMEGA_50;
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
    let mut world = Circuit::new(config);
    world.load(netlist).expect("loads");
    advance_for_1e3(&mut world, 0.01);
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

    world
        .advance(1e-3, Scheme::Trapezoidal, 8)
        .expect("update and step");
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
        numeric.clusters[0].rebuilds[Channel::Ac.index()] > rebuilds_before[Channel::Ac.index()],
        "the AC block was not rebuilt"
    );
    assert!(world.state.refactorizations > refactorizations_before);
}

/// An `omega` update records only the AC blocks; the next numeric build
/// consumes exactly those entries.
#[test]
fn the_frequency_update_records_the_ac_blocks() {
    let (netlist, generator) = generator_circuit(OMEGA_50);
    let mut config = test_config();
    // The machine spins at the rated frequency while the reference starts near
    // standstill, so the first real update changes `omega`.
    config.initial_omega = 1.0;
    // Keep the DC block alive so the test can tell the channels apart.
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
    let mut world = Circuit::new(config);
    world.load(netlist).expect("loads");
    advance_for_1e3(&mut world, 2e-3);
    let mut warnings = Diagnostics::new();
    world.update_omega(&mut warnings);
    assert!(
        world.state().omega > 1.0 && world.state().omega.is_finite(),
        "the generator reports a frequency: {warnings:?}"
    );
    assert_eq!(
        world.dirty.block(0, Channel::Ac),
        DirtyLevel::Numeric,
        "the AC block must be queued for a numeric rebuild"
    );
    assert_eq!(world.dirty.block(0, Channel::Dc), DirtyLevel::None);

    let build = crate::solve::BuildCtx {
        dt: world.state_ref().dt,
        scheme: world.state_ref().scheme,
        omega: world.state_ref().omega,
    };
    world.ensure_numeric(build).expect("rebuilds");
    assert!(
        world.dirty.is_empty(),
        "the numeric build must consume the record"
    );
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
    netlist.connect(Id::<Element>::new(1), 0, bus1).unwrap();
    netlist.connect(Id::<Element>::new(1), 1, g1).unwrap();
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
    let source = netlist.add_element(ElementData::dynamic(Box::new(AcVoltageSource::new(
        Complex64::new(10.0, 0.0),
    ))));
    netlist.connect(source, 0, primary).unwrap();
    netlist.connect(source, 1, g2).unwrap();
    netlist.add_element(ElementData::resistor(2.0));
    netlist
        .connect(Id::<Element>::new(4), 0, secondary)
        .unwrap();
    netlist.connect(Id::<Element>::new(4), 1, g2).unwrap();

    let mut config = test_config();
    config.initial_omega = omega;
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
    let mut world = Circuit::new(config);
    world.load(netlist).expect("loads");
    world
        .advance(1e-3, Scheme::Trapezoidal, 8)
        .expect("advance");

    let extra_before = {
        let range = world.compiled.layout.elements[transformer.index() as usize]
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
        let range = world.compiled.layout.elements[transformer.index() as usize]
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

    assert!(Circuit::check(&netlist).is_empty(), "the netlist is legal");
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
    let mut world = Circuit::new(config);
    world.load(netlist).expect("loads");
    world
        .advance(1e-3, Scheme::Trapezoidal, 8)
        .expect("advances");
    let state = world.state_ref();
    assert!(state.x_dc.iter().all(|value| value.is_finite()));
    assert!(state.x_ac.iter().all(|value| value.is_finite()));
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
    let mut world = Circuit::new(test_config());
    world.load(netlist).expect("loads");
    world.advance(1e-3, Scheme::Trapezoidal, 8).expect("step");
    assert!(world
        .state_ref()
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
    // Byte-for-byte determinism of the whole product, including the K/C
    // patterns, the numbering, the resolved plans and the layouts. Debug
    // formatting covers every stored field, so a change anywhere shows up.
    assert_eq!(format!("{a:?}"), format!("{b:?}"));
    assert_eq!(a.x_len, b.x_len);
    assert_eq!(a.blocks.len(), b.blocks.len());
    assert_eq!(a.skipped_blocks, b.skipped_blocks);
    // Spot-check the semantic parts as well, so a failure points at the layer.
    for (left, right) in a.clusters.iter().zip(&b.clusters) {
        assert_eq!(left.blocks, right.blocks);
        assert_eq!(
            left.k_pattern
                .as_ref()
                .map(|pattern| pattern.entries().collect::<Vec<_>>()),
            right
                .k_pattern
                .as_ref()
                .map(|pattern| pattern.entries().collect::<Vec<_>>())
        );
    }
    for (left, right) in a.blocks.iter().zip(&b.blocks) {
        assert_eq!(left.kcl_stamps, right.kcl_stamps);
        assert_eq!(left.group_currents, right.group_currents);
    }
}

/// A dynamic element whose two connection groups can be declared in either
/// order, without changing which terminal carries which current.
#[derive(Debug)]
struct SwappedGroups {
    swap: bool,
}

impl ElementOp for SwappedGroups {
    fn fill_element_spec(&self, spec: &mut crate::model::ElementSpec) {
        use crate::model::TerminalSpec;
        spec.clear();
        spec.name = "swapped_groups".into();
        let groups: [u32; 4] = if self.swap {
            [1, 1, 0, 0]
        } else {
            [0, 0, 1, 1]
        };
        for (terminal, group) in groups.iter().enumerate() {
            spec.terminals.push(TerminalSpec::new(
                if terminal % 2 == 0 { "in" } else { "out" },
                *group,
            ));
        }
    }

    fn compile_plan(
        &self,
        _spec: &crate::model::ElementSpec,
        _ctx: PlanCtx<'_>,
        plan: &mut crate::model::ElementPlan,
    ) {
        use crate::model::spec::{PlanTerm, VarRef, VoltageEdge};
        plan.clear();
        plan.rows = 2;
        for j in 0..2u32 {
            plan.k_terms
                .push(PlanTerm::new(j, VarRef::TerminalVoltage(2 * j)));
            plan.k_terms
                .push(PlanTerm::new(j, VarRef::TerminalVoltage(2 * j + 1)));
            plan.k_terms
                .push(PlanTerm::new(j, VarRef::GroupCurrent(2 * j)));
            plan.edges
                .push(VoltageEdge::between(2 * j, 2 * j + 1, false, false));
        }
    }

    fn fill_coefficients(
        &self,
        _ctx: crate::model::StampCtx,
        plan: &crate::model::ElementPlan,
        out: &mut crate::model::Coefficients,
    ) {
        use crate::field::Complex64;
        use crate::model::{Coefficients, VarRef};
        Coefficients::prepare(out, plan);
        for (slot, term) in plan.k_terms.iter().enumerate() {
            out.k[slot] = match term.var {
                VarRef::TerminalVoltage(terminal) if terminal % 2 == 0 => Complex64::ONE,
                VarRef::TerminalVoltage(_) => Complex64::new(-1.0, 0.0),
                VarRef::GroupCurrent(_) => Complex64::new(-1.0, 0.0),
                _ => Complex64::ZERO,
            };
        }
    }

    fn sources<'a>(
        &self,
        _ctx: crate::model::SourceCtx<'a>,
    ) -> (&'a [f64], &'a crate::linalg::Mat) {
        (&[], &crate::model::ctx::EMPTY_MAT)
    }

    fn residual<'a>(
        &self,
        _ctx: crate::model::ResidualCtx<'a>,
    ) -> (&'a [f64], &'a crate::linalg::Mat, &'a crate::linalg::Mat) {
        (
            &[],
            &crate::model::ctx::EMPTY_MAT,
            &crate::model::ctx::EMPTY_MAT,
        )
    }

    fn outputs<'a>(&self, _ctx: crate::model::OutputCtx<'a>) -> (&'a [f64], &'a [Code]) {
        (&[], &[])
    }

    fn clone_box(&self) -> Box<dyn ElementOp> {
        Box::new(SwappedGroups { swap: self.swap })
    }
}

/// Group currents are carried over by terminal, not by offset: reordering the
/// connection groups must not move a current to another terminal.
#[test]
fn group_currents_are_carried_over_by_terminal() {
    use crate::config::{InitTarget, InitialValue, Segment};
    use crate::model::Channel;

    let mut netlist = Netlist::new();
    let g = reference(&mut netlist);
    let a = netlist.add_node();
    let b = netlist.add_node();
    let element = netlist.add_element(ElementData::dynamic(Box::new(SwappedGroups {
        swap: false,
    })));
    netlist.connect(element, 0, a).unwrap();
    netlist.connect(element, 1, g).unwrap();
    netlist.connect(element, 2, b).unwrap();
    netlist.connect(element, 3, g).unwrap();

    let mut config = test_config();
    config.init = InitialPlan {
        channels: [true, false],
        values: vec![
            InitialValue {
                channel: Some(Channel::Dc),
                target: InitTarget::Element(element),
                segment: Segment::GroupCurrent,
                index: 0,
                value: 2.0,
            },
            InitialValue {
                channel: Some(Channel::Dc),
                target: InitTarget::Element(element),
                segment: Segment::GroupCurrent,
                index: 2,
                value: -3.0,
            },
        ],
    };
    let mut world = Circuit::new(config);
    world.load(netlist).expect("loads");

    let slot_of = |world: &Circuit, terminal: u32| -> usize {
        let compiled = &world.compiled.element(element).expect("element");
        let slots = compiled.slots.per_channel[Channel::Dc.index()]
            .as_ref()
            .expect("dc block");
        let local = compiled.terminal_current_local[terminal as usize].expect("carrier");
        slots.group_current.start as usize + local as usize
    };
    assert_eq!(world.state_ref().x_dc[slot_of(&world, 0)], 2.0);
    assert_eq!(world.state_ref().x_dc[slot_of(&world, 2)], -3.0);
    let old_local_0 = world
        .compiled
        .element(element)
        .unwrap()
        .terminal_current_local[0]
        .unwrap();

    // Same terminals, swapped connection-group ids. Relabelling keeps the
    // declaration's partition signature, so the edit itself is not graded as
    // structural; add a real structural edit to force a recompilation (and
    // hence a fresh numbering order).
    world
        .modify_element(
            element,
            ElementData::dynamic(Box::new(SwappedGroups { swap: true })),
        )
        .expect("modify");
    let extra = world.add_element(ElementData::resistor(10.0)).expect("add");
    world.connect(extra, 0, a).expect("connect");
    world.connect(extra, 1, g).expect("connect");
    let report = world.finish_edits().expect("commit");
    assert!(report.structure_changed, "the extra element is structural");

    let new_local_0 = world
        .compiled
        .element(element)
        .unwrap()
        .terminal_current_local[0]
        .unwrap();
    assert_ne!(
        old_local_0, new_local_0,
        "the test must actually reorder the group currents"
    );
    assert_eq!(
        world.state_ref().x_dc[slot_of(&world, 0)],
        2.0,
        "the current of terminal 0 moved"
    );
    assert_eq!(
        world.state_ref().x_dc[slot_of(&world, 2)],
        -3.0,
        "the current of terminal 2 moved"
    );
}

/// A dynamic interface element that violates its declaration in exactly one
/// evaluation, used to check the runtime fallback for CORE-007/CORE-006.
#[derive(Debug, Clone, Copy)]
enum BrokenEvaluation {
    /// Declares a residual but returns none.
    Residual,
    /// Declares an interface source column but returns no source values.
    Sources,
}

#[derive(Debug)]
struct BrokenInterface {
    broken: BrokenEvaluation,
}

impl ElementOp for BrokenInterface {
    fn fill_element_spec(&self, spec: &mut crate::model::ElementSpec) {
        use crate::model::spec::{InterfaceUnknown, TerminalSpec};
        spec.clear();
        spec.name = "broken_interface".into();
        spec.terminals.push(TerminalSpec::new("a", 0));
        spec.terminals.push(TerminalSpec::new("b", 0));
        spec.unknowns.push(InterfaceUnknown::real("x"));
    }

    fn compile_plan(
        &self,
        _spec: &crate::model::ElementSpec,
        _ctx: PlanCtx<'_>,
        plan: &mut crate::model::ElementPlan,
    ) {
        use crate::model::spec::{PlanTerm, SourceColumn, VarRef, VoltageEdge};
        plan.clear();
        plan.rows = 1;
        plan.k_terms
            .push(PlanTerm::new(0, VarRef::TerminalVoltage(0)));
        plan.k_terms
            .push(PlanTerm::new(0, VarRef::TerminalVoltage(1)));
        plan.k_terms.push(PlanTerm::new(0, VarRef::GroupCurrent(0)));
        plan.edges.push(VoltageEdge::between(0, 1, false, false));
        if matches!(self.broken, BrokenEvaluation::Sources) {
            plan.rhs.push(SourceColumn::interface(0));
        }
    }

    fn fill_coefficients(
        &self,
        _ctx: crate::model::StampCtx,
        plan: &crate::model::ElementPlan,
        out: &mut crate::model::Coefficients,
    ) {
        use crate::field::Complex64;
        crate::model::Coefficients::prepare(out, plan);
        out.k[0] = Complex64::ONE;
        out.k[1] = Complex64::new(-1.0, 0.0);
        out.k[2] = Complex64::new(-1.0, 0.0);
    }

    fn sources<'a>(
        &self,
        _ctx: crate::model::SourceCtx<'a>,
    ) -> (&'a [f64], &'a crate::linalg::Mat) {
        (&[], &crate::model::ctx::EMPTY_MAT)
    }

    fn residual<'a>(
        &self,
        _ctx: crate::model::ResidualCtx<'a>,
    ) -> (&'a [f64], &'a crate::linalg::Mat, &'a crate::linalg::Mat) {
        (
            &[],
            &crate::model::ctx::EMPTY_MAT,
            &crate::model::ctx::EMPTY_MAT,
        )
    }

    fn outputs<'a>(&self, _ctx: crate::model::OutputCtx<'a>) -> (&'a [f64], &'a [Code]) {
        (&[], &[])
    }

    fn clone_box(&self) -> Box<dyn ElementOp> {
        Box::new(BrokenInterface {
            broken: self.broken,
        })
    }
}

fn broken_interface_world(broken: BrokenEvaluation) -> Circuit {
    let mut netlist = Netlist::new();
    let g = reference(&mut netlist);
    let a = netlist.add_node();
    let element = netlist.add_element(ElementData::dynamic(Box::new(BrokenInterface { broken })));
    netlist.connect(element, 0, a).unwrap();
    netlist.connect(element, 1, g).unwrap();
    let mut config = test_config();
    config.init = InitialPlan {
        channels: [true, false],
        values: Vec::new(),
    };
    let mut world = Circuit::new(config);
    world.load(netlist).expect("loads");
    world
}

#[test]
fn an_element_with_a_missing_residual_is_rejected() {
    let mut world = broken_interface_world(BrokenEvaluation::Residual);
    let error = world
        .advance(1e-3, Scheme::Trapezoidal, 8)
        .expect_err("a short residual must fail the step");
    assert!(
        error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::ElementContractViolation),
        "{error:?}"
    );
    assert_eq!(
        world.state().step_count,
        0,
        "a rejected step does not advance"
    );
}

#[test]
fn an_element_with_missing_source_values_is_rejected() {
    let mut world = broken_interface_world(BrokenEvaluation::Sources);
    let error = world
        .advance(1e-3, Scheme::Trapezoidal, 8)
        .expect_err("a short source slice must fail the step");
    assert!(
        error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::ElementContractViolation),
        "{error:?}"
    );
    assert_eq!(
        world.state().step_count,
        0,
        "a rejected step does not advance"
    );
}

/// A dynamic element with an interface source column but no interface
/// unknowns: its source values must still be evaluated (and folded into `y`),
/// even though the Newton loop itself has nothing to solve.
#[derive(Debug)]
struct ConstantInterfaceSource;

impl ElementOp for ConstantInterfaceSource {
    fn fill_element_spec(&self, spec: &mut crate::model::ElementSpec) {
        use crate::model::spec::TerminalSpec;
        spec.clear();
        spec.name = "constant_interface_source".into();
        spec.terminals.push(TerminalSpec::new("a", 0));
        spec.terminals.push(TerminalSpec::new("b", 0));
    }

    fn compile_plan(
        &self,
        _spec: &crate::model::ElementSpec,
        ctx: PlanCtx<'_>,
        plan: &mut crate::model::ElementPlan,
    ) {
        use crate::model::spec::{PlanTerm, SourceColumn, VarRef};
        plan.clear();
        plan.rows = 1;
        plan.k_terms.push(PlanTerm::new(0, VarRef::GroupCurrent(0)));
        if ctx.channel == Channel::Dc {
            let mut column = SourceColumn::interface(0);
            column.coeff = -1.0;
            plan.rhs.push(column);
        }
    }

    fn fill_coefficients(
        &self,
        _ctx: crate::model::StampCtx,
        plan: &crate::model::ElementPlan,
        out: &mut crate::model::Coefficients,
    ) {
        crate::model::Coefficients::prepare(out, plan);
        out.k[0] = crate::field::Complex64::ONE;
    }

    fn sources<'a>(&self, ctx: crate::model::SourceCtx<'a>) -> (&'a [f64], &'a crate::linalg::Mat) {
        let work = ctx.work;
        // `z = 1`: one ampere injected into the DC network (no unknowns).
        work.z[0] = 1.0;
        work.dgdu = crate::linalg::Mat::zeros(1, 0);
        (&work.z, &work.dgdu)
    }

    fn residual<'a>(
        &self,
        _ctx: crate::model::ResidualCtx<'a>,
    ) -> (&'a [f64], &'a crate::linalg::Mat, &'a crate::linalg::Mat) {
        (
            &[],
            &crate::model::ctx::EMPTY_MAT,
            &crate::model::ctx::EMPTY_MAT,
        )
    }

    fn outputs<'a>(&self, _ctx: crate::model::OutputCtx<'a>) -> (&'a [f64], &'a [Code]) {
        (&[], &[])
    }

    fn clone_box(&self) -> Box<dyn ElementOp> {
        Box::new(ConstantInterfaceSource)
    }
}

#[test]
fn an_interface_source_without_unknowns_is_still_evaluated() {
    let mut netlist = Netlist::new();
    let g = reference(&mut netlist);
    let a = netlist.add_node();
    let source = netlist.add_element(ElementData::dynamic(Box::new(ConstantInterfaceSource)));
    netlist.connect(source, 0, a).unwrap();
    netlist.connect(source, 1, g).unwrap();
    netlist.add_element(ElementData::resistor(1.0));
    netlist.connect(Id::<Element>::new(1), 0, a).unwrap();
    netlist.connect(Id::<Element>::new(1), 1, g).unwrap();

    let mut world = Circuit::new(test_config());
    world.load(netlist).expect("loads");
    assert_eq!(world.compiled.layout.n_u, 0, "no interface unknowns");
    assert_eq!(world.compiled.layout.n_z, 1, "one interface source slot");
    world.advance(1e-3, Scheme::Trapezoidal, 8).expect("step");

    let slot = world.compiled.layout.nodes[a.index() as usize]
        .expect("node")
        .voltage[crate::model::Channel::Dc.index()]
    .expect("node voltage slot") as usize;
    let voltage = world.state_ref().x_dc[slot];
    assert!(
        (voltage - 1.0).abs() < 1e-9,
        "the source value was not applied: V = {voltage}"
    );
}
