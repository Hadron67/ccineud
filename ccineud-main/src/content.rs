//! Loaded content packs and the content provider seam.
//!
//! A [`ContentProvider`] returns the complete list of content packs once; calling
//! it again reloads the list. Each pack owns a [`Registries`] value, and every
//! world created from that pack owns a clone of it.
//!
//! The list is validated as a whole before it becomes visible to sessions:
//! schema, cross-table validation, content hash and pack-name uniqueness. A
//! failed load leaves the previously loaded list untouched.

use ccineud_common::content::{ContentError, ContentSource};
use ccineud_common::content::BuiltinContent;
use ccineud_common::proto::{ContentCatalog, ContentPackInfo, PresetInfo};
use ccineud_common::registry::{ContentHash, ContentIssue, Registries};

/// One named content pack.
#[derive(Clone, Debug)]
pub struct ContentPack {
    /// Stable pack name; document creation addresses packs by this name.
    pub name: Box<str>,
    /// Content tables the pack owns.
    pub registries: Registries,
}

/// Failure to load or validate the content pack list.
#[derive(Clone, Debug, PartialEq)]
pub enum ContentLoadError {
    /// The provider could not build a registry.
    Build(ContentError),
    /// A registry failed cross-table validation.
    Invalid(Vec<ContentIssue>),
    /// A pack's stored hash does not match a freshly computed one.
    HashMismatch {
        /// Hash stored in the registry.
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
                write!(f, "content registry is invalid ({} issue(s))", issues.len())
            }
            ContentLoadError::HashMismatch { .. } => f.write_str("content hash does not match"),
            ContentLoadError::DuplicatePack(name) => {
                write!(f, "duplicate content pack `{name}`")
            }
        }
    }
}

/// Source of the content packs.
///
/// Every call returns the complete list; the caller replaces the previously held
/// list only when the whole load succeeds. The provider is never consulted per
/// document.
pub trait ContentProvider {
    /// Loads the complete content pack list.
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
        let registries = BuiltinContent::new().build()?;
        Ok(vec![ContentPack {
            name: Box::from("builtin"),
            registries,
        }])
    }
}

/// Validates one loaded pack list and returns the catalog.
///
/// The checks run in a fixed order so the first reported error is stable.
pub fn validate_packs(packs: &[ContentPack]) -> Result<ContentCatalog, ContentLoadError> {
    let _ = packs;
    todo!("check schema, cross-table validity, hash and unique pack names")
}

/// The catalog of a loaded pack list.
pub fn catalog(packs: &[ContentPack]) -> ContentCatalog {
    ContentCatalog {
        packs: packs
            .iter()
            .map(|pack| ContentPackInfo {
                name: pack.name.clone(),
            })
            .collect(),
    }
}

/// Map presets of one pack, in registry order.
pub fn preset_infos(registries: &Registries) -> Vec<PresetInfo> {
    let _ = registries;
    todo!("resolve each map preset's stable key and localized name")
}

/// Finds one pack by its stable name.
pub fn find_pack<'a>(packs: &'a [ContentPack], name: &str) -> Option<&'a ContentPack> {
    packs.iter().find(|pack| pack.name.as_ref() == name)
}
