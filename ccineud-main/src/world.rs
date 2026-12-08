//! Main-side authoritative workspace and the world-to-circuit bindings.
//!
//! [`ServerWorkspace`] wraps the shared
//! [`Workspace`] with main's private
//! per-document data [`DocumentRuntime`]. The shared part of each document is
//! mirrored to render; the runtime never crosses the wire.
//!
//! The bindings in this module are the *only* correspondence between the shared
//! object world and the compiled core netlist. They point from world handles to
//! core handles, never the other way: the core is a derived product, so a core
//! handle is meaningful only together with the bindings of the current
//! compilation. There is deliberately no reverse table; a reverse lookup is done
//! on demand by scanning the one-way map, which keeps the invariant "one source
//! of truth" cheap to hold.
//!
//! ## Element instance structure
//!
//! An element instance is not "one core element". It is a small subgraph:
//! external ports ([`Element::nets`]), element-private internal networks
//! ([`Element::internal_nets`]), the nodes those networks and port groups meet
//! at ([`Element::nodes`]), and the electrical and structural primitives of the
//! definition. [`ElementBinds`] records the core counterpart of every part of
//! that subgraph, in definition order, so a later local update can replace one
//! instance without disturbing its neighbours.
//!
//! ## Invariants
//!
//! * every occupied document slot of the workspace carries a runtime, and a
//!   vacant slot carries none;
//! * `terrain.info()` equals the owning document's shared terrain metadata, and
//!   `circuit` is compiled from that document's shared world;
//! * [`CircuitBindings`] covers exactly the elements, lines and nets of the
//!   shared world that the circuit models: no vacant object has a binding and no
//!   modelled object is missing one;
//! * bindings and circuit are replaced together; a world change never leaves a
//!   half-updated binding, and a failed update keeps the previous runtime and
//!   bindings intact;
//! * a [`DocId`] addresses the same document slot on both replicas even though
//!   the concrete runtime differs.

use std::collections::BTreeMap;

use ccineud_common::world::sync::WorkspaceHash;
use ccineud_common::world::terrain::ServerChunkMap;
use ccineud_common::world::{
    DocId, Document, Element, Line, Net, SharedDocumentPart, SharedWorkspace, Workspace,
};
use ccineud_core::model::{Element as CoreElement, Node as CoreNode};
use ccineud_core::world::Circuit;
use ccineud_util::id::Id;
use ccineud_util::slab::Slab;

use crate::host::ChunkStoreId;
use crate::sim::SimState;

/// Handle of one line group.
///
/// A line definition elaborates to one or more core branch elements. Multi-pole
/// lines that are wired together share one group and therefore one binding set;
/// a solo line is a group of one. The handle is main-private and is allocated by
/// the assembler while the document is assembled.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineGroupId(u32);

impl LineGroupId {
    /// Builds a group handle from a raw index.
    pub const fn new(index: u32) -> LineGroupId {
        LineGroupId(index)
    }

    /// Raw group index.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// Core counterpart of one element instance.
///
/// The vectors are positional and follow the definition, never the arena slot:
/// `prim_element` has one entry per *electrical* primitive (structural
/// primitives such as grounding occupy no slot),
/// [`ccineud_common::registry::element::ElementDef::electrical_primitive_count`]
/// gives its length; `net_node` has one entry per internal network, indexed by
/// [`ccineud_common::registry::element::InternalNet::index`]; `port_node` has one
/// entry per external port; `ground` names the node each structural ground
/// primitive marks. Re-assembling the element must not permute these vectors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ElementBinds {
    /// Core element of each electrical primitive, in definition order.
    pub prim_element: Vec<Id<CoreElement>>,
    /// Core node of each internal network, indexed by `InternalNet::index`.
    pub net_node: Vec<Id<CoreNode>>,
    /// Core node of each external port group.
    pub port_node: Vec<Id<CoreNode>>,
    /// Core node of each grounding primitive, in definition order.
    pub ground: Vec<Id<CoreNode>>,
}

/// Core counterpart of one line instance.
///
/// A line expands into a branch network; when several lines are part of the same
/// physical group (for example the poles of one circuit), the group owns one set
/// of branch elements and every member line points at it through `group`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineBinds {
    /// Group the line belongs to.
    pub group: LineGroupId,
    /// Core branch elements of the group, in definition order.
    pub branches: Vec<Id<CoreElement>>,
}

/// Correspondence between the shared object world and the compiled circuit.
///
/// The shared world addresses objects by its own slot handles; the core netlist
/// addresses them by [`Id<CoreElement>`] and [`Id<CoreNode>`]. Main owns this
/// map because it builds both from the same
/// [`ccineud_common::world::World`]; render never
/// sees it. A core element without an entry has no world counterpart, which is
/// legal: the compiler and the assembler may add internal helpers.
///
/// The map is rebuilt together with the circuit when the document is assembled,
/// and patched locally when one element, one line or one net changes. Every
/// patch is atomic with respect to the circuit: the two are swapped in as one
/// unit, so no caller can observe a circuit with stale bindings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CircuitBindings {
    /// Bindings of every world element the circuit models.
    pub elements: BTreeMap<Id<Element>, ElementBinds>,
    /// Bindings of every world line the circuit models.
    pub lines: BTreeMap<Id<Line>, LineBinds>,
    /// Core node of every world net.
    ///
    /// A net is one electrical node of the world model; connecting two ports
    /// merges nets, disconnecting splits one. The map follows those operations so
    /// that an exposed internal network always uses the node of the world net it
    /// is attached to.
    pub nets: BTreeMap<Id<Net>, Id<CoreNode>>,
}

