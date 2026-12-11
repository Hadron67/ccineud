//! The world object model shared by main and render: elements, nets and lines,
//! all owned by slot arenas.
//!
//! The world is pure data plus the small set of structural edits main performs
//! on it. Its mirrored simulation run state ([`SimState`]) is part of the world;
//! the compiled netlist and the simulation configuration live in `ccineud-main`,
//! not here: this crate must not depend on `ccineud-core`. Main mirrors the
//! electrical part of the world into the core's netlist; the two sides exchange
//! [`crate::proto::s2c::ServerToClient::NewDocument`],
//! [`crate::proto::s2c::ServerToClient::DocumentUpdate`] and
//! [`crate::proto::c2s::WorkspaceCommand`] values: main applies validated client
//! requests and broadcasts the authoritative changes, while render applies the
//! authoritative stream in order. The workspace is generic over the per-side
//! extra data of a document ([`Document::extra`]); only the shared part travels
//! between the two sides.
//!
//! Terrain and the behavior pack are part of the world: the map is infinite,
//! but each document stores only a finite set of finite terrain regions
//! ([`terrain::Terrain`]); outside them there is no terrain but objects may still
//! be placed there. Terrain is bounded and the behavior pack the world owns is
//! immutable, so both are mirrored and saved with the rest of the object graph.
//! The client's global resource pack (localization, element metadata, symbols and
//! models) is not part of the world and is never saved or mirrored.
//!
//! There are two kinds of objects:
//! * **Elements** are placed, occupy map tiles and never move on their own. They
//!   include electrical devices and buildings; a building is simply an element
//!   with no external ports.
//! * **Lines** are electrical branches. A line connects two element ports and may
//!   pass through element waypoints; it owns no path of its own, its geometry is
//!   derived from the port and waypoint anchors. A line is always created
//!   complete; there is no floating-line state.
//!
//! Nets tie element ports together ideally. A port belongs to at most one net, but
//! any number of lines may attach to the same port.
//!
//! Handles are [`ccineud_util::id::Id`] values over the arenas. They carry no
//! generation: removing an object frees its slot and a later insertion may reuse
//! the index, so an old handle can address a new object. Lifetime bookkeeping is
//! the caller's job. Handles never cross the wire; the protocol uses the
//! non-reusable [`crate::proto::ObjId`] and the session-only
//! [`crate::proto::DocumentIds`] translation tables.
//!
//! Invariants (checked by [`World::check_invariants`]):
//! * an element's `nets` has exactly one entry per external port of its
//!   definition, and `waypoints_lines` exactly one per waypoint;
//! * an element's `internal_nets` has exactly one entry per internal network the
//!   definition declares ([`ElementDef::internal_net_count`]), and every entry's
//!   node index is below the element's `node_count`;
//! * each internal network belongs to exactly one node, and every external port
//!   group maps to a single node shared by all of its internal networks;
//! * a net handle is either vacant or present in the element's `nets`, and the
//!   net lists exactly that terminal back;
//! * every line endpoint addresses an element port of its declared range, and the
//!   two endpoints belong to different elements;
//! * `from_port <= to_port`, and each line waypoint is listed in the referenced
//!   element's `waypoints_lines` slot with the same line and position.

pub mod geometry;
pub mod terrain;

use std::fmt;

use ccineud_util::id::Id;
use ccineud_util::io::{Decode, Encode, Error as CodecError, Read, Write};
use ccineud_util::slab::Slab;
use ccineud_util::str::Str;

use crate::expression::Value;
use crate::math::{SchematicPlacement, Transform, Vec2};
use crate::registry::element::{ElementDef, ElementPort, InternalNet};
use crate::registry::line::LineDef;
use crate::registry::tile::MapPreset;
use crate::registry::{BehaviorPack, RegistryId};

use terrain::{Terrain, TerrainError, TerrainRegion, TileEdit, TilePos};

/// Reference to one external port of one element.
///
/// This is the identity of a terminal across the world model, edit commands and
/// the protocol: the element handle plus the external port index content assigns.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementPortRef {
    /// Element the port belongs to.
    pub element: Id<Element>,
    /// External port index.
    pub port: ElementPort,
}

impl Encode for ElementPortRef {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.element.encode(sink)?;
        self.port.encode(sink)
    }
}

impl Decode for ElementPortRef {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(ElementPortRef {
            element: Id::decode(source)?,
            port: ElementPort::decode(source)?,
        })
    }
}

/// Reference to one waypoint slot of one element.
///
/// `waypoint` is below the element definition's `waypoint_count`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WaypointPortRef {
    /// Element that hosts the waypoint.
    pub element: Id<Element>,
    /// Waypoint index on that element.
    pub waypoint: u32,
}

impl Encode for WaypointPortRef {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.element.encode(sink)?;
        self.waypoint.encode(sink)
    }
}

impl Decode for WaypointPortRef {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(WaypointPortRef {
            element: Id::decode(source)?,
            waypoint: u32::decode(source)?,
        })
    }
}

/// Backreference from an element waypoint slot to the line mounted there.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WaypointNodeRef {
    /// Line mounted on the waypoint.
    pub line: Id<Line>,
    /// Position of this waypoint in the line's `waypoints` list.
    pub waypoint: u32,
}

