//! End-to-end regression against an independent dense nodal reference.
//!
//! The resistor grid is solved twice: once by the core (compile -> assembly ->
//! sparse LU) and once by a dense nodal analysis written only with `Mat` and
//! `DenseLu`. A matching grid at larger size is available as an ignored
//! performance smoke test:
//!
//! ```text
//! cargo test -p ccineud-core --release --test regression -- --ignored --nocapture
//! ```

use ccineud_core::api::{
    Config, ElementData, Generator, HMode, Netlist, NodeId, Waveform, World,
};
use ccineud_core::linalg::{DenseLu, Mat};

fn grid(nb: usize) -> (Netlist, Vec<NodeId>) {
    let mut netlist = Netlist::new();
    let mut nodes = Vec::with_capacity(nb * nb);
    for _ in 0..nb * nb {
        nodes.push(netlist.add_node());
    }
    netlist
        .set_preferred_reference(nodes[0], true)
        .expect("reference");
    for row in 0..nb {
        for col in 0..nb {
            let index = row * nb + col;
            if col + 1 < nb {
                let resistor = netlist.add_element(ElementData::resistor(1.0));
                netlist.connect(resistor, 0, nodes[index]).unwrap();
                netlist.connect(resistor, 1, nodes[index + 1]).unwrap();
            }
            if row + 1 < nb {
                let resistor = netlist.add_element(ElementData::resistor(1.0));
                netlist.connect(resistor, 0, nodes[index]).unwrap();
                netlist.connect(resistor, 1, nodes[index + nb]).unwrap();
            }
        }
    }
    let source = netlist.add_element(ElementData::voltage_source(
        Some(Waveform::Const(10.0)),
        None,
    ));
    netlist.connect(source, 0, nodes[0]).unwrap();
    netlist.connect(source, 1, nodes[nb * nb - 1]).unwrap();
    (netlist, nodes)
}

/// Dense nodal solution with the first and last bus held by the source.
fn dense_reference(nb: usize) -> Vec<f64> {
    let n = nb * nb;
    let mut g = Mat::zeros(n as u32, n as u32);
    let mut add_edge = |a: usize, b: usize| {
        g.add_at(a, a, 1.0);
        g.add_at(b, b, 1.0);
        g.add_at(a, b, -1.0);
        g.add_at(b, a, -1.0);
    };
    for row in 0..nb {
        for col in 0..nb {
            let index = row * nb + col;
            if col + 1 < nb {
                add_edge(index, index + 1);
            }
            if row + 1 < nb {
                add_edge(index, index + nb);
            }
        }
    }
    let fixed = [0usize, n - 1];
    let fixed_values = [0.0, -10.0];
    let unknown: Vec<usize> = (0..n).filter(|index| !fixed.contains(index)).collect();
    let mut reduced = Mat::zeros(unknown.len() as u32, unknown.len() as u32);
    let mut rhs = vec![0.0f64; unknown.len()];
    for (i, &row) in unknown.iter().enumerate() {
        for (j, &col) in unknown.iter().enumerate() {
            reduced.set(i, j, g.at(row, col));
        }
        for (position, &fixed_node) in fixed.iter().enumerate() {
            rhs[i] -= g.at(row, fixed_node) * fixed_values[position];
        }
    }
    let lu = DenseLu::factor(&reduced).expect("dense reference");
    lu.solve(&mut rhs).expect("dense solve");
    let mut solution = vec![0.0; n];
    solution[0] = 0.0;
    solution[n - 1] = -10.0;
    for (i, &index) in unknown.iter().enumerate() {
        solution[index] = rhs[i];
    }
    solution
}