/// Main-side extra data of one open document: everything main keeps that is not
/// part of the shared [`ccineud_common::world::SharedDocumentPart`].
///
/// This is the concrete `E` of main's [`ccineud_common::world::Document`], and
/// therefore of the authoritative workspace in [`crate::game::Game`]. It is
/// derived from the document's shared part and never crosses the wire: the
/// authoritative terrain, the compiled circuit and bindings between the two, the
/// simulation run state and the chunk-store key.
///
/// Invariants:
/// * `terrain.info()` equals the owning document's `shared.terrain`;
/// * `circuit` is compiled from the owning document's `shared.world`;
/// * `bindings` maps exactly the objects of `shared.world` that the circuit
///   models;
/// * `sim` describes the same document as `shared.status`;
/// * the runtime is rebuilt whenever the shared world is reloaded, never edited
///   independently of it, and a failed rebuild leaves the previous runtime
///   intact.
#[derive(Debug)]
pub struct DocumentRuntime {
    /// Authoritative terrain of the document.
    pub terrain: ServerChunkMap,
    /// Compiled simulation circuit.
    pub circuit: Circuit,
    /// Bindings between the circuit and the world electrical elements.
    pub bindings: CircuitBindings,
    /// Run state, diagnostics and frame scratch of the document.
    pub sim: SimState,
    /// Key of the document's chunk store on the host.
    pub store: ChunkStoreId,
}

impl DocumentRuntime {
    /// Builds the runtime of a freshly inserted document.
    ///
    /// The terrain starts empty (no ticket, no chunk), the circuit is compiled
    /// from the shared world, and the bindings are built by the assembler. The
    /// call is atomic: on failure nothing is returned and the caller must not
    /// insert the document.
    pub fn new(
        shared: &SharedDocumentPart,
        store: ChunkStoreId,
    ) -> Result<DocumentRuntime, WorkspaceError> {
        let _ = (shared, store);
        todo!("build the authoritative terrain, circuit and bindings of the document")
    }

    /// Checks this runtime against the owning document's shared part.
    ///
    /// The check is read-only and non-recursive: it compares the terrain
    /// metadata, verifies that the circuit's shape matches the bindings, and
    /// checks that the binding maps cover exactly the modelled world objects.
    pub fn check_invariants(&self, shared: &SharedDocumentPart) -> Result<(), WorkspaceError> {
        let _ = (self, shared);
        todo!("compare terrain metadata, circuit shape and binding coverage")
    }
}

/// Failure of a workspace operation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceError {
    /// The document slot is vacant.
    Vacant,
    /// The document slot is already occupied.
    Occupied,
    /// Every document slot is in use.
    Full,
    /// The shared part and the main-side runtime describe different documents.
    RuntimeMismatch(&'static str),
    /// An invariant of the workspace was violated.
    Invariant(&'static str),
}

impl core::fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            WorkspaceError::Vacant => f.write_str("document slot is vacant"),
            WorkspaceError::Occupied => f.write_str("document slot is occupied"),
            WorkspaceError::Full => f.write_str("no free document slot"),
            WorkspaceError::RuntimeMismatch(message) => {
                write!(
                    f,
                    "document runtime does not match its shared part: {message}"
                )
            }
            WorkspaceError::Invariant(message) => {
                write!(f, "workspace invariant violated: {message}")
            }
        }
    }
}

/// The authoritative workspace held by main.
///
/// The struct is a thin, invariant-preserving wrapper around
/// `Workspace<DocumentRuntime>`: it is the only place that inserts or removes
/// documents, so it can guarantee that the shared part and the runtime enter and
/// leave together. It also produces the shared projection that is sent to
/// render and the [`WorkspaceHash`] used by tests to detect divergence.
///
/// The workspace is not a per-session value: there is exactly one, and every
/// ready session mirrors it. Per-session state (terrain view, selection, outbox)
/// lives in [`crate::server::ClientSession`].
#[derive(Debug)]
pub struct ServerWorkspace {
    /// The mirrored workspace plus main's per-document runtime.
    ws: Workspace<DocumentRuntime>,
}

impl Default for ServerWorkspace {
    /// An empty workspace: no document and no active document.
    fn default() -> ServerWorkspace {
        ServerWorkspace::new()
    }
}

impl ServerWorkspace {
    /// An empty workspace: no document and no active document.
    pub fn new() -> ServerWorkspace {
        ServerWorkspace {
            ws: Workspace {
                docs: Slab::new(),
                opened_doc: None,
            },
        }
    }

    /// The underlying workspace, including the main-private runtime.
    pub fn workspace(&self) -> &Workspace<DocumentRuntime> {
        &self.ws
    }

