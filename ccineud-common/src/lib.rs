//! SCAFFOLDING ITEM
//!
//! `ccineud-common`: everything `ccineud-main` and `ccineud-render` share.
//!
//! The crate holds:
//! * [`expression`]: the typed instruction-list expression language content uses
//!   to compute parameters, labels, predicates and tile rules;
//! * [`proto`]: the messages between main and render, their payloads and their
//!   codecs;
//! * [`registry`]: the immutable content tables (element and line definitions,
//!   tags, tile types with their state ranges, symbols, 3D models, map
//!   specifications and scene presets) and their deterministic content hash;
//! * [`world`]: the object model (elements, nets, lines and waypoints);
//! * [`mapgen`]: pure, deterministic terrain generation and starting scenes;
//! * `content`: the built-in content pack, compiled only with the `content`
//!   feature, which only `ccineud-main` enables.
//!
//! Rules that hold everywhere:
//! * no I/O, no wall clock, no threads, no random numbers, no platform APIs;
//!   the crate compiles for wasm unchanged;
//! * only the standard library plus [`ccineud_util`] are used, so there is one
//!   definition of every wire type instead of one per side;
//! * content is descriptive: the engine dispatches on tags and expressions, never
//!   on a hard-coded element type;
//! * anything that is hashed or serialized is ordered by stable key, never by
//!   hash-map iteration order.

#![forbid(unsafe_code)]

pub mod expression;
pub mod mapgen;
pub mod math;
pub mod proto;
pub mod registry;
pub mod world;

#[cfg(feature = "content")]
pub mod content;
