//! Test harness of the `ccineud-main` integration suites.
//!
//! The harness drives the documented entry point [`Game::main_loop`] one loop
//! iteration at a time and observes the game only through the two seams the
//! crate is built around: the [`Host`](ccineud_main::host::Host) (outbound frames,
//! file requests, closed connections) and the protocol messages of
//! `ccineud-common`. It never reaches into the workspace, so an assertion here is
//! also a statement about what the render side can see.
//!
//! Time is scripted, never read: a loop iteration gets exactly the events a test
//! hands it, and [`Harness::clock_tick`] advances a fake clock by a fixed step.
//! A loop iteration is not a tick: only an iteration carrying a clock
//! notification can advance the game, at the target rate. The event helpers
//! therefore script their events together with the next clock notification,
//! while [`Harness::tick`] and [`Harness::idle_tick`] remain the way to drive an
//! iteration without one. The same script therefore produces the same bytes (see
//! the smoke suite).
//!
//! The architecture, the tick-delay model and the case inventory are documented
//! in `doc/integration-test.md`; the suites themselves declare their cases and
//! leave the bodies to the product implementation.

#![allow(dead_code)]

mod host;

pub use host::FakeHost;

use std::collections::BTreeMap;

use ccineud_common::fs::FsEvent;
use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
use ccineud_common::proto::buffer::PacketLimits;
use ccineud_common::proto::c2s::{ClientToServer, SimCommand, WorkspaceCommand};
use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
use ccineud_common::proto::s2c::{
    CommandResult, DocumentDelta, Frame, SaveOutcome, ServerToClient,
};
use ccineud_common::proto::{ContentPackInfo, CreatedObject, RequestId, PROTOCOL_VERSION};
use ccineud_common::registry::element::ElementDef;
use ccineud_common::registry::line::LineDef;
use ccineud_common::world::terrain::Terrain;
use ccineud_common::world::{DocId, SimState};
use ccineud_main::content::{ContentPack, PackProvider};
use ccineud_main::game::Game;
use ccineud_main::host::{ConnectionId, HostEvent};
use ccineud_main::settings::Settings;
use ccineud_resources::registry::RegistryId;
use ccineud_util::io::{Decode, Encode};
use ccineud_util::math::Vec2;
use ccineud_util::packet::{write_packet, Splitter};

/// Archive bytes of the built-in behavior pack source directory.
pub fn builtin_behavior_zip() -> Box<[u8]> {
    use std::fs;
    use std::path::{Path, PathBuf};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/behavior");
    fn collect(root: &Path, current: &Path, entries: &mut Vec<(String, Vec<u8>)>) {
        let mut children: Vec<PathBuf> = fs::read_dir(root.join(current))
            .expect("content directory is readable")
            .map(|entry| entry.expect("directory entry is readable").path())
            .collect();
        children.sort();
        for path in children {
            let relative = path
                .strip_prefix(root)
                .expect("entry lies under the root")
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                collect(root, Path::new(&relative), entries);
            } else {
                entries.push((relative, fs::read(&path).expect("content file is readable")));
            }
        }
    }
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    collect(&root, Path::new(""), &mut entries);
    let borrowed: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    ccineud_resources::zip::write_stored(&borrowed)
        .expect("test archive is valid")
        .into_boxed_slice()
}

/// Stable name of the built-in behavior pack.
pub const PACK: &str = "builtin";

/// Stable key of the built-in flat map preset.
pub const PRESET_FLAT: &str = "preset.flat";

/// Stable keys of the built-in element definitions.
pub const ELEMENT_BUS: &str = "element.bus";
pub const ELEMENT_BREAKER: &str = "element.breaker";
pub const ELEMENT_LOAD: &str = "element.load";
pub const ELEMENT_GENERATOR: &str = "element.generator";

/// Stable key of the built-in line definition.
pub const LINE_OVERHEAD: &str = "line.overhead";

/// Wall-clock step of [`Harness::clock_tick`], equal to the tick period of the
/// default target rate: `1000 / 10 = 100` ms.
///
/// Simulation time does not come from this value: a running document advances
/// `SimState::steps_per_tick` nominal steps per logic tick. The clock delta only
/// feeds `TickInfo`.
pub const CLOCK_STEP_MS: u64 = 100;

/// Handle of one scripted client session.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Client {
    /// Connection the session is keyed by.
    pub connection: ConnectionId,
}

