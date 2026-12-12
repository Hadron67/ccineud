//! Smoke tests: startup, handshake and session lifecycle.
//!
//! Case ids refer to `doc/integration-test.md`. Each case body asserts the
//! acceptance statement of its doc comment through the harness only.

mod harness;

use ccineud_common::math::Vec2;
use ccineud_common::proto::buffer::PacketLimits;
use ccineud_common::proto::c2s::{ClientToServer, WorkspaceCommand};
use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::proto::{ObjRef, RequestId, PROTOCOL_VERSION};
use ccineud_common::registry::tile::TileStateId;
use ccineud_common::world::terrain::TilePos;
use ccineud_common::world::{DocId, SimState};
use ccineud_main::content::BuiltinProvider;
use ccineud_main::host::HostEvent;
use ccineud_util::io::Decode;
use ccineud_util::packet::{write_packet, Splitter};

use harness::{Client, Harness, ELEMENT_BUS, PACK, PRESET_FLAT};

/// Decodes every frame one connection has ever received.
///
/// The harness already decoded the same bytes into [`Inbox`](harness::Inbox)
/// values; this second view keeps the arrival order, which the per-variant
/// queries of `Inbox` intentionally hide.
fn sent_messages(h: &Harness<'_>, client: Client) -> Vec<ServerToClient> {
    let mut splitter = Splitter::new();
    let mut packets: Vec<Vec<u8>> = Vec::new();
    splitter
        .on_data(h.host().sent_total(client.connection), |packet| {
            packets.push(packet.to_vec());
        })
        .expect("the server splits its own frames");
    packets
        .iter()
        .map(|packet| ServerToClient::from_bytes(packet).expect("every server frame decodes"))
        .collect()
}

/// Prefixes one payload with the wire length prefix.
fn packet(payload: &[u8]) -> Box<[u8]> {
    let mut frame = Vec::new();
    write_packet(&mut frame, payload).expect("the payload gets its length prefix");
    frame.into_boxed_slice()
}

/// Creates one element through the ordering harness helpers and returns its
/// identity.
fn create_element(
    h: &mut Harness<'_>,
    client: Client,
    doc: DocId,
    index: u32,
) -> (RequestId, ObjRef) {
    let (transform, schematic) = h.placement(index);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewElement {
            proto: h.element(ELEMENT_BUS),
            transform,
            schematic,
            name: None,
            params: Vec::new(),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox.applied(request).expect("the element is created");
    (request, applied.created[0].object)
}

/// SMK-1: the built-in pack loads, the workspace starts empty and an iteration
/// without events sends nothing.
///
/// `Game::new` with the default settings loads exactly one pack named `builtin`
/// whose default preset resolves to `preset.flat`; `packs()` is the only
/// observable, so no document, session or file request exists yet. One idle
/// iteration queues no host request and sends no frame.
#[test]
fn game_loads_the_builtin_pack_and_starts_empty() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let packs = h.game().packs();
    assert_eq!(packs.len(), 1, "exactly the built-in pack is loaded");
    let pack = &packs[0];
    assert_eq!(pack.name.as_ref(), PACK);
    let default_preset = pack
        .default_preset
        .expect("the built-in pack declares a default preset");
    assert_eq!(
        pack.behavior.map_preset.key_of(default_preset),
        Some(PRESET_FLAT)
    );

    h.idle_tick();
    assert!(
        h.host_mut().take_all_sent().is_empty(),
        "an iteration without events sends no frame"
    );
    assert!(
        h.host().pending_reads.is_empty(),
        "an iteration without events queues no read"
    );
    assert!(
        h.host().pending_writes.is_empty(),
        "an iteration without events queues no write"
    );
    assert!(
        h.host().closed.is_empty(),
        "an iteration without events closes no connection"
    );
}

/// SMK-2: the handshake is answered with `Welcome` and the content catalog.
///
/// A `Hello` carrying `PROTOCOL_VERSION` is answered in the same iteration with
/// `Welcome` followed by `ContentCatalog` naming `builtin` and its default
/// preset. The empty workspace contributes no `NewDocument`, and the session is
/// ready afterwards: a following `Ping` is answered.
#[test]
fn the_handshake_sends_welcome_and_the_content_catalog() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect();
    h.hello(client);

    let messages = sent_messages(&h, client);
    assert_eq!(
        messages.len(),
        2,
        "the empty workspace contributes no `NewDocument`"
    );
    assert!(
        matches!(messages[0], ServerToClient::Welcome),
        "`Welcome` is sent first"
    );
    let packs = match &messages[1] {
        ServerToClient::ContentCatalog { packs } => packs,
        other => panic!("expected the content catalog second, got {other:?}"),
    };
    assert_eq!(packs.len(), 1, "the catalog names one pack");
    assert_eq!(packs[0].name.as_ref(), PACK);
    assert_eq!(packs[0].default_preset.as_deref(), Some(PRESET_FLAT));

    let inbox = h.take(client);
    assert!(inbox.welcome(), "the handshake is answered");
    assert!(inbox.catalog().is_some(), "the catalog arrived");
    assert_eq!(inbox.len(), 2, "nothing else arrived with the snapshot");

    h.ping(client, 0x5EED);
    let inbox = h.take(client);
    assert_eq!(
        inbox.pong(),
        Some(0x5EED),
        "the ready session answers a ping"
    );
    assert!(inbox.fatal().is_none());
}

