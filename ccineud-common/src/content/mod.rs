//! The first content pack, gated behind the `content` Cargo feature.
//!
//! Only `ccineud-main` enables this feature. Render depends on the same crate
//! with the feature off and therefore compiles without any of this module: the
//! content pack is not part of the render binary and cannot be reached from it.
//!
//! A [`ContentSource`] constructs the complete [`Registries`] when a document
//! needs content: element and line definitions, tile types and their state
//! ranges, terrain presets, single-line symbols and 3D models with external-port
//! and waypoint anchors. The registry is installed into the document's world and
//! is never patched afterwards.
//!
//! Construction contract (the determinism the content hash depends on):
//! * one builder per table, filled in a fixed phase order: localization, tags,
//!   tiles and terrain presets, symbols, models, then definitions that reference
//!   them;
//! * references are resolved by stable key (`Registry::find`), never by
//!   insertion order;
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
mod l10n;
mod lines;
mod maps;
mod models;
mod symbols;
mod tags;
mod tiles;

use std::fmt;

use crate::registry::{
    ContentHash, Registries, Registry, RegistryBuildError, RegistryKey, SCHEMA_VERSION,
};

/// Content assembly failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentError {
    /// A table could not be sealed (duplicate or empty key).
    Build(RegistryBuildError),
    /// A definition references a key that no built table contains.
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

/// A source of content: the seam that keeps the engine independent of the content
/// format.
///
/// The first implementation is a Rust constructor ([`BuiltinContent`]); a data
/// file or an external content pack can implement the same trait later without
/// touching main or render. Whatever the source, the schema version and content
/// hash contract does not change.
pub trait ContentSource {
    /// Registry schema version this source produces.
    fn schema(&self) -> u16 {
        SCHEMA_VERSION
    }

    /// Builds the full registry. Must be deterministic: two calls return the
    /// same tables with the same content hash.
    fn build(&self) -> Result<Registries, ContentError>;
}

/// The first content pack: the definitions that ship with the game.
#[derive(Copy, Clone, Debug, Default)]
pub struct BuiltinContent;

impl BuiltinContent {
    /// The singleton content source.
    pub const fn new() -> BuiltinContent {
        BuiltinContent
    }
}

impl ContentSource for BuiltinContent {
    /// Builds the built-in registry through the phase-ordered assembly below.
    fn build(&self) -> Result<Registries, ContentError> {
        assemble()
    }
}

/// Builds the built-in registry.
///
/// The main-side content provider calls this to obtain the registry for a new
/// document; validating the result is the caller's responsibility. A failure is
/// a content build defect.
pub fn build_builtin() -> Result<Registries, ContentError> {
    assemble()
}

/// Phase-ordered assembly of every table.
///
/// The order is the dependency order documented in the module comment; each
/// builder receives the already sealed tables it references.
fn assemble() -> Result<Registries, ContentError> {
    let l10n = l10n::build()?;
    let tag = tags::build(&l10n)?;
    let tiles = tiles::build(&l10n)?;
    let symbol = symbols::build(&l10n)?;
    let model = models::build(&l10n)?;
    let element_def = elements::build(&l10n, &tag, &symbol, &model)?;
    let line_def = lines::build(&l10n, &tag)?;
    let map_preset = maps::presets(&l10n, &tiles)?;

    let mut regs = Registries {
        schema: SCHEMA_VERSION,
        content_hash: ContentHash::ZERO,
        l10n,
        tag,
        tiles,
        map_preset,
        symbol,
        model,
        element_def,
        line_def,
    };
    regs.content_hash = regs.recompute_hash();
    Ok(regs)
}

/// Looks a stable key up in an already sealed table, turning a miss into
/// [`ContentError::MissingReference`].
///
/// This is the only way one builder may reference another table: it keeps
/// construction independent of insertion order and gives a precise error when a
/// definition was renamed.
pub(crate) fn lookup<T>(table: &Registry<T>, key: &str) -> Result<RegistryKey<T>, ContentError> {
    table
        .find(key)
        .ok_or_else(|| ContentError::MissingReference(Box::from(key)))
}
