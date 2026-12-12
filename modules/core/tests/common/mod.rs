//! Shared circuit builders and reference solvers for the integration tests.
//!
//! The core's own unit tests check plans and local Jacobians; these helpers are
//! for *behaviour*: building the circuits a game actually contains, reading the
//! run state by handle, and comparing against an independent dense phasor
//! solution.
//!
//! # What is here
//!
//! * [`CircuitBuilder`] — a small netlist builder with a ground reference and
//!   convenience constructors for resistors, capacitors, sources, generators and
//!   converters; [`loaded`] commits it into a [`Circuit`].
//! * [`advance_for`] — advances a number of equal steps, asserting success.
//! * [`node_dc`]/[`node_ac`]/[`branch_dc`]/[`branch_ac`]/[`column`] — read the
//!   solution through [`Circuit::layout`], never by raw slot guess.
//! * [`Phasor`] — an independent dense complex nodal solver for the AC steady
//!   state ($R$, $j\omega C$, $(R + j\omega L)^{-1}$, mutual networks). It
//!   shares no code with the sparse core, so a match is evidence, not a
//!   tautology.
//! * [`assert_close`]/[`assert_complex_close`]/[`assert_finite`] — relative
//!   tolerance assertions; bitwise equality is only used for replay/state
//!   carry-over, never against an analytic or phasor reference.
//!
//! # Known boundaries
//!
//! * **Half-step sampling** — source values are sampled at the end of the step,
//!   so the first discrete step response lags the continuous solution by about
//!   half a step. Transient tolerances are set accordingly (or the step is made
//!   smaller).
//! * **Frequency estimate** — the envelope difference over one step is biased
//!   when the amplitude changes quickly; startup tests use a frequency near the
//!   machine speed and a looser tolerance, then tighten after settling.
//! * **VSC DC precharge** —
//!   $z_{\text{dc}} = (P - P_{\text{loss}})/U_{\text{dc}}$ is singular at zero
//!   DC voltage, so a single-station test precharges the DC bus through the
//!   initial-value plan, as a real converter is charged before it is unlocked.
//! * **Undamped modes** — an ideal transformer or a zero-resistance mutual
//!   network does not decay its flux offset; phasor comparisons either wait for
//!   the transient or choose an energising inductance, and power balances must
//!   include the copper loss.
//!
//! No helper here reaches into crate-private state: these tests use exactly the
//! public API the upper layer sees.

#![allow(dead_code)]
#![allow(clippy::needless_range_loop)]

use ccineud_core::config::Config;
use ccineud_core::field::Complex64;
use ccineud_core::linalg::Mat;
use ccineud_core::model::ctx::{OutputCtx, ResidualCtx, SourceCtx};
use ccineud_core::model::{
    Channel, Coefficients, Element, ElementData, ElementOp, ElementPlan, ElementSpec, Netlist,
    Node, PlanCtx, PlanTerm, SourceColumn, StampCtx, TerminalSpec, VarRef, VoltageEdge,
};
use ccineud_core::scheme::Scheme;
use ccineud_core::world::Circuit;
use ccineud_util::id::Id;

/// `2π`.
pub const TAU: f64 = std::f64::consts::TAU;

/// Nominal 50 Hz line frequency in rad/s.
pub const OMEGA_50: f64 = TAU * 50.0;

/// A test configuration (by default) without reference-frequency updates.
pub fn config(_step: f64) -> Config {
    Config {
        atol: 1e-10,
        rtol: 1e-10,
        max_iter: 40,
        omega_update_interval: 1.0e9,
        ..Config::default()
    }
}

/// A test configuration at a given reference frequency.
pub fn config_at(step: f64, omega: f64) -> Config {
    Config {
        initial_omega: omega,
        ..config(step)
    }
}

/// Loads a netlist into a fresh world.
pub fn loaded(netlist: Netlist, config: Config) -> Circuit {
    let mut world = Circuit::new(config);
    world.load(netlist).expect("netlist loads");
    world
}

