//! Numeric layer: `K`/`C`/`E`/`B` coefficients, numeric LU, `H_y`, right-hand
//! side and triangular solves.
//!
//! The numeric product is a function of the compiled product plus
//! `(dt, scheme, omega)`: a structural rebuild reuses the symbolic
//! factorisation, while `R`, `L`, `C`, `dt`, `scheme` or `omega` changes only
//! redo the numeric factorisation.
//!
//! # Affine right-hand side
//!
//! Every discretisation writes the step as
//!
//! $$
//! Kx = b_0 + Bz, \qquad b_0 = Cx_{\text{prev}} + Es(t) + \text{bias}.
//! $$
//!
//! where $K$ holds the left-side coefficients ($R$, $2L/\Delta t$,
//! $2C/\Delta t$, $j\omega C$, $j\omega L$), $C$ maps the previous solution to
//! the right-hand side, $E$ holds the `Data` source values and $B$ maps the
//! interface source values $z$ to the right-hand side. `B` has at most one entry per row because
//! an equation has at most one source column.
//!
//! This is why a step needs one sparse multiplication `C x_prev`, one sparse
//! multiplication `B z` and two triangular solves; no re-assembly and no
//! per-element dispatch happen on the step path.
//!
//! # Block scope
//!
//! Coefficients and factors are stored per `(cluster, channel)` block. A
//! numeric-level edit only rebuilds the blocks of the edited element's cluster;
//! an `omega` change only rebuilds the AC blocks. A structural rebuild throws
//! the whole numeric product away and the next step builds it again, but the
//! symbolic factorisations of unchanged clusters are reused.
//!
//! # Sensitivity
//!
//! $H_y = K^{-1}B$ is kept on the measurement rows and expanded into a real
//! matrix with 2x2 blocks for complex entries. `HMode::Full` optionally also
//! keeps every `x` row, which lets a step commit $x = x_0 + Hz$ without the
//! second triangular solve. Both modes expose the same `H_y` to the interface.

pub mod coeff;
pub mod factor;
pub mod rhs;

pub use coeff::BuildCtx;
pub use factor::Numeric;

use crate::field::Complex64;
use crate::linalg::{SparseLu, SparseMatrix};
use crate::model::{Channel, Element};
use ccineud_util::id::Id;

/// Failure to build or rebuild the numeric product.
///
/// A caller cannot predict either case without running the factorisation, so
/// this stays an error rather than an assertion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NumericError {
    /// An element produced a non-finite coefficient.
    NonFiniteCoefficients {
        /// Element whose coefficients are not finite.
        element: Id<Element>,
    },
    /// A numeric LU factorisation hit a zero pivot.
    Singular {
        /// Cluster being factorised.
        cluster: u32,
        /// Channel of the factorised block.
        channel: Channel,
    },
}

impl std::fmt::Display for NumericError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NumericError::NonFiniteCoefficients { element } => {
                write!(f, "element {element:?} produced non-finite coefficients")
            }
            NumericError::Singular { cluster, channel } => write!(
                f,
                "numeric LU pivot vanished in cluster {cluster} ({channel:?})"
            ),
        }
    }
}

impl std::error::Error for NumericError {}

/// Numeric matrices, factors and right-hand-side constants of one cluster.
///
/// `K` and `C` have the cluster's patterns (shared by both channels); the
/// values, the numeric factors and the bias vector are per channel, and are
/// `None` when that channel's block is skipped.
#[derive(Debug, Default)]
pub struct ClusterNumeric {
    /// `K` on the DC channel.
    pub k_dc: Option<SparseMatrix<f64>>,
    /// `K` on the AC channel.
    pub k_ac: Option<SparseMatrix<Complex64>>,
    /// `C` on the DC channel.
    pub c_dc: Option<SparseMatrix<f64>>,
    /// `C` on the AC channel.
    pub c_ac: Option<SparseMatrix<Complex64>>,
    /// Numeric LU of `K` on the DC channel.
    pub lu_dc: Option<SparseLu<f64>>,
    /// Numeric LU of `K` on the AC channel.
    pub lu_ac: Option<SparseLu<Complex64>>,
    /// Right-hand-side constants on the DC channel.
    pub bias_dc: Vec<f64>,
    /// Right-hand-side constants on the AC channel.
    pub bias_ac: Vec<Complex64>,
    /// Numeric rebuild counters per channel (diagnostics/tests only).
    pub rebuilds: [u64; 2],
}

