//! Error types of the game logic.

pub use ccineud_common::proto::ErrorCode;

use ccineud_common::registry::Key;

/// One content validation failure.
#[derive(Clone, Debug, PartialEq)]
pub struct ContentErrorItem {
    /// Which startup rule failed (`1..=11`).
    pub rule: ccineud_common::proto::RuleId,
    /// Optional content key.
    pub key: Option<Key>,
    /// Human-readable detail.
    pub detail: String,
}

/// A fatal boot failure (invalid content or an unusable configuration).
#[derive(Clone, Debug, PartialEq)]
pub struct BootError {
    /// Stable code (`ContentInvalid` for validation failures).
    pub code: ErrorCode,
    /// Validation items.
    pub items: Vec<ContentErrorItem>,
}

impl BootError {
    /// A content validation failure.
    pub fn content(items: Vec<ContentErrorItem>) -> BootError {
        BootError {
            code: ErrorCode::CONTENT_INVALID,
            items,
        }
    }
}

/// A content-source failure: the registry could not even be produced.
#[derive(Clone, Debug, PartialEq)]
pub struct ContentError {
    /// Human-readable detail.
    pub detail: String,
}

impl ContentError {
    /// Builds a content-source failure.
    pub fn new(detail: &str) -> ContentError {
        ContentError {
            detail: detail.to_owned(),
        }
    }
}

impl From<ContentError> for ContentErrorItem {
    fn from(error: ContentError) -> ContentErrorItem {
        ContentErrorItem {
            rule: ccineud_common::proto::RuleId(0),
            key: None,
            detail: error.detail,
        }
    }
}

/// A save failure.
#[derive(Clone, Debug, PartialEq)]
pub struct SaveError {
    /// Stable code.
    pub code: ErrorCode,
}

impl SaveError {
    /// Builds a save error.
    pub fn new(code: ErrorCode) -> SaveError {
        SaveError { code }
    }
}