/// Advances one step of `dt` with the default trapezoidal scheme.
pub fn step(world: &mut Circuit, dt: f64) {
    world.advance(dt, Scheme::Trapezoidal).expect("advance");
}

/// Advances about `duration` seconds using steps no larger than `step`.
pub fn advance_for(world: &mut Circuit, step: f64, duration: f64) {
    let mut remaining = duration;
    while remaining > step * 1e-9 {
        let dt = remaining.min(step);
        world.advance(dt, Scheme::Trapezoidal).expect("advance");
        remaining -= dt;
    }
}

/// Netlist builder with convenience constructors for the built-in elements.
pub struct CircuitBuilder {
    /// The netlist under construction.
    pub netlist: Netlist,
    /// Number of explicitly created nodes (their handles are `0..nodes`).
    pub nodes: u32,
}

impl Default for CircuitBuilder {
    fn default() -> Self {
        CircuitBuilder::new()
    }
}

impl CircuitBuilder {
    /// Empty circuit.
    pub fn new() -> CircuitBuilder {
        CircuitBuilder {
            netlist: Netlist::new(),
            nodes: 0,
        }
    }

    /// Adds a node.
    pub fn node(&mut self) -> Id<Node> {
        let node = self.netlist.add_node();
        self.nodes += 1;
        node
    }

    /// Adds the reference node (the first one should be preferred).
    pub fn ground(&mut self) -> Id<Node> {
        let node = self.node();
        self.netlist.set_preferred_reference(node, true);
        node
    }

    /// Adds an arbitrary element.
    pub fn element(&mut self, data: ElementData) -> Id<Element> {
        self.netlist.add_element(data)
    }

    /// Connects a terminal.
    pub fn connect(&mut self, element: Id<Element>, terminal: u32, node: Id<Node>) {
        self.netlist.connect(element, terminal, node);
    }

    /// Two-terminal resistor.
    pub fn resistor(&mut self, r: f64, a: Id<Node>, b: Id<Node>) -> Id<Element> {
        let element = self.element(ElementData::resistor(r));
        self.connect(element, 0, a);
        self.connect(element, 1, b);
        element
    }

    /// Two-terminal capacitor.
    pub fn capacitor(&mut self, c: f64, a: Id<Node>, b: Id<Node>) -> Id<Element> {
        let element = self.element(ElementData::capacitor(c));
        self.connect(element, 0, a);
        self.connect(element, 1, b);
        element
    }

    /// Series RL branch through a one-port mutual network.
    ///
    /// $l$ is the inductance in henry ($l_0 = l$, $L_0 = \begin{bmatrix}1\end{bmatrix}$).
    pub fn inductor(&mut self, r: f64, l: f64, a: Id<Node>, b: Id<Node>) -> Id<Element> {
        let element = self.element(ElementData::mutual_network(
            vec![r],
            l,
            Mat::from_rows(&[&[1.0]]).expect("1x1"),
        ));
        self.connect(element, 0, a);
        self.connect(element, 1, b);
        element
    }

