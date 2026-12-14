//! The message protocol between `ccineud-main` and `ccineud-render`.
//!
//! Main and render live in different threads (and, on the web, in different
//! workers), so they share nothing but byte streams. This module defines the
//! messages, their line-format payloads and their codecs. The two directions
//! are [`c2s::ClientToServer`] and [`s2c::ServerToClient`].
//!
//! Main owns the shared [`crate::world::Workspace`]; render keeps a replica that
//! starts empty. The handshake is a bare [`c2s::ClientToServer::Hello`] answered
//! by [`s2c::ServerToClient::Welcome`]; the server then introduces every open
//! document with [`s2c::ServerToClient::NewDocument`] followed by the document's
//! objects as [`s2c::ServerToClient::DocumentUpdate`] values, and every later
//! change travels the same way. [`s2c::ServerToClient::CloseDocument`] ends a
//! document. Each document's [`crate::world::World`] carries its own behavior
//! pack, so a pack arrives with the document that uses it rather than in the
//! handshake. The client's global resource pack is never sent by main.
//!
//! Documents are addressed by [`crate::world::DocId`], which main allocates and
//! never reuses. The objects inside a document are addressed by [`ObjId`], also
//! allocated by main; render only binds the identities it receives. An identity
//! is never reused: removing an object retires it, so an update that refers to a
//! removed object resolves to nothing and is rejected instead of silently
//! editing whatever now occupies the old slot. The translation between wire
//! identities and the local arena slots ([`ccineud_util::id::Id`]) lives in a
//! [`DocumentIds`] value owned by each replica's document runtime, not in
//! [`crate::world::World`]. It is session-only: it is never saved and never
//! travels on the wire.
//!
//! Every state-changing client request carries a [`RequestId`] and receives
//! exactly one correlated reply: [`s2c::ServerToClient::CommandResult`],
//! [`s2c::ServerToClient::Saved`] or [`s2c::ServerToClient::OpenFailed`] (a
//! `Ping` is answered by its `Pong` nonce instead). The read-only
//! [`c2s::ClientToServer::ListSaves`] query is answered by
//! [`s2c::ServerToClient::SaveList`], which either lists the protocol paths
//! under `saves/` or reports a failure without closing the session. A reply says only whether the
//! request was accepted or rejected; it never carries the resulting world
//! state. Accepted edits are echoed as the authoritative
//! [`s2c::ServerToClient::DocumentUpdate`] stream, which may arrive in the same
//! tick or a later one. The per-side extra data of a document
//! ([`crate::world::Document::extra`]) never crosses the wire.
//!
//! Terrain and the mirrored simulation run state are part of the world. A
//! document's finite terrain regions and its current [`crate::world::SimState`]
//! arrive with [`s2c::ServerToClient::NewDocument`]; tile edits, region
//! additions/removals and simulation-state changes are ordinary world updates.
//! Messages carry no revisions: they are applied in order. The protocol is
//! pre-release: [`PROTOCOL_VERSION`] stays at 1 while layouts may still change.

use std::{collections::HashMap, marker::PhantomData};

use ccineud_util::id::Id;
use ccineud_util::io::{Decode, Encode, Error as CodecError, Read, Write};

use crate::registry::{L10nKey, RegistryKey};
use crate::world::{Element, Line, LineGroup, Net};

pub mod buffer;
pub mod c2s;
pub mod element;
pub mod s2c;

/// Wire protocol version of both directions.
///
/// The server compares the client's `Hello.protocol_version` against this value
/// and closes the session with `Fatal` on a mismatch. Pre-alpha: there are no
/// released clients or saves, so the value stays at 1 until the first stable
/// release even when the layout changes.
pub const PROTOCOL_VERSION: u16 = 1;

/// Correlation key of one client request.
///
/// The client allocates the value in its own per-session counter when it turns a
/// user action into a request and the server echoes it in the single reply.
/// Main never stores or deduplicates request ids: a duplicated request is
/// applied twice, so clients must not retry automatically.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(u64);

impl RequestId {
    /// Builds a request identity from a raw counter value.
    #[inline]
    pub const fn new(index: u64) -> RequestId {
        RequestId(index)
    }

    /// Raw counter value.
    #[inline]
    pub const fn index(self) -> u64 {
        self.0
    }
}

impl Encode for RequestId {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.0.encode(sink)
    }
}

impl Decode for RequestId {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(RequestId::new(u64::decode(source)?))
    }
}

/// One loaded content pack as announced to a client.
///
/// The name is a stable key: document creation names the pack, never an index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentPackInfo {
    /// Stable pack name.
    pub name: Box<str>,
    /// Stable key of the preset used when `NewDocument` does not name one, if
    /// the pack has a default. `None` means the pack requires an explicit
    /// preset.
    pub default_preset: Option<Box<str>>,
}

/// The content packs a server can create documents from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentCatalog {
    /// Packs in provider order.
    pub packs: Vec<ContentPackInfo>,
}

/// One map preset of one content pack.
///
/// Preset keys are stable within their pack and are what
/// [`crate::proto::c2s::WorkspaceCommand::NewDocument`] carries; a
/// `RegistryId<MapPreset>` never crosses the wire before the document exists.
/// The display name is a stable resource key: the client resolves it against its
/// global resource pack, because the server does not own localization data.
#[derive(Clone, Debug, PartialEq)]
pub struct PresetInfo {
    /// Stable key inside the pack's map-preset registry.
    pub key: Box<str>,
    /// Stable resource key of the localized display name.
    pub name: RegistryKey<L10nKey>,
    /// Edge length of one terrain tile in metres.
    pub tile_size_m: f32,
}

