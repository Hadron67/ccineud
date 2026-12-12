//! `ccineud-core`: the pure computation core of the ccineud power-grid
//! simulation.
//!
//! The caller hands in a netlist (or builds one through edit calls), advances
//! the circuit step by step and reads the solution back through
//! [`world::Circuit`]. Nothing in this crate knows about the game, the editor
//! or the platform; nothing above it needs to know how the linear system is
//! assembled.
//!
//! # Positioning
//!
//! The core is a pure computation library:
//!
//! * it reads no files, takes no wall clock, starts no threads, uses no random
//!   numbers and touches no platform API; the same code builds as wasm and as
//!   a native static library for batch runs, parameter sweeps and regressions;
//! * the outside world only enters as a netlist plus edit calls, and only
//!   leaves as the solution, the layout and diagnostics;
//! * the result is deterministic: the same netlist plus the same edit and
//!   advance sequence gives a bit-identical trajectory, so replaying a saved
//!   sequence needs no history inside the core;
//! * user **data** never panics the crate. Structural problems become
//!   [`diag::Diagnostics`]; only operational failures (structural check,
//!   numeric factorisation, Newton convergence, state matching, decoding)
//!   return errors. Precondition violations of the API itself — a vacant
//!   handle, a terminal out of range, a terminal already connected, pending
//!   edits, an invalid configuration — are programming errors and panic. The
//!   caller can check all of them through public accessors first.
//!
//! The core provides primitives, not game content. Switches, lines, loads and
//! buildings are built by the upper layer out of the primitive element
//! variants (see [`model`]); the core knows no element catalogue and imposes no
//! capacity limit. A new physical behaviour that the primitives cannot
//! express is added as a new element variant, not as a special case elsewhere.
//!
//! There is no global phase count. The network layer only has nodes, branches
//! and elements; an $n$-phase ideal line is $n$ ideal lines (or one `n`-port
//! element when mutual coupling is involved). A phase count is a parameter of
//! the elements that need one ([`model::Generator`], [`model::Vsc`],
//! [`model::Lcc`]), and those elements expand their own terminals, unknowns
//! and measurements. Single-phase and three-phase elements coexist in one
//! circuit; $n = 3$ has no special status.
//!
//! The hot path allocates nothing: after a warm-up step every working buffer is
//! sized from the compiled product and reused. The scale target is a sparse
//! system of $N \approx 2.5 \times 10^4$ with a step cost dominated by two triangular solves
//! proportional to `nnz`; a numeric factorisation is redone only when the
//! coefficients or the structure change.
//!
//! # Layers
//!
//! The crate is organised in five layers with one-way dependencies. Each layer
//! has its own invalidation trigger, so an edit redoes only the layers it
//! must.
//!
//! | layer | module | contents | changes when |
//! |:--|:--|:--|:--|
//! | model | [`model`] | editable netlist, elements, declarations, plans | every edit |
//! | compile | [`compile`] | islands, clusters, blocks, numbering, patterns, symbolic LU, checks | topology, declaration or plan skeleton changes |
//! | solve | [`solve`] | `K`, `C`, `E`, `B`, numeric LU, `H_y` | `R`, `L`, `C`, `dt`, `omega` or scheme changes |
//! | run | [`run`] | `x`, `u`, `phi`, `omega`, step workspace | every step |
//! | world | [`world`] | editing, layout, run state, diagnostics | every frame |
//!
//! The interface ([`interface`]) cuts across `run` and `solve`: it reads and
//! writes the run state and small numeric blocks, but it never mutates the
//! compiled product. [`field`] and [`linalg`] are the shared foundation;
//! [`config`], [`codec`], [`diag`] and [`scheme`] sit at the crate root because
//! several layers need them.
//!
//! Dependencies point downwards only:
//!
//! ```text
//! model  -> linalg, field, util
//! compile-> model, linalg
//! solve  -> compile, model, linalg, field
//! interface -> solve, model, linalg, field
//! run    -> solve, interface, model
//! world  -> all of the above
//! ```
//!
//! [`world::Circuit`] is the composition root: it owns the netlist, the
//! configuration and the compiled, numeric and run products, and exposes the
//! lifecycle, editing and advancing entry points. It adds no semantics of its
//! own; invalidation and rebuild decisions stay with the layers that own them,
//! and the circuit only calls them according to the accumulated dirty level.
//!
//! # Terminology
//!
//! The architecture uses a small vocabulary that maps one-to-one onto code:
//!
//! | concept | code |
//! |:--|:--|
//! | channel (DC / AC) | [`model::Channel`] = `Dc` \| `Ac` |
//! | island | connected component along `connection_id`; one reference node each |
//! | cluster | islands joined by the same element; the boundary of a block |
//! | block | [`compile::Block`], one `(cluster, channel)` pair |
//! | terminal | [`model::ElementTerminal`] = `(element, terminal index)` |
//! | group current | current unknown attached to a non-return terminal of a connection group |
//! | return terminal | last terminal of a connection group; carries no current unknown |
//! | extra unknown | element-internal `K`-side unknown; not in KCL, one equation each |
//! | interface unknown | element unknown of the Newton system (the `u` vector) |
//! | source column | external value of one equation row; at most one per row |
//! | measurement | [`model::MeasureSpec`], one row or a pair of rows in `y` |
//! | declaration | [`model::ElementSpec`], filled by `fill_element_spec` |
//! | plan | [`model::ElementPlan`], one per channel, positions only |
//! | slots | [`compile::ElementSlots`], per-element ranges into `u`, `z`, `y`, columns |
//! | dirty level | [`world::DirtyLevel`]: `Structure` > `Numeric` > `Rhs` > `None` |
//! | sensitivity | $H_y = K^{-1} B$ restricted to the measurement rows |
//!
//! # Conventions
//!
//! * Handles ([`Id<Node>`](ccineud_util::id::Id),
//!   [`Id<Element>`](ccineud_util::id::Id)) are plain `u32` slot indices
//!   without generation counters. Deleting an object and creating another may
//!   reuse its slot, so an old handle can silently address the new object. The
//!   caller owns handle lifetime: drop handles when deleting, remap after
//!   [`world::Circuit::compact`], and rebuild the handle list from
//!   [`world::ModelInfo`] after loading.
//! * Complex quantities are laid out as adjacent `f64` slots, real part first.
//!   A complex measurement, source column or unknown therefore occupies two
//!   slots and, in $H_y$, a $2\times2$ real block.
//! * Compilation output is ordered by handle, connection group or declaration
//!   order, never by hash order. This is part of the determinism contract.
//! * All work buffers are indexed by compiled (`u32`) slots. A handle must go
//!   through [`compile::Layout`] before it can address a solution array.
//!
//! # Lifecycle
//!
//! A circuit is built, edited, advanced and read in synchronous calls:
//!
//! ```text
//! netlist -> Circuit::new(config) -> load(netlist)      (or edit an empty circuit)
//!         -> [edit calls] -> finish_edits()             (commit + structural check)
//!         -> advance(dt, scheme) * n                    (one step per call)
//!         -> layout() + state_ref() + output_columns()  (read the current step)
//! ```
//!
//! `load` and `finish_edits` are the transaction boundaries; edits are written
//! to the netlist immediately but only become effective at the next
//! `finish_edits`. `advance` never splits a step and never retries: a failed
//! step leaves the last committed state untouched. Configuration is pure data,
//! so `Compiled` is a function of `(netlist, config)` and can be rebuilt at any
//! time.
//!
//! The core deliberately has no switch state, no event table, no absolute time
//! and no snapshot type. Switches are upper-layer topology edits (an ideal
//! contact is a $R = 0$ branch or a node merge; a non-ideal one is a
//! [`model::ElementData::Resistor`]); time and excitation schedules are owned by
//! the caller, which edits the netlist at step boundaries; the current step is
//! read through [`compile::Layout`], [`run::State`] and the declared output
//! columns. Save envelopes, versioning and digests above the `Config` /
//! `Netlist` / `State` codecs belong to the upper layer (see [`codec`]).
//!
//! # Extending the core
//!
//! Game content usually needs no new core variant: the registry of the upper
//! layer compiles element definitions into subgraphs of the built-in
//! primitives (a switch is a resistor, a transformer is a mutual network, a
//! load is a current source). A genuinely new physical behaviour adds one
//! [`model::ElementData`] variant and implements [`model::ElementOp`] on it:
//! fill the declaration, write the per-channel plan, fill the coefficients and
//! — when the element has an interface side — provide sources, residual and
//! output columns. Code outside [`model`] does not change; the compile, solve,
//! interface and run layers only see declarations, plans, `H_y` and real
//! vectors. Host code may also supply an implementation through
//! [`model::ElementData::Dynamic`]; the costs are one virtual call per pass,
//! the loss of exhaustive matching and the need for an upper-layer factory when
//! saving.
//!
//! # Modules
//!
//! * [`model`] — netlist, elements, declarations, plans and evaluation contexts.
//! * [`compile`] — islands, clusters, blocks, numbering, patterns, symbolic LU
//!   and structural checks.
//! * [`linalg`] — dense small matrices, sparse patterns and symbolic/numeric LU.
//! * [`solve`] — coefficient assembly, numeric LU, `H_y` and the right-hand side.
//! * [`interface`] — the small nonlinear Newton system of the devices.
//! * [`run`] — the run state, the integration scheme and the single-step kernel.
//! * [`world`] — the composition root, editing, invalidation and the public API.
//! * [`field`] — the real/complex scalar abstraction of the two channels.
//! * [`config`], [`codec`], [`diag`], [`scheme`] — shared data, byte codecs,
//!   diagnostics and the integration scheme.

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
