//! Resistance–mutual network with its static $L_0$ analysis.
//!
//! Model (see `doc/simulation.md`): $u = Ri + L\,\mathrm{d}i/\mathrm{d}t$, $L = l_0 L_0$, `R`
//! diagonal. Before simulation, $[L_0 \mid I_1]$ is reduced by Gauss–Jordan
//! elimination into $[A \mid W]$:
//!
//! * rows $k \ge \operatorname{rank}(L_0)$ give algebraic voltage constraints
//!   $W_k \cdot (u - Ri) = 0$;
//! * rows $k < \operatorname{rank}(L_0)$ give `rank` state quantities $s_k = A_k \cdot i$ with
//!   $\mathrm{d}s_k/\mathrm{d}t = (W_k \cdot (u - Ri))/l_0$, one extra unknown each;
//! * if $L_0$ is invertible the port currents are the states themselves and no
//!   extra unknown is introduced, giving the plain
//!   $l_0 A\,\mathrm{d}i/\mathrm{d}t = W(u - Ri)$.
//!
//! The elimination runs in the constructor, so `fill_element_spec` only reads
//! the resulting counts and `compile_plan` consumes the template. The pivot is
//! the first structurally non-zero entry (not the largest), which keeps the
//! integer relations of $L_0$ intact.
//!
//! The analysis is part of the structural fingerprint: changing the rank or the
//! zero pattern of $L_0$ changes the number of state rows and therefore the
//! declaration and the plan; scaling $l_0$ or changing the diagonal $R$ only
//! changes $K$/$C$ coefficients. $R$ is the per-port series resistance; it is
//! not eliminated and not part of the fingerprint. Each winding pair is its own
//! connection group (its own island), while the whole network is one element
//! and therefore one cluster.
//!
//! Every state gets one extra unknown (flux) and one complex output column
//! `Flux`; when $L_0$ is invertible the port currents are the states and no extra
//! unknown or column is declared. The constructor validates dimensions and
//! finiteness first, and only sets an overflow flag instead of running an
//! $O(n^3)$ elimination on invalid parameters; `check` reports it.

use crate::field::Complex64;
use crate::linalg::Mat;

use super::spec::{
    Coefficients, ColumnCode, ColumnSpec, ElementPlan, ElementSpec, ParamMeta, PlanTerm, StampCtx,
    TerminalSpec, Unit, VarRef, VoltageEdge,
};
use super::Channel;

/// Resistance–mutual network.
///
/// The struct owns the user parameters (`r`, $l_0$, `l0m`) and the private
/// result of the static analysis. Construct it with [`MutualNetwork::new`] so
/// that the analysis always matches the parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct MutualNetwork {
    r: Vec<f64>,
    l0: f64,
    l0m: Mat,
    analysis: MutualAnalysis,
}

#[derive(Clone, Debug, PartialEq)]
struct MutualAnalysis {
    ports: u32,
    rank: u32,
    /// Accumulated row operations: $WL_0 = \begin{bmatrix}A\cr0\end{bmatrix}$.
    w: Mat,
    /// Reduced $L_0$ rows that carry the states (`rank x ports`).
    a: Mat,
    /// Set when the dimensions or values make the analysis impossible;
    /// `check` reports it.
    overflow: bool,
}

impl MutualAnalysis {
    fn invalid(ports: u32) -> MutualAnalysis {
        MutualAnalysis {
            ports,
            rank: 0,
            w: Mat::zeros(0, 0),
            a: Mat::zeros(0, 0),
            overflow: true,
        }
    }

    /// Extra unknowns per channel: one per state unless the currents are the
    /// states.
    fn extra_unknowns(&self) -> u32 {
        if self.overflow || self.rank == self.ports {
            0
        } else {
            self.rank
        }
    }
}

