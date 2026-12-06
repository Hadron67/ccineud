//! SCAFFOLDING ITEM
//!
//! The message protocol between `ccineud-main` and `ccineud-render`.
//!
//! Main and render live in different threads (and, on the web, in different
//! workers), so they share nothing but byte streams. This module defines the
//! messages, their line-format payloads and their codecs. Both directions are
//! carried by [`Message`].
//!
//! Wire contract:
//! * every message starts with [`MAGIC`], a `u16` protocol version and a `u8`
//!   direction tag, followed by the body;
//! * a reader rejects a different magic, a different protocol version or an
//!   unknown tag as [`CodecError::Malformed`] — it never guesses;
//! * enum variant tags are append-only: a released tag is never reused or
//!   reordered, and removing a variant leaves a hole;
//! * the registry schema version and content hash are checked once, in the
//!   handshake, and travel with every save; a mismatch is rejected rather than
//!   reinterpreted;
//! * a message larger than [`MAX_MESSAGE_BYTES`] is rejected before allocation.

use ccineud_util::io::{Decode, Encode, Error as CodecError, Read, Write};

use crate::registry::ContentHash;

pub mod command;
pub mod event;
pub mod snapshot;
pub mod wire;

pub use command::{DocumentCommand, EditOp, RenderToMain, Selection, SimCommand, SimScheme};
pub use event::{DiagnosticWire, DocumentInfo, MainToRender, SaveOutcome, SimStatus};
pub use snapshot::{AlarmWire, BranchColumns, ElementColumns, Snapshot};
pub use wire::{ElementWire, LineWire, ObjectKind, ObjectRef, PropWire, SceneGraph, TerminalRef};

/// SCAFFOLDING ITEM
///
/// Magic bytes at the start of every frame.
pub const MAGIC: [u8; 4] = *b"CCND";

/// SCAFFOLDING ITEM
///
/// Version of the message framing. Bumped when the envelope changes; the
/// registry schema is a separate version carried in [`SchemaTag`].
pub const PROTOCOL_VERSION: u16 = 1;

/// SCAFFOLDING ITEM
///
/// Upper bound of one encoded message. Render rejects a larger frame instead of
/// allocating it; the scene graph of a large document is the expected maximum.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// SCAFFOLDING ITEM
///
/// Stable identifier of one open document.
///
/// Assigned by main, unique for the lifetime of the process, never reused. It
/// survives edits; a closed document's id is never handed out again, so a stale
/// message cannot address a different document.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct DocId(u32);

impl DocId {
    /// SCAFFOLDING ITEM
    ///
    /// Wraps a raw id.
    pub const fn new(index: u32) -> DocId {
        DocId(index)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Raw id.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// SCAFFOLDING ITEM
///
/// The schema/content pair that travels with saves and with the handshake.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct SchemaTag {
    /// Registry schema version.
    pub schema: u16,
    /// Content hash.
    pub content: ContentHash,
}

/// SCAFFOLDING ITEM
///
/// Direction of one message.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Render to main.
    ToMain,
    /// Main to render.
    ToRender,
}

/// SCAFFOLDING ITEM
///
/// One message in either direction.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// Render to main.
    Render(RenderToMain),
    /// Main to render.
    Main(MainToRender),
}

impl Message {
    /// SCAFFOLDING ITEM
    ///
    /// Direction of the message, i.e. which side is allowed to decode it.
    pub fn direction(&self) -> Direction {
        match self {
            Message::Render(_) => Direction::ToMain,
            Message::Main(_) => Direction::ToRender,
        }
    }
}

/// SCAFFOLDING ITEM
///
/// Encodes one message with its magic, protocol version and direction tag.
impl Encode for Message {
    /// SCAFFOLDING ITEM
    ///
    /// Writes the envelope and then the body of the variant.
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = sink;
        todo!("write MAGIC, PROTOCOL_VERSION, direction tag and the variant body")
    }
}

/// SCAFFOLDING ITEM
///
/// Decodes one message, rejecting a foreign envelope and unknown tags.
impl Decode for Message {
    /// SCAFFOLDING ITEM
    ///
    /// Reads the envelope and then the body of the direction's variant.
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let _ = source;
        todo!("read the envelope, then dispatch on the direction and variant tag")
    }
}

/// SCAFFOLDING ITEM
///
/// Encodes the save header: the schema/content pair.
impl Encode for SchemaTag {
    /// SCAFFOLDING ITEM
    ///
    /// Writes the schema version and the 32 hash bytes.
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = sink;
        todo!()
    }
}

/// SCAFFOLDING ITEM
///
/// Decodes the save header.
impl Decode for SchemaTag {
    /// SCAFFOLDING ITEM
    ///
    /// Reads the schema version and the 32 hash bytes.
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let _ = source;
        todo!()
    }
}
