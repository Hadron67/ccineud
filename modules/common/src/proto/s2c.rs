//! Messages from main (the "back end") to render (the "front end").
//!
//! Main is authoritative and is the only allocator of [`DocId`] and [`ObjId`].
//! A session starts from an empty replica: after `Welcome` the server sends the
//! content catalog, then introduces every open document with
//! [`ServerToClient::NewDocument`],
//! then sends the document's objects as [`ServerToClient::DocumentUpdate`]
//! values. Every later change travels the same way, and
//! [`ServerToClient::CloseDocument`] ends the document. A document insertion
//! always precedes any update that refers to it; a `DocumentUpdate` names
//! objects by `ObjId` and refers only to identities already sent.
//!
//! The identity translation tables are runtime state of each replica and are
//! never part of this stream: render builds them by binding the identities in
//! the `New*` updates. A stale identity therefore resolves to nothing and the
//! update is rejected instead of silently editing another object. A lost or
//! duplicated update is a bug, not a recoverable state; the ordered stream is
//! the only synchronization mechanism and there is no resync message.
//!
//! Every client request is answered by exactly one correlated reply:
//! [`ServerToClient::CommandResult`] for workspace commands,
//! [`ServerToClient::Saved`] for saves and [`ServerToClient::OpenFailed`] for a
//! failed open. The reply
//! carries only applied/partially-applied/rejected status; the resulting world
//! changes travel as the ordinary document update stream.
//!
//! Each document's [`crate::world::World`] carries its own behavior pack, so no
//! full registry is sent in the handshake; the catalog names the available
//! content packs and `ListPresets`/`PresetList` query one pack's map presets.
//! The client's global resource pack (localization, element metadata, symbols
//! and models) is owned by the client and never sent by main.
//!
//! Terrain is part of each document's world. A document's finite terrain
//! regions arrive with [`ServerToClient::NewDocument`]; later tile edits and
//! region additions or removals travel as ordinary `DocumentUpdate` values and
//! are applied in order.

use ccineud_util::str::Str;

use crate::proto::element::WorldUpdate;
use crate::proto::{
    decode_opt_str, encode_opt_str, ContentPackInfo, CreatedObject, ObjId, PresetInfo, RequestId,
};
use crate::registry::BehaviorPack;
use crate::world::terrain::Terrain;
use crate::world::{DocId, Element, Line, Net, SimState};

use ccineud_util::io::{Decode, Encode, Error as CodecError};

