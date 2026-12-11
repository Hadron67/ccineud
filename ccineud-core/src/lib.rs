//! `ccineud-core`: the pure computation core of the ccineud power-grid
//! simulation.
//!
//! The crate is organised in the five layers of `doc/ccineud-core.md`:
//!
//! | layer | module | contents |
//! |:--|:--|:--|
//! | model | [`model`] | editable netlist, elements, parameters |
//! | compile | [`compile`] | islands, blocks, numbering, assembly plans |
//! | solve | [`solve`] | `K`, `C`, `E`, `B`, numeric LU, `H_y` |
//! | run | [`run`] | `x`, `u`, `z`, `phi`, `omega` |
//! | world | [`world`] | editing, layout, run state, diagnostics |
//!
//! Rules that hold everywhere: no I/O, no wall clock, no threads, no random
//! numbers, no panics on user **data**, and bit-identical results for identical
//! edit and advance sequences. Edit-method preconditions (handle occupancy,
//! terminal range, connection state, pending edits, configuration validity) are
//! checked by the caller and asserted by the crate; internal invariants panic
//! instead of being modelled as errors. Element implementations that violate
//! their declaration are validated by the structural check (diagnostics) or
//! reported as `RunError::ContractViolation` at run time. Only failures that
//! need the operation itself (structural check, numeric factorisation, Newton
//! convergence, state matching, decoding) return errors.
//!
//! ## Conventions
//!
//! * Handles ([`Id<Node>`](ccineud_util::id::Id), [`Id<Element>`](ccineud_util::id::Id))
//!   are plain `u32` slot indices without generation counters. The caller owns
//!   their lifetime.
//! * Complex quantities are laid out as adjacent `f64` slots, real part first.
//! * Compilation output is ordered by handle, never by hash order.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]
// Numeric kernels index several arrays in the same loop on purpose; expressing
// them with iterators obscures the algorithm.
#![allow(clippy::needless_range_loop)]
#![allow(clippy::manual_memcpy)]
// `!(x > 0.0)` is the correct test for "not a positive number" (it also catches
// NaN); the negated comparison is intentional.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod codec;
pub mod compile;
pub mod config;
pub mod diag;
pub mod field;
pub mod interface;
pub mod linalg;
pub mod model;
pub mod run;
pub mod scheme;
pub mod solve;
pub mod world;
