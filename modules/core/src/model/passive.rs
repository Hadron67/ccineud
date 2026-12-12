//! Passive elements: resistor, capacitor, resistor network, capacitor network.
//!
//! Every element writes its port equation in the branch-current formulation:
//! the current unknown is the group current of terminal 0 (the return terminal
//! carries no variable), so the equation rows are
//!
//! * resistor: $(v_0 - v_1) - r i = 0$,
//! * capacitor: $i - g(v_0 - v_1) = c_{\text{prev}}$ with $g = C/(\alpha\Delta t)$,
//! * `n`-port networks: one row per port, the reference terminal last.
//!
//! The trapezoidal and implicit-Euler discretisations differ only in the
//! coefficients of the same slots, so a scheme change never recompiles a plan.
//!
//! Both channels use the same plan. The AC channel adds the $j\omega$ term to
//! the capacitor (and the mutual network) coefficients; the DC channel uses
//! real coefficients and $\omega = 0$. A capacitor needs no extra unknown: its
//! previous voltage and current are already in `x`, so `C` maps them to the
//! current right-hand side.
//!
//! $R = 0$ is a structural predicate, not a value: the resistor plan drops the
//! branch-current term and becomes the ideal voltage row $v_0 - v_1 = 0$, so the
//! static pivot choice never picks a structurally zero branch impedance. The
//! structural check treats that edge as a zero-impedance connection. Networks
//! are dense `n x n` port matrices with the reference terminal last; their
//! declaration has one connection group and `n` group currents.

use crate::field::Complex64;
use crate::linalg::Mat;

use super::spec::{
    Coefficients, ElementPlan, ElementSpec, ParamMeta, PlanTerm, StampCtx, TerminalSpec, VarRef,
    VoltageEdge,
};

fn two_terminal_spec(name: &'static str, param: ParamMeta) -> ElementSpec {
    let mut spec = ElementSpec::new();
    spec.name = name.into();
    spec.terminals.push(TerminalSpec::new("+", 0));
    spec.terminals.push(TerminalSpec::new("-", 0));
    spec.params.push(param);
    spec
}

/// Declaration of a resistor.
pub(super) fn resistor_fill_spec(spec: &mut ElementSpec) {
    *spec = two_terminal_spec(
        "resistor",
        ParamMeta::real("r", Some(0.0), Some(f64::INFINITY)),
    );
}

/// Plan of a resistor.
///
/// $r = 0$ is a structure predicate (the branch is a zero-impedance
/// connection), so the plan drops the branch-current term: the equation becomes
/// $v_0 - v_1 = 0$ and the current is determined by KCL, exactly like an ideal
/// voltage source with a zero value. Keeping a structurally present but
/// numerically zero diagonal would make the static pivot choice pick a zero
/// pivot.
pub(super) fn resistor_plan(r: f64, plan: &mut ElementPlan) {
    plan.clear();
    plan.rows = 1;
    plan.k_terms
        .push(PlanTerm::new(0, VarRef::TerminalVoltage(0)));
    plan.k_terms
        .push(PlanTerm::new(0, VarRef::TerminalVoltage(1)));
    if r != 0.0 {
        plan.k_terms.push(PlanTerm::new(0, VarRef::GroupCurrent(0)));
    }
    plan.edges.push(VoltageEdge::between(0, 1, r == 0.0, false));
}

/// Coefficients of a resistor.
pub(super) fn resistor_coefficients(r: f64, plan: &ElementPlan, out: &mut Coefficients) {
    out.prepare(plan);
    for (slot, term) in plan.k_terms.iter().enumerate() {
        let value = match term.var {
            VarRef::TerminalVoltage(0) => Complex64::new(1.0, 0.0),
            VarRef::TerminalVoltage(1) => Complex64::new(-1.0, 0.0),
            VarRef::GroupCurrent(0) => Complex64::new(-r, 0.0),
            _ => Complex64::ZERO,
        };
        out.k[slot] = value;
    }
}

/// Declaration of a capacitor.
pub(super) fn capacitor_fill_spec(spec: &mut ElementSpec) {
    *spec = two_terminal_spec(
        "capacitor",
        ParamMeta::real("c", Some(0.0), Some(f64::INFINITY)),
    );
}