#[test]
fn resistor_grid_matches_dense_nodal_reference() {
    let nb = 5;
    let (netlist, nodes) = grid(nb);
    let config = Config {
        step_levels: vec![1.0],
        omega_ref: 0.0,
        ..Config::default()
    };
    let mut world = World::new(config);
    world.load(netlist).expect("loads");
    world.advance_for(1.0).expect("advances");
    let expected = dense_reference(nb);
    let indices: Vec<usize> = {
        let layout = world.layout().expect("layout");
        nodes
            .iter()
            .map(|node| {
                layout.nodes[node.index as usize]
                    .expect("node in layout")
                    .snapshot as usize
            })
            .collect()
    };
    let snapshot = world.snapshot().expect("snapshot");
    for (index, slot) in indices.iter().enumerate() {
        let value = snapshot.nodes_dc[*slot];
        assert!(
            (value - expected[index]).abs() < 1e-9,
            "bus {index}: got {value}, want {}",
            expected[index]
        );
    }
}

#[test]
fn zero_impedance_branch_is_solved() {
    // g (reference) - V(5) - a -[R=0]- b -R(1)- g. The short makes the two
    // node voltages equal; `R=0` has no branch impedance, so its current is
    // determined by KCL (`analyze_mna`'s phase-2 pivots).
    let mut netlist = Netlist::new();
    let g = netlist.add_node();
    netlist.set_preferred_reference(g, true).expect("reference");
    let a = netlist.add_node();
    let b = netlist.add_node();
    let source = netlist.add_element(ElementData::voltage_source(
        Some(Waveform::Const(5.0)),
        None,
    ));
    netlist.connect(source, 0, a).unwrap();
    netlist.connect(source, 1, g).unwrap();
    let short = netlist.add_element(ElementData::resistor(0.0));
    netlist.connect(short, 0, a).unwrap();
    netlist.connect(short, 1, b).unwrap();
    let load = netlist.add_element(ElementData::resistor(1.0));
    netlist.connect(load, 0, b).unwrap();
    netlist.connect(load, 1, g).unwrap();

    let mut world = World::new(Config {
        step_levels: vec![1.0],
        omega_update_interval: 1.0e9,
        omega_ref: 0.0,
        ..Config::default()
    });
    world.load(netlist).expect("loads");
    world.advance_for(1.0).expect("advances");
    let (slot_a, slot_b) = {
        let layout = world.layout().expect("layout");
        (
            layout.nodes[a.index as usize].expect("a in layout").snapshot as usize,
            layout.nodes[b.index as usize].expect("b in layout").snapshot as usize,
        )
    };
    let snapshot = world.snapshot().expect("snapshot");
    let voltage_a = snapshot.nodes_dc[slot_a];
    let voltage_b = snapshot.nodes_dc[slot_b];
    assert!((voltage_a - 5.0).abs() < 1e-9, "a = {voltage_a}");
    assert!((voltage_b - 5.0).abs() < 1e-9, "b = {voltage_b}");
}

/// A grid much larger than the old 5x5 reference, but still solvable in a
/// debug test: both corner voltages are fixed by the source and every other
/// node must be finite and inside the source's potential band.
#[test]
fn medium_uniform_grid_is_solvable() {
    let nb = 24;
    let (netlist, nodes) = grid(nb);
    let mut world = World::new(Config {
        step_levels: vec![1.0],
        omega_update_interval: 1.0e9,
        omega_ref: 0.0,
        ..Config::default()
    });
    world.load(netlist).expect("loads");
    world.advance_for(1.0).expect("advances");
    let slots: Vec<usize> = {
        let layout = world.layout().expect("layout");
        nodes
            .iter()
            .map(|node| layout.nodes[node.index as usize].expect("node in layout").snapshot as usize)
            .collect()
    };
    let snapshot = world.snapshot().expect("snapshot");
    let last = nodes[nb * nb - 1];
    let _ = last;
    assert!(snapshot.nodes_dc[slots[0]].abs() < 1e-9);
    assert!((snapshot.nodes_dc[slots[nb * nb - 1]] + 10.0).abs() < 1e-9);
    for slot in &slots {
        let value = snapshot.nodes_dc[*slot];
        assert!(value.is_finite(), "non-finite node voltage");
        assert!(
            (-10.0 - 1e-9..=1e-9).contains(&value),
            "node voltage {value} outside the source band"
        );
    }
}