    /// Two-winding transformer with a magnetising inductance and leakage.
    ///
    /// $l_0 = 1$,
    ///
    /// $$
    /// L_0 = \begin{bmatrix}
    /// \ell_m n_1^2 + \ell_{\text{leak}} & \ell_m n_1 n_2 \cr
    /// \ell_m n_1 n_2 & \ell_m n_2^2 + \ell_{\text{leak}}
    /// \end{bmatrix}.
    /// $$
    ///
    /// A full-rank $L_0$ keeps the port currents as states, so the AC behaviour
    /// is the ordinary coupled-inductor model $u = Ri + j\omega Li$; the ratio is
    /// close to $n_1:n_2$ when $\ell_{\text{leak}}$ is small compared with $\ell_m n^2$.
    #[allow(clippy::too_many_arguments)]
    pub fn transformer(
        &mut self,
        n1: f64,
        n2: f64,
        lm: f64,
        leak: f64,
        r1: f64,
        r2: f64,
        primary: (Id<Node>, Id<Node>),
        secondary: (Id<Node>, Id<Node>),
    ) -> Id<Element> {
        let l11 = lm * n1 * n1 + leak;
        let l22 = lm * n2 * n2 + leak;
        let l12 = lm * n1 * n2;
        let l0 = Mat::from_rows(&[&[l11, l12], &[l12, l22]]).expect("2x2");
        let element = self.element(ElementData::mutual_network(vec![r1, r2], 1.0, l0));
        self.connect(element, 0, primary.0);
        self.connect(element, 1, primary.1);
        self.connect(element, 2, secondary.0);
        self.connect(element, 3, secondary.1);
        element
    }

    /// Ideal-transformer-shaped mutual network ($L_0 = NN^{\mathsf{T}}$, rank one).
    pub fn ideal_transformer(
        &mut self,
        n1: f64,
        n2: f64,
        primary: (Id<Node>, Id<Node>),
        secondary: (Id<Node>, Id<Node>),
    ) -> Id<Element> {
        let l0 = Mat::from_rows(&[&[n1 * n1, n1 * n2], &[n1 * n2, n2 * n2]]).expect("2x2");
        let element = self.element(ElementData::mutual_network(vec![0.0, 0.0], 1.0, l0));
        self.connect(element, 0, primary.0);
        self.connect(element, 1, primary.1);
        self.connect(element, 2, secondary.0);
        self.connect(element, 3, secondary.1);
        element
    }

    /// DC voltage source.
    pub fn voltage_source_dc(&mut self, value: f64, a: Id<Node>, b: Id<Node>) -> Id<Element> {
        let element = self.element(ElementData::voltage_source(Some(value)));
        self.connect(element, 0, a);
        self.connect(element, 1, b);
        element
    }

    /// Test-only ideal AC voltage source with a constant complex envelope.
    pub fn voltage_source_ac(&mut self, value: f64, a: Id<Node>, b: Id<Node>) -> Id<Element> {
        let element = self.element(ElementData::dynamic(Box::new(TestAcSource {
            value: Complex64::new(value, 0.0),
        })));
        self.connect(element, 0, a);
        self.connect(element, 1, b);
        element
    }

    /// DC current source injecting `value` into node `a`.
    pub fn current_source_dc(&mut self, value: f64, a: Id<Node>, b: Id<Node>) -> Id<Element> {
        let element = self.element(ElementData::current_source(Some(value)));
        self.connect(element, 0, a);
        self.connect(element, 1, b);
        element
    }
}

// ---------------------------------------------------------------------------
// State accessors
// ---------------------------------------------------------------------------

/// DC node voltage.
pub fn node_dc(world: &mut Circuit, node: Id<Node>) -> f64 {
    let slot = world.layout().nodes[node.index() as usize]
        .expect("node in layout")
        .voltage[Channel::Dc.index()];
    match slot {
        Some(slot) => world
            .state_ref()
            .x_dc
            .get(slot as usize)
            .copied()
            .unwrap_or(0.0),
        None => 0.0,
    }
}

/// AC node voltage envelope (relative to the reference frame).
pub fn node_ac(world: &mut Circuit, node: Id<Node>) -> Complex64 {
    let slot = world.layout().nodes[node.index() as usize]
        .expect("node in layout")
        .voltage[Channel::Ac.index()];
    match slot {
        Some(slot) => world
            .state_ref()
            .x_ac
            .get(slot as usize)
            .copied()
            .unwrap_or(Complex64::ZERO),
        None => Complex64::ZERO,
    }
}