/// Messages main sends to render.
#[derive(Debug)]
pub enum ServerToClient {
    /// Handshake answer; sent only after the client's protocol version was
    /// accepted.
    Welcome,
    /// The content packs the server can create documents from.
    ///
    /// Sent after `Welcome` and again after a content reload. It names packs
    /// only; the map presets of one pack are requested with
    /// [`crate::proto::c2s::ClientToServer::ListPresets`].
    ContentCatalog {
        /// Loaded content packs, in provider order.
        packs: Vec<ContentPackInfo>,
    },
    /// Map presets of one content pack.
    ///
    /// A failure (for example a stale catalog naming a pack that was unloaded)
    /// is reported through `error` with an empty `presets`, never by closing the
    /// session: the rest of the workspace is still usable.
    PresetList {
        /// Request being answered.
        request: RequestId,
        /// Content pack the presets belong to.
        pack: Box<str>,
        /// Presets of that pack, in registry order.
        presets: Vec<PresetInfo>,
        /// Human-readable failure reason, or `None` on success.
        error: Option<Box<str>>,
    },
    /// Introduces a document and its metadata.
    ///
    /// The replica builds an empty [`crate::world::World`] from `behavior`,
    /// installs `terrain` and `sim`; main then sends the document's objects as
    /// `DocumentUpdate` values. Sending this for an already open document is a
    /// protocol error. Element names, symbols and models come from the client's
    /// own global resource pack, keyed by the element definition's stable key.
    NewDocument {
        /// Document identity, allocated by main.
        doc: DocId,
        /// Behavior pack of this document, copied from `world.behavior_pack()`.
        ///
        /// The replica uses it to build its own world; the same pack is also
        /// encoded in the world's save format.
        behavior: BehaviorPack,
        /// Complete finite terrain of this document.
        ///
        /// Decoded after `behavior` and validated against its tile registry.
        /// Later terrain edits arrive as ordinary document updates.
        terrain: Terrain,
        /// Mirrored simulation run state of this document.
        sim: SimState,
        /// Displayed title.
        title: Str,
        /// File path, if the document has one.
        path: Option<Str>,
        /// Whether there are unsaved edits.
        dirty: bool,
    },
    /// Reply to one client request, correlated by the request id.
    ///
    /// A reply never carries world state: an accepted edit is echoed by the
    /// ordinary `NewDocument`/`DocumentUpdate` stream, possibly in a later tick.
    CommandResult {
        /// Request being answered.
        request: RequestId,
        /// Whether the request was accepted or rejected.
        result: CommandResult,
    },
    /// One incremental change of one document.
    DocumentUpdate {
        /// Target document.
        doc: DocId,
        /// The change.
        update: DocumentDelta,
    },
    /// A document was closed; its identity is never reused.
    CloseDocument {
        /// Document that was closed.
        doc: DocId,
    },
    /// Diagnostics of one document; replaces the previous list.
    ///
    /// This stream is the only source of per-object severity: frame columns
    /// carry no severity. Core diagnostics have no severity of their own; main
    /// reports them as [`Severity::Critical`].
    Diagnostics {
        /// Target document.
        doc: DocId,
        /// Current diagnostics, most severe first.
        list: Vec<DiagnosticWire>,
    },
    /// Result of a save request.
    Saved {
        /// Request being answered.
        request: RequestId,
        /// Target document.
        doc: DocId,
        /// Outcome.
        outcome: SaveOutcome,
    },
    /// Session-level failure (content rejected, message malformed, worker
    /// crashed). Render shows it and stops talking to this session.
    Fatal {
        /// Stable main-side code; render localizes it against its own resource
        /// pack.
        code: u16,
        /// English fallback, used when the client has no translation for `code`.
        message: Box<str>,
    },
    /// Answer to [`crate::proto::c2s::ClientToServer::Ping`].
    Pong {
        /// The nonce of the ping.
        nonce: u32,
    },
    /// One simulation frame of one document.
    ///
    /// Frames are transient: they are not part of the workspace, are never
    /// saved, and are not acknowledged. Main sends a frame when a document has
    /// new results; the column layout is described by [`Frame`] and
    /// [`FrameColumn`]. A frame may refer only to objects present in the last
    /// applied workspace state, so the document insertion always precedes it.
    Frame {
        /// Document the frame belongs to.
        doc: DocId,
        /// Frame payload.
        frame: Box<Frame>,
    },
    /// An asynchronous document open failed; no document identity was occupied.
    OpenFailed {
        /// Request being answered.
        request: RequestId,
        /// Path that was opened.
        path: Box<str>,
        /// Stable main-side code; render localizes it.
        code: u16,
        /// English fallback, used when the client has no translation for `code`.
        message: Box<str>,
    },
    /// Reply to a save-list request.
    ///
    /// On success `paths` holds the protocol paths under `saves/` in ascending
    /// path order; on failure `paths` is empty and `error` names the reason. A
    /// failed list never closes the session.
    SaveList {
        /// Request being answered.
        request: RequestId,
        /// Protocol paths under `saves/`.
        paths: Vec<String>,
        /// Failure reason, or `None` on success.
        error: Option<Box<str>>,
    },
}

/// One document-level change.
///
/// The world variant is the authoritative object update; the metadata variant
/// carries the tab-visible metadata and the simulation variant carries the
/// mirrored run state.
#[derive(Clone, Debug, PartialEq)]
pub enum DocumentDelta {
    /// One operation on the document's object world.
    World(WorldUpdate),
    /// Title, path or dirty flag changed.
    Meta {
        /// New displayed title.
        title: Str,
        /// New file path, if any.
        path: Option<Str>,
        /// Whether there are unsaved edits.
        dirty: bool,
    },
    /// The mirrored simulation run state changed (phase, time, start time or steps per tick).
    Sim(SimState),
}