/// One electrical node of the world: the set of element terminals tied together.
///
/// Nets are the world-level counterpart of the core netlist's nodes. An empty
/// net is legal between edits and is removed by [`World::disconnect`]. A net
/// carries no solver state: the reference preference lives in main's core
/// netlist, not in the shared world.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    /// Terminals on this net, in insertion order.
    pub terminals: Vec<ElementPortRef>,
}

/// Handle of one element-private electrical node.
///
/// The handle addresses a slot in `0..Element::node_count` and carries no
/// generation: nodes live exactly as long as the element instance and are
/// rebuilt together with it. Two internal networks share a node exactly when
/// their handles are equal.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementNodeId(u16);

impl ElementNodeId {
    /// Builds a node handle from a raw slot index.
    #[inline]
    pub const fn new(index: u16) -> ElementNodeId {
        ElementNodeId(index)
    }

    /// Raw slot index into the element's node range.
    #[inline]
    pub const fn index(self) -> u16 {
        self.0
    }
}

impl Encode for ElementNodeId {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.0.encode(sink)
    }
}

impl Decode for ElementNodeId {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(ElementNodeId(u16::decode(source)?))
    }
}

/// Instance slot of one internal network declared by an element definition.
///
/// The slot is indexed by [`InternalNet`] in definition order, so
/// `internal_nets[net.index()]` names the node that network belongs to. Slots
/// are kept even for internal networks no primitive or port references, which
/// keeps the definition index and the instance index aligned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementInternalNet {
    /// Definition index this slot instantiates.
    pub net: InternalNet,
    /// Node the internal network belongs to.
    pub node: ElementNodeId,
}

/// One placed element instance.
///
/// Elements never move on their own; a move is an edit like any other. The
/// transform positions the element in the world (the same placement the map
/// view draws), not the schematic position in the single-line view.
///
/// The instance carries the element's private electrical structure: one
/// [`ElementInternalNet`] per internal network declared by the definition and
/// the node slots those networks belong to. Internal networks of one port group
/// share that port's node; an internal network only used inside the device gets
/// a node of its own. [`Element::node_count`] is the resulting node count.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// Definition.
    pub proto: RegistryId<ElementDef>,
    /// Player-visible name; empty means the UI derives one from the element's
    /// metadata in the client resource pack, keyed by the definition's stable
    /// key.
    pub display_name: Box<str>,
    /// Parameter values in definition order.
    pub params: Vec<Value>,
    /// Internal network instances, indexed by [`InternalNet::index`].
    pub internal_nets: Vec<ElementInternalNet>,
    /// Number of element-private node slots, addressed by [`ElementNodeId`].
    pub node_count: u32,
    /// Net of each external port; `None` means "not connected yet".
    pub nets: Vec<Option<Id<Net>>>,
    /// Line mounted on each waypoint; `None` means the waypoint is free.
    pub waypoints_lines: Vec<Option<WaypointNodeRef>>,
    /// Placement in the world.
    pub transform: Transform,
    /// Placement in the single-line diagram; independent of `transform`.
    pub schematic: SchematicPlacement,
}

/// One drawn line instance.
///
/// The endpoints are normalized so that `from_port <= to_port`; the electrical
/// model is symmetric, so the order only exists to make the stored form unique.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Definition.
    pub proto: RegistryId<LineDef>,
    /// Player-visible name; empty means the UI derives one.
    pub display_name: Box<str>,
    /// Endpoint attached to the first element port.
    pub from_port: ElementPortRef,
    /// Endpoint attached to the second element port.
    pub to_port: ElementPortRef,
    /// Element waypoints the route passes through, in order from `from` to `to`.
    pub waypoints: Vec<WaypointPortRef>,
    /// Parameter values in definition order.
    pub params: Vec<Value>,
    /// Complete single-line route, at least two points.
    ///
    /// A route supplied by the client is stored as-is. When the server has to
    /// derive one, it can use only the element schematic placements: terminal
    /// anchors live in the client resource pack, so the derived route is the
    /// line's own shape between elements and does not include the
    /// element-to-line connector segments. The client derives those connectors
    /// from the resource-pack anchors when rendering.
    pub schematic: Vec<Vec2<f32>>,
    /// Manual line group, if any.
    pub group: Option<Id<LineGroup>>,
}

/// One manual grouping of conductors, for example the three single-conductor
/// lines that form one three-phase circuit.
///
/// A group is display-only: deleting it never deletes a line. Automatic grouping
/// is derived by the viewer and is not stored here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineGroup {
    /// Displayed name; empty means the UI derives one.
    pub display_name: Box<str>,
}

/// Structural edit failure of the world model.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WorldError {
    /// The definition key does not belong to the world's registry.
    UnknownProto,
    /// The handle addresses a vacant slot.
    Vacant,
    /// The port index is outside the element's declared ports.
    PortOutOfRange,
    /// The waypoint index is outside the element's declared waypoints.
    WaypointOutOfRange,
    /// The waypoint already carries a line.
    WaypointOccupied,
    /// The element is still referenced by a line or a waypoint.
    ElementInUse,
    /// The net still has terminals and cannot be removed.
    NetNotEmpty,
    /// The terminal is already connected to a net.
    TerminalAlreadyConnected,
    /// The terminal is not connected.
    TerminalNotConnected,
    /// Terrain geometry or a tile edit was rejected.
    Terrain(TerrainError),
    /// A parameter index is outside the definition's parameter list.
    ParamOutOfRange,
    /// A parameter value does not match the declared type.
    ParamTypeMismatch,
    /// A line schematic route must contain at least two points.
    LineSchematicTooShort,
    /// The two line endpoints would belong to the same element.
    LineEndpointsSameElement,
    /// An invariant of the world was violated.
    Invariant(&'static str),
}