/// One branch (group current) of an element on the DC channel.
pub fn branch_dc(world: &mut Circuit, element: Id<Element>, offset: usize) -> f64 {
    let slot = branch_slot(world, element, Channel::Dc, offset);
    world.state_ref().x_dc.get(slot).copied().unwrap_or(0.0)
}

/// One branch (group current) of an element on the AC channel.
pub fn branch_ac(world: &mut Circuit, element: Id<Element>, offset: usize) -> Complex64 {
    let slot = branch_slot(world, element, Channel::Ac, offset);
    world
        .state_ref()
        .x_ac
        .get(slot)
        .copied()
        .unwrap_or(Complex64::ZERO)
}

fn branch_slot(
    world: &mut Circuit,
    element: Id<Element>,
    channel: Channel,
    offset: usize,
) -> usize {
    let range = world.layout().elements[element.index() as usize]
        .as_ref()
        .expect("element in layout")
        .group_current[channel.index()]
    .clone()
    .expect("element has branches");
    range.start as usize + offset
}

/// One declared output column of an element.
pub fn column(world: &mut Circuit, element: Id<Element>, offset: usize) -> f64 {
    let slot = column_slot(world, element, offset);
    world.output_columns()[slot]
}

fn column_slot(world: &mut Circuit, element: Id<Element>, offset: usize) -> usize {
    let range = world.layout().elements[element.index() as usize]
        .as_ref()
        .expect("element in layout")
        .columns
        .clone()
        .expect("element declares columns");
    range.start as usize + offset
}

/// Generator columns: `(delta, omega, omega_e, p_e, q_e)`.
pub fn generator_columns(world: &mut Circuit, generator: Id<Element>) -> (f64, f64, f64, f64, f64) {
    let slot = column_slot(world, generator, 0);
    let columns = world.output_columns();
    (
        columns[slot],
        columns[slot + 1],
        columns[slot + 2],
        columns[slot + 3],
        columns[slot + 4],
    )
}

/// VSC columns: `(p, q, u_dc, i_dc, x_i)`.
pub fn vsc_columns(world: &mut Circuit, vsc: Id<Element>) -> (f64, f64, f64, f64, f64) {
    let slot = column_slot(world, vsc, 0);
    let columns = world.output_columns();
    (
        columns[slot],
        columns[slot + 1],
        columns[slot + 2],
        columns[slot + 3],
        columns[slot + 4],
    )
}

/// LCC columns: `(alpha, gamma, u_d, i_d, p_ac, q_ac)`.
pub fn lcc_columns(world: &mut Circuit, lcc: Id<Element>) -> (f64, f64, f64, f64, f64, f64) {
    let slot = column_slot(world, lcc, 0);
    let columns = world.output_columns();
    (
        columns[slot],
        columns[slot + 1],
        columns[slot + 2],
        columns[slot + 3],
        columns[slot + 4],
        columns[slot + 5],
    )
}

// ---------------------------------------------------------------------------
// Assertions
// ---------------------------------------------------------------------------

/// Asserts a relative/absolute tolerance.
#[track_caller]
pub fn assert_close(actual: f64, expected: f64, tolerance: f64, label: &str) {
    let scale = actual.abs().max(expected.abs()).max(1.0);
    let error = (actual - expected).abs();
    assert!(
        error <= tolerance * scale,
        "{label}: got {actual}, want {expected} (error {error}, tolerance {tolerance})"
    );
}

/// Asserts a complex relative/absolute tolerance.
#[track_caller]
pub fn assert_complex_close(actual: Complex64, expected: Complex64, tolerance: f64, label: &str) {
    let error = (actual - expected).abs();
    let scale = actual.abs().max(expected.abs()).max(1.0);
    assert!(
        error <= tolerance * scale,
        "{label}: got {actual:?}, want {expected:?} (error {error}, tolerance {tolerance})"
    );
}

