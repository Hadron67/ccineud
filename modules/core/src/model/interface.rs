//! Interface elements: generator, VSC and LCC.
//!
//! These elements have a non-empty interface side. The K side is a set of
//! source rows plus group currents; the interface side contributes the
//! unknowns `u`, residuals `F(u, y)`, local Jacobians and output columns.
//! All of them use complex arithmetic internally and expand to real slots only
//! at the contract boundary.
//!
//! # Shape
//!
//! $n$ is the phase count of the element. Terminals are phase-major:
//!
//! * a generator has one pair per phase, $2k$ / $2k+1$, and one connection
//!   group per phase;
//! * a converter has AC pair $2k$ / $2k+1$, then the DC pair $2n$ / $2n+1$;
//!   each phase is its own group and the DC pair is one more group.
//!
//! Both channels generate the same rows. On a channel without a source column
//! the row is the zero right-hand-side version of the same law: a generator
//! voltage row becomes a short, a converter current row an open, the LCC DC
//! voltage row a short.
//!
//! The three variants share one convention inside their own implementation:
//! declaration and plan expand phases in ascending $k$, and the generator phase
//! offset is $\theta_k = -2\pi k/n$. This is a variant-local convention, not a
//! core rule; the core only counts what the declaration and plan contain.
//!
//! # Source slots
//!
//! `z` is numbered per element DC plan first, then AC plan, each in plan
//! allocation order (see [`crate::model::spec`]). A generator allocates its
//! voltage columns on the AC channel only; VSC and LCC allocate one DC column
//! and one AC column per phase. `sources` must write the whole slice in that
//! order; its length must equal the real slots of the compiled `Interface`
//! columns.
//!
//! # Signs
//!
//! All powers are measured as **injected into the network**, so
//! $P_{\text{ac}} + P_{\text{dc}} + P_{\text{loss}} = 0$ holds for a converter. The details are part of
//! each variant's documentation; the short version:
//!
//! * a group-current measurement is the inward terminal current, while the
//!   machine torque uses the outgoing stator current, so the generator torque
//!   carries one minus sign, and $P_e > 0$ means generation;
//! * VSC `P` is absorbed from the AC side (rectifier positive), `Q` is absorbed
//!   from the AC side, and $z_{\text{dc}} = (P - P_{\text{loss}})/U_{\text{dc}}$ is injected into the DC
//!   network while the DC row is $i_{\text{dc}} = -z_{\text{dc}}$;
//! * LCC $P_{\text{ac}} = -(U_d I_d + P_{\text{loss}})$ and $Q_{\text{ac}} = -|U_d I_d|\tan\varphi < 0$: a
//!   converter always absorbs reactive power; the DC terminal voltage is the
//!   source value of the DC row.
//!
//! These conventions are exercised end to end by `tests/elements.rs` and
//! `tests/circuits.rs`; any change here must keep the power balances in those
//! tests intact.
//!
//! # Contract checks
//!
//! `fill_element_spec` sets [`ElementSpec::overflow`] for a zero phase count and
//! an LCC with $\alpha_{\min} \ge \alpha_{\max}$; `check` turns that into a diagnostic.
//! At run time the interface checks the residual length against the declaration
//! and rejects a mismatch with `RunError::ContractViolation`. The local
//! Jacobians are analytic; the unit tests in [`crate::interface`] compare them
//! with central differences.

use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use std::f64::consts::TAU;

use crate::field::Complex64;
use crate::linalg::Mat;

use super::ctx::{OutputCtx, ResidualCtx, SourceCtx};
use super::spec::{
    Coefficients, ColumnCode, ColumnSpec, ElementPlan, ElementSpec, InitRule, InterfaceUnknown,
    MeasureSpec, MeasureTarget, ParamMeta, PlanTerm, SourceColumn, TerminalSpec, Unit, VarRef,
    VoltageEdge,
};
use super::Channel;

/// Phase offset of phase `k`.
#[inline]
fn theta(k: u32, n: u32) -> f64 {
    -TAU * k as f64 / n as f64
}

/// Relative width of the smooth transition of [`sat_real`] at the bounds.
const SAT_TRANSITION: f64 = 1.0e-2;

/// Numerically stable `k * ln(1 + exp(v / k))`.
#[inline]
fn softplus(v: f64, k: f64) -> f64 {
    let z = v / k;
    if z > 30.0 {
        v
    } else {
        k * (z.max(0.0) + (-z.abs()).exp().ln_1p())
    }
}

/// Smooth clamp of `x` onto `[a, b]`.
///
/// The linear region is `[a, b]`; the transition at each bound is smooth with
/// width `SAT_TRANSITION * (b - a)`, so Newton gets a continuous derivative.
#[inline]
fn sat_real(x: f64, a: f64, b: f64) -> f64 {
    if !(b > a) {
        return a;
    }
    let k = (b - a) * SAT_TRANSITION;
    a + softplus(x - a, k) - softplus(x - b, k)
}

/// Value and derivative of [`sat_real`].
#[inline]
fn sat_real_with_derivative(x: f64, a: f64, b: f64) -> (f64, f64) {
    if !(b > a) {
        return (a, 0.0);
    }
    let k = (b - a) * SAT_TRANSITION;
    let sigmoid = |v: f64| {
        let z = v / k;
        if z > 0.0 {
            1.0 / (1.0 + (-z).exp())
        } else {
            let e = z.exp();
            e / (1.0 + e)
        }
    };
    (sat_real(x, a, b), sigmoid(x - a) - sigmoid(x - b))
}

/// Smooth magnitude limiter: $L\tanh(|x|/L)$ along the direction of $x$.
#[inline]
fn sat_magnitude(x: Complex64, limit: f64) -> Complex64 {
    let magnitude = x.abs();
    if magnitude == 0.0 || limit <= 0.0 {
        return Complex64::ZERO;
    }
    let factor = limit * (magnitude / limit).tanh() / magnitude;
    x.scale(factor)
}

/// Real 2x2 Jacobian of [`sat_magnitude`] with respect to `(re, im)`.
fn sat_magnitude_jacobian(x: Complex64, limit: f64) -> [[f64; 2]; 2] {
    let magnitude = x.abs();
    if magnitude == 0.0 || limit <= 0.0 {
        // `h(x) = L*tanh(|x|/L)*x/|x|`; the limit at zero is the identity map
        // scaled by 1 (tanh'(0) = 1), so the directional derivative is the
        // identity.
        return [[1.0, 0.0], [0.0, 1.0]];
    }
    let r = magnitude;
    let ratio = r / limit;
    let t = ratio.tanh();
    let sech2 = 1.0 - t * t;
    let phi = limit * t / r;
    // d(phi)/dr = (sech^2 * r - limit * tanh(r/limit)) / r^2.
    let dphi = (sech2 * r - limit * t) / (r * r);
    let ur = x.re / r;
    let ui = x.im / r;
    // h = phi(r) * x, so dh_i/dx_j = phi*delta_ij + r*dphi*(x_i/r)*(x_j/r).
    let radial = dphi * r;
    [
        [phi + radial * ur * ur, radial * ur * ui],
        [radial * ui * ur, phi + radial * ui * ui],
    ]
}

