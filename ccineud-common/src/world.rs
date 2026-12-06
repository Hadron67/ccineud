//! SCAFFOLDING ITEM
//!
//! The world object model shared by main and render: elements, nets, lines and
//! map objects, all owned by slot arenas.
//!
//! The world is pure data plus the small set of structural edits main performs
//! on it. Simulation state (the compiled netlist, the run state, the
//! configuration) lives in `ccineud-main`, not here: this crate must not depend
//! on `ccineud-core`. Main mirrors the electrical part of the world into the
//! core's netlist; render consumes a projected [`crate::proto::SceneGraph`].
//!
//! Handles are [`ccineud_util::Id`] values over the arenas. They carry no
//! generation: removing an object frees its slot and a later insertion may reuse
//! the index, so an old handle can address a new object. Lifetime bookkeeping is
//! the caller's job.
//!
//! Invariants (checked by [`World::check_invariants`]):
//! * an element's `nets` has exactly one entry per external port of its
//!   definition;
//! * a net handle is either vacant or present in the element's `nets`, and the
//!   net lists exactly that terminal back;
//! * every line path has at least two points;
//! * `regs.content_hash` equals the hash main holds for the document.

use std::fmt;

use ccineud_util::io::{Encode, Error as CodecError, Read, Write};
use ccineud_util::{Id, Slab};

use crate::math::{Transform, Vec3};
use crate::registry::element::ElementDef;
use crate::registry::expression::Symbol;
use crate::registry::line::LineDef;
use crate::registry::object::MapObjectDef;
use crate::registry::param::{ParamSet, Value};
use crate::registry::{Registries, RegistryKey};

/// SCAFFOLDING ITEM
///
/// Handle of one net.
pub type NetHandle = Id<Net>;
/// SCAFFOLDING ITEM
///
/// Handle of one element instance.
pub type ElementHandle = Id<Element>;
/// SCAFFOLDING ITEM
///
/// Handle of one map object instance.
pub type PropHandle = Id<Prop>;
/// SCAFFOLDING ITEM
///
/// Handle of one line instance.
pub type LineHandle = Id<Line>;

/// SCAFFOLDING ITEM
///
/// One terminal of one element, as seen by a net.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NetTerminal {
    /// Element the terminal belongs to.
    pub element: ElementHandle,
    /// External port index; must be below the definition's port count.
    pub port: u16,
}

/// SCAFFOLDING ITEM
///
/// One electrical node of the world: the set of element terminals tied together.
///
/// Nets are the world-level counterpart of the core netlist's nodes. An empty
/// net is legal between edits and is removed by [`World::disconnect`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    /// Terminals on this net, in insertion order.
    pub terminals: Vec<NetTerminal>,
    /// Whether the solver should prefer this node as the reference node.
    pub preferred_reference: bool,
}

/// SCAFFOLDING ITEM
///
/// One placed element instance.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// Definition.
    pub proto: RegistryKey<ElementDef>,
    /// Player-visible name; `None` means the name is derived from the
    /// definition and the instance counter.
    pub name: Option<Box<str>>,
    /// Parameter values in definition order.
    pub params: ParamSet,
    /// Net of each external port; `None` means "not connected yet".
    pub nets: Vec<Option<NetHandle>>,
    /// Placement in the world.
    pub transform: Transform,
}

impl Element {
    /// SCAFFOLDING ITEM
    ///
    /// Net of one external port.
    pub fn net(&self, port: u16) -> Option<NetHandle> {
        self.nets.get(port as usize).copied().flatten()
    }
}

/// SCAFFOLDING ITEM
///
/// One placed map object instance (building, equipment or decoration).
#[derive(Clone, Debug, PartialEq)]
pub struct Prop {
    /// Definition.
    pub proto: RegistryKey<MapObjectDef>,
    /// Parameter values in definition order.
    pub params: ParamSet,
    /// Placement in the world.
    pub transform: Transform,
}

/// SCAFFOLDING ITEM
///
/// One drawn line instance.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Definition.
    pub proto: RegistryKey<LineDef>,
    /// Exact routed path in world coordinates, at least two points.
    pub path: Vec<Vec3>,
    /// Parameter values in definition order.
    pub params: ParamSet,
}

