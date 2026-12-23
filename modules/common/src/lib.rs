//! `ccineud-common`: the **shared game logic** of ccineud.
//!
//! This crate contains what `ccineud-main` and `ccineud-client` share:
//! expression evaluation, behavior content definitions, world rules and
//! protocol definitions. It does **not** carry resource file format parsing
//! (不承载资源文件格式解析): ZIP/YAML/SVG/XML/GLB/JSON parsing, coordinate and
//! colour file conversions and the resource-layer drawing/mesh data live in
//! `ccineud-resources`, which this crate depends on. Only game metadata and
//! expressions built on top of those resource-layer values are defined here.
//!
//! The crate holds:
//! * [`expression`]: the typed instruction-list expression language content uses
//!   to compute parameters, labels and variant predicates;
//! * [`proto`]: the messages between main and render, their payloads and their
//!   codecs;
//! * [`registry`]: behavior tables (element and line definitions, tags, tile
//!   types with their state ranges, terrain presets) with their deterministic
//!   content hash, and the client-owned resource tables (localization, element
//!   metadata, symbols and 3D models);
//! * [`manifest`]: pack manifest metadata filtering; reads `format`/`name` and
//!   hands the remaining pack record to the pack's handwritten loader;
//! * [`world`]: the object model (elements, nets, lines and waypoints), the
//!   finite terrain regions, the behavior pack and the mirrored simulation run
//!   state owned by each world;
//! * `content`: the built-in behavior pack, compiled only with the `content`
//!   feature, which only `ccineud-main` enables. Resource packs are client-side
//!   and are not built here.
//!
//! Rules that hold everywhere:
//! * no concrete implementation of I/O, wall clock, threads, random numbers or
//!   platform APIs; interface declarations such as the file-system
//!   request/event contract are allowed, with their implementations living in
//!   the platform crates. The crate compiles for wasm unchanged;
//! * only the standard library plus [`ccineud_util`] are used, so there is one
//!   definition of every wire type instead of one per side;
//! * content is descriptive: the engine dispatches on tags and expressions, never
//!   on a hard-coded element type;
//! * anything that is hashed or serialized is ordered by stable key, never by
//!   hash-map iteration order.

#![forbid(unsafe_code)]

pub mod expression;
pub mod fs;
pub mod load;
pub mod manifest;
pub mod math;
pub mod proto;
#[macro_use]
mod record;
pub mod registry;
mod resource_models;
pub mod world;

#[cfg(test)]
pub(crate) mod testing;
