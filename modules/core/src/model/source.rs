//! Independent sources.
//!
//! A source carries a constant value on the DC channel only. A constant AC
//! envelope would describe a source whose frequency equals the reference
//! frequency; the reference frequency is a gauge choice, so such a source has
//! no physical meaning. Time-varying excitation is expressed by the upper layer
//! editing the element at a step boundary.
//!
//! The two terminals are one connection group with one group current. A voltage
//! source plans $V_+ - V_- = z$ and an ideal edge; the source column is `Data`
//! and is allocated only on the DC channel when `dc` is `Some`. A current source
//! plans $i = -z$, because a positive source value injects into the network at
//! the positive terminal. `None` therefore means a zero right-hand side on the
//! DC channel: a voltage source is a short and a current source an open. On the
//! AC channel neither form allocates a column, so the same row degenerates the
//! same way.

use crate::field::Complex64;
use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};

use super::spec::{ElementPlan, ElementSpec, PlanCtx, SourceColumn, StampCtx, TerminalSpec};
use super::{Channel, Coefficients};

/// Whether an independent source imposes a voltage or a current.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, DeriveEncode, DeriveDecode)]
pub enum SourceForm {
    /// Ideal voltage source: $V(a) - V(b) = z$.
    Voltage,
    /// Ideal current source: the inward current at terminal 0 equals `-z`.
    Current,
}

/// Fills the declaration of an independent source.
pub(super) fn source_fill_spec(spec: &mut ElementSpec) {
    spec.clear();
    spec.name = "source".into();
    spec.terminals.push(TerminalSpec::new("+", 0));
    spec.terminals.push(TerminalSpec::new("-", 0));
}

/// Builds the assembly plan of a source.
pub(super) fn source_plan(
    form: SourceForm,
    dc: Option<f64>,
    ctx: &PlanCtx<'_>,
    plan: &mut ElementPlan,
) {
    plan.clear();
    plan.rows = 1;
    let has_source = ctx.channel == Channel::Dc && dc.is_some();
    match form {
        SourceForm::Voltage => {
            plan.k_terms.push(super::spec::PlanTerm::new(
                0,
                super::spec::VarRef::TerminalVoltage(0),
            ));
            plan.k_terms.push(super::spec::PlanTerm::new(
                0,
                super::spec::VarRef::TerminalVoltage(1),
            ));
            plan.edges
                .push(super::spec::VoltageEdge::between(0, 1, false, true));
            if has_source {
                plan.rhs.push(SourceColumn::data(0, 1.0));
            }
        }
        SourceForm::Current => {
            plan.k_terms.push(super::spec::PlanTerm::new(
                0,
                super::spec::VarRef::GroupCurrent(0),
            ));
            if has_source {
                plan.rhs.push(SourceColumn::data(0, -1.0));
            }
        }
    }
}

/// Fills the numeric coefficients of a source plan.
pub(super) fn source_coefficients(
    form: SourceForm,
    dc: Option<f64>,
    ctx: &StampCtx,
    plan: &ElementPlan,
    out: &mut Coefficients,
) {
    out.prepare(plan);
    match form {
        SourceForm::Voltage => {
            out.k[0] = Complex64::new(1.0, 0.0);
            out.k[1] = Complex64::new(-1.0, 0.0);
        }
        SourceForm::Current => out.k[0] = Complex64::new(1.0, 0.0),
    }
    if ctx.channel == Channel::Dc {
        if let Some(value) = dc {
            let coeff = plan.rhs[0].coeff;
            out.e[0] = Complex64::new(value * coeff, 0.0);
        }
    }
}