/// Outcome of one client workspace command.
///
/// `doc` is the document the command addressed, or the newly created document
/// for `NewDocument`. `Rejected` leaves the workspace unchanged; an edit list
/// that applied a prefix before failing uses `PartiallyApplied`.
#[derive(Clone, Debug, PartialEq)]
pub enum CommandResult {
    /// The command was validated and fully applied.
    Applied {
        /// Document the command addressed, or the newly created document.
        doc: Option<DocId>,
        /// Objects created by the command, with the request index they belong
        /// to. Non-editing commands return an empty list.
        created: Vec<CreatedObject>,
    },
    /// An ordered edit group applied a prefix, then failed.
    ///
    /// The prefix changes travel through the ordinary `DocumentUpdate` stream.
    /// `failed_request` is the index of the first request that was rejected.
    PartiallyApplied {
        /// Document the command addressed.
        doc: Option<DocId>,
        /// Objects created by the applied prefix.
        created: Vec<CreatedObject>,
        /// Index of the request that stopped the group.
        failed_request: u32,
        /// Stable main-side error code.
        code: u16,
        /// English fallback, used when the client has no translation for `code`.
        message: Box<str>,
    },
    /// The command was rejected and left the workspace unchanged.
    Rejected {
        /// Document the command addressed, when it had one.
        doc: Option<DocId>,
        /// Stable main-side error code; `0` is the generic rejection code.
        code: u16,
        /// English fallback, used when the client has no translation for `code`.
        message: Box<str>,
    },
}

impl Encode for ServerToClient {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            ServerToClient::Welcome => 0u8.encode(sink),
            ServerToClient::ContentCatalog { packs } => {
                1u8.encode(sink)?;
                packs.encode(sink)
            }
            ServerToClient::PresetList {
                request,
                pack,
                presets,
                error,
            } => {
                2u8.encode(sink)?;
                request.encode(sink)?;
                pack.as_ref().encode(sink)?;
                presets.encode(sink)?;
                encode_opt_str(error.as_deref(), sink)
            }
            ServerToClient::NewDocument {
                doc,
                behavior,
                terrain,
                sim,
                title,
                path,
                dirty,
            } => {
                3u8.encode(sink)?;
                doc.encode(sink)?;
                behavior.encode(sink)?;
                terrain.encode(sink)?;
                sim.encode(sink)?;
                title.encode(sink)?;
                path.encode(sink)?;
                dirty.encode(sink)
            }
            ServerToClient::CommandResult { request, result } => {
                4u8.encode(sink)?;
                request.encode(sink)?;
                result.encode(sink)
            }
            ServerToClient::DocumentUpdate { doc, update } => {
                5u8.encode(sink)?;
                doc.encode(sink)?;
                update.encode(sink)
            }
            ServerToClient::CloseDocument { doc } => {
                6u8.encode(sink)?;
                doc.encode(sink)
            }
            ServerToClient::Diagnostics { doc, list } => {
                7u8.encode(sink)?;
                doc.encode(sink)?;
                list.encode(sink)
            }
            ServerToClient::Saved {
                request,
                doc,
                outcome,
            } => {
                8u8.encode(sink)?;
                request.encode(sink)?;
                doc.encode(sink)?;
                outcome.encode(sink)
            }
            ServerToClient::Fatal { code, message } => {
                9u8.encode(sink)?;
                code.encode(sink)?;
                message.as_ref().encode(sink)
            }
            ServerToClient::Pong { nonce } => {
                10u8.encode(sink)?;
                nonce.encode(sink)
            }
            ServerToClient::Frame { doc, frame } => {
                11u8.encode(sink)?;
                doc.encode(sink)?;
                frame.as_ref().encode(sink)
            }
            ServerToClient::OpenFailed {
                request,
                path,
                code,
                message,
            } => {
                12u8.encode(sink)?;
                request.encode(sink)?;
                path.as_ref().encode(sink)?;
                code.encode(sink)?;
                message.as_ref().encode(sink)
            }
            ServerToClient::SaveList {
                request,
                paths,
                error,
            } => {
                13u8.encode(sink)?;
                request.encode(sink)?;
                paths.encode(sink)?;
                encode_opt_str(error.as_deref(), sink)
            }
        }
    }
}

