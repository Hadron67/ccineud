//! Bidirectional workspace synchronisation.
//!
//! The sync subsystem owns the authoritative change queue that is broadcast to
//! every ready session after a tick, and the set of sessions that asked for a
//! whole-workspace resend.
//!
//! ## Two directions, one type
//!
//! [`WorkspaceDeltaUpdate`] travels in both directions. From main to a session a
//! value is authoritative: the session applies it in order to its replica. From a
//! session to main a value is a proposal: the edit phase validates it, and only
//! the accepted, possibly normalized value is queued here. The two directions
//! therefore share the wire type and its tags, but not its authority.
//!
//! ## Handshake and resend
//!
//! A session receives the whole workspace exactly once, right after `Welcome`.
//! Afterwards it only receives batches of deltas. A session that asks for a
//! resend gets another whole workspace instead of a repair: a lost delta can make
//! a slot handle address another object, and guessing which one is impossible.
//! The resend is sent to that session only; other sessions keep receiving the
//! normal stream.
//!
//! ## Ordering and batching
//!
//! Every change enters the queue in the order it was accepted. At flush time the
//! queue is split into bounded batches, and each batch is enqueued to every ready
//! session in the same order. A session that requested a resend receives the
//! whole workspace *instead of* the pending deltas, because the snapshot already
//! contains them; subsequent deltas follow normally. No cross-session merging or
//! reordering is ever done.
//!
//! Diagnostics and simulation frames are not workspace deltas: the game loop
//! enqueues them through the server directly, after the sync flush, so that the
//! ordering rule "document insertion before anything referencing it" holds.

use std::collections::BTreeSet;

use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::world::sync::WorkspaceDeltaUpdate;

use crate::connection::{ClientId, OutboxError, ConnectionManager};
use crate::world::ServerWorkspace;

/// Maximum number of updates packed into one `WorkspaceUpdate` message.
///
/// The cap bounds the size of one frame; a large edit batch is split instead of
/// producing an unbounded message. The relative order is preserved across the
/// split.
pub const UPDATES_PER_MESSAGE: usize = 64;

/// Workspace broadcast subsystem of the main loop.
///
/// The queue is drained once per tick by [`SyncSystem::flush`]. It is kept tiny
/// on purpose: it exists to remove the per-session loops from the edit phase, not
/// as a durable log. A change is broadcast from the queue exactly once.
#[derive(Debug, Default)]
pub struct SyncSystem {
    /// Accepted changes waiting for the sync phase.
    pending: Vec<WorkspaceDeltaUpdate>,
    /// Sessions that asked for a whole-workspace resend.
    resend: BTreeSet<ClientId>,
}

impl SyncSystem {
    /// Builds an empty sync subsystem.
    pub fn new() -> SyncSystem {
        SyncSystem::default()
    }

    /// Records one authoritative change for the next flush.
    ///
    /// The change must already have been applied to the authoritative workspace;
    /// later changes are appended after it, so every session receives the same
    /// order.
    pub fn queue(&mut self, update: WorkspaceDeltaUpdate) {
        self.pending.push(update);
    }

    /// Records several authoritative changes in order.
    pub fn queue_all(&mut self, updates: impl IntoIterator<Item = WorkspaceDeltaUpdate>) {
        self.pending.extend(updates);
    }

    /// Marks a session for a whole-workspace resend at the next flush.
    ///
    /// The request is idempotent. The session's terrain views are not touched:
    /// chunk streaming resumes independently after the replica is replaced.
    pub fn request_full(&mut self, client: ClientId) {
        self.resend.insert(client);
    }

    /// Number of changes waiting for the next flush.
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Forgets the resend request of a closed session.
    pub fn forget_client(&mut self, client: ClientId) {
        self.resend.remove(&client);
    }

    /// Drains the queue and broadcasts it to every ready session.
    ///
    /// Sessions in `resend` receive one whole workspace (which already contains
    /// every pending change) instead of the delta batches; every other ready
    /// session receives the batches. Messages are enqueued in session order and in
    /// change order. A session whose outbox is full is closed by the caller's
    /// backlog policy, which is why this method reports the failing clients
    /// instead of silently dropping the batch.
    ///
    /// Returns the clients that overflowed and therefore have to be disconnected.
    pub fn flush(&mut self, server: &mut ConnectionManager, workspace: &ServerWorkspace) -> Vec<ClientId> {
        let _ = (server, workspace);
        todo!("send the full workspace to resenders and delta batches to everyone else")
    }

    /// Sends the whole workspace to one session, replacing its replica.
    ///
    /// Used by [`SyncSystem::flush`] for resend requests. The message is enqueued
    /// in the session's outbox, so it is delivered before any later delta.
    pub fn broadcast_workspace(
        &mut self,
        server: &mut ConnectionManager,
        workspace: &ServerWorkspace,
        client: ClientId,
    ) -> Result<(), OutboxError> {
        let _ = (workspace, client);
        server.enqueue(
            client,
            ServerToClient::Workspace {
                state: workspace.shared_workspace(),
            },
        )
    }

    /// Splits the pending queue into batches without losing order.
    ///
    /// Kept as a separate helper so the batching policy can be tested
    /// independently of the server loop. Empty input yields no batch.
    pub fn batches(updates: Vec<WorkspaceDeltaUpdate>) -> Vec<Vec<WorkspaceDeltaUpdate>> {
        let _ = updates;
        todo!("split the queue into UPDATES_PER_MESSAGE-sized batches")
    }

    /// The diagnostic fingerprint of the authoritative replica.
    ///
    /// This is what tests compare with a client's replica hash; it never travels
    /// over the wire and is never used to repair a divergence.
    pub fn sync_hash(workspace: &ServerWorkspace) -> ccineud_common::world::sync::WorkspaceHash {
        workspace.sync_hash()
    }
}