/// Applies a real 2x2 Jacobian to a 2-vector.
#[inline]
fn apply2(j: [[f64; 2]; 2], v: [f64; 2]) -> [f64; 2] {
    [
        j[0][0] * v[0] + j[0][1] * v[1],
        j[1][0] * v[0] + j[1][1] * v[1],
    ]
}

/// Reads a complex value from a real-slot buffer (re, im).
#[inline]
fn complex_at(buffer: &[f64], index: usize) -> Complex64 {
    Complex64::new(
        buffer.get(index).copied().unwrap_or(0.0),
        buffer.get(index + 1).copied().unwrap_or(0.0),
    )
}

/// Writes a complex value into a real-slot buffer.
#[inline]
fn set_complex(buffer: &mut [f64], index: usize, value: Complex64) {
    if let Some(slot) = buffer.get_mut(index) {
        *slot = value.re;
    }
    if let Some(slot) = buffer.get_mut(index + 1) {
        *slot = value.im;
    }
}

/// Reads a real value from a real-slot buffer.
#[inline]
fn real_at(buffer: &[f64], index: usize) -> f64 {
    buffer.get(index).copied().unwrap_or(0.0)
}

// ---------------------------------------------------------------------------
// Generator
// ---------------------------------------------------------------------------

/// Classic second-order synchronous generator.
///
/// The K side is one voltage-source row per phase:
/// $(V_+ - V_-) = z_k$, with `z_k` allocated as an `Interface` column on the AC
/// channel only. The interface side has two real unknowns, the rotor angle
/// $\delta$ and the rotor speed $\Omega$, and the discrete swing equations:
///
/// $$
/// \begin{aligned}
/// \delta' &= \delta + \Delta t\left(\beta(p\Omega - \omega_{\text{ref}}) + \alpha(p\Omega' - \omega_{\text{ref}})\right),\cr
/// J(\Omega' - \Omega) &= \Delta t\left(\beta(T_m - T_e - D\Omega) + \alpha(\cdots)\right),
/// \end{aligned}
/// $$
///
/// where `alpha`/`beta` come from the integration scheme, `omega_ref` is the
/// core's reference frequency (not a parameter) and `T_e` is computed from the
/// measured inward stator currents with the outgoing-current sign convention.
/// The EMF is $\omega_e = p\Omega$, $z_k = \omega_e\Phi e^{j(\delta+\theta_k)}$;
/// $\theta_k = -2\pi k/n$. `freq_weight` only weights this machine in the
/// reference-frequency average. Output columns are `delta`, `Omega`, `omega_e`,
/// `P_e` and `Q_e`, with `P_e` measured as power leaving the machine.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct Generator {
    /// Number of stator phases.
    pub n: u32,
    /// Flux amplitude.
    pub flux: f64,
    /// Pole pairs.
    pub p: u32,
    /// Rotor inertia.
    pub j: f64,
    /// Damping coefficient.
    pub d: f64,
    /// Governor droop.
    pub k_g: f64,
    /// Mechanical power order.
    pub p_m: f64,
    /// Maximum mechanical torque.
    pub t_max: f64,
    /// Governor reference mechanical speed.
    pub omega_ref: f64,
    /// Weight of this machine's frequency report in the reference-frequency
    /// average (non-negative; `0` excludes it from the average).
    pub freq_weight: f64,
}

impl Generator {
    /// Builds a generator.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        n: u32,
        flux: f64,
        p: u32,
        j: f64,
        d: f64,
        k_g: f64,
        p_m: f64,
        t_max: f64,
        omega_ref: f64,
    ) -> Generator {
        Generator {
            n,
            flux,
            p,
            j,
            d,
            k_g,
            p_m,
            t_max,
            omega_ref,
            freq_weight: 1.0,
        }
    }

    /// Sets the weight of this machine's frequency report.
    pub fn with_freq_weight(mut self, weight: f64) -> Generator {
        self.freq_weight = weight;
        self
    }

    fn overflow(&self) -> bool {
        self.n == 0
    }

    /// Electromagnetic torque and its derivative with respect to `delta`.
    ///
    /// `currents` are the group currents measured by the element, i.e. the
    /// inward current at the positive terminals. The machine convention of
    /// `simulation.md` uses the stator current flowing *out* of the machine, so
    /// the measured current enters the torque with a minus sign: a loaded
    /// generator then has a positive (braking) torque.
    fn torque(&self, delta: f64, currents: &[f64]) -> (f64, f64) {
        let mut sum = Complex64::ZERO;
        for k in 0..self.n {
            let current = complex_at(currents, 2 * k as usize);
            sum += current.conj() * Complex64::exp_i(theta(k, self.n));
        }
        let rotated = sum * Complex64::exp_i(delta);
        let scale = 0.5 * self.p as f64 * self.flux;
        (-scale * rotated.re, scale * rotated.im)
    }

    /// Mechanical torque and its derivative with respect to `Omega`.
    fn mechanical(&self, omega: f64) -> (f64, f64) {
        let (cap, dcap) = if omega > 0.0 {
            let torque = self.p_m / omega;
            if torque < self.t_max {
                (torque, -self.p_m / (omega * omega))
            } else {
                (self.t_max, 0.0)
            }
        } else {
            // Below standstill the power law is not usable; cap at the maximum
            // torque with zero slope; the power law is only usable above standstill.
            // needs this guard to stay finite.
            (self.t_max, 0.0)
        };
        let governor = -self.k_g * (omega - self.omega_ref);
        (cap + governor, dcap - self.k_g)
    }
}

/// Declaration of a generator.
pub(super) fn generator_fill_spec(generator: &Generator, spec: &mut ElementSpec) {
    spec.clear();
    spec.name = "generator".into();
    if generator.overflow() {
        spec.overflow = true;
        return;
    }
    let n = generator.n;
    spec.params
        .push(ParamMeta::real("flux", Some(0.0), Some(f64::INFINITY)));
    spec.params
        .push(ParamMeta::real("p", Some(1.0), Some(f64::INFINITY)));
    spec.params.push(ParamMeta::real(
        "j",
        Some(f64::MIN_POSITIVE),
        Some(f64::INFINITY),
    ));
    spec.params
        .push(ParamMeta::real("d", Some(0.0), Some(f64::INFINITY)));
    spec.params
        .push(ParamMeta::real("k_g", Some(0.0), Some(f64::INFINITY)));
    spec.params.push(ParamMeta::real("p_m", None, None));
    spec.params
        .push(ParamMeta::real("t_max", Some(0.0), Some(f64::INFINITY)));
    spec.params.push(ParamMeta::real("omega_ref", None, None));
    spec.params.push(ParamMeta::real(
        "freq_weight",
        Some(0.0),
        Some(f64::INFINITY),
    ));
    for k in 0..n {
        spec.terminals.push(TerminalSpec::new("+", k));
        spec.terminals.push(TerminalSpec::new("-", k));
    }
    spec.unknowns
        .push(InterfaceUnknown::real("delta").with_init_re(InitRule::Zero));
    spec.unknowns.push(InterfaceUnknown::real("omega"));
    for k in 0..n {
        spec.measures.push(MeasureSpec::complex(
            Channel::Ac,
            MeasureTarget::GroupCurrent { terminal: 2 * k },
        ));
    }
    spec.freq = Some(super::FreqReport {
        slot: 1,
        scale: generator.p as f64,
        weight: generator.freq_weight,
    });
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Delta, Unit::Radian));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Omega, Unit::RadianPerSecond));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::OmegaE, Unit::RadianPerSecond));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Pe, Unit::Watt));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Qe, Unit::Var));
}