impl fmt::Display for WorldError {
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorldError::UnknownProto => f.write_str("unknown prototype"),
            WorldError::Vacant => f.write_str("handle addresses a vacant slot"),
            WorldError::PortOutOfRange => f.write_str("port index out of range"),
            WorldError::WaypointOutOfRange => f.write_str("waypoint index out of range"),
            WorldError::WaypointOccupied => f.write_str("waypoint already carries a line"),
            WorldError::ElementInUse => f.write_str("element is still referenced by a line"),
            WorldError::NetNotEmpty => f.write_str("net still has terminals"),
            WorldError::TerminalAlreadyConnected => f.write_str("terminal already connected"),
            WorldError::TerminalNotConnected => f.write_str("terminal not connected"),
            WorldError::Terrain(error) => error.fmt(f),
            WorldError::ParamOutOfRange => f.write_str("parameter index out of range"),
            WorldError::ParamTypeMismatch => f.write_str("parameter value type mismatch"),
            WorldError::LineSchematicTooShort => {
                f.write_str("line schematic route needs at least two points")
            }
            WorldError::LineEndpointsSameElement => {
                f.write_str("both line endpoints belong to the same element")
            }
            WorldError::Invariant(message) => write!(f, "world invariant violated: {message}"),
        }
    }
}

/// The electrical world: behavior pack, terrain, simulation run state and the
/// object arenas.
///
/// The map is infinite, but terrain is bounded: [`World::terrain`] holds a
/// finite set of finite regions and nothing outside them. The whole value is
/// mirrored on both sides, so local slot handles stay valid inside one replica.
/// Handles never travel; the protocol uses [`crate::proto::ObjId`] with the
/// session-only translation tables of [`crate::proto::DocumentIds`], which are
/// not stored here.
///
/// The world is the sole authority of its behavior content: the [`BehaviorPack`]
/// acquired when it was created lives inside it and never changes afterwards.
/// Two worlds may hold different behavior packs. Opening a saved world decodes
/// its own pack from the save; the platform content provider is only consulted
/// when a new, empty world is created. The client's global resource pack is not
/// part of the world.
///
/// Elements are placed by their transform; lines connect element ports and may
/// pass through element waypoints. Neither placement is restricted by the
/// terrain regions: objects may sit outside every region.
///
/// [`World`] is encoded as its behavior pack, then its finite terrain, then its
/// [`SimState`], then the object arenas (nets, elements, lines and manual line
/// groups).
#[derive(Clone, Debug, PartialEq)]
pub struct World {
    /// Behavior pack this world was created against; immutable for its lifetime.
    pack: BehaviorPack,
    pub data: WorldData,
}

impl World {
    pub fn behavior_pack_and_data_mut(&mut self) -> (&BehaviorPack, &mut WorldData) {
        (&self.pack, &mut self.data)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorldData {
    /// Finite terrain regions of the document.
    pub terrain: Terrain,
    /// Simulation run state of the document.
    pub sim: SimState,
    /// Electrical nodes.
    pub nets: Slab<Net>,
    /// Element instances.
    pub elements: Slab<Element>,
    /// Line instances.
    pub lines: Slab<Line>,
    /// Manual line groups.
    pub line_groups: Slab<LineGroup>,
}

/// Structural result of [`World::connect`].
///
/// Main translates this into the primitive `NewNet`/`Connect`/`DeleteNet`
/// updates so that every replica reaches the same world without re-running the
/// merge policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectChange {
    /// Net that survives the merge.
    pub net: Id<Net>,
    /// Whether the surviving net was created by this operation.
    pub created: bool,
    /// Net absorbed by the merge, if any.
    pub removed: Option<Id<Net>>,
    /// Terminals that moved to the surviving net.
    pub moved: Vec<ElementPortRef>,
}

/// Structural result of [`World::disconnect`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisconnectChange {
    /// Net the terminal belonged to.
    pub net: Id<Net>,
    /// Whether that net became empty and was removed.
    pub removed: bool,
}

impl World {
    /// A blank world on top of the behavior pack it will own: no object and no
    /// terrain.
    ///
    /// The world takes ownership of `pack` and becomes its sole authority; it
    /// cannot be replaced afterwards. This is the only construction path that
    /// receives a behavior pack from the content provider. A saved world is
    /// rebuilt with [`World::decode`](Decode::decode) instead.
    ///
    /// A new document installs its terrain from the map preset with
    /// [`World::apply_preset`]; the simulation starts paused at time zero.
    pub fn new(pack: BehaviorPack) -> World {
        let _ = pack;
        todo!()
    }

    /// The immutable behavior pack this world was created against.
    pub fn behavior_pack(&self) -> &BehaviorPack {
        &self.pack
    }

