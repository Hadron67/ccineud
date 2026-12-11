//! The single-step kernel.
//!
//! A step is: choose a candidate step size `dt / attempt`, rebuild the numeric
//! product if `(dt, scheme, omega)` changed, solve `x0 = K^{-1} b0`, gather the
//! measurements, run the interface Newton, solve `x = K^{-1}(b0 + B z)`, then
//! commit. Everything before the commit writes into scratch buffers, so a
//! failed attempt needs no rollback.

use crate::compile::Compiled;
use crate::config::{Config, HMode};
use crate::diag::{Warning, WarningKind};
use crate::field::Complex64;
use crate::interface::{
    self, InterfaceStep, InterfaceWorkspace, NewtonFailure, NewtonFailureKind, OutputStep,
};
use crate::model::{Channel, Element, Netlist};
use crate::scheme::Scheme;
use crate::solve::{BuildCtx, Numeric, NumericError};
use ccineud_util::id::Id;

/// Failure of one `advance` call.
///
/// The step machinery cannot be checked without running it, so these failures
/// are returned; invalid arguments and a pending edit are programming errors and
/// panic before the step starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// The interface Newton exhausted its iteration limit.
    NotConverged {
        /// Iterations performed.
        iterations: u32,
    },
    /// A factorisation or Newton Jacobian hit a zero pivot.
    Singular {
        /// Cluster of the singular block, if it is a network factorisation.
        cluster: Option<u32>,
        /// Channel of the singular block.
        channel: Option<Channel>,
    },
    /// A coefficient or solution value became non-finite.
    NonFinite {
        /// Element whose coefficients are not finite, if that is the source.
        element: Option<Id<Element>>,
    },
    /// An element implementation violated its declared slice/matrix sizes.
    ContractViolation {
        /// Element that violated its contract.
        element: Id<Element>,
    },
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::NotConverged { iterations } => {
                write!(
                    f,
                    "simulation did not converge after {iterations} iteration(s)"
                )
            }
            RunError::Singular { cluster, channel } => match (cluster, channel) {
                (Some(cluster), Some(channel)) => write!(
                    f,
                    "numeric factorisation is singular (cluster {cluster}, {channel:?})"
                ),
                _ => f.write_str("a simulation Jacobian is singular"),
            },
            RunError::NonFinite { element } => match element {
                Some(element) => write!(f, "element {element:?} produced a non-finite value"),
                None => f.write_str("the simulation produced a non-finite value"),
            },
            RunError::ContractViolation { element } => {
                write!(f, "element {element:?} violated its declaration")
            }
        }
    }
}

impl std::error::Error for RunError {}

impl From<NumericError> for RunError {
    fn from(error: NumericError) -> RunError {
        match error {
            NumericError::NonFiniteCoefficients { element } => RunError::NonFinite {
                element: Some(element),
            },
            NumericError::Singular { cluster, channel } => RunError::Singular {
                cluster: Some(cluster),
                channel: Some(channel),
            },
        }
    }
}

impl From<NewtonFailure> for RunError {
    fn from(failure: NewtonFailure) -> RunError {
        match failure.kind {
            NewtonFailureKind::NotConverged => RunError::NotConverged {
                iterations: failure.iterations,
            },
            NewtonFailureKind::Singular => RunError::Singular {
                cluster: None,
                channel: None,
            },
            NewtonFailureKind::NonFinite => RunError::NonFinite { element: None },
            NewtonFailureKind::ContractViolation { element } => {
                RunError::ContractViolation { element }
            }
        }
    }
}

use super::state::State;

