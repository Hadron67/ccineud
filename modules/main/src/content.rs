//! Loaded behavior packs and the content provider seam.
//!
//! A [`ContentProvider`] returns the complete list of behavior packs once;
//! calling it again reloads the list. Each pack owns a [`BehaviorPack`] value, and
//! every world created from that pack owns a clone of it.
//!
//! The list is validated as a whole before it becomes visible to sessions:
//! schema, cross-table validation, content hash and pack-name uniqueness. A
//! failed load leaves the previously loaded list untouched.
//!
//! Resource packs (localization, element metadata, symbols and models) are owned
//! by the client and are never loaded, held, validated or sent by the server.

use ccineud_common::load::{decode_behavior_pack, BehaviorContext};
use ccineud_common::proto::{ContentCatalog, ContentPackInfo, PresetInfo};
use ccineud_common::registry::tile::MapPreset;
use ccineud_common::registry::{
    BehaviorPack, ContentHash, ContentIssue, ContentIssueCode, SCHEMA_VERSION,
};
use ccineud_resources::error::PackError;
use ccineud_resources::loader::{Loader, NodeId};
use ccineud_resources::registry::RegistryId;
use ccineud_resources::zip::Limits;
use ccineud_resources::{DEFAULT_MEMBER_SIZE, DEFAULT_TOTAL_SIZE};

/// One named behavior pack.
#[derive(Clone, Debug)]
pub struct ContentPack {
    /// Stable pack name; document creation addresses packs by this name.
    pub name: Box<str>,
    /// Behavior tables the pack owns.
    pub behavior: BehaviorPack,
    /// Preset used when [`WorkspaceCommand::NewDocument`](ccineud_common::proto::c2s::WorkspaceCommand::NewDocument)
    /// does not name one.
    ///
    /// The handle is resolved against [`ContentPack::behavior`] and is checked
    /// by [`validate_packs`] on load.
    pub default_preset: Option<RegistryId<MapPreset>>,
}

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
    fn load(&mut self) -> Result<Vec<ContentPack>, ContentLoadError>;
}

/// A loaded behavior pack manifest: its identity and default preset plus the
/// five behavior tables.
pub struct BehaviorPackFile {
    /// Stable pack name.
    pub name: Box<str>,
    /// Default preset handle, resolved against [`BehaviorPack::map_preset`].
    pub default_preset: Option<RegistryId<MapPreset>>,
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
    let behavior = decode_behavior_pack(loader, view, ctx)?;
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
    Ok(BehaviorPackFile {
        name: name.into_boxed_str(),
        default_preset,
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
    fn load(&mut self) -> Result<Vec<ContentPack>, ContentLoadError> {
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
            packs.push(ContentPack {
                name: entry.name,
                behavior: entry.behavior,
                default_preset: entry.default_preset,
            });
        }
        Ok(packs)
    }
}

/// Validates one loaded pack list and returns the catalog.
///
/// The checks run in a fixed order so the first reported error is stable. A
/// pack's [`ContentPack::default_preset`] must resolve inside its own behavior
/// pack; an unknown handle is a load failure, not a silent fallback.
pub fn validate_packs(packs: &[ContentPack]) -> Result<ContentCatalog, ContentLoadError> {
    let mut names: Vec<&str> = Vec::with_capacity(packs.len());
    for pack in packs {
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
        if let Some(preset) = pack.default_preset {
            if pack.behavior.map_preset.get(preset).is_none() {
                return Err(ContentLoadError::Invalid(vec![ContentIssue {
                    code: ContentIssueCode::MissingReference,
                    message: format!(
                        "pack `{}`: default preset handle {} is not in the map preset table",
                        pack.name,
                        preset.index()
                    )
                    .into_boxed_str(),
                }]));
            }
        }
    }

    Ok(catalog(packs))
}

/// The catalog of a loaded pack list.
///
/// The default preset is resolved to its stable key here; a pack whose handle
/// no longer resolves has already been rejected by [`validate_packs`].
pub fn catalog(packs: &[ContentPack]) -> ContentCatalog {
    ContentCatalog {
        packs: packs
            .iter()
            .map(|pack| ContentPackInfo {
                name: pack.name.clone(),
                default_preset: pack
                    .default_preset
                    .and_then(|preset| pack.behavior.map_preset.key_of(preset))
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

/// Finds one pack by its stable name.
pub fn find_pack<'a>(packs: &'a [ContentPack], name: &str) -> Option<&'a ContentPack> {
    packs.iter().find(|pack| pack.name.as_ref() == name)
}

#[cfg(test)]
mod tests {
    use ccineud_common::registry::{ContentHash, ContentIssueCode, SCHEMA_VERSION};
    use ccineud_resources::registry::RegistryId;

    use super::{preset_infos, validate_packs, ContentLoadError, ContentProvider, PackProvider};

    fn builtin_packs() -> Vec<super::ContentPack> {
        let mut provider = PackProvider::single(crate::test_support::builtin_behavior_zip());
        provider.load().expect("the built-in pack builds")
    }

    #[test]
    fn the_builtin_pack_validates_and_catalogues_its_default_preset() {
        let packs = builtin_packs();
        let catalog = validate_packs(&packs).expect("the built-in pack is valid");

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
        let pack = &packs[0].behavior;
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
        let presets = preset_infos(&packs[0].behavior);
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
        packs[0].default_preset = Some(RegistryId::new(999));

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