    /// Length of one line in metres, computed from the element transforms on
    /// the server side.
    ///
    /// The route is the polyline through the two endpoint port anchors and the
    /// input/output anchors of every element waypoint; anchors are derived from
    /// the element [`Transform`] and the line definition's port/waypoint
    /// contract, never from the client resource pack. `None` means the line or
    /// one of its endpoints does not resolve. A degenerate route yields `0.0`.
    pub fn line_length_m(&self, line: Id<Line>) -> Option<f64> {
        geometry::line_length_m(self, &self.pack, line)
    }

    /// Derives a line's single-line route from the element schematic
    /// placements only.
    ///
    /// The single-line terminal anchors of the element models live in the
    /// client resource pack, which the server does not have, so the server can
    /// only route through the elements' schematic positions. The result is the
    /// line's own shape and never includes the element-to-line connector
    /// segments; the client derives those from the resource-pack anchors when
    /// rendering.
    ///
    /// The returned route contains at least two points. Endpoints, ports and
    /// waypoints are validated against this world.
    pub fn derive_line_schematic(
        &self,
        from: ElementPortRef,
        to: ElementPortRef,
        waypoints: &[WaypointPortRef],
    ) -> Result<Vec<Vec2<f32>>, WorldError> {
        let _ = (self, from, to, waypoints);
        todo!("derive the line route from element schematic placements")
    }

    /// Replaces the terrain with the finite regions generated from a map preset.
    ///
    /// The preset's regions are initialized from their
    /// [`MapRegion`](crate::registry::tile::MapRegion) sources and validated
    /// against [`World::behavior_pack`]. This is the creation path of a new
    /// document; the runtime edits use [`World::set_tiles`],
    /// [`World::add_terrain_region`] and [`World::remove_terrain_region`]. The
    /// preset only replaces terrain; the simulation run state is whatever
    /// [`World::new`] installed.
    pub fn apply_preset(&mut self, preset: &MapPreset) -> Result<(), TerrainError> {
        let _ = preset;
        todo!("generate the preset's finite regions into self.terrain")
    }

    /// Overwrites tiles inside existing terrain regions.
    ///
    /// Every edit is resolved against this world's immutable tile registry and
    /// must fall inside a region. The whole batch is validated before any cell
    /// is written; a rejected batch leaves the terrain unchanged.
    pub fn set_tiles(&mut self, edits: &[TileEdit]) -> Result<(), WorldError> {
        let _ = edits;
        todo!("validate the tile edits and apply them to the terrain")
    }

    /// Adds one finite terrain region, validating its tile states.
    ///
    /// The region is keyed by its origin and must not overlap an existing one.
    pub fn add_terrain_region(&mut self, region: TerrainRegion) -> Result<(), WorldError> {
        let _ = region;
        todo!("validate the region's states and insert it into the terrain")
    }

    /// Removes one terrain region by origin.
    pub fn remove_terrain_region(&mut self, origin: TilePos) -> Result<TerrainRegion, WorldError> {
        let _ = origin;
        todo!("remove the region or report that no terrain exists at its origin")
    }

    /// Adds an empty net.
    ///
    /// Used by the protocol's `NewNet` update; an empty net is legal between
    /// edits and is removed explicitly.
    pub fn add_net(&mut self) -> Id<Net> {
        let _ = self;
        todo!("insert an empty net")
    }

    /// Removes a net that has no terminals.
    pub fn remove_net(&mut self, net: Id<Net>) -> Result<Net, WorldError> {
        let _ = (self, net);
        todo!("remove an empty net")
    }

    /// Moves a terminal to an existing net without applying merge policy.
    ///
    /// The terminal is first removed from its current net, if it has one; the
    /// move is idempotent when it is already on `net`. This is the primitive
    /// behind the protocol's `Connect` update. It never removes an emptied net;
    /// the `DeleteNet` update does that explicitly.
    pub fn attach_terminal(
        &mut self,
        terminal: ElementPortRef,
        net: Id<Net>,
    ) -> Result<(), WorldError> {
        let _ = (self, terminal, net);
        todo!("attach the terminal to the given net")
    }

    /// Detaches a terminal from its net without removing the emptied net.
    ///
    /// This is the primitive behind the protocol's `Disconnect` update.
    pub fn detach_terminal(&mut self, terminal: ElementPortRef) -> Result<(), WorldError> {
        let _ = (self, terminal);
        todo!("detach the terminal from its net")
    }

    /// Moves an element or changes its placement.
    pub fn move_element(
        &mut self,
        element: Id<Element>,
        transform: Transform,
    ) -> Result<(), WorldError> {
        let _ = (self, element, transform);
        todo!("replace the element transform")
    }

    /// Sets the displayed name of an element; empty means untitled.
    pub fn set_element_name(&mut self, element: Id<Element>, name: Str) -> Result<(), WorldError> {
        let _ = (self, element, name);
        todo!("replace the element display name")
    }

    /// Sets one element parameter by definition index; returns the previous
    /// value. An index outside the definition's parameter list or a value that
    /// does not match the declared type is rejected.
    pub fn set_element_param_at(
        &mut self,
        element: Id<Element>,
        index: u32,
        value: Value,
    ) -> Result<Option<Value>, WorldError> {
        let _ = (self, element, index, value);
        todo!("set the parameter at the definition index")
    }

    /// Sets one line parameter by definition index; returns the previous value.
    /// The index and type checks are the same as for element parameters.
    pub fn set_line_param_at(
        &mut self,
        line: Id<Line>,
        index: u32,
        value: Value,
    ) -> Result<Option<Value>, WorldError> {
        let _ = (self, line, index, value);
        todo!("set the line parameter at the definition index")
    }

