//! Resource-layer archive, YAML and model-file loading for ccineud.
//!
//! This crate owns all resource file format knowledge: the dependency-free
//! YAML core parser and direct-to-[`node::NodeArena`] parser, read-only STORED
//! ZIP reader, the [`archive::NodeTree`] loader that expands `pack.yml` into an
//! immutable node tree with shared file nodes, directory records, reference
//! chains and source-located errors, the legacy `@file:`/`@key:` reference
//! handling, the structured YAML [`loader::Loader`] and deterministic
//! [`registry::Registry`] tables, plus the read-only SVG/XML and GLB/JSON
//! parsers and the resource-layer [`shape::SymbolShape`] /
//! [`geometry::ModelGeometry`] types.
//! The SVG parser returns the complete XML element tree and source-coordinate
//! drawing instructions; it never interprets game metadata.
//!
//! It holds resource-layer data and generic loading machinery only; game
//! logic, expressions, behavior content and world rules belong to
//! `ccineud-common`, which depends on this crate. This crate never depends on
//! `ccineud-common` and performs no filesystem or network I/O.

pub mod archive;
pub mod asset;
pub mod error;
pub mod geometry;
pub mod glb;
pub mod loader;
pub mod node;
pub mod registry;
pub mod shape;
pub mod svg;
pub mod yaml;
mod yaml_legacy;
pub mod zip;

/// Default total uncompressed content budget of one archive.
pub const DEFAULT_TOTAL_SIZE: u64 = 64 * 1024 * 1024;

/// Default uncompressed content budget of one archive member.
pub const DEFAULT_MEMBER_SIZE: u64 = 16 * 1024 * 1024;

/// Loads `pack.yml` from `bytes` through the entry type `T`.
pub fn load<C, T: ccineud_codec::Decode<C>>(
    bytes: &[u8],
    context: C,
) -> Result<T, error::PackError> {
    let limits = zip::Limits {
        max_total_size: DEFAULT_TOTAL_SIZE,
        max_member_size: DEFAULT_MEMBER_SIZE,
    };
    load_with_limits(bytes, context, limits)
}

/// Loads `pack.yml` with explicit archive limits.
pub fn load_with_limits<C, T: ccineud_codec::Decode<C>>(
    bytes: &[u8],
    mut context: C,
    limits: zip::Limits,
) -> Result<T, error::PackError> {
    let mut loader = loader::Loader::new(bytes, limits)?;
    loader.load_pack(&mut context)
}