/// A wire reference to one object of any type.
///
/// Used only in replies that report objects created by a request; the request
/// index lets a client match a created object back to the request that made it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ObjRef {
    /// A world net.
    Net(ObjId<Net>),
    /// An element instance.
    Element(ObjId<Element>),
    /// A line instance.
    Line(ObjId<Line>),
    /// A manual line group.
    LineGroup(ObjId<LineGroup>),
}

/// One object created by a request, tagged with its request index.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct CreatedObject {
    /// Index of the [`crate::proto::c2s::WorkspaceCommand::DocumentRequest`]
    /// list item that created the object. Several objects may share one index.
    pub request_index: u32,
    /// The new object's wire identity.
    pub object: ObjRef,
}

/// Identity of one object inside one document, stable across both replicas.
///
/// Unlike [`Id`], an `ObjId` is never reused. Removing an object retires its
/// identity forever, and a later object inserted into the same arena slot gets a
/// new one. A stale update therefore names no object and is rejected instead of
/// silently editing whatever now occupies the old slot.
///
/// `T` is only a type tag: it neither owns nor borrows the object and imposes no
/// bounds on it.
pub struct ObjId<T> {
    index: u64,
    marker: PhantomData<fn() -> T>,
}

impl<T> ObjId<T> {
    /// Builds an identity from a raw counter value.
    #[inline]
    pub const fn new(index: u64) -> ObjId<T> {
        ObjId {
            index,
            marker: PhantomData,
        }
    }

    /// Raw counter value.
    #[inline]
    pub const fn index(self) -> u64 {
        self.index
    }
}

impl<T> Clone for ObjId<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ObjId<T> {}

impl<T> PartialEq for ObjId<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl<T> Eq for ObjId<T> {}

impl<T> PartialOrd for ObjId<T> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for ObjId<T> {
    #[inline]
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.index.cmp(&other.index)
    }
}

impl<T> std::hash::Hash for ObjId<T> {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

impl<T> std::fmt::Debug for ObjId<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ObjId").field(&self.index).finish()
    }
}

impl<T> Encode for ObjId<T> {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.index.encode(sink)
    }
}

impl<T> Decode for ObjId<T> {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(ObjId::new(u64::decode(source)?))
    }
}

/// Translation between wire identities and the local arena slots of one object
/// type in one document replica.
///
/// Main allocates every identity: `next` is the first value it has not handed
/// out, and [`ObjIdMap::allocate_id`] is only called on the authoritative side.
/// Render never allocates; it only [`ObjIdMap::bind`]s identities received in a
/// [`crate::proto::s2c::ServerToClient::DocumentUpdate`].
///
/// An identity is handed out once and never again. `bound` is one past the
/// highest identity that was ever bound: an incoming identity below `bound`
/// names an object that is gone, while one at or above it may still be fresh.
/// `id_to_objid` is indexed by local slot and `objid_to_id` resolves an incoming
/// identity; a removed object appears in neither map, so a stale identity does
/// not resolve.
///
/// The map is runtime-only. It is not stored in [`crate::world::World`], not
/// saved, not sent and not encoded; see [`DocumentIds`] for the per-document
/// aggregate. `next` is meaningful only on main, so equality ignores it.
#[derive(Clone, Debug)]
pub struct ObjIdMap<T> {
    /// First identity that has not been handed out.
    next: u64,
    /// One past the highest identity ever bound; anything below is retired.
    bound: u64,
    /// Identity of the object in each local slot.
    id_to_objid: Vec<Option<ObjId<T>>>,
    /// Local slot of each live identity.
    objid_to_id: HashMap<ObjId<T>, Id<T>>,
}

impl<T> PartialEq for ObjIdMap<T> {
    fn eq(&self, other: &Self) -> bool {
        self.bound == other.bound
            && self.id_to_objid == other.id_to_objid
            && self.objid_to_id == other.objid_to_id
    }
}

impl<T> ObjIdMap<T> {
    /// An empty map whose first identity is zero.
    pub fn new() -> ObjIdMap<T> {
        ObjIdMap {
            next: 0,
            bound: 0,
            id_to_objid: Vec::new(),
            objid_to_id: HashMap::new(),
        }
    }

    /// Hands out a fresh identity for an object that is about to be inserted.
    ///
    /// Only main calls this; it is the single allocator for both `ObjId` and
    /// `DocId`. The identity is never handed out again, even if the object is
    /// never created.
    pub fn allocate_id(&mut self) -> ObjId<T> {
        let id = ObjId::new(self.next);
        self.next += 1;
        id
    }

    /// Whether a received identity can still be bound to a new object.
    ///
    /// An identity at or above `bound` is fresh; a lower one was already bound
    /// and is retired. Render uses this to reject a duplicate or reordered
    /// authoritative update.
    pub fn is_fresh(&self, obj: ObjId<T>) -> bool {
        obj.index() >= self.bound && !self.objid_to_id.contains_key(&obj)
    }