/// Preallocated step scratch.
#[derive(Debug)]
pub struct RunWorkspace {
    /// `b0` of the DC channel.
    pub b0_dc: Vec<f64>,
    /// `b0` of the AC channel.
    pub b0_ac: Vec<Complex64>,
    /// `b0 + B z` of the DC channel.
    pub b_dc: Vec<f64>,
    /// `b0 + B z` of the AC channel.
    pub b_ac: Vec<Complex64>,
    /// `x0 = K^{-1} b0`.
    pub x0_dc: Vec<f64>,
    /// `x0 = K^{-1} b0`.
    pub x0_ac: Vec<Complex64>,
    /// `x = K^{-1}(b0 + B z)`.
    pub x_new_dc: Vec<f64>,
    /// `x = K^{-1}(b0 + B z)`.
    pub x_new_ac: Vec<Complex64>,
    /// `M x0`.
    pub y0: Vec<f64>,
    /// `M x` of the previous step.
    pub y_prev: Vec<f64>,
    /// Newton guess for `u`.
    pub u_scratch: Vec<f64>,
    /// Newton iterate of `z`.
    pub z_scratch: Vec<f64>,
    /// Newton iterate of `y`.
    pub y_scratch: Vec<f64>,
    /// Interface evaluation buffers.
    pub interface: InterfaceWorkspace,
}

impl RunWorkspace {
    /// Builds the workspace from a compiled product.
    pub fn new(compiled: &Compiled) -> RunWorkspace {
        let x_dc = compiled.x_len(crate::model::Channel::Dc) as usize;
        let x_ac = compiled.x_len(crate::model::Channel::Ac) as usize;
        RunWorkspace {
            b0_dc: vec![0.0; x_dc],
            b0_ac: vec![Complex64::ZERO; x_ac],
            b_dc: vec![0.0; x_dc],
            b_ac: vec![Complex64::ZERO; x_ac],
            x0_dc: vec![0.0; x_dc],
            x0_ac: vec![Complex64::ZERO; x_ac],
            x_new_dc: vec![0.0; x_dc],
            x_new_ac: vec![Complex64::ZERO; x_ac],
            y0: vec![0.0; compiled.layout.n_y as usize],
            y_prev: vec![0.0; compiled.layout.n_y as usize],
            u_scratch: vec![0.0; compiled.layout.n_u as usize],
            z_scratch: vec![0.0; compiled.n_z as usize],
            y_scratch: vec![0.0; compiled.layout.n_y as usize],
            interface: InterfaceWorkspace::new(compiled),
        }
    }
}

/// Outcome of an accepted step.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AcceptedStep {
    /// Accepted step size.
    pub dt: f64,
    /// Attempts needed.
    pub attempts: u32,
}

