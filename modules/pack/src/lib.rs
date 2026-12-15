//! Shared loading machinery for ccineud content packs.
//!
//! This crate knows nothing about elements, expressions or game content. It
//! reads a ZIP archive, parses its YAML documents into one node arena, resolves
//! `@file:` references and offers the generic [`loader::Load`] trait and
//! [`registry::Registry`] table type.

pub mod error;
pub mod loader;
pub mod registry;
pub mod yaml;
pub mod zip;

/// Default total uncompressed content budget of one archive.
pub const DEFAULT_TOTAL_SIZE: u64 = 64 * 1024 * 1024;

/// Default uncompressed content budget of one archive member.
pub const DEFAULT_MEMBER_SIZE: u64 = 16 * 1024 * 1024;

/// Loads `pack.yml` from `bytes` through the entry type `T`.
pub fn load<C, T: loader::Load<C>>(bytes: &[u8], context: C) -> Result<T, error::PackError> {
    let limits = zip::Limits {
        max_total_size: DEFAULT_TOTAL_SIZE,
        max_member_size: DEFAULT_MEMBER_SIZE,
    };
    load_with_limits(bytes, context, limits)
}

/// Loads `pack.yml` with explicit archive limits.
pub fn load_with_limits<C, T: loader::Load<C>>(
    bytes: &[u8],
    context: C,
    limits: zip::Limits,
) -> Result<T, error::PackError> {
    let mut loader = loader::Loader::new(bytes, context, limits)?;
    loader.load_pack()
}