impl Decode for ServerToClient {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(ServerToClient::Welcome),
            1 => Ok(ServerToClient::ContentCatalog {
                packs: Vec::<ContentPackInfo>::decode(source)?,
            }),
            2 => Ok(ServerToClient::PresetList {
                request: RequestId::decode(source)?,
                pack: String::decode(source)?.into_boxed_str(),
                presets: Vec::<PresetInfo>::decode(source)?,
                error: decode_opt_str(source)?,
            }),
            3 => Ok(ServerToClient::NewDocument {
                doc: DocId::decode(source)?,
                behavior: BehaviorPack::decode(source)?,
                terrain: Terrain::decode(source)?,
                sim: SimState::decode(source)?,
                title: Str::decode(source)?,
                path: Option::<Str>::decode(source)?,
                dirty: bool::decode(source)?,
            }),
            4 => Ok(ServerToClient::CommandResult {
                request: RequestId::decode(source)?,
                result: CommandResult::decode(source)?,
            }),
            5 => Ok(ServerToClient::DocumentUpdate {
                doc: DocId::decode(source)?,
                update: DocumentDelta::decode(source)?,
            }),
            6 => Ok(ServerToClient::CloseDocument {
                doc: DocId::decode(source)?,
            }),
            7 => Ok(ServerToClient::Diagnostics {
                doc: DocId::decode(source)?,
                list: Vec::<DiagnosticWire>::decode(source)?,
            }),
            8 => Ok(ServerToClient::Saved {
                request: RequestId::decode(source)?,
                doc: DocId::decode(source)?,
                outcome: SaveOutcome::decode(source)?,
            }),
            9 => Ok(ServerToClient::Fatal {
                code: u16::decode(source)?,
                message: String::decode(source)?.into_boxed_str(),
            }),
            10 => Ok(ServerToClient::Pong {
                nonce: u32::decode(source)?,
            }),
            11 => Ok(ServerToClient::Frame {
                doc: DocId::decode(source)?,
                frame: Box::new(Frame::decode(source)?),
            }),
            12 => Ok(ServerToClient::OpenFailed {
                request: RequestId::decode(source)?,
                path: String::decode(source)?.into_boxed_str(),
                code: u16::decode(source)?,
                message: String::decode(source)?.into_boxed_str(),
            }),
            13 => Ok(ServerToClient::SaveList {
                request: RequestId::decode(source)?,
                paths: Vec::<String>::decode(source)?,
                error: decode_opt_str(source)?,
            }),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// One simulation frame of one document.
///
/// Frames are transient and not part of the shared workspace, so this type
/// carries no revision and is never saved: a frame only describes the results
/// of the step that produced it. Values are grouped per addressed object, and
/// every element and line column uses the fixed terminal layout documented on
/// [`FrameColumn`]. A frame carries the simulation time, the reference angular
/// frequency and the circuit state only; the integration scheme and step size
/// are not part of the protocol.
///
/// A frame addresses objects by their wire identity in the workspace revision
/// the session holds. A frame never introduces an object: its document must
/// already be present, and an identity that no longer resolves simply has no
/// column. Nets are diagnostic targets only and produce no frame column in the
/// first version.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Simulation time at the end of the step.
    pub time: f64,
    /// Reference angular frequency at the end of the step, in radians per second.
    pub omega: f64,
    /// Result columns, ordered by target identity.
    pub columns: Vec<FrameColumn>,
}