/// Asserts that every run-state value is finite.
#[track_caller]
pub fn assert_finite(world: &mut Circuit, label: &str) {
    let columns_ok = world.output_columns().iter().all(|value| value.is_finite());
    let state = world.state_ref();
    assert!(
        state.x_dc.iter().all(|value| value.is_finite())
            && state
                .x_ac
                .iter()
                .all(|value| value.re.is_finite() && value.im.is_finite())
            && state.u.iter().all(|value| value.is_finite())
            && columns_ok,
        "{label}: non-finite value in the run state"
    );
}

// ---------------------------------------------------------------------------
// Dense phasor reference solver
// ---------------------------------------------------------------------------

/// Small dense complex linear algebra for the reference solver.
pub mod cplx {
    use ccineud_core::field::Complex64;

    /// Solves $Ax = b$ with partial pivoting; `None` when singular.
    pub fn solve(matrix: &mut [Vec<Complex64>], rhs: &mut [Complex64]) -> Option<Vec<Complex64>> {
        let n = rhs.len();
        for column in 0..n {
            let mut pivot = column;
            for row in column + 1..n {
                if matrix[row][column].abs() > matrix[pivot][column].abs() {
                    pivot = row;
                }
            }
            if matrix[pivot][column].abs() < 1e-15 {
                return None;
            }
            if pivot != column {
                matrix.swap(pivot, column);
                rhs.swap(pivot, column);
            }
            let pivot_value = matrix[column][column];
            for row in column + 1..n {
                let factor = matrix[row][column] / pivot_value;
                if factor == Complex64::ZERO {
                    continue;
                }
                for col in column..n {
                    let value = matrix[column][col] * factor;
                    matrix[row][col] -= value;
                }
                let value = rhs[column] * factor;
                rhs[row] -= value;
            }
        }
        let mut x = vec![Complex64::ZERO; n];
        for row in (0..n).rev() {
            let mut sum = rhs[row];
            for col in row + 1..n {
                sum -= matrix[row][col] * x[col];
            }
            x[row] = sum / matrix[row][row];
        }
        Some(x)
    }

    /// Inverts a square complex matrix; `None` when singular.
    pub fn inverse(matrix: &[Vec<Complex64>]) -> Option<Vec<Vec<Complex64>>> {
        let n = matrix.len();
        let mut augmented: Vec<Vec<Complex64>> = Vec::with_capacity(n);
        for row in 0..n {
            let mut line = matrix[row].clone();
            for col in 0..n {
                line.push(if col == row {
                    Complex64::ONE
                } else {
                    Complex64::ZERO
                });
            }
            augmented.push(line);
        }
        for column in 0..n {
            let mut pivot = column;
            for row in column + 1..n {
                if augmented[row][column].abs() > augmented[pivot][column].abs() {
                    pivot = row;
                }
            }
            if augmented[pivot][column].abs() < 1e-15 {
                return None;
            }
            augmented.swap(pivot, column);
            let pivot_value = augmented[column][column];
            for col in 0..2 * n {
                augmented[column][col] = augmented[column][col] / pivot_value;
            }
            for row in 0..n {
                if row == column {
                    continue;
                }
                let factor = augmented[row][column];
                if factor == Complex64::ZERO {
                    continue;
                }
                for col in 0..2 * n {
                    let value = augmented[column][col] * factor;
                    augmented[row][col] -= value;
                }
            }
        }
        Some(
            augmented
                .into_iter()
                .map(|line| line[n..].to_vec())
                .collect(),
        )
    }
}

/// A dense complex MNA reference for the AC envelope (or DC) equations.
///
/// The model is the same one the core solves at steady state: `R`, `C` at the
/// reference frequency, $n$-port mutual networks as $Y = (R + j\omega L)^{-1}$, ideal
/// voltage sources and injected currents. Use it to assert a whole circuit, not
/// just one element.
pub struct Phasor {
    nodes: usize,
    reference: usize,
    admittance: Vec<Vec<Complex64>>,
    voltage_sources: Vec<(usize, usize, Complex64)>,
    current_sources: Vec<(usize, usize, Complex64)>,
}