impl MutualNetwork {
    /// Builds a mutual network, running the static analysis.
    ///
    /// Invalid dimensions are recorded in the analysis and reported later by
    /// `check`; they never panic and never run an elimination.
    pub fn new(r: Vec<f64>, l0: f64, l0m: Mat) -> MutualNetwork {
        let square = l0m.rows == l0m.cols;
        let ports = if square { l0m.rows } else { 0 };
        let mut overflow = !square
            || ports == 0
            || r.len() != ports as usize
            || !l0.is_finite()
            || r.iter().any(|v| !v.is_finite())
            || l0m.data.iter().any(|v| !v.is_finite());
        let analysis = if overflow {
            MutualAnalysis::invalid(ports)
        } else if l0 == 0.0 {
            // No inductance at all: purely algebraic, same shape as a resistor
            // network with diagonal R.
            MutualAnalysis {
                ports,
                rank: 0,
                w: Mat::identity(ports),
                a: Mat::zeros(0, ports),
                overflow: false,
            }
        } else {
            analyze(&l0m)
        };
        overflow |= analysis.overflow;
        MutualNetwork {
            r,
            l0,
            l0m,
            analysis: MutualAnalysis {
                overflow,
                ..analysis
            },
        }
    }

    /// Per-port series resistance.
    pub fn r(&self) -> &[f64] {
        &self.r
    }

    /// Inductance scale.
    pub fn l0(&self) -> f64 {
        self.l0
    }

    /// Normalised inductance matrix.
    pub fn l0m(&self) -> &Mat {
        &self.l0m
    }

    /// Number of ports.
    pub fn ports(&self) -> u32 {
        self.analysis.ports
    }

    /// Structural rank of $L$ (zero when $l_0 = 0$).
    #[cfg(test)]
    fn rank(&self) -> u32 {
        self.analysis.rank
    }

    /// Extra unknowns per channel.
    fn extra_unknowns(&self) -> u32 {
        self.analysis.extra_unknowns()
    }

    /// Whether the parameters made the static analysis impossible.
    pub(super) fn overflow(&self) -> bool {
        self.analysis.overflow
    }

    /// Whether dimensions and values allowed the static analysis.
    pub(super) fn has_valid_dimensions(&self) -> bool {
        self.l0m.rows == self.l0m.cols
            && self.l0m.rows > 0
            && self.r.len() == self.l0m.rows as usize
    }
}

/// Declaration of a mutual network.
pub(super) fn mutual_fill_spec(network: &MutualNetwork, spec: &mut ElementSpec) {
    spec.clear();
    spec.name = "mutual_network".into();
    spec.params.push(ParamMeta::matrix("l0m"));
    spec.params
        .push(ParamMeta::real("l0", Some(0.0), Some(f64::INFINITY)));
    spec.params.push(ParamMeta::matrix("r"));
    if network.overflow() {
        spec.overflow = true;
        return;
    }
    let ports = network.ports();
    for j in 0..ports {
        // Each winding pair is its own electrical network (only magnetic
        // coupling between pairs), so the pairs are separate islands. The whole
        // element still lives in one cluster, so one block holds them all.
        spec.terminals.push(TerminalSpec::new("in", j));
        spec.terminals.push(TerminalSpec::new("out", j));
    }
    spec.extra_unknowns = network.extra_unknowns();
    for _ in 0..network.extra_unknowns() {
        // The state is complex on the AC channel, so the column is declared
        // complex (two slots) and the DC channel leaves the imaginary part 0.
        spec.snapshot
            .push(ColumnSpec::complex(ColumnCode::Flux, Unit::Weber));
    }
}

