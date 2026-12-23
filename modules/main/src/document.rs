//! Main-side authoritative workspace and its per-document runtime.
//!
//! [`ServerWorkspace`] wraps the shared
//! [`Workspace`] with main's private
//! per-document data [`ServerDocumentPart`]. The shared part of each document is
//! mirrored to render; the runtime never crosses the wire.
//!
//! The bindings of [`crate::world`] are the *only* correspondence between the
//! shared object world and the compiled core netlist. They point from world
//! handles to core handles, never the other way: the core is a derived product,
//! so a core handle is meaningful only together with the bindings of the current
//! compilation. There is deliberately no reverse table; a reverse lookup is done
//! on demand by scanning the one-way map, which keeps the invariant "one source
//! of truth" cheap to hold.
//!
//! ## Element instance structure
//!
//! An element instance is not "one core element". It is a small subgraph:
//! external ports ([`Element::nets`]), element-private internal networks
//! ([`Element::internal_nets`]), the node slots those networks and port groups
//! meet at ([`Element::node_count`]), and the electrical and structural
//! primitives of the definition. [`crate::world::ElementBinds`] records the core
//! counterpart of every part of that subgraph, in definition order, so a later
//! local update can replace one instance without disturbing its neighbours.
//!
//! ## Tick responsibilities
//!
//! `ServerWorkspace::tick` is the document owner: it applies the host file
//! events, the previous connection tick's intents, ticks every document (which
//! applies edits and advances simulation) and queues the requested reads and
//! writes on the shared [`FileIoManager`] and handles file-system events from
//! the common `FsApi`/`FsEvent` contract. The workspace owns only its own
//! in-flight file requests: the manager allocates their ids and publishes them
//! to the host after every member has ticked.
//! `ServerDocumentPart::tick` is the single-document owner; there is no separate
//! simulation module. Terrain and the mirrored simulation state have no tick of
//! their own, because they are ordinary data inside the shared world. Neither
//! function calls another member's `tick`; the one-tick delay of the connection
//! intents is documented on those functions.
//!
//! The circuit and the bindings are owned by one [`WorldCircuit`], built from a
//! whole world and patched by its assembly methods; the same value advances the
//! simulation. A validated update is applied to the shared world first and then
//! mirrored into the circuit and the bindings in the same call; a core commit
//! failure faults the document instead of rolling the world back.
//!
//! ## Invariants
//!
//! * every open document carries a runtime, and a closed document's runtime is
//!   dropped with it;
//! * `circuit` is compiled from that document's shared world; terrain and the
//!   mirrored simulation state are exactly `shared.world.terrain` and
//!   `shared.world.sim`;
//! * the world is the sole authority of its behavior pack
//!   (`shared.world.behavior_pack()`); main keeps no second copy and never
//!   replaces it;
//! * [`crate::world::CircuitBindings`] covers exactly the elements, lines and
//!   nets of the shared world that the circuit models: no vacant object has a
//!   binding and no modelled object is missing one; several ports or nets may
//!   share one core node;
//! * bindings and circuit are patched together; a rejected update leaves both
//!   untouched, while a core commit failure keeps the world and the netlist in
//!   step and faults the document;
//! * a [`DocId`] names the same document on both replicas even though the
//!   concrete runtime differs;
//! * `ids` covers exactly the live objects of `shared.world` and is never saved.

use std::collections::{BTreeMap, BTreeSet};

use ccineud_common::fs::{FileRequestId, FsError, FsEvent};
use ccineud_common::proto::c2s::{SimCommand, WorkspaceCommand};
use ccineud_common::proto::element::{WaypointRef, WorldUpdate, WorldUpdateRequest};
use ccineud_common::proto::s2c::{
    CommandResult, DiagnosticWire, DocumentDelta, Frame, FrameColumn, FrameTarget, SaveOutcome,
    ServerToClient,
};
use ccineud_common::proto::{CreatedObject, DocumentIds, ObjId, ObjRef, RequestId};
use ccineud_common::registry::element::ElementPort;
use ccineud_common::registry::{BehaviorPack, RegistryKey};
use ccineud_common::world::terrain::TerrainError;
use ccineud_common::world::{
    DocId, Document, DocumentStatus, Element, ElementPortRef, Line, Net, SharedDocumentPart,
    WaypointPortRef, Workspace, World, WorldError,
};
use ccineud_core::diag::Diagnostics;
use ccineud_resources::registry::Registry;
use ccineud_util::id::Id;
use ccineud_util::str::Str;

use crate::clock::{TickInfo, TickRateManager};
use crate::connection::{ConnectionManager, FileIntent};
use crate::content::find_pack;
use crate::host::{ConnectionId, FileIoManager, HostEvent};
use crate::settings::Settings;
use crate::world::{AdvanceError, CircuitBuildError, StepControl, WorldCircuit};

/// Main-side extra data of one open document: everything main keeps that is not
/// part of the shared [`ccineud_common::world::SharedDocumentPart`].
///
/// This is the concrete `E` of main's [`ccineud_common::world::Document`], and
/// therefore of the authoritative workspace in [`crate::game::Game`]. It is
/// derived from the document's shared part and never crosses the wire: the
/// compiled circuit and bindings between the two, main-only simulation scratch
/// and the session-only identity tables. Terrain and the mirrored simulation
/// state are not here: they are `shared.world.terrain` and `shared.world.sim`.
///
/// The pending updates and the circuit state are written only by
/// [`ServerDocumentPart::apply_steps`],
/// [`ServerDocumentPart::apply_requests`],
/// [`ServerDocumentPart::apply_sim_command`] and [`ServerDocumentPart::tick`];
/// the rest of the crate reads them through the accessors.
///
/// Invariants:
/// * `circuit` is compiled from the owning document's `shared.world`;
/// * `bindings` maps exactly the objects of `shared.world` that the circuit
///   models;
/// * `diagnostics` and `last_frame` are transient and never saved;
/// * the runtime is rebuilt whenever the shared world is reloaded, never edited
///   independently of it.
#[derive(Debug)]
pub struct ServerDocumentPart {
    circuit: WorldCircuit,
    /// Stable key of the behavior pack this document was created with or
    /// opened against. Used only to address the pack when saving and when
    /// locating a candidate pack on reopen; runtime edits never consult the
    /// content registry.
    pack_key: RegistryKey<BehaviorPack>,
    /// Simulation time requested by a paused `Step` and not yet stepped.
    ///
    /// Cleared by `Run`, `Pause`, `CancelStep` and when the document faults.
    pending_sim_time: f64,
    /// Set by `WorkspaceCommand::RequestFrame`; cleared after the document tick
    /// built and queued one frame.
    frame_requested: bool,
    /// Last diagnostics of the document, most severe first.
    diagnostics: Vec<DiagnosticWire>,
    /// Last frame produced by the document, already sent or not.
    last_frame: Option<Frame>,
    /// Session-only translation between local slots and wire identities.
    ///
    /// Main is the only allocator; the tables are never saved, sent or compared.
    ids: DocumentIds,
    /// Authoritative updates waiting to be broadcast, in application order.
    pending_updates: Vec<DocumentDelta>,
}

impl ServerDocumentPart {
    /// Creates the runtime of a freshly built circuit.
    ///
    /// The document's configuration lives in the circuit; `Settings` is
    /// game-level and is not copied per document. The first tick produces a
    /// frame even while paused (`frame_requested` starts `true`).
    pub fn new(
        circuit: WorldCircuit,
        pack_key: RegistryKey<BehaviorPack>,
    ) -> Result<ServerDocumentPart, WorkspaceError> {
        Ok(ServerDocumentPart {
            circuit,
            pack_key,
            pending_sim_time: 0.0,
            frame_requested: true,
            diagnostics: Vec::new(),
            last_frame: None,
            ids: DocumentIds::new(),
            pending_updates: Vec::new(),
        })
    }

    /// Whether a frame was requested and has not been produced yet.
    pub fn frame_requested(&self) -> bool {
        self.frame_requested
    }

    /// Applies one simulation command to this document.
    ///
    /// Updates `doc.shared.world.sim` and queues the matching
    /// [`DocumentDelta::Sim`] on `pending_updates`. `Run` is accepted only while
    /// paused and clears pending paused-step time; `Pause` stops a running
    /// document and also clears it; `Step` is accepted only while paused and
    /// adds its seconds to main-only pending time; `CancelStep` discards that
    /// pending time; `SetStartTime` accepts `[0, 86400)`. `Faulted` documents
    /// reject `Run`/`Step`. Invalid parameters are rejected without touching the
    /// state.
    pub fn apply_sim_command(
        &mut self,
        shared: &mut SharedDocumentPart,
        command: SimCommand,
    ) -> Result<(), WorkspaceError> {
        match command {
            SimCommand::Run => {
                if shared.world.data.sim.status != DocumentStatus::Paused {
                    return Err(WorkspaceError::BadParameter("run"));
                }
                shared.world.data.sim.status = DocumentStatus::Running;
                self.pending_sim_time = 0.0;
            }
            SimCommand::Pause => {
                if shared.world.data.sim.status != DocumentStatus::Running {
                    return Err(WorkspaceError::BadParameter("pause"));
                }
                shared.world.data.sim.status = DocumentStatus::Paused;
                self.pending_sim_time = 0.0;
            }
            SimCommand::Step { seconds } => {
                if shared.world.data.sim.status != DocumentStatus::Paused {
                    return Err(WorkspaceError::BadParameter("step"));
                }
                if !seconds.is_finite() || seconds <= 0.0 {
                    return Err(WorkspaceError::BadParameter("step seconds"));
                }
                self.pending_sim_time += seconds;
            }
            SimCommand::CancelStep => {
                self.pending_sim_time = 0.0;
            }
            SimCommand::SetStartTime { seconds } => {
                if !seconds.is_finite() || !(0.0..86_400.0).contains(&seconds) {
                    return Err(WorkspaceError::BadParameter("start time"));
                }
                shared.world.data.sim.start_time_of_day = seconds;
            }
        }
        self.pending_updates
            .push(DocumentDelta::Sim(shared.world.data.sim.clone()));
        Ok(())
    }

    /// Builds one frame for a document, even while it is paused.
    ///
    /// Refreshes [`WorldCircuit::outputs`] from the shared world (which walks
    /// the definitions and the one-way bindings, including grounding resistors
    /// and line shunt branches), then converts each
    /// [`crate::world::OutputColumn`] into a
    /// [`ccineud_common::proto::s2c::FrameColumn`] with the terminal-major
    /// six-value layout and the session identity tables. The frame carries the
    /// simulation time, the core's reference angular frequency and the columns;
    /// the frame is transient and is never saved or entered into the workspace.
    pub fn build_frame(&mut self, shared: &SharedDocumentPart) -> Result<Frame, WorkspaceError> {
        let mut out: Vec<crate::world::OutputColumn> = Vec::new();
        self.circuit
            .outputs(&shared.world, &mut out)
            .map_err(|diagnostics| {
                WorkspaceError::Core(
                    CircuitBuildError::Content(diagnostics)
                        .to_string()
                        .into_boxed_str(),
                )
            })?;
        let mut columns: Vec<FrameColumn> = Vec::with_capacity(out.len());
        for column in out {
            let target = match column.target {
                crate::world::OutputTarget::Element(element) => {
                    match self.ids.identity_element(element) {
                        Some(identity) => FrameTarget::Element(identity),
                        None => continue,
                    }
                }
                crate::world::OutputTarget::Line(line) => match self.ids.identity_line(line) {
                    Some(identity) => FrameTarget::Line(identity),
                    None => continue,
                },
                crate::world::OutputTarget::Net(net) => match self.ids.identity_net(net) {
                    Some(identity) => FrameTarget::Net(identity),
                    None => continue,
                },
            };
            let terminal_count = u32::try_from(column.values.len() / 6).unwrap_or(u32::MAX);
            columns.push(FrameColumn {
                target,
                terminal_count,
                values: column.values,
            });
        }
        columns.sort_by_key(|column| column.target);
        Ok(Frame {
            time: shared.world.data.sim.time,
            omega: self.circuit.state_info().omega,
            columns,
        })
    }

    /// Checks this runtime against the owning document's shared part.
    ///
    /// The check is read-only and non-recursive: it verifies that the circuit's
    /// shape matches the bindings, and checks that the binding maps cover exactly
    /// the modelled world objects and that `ids` covers exactly the live world
    /// objects. Terrain and the mirrored simulation state are checked by
    /// [`World::check_invariants`] through the shared part.
    pub fn check_invariants(&self, shared: &SharedDocumentPart) -> Result<(), WorkspaceError> {
        shared
            .world
            .check_invariants()
            .map_err(WorkspaceError::from)?;
        shared
            .world
            .check_content(shared.world.behavior_pack())
            .map_err(WorkspaceError::from)?;
        self.circuit
            .check_invariants(&shared.world)
            .map_err(WorkspaceError::Invariant)?;

        let data = &shared.world.data;
        for (index, _) in data.nets.iter() {
            if self.ids.identity_net(Id::new(index)).is_none() {
                return Err(WorkspaceError::Invariant("a live net has no wire identity"));
            }
        }
        for (index, _) in data.elements.iter() {
            if self.ids.identity_element(Id::new(index)).is_none() {
                return Err(WorkspaceError::Invariant(
                    "a live element has no wire identity",
                ));
            }
        }
        for (index, _) in data.lines.iter() {
            if self.ids.identity_line(Id::new(index)).is_none() {
                return Err(WorkspaceError::Invariant(
                    "a live line has no wire identity",
                ));
            }
        }

        for (id, _) in self.ids.nets.iter() {
            if data.nets.get(id.index()).is_none() {
                return Err(WorkspaceError::Invariant(
                    "a wire net identity names a vacant net",
                ));
            }
        }
        for (id, _) in self.ids.elements.iter() {
            if data.elements.get(id.index()).is_none() {
                return Err(WorkspaceError::Invariant(
                    "a wire element identity names a vacant element",
                ));
            }
        }
        for (id, _) in self.ids.lines.iter() {
            if data.lines.get(id.index()).is_none() {
                return Err(WorkspaceError::Invariant(
                    "a wire line identity names a vacant line",
                ));
            }
        }
        Ok(())
    }

    /// Applies one authoritative world update to the document.
    ///
    /// Every authoritative world mutation goes through the ordered step path;
    /// this function is its single-update wrapper. The update names objects by
    /// wire identity; it is resolved through `ids`, never by trusting a slot
    /// handle from a peer.
    ///
    /// The implementation delegates to [`ServerDocumentPart::apply_steps`] with
    /// a single-item iterator. It is not transactional beyond what the single
    /// update's own validation provides.
    ///
    /// On a core assembly or commit failure the world update still stays applied
    /// and is queued for broadcast; the document becomes `Faulted`. Assembly
    /// failures surface as [`ccineud_core::diag::Diagnostics`] and commit
    /// failures as [`ccineud_core::world::CompileError`]; a later successful
    /// commit is the recovery path and returns the document to `Paused`. A core
    /// failure is not reported as a rejected command: the authoritative world has
    /// changed.
    ///
    /// A successful commit that reports
    /// [`ccineud_core::world::DirtyLevel::Numeric`] or
    /// [`ccineud_core::world::DirtyLevel::Structure`] makes the circuit arm its
    /// own implicit-Euler window (length [`Settings::transient_window_s`]) and
    /// choose the scheme per step, so a switching operation does not ring under
    /// the trapezoidal rule. The document does not track the window.
    ///
    /// Terrain and simulation-state updates mutate the shared world only and
    /// leave the circuit and bindings untouched. Accepted updates are appended
    /// to `pending_updates`; they are broadcast later by
    /// [`ServerWorkspace::tick`]. An accepted world change sets
    /// [`SharedDocumentPart::dirty`] and queues one
    /// [`DocumentDelta::Meta`] on the false-to-true transition.
    ///
    /// New-object identities were already allocated by
    /// [`ServerDocumentPart::apply_requests`] or by
    /// [`ServerDocumentPart::assign_identities`] when an opened document was
    /// loaded; this function only binds them after the object exists.
    pub fn apply_update(
        doc: &mut Document<Self>,
        update: &WorldUpdate,
    ) -> Result<(), WorkspaceError> {
        Self::apply_steps(doc, std::iter::once(update.clone()))
    }

    /// Applies one client request list and records the resulting authoritative
    /// updates.
    ///
    /// Main resolves the existing `ObjId`s, allocates every new identity as the
    /// object is created, builds the primitive [`WorldUpdate`] sequence (a new
    /// element followed by its name/parameter updates, a complete new line, net
    /// merge steps, terrain tiles and region edits, and so on), and applies each
    /// request through [`ServerDocumentPart::apply_steps`].
    ///
    /// The list is **not transactional**: requests are applied in order, the
    /// first failure stops the list, and the already applied prefix stays
    /// committed and broadcast. No world/identity clone and no rollback are
    /// performed. The returned outcome reports the prefix's created objects and
    /// the index of the failing request.
    ///
    /// An accepted prefix sets [`SharedDocumentPart::dirty`] and queues one
    /// [`DocumentDelta::Meta`] on the false-to-true transition. Simulation
    /// progress never marks a document dirty.
    ///
    /// There is deliberately no snapshot: cloning `World` plus `DocumentIds` on
    /// every edit is O(document size), and inverse-operation rollback has to
    /// model net merges, terrain, identities and core assembly. A transaction is
    /// left to a later persistent-data-structure design.
    pub fn apply_requests(
        doc: &mut Document<Self>,
        requests: &[WorldUpdateRequest],
    ) -> RequestOutcome {
        let mut outcome = RequestOutcome {
            created: Vec::new(),
            partial: None,
        };
        let mut fresh = FreshIds::default();
        for (index, request) in requests.iter().enumerate() {
            let request_index = u32::try_from(index).unwrap_or(u32::MAX);
            let planned = match Self::plan_request(
                &doc.shared.world,
                &mut doc.extra.ids,
                &mut fresh,
                request,
            ) {
                Ok(planned) => planned,
                Err(error) => {
                    outcome.partial = Some(PartialFailure {
                        request_index,
                        error,
                    });
                    break;
                }
            };
            let PlannedRequest { updates, objects } = planned;
            match Self::apply_steps(doc, updates) {
                Ok(()) => {
                    for object in objects {
                        outcome.created.push(CreatedObject {
                            request_index,
                            object,
                        });
                    }
                }
                Err(error) => {
                    for object in objects {
                        if object_resolves(&doc.extra.ids, object) {
                            outcome.created.push(CreatedObject {
                                request_index,
                                object,
                            });
                        }
                    }
                    outcome.partial = Some(PartialFailure {
                        request_index,
                        error,
                    });
                    break;
                }
            }
        }
        outcome
    }