/// Plan of a generator: one voltage-source row per phase.
pub(super) fn generator_plan(generator: &Generator, channel: Channel, plan: &mut ElementPlan) {
    plan.clear();
    if generator.overflow() {
        return;
    }
    let n = generator.n;
    plan.rows = n;
    for k in 0..n {
        plan.k_terms
            .push(PlanTerm::new(k, VarRef::TerminalVoltage(2 * k)));
        plan.k_terms
            .push(PlanTerm::new(k, VarRef::TerminalVoltage(2 * k + 1)));
        plan.edges
            .push(VoltageEdge::between(2 * k, 2 * k + 1, false, true));
        if channel == Channel::Ac {
            plan.rhs.push(SourceColumn::interface(k).with_complex(true));
        }
    }
}

/// Coefficients of a generator.
pub(super) fn generator_coefficients(
    generator: &Generator,
    plan: &ElementPlan,
    out: &mut Coefficients,
) {
    out.prepare(plan);
    if generator.overflow() {
        return;
    }
    for (slot, term) in plan.k_terms.iter().enumerate() {
        let value = match term.var {
            VarRef::TerminalVoltage(terminal) if terminal % 2 == 0 => Complex64::ONE,
            VarRef::TerminalVoltage(_) => -Complex64::ONE,
            _ => Complex64::ZERO,
        };
        out.k[slot] = value;
    }
}

/// Interface sources of a generator: $z_k = \omega_e\Phi e^{j(\delta+\theta_k)}$.
pub(super) fn generator_sources<'a>(
    generator: &Generator,
    ctx: SourceCtx<'a>,
) -> (&'a [f64], &'a Mat) {
    let SourceCtx { u, work, .. } = ctx;
    if generator.overflow() {
        return (&work.z, &work.dgdu);
    }
    let delta = u.first().copied().unwrap_or(0.0);
    let omega = u.get(1).copied().unwrap_or(0.0);
    let omega_e = generator.p as f64 * omega;
    let amplitude = omega_e * generator.flux;
    let p_flux = generator.p as f64 * generator.flux;
    for k in 0..generator.n {
        let psi = delta + theta(k, generator.n);
        let value = Complex64::from_polar(amplitude, psi);
        set_complex(&mut work.z, 2 * k as usize, value);
        work.dgdu.set(2 * k as usize, 0, -amplitude * psi.sin());
        work.dgdu.set(2 * k as usize + 1, 0, amplitude * psi.cos());
        work.dgdu.set(2 * k as usize, 1, p_flux * psi.cos());
        work.dgdu.set(2 * k as usize + 1, 1, p_flux * psi.sin());
    }
    (&work.z, &work.dgdu)
}

/// Discrete swing equations of a generator.
pub(super) fn generator_residual<'a>(
    generator: &Generator,
    ctx: ResidualCtx<'a>,
) -> (&'a [f64], &'a Mat, &'a Mat) {
    let ResidualCtx { source, y, y_prev } = ctx;
    let u = source.u;
    let u_prev = source.u_prev;
    let dt = source.dt;
    let alpha = source.scheme.alpha();
    let beta = source.scheme.beta();
    let omega_ref = source.omega;
    let work = source.work;
    if generator.overflow() {
        return (&work.f, &work.dfdu, &work.dfdy);
    }
    let p = generator.p as f64;
    let delta = u.first().copied().unwrap_or(0.0);
    let omega = u.get(1).copied().unwrap_or(0.0);
    let delta_prev = u_prev.first().copied().unwrap_or(0.0);
    let omega_prev = u_prev.get(1).copied().unwrap_or(0.0);

    let (torque, dtorque_ddelta) = generator.torque(delta, y);
    let (torque_prev, _) = generator.torque(delta_prev, y_prev);
    let (mechanical, dmechanical) = generator.mechanical(omega);
    let (mechanical_prev, _) = generator.mechanical(omega_prev);

    work.f[0] = delta
        - delta_prev
        - dt * (beta * (p * omega_prev - omega_ref) + alpha * (p * omega - omega_ref));
    work.f[1] = generator.j * (omega - omega_prev)
        - dt * (beta * (mechanical_prev - torque_prev - generator.d * omega_prev)
            + alpha * (mechanical - torque - generator.d * omega));

    work.dfdu.set(0, 0, 1.0);
    work.dfdu.set(0, 1, -dt * alpha * p);
    work.dfdu.set(1, 0, dt * alpha * dtorque_ddelta);
    // The previous-step terms do not depend on the current `Omega`.
    work.dfdu
        .set(1, 1, generator.j - dt * alpha * (dmechanical - generator.d));
    // Only the current measurement feeds back into `F_Omega`. The measured
    // current is inward, while `Te` uses the outgoing stator current, hence the
    // minus sign.
    let scale = -dt * alpha * 0.5 * p * generator.flux;
    for k in 0..generator.n {
        let psi = delta + theta(k, generator.n);
        work.dfdy.set(1, 2 * k as usize, scale * psi.cos());
        work.dfdy.set(1, 2 * k as usize + 1, scale * psi.sin());
    }
    (&work.f, &work.dfdu, &work.dfdy)
}

/// Output columns of a generator.
pub(super) fn generator_outputs<'a>(generator: &Generator, ctx: OutputCtx<'a>) -> &'a [f64] {
    let OutputCtx { u, y, work, .. } = ctx;
    if generator.overflow() {
        return &work.out;
    }
    let delta = u.first().copied().unwrap_or(0.0);
    let omega = u.get(1).copied().unwrap_or(0.0);
    let omega_e = generator.p as f64 * omega;
    let amplitude = omega_e * generator.flux;
    let mut active = 0.0;
    let mut reactive = 0.0;
    for k in 0..generator.n {
        let psi = delta + theta(k, generator.n);
        let voltage = Complex64::from_polar(amplitude, psi);
        let current = complex_at(y, 2 * k as usize);
        // The measurement is the inward stator current; the machine convention
        // reports the power flowing out of the generator.
        let power = voltage * current.conj();
        active -= 0.5 * power.re;
        reactive -= 0.5 * power.im;
    }
    work.out[0] = delta;
    work.out[1] = omega;
    work.out[2] = omega_e;
    work.out[3] = active;
    work.out[4] = reactive;
    &work.out
}

// ---------------------------------------------------------------------------
// VSC
// ---------------------------------------------------------------------------