/// One test server: the game, the fake platform and the scripted sessions.
///
/// [`Game`] owns its provider internally and the harness owns the game.
pub struct Harness {
    game: Game<PackProvider>,
    host: FakeHost,
    clock_millis: u64,
    next_connection: u32,
    next_request: u64,
    receivers: BTreeMap<ConnectionId, Splitter>,
    inbox: BTreeMap<ConnectionId, Vec<ServerToClient>>,
}

impl Harness {
    /// Builds a game from the built-in content and the default settings.
    ///
    /// Panics when the built-in pack does not load or validate; a content
    /// failure is a broken build, not a test condition. All other cases in this
    /// framework expect the built-in pack to be valid.
    pub fn new() -> Harness {
        Harness::with_settings(Settings::default())
    }

    /// Builds a game from the built-in content and the given game-level
    /// settings.
    pub fn with_settings(settings: Settings) -> Harness {
        let game = Game::new(PackProvider::single(builtin_behavior_zip()), settings)
            .expect("the built-in content pack loads");
        Harness {
            game,
            host: FakeHost::new(),
            clock_millis: 0,
            next_connection: 0,
            next_request: 0,
            receivers: BTreeMap::new(),
            inbox: BTreeMap::new(),
        }
    }

    /// Read-only view of the game, for the checks that observe its static
    /// configuration (`packs`, limits) rather than its world.
    pub fn game(&self) -> &Game<PackProvider> {
        &self.game
    }

    /// The fake platform.
    pub fn host(&self) -> &FakeHost {
        &self.host
    }

    /// The fake platform, for scripting files and failures before the next
    /// iteration.
    pub fn host_mut(&mut self) -> &mut FakeHost {
        &mut self.host
    }

    /// Replaces the session size limits used by sessions created from now on.
    pub fn set_limits(&mut self, limits: PacketLimits) {
        self.game.set_limits(limits);
    }

    /// Runs exactly one loop iteration with exactly these events, then decodes
    /// everything the iteration sent.
    ///
    /// This is the only primitive the rest of the harness is built on: every
    /// other helper produces one event batch and calls it. An iteration only
    /// advances a logic tick when the batch carries a clock notification that is
    /// due at the target rate; the events of a batch without one are buffered by
    /// the game until the next tick. Events inside one batch are consumed by the
    /// members in the fixed tick order.
    pub fn tick(&mut self, events: Vec<HostEvent>) {
        self.tick_with(events, Vec::new());
    }

    /// Runs one loop iteration with host and file-system events.
    fn tick_with(&mut self, events: Vec<HostEvent>, fs_events: Vec<FsEvent>) {
        self.game.main_loop(&mut self.host, events, fs_events);
        self.collect();
    }

    /// Runs one loop iteration with `events` plus the next clock notification.
    ///
    /// The production host notifies the clock on the iterations that wake it, so
    /// an event batch that must be observed by a logic tick carries one. Without
    /// a notification the game only buffers the events.
    fn tick_with_clock(&mut self, events: Vec<HostEvent>) {
        self.tick_with_clock_fs(events, Vec::new());
    }

    /// Runs one loop iteration with host events, file-system events and the next
    /// clock notification.
    fn tick_with_clock_fs(&mut self, mut events: Vec<HostEvent>, fs_events: Vec<FsEvent>) {
        self.clock_millis += CLOCK_STEP_MS;
        events.push(HostEvent::Clock {
            now_millis: self.clock_millis,
        });
        self.tick_with(events, fs_events);
    }

    /// One iteration without any host event.
    ///
    /// No clock notification is delivered, so the iteration advances no tick.
    pub fn idle_tick(&mut self) {
        self.tick(Vec::new());
    }

    /// One iteration whose only event is the next clock notification.
    pub fn clock_tick(&mut self) {
        self.tick_with_clock(Vec::new());
    }

    /// One iteration whose only event is a clock notification `millis` after the
    /// previous one, so a test can script a notification inside the tick period.
    pub fn clock_tick_after(&mut self, millis: u64) {
        self.clock_millis += millis;
        self.tick(vec![HostEvent::Clock {
            now_millis: self.clock_millis,
        }]);
    }

    /// `count` iterations, each with one clock event.
    pub fn run_ticks(&mut self, count: usize) {
        for _ in 0..count {
            self.clock_tick();
        }
    }

