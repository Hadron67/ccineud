//! Directory-backed resource asset registries.

use crate::error::PackError;
use crate::loader::{Loader, NodeId};
use crate::registry::{Registry, RegistryBuilder};

/// One resource-layer asset parsed from a model file.
pub trait ResourceAsset: Sized {
    /// File extension accepted for this asset, including the leading dot.
    const EXTENSION: &'static str;

    /// Parses one model file whose archive path is `path`.
    fn parse_asset(bytes: &[u8], path: &str) -> Result<Self, PackError>;
}

/// Loads one `@dir:` manifest field into a registry keyed by the file names
/// with their last extension removed. Only direct files with the asset's
/// accepted extension are allowed.
pub fn load_directory_registry<T: ResourceAsset>(
    loader: &mut Loader,
    node: NodeId,
) -> Result<Registry<T>, PackError> {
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
    for (key, bytes, path) in entries {
        let value = T::parse_asset(&bytes, &path)?;
        builder.add(&key, value);
    }
    builder
        .finish()
        .map_err(|error| loader.error(node, error.to_string()))
}
