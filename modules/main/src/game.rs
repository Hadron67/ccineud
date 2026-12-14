//! Main-side composition root and the single tick.
//!
//! [`Game`] owns every main-side member: the loop clock and target rate
//! ([`TickRateManager`]), the loaded [`ContentPack`] list, the authoritative
//! [`ServerWorkspace`], the [`ConnectionManager`] and the [`FileIoManager`]
//! shared by the members. The host drives it by calling [`Game::main_loop`] once
//! per loop iteration with the host and file-system events of that iteration.
//!
//! ## Tick model
//!
//! A loop iteration is not a tick. [`Game::main_loop`] buffers every event it
//! receives and advances a tick only when the batch carries a
//! [`HostEvent::Clock`] whose host time makes the next tick due at the target
//! rate ([`TickRateManager::due`]). The tick consumes everything buffered so far
//! in arrival order and the buffer is cleared; an iteration without such a clock
//! notification, or one that arrives before the next tick is due, changes
//! nothing. The loop therefore runs at the target tps no matter how often the
//! host notifies it.
//!
//! [`Game::tick`] calls the `tick` of each member in this fixed order:
//!
//! ```text
//! clock → workspace → connections
//! ```
//!
//! and then publishes the file requests the members queued during the tick with
//! [`FileIoManager::publish`]. The manager is not a member: it has no tick and
//! only allocates request ids and stages the requests for the platform. Within a
//! tick the workspace handles disconnects before it handles file completions;
//! the connection layer only reads host events, while the workspace consumes the
//! file-system events and publishes its file requests through
//! [`FsApi`](ccineud_common::fs::FsApi).
//!
//! There is no event matching, no business logic and no loop in `Game::tick`.
//! Each member has exactly one `tick`; no member `tick` calls another member's
//! `tick`. Cross-member changes go through public interfaces (`send`, the intent
//! lists, the file request queue) and still happen inside some member tick.
//!
//! Two delays follow from this model. The order fixes a single, documented
//! one-tick delay: members that run later read the state published by earlier
//! members in the same tick, while the earliest members read the previous tick's
//! published state. Buffering adds the wait for the next due tick: a message is
//! decoded by the connection layer in the tick that consumes it, so its intent
//! reaches the workspace one tick later.
//!
//! ## Content lifecycle
//!
//! [`Game`] loads a complete [`ContentPack`] list once and keeps it. Every
//! document created from a pack owns a clone of that pack's behavior pack and
//! never consults the provider again. [`Game::reload_content`] replaces the list
//! only when the whole load succeeds and broadcasts the new catalog; opened
//! documents keep their behavior packs. Resource packs are client-owned and
//! global; the server never loads, stores or sends them.
//!
//! ## Failure policy
//!
//! Nothing in this module may panic on user input. Malformed protocol messages
//! close the offending session with `Fatal`; illegal edits produce diagnostics; a
//! corrupted save is rejected without touching the workspace; a failed storage
//! read becomes a diagnostic and a retry decision. The loop never blocks and
//! never busy-waits on the host.

use ccineud_common::fs::{FsApi, FsEvent};
use ccineud_common::proto::buffer::PacketLimits;
use ccineud_common::proto::s2c::ServerToClient;

use crate::clock::TickRateManager;
use crate::connection::ConnectionManager;
use crate::content::{catalog, validate_packs, ContentLoadError, ContentPack, ContentProvider};
use crate::document::ServerWorkspace;
use crate::host::{FileIoManager, Host, HostEvent};
use crate::settings::Settings;

pub use crate::clock::TickInfo;

/// Main-side composition root.
///
/// The authoritative workspace is [`Workspace`](ccineud_common::world::Workspace)
/// with
/// [`ServerDocumentPart`](crate::document::ServerDocumentPart) as the
/// per-document extra data. The session table is keyed by the host's connection
/// id; every broadcast iterates sessions in ascending connection order.
pub struct Game<R> {
    /// Loop clock and target logic rate; every member reads the same tick
    /// snapshot from it.
    clock: TickRateManager,
    /// Source of the content pack list, kept for reloads.
    reg_provider: R,
    /// Loaded content packs.
    packs: Vec<ContentPack>,
    /// Game-level settings; `settings.config` is the initial configuration of a
    /// new document. Opened documents take their configuration from the save.
    settings: Settings,
    /// Authoritative workspace mirrored to render.
    workspace: ServerWorkspace,
    /// Connection table and per-client state.
    connections: ConnectionManager,
    /// Session size limits inherited by newly created sessions.
    limits: PacketLimits,
    /// File request ids and the requests queued by the members of one tick.
    file_io: FileIoManager,
    /// Host events received since the last logic tick, in arrival order. The
    /// tick consumes and clears them.
    pending: Vec<HostEvent>,
    /// File-system events received since the last logic tick, in arrival order.
    /// They never trigger a tick on their own and are consumed with the next
    /// due tick.
    pending_fs: Vec<FsEvent>,
}