/// Plan of a mutual network.
pub(super) fn mutual_plan(network: &MutualNetwork, plan: &mut ElementPlan) {
    plan.clear();
    let analysis = &network.analysis;
    if analysis.overflow {
        return;
    }
    let ports = analysis.ports;
    let rank = analysis.rank;
    let extra = network.extra_unknowns();
    plan.rows = ports + extra;

    let current_as_state = rank == ports;

    for k in 0..ports {
        // One row per port. When the currents are the states, every port row is
        // a state equation written in terms of the currents; when `L0` is rank
        // deficient, the top `rank` rows are state equations with an extra
        // unknown and the rest are algebraic voltage constraints.
        if !current_as_state && k < rank {
            plan.k_terms.push(PlanTerm::new(k, VarRef::Extra(k)));
            plan.c_terms.push(PlanTerm::new(k, VarRef::Extra(k)));
        }
        for j in 0..ports {
            plan.k_terms
                .push(PlanTerm::new(k, VarRef::GroupCurrent(2 * j)));
            plan.c_terms
                .push(PlanTerm::new(k, VarRef::GroupCurrent(2 * j)));
            plan.k_terms
                .push(PlanTerm::new(k, VarRef::TerminalVoltage(2 * j)));
            plan.k_terms
                .push(PlanTerm::new(k, VarRef::TerminalVoltage(2 * j + 1)));
            plan.c_terms
                .push(PlanTerm::new(k, VarRef::TerminalVoltage(2 * j)));
            plan.c_terms
                .push(PlanTerm::new(k, VarRef::TerminalVoltage(2 * j + 1)));
        }
    }
    for k in 0..extra {
        let row = ports + k;
        plan.k_terms.push(PlanTerm::new(row, VarRef::Extra(k)));
        plan.c_terms.push(PlanTerm::new(row, VarRef::Extra(k)));
        for j in 0..ports {
            plan.k_terms
                .push(PlanTerm::new(row, VarRef::GroupCurrent(2 * j)));
        }
    }
    for j in 0..ports {
        plan.edges
            .push(VoltageEdge::between(2 * j, 2 * j + 1, false, false));
    }
}