    /// Attaches the first line endpoint to an element port.
    ///
    /// The new endpoint must exist and belong to a different element than the
    /// second endpoint. If the replacement breaks `from_port <= to_port`, the
    /// two endpoints are swapped and the waypoint list is reversed, updating
    /// every element's waypoint backreference. The waypoint set is preserved.
    pub fn attach_line_start(
        &mut self,
        line: Id<Line>,
        terminal: ElementPortRef,
    ) -> Result<(), WorldError> {
        let _ = (self, line, terminal);
        todo!("replace the first line endpoint")
    }

    /// Attaches the second line endpoint to an element port.
    ///
    /// The same contract as [`World::attach_line_start`] applies: endpoints of
    /// one element are rejected and normalization may swap the endpoints.
    pub fn attach_line_end(
        &mut self,
        line: Id<Line>,
        terminal: ElementPortRef,
    ) -> Result<(), WorldError> {
        let _ = (self, line, terminal);
        todo!("replace the second line endpoint")
    }

    /// Mounts a line waypoint between two existing waypoints.
    pub fn insert_line_waypoint(
        &mut self,
        line: Id<Line>,
        waypoint: WaypointPortRef,
        prev: Option<WaypointPortRef>,
        next: Option<WaypointPortRef>,
    ) -> Result<(), WorldError> {
        let _ = (self, line, waypoint, prev, next);
        todo!("insert a waypoint into the line route")
    }

    /// Removes a waypoint from a line route.
    pub fn delete_line_waypoint(
        &mut self,
        line: Id<Line>,
        waypoint: WaypointPortRef,
    ) -> Result<(), WorldError> {
        let _ = (self, line, waypoint);
        todo!("remove a waypoint from the line route")
    }

    /// Adds an element with the definition's default parameters, no connections,
    /// every waypoint free and the given single-line placement.
    ///
    /// The instance's internal networks and nodes are instantiated from the
    /// definition: one [`ElementInternalNet`] per declared internal network,
    /// nodes merged across every port group, and a private node for each network
    /// that no port exposes; `node_count` is the resulting node count. The
    /// element starts with no external connection, so its ports still use their
    /// private port nodes; attaching it to a net is [`World::connect`]'s job.
    pub fn add_element(
        &mut self,
        proto: RegistryId<ElementDef>,
        transform: Transform,
        schematic: SchematicPlacement,
    ) -> Result<Id<Element>, WorldError> {
        let _ = self;
        let _ = proto;
        let _ = transform;
        let _ = schematic;
        todo!()
    }

    /// Removes an element and detaches its terminals from every net.
    ///
    /// Order matters: every terminal is detached before the slot is freed, so the
    /// net arena never keeps a dangling handle to this element. Removal is
    /// rejected while a line still attaches to one of its ports or waypoints
    /// ([`WorldError::ElementInUse`] / [`WorldError::WaypointOccupied`]); the
    /// editor removes those lines first.
    pub fn remove_element(&mut self, element: Id<Element>) -> Result<Element, WorldError> {
        let _ = self;
        let _ = element;
        todo!()
    }

    /// Adds a line between two element ports, through the given element
    /// waypoints.
    ///
    /// Contract: both endpoints must address existing elements and ports, the two
    /// endpoints must belong to different elements, every waypoint must be in
    /// range, free and listed at most once, and the stored endpoints are
    /// normalized to `from <= to`. `params` is empty for the definition defaults
    /// or contains exactly one correctly typed value per declared parameter. The
    /// schematic route must contain at least two points. A failed call leaves the
    /// world unchanged.
    pub fn add_line(
        &mut self,
        proto: RegistryId<LineDef>,
        from: ElementPortRef,
        to: ElementPortRef,
        waypoints: Vec<WaypointPortRef>,
        params: Vec<Value>,
        schematic: Vec<Vec2<f32>>,
    ) -> Result<Id<Line>, WorldError> {
        let _ = self;
        let _ = proto;
        let _ = from;
        let _ = to;
        let _ = waypoints;
        let _ = params;
        let _ = schematic;
        todo!()
    }

    /// Removes a line and frees the element waypoints it occupied.
    pub fn remove_line(&mut self, line: Id<Line>) -> Result<Line, WorldError> {
        let _ = line;
        todo!()
    }

    /// Ties two terminals together by merging their nets.
    ///
    /// Contract: the operation is idempotent and order-free; when both terminals
    /// are already on the same net nothing changes, when one is unconnected the
    /// other's net is extended, and when both are connected the smaller net is
    /// merged into the older one. The returned change record lets main emit the
    /// primitive protocol updates without re-running the merge policy.
    pub fn connect(
        &mut self,
        a: ElementPortRef,
        b: ElementPortRef,
    ) -> Result<ConnectChange, WorldError> {
        let _ = (a, b);
        todo!("merge the terminals' nets and update both element slots")
    }

    /// Detaches a terminal from its net. A net that becomes empty is removed.
    pub fn disconnect(&mut self, terminal: ElementPortRef) -> Result<DisconnectChange, WorldError> {
        let _ = self;
        let _ = terminal;
        todo!()
    }

