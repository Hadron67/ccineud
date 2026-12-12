//! The per-world edits sent from main to render and the requests sent back.
//!
//! [`WorldUpdate`] is the authoritative, server-to-client form: an operation on
//! one document's [`World`](crate::world::World), not a serialized object. The
//! object's local arena slot is chosen by the replica and never travels, and
//! every reference is an [`ObjId`] wire identity resolved by the replica's
//! [`DocumentIds`](crate::proto::DocumentIds). An update naming a removed object
//! therefore resolves to nothing and is rejected instead of editing a recycled
//! slot.
//!
//! Main is the only allocator of `ObjId`. A client sends a [`WorldUpdateRequest`]
//! that describes what to create or edit but never carries the identity of a new
//! object; main validates the request, allocates every new identity, applies the
//! change together with the compiled circuit, and only then echoes the resulting
//! [`WorldUpdate`] to every replica.
//!
//! The variants are field-level on purpose. A whole [`Element`] or [`Line`]
//! embeds local handles ([`Element::nets`], [`Line::from_port`] and the
//! waypoint lists), which are private to one replica and must not be trusted
//! from the wire; the receiver rebuilds them by applying the operation against
//! its own behavior pack and object graph.
//!
//! A line is always created complete: [`WorldUpdate::NewLine`] carries both
//! element ports and the whole waypoint list. Elements may be created floating
//! and connected later, but there is no floating-line state.
//!
//! Terrain is part of the same stream: [`WorldUpdate::SetTiles`] overwrites
//! cells inside existing regions, and [`WorldUpdate::NewTerrainRegion`] /
//! [`WorldUpdate::TerrainRegionRemoved`] add or remove a whole region by origin.
//! Terrain regions carry no `ObjId`; their identity is their origin.

use ccineud_util::io::{Decode, Encode, Error as CodecError};
use ccineud_util::math::Vec2;
use ccineud_util::str::Str;

use crate::expression::Value;
use crate::math::{SchematicPlacement, Transform};
use crate::proto::ObjId;
use crate::registry::element::ElementDef;
use crate::registry::line::LineDef;
use crate::registry::RegistryId;
use crate::world::terrain::{TerrainRegion, TileEdit, TilePos};
use crate::world::{Element, Line, LineGroup, Net};

/// Wire reference to one waypoint slot of one element.
///
/// Mirrors [`WaypointPortRef`](crate::world::WaypointPortRef): the element
/// identity plus the waypoint index. The index is required because one element
/// may host several waypoints of the same line.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WaypointRef {
    /// Element that hosts the waypoint.
    pub element: ObjId<Element>,
    /// Waypoint index on that element.
    pub waypoint: u32,
}