/// Random (but deterministic) branch resistances spread over several decades:
/// the MNA ordering must not depend on uniform coefficients.
#[test]
fn random_resistor_grid_is_solvable() {
    struct Lcg(u64);
    impl Lcg {
        fn next_f64(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as f64) / (u32::MAX as f64)
        }
    }
    let nb = 16;
    let mut rng = Lcg(0x5eed);
    let mut netlist = Netlist::new();
    let mut nodes = Vec::new();
    for _ in 0..nb * nb {
        nodes.push(netlist.add_node());
    }
    netlist
        .set_preferred_reference(nodes[0], true)
        .expect("reference");
    let mut edges = Vec::new();
    for row in 0..nb {
        for col in 0..nb {
            let index = row * nb + col;
            if col + 1 < nb {
                // 1 mOhm .. 1 kOhm, log-uniform.
                edges.push((index, index + 1, 10f64.powf(-3.0 + 6.0 * rng.next_f64())));
            }
            if row + 1 < nb {
                edges.push((index, index + nb, 10f64.powf(-3.0 + 6.0 * rng.next_f64())));
            }
        }
    }
    for &(a, b, r) in &edges {
        let resistor = netlist.add_element(ElementData::resistor(r));
        netlist.connect(resistor, 0, nodes[a]).unwrap();
        netlist.connect(resistor, 1, nodes[b]).unwrap();
    }
    let source = netlist.add_element(ElementData::voltage_source(
        Some(Waveform::Const(10.0)),
        None,
    ));
    netlist.connect(source, 0, nodes[0]).unwrap();
    netlist.connect(source, 1, nodes[nb * nb - 1]).unwrap();

    let mut world = World::new(Config {
        step_levels: vec![1.0],
        omega_update_interval: 1.0e9,
        omega_ref: 0.0,
        ..Config::default()
    });
    world.load(netlist).expect("loads");
    world.advance_for(1.0).expect("advances");

    // Independent dense nodal reference of the same resistive network: node 0
    // is the reference and the 10 V source pins the last node to -10 V.
    let n = nb * nb;
    let mut g = Mat::zeros(n as u32, n as u32);
    for &(a, b, r) in &edges {
        let conductance = 1.0 / r;
        g.add_at(a, a, conductance);
        g.add_at(b, b, conductance);
        g.add_at(a, b, -conductance);
        g.add_at(b, a, -conductance);
    }
    let unknown: Vec<usize> = (1..n - 1).collect();
    let mut reduced = Mat::zeros(unknown.len() as u32, unknown.len() as u32);
    let mut rhs = vec![0.0f64; unknown.len()];
    for (i, &row) in unknown.iter().enumerate() {
        for (j, &col) in unknown.iter().enumerate() {
            reduced.set(i, j, g.at(row, col));
        }
        // `V[0] = 0`, `V[n-1] = -10`.
        rhs[i] -= g.at(row, n - 1) * -10.0;
    }
    let lu = DenseLu::factor(&reduced).expect("dense reference");
    lu.solve(&mut rhs).expect("dense solve");
    let mut expected = vec![0.0; n];
    expected[0] = 0.0;
    expected[n - 1] = -10.0;
    for (i, &index) in unknown.iter().enumerate() {
        expected[index] = rhs[i];
    }

    let slots: Vec<usize> = {
        let layout = world.layout().expect("layout");
        nodes
            .iter()
            .map(|node| {
                layout.nodes[node.index as usize]
                    .expect("node in layout")
                    .snapshot as usize
            })
            .collect()
    };
    let snapshot = world.snapshot().expect("snapshot");
    for (node, slot) in slots.iter().enumerate() {
        let value = snapshot.nodes_dc[*slot];
        assert!(
            (value - expected[node]).abs() <= 1e-6 * (1.0 + expected[node].abs()),
            "node {node}: got {value}, want {}",
            expected[node]
        );
    }
}

