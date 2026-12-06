//! SCAFFOLDING ITEM
//!
//! `ccineud-common`: everything `ccineud-main` and `ccineud-render` share.
//!
//! The crate holds five things and nothing else:
//! * [`proto`]: the messages between main and render, their line-format payloads
//!   and their codecs;
//! * [`registry`]: the immutable content tables (element, line and map object
//!   definitions, tags, tiles, symbols, models, metrics, rules, data tables, map
//!   specifications and scene presets) plus the presentation projection render
//!   receives;
//! * [`world`]: the object model (elements, nets, lines, map objects);
//! * [`mapgen`] and [`line_geometry`]: pure, deterministic generation and
//!   geometry;
//! * [`content`]: the built-in content pack, compiled only with the `content`
//!   feature, which only `ccineud-main` enables.
//!
//! Rules that hold everywhere:
//! * no I/O, no wall clock, no threads, no random numbers, no platform APIs;
//!   the crate compiles for wasm unchanged;
//! * only the standard library plus [`ccineud_util`] are used, so there is one
//!   definition of every wire type instead of one per side;
//! * content is descriptive: the engine dispatches on tags, metrics and
//!   expressions, never on a hard-coded element type;
//! * anything that is hashed or serialized is ordered by stable key, never by
//!   hash-map iteration order.

#![forbid(unsafe_code)]

pub mod line_geometry;
pub mod mapgen;
pub mod math;
pub mod proto;
pub mod registry;
pub mod world;

#[cfg(feature = "content")]
pub mod content;
