//! The first behavior pack, gated behind the `content` Cargo feature.
//!
//! Only `ccineud-main` enables this feature. Render depends on the same crate
//! with the feature off and therefore compiles without any of this module: the
//! behavior pack is not part of the render binary and cannot be reached from it.
//!
//! A [`ContentSource`] constructs the complete [`BehaviorPack`] when a document
//! needs content: element and line definitions, tile types and their state
//! ranges, and terrain presets. The pack is installed into the document's world
//! and is never patched afterwards.
//!
//! Resource data (localization strings, element metadata, single-line symbols and
//! 3D models) belongs to the client's global resource pack and is not built here.
//! Behavior definitions that still reference localization entries use stable
//! [`crate::registry::RegistryKey`] strings; the server does not resolve them.
//!
//! Construction contract (the determinism the content hash depends on):
//! * one builder per behavior table, filled in a fixed phase order: tags, tiles,
//!   terrain presets, then definitions that reference them;
//! * references within the pack are resolved by stable key (`Registry::find`),
//!   never by insertion order;
//! * every table is sealed by [`crate::registry::RegistryBuilder`] or
//!   [`crate::registry::tile::TileRegistryBuilder`], which sort by stable key;
//! * the hash is computed last, from the sealed tables.
//!
//! The module is a scaffold: the builder shapes are fixed and a small
//! structural skeleton is present. The full first-version device list, real
//! electrical parameters and art are tracked in `doc/todo.md`.

#![allow(dead_code)]
#![allow(unused_mut)]
#![allow(unused_variables)]

mod elements;
mod lines;
mod maps;
mod tags;
mod tiles;

use std::fmt;

use crate::registry::{BehaviorPack, ContentHash, RegistryBuildError, SCHEMA_VERSION};

/// Content assembly failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentError {
    /// A table could not be sealed (duplicate or empty key).
    Build(RegistryBuildError),
    /// A behavior definition references a key that no built table contains.
    MissingReference(Box<str>),
    /// A definition is internally inconsistent (wrong bounds, empty variants,
    /// mismatched port counts).
    Invalid(Box<str>),
}

impl From<RegistryBuildError> for ContentError {
    /// Wraps a table construction failure.
    fn from(error: RegistryBuildError) -> ContentError {
        ContentError::Build(error)
    }
}

impl fmt::Display for ContentError {
    /// Human-readable description for startup diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ContentError::Build(error) => write!(f, "table construction failed: {error}"),
            ContentError::MissingReference(key) => write!(f, "missing reference `{key}`"),
            ContentError::Invalid(reason) => write!(f, "invalid content: {reason}"),
        }
    }
}

/// A source of behavior content: the seam that keeps the engine independent of
/// the content format.
///
/// The first implementation is a Rust constructor ([`BuiltinContent`]); a data
/// file or an external behavior pack can implement the same trait later without
/// touching main or render. Whatever the source, the schema version and content
/// hash contract does not change. A resource pack is client-owned and is not
/// produced by this trait.
pub trait ContentSource {
    /// Behavior-pack schema version this source produces.
    fn schema(&self) -> u16 {
        SCHEMA_VERSION
    }

    /// Builds the full behavior pack. Must be deterministic: two calls return
    /// the same tables with the same content hash.
    fn build(&self) -> Result<BehaviorPack, ContentError>;
}

/// The first behavior pack: the definitions that ship with the game.
#[derive(Copy, Clone, Debug, Default)]
pub struct BuiltinContent;

impl BuiltinContent {
    /// The singleton content source.
    pub const fn new() -> BuiltinContent {
        BuiltinContent
    }
}

impl ContentSource for BuiltinContent {
    /// Builds the built-in behavior pack through the phase-ordered assembly
    /// below.
    fn build(&self) -> Result<BehaviorPack, ContentError> {
        assemble()
    }
}

/// Builds the built-in behavior pack.
///
/// The main-side content provider calls this to obtain the pack for a new
/// document; validating the result is the caller's responsibility. A failure is
/// a content build defect.
pub fn build_builtin() -> Result<BehaviorPack, ContentError> {
    assemble()
}

/// Phase-ordered assembly of every behavior table.
///
/// The order is the dependency order documented in the module comment; each
/// builder receives the already sealed tables it references. Resource data is
/// not assembled here.
fn assemble() -> Result<BehaviorPack, ContentError> {
    let tag = tags::build()?;
    let tiles = tiles::build()?;
    let map_preset = maps::presets(&tiles)?;
    let element_def = elements::build(&tag)?;
    let line_def = lines::build(&tag)?;

    let mut pack = BehaviorPack {
        schema: SCHEMA_VERSION,
        content_hash: ContentHash::ZERO,
        tag,
        tiles,
        map_preset,
        element_def,
        line_def,
    };
    pack.content_hash = pack.recompute_hash();
    Ok(pack)
}