/// Average-value voltage-source converter.
///
/// The converter is grid-following: its AC current follows the measured bus
/// voltage, so it has no frequency of its own and declares no frequency report.
///
/// The state is the DC-voltage PI integrator `x_I` and the filtered active
/// power `P`; the per-phase AC current and the DC current are interface
/// unknowns by themselves (the source values are unknowns). `Q` is a given
/// set point in this first version.
///
/// Terminal and group layout is the converter convention described in the
/// module documentation: AC pair `2k`/`2k+1`, DC pair `2n`/`2n+1`, `n+1` groups.
/// The K side has `n+1` current rows, one per group: on the AC channel
/// $i_k = -z_k$ with a complex `Interface` column, on the DC channel
/// $i_{\text{dc}} = -z_{\text{dc}}$ with one real `Interface` column. $z$ is the current injected
/// into the network; `i_dc` is therefore the current drawn from the DC bus.
///
/// The residual has `2n+3` real rows: the PI integrator `x_I`, the filtered
/// active power `P`, one complex current row per phase and the DC current
/// relation. `P > 0` is power absorbed from the AC grid and injected into the
/// DC network (rectifier); `Q_ref` is absorbed positive. The AC current row is
/// $z_k = -\operatorname{sat}(2S_k^{\ast}/U_k^{\ast}, i_{\max})$ with $S_k = P/n + jQ_{\text{ref}}/n$; the DC
/// row is $i_{\text{dc}} = -(P - P_{\text{loss}})/U_{\text{dc}}$. Output columns are `P`, `Q`, `U_dc`,
/// `I_d` and `x_I`.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct Vsc {
    /// Number of AC phases.
    pub n: u32,
    /// Proportional gain of the DC-voltage loop.
    pub beta: f64,
    /// Integral gain of the DC-voltage loop.
    pub k_i: f64,
    /// Power-filter time constant.
    pub tau_i: f64,
    /// Active-power limit.
    pub p_max: f64,
    /// Per-phase current limit.
    pub i_max: f64,
    /// Converter losses.
    pub p_loss: f64,
    /// DC-voltage reference.
    pub u_dc_ref: f64,
    /// Reactive-power set point (absorbed positive).
    pub q_ref: f64,
    /// Anti-windup gain.
    pub k_aw: f64,
}

impl Vsc {
    fn overflow(&self) -> bool {
        self.n == 0
    }
}

/// Declaration of a VSC.
pub(super) fn vsc_fill_spec(vsc: &Vsc, spec: &mut ElementSpec) {
    spec.clear();
    spec.name = "vsc".into();
    if vsc.overflow() {
        spec.overflow = true;
        return;
    }
    let n = vsc.n;
    // Declared parameters: `check` enforces these bounds, and the form layer
    // reads this list instead of hard-coding a field table.
    spec.params.push(ParamMeta::real("beta", None, None));
    spec.params.push(ParamMeta::real("k_i", None, None));
    spec.params.push(ParamMeta::real(
        "tau_i",
        Some(f64::MIN_POSITIVE),
        Some(f64::INFINITY),
    ));
    spec.params
        .push(ParamMeta::real("p_max", Some(0.0), Some(f64::INFINITY)));
    spec.params.push(ParamMeta::real(
        "i_max",
        Some(f64::MIN_POSITIVE),
        Some(f64::INFINITY),
    ));
    spec.params
        .push(ParamMeta::real("p_loss", Some(0.0), Some(f64::INFINITY)));
    spec.params.push(ParamMeta::real("u_dc_ref", None, None));
    spec.params.push(ParamMeta::real("q_ref", None, None));
    spec.params.push(ParamMeta::real("k_aw", None, None));
    for k in 0..n {
        spec.terminals.push(TerminalSpec::new("ac+", k));
        spec.terminals.push(TerminalSpec::new("ac-", k));
    }
    spec.terminals.push(TerminalSpec::new("dc+", n));
    spec.terminals.push(TerminalSpec::new("dc-", n));
    spec.unknowns.push(InterfaceUnknown::real("x_I"));
    spec.unknowns.push(InterfaceUnknown::real("P"));
    for _ in 0..n {
        spec.unknowns.push(InterfaceUnknown::complex("i_ac"));
    }
    spec.unknowns.push(InterfaceUnknown::real("i_dc"));
    for k in 0..n {
        spec.measures.push(MeasureSpec::complex(
            Channel::Ac,
            MeasureTarget::Voltage {
                a: 2 * k,
                b: 2 * k + 1,
            },
        ));
    }
    spec.measures.push(MeasureSpec::real(
        Channel::Dc,
        MeasureTarget::Voltage {
            a: 2 * n,
            b: 2 * n + 1,
        },
    ));
    spec.measures.push(MeasureSpec::real(
        Channel::Dc,
        MeasureTarget::GroupCurrent { terminal: 2 * n },
    ));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::P, Unit::Watt));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Q, Unit::Var));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Udc, Unit::Volt));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Id, Unit::Ampere));
    spec.snapshot.push(ColumnSpec::real(
        ColumnCode::Integrator,
        Unit::Dimensionless,
    ));
}

/// Plan of a VSC: current-source rows with interface source columns.
pub(super) fn vsc_plan(vsc: &Vsc, channel: Channel, plan: &mut ElementPlan) {
    plan.clear();
    if vsc.overflow() {
        return;
    }
    let n = vsc.n;
    plan.rows = n + 1;
    for k in 0..n {
        plan.k_terms
            .push(PlanTerm::new(k, VarRef::GroupCurrent(2 * k)));
        if channel == Channel::Ac {
            let mut column = SourceColumn::interface(k).with_complex(true);
            column.coeff = -1.0;
            plan.rhs.push(column);
        }
    }
    plan.k_terms
        .push(PlanTerm::new(n, VarRef::GroupCurrent(2 * n)));
    if channel == Channel::Dc {
        // `i_dc = -z_dc`: `z_dc = (P - P_loss)/U_dc` is injected into the DC
        // network, while `i_dc` is the current drawn from the DC bus.
        let mut column = SourceColumn::interface(n);
        column.coeff = -1.0;
        plan.rhs.push(column);
    }
}

/// Coefficients of a VSC.
pub(super) fn vsc_coefficients(vsc: &Vsc, plan: &ElementPlan, out: &mut Coefficients) {
    out.prepare(plan);
    if vsc.overflow() {
        return;
    }
    for (slot, term) in plan.k_terms.iter().enumerate() {
        if matches!(term.var, VarRef::GroupCurrent(_)) {
            out.k[slot] = Complex64::ONE;
        }
    }
}

/// Interface sources of a VSC: the current unknowns copied straight into `z`.
pub(super) fn vsc_sources<'a>(vsc: &Vsc, ctx: SourceCtx<'a>) -> (&'a [f64], &'a Mat) {
    let SourceCtx { u, work, .. } = ctx;
    if vsc.overflow() {
        return (&work.z, &work.dgdu);
    }
    let n = vsc.n as usize;
    // Interface slots are numbered DC plan first, then AC plan (see
    // `ElementSlots::z`): slot 0 is the DC current, `1+2k` / `2+2k` the AC
    // current of phase `k`.
    let dc = 2 + 2 * n;
    work.z[0] = u[dc];
    work.dgdu.set(0, dc, 1.0);
    for k in 0..n {
        set_complex(&mut work.z, 1 + 2 * k, complex_at(u, 2 + 2 * k));
        work.dgdu.set(1 + 2 * k, 2 + 2 * k, 1.0);
        work.dgdu.set(2 + 2 * k, 3 + 2 * k, 1.0);
    }
    (&work.z, &work.dgdu)
}

