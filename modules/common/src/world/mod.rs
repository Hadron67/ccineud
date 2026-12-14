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
use ccineud_util::math::Vec2;
use ccineud_util::palette::PalettedContainer;
use ccineud_util::slab::{Entry, Slab};
use ccineud_util::str::Str;

use crate::expression::Value;
use crate::math::{SchematicPlacement, Transform};
use crate::registry::element::{ElementDef, ElementPort, InternalNet};
use crate::registry::line::LineDef;
use crate::registry::tile::{MapPreset, TileSource};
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
    /// The two line endpoints would belong to the same element.
    LineEndpointsSameElement,
    /// A placement transform has a non-finite component or non-positive scale.
    InvalidTransform,
    /// The placement would overlap another element.
    ElementOverlap,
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
            WorldError::LineEndpointsSameElement => {
                f.write_str("both line endpoints belong to the same element")
            }
            WorldError::InvalidTransform => f.write_str("placement transform is invalid"),
            WorldError::ElementOverlap => f.write_str("placement overlaps another element"),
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
        World {
            pack,
            data: WorldData {
                terrain: Terrain::default(),
                sim: SimState::new(),
                nets: Slab::new(),
                elements: Slab::new(),
                lines: Slab::new(),
                line_groups: Slab::new(),
            },
        }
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
        if !(preset.tile_size_m.is_finite() && preset.tile_size_m > 0.0) {
            return Err(TerrainError::Invariant(
                "preset tile size must be positive and finite",
            ));
        }
        let mut terrain = Terrain::new(preset.tile_size_m);
        for region in &preset.regions {
            let cells = u64::from(region.size.x) * u64::from(region.size.y);
            let len = u32::try_from(cells)
                .map_err(|_| TerrainError::Invariant("preset region is too large"))?;
            if region.size.x != 0 && region.size.y != 0 {
                let max_x = i64::from(region.origin.x) + i64::from(region.size.x);
                let max_y = i64::from(region.origin.y) + i64::from(region.size.y);
                let limit = i64::from(i32::MAX) + 1;
                if max_x > limit || max_y > limit {
                    return Err(TerrainError::Invariant(
                        "preset region exceeds the map coordinate range",
                    ));
                }
            }
            if let TileSource::Fixed(state) = region.source {
                if !self.pack.tiles.contains_state(state) {
                    return Err(TerrainError::UnknownTile);
                }
            } else if len != 0 && self.pack.tiles.state_count() == 0 {
                return Err(TerrainError::UnknownTile);
            }
            let tiles = PalettedContainer::from_fn(len, |index| {
                let local_x = index / region.size.y;
                let local_y = index % region.size.y;
                let pos = Vec2::new(
                    (i64::from(region.origin.x) + i64::from(local_x)) as i32,
                    (i64::from(region.origin.y) + i64::from(local_y)) as i32,
                );
                region.source.state_at(&self.pack.tiles, pos)
            });
            terrain.add_region(TerrainRegion {
                origin: region.origin,
                size: region.size,
                tiles,
            })?;
        }
        self.data.terrain = terrain;
        Ok(())
    }

    /// Overwrites tiles inside existing terrain regions.
    ///
    /// Every edit is resolved against this world's immutable tile registry and
    /// must fall inside a region. The whole batch is validated before any cell
    /// is written; a rejected batch leaves the terrain unchanged.
    pub fn set_tiles(&mut self, edits: &[TileEdit]) -> Result<(), WorldError> {
        for edit in edits {
            if self.data.terrain.region_at(edit.pos).is_none() {
                return Err(WorldError::Terrain(TerrainError::NoTerrain));
            }
            if !self.pack.tiles.contains_state(edit.state) {
                return Err(WorldError::Terrain(TerrainError::UnknownTile));
            }
        }
        for edit in edits {
            self.data
                .terrain
                .set_state(edit.pos, edit.state)
                .map_err(WorldError::Terrain)?;
        }
        Ok(())
    }

    /// Adds one finite terrain region, validating its tile states.
    ///
    /// The region is keyed by its origin and must not overlap an existing one.
    pub fn add_terrain_region(&mut self, region: TerrainRegion) -> Result<(), WorldError> {
        for index in 0..region.tiles.len() {
            if !self.pack.tiles.contains_state(region.tiles.get(index)) {
                return Err(WorldError::Terrain(TerrainError::UnknownTile));
            }
        }
        self.data
            .terrain
            .add_region(region)
            .map_err(WorldError::Terrain)
    }

    /// Removes one terrain region by origin.
    pub fn remove_terrain_region(&mut self, origin: TilePos) -> Result<TerrainRegion, WorldError> {
        self.data
            .terrain
            .remove_region(origin)
            .ok_or(WorldError::Terrain(TerrainError::NoTerrain))
    }

    /// Adds an empty net.
    ///
    /// Used by the protocol's `NewNet` update; an empty net is legal between
    /// edits and is removed explicitly.
    pub fn add_net(&mut self) -> Id<Net> {
        Id::new(self.data.nets.insert(Net::default()))
    }

    /// Removes a net that has no terminals.
    pub fn remove_net(&mut self, net: Id<Net>) -> Result<Net, WorldError> {
        let instance = self.data.nets.get(net.index()).ok_or(WorldError::Vacant)?;
        if !instance.terminals.is_empty() {
            return Err(WorldError::NetNotEmpty);
        }
        self.data.nets.remove(net.index()).ok_or(WorldError::Vacant)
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
        self.check_terminal(terminal)?;
        if !self.data.nets.contains(net.index()) {
            return Err(WorldError::Vacant);
        }
        if self.terminal_net(terminal) == Some(net) {
            return Ok(());
        }
        self.unlink_terminal(terminal);
        self.link_terminal(terminal, net);
        Ok(())
    }

    /// Detaches a terminal from its net without removing the emptied net.
    ///
    /// This is the primitive behind the protocol's `Disconnect` update.
    pub fn detach_terminal(&mut self, terminal: ElementPortRef) -> Result<(), WorldError> {
        self.check_terminal(terminal)?;
        if self.terminal_net(terminal).is_none() {
            return Err(WorldError::TerminalNotConnected);
        }
        self.unlink_terminal(terminal);
        Ok(())
    }

    /// Moves an element or changes its placement without checking overlap.
    ///
    /// The editing authority checks with [`World::placement_overlaps`] first;
    /// a replica applies accepted transforms as they are.
    pub fn move_element(
        &mut self,
        element: Id<Element>,
        transform: Transform,
    ) -> Result<(), WorldError> {
        let instance = self
            .data
            .elements
            .get_mut(element.index())
            .ok_or(WorldError::Vacant)?;
        instance.transform = transform;
        Ok(())
    }

    /// Sets the displayed name of an element; empty means untitled.
    pub fn set_element_name(&mut self, element: Id<Element>, name: Str) -> Result<(), WorldError> {
        let instance = self
            .data
            .elements
            .get_mut(element.index())
            .ok_or(WorldError::Vacant)?;
        instance.display_name = name.as_str().into();
        Ok(())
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
        let instance = self
            .data
            .elements
            .get_mut(element.index())
            .ok_or(WorldError::Vacant)?;
        let definition = self
            .pack
            .element_def
            .get(instance.proto)
            .ok_or(WorldError::UnknownProto)?;
        let param = definition
            .params
            .get(index as usize)
            .ok_or(WorldError::ParamOutOfRange)?;
        if !param.typ.accepts(&value) {
            return Err(WorldError::ParamTypeMismatch);
        }
        Ok(instance
            .params
            .get_mut(index as usize)
            .map(|slot| core::mem::replace(slot, value)))
    }

    /// Sets one line parameter by definition index; returns the previous value.
    /// The index and type checks are the same as for element parameters.
    pub fn set_line_param_at(
        &mut self,
        line: Id<Line>,
        index: u32,
        value: Value,
    ) -> Result<Option<Value>, WorldError> {
        let instance = self
            .data
            .lines
            .get_mut(line.index())
            .ok_or(WorldError::Vacant)?;
        let definition = self
            .pack
            .line_def
            .get(instance.proto)
            .ok_or(WorldError::UnknownProto)?;
        let param = definition
            .params
            .get(index as usize)
            .ok_or(WorldError::ParamOutOfRange)?;
        if !param.typ.accepts(&value) {
            return Err(WorldError::ParamTypeMismatch);
        }
        Ok(instance
            .params
            .get_mut(index as usize)
            .map(|slot| core::mem::replace(slot, value)))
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
        let other = self
            .data
            .lines
            .get(line.index())
            .ok_or(WorldError::Vacant)?
            .to_port;
        self.check_terminal(terminal)?;
        if terminal.element == other.element {
            return Err(WorldError::LineEndpointsSameElement);
        }
        let instance = self
            .data
            .lines
            .get_mut(line.index())
            .ok_or(WorldError::Vacant)?;
        instance.from_port = terminal;
        self.normalize_line(line);
        Ok(())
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
        let other = self
            .data
            .lines
            .get(line.index())
            .ok_or(WorldError::Vacant)?
            .from_port;
        self.check_terminal(terminal)?;
        if terminal.element == other.element {
            return Err(WorldError::LineEndpointsSameElement);
        }
        let instance = self
            .data
            .lines
            .get_mut(line.index())
            .ok_or(WorldError::Vacant)?;
        instance.to_port = terminal;
        self.normalize_line(line);
        Ok(())
    }

    /// Mounts a line waypoint between two existing waypoints.
    pub fn insert_line_waypoint(
        &mut self,
        line: Id<Line>,
        waypoint: WaypointPortRef,
        prev: Option<WaypointPortRef>,
        next: Option<WaypointPortRef>,
    ) -> Result<(), WorldError> {
        let instance = self
            .data
            .lines
            .get(line.index())
            .ok_or(WorldError::Vacant)?;
        self.check_waypoint_free(waypoint)?;
        let locate = |target: WaypointPortRef| {
            instance
                .waypoints
                .iter()
                .position(|waypoint| *waypoint == target)
        };
        let index = match (prev, next) {
            (None, None) => 0,
            (Some(prev), None) => {
                locate(prev).ok_or(WorldError::Invariant(
                    "previous waypoint is not on the line",
                ))? + 1
            }
            (None, Some(next)) => {
                locate(next).ok_or(WorldError::Invariant("next waypoint is not on the line"))?
            }
            (Some(prev), Some(next)) => {
                let prev_index = locate(prev).ok_or(WorldError::Invariant(
                    "previous waypoint is not on the line",
                ))?;
                let next_index = locate(next)
                    .ok_or(WorldError::Invariant("next waypoint is not on the line"))?;
                if next_index != prev_index + 1 {
                    return Err(WorldError::Invariant(
                        "previous and next waypoints are not adjacent",
                    ));
                }
                next_index
            }
        };
        self.data
            .lines
            .get_mut(line.index())
            .ok_or(WorldError::Vacant)?
            .waypoints
            .insert(index, waypoint);
        self.rewrite_waypoint_backrefs(line, index);
        Ok(())
    }

    /// Removes a waypoint from a line route.
    pub fn delete_line_waypoint(
        &mut self,
        line: Id<Line>,
        waypoint: WaypointPortRef,
    ) -> Result<(), WorldError> {
        let index = self
            .data
            .lines
            .get(line.index())
            .ok_or(WorldError::Vacant)?
            .waypoints
            .iter()
            .position(|candidate| *candidate == waypoint)
            .ok_or(WorldError::Invariant("waypoint is not on the line"))?;
        let removed = self
            .data
            .lines
            .get_mut(line.index())
            .ok_or(WorldError::Vacant)?
            .waypoints
            .remove(index);
        if let Some(instance) = self.data.elements.get_mut(removed.element.index()) {
            if let Some(slot) = instance.waypoints_lines.get_mut(removed.waypoint as usize) {
                if matches!(*slot, Some(reference) if reference.line == line) {
                    *slot = None;
                }
            }
        }
        self.rewrite_waypoint_backrefs(line, index);
        Ok(())
    }

    /// Whether placing `proto` with `transform` would overlap an element other
    /// than `ignore`.
    ///
    /// This is a query, not a write rule: reading state for prediction and
    /// checking an edit before committing both use the same geometry. The
    /// definition and the transform must be valid; an invalid candidate is an
    /// error rather than a non-overlap result.
    pub fn placement_overlaps(
        &self,
        proto: RegistryId<ElementDef>,
        transform: Transform,
        ignore: Option<Id<Element>>,
    ) -> Result<bool, WorldError> {
        let definition = self
            .pack
            .element_def
            .get(proto)
            .ok_or(WorldError::UnknownProto)?;
        let candidate = footprint(definition, transform)?;
        if let Some(handle) = ignore {
            if !self.data.elements.contains(handle.index()) {
                return Err(WorldError::Vacant);
            }
        }
        for (index, instance) in self.data.elements.iter() {
            if ignore == Some(Id::new(index)) {
                continue;
            }
            let definition = self
                .pack
                .element_def
                .get(instance.proto)
                .ok_or(WorldError::UnknownProto)?;
            let existing = footprint(definition, instance.transform)?;
            if footprints_overlap(candidate, existing) {
                return Ok(true);
            }
        }
        Ok(false)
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
    ///
    /// This does not check overlap: an editing authority checks with
    /// [`World::placement_overlaps`] before committing, while a replica applies
    /// accepted worlds as they are.
    pub fn add_element(
        &mut self,
        proto: RegistryId<ElementDef>,
        transform: Transform,
        schematic: SchematicPlacement,
    ) -> Result<Id<Element>, WorldError> {
        let definition = self
            .pack
            .element_def
            .get(proto)
            .ok_or(WorldError::UnknownProto)?;
        let params: Vec<Value> = definition
            .params
            .iter()
            .map(|param| param.default.clone())
            .collect();
        let (internal_nets, node_count) = plan_internal_nets(definition);
        let instance = Element {
            proto,
            display_name: Box::default(),
            params,
            internal_nets,
            node_count,
            nets: vec![None; definition.ports.len()],
            waypoints_lines: vec![None; definition.waypoint_count as usize],
            transform,
            schematic,
        };
        Ok(Id::new(self.data.elements.insert(instance)))
    }

    /// Removes an element and detaches its terminals from every net.
    ///
    /// Order matters: every terminal is detached before the slot is freed, so the
    /// net arena never keeps a dangling handle to this element. Removal is
    /// rejected while a line still attaches to one of its ports or waypoints
    /// ([`WorldError::ElementInUse`] / [`WorldError::WaypointOccupied`]); the
    /// editor removes those lines first.
    pub fn remove_element(&mut self, element: Id<Element>) -> Result<Element, WorldError> {
        if !self.data.elements.contains(element.index()) {
            return Err(WorldError::Vacant);
        }
        let mut has_endpoint = false;
        let mut has_waypoint = false;
        for (_, line) in self.data.lines.iter() {
            if line.from_port.element == element || line.to_port.element == element {
                has_endpoint = true;
                break;
            }
            if line
                .waypoints
                .iter()
                .any(|waypoint| waypoint.element == element)
            {
                has_waypoint = true;
            }
        }
        if has_endpoint {
            return Err(WorldError::ElementInUse);
        }
        if has_waypoint {
            return Err(WorldError::WaypointOccupied);
        }
        let nets: Vec<Option<Id<Net>>> = self
            .data
            .elements
            .get(element.index())
            .ok_or(WorldError::Vacant)?
            .nets
            .clone();
        for (port, net) in nets.iter().enumerate() {
            let Some(net) = net else {
                continue;
            };
            if let Some(instance) = self.data.nets.get_mut(net.index()) {
                instance.terminals.retain(|terminal| {
                    !(terminal.element == element && terminal.port.index() as usize == port)
                });
            }
        }
        self.data
            .elements
            .remove(element.index())
            .ok_or(WorldError::Vacant)
    }

    /// Adds a line between two element ports, through the given element
    /// waypoints.
    ///
    /// Contract: both endpoints must address existing elements and ports, the two
    /// endpoints must belong to different elements, every waypoint must be in
    /// range, free and listed at most once, and the stored endpoints are
    /// normalized to `from <= to`. `params` is empty for the definition defaults
    /// or contains exactly one correctly typed value per declared parameter. A
    /// failed call leaves the world unchanged.
    pub fn add_line(
        &mut self,
        proto: RegistryId<LineDef>,
        from: ElementPortRef,
        to: ElementPortRef,
        waypoints: Vec<WaypointPortRef>,
        params: Vec<Value>,
    ) -> Result<Id<Line>, WorldError> {
        let definition = self
            .pack
            .line_def
            .get(proto)
            .ok_or(WorldError::UnknownProto)?;
        self.check_terminal(from)?;
        self.check_terminal(to)?;
        if from.element == to.element {
            return Err(WorldError::LineEndpointsSameElement);
        }
        let mut seen: Vec<WaypointPortRef> = Vec::with_capacity(waypoints.len());
        for waypoint in &waypoints {
            self.check_waypoint_free(*waypoint)?;
            if seen.contains(waypoint) {
                return Err(WorldError::WaypointOccupied);
            }
            seen.push(*waypoint);
        }
        let params = if params.is_empty() {
            definition
                .params
                .iter()
                .map(|param| param.default.clone())
                .collect()
        } else {
            if params.len() != definition.params.len() {
                return Err(WorldError::ParamOutOfRange);
            }
            for (param, value) in definition.params.iter().zip(params.iter()) {
                if !param.typ.accepts(value) {
                    return Err(WorldError::ParamTypeMismatch);
                }
            }
            params
        };
        let (from_port, to_port, waypoints) = if from <= to {
            (from, to, waypoints)
        } else {
            (to, from, waypoints.into_iter().rev().collect())
        };
        let instance = Line {
            proto,
            display_name: Box::default(),
            from_port,
            to_port,
            waypoints,
            params,
            group: None,
        };
        let line = Id::new(self.data.lines.insert(instance));
        self.rewrite_waypoint_backrefs(line, 0);
        Ok(line)
    }

    /// Removes a line and frees the element waypoints it occupied.
    pub fn remove_line(&mut self, line: Id<Line>) -> Result<Line, WorldError> {
        let waypoints = self
            .data
            .lines
            .get(line.index())
            .ok_or(WorldError::Vacant)?
            .waypoints
            .clone();
        for waypoint in &waypoints {
            if let Some(instance) = self.data.elements.get_mut(waypoint.element.index()) {
                if let Some(slot) = instance.waypoints_lines.get_mut(waypoint.waypoint as usize) {
                    if matches!(*slot, Some(reference) if reference.line == line) {
                        *slot = None;
                    }
                }
            }
        }
        self.data
            .lines
            .remove(line.index())
            .ok_or(WorldError::Vacant)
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
        self.check_terminal(a)?;
        self.check_terminal(b)?;
        match (self.terminal_net(a), self.terminal_net(b)) {
            (Some(net), Some(other)) if net == other => Ok(ConnectChange {
                net,
                created: false,
                removed: None,
                moved: Vec::new(),
            }),
            (Some(net), Some(other)) => {
                let (survivor, absorbed) = if net.index() <= other.index() {
                    (net, other)
                } else {
                    (other, net)
                };
                let mut moved = self
                    .data
                    .nets
                    .get(absorbed.index())
                    .map(|instance| instance.terminals.clone())
                    .unwrap_or_default();
                moved.sort();
                for terminal in &moved {
                    self.unlink_terminal(*terminal);
                }
                for terminal in &moved {
                    self.link_terminal(*terminal, survivor);
                }
                self.data.nets.remove(absorbed.index());
                Ok(ConnectChange {
                    net: survivor,
                    created: false,
                    removed: Some(absorbed),
                    moved,
                })
            }
            (Some(net), None) => {
                self.link_terminal(b, net);
                Ok(ConnectChange {
                    net,
                    created: false,
                    removed: None,
                    moved: vec![b],
                })
            }
            (None, Some(net)) => {
                self.link_terminal(a, net);
                Ok(ConnectChange {
                    net,
                    created: false,
                    removed: None,
                    moved: vec![a],
                })
            }
            (None, None) => {
                let net = self.add_net();
                self.link_terminal(a, net);
                if a != b {
                    self.link_terminal(b, net);
                }
                let mut moved = vec![a];
                if a != b {
                    moved.push(b);
                }
                moved.sort();
                Ok(ConnectChange {
                    net,
                    created: true,
                    removed: None,
                    moved,
                })
            }
        }
    }

    /// Detaches a terminal from its net. A net that becomes empty is removed.
    pub fn disconnect(&mut self, terminal: ElementPortRef) -> Result<DisconnectChange, WorldError> {
        self.check_terminal(terminal)?;
        let net = self
            .terminal_net(terminal)
            .ok_or(WorldError::TerminalNotConnected)?;
        self.unlink_terminal(terminal);
        let removed = self
            .data
            .nets
            .get(net.index())
            .map(|instance| instance.terminals.is_empty())
            .unwrap_or(true);
        if removed {
            self.data.nets.remove(net.index());
        }
        Ok(DisconnectChange { net, removed })
    }

    /// Replaces the single-line placement of one element.
    pub fn set_element_schematic(
        &mut self,
        element: Id<Element>,
        placement: SchematicPlacement,
    ) -> Result<(), WorldError> {
        let instance = self
            .data
            .elements
            .get_mut(element.index())
            .ok_or(WorldError::Vacant)?;
        instance.schematic = placement;
        Ok(())
    }

    /// Sets the displayed name of a line; empty means untitled.
    pub fn set_line_name(&mut self, line: Id<Line>, name: Str) -> Result<(), WorldError> {
        let instance = self
            .data
            .lines
            .get_mut(line.index())
            .ok_or(WorldError::Vacant)?;
        instance.display_name = name.as_str().into();
        Ok(())
    }

    /// Adds an empty manual line group.
    pub fn add_line_group(&mut self) -> Id<LineGroup> {
        Id::new(self.data.line_groups.insert(LineGroup::default()))
    }

    /// Removes a line group and clears the member lines' group slots.
    pub fn remove_line_group(&mut self, group: Id<LineGroup>) -> Result<LineGroup, WorldError> {
        if !self.data.line_groups.contains(group.index()) {
            return Err(WorldError::Vacant);
        }
        for (_, line) in self.data.lines.iter_mut() {
            if line.group == Some(group) {
                line.group = None;
            }
        }
        self.data
            .line_groups
            .remove(group.index())
            .ok_or(WorldError::Vacant)
    }

    /// Puts a line in a group, or clears its group when `group` is `None`.
    pub fn set_line_group(
        &mut self,
        line: Id<Line>,
        group: Option<Id<LineGroup>>,
    ) -> Result<(), WorldError> {
        if !self.data.lines.contains(line.index()) {
            return Err(WorldError::Vacant);
        }
        if let Some(group) = group {
            if !self.data.line_groups.contains(group.index()) {
                return Err(WorldError::Vacant);
            }
        }
        self.data
            .lines
            .get_mut(line.index())
            .ok_or(WorldError::Vacant)?
            .group = group;
        Ok(())
    }

    /// Sets the displayed name of a line group; empty means untitled.
    pub fn set_line_group_name(
        &mut self,
        group: Id<LineGroup>,
        name: Str,
    ) -> Result<(), WorldError> {
        let instance = self
            .data
            .line_groups
            .get_mut(group.index())
            .ok_or(WorldError::Vacant)?;
        instance.display_name = name.as_str().into();
        Ok(())
    }

    /// Checks that an endpoint addresses an existing element and a declared
    /// external port.
    fn check_terminal(&self, terminal: ElementPortRef) -> Result<(), WorldError> {
        let instance = self
            .data
            .elements
            .get(terminal.element.index())
            .ok_or(WorldError::Vacant)?;
        let definition = self
            .pack
            .element_def
            .get(instance.proto)
            .ok_or(WorldError::UnknownProto)?;
        if usize::from(terminal.port.index()) >= definition.ports.len() {
            return Err(WorldError::PortOutOfRange);
        }
        Ok(())
    }

    /// Checks that a waypoint reference addresses a declared waypoint slot.
    fn check_waypoint_ref(&self, waypoint: WaypointPortRef) -> Result<(), WorldError> {
        let instance = self
            .data
            .elements
            .get(waypoint.element.index())
            .ok_or(WorldError::Vacant)?;
        let definition = self
            .pack
            .element_def
            .get(instance.proto)
            .ok_or(WorldError::UnknownProto)?;
        if waypoint.waypoint >= definition.waypoint_count {
            return Err(WorldError::WaypointOutOfRange);
        }
        Ok(())
    }

    /// Checks that a waypoint reference is in range and free.
    fn check_waypoint_free(&self, waypoint: WaypointPortRef) -> Result<(), WorldError> {
        self.check_waypoint_ref(waypoint)?;
        let instance = self
            .data
            .elements
            .get(waypoint.element.index())
            .ok_or(WorldError::Vacant)?;
        match instance.waypoints_lines.get(waypoint.waypoint as usize) {
            Some(None) => Ok(()),
            Some(Some(_)) => Err(WorldError::WaypointOccupied),
            None => Err(WorldError::Invariant("element waypoint slot is missing")),
        }
    }

    /// Net a terminal is currently attached to, if any.
    fn terminal_net(&self, terminal: ElementPortRef) -> Option<Id<Net>> {
        self.data
            .elements
            .get(terminal.element.index())
            .and_then(|instance| instance.nets.get(terminal.port.index() as usize))
            .copied()
            .flatten()
    }

    /// Attaches a validated terminal to an existing net.
    fn link_terminal(&mut self, terminal: ElementPortRef, net: Id<Net>) {
        if let Some(instance) = self.data.nets.get_mut(net.index()) {
            instance.terminals.push(terminal);
        }
        if let Some(instance) = self.data.elements.get_mut(terminal.element.index()) {
            if let Some(slot) = instance.nets.get_mut(terminal.port.index() as usize) {
                *slot = Some(net);
            }
        }
    }

    /// Removes a terminal from whatever net currently lists it, keeping the net.
    fn unlink_terminal(&mut self, terminal: ElementPortRef) {
        if let Some(net) = self.terminal_net(terminal) {
            if let Some(instance) = self.data.nets.get_mut(net.index()) {
                instance
                    .terminals
                    .retain(|candidate| *candidate != terminal);
            }
        }
        if let Some(instance) = self.data.elements.get_mut(terminal.element.index()) {
            if let Some(slot) = instance.nets.get_mut(terminal.port.index() as usize) {
                *slot = None;
            }
        }
    }

    /// Restores the canonical `from_port <= to_port` line form.
    fn normalize_line(&mut self, line: Id<Line>) {
        let needs_swap = match self.data.lines.get(line.index()) {
            Some(instance) => instance.from_port > instance.to_port,
            None => return,
        };
        if !needs_swap {
            return;
        }
        let Some(instance) = self.data.lines.get_mut(line.index()) else {
            return;
        };
        core::mem::swap(&mut instance.from_port, &mut instance.to_port);
        instance.waypoints.reverse();
        self.rewrite_waypoint_backrefs(line, 0);
    }

    /// Points one element waypoint slot at the given line position.
    fn set_waypoint_backref(&mut self, waypoint: WaypointPortRef, line: Id<Line>, index: u32) {
        if let Some(instance) = self.data.elements.get_mut(waypoint.element.index()) {
            if let Some(slot) = instance.waypoints_lines.get_mut(waypoint.waypoint as usize) {
                *slot = Some(WaypointNodeRef {
                    line,
                    waypoint: index,
                });
            }
        }
    }

    /// Rewrites the element backreferences of every line waypoint at or after
    /// `from`, after an insertion, a deletion or a reversal.
    fn rewrite_waypoint_backrefs(&mut self, line: Id<Line>, from: usize) {
        let waypoints = self
            .data
            .lines
            .get(line.index())
            .and_then(|instance| instance.waypoints.get(from..))
            .map(|slice| slice.to_vec())
            .unwrap_or_default();
        for (offset, waypoint) in waypoints.iter().enumerate() {
            self.set_waypoint_backref(*waypoint, line, (from + offset) as u32);
        }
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
    /// status valid for a loaded document.
    pub fn check_invariants(&self) -> Result<(), WorldError> {
        self.data
            .terrain
            .check_invariants()
            .map_err(WorldError::Terrain)?;
        for region in self.data.terrain.regions.values() {
            for state in region.tiles.iter() {
                if !self.pack.tiles.contains_state(state) {
                    return Err(WorldError::Invariant(
                        "terrain tile state is not in the tile registry",
                    ));
                }
            }
        }

        let sim = &self.data.sim;
        if sim.steps_per_tick == 0 {
            return Err(WorldError::Invariant("steps per tick is zero"));
        }
        if !(sim.time.is_finite() && sim.time >= 0.0) {
            return Err(WorldError::Invariant("simulation time is invalid"));
        }
        if !sim.start_time_of_day.is_finite() {
            return Err(WorldError::Invariant("start time of day is not finite"));
        }

        for (index, element) in self.data.elements.iter() {
            let handle = Id::new(index);
            let definition =
                self.pack
                    .element_def
                    .get(element.proto)
                    .ok_or(WorldError::Invariant(
                        "element prototype is not in the registry",
                    ))?;
            if element.params.len() != definition.params.len() {
                return Err(WorldError::Invariant("element parameter count"));
            }
            for (param, value) in definition.params.iter().zip(element.params.iter()) {
                if !param.typ.accepts(value) {
                    return Err(WorldError::Invariant("element parameter type"));
                }
            }
            let (expected_nets, expected_nodes) = plan_internal_nets(definition);
            if element.internal_nets.len() as u32 != definition.internal_net_count()
                || element.internal_nets != expected_nets
            {
                return Err(WorldError::Invariant("element internal net layout"));
            }
            if element.node_count != expected_nodes {
                return Err(WorldError::Invariant("element node count"));
            }
            for slot in &element.internal_nets {
                if u32::from(slot.node.index()) >= element.node_count {
                    return Err(WorldError::Invariant("element node index"));
                }
            }
            if element.nets.len() != definition.ports.len() {
                return Err(WorldError::Invariant("element port count"));
            }
            if element.waypoints_lines.len() != definition.waypoint_count as usize {
                return Err(WorldError::Invariant("element waypoint count"));
            }
            for (port, net) in element.nets.iter().enumerate() {
                let Some(net) = net else {
                    continue;
                };
                let Some(instance) = self.data.nets.get(net.index()) else {
                    return Err(WorldError::Invariant("element net is vacant"));
                };
                let terminals = instance
                    .terminals
                    .iter()
                    .filter(|terminal| {
                        terminal.element == handle && terminal.port.index() as usize == port
                    })
                    .count();
                if terminals != 1 {
                    return Err(WorldError::Invariant("element net backreference"));
                }
            }
        }

        for (index, net) in self.data.nets.iter() {
            let handle = Id::new(index);
            for (position, terminal) in net.terminals.iter().enumerate() {
                if net.terminals[..position].contains(terminal) {
                    return Err(WorldError::Invariant("duplicate terminal in net"));
                }
                self.check_port(*terminal)
                    .map_err(|_| WorldError::Invariant("net terminal does not resolve"))?;
                let element = self
                    .data
                    .elements
                    .get(terminal.element.index())
                    .ok_or(WorldError::Invariant("net terminal does not resolve"))?;
                if !matches!(
                    element.nets.get(terminal.port.index() as usize),
                    Some(Some(back)) if *back == handle
                ) {
                    return Err(WorldError::Invariant("net terminal backreference"));
                }
            }
        }

        for (index, line) in self.data.lines.iter() {
            let handle = Id::new(index);
            let definition = self
                .pack
                .line_def
                .get(line.proto)
                .ok_or(WorldError::Invariant(
                    "line prototype is not in the registry",
                ))?;
            if line.params.len() != definition.params.len() {
                return Err(WorldError::Invariant("line parameter count"));
            }
            for (param, value) in definition.params.iter().zip(line.params.iter()) {
                if !param.typ.accepts(value) {
                    return Err(WorldError::Invariant("line parameter type"));
                }
            }
            self.check_port(line.from_port)
                .map_err(|_| WorldError::Invariant("line endpoint does not resolve"))?;
            self.check_port(line.to_port)
                .map_err(|_| WorldError::Invariant("line endpoint does not resolve"))?;
            if line.from_port.element == line.to_port.element {
                return Err(WorldError::Invariant(
                    "line endpoints belong to the same element",
                ));
            }
            if line.from_port > line.to_port {
                return Err(WorldError::Invariant("line endpoint order"));
            }
            let mut seen: Vec<WaypointPortRef> = Vec::with_capacity(line.waypoints.len());
            for (position, waypoint) in line.waypoints.iter().enumerate() {
                if seen.contains(waypoint) {
                    return Err(WorldError::Invariant("duplicate waypoint on line"));
                }
                seen.push(*waypoint);
                let element = self
                    .data
                    .elements
                    .get(waypoint.element.index())
                    .ok_or(WorldError::Invariant("line waypoint does not resolve"))?;
                let element_definition =
                    self.pack
                        .element_def
                        .get(element.proto)
                        .ok_or(WorldError::Invariant(
                            "line waypoint prototype is not in the registry",
                        ))?;
                if waypoint.waypoint >= element_definition.waypoint_count {
                    return Err(WorldError::Invariant("line waypoint index"));
                }
                let Some(Some(reference)) = element.waypoints_lines.get(waypoint.waypoint as usize)
                else {
                    return Err(WorldError::Invariant("line waypoint backreference"));
                };
                if reference.line != handle {
                    return Err(WorldError::Invariant("line waypoint backreference"));
                }
                if reference.waypoint as usize != position {
                    return Err(WorldError::Invariant("line waypoint position"));
                }
            }
            if let Some(group) = line.group {
                if !self.data.line_groups.contains(group.index()) {
                    return Err(WorldError::Invariant("line group is vacant"));
                }
            }
        }

        Ok(())
    }

    /// Checks that an endpoint addresses an existing element and a declared
    /// external port.
    #[allow(dead_code)]
    fn check_port(&self, terminal: ElementPortRef) -> Result<(), WorldError> {
        let element = self
            .data
            .elements
            .get(terminal.element.index())
            .ok_or(WorldError::Vacant)?;
        let definition = self
            .pack
            .element_def
            .get(element.proto)
            .ok_or(WorldError::UnknownProto)?;
        if usize::from(terminal.port.index()) >= definition.ports.len() {
            return Err(WorldError::PortOutOfRange);
        }
        Ok(())
    }
}

/// World-space vertical extent and horizontal rectangle of a transformed box.
#[derive(Copy, Clone)]
struct Footprint {
    center: Vec2<f32>,
    half: Vec2<f32>,
    ux: Vec2<f32>,
    uy: Vec2<f32>,
    bottom: f32,
    top: f32,
}

fn footprint(definition: &ElementDef, transform: Transform) -> Result<Footprint, WorldError> {
    if !(transform.pos.x.is_finite()
        && transform.pos.y.is_finite()
        && transform.pos.z.is_finite()
        && transform.yaw.is_finite()
        && transform.scale.is_finite()
        && transform.scale > 0.0)
    {
        return Err(WorldError::InvalidTransform);
    }
    let lower = definition.bounding_box.lower;
    let upper = definition.bounding_box.upper;
    let (sin, cos) = transform.yaw.sin_cos();
    let ux = Vec2::new(cos, sin);
    let uy = Vec2::new(-sin, cos);
    let center_x = (lower.x + upper.x) * 0.5 * transform.scale;
    let center_y = (lower.y + upper.y) * 0.5 * transform.scale;
    Ok(Footprint {
        center: Vec2::new(
            transform.pos.x + center_x * ux.x + center_y * uy.x,
            transform.pos.y + center_x * ux.y + center_y * uy.y,
        ),
        half: Vec2::new(
            (upper.x - lower.x) * 0.5 * transform.scale,
            (upper.y - lower.y) * 0.5 * transform.scale,
        ),
        ux,
        uy,
        bottom: transform.pos.z + lower.z * transform.scale,
        top: transform.pos.z + upper.z * transform.scale,
    })
}

fn footprints_overlap(first: Footprint, second: Footprint) -> bool {
    if first.bottom >= second.top || second.bottom >= first.top {
        return false;
    }
    let delta = second.center - first.center;
    for axis in [first.ux, first.uy, second.ux, second.uy] {
        let first_radius =
            first.half.x * axis.dot(first.ux).abs() + first.half.y * axis.dot(first.uy).abs();
        let second_radius =
            second.half.x * axis.dot(second.ux).abs() + second.half.y * axis.dot(second.uy).abs();
        if delta.dot(axis).abs() >= first_radius + second_radius {
            return false;
        }
    }
    true
}

/// Plans the instance node structure of one element definition.
///
/// Internal networks are merged through the definition's port groups with a
/// union-find: networks of one group share a node, and a network exposed by
/// several groups makes those groups share theirs. Every component is numbered
/// by its smallest internal network index, so private networks (exposed by no
/// group) keep one node each. Returns one slot per internal network and the
/// total node count.
fn plan_internal_nets(definition: &ElementDef) -> (Vec<ElementInternalNet>, u32) {
    let count = definition.internal_net_count() as usize;
    let mut parent: Vec<usize> = (0..count).collect();
    for port in &definition.ports {
        let nets = port.sorted_nets();
        let Some(first) = nets
            .iter()
            .map(|net| net.index() as usize)
            .find(|index| *index < count)
        else {
            continue;
        };
        for net in &nets {
            let index = net.index() as usize;
            if index < count {
                union_sets(&mut parent, first, index);
            }
        }
    }

    let mut roots = Vec::with_capacity(count);
    for index in 0..count {
        roots.push(find_root(&mut parent, index));
    }
    let mut node_of_root: Vec<Option<u16>> = vec![None; count];
    let mut nodes = Vec::with_capacity(count);
    let mut node_count = 0u32;
    for (index, root) in roots.iter().enumerate() {
        let node = match node_of_root[*root] {
            Some(node) => node,
            None => {
                let node = node_count as u16;
                node_of_root[*root] = Some(node);
                node_count += 1;
                node
            }
        };
        nodes.push(ElementInternalNet {
            net: InternalNet::new(index as u16),
            node: ElementNodeId::new(node),
        });
    }
    (nodes, node_count)
}

/// Finds the representative of a union-find set, compressing the path.
fn find_root(parent: &mut [usize], mut index: usize) -> usize {
    let mut root = index;
    while parent[root] != root {
        root = parent[root];
    }
    while parent[index] != root {
        let next = parent[index];
        parent[index] = root;
        index = next;
    }
    root
}

/// Joins two union-find sets.
fn union_sets(parent: &mut [usize], left: usize, right: usize) {
    let left_root = find_root(parent, left);
    let right_root = find_root(parent, right);
    if left_root != right_root {
        parent[right_root] = left_root;
    }
}

/// Writes a slab slot by slot: the `u32` slot count, then one `u8` tag per slot
/// (`0` vacant, `1` occupied) followed by the value when occupied.
fn encode_slab<T: Encode, W: Write + ?Sized>(
    slab: &Slab<T>,
    sink: &mut W,
) -> Result<(), CodecError<W::Err>> {
    let count = u32::try_from(slab.capacity()).map_err(|_| CodecError::Unsupported)?;
    count.encode(sink)?;
    for index in 0..count {
        match slab.entry(index) {
            Some(Entry::Occupied { value }) => {
                1u8.encode(sink)?;
                value.encode(sink)?;
            }
            Some(Entry::Vacant { .. }) => 0u8.encode(sink)?,
            None => return Err(CodecError::Malformed),
        }
    }
    Ok(())
}

/// Reads a slab written by [`encode_slab`]; the free list is rebuilt by
/// [`Slab::from_entries`].
fn decode_slab<T: Decode, R: Read + ?Sized>(source: &mut R) -> Result<Slab<T>, CodecError<R::Err>> {
    let count = u32::decode(source)?;
    let mut entries = Vec::new();
    for _ in 0..count {
        match u8::decode(source)? {
            0 => entries.push(Entry::Vacant { next: None }),
            1 => entries.push(Entry::Occupied {
                value: T::decode(source)?,
            }),
            _ => return Err(CodecError::Malformed),
        }
    }
    Ok(Slab::from_entries(entries))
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
        self.pack.encode(sink)?;
        self.data.terrain.encode(sink)?;
        self.data.sim.encode(sink)?;
        encode_slab(&self.data.nets, sink)?;
        encode_slab(&self.data.elements, sink)?;
        encode_slab(&self.data.lines, sink)?;
        encode_slab(&self.data.line_groups, sink)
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
        let pack = BehaviorPack::decode(source)?;
        let world = World {
            pack,
            data: WorldData {
                terrain: Terrain::decode(source)?,
                sim: SimState::decode(source)?,
                nets: decode_slab(source)?,
                elements: decode_slab(source)?,
                lines: decode_slab(source)?,
                line_groups: decode_slab(source)?,
            },
        };
        world
            .check_invariants()
            .map_err(|_| CodecError::Malformed)?;
        Ok(world)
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
    use ccineud_util::id::Id;
    use ccineud_util::io::{Decode, Encode, Error as CodecError};
    use ccineud_util::math::Vec2;
    use ccineud_util::palette::PalettedContainer;

    use super::terrain::{Terrain, TerrainRegion, TilePos};
    use super::{DocumentStatus, SimState, World, WorldError};
    use crate::math::{SchematicPlacement, Transform};
    use crate::registry::element::ElementDef;
    use crate::registry::tag::TagSet;
    use crate::registry::tile::{TileRegistry, TileStateId};
    use crate::registry::{BehaviorPack, ContentHash, Registry, RegistryId, SCHEMA_VERSION};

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

    fn box_world(
        lower: crate::math::Vec3<f32>,
        upper: crate::math::Vec3<f32>,
    ) -> (World, crate::registry::RegistryId<ElementDef>) {
        let mut elements = crate::registry::RegistryBuilder::new();
        elements.add(
            "test.box",
            ElementDef {
                bounding_box: crate::registry::element::BoundingBox { lower, upper },
                tags: TagSet::new(),
                ports: Vec::new(),
                waypoint_count: 0,
                primitives: Vec::new(),
                params: Vec::new(),
                outputs: Vec::new(),
            },
        );
        let element_def = elements.finish().unwrap();
        let proto = element_def.find("test.box").unwrap();
        let pack = BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            element_def,
            line_def: Registry::default(),
        };
        (World::new(pack), proto)
    }

    #[test]
    fn placement_overlap_uses_the_three_dimensional_box() {
        let (mut world, proto) = box_world(
            crate::math::Vec3::new(0.0, 0.0, 0.0),
            crate::math::Vec3::new(2.0, 2.0, 2.0),
        );
        let at = |x, y, z| Transform {
            pos: crate::math::Vec3::new(x, y, z),
            yaw: 0.0,
            scale: 1.0,
        };
        assert!(!world
            .placement_overlaps(proto, at(0.0, 0.0, 0.0), None)
            .unwrap());
        let a = world
            .add_element(proto, Transform::IDENTITY, SchematicPlacement::IDENTITY)
            .unwrap();
        assert!(world
            .placement_overlaps(proto, at(1.0, 1.0, 1.0), None)
            .unwrap());
        assert!(!world
            .placement_overlaps(proto, at(1.0, 1.0, 1.0), Some(a))
            .unwrap());
        assert!(!world
            .placement_overlaps(proto, at(2.0, 0.0, 0.0), None)
            .unwrap());
        assert!(world
            .placement_overlaps(proto, at(1.9, 0.0, 0.0), None)
            .unwrap());
        assert!(!world
            .placement_overlaps(proto, at(0.0, 0.0, 2.0), None)
            .unwrap());
        assert!(world
            .placement_overlaps(proto, at(0.0, 0.0, 1.9), None)
            .unwrap());
        assert_eq!(
            world.placement_overlaps(proto, at(f32::NAN, 0.0, 0.0), None),
            Err(WorldError::InvalidTransform)
        );
        assert_eq!(
            world.placement_overlaps(proto, at(0.0, 0.0, 0.0), Some(Id::new(9))),
            Err(WorldError::Vacant)
        );
        assert_eq!(
            world.placement_overlaps(RegistryId::<ElementDef>::new(9), at(0.0, 0.0, 0.0), None),
            Err(WorldError::UnknownProto)
        );
    }

    #[test]
    fn placement_overlap_follows_rotation_and_scale() {
        let (mut world, proto) = box_world(
            crate::math::Vec3::new(-1.0, -1.0, -1.0),
            crate::math::Vec3::new(1.0, 1.0, 1.0),
        );
        world
            .add_element(
                proto,
                Transform {
                    pos: crate::math::Vec3::ZERO,
                    yaw: std::f32::consts::FRAC_PI_4,
                    scale: 2.0,
                },
                SchematicPlacement::IDENTITY,
            )
            .unwrap();
        let at = |x| Transform {
            pos: crate::math::Vec3::new(x, 0.0, 0.0),
            yaw: 0.0,
            scale: 1.0,
        };
        // The doubled, quarter-turned box reaches about 2.83 along x.
        assert!(!world.placement_overlaps(proto, at(4.0), None).unwrap());
        assert!(world.placement_overlaps(proto, at(3.8), None).unwrap());
        assert_eq!(
            world.placement_overlaps(
                proto,
                Transform {
                    pos: crate::math::Vec3::ZERO,
                    yaw: 0.0,
                    scale: 0.0,
                },
                None
            ),
            Err(WorldError::InvalidTransform)
        );
    }

    #[test]
    fn a_new_world_is_paused_at_zero_and_owns_its_behavior_pack() {
        let pack = empty_behavior_pack();
        let world = World::new(pack.clone());
        assert_eq!(world.behavior_pack(), &pack);
        assert_eq!(world.data.sim, SimState::new());
        assert_eq!(world.data.sim.status, DocumentStatus::Paused);
        assert_eq!(world.data.sim.time, 0.0);
        assert!(world.data.nets.is_empty());
        assert!(world.data.elements.is_empty());
        assert!(world.data.lines.is_empty());
        assert!(world.data.line_groups.is_empty());
        assert!(world.data.terrain.regions.is_empty());
        assert_eq!(world.check_invariants(), Ok(()));
    }

    #[test]
    fn an_empty_world_round_trips_byte_for_byte() {
        let world = World::new(empty_behavior_pack());
        let bytes = world.to_bytes().unwrap();
        let decoded = World::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, world);
        assert_eq!(decoded.check_invariants(), Ok(()));
        assert_eq!(decoded.to_bytes().unwrap(), bytes);
    }

    #[test]
    fn a_damaged_object_arena_is_rejected() {
        let mut truncated = empty_behavior_pack().to_bytes().unwrap();
        Terrain::default().encode(&mut truncated).unwrap();
        SimState::new().encode(&mut truncated).unwrap();
        2u32.encode(&mut truncated).unwrap();
        assert!(World::from_bytes(&truncated).is_err());

        let mut bad_tag = empty_behavior_pack().to_bytes().unwrap();
        Terrain::default().encode(&mut bad_tag).unwrap();
        SimState::new().encode(&mut bad_tag).unwrap();
        1u32.encode(&mut bad_tag).unwrap();
        2u8.encode(&mut bad_tag).unwrap();
        assert!(matches!(
            World::from_bytes(&bad_tag),
            Err(CodecError::Malformed)
        ));
    }

    #[test]
    fn a_terrain_state_outside_the_pack_is_rejected() {
        let mut world = World::new(empty_behavior_pack());
        let mut terrain = Terrain::new(1.0);
        terrain
            .add_region(TerrainRegion {
                origin: TilePos::new(0, 0),
                size: Vec2::new(1, 1),
                tiles: PalettedContainer::new(1, TileStateId::new(0)),
            })
            .unwrap();
        world.data.terrain = terrain;
        assert!(matches!(
            world.check_invariants(),
            Err(WorldError::Invariant(_))
        ));
        let bytes = world.to_bytes().unwrap();
        assert!(matches!(
            World::from_bytes(&bytes),
            Err(CodecError::Malformed)
        ));
    }

    #[test]
    #[cfg(feature = "content")]
    fn an_edited_world_round_trips_byte_for_byte() {
        use super::{ElementPortRef, Transform};
        use crate::content::{BuiltinContent, ContentSource};
        use crate::math::SchematicPlacement;
        use crate::registry::element::ElementPort;

        let pack = BuiltinContent::new().build().unwrap();
        let bus = pack.element_def.find("element.bus").unwrap();
        let load = pack.element_def.find("element.load").unwrap();
        let overhead = pack.line_def.find("line.overhead").unwrap();
        let mut world = World::new(pack);
        let a = world
            .add_element(bus, Transform::IDENTITY, SchematicPlacement::IDENTITY)
            .unwrap();
        let b = world
            .add_element(load, Transform::IDENTITY, SchematicPlacement::IDENTITY)
            .unwrap();
        let from = ElementPortRef {
            element: a,
            port: ElementPort::new(0),
        };
        let to = ElementPortRef {
            element: b,
            port: ElementPort::new(0),
        };
        let _empty_net = world.add_net();
        world.connect(from, to).unwrap();
        let line = world
            .add_line(overhead, from, to, Vec::new(), Vec::new())
            .unwrap();
        let group = world.add_line_group();
        world.set_line_group(line, Some(group)).unwrap();
        assert_eq!(world.check_invariants(), Ok(()));

        let bytes = world.to_bytes().unwrap();
        let decoded = World::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.check_invariants(), Ok(()));
        assert_eq!(decoded.data.elements.len(), 2);
        assert_eq!(decoded.data.nets.len(), 2);
        assert_eq!(decoded.data.lines.len(), 1);
        assert_eq!(decoded.data.line_groups.len(), 1);
        assert_eq!(decoded.to_bytes().unwrap(), bytes);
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