    /// Replaces the single-line placement of one element.
    pub fn set_element_schematic(
        &mut self,
        element: Id<Element>,
        placement: SchematicPlacement,
    ) -> Result<(), WorldError> {
        let _ = (self, element, placement);
        todo!("replace the element's schematic placement")
    }

    /// Replaces the complete single-line route of one line.
    ///
    /// The route must contain at least two points. The derived route from
    /// [`World::derive_line_schematic`] is only the line's own shape; client
    /// rendering adds the element-to-line connector segments from its resource
    /// pack anchors.
    pub fn set_line_schematic(
        &mut self,
        line: Id<Line>,
        route: Vec<Vec2<f32>>,
    ) -> Result<(), WorldError> {
        let _ = (self, line, route);
        todo!("replace the line's schematic route")
    }

    /// Sets the displayed name of a line; empty means untitled.
    pub fn set_line_name(&mut self, line: Id<Line>, name: Str) -> Result<(), WorldError> {
        let _ = (self, line, name);
        todo!("replace the line display name")
    }

    /// Adds an empty manual line group.
    pub fn add_line_group(&mut self) -> Id<LineGroup> {
        let _ = self;
        todo!("insert an empty line group")
    }

    /// Removes a line group and clears the member lines' group slots.
    pub fn remove_line_group(&mut self, group: Id<LineGroup>) -> Result<LineGroup, WorldError> {
        let _ = (self, group);
        todo!("remove the line group and clear its members")
    }

    /// Puts a line in a group, or clears its group when `group` is `None`.
    pub fn set_line_group(
        &mut self,
        line: Id<Line>,
        group: Option<Id<LineGroup>>,
    ) -> Result<(), WorldError> {
        let _ = (self, line, group);
        todo!("set the line's manual group")
    }

    /// Sets the displayed name of a line group; empty means untitled.
    pub fn set_line_group_name(
        &mut self,
        group: Id<LineGroup>,
        name: Str,
    ) -> Result<(), WorldError> {
        let _ = (self, group, name);
        todo!("replace the line group display name")
    }

    /// Checks the object, terrain and simulation-state invariants; used by
    /// document loading and by the integration harness.
    ///
    /// The walk is non-recursive: every element, net and line is visited once from
    /// the arenas. For each element it also checks that the internal network
    /// slots line up with the definition, that every node index is below the
    /// element's `node_count`, and that each external port group resolves to one
    /// node. The terrain geometry is checked by
    /// [`Terrain::check_invariants`], and every stored tile state is checked
    /// against the world's immutable tile registry. The simulation state must
    /// have a positive `steps_per_tick`, a finite non-negative time and a
    /// status valid for a loaded document. Every line schematic route must
    /// contain at least two points.
    pub fn check_invariants(&self) -> Result<(), WorldError> {
        let _ = self;
        todo!("walk the terrain, simulation state, elements, nets and lines")
    }

    /// Checks that an endpoint addresses an existing element and a declared
    /// external port.
    #[allow(dead_code)]
    fn check_port(&self, terminal: ElementPortRef) -> Result<(), WorldError> {
        let _ = terminal;
        todo!("check_port")
    }
}

/// Encodes a world together with the behavior pack it owns.
///
/// Layout: the [`BehaviorPack`] first (schema version, content hash and every
/// behavior table), then the finite terrain, the [`SimState`], and the object
/// arenas in fixed order (nets, elements, lines, manual line groups). Element
/// instances are written whole, including their internal networks and node
/// counts, so a decoded document reproduces the same internal topology without
/// recomputing it. Vacant slots are preserved (`Slab::entry` /
/// `Slab::from_entries`) so handles in other parts of the document keep
/// addressing the same objects.
///
/// The behavior pack is part of the world, so a save needs no external content
/// header and no external registry argument. The client's resource pack is never
/// encoded.
impl Encode for World {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = (sink, self);
        todo!("write the behavior pack, the terrain, the simulation state and the arenas")
    }
}

/// Decodes a world written by [`World::encode`](Encode::encode).
///
/// The behavior pack is decoded first and its schema is checked against
/// [`crate::registry::SCHEMA_VERSION`]; a mismatching schema is rejected before
/// any table is reinterpreted. The decoded terrain, tile states and object
/// references are validated against that pack. A corrupted save is rejected
/// here; it is never silently reinterpreted against the platform's current
/// content. The resource pack takes no part in the save.
impl Decode for World {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let _ = source;
        todo!("read the behavior pack, the terrain, the simulation state and the arenas")
    }
}

/// Simulation phase of one document, mirrored to render for the tab and the
/// view chrome.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DocumentStatus {
    /// Loaded and paused.
    Paused,
    /// Loaded and stepping.
    Running,
    /// Loaded with errors that block simulation (for example an unsolvable
    /// island); the world can still be edited.
    Faulted,
}

/// Mirrored simulation run state of one document.
///
/// This is part of [`World`], so every replica sees the same phase, simulation
/// time, start time of day and steps per tick. Main-only transient data
/// (pending paused-step time, diagnostics and the last frame) is not part of
/// this value; it stays in main's document runtime.
#[derive(Clone, Debug, PartialEq)]
pub struct SimState {
    /// Simulation phase shown in the tab; a document steps only when
    /// [`DocumentStatus::Running`].
    pub status: DocumentStatus,
    /// Simulation time of the last accepted step, in seconds.
    pub time: f64,
    /// Time of day at `time == 0`, in seconds since midnight.
    pub start_time_of_day: f64,
    /// Core steps advanced per loop tick when running; must be positive.
    pub steps_per_tick: u32,
}

