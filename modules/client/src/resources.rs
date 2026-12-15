//! The client-owned resource pack and its loader.
//!
//! The resource pack is not part of the world and never reaches main. It is
//! loaded from the archive the host supplies, either without a behavior
//! interface (the tables that do not depend on behavior) or for one behavior
//! pack's element interface (which also compiles the single-line symbol
//! predicates). It is replaced as a whole when the host reloads resources.

use ccineud_common::load::ResourceContext;
use ccineud_common::registry::element::ElementMeta;
use ccineud_common::registry::model::Model3DDef;
use ccineud_common::registry::symbol::OneLineModelDef;
use ccineud_common::registry::{BehaviorPack, L10nKey, RegistryKey, ResourcePack};
use ccineud_pack::error::PackError;
use ccineud_pack::loader::{Load, Loader, NodeId};
use ccineud_pack::registry::Registry;

/// The current resource pack.
pub struct Resources {
    pack: ResourcePack,
    generation: u64,
}

impl Resources {
    /// Wraps a resource pack.
    pub fn new(pack: ResourcePack) -> Resources {
        Resources {
            pack,
            generation: 0,
        }
    }

    /// Replaces the whole pack; no incremental update is attempted.
    pub fn replace(&mut self, pack: ResourcePack) {
        self.pack = pack;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Generation counter incremented on every whole-pack replacement.
    ///
    /// Derived clients compare it with the generation of their last refresh to
    /// decide that their cached geometry must be rebuilt.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The whole pack, for geometry resolution that walks the tables directly
    /// (for example `ccineud_common::world::geometry::line_route`).
    pub fn pack(&self) -> &ResourcePack {
        &self.pack
    }

    /// Localized text of `key`.
    pub fn text(&self, key: &RegistryKey<L10nKey>) -> Option<&str> {
        self.pack.l10n.resolve(key).map(L10nKey::as_str)
    }

    /// Display metadata of the element definition named by its stable key.
    pub fn element_meta(&self, key: &str) -> Option<&ElementMeta> {
        let id = self.pack.element_meta.find(key)?;
        self.pack.element_meta.get(id)
    }

    /// Single-line model of the element definition named by its stable key.
    pub fn one_line_model(&self, key: &str) -> Option<&OneLineModelDef> {
        let id = self.pack.one_line_model.find(key)?;
        self.pack.one_line_model.get(id)
    }

    /// 3D model of the element definition named by its stable key.
    pub fn model(&self, key: &str) -> Option<&Model3DDef> {
        let id = self.pack.model.find(key)?;
        self.pack.model.get(id)
    }
}

/// The resource pack manifest entry type.
pub struct ResourcePackFile {
    /// Loaded tables.
    pub pack: ResourcePack,
}

const RESOURCE_PACK_FIELDS: [&str; 5] =
    ["format", "l10n", "element_meta", "one_line_model", "model"];

const RESOURCE_TABLE_FIELDS: [&str; 4] = ["l10n", "element_meta", "one_line_model", "model"];

fn manifest_field(
    loader: &Loader<ResourceContext<'_>>,
    node: NodeId,
    fields: &[(Box<str>, NodeId)],
    name: &str,
) -> Result<NodeId, PackError> {
    fields
        .iter()
        .find(|(key, _)| key.as_ref() == name)
        .map(|(_, value)| *value)
        .ok_or_else(|| loader.error(node, format!("missing field `{name}`")))
}

impl<'a> Load<ResourceContext<'a>> for ResourcePackFile {
    fn load(node: NodeId, loader: &mut Loader<ResourceContext<'a>>) -> Result<Self, PackError> {
        let fields = loader.mapping(node)?;
        for (key, value) in &fields {
            if !RESOURCE_PACK_FIELDS.contains(&key.as_ref()) {
                return Err(loader.error(*value, format!("unknown manifest field `{key}`")));
            }
        }
        let format_node = manifest_field(loader, node, &fields, "format")?;
        if loader.file_ref_path(format_node).is_some() {
            return Err(loader.error(
                format_node,
                "manifest field `format` must be written directly, not as a file reference",
            ));
        }
        let format = loader.u32(format_node)?;
        if format != 1 {
            return Err(loader.error(
                format_node,
                format!("unsupported resource pack format {format}; expected 1"),
            ));
        }
        for name in RESOURCE_TABLE_FIELDS {
            let _ = manifest_field(loader, node, &fields, name)?;
        }
        let pack = if loader.context().has_interface() {
            let view = loader.mapping_subset(node, &RESOURCE_TABLE_FIELDS)?;
            loader.load::<ResourcePack>(view)?
        } else {
            let l10n =
                loader.load::<Registry<L10nKey>>(manifest_field(loader, node, &fields, "l10n")?)?;
            let element_meta = loader.load::<Registry<ElementMeta>>(manifest_field(
                loader,
                node,
                &fields,
                "element_meta",
            )?)?;
            let model = loader
                .load::<Registry<Model3DDef>>(manifest_field(loader, node, &fields, "model")?)?;
            ResourcePack {
                l10n,
                element_meta,
                one_line_model: Registry::default(),
                model,
            }
        };
        Ok(ResourcePackFile { pack })
    }
}

/// Loads the resource pack tables that do not need a behavior interface.
pub fn load_resource_pack_base(bytes: &[u8]) -> Result<ResourcePack, PackError> {
    let context = ResourceContext::new(None);
    let file: ResourcePackFile = ccineud_pack::load(bytes, context)?;
    Ok(file.pack)
}

/// Loads the full resource pack against one behavior pack's element interface.
pub fn load_resource_pack(
    bytes: &[u8],
    behavior: &BehaviorPack,
) -> Result<ResourcePack, PackError> {
    let context = ResourceContext::new(Some(&behavior.element_def));
    let file: ResourcePackFile = ccineud_pack::load(bytes, context)?;
    Ok(file.pack)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use ccineud_common::load::BehaviorContext;
    use ccineud_common::registry::BehaviorPack;
    use ccineud_pack::zip::write_stored;

    use super::{load_resource_pack, load_resource_pack_base, ResourcePackFile};
    use crate::resources::Resources;

    fn pack_entries(root: &Path, extra: Option<(&str, Vec<u8>)>) -> Box<[u8]> {
        fn collect(root: &Path, current: &Path, entries: &mut Vec<(String, Vec<u8>)>) {
            let mut children: Vec<PathBuf> = fs::read_dir(root.join(current))
                .expect("content directory is readable")
                .map(|entry| entry.expect("directory entry").path())
                .collect();
            children.sort();
            for path in children {
                let relative = path
                    .strip_prefix(root)
                    .expect("entry lies under root")
                    .to_string_lossy()
                    .replace('\\', "/");
                if path.is_dir() {
                    collect(root, Path::new(&relative), entries);
                } else {
                    entries.push((relative, fs::read(&path).expect("content file")));
                }
            }
        }
        let mut entries = Vec::new();
        collect(root, Path::new(""), &mut entries);
        if let Some((name, data)) = extra {
            entries.retain(|(key, _)| key != name);
            entries.push((name.to_owned(), data));
        }
        let borrowed: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(name, data)| (name.as_str(), data.as_slice()))
            .collect();
        write_stored(&borrowed).expect("archive").into_boxed_slice()
    }