/// Writes element waypoint slots in slot order with the usual `Option` tag;
/// [`WaypointNodeRef`] has no codec of its own because it only appears here.
fn encode_waypoint_slots<W: Write + ?Sized>(
    slots: &[Option<WaypointNodeRef>],
    sink: &mut W,
) -> Result<(), CodecError<W::Err>> {
    let count = u32::try_from(slots.len()).map_err(|_| CodecError::Unsupported)?;
    count.encode(sink)?;
    for slot in slots {
        match slot {
            None => 0u8.encode(sink)?,
            Some(reference) => {
                1u8.encode(sink)?;
                reference.line.encode(sink)?;
                reference.waypoint.encode(sink)?;
            }
        }
    }
    Ok(())
}

/// Reads element waypoint slots written by [`encode_waypoint_slots`].
fn decode_waypoint_slots<R: Read + ?Sized>(
    source: &mut R,
) -> Result<Vec<Option<WaypointNodeRef>>, CodecError<R::Err>> {
    let count = u32::decode(source)?;
    let mut slots = Vec::with_capacity(count.min(4096) as usize);
    for _ in 0..count {
        match u8::decode(source)? {
            0 => slots.push(None),
            1 => slots.push(Some(WaypointNodeRef {
                line: Id::decode(source)?,
                waypoint: u32::decode(source)?,
            })),
            _ => return Err(CodecError::Malformed),
        }
    }
    Ok(slots)
}

