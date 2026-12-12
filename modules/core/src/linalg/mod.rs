//! Linear algebra: dense small matrices, sparse patterns, symbolic and numeric
//! LU.
//!
//! `dense` owns [`Mat`] and its views; the sparse modules own the pattern /
//! numeric split that the compilation layer relies on. `columns` owns the flat
//! per-step tables both LU stages share.
//!
//! The symbolic stage is pattern-only: it chooses a static pivot pairing and an
//! elimination order, and records the fill pattern. That is why one symbolic
//! factorisation per cluster serves both channels and survives every numeric
//! rebuild (`R`, `L`, `C`, `dt`, scheme, `omega`). The numeric stage eliminates
//! on that fixed pattern without row interchange; a vanishing numeric pivot is
//! an error, never a NaN.
//!
//! Small dense matrices serve the element parameter matrices, the mutual-network
//! static analysis, the interface Jacobians and `H_y`. The sparse structures are
//! not shared into the interface or output layers.

mod columns;
pub mod dense;
pub mod numeric;
pub mod sparse;
pub mod symbolic;

pub use dense::{ArrayView, DenseError, DenseLu, Mat, MatView};
pub use numeric::{FactorError, SparseLu};
pub use sparse::{Pattern, SparseMatrix};
pub use symbolic::{LocalBlock, SymbolicError, SymbolicLu};
