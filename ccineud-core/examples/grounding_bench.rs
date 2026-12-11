//! Grounding-network density benchmark.
//!
//! Builds one single-phase chain of `n` stations and compares two
//! representations of the same grounding system:
//!
//! * `star`  — one `Resistor` from each station's ground node to the earth
//!   node (`R = rho / 2πa`, the diagonal approximation);
//! * `dense` — one global `ResistorNetwork` with `n` electrode ports and the
//!   earth node as its reference terminal, `R = P` with
//!   `P_ii = rho / 2πa` and `P_ij = rho / 2πr_ij`.
//!
//! Everything else (source, loads, series lines) is identical, so the only
//! difference in `K`, in the symbolic fill and in the numerical factorisation
//! comes from the grounding representation.
//!
//! Run with `cargo run --release --example grounding_bench -- [n ...]`.

use std::time::{Duration, Instant};

use ccineud_core::compile::compile;
use ccineud_core::config::Config;
use ccineud_core::field::Complex64;
use ccineud_core::linalg::Mat;
use ccineud_core::model::{Channel, Element, ElementData, Netlist};
use ccineud_core::scheme::Scheme;
use ccineud_core::solve::{BuildCtx, Numeric};
use ccineud_core::world::Circuit;
use ccineud_util::id::Id;

const TAU: f64 = std::f64::consts::TAU;
const OMEGA_50: f64 = TAU * 50.0;

/// Simulation step used by both the numeric build and `Circuit::advance`.
const DT: f64 = 1.0e-3;
/// Retry budget of the benchmark steps.
const MAX_ATTEMPTS: u32 = 8;
/// Soil resistivity, ohm * metre.
const RHO: f64 = 100.0;
/// Equivalent electrode radius, metre.
const ELECTRODE_RADIUS: f64 = 50.0;
/// Station spacing, metre.
const SPACING_M: f64 = 2_000.0;
/// Load resistance, ohm.
const R_LOAD: f64 = 10_000.0;
/// Line series resistance, ohm.
const R_LINE: f64 = 0.01;
/// Line series inductance, henry.
const L_LINE: f64 = 1.0e-4;
/// AC source envelope (peak), volt.
const SOURCE_V: f64 = 1.0;
/// Steps timed per configuration.
const STEPS: usize = 20;
/// Triangular solves timed per configuration.
const SOLVES: usize = 100;

#[derive(Copy, Clone, PartialEq, Eq)]
enum Model {
    Star,
    Dense,
}

impl Model {
    fn name(self) -> &'static str {
        match self {
            Model::Star => "star",
            Model::Dense => "dense",
        }
    }
}

struct Case {
    netlist: Netlist,
    model: Model,
    n: usize,
    loads: Vec<Id<Element>>,
    /// Grounding elements: one per station for `Star`, one for `Dense`.
    grounding: Vec<Id<Element>>,
}

fn self_resistance() -> f64 {
    RHO / (TAU * ELECTRODE_RADIUS)
}

/// Potential coefficient matrix `P` of the dense model.
fn potential_matrix(n: usize, rho: f64) -> Mat {
    let mut p = Mat::zeros(n as u32, n as u32);
    let self_term = rho / (TAU * ELECTRODE_RADIUS);
    for i in 0..n {
        for j in 0..n {
            let value = if i == j {
                self_term
            } else {
                let distance = SPACING_M * (i as f64 - j as f64).abs();
                rho / (TAU * distance)
            };
            p.set(i, j, value);
        }
    }
    p
}

