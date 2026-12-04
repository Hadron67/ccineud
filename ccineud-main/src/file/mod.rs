//! The file index, file names and global settings.
//!
//! Files are storage keys, not a directory tree: `files` holds the index and
//! `file.<id>` one encoded document each. The index is read once at startup and
//! rewritten whole on every change; a missing or corrupt index starts empty so
//! orphaned `file.*` bytes are ignored instead of breaking the boot.

use ccineud_common::codec::{Decode, DecodeError, Encode, Reader};
use ccineud_common::proto::{ErrorCode, FileEntry, FileId, FileKind};
use ccineud_common::registry::MapPreset;
use ccineud_util::Id;

/// The storage key of the file index.
pub const INDEX_KEY: &str = "files";
/// The storage key of the global settings.
pub const SETTINGS_KEY: &str = "settings";
/// The maximum number of remembered recent files.
pub const MAX_RECENT: usize = 16;
/// The longest allowed display name, in characters.
pub const MAX_NAME_CHARS: usize = 64;

/// The storage key of one file.
pub fn file_key(file: FileId) -> String {
    format!("file.{}", file.0)
}

/// Validates a display name: 1–64 characters, no control characters and no path
/// separators.
pub fn validate_name(name: &str) -> Result<(), ErrorCode> {
    let count = name.chars().count();
    if count == 0 || count > MAX_NAME_CHARS {
        return Err(ErrorCode::FILE_NAME_INVALID);
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
    {
        return Err(ErrorCode::FILE_NAME_INVALID);
    }
    Ok(())
}

/// The file index: the next id plus the entries in ascending id order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileIndex {
    /// Next `FileId`.
    pub next: u64,
    /// Entries, by `FileId` ascending.
    pub entries: Vec<FileEntry>,
}

impl FileIndex {
    /// An empty index.
    pub fn new() -> FileIndex {
        FileIndex::default()
    }

    /// Allocates the next file id.
    pub fn alloc(&mut self) -> FileId {
        let id = FileId(self.next);
        self.next = self.next.saturating_add(1);
        id
    }

    /// The entry of a file.
    pub fn get(&self, file: FileId) -> Option<&FileEntry> {
        self.entries.iter().find(|entry| entry.file == file)
    }

    /// Whether a display name is taken (optionally by another file).
    pub fn name_taken(&self, name: &str, except: Option<FileId>) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.name == name && Some(entry.file) != except)
    }

    /// Inserts or replaces an entry, keeping the id order.
    pub fn upsert(&mut self, entry: FileEntry) {
        if let Some(existing) = self.entries.iter_mut().find(|e| e.file == entry.file) {
            *existing = entry;
        } else {
            self.entries.push(entry);
        }
        self.entries.sort_by_key(|e| e.file.0);
        // Never hand out an id that an entry already uses.
        if let Some(last) = self.entries.last() {
            if last.file.0 >= self.next {
                self.next = last.file.0 + 1;
            }
        }
    }

    /// Removes an entry.
    pub fn remove(&mut self, file: FileId) -> Option<FileEntry> {
        let index = self.entries.iter().position(|e| e.file == file)?;
        Some(self.entries.remove(index))
    }

    /// Entries of one kind (all when the filter is `None`), ascending.
    pub fn listed(&self, kind: Option<FileKind>) -> Vec<FileEntry> {
        self.entries
            .iter()
            .filter(|entry| kind.map(|k| k == entry.kind).unwrap_or(true))
            .cloned()
            .collect()
    }

    /// Encodes the index deterministically.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.next.encode(&mut out);
        self.entries.encode(&mut out);
        out
    }

    /// Decodes the index; malformed bytes are an error the caller treats as an
    /// empty index.
    pub fn decode(bytes: &[u8]) -> Result<FileIndex, DecodeError> {
        let mut reader = Reader::new(bytes);
        let next = u64::decode(&mut reader)?;
        let entries = Vec::<FileEntry>::decode(&mut reader)?;
        if !reader.is_empty() {
            return Err(DecodeError {
                offset: reader.offset(),
                kind: ccineud_common::codec::DecodeErrorKind::BadLength,
            });
        }
        let mut index = FileIndex { next, entries };
        if let Some(last) = index.entries.last() {
            if last.file.0 >= index.next {
                index.next = last.file.0 + 1;
            }
        }
        index.entries.sort_by_key(|e| e.file.0);
        Ok(index)
    }
}