    /// Binds the local slot of an inserted object to its wire identity.
    ///
    /// Main calls this after allocating; render calls it with the identity from
    /// an authoritative update. Precondition: [`ObjIdMap::is_fresh`]. The
    /// identity is retired: no later object can receive it.
    pub fn bind(&mut self, id: Id<T>, obj: ObjId<T>) {
        let slot = id.index() as usize;
        if self.id_to_objid.len() <= slot {
            self.id_to_objid.resize(slot + 1, None);
        }
        if let Some(previous) = self.id_to_objid[slot].replace(obj) {
            self.objid_to_id.remove(&previous);
        }
        self.objid_to_id.insert(obj, id);
        self.bound = self.bound.max(obj.index().saturating_add(1));
    }

    /// Drops the binding of a removed object. The slot may be reused; the
    /// identity is retired.
    pub fn remove(&mut self, id: Id<T>) -> Option<ObjId<T>> {
        let slot = id.index() as usize;
        let obj = self.id_to_objid.get_mut(slot)?.take()?;
        self.objid_to_id.remove(&obj);
        Some(obj)
    }

    /// Local slot a wire identity resolves to.
    pub fn resolve(&self, obj: ObjId<T>) -> Option<Id<T>> {
        self.objid_to_id.get(&obj).copied()
    }

    /// Wire identity of a local slot.
    pub fn identity(&self, id: Id<T>) -> Option<ObjId<T>> {
        self.id_to_objid
            .get(id.index() as usize)
            .and_then(|entry| *entry)
    }

    /// Visits every bound pair in slot order.
    pub fn iter(&self) -> impl Iterator<Item = (Id<T>, ObjId<T>)> + '_ {
        self.id_to_objid
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry.map(|obj| (Id::new(index as u32), obj)))
    }
}

impl<T> Default for ObjIdMap<T> {
    fn default() -> ObjIdMap<T> {
        ObjIdMap::new()
    }
}

/// Runtime translation tables of one document replica.
///
/// Main keeps the authoritative aggregate in its document runtime and allocates
/// every identity; a render replica keeps its own and fills it by binding the
/// identities received in the `DocumentUpdate` stream. The value is
/// session-only: it is not stored in [`crate::world::World`], not saved and not
/// sent. Wire identities are never reused, so a replica never needs a shared
/// hash to detect a stale reference.
#[derive(Clone, Debug, Default)]
pub struct DocumentIds {
    /// Identity map of the document's world nets.
    pub nets: ObjIdMap<Net>,
    /// Identity map of the document's elements.
    pub elements: ObjIdMap<Element>,
    /// Identity map of the document's lines.
    pub lines: ObjIdMap<Line>,
    /// Identity map of the document's manual line groups.
    pub line_groups: ObjIdMap<LineGroup>,
}

impl DocumentIds {
    /// Empty tables; the first identity of each type is zero.
    pub fn new() -> DocumentIds {
        DocumentIds {
            nets: ObjIdMap::new(),
            elements: ObjIdMap::new(),
            lines: ObjIdMap::new(),
            line_groups: ObjIdMap::new(),
        }
    }

    /// Local slot of a wire net identity.
    pub fn resolve_net(&self, net: ObjId<Net>) -> Option<Id<Net>> {
        self.nets.resolve(net)
    }

    /// Local slot of a wire element identity.
    pub fn resolve_element(&self, element: ObjId<Element>) -> Option<Id<Element>> {
        self.elements.resolve(element)
    }

    /// Local slot of a wire line identity.
    pub fn resolve_line(&self, line: ObjId<Line>) -> Option<Id<Line>> {
        self.lines.resolve(line)
    }

    /// Wire identity of a local net slot.
    pub fn identity_net(&self, net: Id<Net>) -> Option<ObjId<Net>> {
        self.nets.identity(net)
    }

    /// Wire identity of a local element slot.
    pub fn identity_element(&self, element: Id<Element>) -> Option<ObjId<Element>> {
        self.elements.identity(element)
    }

    /// Wire identity of a local line slot.
    pub fn identity_line(&self, line: Id<Line>) -> Option<ObjId<Line>> {
        self.lines.identity(line)
    }

    /// Local slot of a wire line-group identity.
    pub fn resolve_line_group(&self, group: ObjId<LineGroup>) -> Option<Id<LineGroup>> {
        self.line_groups.resolve(group)
    }

    /// Wire identity of a local line-group slot.
    pub fn identity_line_group(&self, group: Id<LineGroup>) -> Option<ObjId<LineGroup>> {
        self.line_groups.identity(group)
    }
}

#[cfg(test)]
mod tests {
    use super::RequestId;
    use ccineud_util::io::{Decode, Encode};

    #[test]
    fn request_ids_round_trip() {
        let mut bytes = Vec::new();
        RequestId::new(42).encode(&mut bytes).unwrap();
        let mut source = &bytes[..];
        assert_eq!(RequestId::decode(&mut source).unwrap(), RequestId::new(42));
    }
}

