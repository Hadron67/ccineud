//! Loaded behavior packs and the content provider seam.
//!
//! A [`ContentProvider`] returns the complete list of behavior packs once;
//! calling it again reloads the list. Each loaded entry has a stable pack name
//! and owns a [`BehaviorPack`] value; validation seals them into a
//! [`Registry<BehaviorPack>`] keyed by that name, and every world created from
//! an entry owns a clone of its behavior pack.
//!
//! The list is validated as a whole before it becomes visible to sessions:
//! schema, cross-table validation, content hash and pack-name uniqueness. A
//! failed load leaves the previously loaded list untouched.
//!
//! Resource packs (localization, element metadata, symbols and models) are owned
//! by the client and are never loaded, held, validated or sent by the server.

use ccineud_common::load::{decode_behavior_pack, BehaviorContext};
use ccineud_common::proto::{ContentCatalog, ContentPackInfo, PresetInfo};
use ccineud_common::registry::{
    BehaviorPack, ContentHash, ContentIssue, ContentIssueCode, SCHEMA_VERSION,
};
use ccineud_resources::error::PackError;
use ccineud_resources::loader::{Loader, NodeId};
use ccineud_resources::registry::{Registry, RegistryBuildError, RegistryBuilder};
use ccineud_resources::zip::Limits;
use ccineud_resources::{DEFAULT_MEMBER_SIZE, DEFAULT_TOTAL_SIZE};

/// Failure to load or validate the content pack list.
#[derive(Clone, Debug, PartialEq)]
pub enum ContentLoadError {
    /// A pack archive failed to load or parse.
    Pack(PackError),
    /// A behavior pack failed cross-table validation.
    Invalid(Vec<ContentIssue>),
    /// A pack's stored hash does not match a freshly computed one.
    HashMismatch {
        /// Hash stored in the behavior pack.
        stored: ContentHash,
        /// Hash computed from the tables.
        computed: ContentHash,
    },
    /// Two packs share one name.
    DuplicatePack(Box<str>),
    /// A pack has an empty name.
    EmptyPackName,
}

impl core::fmt::Display for ContentLoadError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ContentLoadError::Pack(error) => write!(f, "content pack failed to load: {error}"),
            ContentLoadError::Invalid(issues) => {
                write!(f, "behavior pack is invalid ({} issue(s))", issues.len())
            }
            ContentLoadError::HashMismatch { .. } => f.write_str("content hash does not match"),
            ContentLoadError::DuplicatePack(name) => {
                write!(f, "duplicate content pack `{name}`")
            }
            ContentLoadError::EmptyPackName => f.write_str("content pack name is empty"),
        }
    }
}

/// Source of the behavior packs.
///
/// Every call returns the complete list; the caller replaces the previously held
/// list only when the whole load succeeds. The provider is never consulted per
/// document, and it does not produce resource packs.
pub trait ContentProvider {
    /// Loads the complete behavior pack list.
    fn load(&mut self) -> Result<Vec<BehaviorPackFile>, ContentLoadError>;
}

/// A loaded behavior pack manifest: its stable name plus the five behavior
/// tables, including the pack's own default preset.
#[derive(Clone, Debug)]
pub struct BehaviorPackFile {
    /// Stable pack name.
    pub name: Box<str>,
    /// Behavior tables.
    pub behavior: BehaviorPack,
}

const BEHAVIOR_PACK_FIELDS: [&str; 8] = [
    "format",
    "name",
    "default_preset",
    "tag",
    "tiles",
    "map_preset",
    "element_def",
    "line_def",
];

const BEHAVIOR_TABLE_FIELDS: [&str; 5] = ["tag", "tiles", "map_preset", "element_def", "line_def"];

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

fn require_direct(loader: &Loader, node: NodeId, name: &str) -> Result<(), PackError> {
    if loader.file_ref_path(node).is_some() {
        return Err(loader.error(
            node,
            format!("manifest field `{name}` must be written directly, not as a file reference"),
        ));
    }
    Ok(())
}

