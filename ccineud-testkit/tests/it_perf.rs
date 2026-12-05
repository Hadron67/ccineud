//! `IT-PERF`: scale and long-run probes.
//!
//! Every test here is `#[ignore]`; the PR stage runs the regular suites. The
//! assertions are bounded (counts, monotonic time, ring capacity) rather than
//! machine-specific latencies, so the same cases can run on any reference
//! machine without flaky failures.

use std::time::{Duration, Instant};

use ccineud_common::proto::{CmdOp, DocId, ObjKind, RenderMsg, RuntimeOp};
use ccineud_common::registry::{ChunkKey, DiagramPos, Key, TileRect};
use ccineud_testkit::{Fixture, Harness, NewFileSpec, Scenario};

fn minimal_world() -> (Harness, DocId) {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let mut scenario = Scenario::new(&mut harness, doc);
    let a = scenario.element(
        "element.minimal",
        TileRect::new(0, 0, 2, 1),
        (DiagramPos::new(0, 0), 0),
    );
    let ground = scenario.element(
        "element.grounding.minimal",
        TileRect::new(0, 4, 1, 1),
        (DiagramPos::new(0, 40), 0),
    );
    scenario.line(a, 1, ground, 0, "line.minimal", 0);
    (harness, doc)
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_002_high_speed_advances_without_truncation() {
    let (mut harness, doc) = minimal_world();
    let ack = harness.ops(doc, &[RuntimeOp::SetSpeed { speed: 600 }]);
    assert!(ack.error.is_none());
    // 10 wall seconds at 600x is roughly 6000 simulation seconds; the step
    // budget is not truncated per tick.
    harness.tick_many(600, 1.0 / 60.0);
    let run = &harness.session(doc).world.run;
    assert!(run.sim_time >= 5_900.0, "sim time {}", run.sim_time);
    assert!(run.sim_time <= 6_100.0, "sim time {}", run.sim_time);
    assert!(run.sim_time.is_finite());
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_006_plan_cache_is_keyed_by_definition_and_dims() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let before = harness.debug().docs.first().map(|doc| doc.plans).unwrap_or(0);
    let mut scenario = Scenario::new(&mut harness, doc);
    for index in 0..5 {
        scenario.element(
            "element.bus",
            TileRect::new(100 + index * 10, 100, 8, 2),
            (DiagramPos::new(index * 60, 0), 0),
        );
    }
    let after = harness.debug().docs.first().map(|doc| doc.plans).unwrap_or(0);
    assert_eq!(before, 0, "the empty document already has plans");
    assert_eq!(
        after, 1,
        "five instances with the same (definition, dims) must share one plan"
    );
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_012_one_hour_simulation_keeps_the_rings_bounded() {
    let (mut harness, doc) = minimal_world();
    let summary = harness.sim(doc).advance(3600.0);
    assert!(summary.steps > 0);
    assert!((harness.session(doc).world.run.sim_time - 3600.0).abs() < 1.0);
    let run = &harness.session(doc).world.run;
    assert!(run.history.len() <= 600, "history has {} samples", run.history.len());
    assert!(run.log.len() <= 256, "log has {} entries", run.log.len());
    harness.assert_invariants();
}

/// One `Place` for a fixture definition, using its first preset.
fn place_op(harness: &Harness, key: &str, map: TileRect, diagram: DiagramPos) -> CmdOp {
    let registry = harness.registry();
    let def = *registry
        .by_key
        .get(&Key::new(key))
        .unwrap_or_else(|| panic!("definition {key}"));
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
        diagram: Some((diagram, 0)),
        map: (map, 0),
        dims: preset.dims,
        params: preset.params,
        states: preset.states,
        group: None,
        name: String::new(),
    }
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_005_place_and_remove_cycles_keep_the_arenas_bounded() {
    let (mut harness, doc) = minimal_world();
    let baseline = harness.debug().docs[0].counts;
    let next_before = harness.session(doc).world.model.next_obj;
    let place = place_op(
        &harness,
        "element.minimal",
        TileRect::new(400, 400, 2, 1),
        DiagramPos::new(0, 0),
    );

    // Ten thousand cycles through the shared edit path: each cycle adds an
    // element (and its pins) and removes it again. Only occupied slots matter;
    // the arenas may keep holes.
    {
        let mut sim = harness.sim(doc);
        for cycle in 0..10_000 {
            let placed = sim.apply(std::slice::from_ref(&place));
            assert!(
                placed.error.is_none(),
                "cycle {cycle}: the placement failed: {:?}",
                placed.error
            );
            let obj = placed
                .created()
                .into_iter()
                .find(|created| created.kind == ObjKind::Element)
                .unwrap_or_else(|| panic!("cycle {cycle}: no element was created"))
                .obj;
            let removed = sim.apply(&[CmdOp::Remove { obj }]);
            assert!(
                removed.error.is_none(),
                "cycle {cycle}: the removal failed: {:?}",
                removed.error
            );
        }
    }

    assert_eq!(
        harness.debug().docs[0].counts,
        baseline,
        "the occupied slots did not return to the baseline"
    );
    assert!(
        harness.session(doc).world.model.next_obj > next_before,
        "the object id counter did not advance"
    );
    harness.assert_invariants();
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_009_high_dimension_assembly_stays_linear() {
    let mut harness = Harness::new(Fixture::stress());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.stress"));
    let started = Instant::now();
    {
        let mut scenario = Scenario::new(&mut harness, doc);
        for index in 0..8 {
            let big = scenario.element(
                "element.stress",
                TileRect::new(index * 40, 0, 32, 4),
                (DiagramPos::new(index * 100, 0), 0),
            );
            let handle = scenario.element_handle(big).expect("stress element");
            // No capacity constant truncates the fixed ports.
            assert_eq!(
                scenario.model().element(handle).expect("element").ports.len(),
                128
            );
        }
    }
    let elapsed = started.elapsed();
    // A quadratic cliff would blow past this; the bound is deliberately loose
    // and only guards against accidental O(n^2) assembly.
    assert!(
        elapsed < Duration::from_secs(30),
        "eight 128-port elements took {elapsed:?}"
    );
    harness.assert_invariants();
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_010_ten_thousand_messages_are_consumed_in_order() {
    let (mut harness, doc) = minimal_world();
    let sim_before = harness.session(doc).world.run.sim_time;
    for index in 0..10_000u32 {
        harness.push_render(&RenderMsg::DocUi {
            doc,
            blob: vec![index as u8],
        });
    }
    // A request queued behind the flood is still answered in the same order:
    // the trailing `DocUi` blob wins and the batch is acknowledged.
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetGroup {
            members: Vec::new(),
            group: None,
        }],
    );
    assert!(ack.error.is_none(), "the trailing batch failed: {:?}", ack.error);
    assert_eq!(
        harness.session(doc).world.ui_blob,
        vec![(10_000u32 - 1) as u8],
        "a `DocUi` message was lost or reordered"
    );
    // Draining the inbox must not stall the clock once it is empty.
    harness.tick_many(12, 1.0 / 60.0);
    assert!(
        harness.session(doc).world.run.sim_time > sim_before,
        "the simulation did not advance after draining the inbox"
    );
    harness.assert_invariants();
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_011_large_terrain_requests_are_budgeted() {
    let (mut harness, doc) = minimal_world();
    let visible: Vec<ChunkKey> = (0..1000).map(|x| ChunkKey::new(x, 0)).collect();
    let req = harness.peek_request();
    harness.push_render(&RenderMsg::TerrainRequest {
        doc,
        req,
        focus: ChunkKey::new(0, 0),
        visible,
    });

    let start = harness.peer().terrain_events().len();
    let sim_before = harness.session(doc).world.run.sim_time;
    let mut per_tick = Vec::new();
    let mut delivered = 0usize;
    let mut ticks = 0usize;
    for _ in 0..600 {
        let before = harness.peer().terrain_events().len();
        harness.tick();
        ticks += 1;
        let pushed = harness.peer().terrain_events().len() - before;
        per_tick.push(pushed);
        delivered = harness.peer().terrain_events().len() - start;
        if delivered >= 1000 {
            break;
        }
    }
    assert_eq!(
        per_tick.iter().copied().max().unwrap_or(0),
        2,
        "the per-tick terrain budget was not honoured"
    );
    assert!(
        delivered >= 1000,
        "only {delivered} of 1000 requested chunks were delivered"
    );
    assert!(
        harness.session(doc).world.terrain.loaded_len() >= 1000,
        "the terrain cache did not keep the delivered chunks"
    );
    // Terrain work is interleaved with the simulation instead of blocking it:
    // at 1x the document runs about one simulation second per wall second.
    let sim_time = harness.session(doc).world.run.sim_time;
    let wall = ticks as f64 / 60.0;
    assert!(
        sim_time - sim_before >= wall * 0.9,
        "terrain loading blocked the simulation: {sim_time} after {wall} wall seconds"
    );
    harness.assert_invariants();
}

// ---------------------------------------------------------------------------
// IT-PERF-001/003/004/008: target-scale world, large table, large file, compact
// ---------------------------------------------------------------------------

/// The documented scale world: 3000 elements of which 2000 are loads.
fn scale_doc(harness: &mut Harness, elements: usize, loads: usize) -> DocId {
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let world = ccineud_testkit::scale_world(harness, doc, elements, loads);
    assert_eq!(world.buses.len() + world.loads.len(), elements);
    doc
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_001_scale_world_builds_and_runs() {
    use ccineud_main::game::SolverState;
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let started = Instant::now();
    let world = ccineud_testkit::scale_world(&mut harness, doc, 3000, 2000);
    let build = started.elapsed();
    assert_eq!(world.buses.len(), 1000);
    assert_eq!(world.loads.len(), 2000);
    assert!(world.lines > 10_000, "only {} lines", world.lines);

    // 60 simulation seconds at 1x is 600 steps. Debug runs are shortened so the
    // probe stays usable outside the release stage; the release number is the
    // one the document asks for.
    let steps = if cfg!(debug_assertions) { 60 } else { 600 };
    let mut step_ms = Vec::with_capacity(steps);
    for _ in 0..steps {
        let started = Instant::now();
        let summary = harness.sim(doc).advance(0.1);
        step_ms.push(started.elapsed().as_secs_f64() * 1_000.0);
        assert_eq!(summary.steps, 1, "a step failed: {:?}", summary.diagnostics);
        assert!(
            matches!(summary.solver, SolverState::Ok),
            "solver state {:?}: {:?}",
            summary.solver,
            summary.diagnostics
        );
    }
    let mut sorted = step_ms.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p50 = sorted[sorted.len() / 2];
    let p99 = sorted[(sorted.len() * 99 / 100).min(sorted.len() - 1)];
    let total = step_ms.iter().sum::<f64>() / 1_000.0;
    println!(
        "IT-PERF-001: build={build:?} steps={steps} step p50={p50:.3} ms p99={p99:.3} ms total={total:.3} s"
    );

    // The direct phase is self-consistent before the protocol phase moves time
    // on: every step ran, the values are finite and the clock matches the step
    // count.
    let sample = harness.sim(doc).sample().expect("a scene sample");
    assert!(sample.values.iter().all(|value| value.is_finite()));
    assert!(
        (harness.session(doc).world.run.sim_time - steps as f64 * 0.1).abs() < 1e-6,
        "simulation time diverged: {}",
        harness.session(doc).world.run.sim_time
    );

    // Second observation: the full protocol tick (frame decoding + the handler
    // + outbound encoding). The direct path above never touches the codec, so
    // the document's "single tick" target needs this measurement too.
    harness.resync(doc);
    let tick_steps = if cfg!(debug_assertions) { 60 } else { 600 };
    let mut tick_ms = Vec::with_capacity(tick_steps);
    for _ in 0..tick_steps {
        // Speed 1 with a 0.1 s delta runs exactly one simulation step per tick.
        tick_ms.push(harness.tick_dt_cost(0.1).as_secs_f64() * 1_000.0);
    }
    let mut tick_sorted = tick_ms.clone();
    tick_sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let tick_p50 = tick_sorted[tick_sorted.len() / 2];
    let tick_p99 = tick_sorted[(tick_sorted.len() * 99 / 100).min(tick_sorted.len() - 1)];
    println!(
        "IT-PERF-001: protocol ticks={tick_steps} tick p50={tick_p50:.3} ms p99={tick_p99:.3} ms"
    );

    // The numbers are recorded on the reference machine and compared against
    // `tests/perf/it_perf_001_<profile>.txt`; a regression only warns.
    let mut baseline = ccineud_testkit::Baseline::new();
    baseline.set("build_s", build.as_secs_f64());
    baseline.set("elements", 3002.0);
    baseline.set("loads", 2000.0);
    baseline.set("lines", world.lines as f64);
    baseline.set("steps", steps as f64);
    baseline.set("step_p50_ms", p50);
    baseline.set("step_p99_ms", p99);
    baseline.set("total_s", total);
    baseline.set("tick_steps", tick_steps as f64);
    baseline.set("tick_p50_ms", tick_p50);
    baseline.set("tick_p99_ms", tick_p99);
    if ccineud_testkit::perf::update_requested() {
        let path = ccineud_testkit::perf::save("it_perf_001", &baseline);
        println!("IT-PERF-001: baseline written to {}", path.display());
    } else {
        ccineud_testkit::perf::report("it_perf_001", &baseline, 1.5);
    }

    harness.assert_invariants();
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_003_fifty_thousand_row_table_encodes_and_samples() {
    let mut harness = Harness::new(Fixture::baseline());
    let started = Instant::now();
    let doc = scale_doc(&mut harness, 1800, 1200);
    let build = started.elapsed();
    let rows = harness.session(doc).scene_table().rows.len();
    assert!(rows >= 50_000, "the table only has {rows} rows");

    let table = harness.session(doc).scene_table().clone();
    let started = Instant::now();
    let encoded = ccineud_common::proto::encode_main(
        &ccineud_common::proto::MainMsg::Table { doc, table },
        1,
    );
    let encode = started.elapsed();
    let sample = harness.sim(doc).sample().expect("a scene sample");
    assert_eq!(sample.values.len(), rows);
    assert!(sample.values.iter().all(|value| value.is_finite()));
    let decoded = ccineud_common::proto::decode_main(&encoded).expect("decode the table");
    let ccineud_common::proto::MainMsg::Table { table, .. } = decoded.1 else {
        panic!("the encoded message is not a table");
    };
    assert_eq!(table.rows.len(), rows);
    println!(
        "IT-PERF-003: build={build:?} rows={rows} encoded={} bytes encode={encode:?}",
        encoded.len()
    );
    harness.assert_invariants();
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_004_large_file_round_trips() {
    let mut harness = Harness::new(Fixture::baseline());
    let doc = scale_doc(&mut harness, 900, 600);
    // The direct-path build never sent deltas; rebuild the peer mirror and run
    // one protocol batch so the objective pass records the same state the
    // reopened world will see.
    harness.resync(doc);
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetGroup {
            members: Vec::new(),
            group: None,
        }],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);

    let file = harness.save_as(doc, "scale-large").expect("save as");
    let bytes = harness.file_bytes(file).expect("the file bytes are stored");
    assert!(
        bytes.len() >= 1_000_000,
        "the file is only {} bytes",
        bytes.len()
    );

    let started = Instant::now();
    harness.close_doc(doc, false).expect("discard close");
    let reopened = harness.open_file(file).expect("open");
    let open = started.elapsed();
    let second = harness.save_as(reopened, "scale-large-2").expect("save again");
    let bytes2 = harness.file_bytes(second).expect("the second file is stored");

    // The model, binding, persistent run state and electrical state round-trip;
    // the raw bytes may differ because the core archive re-refactorises on
    // restore (the same limitation `it_save_002` documents).
    use ccineud_core::world::{StateBlob, World};
    let registry = harness.registry().clone();
    let d0 = ccineud_main::store::decode(&bytes, ccineud_common::proto::PROTO, &registry, 0)
        .expect("decode the first save");
    let d1 = ccineud_main::store::decode(&bytes2, ccineud_common::proto::PROTO, &registry, 0)
        .expect("decode the second save");
    assert_eq!(d0.model, d1.model, "the world model changed");
    assert_eq!(d0.binding, d1.binding, "the binding changed");
    assert_eq!(d0.run, d1.run, "the persistent run state changed");
    let mut w0 = World::restore(StateBlob::from_bytes(d0.core.as_bytes().to_vec()))
        .expect("restore the first save");
    let mut w1 = World::restore(StateBlob::from_bytes(d1.core.as_bytes().to_vec()))
        .expect("restore the second save");
    let (s0, s1) = (w0.state(), w1.state());
    assert_eq!(s0.t.to_bits(), s1.t.to_bits());
    assert_eq!(s0.phi.to_bits(), s1.phi.to_bits());
    assert_eq!(s0.omega.to_bits(), s1.omega.to_bits());
    assert_eq!(s0.dt.to_bits(), s1.dt.to_bits());
    assert_eq!(s0.step_count, s1.step_count);
    let n0 = w0.snapshot().expect("snapshot").clone();
    let n1 = w1.snapshot().expect("snapshot").clone();
    assert_eq!(n0.nodes_ac_re, n1.nodes_ac_re);
    assert_eq!(n0.nodes_ac_im, n1.nodes_ac_im);
    assert_eq!(n0.branches_ac_re, n1.branches_ac_re);
    assert_eq!(n0.branches_ac_im, n1.branches_ac_im);
    println!(
        "IT-PERF-004: bytes={} reopened in {open:?} (byte-identical: {})",
        bytes.len(),
        bytes == bytes2
    );
    harness.assert_invariants();
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_008_compaction_recovers_a_fragmented_scale_world() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let world = ccineud_testkit::scale_world(&mut harness, doc, 1000, 500);
    assert_eq!(world.buses.len(), 500);
    assert_eq!(world.loads.len(), 500);
    assert_eq!(harness.session(doc).world.model.counts().0, 1002);

    // Removing loads keeps the feeder connected; the freed core slots are the
    // fragmentation the paused compaction has to recover.
    let doomed: Vec<ccineud_common::proto::ObjId> =
        world.loads.iter().skip(200).copied().collect();
    assert_eq!(doomed.len(), 300);
    {
        let mut sim = harness.sim(doc);
        for chunk in doomed.chunks(100) {
            let ops: Vec<CmdOp> = chunk.iter().map(|obj| CmdOp::Remove { obj: *obj }).collect();
            let outcome = sim.apply(&ops);
            assert!(outcome.error.is_none(), "{:?}", outcome.error);
        }
    }
    assert_eq!(harness.session(doc).world.model.counts().0, 702);

    let ack = harness.ops(doc, &[RuntimeOp::SetPaused { paused: true }]);
    assert!(ack.error.is_none());
    harness.tick();
    harness.tick();

    // A second pass is a no-op.
    assert!(!harness.session_mut(doc).maybe_compact());
    let session = harness.session(doc);
    let netlist = session.core().netlist();
    assert_eq!(netlist.nodes.capacity(), netlist.nodes.len() as usize);
    assert_eq!(netlist.elements.capacity(), netlist.elements.len() as usize);
    assert!(session.binding_report().valid);
    assert!(session.rebuild_and_compare().equal);
    assert!(!session.world.sim.core.state().edits_pending);
    println!(
        "IT-PERF-008: nodes={} elements={}",
        netlist.nodes.len(),
        netlist.elements.len()
    );
    harness.assert_invariants();
}


#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_007_dirty_injections_are_refreshed_within_the_budget() {
    use std::collections::BTreeSet;

    use ccineud_main::game::SolverState;

    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    // 667 residential loads on one bus: three sources each, so 2001 dirty
    // sources, i.e. eight 256-write windows. A single bus keeps every load at
    // the generator voltage, so the low-voltage guard does not freeze sources.
    let started = Instant::now();
    let world = ccineud_testkit::scale_world(&mut harness, doc, 668, 667);
    let build = started.elapsed();
    assert_eq!(world.loads.len(), 667);
    let expected = ccineud_testkit::injection_sources(&harness, doc);
    assert_eq!(expected.len(), 2001);
    let index_of = |key: &ccineud_main::sim::SourceKey| {
        expected
            .binary_search(&(key.element.index(), key.prim, key.sub))
            .expect("the refreshed source is a model source")
    };

    // The first refresh runs before the first solution: every source sees a
    // zero voltage, so nothing is written and the eight windows start at the
    // next step.
    {
        let mut sim = harness.sim(doc);
        let summary = sim.advance(0.1);
        assert_eq!(summary.steps, 1, "diagnostics: {:?}", summary.diagnostics);
        // The first window is one budget wide; every source in it sees the
        // unsolved voltage and freezes.
        assert_eq!(sim.inject_report().frozen, 256);
        assert_eq!(sim.inject_report().updated, 0);
    }

    let mut seen = BTreeSet::new();
    let mut first_touch_order = Vec::new();
    let mut windows = Vec::new();
    for step in 1..=8 {
        let mut sim = harness.sim(doc);
        let summary = sim.advance(0.1);
        assert_eq!(summary.steps, 1, "diagnostics: {:?}", summary.diagnostics);
        assert_eq!(summary.solver, SolverState::Ok);
        let report = sim.inject_report().clone();
        assert_eq!(report.frozen, 0, "step {step}: no source freezes");
        assert!(report.updated <= 256, "step {step}: {} writes", report.updated);
        // The window start is a pure function of the step: the same `dt`
        // sequence always yields the same window sequence.
        assert_eq!(report.offset as usize, (step * 256) % expected.len());
        let indices: Vec<usize> = report.refreshed.iter().map(index_of).collect();
        assert_eq!(indices.len() as u32, report.updated);
        assert!(
            ccineud_testkit::is_cyclic_ascending(&indices, expected.len()),
            "step {step}: the window is not in rotation order"
        );
        for index in indices {
            if seen.insert(index) {
                first_touch_order.push(index);
            }
        }
        windows.push(report.updated);
    }
    assert_eq!(
        seen.len(),
        expected.len(),
        "every source is refreshed within eight windows: {:?}",
        windows
    );
    // The first-touch order is the rotation itself: sources 0..255 were skipped
    // by the frozen first window, so they come after the tail.
    let mut predicted: Vec<usize> = (256..expected.len()).collect();
    predicted.extend(0..256);
    assert_eq!(first_touch_order, predicted, "no starvation, no reordering");
    println!(
        "IT-PERF-007: build={build:?} sources={} windows={:?}",
        expected.len(),
        windows
    );
    harness.assert_invariants();
}