/// One atomic authoritative edit inside one document's world.
///
/// Main sends this to clients. Every identity in a `New*` variant is allocated
/// by main; a client never invents one.
#[derive(Clone, Debug, PartialEq)]
pub enum WorldUpdate {
    /// Adds an element with the definition's default parameters, no connections
    /// and every waypoint free.
    NewElement {
        /// Definition the instance is built from; must belong to the document's
        /// behavior pack.
        proto: RegistryId<ElementDef>,
        /// Placement in the world.
        transform: Transform,
        /// Placement in the single-line diagram; every element has one.
        schematic: SchematicPlacement,
        /// Identity of the new instance; allocated by main.
        element: ObjId<Element>,
    },
    /// Renames an element; an empty name renders as untitled.
    ElementName {
        /// Target element.
        element: ObjId<Element>,
        /// New displayed name.
        name: Str,
    },
    /// Sets one element parameter, in definition order.
    ElementParam {
        /// Target element.
        element: ObjId<Element>,
        /// Index into the definition's parameter list.
        index: u32,
        /// New value; the type must match the declaration.
        value: Value,
    },
    /// Moves an element on the map or changes its placement.
    ElementMoved {
        /// Target element.
        element: ObjId<Element>,
        /// New placement in the world.
        transform: Transform,
    },
    /// Replaces the single-line placement of an element; does not move it on
    /// the map.
    ElementSchematic {
        /// Target element.
        element: ObjId<Element>,
        /// New placement in the single-line diagram.
        placement: SchematicPlacement,
    },
    /// Replaces the complete single-line route of a line.
    LineSchematic {
        /// Target line.
        line: ObjId<Line>,
        /// Complete route in order; at least two points.
        bends: Vec<Vec2<f32>>,
    },
    /// Renames a line; an empty name renders as untitled.
    LineName {
        /// Target line.
        line: ObjId<Line>,
        /// New displayed name.
        name: Str,
    },
    /// Adds a manual line group.
    NewLineGroup {
        /// Identity of the new group; allocated by main.
        group: ObjId<LineGroup>,
        /// Displayed name; empty means the UI derives one.
        name: Str,
    },
    /// Removes a line group; member lines are kept and ungrouped.
    LineGroupRemoved {
        /// Target group.
        group: ObjId<LineGroup>,
    },
    /// Renames a line group.
    LineGroupName {
        /// Target group.
        group: ObjId<LineGroup>,
        /// New displayed name.
        name: Str,
    },
    /// Puts a line in a group, or clears its group when `None`.
    LineGroupSet {
        /// Target line.
        line: ObjId<Line>,
        /// New group, if any.
        group: Option<ObjId<LineGroup>>,
    },
    /// Removes an element. The editor removes its lines first: an element that
    /// still hosts a line endpoint or waypoint rejects the removal.
    ElementRemoved {
        /// Target element.
        element: ObjId<Element>,
    },
    /// Adds a complete line between two existing element ports, through the
    /// given waypoints.
    ///
    /// Both endpoints must resolve, belong to different elements and be in
    /// range; every waypoint must resolve, be in range, be free and appear at
    /// most once. There is no floating-line state: both endpoints are always
    /// present. A failed call leaves the world unchanged.
    NewLine {
        /// Definition the instance is built from; must belong to the document's
        /// behavior pack.
        proto: RegistryId<LineDef>,
        /// Element of the first endpoint.
        from_element: ObjId<Element>,
        /// External port of the first endpoint.
        from_port: u32,
        /// Element of the second endpoint.
        to_element: ObjId<Element>,
        /// External port of the second endpoint.
        to_port: u32,
        /// Waypoints in order from the first endpoint to the second.
        waypoints: Vec<WaypointRef>,
        /// Parameter values in definition order.
        params: Vec<Value>,
        /// Displayed name; empty means the UI derives one.
        name: Str,
        /// Complete single-line route; at least two points.
        schematic: Vec<Vec2<f32>>,
        /// Manual line group, if any.
        group: Option<ObjId<LineGroup>>,
        /// Identity of the new instance; allocated by main.
        line: ObjId<Line>,
    },
    /// Sets one line parameter, in definition order.
    LineParam {
        /// Target line.
        line: ObjId<Line>,
        /// Index into the definition's parameter list.
        index: u32,
        /// New value; the type must match the declaration.
        value: Value,
    },
    /// Attaches the first endpoint of a line to an element port.
    LineAttachStart {
        line: ObjId<Line>,
        element: ObjId<Element>,
        port: u32,
    },
    /// Attaches the second endpoint of a line to an element port.
    LineAttachEnd {
        line: ObjId<Line>,
        element: ObjId<Element>,
        port: u32,
    },
    /// Mounts a line waypoint on an element waypoint.
    LineInsertWaypoint {
        line: ObjId<Line>,
        /// Waypoint to mount.
        waypoint: WaypointRef,
        /// Previous waypoint in the route, `None` if inserted at the beginning.
        prev: Option<WaypointRef>,
        /// Next waypoint in the route, `None` if inserted at the end.
        next: Option<WaypointRef>,
    },
    /// Removes one waypoint from a line route.
    LineDeleteWaypoint {
        line: ObjId<Line>,
        /// Waypoint to remove.
        waypoint: WaypointRef,
    },
    /// Removes a line and frees the element waypoints it occupied.
    LineRemoved {
        /// Target line.
        line: ObjId<Line>,
    },
    /// Adds one finite terrain region keyed by its origin.
    NewTerrainRegion {
        /// Region to insert; its tile states must belong to the document's
        /// behavior pack and it must not overlap an existing region.
        region: TerrainRegion,
    },
    /// Removes one finite terrain region by origin.
    TerrainRegionRemoved {
        /// Origin of the region to remove.
        origin: TilePos,
    },
    /// Overwrites tiles inside existing terrain regions.
    ///
    /// Every edit is applied in order; positions outside every region are
    /// rejected.
    SetTiles {
        /// Cells to overwrite.
        tiles: Vec<TileEdit>,
    },
    /// Adds an empty net.
    NewNet {
        /// Identity of the new net; allocated by main.
        net: ObjId<Net>,
    },
    /// Removes an empty net.
    DeleteNet {
        /// Target net; must have no terminals.
        net: ObjId<Net>,
    },
    /// Connects a port of an element to an existing net.
    ///
    /// This is a primitive move; it never merges nets. Main emits several
    /// `Connect` updates plus a `DeleteNet` when a merge happened.
    Connect {
        element: ObjId<Element>,
        port: u32,
        net: ObjId<Net>,
    },
    /// Detaches a port from its net.
    ///
    /// The net is left in place even if it becomes empty; main follows with
    /// [`WorldUpdate::DeleteNet`] when the net disappears.
    Disconnect { element: ObjId<Element>, port: u32 },
}