impl Encode for Element {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.proto.encode(sink)?;
        self.display_name.as_ref().encode(sink)?;
        self.params.encode(sink)?;
        self.internal_nets.encode(sink)?;
        self.node_count.encode(sink)?;
        self.nets.encode(sink)?;
        encode_waypoint_slots(&self.waypoints_lines, sink)?;
        self.transform.encode(sink)?;
        self.schematic.encode(sink)
    }
}

/// Definition-dependent checks (parameter count and types, port and node
/// ranges) need the document's behavior pack, so they run in [`World`]'s decode
/// after the pack has been read, not here.
impl Decode for Element {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Element {
            proto: RegistryId::<ElementDef>::decode(source)?,
            display_name: String::decode(source)?.into_boxed_str(),
            params: Vec::<Value>::decode(source)?,
            internal_nets: Vec::<ElementInternalNet>::decode(source)?,
            node_count: u32::decode(source)?,
            nets: Vec::<Option<Id<Net>>>::decode(source)?,
            waypoints_lines: decode_waypoint_slots(source)?,
            transform: Transform::decode(source)?,
            schematic: SchematicPlacement::decode(source)?,
        })
    }
}

impl Encode for Line {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.proto.encode(sink)?;
        self.display_name.as_ref().encode(sink)?;
        self.from_port.encode(sink)?;
        self.to_port.encode(sink)?;
        self.waypoints.encode(sink)?;
        self.params.encode(sink)?;
        self.group.encode(sink)
    }
}

