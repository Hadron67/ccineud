//! `IT-BIND` / fault-injection tail of M2: rejected commits, pending edits,
//! compaction and tampered ownership tables.

use ccineud_common::proto::{CmdOp, ObjId, RuntimeOp};
use ccineud_common::registry::{
    ConductorType, DiagramPos, ElementDef, Key, ParamSet, TileRect,
};
use ccineud_main::model::line_groups::LineMode;
use ccineud_main::testkit::{PartRef, UnitRef};
use ccineud_testkit::{Fixture, Harness, NewFileSpec};
use ccineud_util::Id;

fn def_of(registry: &ccineud_common::registry::Registry, key: &str) -> Id<ElementDef> {
    *registry
        .by_key
        .get(&Key::new(key))
        .unwrap_or_else(|| panic!("{key}"))
}

fn place_op(
    registry: &ccineud_common::registry::Registry,
    def: Id<ElementDef>,
    rect: TileRect,
    diagram: (DiagramPos, u8),
) -> CmdOp {
    let preset = registry
        .element_def(def)
        .expect("definition")
        .presets
        .first()
        .expect("preset")
        .clone();
    CmdOp::Place {
        def,
        preset: 0,
        diagram: Some(diagram),
        map: (rect, 0),
        dims: preset.dims,
        params: preset.params,
        states: preset.states,
        group: None,
        name: String::new(),
    }
}

fn line_op(registry: &ccineud_common::registry::Registry, a: ObjId, b: ObjId) -> CmdOp {
    CmdOp::DrawLine {
        a,
        b,
        def: def_of(registry, "element.line.overhead"),
        conductor: ConductorType(0),
        route: Vec::new(),
        params: ParamSet::default(),
    }
}

fn fresh() -> (Harness, ccineud_common::proto::DocId) {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    (harness, doc)
}

#[test]
fn it_ops_020_a_rejected_commit_keeps_the_edit_and_recovers() {
    let (mut harness, doc) = fresh();
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    let first = place_op(
        &registry,
        bus,
        TileRect::new(100, 100, 8, 2),
        (DiagramPos::new(0, 0), 0),
    );
    harness.session_mut(doc).force_core_invalid(true);
    let ack = harness.cmd(doc, &[first]);
    assert!(ack.error.is_none(), "the edit itself is accepted");
    assert_eq!(harness.session(doc).world.model.counts().0, 1);
    assert_eq!(
        harness.session(doc).world.run.solver,
        ccineud_main::game::SolverState::CoreInvalid
    );
    assert!(
        harness.session(doc).world.sim.core.state().edits_pending,
        "the rejected commit leaves the core editing"
    );
    assert_eq!(
        harness.doc_state(doc),
        ccineud_common::proto::DocState::CoreInvalid
    );

    // The next successful edit commits the accumulated edits and clears the
    // state.
    let second = place_op(
        &registry,
        bus,
        TileRect::new(140, 100, 8, 2),
        (DiagramPos::new(60, 0), 0),
    );
    let ack = harness.cmd(doc, &[second]);
    assert!(ack.error.is_none());
    let session = harness.session(doc);
    assert_eq!(session.world.run.solver, ccineud_main::game::SolverState::Ok);
    assert!(!session.world.sim.core.state().edits_pending);
    assert_eq!(session.world.model.counts().0, 2);
    assert!(session.binding_report().valid);
    assert!(session.rebuild_and_compare().equal);
    assert_eq!(harness.doc_state(doc), ccineud_common::proto::DocState::Running);
}