/// SCAFFOLDING ITEM
///
/// Structural edit failure of the world model.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WorldError {
    /// The definition key does not belong to the world's registry.
    UnknownProto,
    /// The handle addresses a vacant slot.
    Vacant,
    /// The port index is outside the element's declared ports.
    PortOutOfRange,
    /// The terminal is already connected to a net.
    TerminalAlreadyConnected,
    /// The terminal is not connected.
    TerminalNotConnected,
    /// The line path has fewer than two points.
    DegenerateLine,
    /// An invariant of the world was violated.
    Invariant(&'static str),
}

impl fmt::Display for WorldError {
    /// SCAFFOLDING ITEM
    ///
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorldError::UnknownProto => f.write_str("unknown prototype"),
            WorldError::Vacant => f.write_str("handle addresses a vacant slot"),
            WorldError::PortOutOfRange => f.write_str("port index out of range"),
            WorldError::TerminalAlreadyConnected => f.write_str("terminal already connected"),
            WorldError::TerminalNotConnected => f.write_str("terminal not connected"),
            WorldError::DegenerateLine => f.write_str("line path is degenerate"),
            WorldError::Invariant(message) => write!(f, "world invariant violated: {message}"),
        }
    }
}

/// SCAFFOLDING ITEM
///
/// The game world: registries plus the object arenas.
///
/// The world is owned by `GameSession` in main and cloned nowhere else; render
/// receives projections, never this type. A world owns its own clone of the
/// registries so that a document keeps referencing the content it was opened
/// with even while another document is loaded.
#[derive(Clone, Debug)]
pub struct World {
    /// Content the objects were built against.
    pub regs: Registries,
    /// Electrical nodes.
    pub nets: Slab<Net>,
    /// Element instances.
    pub elements: Slab<Element>,
    /// Map object instances.
    pub props: Slab<Prop>,
    /// Line instances.
    pub lines: Slab<Line>,
}

