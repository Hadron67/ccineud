//! Error types of the main side of the library.

use std::fmt;

/// A fatal failure to start or keep the main loop alive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MainError {
    /// Invalid configuration, thread or worker start failure.
    Init(String),
}

impl fmt::Display for MainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MainError::Init(detail) => write!(f, "main loop init failed: {detail}"),
        }
    }
}

impl std::error::Error for MainError {}

/// A storage failure. Errors are compared by variant; the `Io` text is only for
/// logging.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageError {
    /// The key is not a valid `[a-z0-9._-]` string of 1–63 bytes.
    InvalidKey,
    /// The quota is exhausted.
    Quota,
    /// Storage is unavailable (disabled, unwritable, or the backing database
    /// could not be opened).
    Unavailable,
    /// An I/O failure.
    Io(String),
}

impl StorageError {
    /// The stable code used by the web ABI and by `ccineud-common` error
    /// mapping: 0=Ok, 1=InvalidKey, 2=Quota, 3=Unavailable, 4=Io.
    pub fn code(&self) -> u8 {
        match self {
            StorageError::InvalidKey => 1,
            StorageError::Quota => 2,
            StorageError::Unavailable => 3,
            StorageError::Io(_) => 4,
        }
    }

    /// Maps a wire code back to an error variant (text is empty).
    pub fn from_code(code: u8) -> Option<StorageError> {
        Some(match code {
            1 => StorageError::InvalidKey,
            2 => StorageError::Quota,
            3 => StorageError::Unavailable,
            4 => StorageError::Io(String::new()),
            _ => return None,
        })
    }
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StorageError::InvalidKey => f.write_str("invalid storage key"),
            StorageError::Quota => f.write_str("storage quota exceeded"),
            StorageError::Unavailable => f.write_str("storage unavailable"),
            StorageError::Io(detail) => write!(f, "storage io error: {detail}"),
        }
    }
}

impl std::error::Error for StorageError {}