/// Round-trip checks of the wire messages: every value is encoded, decoded and
/// encoded again, and the two byte strings must match. `ServerToClient` has no
/// `PartialEq`, so bytes are the observable.
#[cfg(test)]
mod wire_tests {
    use super::buffer::{ChannelBuffer, ChannelError, PacketLimits};
    use super::c2s::{ClientToServer, SimCommand, WorkspaceCommand};
    use super::element::{WaypointRef, WorldUpdate, WorldUpdateRequest};
    use super::s2c::{
        CommandResult, DiagnosticWire, DocumentDelta, Frame, FrameColumn, FrameTarget, SaveOutcome,
        ServerToClient, Severity,
    };
    use super::{
        ContentPackInfo, CreatedObject, ObjId, ObjIdMap, ObjRef, PresetInfo, RequestId,
        PROTOCOL_VERSION,
    };
    use crate::expression::Value;
    use crate::math::{SchematicPlacement, Transform, Vec3};
    use crate::registry::element::ElementDef;
    use crate::registry::line::LineDef;
    use crate::registry::tile::TileStateId;
    use crate::registry::{L10nKey, RegistryId, RegistryKey};
    use crate::world::terrain::{TerrainRegion, TileEdit};
    use crate::world::{DocId, DocumentStatus, Element, Line, LineGroup, Net, SimState};
    use ccineud_util::id::Id;
    use ccineud_util::io::{Decode, Encode, Error as CodecError};
    use ccineud_util::math::Vec2;
    use ccineud_util::str::Str;

