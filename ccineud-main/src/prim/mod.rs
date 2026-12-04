//! Primitive definitions, expressions and stack programs.
//!
//! The registry holds the primitive data; this module compiles expressions and
//! evaluates programs. It is deterministic, iterative and allocation-free on
//! the hot path (callers reuse the value stack).

pub mod program;

pub use program::{compile_expr, eval, eval_expr, EvalEnv, Ty, Val};
