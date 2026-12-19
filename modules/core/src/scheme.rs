//! Integration scheme shared by the linear system and the interface residual.
//!
//! It lives at the crate root rather than under `run` so the dependency
//! direction stays one-way: the model layer needs the scheme to fill `K`/`C`
//! coefficients, and `model` is below `run`. `run::scheme` re-exports this
//! type.
//!
//! The scheme is fixed for one `advance` call. The core never switches schemes
//! on its own and never reduces a step; a caller that needs an implicit window
//! passes the scheme for that step. Both element coefficients and interface
//! residuals use the same `alpha`/`beta`, so a scheme change alters values
//! only, never the numbering or the plan.

use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
/// Time integration scheme.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default, DeriveEncode, DeriveDecode)]
#[repr(u8)]
pub enum Scheme {
    /// Trapezoidal rule: second order, but rings on stiff modes.
    #[default]
    Trapezoidal = 0,
    /// Implicit Euler: first order, strongly damped.
    ImplicitEuler = 1,
}

impl Scheme {
    /// Weight of the new time level in the theta-method form.
    ///
    /// $\alpha = 1/2$ for the trapezoidal rule, $1$ for implicit Euler. Every
    /// discretisation in the core is written so that only the coefficients
    /// change with the scheme, never the position of a matrix entry.
    #[inline]
    pub const fn alpha(self) -> f64 {
        match self {
            Scheme::Trapezoidal => 0.5,
            Scheme::ImplicitEuler => 1.0,
        }
    }

    /// Weight of the previous time level (`1 - alpha`).
    #[inline]
    pub const fn beta(self) -> f64 {
        match self {
            Scheme::Trapezoidal => 0.5,
            Scheme::ImplicitEuler => 0.0,
        }
    }
}