    fn behavior_pack() -> BehaviorPack {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/behavior");
        let manifest = b"tag: \"@file:tags.yml\"\ntiles: \"@file:tiles.yml\"\nmap_preset: \"@file:presets.yml\"\nelement_def: \"@file:elements.yml\"\nline_def: \"@file:lines.yml\"\n";
        let bytes = pack_entries(&root, Some(("pack.yml", manifest.to_vec())));
        ccineud_pack::load::<BehaviorContext, BehaviorPack>(&bytes, BehaviorContext::new())
            .expect("behavior pack loads")
    }

    fn resource_archive() -> Box<[u8]> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        pack_entries(&root, None)
    }

    #[test]
    fn resource_tables_load_with_and_without_an_interface() {
        let bytes = resource_archive();
        let base = load_resource_pack_base(&bytes).expect("base resource pack loads");
        assert!(base.one_line_model.is_empty());
        assert!(!base.l10n.is_empty());
        assert!(!base.element_meta.is_empty());
        assert!(!base.model.is_empty());

        let behavior = behavior_pack();
        let full = load_resource_pack(&bytes, &behavior).expect("full resource pack loads");
        assert!(!full.one_line_model.is_empty());
        for key in behavior.element_def.keys() {
            assert!(full.element_meta.find(key).is_some(), "meta for {key}");
            assert!(full.one_line_model.find(key).is_some(), "symbol for {key}");
            assert!(full.model.find(key).is_some(), "model for {key}");
        }
        let mut resources = Resources::new(base);
        let generation = resources.generation();
        resources.replace(full);
        assert_eq!(resources.generation(), generation + 1);
    }

    #[test]
    fn resource_manifest_rejects_file_references_for_format() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        let manifest = b"format: \"@file:other.yml\"\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@file:one-line.yml\"\nmodel: \"@file:models.yml\"\n";
        let bytes = pack_entries(&root, Some(("pack.yml", manifest.to_vec())));
        let result = ccineud_pack::load::<_, ResourcePackFile>(
            &bytes,
            ccineud_common::load::ResourceContext::new(None),
        );
        let error = match result {
            Ok(_) => panic!("format cannot be a reference"),
            Err(error) => error,
        };
        assert!(error.message.contains("written directly"));
    }
}