#[cfg(test)]
mod tests {
    use super::{BuildCtx, Numeric};
    use crate::compile::{compile, Compiled};
    use crate::config::HMode;
    use crate::field::Complex64;
    use crate::linalg::Mat;
    use crate::model::ctx::{OutputCtx, ResidualCtx, SourceCtx};
    use crate::model::spec::{
        Coefficients, ElementPlan, ElementSpec, InterfaceUnknown, MeasureSpec, MeasureTarget,
        PlanCtx, PlanTerm, SourceColumn, StampCtx, TerminalSpec, VarRef,
    };
    use crate::model::{Channel, Element, ElementData, ElementOp, Netlist, Node};
    use crate::scheme::Scheme;
    use ccineud_util::id::Id;

    fn build_ctx(dt: f64) -> BuildCtx {
        BuildCtx {
            dt,
            scheme: Scheme::Trapezoidal,
            omega: 0.0,
        }
    }

    fn reference_node(netlist: &mut Netlist) -> Id<Node> {
        let node = netlist.add_node();
        netlist.set_preferred_reference(node, true);
        node
    }

    fn voltage_of(compiled: &Compiled, node: Id<Node>, channel: Channel, x: &[f64]) -> f64 {
        let index = compiled.layout.nodes[node.index() as usize]
            .unwrap()
            .voltage[channel.index()]
        .expect("node voltage index");
        x[index as usize]
    }

