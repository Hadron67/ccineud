//! The client-owned resource pack and its loader.
//!
//! The resource pack is not part of the world and never reaches main. It is
//! loaded in a single mode from the format-3 archive the host supplies; loading
//! is independent of any behavior pack and produces the complete resource pack.
//! Replacing the archive replaces the whole pack and increments its generation.

use ccineud_common::load::{decode_resource_pack, ResourceContext};
use ccineud_common::registry::element::ElementMeta;
use ccineud_common::registry::model::{Model3DDef, ModelGeometrySlot};
use ccineud_common::registry::symbol::{OneLineModelDef, SymbolShapeEntry};
use ccineud_common::registry::{L10nKey, RegistryKey, ResourcePack};
use ccineud_resources::error::PackError;
use ccineud_resources::geometry::ModelGeometry;
use ccineud_resources::loader::{Loader, NodeId};
use ccineud_resources::registry::RegistryId;
use ccineud_resources::shape::SymbolShape;
use ccineud_resources::zip::Limits;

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
    /// decide that their cached bindings and geometry must be rebuilt.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The whole pack, for geometry resolution that walks the tables directly.
    pub fn pack(&self) -> &ResourcePack {
        &self.pack
    }

    /// Localized text of `key`.
    pub fn text(&self, key: &RegistryKey<L10nKey>) -> Option<&str> {
        self.pack.l10n.resolve(key).map(L10nKey::as_str)
    }

    /// Localized text of a resource table slot.
    pub fn l10n_text(&self, id: RegistryId<L10nKey>) -> Option<&str> {
        self.pack.l10n.get(id).map(L10nKey::as_str)
    }

    /// Display metadata of the element definition named by its stable key.
    pub fn element_meta(&self, key: &str) -> Option<&ElementMeta> {
        let id = self.pack.element_meta.find(key)?;
        self.pack.element_meta.get(id)
    }

    /// Single-line model addressed by its model key (the SVG file stem).
    pub fn one_line_model(&self, key: &str) -> Option<&OneLineModelDef> {
        self.pack.one_line_model.resolve(key)
    }

    /// Single-line model addressed by its table slot.
    pub fn one_line_model_at(&self, id: RegistryId<OneLineModelDef>) -> Option<&OneLineModelDef> {
        self.pack.one_line_model.get(id)
    }

    /// Drawing data addressed by a model's `drawing` handle.
    pub fn symbol_shape(&self, id: RegistryId<SymbolShapeEntry>) -> Option<&SymbolShape> {
        self.pack.symbol_shape.get(id).map(|entry| &entry.0)
    }

    /// 3D model addressed by its model key (the GLB file stem).
    pub fn model(&self, key: &str) -> Option<&Model3DDef> {
        self.pack.model.resolve(key)
    }

    /// 3D model addressed by its table slot.
    pub fn model_at(&self, id: RegistryId<Model3DDef>) -> Option<&Model3DDef> {
        self.pack.model.get(id)
    }

    /// Expanded mesh addressed by a model's `geometry` handle.
    pub fn model_geometry(&self, id: RegistryId<ModelGeometrySlot>) -> Option<&ModelGeometry> {
        self.pack.model_geometry.get(RegistryId::new(id.index()))
    }
}

/// The resource pack manifest entry type.
///
/// `pack.yml` is the authoritative manifest format specification. It is a YAML
/// mapping with exactly these fields:
///
/// * `format`: written directly as the integer `3`; any other value is an
///   error and older formats are not accepted;
/// * `l10n`: `@file:` reference to the localization table;
/// * `element_meta`: `@file:` reference to the element metadata table;
/// * `symbol_shape`: written directly as `@dir:<path>` naming the directory of
///   `.svg` single-line model files;
/// * `model_geometry`: written directly as `@dir:<path>` naming the directory
///   of `.glb` 3D model files.
///
/// Unknown or missing fields, file references for `format`, `@file:`
/// references for the two directory fields, and directory entries other than
/// direct files with the expected extension are errors. Model metadata tables
/// no longer exist in the manifest; both model tables are assembled from the
/// files' own annotations while loading.
pub struct ResourcePackFile {
    /// Loaded tables.
    pub pack: ResourcePack,
}

const RESOURCE_PACK_FIELDS: [&str; 5] = [
    "format",
    "l10n",
    "element_meta",
    "symbol_shape",
    "model_geometry",
];

const RESOURCE_TABLE_FIELDS: [&str; 4] = ["l10n", "element_meta", "symbol_shape", "model_geometry"];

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