#[test]
fn mutual_network_with_a_voltage_drive_is_solvable() {
    // Two coupled windings share their reference node, so they are one island;
    // the branch laws of a mutual network write dense local blocks, and the MNA
    // ordering must factor them (branch laws first).
    let mut netlist = Netlist::new();
    let g = netlist.add_node();
    netlist.set_preferred_reference(g, true).expect("reference");
    let a = netlist.add_node();
    let b = netlist.add_node();
    let matrix = Mat::from_rows(&[&[1.0, 0.5], &[0.5, 1.0]]).unwrap();
    let transformer =
        netlist.add_element(ElementData::mutual_network(vec![0.1, 0.1], 1.0, matrix));
    netlist.connect(transformer, 0, a).unwrap();
    netlist.connect(transformer, 1, g).unwrap();
    netlist.connect(transformer, 2, b).unwrap();
    netlist.connect(transformer, 3, g).unwrap();
    let source = netlist.add_element(ElementData::voltage_source(
        Some(Waveform::Const(5.0)),
        None,
    ));
    netlist.connect(source, 0, a).unwrap();
    netlist.connect(source, 1, g).unwrap();
    for node in [a, b] {
        let load = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(load, 0, node).unwrap();
        netlist.connect(load, 1, g).unwrap();
    }

    let mut world = World::new(Config {
        step_levels: vec![1.0e-3],
        omega_update_interval: 1.0e9,
        omega_ref: 0.0,
        ..Config::default()
    });
    world.load(netlist).expect("loads");
    world.advance_for(1.0e-3).expect("advances");
    let slot = {
        let layout = world.layout().expect("layout");
        layout.nodes[a.index as usize].expect("a in layout").snapshot as usize
    };
    let snapshot = world.snapshot().expect("snapshot");
    assert!((snapshot.nodes_dc[slot] - 5.0).abs() < 1e-6);
    assert!(snapshot.nodes_dc.iter().all(|value| value.is_finite()));
}

/// Both `H` storage modes must produce the same trajectory: the full matrix
/// only replaces the second triangular solve with `x = x0 + H z`.
#[test]
fn full_h_mode_matches_the_second_solve() {
    fn build(mode: HMode) -> World {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true).expect("reference");
        let a = netlist.add_node();
        let generator = netlist.add_element(ElementData::generator(Generator::new(
            1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
        )));
        netlist.connect(generator, 0, a).unwrap();
        netlist.connect(generator, 1, g).unwrap();
        let load = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(load, 0, a).unwrap();
        netlist.connect(load, 1, g).unwrap();
        let mut world = World::new(Config {
            step_levels: vec![0.01],
            omega_update_interval: 1.0e9,
            omega_ref: 1.0,
            h_mode: mode,
            ..Config::default()
        });
        world.load(netlist).expect("loads");
        world
    }

    let mut rows = build(HMode::MeasurementRows);
    let mut full = build(HMode::Full);
    for step in 0..5 {
        rows.step().expect("measurement-rows step");
        full.step().expect("full-h step");
        let a = rows.snapshot().expect("snapshot");
        let b = full.snapshot().expect("snapshot");
        for (index, (left, right)) in a.nodes_dc.iter().zip(&b.nodes_dc).enumerate() {
            assert!(
                (left - right).abs() < 1e-9,
                "step {step}, node {index}: {left} vs {right}"
            );
        }
        for (index, (left, right)) in a.columns.iter().zip(&b.columns).enumerate() {
            assert!(
                (left - right).abs() < 1e-9,
                "step {step}, column {index}: {left} vs {right}"
            );
        }
    }
}