#[test]
fn it_ops_021_a_pending_edit_is_reported_and_commits_later() {
    let (mut harness, doc) = fresh();
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    harness.session_mut(doc).set_pending_edit(true);
    let ack = harness.cmd(
        doc,
        &[place_op(
            &registry,
            bus,
            TileRect::new(100, 100, 8, 2),
            (DiagramPos::new(0, 0), 0),
        )],
    );
    assert!(ack.error.is_none());
    let session = harness.session(doc);
    assert!(session.world.sim.core.state().edits_pending);
    assert_eq!(session.world.run.solver, ccineud_main::game::SolverState::Ok);
    assert_eq!(session.world.model.counts().0, 1);

    // A normal commit finishes the pending edits.
    let ack = harness.cmd(
        doc,
        &[place_op(
            &registry,
            bus,
            TileRect::new(140, 100, 8, 2),
            (DiagramPos::new(60, 0), 0),
        )],
    );
    assert!(ack.error.is_none());
    let session = harness.session(doc);
    assert!(!session.world.sim.core.state().edits_pending);
    assert_eq!(session.world.model.counts().0, 2);
    assert!(session.binding_report().valid);
    assert!(session.rebuild_and_compare().equal);
    assert_eq!(harness.doc_state(doc), ccineud_common::proto::DocState::Running);
}

#[test]
fn it_bind_006_tampered_binding_fields_are_reported() {
    // Part handle out of range.
    {
        let (mut harness, doc) = fresh();
        let registry = harness.registry().clone();
        let breaker = def_of(&registry, "element.breaker");
        let mut sim = harness.sim(doc);
        let outcome = sim.apply(&[place_op(
            &registry,
            breaker,
            TileRect::new(100, 100, 2, 2),
            (DiagramPos::new(0, 0), 0),
        )]);
        assert!(outcome.error.is_none());
        assert!(sim.binding().valid);
        drop(sim);
        let session = harness.session_mut(doc);
        let unit = session
            .world
            .sim
            .assembly
            .binding
            .units
            .iter_mut()
            .find(|unit| !unit.parts.is_empty())
            .expect("a unit with parts");
        unit.parts[0].1 = ccineud_core::ids::ElementId::new(9_999);
        let report = harness.session(doc).binding_report();
        assert!(!report.valid);
        assert!(report.problems.iter().any(|problem| problem.check == "asm.part"));
    }

    // Duplicate unit.
    {
        let (mut harness, doc) = fresh();
        let registry = harness.registry().clone();
        let bus = def_of(&registry, "element.bus");
        let mut sim = harness.sim(doc);
        assert!(sim
            .apply(&[place_op(
                &registry,
                bus,
                TileRect::new(100, 100, 8, 2),
                (DiagramPos::new(0, 0), 0),
            )])
            .error
            .is_none());
        drop(sim);
        let session = harness.session_mut(doc);
        let duplicate = session
            .world
            .sim
            .assembly
            .binding
            .units
            .first()
            .expect("a unit")
            .clone();
        session.world.sim.assembly.binding.units.push(duplicate);
        let report = harness.session(doc).binding_report();
        assert!(!report.valid);
        assert!(report.problems.iter().any(|problem| problem.check == "bind.unit"));
    }

    // A missing element unit.
    {
        let (mut harness, doc) = fresh();
        let registry = harness.registry().clone();
        let bus = def_of(&registry, "element.bus");
        let mut sim = harness.sim(doc);
        assert!(sim
            .apply(&[place_op(
                &registry,
                bus,
                TileRect::new(100, 100, 8, 2),
                (DiagramPos::new(0, 0), 0),
            )])
            .error
            .is_none());
        drop(sim);
        let session = harness.session_mut(doc);
        let index = session
            .world
            .sim
            .assembly
            .binding
            .units
            .iter()
            .position(|unit| matches!(unit.unit, ccineud_main::assemble::UnitKey::Element(_)))
            .expect("element unit");
        session.world.sim.assembly.binding.units.remove(index);
        let report = harness.session(doc).binding_report();
        assert!(!report.valid);
        assert!(report.problems.iter().any(|problem| problem.check == "bind.unit"));
    }

    // A line-group unit with no recognised group.
    {
        let (mut harness, doc) = fresh();
        let registry = harness.registry().clone();
        let bus = def_of(&registry, "element.bus");
        let breaker = def_of(&registry, "element.breaker");
        let mut sim = harness.sim(doc);
        assert!(sim
            .apply(&[
                place_op(&registry, bus, TileRect::new(100, 100, 8, 2), (DiagramPos::new(0, 0), 0)),
                place_op(
                    &registry,
                    breaker,
                    TileRect::new(140, 100, 2, 2),
                    (DiagramPos::new(80, 0), 0),
                ),
            ])
            .error
            .is_none());
        let (a, b) = {
            let model = &sim.world().model;
            let bus_handle = match model.obj(
                model
                    .elements()
                    .find(|(_, element)| element.def == bus)
                    .map(|(handle, _)| model.element_id(handle).expect("id"))
                    .expect("bus"),
            ) {
                Some(ccineud_main::id::ObjSlot::Element(handle)) => handle,
                other => panic!("bus expected: {other:?}"),
            };
            let breaker_handle = match model.obj(
                model
                    .elements()
                    .find(|(_, element)| element.def == breaker)
                    .map(|(handle, _)| model.element_id(handle).expect("id"))
                    .expect("breaker"),
            ) {
                Some(ccineud_main::id::ObjSlot::Element(handle)) => handle,
                other => panic!("breaker expected: {other:?}"),
            };
            (
                model.pin_id(model.element(bus_handle).expect("bus").ports[0]).expect("pin"),
                model
                    .pin_id(model.element(breaker_handle).expect("breaker").ports[0])
                    .expect("pin"),
            )
        };
        let line = line_op(&registry, a, b);
        assert!(sim.apply(&[line]).error.is_none());
        drop(sim);
        let session = harness.session_mut(doc);
        // A group unit keyed by a line the model does not know is stale.
        session.world.sim.assembly.binding.units.push(
            ccineud_main::assemble::UnitBinding {
                unit: ccineud_main::assemble::UnitKey::LineGroup(Id::new(9_999)),
                nodes: Vec::new(),
                parts: Vec::new(),
            },
        );
        let report = harness.session(doc).binding_report();
        assert!(!report.valid);
        assert!(report.problems.iter().any(|problem| problem.check == "bind.group"));
    }

    // Earth and grounding sharing one node.
    {
        let (mut harness, doc) = fresh();
        let session = harness.session_mut(doc);
        session.world.sim.assembly.binding.ground = session.world.sim.assembly.binding.earth;
        let report = harness.session(doc).binding_report();
        assert!(!report.valid);
        assert!(report.problems.iter().any(|problem| problem.check == "asm.global"));
    }
}

