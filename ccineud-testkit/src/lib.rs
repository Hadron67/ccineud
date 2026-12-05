//! Integration-test harness for `ccineud-main`.
//!
//! The crate is dev-only and not a dependency of any product crate. It drives
//! the composition root exactly like the real main loop (encoded frames on a
//! virtual clock), keeps a checking protocol peer, and exposes a direct `Sim`
//! path for properties that the protocol cannot show (assembly equivalence,
//! ownership tables).
//!
//! The implementation grows with the milestones: this version contains the
//! fixture, the protocol peer, the harness and the assembly/binding invariants
//! used by `IT-ASM`/`IT-BIND`.
//!
//! ```no_run
//! use ccineud_testkit::{Fixture, Harness, NewFileSpec};
//! let mut harness = Harness::new(Fixture::baseline());
//! harness.boot();
//! let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
//! assert!(harness.session(doc).binding_report().valid);
//! ```

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

pub mod content;
pub mod fixture;
pub mod harness;
pub mod oracle;
pub mod perf;
pub mod peer;
pub mod replay;
pub mod rng;
pub mod scenario;
pub mod sim;
pub mod trace;

pub use content::AlternatingContent;
pub use fixture::{Fixture, FixtureView, RegistryMetaView};
pub use harness::{Harness, NewFileSpec, VirtualClock};
pub use oracle::assert_session_invariants;
pub use perf::Baseline;
pub use peer::{AckView, DocMirror, Peer};
pub use replay::{Expect, ReplayEntry, ReplayError, ReplayFile};
pub use rng::Rng;
pub use scenario::{injection_sources, is_cyclic_ascending, scale_world, Scenario, ScaleWorld};
pub use sim::Sim;
pub use trace::{assert_golden, golden_path, Dir, Ev, MsgKind, Trace};