    /// Opens a connection and creates its session; the session awaits `Hello`.
    pub fn connect(&mut self) -> Client {
        let connection = ConnectionId(self.next_connection);
        self.next_connection += 1;
        self.tick_with_clock(vec![HostEvent::Connected { connection }]);
        Client { connection }
    }

    /// Connects and completes the handshake.
    ///
    /// Asserts that the handshake is accepted and announced, so a suite that
    /// needs a ready session does not repeat the check.
    pub fn connect_ready(&mut self) -> Client {
        let client = self.connect();
        self.hello(client);
        let inbox = self.take(client);
        assert!(inbox.welcome(), "the handshake is answered with `Welcome`");
        assert!(
            inbox.catalog().is_some(),
            "the handshake announces the content catalog"
        );
        assert!(
            inbox.fatal().is_none(),
            "the handshake is accepted, not rejected"
        );
        client
    }

    /// Reports a closed connection to the game.
    ///
    /// The session is reclaimed by the same iteration.
    pub fn disconnect(&mut self, client: Client) {
        self.tick_with_clock(vec![HostEvent::Disconnected {
            connection: client.connection,
        }]);
    }

    /// Completes every file request main queued since the last call.
    ///
    /// Reads are answered from [`FakeHost::files`] and writes from
    /// [`FakeHost::fail_writes`]; the completions form the event batch of an
    /// iteration that also carries a clock notification, so the member that
    /// queued a request handles it in the tick of that iteration.
    pub fn complete_files(&mut self) {
        let (events, fs_events) = self.host.complete_pending();
        self.tick_with_clock_fs(events, fs_events);
    }

    /// Takes the messages one client received since the last call.
    ///
    /// The outbound byte stream of a connection is split with the wire framing
    /// rule (a little-endian `u32` length followed by the payload) and decoded
    /// back into [`ServerToClient`] values, so the suite asserts on the same
    /// values render would apply.
    pub fn take(&mut self, client: Client) -> Inbox {
        Inbox(self.inbox.remove(&client.connection).unwrap_or_default())
    }

    /// Allocates the next client request id.
    ///
    /// The client owns the id space; main echoes the value in the single reply.
    pub fn request_id(&mut self) -> RequestId {
        let request = RequestId::new(self.next_request);
        self.next_request += 1;
        request
    }

    /// Delivers one encoded client message in an iteration carrying the next
    /// clock notification, so the tick of that iteration decodes it.
    pub fn deliver(&mut self, client: Client, message: ClientToServer) {
        let mut payload = Vec::new();
        message
            .encode(&mut payload)
            .expect("a client message encodes into its payload");
        let mut frame = Vec::new();
        write_packet(&mut frame, &payload).expect("the payload gets its length prefix");
        self.tick_with_clock(vec![HostEvent::Message {
            connection: client.connection,
            frame: frame.into_boxed_slice(),
        }]);
    }

    /// Sends the startup handshake with the version this build speaks.
    pub fn hello(&mut self, client: Client) {
        self.deliver(
            client,
            ClientToServer::Hello {
                protocol_version: PROTOCOL_VERSION,
            },
        );
    }

    /// Sends a liveness check.
    pub fn ping(&mut self, client: Client, nonce: u32) {
        self.deliver(client, ClientToServer::Ping { nonce });
    }

    /// Creates a document and returns its identity.
    ///
    /// A workspace command is applied one tick after the tick that decodes it
    /// (the connection layer publishes intents, the workspace consumes them on
    /// its next tick), so this helper delivers the command and then runs the
    /// clock iteration that applies it before reading the reply. The rest of
    /// that iteration's messages (`NewDocument`, the replay stream, the first
    /// frame of the document) are discarded; a suite that asserts on them issues
    /// the command itself.
    pub fn new_document(&mut self, client: Client, pack: &str, preset: Option<&str>) -> DocId {
        let request = self.command(
            client,
            WorkspaceCommand::NewDocument {
                name: None,
                pack: pack.into(),
                preset: preset.map(Box::from),
            },
        );
        self.clock_tick();
        let inbox = self.take(client);
        let applied = inbox
            .applied(request)
            .expect("`NewDocument` is applied to a valid pack and preset");
        applied
            .doc
            .expect("`NewDocument` reports the created document")
    }

