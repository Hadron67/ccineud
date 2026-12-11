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
use ccineud_common::registry::{BehaviorPack, ContentHash, ContentIssue, RegistryId};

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
    let _ = packs;
    todo!("check schema, cross-table validity, hash and unique pack names")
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
    let _ = behavior;
    todo!("resolve each map preset's stable key and resource key for its name")
}

/// Finds one pack by its stable name.
pub fn find_pack<'a>(packs: &'a [ContentPack], name: &str) -> Option<&'a ContentPack> {
    packs.iter().find(|pack| pack.name.as_ref() == name)
}