/// SMK-3: a protocol version mismatch closes the session with `Fatal`.
///
/// `Hello` with `PROTOCOL_VERSION + 1` yields exactly one `Fatal`, one
/// `Host::close_connection` for that connection, no catalog and no snapshot;
/// the workspace is untouched and another session can still handshake.
#[test]
fn a_protocol_version_mismatch_closes_the_session() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let rejected = h.connect();
    h.deliver(
        rejected,
        ClientToServer::Hello {
            protocol_version: PROTOCOL_VERSION + 1,
        },
    );

    let inbox = h.take(rejected);
    assert_eq!(inbox.len(), 1, "the rejection is a single message");
    assert_eq!(
        inbox.fatal().map(|(code, _)| code),
        Some(4),
        "a version mismatch reports its stable code"
    );
    assert!(
        inbox.catalog().is_none(),
        "a rejected handshake announces no catalog"
    );
    assert_eq!(
        h.host().closed,
        vec![rejected.connection],
        "the host is asked to close the connection exactly once"
    );

    let accepted = h.connect_ready();
    assert_eq!(
        sent_messages(&h, accepted).len(),
        2,
        "the workspace is untouched, so the snapshot is empty"
    );
}

/// SMK-4: a command before `Hello` is an out-of-phase protocol error.
///
/// The first message must be `Hello`. A `Command` sent first is answered with
/// `Fatal` on that connection only; no `CommandResult` and no world change is
/// produced.
#[test]
fn a_command_before_hello_is_fatal() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let rejected = h.connect();
    let request = h.request_id();
    h.deliver(
        rejected,
        ClientToServer::Command {
            request,
            command: WorkspaceCommand::NewDocument {
                name: None,
                pack: PACK.into(),
                preset: Some(PRESET_FLAT.into()),
            },
        },
    );

    let inbox = h.take(rejected);
    assert_eq!(inbox.len(), 1, "the rejection is a single message");
    assert_eq!(
        inbox.fatal().map(|(code, _)| code),
        Some(3),
        "a command before `Hello` is out of phase"
    );
    assert!(inbox.applied(request).is_none(), "no command reply arrives");
    assert!(
        inbox.rejected(request).is_none(),
        "no command reply arrives"
    );
    assert_eq!(h.host().closed, vec![rejected.connection]);

    let accepted = h.connect();
    h.hello(accepted);
    let messages = sent_messages(&h, accepted);
    assert_eq!(
        messages.len(),
        2,
        "the rejected command created no document"
    );
    assert!(matches!(messages[0], ServerToClient::Welcome));
    assert!(matches!(messages[1], ServerToClient::ContentCatalog { .. }));
}

/// SMK-5: a malformed frame closes only the offending session.
///
/// Bytes that do not split into a decodable message make that session `Fatal`
/// and close it; a second, ready session keeps its workspace view and can still
/// issue a command successfully.
#[test]
fn a_malformed_frame_is_fatal_for_that_session_only() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let healthy = h.connect_ready();
    let doc = h.new_document(healthy, PACK, Some(PRESET_FLAT));
    let offender = h.connect_ready();

    // The frame alone only buffers; the clock iteration is what decodes it.
    h.tick(vec![HostEvent::Message {
        connection: offender.connection,
        frame: packet(&[0xFF, 0x00, 0x00]),
    }]);
    h.clock_tick();

    let inbox = h.take(offender);
    assert_eq!(inbox.len(), 1, "the failure is a single message");
    assert_eq!(
        inbox.fatal().map(|(code, _)| code),
        Some(1),
        "a frame that does not decode is a protocol error"
    );
    assert_eq!(h.host().closed, vec![offender.connection]);

    let (_, created) = create_element(&mut h, healthy, doc, 0);
    assert!(
        matches!(created, ObjRef::Element(_)),
        "the surviving session can still create an element"
    );
}