#[test]
#[ignore = "performance smoke test; run in release with --ignored --nocapture"]
fn grid_scale_smoke() {
    // `nb=80` (6400 unknowns) is the largest grid covered so far; the static
    // MNA-ordered sparse LU stays stable well beyond the old tableau matching.
    // See `progress.md`.
    let nb: usize = std::env::var("CCINEUD_GRID")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(80);
    let start = std::time::Instant::now();
    let (netlist, _nodes) = grid(nb);
    let built = start.elapsed();
    // Keep the frequency-update boundary out of the measured interval, so the
    // step size stays at one level and the numeric factorisation is reused.
    let mut world = World::new(Config {
        step_levels: vec![1.0],
        omega_update_interval: 1.0e9,
        omega_ref: 0.0,
        ..Config::default()
    });
    let load_start = std::time::Instant::now();
    world.load(netlist).expect("loads");
    let loaded = load_start.elapsed();
    let step_start = std::time::Instant::now();
    world.advance_for(1.0).expect("advances");
    let stepped = step_start.elapsed();
    println!(
        "grid {nb}x{nb} = {} nodes: build {built:?}, compile+load {loaded:?}, first step {stepped:?}",
        nb * nb
    );
    let repeated = std::time::Instant::now();
    world.advance_for(1.0).expect("advances again");
    println!("second step {:?}", repeated.elapsed());
}

/// Prints the sparse-LU profile of the compiled grid (fill, ordering and
/// factorisation time) so the hot-path cost can be attributed.
#[test]
#[ignore = "profiling helper; run in release with --ignored --nocapture"]
fn grid_profile() {
    use ccineud_core::compile::compile;
    use ccineud_core::solve::{BuildCtx, Numeric};

    let nb: usize = std::env::var("CCINEUD_GRID")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(80);
    let (netlist, _nodes) = grid(nb);
    let start = std::time::Instant::now();
    let compiled = compile(&netlist, [false, false], 0).expect("compiles");
    println!("compile {:?}", start.elapsed());
    for (index, cluster) in compiled.clusters.iter().enumerate() {
        if let Some(symbolic) = &cluster.symbolic {
            let k = cluster.k_pattern.as_ref().expect("k pattern");
            println!(
                "cluster {index}: n={} k_nnz={} fill_nnz={}",
                symbolic.n(),
                k.nnz(),
                symbolic.fill_nnz()
            );
        }
    }
    println!(
        "x_len={:?} rows={:?} blocks={}",
        compiled.x_len,
        compiled.row_len,
        compiled.blocks.len()
    );
    let start = std::time::Instant::now();
    let numeric = Numeric::build(
        &compiled,
        &netlist,
        BuildCtx {
            dt: 1.0,
            scheme: ccineud_core::scheme::Scheme::Trapezoidal,
            omega: 0.0,
        },
    )
    .expect("factors");
    println!("numeric build {:?}", start.elapsed());
    let block = &compiled.blocks[0];
    let mut rhs = vec![0.0; block.rows as usize];
    rhs[0] = 1.0;
    let mut lu = numeric.lu_dc(0).expect("dc lu").clone();
    let start = std::time::Instant::now();
    for _ in 0..10 {
        let mut b = rhs.clone();
        lu.solve(&mut b);
    }
    println!("one solve {:?}", start.elapsed() / 10);

    let mut world = World::new(Config {
        step_levels: vec![1.0],
        omega_update_interval: 1.0e9,
        omega_ref: 0.0,
        ..Config::default()
    });
    let start = std::time::Instant::now();
    world.load(netlist).expect("loads");
    println!("world load {:?}", start.elapsed());
    let start = std::time::Instant::now();
    world.advance_for(1.0).expect("advances");
    println!("world first step {:?}", start.elapsed());
    for step in 0..3 {
        let start = std::time::Instant::now();
        world.advance_for(1.0).expect("advances again");
        println!("world step {step} {:?}", start.elapsed());
    }
}