impl World {
    /// SCAFFOLDING ITEM
    ///
    /// An empty world on top of a registry clone.
    pub fn new(regs: Registries) -> World {
        World {
            regs,
            nets: Slab::new(),
            elements: Slab::new(),
            props: Slab::new(),
            lines: Slab::new(),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// One element.
    pub fn element(&self, handle: ElementHandle) -> Option<&Element> {
        self.elements.get(handle.index())
    }

    /// SCAFFOLDING ITEM
    ///
    /// One element, mutably.
    pub fn element_mut(&mut self, handle: ElementHandle) -> Option<&mut Element> {
        self.elements.get_mut(handle.index())
    }

    /// SCAFFOLDING ITEM
    ///
    /// One net.
    pub fn net(&self, handle: NetHandle) -> Option<&Net> {
        self.nets.get(handle.index())
    }

    /// SCAFFOLDING ITEM
    ///
    /// One map object.
    pub fn prop(&self, handle: PropHandle) -> Option<&Prop> {
        self.props.get(handle.index())
    }

    /// SCAFFOLDING ITEM
    ///
    /// One line.
    pub fn line(&self, handle: LineHandle) -> Option<&Line> {
        self.lines.get(handle.index())
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds an element with the definition's default parameters and no
    /// connections.
    pub fn add_element(
        &mut self,
        proto: RegistryKey<ElementDef>,
        transform: Transform,
    ) -> Result<ElementHandle, WorldError> {
        let def = self
            .regs
            .element_def
            .get(proto)
            .ok_or(WorldError::UnknownProto)?;
        let params = def.default_params();
        let nets = vec![None; def.port_count() as usize];
        let index = self.elements.insert(Element {
            proto,
            name: None,
            params,
            nets,
            transform,
        });
        Ok(Id::new(index))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Removes an element and detaches its terminals from every net.
    ///
    /// Order matters: every terminal is detached before the slot is freed, so the
    /// net arena never keeps a dangling handle to this element.
    pub fn remove_element(&mut self, handle: ElementHandle) -> Result<Element, WorldError> {
        let _ = handle;
        todo!("detach all terminals, then remove the element slot")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds a map object.
    pub fn add_prop(
        &mut self,
        proto: RegistryKey<MapObjectDef>,
        transform: Transform,
    ) -> Result<PropHandle, WorldError> {
        let def = self
            .regs
            .object_def
            .get(proto)
            .ok_or(WorldError::UnknownProto)?;
        let params = ParamSet::defaults(&def.params);
        let index = self.props.insert(Prop {
            proto,
            params,
            transform,
        });
        Ok(Id::new(index))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds a line; the path must contain at least two points.
    pub fn add_line(
        &mut self,
        proto: RegistryKey<LineDef>,
        path: Vec<Vec3>,
        params: ParamSet,
    ) -> Result<LineHandle, WorldError> {
        let def = self
            .regs
            .line_def
            .get(proto)
            .ok_or(WorldError::UnknownProto)?;
        if path.len() < 2 {
            return Err(WorldError::DegenerateLine);
        }
        let params = if params.len() == def.params.len() {
            params
        } else {
            def.default_params()
        };
        let index = self.lines.insert(Line {
            proto,
            path,
            params,
        });
        Ok(Id::new(index))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Sets one parameter value of an element; returns the previous value.
    pub fn set_element_param(
        &mut self,
        handle: ElementHandle,
        key: Symbol,
        value: Value,
    ) -> Result<Option<Value>, WorldError> {
        let element = self.element_mut(handle).ok_or(WorldError::Vacant)?;
        Ok(element.params.set(key, value))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Net a terminal currently belongs to.
    pub fn net_of(&self, terminal: NetTerminal) -> Option<NetHandle> {
        self.element(terminal.element)
            .and_then(|element| element.net(terminal.port))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Ties two terminals together by merging their nets.
    ///
    /// Contract: the operation is idempotent and order-free; when both terminals
    /// are already on the same net nothing changes, when one is unconnected the
    /// other's net is extended, and when both are connected the smaller net is
    /// merged into the older one (the surviving handle is returned).
    pub fn connect(&mut self, a: NetTerminal, b: NetTerminal) -> Result<NetHandle, WorldError> {
        let _ = (a, b);
        todo!("merge the terminals' nets and update both element slots")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Detaches a terminal, splitting its net if the terminal was the only link
    /// between two groups. Vacant nets are removed.
    pub fn disconnect(&mut self, terminal: NetTerminal) -> Result<(), WorldError> {
        let _ = terminal;
        todo!("remove the terminal from its net and maintain the net arena")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Checks the world invariants; used by document loading and by the
    /// integration harness.
    pub fn check_invariants(&self) -> Result<(), WorldError> {
        todo!("walk elements, nets, props and lines")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Serializes the world as the document line format.
    ///
    /// The stream starts with the schema version and the content hash; a reader
    /// rejects a document whose content hash differs from its registry before
    /// decoding any object. Vacant slots are preserved (`Slab::entry` /
    /// `Slab::from_entries`) so that handles in other parts of the document keep
    /// addressing the same objects.
    pub fn save<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = sink;
        todo!("write header, registry reference and the four arenas")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Reads a world written by [`World::save`] against the given registry.
    pub fn load<R: Read + ?Sized>(
        source: &mut R,
        regs: Registries,
    ) -> Result<World, CodecError<R::Err>> {
        let _ = (source, regs);
        todo!("read and verify the header, then rebuild the arenas")
    }
}

/// SCAFFOLDING ITEM
///
/// Encodes a world through [`World::save`]. There is deliberately no `Decode`
/// implementation: decoding needs the registry, so callers use [`World::load`].
impl Encode for World {
    /// SCAFFOLDING ITEM
    ///
    /// Delegates to [`World::save`].
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.save(sink)
    }
}

/// SCAFFOLDING ITEM
///
/// Compile-time assertion that the world can be moved into the web worker that
/// runs `ccineud-main`.
fn _assert_send_sync()
where
    World: Send + Sync,
{
}