/// Advances one step by the largest candidate not exceeding `dt`.
///
/// The candidates are `dt`, `dt / 2`, `dt / 3`, … up to `max_attempts`. The
/// scheme is fixed for the whole call. On success the state is committed and
/// the output columns are refreshed; on failure the state is untouched. Rejected
/// attempts that are retried are reported through `warnings`
/// (`StepRejectedRetry`).
#[allow(clippy::too_many_arguments)]
pub fn advance(
    compiled: &Compiled,
    netlist: &Netlist,
    config: &Config,
    dt: f64,
    scheme: Scheme,
    max_attempts: u32,
    state: &mut State,
    numeric: &mut Numeric,
    workspace: &mut RunWorkspace,
    warnings: &mut Vec<Warning>,
) -> Result<AcceptedStep, RunError> {
    assert!(
        dt.is_finite() && dt > 0.0,
        "the step size must be finite and positive"
    );
    assert!(max_attempts >= 1, "the attempt limit must be positive");
    let mut last_failure: Option<RunError> = None;

    for attempt in 1..=max_attempts {
        let candidate = dt / f64::from(attempt);
        if !(candidate.is_finite() && candidate > 0.0) {
            break;
        }
        let build = BuildCtx {
            dt: candidate,
            scheme,
            omega: state.omega,
        };
        if !numeric.matches(build) {
            *numeric = Numeric::build_with(compiled, netlist, build, numeric.h_mode())?;
            state.refactorizations += 1;
        }

        let phi_end = state.phi + state.omega * candidate;
        numeric.b0_dc(compiled, &state.x_dc, &mut workspace.b0_dc);
        numeric.b0_ac(compiled, &state.x_ac, &mut workspace.b0_ac);
        numeric.solve_dc(compiled, &workspace.b0_dc, &mut workspace.x0_dc);
        numeric.solve_ac(compiled, &workspace.b0_ac, &mut workspace.x0_ac);
        interface::gather_measurements(
            compiled,
            &workspace.x0_dc,
            &workspace.x0_ac,
            &mut workspace.y0,
        );
        interface::gather_measurements(compiled, &state.x_dc, &state.x_ac, &mut workspace.y_prev);
        workspace.u_scratch.copy_from_slice(&state.u);
        let step = InterfaceStep {
            dt: candidate,
            scheme,
            omega: state.omega,
            phi: phi_end,
            atol: config.atol,
            rtol: config.rtol,
            max_iter: config.max_iter,
        };
        let newton = workspace.interface.solve_step(
            compiled,
            netlist,
            step,
            numeric.hy(),
            &workspace.y0,
            &state.u,
            &mut workspace.u_scratch,
            &mut workspace.z_scratch,
            &mut workspace.y_scratch,
            &workspace.y_prev,
        );
        match newton {
            Ok(()) => {
                if numeric.h_mode() == HMode::Full {
                    // `x = x0 + H z`, no second triangular solve.
                    numeric.apply_full_h(
                        compiled,
                        &workspace.z_scratch,
                        &workspace.x0_dc,
                        &workspace.x0_ac,
                        &mut workspace.x_new_dc,
                        &mut workspace.x_new_ac,
                    );
                } else {
                    workspace.b_dc.copy_from_slice(&workspace.b0_dc);
                    workspace.b_ac.copy_from_slice(&workspace.b0_ac);
                    numeric.add_interface_rhs_dc(
                        compiled,
                        &workspace.z_scratch,
                        &mut workspace.b_dc,
                    );
                    numeric.add_interface_rhs_ac(
                        compiled,
                        &workspace.z_scratch,
                        &mut workspace.b_ac,
                    );
                    numeric.solve_dc(compiled, &workspace.b_dc, &mut workspace.x_new_dc);
                    numeric.solve_ac(compiled, &workspace.b_ac, &mut workspace.x_new_ac);
                }

                if !solution_is_finite(
                    &workspace.x_new_dc,
                    &workspace.x_new_ac,
                    &workspace.u_scratch,
                    &workspace.z_scratch,
                    &workspace.y_scratch,
                ) {
                    last_failure = Some(RunError::NonFinite { element: None });
                    if attempt < max_attempts {
                        warnings.push(Warning::new(WarningKind::StepRejected));
                    }
                    continue;
                }

                core::mem::swap(&mut state.x_dc, &mut workspace.x_new_dc);
                core::mem::swap(&mut state.x_ac, &mut workspace.x_new_ac);
                #[cfg(debug_assertions)]
                debug_check_kcl(numeric, compiled, &workspace.b_dc, &workspace.b_ac, state);
                state.u_prev.copy_from_slice(&state.u);
                state.u.copy_from_slice(&workspace.u_scratch);
                state.z.copy_from_slice(&workspace.z_scratch);
                state.y_prev.copy_from_slice(&workspace.y_prev);
                state.y.copy_from_slice(&workspace.y_scratch);
                state.phi = phi_end;
                state.dt = candidate;
                state.scheme = scheme;
                state.step_count += 1;

                let output_step = OutputStep {
                    dt: candidate,
                    scheme,
                    omega: state.omega,
                    phi: state.phi,
                };
                let mut output_warnings: Vec<Warning> = Vec::new();
                interface::evaluate_outputs(
                    &mut workspace.interface,
                    compiled,
                    netlist,
                    output_step,
                    &state.u,
                    &state.u_prev,
                    &state.y,
                    &state.y_prev,
                    &state.x_dc,
                    &state.x_ac,
                    &mut state.columns,
                    &mut output_warnings,
                );
                state.warnings = output_warnings;
                state.columns_dirty = false;
                return Ok(AcceptedStep {
                    dt: candidate,
                    attempts: attempt,
                });
            }
            Err(failure) => {
                last_failure = Some(failure.into());
                if attempt < max_attempts {
                    warnings.push(Warning::new(WarningKind::StepRejected));
                }
            }
        }
    }

    state.rejected_steps += 1;
    Err(last_failure.unwrap_or(RunError::NotConverged { iterations: 0 }))
}