impl Phasor {
    /// New reference network on `nodes` nodes; `reference` is the voltage zero.
    pub fn new(nodes: usize, reference: usize) -> Phasor {
        Phasor {
            nodes,
            reference,
            admittance: vec![vec![Complex64::ZERO; nodes]; nodes],
            voltage_sources: Vec::new(),
            current_sources: Vec::new(),
        }
    }

    /// Admittance between two nodes (current from `a` to `b` is `y*(Va-Vb)`).
    pub fn admittance(&mut self, a: usize, b: usize, y: Complex64) {
        self.admittance[a][a] += y;
        self.admittance[b][b] += y;
        self.admittance[a][b] -= y;
        self.admittance[b][a] -= y;
    }

    /// Resistor.
    pub fn resistor(&mut self, a: usize, b: usize, r: f64) {
        self.admittance(a, b, Complex64::new(1.0 / r, 0.0));
    }

    /// Capacitor at angular frequency `omega`.
    pub fn capacitor(&mut self, a: usize, b: usize, c: f64, omega: f64) {
        self.admittance(a, b, Complex64::new(0.0, omega * c));
    }

    /// One-port series RL branch ($r + j\omega l$).
    pub fn inductor(&mut self, a: usize, b: usize, r: f64, l: f64, omega: f64) {
        let z = Complex64::new(r, omega * l);
        self.admittance(a, b, Complex64::ONE / z);
    }

    /// `n`-port mutual network from its `R`, `l0` and `L0` parameters.
    pub fn mutual(&mut self, ports: &[(usize, usize)], r: &[f64], l0: f64, l0m: &Mat, omega: f64) {
        let n = ports.len();
        assert_eq!(r.len(), n, "one series resistor per port");
        assert_eq!(l0m.nrows(), n, "L0 dimension");
        let mut z = vec![vec![Complex64::ZERO; n]; n];
        for row in 0..n {
            for col in 0..n {
                z[row][col] = Complex64::new(0.0, omega * l0 * l0m.at(row, col));
            }
            z[row][row] += Complex64::new(r[row], 0.0);
        }
        let y = cplx::inverse(&z).expect("full-rank mutual network");
        self.port_admittance(ports, &y);
    }

    /// Stamps a dense $n$-port admittance matrix $i = Yu$.
    pub fn port_admittance(&mut self, ports: &[(usize, usize)], y: &[Vec<Complex64>]) {
        for row in 0..ports.len() {
            for col in 0..ports.len() {
                let value = y[row][col];
                let (a1, b1) = ports[row];
                let (a2, b2) = ports[col];
                self.admittance[a1][a2] += value;
                self.admittance[a1][b2] -= value;
                self.admittance[b1][a2] -= value;
                self.admittance[b1][b2] += value;
            }
        }
    }

    /// Ideal voltage source $V(a) - V(b) = e$.
    pub fn voltage_source(&mut self, a: usize, b: usize, e: Complex64) {
        self.voltage_sources.push((a, b, e));
    }

    /// Current source injecting `i` into node `a` (and removing it from `b`).
    pub fn current_source(&mut self, a: usize, b: usize, i: Complex64) {
        self.current_sources.push((a, b, i));
    }