    fn check_round_trip<T: Encode + Decode>(value: &T) {
        let bytes = value.to_bytes().unwrap();
        let decoded = T::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.to_bytes().unwrap(), bytes);
    }

    fn transform() -> Transform {
        Transform {
            pos: Vec3::new(1.0, 2.0, 3.0),
            yaw: 0.5,
            scale: 2.0,
        }
    }

    fn schematic() -> SchematicPlacement {
        SchematicPlacement {
            pos: Vec2::new(4.0, -1.5),
            yaw: 0.25,
        }
    }

    fn text(value: &str) -> Str {
        Str::Dynamic(value.into())
    }

    #[test]
    fn client_to_server_variants_round_trip() {
        let messages = [
            ClientToServer::Hello {
                protocol_version: PROTOCOL_VERSION,
            },
            ClientToServer::ListPresets {
                request: RequestId::new(1),
                pack: "builtin".into(),
            },
            ClientToServer::OpenDocument {
                request: RequestId::new(2),
                path: "saves/a.ce".into(),
            },
            ClientToServer::Command {
                request: RequestId::new(3),
                command: WorkspaceCommand::NewDocument {
                    name: Some(text("first")),
                    pack: "builtin".into(),
                    preset: Some("flat".into()),
                },
            },
            ClientToServer::Command {
                request: RequestId::new(4),
                command: WorkspaceCommand::CloseDocument { doc: DocId::new(7) },
            },
            ClientToServer::Command {
                request: RequestId::new(5),
                command: WorkspaceCommand::DocumentRequest {
                    doc: DocId::new(7),
                    request: vec![
                        WorldUpdateRequest::RemoveLine {
                            line: ObjId::new(2),
                        },
                        WorldUpdateRequest::Disconnect {
                            element: ObjId::new(1),
                            port: 3,
                        },
                    ],
                },
            },
            ClientToServer::Command {
                request: RequestId::new(6),
                command: WorkspaceCommand::Simulation {
                    doc: DocId::new(7),
                    command: SimCommand::Run,
                },
            },
            ClientToServer::Command {
                request: RequestId::new(7),
                command: WorkspaceCommand::RequestFrame { doc: DocId::new(7) },
            },
            ClientToServer::Save {
                request: RequestId::new(8),
                doc: DocId::new(7),
                path: Some("saves/a.ce".into()),
            },
            ClientToServer::Save {
                request: RequestId::new(9),
                doc: DocId::new(7),
                path: None,
            },
            ClientToServer::Ping { nonce: 0x1234_5678 },
            ClientToServer::ListSaves {
                request: RequestId::new(10),
            },
        ];
        for message in &messages {
            check_round_trip(message);
        }

        assert!(matches!(
            ClientToServer::from_bytes(&[7]),
            Err(CodecError::Malformed)
        ));
    }

    #[test]
    fn workspace_and_simulation_command_variants_round_trip() {
        let commands = [
            WorkspaceCommand::NewDocument {
                name: None,
                pack: "builtin".into(),
                preset: None,
            },
            WorkspaceCommand::CloseDocument { doc: DocId::new(0) },
            WorkspaceCommand::DocumentRequest {
                doc: DocId::new(0),
                request: vec![],
            },
            WorkspaceCommand::Simulation {
                doc: DocId::new(0),
                command: SimCommand::CancelStep,
            },
            WorkspaceCommand::RequestFrame { doc: DocId::new(0) },
        ];
        for command in &commands {
            check_round_trip(command);
        }

        assert!(matches!(
            WorkspaceCommand::from_bytes(&[5]),
            Err(CodecError::Malformed)
        ));
    }

    #[test]
    fn simulation_command_variants_round_trip() {
        let commands = [
            SimCommand::Run,
            SimCommand::Pause,
            SimCommand::Step { seconds: 2.5 },
            SimCommand::CancelStep,
            SimCommand::SetStartTime { seconds: 3600.0 },
        ];
        for command in &commands {
            check_round_trip(command);
        }
        assert!(matches!(
            SimCommand::from_bytes(&[5]),
            Err(CodecError::Malformed)
        ));
    }

    #[test]
    fn world_update_variants_round_trip() {
        let updates = [
            WorldUpdate::NewElement {
                proto: RegistryId::<ElementDef>::new(0),
                transform: transform(),
                schematic: schematic(),
                element: ObjId::<Element>::new(0),
            },
            WorldUpdate::ElementName {
                element: ObjId::new(1),
                name: text("gen"),
            },
            WorldUpdate::ElementParam {
                element: ObjId::new(1),
                index: 2,
                value: Value::F64(50.0),
            },
            WorldUpdate::ElementMoved {
                element: ObjId::new(1),
                transform: transform(),
            },
            WorldUpdate::ElementSchematic {
                element: ObjId::new(1),
                placement: schematic(),
            },
            WorldUpdate::LineSchematic {
                line: ObjId::new(2),
                bends: vec![Vec2::new(0.0, 0.0), Vec2::new(3.0, 4.0)],
            },
            WorldUpdate::LineName {
                line: ObjId::new(2),
                name: text("l1"),
            },
            WorldUpdate::NewLineGroup {
                group: ObjId::<LineGroup>::new(0),
                name: text("g1"),
            },
            WorldUpdate::LineGroupRemoved {
                group: ObjId::new(0),
            },
            WorldUpdate::LineGroupName {
                group: ObjId::new(0),
                name: text("g2"),
            },
            WorldUpdate::LineGroupSet {
                line: ObjId::<Line>::new(2),
                group: Some(ObjId::new(0)),
            },
            WorldUpdate::LineGroupSet {
                line: ObjId::new(2),
                group: None,
            },
            WorldUpdate::ElementRemoved {
                element: ObjId::new(1),
            },
            WorldUpdate::NewLine {
                proto: RegistryId::<LineDef>::new(0),
                from_element: ObjId::new(0),
                from_port: 1,
                to_element: ObjId::new(1),
                to_port: 2,
                waypoints: vec![WaypointRef {
                    element: ObjId::new(0),
                    waypoint: 3,
                }],
                params: vec![Value::I32(-3), Value::Bool(true)],
                name: text("l1"),
                schematic: vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 1.0)],
                group: Some(ObjId::new(0)),
                line: ObjId::<Line>::new(2),
            },
            WorldUpdate::LineParam {
                line: ObjId::new(2),
                index: 0,
                value: Value::Text("x".into()),
            },
            WorldUpdate::LineAttachStart {
                line: ObjId::new(2),
                element: ObjId::new(0),
                port: 1,
            },
            WorldUpdate::LineAttachEnd {
                line: ObjId::new(2),
                element: ObjId::new(1),
                port: 2,
            },
            WorldUpdate::LineInsertWaypoint {
                line: ObjId::new(2),
                waypoint: WaypointRef {
                    element: ObjId::new(1),
                    waypoint: 0,
                },
                prev: None,
                next: Some(WaypointRef {
                    element: ObjId::new(0),
                    waypoint: 3,
                }),
            },
            WorldUpdate::LineDeleteWaypoint {
                line: ObjId::new(2),
                waypoint: WaypointRef {
                    element: ObjId::new(1),
                    waypoint: 0,
                },
            },
            WorldUpdate::LineRemoved {
                line: ObjId::new(2),
            },
            WorldUpdate::TerrainRegionRemoved {
                origin: Vec2::new(-3, 4),
            },
            WorldUpdate::SetTiles {
                tiles: vec![TileEdit {
                    pos: Vec2::new(1, 2),
                    state: TileStateId::new(3),
                }],
            },
            WorldUpdate::NewNet {
                net: ObjId::<Net>::new(0),
            },
            WorldUpdate::DeleteNet { net: ObjId::new(0) },
            WorldUpdate::Connect {
                element: ObjId::new(0),
                port: 2,
                net: ObjId::new(0),
            },
            WorldUpdate::Disconnect {
                element: ObjId::new(0),
                port: 2,
            },
        ];
        for update in &updates {
            check_round_trip(update);
        }
        assert!(matches!(
            WorldUpdate::from_bytes(&[26]),
            Err(CodecError::Malformed)
        ));
    }

    #[test]
    fn world_update_request_variants_round_trip() {
        let requests = [
            WorldUpdateRequest::NewElement {
                proto: RegistryId::<ElementDef>::new(0),
                transform: transform(),
                schematic: schematic(),
                name: Some(text("gen")),
                params: vec![Value::U32(7)],
            },
            WorldUpdateRequest::NewLine {
                proto: RegistryId::<LineDef>::new(0),
                from_element: ObjId::new(0),
                from_port: 1,
                to_element: ObjId::new(1),
                to_port: 2,
                waypoints: vec![WaypointRef {
                    element: ObjId::new(0),
                    waypoint: 1,
                }],
                params: vec![],
                name: None,
                schematic: Some(vec![Vec2::new(0.0, 0.0), Vec2::new(2.0, 2.0)]),
                group: None,
            },
            WorldUpdateRequest::SetElementSchematic {
                element: ObjId::new(0),
                placement: schematic(),
            },
            WorldUpdateRequest::SetLineSchematic {
                line: ObjId::new(2),
                bends: None,
            },
            WorldUpdateRequest::RenameLine {
                line: ObjId::new(2),
                name: text("l1"),
            },
            WorldUpdateRequest::NewLineGroup {
                name: Some(text("g1")),
            },
            WorldUpdateRequest::RemoveLineGroup {
                group: ObjId::<LineGroup>::new(0),
            },
            WorldUpdateRequest::RenameLineGroup {
                group: ObjId::new(0),
                name: text("g2"),
            },
            WorldUpdateRequest::SetLineGroup {
                line: ObjId::<Line>::new(2),
                group: Some(ObjId::new(0)),
            },
            WorldUpdateRequest::MoveElement {
                element: ObjId::new(0),
                transform: transform(),
            },
            WorldUpdateRequest::RenameElement {
                element: ObjId::new(0),
                name: text("gen"),
            },
            WorldUpdateRequest::SetElementParam {
                element: ObjId::new(0),
                index: 1,
                value: Value::F64(1.0),
            },
            WorldUpdateRequest::RemoveElement {
                element: ObjId::new(0),
            },
            WorldUpdateRequest::SetLineParam {
                line: ObjId::new(2),
                index: 1,
                value: Value::F64(2.0),
            },
            WorldUpdateRequest::AttachLineStart {
                line: ObjId::new(2),
                element: ObjId::new(0),
                port: 1,
            },
            WorldUpdateRequest::AttachLineEnd {
                line: ObjId::new(2),
                element: ObjId::new(1),
                port: 2,
            },
            WorldUpdateRequest::InsertWaypoint {
                line: ObjId::new(2),
                waypoint: WaypointRef {
                    element: ObjId::new(1),
                    waypoint: 0,
                },
                prev: Some(WaypointRef {
                    element: ObjId::new(0),
                    waypoint: 1,
                }),
                next: None,
            },
            WorldUpdateRequest::DeleteWaypoint {
                line: ObjId::new(2),
                waypoint: WaypointRef {
                    element: ObjId::new(1),
                    waypoint: 0,
                },
            },
            WorldUpdateRequest::RemoveLine {
                line: ObjId::new(2),
            },
            WorldUpdateRequest::ConnectElement {
                element1: ObjId::new(0),
                port1: 1,
                element2: ObjId::new(1),
                port2: 2,
            },
            WorldUpdateRequest::Disconnect {
                element: ObjId::new(0),
                port: 1,
            },
            WorldUpdateRequest::RemoveTerrainRegion {
                origin: Vec2::new(5, -6),
            },
            WorldUpdateRequest::SetTiles {
                tiles: vec![TileEdit {
                    pos: Vec2::new(0, 0),
                    state: TileStateId::new(1),
                }],
            },
        ];
        for request in &requests {
            check_round_trip(request);
        }
        assert!(matches!(
            WorldUpdateRequest::from_bytes(&[24]),
            Err(CodecError::Malformed)
        ));
    }

    /// `NewDocument` embeds the document's behavior pack and its finite terrain.
    #[cfg(feature = "content")]
    #[test]
    fn new_document_round_trips() {
        use crate::content::{BuiltinContent, ContentSource};
        use crate::world::terrain::Terrain;

        let behavior = BuiltinContent::new().build().unwrap();
        let message = ServerToClient::NewDocument {
            doc: DocId::new(0),
            behavior,
            terrain: Terrain::new(10.0),
            sim: SimState::new(),
            title: text("untitled 1"),
            path: Some(text("saves/a.ce")),
            dirty: true,
        };
        check_round_trip(&message);
    }

    /// [`TerrainRegion`]s travel in world updates and in region requests.
    #[test]
    fn terrain_region_updates_round_trip() {
        use ccineud_util::palette::PalettedContainer;

        let region = TerrainRegion {
            origin: Vec2::new(0, 0),
            size: Vec2::new(2, 2),
            tiles: PalettedContainer::new(4, TileStateId::new(1)),
        };
        check_round_trip(&WorldUpdate::NewTerrainRegion {
            region: region.clone(),
        });
        check_round_trip(&WorldUpdateRequest::NewTerrainRegion { region });
    }

    #[test]
    fn server_to_client_variants_round_trip() {
        let messages = [
            ServerToClient::Welcome,
            ServerToClient::ContentCatalog {
                packs: vec![
                    ContentPackInfo {
                        name: "builtin".into(),
                        default_preset: Some("flat".into()),
                    },
                    ContentPackInfo {
                        name: "other".into(),
                        default_preset: None,
                    },
                ],
            },
            ServerToClient::PresetList {
                request: RequestId::new(1),
                pack: "builtin".into(),
                presets: vec![PresetInfo {
                    key: "flat".into(),
                    name: RegistryKey::<L10nKey>::from_lit("l10n.preset.flat"),
                    tile_size_m: 10.0,
                }],
                error: None,
            },
            ServerToClient::PresetList {
                request: RequestId::new(2),
                pack: "gone".into(),
                presets: vec![],
                error: Some("no such pack".into()),
            },
            ServerToClient::CommandResult {
                request: RequestId::new(3),
                result: CommandResult::Applied {
                    doc: Some(DocId::new(0)),
                    created: vec![CreatedObject {
                        request_index: 0,
                        object: ObjRef::Element(ObjId::new(4)),
                    }],
                },
            },
            ServerToClient::CommandResult {
                request: RequestId::new(4),
                result: CommandResult::PartiallyApplied {
                    doc: None,
                    created: vec![],
                    failed_request: 2,
                    code: 9,
                    message: "unknown identity".into(),
                },
            },
            ServerToClient::CommandResult {
                request: RequestId::new(5),
                result: CommandResult::Rejected {
                    doc: Some(DocId::new(1)),
                    code: 0,
                    message: "rejected".into(),
                },
            },
            ServerToClient::DocumentUpdate {
                doc: DocId::new(0),
                update: DocumentDelta::World(WorldUpdate::DeleteNet { net: ObjId::new(1) }),
            },
            ServerToClient::DocumentUpdate {
                doc: DocId::new(0),
                update: DocumentDelta::Meta {
                    title: text("doc"),
                    path: None,
                    dirty: true,
                },
            },
            ServerToClient::DocumentUpdate {
                doc: DocId::new(0),
                update: DocumentDelta::Sim(SimState {
                    status: DocumentStatus::Running,
                    time: 1.5,
                    start_time_of_day: 21600.0,
                    steps_per_tick: 10,
                }),
            },
            ServerToClient::CloseDocument { doc: DocId::new(0) },
            ServerToClient::Diagnostics {
                doc: DocId::new(0),
                list: vec![
                    DiagnosticWire {
                        severity: Severity::Critical,
                        code: 3,
                        message: "over limit".into(),
                        time: 0.25,
                        target: Some(FrameTarget::Line(ObjId::new(2))),
                    },
                    DiagnosticWire {
                        severity: Severity::Normal,
                        code: 1,
                        message: "ok".into(),
                        time: 0.0,
                        target: None,
                    },
                ],
            },
            ServerToClient::Saved {
                request: RequestId::new(6),
                doc: DocId::new(0),
                outcome: SaveOutcome {
                    ok: true,
                    code: 0,
                    path: Some("saves/a.ce".into()),
                    message: None,
                },
            },
            ServerToClient::Saved {
                request: RequestId::new(7),
                doc: DocId::new(0),
                outcome: SaveOutcome {
                    ok: false,
                    code: 8,
                    path: None,
                    message: Some("io error".into()),
                },
            },
            ServerToClient::Fatal {
                code: 2,
                message: "unknown message".into(),
            },
            ServerToClient::Pong { nonce: 99 },
            ServerToClient::Frame {
                doc: DocId::new(0),
                frame: Box::new(Frame {
                    time: 0.1,
                    columns: vec![
                        FrameColumn {
                            target: FrameTarget::Element(ObjId::new(0)),
                            terminal_count: 2,
                            values: vec![
                                1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0,
                            ],
                        },
                        FrameColumn {
                            target: FrameTarget::Net(ObjId::new(1)),
                            terminal_count: 0,
                            values: vec![],
                        },
                    ],
                }),
            },
            ServerToClient::OpenFailed {
                request: RequestId::new(8),
                path: "saves/missing.ce".into(),
                code: 7,
                message: "not found".into(),
            },
            ServerToClient::SaveList {
                request: RequestId::new(9),
                paths: vec!["saves/a.ce".to_owned(), "saves/b-2.ce".to_owned()],
                error: None,
            },
            ServerToClient::SaveList {
                request: RequestId::new(10),
                paths: Vec::new(),
                error: Some("io error".into()),
            },
        ];
        for message in &messages {
            check_round_trip(message);
        }
        assert!(matches!(
            ServerToClient::from_bytes(&[14]),
            Err(CodecError::Malformed)
        ));
    }

    #[test]
    fn frame_columns_must_match_the_terminal_count() {
        let mut bytes = Vec::new();
        0u8.encode(&mut bytes).unwrap();
        ObjId::<Element>::new(1).encode(&mut bytes).unwrap();
        2u32.encode(&mut bytes).unwrap();
        vec![0.0f64; 6].encode(&mut bytes).unwrap();
        assert!(matches!(
            FrameColumn::from_bytes(&bytes),
            Err(CodecError::Malformed)
        ));

        let valid = FrameColumn {
            target: FrameTarget::Element(ObjId::new(1)),
            terminal_count: 2,
            values: vec![0.0; 12],
        };
        check_round_trip(&valid);
    }

    #[test]
    fn channel_buffer_round_trips_a_frame() {
        let mut sender = ChannelBuffer::new();
        sender.write(ClientToServer::Ping { nonce: 11 }).unwrap();
        assert!(sender.outbox_len() > 4);
        let outbox = sender.take_outbox();
        assert_eq!(sender.outbox_len(), 0);
        let payload_len = outbox.len() as u32 - 4;
        assert_eq!(&outbox[..4], payload_len.to_le_bytes().as_slice());

        for chunk in 1..=outbox.len() {
            let mut receiver = ChannelBuffer::new();
            let mut messages = Vec::new();
            for part in outbox.chunks(chunk) {
                messages.extend(receiver.on_data::<ClientToServer>(part).unwrap());
            }
            assert_eq!(messages.len(), 1, "stream fed in chunks of {chunk}");
            assert!(matches!(messages[0], ClientToServer::Ping { nonce: 11 }));
        }
    }

    #[test]
    fn channel_buffer_enforces_its_limits() {
        let payload_len = ClientToServer::Ping { nonce: 0 }.to_bytes().unwrap().len();
        let frame_len = 4 + payload_len;

        let mut small_packet = ChannelBuffer::with_limits(PacketLimits {
            max_packet_bytes: payload_len - 1,
            max_outbox_bytes: 0,
        });
        assert_eq!(
            small_packet.write(ClientToServer::Ping { nonce: 0 }),
            Err(ChannelError::PacketTooLarge)
        );
        assert_eq!(small_packet.outbox_len(), 0);

        let mut small_outbox = ChannelBuffer::with_limits(PacketLimits {
            max_packet_bytes: payload_len,
            max_outbox_bytes: frame_len - 1,
        });
        assert_eq!(
            small_outbox.write(ClientToServer::Ping { nonce: 0 }),
            Err(ChannelError::OutboxFull)
        );
        assert_eq!(small_outbox.outbox_len(), 0);

        let mut exact = ChannelBuffer::with_limits(PacketLimits {
            max_packet_bytes: payload_len,
            max_outbox_bytes: frame_len,
        });
        assert_eq!(exact.write(ClientToServer::Ping { nonce: 0 }), Ok(()));
        assert_eq!(exact.outbox_len(), frame_len);
        assert_eq!(
            exact.write(ClientToServer::Ping { nonce: 0 }),
            Err(ChannelError::OutboxFull)
        );
        exact.take_outbox();
        assert_eq!(exact.outbox_len(), 0);
        assert_eq!(exact.write(ClientToServer::Ping { nonce: 0 }), Ok(()));
    }

    #[test]
    fn channel_buffer_rejects_malformed_payloads() {
        let mut buffer = ChannelBuffer::new();
        let mut stream = Vec::new();
        ccineud_util::packet::write_packet(&mut stream, &[13]).unwrap();
        assert!(matches!(
            buffer.on_data::<ClientToServer>(&stream),
            Err(ChannelError::Malformed)
        ));
    }

    #[test]
    fn obj_id_map_retires_identities() {
        let mut map = ObjIdMap::<Element>::new();
        let first = map.allocate_id();
        assert!(map.is_fresh(first));
        map.bind(Id::new(0), first);
        assert_eq!(map.identity(Id::new(0)), Some(first));
        assert_eq!(map.resolve(first), Some(Id::new(0)));
        assert!(!map.is_fresh(first));

        assert_eq!(map.remove(Id::new(0)), Some(first));
        assert_eq!(map.remove(Id::new(0)), None);
        assert_eq!(map.resolve(first), None);
        assert_eq!(map.identity(Id::new(0)), None);

        let second = map.allocate_id();
        map.bind(Id::new(0), second);
        assert_eq!(map.identity(Id::new(0)), Some(second));
        assert_eq!(map.iter().collect::<Vec<_>>(), vec![(Id::new(0), second)]);
        assert!(!map.is_fresh(first));
        assert!(!map.is_fresh(second));

        let third = map.allocate_id();
        assert!(!map.is_fresh(second));
        assert!(map.is_fresh(third));
        map.bind(Id::new(3), third);
        assert_eq!(map.identity(Id::new(3)), Some(third));
        assert_eq!(map.identity(Id::new(1)), None);
        assert_eq!(map.iter().count(), 2);
    }
}