/// Plan of a capacitor.
pub(super) fn capacitor_plan(plan: &mut ElementPlan) {
    plan.clear();
    plan.rows = 1;
    plan.k_terms.push(PlanTerm::new(0, VarRef::GroupCurrent(0)));
    plan.k_terms
        .push(PlanTerm::new(0, VarRef::TerminalVoltage(0)));
    plan.k_terms
        .push(PlanTerm::new(0, VarRef::TerminalVoltage(1)));
    plan.c_terms.push(PlanTerm::new(0, VarRef::GroupCurrent(0)));
    plan.c_terms
        .push(PlanTerm::new(0, VarRef::TerminalVoltage(0)));
    plan.c_terms
        .push(PlanTerm::new(0, VarRef::TerminalVoltage(1)));
    plan.edges.push(VoltageEdge::between(0, 1, false, false));
}

/// Coefficients of a capacitor.
///
/// On the AC channel the substitution `d/dt -> d/dt + j*omega` adds a
/// `j*omega*C` term to the voltage coefficients; on the DC channel `omega` is
/// zero. The theta discretisation is
/// $i_+ = g(u_+ - u_-) - (\beta/\alpha)i_- + j\omega C(u_+ + (\beta/\alpha)u_-)$
/// with $g = C/(\alpha\Delta t)$.
pub(super) fn capacitor_coefficients(
    c: f64,
    ctx: &StampCtx,
    plan: &ElementPlan,
    out: &mut Coefficients,
) {
    out.prepare(plan);
    let alpha = ctx.scheme.alpha();
    let beta = ctx.scheme.beta();
    let omega = if ctx.channel.is_ac() { ctx.omega } else { 0.0 };
    let g = c / (alpha * ctx.dt);
    let prev = -beta / alpha;
    let jwc = Complex64::new(0.0, omega * c);
    // K: i - (g + j*w*C)*(v0 - v1).
    let k_voltage = Complex64::new(-g, 0.0) - jwc;
    out.k[0] = Complex64::new(1.0, 0.0);
    out.k[1] = k_voltage;
    out.k[2] = -k_voltage;
    // C: -(beta/alpha)*i_n + (-g + j*w*C*beta/alpha)*(v0_n - v1_n).
    let c_voltage = Complex64::new(-g, 0.0) + jwc.scale(beta / alpha);
    out.c[0] = Complex64::new(prev, 0.0);
    out.c[1] = c_voltage;
    out.c[2] = -c_voltage;
}

fn network_spec(name: &'static str, param_name: &'static str) -> ElementSpec {
    let mut spec = ElementSpec::new();
    spec.name = name.into();
    spec.params.push(ParamMeta::matrix(param_name));
    spec
}

/// Fill a network declaration: `n` input terminals then the reference terminal.
fn fill_network_terminals(spec: &mut ElementSpec, ports: u32) {
    for _ in 0..ports {
        spec.terminals.push(TerminalSpec::new("p", 0));
    }
    spec.terminals.push(TerminalSpec::new("ref", 0));
}

/// Declaration of a resistor network.
pub(super) fn resistor_network_fill_spec(r: &Mat, spec: &mut ElementSpec) {
    *spec = network_spec("resistor_network", "r");
    let ports = if r.rows == r.cols { r.rows } else { 0 };
    fill_network_terminals(spec, ports);
}

/// Declaration of a capacitor network.
pub(super) fn capacitor_network_fill_spec(c: &Mat, spec: &mut ElementSpec) {
    *spec = network_spec("capacitor_network", "c");
    let ports = if c.rows == c.cols { c.rows } else { 0 };
    fill_network_terminals(spec, ports);
}

/// Plan of a resistor network: $v_k - v_{\text{ref}} - \sum_j R_{kj} i_j = 0$.
pub(super) fn resistor_network_plan(r: &Mat, plan: &mut ElementPlan) {
    plan.clear();
    let ports = if r.rows == r.cols { r.rows } else { 0 };
    plan.rows = ports;
    let reference = ports;
    for k in 0..ports {
        plan.k_terms
            .push(PlanTerm::new(k, VarRef::TerminalVoltage(k)));
        plan.k_terms
            .push(PlanTerm::new(k, VarRef::TerminalVoltage(reference)));
        plan.edges
            .push(VoltageEdge::between(k, reference, false, false));
        for j in 0..ports {
            plan.k_terms.push(PlanTerm::new(k, VarRef::GroupCurrent(j)));
        }
    }
}