/// Endpoint and waypoint checks need the behavior pack and the object graph,
/// so they run after the whole world has been decoded.
impl Decode for Line {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Line {
            proto: RegistryId::<LineDef>::decode(source)?,
            display_name: String::decode(source)?.into_boxed_str(),
            from_port: ElementPortRef::decode(source)?,
            to_port: ElementPortRef::decode(source)?,
            waypoints: Vec::<WaypointPortRef>::decode(source)?,
            params: Vec::<Value>::decode(source)?,
            group: Option::<Id<LineGroup>>::decode(source)?,
        })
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
        self.world.encode(sink)?;
        self.title.encode(sink)?;
        self.path.encode(sink)?;
        self.dirty.encode(sink)
    }
}

impl Decode for SharedDocumentPart {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(SharedDocumentPart {
            world: World::decode(source)?,
            title: Str::decode(source)?,
            path: Option::<Str>::decode(source)?,
            dirty: bool::decode(source)?,
        })
    }
}

#[cfg(all(test, feature = "content"))]
mod edit_tests {
    use std::collections::HashSet;

    use ccineud_util::math::Vec2;
    use ccineud_util::palette::PalettedContainer;

    use super::{ElementPortRef, Transform, WaypointNodeRef, WaypointPortRef, World, WorldError};
    use crate::content::{BuiltinContent, ContentSource};
    use crate::expression::{Function, FunctionType, Inst, Type};
    use crate::math::SchematicPlacement;
    use crate::registry::element::{ElementDef, ElementPort, InternalNet, PortDef};
    use crate::registry::line::{Characteristics, LineDef};
    use crate::registry::tag::TagSet;
    use crate::registry::tile::{TileRegistry, TileStateId};
    use crate::registry::{
        BehaviorPack, ContentHash, L10nKey, Registry, RegistryBuilder, RegistryKey, SCHEMA_VERSION,
    };
    use crate::world::terrain::{TerrainError, TerrainRegion, TileEdit, TilePos};

