//! Waveforms and independent sources.
//!
//! A waveform is closed data (no function pointers) so that a netlist that only
//! uses built-in variants can be serialised. Evaluation is a pure function of
//! `t` and the reference phase `phi`; it never allocates and never reads the
//! wall clock. Conversion from a physical waveform to the two channels'
//! source values is *not* done here (see the architecture document).

use crate::diag::Code;
use crate::field::Complex64;

use super::spec::{ElementPlan, ElementSpec, ParamMeta, SourceColumn, TerminalSpec, VarRef};

/// Closed enumeration of independent-source waveforms.
#[derive(Clone, Debug, PartialEq)]
pub enum Waveform {
    /// Constant. On the AC channel the real part is the constant.
    Const(f64),
    /// Absolute-frequency single-tone source.
    Sine {
        /// Amplitude.
        amp: f64,
        /// Absolute frequency in hertz.
        freq: f64,
        /// Phase offset in radians.
        phase: f64,
    },
    /// Step at `t0`: `before` for `t < t0`, `after` from `t0` on.
    Step {
        /// Switch time.
        t0: f64,
        /// Value before `t0`.
        before: f64,
        /// Value from `t0` on.
        after: f64,
    },
    /// Piecewise linear, times strictly increasing.
    Pwl(Vec<(f64, f64)>),
    /// Complex envelope: two components are the real and imaginary parts.
    /// Only valid on the AC channel.
    Complex(Box<Waveform>, Box<Waveform>),
}

/// Whether the source imposes a voltage or a current.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourceForm {
    /// Ideal voltage source: `V(a) - V(b) = z`.
    Voltage,
    /// Ideal current source: the inward current at terminal 0 equals `-z`.
    Current,
}

impl Waveform {
    /// Real-valued interpretation, used by the DC channel and by the two
    /// components of [`Waveform::Complex`].
    pub fn eval_real(&self, t: f64) -> f64 {
        match self {
            Waveform::Const(value) => *value,
            Waveform::Sine { amp, freq, phase } => {
                *amp * (core::f64::consts::TAU * freq * t + phase).sin()
            }
            Waveform::Step { t0, before, after } => {
                if t < *t0 {
                    *before
                } else {
                    *after
                }
            }
            Waveform::Pwl(points) => eval_pwl(points, t),
            // Invalid on the real channel; `check` reports it. Keep evaluation
            // total and deterministic instead of panicking.
            Waveform::Complex(real, _) => real.eval_real(t),
        }
    }

    /// Value on the DC channel.
    #[inline]
    pub fn dc_value(&self, t: f64) -> f64 {
        self.eval_real(t)
    }

    /// Value on the AC channel: a complex envelope at reference phase `phi`.
    ///
    /// For `Sine` this is `amp * exp(j(2*pi*freq*t + phase - phi))`; the other
    /// concatenations give real envelopes.
    pub fn ac_value(&self, t: f64, phi: f64) -> Complex64 {
        match self {
            Waveform::Const(value) => Complex64::new(*value, 0.0),
            Waveform::Sine { amp, freq, phase } => {
                Complex64::from_polar(*amp, core::f64::consts::TAU * freq * t + phase - phi)
            }
            Waveform::Step { t0, before, after } => {
                Complex64::new(if t < *t0 { *before } else { *after }, 0.0)
            }
            Waveform::Pwl(points) => Complex64::new(eval_pwl(points, t), 0.0),
            Waveform::Complex(real, imag) => Complex64::new(real.eval_real(t), imag.eval_real(t)),
        }
    }

    /// Value on `channel`.
    #[inline]
    pub fn value(&self, channel: super::Channel, t: f64, phi: f64) -> Complex64 {
        match channel {
            super::Channel::Dc => Complex64::new(self.dc_value(t), 0.0),
            super::Channel::Ac => self.ac_value(t, phi),
        }
    }

    /// Whether the waveform (recursively) contains a `Complex` node.
    pub fn contains_complex(&self) -> bool {
        match self {
            Waveform::Complex(_, _) => true,
            Waveform::Pwl(_)
            | Waveform::Const(_)
            | Waveform::Step { .. }
            | Waveform::Sine { .. } => false,
        }
    }