    /// Submits one ordered group of edit requests.
    ///
    /// The returned id is echoed by exactly one `CommandResult`; the reply and
    /// the authoritative update stream arrive one iteration after the delivery
    /// of the command.
    pub fn edit(
        &mut self,
        client: Client,
        doc: DocId,
        requests: Vec<WorldUpdateRequest>,
    ) -> RequestId {
        self.command(
            client,
            WorkspaceCommand::DocumentRequest {
                doc,
                request: requests,
            },
        )
    }

    /// Sends one simulation command.
    pub fn simulate(&mut self, client: Client, doc: DocId, command: SimCommand) -> RequestId {
        self.command(client, WorkspaceCommand::Simulation { doc, command })
    }

    /// Asks for one frame even while the document is paused.
    pub fn request_frame(&mut self, client: Client, doc: DocId) -> RequestId {
        self.command(client, WorkspaceCommand::RequestFrame { doc })
    }

    /// Closes a document.
    pub fn close_document(&mut self, client: Client, doc: DocId) -> RequestId {
        self.command(client, WorkspaceCommand::CloseDocument { doc })
    }

    /// Saves a document to `path`, or in place when `path` is `None`.
    pub fn save(&mut self, client: Client, doc: DocId, path: Option<&str>) -> RequestId {
        let request = self.request_id();
        self.deliver(
            client,
            ClientToServer::Save {
                request,
                doc,
                path: path.map(Box::from),
            },
        );
        request
    }

    /// Opens a saved document.
    pub fn open(&mut self, client: Client, path: &str) -> RequestId {
        let request = self.request_id();
        self.deliver(
            client,
            ClientToServer::OpenDocument {
                request,
                path: path.into(),
            },
        );
        request
    }

    /// Requests the save list of the application storage.
    pub fn list_saves(&mut self, client: Client) -> RequestId {
        let request = self.request_id();
        self.deliver(client, ClientToServer::ListSaves { request });
        request
    }

    /// Closes every session through `Game::shutdown`.
    pub fn shutdown(&mut self) {
        self.game.shutdown(&mut self.host);
        self.collect();
    }

    /// Definition handle of one built-in element key.
    ///
    /// Panics on an unknown key: the key is part of the test, so a typo must not
    /// turn into a skipped assertion.
    pub fn element(&self, key: &str) -> RegistryId<ElementDef> {
        self.pack()
            .behavior
            .element_def
            .find(key)
            .unwrap_or_else(|| panic!("the built-in pack defines `{key}`"))
    }

    /// Definition handle of one built-in line key.
    pub fn line(&self, key: &str) -> RegistryId<LineDef> {
        self.pack()
            .behavior
            .line_def
            .find(key)
            .unwrap_or_else(|| panic!("the built-in pack defines `{key}`"))
    }

    /// A deterministic world placement and schematic placement for the element
    /// with the given creation index.
    ///
    /// Elements are placed on a line 8 m apart so that line lengths and the map
    /// view are predictable; the single-line placement mirrors it.
    pub fn placement(&self, index: u32) -> (Transform, SchematicPlacement) {
        let offset = 8.0 * index as f32;
        (
            Transform::at(Vec3::new(offset, 0.0, 0.0)),
            SchematicPlacement {
                pos: Vec2::new(offset, 0.0),
                yaw: 0.0,
            },
        )
    }

    fn pack(&self) -> &ContentPack {
        self.game
            .packs()
            .iter()
            .find(|pack| pack.name.as_ref() == PACK)
            .expect("the built-in pack is loaded")
    }

    fn command(&mut self, client: Client, command: WorkspaceCommand) -> RequestId {
        let request = self.request_id();
        self.deliver(client, ClientToServer::Command { request, command });
        request
    }

    fn collect(&mut self) {
        let sent = self.host.take_all_sent();
        for (connection, bytes) in sent {
            let splitter = self
                .receivers
                .entry(connection)
                .or_insert_with(Splitter::new);
            let mut packets: Vec<Vec<u8>> = Vec::new();
            splitter
                .on_data(&bytes, |packet| packets.push(packet.to_vec()))
                .expect("the server splits its own frames");
            let inbox = self.inbox.entry(connection).or_default();
            for packet in packets {
                let mut source: &[u8] = &packet;
                inbox.push(
                    ServerToClient::decode(&mut source)
                        .expect("every server frame decodes into a message"),
                );
            }
        }
    }
}

/// Messages one client received since the last [`Harness::take`].
///
/// [`ServerToClient`] has no value equality (it carries a behavior pack and
/// floats), so the inbox exposes borrowed views and per-variant queries instead
/// of comparing whole messages.
pub struct Inbox(Vec<ServerToClient>);