    fn builtin_world() -> (World, RegistryKeyProxies) {
        let pack = BuiltinContent::new().build().unwrap();
        let proxies = RegistryKeyProxies {
            bus: pack.element_def.find("element.bus").unwrap(),
            load: pack.element_def.find("element.load").unwrap(),
            overhead: pack.line_def.find("line.overhead").unwrap(),
        };
        (World::new(pack), proxies)
    }

    struct RegistryKeyProxies {
        bus: crate::registry::RegistryId<ElementDef>,
        load: crate::registry::RegistryId<ElementDef>,
        overhead: crate::registry::RegistryId<LineDef>,
    }

    fn terminal(element: super::Id<super::Element>, port: u16) -> ElementPortRef {
        ElementPortRef {
            element,
            port: ElementPort::new(port),
        }
    }

    #[test]
    fn connect_is_idempotent_and_merges_into_the_older_net() {
        let (mut world, proxies) = builtin_world();
        let identity = Transform::IDENTITY;
        let placement = SchematicPlacement::IDENTITY;
        let a = world.add_element(proxies.bus, identity, placement).unwrap();
        let b = world.add_element(proxies.bus, identity, placement).unwrap();
        let c = world.add_element(proxies.bus, identity, placement).unwrap();
        let d = world.add_element(proxies.bus, identity, placement).unwrap();
        let (ta, tb, tc, td) = (
            terminal(a, 0),
            terminal(b, 0),
            terminal(c, 0),
            terminal(d, 0),
        );

        let first = world.connect(ta, tb).unwrap();
        assert!(first.created);
        assert_eq!(first.removed, None);
        assert_eq!(first.moved, vec![ta, tb]);
        let second = world.connect(tb, ta).unwrap();
        assert!(!second.created);
        assert_eq!(second.net, first.net);
        assert_eq!(second.removed, None);
        assert!(second.moved.is_empty());

        let second_net = world.connect(tc, td).unwrap();
        assert!(second_net.created);
        let merged = world.connect(tb, tc).unwrap();
        assert_eq!(merged.net, first.net);
        assert_eq!(merged.removed, Some(second_net.net));
        assert_eq!(merged.moved, vec![tc, td]);
        assert!(!world.data.nets.contains(second_net.net.index()));
        assert_eq!(
            world
                .data
                .nets
                .get(first.net.index())
                .unwrap()
                .terminals
                .len(),
            4
        );

        let disconnected = world.disconnect(td).unwrap();
        assert_eq!(disconnected.net, first.net);
        assert!(!disconnected.removed);
        assert_eq!(world.disconnect(td), Err(WorldError::TerminalNotConnected));
        for port in [ta, tb, tc] {
            world.disconnect(port).unwrap();
        }
        assert!(!world.data.nets.contains(first.net.index()));
    }