/// Interface residual of a VSC.
pub(super) fn vsc_residual<'a>(vsc: &Vsc, ctx: ResidualCtx<'a>) -> (&'a [f64], &'a Mat, &'a Mat) {
    let ResidualCtx { source, y, y_prev } = ctx;
    let u = source.u;
    let u_prev = source.u_prev;
    let work = source.work;
    if vsc.overflow() {
        return (&work.f, &work.dfdu, &work.dfdy);
    }
    let n = vsc.n as usize;
    let dt = source.dt;
    let alpha = source.scheme.alpha();
    let beta = source.scheme.beta();
    let u_ref = vsc.u_dc_ref;
    let u_dc = real_at(y, 2 * n).max(1e-9);
    let u_dc_prev = real_at(y_prev, 2 * n).max(1e-9);
    let x_i = u[0];
    let power = u[1];
    let x_i_prev = u_prev[0];
    let power_prev = u_prev[1];

    // DC-voltage loop with smooth anti-windup. `P > 0` is power absorbed from
    // the AC grid and injected into the DC network, so holding `U_dc` up with
    // a positive `P` needs the error `u_ref - u_dc`.
    let control = vsc.beta * (u_ref - u_dc) + x_i;
    let (p_star, p_star_derivative) = sat_real_with_derivative(control, -vsc.p_max, vsc.p_max);
    let loop_term = vsc.k_i * (u_ref - u_dc) + vsc.k_aw * (p_star - control);
    let control_prev = vsc.beta * (u_ref - u_dc_prev) + x_i_prev;
    let p_star_prev = sat_real(control_prev, -vsc.p_max, vsc.p_max);
    let loop_prev = vsc.k_i * (u_ref - u_dc_prev) + vsc.k_aw * (p_star_prev - control_prev);

    work.f[0] = x_i - x_i_prev - dt * (beta * loop_prev + alpha * loop_term);
    work.f[1] = vsc.tau_i * (power - power_prev)
        - dt * (beta * (p_star_prev - power_prev) + alpha * (p_star - power));

    work.dfdu.set(
        0,
        0,
        1.0 - dt * alpha * vsc.k_aw * (p_star_derivative - 1.0),
    );
    work.dfdu.set(1, 0, -dt * alpha * p_star_derivative);
    work.dfdu.set(1, 1, vsc.tau_i + dt * alpha);

    // DC voltage is a measurement: the control loop and the DC current balance
    // depend on it. The loop error is `u_ref - u_dc`, so both rows flip sign
    // compared with an error of `u_dc - u_ref`.
    work.dfdy.set(
        0,
        2 * n,
        dt * alpha * (vsc.k_i - vsc.k_aw * vsc.beta * (1.0 - p_star_derivative)),
    );
    work.dfdy
        .set(1, 2 * n, dt * alpha * vsc.beta * p_star_derivative);

    let reactive_per_phase = vsc.q_ref / vsc.n as f64;
    for k in 0..n {
        let voltage = complex_at(y, 2 * k);
        let z = complex_at(u, 2 + 2 * k);
        let reactive = Complex64::new(power / vsc.n as f64, reactive_per_phase);
        let (s, ds_du, ds_dv, ds_dp) = ratio_sensitivities(reactive, voltage, vsc.n);
        let jacobian = sat_magnitude_jacobian(s, vsc.i_max);
        let h = sat_magnitude(s, vsc.i_max);
        work.f[2 + 2 * k] = z.re + h.re;
        work.f[3 + 2 * k] = z.im + h.im;
        // Unknowns: z itself and P.
        work.dfdu.set(2 + 2 * k, 2 + 2 * k, 1.0);
        work.dfdu.set(3 + 2 * k, 3 + 2 * k, 1.0);
        let d_p = apply2(jacobian, [ds_dp.re, ds_dp.im]);
        work.dfdu.set(2 + 2 * k, 1, d_p[0]);
        work.dfdu.set(3 + 2 * k, 1, d_p[1]);
        // Measurements: this phase's voltage.
        let d_u = apply2(jacobian, [ds_du.re, ds_du.im]);
        let d_v = apply2(jacobian, [ds_dv.re, ds_dv.im]);
        work.dfdy.set(2 + 2 * k, 2 * k, d_u[0]);
        work.dfdy.set(3 + 2 * k, 2 * k, d_u[1]);
        work.dfdy.set(2 + 2 * k, 2 * k + 1, d_v[0]);
        work.dfdy.set(3 + 2 * k, 2 * k + 1, d_v[1]);
    }

    // DC-side current: `z_dc = (P - P_loss)/U_dc` is injected into the DC
    // network; the element row is `i_dc = -z_dc`.
    let dc_index = 2 + 2 * n;
    work.f[dc_index] = u[dc_index] - (power - vsc.p_loss) / u_dc;
    work.dfdu.set(dc_index, dc_index, 1.0);
    work.dfdu.set(dc_index, 1, -1.0 / u_dc);
    work.dfdy
        .set(dc_index, 2 * n, (power - vsc.p_loss) / (u_dc * u_dc));
    (&work.f, &work.dfdu, &work.dfdy)
}

/// Output columns of a VSC.
pub(super) fn vsc_outputs<'a>(vsc: &Vsc, ctx: OutputCtx<'a>) -> &'a [f64] {
    let OutputCtx { u, y, work, .. } = ctx;
    if vsc.overflow() {
        return &work.out;
    }
    let n = vsc.n as usize;
    work.out[0] = u[1];
    work.out[1] = vsc.q_ref;
    work.out[2] = real_at(y, 2 * n);
    work.out[3] = real_at(y, 2 * n + 1);
    work.out[4] = u[0];
    &work.out
}

/// Computes $s = 2\overline{S}/\overline{U}$ and its derivatives.
///
/// `sk` is the per-phase complex power, `voltage` the phase voltage and `n`
/// the phase count; the last return value is `ds/dP_total`.
fn ratio_sensitivities(
    sk: Complex64,
    voltage: Complex64,
    n: u32,
) -> (Complex64, Complex64, Complex64, Complex64) {
    let d = (voltage.re * voltage.re + voltage.im * voltage.im).max(1e-12);
    let a = sk.conj();
    let s = (a * voltage).scale(2.0 / d);
    let ds_du =
        (a * Complex64::new(d, 0.0) - (a * voltage).scale(2.0 * voltage.re)).scale(2.0 / (d * d));
    let ds_dv =
        (a * Complex64::new(0.0, d) - (a * voltage).scale(2.0 * voltage.im)).scale(2.0 / (d * d));
    let ds_dp = voltage.scale(2.0 / (d * n as f64));
    (s, ds_du, ds_dv, ds_dp)
}

