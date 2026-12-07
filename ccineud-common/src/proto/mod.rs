//! SCAFFOLDING ITEM
//!
//! The message protocol between `ccineud-main` and `ccineud-render`.
//!
//! Main and render live in different threads (and, on the web, in different
//! workers), so they share nothing but byte streams. This module defines the
//! messages, their line-format payloads and their codecs. Both directions are
//! carried by [`Message`].
//!
//! Main owns the shared [`crate::world::Workspace`]; render keeps a replica.
//! The handshake sends the content registry once, then the whole shared
//! workspace ([`SharedWorkspace`]), and after that every change travels as a
//! batch of [`crate::world::sync::WorkspaceDeltaUpdate`] values. Documents are
//! addressed by [`DocId`], the workspace document slot; objects by the slot
//! handles ([`ccineud_util::id::Id`]) of that shared workspace: the protocol is
//! a mirrored state stream, not an independent request/response model with its
//! own identity space. Both replicas must therefore stay identical; a divergence
//! makes a handle silently point at another object and is detected with
//! [`crate::world::Workspace::sync_hash`].
//!
//! The per-side extra data of a document ([`crate::world::Document::extra`])
//! never crosses the wire: main keeps the authoritative
//! [`crate::world::terrain::ServerChunkMap`] and compiled circuit, render keeps
//! the [`crate::world::terrain::ClientChunkMap`], and each side rebuilds its own
//! from the shared part.
//!
//! Terrain is the exception to full mirroring: render only loads a window of
//! chunks and asks for it with [`TerrainViewCommand`]. The workspace carries the
//! per-document [`crate::world::terrain::TerrainInfo`] but no chunk cells;
//! terrain snapshots, deltas and unloads form an independent per-document
//! stream. Messages carry no revisions: they are applied in order and never
//! resent per chunk.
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
//! * workspace updates are applied in order; a client that detects an object gap
//!   asks for a whole workspace instead of guessing; terrain messages are applied
//!   in order per document and carry no per-chunk version;
//! * a message larger than [`MAX_MESSAGE_BYTES`] is rejected before allocation.

use ccineud_util::id::Id;
use ccineud_util::io::{Decode, Encode, Error as CodecError, Read, Write};

use crate::registry::element::ElementPort;
use crate::registry::ContentHash;
use crate::world::{Element, Line};

pub mod c2s;
pub mod s2c;

pub use c2s::{
    ClientToServer, DocumentCommand, EditOp, Selection, SimCommand, SimScheme, TerrainViewCommand,
};
pub use s2c::{DiagnosticWire, SaveOutcome, ServerToClient, Severity};

pub use crate::world::sync::{WorkspaceDeltaUpdate, WorldDeltaUpdate};
pub use crate::world::terrain::{ClientChunkMapError, TerrainChunkDelta, TerrainChunkSnapshot};
pub use crate::world::{DocId, DocumentStatus, SharedDocumentPart, SharedWorkspace};

/// SCAFFOLDING ITEM
///
/// Magic bytes at the start of every frame.
pub const MAGIC: [u8; 4] = *b"CCND";

/// SCAFFOLDING ITEM
///
/// Version of the message framing. Bumped when the envelope changes; the
/// registry schema is a separate version carried in [`SchemaTag`].
pub const PROTOCOL_VERSION: u16 = 2;

/// SCAFFOLDING ITEM
///
/// Upper bound of one encoded message. Render rejects a larger frame instead of
/// allocating it; a batch that inserts a large document is the expected maximum.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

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
/// Reference to one workspace object in a message.
///
/// The variants carry the slot handle of the shared workspace. A reference is
/// meaningful only against the workspace revision the peer holds: when the two
/// replicas diverge, the same handle may silently address another object. That
/// is why a whole workspace is resent after a detected gap and why replicas are
/// compared with [`crate::world::Workspace::sync_hash`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ObjectRef {
    /// Element instance.
    Element(Id<Element>),
    /// Line instance.
    Line(Id<Line>),
}

/// SCAFFOLDING ITEM
///
/// Reference to one external port of one element.
///
/// Terminals are addressed by external port index because that is the identity
/// content assigns, never by the simulation's internal numbering.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TerminalRef {
    /// Slot of the element.
    pub element: Id<Element>,
    /// External port index.
    pub port: ElementPort,
}

/// SCAFFOLDING ITEM
///
/// Reference to one waypoint slot of one element.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct WaypointRef {
    /// Slot of the element.
    pub element: Id<Element>,
    /// Waypoint index on that element.
    pub waypoint: u32,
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
    Render(ClientToServer),
    /// Main to render.
    Main(ServerToClient),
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