/// Loads one behavior pack manifest from a `pack.yml` root node.
pub fn load_behavior_pack_file(
    loader: &mut Loader,
    node: NodeId,
    ctx: &mut BehaviorContext,
) -> Result<BehaviorPackFile, PackError> {
    let fields = loader.mapping(node)?;
    for (key, value) in &fields {
        if !BEHAVIOR_PACK_FIELDS.contains(&key.as_ref()) {
            return Err(loader.error(*value, format!("unknown manifest field `{key}`")));
        }
    }
    let format_node = manifest_field(loader, node, &fields, "format")?;
    require_direct(loader, format_node, "format")?;
    let format = loader.u32(format_node)?;
    if format != 1 {
        return Err(loader.error(
            format_node,
            format!("unsupported behavior pack format {format}; expected 1"),
        ));
    }
    let name_node = manifest_field(loader, node, &fields, "name")?;
    require_direct(loader, name_node, "name")?;
    let name = loader.string(name_node)?;
    if name.is_empty() {
        return Err(loader.error(name_node, "pack name must not be empty"));
    }
    let default_node = fields
        .iter()
        .find(|(key, _)| key.as_ref() == "default_preset")
        .map(|(_, value)| *value);
    let default_key = match default_node {
        Some(node) => {
            require_direct(loader, node, "default_preset")?;
            Some(loader.key_reference(node)?)
        }
        None => None,
    };
    let view = loader.mapping_subset(node, &BEHAVIOR_TABLE_FIELDS)?;
    let mut behavior = decode_behavior_pack(loader, view, ctx)?;
    let default_preset = match (default_key, default_node) {
        (Some(key), Some(node)) => match behavior.map_preset.find(&key) {
            Some(id) => Some(id),
            None => {
                return Err(loader.error(
                    node,
                    format!("default preset `{key}` is not in the map preset table"),
                ))
            }
        },
        _ => None,
    };
    behavior.default_preset = default_preset;
    behavior.content_hash = behavior.recompute_hash();
    if let Err(issues) = behavior.validate() {
        let mut message = String::from("behavior pack is invalid:");
        for issue in issues {
            message.push_str(" ");
            message.push_str(&issue.message);
        }
        return Err(loader.error(node, message));
    }
    Ok(BehaviorPackFile {
        name: name.into_boxed_str(),
        behavior,
    })
}

/// Behavior pack provider over archives supplied by the host.
pub struct PackProvider {
    archives: Vec<Box<[u8]>>,
}

impl PackProvider {
    /// Builds a provider from raw ZIP archives.
    pub fn new(archives: Vec<Box<[u8]>>) -> PackProvider {
        PackProvider { archives }
    }

    /// Builds a provider holding one archive.
    pub fn single(bytes: impl Into<Box<[u8]>>) -> PackProvider {
        PackProvider {
            archives: vec![bytes.into()],
        }
    }
}

impl ContentProvider for PackProvider {
    fn load(&mut self) -> Result<Vec<BehaviorPackFile>, ContentLoadError> {
        let mut packs = Vec::with_capacity(self.archives.len());
        for bytes in &self.archives {
            let mut loader = Loader::new(
                bytes,
                Limits {
                    max_total_size: DEFAULT_TOTAL_SIZE,
                    max_member_size: DEFAULT_MEMBER_SIZE,
                },
            )
            .map_err(ContentLoadError::Pack)?;
            let root = loader.pack_root().map_err(ContentLoadError::Pack)?;
            let mut ctx = BehaviorContext::new();
            let entry = load_behavior_pack_file(&mut loader, root, &mut ctx)
                .map_err(ContentLoadError::Pack)?;
            packs.push(entry);
        }
        Ok(packs)
    }
}

/// Validates one loaded pack list and seals it into the content registry.
///
/// The checks run in a fixed order so the first reported error is stable. A
/// pack's [`BehaviorPack::default_preset`] must resolve inside its own behavior
/// pack; that check and the behavior-pack validation happen before the
/// entries are placed in the registry. The registry keys are the pack names;
/// duplicates and empty names are rejected by the registry builder.
pub fn validate_packs(
    packs: &[BehaviorPackFile],
) -> Result<Registry<BehaviorPack>, ContentLoadError> {
    let mut names: Vec<&str> = Vec::with_capacity(packs.len());
    for pack in packs {
        if pack.name.is_empty() {
            return Err(ContentLoadError::EmptyPackName);
        }
        if names.contains(&pack.name.as_ref()) {
            return Err(ContentLoadError::DuplicatePack(pack.name.clone()));
        }
        names.push(&pack.name);
    }

    for pack in packs {
        if pack.behavior.schema != SCHEMA_VERSION {
            return Err(ContentLoadError::Invalid(vec![ContentIssue {
                code: ContentIssueCode::HashMismatch,
                message: format!(
                    "pack `{}`: schema {} does not match {SCHEMA_VERSION}",
                    pack.name, pack.behavior.schema
                )
                .into_boxed_str(),
            }]));
        }
        if let Err(issues) = pack.behavior.validate() {
            return Err(ContentLoadError::Invalid(issues));
        }
        let computed = pack.behavior.recompute_hash();
        if pack.behavior.content_hash != computed {
            return Err(ContentLoadError::HashMismatch {
                stored: pack.behavior.content_hash,
                computed,
            });
        }
    }

    let mut builder = RegistryBuilder::with_capacity(packs.len());
    for pack in packs {
        builder.add(&pack.name, pack.behavior.clone());
    }
    builder.finish().map_err(|error| match error {
        RegistryBuildError::DuplicateKey(name) => ContentLoadError::DuplicatePack(name),
        RegistryBuildError::EmptyKey => ContentLoadError::EmptyPackName,
        RegistryBuildError::Invalid(reason) => ContentLoadError::Invalid(vec![ContentIssue {
            code: ContentIssueCode::MissingReference,
            message: reason.into(),
        }]),
    })
}