/// Coefficients of a mutual network.
pub(super) fn mutual_coefficients(
    network: &MutualNetwork,
    ctx: &StampCtx,
    plan: &ElementPlan,
    out: &mut Coefficients,
) {
    out.prepare(plan);
    let analysis = &network.analysis;
    if analysis.overflow {
        return;
    }
    let alpha = ctx.scheme.alpha();
    let beta = ctx.scheme.beta();
    let omega = if ctx.channel.is_ac() { ctx.omega } else { 0.0 };
    for (slot, term) in plan.k_terms.iter().enumerate() {
        out.k[slot] = k_coefficient(network, term.row, term.var, alpha, omega, ctx.dt);
    }
    for (slot, term) in plan.c_terms.iter().enumerate() {
        out.c[slot] = c_coefficient(network, term.row, term.var, beta, omega, ctx.dt);
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum RowKind {
    /// State equation $s_k - (\alpha\Delta t/l_0) W u' = \dots$ (rank-deficient case).
    StateVoltage(u32),
    /// Algebraic voltage constraint from a zero row of $L_0$.
    Constraint(u32),
    /// State/current equation with the port currents as states.
    CurrentAsState(u32),
    /// $s_k - A_k \cdot i = 0$.
    StateCurrent(u32),
}

fn row_kind(network: &MutualNetwork, row: u32) -> RowKind {
    let analysis = &network.analysis;
    let ports = analysis.ports;
    let rank = analysis.rank;
    if row < ports {
        if rank == ports {
            RowKind::CurrentAsState(row)
        } else if row < rank {
            RowKind::StateVoltage(row)
        } else {
            RowKind::Constraint(row)
        }
    } else {
        RowKind::StateCurrent(row - ports)
    }
}

fn k_coefficient(
    network: &MutualNetwork,
    row: u32,
    var: VarRef,
    alpha: f64,
    omega: f64,
    dt: f64,
) -> Complex64 {
    let analysis = &network.analysis;
    let l0 = network.l0;
    let w = &analysis.w;
    let a = &analysis.a;
    let jw = Complex64::new(0.0, omega);
    match row_kind(network, row) {
        RowKind::StateVoltage(k) => match var {
            VarRef::Extra(index) if index == k => Complex64::ONE + jw.scale(alpha * dt),
            VarRef::GroupCurrent(terminal) => {
                let j = port_of_current(terminal);
                Complex64::new((dt / l0) * alpha * w.at(k as usize, j) * network.r[j], 0.0)
            }
            VarRef::TerminalVoltage(terminal) => {
                let (j, sign) = port_of_voltage(terminal);
                Complex64::new((dt / l0) * alpha * w.at(k as usize, j) * sign, 0.0)
            }
            _ => Complex64::ZERO,
        },
        RowKind::Constraint(k) => match var {
            VarRef::GroupCurrent(terminal) => {
                let j = port_of_current(terminal);
                Complex64::new(-w.at(k as usize, j) * network.r[j], 0.0)
            }
            VarRef::TerminalVoltage(terminal) => {
                // `W_k · (v_even - v_odd - R i) = 0`, with no omega term: the
                // `j*omega*L0*i` part lies entirely in the state rows.
                let (j, sign) = port_of_voltage(terminal);
                Complex64::new(-w.at(k as usize, j) * sign, 0.0)
            }
            _ => Complex64::ZERO,
        },
        RowKind::CurrentAsState(k) => match var {
            VarRef::GroupCurrent(terminal) => {
                let j = port_of_current(terminal);
                Complex64::new(
                    (l0 / dt) * a.at(k as usize, j) + alpha * w.at(k as usize, j) * network.r[j],
                    l0 * omega * alpha * a.at(k as usize, j),
                )
            }
            VarRef::TerminalVoltage(terminal) => {
                let (j, sign) = port_of_voltage(terminal);
                Complex64::new(alpha * w.at(k as usize, j) * sign, 0.0)
            }
            _ => Complex64::ZERO,
        },
        RowKind::StateCurrent(k) => match var {
            VarRef::Extra(index) if index == k => Complex64::ONE,
            VarRef::GroupCurrent(terminal) => {
                let j = port_of_current(terminal);
                Complex64::new(-a.at(k as usize, j), 0.0)
            }
            _ => Complex64::ZERO,
        },
    }
}

fn c_coefficient(
    network: &MutualNetwork,
    row: u32,
    var: VarRef,
    beta: f64,
    omega: f64,
    dt: f64,
) -> Complex64 {
    let analysis = &network.analysis;
    let l0 = network.l0;
    let w = &analysis.w;
    let a = &analysis.a;
    let jw = Complex64::new(0.0, omega);
    match row_kind(network, row) {
        RowKind::StateVoltage(k) => match var {
            VarRef::Extra(index) if index == k => Complex64::ONE - jw.scale(beta * dt),
            VarRef::GroupCurrent(terminal) => {
                let j = port_of_current(terminal);
                Complex64::new(-(dt / l0) * beta * w.at(k as usize, j) * network.r[j], 0.0)
            }
            VarRef::TerminalVoltage(terminal) => {
                // The previous-level voltage term enters with the opposite sign
                // to the new-level one: `K x' = C x + b` encodes
                // `s' - s = (dt/l0)(alpha W u' + beta W u)`.
                let (j, sign) = port_of_voltage(terminal);
                Complex64::new(-(dt / l0) * beta * w.at(k as usize, j) * sign, 0.0)
            }
            _ => Complex64::ZERO,
        },
        RowKind::Constraint(_) => Complex64::ZERO,
        RowKind::CurrentAsState(k) => match var {
            VarRef::GroupCurrent(terminal) => {
                let j = port_of_current(terminal);
                Complex64::new(
                    (l0 / dt) * a.at(k as usize, j) - beta * w.at(k as usize, j) * network.r[j],
                    -l0 * omega * beta * a.at(k as usize, j),
                )
            }
            VarRef::TerminalVoltage(terminal) => {
                let (j, sign) = port_of_voltage(terminal);
                Complex64::new(-beta * w.at(k as usize, j) * sign, 0.0)
            }
            _ => Complex64::ZERO,
        },
        // `s = A i` is an algebraic definition of the state, so it has no
        // previous-level term.
        RowKind::StateCurrent(_) => Complex64::ZERO,
    }
}

#[inline]
fn port_of_current(terminal: u32) -> usize {
    (terminal / 2) as usize
}

#[inline]
fn port_of_voltage(terminal: u32) -> (usize, f64) {
    let j = (terminal / 2) as usize;
    if terminal % 2 == 0 {
        (j, -1.0)
    } else {
        (j, 1.0)
    }
}

/// Flux column values: the element's extra unknowns, in declaration order.
///
/// The flux is a complex state on the AC channel, so `x` there holds every
/// complex group current and extra unknown as adjacent re/im slots; the
/// declared `Flux` column is complex and occupies two slots on both channels
/// (the imaginary part is zero on the DC channel).
pub(super) fn mutual_outputs(
    network: &MutualNetwork,
    channel: Channel,
    x: &[f64],
    out: &mut [f64],
) {
    let ports = network.ports() as usize;
    let extra = network.extra_unknowns() as usize;
    for k in 0..extra {
        let (re, im) = match channel {
            Channel::Dc => (x.get(ports + k).copied().unwrap_or(0.0), 0.0),
            Channel::Ac => (
                x.get(2 * ports + 2 * k).copied().unwrap_or(0.0),
                x.get(2 * ports + 2 * k + 1).copied().unwrap_or(0.0),
            ),
        };
        out[2 * k] = re;
        out[2 * k + 1] = im;
    }
}

/// Gauss–Jordan reduction of $[L_0 \mid I_1]$, returning `W` and `A`.
fn analyze(l0m: &Mat) -> MutualAnalysis {
    let n = l0m.rows as usize;
    let mut l = l0m.clone();
    let mut w = Mat::identity(n as u32);
    let mut rank = 0usize;
    for col in 0..n {
        let mut pivot = None;
        for row in rank..n {
            if l.at(row, col) != 0.0 {
                pivot = Some(row);
                break;
            }
        }
        let pivot = match pivot {
            Some(row) => row,
            None => continue,
        };
        if pivot != rank {
            l.swap_rows(pivot, rank);
            w.swap_rows(pivot, rank);
        }
        let p = l.at(rank, col);
        if p == 0.0 || !p.is_finite() {
            // Cannot happen for a structurally non-zero pivot, but never
            // divide by a non-finite value.
            return MutualAnalysis {
                ports: n as u32,
                ..MutualAnalysis::invalid(n as u32)
            };
        }
        for j in 0..n {
            l.set(rank, j, l.at(rank, j) / p);
            w.set(rank, j, w.at(rank, j) / p);
        }
        for row in 0..n {
            if row == rank {
                continue;
            }
            let factor = l.at(row, col);
            if factor == 0.0 {
                continue;
            }
            for j in 0..n {
                let new_l = l.at(row, j) - factor * l.at(rank, j);
                l.set(row, j, new_l);
                let new_w = w.at(row, j) - factor * w.at(rank, j);
                w.set(row, j, new_w);
            }
        }
        rank += 1;
        if rank == n {
            break;
        }
    }
    let mut a = Mat::zeros(rank as u32, n as u32);
    for r in 0..rank {
        for c in 0..n {
            a.set(r, c, l.at(r, c));
        }
    }
    MutualAnalysis {
        ports: n as u32,
        rank: rank as u32,
        w,
        a,
        overflow: false,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        mutual_coefficients, mutual_fill_spec, mutual_outputs, mutual_plan, Coefficients,
        Complex64, ElementPlan, ElementSpec, Mat, MutualNetwork, StampCtx, VarRef,
    };
    use crate::model::spec::SourceColumn;
    use crate::model::Channel;
    use crate::scheme::Scheme;

    fn stamp(dt: f64, scheme: Scheme) -> StampCtx {
        StampCtx {
            channel: Channel::Dc,
            dt,
            scheme,
            omega: 0.0,
        }
    }

    #[test]
    fn fully_coupled_transformer_is_rank_one() {
        // L0 = N N^T with N = (1, 2): rank 1.
        let l0m = Mat::from_rows(&[&[1.0, 2.0], &[2.0, 4.0]]).unwrap();
        let network = MutualNetwork::new(vec![0.0, 0.0], 1.0, l0m);
        assert!(network.has_valid_dimensions());
        assert!(!network.overflow());
        assert_eq!(network.ports(), 2);
        assert_eq!(network.rank(), 1);
        assert_eq!(network.extra_unknowns(), 1);

        let mut spec = ElementSpec::new();
        mutual_fill_spec(&network, &mut spec);
        assert_eq!(spec.terminals.len(), 4);
        assert_eq!(spec.group_current_count(), 2);
        assert_eq!(spec.extra_unknowns, 1);
        assert_eq!(spec.snapshot.len(), 1);

        let mut plan = ElementPlan::new();
        mutual_plan(&network, &mut plan);
        assert_eq!(plan.rows, 2 + 1);
        assert_eq!(plan.edges.len(), 2);

        // Constraint row (k = 1): (N2/N1) u1 - u2 = 0, i.e. 2*u1 - u2 = 0.
        let w0 = network.analysis.w.at(1, 0);
        let w1 = network.analysis.w.at(1, 1);
        // Constraint: w0*(v0) + w1*(v1) = 0, hence v1/v0 = -w0/w1 = N2/N1.
        assert!((w0 + 2.0 * w1).abs() < 1e-12);
        let ratio = -w0 / w1;
        assert!((ratio - 2.0).abs() < 1e-12);
    }

    #[test]
    fn plan_depends_only_on_rank() {
        let a = MutualNetwork::new(
            vec![0.0, 0.0],
            1.0,
            Mat::from_rows(&[&[1.0, 2.0], &[2.0, 4.0]]).unwrap(),
        );
        let b = MutualNetwork::new(
            vec![3.0, 4.0],
            2.5,
            Mat::from_rows(&[&[2.0, 4.0], &[4.0, 8.0]]).unwrap(),
        );
        let mut plan_a = ElementPlan::new();
        let mut plan_b = ElementPlan::new();
        mutual_plan(&a, &mut plan_a);
        mutual_plan(&b, &mut plan_b);
        assert_eq!(plan_a, plan_b);
        assert_eq!(a.rank(), b.rank());

        // Changing the rank changes the plan (extra unknown and its row).
        let c = MutualNetwork::new(
            vec![0.0, 0.0],
            1.0,
            Mat::from_rows(&[&[1.0, 0.0], &[0.0, 1.0]]).unwrap(),
        );
        let mut plan_c = ElementPlan::new();
        mutual_plan(&c, &mut plan_c);
        assert_ne!(plan_a, plan_c);
    }

    #[test]
    fn full_rank_has_no_extra_unknowns() {
        let l0m = Mat::from_rows(&[&[2.0, 0.0], &[0.0, 3.0]]).unwrap();
        let network = MutualNetwork::new(vec![0.1, 0.2], 0.5, l0m);
        assert_eq!(network.rank(), 2);
        assert_eq!(network.extra_unknowns(), 0);
        let mut spec = ElementSpec::new();
        mutual_fill_spec(&network, &mut spec);
        assert_eq!(spec.extra_unknowns, 0);
        assert!(spec.snapshot.is_empty());
        let mut plan = ElementPlan::new();
        mutual_plan(&network, &mut plan);
        assert_eq!(plan.rows, 2);
        let mut out = Coefficients::new();
        mutual_coefficients(&network, &stamp(0.01, Scheme::Trapezoidal), &plan, &mut out);
        assert!(out.is_finite());
    }

    #[test]
    fn single_port_ac_coefficients_carry_omega() {
        let l0m = Mat::from_rows(&[&[1.0]]).unwrap();
        let network = MutualNetwork::new(vec![0.0], 1.0, l0m);
        assert_eq!(network.rank(), 1);
        assert_eq!(network.extra_unknowns(), 0);
        let mut plan = ElementPlan::new();
        mutual_plan(&network, &mut plan);
        let ctx = StampCtx {
            channel: Channel::Ac,
            dt: 0.01,
            scheme: Scheme::Trapezoidal,
            omega: 100.0,
        };
        let mut out = Coefficients::new();
        mutual_coefficients(&network, &ctx, &plan, &mut out);
        // Current-as-state row: K current = l0/dt + j*w*alpha*l0, C current =
        // l0/dt - j*w*beta*l0; terminals +-alpha / +-beta.
        let mut k_current = None;
        let mut c_current = None;
        for (slot, term) in plan.k_terms.iter().enumerate() {
            if matches!(term.var, VarRef::GroupCurrent(_)) {
                k_current = Some(out.k[slot]);
            }
        }
        for (slot, term) in plan.c_terms.iter().enumerate() {
            if matches!(term.var, VarRef::GroupCurrent(_)) {
                c_current = Some(out.c[slot]);
            }
        }
        let k_current = k_current.expect("current term");
        let c_current = c_current.expect("current term");
        assert!((k_current.re - 100.0).abs() < 1e-9);
        assert!((k_current.im - 50.0).abs() < 1e-9);
        assert!((c_current.re - 100.0).abs() < 1e-9);
        assert!((c_current.im + 50.0).abs() < 1e-9);
    }

    #[test]
    fn zero_inductance_becomes_algebraic() {
        let l0m = Mat::from_rows(&[&[1.0, 0.0], &[0.0, 1.0]]).unwrap();
        let network = MutualNetwork::new(vec![1.0, 2.0], 0.0, l0m);
        assert_eq!(network.rank(), 0);
        assert_eq!(network.extra_unknowns(), 0);
        let mut plan = ElementPlan::new();
        mutual_plan(&network, &mut plan);
        assert_eq!(plan.rows, 2);
        let mut out = Coefficients::new();
        mutual_coefficients(&network, &stamp(0.01, Scheme::Trapezoidal), &plan, &mut out);
        // Constraint ~ v_k - R_k i_k = 0.
        for (slot, term) in plan.k_terms.iter().enumerate() {
            let expected = match term.var {
                VarRef::TerminalVoltage(t) if t == 2 * term.row => 1.0,
                VarRef::TerminalVoltage(t) if t == 2 * term.row + 1 => -1.0,
                VarRef::GroupCurrent(t) if t / 2 == term.row => -network.r()[term.row as usize],
                _ => 0.0,
            };
            assert_eq!(out.k[slot], Complex64::new(expected, 0.0));
        }
    }

    #[test]
    fn invalid_dimensions_are_reported_not_panicking() {
        let l0m = Mat::from_rows(&[&[1.0, 0.0]]).unwrap();
        let network = MutualNetwork::new(vec![0.0], 1.0, l0m);
        assert!(!network.has_valid_dimensions());
        assert!(network.overflow());
        let mut spec = ElementSpec::new();
        mutual_fill_spec(&network, &mut spec);
        assert!(spec.overflow);
        let mut plan = ElementPlan::new();
        mutual_plan(&network, &mut plan);
        assert_eq!(plan.rows, 0);
        let _ = SourceColumn::data(0, 1.0);
    }

    #[test]
    fn flux_column_reads_the_extra_unknown_on_both_channels() {
        // `L0 = N N^T` with `N = (1, 2)`: rank 1, so the flux is an extra
        // unknown after the two group currents.
        let l0m = Mat::from_rows(&[&[1.0, 2.0], &[2.0, 4.0]]).unwrap();
        let network = MutualNetwork::new(vec![0.0, 0.0], 1.0, l0m);
        assert_eq!(network.extra_unknowns(), 1);

        // DC: `x = [group currents..., extra unknowns...]`.
        let dc_x = [1.5, -0.5, 7.25];
        let mut out = [0.0; 2];
        mutual_outputs(&network, Channel::Dc, &dc_x, &mut out);
        assert_eq!(out, [7.25, 0.0]);

        // AC: every complex slot is an adjacent re/im pair, so the extra
        // unknown sits at `2*ports + 2*k`, not at `ports + k`.
        let ac_x = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let mut out = [0.0; 2];
        mutual_outputs(&network, Channel::Ac, &ac_x, &mut out);
        assert_eq!(out, [5.0, 6.0]);

        // The declaration is a complex column (two output-column slots).
        let mut spec = ElementSpec::new();
        mutual_fill_spec(&network, &mut spec);
        assert_eq!(spec.snapshot.len(), 1);
        assert_eq!(spec.snapshot_slots(), 2);
    }
}