fn build(n: usize, model: Model) -> Case {
    let mut netlist = Netlist::new();
    let earth = netlist.add_node();
    netlist
        .set_preferred_reference(earth, true)
        .expect("earth is the preferred reference");

    let mut phases = Vec::with_capacity(n);
    let mut grounds = Vec::with_capacity(n);
    for _ in 0..n {
        phases.push(netlist.add_node());
        grounds.push(netlist.add_node());
    }

    let source = netlist.add_element(ElementData::voltage_source(Some(SOURCE_V)));
    netlist.connect(source, 0, phases[0]).expect("source +");
    netlist.connect(source, 1, earth).expect("source -");

    let mut loads = Vec::with_capacity(n);
    for k in 0..n {
        let load = netlist.add_element(ElementData::resistor(R_LOAD));
        netlist.connect(load, 0, phases[k]).expect("load +");
        netlist.connect(load, 1, grounds[k]).expect("load -");
        loads.push(load);
    }

    for k in 0..n - 1 {
        let line = netlist.add_element(ElementData::mutual_network(
            vec![R_LINE],
            L_LINE,
            Mat::from_rows(&[&[1.0]]).expect("1x1"),
        ));
        netlist.connect(line, 0, phases[k]).expect("line a");
        netlist.connect(line, 1, phases[k + 1]).expect("line b");
    }

    let grounding = match model {
        Model::Star => (0..n)
            .map(|k| {
                let element = netlist.add_element(ElementData::resistor(self_resistance()));
                netlist.connect(element, 0, grounds[k]).expect("ground a");
                netlist.connect(element, 1, earth).expect("ground b");
                element
            })
            .collect(),
        Model::Dense => {
            let element =
                netlist.add_element(ElementData::resistor_network(potential_matrix(n, RHO)));
            for k in 0..n {
                netlist
                    .connect(element, k as u32, grounds[k])
                    .expect("electrode port");
            }
            netlist
                .connect(element, n as u32, earth)
                .expect("reference terminal");
            vec![element]
        }
    };

    Case {
        netlist,
        model,
        n,
        loads,
        grounding,
    }
}

struct CompileStats {
    x_ac: u32,
    blocks: u32,
    skipped: u32,
    k_nnz: usize,
    fill_nnz: usize,
    compile: Duration,
    numeric: Duration,
    /// One AC triangular solve (`x = K^-1 b`) on the finished factorisation.
    solve: Duration,
}

fn compile_stats(netlist: &Netlist, config: &Config) -> CompileStats {
    let start = Instant::now();
    let compiled = compile(netlist, config.init.channels, 0).expect("netlist compiles");
    let compile_time = start.elapsed();

    let start = Instant::now();
    let mut numeric = Numeric::build(
        &compiled,
        netlist,
        BuildCtx {
            dt: DT,
            scheme: Scheme::Trapezoidal,
            omega: OMEGA_50,
        },
    )
    .expect("numeric product builds");
    let numeric_time = start.elapsed();

    let x_len = compiled.x_len(Channel::Ac) as usize;
    let mut rhs = vec![Complex64::new(1.0, 0.0); x_len];
    for (index, value) in rhs.iter_mut().enumerate() {
        *value = Complex64::new(1.0 + index as f64 * 1e-3, 0.5);
    }
    let mut solution = vec![Complex64::new(0.0, 0.0); x_len];
    let start = Instant::now();
    for _ in 0..SOLVES {
        numeric.solve_ac(&compiled, &rhs, &mut solution);
    }
    let solve = start.elapsed() / SOLVES as u32;

    let mut k_nnz = 0;
    let mut fill_nnz = 0;
    for cluster in &numeric.clusters {
        if let Some(k) = &cluster.k_ac {
            k_nnz += k.pattern().nnz();
        }
        if let Some(lu) = &cluster.lu_ac {
            fill_nnz += lu.nnz();
        }
    }

    CompileStats {
        x_ac: compiled.x_len(Channel::Ac),
        blocks: compiled.blocks.len() as u32,
        skipped: compiled.skipped_blocks,
        k_nnz,
        fill_nnz,
        compile: compile_time,
        numeric: numeric_time,
        solve,
    }
}