    #[test]
    fn a_line_is_added_and_removed_with_its_element_backreferences() {
        let (mut world, proxies) = builtin_world();
        let identity = Transform::IDENTITY;
        let placement = SchematicPlacement::IDENTITY;
        let a = world.add_element(proxies.bus, identity, placement).unwrap();
        let b = world
            .add_element(proxies.load, identity, placement)
            .unwrap();
        let line = world
            .add_line(
                proxies.overhead,
                terminal(a, 0),
                terminal(b, 0),
                Vec::new(),
                Vec::new(),
            )
            .unwrap();
        assert_eq!(world.remove_element(a), Err(WorldError::ElementInUse));
        world.remove_line(line).unwrap();
        assert!(world.data.lines.get(line.index()).is_none());
        let removed = world.remove_element(a).unwrap();
        assert_eq!(removed.proto, proxies.bus);
        assert!(world.data.elements.get(a.index()).is_none());
    }

    #[test]
    fn terrain_preset_edits_and_regions_round_trip() {
        let pack = BuiltinContent::new().build().unwrap();
        let preset = pack
            .map_preset
            .get(pack.map_preset.find("preset.flat").unwrap())
            .unwrap()
            .clone();
        let mut world = World::new(pack);
        world.apply_preset(&preset).unwrap();
        assert!((world.data.terrain.tile_size_m - 10.0).abs() < f32::EPSILON);
        let grass = Vec2::new(0, 0);
        let region = world.data.terrain.region_at(grass).unwrap();
        assert_eq!(region.size, Vec2::new(16, 16));
        assert!(region
            .tiles
            .iter()
            .all(|state| state == TileStateId::new(0)));

        let water = TileStateId::new(1);
        let unknown = TileStateId::new(999);
        let inside = TilePos::new(1, 1);
        assert!(matches!(
            world.set_tiles(&[
                TileEdit {
                    pos: inside,
                    state: water
                },
                TileEdit {
                    pos: TilePos::new(100, 100),
                    state: grass_state()
                },
            ]),
            Err(WorldError::Terrain(TerrainError::NoTerrain))
        ));
        assert_eq!(world.data.terrain.state_at(inside), Some(grass_state()));
        assert_eq!(
            world.set_tiles(&[TileEdit {
                pos: inside,
                state: unknown
            }]),
            Err(WorldError::Terrain(TerrainError::UnknownTile))
        );
        world
            .set_tiles(&[TileEdit {
                pos: inside,
                state: water,
            }])
            .unwrap();
        assert_eq!(world.data.terrain.state_at(inside), Some(water));

        let bad = TerrainRegion {
            origin: Vec2::new(100, 0),
            size: Vec2::new(2, 2),
            tiles: PalettedContainer::new(4, unknown),
        };
        assert_eq!(
            world.add_terrain_region(bad),
            Err(WorldError::Terrain(TerrainError::UnknownTile))
        );
        assert!(world.data.terrain.region_at(Vec2::new(100, 0)).is_none());
        let good = TerrainRegion {
            origin: Vec2::new(100, 0),
            size: Vec2::new(2, 2),
            tiles: PalettedContainer::new(4, grass_state()),
        };
        world.add_terrain_region(good).unwrap();
        assert_eq!(
            world
                .remove_terrain_region(Vec2::new(100, 0))
                .unwrap()
                .origin,
            Vec2::new(100, 0)
        );
        assert_eq!(
            world.remove_terrain_region(Vec2::new(100, 0)),
            Err(WorldError::Terrain(TerrainError::NoTerrain))
        );
    }

