//! Evaluation contexts and the preallocated work buffer.
//!
//! The three interface-side evaluations share one read-only context type per
//! visibility level. [`SourceCtx`] cannot see this step's `y`, which makes "the
//! source value may not depend on the current measurement" a type-level fact;
//! [`ResidualCtx`] adds `y` and `y_prev`; [`OutputCtx`] carries no step
//! parameters at all, because output columns are also recomputed outside a step
//! (after an edit, after `reset`) and may only depend on the solution, the
//! interface vectors and the scratch buffer.
//!
//! `self` already holds the element's parameters, so the contexts never contain
//! element data, a network index or a block index. Results are written into
//! [`Work`], which is sized once per element from the declaration, so the
//! evaluation path allocates nothing.
//!
//! The three passes always walk the elements in ascending `Id<Element>` order,
//! which is part of the determinism contract.
//!
//! # Visibility levels
//!
//! ```text
//! SourceCtx   dt, scheme, omega, phi, u, u_prev, work
//! ResidualCtx SourceCtx + y, y_prev
//! OutputCtx   channel, u, u_prev, y, y_prev, x (own slice), work
//! ```
//!
//! `omega` and `phi` are part of the source/residual contexts because the
//! discrete swing equations need $p\Omega - \omega$ and elements express phase
//! relative to the reference frame. Changes of `omega`/`phi` never rebuild
//! anything; an element reads the new values in its next evaluation.

use crate::field::Complex64;
use crate::linalg::Mat;
use crate::scheme::Scheme;

use super::Channel;

/// Shared empty matrix returned when an element has no interface side.
pub(crate) static EMPTY_MAT: Mat = Mat {
    rows: 0,
    cols: 0,
    data: Vec::new(),
};

/// Preallocated scratch of one element.
///
/// It is sized from the element's declaration (real slots) before any
/// evaluation, and reused for every evaluation of that element.
#[derive(Clone, Debug, Default)]
pub struct Work {
    /// Interface source values (`z` slice of this element).
    pub z: Vec<f64>,
    /// `dg/du`.
    pub dgdu: Mat,
    /// Interface residual (`F` slice of this element).
    pub f: Vec<f64>,
    /// `dF/du`.
    pub dfdu: Mat,
    /// `dF/dy`.
    pub dfdy: Mat,
    /// Output column values of this element.
    pub out: Vec<f64>,
}

impl Work {
    /// Empty scratch.
    pub fn new() -> Work {
        Work::default()
    }

    /// Resizes and zeroes every buffer for the given real-slot dimensions.
    ///
    /// * `n_z`: real interface source slots,
    /// * `n_u`: real interface unknown slots,
    /// * `n_y`: real measurement slots,
    /// * `n_out`: real output column slots.
    pub fn prepare(&mut self, n_z: usize, n_u: usize, n_y: usize, n_out: usize) {
        self.z.clear();
        self.z.resize(n_z, 0.0);
        self.f.clear();
        self.f.resize(n_u, 0.0);
        self.out.clear();
        self.out.resize(n_out, 0.0);
        self.dgdu = Mat::zeros(n_z as u32, n_u as u32);
        self.dfdu = Mat::zeros(n_u as u32, n_u as u32);
        self.dfdy = Mat::zeros(n_u as u32, n_y as u32);
    }

    /// Writes a real value into the `z` buffer.
    pub fn set_z(&mut self, index: usize, value: f64) {
        self.z[index] = value;
    }

    /// Writes a complex value into the `z` buffer at `index` (re, im).
    pub fn set_z_complex(&mut self, index: usize, value: Complex64) {
        self.z[index] = value.re;
        self.z[index + 1] = value.im;
    }
}

/// Context of `sources`: no access to this step's measurements.
///
/// A source value may be a function of `u`, `u_prev`, `dt`, the scheme,
/// `omega`, `phi` and the parameters, never of the current `y`. A source that
/// must follow a measurement has to be promoted to an interface unknown with
/// its own residual instead.
#[derive(Debug)]
pub struct SourceCtx<'a> {
    /// Step size.
    pub dt: f64,
    /// Integration scheme.
    pub scheme: Scheme,
    /// Reference angular frequency.
    pub omega: f64,
    /// Reference phase angle at the end of the step.
    pub phi: f64,
    /// Interface unknowns at this iteration.
    pub u: &'a [f64],
    /// Interface unknowns at the end of the previous step.
    pub u_prev: &'a [f64],
    /// Scratch buffer.
    pub work: &'a mut Work,
}

/// Context of `residual`: adds this step's measurements.
#[derive(Debug)]
pub struct ResidualCtx<'a> {
    /// Lower-level context.
    pub source: SourceCtx<'a>,
    /// Measured values at this step.
    pub y: &'a [f64],
    /// Measured values at the previous step.
    pub y_prev: &'a [f64],
}

/// Context of `outputs`: the element's inputs, its `x` slice and `work`.
///
/// Unlike [`SourceCtx`] and [`ResidualCtx`], this context carries no step
/// data: output columns are also recomputed outside a step (after an edit), so
/// they may only depend on the solution, the interface vectors and `work`.
#[derive(Debug)]
pub struct OutputCtx<'a> {
    /// Channel the `x` slice belongs to. On the AC channel every complex
    /// group current and extra unknown is flattened into adjacent re/im slots.
    pub channel: Channel,
    /// Interface unknowns at this step.
    pub u: &'a [f64],
    /// Interface unknowns at the end of the previous step.
    pub u_prev: &'a [f64],
    /// Measured values at this step.
    pub y: &'a [f64],
    /// Measured values at the previous step.
    pub y_prev: &'a [f64],
    /// The element's own `x` slice: group currents then extra unknowns.
    pub x: &'a [f64],
    /// Scratch buffer.
    pub work: &'a mut Work,
}
