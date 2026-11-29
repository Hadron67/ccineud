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

use ccineud_core::api::{Config, ElementData, Netlist, NodeId, Waveform, World};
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
#[ignore = "performance smoke test; run in release with --ignored --nocapture"]
fn grid_scale_smoke() {
    // `nb=40` (1600 unknowns) is the largest size that currently factors
    // reliably with the static-pivot sparse LU; larger uniform grids can hit a
    // zero pivot and report `NumericSingular` instead of producing NaNs. See
    // `progress.md` for the pending pivoting-LU work.
    let nb: usize = std::env::var("CCINEUD_GRID")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(40);
    let start = std::time::Instant::now();
    let (netlist, _nodes) = grid(nb);
    let built = start.elapsed();
    let mut world = World::new(Config {
        step_levels: vec![1.0],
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
    println!("second step {repeated:?}");
}
