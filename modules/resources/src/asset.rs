//! Directory-backed resource asset registries.
//!
//! A manifest `@dir:<path>` field names an archive directory of model files.
//! Only direct files carrying the asset's accepted extension are accepted:
//! subdirectories, other extensions, empty file stems and duplicate stems are
//! load errors. File stems (the file name without the extension) are the stable
//! keys of the resulting registry, sorted ascending. The same load also returns
//! the raw annotation of every file under the same key; annotations are used by
//! the caller for semantic checks and are then discarded.

use crate::error::PackError;
use crate::loader::{Loader, NodeId};
use crate::registry::{Registry, RegistryBuilder};

/// One resource-layer asset parsed from a model file.
pub trait ResourceAsset: Sized {
    /// File extension accepted for this asset, including the leading dot.
    const EXTENSION: &'static str;

    /// Raw annotation retained for semantic validation by the content layer.
    type Annotation;

    /// Parses one model file whose archive path is `path`, returning its
    /// runtime value together with its raw annotation.
    fn parse_asset(bytes: &[u8], path: &str) -> Result<(Self, Self::Annotation), PackError>;
}

/// One loaded directory field: the runtime registry and the raw annotations of
/// the same files in the same key order.
pub struct DirectoryAssets<T: ResourceAsset> {
    /// Runtime table keyed by file stem.
    pub registry: Registry<T>,
    /// Raw annotation of each file, keyed by the same file stem.
    pub annotations: Vec<(Box<str>, T::Annotation)>,
}

/// Loads one `@dir:` manifest field into a registry keyed by the file names
/// with their last extension removed, preserving each file's raw annotation.
///
/// The manifest field itself must hold a directory path (the `@dir:` form);
/// `@file:` references are not accepted for directory fields. Only direct
/// files with `T::EXTENSION` are read; anything else in the directory is an
/// error. Missing directories are errors.
pub fn load_directory_assets<T: ResourceAsset>(
    loader: &mut Loader,
    node: NodeId,
) -> Result<DirectoryAssets<T>, PackError> {
    let dir = loader.directory_path(node)?;
    let files = loader
        .directory_files(&dir)
        .map_err(|error| error.at(loader.location(node)))?;
    let mut entries: Vec<(Box<str>, Vec<u8>, Box<str>)> = Vec::with_capacity(files.len());
    for (file_name, bytes) in files {
        let path: Box<str> = format!("{dir}/{file_name}").into_boxed_str();
        let Some(stem) = file_name.strip_suffix(T::EXTENSION) else {
            return Err(loader.error(
                node,
                format!(
                    "asset file `{path}` must use the `{}` extension",
                    T::EXTENSION
                ),
            ));
        };
        if stem.is_empty() {
            return Err(loader.error(node, format!("asset file `{path}` has an empty key")));
        }
        entries.push((Box::from(stem), bytes, path));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for pair in entries.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(loader.error(
                node,
                format!("duplicate asset key `{}` in directory `{dir}`", pair[0].0),
            ));
        }
    }
    let mut builder = RegistryBuilder::with_capacity(entries.len());
    let mut annotations = Vec::with_capacity(entries.len());
    for (key, bytes, path) in entries {
        let (value, annotation) = T::parse_asset(&bytes, &path)?;
        builder.add(&key, value);
        annotations.push((key, annotation));
    }
    let registry = builder
        .finish()
        .map_err(|error| loader.error(node, error.to_string()))?;
    Ok(DirectoryAssets {
        registry,
        annotations,
    })
}

/// Loads one `@dir:` manifest field into a registry, discarding annotations.
pub fn load_directory_registry<T: ResourceAsset>(
    loader: &mut Loader,
    node: NodeId,
) -> Result<Registry<T>, PackError> {
    Ok(load_directory_assets::<T>(loader, node)?.registry)
}
