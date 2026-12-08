//! Numeric layer: `K`/`C`/`E`/`B` coefficients, numeric LU, `H_y`, right-hand
//! side and triangular solves.
//!
//! The numeric product is a function of the compiled product plus
//! `(dt, scheme, omega)`: a structural rebuild reuses the symbolic
//! factorisation, while `R`, `L`, `C`, `dt`, `scheme` or `omega` changes only
//! redo the numeric factorisation.

pub mod coeff;
pub mod factor;
pub mod rhs;

pub use coeff::{BuildCtx, TimeCtx};
pub use factor::Numeric;

use crate::field::Complex64;
use crate::linalg::{SparseLu, SparseMatrix};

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
    use super::{BuildCtx, Numeric, TimeCtx};
    use crate::compile::{compile, Compiled};
    use crate::config::HMode;
    use crate::diag::Code;
    use crate::field::Complex64;
    use crate::linalg::Mat;
    use crate::model::ctx::{OutputCtx, ResidualCtx, SourceCtx};
    use crate::model::spec::{
        Coefficients, ElementPlan, ElementSpec, InterfaceUnknown, MeasureSpec, MeasureTarget,
        PlanCtx, PlanTerm, SourceColumn, StampCtx, TerminalSpec, VarRef,
    };
    use crate::model::{Channel, Element, ElementData, ElementOp, Netlist, Node, Waveform};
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
        netlist.set_preferred_reference(node, true).unwrap();
        node
    }

    fn voltage_of(compiled: &Compiled, node: Id<Node>, channel: Channel, x: &[f64]) -> f64 {
        let index = compiled.layout.nodes[node.index() as usize]
            .unwrap()
            .voltage[channel.index()]
        .expect("node voltage index");
        x[index as usize]
    }

    fn ac_voltage_of(compiled: &Compiled, node: Id<Node>, x: &[Complex64]) -> Complex64 {
        let index = compiled.layout.nodes[node.index() as usize]
            .unwrap()
            .voltage[Channel::Ac.index()]
        .expect("node voltage index");
        x[index as usize]
    }

    #[test]
    fn dc_voltage_divider() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let b = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(10.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let r1 = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(r1, 0, a).unwrap();
        netlist.connect(r1, 1, b).unwrap();
        let r2 = netlist.add_element(ElementData::resistor(2.0));
        netlist.connect(r2, 0, b).unwrap();
        netlist.connect(r2, 1, g).unwrap();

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
    fn ac_voltage_source() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            None,
            Some(Waveform::Const(2.0)),
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, g).unwrap();

        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.blocks.len(), 1);
        assert_eq!(compiled.blocks[0].channel, Channel::Ac);
        let mut numeric = Numeric::build(&compiled, &netlist, build_ctx(0.1)).expect("factors");
        let len = compiled.x_len[Channel::Ac.index()] as usize;
        let x_previous = vec![Complex64::ZERO; len];
        let mut b0 = vec![Complex64::ZERO; len];
        let mut x = vec![Complex64::ZERO; len];
        numeric.b0_ac(&compiled, &x_previous, &mut b0);
        numeric.solve_ac(&compiled, &b0, &mut x);
        let voltage = ac_voltage_of(&compiled, a, &x);
        assert!((voltage.re - 2.0).abs() < 1e-12);
        assert!(voltage.im.abs() < 1e-12);
    }

    #[test]
    fn rc_discharge_matches_trapezoidal_recurrence() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let b = netlist.add_node();
        // 0 V source keeps the block alive and pins `a` to the reference.
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(0.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, b).unwrap();
        let capacitor = netlist.add_element(ElementData::capacitor(1.0));
        netlist.connect(capacitor, 0, b).unwrap();
        netlist.connect(capacitor, 1, g).unwrap();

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

        fn outputs<'a>(&self, _ctx: OutputCtx<'a>) -> (&'a [f64], &'a [Code]) {
            (&[], &[])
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
        netlist.connect(device, 0, g).unwrap();
        netlist.connect(device, 1, a).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, g).unwrap();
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
    fn refreshing_data_sources_updates_b0() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Pwl(vec![(0.0, 0.0), (1.0, 4.0)])),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, g).unwrap();

        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        let mut numeric = Numeric::build(&compiled, &netlist, build_ctx(0.1)).expect("factors");
        let len = compiled.x_len[Channel::Dc.index()] as usize;
        let x_previous = vec![0.0; len];
        let mut b0 = vec![0.0; len];
        let mut x = vec![0.0; len];

        numeric.refresh_sources(
            &compiled,
            &netlist,
            TimeCtx {
                dt: 0.1,
                scheme: Scheme::Trapezoidal,
                omega: 0.0,
                phi: 0.0,
                t: 0.25,
            },
        );
        numeric.b0_dc(&compiled, &x_previous, &mut b0);
        numeric.solve_dc(&compiled, &b0, &mut x);
        assert!((voltage_of(&compiled, a, Channel::Dc, &x) - 1.0).abs() < 1e-12);

        numeric.refresh_sources(
            &compiled,
            &netlist,
            TimeCtx {
                dt: 0.1,
                scheme: Scheme::Trapezoidal,
                omega: 0.0,
                phi: 0.0,
                t: 0.75,
            },
        );
        numeric.b0_dc(&compiled, &x_previous, &mut b0);
        numeric.solve_dc(&compiled, &b0, &mut x);
        assert!((voltage_of(&compiled, a, Channel::Dc, &x) - 3.0).abs() < 1e-12);
    }

    #[test]
    fn numeric_matches_rebuild_parameters() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(1.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        let numeric = Numeric::build(&compiled, &netlist, build_ctx(0.1)).expect("factors");
        assert!(numeric.matches(build_ctx(0.1)));
        assert!(!numeric.matches(BuildCtx {
            dt: 0.05,
            ..build_ctx(0.1)
        }));
    }
}