// ---------------------------------------------------------------------------
// LCC
// ---------------------------------------------------------------------------

/// Quasi-steady line-commutated converter.
///
/// The converter is grid-following: its AC current follows the measured bus
/// voltage, so it has no frequency of its own and declares no frequency report.
///
/// The rectifier controls the DC current with a PI integrator `x_r` and a
/// smoothly limited firing angle; the inverter holds the extinction angle at
/// `gamma_ref` (no integrator, the control state is held constant). The
/// commutation overlap is ignored, so the AC current is given directly by the
/// power balance.
///
/// Terminals and groups follow the converter convention of the module
/// documentation. The K side has $n$ AC current rows and one DC voltage row:
/// on the AC channel $i_k = -z_k$ with a complex `Interface` column; on the DC
/// channel $V_{\text{dc}+} - V_{\text{dc}-} = z_{\text{dc}}$ with one real
/// `Interface` column. The source values are interface unknowns, so no source
/// row depends on a measured value.
///
/// The residual has $2n+2$ real rows: the control state $x_r$, one complex AC
/// current row per phase and one DC voltage row. For the rectifier
/// $U_d = U_{d0}\cos\alpha$ with the firing angle driven by
/// $i_d - i_{d,\text{ref}}$ ($i_d$ is the DC current flowing out of the
/// converter); for the inverter $U_d = -U_{d0}\cos\gamma$ and the DC terminals
/// are connected with reversed polarity. The AC current follows from
/// $S = -(U_d I_d + P_{\text{loss}})/n + jQ_{\text{ac}}/n$, with
/// $Q_{\text{ac}} = -|U_d I_d|\tan\varphi < 0$; a converter always absorbs
/// reactive power. Output columns are $\alpha$, $\gamma$, $U_d$, $I_d$,
/// $P_{\text{ac}}$ and $Q_{\text{ac}}$.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct Lcc {
    /// Number of valve-side phases.
    pub n: u32,
    /// Number of series bridges.
    pub n_bridges: u32,
    /// Minimum firing angle.
    pub alpha_min: f64,
    /// Maximum firing angle.
    pub alpha_max: f64,
    /// Per-phase AC current limit.
    pub i_max: f64,
    /// Converter losses.
    pub p_loss: f64,
    /// Extinction-angle reference (inverter) and reported value.
    pub gamma_ref: f64,
    /// DC current reference (rectifier).
    pub i_d_ref: f64,
    /// Integral gain of the rectifier current loop.
    pub k_r: f64,
    /// Proportional gain of the rectifier current loop.
    pub beta_r: f64,
    /// Anti-windup gain.
    pub k_aw: f64,
    /// `true` for the inverter side.
    pub inverter: bool,
}

impl Lcc {
    fn overflow(&self) -> bool {
        self.n == 0
    }
}

fn line_voltage_factor(n: u32) -> f64 {
    if n >= 2 {
        2.0 * (std::f64::consts::PI / n as f64).sin()
    } else {
        1.0
    }
}

fn ideal_dc_voltage_factor(n: u32, bridges: u32) -> f64 {
    let nf = n as f64;
    (2.0 * nf / std::f64::consts::PI)
        * std::f64::consts::SQRT_2
        * bridges as f64
        * (std::f64::consts::PI / (2.0 * nf)).sin()
}

/// Declaration of a LCC.
pub(super) fn lcc_fill_spec(lcc: &Lcc, spec: &mut ElementSpec) {
    spec.clear();
    spec.name = "lcc".into();
    if lcc.overflow() {
        spec.overflow = true;
        return;
    }
    let n = lcc.n;
    spec.params
        .push(ParamMeta::real("n_bridges", Some(1.0), Some(f64::INFINITY)));
    spec.params.push(ParamMeta::real(
        "alpha_min",
        Some(0.0),
        Some(std::f64::consts::FRAC_PI_2),
    ));
    spec.params.push(ParamMeta::real(
        "alpha_max",
        Some(0.0),
        Some(std::f64::consts::FRAC_PI_2),
    ));
    spec.params.push(ParamMeta::real(
        "i_max",
        Some(f64::MIN_POSITIVE),
        Some(f64::INFINITY),
    ));
    spec.params
        .push(ParamMeta::real("p_loss", Some(0.0), Some(f64::INFINITY)));
    spec.params
        .push(ParamMeta::real("gamma_ref", Some(0.0), Some(1.4)));
    spec.params.push(ParamMeta::real("i_d_ref", None, None));
    spec.params.push(ParamMeta::real("k_r", None, None));
    spec.params.push(ParamMeta::real("beta_r", None, None));
    spec.params.push(ParamMeta::real("k_aw", None, None));
    for k in 0..n {
        spec.terminals.push(TerminalSpec::new("ac+", k));
        spec.terminals.push(TerminalSpec::new("ac-", k));
    }
    spec.terminals.push(TerminalSpec::new("dc+", n));
    spec.terminals.push(TerminalSpec::new("dc-", n));
    spec.unknowns.push(InterfaceUnknown::real("x_r"));
    for _ in 0..n {
        spec.unknowns.push(InterfaceUnknown::complex("i_ac"));
    }
    spec.unknowns.push(InterfaceUnknown::real("u_dc"));
    for k in 0..n {
        spec.measures.push(MeasureSpec::complex(
            Channel::Ac,
            MeasureTarget::Voltage {
                a: 2 * k,
                b: 2 * k + 1,
            },
        ));
    }
    spec.measures.push(MeasureSpec::real(
        Channel::Dc,
        MeasureTarget::Voltage {
            a: 2 * n,
            b: 2 * n + 1,
        },
    ));
    spec.measures.push(MeasureSpec::real(
        Channel::Dc,
        MeasureTarget::GroupCurrent { terminal: 2 * n },
    ));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Alpha, Unit::Radian));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Gamma, Unit::Radian));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Ud, Unit::Volt));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Id, Unit::Ampere));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Pac, Unit::Watt));
    spec.snapshot
        .push(ColumnSpec::real(ColumnCode::Qac, Unit::Var));
}

/// Plan of a LCC.
pub(super) fn lcc_plan(lcc: &Lcc, channel: Channel, plan: &mut ElementPlan) {
    plan.clear();
    if lcc.overflow() {
        return;
    }
    let n = lcc.n;
    plan.rows = n + 1;
    for k in 0..n {
        plan.k_terms
            .push(PlanTerm::new(k, VarRef::GroupCurrent(2 * k)));
        if channel == Channel::Ac {
            let mut column = SourceColumn::interface(k).with_complex(true);
            column.coeff = -1.0;
            plan.rhs.push(column);
        }
    }
    plan.k_terms
        .push(PlanTerm::new(n, VarRef::TerminalVoltage(2 * n)));
    plan.k_terms
        .push(PlanTerm::new(n, VarRef::TerminalVoltage(2 * n + 1)));
    plan.edges
        .push(VoltageEdge::between(2 * n, 2 * n + 1, false, true));
    if channel == Channel::Dc {
        plan.rhs.push(SourceColumn::interface(n));
    }
}