/// Coefficients of a resistor network.
pub(super) fn resistor_network_coefficients(r: &Mat, plan: &ElementPlan, out: &mut Coefficients) {
    out.prepare(plan);
    let ports = if r.rows == r.cols { r.rows } else { 0 };
    let reference = ports;
    for (slot, term) in plan.k_terms.iter().enumerate() {
        let value = match term.var {
            VarRef::TerminalVoltage(t) if t == reference => -1.0,
            VarRef::TerminalVoltage(t) if t == term.row => 1.0,
            VarRef::TerminalVoltage(_) => 0.0,
            VarRef::GroupCurrent(j) => -r.at(term.row as usize, j as usize),
            VarRef::Extra(_) | VarRef::Constant => 0.0,
        };
        out.k[slot] = Complex64::new(value, 0.0);
    }
}

/// Plan of a capacitor network.
pub(super) fn capacitor_network_plan(c: &Mat, plan: &mut ElementPlan) {
    plan.clear();
    let ports = if c.rows == c.cols { c.rows } else { 0 };
    plan.rows = ports;
    let reference = ports;
    for k in 0..ports {
        plan.k_terms.push(PlanTerm::new(k, VarRef::GroupCurrent(k)));
        plan.c_terms.push(PlanTerm::new(k, VarRef::GroupCurrent(k)));
        for j in 0..ports {
            plan.k_terms
                .push(PlanTerm::new(k, VarRef::TerminalVoltage(j)));
            plan.c_terms
                .push(PlanTerm::new(k, VarRef::TerminalVoltage(j)));
        }
        plan.k_terms
            .push(PlanTerm::new(k, VarRef::TerminalVoltage(reference)));
        plan.c_terms
            .push(PlanTerm::new(k, VarRef::TerminalVoltage(reference)));
        plan.edges
            .push(VoltageEdge::between(k, reference, false, false));
    }
}

