//! Smoke tests: startup, handshake and session lifecycle.
//!
//! Case ids refer to `doc/integration-test.md`. The bodies stay `todo!()` until
//! the product code they drive is implemented; the doc comment is the acceptance
//! statement and the harness API shows the intended setup.

mod harness;

/// SMK-1: the built-in pack loads, the workspace starts empty and an iteration
/// without events sends nothing.
///
/// `Game::new` with the default settings loads exactly one pack named `builtin`
/// whose default preset resolves to `preset.flat`; `packs()` is the only
/// observable, so no document, session or file request exists yet. One idle
/// iteration queues no host request and sends no frame.
#[test]
fn game_loads_the_builtin_pack_and_starts_empty() {
    todo!()
}

/// SMK-2: the handshake is answered with `Welcome` and the content catalog.
///
/// A `Hello` carrying `PROTOCOL_VERSION` is answered in the same iteration with
/// `Welcome` followed by `ContentCatalog` naming `builtin` and its default
/// preset. The empty workspace contributes no `NewDocument`, and the session is
/// ready afterwards: a following `Ping` is answered.
#[test]
fn the_handshake_sends_welcome_and_the_content_catalog() {
    todo!()
}

/// SMK-3: a protocol version mismatch closes the session with `Fatal`.
///
/// `Hello` with `PROTOCOL_VERSION + 1` yields exactly one `Fatal`, one
/// `Host::close_connection` for that connection, no catalog and no snapshot;
/// the workspace is untouched and another session can still handshake.
#[test]
fn a_protocol_version_mismatch_closes_the_session() {
    todo!()
}

/// SMK-4: a command before `Hello` is an out-of-phase protocol error.
///
/// The first message must be `Hello`. A `Command` sent first is answered with
/// `Fatal` on that connection only; no `CommandResult` and no world change is
/// produced.
#[test]
fn a_command_before_hello_is_fatal() {
    todo!()
}

/// SMK-5: a malformed frame closes only the offending session.
///
/// Bytes that do not split into a decodable message make that session `Fatal`
/// and close it; a second, ready session keeps its workspace view and can still
/// issue a command successfully.
#[test]
fn a_malformed_frame_is_fatal_for_that_session_only() {
    todo!()
}

/// SMK-6: an oversized inbound frame closes the session with `Fatal`.
///
/// After `Game::set_limits` lowers `max_packet_bytes`, a frame above the limit
/// is rejected with `Fatal` (the splitter's packet-too-large path) instead of
/// growing the receive buffer; a session created with unlimited limits is
/// unaffected.
#[test]
fn an_oversized_inbound_frame_is_fatal() {
    todo!()
}

/// SMK-7: `Ping` is answered by its nonce and has no workspace effect.
///
/// The reply carries the nonce unchanged, consumes no `RequestId` and does not
/// mark any document dirty.
#[test]
fn ping_is_answered_with_pong() {
    todo!()
}

/// SMK-8: a quiet loop stays quiet.
///
/// After the workspace is quiescent (no command, no running document), several
/// idle and clock iterations send no frame, no `Fatal` and no file request; the
/// tick counter advances without visible output.
#[test]
fn an_idle_tick_sends_nothing() {
    todo!()
}

/// SMK-9: a session that joins later receives the whole snapshot.
///
/// A session that connects after another session created and edited a document
/// receives `Welcome`, the catalog, then `NewDocument` (current title, path,
/// dirty flag, terrain and simulation state) followed by the replay updates that
/// describe the current objects. The snapshot carries no `CommandResult` and no
/// history of edits.
#[test]
fn a_late_session_receives_the_whole_snapshot() {
    todo!()
}

/// SMK-10: `shutdown` closes every session and drops queued requests.
///
/// With two ready sessions and one save still in flight, `Game::shutdown` asks
/// the host to close both connections exactly once, flushes the remaining
/// outboxes once and does not panic; the pending file request is dropped with
/// the game and no completion is needed.
#[test]
fn shutdown_closes_every_session_and_drops_pending_requests() {
    todo!()
}

/// SMK-11: the loop is deterministic.
///
/// Two harnesses built from the same provider and settings and driven by the
/// same scripted event sequence hand byte-identical frame streams to the host
/// for every connection. This is the determinism promise of `ccineud-main`
/// observed at its only boundary; wall-clock time, file system state and thread
/// scheduling never enter the loop.
#[test]
fn identical_event_scripts_produce_identical_bytes() {
    todo!()
}