    fn grass_state() -> TileStateId {
        TileStateId::new(0)
    }

    #[test]
    fn waypoints_are_inserted_deleted_and_reversed_with_the_line() {
        let (mut world, element, line_def) = waypoint_world();
        let identity = Transform::IDENTITY;
        let placement = SchematicPlacement::IDENTITY;
        let a = world.add_element(element, identity, placement).unwrap();
        let b = world.add_element(element, identity, placement).unwrap();
        let c = world.add_element(element, identity, placement).unwrap();
        let d = world.add_element(element, identity, placement).unwrap();
        let instance = world.data.elements.get(a.index()).unwrap();
        assert_eq!(instance.node_count, 2);
        assert_eq!(
            instance
                .internal_nets
                .iter()
                .map(|slot| slot.node.index())
                .collect::<Vec<_>>(),
            vec![0, 1, 1]
        );
        assert_eq!(instance.nets.len(), 2);
        assert_eq!(instance.waypoints_lines.len(), 2);
        let first = world_element_waypoint(c, 0);
        let second = world_element_waypoint(c, 1);
        let head = world_element_waypoint(d, 0);
        let line = world
            .add_line(
                line_def,
                terminal(a, 0),
                terminal(b, 0),
                vec![first],
                Vec::new(),
            )
            .unwrap();
        assert_eq!(
            world.data.elements.get(c.index()).unwrap().waypoints_lines[0],
            Some(WaypointNodeRef { line, waypoint: 0 })
        );
        world
            .insert_line_waypoint(line, second, Some(first), None)
            .unwrap();
        assert_eq!(
            world.data.lines.get(line.index()).unwrap().waypoints,
            vec![first, second]
        );
        world
            .insert_line_waypoint(line, head, None, Some(first))
            .unwrap();
        let line_value = world.data.lines.get(line.index()).unwrap();
        assert_eq!(line_value.waypoints, vec![head, first, second]);
        assert_eq!(
            world.data.elements.get(c.index()).unwrap().waypoints_lines,
            vec![
                Some(WaypointNodeRef { line, waypoint: 1 }),
                Some(WaypointNodeRef { line, waypoint: 2 }),
            ]
        );
        assert_eq!(
            world.data.elements.get(d.index()).unwrap().waypoints_lines[0],
            Some(WaypointNodeRef { line, waypoint: 0 })
        );
        world.delete_line_waypoint(line, head).unwrap();
        assert_eq!(
            world.data.lines.get(line.index()).unwrap().waypoints,
            vec![first, second]
        );
        assert_eq!(
            world.data.elements.get(d.index()).unwrap().waypoints_lines[0],
            None
        );
        assert_eq!(
            world.data.elements.get(c.index()).unwrap().waypoints_lines,
            vec![
                Some(WaypointNodeRef { line, waypoint: 0 }),
                Some(WaypointNodeRef { line, waypoint: 1 }),
            ]
        );

        // Replacing the start with an endpoint on a later element forces the
        // canonical swap, which reverses the waypoint list and rewrites the
        // element backreferences.
        world.attach_line_start(line, terminal(d, 0)).unwrap();
        let line_value = world.data.lines.get(line.index()).unwrap();
        assert!(line_value.from_port <= line_value.to_port);
        assert_eq!(line_value.waypoints, vec![second, first]);
        assert_eq!(
            world.data.elements.get(c.index()).unwrap().waypoints_lines,
            vec![
                Some(WaypointNodeRef { line, waypoint: 1 }),
                Some(WaypointNodeRef { line, waypoint: 0 }),
            ]
        );
        world.remove_line(line).unwrap();
        assert_eq!(
            world.data.elements.get(c.index()).unwrap().waypoints_lines,
            vec![None, None]
        );
    }