/// Coefficients of a LCC.
pub(super) fn lcc_coefficients(lcc: &Lcc, plan: &ElementPlan, out: &mut Coefficients) {
    out.prepare(plan);
    if lcc.overflow() {
        return;
    }
    let n = lcc.n;
    for (slot, term) in plan.k_terms.iter().enumerate() {
        let value = match term.var {
            VarRef::GroupCurrent(_) => Complex64::ONE,
            VarRef::TerminalVoltage(terminal) if terminal == 2 * n => Complex64::ONE,
            VarRef::TerminalVoltage(_) => -Complex64::ONE,
            _ => Complex64::ZERO,
        };
        out.k[slot] = value;
    }
}

/// Interface sources of a LCC: current unknowns and the DC voltage unknown.
pub(super) fn lcc_sources<'a>(lcc: &Lcc, ctx: SourceCtx<'a>) -> (&'a [f64], &'a Mat) {
    let SourceCtx { u, work, .. } = ctx;
    if lcc.overflow() {
        return (&work.z, &work.dgdu);
    }
    let n = lcc.n as usize;
    // Interface slots are numbered DC plan first, then AC plan.
    work.z[0] = u[2 * n + 1];
    work.dgdu.set(0, 2 * n + 1, 1.0);
    for k in 0..n {
        set_complex(&mut work.z, 1 + 2 * k, complex_at(u, 1 + 2 * k));
        work.dgdu.set(1 + 2 * k, 1 + 2 * k, 1.0);
        work.dgdu.set(2 + 2 * k, 2 + 2 * k, 1.0);
    }
    (&work.z, &work.dgdu)
}