/// SMK-6: an oversized inbound frame closes the session with `Fatal`.
///
/// After `Game::set_limits` lowers `max_packet_bytes`, a frame above the limit
/// is rejected with `Fatal` (the splitter's packet-too-large path) instead of
/// growing the receive buffer; a session created with unlimited limits is
/// unaffected.
#[test]
fn an_oversized_inbound_frame_is_fatal() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let unlimited = h.connect_ready();
    h.set_limits(PacketLimits {
        max_packet_bytes: 64,
        max_outbox_bytes: 0,
    });
    let limited = h.connect_ready();

    // The frame alone only buffers; the clock iteration is what decodes it.
    h.tick(vec![HostEvent::Message {
        connection: limited.connection,
        frame: packet(&[0u8; 128]),
    }]);
    h.clock_tick();

    let inbox = h.take(limited);
    assert_eq!(inbox.len(), 1, "the failure is a single message");
    assert_eq!(
        inbox.fatal().map(|(code, _)| code),
        Some(5),
        "an oversized inbound frame is a packet-too-large failure"
    );
    assert_eq!(h.host().closed, vec![limited.connection]);

    h.ping(unlimited, 99);
    let inbox = h.take(unlimited);
    assert_eq!(
        inbox.pong(),
        Some(99),
        "the session created before the limit change is unaffected"
    );
    assert!(inbox.fatal().is_none());
}

/// SMK-7: `Ping` is answered by its nonce and has no workspace effect.
///
/// The reply carries the nonce unchanged, consumes no `RequestId` and does not
/// mark any document dirty.
#[test]
fn ping_is_answered_with_pong() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect_ready();
    let doc = h.new_document(client, PACK, Some(PRESET_FLAT));

    let request = h.request_id();
    h.ping(client, 0xDEAD_BEEF);
    let inbox = h.take(client);
    assert_eq!(
        inbox.pong(),
        Some(0xDEAD_BEEF),
        "the nonce is echoed unchanged"
    );
    assert_eq!(inbox.len(), 1, "the pong is the only message");
    assert!(inbox.fatal().is_none());
    assert!(
        inbox.metas(doc).next().is_none(),
        "a ping does not mark the document dirty"
    );

    h.deliver(
        client,
        ClientToServer::Command {
            request,
            command: WorkspaceCommand::NewDocument {
                name: None,
                pack: PACK.into(),
                preset: Some(PRESET_FLAT.into()),
            },
        },
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(request).is_some(),
        "the id allocated before the ping still addresses the next reply"
    );
}

/// SMK-8: a quiet loop stays quiet.
///
/// The tick that applies the creation of a document also produces its first
/// frame. After the workspace is quiescent (no command, no running document),
/// idle and clock iterations send no more frame, no `Fatal` and no file request;
/// idle iterations advance no tick at all.
#[test]
fn an_idle_tick_sends_nothing() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let client = h.connect_ready();
    let request = h.request_id();
    h.deliver(
        client,
        ClientToServer::Command {
            request,
            command: WorkspaceCommand::NewDocument {
                name: None,
                pack: PACK.into(),
                preset: Some(PRESET_FLAT.into()),
            },
        },
    );
    h.clock_tick();
    let first = h.take(client);
    let doc = first
        .applied(request)
        .expect("`preset.flat` creates the document")
        .doc
        .expect("`NewDocument` reports the created document");
    assert_eq!(
        first.frames(doc).count(),
        1,
        "the tick that applies the creation produces the first frame"
    );
    assert!(first.fatal().is_none());

    for _ in 0..4 {
        h.clock_tick();
    }
    h.idle_tick();
    h.idle_tick();

    let quiet = h.take(client);
    assert!(quiet.is_empty(), "a quiescent workspace sends nothing");
    assert!(quiet.fatal().is_none());
    assert!(h.host().pending_reads.is_empty(), "no read is queued");
    assert!(h.host().pending_writes.is_empty(), "no write is queued");
    assert!(h.host().closed.is_empty(), "no connection is closed");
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
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let first = h.connect_ready();
    let doc = h.new_document(first, PACK, Some(PRESET_FLAT));
    let (_, created) = create_element(&mut h, first, doc, 0);
    let ObjRef::Element(element) = created else {
        panic!("creating an element returns an element identity");
    };
    let (moved, _) = h.placement(1);
    let move_request = h.edit(
        first,
        doc,
        vec![WorldUpdateRequest::MoveElement {
            element,
            transform: moved,
        }],
    );
    h.clock_tick();
    assert!(
        h.take(first).applied(move_request).is_some(),
        "the second edit is applied"
    );

    let late = h.connect();
    h.hello(late);
    let inbox = h.take(late);
    let messages = sent_messages(&h, late);

    assert_eq!(messages.len(), inbox.len());
    assert!(inbox.welcome(), "the late session is accepted");
    assert!(
        inbox.catalog().is_some(),
        "the catalog precedes the snapshot"
    );
    let introduced = messages
        .iter()
        .position(|message| {
            matches!(message, ServerToClient::NewDocument { doc: target, .. } if *target == doc)
        })
        .expect("the snapshot introduces the document");
    assert_eq!(
        introduced, 2,
        "`Welcome` and the catalog come before `NewDocument`"
    );
    assert!(
        !messages
            .iter()
            .any(|message| matches!(message, ServerToClient::CommandResult { .. })),
        "the snapshot carries no command reply"
    );

    let view = inbox
        .new_document(doc)
        .expect("the late session receives the document introduction");
    assert_eq!(view.title, "untitled 1");
    assert_eq!(view.path, None);
    assert!(view.dirty, "the edits marked the document dirty");
    assert_eq!(view.terrain.tile_size_m, 10.0);
    assert_eq!(view.terrain.regions.len(), 1);
    let origin = TilePos::new(0, 0);
    let region = view
        .terrain
        .regions
        .get(&origin)
        .expect("`preset.flat` installs a region at the origin");
    assert_eq!(region.origin, origin);
    assert_eq!(region.size, Vec2::new(16, 16));
    assert_eq!(
        view.terrain.state_at(TilePos::new(15, 15)),
        Some(TileStateId::new(0))
    );
    assert_eq!(view.sim, &SimState::new());

    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    let new_elements: Vec<&WorldUpdate> = updates
        .iter()
        .copied()
        .filter(|update| matches!(update, WorldUpdate::NewElement { .. }))
        .collect();
    assert_eq!(
        new_elements.len(),
        1,
        "the replay describes the current objects once"
    );
    match new_elements[0] {
        WorldUpdate::NewElement {
            element: identity,
            transform,
            ..
        } => {
            assert_eq!(ObjRef::Element(*identity), created);
            assert_eq!(*transform, moved, "the replay carries the current state");
        }
        _ => unreachable!("filtered to `NewElement`"),
    }
    assert!(
        !updates
            .iter()
            .any(|update| matches!(update, WorldUpdate::ElementMoved { .. })),
        "the replay carries state, not the edit history"
    );
    assert!(
        messages[introduced + 1..].iter().all(|message| matches!(
            message,
            ServerToClient::DocumentUpdate { doc: target, .. } if *target == doc
        )),
        "the replay updates follow the introduction"
    );
}

