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

use ccineud_common::content::BuiltinContent;
use ccineud_common::content::{ContentError, ContentSource};
use ccineud_common::proto::{ContentCatalog, ContentPackInfo, PresetInfo};
use ccineud_common::registry::tile::MapPreset;
use ccineud_common::registry::{
    BehaviorPack, ContentHash, ContentIssue, ContentIssueCode, RegistryId, SCHEMA_VERSION,
};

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
    /// The provider could not build a behavior pack.
    Build(ContentError),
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
            ContentLoadError::Build(error) => write!(f, "content build failed: {error}"),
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
    fn load(&mut self) -> Result<Vec<ContentPack>, ContentError>;
}

/// The content provider of the built-in pack.
#[derive(Copy, Clone, Debug, Default)]
pub struct BuiltinProvider;

impl BuiltinProvider {
    /// Creates the built-in provider.
    pub const fn new() -> BuiltinProvider {
        BuiltinProvider
    }
}

impl ContentProvider for BuiltinProvider {
    fn load(&mut self) -> Result<Vec<ContentPack>, ContentError> {
        let behavior = BuiltinContent::new().build()?;
        let default_preset = behavior.map_preset.find("preset.flat");
        Ok(vec![ContentPack {
            name: Box::from("builtin"),
            behavior,
            default_preset,
        }])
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
    use ccineud_common::registry::{ContentHash, ContentIssueCode, RegistryId, SCHEMA_VERSION};

    use super::{preset_infos, validate_packs, BuiltinProvider, ContentLoadError, ContentProvider};

    fn builtin_packs() -> Vec<super::ContentPack> {
        let mut provider = BuiltinProvider::new();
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
}