/// One addressed group of frame values.
///
/// The first version reports terminal voltage and current, not content-declared
/// output columns. `values` is laid out terminal-major and every terminal has
/// exactly six entries:
///
/// ```text
/// [u_dc, u_ac_re, u_ac_im, i_dc, i_ac_re, i_ac_im]
/// ```
///
/// An element has one terminal per external port of its definition; a line has
/// two terminals, one per endpoint. `values.len()` is therefore
/// `terminal_count * 6`. [`crate::registry::output::OutputDef`] remains content
/// metadata and does not participate in frame evaluation in the first version.
///
/// A column carries no severity: per-object tinting uses the separate
/// [`ServerToClient::Diagnostics`] stream, which addresses the same objects and
/// carries the severity.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameColumn {
    /// Object the values belong to.
    pub target: FrameTarget,
    /// Number of terminals the values are grouped by.
    pub terminal_count: u32,
    /// Terminal-major values, six per terminal.
    pub values: Vec<f64>,
}

/// Object a [`FrameColumn`] addresses.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FrameTarget {
    /// An element instance.
    Element(ObjId<Element>),
    /// A world net (one electrical node).
    ///
    /// Reserved for diagnostics; the first version emits no net frame columns.
    Net(ObjId<Net>),
    /// A line instance.
    Line(ObjId<Line>),
}

/// Severity of one diagnostic, used by the UI for tinting and filtering.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    /// Within limits.
    Normal,
    /// Close to a limit.
    Warning,
    /// Over a limit.
    Alarm,
    /// Over a hard limit; the object may be unavailable.
    Critical,
}

/// Result of a save request.
#[derive(Clone, Debug, PartialEq)]
pub struct SaveOutcome {
    /// Whether the document was written.
    pub ok: bool,
    /// Stable main-side code; render localizes it. `0` is the generic outcome.
    pub code: u16,
    /// Path written to, when known.
    pub path: Option<Box<str>>,
    /// English fallback, used when the client has no translation for `code`.
    pub message: Option<Box<str>>,
}

/// One diagnostic crossing the boundary.
///
/// The code is the stable identifier; the message is an English fallback. Render
/// localizes by `code` against its own resource pack and uses `message` only when
/// it has no translation. Core diagnostics carry no severity; main assigns
/// `Severity::Critical` to the structural problems it translates.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagnosticWire {
    /// Severity assigned by main.
    pub severity: Severity,
    /// Stable main-side diagnostic code; the client localizes it.
    pub code: u16,
    /// Localized message.
    pub message: Box<str>,
    /// Simulation time at which it was produced.
    pub time: f64,
    /// Object the diagnostic points at, when it still resolves.
    pub target: Option<FrameTarget>,
}

impl Encode for Severity {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let tag: u8 = match self {
            Severity::Normal => 0,
            Severity::Warning => 1,
            Severity::Alarm => 2,
            Severity::Critical => 3,
        };
        tag.encode(sink)
    }
}

impl Decode for Severity {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(Severity::Normal),
            1 => Ok(Severity::Warning),
            2 => Ok(Severity::Alarm),
            3 => Ok(Severity::Critical),
            _ => Err(ccineud_util::io::Error::Malformed),
        }
    }
}

impl Encode for Frame {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.time.encode(sink)?;
        self.omega.encode(sink)?;
        self.columns.encode(sink)
    }
}

impl Decode for Frame {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(Frame {
            time: f64::decode(source)?,
            omega: f64::decode(source)?,
            columns: Vec::<FrameColumn>::decode(source)?,
        })
    }
}

impl Encode for DiagnosticWire {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.severity.encode(sink)?;
        self.code.encode(sink)?;
        self.message.as_ref().encode(sink)?;
        self.time.encode(sink)?;
        self.target.encode(sink)
    }
}

impl Decode for DiagnosticWire {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(DiagnosticWire {
            severity: Severity::decode(source)?,
            code: u16::decode(source)?,
            message: String::decode(source)?.into_boxed_str(),
            time: f64::decode(source)?,
            target: Option::<FrameTarget>::decode(source)?,
        })
    }
}

/// Variants are numbered in declaration order: `World = 0`, `Meta = 1`,
/// `Sim = 2`.
impl Encode for DocumentDelta {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            DocumentDelta::World(update) => {
                0u8.encode(sink)?;
                update.encode(sink)
            }
            DocumentDelta::Meta { title, path, dirty } => {
                1u8.encode(sink)?;
                title.encode(sink)?;
                path.encode(sink)?;
                dirty.encode(sink)
            }
            DocumentDelta::Sim(sim) => {
                2u8.encode(sink)?;
                sim.encode(sink)
            }
        }
    }
}