impl SimState {
    /// A paused document at time zero with the default step count: the state
    /// of a freshly created document.
    pub fn new() -> SimState {
        SimState {
            status: DocumentStatus::Paused,
            time: 0.0,
            start_time_of_day: 6.0 * 3600.0,
            steps_per_tick: 10,
        }
    }

    /// Whether the document tick should advance this document.
    pub fn running(&self) -> bool {
        matches!(self.status, DocumentStatus::Running)
    }

    /// Current time of day in seconds since midnight.
    pub fn time_of_day(&self) -> f64 {
        (self.start_time_of_day + self.time).rem_euclid(86_400.0)
    }
}

impl Default for SimState {
    /// A paused document at time zero.
    fn default() -> SimState {
        SimState::new()
    }
}

/// The part of a document that both sides hold identically: its electrical
/// object world (including the finite terrain regions and the simulation run
/// state) and the tab metadata both sides display.
///
/// This is the only part of a document that crosses the workspace wire form. It
/// is stored as [`Document::shared`]; each side adds its own private
/// [`Document::extra`] on top and never sends it.
///
/// The behavior pack inside [`SharedDocumentPart::world`] belongs to that world.
/// It is encoded by the world's own codec and travels in
/// [`crate::proto::s2c::ServerToClient::NewDocument`] when the document is
/// introduced; a replica builds its world from the same pack. It is never a
/// session-wide value and never changes after the world is created. The client's
/// global resource pack is not part of the shared document.
#[derive(Clone, Debug, PartialEq)]
pub struct SharedDocumentPart {
    /// The document's electrical object world, its terrain and its simulation
    /// run state.
    pub world: World,
    /// Displayed title (file stem, or "untitled N").
    pub title: Str,
    /// File path once the document has been saved or opened.
    pub path: Option<Str>,
    /// Whether there are unsaved edits.
    pub dirty: bool,
}

/// One open document as held by one replica: the [`SharedDocumentPart`] both
/// sides keep equal, plus the per-side `extra` data that never crosses the wire.
///
/// Main's extra holds everything render neither needs nor may see: the compiled
/// circuit, the bindings between circuit elements and world electrical
/// elements, the main-only simulation scratch (pending paused-step time,
/// diagnostics and the last frame) and the session-only
/// [`crate::proto::DocumentIds`] tables.
/// Render's extra holds its own `DocumentIds`. Terrain and the mirrored
/// simulation state are not extra data: they are inside `shared.world`.
///
/// The extra data is derived from the shared part when the document is inserted
/// or when the shared world changes; it is replica-private state and must never
/// be edited from the peer. Nothing in the wire form mentions `E`, so both sides
/// may use different concrete types for the same document.
///
/// Invariants:
/// * `extra` stays consistent with `shared`: main's circuit is compiled from
///   `shared.world`; terrain and simulation state are read from `shared.world`;
/// * a [`DocId`] names the same document on both sides even though the concrete
///   `E` differs.
#[derive(Clone, Debug, PartialEq)]
pub struct Document<E> {
    /// The part of the document mirrored between main and render.
    pub shared: SharedDocumentPart,
    /// Replica-private data derived from `shared`; never part of the wire form.
    pub extra: E,
}

/// Handle of one document in a [`Workspace`].
///
/// Main allocates every `DocId` and never reuses one: closing a document retires
/// its identity. The identity names a document, not a stable slot in
/// [`Workspace::docs`]; the workspace stores documents in a vector so its order
/// is the tab/creation order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocId(u64);

impl DocId {
    /// Builds a document identity from a raw counter value.
    #[inline]
    pub const fn new(index: u64) -> DocId {
        DocId(index)
    }

    /// Raw counter value.
    #[inline]
    pub const fn index(self) -> u64 {
        self.0
    }
}

impl Encode for DocId {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.0.encode(sink)
    }
}

impl Decode for DocId {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(DocId::new(u64::decode(source)?))
    }
}

/// The workspace shared by main and render: the open documents. The workspace
/// itself does not have the concept of active doc. Active doc only matters on
/// the client side, where each doc is a tab in a multi-tab window, only the
/// active doc is rendered.
///
/// The workspace is generic over `E`, the per-document extra data each side
/// keeps privately (see [`Document`]). Only [`Document::shared`] is mirrored:
/// main owns the authoritative instance, applies validated client requests and
/// broadcasts the accepted changes; render keeps a replica and applies the
/// authoritative [`crate::proto::s2c::ServerToClient::DocumentUpdate`] stream.
/// Messages name documents by [`DocId`]; the session-only
/// [`crate::proto::DocumentIds`] translation tables live in the per-document
/// extra data, never here.
///
/// Terrain and the simulation run state are part of each document's [`World`],
/// so they are mirrored with the other shared data. Tile and region edits and
/// simulation-state changes travel as ordinary
/// [`crate::proto::s2c::ServerToClient::DocumentUpdate`] values; there is no
/// separate terrain or simulation stream. Replicas trust the ordered update
/// stream: wire identities are never reused, so a stale update resolves to no
/// object and is rejected. Divergence is a bug, not a recoverable state.
///
/// Invariants:
/// * `docs` holds every open document once, in tab/creation order; every
///   document's `shared` part is equal on both sides; `extra` is not compared;
/// * a document's terrain is exactly `shared.world.terrain`; no side keeps a
///   second terrain copy.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace<E> {
    /// Open documents in tab/creation order.
    pub docs: Vec<(DocId, Document<E>)>,
}

