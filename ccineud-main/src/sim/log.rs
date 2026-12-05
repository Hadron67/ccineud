//! The per-document log ring.
//!
//! Edits, operations, alarm changes and (later) storage events append entries;
//! the loop drains the pending queue into one `Log` message per tick. Entries
//! are runtime state and start empty when a file is opened.

use std::collections::VecDeque;

use ccineud_common::proto::{LogEntry, LogKind, ObjId};

/// Entries kept for the renderer's log panel.
pub const LOG_CAPACITY: usize = 256;

/// One document's log ring.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogRing {
    entries: VecDeque<LogEntry>,
    pending: Vec<LogEntry>,
}

impl LogRing {
    /// Appends one entry.
    pub fn push(&mut self, sim_time: f64, kind: LogKind, subjects: Vec<ObjId>, code: Option<u16>) {
        let entry = LogEntry {
            sim_time,
            kind,
            subjects,
            code,
        };
        if self.entries.len() >= LOG_CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back(entry.clone());
        self.pending.push(entry);
    }

    /// Takes the entries appended since the last call.
    pub fn take_pending(&mut self) -> Vec<LogEntry> {
        std::mem::take(&mut self.pending)
    }

    /// The whole ring, oldest first.
    pub fn entries(&self) -> impl Iterator<Item = &LogEntry> {
        self.entries.iter()
    }

    /// Number of stored entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the ring is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