/// Coefficients of a capacitor network.
pub(super) fn capacitor_network_coefficients(
    c: &Mat,
    ctx: &StampCtx,
    plan: &ElementPlan,
    out: &mut Coefficients,
) {
    out.prepare(plan);
    let ports = if c.rows == c.cols { c.rows } else { 0 };
    let reference = ports;
    let alpha = ctx.scheme.alpha();
    let beta = ctx.scheme.beta();
    let omega = if ctx.channel.is_ac() { ctx.omega } else { 0.0 };
    let scale = 1.0 / (alpha * ctx.dt);
    let prev = -beta / alpha;

    let mut row_sum_k = vec![Complex64::ZERO; ports as usize];
    let mut row_sum_c = vec![Complex64::ZERO; ports as usize];
    for k in 0..ports {
        for j in 0..ports {
            let value = c.at(k as usize, j as usize);
            let jwc = Complex64::new(0.0, omega * value);
            row_sum_k[k as usize] += Complex64::new(value * scale, 0.0) + jwc;
            row_sum_c[k as usize] += Complex64::new(value * scale, 0.0) - jwc.scale(beta / alpha);
        }
    }

    // K: $i_k - \sum_j (M + j\omega C)_{kj} v_j + (\sum_j M_{kj}) v_{\text{ref}} = 0$.
    for (slot, term) in plan.k_terms.iter().enumerate() {
        let value = match term.var {
            VarRef::GroupCurrent(t) if t == term.row => Complex64::new(1.0, 0.0),
            VarRef::GroupCurrent(_) => Complex64::ZERO,
            VarRef::TerminalVoltage(t) if t == reference => row_sum_k[term.row as usize],
            VarRef::TerminalVoltage(t) => {
                let entry = c.at(term.row as usize, t as usize);
                let jwc = Complex64::new(0.0, omega * entry);
                -(Complex64::new(entry * scale, 0.0) + jwc)
            }
            VarRef::Extra(_) | VarRef::Constant => Complex64::ZERO,
        };
        out.k[slot] = value;
    }
    // C: previous current and previous port voltages.
    for (slot, term) in plan.c_terms.iter().enumerate() {
        let value = match term.var {
            VarRef::GroupCurrent(t) if t == term.row => Complex64::new(prev, 0.0),
            VarRef::GroupCurrent(_) => Complex64::ZERO,
            VarRef::TerminalVoltage(t) if t == reference => row_sum_c[term.row as usize],
            VarRef::TerminalVoltage(t) => {
                let entry = c.at(term.row as usize, t as usize);
                let jwc = Complex64::new(0.0, omega * entry);
                -(Complex64::new(entry * scale, 0.0) - jwc.scale(beta / alpha))
            }
            VarRef::Extra(_) | VarRef::Constant => Complex64::ZERO,
        };
        out.c[slot] = value;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        capacitor_coefficients, capacitor_network_coefficients, capacitor_network_fill_spec,
        capacitor_network_plan, capacitor_plan, resistor_coefficients, resistor_fill_spec,
        resistor_network_coefficients, resistor_network_fill_spec, resistor_network_plan,
        resistor_plan, Coefficients, Complex64, ElementPlan, ElementSpec, Mat, StampCtx, VarRef,
    };
    use crate::model::Channel;
    use crate::scheme::Scheme;

    fn stamp_ctx(channel: Channel, dt: f64, scheme: Scheme) -> StampCtx {
        StampCtx {
            channel,
            dt,
            scheme,
            omega: 0.0,
        }
    }

    fn build_plan(fill: impl Fn(&mut ElementPlan)) -> ElementPlan {
        let mut plan = ElementPlan::new();
        fill(&mut plan);
        plan
    }

    #[test]
    fn network_plan_is_independent_of_matrix_values() {
        let a = Mat::from_rows(&[&[1.0, 0.0], &[0.0, 2.0]]).unwrap();
        let b = Mat::from_rows(&[&[3.0, 5.0], &[7.0, 11.0]]).unwrap();
        let mut plan_a = ElementPlan::new();
        let mut plan_b = ElementPlan::new();
        resistor_network_plan(&a, &mut plan_a);
        resistor_network_plan(&b, &mut plan_b);
        assert_eq!(plan_a, plan_b);
        let mut plan_c = ElementPlan::new();
        let mut plan_d = ElementPlan::new();
        capacitor_network_plan(&a, &mut plan_c);
        capacitor_network_plan(&b, &mut plan_d);
        assert_eq!(plan_c, plan_d);
    }

    #[test]
    fn network_declarations_have_no_terminal_cap() {
        // 100 ports would have exceeded the old `MAX_TERMINALS`; the
        // declaration now expands exactly the requested size.
        let n = 100u32;
        let r = Mat::identity(n);
        let mut spec = ElementSpec::new();
        resistor_network_fill_spec(&r, &mut spec);
        assert!(!spec.overflow);
        assert_eq!(spec.terminals.len(), n as usize + 1);
        let plan = build_plan(|plan| resistor_network_plan(&r, plan));
        assert_eq!(plan.rows, n);
    }

    #[test]
    fn resistor_spec_and_coefficients() {
        let mut spec = ElementSpec::new();
        resistor_fill_spec(&mut spec);
        assert_eq!(spec.terminals.len(), 2);
        assert_eq!(spec.group_current_count(), 1);
        assert_eq!(spec.extra_unknowns, 0);

        let plan = build_plan(|plan| resistor_plan(2.0, plan));
        assert_eq!(plan.rows, 1);
        assert_eq!(plan.k_terms.len(), 3);
        assert!(plan.rhs.is_empty());
        assert!(plan.edges[0].a == VarRef::TerminalVoltage(0));
        assert!(!plan.edges[0].zero_impedance);

        let mut out = Coefficients::new();
        resistor_coefficients(2.0, &plan, &mut out);
        assert_eq!(out.k[0], Complex64::new(1.0, 0.0));
        assert_eq!(out.k[1], Complex64::new(-1.0, 0.0));
        assert_eq!(out.k[2], Complex64::new(-2.0, 0.0));

        let zero = build_plan(|plan| resistor_plan(0.0, plan));
        assert!(zero.edges[0].zero_impedance);
    }

    #[test]
    fn capacitor_matches_theta_method() {
        let plan = build_plan(capacitor_plan);
        let mut out = Coefficients::new();

        capacitor_coefficients(
            0.002,
            &stamp_ctx(Channel::Dc, 0.01, Scheme::Trapezoidal),
            &plan,
            &mut out,
        );
        let g = 0.002 / (0.5 * 0.01);
        assert_eq!(out.k[0], Complex64::new(1.0, 0.0));
        assert_eq!(out.k[1], Complex64::new(-g, 0.0));
        assert_eq!(out.k[2], Complex64::new(g, 0.0));
        assert_eq!(out.c[0], Complex64::new(-1.0, 0.0));
        assert_eq!(out.c[1], Complex64::new(-g, 0.0));
        assert_eq!(out.c[2], Complex64::new(g, 0.0));

        capacitor_coefficients(
            0.002,
            &stamp_ctx(Channel::Ac, 0.01, Scheme::ImplicitEuler),
            &plan,
            &mut out,
        );
        let g = 0.002 / 0.01;
        assert_eq!(out.k[1], Complex64::new(-g, 0.0));
        assert_eq!(out.c[0], Complex64::new(0.0, 0.0));
    }

    #[test]
    fn capacitor_ac_coefficients_carry_omega() {
        let plan = build_plan(capacitor_plan);
        let ctx = StampCtx {
            channel: Channel::Ac,
            dt: 0.01,
            scheme: Scheme::Trapezoidal,
            omega: 100.0,
        };
        let mut out = Coefficients::new();
        capacitor_coefficients(0.001, &ctx, &plan, &mut out);
        // g = 0.2, j*w*C = 0.1j.
        assert!((out.k[1].re + 0.2).abs() < 1e-12);
        assert!((out.k[1].im + 0.1).abs() < 1e-12);
        assert!((out.k[2].re - 0.2).abs() < 1e-12);
        assert!((out.k[2].im - 0.1).abs() < 1e-12);
        assert_eq!(out.c[0], Complex64::new(-1.0, 0.0));
        assert!((out.c[1].re + 0.2).abs() < 1e-12);
        assert!((out.c[1].im - 0.1).abs() < 1e-12);
        assert!((out.c[2].re - 0.2).abs() < 1e-12);
        assert!((out.c[2].im + 0.1).abs() < 1e-12);
    }

    #[test]
    fn network_plans_and_coefficients() {
        let r = Mat::from_rows(&[&[1.0, 0.0], &[0.0, 2.0]]).unwrap();
        let mut spec = ElementSpec::new();
        resistor_network_fill_spec(&r, &mut spec);
        assert_eq!(spec.terminals.len(), 3);
        assert_eq!(spec.group_current_count(), 2);

        let plan = build_plan(|plan| resistor_network_plan(&r, plan));
        assert_eq!(plan.rows, 2);
        assert_eq!(plan.edges.len(), 2);
        let mut out = Coefficients::new();
        resistor_network_coefficients(&r, &plan, &mut out);
        // Row 0: v0 - vref - 1*i0 = 0; row 1: v1 - vref - 2*i1 = 0.
        for (slot, term) in plan.k_terms.iter().enumerate() {
            let expected = match term.var {
                VarRef::TerminalVoltage(2) => -1.0,
                VarRef::TerminalVoltage(t) if t == term.row => 1.0,
                VarRef::GroupCurrent(t) => -r.at(term.row as usize, t as usize),
                _ => 0.0,
            };
            assert_eq!(out.k[slot], Complex64::new(expected, 0.0));
        }

        let c = Mat::from_rows(&[&[1.0, 0.0], &[0.0, 1.0]]).unwrap();
        let mut cspec = ElementSpec::new();
        capacitor_network_fill_spec(&c, &mut cspec);
        assert_eq!(cspec.terminals.len(), 3);
        let cplan = build_plan(|plan| capacitor_network_plan(&c, plan));
        assert_eq!(cplan.rows, 2);
        let mut cout = Coefficients::new();
        capacitor_network_coefficients(
            &c,
            &stamp_ctx(Channel::Dc, 0.01, Scheme::Trapezoidal),
            &cplan,
            &mut cout,
        );
        let m = 1.0 / (0.5 * 0.01);
        for (slot, term) in cplan.k_terms.iter().enumerate() {
            let expected = match term.var {
                VarRef::GroupCurrent(t) if t == term.row => 1.0,
                VarRef::GroupCurrent(_) => 0.0,
                VarRef::TerminalVoltage(2) => m,
                VarRef::TerminalVoltage(t) => -c.at(term.row as usize, t as usize) * m,
                _ => 0.0,
            };
            assert_eq!(cout.k[slot], Complex64::new(expected, 0.0));
        }
        for (slot, term) in cplan.c_terms.iter().enumerate() {
            let expected = match term.var {
                VarRef::GroupCurrent(t) if t == term.row => -1.0,
                VarRef::GroupCurrent(_) => 0.0,
                VarRef::TerminalVoltage(2) => m,
                VarRef::TerminalVoltage(t) => -c.at(term.row as usize, t as usize) * m,
                _ => 0.0,
            };
            assert_eq!(cout.c[slot], Complex64::new(expected, 0.0));
        }
    }
}