/// One edit requested by a client.
///
/// The request describes the wanted change; it never contains the identity of a
/// new object. Existing objects are named by the `ObjId` the client received in
/// the authoritative stream. Main validates the request, allocates every new
/// identity, and echoes the accepted change as one or more [`WorldUpdate`]s.
///
/// A request list is applied in order and is not transactional: the first
/// failing request stops the list, while the requests before it stay applied.
/// Items cannot refer to objects created by another item of the same list: the
/// client does not have those `ObjId`s yet. Creating two elements and the line
/// between them therefore takes two round trips (create, then connect).
/// Intra-list temporary references would need a wire-level
/// `Pending(request_index)` object reference.
#[derive(Clone, Debug, PartialEq)]
pub enum WorldUpdateRequest {
    /// Creates an element. The new identity is allocated by main.
    NewElement {
        /// Definition the instance is built from; must belong to the document's
        /// behavior pack.
        proto: RegistryId<ElementDef>,
        /// Placement in the world.
        transform: Transform,
        /// Placement in the single-line diagram; every element has one.
        schematic: SchematicPlacement,
        /// Player-visible name; `None` means the client derives one from the
        /// element's resource-pack metadata.
        name: Option<Str>,
        /// Parameter values in definition order; empty uses the defaults.
        params: Vec<Value>,
    },
    /// Creates a complete line between two existing element ports.
    NewLine {
        /// Definition the instance is built from; must belong to the document's
        /// behavior pack.
        proto: RegistryId<LineDef>,
        /// Element of the first endpoint.
        from_element: ObjId<Element>,
        /// External port of the first endpoint.
        from_port: u32,
        /// Element of the second endpoint.
        to_element: ObjId<Element>,
        /// External port of the second endpoint.
        to_port: u32,
        /// Waypoints in order.
        waypoints: Vec<WaypointRef>,
        /// Parameter values in definition order; empty uses the defaults.
        params: Vec<Value>,
        /// Displayed name; `None` means empty and the UI derives one.
        name: Option<Str>,
        /// Complete single-line route; `None` derives it once from element
        /// schematic placements. A supplied route needs at least two points.
        schematic: Option<Vec<Vec2<f32>>>,
        /// Manual line group, if any.
        group: Option<ObjId<LineGroup>>,
    },
    /// Replaces the single-line placement of an element.
    SetElementSchematic {
        /// Target element.
        element: ObjId<Element>,
        /// New placement in the single-line diagram.
        placement: SchematicPlacement,
    },
    /// Replaces the complete single-line route of a line, or derives it once.
    SetLineSchematic {
        /// Target line.
        line: ObjId<Line>,
        /// Complete route; `None` re-derives it once from element schematic
        /// placements, `Some` needs at least two points.
        bends: Option<Vec<Vec2<f32>>>,
    },
    /// Renames a line.
    RenameLine {
        /// Target line.
        line: ObjId<Line>,
        /// New displayed name.
        name: Str,
    },
    /// Creates a manual line group.
    NewLineGroup {
        /// Displayed name; `None` means empty and the UI derives one.
        name: Option<Str>,
    },
    /// Removes a manual line group, keeping its lines.
    RemoveLineGroup {
        /// Target group.
        group: ObjId<LineGroup>,
    },
    /// Renames a manual line group.
    RenameLineGroup {
        /// Target group.
        group: ObjId<LineGroup>,
        /// New displayed name.
        name: Str,
    },
    /// Puts a line in a group, or clears its group.
    SetLineGroup {
        /// Target line.
        line: ObjId<Line>,
        /// New group, if any.
        group: Option<ObjId<LineGroup>>,
    },
    /// Moves an existing element.
    MoveElement {
        /// Target element.
        element: ObjId<Element>,
        /// New placement in the world.
        transform: Transform,
    },
    /// Renames an existing element.
    RenameElement {
        /// Target element.
        element: ObjId<Element>,
        /// New displayed name.
        name: Str,
    },
    /// Sets one element parameter.
    SetElementParam {
        /// Target element.
        element: ObjId<Element>,
        /// Index into the definition's parameter list.
        index: u32,
        /// New value.
        value: Value,
    },
    /// Removes an element. An element that still hosts a line endpoint or
    /// waypoint rejects the removal; the editor removes those lines first.
    RemoveElement {
        /// Target element.
        element: ObjId<Element>,
    },
    /// Sets one line parameter.
    SetLineParam {
        /// Target line.
        line: ObjId<Line>,
        /// Index into the definition's parameter list.
        index: u32,
        /// New value.
        value: Value,
    },
    /// Attaches the first line endpoint to an element port.
    AttachLineStart {
        line: ObjId<Line>,
        element: ObjId<Element>,
        port: u32,
    },
    /// Attaches the second line endpoint to an element port.
    AttachLineEnd {
        line: ObjId<Line>,
        element: ObjId<Element>,
        port: u32,
    },
    /// Mounts a line waypoint on an element waypoint.
    InsertWaypoint {
        line: ObjId<Line>,
        /// Waypoint to mount.
        waypoint: WaypointRef,
        /// Previous waypoint, `None` if inserted at the beginning.
        prev: Option<WaypointRef>,
        /// Next waypoint, `None` if inserted at the end.
        next: Option<WaypointRef>,
    },
    /// Removes one waypoint from a line route.
    DeleteWaypoint {
        line: ObjId<Line>,
        /// Waypoint to remove.
        waypoint: WaypointRef,
    },
    /// Removes a line.
    RemoveLine { line: ObjId<Line> },
    /// Ties two element ports together. Main creates or merges the net and
    /// allocates its identity.
    ConnectElement {
        element1: ObjId<Element>,
        port1: u32,
        element2: ObjId<Element>,
        port2: u32,
    },
    /// Detaches a port from its net.
    Disconnect { element: ObjId<Element>, port: u32 },
    /// Adds one finite terrain region keyed by its origin.
    NewTerrainRegion {
        /// Region to insert.
        region: TerrainRegion,
    },
    /// Removes one finite terrain region by origin.
    RemoveTerrainRegion {
        /// Origin of the region to remove.
        origin: TilePos,
    },
    /// Overwrites tiles inside existing terrain regions.
    SetTiles {
        /// Cells to overwrite, applied in order.
        tiles: Vec<TileEdit>,
    },
}

