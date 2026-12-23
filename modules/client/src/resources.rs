//! The client-owned resource pack and its loader.
//!
//! The resource pack is not part of the world and never reaches main. It is
//! loaded in a single mode from the archive the host supplies; loading is
//! independent of any behavior pack and produces the complete resource pack.
//! Replacing the archive replaces the whole pack and increments its generation.

use ccineud_common::manifest::ResourceManifest;
use ccineud_common::registry::element::ElementMeta;
use ccineud_common::registry::model::Model3DDef;
use ccineud_common::registry::symbol::OneLineModelDef;
use ccineud_common::registry::{L10nKey, RegistryKey, ResourcePack};
use ccineud_resources::archive::NodeTree;
use ccineud_resources::error::PackError;
use ccineud_resources::registry::RegistryId;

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

    /// 3D model addressed by its model key (the GLB file stem).
    pub fn model(&self, key: &str) -> Option<&Model3DDef> {
        self.pack.model.resolve(key)
    }

    /// 3D model addressed by its table slot.
    pub fn model_at(&self, id: RegistryId<Model3DDef>) -> Option<&Model3DDef> {
        self.pack.model.get(id)
    }
}

/// Loads the complete resource pack from an archive.
///
/// The resource manifest owns `format` (version 4); the remaining record is
/// handed to [`ResourcePack::load`], which reads the `l10n`, `element_meta`,
/// `one_line_model` and `model` tables in any written order and rejects unknown
/// fields such as `name`.
pub fn load_resource_pack(bytes: &[u8]) -> Result<ResourcePack, PackError> {
    let tree = NodeTree::load(bytes)?;
    let manifest = ResourceManifest::load(&tree.root())?;
    ResourcePack::load(&manifest.record)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
    use ccineud_common::load::{decode_behavior_pack, BehaviorContext};
    use ccineud_common::registry::symbol::TextPart;
    use ccineud_common::registry::BehaviorPack;
    use ccineud_common::registry::ResourcePack;
    use ccineud_resources::error::{ErrorLocation, PackError};
    use ccineud_resources::shape::DrawInst;
    use ccineud_resources::zip::write_stored;
    use ccineud_util::math::Rgba;

    use super::load_resource_pack;
    use crate::resources::Resources;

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

    fn pack_entries(root: &Path, overrides: &[(&str, Option<&[u8]>)]) -> Box<[u8]> {
        let mut entries = Vec::new();
        collect(root, Path::new(""), &mut entries);
        for (name, data) in overrides {
            entries.retain(|(key, _)| key != name);
            if let Some(data) = data {
                entries.push(((*name).to_owned(), data.to_vec()));
            }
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
        let bytes = pack_entries(&root, &[("pack.yml", Some(manifest))]);
        let mut loader = ccineud_resources::loader::Loader::new(
            &bytes,
            ccineud_resources::zip::Limits {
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
        pack_entries(&root, &[])
    }

    fn node_location(error: &PackError) -> (&str, u32, u32) {
        match error.location.as_ref().expect("location") {
            ErrorLocation::Node {
                file, line, column, ..
            }
            | ErrorLocation::File { file, line, column } => (file, *line, *column),
        }
    }

    #[test]
    fn resource_tables_load_without_a_behavior_pack() {
        let bytes = resource_archive();
        let pack: ResourcePack = load_resource_pack(&bytes).expect("resource pack loads");
        assert!(!pack.l10n.is_empty());
        assert!(!pack.element_meta.is_empty());
        assert!(!pack.one_line_model.is_empty());
        assert!(!pack.model.is_empty());
        assert!(pack
            .one_line_model
            .iter()
            .all(|(_, model)| !model.drawing.draw_insts.is_empty()));
        assert!(pack
            .model
            .iter()
            .all(|(_, model)| model.geometry.primitive_count() > 0));
        let behavior = behavior_pack();
        for key in behavior.element_def.keys() {
            assert!(pack.element_meta.find(key).is_some(), "meta for {key}");
        }
        for (meta_id, meta) in pack.element_meta.iter() {
            let key = pack
                .element_meta
                .key_of(meta_id)
                .expect("meta key")
                .to_owned();
            if let Some(model_key) = &meta.one_line_model {
                assert!(pack.one_line_model.find(model_key.as_str()).is_some());
            }
            if let Some(model_key) = &meta.model {
                assert!(pack.model.find(model_key.as_str()).is_some());
            }
            assert!(!key.is_empty());
        }
        let mut resources = Resources::new(pack.clone());
        let generation = resources.generation();
        resources.replace(pack.clone());
        assert_ne!(resources.generation(), generation);

        let decoded = ResourcePack::from_bytes(&pack.to_bytes().expect("pack encodes"))
            .expect("pack decodes");
        assert_eq!(decoded, pack);
    }

    #[test]
    fn resource_manifest_is_format_four_with_reordered_tables_and_file_metadata() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        let builtin = load_resource_pack(&resource_archive()).expect("builtin loads");

        let reordered = b"format: 4\nmodel: \"@dir:meshes\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@dir:symbols\"\nl10n: \"@file:l10n.yml\"\n";
        let bytes = pack_entries(&root, &[("pack.yml", Some(reordered))]);
        let pack = load_resource_pack(&bytes).expect("reordered tables load");
        assert_eq!(pack, builtin);

        let file_format = b"format: \"@file:meta/format.yml\"\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@dir:symbols\"\nmodel: \"@dir:meshes\"\n";
        let bytes = pack_entries(
            &root,
            &[
                ("pack.yml", Some(file_format)),
                ("meta/format.yml", Some(b"4\n")),
            ],
        );
        assert_eq!(
            load_resource_pack(&bytes).expect("@file: format loads"),
            builtin
        );

        for format in [2u32, 3, 5] {
            let manifest = format!(
                "format: {format}\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@dir:symbols\"\nmodel: \"@dir:meshes\"\n"
            );
            let bytes = pack_entries(&root, &[("pack.yml", Some(manifest.as_bytes()))]);
            let error = load_resource_pack(&bytes).expect_err("other formats are rejected");
            assert!(error.message.contains("format"));
            assert!(error.message.contains("expected 4"));
        }

        let unknown = b"format: 4\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@dir:symbols\"\nmodel: \"@dir:meshes\"\nsymbol_shape: {}\n";
        let bytes = pack_entries(&root, &[("pack.yml", Some(unknown))]);
        let error = load_resource_pack(&bytes).expect_err("unknown field is rejected");
        assert!(error.message.contains("symbol_shape"));
        assert_eq!(node_location(&error), ("pack.yml", 6, 15));

        let named = b"format: 4\nname: demo\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@dir:symbols\"\nmodel: \"@dir:meshes\"\n";
        let bytes = pack_entries(&root, &[("pack.yml", Some(named))]);
        let error = load_resource_pack(&bytes).expect_err("resource manifest has no name");
        assert!(error.message.contains("name"));
        assert_eq!(node_location(&error), ("pack.yml", 2, 7));

        let missing = b"format: 4\nl10n: \"@file:l10n.yml\"\nelement_meta: \"@file:element-meta.yml\"\none_line_model: \"@dir:symbols\"\n";
        let bytes = pack_entries(&root, &[("pack.yml", Some(missing))]);
        let error = load_resource_pack(&bytes).expect_err("missing table is rejected");
        assert!(error.message.contains("model"));
        assert!(error.message.contains("missing"));
        assert_eq!(node_location(&error), ("pack.yml", 1, 1));
    }

    #[test]
    fn resource_metadata_missing_l10n_target_fails_at_field_with_chain() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        let meta = "element.breaker:\n  name: \"l10n.missing.entry\"\n  desc: \"l10n.element.breaker.desc\"\n  one_line_model: \"element.breaker\"\n  model: \"element.breaker\"\n";
        let bytes = pack_entries(&root, &[("element-meta.yml", Some(meta.as_bytes()))]);
        let error = load_resource_pack(&bytes).expect_err("missing localization target fails");
        assert!(
            error.message.contains("element.breaker"),
            "{}",
            error.message
        );
        assert!(
            error.message.contains("l10n.missing.entry"),
            "{}",
            error.message
        );
        assert!(error.message.contains("name"), "{}", error.message);
        assert_eq!(node_location(&error), ("element-meta.yml", 2, 9));
        assert!(!error.chain.is_empty());
    }

    #[test]
    fn resource_metadata_missing_model_reference_fails_at_field() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        for (field, value, key) in [
            ("one_line_model", "missing-symbol", "single-line model"),
            ("model", "missing-model", "3D model"),
        ] {
            let meta = format!(
                "element.breaker:\n  name: \"l10n.element.breaker.name\"\n  desc: \"l10n.element.breaker.desc\"\n  {field}: \"{value}\"\n"
            );
            let bytes = pack_entries(&root, &[("element-meta.yml", Some(meta.as_bytes()))]);
            let error = load_resource_pack(&bytes).expect_err("missing model reference fails");
            assert!(
                error.message.contains("element.breaker"),
                "{}",
                error.message
            );
            assert!(error.message.contains(field), "{}", error.message);
            assert!(error.message.contains(value), "{}", error.message);
            assert!(error.message.contains(key), "{}", error.message);
            let expected_column = if field == "one_line_model" { 19 } else { 10 };
            assert_eq!(
                node_location(&error),
                ("element-meta.yml", 4, expected_column)
            );
            assert!(!error.chain.is_empty());
        }
    }

    #[test]
    fn resource_field_order_and_unknown_or_missing_entry_fields_are_checked() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        let builtin = load_resource_pack(&resource_archive()).expect("builtin loads");
        let reordered = "element.breaker:\n  model: \"element.breaker\"\n  one_line_model: \"element.breaker\"\n  desc: \"l10n.element.breaker.desc\"\n  name: \"l10n.element.breaker.name\"\n";
        let bytes = pack_entries(&root, &[("element-meta.yml", Some(reordered.as_bytes()))]);
        let pack = load_resource_pack(&bytes).expect("reordered entry fields load");
        assert_eq!(
            pack.element_meta.resolve("element.breaker"),
            builtin.element_meta.resolve("element.breaker")
        );

        let missing_field = "element.breaker:\n  name: \"l10n.element.breaker.name\"\n  one_line_model: \"element.breaker\"\n  model: \"element.breaker\"\n";
        let bytes = pack_entries(
            &root,
            &[("element-meta.yml", Some(missing_field.as_bytes()))],
        );
        let error = load_resource_pack(&bytes).expect_err("missing required field is rejected");
        assert!(error.message.contains("desc"), "{}", error.message);
        assert!(error.message.contains("missing"), "{}", error.message);
        assert_eq!(node_location(&error), ("element-meta.yml", 2, 3));

        let unknown_field = "element.breaker:\n  name: \"l10n.element.breaker.name\"\n  desc: \"l10n.element.breaker.desc\"\n  one_line_model: \"element.breaker\"\n  model: \"element.breaker\"\n  extra: 1\n";
        let bytes = pack_entries(
            &root,
            &[("element-meta.yml", Some(unknown_field.as_bytes()))],
        );
        let error = load_resource_pack(&bytes).expect_err("unknown field is rejected");
        assert!(error.message.contains("extra"), "{}", error.message);
        assert_eq!(node_location(&error), ("element-meta.yml", 6, 10));

        let duplicate = "element.breaker:\n  name: \"l10n.element.breaker.name\"\n  name: \"l10n.element.breaker.name\"\n  desc: \"l10n.element.breaker.desc\"\n";
        let bytes = pack_entries(&root, &[("element-meta.yml", Some(duplicate.as_bytes()))]);
        let error = load_resource_pack(&bytes).expect_err("duplicate field is rejected");
        assert!(error.message.contains("duplicate"), "{}", error.message);
        assert_eq!(node_location(&error), ("element-meta.yml", 3, 3));
    }

    #[test]
    fn migrated_builtin_assets_keep_bounds_labels_and_geometry() {
        let bytes = resource_archive();
        let pack = load_resource_pack(&bytes).expect("pack loads");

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
            let mut hidden = Vec::new();
            for pair in model.drawing.draw_insts.windows(2) {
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
        let text = generator
            .drawing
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
        let geometry = &model.geometry;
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
        let workshop_geometry = &workshop.geometry;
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
        let decoded = ResourcePack::from_bytes(&encoded).expect("resource pack decodes");
        assert_eq!(decoded, pack);
    }

    #[test]
    fn resource_model_file_errors_keep_node_position_and_chain() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/resource");
        let broken = b"<svg xmlns=\"http://www.w3.org/2000/svg\">\n  <path data-port=\"0\" data-port-group=\"0\" d=\"M 0 0 L 1 0\" data-unknown=\"x\"/>\n</svg>\n";
        let bytes = pack_entries(&root, &[("symbols/element.breaker.svg", Some(broken))]);
        let error = load_resource_pack(&bytes).expect_err("unknown SVG attribute is rejected");
        assert!(error.message.contains("data-unknown"), "{}", error.message);
        assert_eq!(
            node_location(&error),
            ("symbols/element.breaker.svg", 2, 59)
        );
        assert!(!error.chain.is_empty());

        let wrong_kind = pack_entries(
            &root,
            &[(
                "symbols/bad.glb",
                Some(include_bytes!(
                    "../../../content/resource/meshes/element.breaker.glb"
                )),
            )],
        );
        let error = load_resource_pack(&wrong_kind).expect_err("GLB in symbol table is rejected");
        assert!(error.message.contains("GLB"), "{}", error.message);
        assert!(!error.chain.is_empty());
    }
}