impl<R: ContentProvider> Game<R> {
    /// Builds the game and loads the content packs.
    ///
    /// Loading and validating the pack list can fail; there is no partially
    /// loaded game. The workspace starts empty, the session table has no
    /// connections and the loop clock is unset until the first clock event.
    pub fn new(mut source: R, settings: Settings) -> Result<Self, ContentLoadError> {
        let packs = source.load().map_err(ContentLoadError::Build)?;
        validate_packs(&packs)?;
        Ok(Game {
            clock: TickRateManager::default(),
            reg_provider: source,
            packs,
            settings,
            workspace: ServerWorkspace::new(),
            connections: ConnectionManager::new(),
            limits: PacketLimits::default(),
            file_io: FileIoManager::new(),
            pending: Vec::new(),
            pending_fs: Vec::new(),
        })
    }

    /// Replaces the size limits used by sessions created from now on.
    ///
    /// `0` means unlimited; the platform layer sets values that fit its memory
    /// budget. Existing sessions keep the limits they were created with.
    pub fn set_limits(&mut self, limits: PacketLimits) {
        self.limits = limits;
        self.connections.set_limits(limits);
    }

    /// Reloads the content pack list from the provider.
    ///
    /// Existing documents keep the behavior packs they were created with; the
    /// new list is used by later document creation and is announced to every
    /// ready session. The client reloads its resource pack independently.
    pub fn reload_content(&mut self) -> Result<(), ContentLoadError> {
        let packs = self.reg_provider.load().map_err(ContentLoadError::Build)?;
        validate_packs(&packs)?;
        let content = catalog(&packs);
        self.packs = packs;
        for (_, session) in self.connections.iter_mut() {
            if session.is_ready() {
                session.send_or_close(ServerToClient::ContentCatalog {
                    packs: content.packs.clone(),
                });
            }
        }
        Ok(())
    }

    /// Changes the target logic rate of the loop clock.
    pub fn set_target_tps(&mut self, target_tps: f32) -> Result<(), crate::clock::TickRateError> {
        self.clock.set_target_tps(target_tps)
    }

    /// The loaded content packs.
    pub fn packs(&self) -> &[ContentPack] {
        &self.packs
    }

    /// This is the main entry point of the game; the host calls it in its event
    /// loop with the events of one iteration.
    ///
    /// The host events and file-system events are buffered in their respective
    /// queues. When the host batch contains a clock notification that schedules
    /// the next logic tick at the target rate, everything buffered so far is
    /// passed to [`Game::tick`] in arrival order and both buffers are cleared;
    /// otherwise the call only records the events. A file-system event never
    /// triggers a tick by itself. A message therefore waits for the tick that
    /// consumes it: the connection layer publishes its intent in that tick and
    /// the workspace applies it in the next one.
    ///
    /// The method must return promptly: every host request is queued, never
    /// awaited, and work that does not fit the tick budget is carried into the
    /// next tick.
    pub fn main_loop<H: Host + FsApi>(
        &mut self,
        host: &mut H,
        events: Vec<HostEvent>,
        fs_events: Vec<FsEvent>,
    ) {
        let now_millis = events.iter().rev().find_map(|event| match event {
            HostEvent::Clock { now_millis } => Some(*now_millis),
            _ => None,
        });
        self.pending.extend(events);
        self.pending_fs.extend(fs_events);
        let Some(now_millis) = now_millis else {
            return;
        };
        if !self.clock.due(now_millis) {
            return;
        }
        let batch = std::mem::take(&mut self.pending);
        let fs_batch = std::mem::take(&mut self.pending_fs);
        self.tick(host, &batch, &fs_batch);
    }

    /// Advances one tick by calling every member `tick` exactly once and then
    /// publishing the file requests they queued.
    ///
    /// Called by [`Game::main_loop`] with the events buffered up to the tick it
    /// scheduled; the batch always contains the clock notification that made the
    /// tick due.
    pub fn tick<H: Host + FsApi>(
        &mut self,
        host: &mut H,
        events: &[HostEvent],
        fs_events: &[FsEvent],
    ) {
        self.clock.tick(events);
        self.workspace.tick(
            events,
            fs_events,
            &self.clock,
            &mut self.connections,
            &mut self.file_io,
            &self.packs,
            &self.settings,
        );
        self.connections
            .tick(events, &self.workspace, &self.packs, host);
        self.file_io.publish(host);
    }

    /// Closes every session and lets the host release their resources.
    ///
    /// Every session is marked closed and the outboxes are flushed once without
    /// processing events; file requests queued but not published yet are dropped
    /// together with the buffered host events. Called by the platform layer
    /// before it drops the game; `Drop` cannot call back into the host.
    pub fn shutdown<H: Host>(&mut self, host: &mut H) {
        self.pending.clear();
        self.pending_fs.clear();
        self.connections.shutdown(host);
    }
}