/// The catalog of the loaded content registry.
///
/// The default preset is resolved to its stable key here; a pack whose handle
/// no longer resolves has already been rejected by [`validate_packs`].
pub fn catalog(packs: &Registry<BehaviorPack>) -> ContentCatalog {
    ContentCatalog {
        packs: packs
            .iter()
            .map(|(id, behavior)| ContentPackInfo {
                name: packs.key_of(id).unwrap_or("").into(),
                default_preset: behavior
                    .default_preset
                    .and_then(|preset| behavior.map_preset.key_of(preset))
                    .map(Box::from),
            })
            .collect(),
    }
}

/// Map presets of one pack, in registry order.
///
/// Each entry carries the preset's stable key and the stable resource key of its
/// display name; the client resolves the name against its global resource pack.
pub fn preset_infos(behavior: &BehaviorPack) -> Vec<PresetInfo> {
    behavior
        .map_preset
        .iter()
        .filter_map(|(id, preset)| {
            let key = behavior.map_preset.key_of(id)?;
            Some(PresetInfo {
                key: Box::from(key),
                name: preset.name.clone(),
                tile_size_m: preset.tile_size_m,
            })
        })
        .collect()
}

/// Finds one behavior pack by its stable name.
pub fn find_pack<'a>(packs: &'a Registry<BehaviorPack>, name: &str) -> Option<&'a BehaviorPack> {
    packs.resolve(name)
}

#[cfg(test)]
mod tests {
    use ccineud_common::registry::{ContentHash, ContentIssueCode, SCHEMA_VERSION};
    use ccineud_resources::registry::RegistryId;

    use super::{
        catalog, preset_infos, validate_packs, BehaviorPackFile, ContentLoadError, ContentProvider,
        PackProvider,
    };

    fn builtin_packs() -> Vec<BehaviorPackFile> {
        let mut provider = PackProvider::single(crate::test_support::builtin_behavior_zip());
        provider.load().expect("the built-in pack builds")
    }

    #[test]
    fn the_builtin_pack_validates_and_catalogues_its_default_preset() {
        let packs = builtin_packs();
        let registry = validate_packs(&packs).expect("the built-in pack is valid");
        let catalog = catalog(&registry);

        assert_eq!(catalog.packs.len(), 1);
        assert_eq!(catalog.packs[0].name.as_ref(), "builtin");
        assert_eq!(
            catalog.packs[0].default_preset.as_deref(),
            Some("preset.flat")
        );
    }

    #[test]
    fn every_builtin_numeric_element_parameter_has_a_range_containing_its_default() {
        let packs = builtin_packs();
        let registry = validate_packs(&packs).expect("the built-in pack is valid");
        let pack = registry.resolve("builtin").expect("builtin pack");
        for (id, element) in pack.element_def.iter() {
            let key = pack.element_def.key_of(id).unwrap_or("?");
            for param in &element.params {
                if !param.typ.is_numeric() {
                    continue;
                }
                let min = param
                    .min
                    .as_ref()
                    .and_then(ccineud_common::expression::Value::as_f64);
                let max = param
                    .max
                    .as_ref()
                    .and_then(ccineud_common::expression::Value::as_f64);
                let default = param
                    .default
                    .as_f64()
                    .unwrap_or_else(|| panic!("{key}.{} has a numeric value", param.name.as_str()));
                let (Some(min), Some(max)) = (min, max) else {
                    panic!(
                        "{key}.{} must declare both bounds for the panel",
                        param.name.as_str()
                    );
                };
                assert!(
                    min <= default && default <= max,
                    "{key}.{} default is outside its declared range",
                    param.name.as_str()
                );
            }
        }
    }

    #[test]
    fn preset_infos_follow_slot_order_and_carry_the_resource_key() {
        let packs = builtin_packs();
        let registry = validate_packs(&packs).expect("the built-in pack is valid");
        let presets = preset_infos(registry.resolve("builtin").expect("builtin pack"));
        let flat = presets
            .iter()
            .find(|preset| preset.key.as_ref() == "preset.flat")
            .expect("the built-in pack offers `preset.flat`");

        assert_eq!(flat.name.as_str(), "l10n.preset.flat.name");
        assert_eq!(flat.tile_size_m, 10.0);
    }