/// Encoded in declaration order: `name`, `default_preset`.
impl Encode for ContentPackInfo {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.name.as_ref().encode(sink)?;
        match &self.default_preset {
            None => 0u8.encode(sink),
            Some(key) => {
                1u8.encode(sink)?;
                key.as_ref().encode(sink)
            }
        }
    }
}

impl Decode for ContentPackInfo {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(ContentPackInfo {
            name: String::decode(source)?.into_boxed_str(),
            default_preset: Option::<String>::decode(source)?.map(String::into_boxed_str),
        })
    }
}

impl Encode for ContentCatalog {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.packs.encode(sink)
    }
}

impl Decode for ContentCatalog {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(ContentCatalog {
            packs: Vec::decode(source)?,
        })
    }
}

impl Encode for PresetInfo {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.key.as_ref().encode(sink)?;
        self.name.encode(sink)?;
        self.tile_size_m.encode(sink)
    }
}

impl Decode for PresetInfo {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(PresetInfo {
            key: String::decode(source)?.into_boxed_str(),
            name: RegistryKey::decode(source)?,
            tile_size_m: f32::decode(source)?,
        })
    }
}

impl Encode for ObjRef {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        match self {
            ObjRef::Net(obj) => {
                0u8.encode(sink)?;
                obj.encode(sink)
            }
            ObjRef::Element(obj) => {
                1u8.encode(sink)?;
                obj.encode(sink)
            }
            ObjRef::Line(obj) => {
                2u8.encode(sink)?;
                obj.encode(sink)
            }
            ObjRef::LineGroup(obj) => {
                3u8.encode(sink)?;
                obj.encode(sink)
            }
        }
    }
}