/// Loads a resource pack manifest node, enforcing the manifest field rules
/// before handing the table fields to the resource loader.
pub fn load_resource_pack_file(
    loader: &mut Loader,
    node: NodeId,
    ctx: &mut ResourceContext,
) -> Result<ResourcePackFile, PackError> {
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
    if format != 3 {
        return Err(loader.error(
            format_node,
            format!("unsupported resource pack format {format}; expected 3"),
        ));
    }
    for name in RESOURCE_TABLE_FIELDS {
        let node = manifest_field(loader, node, &fields, name)?;
        if matches!(name, "symbol_shape" | "model_geometry") && loader.file_ref_path(node).is_some()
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
    let pack = decode_resource_pack(loader, view, ctx)?;
    Ok(ResourcePackFile { pack })
}

/// Loads the complete resource pack from an archive.
pub fn load_resource_pack(bytes: &[u8]) -> Result<ResourcePack, PackError> {
    let mut loader = Loader::new(
        bytes,
        Limits {
            max_total_size: ccineud_resources::DEFAULT_TOTAL_SIZE,
            max_member_size: ccineud_resources::DEFAULT_MEMBER_SIZE,
        },
    )?;
    let node = loader.pack_root()?;
    let mut context = ResourceContext::new();
    let file = load_resource_pack_file(&mut loader, node, &mut context)?;
    Ok(file.pack)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use ccineud_common::load::{decode_behavior_pack, BehaviorContext};
    use ccineud_common::registry::BehaviorPack;
    use ccineud_resources::zip::write_stored;

    use ccineud_common::load::ResourceContext;
    use ccineud_resources::loader::Loader;
    use ccineud_resources::zip::Limits;

    use super::{load_resource_pack, load_resource_pack_file};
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
        let mut loader = Loader::new(
            &bytes,
            Limits {
                max_total_size: ccineud_resources::DEFAULT_TOTAL_SIZE,
                max_member_size: ccineud_resources::DEFAULT_MEMBER_SIZE,
            },
        )
        .expect("behavior archive is valid");
        let node = loader.pack_root().expect("manifest exists");
        let mut context = BehaviorContext::new();
        decode_behavior_pack(&mut loader, node, &mut context).expect("behavior pack loads")
    }

    fn resource_archive() -> Box<[u8]> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        pack_entries(&root, None)
    }

    #[test]
    fn resource_tables_load_without_a_behavior_pack() {
        let bytes = resource_archive();
        let pack = load_resource_pack(&bytes).expect("resource pack loads");
        assert!(!pack.l10n.is_empty());
        assert!(!pack.element_meta.is_empty());
        assert!(!pack.one_line_model.is_empty());
        assert!(!pack.model.is_empty());
        assert!(!pack.symbol_shape.is_empty());
        assert!(!pack.model_geometry.is_empty());
        let behavior = behavior_pack();
        for key in behavior.element_def.keys() {
            assert!(pack.element_meta.find(key).is_some(), "meta for {key}");
        }
        for (meta_id, meta) in pack.element_meta.iter() {
            let key = pack.element_meta.key_of(meta_id).expect("meta key");
            if let Some(model_key) = &meta.one_line_model {
                assert!(pack.one_line_model.find(model_key.as_str()).is_some());
            }
            if let Some(model_key) = &meta.model {
                assert!(pack.model.find(model_key.as_str()).is_some());
            }
            let _ = key;
        }
        let mut resources = Resources::new(pack.clone());
        let generation = resources.generation();
        resources.replace(pack);
        assert_ne!(resources.generation(), generation);
    }

    #[test]
    fn resource_manifest_requires_format_three_and_direct_asset_directories() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        let format_two = b"format: 2\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\nsymbol_shape: \"@dir:symbols\"\nmodel_geometry: \"@dir:meshes\"\n";
        let bytes = pack_entries(&root, Some(("pack.yml", format_two.to_vec())));
        let error = load_resource_pack(&bytes).expect_err("format 2 is rejected");
        assert!(error.message.contains("expected 3"));

        let removed_field = b"format: 3\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@file:one-line.yml\"\nsymbol_shape: \"@dir:symbols\"\nmodel_geometry: \"@dir:meshes\"\n";
        let bytes = pack_entries(&root, Some(("pack.yml", removed_field.to_vec())));
        let error = load_resource_pack(&bytes).expect_err("removed manifest field is rejected");
        assert!(error.message.contains("unknown manifest field"));

        let file_ref = b"format: 3\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\nsymbol_shape: \"@file:symbols.yml\"\nmodel_geometry: \"@dir:meshes\"\n";
        let bytes = pack_entries(&root, Some(("pack.yml", file_ref.to_vec())));
        let error = load_resource_pack(&bytes).expect_err("@dir field cannot be a file reference");
        assert!(error.message.contains("directly"));

        let bad_extension = pack_entries(&root, Some(("symbols/bad.png", b"not an svg".to_vec())));
        let error = load_resource_pack(&bad_extension).expect_err("unknown extension is rejected");
        assert!(error.message.contains(".svg"));

        let nested = pack_entries(&root, Some(("symbols/sub/nested.svg", b"<svg/>".to_vec())));
        let error = load_resource_pack(&nested).expect_err("subdirectory is rejected");
        assert!(error.message.contains("subdirectory"));
    }

    #[test]
    fn resource_metadata_missing_l10n_target_fails_at_load() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        let meta = "element.breaker:\n  name: \"@key:l10n.missing.entry\"\n  desc: \"@key:l10n.element.breaker.desc\"\n";
        let bytes = pack_entries(&root, Some(("element-meta.yml", meta.as_bytes().to_vec())));
        let error = load_resource_pack(&bytes).expect_err("missing localization target fails");
        assert!(error.message.contains("l10n.missing.entry"));
        assert!(error.message.contains("l10n"));
    }

    #[test]
    fn migrated_builtin_assets_keep_bounds_labels_and_geometry() {
        use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
        use ccineud_common::registry::symbol::TextPart;
        use ccineud_resources::shape::DrawInst;
        use ccineud_util::math::Rgba;

        let bytes = resource_archive();
        let pack = load_resource_pack(&bytes).expect("pack loads");
        assert_eq!(pack.symbol_shape.len(), 9);
        assert_eq!(pack.model_geometry.len(), 9);

        let breaker = pack
            .one_line_model
            .resolve("element.breaker")
            .expect("symbol");
        let bounds = breaker.bounds;
        assert!((bounds.min.x + 1.0).abs() < 1e-5);
        assert!((bounds.min.y + 0.3).abs() < 1e-5);
        assert!((bounds.max.x - 1.0).abs() < 1e-5);
        assert!((bounds.max.y - 0.3).abs() < 1e-5);

        for (key, hidden_groups) in [
            ("element.breaker.3p", vec![0, 0, 1, 1]),
            ("element.transformer.dyn11", vec![0, 0, 1, 1]),
            ("element.generator.delta", vec![0, 0]),
            ("element.generator.workshop", vec![0, 0]),
        ] {
            let model = pack
                .one_line_model
                .resolve(key)
                .expect("multi-port model exists");
            let shape = &pack
                .symbol_shape
                .get(model.drawing)
                .expect("model drawing exists")
                .0;
            let mut hidden = Vec::new();
            for pair in shape.draw_insts.windows(2) {
                if let DrawInst::BrIf { condition, .. } = &pair[0] {
                    assert!(
                        matches!(
                            &pair[1],
                            DrawInst::BeginPath {
                                stroke: Some(_),
                                ..
                            }
                        ),
                        "the guarded port path draws the visible arm"
                    );
                    hidden.push(*condition);
                }
            }
            assert_eq!(hidden, hidden_groups, "guarded port paths of `{key}`");
        }

        let generator = pack
            .one_line_model
            .resolve("element.generator")
            .expect("generator symbol");
        let shape = &pack
            .symbol_shape
            .get(generator.drawing)
            .expect("drawing exists")
            .0;
        let text = shape
            .draw_insts
            .iter()
            .find_map(|inst| match inst {
                DrawInst::Text { id, text, .. } => Some((id.as_deref(), text.as_ref())),
                _ => None,
            })
            .expect("text instruction");
        assert_eq!(text, (Some("text0"), "G"));
        let (_, label) = generator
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
            .get(ccineud_resources::registry::RegistryId::new(
                model.geometry.index(),
            ))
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
            .get(ccineud_resources::registry::RegistryId::new(
                workshop.geometry.index(),
            ))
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
        assert_eq!(workshop_symbol.ports.len(), 3);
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
        let manifest = b"format: \"@file:other.yml\"\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\nsymbol_shape: \"@dir:symbols\"\nmodel_geometry: \"@dir:meshes\"\n";
        let bytes = pack_entries(&root, Some(("pack.yml", manifest.to_vec())));
        let mut loader = Loader::new(
            &bytes,
            Limits {
                max_total_size: ccineud_resources::DEFAULT_TOTAL_SIZE,
                max_member_size: ccineud_resources::DEFAULT_MEMBER_SIZE,
            },
        )
        .expect("archive is valid");
        let node = loader.pack_root().expect("manifest exists");
        let mut context = ResourceContext::new();
        let result = load_resource_pack_file(&mut loader, node, &mut context);
        let error = match result {
            Ok(_) => panic!("format cannot be a reference"),
            Err(error) => error,
        };
        assert!(error.message.contains("written directly"));
    }
}