#[test]
fn it_bind_009_element_rebuild_keeps_the_group_part_keys() {
    let (mut harness, doc) = fresh();
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    let breaker = def_of(&registry, "element.breaker");
    let mut sim = harness.sim(doc);
    assert!(sim
        .apply(&[
            place_op(&registry, bus, TileRect::new(100, 100, 8, 2), (DiagramPos::new(0, 0), 0)),
            place_op(
                &registry,
                breaker,
                TileRect::new(140, 100, 2, 2),
                (DiagramPos::new(80, 0), 0),
            ),
        ])
        .error
        .is_none());
    let (bus_obj, a, b) = {
        let model = &sim.world().model;
        let bus_obj = model
            .elements()
            .find(|(_, element)| element.def == bus)
            .map(|(handle, _)| model.element_id(handle).expect("id"))
            .expect("bus");
        let breaker_obj = model
            .elements()
            .find(|(_, element)| element.def == breaker)
            .map(|(handle, _)| model.element_id(handle).expect("id"))
            .expect("breaker");
        let pin = |obj: ObjId, port: usize| -> ObjId {
            let handle = match model.obj(obj) {
                Some(ccineud_main::id::ObjSlot::Element(handle)) => handle,
                other => panic!("element expected: {other:?}"),
            };
            model
                .pin_id(model.element(handle).expect("element").ports[port])
                .expect("pin")
        };
        (bus_obj, pin(bus_obj, 0), pin(breaker_obj, 0))
    };
    assert!(sim.apply(&[line_op(&registry, a, b)]).error.is_none());
    let before = sim.assembly();
    let group = before.groups.first().expect("group").clone();
    let unit_parts: Vec<PartRef> = before
        .units
        .iter()
        .find(|unit| unit.unit == UnitRef::LineGroup(group.lead))
        .expect("group unit")
        .parts
        .iter()
        .map(|(part, _)| *part)
        .collect();

    // Rebuilding the bus reconnects the group terminals; the part keys stay as
    // long as the mode does not flip (the move stays below the 1 km threshold).
    assert!(sim
        .apply(&[CmdOp::MoveMap {
            obj: bus_obj,
            tiles: TileRect::new(100, 102, 8, 2),
            rot: 0,
        }])
        .error
        .is_none());
    let after = sim.assembly();
    let after_parts: Vec<PartRef> = after
        .units
        .iter()
        .find(|unit| unit.unit == UnitRef::LineGroup(group.lead))
        .expect("group unit")
        .parts
        .iter()
        .map(|(part, _)| *part)
        .collect();
    assert_eq!(after_parts, unit_parts);
    assert!(sim.binding().valid);
    assert!(sim.rebuild_and_compare().equal);
}