impl Decode for ObjRef {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(ObjRef::Net(ObjId::decode(source)?)),
            1 => Ok(ObjRef::Element(ObjId::decode(source)?)),
            2 => Ok(ObjRef::Line(ObjId::decode(source)?)),
            3 => Ok(ObjRef::LineGroup(ObjId::decode(source)?)),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// Writes an optional owned string with the shared `Option` tag.
///
/// `ccineud_util::io` has no `Encode` implementation for `Box<str>`, so the
/// tagged form is written by hand.
pub(crate) fn encode_opt_str<W: Write + ?Sized>(
    value: Option<&str>,
    sink: &mut W,
) -> Result<(), CodecError<W::Err>> {
    match value {
        None => 0u8.encode(sink),
        Some(text) => {
            1u8.encode(sink)?;
            text.encode(sink)
        }
    }
}

/// Reads an optional owned string written by [`encode_opt_str`].
pub(crate) fn decode_opt_str<R: Read + ?Sized>(
    source: &mut R,
) -> Result<Option<Box<str>>, CodecError<R::Err>> {
    Ok(Option::<String>::decode(source)?.map(String::into_boxed_str))
}

impl Encode for CreatedObject {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.request_index.encode(sink)?;
        self.object.encode(sink)
    }
}

impl Decode for CreatedObject {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(CreatedObject {
            request_index: u32::decode(source)?,
            object: ObjRef::decode(source)?,
        })
    }
}
