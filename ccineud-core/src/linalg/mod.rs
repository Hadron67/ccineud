//! Linear algebra: dense small matrices, sparse patterns, symbolic and numeric
//! LU.
//!
//! `dense` owns [`Mat`] and its views; the sparse modules own the pattern /
//! numeric split that the compilation layer relies on. `columns` owns the flat
//! per-step tables both LU stages share.

mod columns;
pub mod dense;
pub mod numeric;
pub mod sparse;
pub mod symbolic;

pub use dense::{ArrayView, ArrayViewMut, DenseError, DenseLu, Mat, MatView, MatViewMut};
pub use numeric::{FactorError, SparseLu};
pub use sparse::{Pattern, SparseMatrix};
pub use symbolic::{LocalBlock, SymbolicError, SymbolicLu};