    fn world_element_waypoint(
        element: super::Id<super::Element>,
        waypoint: u32,
    ) -> WaypointPortRef {
        WaypointPortRef { element, waypoint }
    }

    fn waypoint_world() -> (
        World,
        crate::registry::RegistryId<ElementDef>,
        crate::registry::RegistryId<LineDef>,
    ) {
        let mut elements = RegistryBuilder::new();
        elements.add(
            "test.element",
            ElementDef {
                bounding_box: crate::registry::element::BoundingBox {
                    lower: crate::math::Vec3::new(-0.05, -0.05, -0.05),
                    upper: crate::math::Vec3::new(0.05, 0.05, 0.05),
                },
                tags: TagSet::new(),
                ports: vec![
                    PortDef {
                        nets: HashSet::from([InternalNet::new(1), InternalNet::new(2)]),
                    },
                    PortDef {
                        nets: HashSet::from([InternalNet::new(0)]),
                    },
                ],
                waypoint_count: 2,
                primitives: Vec::new(),
                params: Vec::new(),
                outputs: Vec::new(),
            },
        );
        let element_def = elements.finish().unwrap();
        let mut lines = RegistryBuilder::new();
        let constant = || {
            Function::new(
                FunctionType {
                    formal_args: Vec::new(),
                    outputs: vec![Type::F64],
                },
                vec![Inst::PushF64(0.0)],
            )
        };
        lines.add(
            "test.line",
            LineDef {
                name: RegistryKey::<L10nKey>::from_lit("l10n.test.line.name"),
                desc: RegistryKey::<L10nKey>::from_lit("l10n.test.line.desc"),
                tags: TagSet::new(),
                params: Vec::new(),
                outputs: Vec::new(),
                characteristics: Characteristics {
                    resistance: constant(),
                    l: constant(),
                    shunt_capacitance: constant(),
                    grounding_resistance: constant(),
                },
            },
        );
        let line_def = lines.finish().unwrap();
        let element = element_def.find("test.element").unwrap();
        let line = line_def.find("test.line").unwrap();
        let pack = BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            element_def,
            line_def,
        };
        (World::new(pack), element, line)
    }
}