/// Encoded in declaration order: `element`, `waypoint`.
impl Encode for WaypointRef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.element.encode(sink)?;
        self.waypoint.encode(sink)
    }
}

impl Decode for WaypointRef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(WaypointRef {
            element: ObjId::decode(source)?,
            waypoint: u32::decode(source)?,
        })
    }
}

/// Variants are numbered in declaration order, starting at `NewElement = 0`.
/// Object identities are written as little-endian `u64` values.
impl Encode for WorldUpdate {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            WorldUpdate::NewElement {
                proto,
                transform,
                schematic,
                element,
            } => {
                0u8.encode(sink)?;
                proto.encode(sink)?;
                transform.encode(sink)?;
                schematic.encode(sink)?;
                element.encode(sink)
            }
            WorldUpdate::ElementName { element, name } => {
                1u8.encode(sink)?;
                element.encode(sink)?;
                name.encode(sink)
            }
            WorldUpdate::ElementParam {
                element,
                index,
                value,
            } => {
                2u8.encode(sink)?;
                element.encode(sink)?;
                index.encode(sink)?;
                value.encode(sink)
            }
            WorldUpdate::ElementMoved { element, transform } => {
                3u8.encode(sink)?;
                element.encode(sink)?;
                transform.encode(sink)
            }
            WorldUpdate::ElementSchematic { element, placement } => {
                4u8.encode(sink)?;
                element.encode(sink)?;
                placement.encode(sink)
            }
            WorldUpdate::LineSchematic { line, bends } => {
                5u8.encode(sink)?;
                line.encode(sink)?;
                bends.encode(sink)
            }
            WorldUpdate::LineName { line, name } => {
                6u8.encode(sink)?;
                line.encode(sink)?;
                name.encode(sink)
            }
            WorldUpdate::NewLineGroup { group, name } => {
                7u8.encode(sink)?;
                group.encode(sink)?;
                name.encode(sink)
            }
            WorldUpdate::LineGroupRemoved { group } => {
                8u8.encode(sink)?;
                group.encode(sink)
            }
            WorldUpdate::LineGroupName { group, name } => {
                9u8.encode(sink)?;
                group.encode(sink)?;
                name.encode(sink)
            }
            WorldUpdate::LineGroupSet { line, group } => {
                10u8.encode(sink)?;
                line.encode(sink)?;
                group.encode(sink)
            }
            WorldUpdate::ElementRemoved { element } => {
                11u8.encode(sink)?;
                element.encode(sink)
            }
            WorldUpdate::NewLine {
                proto,
                from_element,
                from_port,
                to_element,
                to_port,
                waypoints,
                params,
                name,
                schematic,
                group,
                line,
            } => {
                12u8.encode(sink)?;
                proto.encode(sink)?;
                from_element.encode(sink)?;
                from_port.encode(sink)?;
                to_element.encode(sink)?;
                to_port.encode(sink)?;
                waypoints.encode(sink)?;
                params.encode(sink)?;
                name.encode(sink)?;
                schematic.encode(sink)?;
                group.encode(sink)?;
                line.encode(sink)
            }
            WorldUpdate::LineParam { line, index, value } => {
                13u8.encode(sink)?;
                line.encode(sink)?;
                index.encode(sink)?;
                value.encode(sink)
            }
            WorldUpdate::LineAttachStart {
                line,
                element,
                port,
            } => {
                14u8.encode(sink)?;
                line.encode(sink)?;
                element.encode(sink)?;
                port.encode(sink)
            }
            WorldUpdate::LineAttachEnd {
                line,
                element,
                port,
            } => {
                15u8.encode(sink)?;
                line.encode(sink)?;
                element.encode(sink)?;
                port.encode(sink)
            }
            WorldUpdate::LineInsertWaypoint {
                line,
                waypoint,
                prev,
                next,
            } => {
                16u8.encode(sink)?;
                line.encode(sink)?;
                waypoint.encode(sink)?;
                prev.encode(sink)?;
                next.encode(sink)
            }
            WorldUpdate::LineDeleteWaypoint { line, waypoint } => {
                17u8.encode(sink)?;
                line.encode(sink)?;
                waypoint.encode(sink)
            }
            WorldUpdate::LineRemoved { line } => {
                18u8.encode(sink)?;
                line.encode(sink)
            }
            WorldUpdate::NewTerrainRegion { region } => {
                19u8.encode(sink)?;
                region.encode(sink)
            }
            WorldUpdate::TerrainRegionRemoved { origin } => {
                20u8.encode(sink)?;
                origin.encode(sink)
            }
            WorldUpdate::SetTiles { tiles } => {
                21u8.encode(sink)?;
                tiles.encode(sink)
            }
            WorldUpdate::NewNet { net } => {
                22u8.encode(sink)?;
                net.encode(sink)
            }
            WorldUpdate::DeleteNet { net } => {
                23u8.encode(sink)?;
                net.encode(sink)
            }
            WorldUpdate::Connect { element, port, net } => {
                24u8.encode(sink)?;
                element.encode(sink)?;
                port.encode(sink)?;
                net.encode(sink)
            }
            WorldUpdate::Disconnect { element, port } => {
                25u8.encode(sink)?;
                element.encode(sink)?;
                port.encode(sink)
            }
        }
    }
}

