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
//! `Ping` is answered by its `Pong` nonce instead). A reply says only whether the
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
//! Messages carry no revisions: they are applied in order.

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
        let _ = (id, obj);
        todo!("grow id_to_objid, record both directions and advance the counters")
    }

    /// Drops the binding of a removed object. The slot may be reused; the
    /// identity is retired.
    pub fn remove(&mut self, id: Id<T>) -> Option<ObjId<T>> {
        let _ = id;
        todo!("drop both directions of the slot")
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
        let _ = (self, sink);
        todo!("write the object reference tag and identity")
    }
}

impl Decode for ObjRef {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let _ = source;
        todo!("read the object reference tag and identity")
    }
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