    /// Plans one request as a read-only primitive update sequence.
    ///
    /// The plan only reads the current world and the identity tables; every
    /// world and circuit mutation happens later in [`ServerDocumentPart::apply_steps`].
    /// Fresh identities are registered in `fresh` so a later request of the same
    /// list cannot resolve an object it did not receive from an earlier echo.
    fn plan_request(
        world: &World,
        ids: &mut DocumentIds,
        fresh: &mut FreshIds,
        request: &WorldUpdateRequest,
    ) -> Result<PlannedRequest, WorkspaceError> {
        let planned =
            |updates: Vec<WorldUpdate>, objects: Vec<ObjRef>| PlannedRequest { updates, objects };
        match request {
            WorldUpdateRequest::NewElement {
                proto,
                transform,
                schematic,
                name,
                params,
            } => {
                let element = ids.elements.allocate_id();
                fresh.elements.push(element);
                let mut updates = Vec::with_capacity(params.len() + 2);
                updates.push(WorldUpdate::NewElement {
                    proto: *proto,
                    transform: *transform,
                    schematic: *schematic,
                    element,
                });
                if let Some(name) = name {
                    updates.push(WorldUpdate::ElementName {
                        element,
                        name: name.clone(),
                    });
                }
                for (index, value) in params.iter().enumerate() {
                    updates.push(WorldUpdate::ElementParam {
                        element,
                        index: u32::try_from(index).unwrap_or(u32::MAX),
                        value: value.clone(),
                    });
                }
                Ok(planned(updates, vec![ObjRef::Element(element)]))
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
            } => {
                resolve_element(ids, fresh, *from_element)?;
                element_port(*from_port)?;
                resolve_element(ids, fresh, *to_element)?;
                element_port(*to_port)?;
                for waypoint in waypoints {
                    resolve_waypoint(ids, fresh, *waypoint)?;
                }
                let line = ids.lines.allocate_id();
                fresh.lines.push(line);
                let mut updates = Vec::with_capacity(params.len() + 4);
                updates.push(WorldUpdate::NewLine {
                    proto: *proto,
                    from_element: *from_element,
                    from_port: *from_port,
                    to_element: *to_element,
                    to_port: *to_port,
                    waypoints: waypoints.clone(),
                    params: params.clone(),
                    name: name.clone().unwrap_or(Str::Static("")),
                    line,
                });
                if let Some(name) = name {
                    updates.push(WorldUpdate::LineName {
                        line,
                        name: name.clone(),
                    });
                }
                for (index, value) in params.iter().enumerate() {
                    updates.push(WorldUpdate::LineParam {
                        line,
                        index: u32::try_from(index).unwrap_or(u32::MAX),
                        value: value.clone(),
                    });
                }
                Ok(planned(updates, vec![ObjRef::Line(line)]))
            }
            WorldUpdateRequest::SetElementSchematic { element, placement } => {
                resolve_element(ids, fresh, *element)?;
                Ok(planned(
                    vec![WorldUpdate::ElementSchematic {
                        element: *element,
                        placement: *placement,
                    }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::RenameLine { line, name } => {
                resolve_line(ids, fresh, *line)?;
                Ok(planned(
                    vec![WorldUpdate::LineName {
                        line: *line,
                        name: name.clone(),
                    }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::SetLineMergeAnchors { changes } => {
                let mut resolved: Vec<(ObjId<Line>, Id<Line>, bool)> =
                    Vec::with_capacity(changes.len());
                for (line, anchored) in changes {
                    let handle = resolve_line(ids, fresh, *line)?;
                    if let Some(existing) = resolved
                        .iter_mut()
                        .find(|(existing, _, _)| existing == line)
                    {
                        existing.2 = *anchored;
                    } else {
                        resolved.push((*line, handle, *anchored));
                    }
                }
                let mut updates = Vec::new();
                for (line, handle, anchored) in resolved {
                    let current = world
                        .data
                        .lines
                        .get(handle.index())
                        .ok_or(WorkspaceError::UnknownIdentity)?
                        .merge_anchor;
                    if current != anchored {
                        updates.push(WorldUpdate::LineMergeAnchor { line, anchored });
                    }
                }
                Ok(planned(updates, Vec::new()))
            }
            WorldUpdateRequest::MoveElement { element, transform } => {
                resolve_element(ids, fresh, *element)?;
                Ok(planned(
                    vec![WorldUpdate::ElementMoved {
                        element: *element,
                        transform: *transform,
                    }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::RenameElement { element, name } => {
                resolve_element(ids, fresh, *element)?;
                Ok(planned(
                    vec![WorldUpdate::ElementName {
                        element: *element,
                        name: name.clone(),
                    }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::SetElementParam {
                element,
                index,
                value,
            } => {
                resolve_element(ids, fresh, *element)?;
                Ok(planned(
                    vec![WorldUpdate::ElementParam {
                        element: *element,
                        index: *index,
                        value: value.clone(),
                    }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::RemoveElement { element } => {
                let handle = resolve_element(ids, fresh, *element)?;
                let instance = world
                    .data
                    .elements
                    .get(handle.index())
                    .ok_or(WorkspaceError::World(WorldError::Vacant))?;
                let mut updates = Vec::new();
                for (index, line) in world.data.lines.iter() {
                    let touches = line.from_port.element == handle
                        || line.to_port.element == handle
                        || line
                            .waypoints
                            .iter()
                            .any(|waypoint| waypoint.element == handle);
                    if touches {
                        let line = ids
                            .identity_line(Id::<Line>::new(index))
                            .ok_or(WorkspaceError::UnknownIdentity)?;
                        updates.push(WorldUpdate::LineRemoved { line });
                    }
                }
                let mut emptied: Vec<Id<Net>> = Vec::new();
                for (port, net) in instance.nets.iter().enumerate() {
                    let Some(net) = net else {
                        continue;
                    };
                    updates.push(WorldUpdate::Disconnect {
                        element: *element,
                        port: u32::try_from(port).unwrap_or(u32::MAX),
                    });
                    let Some(instance) = world.data.nets.get(net.index()) else {
                        continue;
                    };
                    let becomes_empty = instance
                        .terminals
                        .iter()
                        .all(|terminal| terminal.element == handle);
                    if becomes_empty && !emptied.contains(net) {
                        emptied.push(*net);
                    }
                }
                emptied.sort();
                for net in emptied {
                    let net = ids
                        .identity_net(net)
                        .ok_or(WorkspaceError::UnknownIdentity)?;
                    updates.push(WorldUpdate::DeleteNet { net });
                }
                updates.push(WorldUpdate::ElementRemoved { element: *element });
                Ok(planned(updates, Vec::new()))
            }
            WorldUpdateRequest::SetLineParam { line, index, value } => {
                resolve_line(ids, fresh, *line)?;
                Ok(planned(
                    vec![WorldUpdate::LineParam {
                        line: *line,
                        index: *index,
                        value: value.clone(),
                    }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::AttachLineStart {
                line,
                element,
                port,
            } => {
                resolve_line(ids, fresh, *line)?;
                resolve_element(ids, fresh, *element)?;
                Ok(planned(
                    vec![WorldUpdate::LineAttachStart {
                        line: *line,
                        element: *element,
                        port: *port,
                    }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::AttachLineEnd {
                line,
                element,
                port,
            } => {
                resolve_line(ids, fresh, *line)?;
                resolve_element(ids, fresh, *element)?;
                Ok(planned(
                    vec![WorldUpdate::LineAttachEnd {
                        line: *line,
                        element: *element,
                        port: *port,
                    }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::InsertWaypoint {
                line,
                waypoint,
                prev,
                next,
            } => {
                resolve_line(ids, fresh, *line)?;
                resolve_waypoint(ids, fresh, *waypoint)?;
                if let Some(prev) = prev {
                    resolve_waypoint(ids, fresh, *prev)?;
                }
                if let Some(next) = next {
                    resolve_waypoint(ids, fresh, *next)?;
                }
                Ok(planned(
                    vec![WorldUpdate::LineInsertWaypoint {
                        line: *line,
                        waypoint: *waypoint,
                        prev: *prev,
                        next: *next,
                    }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::DeleteWaypoint { line, waypoint } => {
                resolve_line(ids, fresh, *line)?;
                resolve_waypoint(ids, fresh, *waypoint)?;
                Ok(planned(
                    vec![WorldUpdate::LineDeleteWaypoint {
                        line: *line,
                        waypoint: *waypoint,
                    }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::RemoveLine { line } => {
                resolve_line(ids, fresh, *line)?;
                Ok(planned(
                    vec![WorldUpdate::LineRemoved { line: *line }],
                    Vec::new(),
                ))
            }
            WorldUpdateRequest::ConnectElement {
                element1,
                port1,
                element2,
                port2,
            } => {
                let first = ElementPortRef {
                    element: resolve_element(ids, fresh, *element1)?,
                    port: element_port(*port1)?,
                };
                let second = ElementPortRef {
                    element: resolve_element(ids, fresh, *element2)?,
                    port: element_port(*port2)?,
                };
                check_terminal(world, first)?;
                check_terminal(world, second)?;
                let first_net = terminal_net(world, first);
                let second_net = terminal_net(world, second);
                let first_obj = *element1;
                let second_obj = *element2;
                let mut updates = Vec::new();
                let mut objects = Vec::new();
                match (first_net, second_net) {
                    (Some(net), Some(other)) if net == other => {}
                    (Some(net), Some(other)) => {
                        let (survivor, absorbed) = if net.index() <= other.index() {
                            (net, other)
                        } else {
                            (other, net)
                        };
                        let survivor_obj = ids
                            .identity_net(survivor)
                            .ok_or(WorkspaceError::UnknownIdentity)?;
                        let absorbed_obj = ids
                            .identity_net(absorbed)
                            .ok_or(WorkspaceError::UnknownIdentity)?;
                        let mut moved = world
                            .data
                            .nets
                            .get(absorbed.index())
                            .map(|instance| instance.terminals.clone())
                            .unwrap_or_default();
                        moved.sort();
                        for terminal in moved {
                            let element = ids
                                .identity_element(terminal.element)
                                .ok_or(WorkspaceError::UnknownIdentity)?;
                            updates.push(WorldUpdate::Connect {
                                element,
                                port: u32::from(terminal.port.index()),
                                net: survivor_obj,
                            });
                        }
                        updates.push(WorldUpdate::DeleteNet { net: absorbed_obj });
                    }
                    (Some(net), None) => {
                        let net = ids
                            .identity_net(net)
                            .ok_or(WorkspaceError::UnknownIdentity)?;
                        updates.push(WorldUpdate::Connect {
                            element: second_obj,
                            port: u32::from(second.port.index()),
                            net,
                        });
                    }
                    (None, Some(net)) => {
                        let net = ids
                            .identity_net(net)
                            .ok_or(WorkspaceError::UnknownIdentity)?;
                        updates.push(WorldUpdate::Connect {
                            element: first_obj,
                            port: u32::from(first.port.index()),
                            net,
                        });
                    }
                    (None, None) => {
                        let net = ids.nets.allocate_id();
                        updates.push(WorldUpdate::NewNet { net });
                        objects.push(ObjRef::Net(net));
                        updates.push(WorldUpdate::Connect {
                            element: first_obj,
                            port: u32::from(first.port.index()),
                            net,
                        });
                        if first != second {
                            updates.push(WorldUpdate::Connect {
                                element: second_obj,
                                port: u32::from(second.port.index()),
                                net,
                            });
                        }
                    }
                }
                Ok(planned(updates, objects))
            }
            WorldUpdateRequest::Disconnect { element, port } => {
                let handle = resolve_element(ids, fresh, *element)?;
                let port = element_port(*port)?;
                let terminal = ElementPortRef {
                    element: handle,
                    port,
                };
                check_terminal(world, terminal)?;
                let net = terminal_net(world, terminal)
                    .ok_or(WorkspaceError::World(WorldError::TerminalNotConnected))?;
                let instance = world
                    .data
                    .nets
                    .get(net.index())
                    .ok_or(WorkspaceError::World(WorldError::Vacant))?;
                let mut updates = vec![WorldUpdate::Disconnect {
                    element: *element,
                    port: u32::from(port.index()),
                }];
                if instance.terminals.len() == 1 {
                    let net = ids
                        .identity_net(net)
                        .ok_or(WorkspaceError::UnknownIdentity)?;
                    updates.push(WorldUpdate::DeleteNet { net });
                }
                Ok(planned(updates, Vec::new()))
            }
            WorldUpdateRequest::NewTerrainRegion { region } => Ok(planned(
                vec![WorldUpdate::NewTerrainRegion {
                    region: region.clone(),
                }],
                Vec::new(),
            )),
            WorldUpdateRequest::RemoveTerrainRegion { origin } => Ok(planned(
                vec![WorldUpdate::TerrainRegionRemoved { origin: *origin }],
                Vec::new(),
            )),
            WorldUpdateRequest::SetTiles { tiles } => Ok(planned(
                vec![WorldUpdate::SetTiles {
                    tiles: tiles.clone(),
                }],
                Vec::new(),
            )),
        }
    }

    /// Applies an ordered iterator of authoritative updates to one document.
    ///
    /// The steps are applied in order. On success the accumulated circuit edits
    /// are committed once at the end. If a step fails, the already applied
    /// prefix is committed and queued for broadcast before the error is
    /// returned: earlier steps are never rolled back. A core assembly or commit
    /// failure keeps the applied world updates and faults the document; the
    /// command is treated as applied (or partially applied) by the caller. A
    /// failed commit also leaves the core edit gate closed until the next
    /// successful commit.
    ///
    /// Any accepted world step sets [`SharedDocumentPart::dirty`] and queues one
    /// [`DocumentDelta::Meta`] on the false-to-true transition.
    fn apply_steps<I>(doc: &mut Document<Self>, steps: I) -> Result<(), WorkspaceError>
    where
        I: IntoIterator<Item = WorldUpdate>,
    {
        let mut deltas: Vec<DocumentDelta> = Vec::new();
        let mut failure: Option<WorkspaceError> = None;
        let mut faulted = false;
        let mut applied_any = false;
        let mut circuit_edited = false;
        for update in steps {
            let touches_circuit = update_touches_circuit(&update);
            match Self::apply_step(doc, &update) {
                Ok(()) => {
                    applied_any = true;
                    circuit_edited |= touches_circuit;
                    Self::queue_applied(&mut deltas, doc, update);
                }
                Err(step) => {
                    if step.applied {
                        applied_any = true;
                        circuit_edited |= touches_circuit;
                        Self::queue_applied(&mut deltas, doc, update);
                        faulted = true;
                    }
                    failure = Some(step.error);
                    break;
                }
            }
        }
        if !applied_any {
            return match failure {
                Some(error) => Err(error),
                None => Ok(()),
            };
        }

        if circuit_edited {
            match doc.extra.circuit.commit() {
                Ok(_) => {}
                Err(error) => {
                    faulted = true;
                    let error = WorkspaceError::Core(error.to_string().into_boxed_str());
                    if failure.is_none() {
                        failure = Some(error);
                    }
                }
            }
            if faulted {
                doc.shared.world.data.sim.status = DocumentStatus::Faulted;
                doc.extra.pending_sim_time = 0.0;
                deltas.push(DocumentDelta::Sim(doc.shared.world.data.sim.clone()));
            } else if failure.is_none()
                && doc.shared.world.data.sim.status == DocumentStatus::Faulted
            {
                doc.shared.world.data.sim.status = DocumentStatus::Paused;
                doc.extra.pending_sim_time = 0.0;
                deltas.push(DocumentDelta::Sim(doc.shared.world.data.sim.clone()));
            }
        }
        doc.extra.pending_updates.extend(deltas);
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Applies one primitive update to the world and mirrors it into the circuit.
    ///
    /// The world is mutated before the circuit, so the assembly methods see the
    /// state they are documented to expect. A rejected world call has not changed
    /// anything; a failed assembly has already changed the world, which is why
    /// the failure says whether the update must still be broadcast.
    fn apply_step(doc: &mut Document<Self>, update: &WorldUpdate) -> Result<(), StepFailure> {
        match update {
            WorldUpdate::NewElement {
                proto,
                transform,
                schematic,
                element,
            } => {
                if !doc.extra.ids.elements.is_fresh(*element) {
                    return Err(WorkspaceError::IdentityNotFresh.into());
                }
                if doc
                    .shared
                    .world
                    .placement_overlaps(*proto, *transform, None)?
                {
                    return Err(WorldError::ElementOverlap.into());
                }
                let handle = doc
                    .shared
                    .world
                    .add_element(*proto, *transform, *schematic)?;
                doc.extra.ids.elements.bind(handle, *element);
                doc.extra
                    .circuit
                    .new_element(&doc.shared.world, handle)
                    .map_err(circuit_failure)
            }
            WorldUpdate::ElementName { element, name } => {
                let handle = resolve_element(&doc.extra.ids, &FreshIds::default(), *element)?;
                doc.shared.world.set_element_name(handle, name.clone())?;
                Ok(())
            }
            WorldUpdate::ElementParam {
                element,
                index,
                value,
            } => {
                let handle = resolve_element(&doc.extra.ids, &FreshIds::default(), *element)?;
                doc.shared
                    .world
                    .set_element_param_at(handle, *index, value.clone())?;
                doc.extra
                    .circuit
                    .update_element(&doc.shared.world, handle)
                    .map_err(circuit_failure)
            }
            WorldUpdate::ElementMoved { element, transform } => {
                let handle = resolve_element(&doc.extra.ids, &FreshIds::default(), *element)?;
                let proto = doc
                    .shared
                    .world
                    .data
                    .elements
                    .get(handle.index())
                    .ok_or(WorldError::Vacant)?
                    .proto;
                if doc
                    .shared
                    .world
                    .placement_overlaps(proto, *transform, Some(handle))?
                {
                    return Err(WorldError::ElementOverlap.into());
                }
                doc.shared.world.move_element(handle, *transform)?;
                doc.extra
                    .circuit
                    .move_element(&doc.shared.world, handle)
                    .map_err(circuit_failure)
            }
            WorldUpdate::ElementSchematic { element, placement } => {
                let handle = resolve_element(&doc.extra.ids, &FreshIds::default(), *element)?;
                doc.shared.world.set_element_schematic(handle, *placement)?;
                Ok(())
            }
            WorldUpdate::LineName { line, name } => {
                let handle = resolve_line(&doc.extra.ids, &FreshIds::default(), *line)?;
                doc.shared.world.set_line_name(handle, name.clone())?;
                Ok(())
            }
            WorldUpdate::LineMergeAnchor { line, anchored } => {
                let line = resolve_line(&doc.extra.ids, &FreshIds::default(), *line)?;
                doc.shared.world.set_line_merge_anchor(line, *anchored)?;
                Ok(())
            }
            WorldUpdate::ElementRemoved { element } => {
                let handle = resolve_element(&doc.extra.ids, &FreshIds::default(), *element)?;
                doc.shared.world.remove_element(handle)?;
                doc.extra.ids.elements.remove(handle);
                doc.extra
                    .circuit
                    .delete_element(&doc.shared.world, handle)
                    .map_err(circuit_failure)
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
                line,
            } => {
                if !doc.extra.ids.lines.is_fresh(*line) {
                    return Err(WorkspaceError::IdentityNotFresh.into());
                }
                let fresh = FreshIds::default();
                let from = ElementPortRef {
                    element: resolve_element(&doc.extra.ids, &fresh, *from_element)?,
                    port: element_port(*from_port)?,
                };
                let to = ElementPortRef {
                    element: resolve_element(&doc.extra.ids, &fresh, *to_element)?,
                    port: element_port(*to_port)?,
                };
                let mut world_waypoints = Vec::with_capacity(waypoints.len());
                for waypoint in waypoints {
                    world_waypoints.push(resolve_waypoint(&doc.extra.ids, &fresh, *waypoint)?);
                }
                let handle =
                    doc.shared
                        .world
                        .add_line(*proto, from, to, world_waypoints, params.clone())?;
                doc.extra.ids.lines.bind(handle, *line);
                doc.shared.world.set_line_name(handle, name.clone())?;
                doc.extra
                    .circuit
                    .new_line(&doc.shared.world, handle)
                    .map_err(circuit_failure)
            }
            WorldUpdate::LineParam { line, index, value } => {
                let handle = resolve_line(&doc.extra.ids, &FreshIds::default(), *line)?;
                doc.shared
                    .world
                    .set_line_param_at(handle, *index, value.clone())?;
                doc.extra
                    .circuit
                    .update_line(&doc.shared.world, handle)
                    .map_err(circuit_failure)
            }
            WorldUpdate::LineAttachStart {
                line,
                element,
                port,
            } => {
                let line = resolve_line(&doc.extra.ids, &FreshIds::default(), *line)?;
                let element = resolve_element(&doc.extra.ids, &FreshIds::default(), *element)?;
                let terminal = ElementPortRef {
                    element,
                    port: element_port(*port)?,
                };
                doc.shared.world.attach_line_start(line, terminal)?;
                doc.extra
                    .circuit
                    .update_line(&doc.shared.world, line)
                    .map_err(circuit_failure)
            }
            WorldUpdate::LineAttachEnd {
                line,
                element,
                port,
            } => {
                let line = resolve_line(&doc.extra.ids, &FreshIds::default(), *line)?;
                let element = resolve_element(&doc.extra.ids, &FreshIds::default(), *element)?;
                let terminal = ElementPortRef {
                    element,
                    port: element_port(*port)?,
                };
                doc.shared.world.attach_line_end(line, terminal)?;
                doc.extra
                    .circuit
                    .update_line(&doc.shared.world, line)
                    .map_err(circuit_failure)
            }
            WorldUpdate::LineInsertWaypoint {
                line,
                waypoint,
                prev,
                next,
            } => {
                let line = resolve_line(&doc.extra.ids, &FreshIds::default(), *line)?;
                let fresh = FreshIds::default();
                let waypoint = resolve_waypoint(&doc.extra.ids, &fresh, *waypoint)?;
                let prev = match prev {
                    Some(prev) => Some(resolve_waypoint(&doc.extra.ids, &fresh, *prev)?),
                    None => None,
                };
                let next = match next {
                    Some(next) => Some(resolve_waypoint(&doc.extra.ids, &fresh, *next)?),
                    None => None,
                };
                doc.shared
                    .world
                    .insert_line_waypoint(line, waypoint, prev, next)?;
                doc.extra
                    .circuit
                    .update_line(&doc.shared.world, line)
                    .map_err(circuit_failure)
            }
            WorldUpdate::LineDeleteWaypoint { line, waypoint } => {
                let line = resolve_line(&doc.extra.ids, &FreshIds::default(), *line)?;
                let waypoint = resolve_waypoint(&doc.extra.ids, &FreshIds::default(), *waypoint)?;
                doc.shared.world.delete_line_waypoint(line, waypoint)?;
                doc.extra
                    .circuit
                    .update_line(&doc.shared.world, line)
                    .map_err(circuit_failure)
            }
            WorldUpdate::LineRemoved { line } => {
                let handle = resolve_line(&doc.extra.ids, &FreshIds::default(), *line)?;
                doc.shared.world.remove_line(handle)?;
                doc.extra.ids.lines.remove(handle);
                doc.extra
                    .circuit
                    .delete_line(&doc.shared.world, handle)
                    .map_err(circuit_failure)
            }
            WorldUpdate::NewTerrainRegion { region } => {
                doc.shared.world.add_terrain_region(region.clone())?;
                Ok(())
            }
            WorldUpdate::TerrainRegionRemoved { origin } => {
                doc.shared.world.remove_terrain_region(*origin)?;
                Ok(())
            }
            WorldUpdate::SetTiles { tiles } => {
                doc.shared.world.set_tiles(tiles)?;
                Ok(())
            }
            WorldUpdate::NewNet { net } => {
                if !doc.extra.ids.nets.is_fresh(*net) {
                    return Err(WorkspaceError::IdentityNotFresh.into());
                }
                let handle = doc.shared.world.add_net();
                doc.extra.ids.nets.bind(handle, *net);
                doc.extra.circuit.new_net(handle).map_err(circuit_failure)
            }
            WorldUpdate::DeleteNet { net } => {
                let handle = resolve_net(&doc.extra.ids, *net)?;
                doc.shared.world.remove_net(handle)?;
                doc.extra.ids.nets.remove(handle);
                doc.extra
                    .circuit
                    .delete_net(handle)
                    .map_err(circuit_failure)
            }
            WorldUpdate::Connect { element, port, net } => {
                let element = resolve_element(&doc.extra.ids, &FreshIds::default(), *element)?;
                let net = resolve_net(&doc.extra.ids, *net)?;
                let terminal = ElementPortRef {
                    element,
                    port: element_port(*port)?,
                };
                doc.shared.world.attach_terminal(terminal, net)?;
                doc.extra
                    .circuit
                    .attach_terminal(&doc.shared.world, terminal)
                    .map_err(circuit_failure)
            }
            WorldUpdate::Disconnect { element, port } => {
                let element = resolve_element(&doc.extra.ids, &FreshIds::default(), *element)?;
                let terminal = ElementPortRef {
                    element,
                    port: element_port(*port)?,
                };
                doc.shared.world.detach_terminal(terminal)?;
                doc.extra
                    .circuit
                    .detach_terminal(&doc.shared.world, terminal)
                    .map_err(circuit_failure)
            }
        }
    }

    /// Queues one applied world update and, on the false-to-true transition,
    /// exactly one metadata delta.
    fn queue_applied(
        deltas: &mut Vec<DocumentDelta>,
        doc: &mut Document<Self>,
        update: WorldUpdate,
    ) {
        deltas.push(DocumentDelta::World(update));
        if !doc.shared.dirty {
            doc.shared.dirty = true;
            deltas.push(DocumentDelta::Meta {
                title: doc.shared.title.clone(),
                path: doc.shared.path.clone(),
                dirty: true,
            });
        }
    }

    /// Assigns a fresh identity to every live object of a loaded document.
    ///
    /// Used when a saved document is opened: the file stores only local slots,
    /// so main allocates a new identity set in deterministic net/element/line/
    /// order. The tables are runtime-only and are never written
    /// back.
    pub fn assign_identities(doc: &mut Document<Self>) {
        doc.extra.ids = DocumentIds::new();
        for (index, _) in doc.shared.world.data.nets.iter() {
            let identity = doc.extra.ids.nets.allocate_id();
            doc.extra.ids.nets.bind(Id::new(index), identity);
        }
        for (index, _) in doc.shared.world.data.elements.iter() {
            let identity = doc.extra.ids.elements.allocate_id();
            doc.extra.ids.elements.bind(Id::new(index), identity);
        }
        for (index, _) in doc.shared.world.data.lines.iter() {
            let identity = doc.extra.ids.lines.allocate_id();
            doc.extra.ids.lines.bind(Id::new(index), identity);
        }
    }

    /// Builds the snapshot update sequence of an open document.
    ///
    /// The sequence starts from an empty object replica and reproduces the
    /// current shared world's objects: elements with their names/parameters and
    /// schematic placement, empty nets plus their terminal connections, complete
    /// lines with endpoints, waypoints, parameters, display names and manual
    /// anchors. Terrain and simulation run state
    /// are not replayed: `NewDocument` already carries them. It is used after
    /// `NewDocument` for a new session and after an opened document is inserted.
    pub fn replay(doc: &Document<Self>) -> Vec<DocumentDelta> {
        let ids = &doc.extra.ids;
        let world = &doc.shared.world;
        let mut deltas: Vec<DocumentDelta> = Vec::new();

        for (index, element) in world.data.elements.iter() {
            let Some(identity) = ids.identity_element(Id::new(index)) else {
                continue;
            };
            deltas.push(DocumentDelta::World(WorldUpdate::NewElement {
                proto: element.proto,
                transform: element.transform,
                schematic: element.schematic,
                element: identity,
            }));
            deltas.push(DocumentDelta::World(WorldUpdate::ElementName {
                element: identity,
                name: Str::Dynamic(element.display_name.clone()),
            }));
            for (param_index, value) in element.params.iter().enumerate() {
                deltas.push(DocumentDelta::World(WorldUpdate::ElementParam {
                    element: identity,
                    index: u32::try_from(param_index).unwrap_or(u32::MAX),
                    value: value.clone(),
                }));
            }
            deltas.push(DocumentDelta::World(WorldUpdate::ElementSchematic {
                element: identity,
                placement: element.schematic,
            }));
        }

        for (index, net) in world.data.nets.iter() {
            let Some(identity) = ids.identity_net(Id::new(index)) else {
                continue;
            };
            deltas.push(DocumentDelta::World(WorldUpdate::NewNet { net: identity }));
            for terminal in &net.terminals {
                let Some(element) = ids.identity_element(terminal.element) else {
                    continue;
                };
                deltas.push(DocumentDelta::World(WorldUpdate::Connect {
                    element,
                    port: u32::from(terminal.port.index()),
                    net: identity,
                }));
            }
        }

        for (index, line) in world.data.lines.iter() {
            let Some(identity) = ids.identity_line(Id::new(index)) else {
                continue;
            };
            let (Some(from_element), Some(to_element)) = (
                ids.identity_element(line.from_port.element),
                ids.identity_element(line.to_port.element),
            ) else {
                continue;
            };
            let mut waypoints = Vec::with_capacity(line.waypoints.len());
            let mut complete = true;
            for waypoint in &line.waypoints {
                match ids.identity_element(waypoint.element) {
                    Some(element) => waypoints.push(WaypointRef {
                        element,
                        waypoint: waypoint.waypoint,
                    }),
                    None => {
                        complete = false;
                        break;
                    }
                }
            }
            if !complete {
                continue;
            }
            deltas.push(DocumentDelta::World(WorldUpdate::NewLine {
                proto: line.proto,
                from_element,
                from_port: u32::from(line.from_port.port.index()),
                to_element,
                to_port: u32::from(line.to_port.port.index()),
                waypoints,
                params: line.params.clone(),
                name: Str::Dynamic(line.display_name.clone()),
                line: identity,
            }));
            deltas.push(DocumentDelta::World(WorldUpdate::LineName {
                line: identity,
                name: Str::Dynamic(line.display_name.clone()),
            }));
            for (param_index, value) in line.params.iter().enumerate() {
                deltas.push(DocumentDelta::World(WorldUpdate::LineParam {
                    line: identity,
                    index: u32::try_from(param_index).unwrap_or(u32::MAX),
                    value: value.clone(),
                }));
            }
            if line.merge_anchor {
                deltas.push(DocumentDelta::World(WorldUpdate::LineMergeAnchor {
                    line: identity,
                    anchored: true,
                }));
            }
        }
        deltas
    }

    /// Takes the authoritative updates queued since the last call.
    pub fn take_updates(doc: &mut Document<Self>) -> Vec<DocumentDelta> {
        std::mem::take(&mut doc.extra.pending_updates)
    }

    /// Session-only identity tables of this document.
    pub(crate) fn ids(&self) -> &DocumentIds {
        &self.ids
    }

    /// Advances one document by exactly one tick.
    ///
    /// This is the single-document owner; there is no separate simulation module.
    /// The edits of the current connection tick have already been applied by
    /// [`ServerWorkspace::tick`], so the circuit's edit gate is closed, and
    /// `shared.world.sim` holds the mirrored run state. In order, the tick:
    /// 1. does nothing for `Faulted`, clearing pending paused-step time;
    /// 2. for `Running`, performs `sim.steps_per_tick` nominal steps of size
    ///    `1 / (info.target_tps * sim.steps_per_tick)`. Each nominal step is one
    ///    [`WorldCircuit::advance`], which subdivides on non-convergence and
    ///    chooses its integration scheme internally; the accepted time is added
    ///    to `sim.time`. The nominal size is always finite and positive: the
    ///    clock rejects a non-positive target rate and the world invariant
    ///    requires `steps_per_tick > 0`. No simulation time is carried into the
    ///    next tick;
    /// 3. for `Paused`, performs the same nominal steps while `pending_sim_time`
    ///    remains, subtracting each accepted `dt`; the remainder stays in
    ///    `pending_sim_time` until `CancelStep`, `Run` or `Pause` clears it;
    /// 4. on an [`AdvanceError`](crate::world::AdvanceError), adds its
    ///    `advanced` seconds to `sim.time`, queues the [`DocumentDelta::Sim`] and
    ///    a frame if anything was accepted, faults the document and stops the
    ///    tick; otherwise, after accepted steps, updates `sim.time` and
    ///    coalesces the result into one [`DocumentDelta::Sim`]; if at least one
    ///    step was accepted or `frame_requested` is set, builds a frame and
    ///    queues it on every ready session;
    /// 5. replaces the document diagnostics from
    ///    [`WorldCircuit::diagnostics`] (a `check_with` pass using the circuit's
    ///    initial-value channels) and queues `Diagnostics` when the list changed;
    ///    a core error faults the document and keeps its diagnostics. The core
    ///    produces no run-time warnings.
    ///
    /// Simulation progress, pause/resume, paused stepping and start-time changes
    /// never mark the document dirty. The messages queued here are sent by the
    /// final `ConnectionManager::tick` of the same tick. Terrain has no tick of
    /// its own: edits already landed in `shared.world.terrain`.
    pub fn tick(
        doc_id: DocId,
        doc: &mut Document<Self>,
        info: &TickInfo,
        conn: &mut ConnectionManager,
    ) -> Result<(), WorkspaceError> {
        if doc.shared.world.data.sim.status == DocumentStatus::Faulted {
            doc.extra.pending_sim_time = 0.0;
            return Ok(());
        }
        let steps = doc.shared.world.data.sim.steps_per_tick;
        let rate = f64::from(info.target_tps);
        if steps == 0 || !rate.is_finite() || rate <= 0.0 {
            return Err(WorkspaceError::Invariant("simulation step rate is invalid"));
        }
        let dt = 1.0 / (rate * f64::from(steps));
        let tolerance = dt * 1e-9;
        let mut advanced_total = 0.0;
        let mut accepted_any = false;
        let mut failure: Option<AdvanceError> = None;

        if doc.shared.world.data.sim.status == DocumentStatus::Running {
            for _ in 0..steps {
                match doc.extra.circuit.advance(dt) {
                    Ok(()) => {
                        advanced_total += dt;
                        accepted_any = true;
                    }
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
        } else {
            for _ in 0..steps {
                if doc.extra.pending_sim_time <= tolerance {
                    break;
                }
                let step = dt.min(doc.extra.pending_sim_time);
                match doc.extra.circuit.advance(step) {
                    Ok(()) => {
                        advanced_total += step;
                        accepted_any = true;
                        doc.extra.pending_sim_time -= step;
                    }
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
            if doc.extra.pending_sim_time <= tolerance {
                doc.extra.pending_sim_time = 0.0;
            }
        }

        if let Some(error) = failure {
            let advanced = match &error {
                AdvanceError::Failed { advanced, .. }
                | AdvanceError::Exhausted { advanced, .. } => *advanced,
            };
            doc.shared.world.data.sim.time += advanced_total + advanced;
            doc.shared.world.data.sim.status = DocumentStatus::Faulted;
            doc.extra.pending_sim_time = 0.0;
            doc.extra
                .pending_updates
                .push(DocumentDelta::Sim(doc.shared.world.data.sim.clone()));
            if accepted_any || advanced > 0.0 {
                Self::send_frame(doc_id, doc, conn)?;
            }
            return Err(WorkspaceError::Core(error.to_string().into_boxed_str()));
        }

        if accepted_any {
            doc.shared.world.data.sim.time += advanced_total;
            doc.extra
                .pending_updates
                .push(DocumentDelta::Sim(doc.shared.world.data.sim.clone()));
        }
        if accepted_any || doc.extra.frame_requested {
            Self::send_frame(doc_id, doc, conn)?;
        }
        Self::refresh_diagnostics(doc_id, doc, conn);
        Ok(())
    }

    /// Builds, records and broadcasts one frame.
    fn send_frame(
        doc_id: DocId,
        doc: &mut Document<Self>,
        conn: &mut ConnectionManager,
    ) -> Result<(), WorkspaceError> {
        let frame = match Self::build_frame(&mut doc.extra, &doc.shared) {
            Ok(frame) => frame,
            Err(error) => {
                doc.shared.world.data.sim.status = DocumentStatus::Faulted;
                doc.extra.pending_sim_time = 0.0;
                doc.extra
                    .pending_updates
                    .push(DocumentDelta::Sim(doc.shared.world.data.sim.clone()));
                return Err(error);
            }
        };
        doc.extra.last_frame = Some(frame.clone());
        doc.extra.frame_requested = false;
        for connection in ready_sessions(conn) {
            let _ = conn.send(
                connection,
                ServerToClient::Frame {
                    doc: doc_id,
                    frame: Box::new(frame.clone()),
                },
            );
        }
        Ok(())
    }

    /// Replaces the cached diagnostics and broadcasts them when they changed.
    fn refresh_diagnostics(doc_id: DocId, doc: &mut Document<Self>, conn: &mut ConnectionManager) {
        let diagnostics = doc.extra.circuit.diagnostics();
        let mut wire = Vec::new();
        doc.extra.circuit.diagnostics_to_wire(
            &diagnostics,
            &doc.extra.ids,
            doc.shared.world.data.sim.time,
            &mut wire,
        );
        if wire == doc.extra.diagnostics {
            return;
        }
        doc.extra.diagnostics = wire;
        let list = doc.extra.diagnostics.clone();
        for connection in ready_sessions(conn) {
            let _ = conn.send(
                connection,
                ServerToClient::Diagnostics {
                    doc: doc_id,
                    list: list.clone(),
                },
            );
        }
    }
}

/// Identities allocated by the request list currently being applied.
///
/// A request of the same list must not resolve one of them: the client only
/// learns a new identity from the authoritative echo of an earlier request.
#[derive(Default)]
struct FreshIds {
    elements: Vec<ObjId<Element>>,
    lines: Vec<ObjId<Line>>,
}

/// Read-only result of planning one request.
struct PlannedRequest {
    updates: Vec<WorldUpdate>,
    objects: Vec<ObjRef>,
}

/// Failure of one primitive update.
struct StepFailure {
    error: WorkspaceError,
    /// Whether the world change was applied before the failure.
    applied: bool,
}

impl From<WorldError> for StepFailure {
    fn from(error: WorldError) -> StepFailure {
        StepFailure {
            error: WorkspaceError::from(error),
            applied: false,
        }
    }
}

impl From<WorkspaceError> for StepFailure {
    fn from(error: WorkspaceError) -> StepFailure {
        StepFailure {
            error,
            applied: false,
        }
    }
}

fn circuit_failure(diagnostics: Diagnostics) -> StepFailure {
    StepFailure {
        error: WorkspaceError::Core(
            CircuitBuildError::Content(diagnostics)
                .to_string()
                .into_boxed_str(),
        ),
        applied: true,
    }
}

fn resolve_element(
    ids: &DocumentIds,
    fresh: &FreshIds,
    object: ObjId<Element>,
) -> Result<Id<Element>, WorkspaceError> {
    if fresh.elements.contains(&object) {
        return Err(WorkspaceError::UnknownIdentity);
    }
    ids.resolve_element(object)
        .ok_or(WorkspaceError::UnknownIdentity)
}

fn resolve_line(
    ids: &DocumentIds,
    fresh: &FreshIds,
    object: ObjId<Line>,
) -> Result<Id<Line>, WorkspaceError> {
    if fresh.lines.contains(&object) {
        return Err(WorkspaceError::UnknownIdentity);
    }
    ids.resolve_line(object)
        .ok_or(WorkspaceError::UnknownIdentity)
}

fn resolve_net(ids: &DocumentIds, object: ObjId<Net>) -> Result<Id<Net>, WorkspaceError> {
    ids.resolve_net(object)
        .ok_or(WorkspaceError::UnknownIdentity)
}

fn resolve_waypoint(
    ids: &DocumentIds,
    fresh: &FreshIds,
    waypoint: WaypointRef,
) -> Result<WaypointPortRef, WorkspaceError> {
    Ok(WaypointPortRef {
        element: resolve_element(ids, fresh, waypoint.element)?,
        waypoint: waypoint.waypoint,
    })
}

fn object_resolves(ids: &DocumentIds, object: ObjRef) -> bool {
    match object {
        ObjRef::Net(object) => ids.resolve_net(object).is_some(),
        ObjRef::Element(object) => ids.resolve_element(object).is_some(),
        ObjRef::Line(object) => ids.resolve_line(object).is_some(),
    }
}

/// Whether applying one authoritative update changes the electrical circuit.
///
/// Names, single-line placements, merge anchors and terrain are pure world
/// attributes: they never enter circuit assembly or simulation state.
fn update_touches_circuit(update: &WorldUpdate) -> bool {
    match update {
        WorldUpdate::ElementName { .. }
        | WorldUpdate::ElementSchematic { .. }
        | WorldUpdate::LineName { .. }
        | WorldUpdate::LineMergeAnchor { .. }
        | WorldUpdate::NewTerrainRegion { .. }
        | WorldUpdate::TerrainRegionRemoved { .. }
        | WorldUpdate::SetTiles { .. } => false,
        WorldUpdate::NewElement { .. }
        | WorldUpdate::ElementParam { .. }
        | WorldUpdate::ElementMoved { .. }
        | WorldUpdate::ElementRemoved { .. }
        | WorldUpdate::NewLine { .. }
        | WorldUpdate::LineParam { .. }
        | WorldUpdate::LineAttachStart { .. }
        | WorldUpdate::LineAttachEnd { .. }
        | WorldUpdate::LineInsertWaypoint { .. }
        | WorldUpdate::LineDeleteWaypoint { .. }
        | WorldUpdate::LineRemoved { .. }
        | WorldUpdate::NewNet { .. }
        | WorldUpdate::DeleteNet { .. }
        | WorldUpdate::Connect { .. }
        | WorldUpdate::Disconnect { .. } => true,
    }
}

/// Converts a wire port index without truncating it.
fn element_port(index: u32) -> Result<ElementPort, WorkspaceError> {
    u16::try_from(index)
        .map(ElementPort::new)
        .map_err(|_| WorkspaceError::World(WorldError::PortOutOfRange))
}

/// Read-only terminal validation matching [`World::attach_terminal`].
fn check_terminal(world: &World, terminal: ElementPortRef) -> Result<(), WorldError> {
    let instance = world
        .data
        .elements
        .get(terminal.element.index())
        .ok_or(WorldError::Vacant)?;
    let definition = world
        .behavior_pack()
        .element_def
        .get(instance.proto)
        .ok_or(WorldError::UnknownProto)?;
    if usize::from(terminal.port.index()) >= definition.ports.len() {
        return Err(WorldError::PortOutOfRange);
    }
    Ok(())
}

/// Net a terminal is attached to, if any.
fn terminal_net(world: &World, terminal: ElementPortRef) -> Option<Id<Net>> {
    world
        .data
        .elements
        .get(terminal.element.index())
        .and_then(|instance| instance.nets.get(terminal.port.index() as usize))
        .copied()
        .flatten()
}

/// Ready sessions in ascending connection-id order.
fn ready_sessions(conn: &ConnectionManager) -> Vec<ConnectionId> {
    conn.iter()
        .filter(|(_, session)| session.is_ready())
        .map(|(connection, _)| connection)
        .collect()
}

/// Sends one message to a live session and closes it when the outbox rejects it.
fn send_message(conn: &mut ConnectionManager, connection: ConnectionId, message: ServerToClient) {
    if let Some(session) = conn.get_mut(connection) {
        session.send_or_close(message);
    }
}

/// The introduction of one open document.
fn new_document_message(doc: DocId, document: &Document<ServerDocumentPart>) -> ServerToClient {
    ServerToClient::NewDocument {
        doc,
        behavior: document.shared.world.behavior_pack().clone(),
        terrain: document.shared.world.data.terrain.clone(),
        sim: document.shared.world.data.sim.clone(),
        title: document.shared.title.clone(),
        path: document.shared.path.clone(),
        dirty: document.shared.dirty,
    }
}

/// Introduces one document and replays its objects to every ready session.
fn broadcast_document(
    conn: &mut ConnectionManager,
    doc: DocId,
    document: &Document<ServerDocumentPart>,
) {
    let replay = ServerDocumentPart::replay(document);
    for connection in ready_sessions(conn) {
        send_message(conn, connection, new_document_message(doc, document));
        for update in &replay {
            send_message(
                conn,
                connection,
                ServerToClient::DocumentUpdate {
                    doc,
                    update: update.clone(),
                },
            );
        }
    }
}

/// One failed save reply.
fn saved_failure(request: RequestId, doc: DocId, code: u16, message: &str) -> ServerToClient {
    ServerToClient::Saved {
        request,
        doc,
        outcome: SaveOutcome {
            ok: false,
            code,
            path: None,
            message: Some(Box::from(message)),
        },
    }
}

/// Stable reply code of one file-system failure.
fn fs_error_code(error: &FsError) -> u16 {
    match error {
        FsError::NotFound => 7,
        FsError::Io(_) => 8,
        FsError::TooLarge { .. } => 9,
        FsError::Cancelled => 10,
    }
}

/// File name title used when naming a pathless document.
///
/// Path separators and control characters become underscores; an empty title
/// falls back to `untitled`.
fn save_title(title: &str) -> Box<str> {
    let mut cleaned = String::with_capacity(title.len());
    for ch in title.chars() {
        if ch == '/' || ch == '\\' || ch.is_control() {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }
    if cleaned.is_empty() {
        Box::from("untitled")
    } else {
        cleaned.into_boxed_str()
    }
}

/// Stable reply code of one storage failure.
fn storage_error_code(error: &StorageError) -> u16 {
    match error {
        StorageError::Malformed => 1,
        StorageError::VersionMismatch { .. } => 2,
        StorageError::MissingPack(_) => 3,
        StorageError::ContentMismatch(_) => 4,
        StorageError::InvalidConfig => 5,
        StorageError::StateMismatch => 6,
        StorageError::Encode => 7,
    }
}

/// File stem used as the title of an opened document.
fn file_stem(path: &str) -> Box<str> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rfind('.') {
        Some(index) => name[..index].into(),
        None => name.into(),
    }
}

/// The first request that stopped a sequential request list.
#[derive(Clone, Debug, PartialEq)]
pub struct PartialFailure {
    /// Index of the failing request in the submitted list.
    pub request_index: u32,
    /// Why the request failed.
    pub error: WorkspaceError,
}

/// Result of one sequential client request list.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestOutcome {
    /// Objects created by the applied prefix.
    pub created: Vec<CreatedObject>,
    /// The request that stopped the list, if any.
    pub partial: Option<PartialFailure>,
}

/// Result of one workspace command, including a non-transactional edit prefix.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandOutcome {
    /// Document the command addressed, or the document created by
    /// `NewDocument`.
    pub doc: Option<DocId>,
    /// Objects created by the command, tagged with their request index.
    pub created: Vec<CreatedObject>,
    /// The first failing request of a non-transactional request list, if any.
    pub partial: Option<PartialFailure>,
}

/// Failure of a workspace operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceError {
    /// The document identity is unknown.
    Vacant,
    /// The document identity is already occupied.
    Occupied,
    /// The shared part and the main-side runtime describe different documents.
    RuntimeMismatch(&'static str),
    /// Terrain generation or a terrain edit was rejected.
    Terrain(TerrainError),
    /// A world-level edit was rejected.
    World(WorldError),
    /// A wire object identity does not resolve in this replica.
    UnknownIdentity,
    /// A wire object identity was already bound or is retired.
    IdentityNotFresh,
    /// A simulation command parameter is out of range.
    BadParameter(&'static str),
    /// The command is recognized but not implemented yet.
    Unsupported(&'static str),
    /// The runtime could not be built, committed or advanced; carries the
    /// `Display` summary of the underlying
    /// [`CircuitBuildError`](crate::world::CircuitBuildError),
    /// [`CompileError`](ccineud_core::world::CompileError) or
    /// [`AdvanceError`](crate::world::AdvanceError).
    Core(Box<str>),
    /// An invariant of the workspace was violated.
    Invariant(&'static str),
}

impl WorkspaceError {
    /// Stable error code used by `CommandResult::Rejected`.
    pub fn code(&self) -> u16 {
        match self {
            WorkspaceError::Vacant => 1,
            WorkspaceError::Occupied => 2,
            WorkspaceError::RuntimeMismatch(_) => 3,
            WorkspaceError::Terrain(TerrainError::NoTerrain) => 4,
            WorkspaceError::Terrain(TerrainError::UnknownTile) => 5,
            WorkspaceError::Terrain(TerrainError::Invariant(_)) => 6,
            WorkspaceError::World(_) => 7,
            WorkspaceError::UnknownIdentity => 8,
            WorkspaceError::IdentityNotFresh => 9,
            WorkspaceError::BadParameter(_) => 10,
            WorkspaceError::Unsupported(_) => 11,
            WorkspaceError::Core(_) => 12,
            WorkspaceError::Invariant(_) => 13,
        }
    }

    /// English fallback for a reply; the client localizes by [`Self::code`].
    pub fn message(&self) -> Box<str> {
        self.to_string().into_boxed_str()
    }
}

impl core::fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            WorkspaceError::Vacant => f.write_str("document identity is unknown"),
            WorkspaceError::Occupied => f.write_str("document identity is occupied"),
            WorkspaceError::RuntimeMismatch(message) => {
                write!(
                    f,
                    "document runtime does not match its shared part: {message}"
                )
            }
            WorkspaceError::Terrain(error) => error.fmt(f),
            WorkspaceError::World(error) => error.fmt(f),
            WorkspaceError::UnknownIdentity => f.write_str("wire identity does not resolve"),
            WorkspaceError::IdentityNotFresh => f.write_str("wire identity is not fresh"),
            WorkspaceError::BadParameter(message) => write!(f, "invalid parameter: {message}"),
            WorkspaceError::Unsupported(message) => {
                write!(f, "unsupported operation: {message}")
            }
            WorkspaceError::Core(message) => write!(f, "runtime failure: {message}"),
            WorkspaceError::Invariant(message) => {
                write!(f, "workspace invariant violated: {message}")
            }
        }
    }
}

impl From<WorldError> for WorkspaceError {
    fn from(error: WorldError) -> WorkspaceError {
        match error {
            WorldError::Terrain(error) => WorkspaceError::Terrain(error),
            other => WorkspaceError::World(other),
        }
    }
}

/// One host file request submitted by the workspace and not completed yet.
///
/// The id is allocated by [`FileIoManager`]; the completion arrives in a later
/// event batch without a document handle, so the request remembers the session,
/// correlation id and target. A completion whose id is not present here is
/// discarded.
#[derive(Debug)]
enum PendingFileRequest {
    /// Reading a document file; a successful read is decoded and inserted.
    Open {
        /// Session that asked for the open.
        connection: ConnectionId,
        /// Correlation id chosen by the client.
        request: RequestId,
        /// Path being read.
        path: Box<str>,
    },
    /// Writing one encoded document; the completion updates tab metadata.
    Save {
        /// Session that asked for the save.
        connection: ConnectionId,
        /// Correlation id chosen by the client.
        request: RequestId,
        /// Document being saved.
        doc: DocId,
        /// Destination path, already resolved by the workspace.
        path: Box<str>,
    },
    /// Listing the saves for a welcome-page request.
    ListSaves {
        /// Session that asked for the list.
        connection: ConnectionId,
        /// Correlation id chosen by the client.
        request: RequestId,
    },
    /// Listing `saves` to choose a unique name for one pathless document.
    NamingList {
        /// Document waiting for a name.
        doc: DocId,
    },
    /// Confirming one candidate path is free.
    NamingExists {
        /// Document waiting for a name.
        doc: DocId,
        /// Candidate protocol path currently under confirmation.
        path: Box<str>,
    },
}

/// In-flight name assignment for one document that has never been written.
#[derive(Debug)]
struct NamingState {
    /// Save requests waiting for the assigned name.
    waiters: Vec<(ConnectionId, RequestId)>,
    /// Direct file names of `saves` from the last listing.
    listed: BTreeSet<Box<str>>,
    /// Next suffix number to try; `1` means `<title>.ce`.
    next_index: u64,
    /// Candidate path reserved for the in-flight existence query.
    checking: Option<Box<str>>,
}

/// The authoritative workspace held by main.
///
/// The struct is a thin, invariant-preserving wrapper around
/// `Workspace<ServerDocumentPart>`: it is the only place that inserts or removes
/// documents, so it can guarantee that the shared part and the runtime enter and
/// leave together. It also owns the in-flight host file requests of its
/// documents, the save-name assignment state and the shared projection that is
/// sent to render.
///
/// The workspace is not a per-session value: there is exactly one, and every
/// ready session mirrors it. Per-session state (the outbox) lives in
/// [`ClientConnection`](crate::connection::ClientConnection).
#[derive(Debug)]
pub struct ServerWorkspace {
    /// The mirrored workspace plus main's per-document runtime.
    ws: Workspace<ServerDocumentPart>,
    /// In-flight host file requests of this workspace, keyed by their host id.
    pending_files: BTreeMap<FileRequestId, PendingFileRequest>,
    /// Documents that are currently being named, keyed by document.
    naming: BTreeMap<DocId, NamingState>,
    /// Paths reserved by in-flight naming so concurrent saves never collide.
    reserved_paths: BTreeSet<Box<str>>,
    /// Path assigned to a document by naming but not yet committed by a
    /// successful write.
    assigned_paths: BTreeMap<DocId, Box<str>>,
    /// Next document identity to hand out. Identities are never reused.
    next_doc: u64,
}

impl Default for ServerWorkspace {
    /// An empty workspace: no document and no pending file request.
    fn default() -> ServerWorkspace {
        ServerWorkspace::new()
    }
}

impl ServerWorkspace {
    /// An empty workspace: no document and no pending file request.
    pub fn new() -> ServerWorkspace {
        ServerWorkspace {
            ws: Workspace::new(),
            pending_files: BTreeMap::new(),
            naming: BTreeMap::new(),
            reserved_paths: BTreeSet::new(),
            assigned_paths: BTreeMap::new(),
            next_doc: 0,
        }
    }

    /// Applies one command published by the connection layer.
    ///
    /// This is the **only way** a client changes the workspace. Document
    /// creation/removal, world request lists (including terrain tile and region
    /// edits) and simulation control all enter here; a request list is forwarded
    /// to [`ServerDocumentPart::apply_requests`]. A single rejected value leaves
    /// the workspace unchanged; an edit list is sequential and reports a partial
    /// prefix through [`CommandOutcome::partial`].
    ///
    /// The returned [`CommandOutcome`] carries the addressed or newly created
    /// `DocId`, the objects created by an edit list, and the first failing
    /// request when the list was only partially applied. The result is not sent
    /// by this function: [`ServerWorkspace::tick`] turns it into the correlated
    /// `CommandResult` reply for the originating session.
    ///
    /// `packs` is the content registry used to copy the behavior pack of a
    /// newly created document; an opened document looks its pack up in the same
    /// registry by the save's stable pack key. `settings` is the game-level
    /// settings: `config` and the step control
    /// ([`StepControl`](crate::world::StepControl)) are the initial values of a
    /// new document.
    ///
    /// `NewDocument` validates `settings.config` before any document exists: an
    /// invalid configuration is [`WorkspaceError::BadParameter`]
    /// (`"settings.config"`), other build failures are [`WorkspaceError::Core`],
    /// and neither leaves a half-built document behind.
    pub fn apply_command(
        &mut self,
        command: WorkspaceCommand,
        packs: &Registry<BehaviorPack>,
        settings: &Settings,
    ) -> Result<CommandOutcome, WorkspaceError> {
        match command {
            WorkspaceCommand::NewDocument { name, pack, preset } => {
                let behavior =
                    find_pack(packs, &pack).ok_or(WorkspaceError::BadParameter("pack"))?;
                let preset = match preset {
                    Some(key) => behavior
                        .map_preset
                        .find(&key)
                        .and_then(|id| behavior.map_preset.get(id))
                        .ok_or(WorkspaceError::BadParameter("preset"))?
                        .clone(),
                    None => {
                        let id = behavior
                            .default_preset
                            .ok_or(WorkspaceError::BadParameter("preset"))?;
                        behavior
                            .map_preset
                            .get(id)
                            .ok_or(WorkspaceError::BadParameter("preset"))?
                            .clone()
                    }
                };
                settings
                    .config
                    .validate()
                    .map_err(|_| WorkspaceError::BadParameter("settings.config"))?;
                let mut world = World::new(behavior.clone());
                world
                    .apply_preset(&preset)
                    .map_err(WorkspaceError::Terrain)?;
                let circuit =
                    WorldCircuit::new(&world, settings.config.clone(), StepControl::from(settings))
                        .map_err(|error| match error {
                            CircuitBuildError::Config(_) => {
                                WorkspaceError::BadParameter("settings.config")
                            }
                            other => WorkspaceError::Core(other.to_string().into_boxed_str()),
                        })?;
                let extra = ServerDocumentPart::new(circuit, RegistryKey::from_str(&pack))?;
                let title = name.unwrap_or_else(|| {
                    Str::Dynamic(format!("untitled {}", self.next_doc + 1).into_boxed_str())
                });
                let document = Document {
                    shared: SharedDocumentPart {
                        world,
                        title,
                        path: None,
                        dirty: false,
                    },
                    extra,
                };
                let doc = self.insert_document(document)?;
                Ok(CommandOutcome {
                    doc: Some(doc),
                    created: Vec::new(),
                    partial: None,
                })
            }
            WorkspaceCommand::CloseDocument { doc } => {
                if self.ws.remove(doc).is_none() {
                    return Err(WorkspaceError::Vacant);
                }
                Ok(CommandOutcome {
                    doc: Some(doc),
                    created: Vec::new(),
                    partial: None,
                })
            }
            WorkspaceCommand::DocumentRequest { doc, request } => {
                let Some(document) = self.ws.get_mut(doc) else {
                    return Err(WorkspaceError::Vacant);
                };
                if request.is_empty() {
                    return Err(WorkspaceError::BadParameter("request"));
                }
                let outcome = ServerDocumentPart::apply_requests(document, &request);
                Ok(CommandOutcome {
                    doc: Some(doc),
                    created: outcome.created,
                    partial: outcome.partial,
                })
            }
            WorkspaceCommand::Simulation { doc, command } => {
                let Some(document) = self.ws.get_mut(doc) else {
                    return Err(WorkspaceError::Vacant);
                };
                ServerDocumentPart::apply_sim_command(
                    &mut document.extra,
                    &mut document.shared,
                    command,
                )?;
                Ok(CommandOutcome {
                    doc: Some(doc),
                    created: Vec::new(),
                    partial: None,
                })
            }
            WorkspaceCommand::RequestFrame { doc } => {
                let Some(document) = self.ws.get_mut(doc) else {
                    return Err(WorkspaceError::Vacant);
                };
                document.extra.frame_requested = true;
                Ok(CommandOutcome {
                    doc: Some(doc),
                    created: Vec::new(),
                    partial: None,
                })
            }
        }
    }

    /// Inserts a document and returns its freshly allocated identity.
    ///
    /// The identity is allocated by main and never reused. The document is
    /// appended to the workspace, so the vector order is the tab/creation order.
    pub fn insert_document(
        &mut self,
        document: Document<ServerDocumentPart>,
    ) -> Result<DocId, WorkspaceError> {
        let doc = DocId::new(self.next_doc);
        if !self.ws.insert(doc, document) {
            return Err(WorkspaceError::Occupied);
        }
        self.next_doc += 1;
        Ok(doc)
    }

    /// Builds the complete snapshot a new session needs.
    ///
    /// In workspace order, every open document is introduced with
    /// [`ServerToClient::NewDocument`] (carrying the document's behavior pack,
    /// terrain and simulation run state) followed by its object replay updates.
    /// A new session starts from an empty replica, so this is the only way it
    /// learns the current state without a whole-workspace message.
    pub fn snapshot(&self) -> Vec<ServerToClient> {
        let mut messages = Vec::new();
        for (doc, document) in &self.ws.docs {
            messages.push(new_document_message(*doc, document));
            for update in ServerDocumentPart::replay(document) {
                messages.push(ServerToClient::DocumentUpdate { doc: *doc, update });
            }
        }
        messages
    }

    /// Advances the whole workspace by one tick.
    ///
    /// Called once per logic tick with the host events and file-system events
    /// buffered up to that tick, so the batch contains the clock notification
    /// that scheduled it and every document is ticked; the composition root does
    /// not call this method for a loop iteration that schedules no tick.
    ///
    /// This is the document owner and the only place that enumerates documents.
    /// It also owns the host file requests of its documents: it queues a read,
    /// write, listing or existence query on the shared [`FileIoManager`] and
    /// handles the matching completion from `fs_events` itself. The manager
    /// allocates the request ids, so several members can share the queue.
    ///
    /// In order, it:
    /// 1. applies the batch's `Disconnected` events first: every in-flight open
    ///    and save-list request of the connection is dropped and its open/list
    ///    intents of the previous connection tick are not submitted; in-flight
    ///    saves continue. Then it applies the file-system events in arrival
    ///    order: a successful read is decoded (see [`storage::decode`]), takes
    ///    the requested path, its file stem as title and `dirty = false`, is
    ///    inserted, and is announced with `NewDocument` plus its replay stream to
    ///    every ready session while the requester is answered with one
    ///    `CommandResult::Applied`; a failed read is answered with `OpenFailed`.
    ///    A successful write updates the tab metadata and is announced as one
    ///    `DocumentUpdate::Meta`; a failed write leaves the metadata untouched.
    ///    Both are answered with exactly one `Saved`. A listing for the welcome
    ///    page is answered with `SaveList`; a listing or existence query that
    ///    names a pathless document drives name assignment. Unknown request ids
    ///    are discarded;
    /// 2. applies the previous connection tick's [`WorkspaceCommand`]s and queues
    ///    `NewDocument`/`CloseDocument` for the sessions; every command is
    ///    answered on the originating session with exactly one `CommandResult`,
    ///    including `PartiallyApplied` for a failed edit list. A closed document
    ///    is retired immediately: it is not ticked any more, its in-flight saves
    ///    are answered with a failed `Saved`, its pending naming is cancelled,
    ///    and its data is dropped at the end of the tick;
    /// 3. queues a read on [`FileIoManager::read`] for every `Open` file intent
    ///    of the previous connection tick, skipping intents whose requesting
    ///    session is already gone, and a listing on [`FileIoManager::list`] for
    ///    every `ListSaves` intent of a live session;
    /// 4. visits the documents in workspace (tab) order and calls
    ///    [`ServerDocumentPart::tick`];
    /// 5. resolves the previous connection tick's `Save` file intents after all
    ///    edits are applied. A save with an explicit path or a document that
    ///    already has one is encoded with [`storage::encode`] and queued with
    ///    [`FileIoManager::write`]. A pathless document starts name assignment:
    ///    the workspace lists `saves`, picks the first free candidate
    ///    `<title>.ce`, `<title>-2.ce`, ... and confirms it with an existence
    ///    query before writing; concurrent saves of the same document share that
    ///    assignment. An unknown or retired document is answered with a failed
    ///    `Saved` without touching the host;
    /// 6. removes the closed documents and drops their pending updates;
    /// 7. drains every document's `pending_updates` and sends `DocumentUpdate`
    ///    values in order; simulation deltas and frames queued by the document
    ///    ticks leave in the same outbox flush.
    ///
    /// The workspace intents are one tick old: they were published by the
    /// previous connection tick. File completions are applied in the tick that
    /// delivers them, so a read, write, listing or existence query is answered
    /// as soon as its event arrives. The requests queued here are published to
    /// the platform by the composition root after every member has ticked; the
    /// messages queued here are sent by the final [`ConnectionManager::tick`] of
    /// this tick.
    ///
    /// `settings` is game-level: `config` and the step control are the initial
    /// values of a newly created document, and an opened document takes its step
    /// control ([`StepControl`](crate::world::StepControl)) from here as well,
    /// because it is not part of the save. An opened document takes its
    /// configuration and `sim.time` from the save, sets `status = Paused` and
    /// starts with `frame_requested = true`.
    pub fn tick(
        &mut self,
        events: &[HostEvent],
        fs_events: &[FsEvent],
        clock: &TickRateManager,
        conn: &mut ConnectionManager,
        file_io: &mut FileIoManager,
        packs: &Registry<BehaviorPack>,
        settings: &Settings,
    ) {
        let mut disconnected: Vec<ConnectionId> = Vec::new();
        for event in events {
            if let HostEvent::Disconnected { connection } = event {
                disconnected.push(*connection);
            }
        }
        if !disconnected.is_empty() {
            self.pending_files.retain(|_, pending| match pending {
                PendingFileRequest::Open { connection, .. }
                | PendingFileRequest::ListSaves { connection, .. } => {
                    !disconnected.contains(connection)
                }
                PendingFileRequest::Save { .. }
                | PendingFileRequest::NamingList { .. }
                | PendingFileRequest::NamingExists { .. } => true,
            });
        }
        for event in fs_events {
            match event {
                FsEvent::Read { request, result } => {
                    self.apply_file_read(*request, result, conn, packs, settings);
                }
                FsEvent::Written { request, result } => {
                    self.apply_file_written(*request, result, conn);
                }
                FsEvent::Listed { request, result } => {
                    self.apply_files_listed(*request, result, file_io, conn);
                }
                FsEvent::Exists { request, result } => {
                    self.apply_file_exists(*request, result, file_io, conn);
                }
            }
        }

        let intents = conn.intents().to_vec();
        let mut closed: Vec<DocId> = Vec::new();
        for intent in intents {
            let outcome = self.apply_command(intent.command.clone(), packs, settings);
            if let Ok(applied) = &outcome {
                match &intent.command {
                    WorkspaceCommand::NewDocument { .. } => {
                        if let Some(doc) = applied.doc {
                            if let Some(document) = self.ws.get(doc) {
                                broadcast_document(conn, doc, document);
                            }
                        }
                    }
                    WorkspaceCommand::CloseDocument { doc } => {
                        for connection in ready_sessions(conn) {
                            send_message(
                                conn,
                                connection,
                                ServerToClient::CloseDocument { doc: *doc },
                            );
                        }
                        self.fail_pending_saves(*doc, conn);
                        closed.push(*doc);
                    }
                    _ => {}
                }
            }
            let result = match outcome {
                Ok(applied) => {
                    let CommandOutcome {
                        doc,
                        created,
                        partial,
                    } = applied;
                    match partial {
                        Some(failure) => CommandResult::PartiallyApplied {
                            doc,
                            created,
                            failed_request: failure.request_index,
                            code: failure.error.code(),
                            message: failure.error.message(),
                        },
                        None => CommandResult::Applied { doc, created },
                    }
                }
                Err(error) => CommandResult::Rejected {
                    doc: intent.command.doc(),
                    code: error.code(),
                    message: error.message(),
                },
            };
            send_message(
                conn,
                intent.connection,
                ServerToClient::CommandResult {
                    request: intent.request,
                    result,
                },
            );
        }

        let file_intents = conn.file_intents().to_vec();
        for intent in &file_intents {
            match intent {
                FileIntent::Open {
                    connection,
                    request,
                    path,
                } => {
                    if disconnected.contains(connection) {
                        continue;
                    }
                    match conn.get(*connection) {
                        Some(session) if session.is_ready() => {}
                        _ => continue,
                    }
                    let pending = file_io.read(path.clone());
                    self.pending_files.insert(
                        pending,
                        PendingFileRequest::Open {
                            connection: *connection,
                            request: *request,
                            path: path.clone(),
                        },
                    );
                }
                FileIntent::ListSaves {
                    connection,
                    request,
                } => {
                    if disconnected.contains(connection) {
                        continue;
                    }
                    match conn.get(*connection) {
                        Some(session) if session.is_ready() => {}
                        _ => continue,
                    }
                    let pending = file_io.list(Box::from("saves"));
                    self.pending_files.insert(
                        pending,
                        PendingFileRequest::ListSaves {
                            connection: *connection,
                            request: *request,
                        },
                    );
                }
                FileIntent::Save { .. } => {}
            }
        }

        let info = clock.info();
        for (doc, document) in self.ws.docs.iter_mut() {
            let _ = ServerDocumentPart::tick(*doc, document, &info, conn);
        }

        for intent in &file_intents {
            if let FileIntent::Save {
                connection,
                request,
                doc,
                path,
            } = intent
            {
                self.queue_save(*connection, *request, *doc, path.as_deref(), file_io, conn);
            }
        }

        for doc in closed {
            self.ws.remove(doc);
        }

        for (doc, document) in self.ws.docs.iter_mut() {
            let updates = ServerDocumentPart::take_updates(document);
            if updates.is_empty() {
                continue;
            }
            let sessions = ready_sessions(conn);
            for update in updates {
                for connection in &sessions {
                    send_message(
                        conn,
                        *connection,
                        ServerToClient::DocumentUpdate {
                            doc: *doc,
                            update: update.clone(),
                        },
                    );
                }
            }
        }
    }

    /// Handles one completed read and inserts the decoded document.
    fn apply_file_read(
        &mut self,
        id: FileRequestId,
        result: &Result<Box<[u8]>, FsError>,
        conn: &mut ConnectionManager,
        packs: &Registry<BehaviorPack>,
        settings: &Settings,
    ) {
        let Some(pending) = self.pending_files.get(&id) else {
            return;
        };
        let PendingFileRequest::Open {
            connection,
            request,
            path,
        } = pending
        else {
            return;
        };
        let (connection, request, path) = (*connection, *request, path.clone());
        self.pending_files.remove(&id);

        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) => {
                send_message(
                    conn,
                    connection,
                    ServerToClient::OpenFailed {
                        request,
                        path,
                        code: fs_error_code(error),
                        message: error.to_string().into_boxed_str(),
                    },
                );
                return;
            }
        };
        let mut document = match storage::decode(bytes, packs, StepControl::from(settings)) {
            Ok(document) => document,
            Err(error) => {
                send_message(
                    conn,
                    connection,
                    ServerToClient::OpenFailed {
                        request,
                        path,
                        code: storage_error_code(&error),
                        message: error.to_string().into_boxed_str(),
                    },
                );
                return;
            }
        };
        document.shared.title = Str::Dynamic(file_stem(&path));
        document.shared.path = Some(Str::Dynamic(path.clone()));
        document.shared.dirty = false;
        document.shared.world.data.sim.status = DocumentStatus::Paused;
        match self.insert_document(document) {
            Ok(doc) => {
                if let Some(document) = self.ws.get(doc) {
                    broadcast_document(conn, doc, document);
                }
                send_message(
                    conn,
                    connection,
                    ServerToClient::CommandResult {
                        request,
                        result: CommandResult::Applied {
                            doc: Some(doc),
                            created: Vec::new(),
                        },
                    },
                );
            }
            Err(error) => {
                send_message(
                    conn,
                    connection,
                    ServerToClient::OpenFailed {
                        request,
                        path,
                        code: error.code(),
                        message: error.message(),
                    },
                );
            }
        }
    }

    /// Handles one completed write and updates the tab metadata.
    fn apply_file_written(
        &mut self,
        id: FileRequestId,
        result: &Result<(), FsError>,
        conn: &mut ConnectionManager,
    ) {
        let Some(pending) = self.pending_files.get(&id) else {
            return;
        };
        let PendingFileRequest::Save {
            connection,
            request,
            doc,
            path,
        } = pending
        else {
            return;
        };
        let (connection, request, doc, path) = (*connection, *request, *doc, path.clone());
        self.pending_files.remove(&id);

        match result {
            Ok(()) => {
                if let Some(document) = self.ws.get_mut(doc) {
                    document.shared.path = Some(Str::Dynamic(path.clone()));
                    document.shared.dirty = false;
                    document.extra.pending_updates.push(DocumentDelta::Meta {
                        title: document.shared.title.clone(),
                        path: document.shared.path.clone(),
                        dirty: false,
                    });
                }
                self.reserved_paths.remove(&path);
                if self
                    .assigned_paths
                    .get(&doc)
                    .map(|assigned| assigned.as_ref() == path.as_ref())
                    .unwrap_or(false)
                {
                    self.assigned_paths.remove(&doc);
                }
                send_message(
                    conn,
                    connection,
                    ServerToClient::Saved {
                        request,
                        doc,
                        outcome: SaveOutcome {
                            ok: true,
                            code: 0,
                            path: Some(path),
                            message: None,
                        },
                    },
                );
            }
            Err(error) => {
                send_message(
                    conn,
                    connection,
                    saved_failure(request, doc, fs_error_code(error), &error.to_string()),
                );
                self.release_assigned_if_idle(doc);
            }
        }
    }

    /// Handles one completed directory listing.
    fn apply_files_listed(
        &mut self,
        id: FileRequestId,
        result: &Result<Vec<Box<str>>, FsError>,
        file_io: &mut FileIoManager,
        conn: &mut ConnectionManager,
    ) {
        let Some(pending) = self.pending_files.remove(&id) else {
            return;
        };
        match pending {
            PendingFileRequest::ListSaves {
                connection,
                request,
            } => {
                let (paths, error) = match result {
                    Ok(names) => {
                        let mut paths: Vec<String> = names
                            .iter()
                            .filter(|name| {
                                !name.is_empty()
                                    && name.ends_with(".ce")
                                    && !name.contains('/')
                                    && !name.contains('\\')
                            })
                            .map(|name| format!("saves/{name}"))
                            .collect();
                        paths.sort();
                        (paths, None)
                    }
                    Err(error) => (Vec::new(), Some(error.to_string().into_boxed_str())),
                };
                send_message(
                    conn,
                    connection,
                    ServerToClient::SaveList {
                        request,
                        paths,
                        error,
                    },
                );
            }
            PendingFileRequest::NamingList { doc } => match result {
                Ok(names) => {
                    let Some(naming) = self.naming.get_mut(&doc) else {
                        return;
                    };
                    naming.listed = names.iter().cloned().collect();
                    self.advance_naming(doc, file_io, conn);
                }
                Err(error) => {
                    let message = error.to_string();
                    self.fail_naming(doc, fs_error_code(error), &message, conn);
                }
            },
            _ => {}
        }
    }

    /// Handles one completed existence query.
    fn apply_file_exists(
        &mut self,
        id: FileRequestId,
        result: &Result<bool, FsError>,
        file_io: &mut FileIoManager,
        conn: &mut ConnectionManager,
    ) {
        let Some(pending) = self.pending_files.remove(&id) else {
            return;
        };
        let PendingFileRequest::NamingExists { doc, path } = pending else {
            return;
        };
        if !self.naming.contains_key(&doc) {
            self.reserved_paths.remove(&path);
            return;
        }
        match result {
            Ok(true) => {
                self.reserved_paths.remove(&path);
                if let Some(naming) = self.naming.get_mut(&doc) {
                    naming.checking = None;
                }
                self.advance_naming(doc, file_io, conn);
            }
            Ok(false) => {
                if let Some(naming) = self.naming.get_mut(&doc) {
                    naming.checking = None;
                }
                self.finish_naming(doc, path, file_io, conn);
            }
            Err(error) => {
                let message = error.to_string();
                self.fail_naming(doc, fs_error_code(error), &message, conn);
            }
        }
    }

    /// Tries the next candidate name for `doc` until one is sent for an
    /// existence query.
    fn advance_naming(
        &mut self,
        doc: DocId,
        file_io: &mut FileIoManager,
        conn: &mut ConnectionManager,
    ) {
        let title = match self.ws.get(doc) {
            Some(document) => save_title(document.shared.title.as_str()),
            None => {
                self.fail_naming(doc, 1, "document is not open", conn);
                return;
            }
        };
        let candidate = loop {
            let Some(naming) = self.naming.get_mut(&doc) else {
                return;
            };
            let index = naming.next_index;
            naming.next_index += 1;
            let name = if index == 1 {
                format!("{title}.ce")
            } else {
                format!("{title}-{index}.ce")
            };
            if naming.listed.contains(name.as_str()) {
                continue;
            }
            let path: Box<str> = format!("saves/{name}").into_boxed_str();
            if self.reserved_paths.contains(&path) {
                continue;
            }
            naming.checking = Some(path.clone());
            break path;
        };
        self.reserved_paths.insert(candidate.clone());
        let request = file_io.exists(candidate.clone());
        self.pending_files.insert(
            request,
            PendingFileRequest::NamingExists {
                doc,
                path: candidate,
            },
        );
    }

    /// Commits the confirmed free path to the waiting saves and queues their
    /// writes.
    fn finish_naming(
        &mut self,
        doc: DocId,
        path: Box<str>,
        file_io: &mut FileIoManager,
        conn: &mut ConnectionManager,
    ) {
        let Some(naming) = self.naming.remove(&doc) else {
            self.reserved_paths.remove(&path);
            return;
        };
        self.assigned_paths.insert(doc, path.clone());
        for (connection, request) in naming.waiters {
            self.queue_write(connection, request, doc, path.clone(), file_io, conn);
        }
        self.release_assigned_if_idle(doc);
    }

    /// Fails every save waiting for the name assignment of `doc`.
    fn fail_naming(&mut self, doc: DocId, code: u16, message: &str, conn: &mut ConnectionManager) {
        let Some(naming) = self.naming.remove(&doc) else {
            return;
        };
        if let Some(path) = naming.checking {
            self.reserved_paths.remove(&path);
        }
        for (connection, request) in naming.waiters {
            send_message(conn, connection, saved_failure(request, doc, code, message));
        }
        self.release_assigned_if_idle(doc);
    }

    /// Releases the in-flight name of `doc` when no write still targets it.
    fn release_assigned_if_idle(&mut self, doc: DocId) {
        let has_pending_write = self.pending_files.values().any(
            |pending| matches!(pending, PendingFileRequest::Save { doc: target, .. } if *target == doc),
        );
        if has_pending_write {
            return;
        }
        if let Some(path) = self.assigned_paths.remove(&doc) {
            self.reserved_paths.remove(&path);
        }
    }

    /// Encodes one document and queues the host write for it.
    fn queue_save(
        &mut self,
        connection: ConnectionId,
        request: RequestId,
        doc: DocId,
        path: Option<&str>,
        file_io: &mut FileIoManager,
        conn: &mut ConnectionManager,
    ) {
        if self.ws.get(doc).is_none() {
            send_message(
                conn,
                connection,
                saved_failure(request, doc, 1, "document is not open"),
            );
            return;
        }
        if let Some(path) = path {
            self.queue_write(connection, request, doc, Box::from(path), file_io, conn);
            return;
        }
        let existing_path = self
            .ws
            .get(doc)
            .and_then(|document| document.shared.path.as_ref())
            .map(|path| Box::from(path.as_str()));
        if let Some(path) = existing_path {
            self.queue_write(connection, request, doc, path, file_io, conn);
            return;
        }
        if let Some(path) = self.assigned_paths.get(&doc).cloned() {
            self.queue_write(connection, request, doc, path, file_io, conn);
            return;
        }
        if let Some(naming) = self.naming.get_mut(&doc) {
            naming.waiters.push((connection, request));
            return;
        }
        self.naming.insert(
            doc,
            NamingState {
                waiters: vec![(connection, request)],
                listed: BTreeSet::new(),
                next_index: 1,
                checking: None,
            },
        );
        let pending = file_io.list(Box::from("saves"));
        self.pending_files
            .insert(pending, PendingFileRequest::NamingList { doc });
    }

    /// Encodes one document and queues one write to an already chosen path.
    fn queue_write(
        &mut self,
        connection: ConnectionId,
        request: RequestId,
        doc: DocId,
        destination: Box<str>,
        file_io: &mut FileIoManager,
        conn: &mut ConnectionManager,
    ) {
        let Some(document) = self.ws.get(doc) else {
            send_message(
                conn,
                connection,
                saved_failure(request, doc, 1, "document is not open"),
            );
            return;
        };
        let bytes = match storage::encode(document) {
            Ok(bytes) => bytes,
            Err(error) => {
                send_message(
                    conn,
                    connection,
                    saved_failure(request, doc, storage_error_code(&error), &error.to_string()),
                );
                return;
            }
        };
        let pending = file_io.write(destination.clone(), bytes.into_boxed_slice());
        self.pending_files.insert(
            pending,
            PendingFileRequest::Save {
                connection,
                request,
                doc,
                path: destination,
            },
        );
    }

    /// Answers every in-flight save of a document that was just closed and
    /// cancels its pending name assignment.
    fn fail_pending_saves(&mut self, doc: DocId, conn: &mut ConnectionManager) {
        let failed: Vec<FileRequestId> = self
            .pending_files
            .iter()
            .filter(|(_, pending)| matches!(pending, PendingFileRequest::Save { doc: target, .. } if *target == doc))
            .map(|(id, _)| *id)
            .collect();
        for id in failed {
            let Some(PendingFileRequest::Save {
                connection,
                request,
                doc: target,
                ..
            }) = self.pending_files.remove(&id)
            else {
                continue;
            };
            send_message(
                conn,
                connection,
                saved_failure(request, target, 1, "document is not open"),
            );
        }
        let naming_files: Vec<FileRequestId> = self
            .pending_files
            .iter()
            .filter(|(_, pending)| match pending {
                PendingFileRequest::NamingList { doc: target }
                | PendingFileRequest::NamingExists { doc: target, .. } => *target == doc,
                _ => false,
            })
            .map(|(id, _)| *id)
            .collect();
        for id in naming_files {
            self.pending_files.remove(&id);
        }
        if let Some(naming) = self.naming.remove(&doc) {
            if let Some(path) = naming.checking {
                self.reserved_paths.remove(&path);
            }
            for (connection, request) in naming.waiters {
                send_message(
                    conn,
                    connection,
                    saved_failure(request, doc, 1, "document is not open"),
                );
            }
        }
        self.release_assigned_if_idle(doc);
    }
}

/// Failure to read or write one document file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageError {
    /// The magic bytes or the structural layout do not match the save format.
    Malformed,
    /// The file was written by another save-format version.
    VersionMismatch {
        /// Version found in the file.
        found: u16,
        /// Version supported by this build.
        expected: u16,
    },
    /// The save names a behavior pack that is not in the current content
    /// registry.
    MissingPack(Box<str>),
    /// The referenced behavior pack is loaded, but the saved world references
    /// definitions, parameters or instance structure that it no longer has.
    ContentMismatch(Box<str>),
    /// The saved core configuration fails `Config::validate`.
    InvalidConfig,
    /// The core state does not match the configuration or the rebuilt netlist.
    StateMismatch,
    /// The core state could not be encoded.
    Encode,
}

impl core::fmt::Display for StorageError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            StorageError::Malformed => f.write_str("malformed document file"),
            StorageError::VersionMismatch { found, expected } => {
                write!(
                    f,
                    "save version {found} is not supported (expected {expected})"
                )
            }
            StorageError::MissingPack(key) => {
                write!(f, "behavior pack `{key}` is not loaded")
            }
            StorageError::ContentMismatch(message) => {
                write!(f, "document content is incompatible: {message}")
            }
            StorageError::InvalidConfig => f.write_str("document core configuration is invalid"),
            StorageError::StateMismatch => {
                f.write_str("document core state does not match its netlist")
            }
            StorageError::Encode => f.write_str("document core state could not be encoded"),
        }
    }
}

/// Codec module of one whole document file.
///
/// Layout, in order: a 16-byte magic, the [`storage::VERSION`], the stable key
/// of the document's behavior pack, the [`WorldData`] encoded with the pack as
/// stable-key context, the tab metadata (title, path and dirty flag), and
/// [`WorldCircuit::save`] (core configuration and run state). A behavior
/// pack's bytes and its `content_hash` are never written to the file;
/// `Settings` is game-level and is not part of a document file.
///
/// A decode checks the magic and the version before reading any table, looks
/// the pack key up in the current content registry, decodes the stable world
/// data against a clone of that pack and installs the clone in the world. A
/// missing pack, a content incompatibility found while decoding or checking the
/// world data, a malformed file, an invalid configuration and a core state that
/// does not fit the rebuilt netlist are reported as distinct errors; the
/// workspace is never handed a half-decoded document.
pub mod storage {
    use ccineud_codec::binary::{BinaryDecoder, BinaryEncoder};
    use ccineud_codec::{Decode, Decoder, Encode, Encoder, ErrorKind};
    use ccineud_common::registry::{BehaviorPack, RegistryKey};
    use ccineud_common::world::{Document, DocumentStatus, SharedDocumentPart, World, WorldData};
    use ccineud_resources::registry::Registry;
    use ccineud_util::str::Str;

    use crate::world::{CircuitLoadError, StepControl, WorldCircuit};

    use super::{ServerDocumentPart, StorageError};

    /// Magic bytes at the start of every document file.
    pub const MAGIC: [u8; 16] = *b"__CCINEUD_SAVE__";

    /// Save-format version. Pre-alpha: the layout changes without migration.
    pub const VERSION: u16 = 7;

    /// Encodes one document file.
    pub fn encode(document: &Document<ServerDocumentPart>) -> Result<Vec<u8>, StorageError> {
        let world = &document.shared.world;
        let pack = world.behavior_pack();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MAGIC);
        {
            let mut encoder = BinaryEncoder::new(&mut bytes);
            VERSION
                .encode(&mut encoder, &mut ())
                .map_err(|_| StorageError::Encode)?;
            encoder
                .str(document.extra.pack_key.as_str())
                .map_err(|_| StorageError::Encode)?;
            let mut ctx = pack;
            world
                .data
                .encode(&mut encoder, &mut ctx)
                .map_err(|_| StorageError::Encode)?;
            document
                .shared
                .title
                .encode(&mut encoder, &mut ())
                .map_err(|_| StorageError::Encode)?;
            document
                .shared
                .path
                .encode(&mut encoder, &mut ())
                .map_err(|_| StorageError::Encode)?;
            document
                .shared
                .dirty
                .encode(&mut encoder, &mut ())
                .map_err(|_| StorageError::Encode)?;
        }
        document
            .extra
            .circuit
            .save(&mut bytes)
            .map_err(|_| StorageError::Encode)?;
        Ok(bytes)
    }

    /// Decodes one document file against the current content registry.
    ///
    /// [`StepControl`](crate::world::StepControl) is game-level and not saved,
    /// so the caller passes the current one; the restored circuit starts in the
    /// trapezoidal scheme with the window closed.
    ///
    /// A malformed file, a missing pack, a pack whose content no longer fits
    /// the saved world, a core configuration that fails validation, a rebuilt
    /// netlist the core rejects and a state that does not fit it are all
    /// rejected. The mapping from [`WorldCircuit::load`](crate::world::WorldCircuit::load)
    /// failures is: `Codec → Malformed`, `Config → InvalidConfig`, and
    /// `Core(_) → StateMismatch`. Content incompatibility is classified from
    /// the world data itself (stable-key resolution and the world/content
    /// check against the current pack), because the save carries no content
    /// hash to distinguish a pack change from a damaged core state. On success
    /// the runtime is built and the wire identities are assigned before the
    /// document is returned.
    ///
    /// Opening normalizes the run state: `sim.time` is the main-owned value from
    /// the save (the core carries no absolute time), the status becomes `Paused`
    /// even if the file was saved while running, and `frame_requested` starts
    /// `true` so the first tick produces a frame.
    pub fn decode(
        bytes: &[u8],
        packs: &Registry<BehaviorPack>,
        step: StepControl,
    ) -> Result<Document<ServerDocumentPart>, StorageError> {
        if bytes.len() < MAGIC.len() || bytes[..MAGIC.len()] != MAGIC[..] {
            return Err(StorageError::Malformed);
        }
        let mut source = &bytes[MAGIC.len()..];
        let (shared, pack_key) = {
            let mut decoder = BinaryDecoder::new(&mut source);
            let version =
                u16::decode(&mut decoder, &mut ()).map_err(|_| StorageError::Malformed)?;
            if version != VERSION {
                return Err(StorageError::VersionMismatch {
                    found: version,
                    expected: VERSION,
                });
            }
            let pack_key = decoder.str().map_err(|_| StorageError::Malformed)?;
            let Some(current) = packs.resolve(&pack_key) else {
                return Err(StorageError::MissingPack(pack_key.into_boxed_str()));
            };
            let mut pack = current.clone();
            let data =
                WorldData::decode(&mut decoder, &mut pack).map_err(|error| match error.kind() {
                    ErrorKind::Unsupported => {
                        StorageError::ContentMismatch(Box::from(error.message()))
                    }
                    ErrorKind::Backend | ErrorKind::Protocol | ErrorKind::Invalid => {
                        StorageError::Malformed
                    }
                })?;
            let title = Str::decode(&mut decoder, &mut ()).map_err(|_| StorageError::Malformed)?;
            let path = Option::<Str>::decode(&mut decoder, &mut ())
                .map_err(|_| StorageError::Malformed)?;
            let dirty = bool::decode(&mut decoder, &mut ()).map_err(|_| StorageError::Malformed)?;
            let mut world = World::new(pack);
            world.data = data;
            let shared = SharedDocumentPart {
                world,
                title,
                path,
                dirty,
            };
            (shared, pack_key)
        };
        shared
            .world
            .check_invariants()
            .map_err(|_| StorageError::Malformed)?;
        shared
            .world
            .check_content(shared.world.behavior_pack())
            .map_err(|error| StorageError::ContentMismatch(error.to_string().into_boxed_str()))?;
        let circuit =
            WorldCircuit::load(&shared.world, &mut source, step).map_err(|error| match error {
                CircuitLoadError::Codec(_) => StorageError::Malformed,
                CircuitLoadError::Config(_) => StorageError::InvalidConfig,
                CircuitLoadError::Core(_) => StorageError::StateMismatch,
            })?;
        let extra = ServerDocumentPart::new(circuit, RegistryKey::from_str(&pack_key))
            .map_err(|_| StorageError::Malformed)?;
        let mut document = Document { shared, extra };
        document.shared.world.data.sim.status = DocumentStatus::Paused;
        document.extra.frame_requested = true;
        ServerDocumentPart::assign_identities(&mut document);
        Ok(document)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ccineud_codec::binary::{BinaryDecode, BinaryEncode, BinaryEncoder};
    use ccineud_codec::Encode;
    use ccineud_common::expression::{
        FormalArg, Function, FunctionType, Inst, ParamSource, Type, Value,
    };
    use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
    use ccineud_common::proto::c2s::{ClientToServer, SimCommand, WorkspaceCommand};
    use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
    use ccineud_common::proto::s2c::{CommandResult, DocumentDelta, SaveOutcome, ServerToClient};
    use ccineud_common::proto::{DocumentIds, ObjId, ObjRef, RequestId, PROTOCOL_VERSION};
    use ccineud_common::registry::element::{ElementDef, ElementPort, InternalNet};
    use ccineud_common::registry::line::LineDef;
    use ccineud_common::registry::param::ParamDef;
    use ccineud_common::world::terrain::TerrainError;
    use ccineud_common::world::{
        DocId, Document, DocumentStatus, ElementPortRef, SharedDocumentPart, WaypointPortRef,
        World, WorldError,
    };
    use ccineud_core::config::Config;
    use ccineud_resources::registry::{RegistryBuilder, RegistryId};
    use ccineud_util::id::Id;
    use ccineud_util::math::Vec2;
    use ccineud_util::packet::{write_packet, Splitter};
    use ccineud_util::str::Str;

    use crate::clock::{TickInfo, TickRateManager};
    use crate::connection::ConnectionManager;
    use crate::content::{validate_packs, ContentProvider, PackProvider};
    use crate::host::{ConnectionId, FileIoManager, Host, HostEvent};
    use crate::settings::Settings;
    use crate::world::{StepControl, WorldCircuit};
    use ccineud_common::fs::{FileRequestId, FsApi, FsError, FsEvent};
    use ccineud_common::registry::{BehaviorPack, ContentHash, L10nKey, RegistryKey};
    use ccineud_resources::registry::Registry;

    use super::{
        storage, FreshIds, ServerDocumentPart, ServerWorkspace, StorageError, WorkspaceError,
    };

    type TestDocument = Document<ServerDocumentPart>;

    fn document() -> TestDocument {
        let world = World::new(crate::test_support::builtin_behavior_pack());
        let step = StepControl {
            max_dt_attempts: 0,
            transient_window_s: 0.0,
        };
        let circuit = WorldCircuit::new(&world, Config::default(), step).expect("empty circuit");
        Document {
            shared: SharedDocumentPart {
                world,
                title: Str::Static("test"),
                path: None,
                dirty: false,
            },
            extra: ServerDocumentPart::new(circuit, RegistryKey::from_str("builtin"))
                .expect("document runtime"),
        }
    }

    fn element_proto(doc: &TestDocument, key: &str) -> RegistryId<ElementDef> {
        doc.shared
            .world
            .behavior_pack()
            .element_def
            .find(key)
            .unwrap_or_else(|| panic!("`{key}` is in the builtin pack"))
    }

    fn line_proto(
        doc: &TestDocument,
        key: &str,
    ) -> RegistryId<ccineud_common::registry::line::LineDef> {
        doc.shared
            .world
            .behavior_pack()
            .line_def
            .find(key)
            .unwrap_or_else(|| panic!("`{key}` is in the builtin pack"))
    }

    fn new_element(proto: RegistryId<ElementDef>) -> WorldUpdateRequest {
        WorldUpdateRequest::NewElement {
            proto,
            transform: Transform::IDENTITY,
            schematic: SchematicPlacement::IDENTITY,
            name: None,
            params: Vec::new(),
        }
    }

    #[test]
    fn workspace_errors_render_their_new_variants() {
        assert_eq!(
            WorkspaceError::BadParameter("step").to_string(),
            "invalid parameter: step"
        );
        assert_eq!(
            WorkspaceError::Core("boom".into()).to_string(),
            "runtime failure: boom"
        );
    }

    #[test]
    fn planning_element_removal_also_removes_lines_hosted_by_its_waypoints() {
        let mut pack = crate::test_support::builtin_behavior_pack();
        let mut elements = RegistryBuilder::new();
        for (id, definition) in pack.element_def.iter() {
            let key = pack
                .element_def
                .key_of(id)
                .expect("every definition has a key")
                .to_owned();
            let mut definition = definition.clone();
            if key == "element.bus" {
                definition.waypoint_count = 1;
            }
            elements.add(&key, definition);
        }
        pack.element_def = elements.finish().expect("the keys stay unique");
        let mut world = World::new(pack);
        let bus = world
            .behavior_pack()
            .element_def
            .find("element.bus")
            .expect("the bus exists");
        let line_proto = world
            .behavior_pack()
            .line_def
            .find("line.overhead")
            .expect("the line exists");
        let first = world
            .add_element(bus, Transform::IDENTITY, SchematicPlacement::IDENTITY)
            .expect("the first bus is added");
        let second = world
            .add_element(bus, Transform::IDENTITY, SchematicPlacement::IDENTITY)
            .expect("the second bus is added");
        let host = world
            .add_element(bus, Transform::IDENTITY, SchematicPlacement::IDENTITY)
            .expect("the waypoint host is added");
        let line = world
            .add_line(
                line_proto,
                ElementPortRef {
                    element: first,
                    port: ElementPort::new(0),
                },
                ElementPortRef {
                    element: second,
                    port: ElementPort::new(0),
                },
                vec![WaypointPortRef {
                    element: host,
                    waypoint: 0,
                }],
                Vec::new(),
            )
            .expect("the line is added");
        let mut ids = DocumentIds::new();
        ids.elements.bind(first, ObjId::new(0));
        ids.elements.bind(second, ObjId::new(1));
        ids.elements.bind(host, ObjId::new(2));
        ids.lines.bind(line, ObjId::new(0));

        let planned = ServerDocumentPart::plan_request(
            &world,
            &mut ids,
            &mut FreshIds::default(),
            &WorldUpdateRequest::RemoveElement {
                element: ObjId::new(2),
            },
        )
        .expect("the removal is planned");
        assert_eq!(
            planned.updates,
            vec![
                WorldUpdate::LineRemoved {
                    line: ObjId::new(0)
                },
                WorldUpdate::ElementRemoved {
                    element: ObjId::new(2)
                },
            ]
        );
    }

    #[test]
    fn requests_create_elements_nets_and_lines_and_replay_them() {
        let mut doc = document();
        let bus = element_proto(&doc, "element.bus");
        let line = line_proto(&doc, "line.overhead");

        let created = ServerDocumentPart::apply_requests(
            &mut doc,
            &[placed_element(bus, 0.0), placed_element(bus, 5.0)],
        );
        assert!(created.partial.is_none());
        assert_eq!(created.created.len(), 2);
        assert_eq!(created.created[0].request_index, 0);
        assert_eq!(created.created[1].request_index, 1);
        let ObjRef::Element(first) = created.created[0].object else {
            panic!("the first request creates an element");
        };
        let ObjRef::Element(second) = created.created[1].object else {
            panic!("the second request creates an element");
        };

        let connected = ServerDocumentPart::apply_requests(
            &mut doc,
            &[WorldUpdateRequest::ConnectElement {
                element1: first,
                port1: 0,
                element2: second,
                port2: 0,
            }],
        );
        assert!(connected.partial.is_none());
        assert_eq!(connected.created.len(), 1);
        assert!(matches!(connected.created[0].object, ObjRef::Net(_)));
        assert_eq!(connected.created[0].request_index, 0);

        let lined = ServerDocumentPart::apply_requests(
            &mut doc,
            &[WorldUpdateRequest::NewLine {
                proto: line,
                from_element: first,
                from_port: 0,
                to_element: second,
                to_port: 0,
                waypoints: Vec::new(),
                params: Vec::new(),
                name: None,
            }],
        );
        assert!(lined.partial.is_none());
        assert_eq!(lined.created.len(), 1);
        assert!(matches!(lined.created[0].object, ObjRef::Line(_)));

        doc.extra
            .check_invariants(&doc.shared)
            .expect("runtime matches the shared world");
        assert_eq!(doc.shared.world.data.elements.iter().count(), 2);
        assert_eq!(doc.shared.world.data.nets.iter().count(), 1);
        assert_eq!(doc.shared.world.data.lines.iter().count(), 1);

        let replay = ServerDocumentPart::replay(&doc);
        let mut new_elements = 0;
        let mut new_lines = 0;
        let mut new_nets = 0;
        let mut connects = 0;
        for delta in &replay {
            let DocumentDelta::World(update) = delta else {
                panic!("replay only emits world updates");
            };
            match update {
                ccineud_common::proto::element::WorldUpdate::NewElement { .. } => new_elements += 1,
                ccineud_common::proto::element::WorldUpdate::NewLine { .. } => new_lines += 1,
                ccineud_common::proto::element::WorldUpdate::NewNet { .. } => new_nets += 1,
                ccineud_common::proto::element::WorldUpdate::Connect { .. } => connects += 1,
                _ => {}
            }
        }
        assert_eq!(new_elements, 2);
        assert_eq!(new_lines, 1);
        assert_eq!(new_nets, 1);
        assert_eq!(connects, 2);
        assert!(replay.len() > 6);
    }

    #[test]
    fn a_failed_request_keeps_the_applied_prefix() {
        let mut doc = document();
        let bus = element_proto(&doc, "element.bus");
        let unknown = RegistryId::<ElementDef>::new(9_999);
        let outcome =
            ServerDocumentPart::apply_requests(&mut doc, &[new_element(bus), new_element(unknown)]);
        assert_eq!(outcome.created.len(), 1);
        assert_eq!(outcome.created[0].request_index, 0);
        let partial = outcome.partial.expect("the second request fails");
        assert_eq!(partial.request_index, 1);
        assert_eq!(
            partial.error,
            WorkspaceError::World(WorldError::UnknownProto)
        );
        assert_eq!(doc.shared.world.data.elements.iter().count(), 1);
    }

    #[test]
    fn a_request_cannot_reference_an_object_created_by_the_same_list() {
        let mut doc = document();
        let bus = element_proto(&doc, "element.bus");
        let line = line_proto(&doc, "line.overhead");
        let outcome = ServerDocumentPart::apply_requests(
            &mut doc,
            &[
                placed_element(bus, 0.0),
                placed_element(bus, 5.0),
                WorldUpdateRequest::NewLine {
                    proto: line,
                    from_element: ObjId::new(0),
                    from_port: 0,
                    to_element: ObjId::new(1),
                    to_port: 0,
                    waypoints: Vec::new(),
                    params: Vec::new(),
                    name: None,
                },
            ],
        );
        assert_eq!(outcome.created.len(), 2);
        let partial = outcome.partial.expect("the line request fails");
        assert_eq!(partial.request_index, 2);
        assert_eq!(partial.error, WorkspaceError::UnknownIdentity);
        assert_eq!(doc.shared.world.data.lines.iter().count(), 0);
    }

    #[test]
    fn merge_anchors_persist_in_replay_and_saves_without_touching_simulation() {
        let mut doc = document();
        let bus = element_proto(&doc, "element.bus");
        let line = line_proto(&doc, "line.overhead");
        let outcome = ServerDocumentPart::apply_requests(
            &mut doc,
            &[placed_element(bus, 0.0), placed_element(bus, 5.0)],
        );
        assert!(outcome.partial.is_none());
        let ObjRef::Element(first) = outcome.created[0].object else {
            panic!("first element");
        };
        let ObjRef::Element(second) = outcome.created[1].object else {
            panic!("second element");
        };
        let lined = ServerDocumentPart::apply_requests(
            &mut doc,
            &[WorldUpdateRequest::NewLine {
                proto: line,
                from_element: first,
                from_port: 0,
                to_element: second,
                to_port: 0,
                waypoints: Vec::new(),
                params: Vec::new(),
                name: None,
            }],
        );
        assert!(lined.partial.is_none());
        let ObjRef::Line(line_obj) = lined.created[0].object else {
            panic!("line");
        };
        let anchored = ServerDocumentPart::apply_requests(
            &mut doc,
            &[WorldUpdateRequest::SetLineMergeAnchors {
                changes: vec![(line_obj, true)],
            }],
        );
        assert!(anchored.partial.is_none());
        let handle = doc.extra.ids.resolve_line(line_obj).expect("line identity");
        assert!(
            doc.shared
                .world
                .data
                .lines
                .get(handle.index())
                .unwrap()
                .merge_anchor
        );
        assert_eq!(
            doc.shared.world.data.sim.status,
            DocumentStatus::Paused,
            "an anchor edit never faults or recompiles the circuit"
        );

        let replay = ServerDocumentPart::replay(&doc);
        let new_line = replay
            .iter()
            .position(|delta| {
                matches!(
                    delta,
                    DocumentDelta::World(WorldUpdate::NewLine { line, .. })
                        if *line == line_obj
                )
            })
            .expect("the replay creates the line");
        let anchor = replay
            .iter()
            .position(|delta| {
                matches!(
                    delta,
                    DocumentDelta::World(WorldUpdate::LineMergeAnchor {
                        line,
                        anchored: true,
                    }) if *line == line_obj
                )
            })
            .expect("the replay restores the anchor");
        assert!(anchor > new_line, "the anchor follows the line creation");

        let bytes = storage::encode(&doc).expect("the document saves");
        let packs = builtin_packs();
        let decoded = storage::decode(
            &bytes,
            &packs,
            StepControl {
                max_dt_attempts: 0,
                transient_window_s: 0.0,
            },
        )
        .expect("the document opens");
        assert!(
            decoded
                .shared
                .world
                .data
                .lines
                .get(handle.index())
                .unwrap()
                .merge_anchor,
            "the anchor survives save and open"
        );
    }

    #[test]
    fn simulation_commands_validate_phase_and_parameters() {
        let mut doc = document();
        let run = |doc: &mut TestDocument| {
            ServerDocumentPart::apply_sim_command(&mut doc.extra, &mut doc.shared, SimCommand::Run)
        };
        run(&mut doc).expect("run while paused");
        assert_eq!(doc.shared.world.data.sim.status, DocumentStatus::Running);
        assert!(matches!(
            doc.extra.pending_updates.last(),
            Some(DocumentDelta::Sim(_))
        ));
        assert!(matches!(
            run(&mut doc),
            Err(WorkspaceError::BadParameter(_))
        ));

        let step = |doc: &mut TestDocument, seconds: f64| {
            ServerDocumentPart::apply_sim_command(
                &mut doc.extra,
                &mut doc.shared,
                SimCommand::Step { seconds },
            )
        };
        assert!(matches!(
            step(&mut doc, 0.5),
            Err(WorkspaceError::BadParameter(_))
        ));
        ServerDocumentPart::apply_sim_command(&mut doc.extra, &mut doc.shared, SimCommand::Pause)
            .expect("pause while running");
        assert_eq!(doc.shared.world.data.sim.status, DocumentStatus::Paused);
        for seconds in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(matches!(
                step(&mut doc, seconds),
                Err(WorkspaceError::BadParameter(_))
            ));
        }
        assert_eq!(doc.extra.pending_sim_time, 0.0);
        step(&mut doc, 0.5).expect("step while paused");
        assert!((doc.extra.pending_sim_time - 0.5).abs() < 1e-12);
        ServerDocumentPart::apply_sim_command(
            &mut doc.extra,
            &mut doc.shared,
            SimCommand::CancelStep,
        )
        .expect("cancel step");
        assert_eq!(doc.extra.pending_sim_time, 0.0);

        let start = |doc: &mut TestDocument, seconds: f64| {
            ServerDocumentPart::apply_sim_command(
                &mut doc.extra,
                &mut doc.shared,
                SimCommand::SetStartTime { seconds },
            )
        };
        assert!(matches!(
            start(&mut doc, 86_400.0),
            Err(WorkspaceError::BadParameter(_))
        ));
        assert!(matches!(
            start(&mut doc, -1.0),
            Err(WorkspaceError::BadParameter(_))
        ));
        start(&mut doc, 0.0).expect("start of day");
        assert_eq!(doc.shared.world.data.sim.start_time_of_day, 0.0);

        doc.shared.world.data.sim.status = DocumentStatus::Faulted;
        assert!(matches!(
            run(&mut doc),
            Err(WorkspaceError::BadParameter(_))
        ));
        assert!(matches!(
            step(&mut doc, 1.0),
            Err(WorkspaceError::BadParameter(_))
        ));
    }

    #[test]
    fn tick_produces_the_first_frame_runs_and_consumes_paused_steps() {
        let mut doc = document();
        let mut conn = ConnectionManager::new();
        let info = TickInfo {
            ticks: 1,
            wall_dt_ms: 100.0,
            target_tps: 10.0,
        };
        let doc_id = DocId::new(0);

        assert!(doc.extra.frame_requested());
        ServerDocumentPart::tick(doc_id, &mut doc, &info, &mut conn).expect("first tick");
        assert!(!doc.extra.frame_requested());
        assert_eq!(
            doc.extra.last_frame.as_ref().expect("frame").time,
            doc.shared.world.data.sim.time
        );
        assert_eq!(
            doc.extra.last_frame.as_ref().expect("frame").omega,
            doc.extra.circuit.state_info().omega
        );
        assert_eq!(doc.shared.world.data.sim.time, 0.0);

        ServerDocumentPart::apply_sim_command(&mut doc.extra, &mut doc.shared, SimCommand::Run)
            .expect("run");
        for _ in 0..10 {
            ServerDocumentPart::tick(doc_id, &mut doc, &info, &mut conn).expect("running tick");
        }
        let time = doc.shared.world.data.sim.time;
        assert!((time - 1.0).abs() < 1e-9, "simulation time is {time}");
        assert!((doc.extra.last_frame.as_ref().expect("frame").time - time).abs() < 1e-12);
        assert_eq!(
            doc.extra.last_frame.as_ref().expect("frame").omega,
            doc.extra.circuit.state_info().omega
        );

        ServerDocumentPart::apply_sim_command(&mut doc.extra, &mut doc.shared, SimCommand::Pause)
            .expect("pause");
        let start = doc.shared.world.data.sim.time;
        ServerDocumentPart::apply_sim_command(
            &mut doc.extra,
            &mut doc.shared,
            SimCommand::Step { seconds: 0.5 },
        )
        .expect("step");
        for _ in 0..5 {
            ServerDocumentPart::tick(doc_id, &mut doc, &info, &mut conn).expect("paused tick");
        }
        let time = doc.shared.world.data.sim.time;
        assert!(
            (time - (start + 0.5)).abs() < 1e-9,
            "simulation time is {time}"
        );
        assert_eq!(doc.extra.pending_sim_time, 0.0);
        for _ in 0..3 {
            ServerDocumentPart::tick(doc_id, &mut doc, &info, &mut conn).expect("idle tick");
        }
        assert_eq!(doc.shared.world.data.sim.time, time);
    }

    #[test]
    fn assign_identities_covers_every_live_object() {
        let mut doc = document();
        let bus = element_proto(&doc, "element.bus");
        let outcome = ServerDocumentPart::apply_requests(
            &mut doc,
            &[placed_element(bus, 0.0), placed_element(bus, 5.0)],
        );
        assert!(outcome.partial.is_none());
        doc.extra.ids = DocumentIds::new();
        ServerDocumentPart::assign_identities(&mut doc);

        assert_eq!(
            doc.extra.ids.nets.iter().count(),
            doc.shared.world.data.nets.iter().count()
        );
        assert_eq!(
            doc.extra.ids.elements.iter().count(),
            doc.shared.world.data.elements.iter().count()
        );
        assert_eq!(
            doc.extra.ids.lines.iter().count(),
            doc.shared.world.data.lines.iter().count()
        );
        for (index, _) in doc.shared.world.data.elements.iter() {
            assert!(doc.extra.ids.identity_element(Id::new(index)).is_some());
        }
        doc.extra
            .check_invariants(&doc.shared)
            .expect("fresh identities cover the live objects");
    }

    /// In-memory platform of the workspace tests.
    #[derive(Debug, Default)]
    struct TestHost {
        files: BTreeMap<Box<str>, Vec<u8>>,
        reads: Vec<(FileRequestId, Box<str>)>,
        writes: Vec<(FileRequestId, Box<str>, Vec<u8>)>,
        lists: Vec<(FileRequestId, Box<str>)>,
        exists: Vec<(FileRequestId, Box<str>)>,
        sent: BTreeMap<ConnectionId, Vec<u8>>,
    }

    impl TestHost {
        /// Builds the completions of every queued request and performs them.
        fn complete(&mut self) -> Vec<FsEvent> {
            let mut events = Vec::new();
            for (request, path) in self.reads.drain(..) {
                let result = match self.files.get(&path) {
                    Some(bytes) => Ok(bytes.clone().into_boxed_slice()),
                    None => Err(FsError::NotFound),
                };
                events.push(FsEvent::Read { request, result });
            }
            for (request, path, bytes) in self.writes.drain(..) {
                self.files.insert(path, bytes);
                events.push(FsEvent::Written {
                    request,
                    result: Ok(()),
                });
            }
            for (request, path) in self.lists.drain(..) {
                let prefix = format!("{path}/");
                let names: Vec<Box<str>> = self
                    .files
                    .keys()
                    .filter_map(|file| {
                        let rest = file.strip_prefix(&prefix)?;
                        if rest.is_empty() || rest.contains('/') {
                            None
                        } else {
                            Some(Box::from(rest))
                        }
                    })
                    .collect();
                events.push(FsEvent::Listed {
                    request,
                    result: Ok(names),
                });
            }
            for (request, path) in self.exists.drain(..) {
                events.push(FsEvent::Exists {
                    request,
                    result: Ok(self.files.contains_key(&path)),
                });
            }
            events
        }

        /// Splits and decodes everything sent to one connection since the last
        /// call.
        fn take_sent(&mut self, connection: ConnectionId) -> Vec<ServerToClient> {
            let bytes = self.sent.remove(&connection).unwrap_or_default();
            let mut packets: Vec<Vec<u8>> = Vec::new();
            let mut splitter = Splitter::new();
            splitter
                .on_data(&bytes, |packet| packets.push(packet.to_vec()))
                .expect("the server splits its own frames");
            packets
                .iter()
                .map(|packet| ServerToClient::from_bytes(packet).expect("a server frame decodes"))
                .collect()
        }
    }

    impl Host for TestHost {
        fn send(&mut self, connection: ConnectionId, frame: &[u8]) {
            self.sent
                .entry(connection)
                .or_default()
                .extend_from_slice(frame);
        }

        fn close_connection(&mut self, _connection: ConnectionId) {}
    }

    impl FsApi for TestHost {
        fn read_file(&mut self, request: FileRequestId, path: &str) {
            self.reads.push((request, path.into()));
        }

        fn write_file(&mut self, request: FileRequestId, path: &str, bytes: &[u8]) {
            self.writes.push((request, path.into(), bytes.to_vec()));
        }

        fn list_files(&mut self, request: FileRequestId, path: &str) {
            self.lists.push((request, path.into()));
        }

        fn file_exists(&mut self, request: FileRequestId, path: &str) {
            self.exists.push((request, path.into()));
        }
    }

    /// The documented tick order without the composition root.
    struct TestServer {
        workspace: ServerWorkspace,
        conn: ConnectionManager,
        clock: TickRateManager,
        file_io: FileIoManager,
        packs: Registry<BehaviorPack>,
        settings: Settings,
        host: TestHost,
        clock_millis: u64,
        next_connection: u32,
    }

    impl TestServer {
        fn new() -> TestServer {
            TestServer {
                workspace: ServerWorkspace::new(),
                conn: ConnectionManager::new(),
                clock: TickRateManager::default(),
                file_io: FileIoManager::new(),
                packs: builtin_packs(),
                settings: Settings::default(),
                host: TestHost::default(),
                clock_millis: 0,
                next_connection: 0,
            }
        }

        fn tick(&mut self, events: Vec<HostEvent>) {
            self.tick_with_fs(events, Vec::new());
        }

        fn tick_with_fs(&mut self, events: Vec<HostEvent>, fs_events: Vec<FsEvent>) {
            self.clock.tick(&events);
            self.workspace.tick(
                &events,
                &fs_events,
                &self.clock,
                &mut self.conn,
                &mut self.file_io,
                &self.packs,
                &self.settings,
            );
            self.conn
                .tick(&events, &self.workspace, &self.packs, &mut self.host);
            self.file_io.publish(&mut self.host);
        }

        fn connect(&mut self) -> ConnectionId {
            let connection = ConnectionId(self.next_connection);
            self.next_connection += 1;
            self.tick(vec![HostEvent::Connected { connection }]);
            connection
        }

        fn connect_ready(&mut self) -> ConnectionId {
            let connection = self.connect();
            self.hello(connection);
            let messages = self.take(connection);
            assert!(
                messages
                    .iter()
                    .any(|message| matches!(message, ServerToClient::Welcome)),
                "the handshake is accepted"
            );
            connection
        }

        fn hello(&mut self, connection: ConnectionId) {
            self.deliver(
                connection,
                ClientToServer::Hello {
                    protocol_version: PROTOCOL_VERSION,
                },
            );
        }

        fn deliver(&mut self, connection: ConnectionId, message: ClientToServer) {
            let payload = message.to_bytes().expect("a client message encodes");
            let mut frame = Vec::new();
            write_packet(&mut frame, &payload).expect("the frame prefix is written");
            self.tick(vec![HostEvent::Message {
                connection,
                frame: frame.into_boxed_slice(),
            }]);
        }

        fn take(&mut self, connection: ConnectionId) -> Vec<ServerToClient> {
            self.host.take_sent(connection)
        }

        fn clock_tick(&mut self) {
            self.clock_millis += 100;
            self.tick(vec![HostEvent::Clock {
                now_millis: self.clock_millis,
            }]);
        }

        fn command(
            &mut self,
            connection: ConnectionId,
            request: RequestId,
            command: WorkspaceCommand,
        ) {
            self.deliver(connection, ClientToServer::Command { request, command });
        }

        fn new_document(&mut self, connection: ConnectionId, request: RequestId) -> DocId {
            self.command(
                connection,
                request,
                WorkspaceCommand::NewDocument {
                    name: None,
                    pack: Box::from("builtin"),
                    preset: Some(Box::from("preset.flat")),
                },
            );
            self.tick(Vec::new());
            let messages = self.take(connection);
            let Some(CommandResult::Applied { doc: Some(doc), .. }) =
                command_result(&messages, request)
            else {
                panic!("the new document is applied: {messages:?}");
            };
            *doc
        }
    }

    fn builtin_packs() -> Registry<BehaviorPack> {
        let mut provider = PackProvider::single(crate::test_support::builtin_behavior_zip());
        let loaded = provider.load().expect("the builtin pack loads");
        validate_packs(&loaded).expect("the builtin pack validates")
    }

    fn command_result(messages: &[ServerToClient], request: RequestId) -> Option<&CommandResult> {
        messages.iter().find_map(|message| match message {
            ServerToClient::CommandResult {
                request: answered,
                result,
            } if *answered == request => Some(result),
            _ => None,
        })
    }

    fn saved(messages: &[ServerToClient], request: RequestId) -> Option<&SaveOutcome> {
        messages.iter().find_map(|message| match message {
            ServerToClient::Saved {
                request: answered,
                outcome,
                ..
            } if *answered == request => Some(outcome),
            _ => None,
        })
    }

    fn introduced(messages: &[ServerToClient], doc: DocId) -> Option<&ServerToClient> {
        messages.iter().find(|message| {
            matches!(message, ServerToClient::NewDocument { doc: introduced, .. } if *introduced == doc)
        })
    }

    fn world_update_counts(messages: &[ServerToClient], doc: DocId) -> (usize, usize) {
        let mut elements = 0;
        let mut lines = 0;
        for message in messages {
            let ServerToClient::DocumentUpdate {
                doc: target,
                update: DocumentDelta::World(update),
            } = message
            else {
                continue;
            };
            if *target != doc {
                continue;
            }
            match update {
                WorldUpdate::NewElement { .. } => elements += 1,
                WorldUpdate::NewLine { .. } => lines += 1,
                _ => {}
            }
        }
        (elements, lines)
    }

    fn placed_element(proto: RegistryId<ElementDef>, offset: f32) -> WorldUpdateRequest {
        WorldUpdateRequest::NewElement {
            proto,
            transform: Transform::at(Vec3::new(offset, 0.0, 0.0)),
            schematic: SchematicPlacement {
                pos: Vec2::new(offset, 0.0),
                yaw: 0.0,
            },
            name: None,
            params: Vec::new(),
        }
    }

    #[test]
    fn overlapping_placements_are_rejected_in_order() {
        let mut doc = document();
        let bus = element_proto(&doc, "element.bus");
        let outcome = ServerDocumentPart::apply_requests(
            &mut doc,
            &[placed_element(bus, 0.0), placed_element(bus, 0.0)],
        );
        assert_eq!(outcome.created.len(), 1);
        let partial = outcome.partial.expect("the second placement fails");
        assert_eq!(partial.request_index, 1);
        assert_eq!(
            partial.error,
            WorkspaceError::World(WorldError::ElementOverlap)
        );
        assert_eq!(doc.shared.world.data.elements.iter().count(), 1);
    }

    #[test]
    fn an_overlapping_move_is_rejected_without_moving_the_element() {
        let mut doc = document();
        let bus = element_proto(&doc, "element.bus");
        let outcome = ServerDocumentPart::apply_requests(
            &mut doc,
            &[placed_element(bus, 0.0), placed_element(bus, 5.0)],
        );
        let second = outcome.created[1].object;
        let ObjRef::Element(element) = second else {
            panic!("the second request creates an element");
        };
        let outcome = ServerDocumentPart::apply_requests(
            &mut doc,
            &[WorldUpdateRequest::MoveElement {
                element,
                transform: Transform::at(Vec3::new(0.0, 0.0, 0.0)),
            }],
        );
        assert_eq!(
            outcome.partial.expect("the move fails").error,
            WorkspaceError::World(WorldError::ElementOverlap)
        );
        assert!(doc
            .shared
            .world
            .data
            .elements
            .iter()
            .any(|(_, instance)| instance.transform.pos.x == 5.0));
    }

    #[test]
    fn workspace_error_codes_follow_the_stable_table() {
        let cases = [
            (WorkspaceError::Vacant, 1),
            (WorkspaceError::Occupied, 2),
            (WorkspaceError::RuntimeMismatch("x"), 3),
            (WorkspaceError::Terrain(TerrainError::NoTerrain), 4),
            (WorkspaceError::Terrain(TerrainError::UnknownTile), 5),
            (WorkspaceError::Terrain(TerrainError::Invariant("x")), 6),
            (WorkspaceError::World(WorldError::Vacant), 7),
            (WorkspaceError::UnknownIdentity, 8),
            (WorkspaceError::IdentityNotFresh, 9),
            (WorkspaceError::BadParameter("x"), 10),
            (WorkspaceError::Unsupported("x"), 11),
            (WorkspaceError::Core("x".into()), 12),
            (WorkspaceError::Invariant("x"), 13),
        ];
        for (error, code) in cases {
            assert_eq!(error.code(), code, "code of {error:?}");
            assert_eq!(error.message().as_ref(), error.to_string());
        }
    }

    #[test]
    fn a_document_round_trips_through_the_workspace_and_storage() {
        let mut server = TestServer::new();
        let client = server.connect_ready();
        let doc = server.new_document(client, RequestId::new(0));

        let bus = server
            .packs
            .resolve("builtin")
            .expect("the builtin pack is loaded")
            .element_def
            .find("element.bus")
            .expect("the builtin pack defines a bus");
        let line = server
            .packs
            .resolve("builtin")
            .expect("the builtin pack is loaded")
            .line_def
            .find("line.overhead")
            .expect("the builtin pack defines a line");

        let request = RequestId::new(1);
        server.command(
            client,
            request,
            WorkspaceCommand::DocumentRequest {
                doc,
                request: vec![placed_element(bus, 0.0), placed_element(bus, 12.0)],
            },
        );
        server.tick(Vec::new());
        let messages = server.take(client);
        let Some(CommandResult::Applied {
            doc: Some(answered),
            created,
        }) = command_result(&messages, request)
        else {
            panic!("the element edit is applied");
        };
        assert_eq!(*answered, doc);
        assert_eq!(created.len(), 2);
        let (ObjRef::Element(first), ObjRef::Element(second)) =
            (created[0].object, created[1].object)
        else {
            panic!("the edit creates two elements");
        };
        assert!(
            messages.iter().any(|message| matches!(
                message,
                ServerToClient::DocumentUpdate {
                    doc: target,
                    update: DocumentDelta::World(WorldUpdate::NewElement { .. }),
                } if *target == doc
            )),
            "the authoritative update stream echoes the edit"
        );

        let request = RequestId::new(2);
        server.command(
            client,
            request,
            WorkspaceCommand::DocumentRequest {
                doc,
                request: vec![WorldUpdateRequest::NewLine {
                    proto: line,
                    from_element: first,
                    from_port: 0,
                    to_element: second,
                    to_port: 0,
                    waypoints: Vec::new(),
                    params: Vec::new(),
                    name: None,
                }],
            },
        );
        server.tick(Vec::new());
        let messages = server.take(client);
        assert!(matches!(
            command_result(&messages, request),
            Some(CommandResult::Applied { created, .. }) if created.len() == 1
        ));

        // A late session starts from an empty replica and receives the whole
        // snapshot: `NewDocument` first, then the replay stream.
        let late = server.connect();
        server.hello(late);
        let messages = server.take(late);
        assert!(
            introduced(&messages, doc).is_some(),
            "the snapshot introduces the document"
        );
        let (elements, lines) = world_update_counts(&messages, doc);
        assert_eq!((elements, lines), (2, 1));
        let introduction_index = messages
            .iter()
            .position(|message| {
                matches!(message, ServerToClient::NewDocument { doc: target, .. } if *target == doc)
            })
            .expect("the snapshot introduces the document");
        let first_update = messages
            .iter()
            .position(|message| matches!(message, ServerToClient::DocumentUpdate { .. }))
            .expect("the replay stream follows");
        assert!(introduction_index < first_update);

        // The tick that applies `Run` already advances 0.1 s; five more clock
        // ticks advance the same.
        let request = RequestId::new(3);
        server.command(
            client,
            request,
            WorkspaceCommand::Simulation {
                doc,
                command: SimCommand::Run,
            },
        );
        server.tick(Vec::new());
        let messages = server.take(client);
        assert!(matches!(
            command_result(&messages, request),
            Some(CommandResult::Applied { doc: Some(answered), .. }) if *answered == doc
        ));
        for _ in 0..5 {
            server.clock_tick();
        }
        let (live_time, live_elements, live_lines, live_nets) = {
            let live = server
                .workspace
                .ws
                .get(doc)
                .expect("the document stays open");
            assert_eq!(live.shared.world.data.sim.status, DocumentStatus::Running);
            (
                live.shared.world.data.sim.time,
                live.shared.world.data.elements.iter().count(),
                live.shared.world.data.lines.iter().count(),
                live.shared.world.data.nets.iter().count(),
            )
        };
        assert!(
            (live_time - 0.6).abs() < 1e-9,
            "simulation time is {live_time}"
        );
        assert_eq!((live_elements, live_lines), (2, 1));

        // Save: the workspace encodes the document and queues one host write.
        let path = "docs/grid.ceineud";
        let request = RequestId::new(4);
        server.deliver(
            client,
            ClientToServer::Save {
                request,
                doc,
                path: Some(Box::from(path)),
            },
        );
        server.tick(Vec::new());
        let saved_time = server
            .workspace
            .ws
            .get(doc)
            .expect("the document stays open")
            .shared
            .world
            .data
            .sim
            .time;
        assert_eq!(server.host.writes.len(), 1, "one host write is queued");
        let (_, written_path, bytes) = server.host.writes[0].clone();
        assert_eq!(written_path.as_ref(), path);
        assert!(bytes.starts_with(&storage::MAGIC));
        assert_eq!(
            &bytes[storage::MAGIC.len()..storage::MAGIC.len() + 2],
            &storage::VERSION.to_le_bytes(),
            "the file carries the current save version"
        );

        let events = server.host.complete();
        server.tick_with_fs(Vec::new(), events);
        let messages = server.take(client);
        let outcome = saved(&messages, request).expect("the save is answered once");
        assert!(outcome.ok);
        assert_eq!(outcome.path.as_deref(), Some(path));
        assert!(
            messages.iter().any(|message| matches!(
                message,
                ServerToClient::DocumentUpdate {
                    doc: target,
                    update: DocumentDelta::Meta { path: Some(recorded), dirty: false, .. },
                } if *target == doc && recorded.as_str() == path
            )),
            "a successful save announces the new metadata"
        );

        // The bytes decode back into the same terrain, simulation time and
        // object set.
        let decoded = storage::decode(&bytes, &server.packs, StepControl::from(&server.settings))
            .expect("the saved bytes decode");
        let live = server
            .workspace
            .ws
            .get(doc)
            .expect("the document stays open");
        assert_eq!(
            decoded.shared.world.data.terrain,
            live.shared.world.data.terrain
        );
        assert!(
            (decoded.shared.world.data.sim.time - saved_time).abs() < 1e-12,
            "the bytes carry the time of the tick that encoded them"
        );
        assert_eq!(
            decoded.shared.world.data.sim.status,
            DocumentStatus::Paused,
            "opening normalizes the run state"
        );
        assert_eq!(
            decoded.shared.world.data.elements.iter().count(),
            live_elements
        );
        assert_eq!(decoded.shared.world.data.lines.iter().count(), live_lines);
        assert_eq!(decoded.shared.world.data.nets.iter().count(), live_nets);
        assert_eq!(decoded.shared.title.as_str(), "untitled 1");
        assert!(
            decoded.shared.path.is_none(),
            "the bytes carry the metadata of the encoding tick, before the write completion"
        );
        decoded
            .extra
            .check_invariants(&decoded.shared)
            .expect("the decoded identities cover the live objects");
    }

    #[test]
    fn document_creation_rejects_bad_pack_preset_and_config_without_inserting() {
        let packs = builtin_packs();
        let settings = Settings::default();
        let mut workspace = ServerWorkspace::new();

        assert_eq!(
            workspace.apply_command(
                WorkspaceCommand::NewDocument {
                    name: None,
                    pack: Box::from("missing"),
                    preset: None,
                },
                &packs,
                &settings,
            ),
            Err(WorkspaceError::BadParameter("pack"))
        );
        assert_eq!(
            workspace.apply_command(
                WorkspaceCommand::NewDocument {
                    name: None,
                    pack: Box::from("builtin"),
                    preset: Some(Box::from("missing")),
                },
                &packs,
                &settings,
            ),
            Err(WorkspaceError::BadParameter("preset"))
        );

        let mut builder = RegistryBuilder::new();
        for (id, pack) in packs.iter() {
            let mut pack = pack.clone();
            if packs.key_of(id) == Some("builtin") {
                pack.default_preset = None;
            }
            builder.add(packs.key_of(id).expect("every pack has a key"), pack);
        }
        let no_default = builder.finish().expect("unique pack keys");
        assert_eq!(
            workspace.apply_command(
                WorkspaceCommand::NewDocument {
                    name: None,
                    pack: Box::from("builtin"),
                    preset: None,
                },
                &no_default,
                &settings,
            ),
            Err(WorkspaceError::BadParameter("preset"))
        );

        let bad_config = Settings {
            config: Config {
                max_iter: 0,
                ..Config::default()
            },
            ..settings.clone()
        };
        assert_eq!(
            workspace.apply_command(
                WorkspaceCommand::NewDocument {
                    name: None,
                    pack: Box::from("builtin"),
                    preset: Some(Box::from("preset.flat")),
                },
                &packs,
                &bad_config,
            ),
            Err(WorkspaceError::BadParameter("settings.config"))
        );

        assert!(
            workspace.snapshot().is_empty(),
            "a failed creation leaves no document behind"
        );
        let outcome = workspace
            .apply_command(
                WorkspaceCommand::NewDocument {
                    name: None,
                    pack: Box::from("builtin"),
                    preset: Some(Box::from("preset.flat")),
                },
                &packs,
                &settings,
            )
            .expect("the valid creation succeeds");
        assert_eq!(
            outcome.doc,
            Some(DocId::new(0)),
            "the failed attempts consumed no identity"
        );
    }

    #[test]
    fn closing_a_document_retires_its_identity() {
        let packs = builtin_packs();
        let settings = Settings::default();
        let mut workspace = ServerWorkspace::new();
        let doc = workspace
            .apply_command(
                WorkspaceCommand::NewDocument {
                    name: Some(Str::Static("grid")),
                    pack: Box::from("builtin"),
                    preset: Some(Box::from("preset.flat")),
                },
                &packs,
                &settings,
            )
            .expect("creation")
            .doc
            .expect("the document identity");

        workspace
            .apply_command(WorkspaceCommand::CloseDocument { doc }, &packs, &settings)
            .expect("the close succeeds");
        assert!(workspace.snapshot().is_empty());

        let bus = packs
            .resolve("builtin")
            .expect("the builtin pack is loaded")
            .element_def
            .find("element.bus")
            .expect("the builtin pack defines a bus");
        assert_eq!(
            workspace.apply_command(
                WorkspaceCommand::DocumentRequest {
                    doc,
                    request: vec![new_element(bus)],
                },
                &packs,
                &settings,
            ),
            Err(WorkspaceError::Vacant),
            "a retired identity no longer resolves"
        );
        assert_eq!(
            workspace.apply_command(WorkspaceCommand::RequestFrame { doc }, &packs, &settings,),
            Err(WorkspaceError::Vacant)
        );

        let next = workspace
            .apply_command(
                WorkspaceCommand::NewDocument {
                    name: None,
                    pack: Box::from("builtin"),
                    preset: Some(Box::from("preset.flat")),
                },
                &packs,
                &settings,
            )
            .expect("a later creation succeeds")
            .doc
            .expect("the next document identity");
        assert_eq!(next, DocId::new(1), "identities are never reused");
    }

    #[test]
    fn an_opened_document_is_decoded_and_announced() {
        let mut server = TestServer::new();
        let client = server.connect_ready();
        let doc = server.new_document(client, RequestId::new(0));

        let bus = server
            .packs
            .resolve("builtin")
            .expect("the builtin pack is loaded")
            .element_def
            .find("element.bus")
            .expect("the builtin pack defines a bus");
        let request = RequestId::new(1);
        server.command(
            client,
            request,
            WorkspaceCommand::DocumentRequest {
                doc,
                request: vec![placed_element(bus, 0.0)],
            },
        );
        server.tick(Vec::new());
        server.take(client);

        let path = "grids/saved.ceineud";
        let request = RequestId::new(2);
        server.deliver(
            client,
            ClientToServer::Save {
                request,
                doc,
                path: Some(Box::from(path)),
            },
        );
        server.tick(Vec::new());
        let events = server.host.complete();
        server.tick_with_fs(Vec::new(), events);
        server.take(client);

        let request = RequestId::new(3);
        server.deliver(
            client,
            ClientToServer::OpenDocument {
                request,
                path: Box::from(path),
            },
        );
        server.tick(Vec::new());
        assert_eq!(server.host.reads.len(), 1, "the open queues one host read");
        let events = server.host.complete();
        server.tick_with_fs(Vec::new(), events);
        let messages = server.take(client);

        let Some(CommandResult::Applied {
            doc: Some(opened), ..
        }) = command_result(&messages, request)
        else {
            panic!("the open is applied: {messages:?}");
        };
        let opened = *opened;
        assert_eq!(
            opened,
            DocId::new(1),
            "the opened document gets a new identity"
        );
        let Some(ServerToClient::NewDocument {
            title,
            path: introduced_path,
            sim,
            dirty,
            ..
        }) = introduced(&messages, opened)
        else {
            panic!("the opened document is introduced");
        };
        assert_eq!(title.as_str(), "saved", "the title is the file stem");
        assert_eq!(introduced_path.as_ref().map(Str::as_str), Some(path));
        assert_eq!(sim.status, DocumentStatus::Paused);
        assert!(!dirty);
        assert_eq!(world_update_counts(&messages, opened), (1, 0));
    }

    #[test]
    fn opening_a_missing_or_malformed_file_answers_open_failed() {
        let mut server = TestServer::new();
        let client = server.connect_ready();

        let request = RequestId::new(0);
        server.deliver(
            client,
            ClientToServer::OpenDocument {
                request,
                path: Box::from("missing.ceineud"),
            },
        );
        server.tick(Vec::new());
        let events = server.host.complete();
        server.tick_with_fs(Vec::new(), events);
        let messages = server.take(client);
        let Some(ServerToClient::OpenFailed {
            request: answered,
            path,
            code,
            ..
        }) = messages.iter().find(|message| {
            matches!(message, ServerToClient::OpenFailed { request: target, .. } if *target == request)
        })
        else {
            panic!("the failed open is answered: {messages:?}");
        };
        assert_eq!(*answered, request);
        assert_eq!(path.as_ref(), "missing.ceineud");
        assert_eq!(*code, 7, "a missing file is `FsError::NotFound`");

        server
            .host
            .files
            .insert(Box::from("bad.ceineud"), vec![0u8; 32]);
        let request = RequestId::new(1);
        server.deliver(
            client,
            ClientToServer::OpenDocument {
                request,
                path: Box::from("bad.ceineud"),
            },
        );
        server.tick(Vec::new());
        let events = server.host.complete();
        server.tick_with_fs(Vec::new(), events);
        let messages = server.take(client);
        let Some(ServerToClient::OpenFailed { code, .. }) = messages.iter().find(|message| {
            matches!(message, ServerToClient::OpenFailed { request: target, .. } if *target == request)
        })
        else {
            panic!("the malformed file is answered: {messages:?}");
        };
        assert_eq!(*code, 1, "a mismatching magic is `StorageError::Malformed`");
        assert!(
            server.workspace.snapshot().is_empty(),
            "no half-decoded document is inserted"
        );
    }

    fn registry_with(pack: BehaviorPack) -> Registry<BehaviorPack> {
        let mut builder = RegistryBuilder::new();
        builder.add("builtin", pack);
        builder.finish().expect("unique pack keys")
    }

    fn document_with_element(key: &str) -> TestDocument {
        let mut doc = document();
        let proto = element_proto(&doc, key);
        let outcome = ServerDocumentPart::apply_requests(&mut doc, &[placed_element(proto, 0.0)]);
        assert!(outcome.partial.is_none(), "the element is placed");
        doc
    }

    fn edit_element_pack(
        pack: &BehaviorPack,
        key: &str,
        mut edit: impl FnMut(&mut ElementDef),
    ) -> BehaviorPack {
        let mut builder = RegistryBuilder::new();
        for (id, definition) in pack.element_def.iter() {
            let entry_key = pack.element_def.key_of(id).expect("element key");
            let mut definition = definition.clone();
            if entry_key == key {
                edit(&mut definition);
            }
            builder.add(entry_key, definition);
        }
        let mut pack = pack.clone();
        pack.element_def = builder.finish().expect("unique element keys");
        pack.content_hash = pack.recompute_hash();
        pack
    }

    fn remove_element_pack(pack: &BehaviorPack, key: &str) -> BehaviorPack {
        let mut builder = RegistryBuilder::new();
        for (id, definition) in pack.element_def.iter() {
            let entry_key = pack.element_def.key_of(id).expect("element key");
            if entry_key != key {
                builder.add(entry_key, definition.clone());
            }
        }
        let mut pack = pack.clone();
        pack.element_def = builder.finish().expect("unique element keys");
        pack.content_hash = pack.recompute_hash();
        pack
    }

    fn edit_line_pack(
        pack: &BehaviorPack,
        key: &str,
        mut edit: impl FnMut(&mut LineDef),
    ) -> BehaviorPack {
        let mut builder = RegistryBuilder::new();
        for (id, definition) in pack.line_def.iter() {
            let entry_key = pack.line_def.key_of(id).expect("line key");
            let mut definition = definition.clone();
            if entry_key == key {
                edit(&mut definition);
            }
            builder.add(entry_key, definition);
        }
        let mut pack = pack.clone();
        pack.line_def = builder.finish().expect("unique line keys");
        pack.content_hash = pack.recompute_hash();
        pack
    }

    fn storage_step() -> StepControl {
        StepControl {
            max_dt_attempts: 0,
            transient_window_s: 0.0,
        }
    }

    #[test]
    fn storage_layout_does_not_include_the_content_hash() {
        let pack = crate::test_support::builtin_behavior_pack();
        let mut altered = pack.clone();
        altered.content_hash = ContentHash::ZERO;
        let encode_with = |pack: BehaviorPack| {
            let world = World::new(pack);
            let circuit =
                WorldCircuit::new(&world, Config::default(), storage_step()).expect("circuit");
            let doc = TestDocument {
                shared: SharedDocumentPart {
                    world,
                    title: Str::Static("test"),
                    path: None,
                    dirty: false,
                },
                extra: ServerDocumentPart::new(circuit, RegistryKey::from_str("builtin"))
                    .expect("document runtime"),
            };
            storage::encode(&doc).expect("the document saves")
        };
        assert_eq!(encode_with(pack), encode_with(altered));
    }

    #[test]
    fn storage_decode_distinguishes_missing_packs_format_and_version() {
        let doc = document();
        let bytes = storage::encode(&doc).expect("the document saves");
        assert!(matches!(
            storage::decode(&bytes, &Registry::default(), storage_step()),
            Err(StorageError::MissingPack(key)) if key.as_ref() == "builtin"
        ));
        let pack = crate::test_support::builtin_behavior_pack();
        let packs = registry_with(pack);
        assert!(storage::decode(&bytes, &packs, storage_step()).is_ok());

        let mut bad_magic = bytes.clone();
        bad_magic[0] ^= 0xff;
        assert!(matches!(
            storage::decode(&bad_magic, &packs, storage_step()),
            Err(StorageError::Malformed)
        ));
        let mut truncated = bytes.clone();
        truncated.pop();
        assert!(matches!(
            storage::decode(&truncated, &packs, storage_step()),
            Err(StorageError::Malformed)
        ));
        let mut old_version = bytes.clone();
        old_version[storage::MAGIC.len()..storage::MAGIC.len() + 2]
            .copy_from_slice(&(storage::VERSION - 1).to_le_bytes());
        assert!(matches!(
            storage::decode(&old_version, &packs, storage_step()),
            Err(StorageError::VersionMismatch { found, expected })
                if found == storage::VERSION - 1 && expected == storage::VERSION
        ));
    }

    #[test]
    fn storage_decode_accepts_an_unrelated_pack_change_but_rejects_removed_definitions() {
        let doc = document_with_element("element.bus");
        let bytes = storage::encode(&doc).expect("the document saves");
        let pack = crate::test_support::builtin_behavior_pack();

        let mut extended = pack.clone();
        let mut elements = RegistryBuilder::new();
        for (id, definition) in pack.element_def.iter() {
            elements.add(pack.element_def.key_of(id).unwrap(), definition.clone());
        }
        elements.add(
            "element.extra",
            pack.element_def
                .resolve("element.bus")
                .expect("bus exists")
                .clone(),
        );
        extended.element_def = elements.finish().expect("unique element keys");
        extended.content_hash = extended.recompute_hash();
        let opened = storage::decode(&bytes, &registry_with(extended.clone()), storage_step())
            .expect("compatible content opens with the new pack");
        assert_eq!(opened.shared.world.behavior_pack(), &extended);

        let removed = remove_element_pack(&pack, "element.bus");
        assert!(matches!(
            storage::decode(&bytes, &registry_with(removed), storage_step()),
            Err(StorageError::ContentMismatch(_))
        ));
    }

    #[test]
    fn storage_decode_resolves_stable_keys_when_pack_slots_shift() {
        let doc = document_with_element("element.bus");
        let bytes = storage::encode(&doc).expect("the document saves");
        let pack = crate::test_support::builtin_behavior_pack();
        let bus = pack
            .element_def
            .resolve("element.bus")
            .expect("bus exists")
            .clone();

        let mut extended = pack.clone();
        let mut elements = RegistryBuilder::new();
        elements.add("aaa.element", bus);
        for (id, definition) in pack.element_def.iter() {
            elements.add(pack.element_def.key_of(id).unwrap(), definition.clone());
        }
        extended.element_def = elements.finish().expect("unique element keys");
        extended.content_hash = extended.recompute_hash();
        let bus_slot = extended.element_def.find("element.bus").unwrap();

        let opened = storage::decode(&bytes, &registry_with(extended.clone()), storage_step())
            .expect("stable keys resolve against the modified pack");
        assert_eq!(opened.shared.world.behavior_pack(), &extended);
        let instance = opened.shared.world.data.elements.iter().next().unwrap().1;
        assert_eq!(instance.proto, bus_slot);
        assert_eq!(
            extended.element_def.key_of(instance.proto),
            Some("element.bus")
        );
    }

    #[test]
    fn storage_decode_matches_parameters_by_name_and_defaults_new_parameters() {
        let doc = document_with_element("element.breaker");
        let bytes = storage::encode(&doc).expect("the document saves");
        let pack = crate::test_support::builtin_behavior_pack();
        let extended = edit_element_pack(&pack, "element.breaker", |definition| {
            definition.params.push(ParamDef {
                name: Str::Dynamic("extra".into()),
                display_name: RegistryKey::<L10nKey>::from_lit("l10n.param.extra"),
                typ: Type::F64,
                default: Value::F64(3.0),
                min: None,
                max: None,
                unit: None,
            });
        });
        let opened = storage::decode(&bytes, &registry_with(extended), storage_step())
            .expect("added parameters are filled with their defaults");
        let instance = opened.shared.world.data.elements.iter().next().unwrap().1;
        assert_eq!(instance.params, vec![Value::Bool(true), Value::F64(3.0)]);

        let removed = edit_element_pack(&pack, "element.breaker", |definition| {
            definition.params.clear();
        });
        let renamed = edit_element_pack(&pack, "element.breaker", |definition| {
            definition.params[0].name = Str::Dynamic("other".into());
        });
        let retyped = edit_element_pack(&pack, "element.breaker", |definition| {
            definition.params[0].typ = Type::F64;
            definition.params[0].default = Value::F64(1.0);
        });
        for modified in [removed, renamed, retyped] {
            assert!(matches!(
                storage::decode(&bytes, &registry_with(modified), storage_step()),
                Err(StorageError::ContentMismatch(_))
            ));
        }
    }

    #[test]
    fn storage_decode_rejects_incompatible_instance_structure() {
        let doc = document_with_element("element.bus");
        let bytes = storage::encode(&doc).expect("the document saves");
        let pack = crate::test_support::builtin_behavior_pack();

        let waypoint_changed = edit_element_pack(&pack, "element.bus", |definition| {
            definition.waypoint_count = 1;
        });
        let port_changed = edit_element_pack(&pack, "element.bus", |definition| {
            let port = definition.ports[0].clone();
            definition.ports.push(port);
        });
        let layout_changed = edit_element_pack(&pack, "element.bus", |definition| {
            definition.ports[0].nets = std::collections::HashSet::from([InternalNet::new(1)]);
        });
        for modified in [waypoint_changed, port_changed, layout_changed] {
            assert!(matches!(
                storage::decode(&bytes, &registry_with(modified), storage_step()),
                Err(StorageError::ContentMismatch(_))
            ));
        }
    }

    #[test]
    fn storage_decode_classifies_pack_driven_and_plain_core_state_mismatches() {
        let mut doc = document_with_element("element.bus");
        let bus = element_proto(&doc, "element.bus");
        let placed = ServerDocumentPart::apply_requests(&mut doc, &[placed_element(bus, 5.0)]);
        assert!(placed.partial.is_none());
        let first = doc
            .extra
            .ids
            .identity_element(Id::new(0))
            .expect("first element identity");
        let second_element = doc
            .extra
            .ids
            .identity_element(Id::new(1))
            .expect("second element identity");
        let line_proto = line_proto(&doc, "line.overhead");
        let line = ServerDocumentPart::apply_requests(
            &mut doc,
            &[WorldUpdateRequest::NewLine {
                proto: line_proto,
                from_element: first,
                from_port: 0,
                to_element: second_element,
                to_port: 0,
                waypoints: Vec::new(),
                params: Vec::new(),
                name: None,
            }],
        );
        assert!(line.partial.is_none());
        let bytes = storage::encode(&doc).expect("the document saves");
        let pack = crate::test_support::builtin_behavior_pack();

        let changed = edit_line_pack(&pack, "line.overhead", |definition| {
            definition.characteristics.resistance = Function::new(
                FunctionType {
                    formal_args: vec![FormalArg {
                        typ: Type::F64,
                        source: ParamSource::Param(0),
                    }],
                    outputs: vec![Type::F64],
                },
                vec![Inst::PushF64(1.0)],
            );
        });
        // The save carries no content hash, so a pack change that leaves the
        // world data valid and only changes the rebuilt netlist surfaces as a
        // state mismatch, not as a content mismatch.
        let changed_result = storage::decode(&bytes, &registry_with(changed), storage_step());
        assert!(
            matches!(changed_result, Err(StorageError::StateMismatch)),
            "{changed_result:?}"
        );

        let second = document_with_element("element.generator");
        let mut core_first = Vec::new();
        doc.extra
            .circuit
            .save(&mut core_first)
            .expect("first core encodes");
        let mut core_second = Vec::new();
        second
            .extra
            .circuit
            .save(&mut core_second)
            .expect("second core encodes");
        let prefix = bytes.len() - core_first.len();
        let mut mixed = bytes[..prefix].to_vec();
        mixed.extend_from_slice(&core_second);
        assert!(matches!(
            storage::decode(&mixed, &registry_with(pack.clone()), storage_step()),
            Err(StorageError::StateMismatch)
        ));

        let original_config = Config::default();
        let mut config_bytes = Vec::new();
        original_config
            .encode(&mut BinaryEncoder::new(&mut config_bytes), &mut ())
            .expect("default config encodes");
        let invalid_config = Config {
            max_iter: 0,
            ..Config::default()
        };
        let mut invalid_bytes = Vec::new();
        invalid_config
            .encode(&mut BinaryEncoder::new(&mut invalid_bytes), &mut ())
            .expect("invalid config encodes");
        let mut bad_config = bytes[..prefix].to_vec();
        bad_config.extend_from_slice(&invalid_bytes);
        bad_config.extend_from_slice(&core_first[config_bytes.len()..]);
        assert!(matches!(
            storage::decode(&bad_config, &registry_with(pack), storage_step()),
            Err(StorageError::InvalidConfig)
        ));
    }
}