impl Decode for WorldUpdate {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(WorldUpdate::NewElement {
                proto: RegistryId::decode(source)?,
                transform: Transform::decode(source)?,
                schematic: SchematicPlacement::decode(source)?,
                element: ObjId::decode(source)?,
            }),
            1 => Ok(WorldUpdate::ElementName {
                element: ObjId::decode(source)?,
                name: Str::decode(source)?,
            }),
            2 => Ok(WorldUpdate::ElementParam {
                element: ObjId::decode(source)?,
                index: u32::decode(source)?,
                value: Value::decode(source)?,
            }),
            3 => Ok(WorldUpdate::ElementMoved {
                element: ObjId::decode(source)?,
                transform: Transform::decode(source)?,
            }),
            4 => Ok(WorldUpdate::ElementSchematic {
                element: ObjId::decode(source)?,
                placement: SchematicPlacement::decode(source)?,
            }),
            5 => Ok(WorldUpdate::LineSchematic {
                line: ObjId::decode(source)?,
                bends: Vec::<Vec2<f32>>::decode(source)?,
            }),
            6 => Ok(WorldUpdate::LineName {
                line: ObjId::decode(source)?,
                name: Str::decode(source)?,
            }),
            7 => Ok(WorldUpdate::NewLineGroup {
                group: ObjId::decode(source)?,
                name: Str::decode(source)?,
            }),
            8 => Ok(WorldUpdate::LineGroupRemoved {
                group: ObjId::decode(source)?,
            }),
            9 => Ok(WorldUpdate::LineGroupName {
                group: ObjId::decode(source)?,
                name: Str::decode(source)?,
            }),
            10 => Ok(WorldUpdate::LineGroupSet {
                line: ObjId::decode(source)?,
                group: Option::<ObjId<LineGroup>>::decode(source)?,
            }),
            11 => Ok(WorldUpdate::ElementRemoved {
                element: ObjId::decode(source)?,
            }),
            12 => Ok(WorldUpdate::NewLine {
                proto: RegistryId::decode(source)?,
                from_element: ObjId::decode(source)?,
                from_port: u32::decode(source)?,
                to_element: ObjId::decode(source)?,
                to_port: u32::decode(source)?,
                waypoints: Vec::<WaypointRef>::decode(source)?,
                params: Vec::<Value>::decode(source)?,
                name: Str::decode(source)?,
                schematic: Vec::<Vec2<f32>>::decode(source)?,
                group: Option::<ObjId<LineGroup>>::decode(source)?,
                line: ObjId::decode(source)?,
            }),
            13 => Ok(WorldUpdate::LineParam {
                line: ObjId::decode(source)?,
                index: u32::decode(source)?,
                value: Value::decode(source)?,
            }),
            14 => Ok(WorldUpdate::LineAttachStart {
                line: ObjId::decode(source)?,
                element: ObjId::decode(source)?,
                port: u32::decode(source)?,
            }),
            15 => Ok(WorldUpdate::LineAttachEnd {
                line: ObjId::decode(source)?,
                element: ObjId::decode(source)?,
                port: u32::decode(source)?,
            }),
            16 => Ok(WorldUpdate::LineInsertWaypoint {
                line: ObjId::decode(source)?,
                waypoint: WaypointRef::decode(source)?,
                prev: Option::<WaypointRef>::decode(source)?,
                next: Option::<WaypointRef>::decode(source)?,
            }),
            17 => Ok(WorldUpdate::LineDeleteWaypoint {
                line: ObjId::decode(source)?,
                waypoint: WaypointRef::decode(source)?,
            }),
            18 => Ok(WorldUpdate::LineRemoved {
                line: ObjId::decode(source)?,
            }),
            19 => Ok(WorldUpdate::NewTerrainRegion {
                region: TerrainRegion::decode(source)?,
            }),
            20 => Ok(WorldUpdate::TerrainRegionRemoved {
                origin: TilePos::decode(source)?,
            }),
            21 => Ok(WorldUpdate::SetTiles {
                tiles: Vec::<TileEdit>::decode(source)?,
            }),
            22 => Ok(WorldUpdate::NewNet {
                net: ObjId::decode(source)?,
            }),
            23 => Ok(WorldUpdate::DeleteNet {
                net: ObjId::decode(source)?,
            }),
            24 => Ok(WorldUpdate::Connect {
                element: ObjId::decode(source)?,
                port: u32::decode(source)?,
                net: ObjId::decode(source)?,
            }),
            25 => Ok(WorldUpdate::Disconnect {
                element: ObjId::decode(source)?,
                port: u32::decode(source)?,
            }),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// Variants are numbered in declaration order, starting at `NewElement = 0`.
impl Encode for WorldUpdateRequest {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            WorldUpdateRequest::NewElement {
                proto,
                transform,
                schematic,
                name,
                params,
            } => {
                0u8.encode(sink)?;
                proto.encode(sink)?;
                transform.encode(sink)?;
                schematic.encode(sink)?;
                name.encode(sink)?;
                params.encode(sink)
            }
            WorldUpdateRequest::NewLine {
                proto,
                from_element,
                from_port,
                to_element,
                to_port,
                waypoints,
                params,
                name,
                schematic,
                group,
            } => {
                1u8.encode(sink)?;
                proto.encode(sink)?;
                from_element.encode(sink)?;
                from_port.encode(sink)?;
                to_element.encode(sink)?;
                to_port.encode(sink)?;
                waypoints.encode(sink)?;
                params.encode(sink)?;
                name.encode(sink)?;
                schematic.encode(sink)?;
                group.encode(sink)
            }
            WorldUpdateRequest::SetElementSchematic { element, placement } => {
                2u8.encode(sink)?;
                element.encode(sink)?;
                placement.encode(sink)
            }
            WorldUpdateRequest::SetLineSchematic { line, bends } => {
                3u8.encode(sink)?;
                line.encode(sink)?;
                bends.encode(sink)
            }
            WorldUpdateRequest::RenameLine { line, name } => {
                4u8.encode(sink)?;
                line.encode(sink)?;
                name.encode(sink)
            }
            WorldUpdateRequest::NewLineGroup { name } => {
                5u8.encode(sink)?;
                name.encode(sink)
            }
            WorldUpdateRequest::RemoveLineGroup { group } => {
                6u8.encode(sink)?;
                group.encode(sink)
            }
            WorldUpdateRequest::RenameLineGroup { group, name } => {
                7u8.encode(sink)?;
                group.encode(sink)?;
                name.encode(sink)
            }
            WorldUpdateRequest::SetLineGroup { line, group } => {
                8u8.encode(sink)?;
                line.encode(sink)?;
                group.encode(sink)
            }
            WorldUpdateRequest::MoveElement { element, transform } => {
                9u8.encode(sink)?;
                element.encode(sink)?;
                transform.encode(sink)
            }
            WorldUpdateRequest::RenameElement { element, name } => {
                10u8.encode(sink)?;
                element.encode(sink)?;
                name.encode(sink)
            }
            WorldUpdateRequest::SetElementParam {
                element,
                index,
                value,
            } => {
                11u8.encode(sink)?;
                element.encode(sink)?;
                index.encode(sink)?;
                value.encode(sink)
            }
            WorldUpdateRequest::RemoveElement { element } => {
                12u8.encode(sink)?;
                element.encode(sink)
            }
            WorldUpdateRequest::SetLineParam { line, index, value } => {
                13u8.encode(sink)?;
                line.encode(sink)?;
                index.encode(sink)?;
                value.encode(sink)
            }
            WorldUpdateRequest::AttachLineStart {
                line,
                element,
                port,
            } => {
                14u8.encode(sink)?;
                line.encode(sink)?;
                element.encode(sink)?;
                port.encode(sink)
            }
            WorldUpdateRequest::AttachLineEnd {
                line,
                element,
                port,
            } => {
                15u8.encode(sink)?;
                line.encode(sink)?;
                element.encode(sink)?;
                port.encode(sink)
            }
            WorldUpdateRequest::InsertWaypoint {
                line,
                waypoint,
                prev,
                next,
            } => {
                16u8.encode(sink)?;
                line.encode(sink)?;
                waypoint.encode(sink)?;
                prev.encode(sink)?;
                next.encode(sink)
            }
            WorldUpdateRequest::DeleteWaypoint { line, waypoint } => {
                17u8.encode(sink)?;
                line.encode(sink)?;
                waypoint.encode(sink)
            }
            WorldUpdateRequest::RemoveLine { line } => {
                18u8.encode(sink)?;
                line.encode(sink)
            }
            WorldUpdateRequest::ConnectElement {
                element1,
                port1,
                element2,
                port2,
            } => {
                19u8.encode(sink)?;
                element1.encode(sink)?;
                port1.encode(sink)?;
                element2.encode(sink)?;
                port2.encode(sink)
            }
            WorldUpdateRequest::Disconnect { element, port } => {
                20u8.encode(sink)?;
                element.encode(sink)?;
                port.encode(sink)
            }
            WorldUpdateRequest::NewTerrainRegion { region } => {
                21u8.encode(sink)?;
                region.encode(sink)
            }
            WorldUpdateRequest::RemoveTerrainRegion { origin } => {
                22u8.encode(sink)?;
                origin.encode(sink)
            }
            WorldUpdateRequest::SetTiles { tiles } => {
                23u8.encode(sink)?;
                tiles.encode(sink)
            }
        }
    }
}