/// Interface residual of a LCC.
pub(super) fn lcc_residual<'a>(lcc: &Lcc, ctx: ResidualCtx<'a>) -> (&'a [f64], &'a Mat, &'a Mat) {
    let ResidualCtx { source, y, y_prev } = ctx;
    let u = source.u;
    let u_prev = source.u_prev;
    let work = source.work;
    if lcc.overflow() {
        return (&work.f, &work.dfdu, &work.dfdy);
    }
    let n = lcc.n;
    let nf = n as f64;
    let pi = std::f64::consts::PI;
    let dt = source.dt;
    let alpha_weight = source.scheme.alpha();
    let beta_weight = source.scheme.beta();

    let x_r = u[0];
    let x_r_prev = u_prev[0];
    // The measured group current is inward; the converter equations use the
    // DC current flowing out of the converter into the DC network.
    let id = -real_at(y, 2 * n as usize + 1);
    let id_prev = -real_at(y_prev, 2 * n as usize + 1);

    let mut mean_magnitude = 0.0;
    for k in 0..n as usize {
        mean_magnitude += complex_at(y, 2 * k).abs();
    }
    mean_magnitude /= nf;
    let u_ll = line_voltage_factor(n) * mean_magnitude;
    let ud0 = ideal_dc_voltage_factor(n, lcc.n_bridges) * u_ll;
    let ud0_per_magnitude = ideal_dc_voltage_factor(n, lcc.n_bridges) * line_voltage_factor(n) / nf;

    // Rectifier current loop: the error is `id - i_d_ref`, because the firing
    // angle has to *increase* to reduce the DC voltage (and hence the current).
    let error = id - lcc.i_d_ref;
    let error_prev = id_prev - lcc.i_d_ref;
    let (alpha, gamma, alpha_raw, sat_derivative, d_alpha_d_xr, d_alpha_d_id) = if lcc.inverter {
        let gamma = lcc.gamma_ref;
        (pi - gamma, gamma, 0.0, 0.0, 0.0, 0.0)
    } else {
        let raw = x_r + lcc.beta_r * error;
        let (alpha, derivative) = sat_real_with_derivative(raw, lcc.alpha_min, lcc.alpha_max);
        (
            alpha,
            lcc.gamma_ref,
            raw,
            derivative,
            derivative,
            lcc.beta_r * derivative,
        )
    };

    let cos_alpha = alpha.cos();
    let sin_alpha = alpha.sin();
    let ud = if lcc.inverter {
        -ud0 * gamma.cos()
    } else {
        ud0 * cos_alpha
    };
    let d_ud_d_xr = if lcc.inverter {
        0.0
    } else {
        -ud0 * sin_alpha * d_alpha_d_xr
    };
    let d_ud_d_id = if lcc.inverter {
        0.0
    } else {
        -ud0 * sin_alpha * d_alpha_d_id
    };
    let d_ud_d_magnitude = if lcc.inverter {
        -ud0_per_magnitude * gamma.cos()
    } else {
        ud0_per_magnitude * cos_alpha
    };

    let active = -(ud * id + lcc.p_loss);
    let d_active_d_xr = -id * d_ud_d_xr;
    let d_active_d_id = -(ud + id * d_ud_d_id);
    let d_active_d_magnitude = -id * d_ud_d_magnitude;

    let phi = if lcc.inverter { gamma } else { alpha };
    let tan_phi = phi.tan();
    let sec2_phi = 1.0 + tan_phi * tan_phi;
    let product = ud * id;
    // `Q_ac = -|U_d I_d| tan(phi)`: a converter always absorbs reactive power,
    // so the sign comes from the magnitude, not from `U_d I_d`, which is
    // negative on the inverter side (`U_d = -U_d0 cos(gamma)`).
    let product_sign = if product < 0.0 { -1.0 } else { 1.0 };
    let reactive = -product.abs() * tan_phi;
    let d_phi_d_xr = if lcc.inverter { 0.0 } else { d_alpha_d_xr };
    let d_phi_d_id = if lcc.inverter { 0.0 } else { d_alpha_d_id };
    let d_product_d_xr = id * d_ud_d_xr;
    let d_product_d_id = ud + id * d_ud_d_id;
    let d_product_d_magnitude = id * d_ud_d_magnitude;
    let d_reactive_d_xr =
        -product_sign * (d_product_d_xr * tan_phi + product * sec2_phi * d_phi_d_xr);
    let d_reactive_d_id =
        -product_sign * (d_product_d_id * tan_phi + product * sec2_phi * d_phi_d_id);
    let d_reactive_d_magnitude = -product_sign * d_product_d_magnitude * tan_phi;

    // Control state equation.
    if lcc.inverter {
        work.f[0] = x_r - x_r_prev;
        work.dfdu.set(0, 0, 1.0);
    } else {
        let loop_term = lcc.k_r * error + lcc.k_aw * (alpha - alpha_raw);
        let raw_prev = x_r_prev + lcc.beta_r * error_prev;
        let alpha_prev = sat_real(raw_prev, lcc.alpha_min, lcc.alpha_max);
        let loop_prev = lcc.k_r * error_prev + lcc.k_aw * (alpha_prev - raw_prev);
        work.f[0] = x_r - x_r_prev - dt * (beta_weight * loop_prev + alpha_weight * loop_term);
        work.dfdu.set(
            0,
            0,
            1.0 - dt * alpha_weight * lcc.k_aw * (sat_derivative - 1.0),
        );
        // `d(loop)/d(id) = k_r + k_aw*beta_r*(sat' - 1)`; `y[Id] = -id`.
        let d_loop_d_id = lcc.k_r + lcc.k_aw * lcc.beta_r * (sat_derivative - 1.0);
        work.dfdy
            .set(0, 2 * n as usize + 1, dt * alpha_weight * d_loop_d_id);
    }

    // AC current rows and DC voltage row.
    for k in 0..n as usize {
        let voltage = complex_at(y, 2 * k);
        let z = complex_at(u, 1 + 2 * k);
        let sk = Complex64::new(active / nf, reactive / nf);
        let (s, ds_du, ds_dv, _) = ratio_sensitivities(sk, voltage, n);
        let jacobian = sat_magnitude_jacobian(s, lcc.i_max);
        let h = sat_magnitude(s, lcc.i_max);
        work.f[1 + 2 * k] = z.re - h.re;
        work.f[2 + 2 * k] = z.im - h.im;
        work.dfdu.set(1 + 2 * k, 1 + 2 * k, 1.0);
        work.dfdu.set(2 + 2 * k, 2 + 2 * k, 1.0);

        // `2/conj(U) = 2*U/|U|^2`.
        let d = (voltage.re * voltage.re + voltage.im * voltage.im).max(1e-12);
        let factor = voltage.scale(2.0 / d);
        let d_s_d_xr = factor * Complex64::new(d_active_d_xr / nf, -d_reactive_d_xr / nf);
        let d_s_d_id = factor * Complex64::new(d_active_d_id / nf, -d_reactive_d_id / nf);
        let d_s_d_magnitude =
            factor * Complex64::new(d_active_d_magnitude / nf, -d_reactive_d_magnitude / nf);

        let d_xr = apply2(jacobian, [d_s_d_xr.re, d_s_d_xr.im]);
        work.dfdu.set(1 + 2 * k, 0, -d_xr[0]);
        work.dfdu.set(2 + 2 * k, 0, -d_xr[1]);

        let magnitude_u = (d).sqrt();
        let unit = if magnitude_u > 0.0 {
            [voltage.re / magnitude_u, voltage.im / magnitude_u]
        } else {
            [0.0, 0.0]
        };
        let d_s_d_ur = ds_du + d_s_d_magnitude.scale(unit[0]);
        let d_s_d_ui = ds_dv + d_s_d_magnitude.scale(unit[1]);
        let d_ur = apply2(jacobian, [d_s_d_ur.re, d_s_d_ur.im]);
        let d_ui = apply2(jacobian, [d_s_d_ui.re, d_s_d_ui.im]);
        work.dfdy.set(1 + 2 * k, 2 * k, -d_ur[0]);
        work.dfdy.set(2 + 2 * k, 2 * k, -d_ur[1]);
        work.dfdy.set(1 + 2 * k, 2 * k + 1, -d_ui[0]);
        work.dfdy.set(2 + 2 * k, 2 * k + 1, -d_ui[1]);

        // `U_d0` depends on the mean of all phase magnitudes, so this phase's
        // residual also reacts to every other phase's voltage. The phase's own
        // column already carries the direct term above.
        for other in 0..n as usize {
            if other == k {
                continue;
            }
            let other_voltage = complex_at(y, 2 * other);
            let other_magnitude = other_voltage.abs().max(1e-12);
            let other_unit = [
                other_voltage.re / other_magnitude,
                other_voltage.im / other_magnitude,
            ];
            let d_s = apply2(
                jacobian,
                [
                    d_s_d_magnitude.re * other_unit[0],
                    d_s_d_magnitude.im * other_unit[0],
                ],
            );
            work.dfdy.set(1 + 2 * k, 2 * other, -d_s[0]);
            work.dfdy.set(2 + 2 * k, 2 * other, -d_s[1]);
            let d_s = apply2(
                jacobian,
                [
                    d_s_d_magnitude.re * other_unit[1],
                    d_s_d_magnitude.im * other_unit[1],
                ],
            );
            work.dfdy.set(1 + 2 * k, 2 * other + 1, -d_s[0]);
            work.dfdy.set(2 + 2 * k, 2 * other + 1, -d_s[1]);
        }

        let d_id = apply2(jacobian, [d_s_d_id.re, d_s_d_id.im]);
        // `y[Id] = -id`, hence the extra sign.
        work.dfdy.set(1 + 2 * k, 2 * n as usize + 1, d_id[0]);
        work.dfdy.set(2 + 2 * k, 2 * n as usize + 1, d_id[1]);
    }

    let dc_row = 2 * n as usize + 1;
    work.f[dc_row] = u[dc_row] - ud;
    work.dfdu.set(dc_row, dc_row, 1.0);
    work.dfdu.set(dc_row, 0, -d_ud_d_xr);
    // `y[Id] = -id`, so the sign flips once more.
    work.dfdy.set(dc_row, 2 * n as usize + 1, d_ud_d_id);
    for k in 0..n as usize {
        let voltage = complex_at(y, 2 * k);
        let magnitude_k = voltage.abs().max(1e-12);
        let d_ud_d_ur = -d_ud_d_magnitude * voltage.re / magnitude_k;
        let d_ud_d_ui = -d_ud_d_magnitude * voltage.im / magnitude_k;
        work.dfdy.set(dc_row, 2 * k, d_ud_d_ur);
        work.dfdy.set(dc_row, 2 * k + 1, d_ud_d_ui);
    }
    (&work.f, &work.dfdu, &work.dfdy)
}

/// Output columns of a LCC.
pub(super) fn lcc_outputs<'a>(lcc: &Lcc, ctx: OutputCtx<'a>) -> &'a [f64] {
    let OutputCtx { u, y, work, .. } = ctx;
    if lcc.overflow() {
        return &work.out;
    }
    let n = lcc.n;
    let nf = n as f64;
    let pi = std::f64::consts::PI;
    let id = -real_at(y, 2 * n as usize + 1);
    let mut mean_magnitude = 0.0;
    for k in 0..n as usize {
        mean_magnitude += complex_at(y, 2 * k).abs();
    }
    mean_magnitude /= nf;
    let ud0 = ideal_dc_voltage_factor(n, lcc.n_bridges) * line_voltage_factor(n) * mean_magnitude;
    let gamma = lcc.gamma_ref;
    let raw_alpha = u[0] + lcc.beta_r * (id - lcc.i_d_ref);
    let alpha = if lcc.inverter {
        pi - gamma
    } else {
        sat_real(raw_alpha, lcc.alpha_min, lcc.alpha_max)
    };
    let ud = if lcc.inverter {
        -ud0 * gamma.cos()
    } else {
        ud0 * alpha.cos()
    };
    let active = -(ud * id + lcc.p_loss);
    let phi = if lcc.inverter { gamma } else { alpha };
    let reactive = -(ud * id).abs() * phi.tan();
    work.out[0] = alpha;
    work.out[1] = gamma;
    work.out[2] = ud;
    work.out[3] = id;
    work.out[4] = active;
    work.out[5] = reactive;
    &work.out
}