#[test]
fn it_bind_007_paused_compaction_rewrites_handles() {
    let (mut harness, doc) = fresh();
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    // Place eight buses, then delete four to build >25% holes.
    let mut sim = harness.sim(doc);
    let mut placed = Vec::new();
    for index in 0..8i32 {
        let x = 100 + index * 40;
        let outcome = sim.apply(&[place_op(
            &registry,
            bus,
            TileRect::new(x, 100, 8, 2),
            (DiagramPos::new(index * 60, 0), 0),
        )]);
        assert!(outcome.error.is_none(), "{:?}", outcome.error);
        let created = outcome
            .created()
            .into_iter()
            .find(|reference| reference.kind == ccineud_common::proto::ObjKind::Element)
            .expect("element created");
        placed.push(created.obj);
    }
    for obj in placed.iter().take(4) {
        let outcome = sim.apply(&[CmdOp::Remove { obj: *obj }]);
        assert!(outcome.error.is_none());
    }
    assert_eq!(sim.world().model.counts().0, 4);
    drop(sim);

    // Pause the document; the tick loop compacts it.
    let ack = harness.ops(doc, &[RuntimeOp::SetPaused { paused: true }]);
    assert!(ack.error.is_none());
    harness.tick();
    harness.tick();
    let session = harness.session(doc);
    let netlist = session.core().netlist();
    assert_eq!(
        netlist.nodes.capacity(),
        netlist.nodes.len() as usize,
        "node slots are compacted"
    );
    assert_eq!(
        netlist.elements.capacity(),
        netlist.elements.len() as usize,
        "element slots are compacted"
    );
    assert!(session.binding_report().valid);
    assert!(session.rebuild_and_compare().equal);
    assert!(!session.world.sim.core.state().edits_pending);
    // A second pass is a no-op.
    assert!(!harness.session_mut(doc).maybe_compact());

    // Compaction is refused while edits are pending.
    harness.session_mut(doc).set_pending_edit(true);
    let mut sim = harness.sim(doc);
    let outcome = sim.apply(&[place_op(
        &registry,
        bus,
        TileRect::new(100, 300, 8, 2),
        (DiagramPos::new(0, 0), 0),
    )]);
    assert!(outcome.error.is_none());
    assert!(sim.world().sim.core.state().edits_pending);
    drop(sim);
    assert_eq!(
        harness.session_mut(doc).compact(),
        Err(ccineud_common::proto::ErrorCode::EDITS_PENDING)
    );
}