impl<E> Workspace<E> {
    /// An empty workspace.
    pub fn new() -> Workspace<E> {
        Workspace { docs: Vec::new() }
    }

    /// The document with the given identity, if it is open.
    pub fn get(&self, doc: DocId) -> Option<&Document<E>> {
        self.docs
            .iter()
            .find(|(id, _)| *id == doc)
            .map(|(_, value)| value)
    }

    /// Mutable access to the document with the given identity.
    pub fn get_mut(&mut self, doc: DocId) -> Option<&mut Document<E>> {
        self.docs
            .iter_mut()
            .find(|(id, _)| *id == doc)
            .map(|(_, value)| value)
    }

    /// Inserts a document at the end of the tab order.
    ///
    /// Returns `false` when the identity is already present; the document is not
    /// inserted in that case.
    pub fn insert(&mut self, id: DocId, document: Document<E>) -> bool {
        if self.get(id).is_some() {
            return false;
        }
        self.docs.push((id, document));
        true
    }

    /// Removes and returns the document with the given identity.
    pub fn remove(&mut self, doc: DocId) -> Option<Document<E>> {
        let index = self.docs.iter().position(|(id, _)| *id == doc)?;
        Some(self.docs.remove(index).1)
    }
}

impl<E> Default for Workspace<E> {
    fn default() -> Workspace<E> {
        Workspace::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{DocumentStatus, SimState};
    use crate::registry::tile::TileRegistry;
    use crate::registry::{BehaviorPack, ContentHash, Registry, SCHEMA_VERSION};

    fn empty_behavior_pack() -> BehaviorPack {
        BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            element_def: Registry::default(),
            line_def: Registry::default(),
        }
    }

    #[test]
    fn a_new_world_is_paused_at_zero_and_owns_its_behavior_pack() {
        todo!()
    }

    #[test]
    fn time_of_day_wraps_around_midnight() {
        let mut sim = SimState::default();
        sim.start_time_of_day = 23.5 * 3600.0;
        sim.time = 2.0 * 3600.0;
        assert!((sim.time_of_day() - 1.5 * 3600.0).abs() < 1e-9);
    }

    #[test]
    fn running_is_derived_from_the_status() {
        let mut sim = SimState::default();
        assert!(!sim.running());
        sim.status = DocumentStatus::Running;
        assert!(sim.running());
        sim.status = DocumentStatus::Faulted;
        assert!(!sim.running());
    }
}

impl Encode for Net {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.terminals.encode(sink)
    }
}

impl Decode for Net {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Net {
            terminals: Vec::decode(source)?,
        })
    }
}

impl Encode for ElementInternalNet {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.net.encode(sink)?;
        self.node.encode(sink)
    }
}

impl Decode for ElementInternalNet {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(ElementInternalNet {
            net: InternalNet::decode(source)?,
            node: ElementNodeId::decode(source)?,
        })
    }
}

impl Encode for Element {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = (self, sink);
        todo!("write the element in declaration order")
    }
}

/// Definition-dependent checks (parameter count and types, port and node
/// ranges) need the document's behavior pack, so they run in [`World`]'s decode
/// after the pack has been read, not here.
impl Decode for Element {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let _ = source;
        todo!("read the element in declaration order")
    }
}

impl Encode for Line {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = (self, sink);
        todo!("write the line in declaration order")
    }
}

/// Endpoint and waypoint checks need the behavior pack and the object graph,
/// so they run after the whole world has been decoded.
impl Decode for Line {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let _ = source;
        todo!("read the line in declaration order")
    }
}

impl Encode for LineGroup {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.display_name.as_ref().encode(sink)
    }
}

impl Decode for LineGroup {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(LineGroup {
            display_name: String::decode(source)?.into_boxed_str(),
        })
    }
}

impl Encode for SimState {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.status.encode(sink)?;
        self.time.encode(sink)?;
        self.start_time_of_day.encode(sink)?;
        self.steps_per_tick.encode(sink)
    }
}

impl Decode for SimState {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(SimState {
            status: DocumentStatus::decode(source)?,
            time: f64::decode(source)?,
            start_time_of_day: f64::decode(source)?,
            steps_per_tick: u32::decode(source)?,
        })
    }
}

impl Encode for DocumentStatus {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let tag: u8 = match self {
            DocumentStatus::Paused => 0,
            DocumentStatus::Running => 1,
            DocumentStatus::Faulted => 2,
        };
        tag.encode(sink)
    }
}

impl Decode for DocumentStatus {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(DocumentStatus::Paused),
            1 => Ok(DocumentStatus::Running),
            2 => Ok(DocumentStatus::Faulted),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// Encoded in declaration order: `world`, `title`, `path`, `dirty`.
impl Encode for SharedDocumentPart {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = (self, sink);
        todo!("write the shared document part in declaration order")
    }
}

impl Decode for SharedDocumentPart {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let _ = source;
        todo!("read the shared document part in declaration order")
    }
}