    /// Structural validation shared by all elements.
    ///
    /// Returns the first offending code; `check` turns it into a diagnostic
    /// carrying the element handle.
    pub fn validate(&self) -> Result<(), Code> {
        match self {
            Waveform::Const(value) => {
                if value.is_finite() {
                    Ok(())
                } else {
                    Err(Code::ParamNonFinite)
                }
            }
            Waveform::Sine { amp, freq, phase } => {
                if amp.is_finite() && freq.is_finite() && phase.is_finite() {
                    Ok(())
                } else {
                    Err(Code::ParamNonFinite)
                }
            }
            Waveform::Step { t0, before, after } => {
                if t0.is_finite() && before.is_finite() && after.is_finite() {
                    Ok(())
                } else {
                    Err(Code::ParamNonFinite)
                }
            }
            Waveform::Pwl(points) => validate_pwl(points),
            Waveform::Complex(real, imag) => {
                if real.contains_complex() || imag.contains_complex() {
                    return Err(Code::WaveformInvalid);
                }
                real.validate()?;
                imag.validate()
            }
        }
    }

    /// Validates the waveform as a DC-channel waveform.
    pub fn validate_real(&self) -> Result<(), Code> {
        if self.contains_complex() {
            return Err(Code::ComplexWaveformOnDc);
        }
        self.validate()
    }
}

fn validate_pwl(points: &[(f64, f64)]) -> Result<(), Code> {
    if points.is_empty() {
        return Err(Code::WaveformInvalid);
    }
    let mut previous = f64::NEG_INFINITY;
    for &(t, v) in points {
        if !t.is_finite() || !v.is_finite() {
            return Err(Code::ParamNonFinite);
        }
        if t <= previous {
            return Err(Code::PwlNotIncreasing);
        }
        previous = t;
    }
    Ok(())
}