#[test]
fn it_line_032_random_group_matrices_are_symmetric_and_positive_definite() {
    use ccineud_core::linalg::Mat;
    use ccineud_main::model::line_groups::{Conductor, LineGroup, RouteShape};
    use ccineud_testkit::Rng;

    fn positive_definite(matrix: &Mat) -> bool {
        let n = matrix.rows as usize;
        assert_eq!(matrix.rows, matrix.cols);
        let mut lower = vec![0.0f64; n * n];
        for row in 0..n {
            for column in 0..=row {
                let mut sum = matrix.data[row * n + column];
                for k in 0..column {
                    sum -= lower[row * n + k] * lower[column * n + k];
                }
                if row == column {
                    if !(sum > 1.0e-18) {
                        return false;
                    }
                    lower[row * n + column] = sum.sqrt();
                } else {
                    lower[row * n + column] = sum / lower[column * n + column];
                }
            }
        }
        true
    }

    let mut rng = Rng::new(0x11_7e_5700);
    for _case in 0..1000 {
        let n = 1 + rng.below(8) as usize;
        let length_km = 0.01 + rng.next_u64() as f64 / u64::MAX as f64 * 500.0;
        // With `C = (1 - kc) D - kc sqrt(D) 11^T sqrt(D)` the capacitance is
        // positive definite only while `kc < 1 / (n + 1)`; the inductance
        // (`+` sign) is positive definite for every `kx < 1`.
        let kc_limit = 1.0 / (n as u64 + 1) as f64;
        let rows: Vec<Conductor> = (0..n)
            .map(|_| Conductor {
                r0: 0.01 + rng.next_u64() as f64 / u64::MAX as f64,
                x0: 0.01 + rng.next_u64() as f64 / u64::MAX as f64,
                c0: 1.0e-10 + rng.next_u64() as f64 / u64::MAX as f64 * 1.0e-6,
                kx: rng.next_u64() as f64 / u64::MAX as f64 * 0.99,
                kc: rng.next_u64() as f64 / u64::MAX as f64 * kc_limit * 0.99,
                ampacity: 500.0,
                sag_ratio: 0.03,
                mutual_min_km: 1.0,
            })
            .collect();
        let group = LineGroup {
            lead: Id::new(0),
            members: (0..n as u32).map(|index| Id::new(index)).collect(),
            anchors: [Id::new(0), Id::new(1)],
            route_key: vec![RouteShape::Tower(0)],
            length_km,
            mode: LineMode::Mutual,
            ends: (0..n)
                .map(|_| (Id::new(0), Id::new(1)))
                .collect(),
            conductors: rows.clone(),
        };
        let (r, inductance, capacitance) = ccineud_main::assemble::group_matrices(&group);
        assert_eq!(r.len(), n);
        for (index, value) in r.iter().enumerate() {
            assert_eq!(*value, (rows[index].r0 * length_km).max(1.0e-6));
            assert!(value.is_finite() && *value > 0.0);
        }
        let omega = std::f64::consts::TAU * 50.0;
        let kx = rows.iter().map(|row| row.kx).fold(f64::INFINITY, f64::min);
        let kc = rows.iter().map(|row| row.kc).fold(f64::INFINITY, f64::min);
        let l_diag: Vec<f64> = rows.iter().map(|row| row.x0 * length_km / omega).collect();
        let c_diag: Vec<f64> = rows
            .iter()
            .map(|row| row.c0 * length_km / 2.0)
            .collect();
        for row in 0..n {
            for column in 0..n {
                let l_expected = if row == column {
                    l_diag[row]
                } else {
                    kx * (l_diag[row] * l_diag[column]).sqrt()
                };
                let c_expected = if row == column {
                    c_diag[row]
                } else {
                    -kc * (c_diag[row] * c_diag[column]).sqrt()
                };
                let l_value = inductance.data[row * n + column];
                let c_value = capacitance.data[row * n + column];
                assert!(
                    (l_value - l_expected).abs() <= 1.0e-9 * l_expected.abs().max(1.0),
                    "L[{row},{column}] {l_value} vs {l_expected}"
                );
                assert!(
                    (c_value - c_expected).abs() <= 1.0e-9 * c_expected.abs().max(1.0e-12),
                    "C[{row},{column}] {c_value} vs {c_expected}"
                );
            }
        }
        assert!(positive_definite(&inductance), "L is not positive definite");
        assert!(positive_definite(&capacitance), "C is not positive definite");
    }
}