/// SMK-10: `shutdown` closes every session and drops queued requests.
///
/// With two ready sessions and one save still in flight, `Game::shutdown` asks
/// the host to close both connections exactly once, flushes the remaining
/// outboxes once and does not panic; the pending file request is dropped with
/// the game and no completion is needed.
#[test]
fn shutdown_closes_every_session_and_drops_pending_requests() {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let first = h.connect_ready();
    let second = h.connect_ready();
    let doc = h.new_document(first, PACK, Some(PRESET_FLAT));
    let request = h.save(second, doc, Some("shutdown.ce"));
    h.clock_tick();
    assert_eq!(
        h.host().pending_writes.len(),
        1,
        "the save is still in flight"
    );
    assert!(
        h.take(second).saved(request).is_none(),
        "no save reply arrives before the write completes"
    );

    let first_before = h.host().sent_total(first.connection).to_vec();
    let second_before = h.host().sent_total(second.connection).to_vec();
    h.shutdown();
    assert_eq!(
        h.host().closed,
        vec![first.connection, second.connection],
        "every connection is closed exactly once"
    );
    assert_eq!(
        h.host().sent_total(first.connection),
        first_before,
        "the last flush carries no new frame"
    );
    assert_eq!(
        h.host().sent_total(second.connection),
        second_before,
        "the last flush carries no new frame"
    );

    h.complete_files();
    assert!(
        h.take(first).is_empty() && h.take(second).is_empty(),
        "the dropped save is answered to no one"
    );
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
    let first = run_determinism_script();
    let second = run_determinism_script();
    assert_eq!(first.len(), 2, "the script drives two connections");
    assert_eq!(
        first, second,
        "identical event scripts produce identical bytes"
    );
}

/// Runs one fixed script on a fresh harness and returns the complete outbound
/// stream of every connection.
fn run_determinism_script() -> Vec<(u32, Vec<u8>)> {
    let mut provider = BuiltinProvider::new();
    let mut h = Harness::new(&mut provider);

    let first = h.connect_ready();
    let doc = h.new_document(first, PACK, Some(PRESET_FLAT));
    create_element(&mut h, first, doc, 0);
    h.run_ticks(2);

    let second = h.connect_ready();
    h.ping(second, 7);
    h.run_ticks(2);
    let _ = h.save(second, doc, Some("determinism.ce"));
    h.clock_tick();
    h.complete_files();

    vec![
        (
            first.connection.0,
            h.host().sent_total(first.connection).to_vec(),
        ),
        (
            second.connection.0,
            h.host().sent_total(second.connection).to_vec(),
        ),
    ]
}
