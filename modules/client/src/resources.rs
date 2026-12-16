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
use ccineud_resources::error::PackError;
use ccineud_resources::geometry::ModelGeometry;
use ccineud_resources::loader::{Load, Loader, NodeId};
use ccineud_resources::shape::SymbolShape;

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

    /// Localized text of a resource table slot.
    pub fn l10n_text(&self, id: ccineud_resources::registry::RegistryId<L10nKey>) -> Option<&str> {
        self.pack.l10n.get(id).map(L10nKey::as_str)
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

    /// Drawing data addressed by a variant's `drawing` handle.
    pub fn symbol_shape(
        &self,
        id: ccineud_resources::registry::RegistryId<SymbolShape>,
    ) -> Option<&SymbolShape> {
        self.pack.symbol_shape.get(id)
    }

    /// 3D model of the element definition named by its stable key.
    pub fn model(&self, key: &str) -> Option<&Model3DDef> {
        let id = self.pack.model.find(key)?;
        self.pack.model.get(id)
    }

    /// Expanded mesh addressed by a model's `geometry` handle.
    pub fn model_geometry(
        &self,
        id: ccineud_resources::registry::RegistryId<ModelGeometry>,
    ) -> Option<&ModelGeometry> {
        self.pack.model_geometry.get(id)
    }
}

/// The resource pack manifest entry type.
pub struct ResourcePackFile {
    /// Loaded tables.
    pub pack: ResourcePack,
}

const RESOURCE_PACK_FIELDS: [&str; 7] = [
    "format",
    "l10n",
    "element_meta",
    "one_line_model",
    "model",
    "symbol_shape",
    "model_geometry",
];

const RESOURCE_TABLE_FIELDS: [&str; 6] = [
    "l10n",
    "element_meta",
    "one_line_model",
    "model",
    "symbol_shape",
    "model_geometry",
];

fn manifest_field(
    loader: &Loader,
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
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut ResourceContext<'a>,
    ) -> Result<Self, PackError> {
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
        if format != 2 {
            return Err(loader.error(
                format_node,
                format!("unsupported resource pack format {format}; expected 2"),
            ));
        }
        for name in RESOURCE_TABLE_FIELDS {
            let node = manifest_field(loader, node, &fields, name)?;
            if matches!(name, "symbol_shape" | "model_geometry")
                && loader.file_ref_path(node).is_some()
            {
                return Err(loader.error(
                    node,
                    format!(
                        "manifest field `{name}` must be written directly as `@dir:...`, not as a file reference"
                    ),
                ));
            }
        }
        let view = loader.mapping_subset(node, &RESOURCE_TABLE_FIELDS)?;
        let pack = loader.load::<ResourcePack, ResourceContext<'a>>(view, ctx)?;
        Ok(ResourcePackFile { pack })
    }
}

/// Loads the resource pack tables that do not need a behavior interface.
pub fn load_resource_pack_base(bytes: &[u8]) -> Result<ResourcePack, PackError> {
    let context = ResourceContext::new(None);
    let file: ResourcePackFile = ccineud_resources::load(bytes, context)?;
    Ok(file.pack)
}