fn eval_pwl(points: &[(f64, f64)], t: f64) -> f64 {
    if points.is_empty() {
        return 0.0;
    }
    let first = points[0];
    if t <= first.0 {
        return first.1;
    }
    let last = points[points.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    // Find the segment [i, i+1) containing `t`.
    let mut lo = 0usize;
    let mut hi = points.len() - 1;
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if points[mid].0 <= t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let (t0, v0) = points[lo];
    let (t1, v1) = points[hi];
    if t1 == t0 {
        v1
    } else {
        v0 + (v1 - v0) * (t - t0) / (t1 - t0)
    }
}

/// Fills the declaration of an independent source.
pub(crate) fn source_fill_spec(spec: &mut ElementSpec) {
    spec.clear();
    spec.name = "source".into();
    spec.terminals.push(TerminalSpec::new("+", 0));
    spec.terminals.push(TerminalSpec::new("-", 0));
    spec.params.push(ParamMeta::real("amplitude", None, None));
    spec.params.push(ParamMeta::real("frequency", None, None));
    spec.params.push(ParamMeta::real("phase", None, None));
}

/// Builds the assembly plan of a source on one channel.
pub(crate) fn source_plan(
    form: SourceForm,
    dc: Option<&Waveform>,
    ac: Option<&Waveform>,
    ctx: &super::spec::PlanCtx<'_>,
    plan: &mut ElementPlan,
) {
    plan.clear();
    plan.rows = 1;
    let has_source = match ctx.channel {
        super::Channel::Dc => dc.is_some(),
        super::Channel::Ac => ac.is_some(),
    };
    match form {
        SourceForm::Voltage => {
            plan.k_terms
                .push(super::spec::PlanTerm::new(0, VarRef::TerminalVoltage(0)));
            plan.k_terms
                .push(super::spec::PlanTerm::new(0, VarRef::TerminalVoltage(1)));
            plan.edges
                .push(super::spec::VoltageEdge::between(0, 1, false, true));
            if has_source {
                plan.rhs.push(
                    SourceColumn::data(0, 1.0).with_complex(ctx.channel == super::Channel::Ac),
                );
            }
        }
        SourceForm::Current => {
            plan.k_terms
                .push(super::spec::PlanTerm::new(0, VarRef::GroupCurrent(0)));
            if has_source {
                plan.rhs.push(
                    SourceColumn::data(0, -1.0).with_complex(ctx.channel == super::Channel::Ac),
                );
            }
        }
    }
}

/// Fills the numeric coefficients of a source plan.
pub(crate) fn source_coefficients(
    form: SourceForm,
    dc: Option<&Waveform>,
    ac: Option<&Waveform>,
    ctx: &super::spec::StampCtx,
    plan: &ElementPlan,
    out: &mut super::spec::Coefficients,
) {
    out.prepare(plan);
    match form {
        SourceForm::Voltage => {
            out.k[0] = Complex64::new(1.0, 0.0);
            out.k[1] = Complex64::new(-1.0, 0.0);
        }
        SourceForm::Current => out.k[0] = Complex64::new(1.0, 0.0),
    }
    let waveform = match ctx.channel {
        super::Channel::Dc => dc,
        super::Channel::Ac => ac,
    };
    if let Some(waveform) = waveform {
        let value = waveform.value(ctx.channel, ctx.t, ctx.phi);
        let coeff = plan.rhs[0].coeff;
        out.e[0] = value.scale(coeff);
    }
}

#[cfg(test)]
mod tests {
    use super::{Code, Complex64, Waveform};
    use crate::model::Channel;

    #[test]
    fn constant_and_step() {
        let w = Waveform::Const(3.0);
        assert_eq!(w.dc_value(1.0), 3.0);
        assert_eq!(w.ac_value(1.0, 0.0), Complex64::new(3.0, 0.0));
        let step = Waveform::Step {
            t0: 2.0,
            before: 1.0,
            after: 5.0,
        };
        assert_eq!(step.dc_value(1.999), 1.0);
        assert_eq!(step.dc_value(2.0), 5.0);
    }

    #[test]
    fn sine_phase_and_reference_angle() {
        let w = Waveform::Sine {
            amp: 2.0,
            freq: 1.0,
            phase: 0.5,
        };
        // tau*f*t + phase - phi; at t = 0, phi = 0 => phase.
        let z = w.ac_value(0.0, 0.0);
        assert!((z.re - 2.0 * 0.5f64.cos()).abs() < 1e-12);
        assert!((z.im - 2.0 * 0.5f64.sin()).abs() < 1e-12);
        // At the reference frequency the envelope is constant.
        let z1 = w.ac_value(0.3, core::f64::consts::TAU * 1.0 * 0.3);
        assert!((z1.re - z.re).abs() < 1e-12);
        assert!((z1.im - z.im).abs() < 1e-12);
        // DC channel is the real sine.
        assert!(
            (w.dc_value(0.25) - 2.0 * (core::f64::consts::FRAC_PI_2 + 0.5).sin()).abs() < 1e-12
        );
    }

    #[test]
    fn pwl_and_validation() {
        let w = Waveform::Pwl(vec![(0.0, 0.0), (1.0, 2.0), (2.0, 0.0)]);
        assert_eq!(w.dc_value(-1.0), 0.0);
        assert_eq!(w.dc_value(0.5), 1.0);
        assert_eq!(w.dc_value(1.5), 1.0);
        assert_eq!(w.dc_value(9.0), 0.0);
        assert_eq!(w.validate(), Ok(()));
        let bad = Waveform::Pwl(vec![(0.0, 0.0), (0.0, 1.0)]);
        assert_eq!(bad.validate(), Err(Code::PwlNotIncreasing));
        let empty = Waveform::Pwl(vec![]);
        assert_eq!(empty.validate(), Err(Code::WaveformInvalid));
        let bad_value = Waveform::Pwl(vec![(0.0, f64::NAN)]);
        assert_eq!(bad_value.validate(), Err(Code::ParamNonFinite));
        // No point-count cap: a long but well-formed table is accepted.
        let long: Vec<(f64, f64)> = (0..20_000).map(|k| (k as f64, k as f64)).collect();
        assert_eq!(Waveform::Pwl(long).validate(), Ok(()));
    }

    #[test]
    fn complex_waveform() {
        let w = Waveform::Complex(
            Box::new(Waveform::Const(1.0)),
            Box::new(Waveform::Pwl(vec![(0.0, 2.0), (1.0, 2.0)])),
        );
        assert_eq!(w.value(Channel::Ac, 0.0, 0.0), Complex64::new(1.0, 2.0));
        assert!(w.contains_complex());
        assert_eq!(w.validate(), Ok(()));
        assert_eq!(w.validate_real(), Err(Code::ComplexWaveformOnDc));
        let nested = Waveform::Complex(Box::new(w.clone()), Box::new(Waveform::Const(0.0)));
        assert_eq!(nested.validate(), Err(Code::WaveformInvalid));
    }
}