    /// Solves the network; returns one node voltage per node (reference = 0).
    pub fn solve(&self) -> Vec<Complex64> {
        let keep: Vec<usize> = (0..self.nodes).filter(|n| *n != self.reference).collect();
        let position: Vec<Option<usize>> = {
            let mut map = vec![None; self.nodes];
            for (index, node) in keep.iter().enumerate() {
                map[*node] = Some(index);
            }
            map
        };
        let m = keep.len() + self.voltage_sources.len();
        let mut matrix = vec![vec![Complex64::ZERO; m]; m];
        let mut rhs = vec![Complex64::ZERO; m];
        for (row, node) in keep.iter().enumerate() {
            for (col, other) in keep.iter().enumerate() {
                matrix[row][col] = self.admittance[*node][*other];
            }
            let mut injection = Complex64::ZERO;
            for (a, b, value) in &self.current_sources {
                if *a == *node {
                    injection += *value;
                }
                if *b == *node {
                    injection -= *value;
                }
            }
            rhs[row] = injection;
        }
        for (k, (a, b, e)) in self.voltage_sources.iter().enumerate() {
            let row = keep.len() + k;
            if let Some(col) = position[*a] {
                matrix[row][col] = Complex64::ONE;
                matrix[col][row] = Complex64::ONE;
            }
            if let Some(col) = position[*b] {
                matrix[row][col] = -Complex64::ONE;
                matrix[col][row] = -Complex64::ONE;
            }
            rhs[row] = *e;
        }
        let solution = cplx::solve(&mut matrix, &mut rhs).expect("reference network is solvable");
        let mut voltages = vec![Complex64::ZERO; self.nodes];
        for (index, node) in keep.iter().enumerate() {
            voltages[*node] = solution[index];
        }
        voltages
    }
}

/// Reads the AC envelope of a node as a phasor for the reference solver.
pub fn ac_node_voltage(world: &mut Circuit, node: Id<Node>) -> Complex64 {
    node_ac(world, node)
}

/// Phasor value of a DC-channel voltage (imaginary part is zero).
pub fn dc_node_voltage(world: &mut Circuit, node: Id<Node>) -> Complex64 {
    Complex64::new(node_dc(world, node), 0.0)
}

/// Test-only ideal AC voltage source: a voltage edge with a constant envelope.
#[derive(Debug)]
struct TestAcSource {
    value: Complex64,
}

impl ElementOp for TestAcSource {
    fn fill_element_spec(&self, spec: &mut ElementSpec) {
        spec.clear();
        spec.name = "test_ac_source".into();
        spec.terminals.push(TerminalSpec::new("+", 0));
        spec.terminals.push(TerminalSpec::new("-", 0));
    }

    fn compile_plan(&self, _spec: &ElementSpec, ctx: PlanCtx<'_>, plan: &mut ElementPlan) {
        plan.clear();
        plan.rows = 1;
        plan.k_terms
            .push(PlanTerm::new(0, VarRef::TerminalVoltage(0)));
        plan.k_terms
            .push(PlanTerm::new(0, VarRef::TerminalVoltage(1)));
        plan.edges.push(VoltageEdge::between(0, 1, false, true));
        if ctx.channel == Channel::Ac {
            plan.rhs.push(SourceColumn::data(0, 1.0).with_complex(true));
        }
    }

    fn fill_coefficients(&self, ctx: StampCtx, plan: &ElementPlan, out: &mut Coefficients) {
        out.prepare(plan);
        out.k[0] = Complex64::ONE;
        out.k[1] = -Complex64::ONE;
        if ctx.channel == Channel::Ac {
            out.e[0] = self.value;
        }
    }

    fn sources<'a>(&self, ctx: SourceCtx<'a>) -> (&'a [f64], &'a Mat) {
        let work = ctx.work;
        work.dgdu = Mat::zeros(0, 0);
        (&[], &work.dgdu)
    }

    fn residual<'a>(&self, ctx: ResidualCtx<'a>) -> (&'a [f64], &'a Mat, &'a Mat) {
        let work = ctx.source.work;
        work.dfdu = Mat::zeros(0, 0);
        work.dfdy = Mat::zeros(0, 0);
        (&[], &work.dfdu, &work.dfdy)
    }

    fn outputs<'a>(&self, ctx: OutputCtx<'a>) -> &'a [f64] {
        let work = ctx.work;
        work.out.clear();
        &work.out
    }

    fn clone_box(&self) -> Box<dyn ElementOp> {
        Box::new(TestAcSource { value: self.value })
    }
}