/// Loads the full resource pack against one behavior pack's element interface.
pub fn load_resource_pack(
    bytes: &[u8],
    behavior: &BehaviorPack,
) -> Result<ResourcePack, PackError> {
    let context = ResourceContext::new(Some(&behavior.element_def));
    let file: ResourcePackFile = ccineud_resources::load(bytes, context)?;
    Ok(file.pack)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use ccineud_common::load::BehaviorContext;
    use ccineud_common::registry::BehaviorPack;
    use ccineud_resources::zip::write_stored;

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
        ccineud_resources::load::<BehaviorContext, BehaviorPack>(&bytes, BehaviorContext::new())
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
        assert!(!base.symbol_shape.is_empty());
        assert!(!base.model_geometry.is_empty());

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
    fn resource_manifest_requires_format_two_and_direct_asset_directories() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        let format_one = b"format: 1\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@file:one-line.yml\"\nmodel: \"@file:models.yml\"\nsymbol_shape: \"@dir:symbols\"\nmodel_geometry: \"@dir:meshes\"\n";
        let bytes = pack_entries(&root, Some(("pack.yml", format_one.to_vec())));
        let error = load_resource_pack_base(&bytes).expect_err("format 1 is rejected");
        assert!(error.message.contains("expected 2"));

        let file_ref = b"format: 2\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@file:one-line.yml\"\nmodel: \"@file:models.yml\"\nsymbol_shape: \"@file:symbols.yml\"\nmodel_geometry: \"@dir:meshes\"\n";
        let bytes = pack_entries(&root, Some(("pack.yml", file_ref.to_vec())));
        let error =
            load_resource_pack_base(&bytes).expect_err("@dir field cannot be a file reference");
        assert!(error.message.contains("directly"));

        let bad_extension = pack_entries(&root, Some(("symbols/bad.png", b"not an svg".to_vec())));
        let error =
            load_resource_pack_base(&bad_extension).expect_err("unknown extension is rejected");
        assert!(error.message.contains(".svg"));

        let nested = pack_entries(&root, Some(("symbols/sub/nested.svg", b"<svg/>".to_vec())));
        let error = load_resource_pack_base(&nested).expect_err("subdirectory is rejected");
        assert!(error.message.contains("subdirectory"));
    }

    #[test]
    fn resource_metadata_missing_l10n_target_fails_at_load() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        let meta = "element.breaker:\n  name: \"@key:l10n.missing.entry\"\n  desc: \"@key:l10n.element.breaker.desc\"\n";
        let bytes = pack_entries(&root, Some(("element-meta.yml", meta.as_bytes().to_vec())));
        let error = load_resource_pack_base(&bytes).expect_err("missing localization target fails");
        assert!(error.message.contains("l10n.missing.entry"));
        assert!(error.message.contains("l10n"));
    }

    #[test]
    fn migrated_builtin_assets_keep_bounds_labels_and_geometry() {
        use ccineud_common::registry::symbol::TextPart;
        use ccineud_resources::shape::DrawInst;
        use ccineud_util::io::{Decode, Encode};
        use ccineud_util::math::Rgba;

        let bytes = resource_archive();
        let behavior = behavior_pack();
        let pack = load_resource_pack(&bytes, &behavior).expect("full pack loads");
        assert_eq!(pack.symbol_shape.len(), 14);
        assert_eq!(pack.model_geometry.len(), 9);

        let breaker = pack
            .one_line_model
            .resolve("element.breaker")
            .expect("symbol");
        let bounds = breaker.variants[0].bounds;
        assert!((bounds.min.x + 1.0).abs() < 1e-5);
        assert!((bounds.min.y + 0.3).abs() < 1e-5);
        assert!((bounds.max.x - 1.0).abs() < 1e-5);
        assert!((bounds.max.y - 0.3).abs() < 1e-5);

        let generator = pack
            .one_line_model
            .resolve("element.generator")
            .expect("generator symbol");
        let variant = &generator.variants[0];
        let shape = pack
            .symbol_shape
            .get(variant.drawing)
            .expect("drawing exists");
        let text = shape
            .draw_insts
            .iter()
            .find_map(|inst| match inst {
                DrawInst::Text { id, text, .. } => Some((id.as_deref(), text.as_ref())),
                _ => None,
            })
            .expect("text instruction");
        assert_eq!(text, (Some("text0"), "G"));
        let (_, label) = variant
            .labels
            .iter()
            .find(|(id, _)| id.as_ref() == "text0")
            .expect("label override");
        match &label.parts[0] {
            TextPart::L10n(id) => {
                assert_eq!(pack.l10n.key_of(*id), Some("l10n.symbol.generator.glyph"));
            }
            other => panic!("unexpected label part {other:?}"),
        }

        let model = pack.model.resolve("element.breaker").expect("model");
        assert!((model.bounds.lower.z).abs() < 1e-5);
        assert!((model.bounds.upper.z - 1.61).abs() < 1e-4);
        let geometry = pack
            .model_geometry
            .get(model.geometry)
            .expect("geometry exists");
        assert_eq!(geometry.triangles.len(), 176);
        assert!(geometry
            .triangles
            .iter()
            .any(|triangle| triangle.color == Rgba::rgb(150, 152, 148)));
        assert!(geometry
            .triangles
            .iter()
            .any(|triangle| triangle.color == Rgba::rgb(113, 114, 111)));

        let workshop = pack
            .model
            .resolve("element.generator.workshop")
            .expect("workshop model");
        assert_eq!(workshop.external_ports.len(), 3);
        assert_eq!(workshop.port_defs.len(), 3);
        assert_eq!(
            workshop
                .port_defs
                .iter()
                .map(|port| (port.position.x, port.position.y, port.position.z))
                .collect::<Vec<_>>(),
            vec![(-0.65, 0.0, 3.0), (0.0, 0.0, 3.0), (0.65, 0.0, 3.0)]
        );
        let workshop_geometry = pack
            .model_geometry
            .get(workshop.geometry)
            .expect("workshop geometry");
        assert!(workshop_geometry.triangles.len() > 10_000);
        let top_vertices: Vec<_> = workshop_geometry
            .triangles
            .iter()
            .flat_map(|triangle| triangle.corners)
            .filter(|corner| corner[2] > 2.999)
            .collect();
        assert!(!top_vertices.is_empty());
        for x in [-0.65, 0.0, 0.65] {
            assert!(top_vertices
                .iter()
                .any(|corner| (corner[0] - x).abs() < 0.06 && corner[1].abs() < 0.06));
        }
        assert!(top_vertices.iter().all(|corner| {
            [-0.65, 0.0, 0.65]
                .iter()
                .any(|x| (corner[0] - x).abs() < 0.06 && corner[1].abs() < 0.06)
        }));

        let workshop_symbol = pack
            .one_line_model
            .resolve("element.generator.workshop")
            .expect("workshop symbol");
        assert_eq!(workshop_symbol.variants.len(), 2);
        for variant in &workshop_symbol.variants {
            assert_eq!(variant.ports.len(), 3);
        }
        assert_eq!(workshop_symbol.port_group, vec![0, 0, 0]);
        assert_eq!(workshop_symbol.port_group_def.len(), 1);
        assert_eq!(workshop_symbol.port_group_def[0].merge_group, 0);
        assert!(pack
            .one_line_model
            .resolve("element.generator.star")
            .is_none());
        assert!(pack.model.resolve("element.generator.star").is_none());

        let encoded = pack.to_bytes().expect("resource pack encodes");
        let decoded = ccineud_common::registry::ResourcePack::from_bytes(&encoded)
            .expect("resource pack decodes");
        assert_eq!(decoded, pack);
    }

    #[test]
    fn resource_manifest_rejects_file_references_for_format() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        let manifest = b"format: \"@file:other.yml\"\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@file:one-line.yml\"\nmodel: \"@file:models.yml\"\nsymbol_shape: \"@dir:symbols\"\nmodel_geometry: \"@dir:meshes\"\n";
        let bytes = pack_entries(&root, Some(("pack.yml", manifest.to_vec())));
        let result = ccineud_resources::load::<_, ResourcePackFile>(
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