    /// One document, shared part and runtime, or `None` when the slot is vacant.
    pub fn document(&self, doc: DocId) -> Option<&Document<DocumentRuntime>> {
        self.ws.docs.get(doc.index())
    }

    /// Mutable access to one document; `None` when the slot is vacant.
    pub fn document_mut(&mut self, doc: DocId) -> Option<&mut Document<DocumentRuntime>> {
        self.ws.docs.get_mut(doc.index())
    }

    /// The shared part of one document, or `None` when the slot is vacant.
    pub fn shared(&self, doc: DocId) -> Option<&SharedDocumentPart> {
        self.document(doc).map(|document| &document.shared)
    }

    /// The main-private runtime of one document, or `None` when vacant.
    pub fn runtime(&self, doc: DocId) -> Option<&DocumentRuntime> {
        self.document(doc).map(|document| &document.extra)
    }

    /// Mutable access to the main-private runtime of one document.
    pub fn runtime_mut(&mut self, doc: DocId) -> Option<&mut DocumentRuntime> {
        self.document_mut(doc).map(|document| &mut document.extra)
    }

    /// Iterates over occupied documents in ascending slot order.
    ///
    /// The order is part of the determinism contract: the main loop walks
    /// documents this way, so a replay produces the same operations.
    pub fn iter(&self) -> impl Iterator<Item = (DocId, &Document<DocumentRuntime>)> + '_ {
        self.ws
            .docs
            .iter()
            .map(|(index, document)| (DocId::new(index), document))
    }

    /// Iterates mutably over occupied documents in ascending slot order.
    pub fn iter_mut(
        &mut self,
    ) -> impl Iterator<Item = (DocId, &mut Document<DocumentRuntime>)> + '_ {
        self.ws
            .docs
            .iter_mut()
            .map(|(index, document)| (DocId::new(index), document))
    }

    /// Whether no document is open.
    ///
    /// Content may only be reloaded and replaced while this is true: every
    /// document is bound to the schema and content hash it was opened with.
    pub fn is_empty(&self) -> bool {
        self.ws.docs.is_empty()
    }

    /// The active document, if any.
    pub fn opened_doc(&self) -> Option<DocId> {
        self.ws.opened_doc
    }

    /// Inserts a document into the first free slot.
    ///
    /// The shared part and the runtime must describe the same document (same
    /// terrain metadata, circuit compiled from the same world). The slot becomes
    /// visible to every session at once; broadcasting the insertion is the sync
    /// module's job.
    pub fn insert_new(
        &mut self,
        shared: SharedDocumentPart,
        runtime: DocumentRuntime,
    ) -> Result<DocId, WorkspaceError> {
        let _ = (shared, runtime);
        todo!("insert the document pair into the first free slot")
    }

    /// Inserts a document into a specific slot, as named by a replicated
    /// update.
    ///
    /// Used when a saved document is opened: both replicas must land in the same
    /// slot, so the slot is fixed by the insertion update rather than chosen by
    /// the slab's free list. An occupied slot is rejected, never replaced.
    pub fn insert_at(
        &mut self,
        doc: DocId,
        shared: SharedDocumentPart,
        runtime: DocumentRuntime,
    ) -> Result<(), WorkspaceError> {
        let _ = (doc, shared, runtime);
        todo!("insert the document pair at the named slot")
    }

    /// Removes one document and returns it.
    ///
    /// The caller has already stopped its simulation, dropped the terrain views
    /// and cancelled the file requests of the document. If the removed document
    /// was the active one, the active slot becomes empty.
    pub fn remove(&mut self, doc: DocId) -> Result<Document<DocumentRuntime>, WorkspaceError> {
        let _ = doc;
        todo!("remove the document and clear the active slot if needed")
    }

    /// Sets the active document; `None` goes back to the start page.
    ///
    /// This is a shared focus, not a per-session tab: the change is broadcast to
    /// every session. A vacant slot is rejected.
    pub fn activate(&mut self, doc: Option<DocId>) -> Result<(), WorkspaceError> {
        let _ = doc;
        todo!("validate the slot and update the active document")
    }

    /// Projects the workspace onto its shared parts for the wire.
    ///
    /// The per-side runtime is dropped; every document keeps its own arena
    /// layout, including vacant slots, so the receiver preserves all handles.
    pub fn shared_workspace(&self) -> SharedWorkspace {
        let _ = self;
        todo!("clone every shared part and erase the runtime")
    }

    /// Fingerprint of the shared part, for tests and debug builds.
    ///
    /// This is not sent over the wire and never used to repair a replica.
    pub fn sync_hash(&self) -> WorkspaceHash {
        let _ = self;
        todo!("fingerprint every shared document part")
    }

    /// Checks the workspace-wide invariants.
    ///
    /// Besides the per-document runtime check, it verifies that the active slot
    /// is occupied and that every occupied slot pairs a shared part with a
    /// runtime. The walk is non-recursive over the document slab.
    pub fn check_invariants(&self) -> Result<(), WorkspaceError> {
        let _ = self;
        todo!("walk the document slots and check the runtime of every one")
    }
}