    #[test]
    fn dc_voltage_divider() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let b = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(Some(10.0)));
        netlist.connect(source, 0, a);
        netlist.connect(source, 1, g);
        let r1 = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(r1, 0, a);
        netlist.connect(r1, 1, b);
        let r2 = netlist.add_element(ElementData::resistor(2.0));
        netlist.connect(r2, 0, b);
        netlist.connect(r2, 1, g);

        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        let mut numeric = Numeric::build(&compiled, &netlist, build_ctx(0.1)).expect("factors");
        let len = compiled.x_len[Channel::Dc.index()] as usize;
        let mut x_previous = vec![0.0; len];
        let mut b0 = vec![0.0; len];
        let mut x = vec![0.0; len];
        numeric.b0_dc(&compiled, &x_previous, &mut b0);
        numeric.solve_dc(&compiled, &b0, &mut x);
        assert!((voltage_of(&compiled, a, Channel::Dc, &x) - 10.0).abs() < 1e-12);
        assert!((voltage_of(&compiled, b, Channel::Dc, &x) - 20.0 / 3.0).abs() < 1e-12);
        // A second solve of the same rhs is stable.
        let mut again = vec![0.0; len];
        numeric.solve_dc(&compiled, &b0, &mut again);
        assert_eq!(x, again);
        x_previous.copy_from_slice(&x);
    }

    #[test]
    fn rc_discharge_matches_trapezoidal_recurrence() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let b = netlist.add_node();
        // 0 V source keeps the block alive and pins `a` to the reference.
        let source = netlist.add_element(ElementData::voltage_source(Some(0.0)));
        netlist.connect(source, 0, a);
        netlist.connect(source, 1, g);
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, b);
        let capacitor = netlist.add_element(ElementData::capacitor(1.0));
        netlist.connect(capacitor, 0, b);
        netlist.connect(capacitor, 1, g);

        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        let dt = 0.1;
        let mut numeric = Numeric::build(&compiled, &netlist, build_ctx(dt)).expect("factors");
        let len = compiled.x_len[Channel::Dc.index()] as usize;
        let mut x_previous = vec![0.0; len];
        let b_index = compiled.layout.nodes[b.index() as usize].unwrap().voltage
            [Channel::Dc.index()]
        .unwrap() as usize;
        x_previous[b_index] = 1.0;
        let mut b0 = vec![0.0; len];
        let mut x = vec![0.0; len];
        numeric.b0_dc(&compiled, &x_previous, &mut b0);
        numeric.solve_dc(&compiled, &b0, &mut x);
        let expected = 20.0 / 21.0;
        assert!((voltage_of(&compiled, b, Channel::Dc, &x) - expected).abs() < 1e-12);

        // The next step is the consistent trapezoidal decay: 19/21 per step.
        let mut b0_next = vec![0.0; len];
        let mut next = vec![0.0; len];
        numeric.b0_dc(&compiled, &x, &mut b0_next);
        numeric.solve_dc(&compiled, &b0_next, &mut next);
        let expected_next = expected * (1.0 - dt / 2.0) / (1.0 + dt / 2.0);
        assert!((voltage_of(&compiled, b, Channel::Dc, &next) - expected_next).abs() < 1e-12);
    }

    /// A minimal interface device: an ideal voltage source between its own two
    /// terminals with the source value as an interface unknown, measuring its
    /// own terminal voltage.
    #[derive(Debug)]
    struct InterfaceSource;

    impl ElementOp for InterfaceSource {
        fn fill_element_spec(&self, spec: &mut ElementSpec) {
            spec.clear();
            spec.name = "interface_source".into();
            spec.terminals.push(TerminalSpec::new("+", 0));
            spec.terminals.push(TerminalSpec::new("-", 0));
            spec.unknowns.push(InterfaceUnknown::real("z"));
            spec.measures.push(MeasureSpec::real(
                Channel::Dc,
                MeasureTarget::Voltage { a: 0, b: 1 },
            ));
        }

        fn compile_plan(&self, _spec: &ElementSpec, ctx: PlanCtx<'_>, plan: &mut ElementPlan) {
            plan.clear();
            plan.rows = 1;
            plan.k_terms
                .push(PlanTerm::new(0, VarRef::TerminalVoltage(0)));
            plan.k_terms
                .push(PlanTerm::new(0, VarRef::TerminalVoltage(1)));
            if ctx.channel == Channel::Dc {
                plan.rhs.push(SourceColumn::interface(0));
            }
        }

        fn fill_coefficients(&self, ctx: StampCtx, plan: &ElementPlan, out: &mut Coefficients) {
            out.prepare(plan);
            let _ = ctx;
            out.k[0] = Complex64::new(1.0, 0.0);
            out.k[1] = Complex64::new(-1.0, 0.0);
        }

        fn sources<'a>(&self, ctx: SourceCtx<'a>) -> (&'a [f64], &'a Mat) {
            let SourceCtx { u, work, .. } = ctx;
            work.z[0] = u[0];
            work.dgdu.set(0, 0, 1.0);
            (&work.z, &work.dgdu)
        }

        fn residual<'a>(&self, ctx: ResidualCtx<'a>) -> (&'a [f64], &'a Mat, &'a Mat) {
            let ResidualCtx { source, y, .. } = ctx;
            let work = source.work;
            work.f[0] = source.u[0] - y[0];
            work.dfdu.set(0, 0, 1.0);
            work.dfdy.set(0, 0, -1.0);
            (&work.f, &work.dfdu, &work.dfdy)
        }

        fn outputs<'a>(&self, _ctx: OutputCtx<'a>) -> &'a [f64] {
            &[]
        }

        fn clone_box(&self) -> Box<dyn ElementOp> {
            Box::new(InterfaceSource)
        }
    }

    fn interface_circuit() -> (Netlist, Id<Node>, Id<Node>, Id<Element>, Id<Element>) {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let device = netlist.add_element(ElementData::dynamic(Box::new(InterfaceSource)));
        netlist.connect(device, 0, g);
        netlist.connect(device, 1, a);
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, g);
        (netlist, g, a, device, resistor)
    }

    #[test]
    fn hy_of_an_interface_voltage_source_is_one() {
        let (netlist, _g, _a, _device, _resistor) = interface_circuit();
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.layout.n_y, 1);
        assert_eq!(compiled.n_z, 1);
        let numeric = Numeric::build(&compiled, &netlist, build_ctx(0.1)).expect("factors");
        assert_eq!(numeric.hy().rows, 1);
        assert_eq!(numeric.hy().cols, 1);
        assert!((numeric.hy().at(0, 0) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn full_sensitivity_reproduces_the_second_solve() {
        let (netlist, _g, _a, _device, _resistor) = interface_circuit();
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        let ctx = build_ctx(0.1);
        let mut numeric =
            Numeric::build_with(&compiled, &netlist, ctx, HMode::Full).expect("factors");
        assert!(numeric.full_h().is_some());
        // The interface still reads the same measurement rows.
        assert_eq!(numeric.hy().rows, 1);
        assert!((numeric.hy().at(0, 0) - 1.0).abs() < 1e-12);

        let len = compiled.x_len[Channel::Dc.index()] as usize;
        let x_previous = vec![0.0; len];
        let mut b0 = vec![0.0; len];
        numeric.b0_dc(&compiled, &x_previous, &mut b0);
        let mut x0 = vec![0.0; len];
        numeric.solve_dc(&compiled, &b0, &mut x0);
        let ac_len = compiled.x_len[Channel::Ac.index()] as usize;
        let x0_ac = vec![Complex64::ZERO; ac_len];
        for value in [0.0, 1.0, -2.5] {
            let z = [value];
            let mut b = b0.clone();
            numeric.add_interface_rhs_dc(&compiled, &z, &mut b);
            let mut want = vec![0.0; len];
            numeric.solve_dc(&compiled, &b, &mut want);

            let mut got = vec![0.0; len];
            let mut got_ac = vec![Complex64::ZERO; ac_len];
            numeric.apply_full_h(&compiled, &z, &x0, &x0_ac, &mut got, &mut got_ac);
            for index in 0..len {
                assert!(
                    (got[index] - want[index]).abs() < 1e-12,
                    "row {index}: full {got:?}, solve {want:?}"
                );
            }
            assert!(got_ac
                .iter()
                .all(|value| value.re == 0.0 && value.im == 0.0));
        }
    }

    #[test]
    fn interface_rhs_moves_the_solution() {
        let (netlist, _g, a, _device, _resistor) = interface_circuit();
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        let mut numeric = Numeric::build(&compiled, &netlist, build_ctx(0.1)).expect("factors");
        let len = compiled.x_len[Channel::Dc.index()] as usize;
        let x_previous = vec![0.0; len];
        let mut b0 = vec![0.0; len];
        numeric.b0_dc(&compiled, &x_previous, &mut b0);
        let mut x0 = vec![0.0; len];
        numeric.solve_dc(&compiled, &b0, &mut x0);
        assert!(voltage_of(&compiled, a, Channel::Dc, &x0).abs() < 1e-12);

        let z = [2.0];
        let mut b = b0.clone();
        numeric.add_interface_rhs_dc(&compiled, &z, &mut b);
        let mut x = vec![0.0; len];
        numeric.solve_dc(&compiled, &b, &mut x);
        // Device equation is V(g) - V(a) = z, so V(a) = -z.
        assert!((voltage_of(&compiled, a, Channel::Dc, &x) + 2.0).abs() < 1e-12);
    }

    #[test]
    fn data_source_value_is_baked_at_build() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(Some(2.0)));
        netlist.connect(source, 0, a);
        netlist.connect(source, 1, g);
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, g);

        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        let mut numeric = Numeric::build(&compiled, &netlist, build_ctx(0.1)).expect("factors");
        let len = compiled.x_len(Channel::Dc) as usize;
        let x_previous = vec![0.0; len];
        let mut b0 = vec![0.0; len];
        let mut x = vec![0.0; len];
        numeric.b0_dc(&compiled, &x_previous, &mut b0);
        numeric.solve_dc(&compiled, &b0, &mut x);
        assert!((voltage_of(&compiled, a, Channel::Dc, &x) - 2.0).abs() < 1e-12);
    }

    #[test]
    fn numeric_matches_rebuild_parameters() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(Some(1.0)));
        netlist.connect(source, 0, a);
        netlist.connect(source, 1, g);
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        let numeric = Numeric::build(&compiled, &netlist, build_ctx(0.1)).expect("factors");
        assert!(numeric.matches(build_ctx(0.1)));
        assert!(!numeric.matches(BuildCtx {
            dt: 0.05,
            ..build_ctx(0.1)
        }));
    }
}