/// Outcome of one accepted command, seen from the reply.
#[derive(Copy, Clone, Debug)]
pub struct Applied<'a> {
    /// Document the command addressed or created.
    pub doc: Option<DocId>,
    /// Objects the command created, with the request index they belong to.
    pub created: &'a [CreatedObject],
}

/// Outcome of one edit group that applied a prefix and then failed.
#[derive(Copy, Clone, Debug)]
pub struct PartiallyApplied<'a> {
    /// Document the command addressed.
    pub doc: Option<DocId>,
    /// Objects the applied prefix created.
    pub created: &'a [CreatedObject],
    /// Index of the request that stopped the group.
    pub failed_request: u32,
    /// Stable main-side error code.
    pub code: u16,
    /// English fallback message.
    pub message: &'a str,
}

/// Outcome of one rejected command.
#[derive(Copy, Clone, Debug)]
pub struct Rejected<'a> {
    /// Document the command addressed, when it had one.
    pub doc: Option<DocId>,
    /// Stable main-side error code.
    pub code: u16,
    /// English fallback message.
    pub message: &'a str,
}

/// Outcome of one failed asynchronous open.
#[derive(Copy, Clone, Debug)]
pub struct OpenFailure<'a> {
    /// Path that was opened.
    pub path: &'a str,
    /// Stable main-side error code.
    pub code: u16,
    /// English fallback message.
    pub message: &'a str,
}

/// The introduction of one document, seen from `NewDocument`.
#[derive(Copy, Clone, Debug)]
pub struct NewDocumentView<'a> {
    /// Document identity, allocated by main.
    pub doc: DocId,
    /// Complete finite terrain at the time of the message.
    pub terrain: &'a Terrain,
    /// Mirrored simulation run state at the time of the message.
    pub sim: &'a SimState,
    /// Displayed title.
    pub title: &'a str,
    /// File path, if the document has one.
    pub path: Option<&'a str>,
    /// Whether there are unsaved edits.
    pub dirty: bool,
}

/// One tab metadata change, seen from `DocumentDelta::Meta`.
#[derive(Copy, Clone, Debug)]
pub struct MetaView<'a> {
    /// Displayed title.
    pub title: &'a str,
    /// File path, if the document has one.
    pub path: Option<&'a str>,
    /// Whether there are unsaved edits.
    pub dirty: bool,
}

impl Inbox {
    /// Number of messages received.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether no message was received.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the handshake answer was received.
    pub fn welcome(&self) -> bool {
        self.0
            .iter()
            .any(|message| matches!(message, ServerToClient::Welcome))
    }

    /// The announced content catalog.
    pub fn catalog(&self) -> Option<&[ContentPackInfo]> {
        self.0.iter().find_map(|message| match message {
            ServerToClient::ContentCatalog { packs } => Some(packs.as_slice()),
            _ => None,
        })
    }

    /// The nonce of the received `Pong`.
    pub fn pong(&self) -> Option<u32> {
        self.0.iter().find_map(|message| match message {
            ServerToClient::Pong { nonce } => Some(*nonce),
            _ => None,
        })
    }

    /// The session-level failure and its stable code.
    pub fn fatal(&self) -> Option<(u16, &str)> {
        self.0.iter().find_map(|message| match message {
            ServerToClient::Fatal { code, message } => Some((*code, message.as_ref())),
            _ => None,
        })
    }