struct StepStats {
    load: Duration,
    step: Duration,
    /// `modify_element` + `finish_edits` + the next `advance`, i.e. a
    /// station move that only changes the grounding matrix.
    redo: Duration,
    refactorizations: u64,
    /// Refactorisations that happened during the timed steady-state loop.
    step_refactors: u64,
    /// Sum of the load-current envelopes after the steps; a sanity check that
    /// both grounding models describe nearly the same circuit.
    load_current: f64,
}

fn step_stats(case: &Case, config: &Config) -> StepStats {
    let start = Instant::now();
    let mut world = Circuit::new(config.clone());
    world.load(case.netlist.clone()).expect("netlist loads");
    let load = start.elapsed();

    // Let the RL transients settle and make sure no lazy rebuild is timed.
    for _ in 0..5 {
        world
            .advance(DT, Scheme::Trapezoidal, MAX_ATTEMPTS)
            .expect("advance");
    }

    let step_before = world.state().refactorizations;
    let start = Instant::now();
    for _ in 0..STEPS {
        world
            .advance(DT, Scheme::Trapezoidal, MAX_ATTEMPTS)
            .expect("step");
    }
    let step = start.elapsed() / STEPS as u32;
    let step_refactors = world.state().refactorizations - step_before;
    let load_current = load_current_sum(&mut world, &case.loads);

    let before = world.state().refactorizations;
    let start = Instant::now();
    let new_data = match case.model {
        Model::Star => ElementData::resistor(self_resistance() * 1.01),
        Model::Dense => ElementData::resistor_network(potential_matrix(case.n, RHO * 1.01)),
    };
    let element = case.grounding[0];
    world
        .modify_element(element, new_data)
        .expect("modify grounding");
    world.finish_edits().expect("commit");
    world
        .advance(DT, Scheme::Trapezoidal, MAX_ATTEMPTS)
        .expect("advance after edit");
    let redo = start.elapsed();
    let after = world.state().refactorizations;

    StepStats {
        load,
        step,
        redo,
        refactorizations: after - before,
        step_refactors,
        load_current,
    }
}

fn load_current_sum(world: &mut Circuit, loads: &[Id<Element>]) -> f64 {
    let slots: Vec<u32> = {
        let layout = world.layout().expect("layout");
        loads
            .iter()
            .map(|load| {
                let element = layout.elements[load.index() as usize]
                    .as_ref()
                    .expect("element layout");
                element.group_current[Channel::Ac.index()]
                    .as_ref()
                    .expect("load branch")
                    .start
            })
            .collect()
    };
    let state = world.state_ref();
    slots
        .iter()
        .map(|&slot| state.x_ac[slot as usize].abs())
        .sum()
}

fn micros(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1.0e6
}

fn main() {
    let sizes: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|argument| argument.parse().ok())
        .collect();
    let sizes = if sizes.is_empty() {
        vec![50, 100, 200, 400, 800]
    } else {
        sizes
    };

    let config = Config {
        omega_update_interval: 1.0e9,
        ..Config::default()
    };

    println!(
        "n,model,x_ac,blocks,skipped,k_nnz,fill_nnz,compile_us,numeric_us,solve_us,load_us,step_us,redo_us,refactorizations,step_refactors,load_current"
    );

    for n in sizes {
        for model in [Model::Star, Model::Dense] {
            let case = build(n, model);
            let stats = compile_stats(&case.netlist, &config);
            let steps = step_stats(&case, &config);
            println!(
                "{n},{},{},{},{},{},{},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{},{},{:.6}",
                model.name(),
                stats.x_ac,
                stats.blocks,
                stats.skipped,
                stats.k_nnz,
                stats.fill_nnz,
                micros(stats.compile),
                micros(stats.numeric),
                micros(stats.solve),
                micros(steps.load),
                micros(steps.step),
                micros(steps.redo),
                steps.refactorizations,
                steps.step_refactors,
                steps.load_current,
            );
        }
    }
}