impl Decode for DocumentDelta {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(DocumentDelta::World(WorldUpdate::decode(source)?)),
            1 => Ok(DocumentDelta::Meta {
                title: Str::decode(source)?,
                path: Option::<Str>::decode(source)?,
                dirty: bool::decode(source)?,
            }),
            2 => Ok(DocumentDelta::Sim(SimState::decode(source)?)),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// `Applied = 0`, `PartiallyApplied = 1`, `Rejected = 2`, followed by the
/// fields in declaration order.
impl Encode for CommandResult {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            CommandResult::Applied { doc, created } => {
                0u8.encode(sink)?;
                doc.encode(sink)?;
                created.encode(sink)
            }
            CommandResult::PartiallyApplied {
                doc,
                created,
                failed_request,
                code,
                message,
            } => {
                1u8.encode(sink)?;
                doc.encode(sink)?;
                created.encode(sink)?;
                failed_request.encode(sink)?;
                code.encode(sink)?;
                message.as_ref().encode(sink)
            }
            CommandResult::Rejected { doc, code, message } => {
                2u8.encode(sink)?;
                doc.encode(sink)?;
                code.encode(sink)?;
                message.as_ref().encode(sink)
            }
        }
    }
}

impl Decode for CommandResult {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(CommandResult::Applied {
                doc: Option::<DocId>::decode(source)?,
                created: Vec::<CreatedObject>::decode(source)?,
            }),
            1 => Ok(CommandResult::PartiallyApplied {
                doc: Option::<DocId>::decode(source)?,
                created: Vec::<CreatedObject>::decode(source)?,
                failed_request: u32::decode(source)?,
                code: u16::decode(source)?,
                message: String::decode(source)?.into_boxed_str(),
            }),
            2 => Ok(CommandResult::Rejected {
                doc: Option::<DocId>::decode(source)?,
                code: u16::decode(source)?,
                message: String::decode(source)?.into_boxed_str(),
            }),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// `Element = 0`, `Net = 1`, `Line = 2`, followed by the object identity.
impl Encode for FrameTarget {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            FrameTarget::Element(obj) => {
                0u8.encode(sink)?;
                obj.encode(sink)
            }
            FrameTarget::Net(obj) => {
                1u8.encode(sink)?;
                obj.encode(sink)
            }
            FrameTarget::Line(obj) => {
                2u8.encode(sink)?;
                obj.encode(sink)
            }
        }
    }
}

impl Decode for FrameTarget {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(FrameTarget::Element(ObjId::decode(source)?)),
            1 => Ok(FrameTarget::Net(ObjId::decode(source)?)),
            2 => Ok(FrameTarget::Line(ObjId::decode(source)?)),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// Encoded in declaration order: `target`, `terminal_count`, `values`.
impl Encode for FrameColumn {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.target.encode(sink)?;
        self.terminal_count.encode(sink)?;
        self.values.encode(sink)
    }
}

impl Decode for FrameColumn {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let target = FrameTarget::decode(source)?;
        let terminal_count = u32::decode(source)?;
        let values = Vec::<f64>::decode(source)?;
        if u64::from(terminal_count) * 6 != values.len() as u64 {
            return Err(CodecError::Malformed);
        }
        Ok(FrameColumn {
            target,
            terminal_count,
            values,
        })
    }
}

/// Encoded in declaration order: `ok`, `code`, `path`, `message`.
impl Encode for SaveOutcome {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.ok.encode(sink)?;
        self.code.encode(sink)?;
        encode_opt_str(self.path.as_deref(), sink)?;
        encode_opt_str(self.message.as_deref(), sink)
    }
}

impl Decode for SaveOutcome {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(SaveOutcome {
            ok: bool::decode(source)?,
            code: u16::decode(source)?,
            path: decode_opt_str(source)?,
            message: decode_opt_str(source)?,
        })
    }
}