impl Decode for WorldUpdateRequest {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(WorldUpdateRequest::NewElement {
                proto: RegistryId::decode(source)?,
                transform: Transform::decode(source)?,
                schematic: SchematicPlacement::decode(source)?,
                name: Option::<Str>::decode(source)?,
                params: Vec::<Value>::decode(source)?,
            }),
            1 => Ok(WorldUpdateRequest::NewLine {
                proto: RegistryId::decode(source)?,
                from_element: ObjId::decode(source)?,
                from_port: u32::decode(source)?,
                to_element: ObjId::decode(source)?,
                to_port: u32::decode(source)?,
                waypoints: Vec::<WaypointRef>::decode(source)?,
                params: Vec::<Value>::decode(source)?,
                name: Option::<Str>::decode(source)?,
                schematic: Option::<Vec<Vec2<f32>>>::decode(source)?,
                group: Option::<ObjId<LineGroup>>::decode(source)?,
            }),
            2 => Ok(WorldUpdateRequest::SetElementSchematic {
                element: ObjId::decode(source)?,
                placement: SchematicPlacement::decode(source)?,
            }),
            3 => Ok(WorldUpdateRequest::SetLineSchematic {
                line: ObjId::decode(source)?,
                bends: Option::<Vec<Vec2<f32>>>::decode(source)?,
            }),
            4 => Ok(WorldUpdateRequest::RenameLine {
                line: ObjId::decode(source)?,
                name: Str::decode(source)?,
            }),
            5 => Ok(WorldUpdateRequest::NewLineGroup {
                name: Option::<Str>::decode(source)?,
            }),
            6 => Ok(WorldUpdateRequest::RemoveLineGroup {
                group: ObjId::decode(source)?,
            }),
            7 => Ok(WorldUpdateRequest::RenameLineGroup {
                group: ObjId::decode(source)?,
                name: Str::decode(source)?,
            }),
            8 => Ok(WorldUpdateRequest::SetLineGroup {
                line: ObjId::decode(source)?,
                group: Option::<ObjId<LineGroup>>::decode(source)?,
            }),
            9 => Ok(WorldUpdateRequest::MoveElement {
                element: ObjId::decode(source)?,
                transform: Transform::decode(source)?,
            }),
            10 => Ok(WorldUpdateRequest::RenameElement {
                element: ObjId::decode(source)?,
                name: Str::decode(source)?,
            }),
            11 => Ok(WorldUpdateRequest::SetElementParam {
                element: ObjId::decode(source)?,
                index: u32::decode(source)?,
                value: Value::decode(source)?,
            }),
            12 => Ok(WorldUpdateRequest::RemoveElement {
                element: ObjId::decode(source)?,
            }),
            13 => Ok(WorldUpdateRequest::SetLineParam {
                line: ObjId::decode(source)?,
                index: u32::decode(source)?,
                value: Value::decode(source)?,
            }),
            14 => Ok(WorldUpdateRequest::AttachLineStart {
                line: ObjId::decode(source)?,
                element: ObjId::decode(source)?,
                port: u32::decode(source)?,
            }),
            15 => Ok(WorldUpdateRequest::AttachLineEnd {
                line: ObjId::decode(source)?,
                element: ObjId::decode(source)?,
                port: u32::decode(source)?,
            }),
            16 => Ok(WorldUpdateRequest::InsertWaypoint {
                line: ObjId::decode(source)?,
                waypoint: WaypointRef::decode(source)?,
                prev: Option::<WaypointRef>::decode(source)?,
                next: Option::<WaypointRef>::decode(source)?,
            }),
            17 => Ok(WorldUpdateRequest::DeleteWaypoint {
                line: ObjId::decode(source)?,
                waypoint: WaypointRef::decode(source)?,
            }),
            18 => Ok(WorldUpdateRequest::RemoveLine {
                line: ObjId::decode(source)?,
            }),
            19 => Ok(WorldUpdateRequest::ConnectElement {
                element1: ObjId::decode(source)?,
                port1: u32::decode(source)?,
                element2: ObjId::decode(source)?,
                port2: u32::decode(source)?,
            }),
            20 => Ok(WorldUpdateRequest::Disconnect {
                element: ObjId::decode(source)?,
                port: u32::decode(source)?,
            }),
            21 => Ok(WorldUpdateRequest::NewTerrainRegion {
                region: TerrainRegion::decode(source)?,
            }),
            22 => Ok(WorldUpdateRequest::RemoveTerrainRegion {
                origin: TilePos::decode(source)?,
            }),
            23 => Ok(WorldUpdateRequest::SetTiles {
                tiles: Vec::<TileEdit>::decode(source)?,
            }),
            _ => Err(CodecError::Malformed),
        }
    }
}