    /// The `Applied` reply to `request`, if it was received.
    pub fn applied(&self, request: RequestId) -> Option<Applied<'_>> {
        match self.result(request)? {
            CommandResult::Applied { doc, created } => Some(Applied {
                doc: *doc,
                created: created.as_slice(),
            }),
            _ => None,
        }
    }

    /// The `PartiallyApplied` reply to `request`, if it was received.
    pub fn partially_applied(&self, request: RequestId) -> Option<PartiallyApplied<'_>> {
        match self.result(request)? {
            CommandResult::PartiallyApplied {
                doc,
                created,
                failed_request,
                code,
                message,
            } => Some(PartiallyApplied {
                doc: *doc,
                created: created.as_slice(),
                failed_request: *failed_request,
                code: *code,
                message: message.as_ref(),
            }),
            _ => None,
        }
    }

    /// The `Rejected` reply to `request`, if it was received.
    pub fn rejected(&self, request: RequestId) -> Option<Rejected<'_>> {
        match self.result(request)? {
            CommandResult::Rejected { doc, code, message } => Some(Rejected {
                doc: *doc,
                code: *code,
                message: message.as_ref(),
            }),
            _ => None,
        }
    }

    /// The `Saved` reply to `request`, if it was received.
    pub fn saved(&self, request: RequestId) -> Option<&SaveOutcome> {
        self.0.iter().find_map(|message| match message {
            ServerToClient::Saved {
                request: answered,
                outcome,
                ..
            } if *answered == request => Some(outcome),
            _ => None,
        })
    }

    /// The `SaveList` reply to `request`, if it was received: the protocol
    /// paths and the failure reason.
    pub fn save_list(&self, request: RequestId) -> Option<(&[String], Option<&str>)> {
        self.0.iter().find_map(|message| match message {
            ServerToClient::SaveList {
                request: answered,
                paths,
                error,
            } if *answered == request => Some((paths.as_slice(), error.as_deref())),
            _ => None,
        })
    }

    /// The `OpenFailed` reply to `request`, if it was received.
    pub fn open_failed(&self, request: RequestId) -> Option<OpenFailure<'_>> {
        self.0.iter().find_map(|message| match message {
            ServerToClient::OpenFailed {
                request: answered,
                path,
                code,
                message,
            } if *answered == request => Some(OpenFailure {
                path: path.as_ref(),
                code: *code,
                message: message.as_ref(),
            }),
            _ => None,
        })
    }

    /// The introduction of `doc`, if this batch introduced it.
    pub fn new_document(&self, doc: DocId) -> Option<NewDocumentView<'_>> {
        self.0.iter().find_map(|message| match message {
            ServerToClient::NewDocument {
                doc: introduced,
                terrain,
                sim,
                title,
                path,
                dirty,
                ..
            } if *introduced == doc => Some(NewDocumentView {
                doc,
                terrain,
                sim,
                title: title.as_str(),
                path: path.as_ref().map(|value| value.as_str()),
                dirty: *dirty,
            }),
            _ => None,
        })
    }

    /// Whether this batch announced the close of `doc`.
    pub fn closed(&self, doc: DocId) -> bool {
        self.0.iter().any(|message| {
            matches!(
                message,
                ServerToClient::CloseDocument { doc: closed } if *closed == doc
            )
        })
    }

    /// Every document-level change of `doc`, in arrival order.
    pub fn deltas(&self, doc: DocId) -> impl Iterator<Item = &DocumentDelta> + '_ {
        self.0.iter().filter_map(move |message| match message {
            ServerToClient::DocumentUpdate {
                doc: target,
                update,
            } if *target == doc => Some(update),
            _ => None,
        })
    }

    /// Every authoritative world update of `doc`, in arrival order.
    pub fn world_updates(&self, doc: DocId) -> impl Iterator<Item = &WorldUpdate> + '_ {
        self.deltas(doc).filter_map(|delta| match delta {
            DocumentDelta::World(update) => Some(update),
            _ => None,
        })
    }

    /// Every tab metadata change of `doc`.
    pub fn metas(&self, doc: DocId) -> impl Iterator<Item = MetaView<'_>> + '_ {
        self.deltas(doc).filter_map(|delta| match delta {
            DocumentDelta::Meta { title, path, dirty } => Some(MetaView {
                title: title.as_str(),
                path: path.as_ref().map(|value| value.as_str()),
                dirty: *dirty,
            }),
            _ => None,
        })
    }

    /// Every simulation-state change of `doc`.
    pub fn sims(&self, doc: DocId) -> impl Iterator<Item = &SimState> + '_ {
        self.deltas(doc).filter_map(|delta| match delta {
            DocumentDelta::Sim(sim) => Some(sim),
            _ => None,
        })
    }

    /// Every frame of `doc`, in arrival order.
    pub fn frames(&self, doc: DocId) -> impl Iterator<Item = &Frame> + '_ {
        self.0.iter().filter_map(move |message| match message {
            ServerToClient::Frame { doc: target, frame } if *target == doc => Some(frame.as_ref()),
            _ => None,
        })
    }

    fn result(&self, request: RequestId) -> Option<&CommandResult> {
        self.0.iter().find_map(|message| match message {
            ServerToClient::CommandResult {
                request: answered,
                result,
            } if *answered == request => Some(result),
            _ => None,
        })
    }
}