    #[test]
    fn a_duplicate_pack_name_is_rejected_first() {
        let mut packs = builtin_packs();
        let duplicate = packs[0].clone();
        packs.push(duplicate);

        assert_eq!(
            validate_packs(&packs),
            Err(ContentLoadError::DuplicatePack(Box::from("builtin")))
        );
    }

    #[test]
    fn a_schema_mismatch_is_reported_as_an_invalid_pack() {
        let mut packs = builtin_packs();
        packs[0].behavior.schema = SCHEMA_VERSION + 1;

        match validate_packs(&packs) {
            Err(ContentLoadError::Invalid(issues)) => {
                assert_eq!(issues.len(), 1);
                assert!(issues[0].message.contains("schema"));
            }
            other => panic!("a schema mismatch must be invalid, got {other:?}"),
        }
    }

    #[test]
    fn a_stale_content_hash_is_reported_with_both_values() {
        let mut packs = builtin_packs();
        packs[0].behavior.content_hash = ContentHash::ZERO;

        match validate_packs(&packs) {
            Err(ContentLoadError::HashMismatch { stored, computed }) => {
                assert_eq!(stored, ContentHash::ZERO);
                assert_eq!(computed, packs[0].behavior.recompute_hash());
            }
            other => panic!("a stale hash must fail the load, got {other:?}"),
        }
    }

    #[test]
    fn a_default_preset_outside_its_own_pack_is_rejected() {
        let mut packs = builtin_packs();
        packs[0].behavior.default_preset = Some(RegistryId::new(999));

        match validate_packs(&packs) {
            Err(ContentLoadError::Invalid(issues)) => {
                assert_eq!(issues.len(), 1);
                assert_eq!(issues[0].code, ContentIssueCode::MissingReference);
            }
            other => panic!("an unknown default preset must be invalid, got {other:?}"),
        }
    }

    #[test]
    fn equivalent_table_splits_produce_the_same_content_hash() {
        use ccineud_common::load::BehaviorContext;
        use ccineud_resources::loader::Loader;
        use ccineud_resources::zip::Limits;
        use ccineud_resources::{DEFAULT_MEMBER_SIZE, DEFAULT_TOTAL_SIZE};

        let element_body = "bounding_box:\n  lower: {x: -0.5, y: -0.5, z: 0.0}\n  upper: {x: 0.5, y: 0.5, z: 1.0}\ntags: []\nports: []\nwaypoint_count: 0\nprimitives: []\nparams: []\noutputs: []\n";
        let mut inline_manifest = String::from(
            "format: 1\nname: builtin\ntag: []\ntiles: []\nmap_preset: []\nelement_def:\n  element.a:\n",
        );
        for line in element_body.lines() {
            inline_manifest.push_str("    ");
            inline_manifest.push_str(line);
            inline_manifest.push('\n');
        }
        inline_manifest.push_str("line_def: []\n");
        let split_manifest = "format: 1\nname: builtin\ntag: []\ntiles: []\nmap_preset: []\nelement_def:\n  - \"@file:elements/element.a.yml\"\nline_def: []\n";
        let inline =
            ccineud_resources::zip::write_stored(&[("pack.yml", inline_manifest.as_bytes())])
                .expect("inline archive");
        let split = ccineud_resources::zip::write_stored(&[
            ("pack.yml", split_manifest.as_bytes()),
            ("elements/element.a.yml", element_body.as_bytes()),
        ])
        .expect("split archive");
        let load =
            |bytes: &[u8]| -> Result<super::BehaviorPackFile, ccineud_resources::error::PackError> {
                let mut loader = Loader::new(
                    bytes,
                    Limits {
                        max_total_size: DEFAULT_TOTAL_SIZE,
                        max_member_size: DEFAULT_MEMBER_SIZE,
                    },
                )?;
                let root = loader.pack_root()?;
                let mut ctx = BehaviorContext::new();
                super::load_behavior_pack_file(&mut loader, root, &mut ctx)
            };
        let first = load(&inline).expect("inline pack loads");
        let second = load(&split).expect("split pack loads");
        assert_eq!(first.behavior.content_hash, second.behavior.content_hash);
        assert_eq!(
            first.behavior.element_def.keys().collect::<Vec<_>>(),
            vec!["element.a"]
        );
        assert_eq!(
            second.behavior.element_def.keys().collect::<Vec<_>>(),
            vec!["element.a"]
        );
    }
}