fn solution_is_finite(x_dc: &[f64], x_ac: &[Complex64], u: &[f64], z: &[f64], y: &[f64]) -> bool {
    x_dc.iter().all(|value| value.is_finite())
        && x_ac.iter().all(|value| value.is_finite())
        && u.iter().all(|value| value.is_finite())
        && z.iter().all(|value| value.is_finite())
        && y.iter().all(|value| value.is_finite())
}

/// Debug-build KCL/numbering consistency check.
///
/// The node rows of every block contain only the KCL stamps generated by the
/// numbering stage. This recomputes those rows from the assembled `K` and
/// compares them with the stamp table at the committed `x`: a stamp that points
/// at another cluster's column (the failure mode behind the cross-cluster bug)
/// shows up here even when the solve itself is fine. The physical residual left
/// over by the solve is not asserted: a static-pivot LU at an extreme `dt` is
/// allowed to be inaccurate.
#[cfg(debug_assertions)]
fn debug_check_kcl(
    numeric: &Numeric,
    compiled: &Compiled,
    b_dc: &[f64],
    b_ac: &[Complex64],
    state: &State,
) {
    for (block_index, block) in compiled.blocks.iter().enumerate() {
        let node_rows = block.node_voltage_count as usize;
        if node_rows == 0 || block.kcl_stamps.is_empty() {
            continue;
        }
        let x_len = block.x_len as usize;
        let row_start = block.row_start as usize;
        let b: Vec<f64> = match block.channel {
            crate::model::Channel::Dc => b_dc[row_start..row_start + block.rows as usize].to_vec(),
            crate::model::Channel::Ac => b_ac[row_start..row_start + block.rows as usize]
                .iter()
                .map(|value| value.re)
                .collect(),
        };
        let x = match block.channel {
            crate::model::Channel::Dc => {
                state.x_dc[block.x_start as usize..block.x_start as usize + x_len].to_vec()
            }
            crate::model::Channel::Ac => state.x_ac
                [block.x_start as usize..block.x_start as usize + x_len]
                .iter()
                .map(|value| value.re)
                .collect(),
        };
        let mut kx = vec![0.0f64; x_len];
        match block.channel {
            crate::model::Channel::Dc => {
                let Some(k) = numeric.clusters[block.cluster as usize].k_dc.as_ref() else {
                    continue;
                };
                k.mul_vec(&x, &mut kx);
            }
            crate::model::Channel::Ac => {
                let Some(k) = numeric.clusters[block.cluster as usize].k_ac.as_ref() else {
                    continue;
                };
                let complex_x: Vec<Complex64> =
                    state.x_ac[block.x_start as usize..block.x_start as usize + x_len].to_vec();
                let mut complex_kx = vec![Complex64::ZERO; x_len];
                k.mul_vec(&complex_x, &mut complex_kx);
                for (slot, value) in complex_kx.iter().enumerate() {
                    kx[slot] = value.re;
                }
            }
        }
        let mut stamp_residual = vec![0.0f64; node_rows];
        let mut scale = vec![0.0f64; node_rows];
        for stamp in &block.kcl_stamps {
            let row = stamp.row as usize;
            if row >= node_rows {
                continue;
            }
            let column = stamp.col as usize;
            let value = x.get(column).copied().unwrap_or(0.0);
            stamp_residual[row] += stamp.sign * value;
            scale[row] += value.abs();
        }
        for row in 0..node_rows {
            // `K x - b` recomputed through the matrix pattern must equal the
            // stamp table; both are the same row of `K`.
            let matrix_row = kx[row] - b[row];
            let limit = 1e-9 * (1.0 + scale[row]);
            debug_assert!(
                (matrix_row - stamp_residual[row]).abs() <= limit,
                "KCL stamp mismatch at block {block_index} row {row}: \
                 stamps {} vs matrix {matrix_row}",
                stamp_residual[row]
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{advance, BuildCtx, Config, RunError, RunWorkspace, Scheme, State};
    use crate::compile::compile;
    use crate::config::{InitTarget, InitialValue, Segment};
    use crate::diag::{Warning, WarningKind};
    use crate::model::{Channel, ElementData, Generator, Netlist, Node};
    use crate::solve::Numeric;
    use ccineud_util::id::Id;

    const MAX_ATTEMPTS: u32 = 8;

    fn reference_node(netlist: &mut Netlist) -> Id<Node> {
        let node = netlist.add_node();
        netlist.set_preferred_reference(node, true);
        node
    }

    fn rc_circuit() -> (Netlist, Id<Node>, Id<Node>) {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let b = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(Some(0.0)));
        netlist.connect(source, 0, a);
        netlist.connect(source, 1, g);
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, b);
        let capacitor = netlist.add_element(ElementData::capacitor(1.0));
        netlist.connect(capacitor, 0, b);
        netlist.connect(capacitor, 1, g);
        (netlist, b, g)
    }

    fn rc_config() -> Config {
        Config {
            atol: 1e-10,
            rtol: 1e-10,
            max_iter: 30,
            initial_omega: 0.0,
            init: crate::config::InitialPlan {
                channels: [true, false],
                values: vec![InitialValue {
                    channel: Some(Channel::Dc),
                    target: InitTarget::Node(Id::<Node>::new(2)),
                    segment: Segment::NodeVoltage,
                    index: 0,
                    value: 1.0,
                }],
            },
            ..Config::default()
        }
    }

    fn build(
        netlist: &Netlist,
        config: &Config,
    ) -> (crate::compile::Compiled, Numeric, State, RunWorkspace) {
        let compiled = compile(netlist, config.init.channels, 0).expect("compiles");
        let numeric = Numeric::build(
            &compiled,
            netlist,
            BuildCtx {
                dt: 0.1,
                scheme: Scheme::Trapezoidal,
                omega: config.initial_omega,
            },
        )
        .expect("factors");
        let state = State::new(&compiled, config, 0).expect("initializes");
        let workspace = RunWorkspace::new(&compiled);
        (compiled, numeric, state, workspace)
    }

    #[test]
    fn rc_step_matches_trapezoidal_response() {
        let (netlist, b, _g) = rc_circuit();
        let config = rc_config();
        let (compiled, mut numeric, mut state, mut workspace) = build(&netlist, &config);
        let slot = compiled.layout.nodes[b.index() as usize].unwrap().voltage[Channel::Dc.index()]
            .unwrap() as usize;
        assert!((state.x_dc[slot] - 1.0).abs() < 1e-12);

        let first = advance(
            &compiled,
            &netlist,
            &config,
            0.1,
            Scheme::Trapezoidal,
            MAX_ATTEMPTS,
            &mut state,
            &mut numeric,
            &mut workspace,
            &mut Vec::<Warning>::new(),
        )
        .expect("first step");
        assert_eq!(first.attempts, 1);
        assert!((state.x_dc[slot] - 20.0 / 21.0).abs() < 1e-10);
        assert_eq!(state.step_count, 1);
        assert!((state.dt - 0.1).abs() < 1e-12);

        advance(
            &compiled,
            &netlist,
            &config,
            0.1,
            Scheme::Trapezoidal,
            MAX_ATTEMPTS,
            &mut state,
            &mut numeric,
            &mut workspace,
            &mut Vec::<Warning>::new(),
        )
        .expect("second step");
        let expected = (20.0 / 21.0) * (1.0 - 0.1 / 2.0) / (1.0 + 0.1 / 2.0);
        assert!((state.x_dc[slot] - expected).abs() < 1e-10);
        assert_eq!(state.step_count, 2);
    }

    #[test]
    fn stepping_is_deterministic() {
        let (netlist, b, _g) = rc_circuit();
        let config = rc_config();
        let (compiled_a, mut numeric_a, mut state_a, mut workspace_a) = build(&netlist, &config);
        let (compiled_b, mut numeric_b, mut state_b, mut workspace_b) = build(&netlist, &config);
        for _ in 0..4 {
            advance(
                &compiled_a,
                &netlist,
                &config,
                0.1,
                Scheme::Trapezoidal,
                MAX_ATTEMPTS,
                &mut state_a,
                &mut numeric_a,
                &mut workspace_a,
                &mut Vec::<Warning>::new(),
            )
            .unwrap();
            advance(
                &compiled_b,
                &netlist,
                &config,
                0.1,
                Scheme::Trapezoidal,
                MAX_ATTEMPTS,
                &mut state_b,
                &mut numeric_b,
                &mut workspace_b,
                &mut Vec::<Warning>::new(),
            )
            .unwrap();
        }
        assert_eq!(state_a.x_dc, state_b.x_dc);
        assert_eq!(state_a.x_ac, state_b.x_ac);
        assert_eq!(state_a.columns, state_b.columns);
        let slot = compiled_a.layout.nodes[b.index() as usize].unwrap().voltage[Channel::Dc.index()]
            .unwrap() as usize;
        assert!(state_a.x_dc[slot].abs() < 1.0);
    }

    #[test]
    fn generator_step_commits_the_swing_equations() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let generator = netlist.add_element(ElementData::generator(Generator::new(
            1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
        )));
        netlist.connect(generator, 0, a);
        netlist.connect(generator, 1, g);
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, g);

        let config = Config {
            atol: 1e-10,
            rtol: 1e-10,
            max_iter: 40,
            initial_omega: 1.0,
            init: crate::config::InitialPlan {
                channels: [false, false],
                values: vec![InitialValue {
                    channel: None,
                    target: InitTarget::Element(generator),
                    segment: Segment::InterfaceUnknown,
                    index: 1,
                    value: 1.0,
                }],
            },
            ..Config::default()
        };
        let compiled = compile(&netlist, config.init.channels, 0).expect("compiles");
        let mut numeric = Numeric::build(
            &compiled,
            &netlist,
            BuildCtx {
                dt: 0.01,
                scheme: Scheme::Trapezoidal,
                omega: config.initial_omega,
            },
        )
        .expect("factors");
        let mut state = State::new(&compiled, &config, 0).expect("initializes");
        let mut workspace = RunWorkspace::new(&compiled);
        assert!((state.u[1] - 1.0).abs() < 1e-12);

        let accepted = advance(
            &compiled,
            &netlist,
            &config,
            0.01,
            Scheme::Trapezoidal,
            MAX_ATTEMPTS,
            &mut state,
            &mut numeric,
            &mut workspace,
            &mut Vec::<Warning>::new(),
        )
        .expect("generator step");
        assert_eq!(accepted.attempts, 1);
        // First trapezoidal step: the loaded generator brakes, so
        // `Omega = 1/1.0025` and `delta = 0.005*(Omega-1)`.
        assert!((state.u[1] - 1.0 / 1.0025).abs() < 1e-7);
        assert!((state.u[0] + 1.2468826e-5).abs() < 1e-8);
        assert_eq!(state.step_count, 1);
        assert!(state.columns.iter().all(|value| value.is_finite()));
    }

    /// Interface probe whose Jacobian is deliberately wrong above a `dt`
    /// threshold, so the first attempt cannot converge and a retry must.
    #[derive(Debug)]
    struct RetryProbe;

    impl crate::model::ElementOp for RetryProbe {
        fn fill_element_spec(&self, spec: &mut crate::model::ElementSpec) {
            spec.clear();
            spec.name = "retry_probe".into();
            spec.unknowns
                .push(crate::model::InterfaceUnknown::real("u"));
        }

        fn compile_plan(
            &self,
            _spec: &crate::model::ElementSpec,
            _ctx: crate::model::PlanCtx<'_>,
            plan: &mut crate::model::ElementPlan,
        ) {
            plan.clear();
        }

        fn fill_coefficients(
            &self,
            _ctx: crate::model::StampCtx,
            plan: &crate::model::ElementPlan,
            out: &mut crate::model::Coefficients,
        ) {
            out.prepare(plan);
        }

        fn sources<'a>(
            &self,
            ctx: crate::model::SourceCtx<'a>,
        ) -> (&'a [f64], &'a crate::linalg::Mat) {
            let work = ctx.work;
            work.dgdu = crate::linalg::Mat::zeros(0, 1);
            (&work.z, &work.dgdu)
        }

        fn residual<'a>(
            &self,
            ctx: crate::model::ResidualCtx<'a>,
        ) -> (&'a [f64], &'a crate::linalg::Mat, &'a crate::linalg::Mat) {
            let work = ctx.source.work;
            work.f[0] = ctx.source.u[0] - 1.0;
            work.dfdu = if ctx.source.dt > 0.015 {
                crate::linalg::Mat::zeros(1, 1)
            } else {
                crate::linalg::Mat::from_rows(&[&[1.0]]).expect("1x1")
            };
            work.dfdy = crate::linalg::Mat::zeros(1, 0);
            (&work.f, &work.dfdu, &work.dfdy)
        }

        fn outputs<'a>(&self, ctx: crate::model::OutputCtx<'a>) -> (&'a [f64], &'a [WarningKind]) {
            let work = ctx.source.work;
            work.out.clear();
            (&work.out, &[])
        }

        fn clone_box(&self) -> Box<dyn crate::model::ElementOp> {
            Box::new(RetryProbe)
        }
    }

    #[test]
    fn a_failed_attempt_retries_with_a_smaller_step() {
        let mut netlist = Netlist::new();
        let _g = reference_node(&mut netlist);
        netlist.add_element(ElementData::dynamic(Box::new(RetryProbe)));
        let config = Config {
            atol: 0.0,
            rtol: 0.0,
            max_iter: 2,
            initial_omega: 0.0,
            ..Config::default()
        };
        let compiled = compile(&netlist, config.init.channels, 0).expect("compiles");
        let mut numeric = Numeric::build(
            &compiled,
            &netlist,
            BuildCtx {
                dt: 0.02,
                scheme: Scheme::Trapezoidal,
                omega: 0.0,
            },
        )
        .expect("factors");
        let mut state = State::new(&compiled, &config, 0).expect("initializes");
        let mut workspace = RunWorkspace::new(&compiled);
        let mut warnings: Vec<Warning> = Vec::new();

        let accepted = advance(
            &compiled,
            &netlist,
            &config,
            0.02,
            Scheme::Trapezoidal,
            3,
            &mut state,
            &mut numeric,
            &mut workspace,
            &mut warnings,
        )
        .expect("the retry converges");
        assert_eq!(accepted.attempts, 2);
        assert!((accepted.dt - 0.01).abs() < 1e-12);
        assert!(warnings
            .iter()
            .any(|warning| warning.kind == WarningKind::StepRejected));
        assert_eq!(state.step_count, 1);
    }

    #[test]
    fn exhausting_the_attempts_leaves_the_state_uncommitted() {
        let mut netlist = Netlist::new();
        let _g = reference_node(&mut netlist);
        netlist.add_element(ElementData::dynamic(Box::new(RetryProbe)));
        let config = Config {
            atol: 0.0,
            rtol: 0.0,
            max_iter: 2,
            initial_omega: 0.0,
            ..Config::default()
        };
        let compiled = compile(&netlist, config.init.channels, 0).expect("compiles");
        let mut numeric = Numeric::build(
            &compiled,
            &netlist,
            BuildCtx {
                dt: 0.02,
                scheme: Scheme::Trapezoidal,
                omega: 0.0,
            },
        )
        .expect("factors");
        let mut state = State::new(&compiled, &config, 0).expect("initializes");
        let mut workspace = RunWorkspace::new(&compiled);

        let error = advance(
            &compiled,
            &netlist,
            &config,
            0.02,
            Scheme::Trapezoidal,
            1,
            &mut state,
            &mut numeric,
            &mut workspace,
            &mut Vec::<Warning>::new(),
        )
        .expect_err("one attempt is not enough");
        assert_eq!(
            error,
            RunError::Singular {
                cluster: None,
                channel: None
            }
        );
        assert_eq!(state.step_count, 0);
        assert_eq!(state.rejected_steps, 1);
    }
}