/// Global settings owned by main: the renderer's UI blob, the last scene preset
/// and the recent files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppSettings {
    /// Global UI blob (volume, key bindings, theme, UI scale).
    pub ui_blob: Vec<u8>,
    /// Last scene preset chosen for a new file.
    pub last_map: Option<Id<MapPreset>>,
    /// Recent files, newest first, at most [`MAX_RECENT`].
    pub recent: Vec<FileId>,
}

impl AppSettings {
    /// Moves a file to the front of the recent list.
    pub fn touch_recent(&mut self, file: FileId) {
        self.recent.retain(|id| *id != file);
        self.recent.insert(0, file);
        self.recent.truncate(MAX_RECENT);
    }

    /// Drops a file from the recent list.
    pub fn forget(&mut self, file: FileId) {
        self.recent.retain(|id| *id != file);
    }

    /// Encodes the settings; version 1.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(1u8);
        self.ui_blob.encode(&mut out);
        self.last_map.encode(&mut out);
        self.recent.encode(&mut out);
        out
    }

    /// Decodes the settings; an unknown version or malformed bytes fall back to
    /// the defaults.
    pub fn decode(bytes: &[u8]) -> AppSettings {
        AppSettings::try_decode(bytes).unwrap_or_default()
    }

    /// Decodes the settings, reporting malformed input.
    pub fn try_decode(bytes: &[u8]) -> Result<AppSettings, DecodeError> {
        let mut reader = Reader::new(bytes);
        let version = reader.u8()?;
        if version != 1 {
            return Err(DecodeError {
                offset: 0,
                kind: ccineud_common::codec::DecodeErrorKind::BadTag,
            });
        }
        let ui_blob = Vec::<u8>::decode(&mut reader)?;
        let last_map = Option::<Id<MapPreset>>::decode(&mut reader)?;
        let recent = Vec::<FileId>::decode(&mut reader)?;
        Ok(AppSettings {
            ui_blob,
            last_map,
            recent,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, name: &str) -> FileEntry {
        FileEntry {
            file: FileId(id),
            kind: FileKind::Save,
            name: name.to_owned(),
            size: 10,
        }
    }

    #[test]
    fn file_names_follow_the_rules() {
        assert!(validate_name("demo").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name(&"x".repeat(64)).is_ok());
        assert!(validate_name(&"x".repeat(65)).is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("a\\b").is_err());
        assert!(validate_name("a\nb").is_err());
    }

    #[test]
    fn the_index_round_trips_and_keeps_id_order() {
        let mut index = FileIndex::new();
        let a = index.alloc();
        let b = index.alloc();
        assert_eq!((a.0, b.0), (0, 1));
        index.upsert(entry(b.0, "second"));
        index.upsert(entry(a.0, "first"));
        let bytes = index.encode();
        let decoded = FileIndex::decode(&bytes).expect("decodes");
        assert_eq!(decoded, index);
        assert_eq!(decoded.entries[0].file, a);
        assert!(index.name_taken("first", None));
        assert!(!index.name_taken("first", Some(a)));
        assert_eq!(index.listed(Some(FileKind::Map)).len(), 0);
        assert_eq!(index.listed(None).len(), 2);
    }

    #[test]
    fn settings_round_trip_and_trim_recent_files() {
        let mut settings = AppSettings::default();
        for id in 0..(MAX_RECENT as u64 + 4) {
            settings.touch_recent(FileId(id));
        }
        assert_eq!(settings.recent.len(), MAX_RECENT);
        assert_eq!(settings.recent[0], FileId(MAX_RECENT as u64 + 3));
        let bytes = settings.encode();
        assert_eq!(AppSettings::decode(&bytes), settings);
        assert_eq!(AppSettings::decode(&[9, 1, 2]), AppSettings::default());
    }

    #[test]
    fn a_corrupt_index_is_an_error() {
        assert!(FileIndex::decode(&[]).is_err());
        assert!(FileIndex::decode(&[1, 0, 0]).is_err());
    }
}
