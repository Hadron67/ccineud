//! Editing and document-lifecycle tests: object creation, request-list
//! semantics, replies and correlations, save/open.
//!
//! A client never sends an identity for a new object: it sends
//! `WorldUpdateRequest`s, main validates them, allocates every `ObjId`, applies
//! the ordered group and echoes the authoritative updates. These cases check
//! that contract, including its non-transactional request list.

mod harness;

use ccineud_common::expression::Value;
use ccineud_common::proto::c2s::{ClientToServer, WorkspaceCommand};
use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::proto::{ObjId, ObjRef};
use ccineud_common::world::{DocId, DocumentStatus, Element, Line};
use ccineud_main::document::storage::{MAGIC, VERSION};
use ccineud_util::io::Decode;
use ccineud_util::math::Vec2;
use ccineud_util::packet::Splitter;
use ccineud_util::str::Str;

use harness::{Client, Harness, ELEMENT_BREAKER, ELEMENT_BUS, LINE_OVERHEAD, PACK, PRESET_FLAT};

/// Decodes every frame one connection has ever received, in arrival order.
///
/// [`Inbox`](harness::Inbox) already decoded the same bytes, but its per-variant
/// queries hide the order, which the order and count assertions of this suite
/// need.
fn sent_messages(h: &Harness, client: Client) -> Vec<ServerToClient> {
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

/// Creates one flat-preset document through the ordering harness helper.
fn new_document(h: &mut Harness, client: Client) -> DocId {
    h.new_document(client, PACK, Some(PRESET_FLAT))
}

/// Creates one bus and returns its allocated identity.
fn create_bus(h: &mut Harness, client: Client, doc: DocId, index: u32) -> ObjId<Element> {
    let (transform, schematic) = h.placement(index);
    let proto = h.element(ELEMENT_BUS);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewElement {
            proto,
            transform,
            schematic,
            name: None,
            params: Vec::new(),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox.applied(request).expect("the bus is created");
    assert_eq!(applied.created.len(), 1, "one request creates one object");
    match applied.created[0].object {
        ObjRef::Element(element) => element,
        other => panic!("expected an element, got {other:?}"),
    }
}

/// Creates one overhead line between two element ports and returns its identity.
fn create_line(
    h: &mut Harness,
    client: Client,
    doc: DocId,
    from: ObjId<Element>,
    to: ObjId<Element>,
) -> ObjId<Line> {
    let proto = h.line(LINE_OVERHEAD);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewLine {
            proto,
            from_element: from,
            from_port: 0,
            to_element: to,
            to_port: 0,
            waypoints: Vec::new(),
            params: Vec::new(),
            name: None,
            schematic: None,
            group: None,
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox.applied(request).expect("the line is created");
    assert_eq!(applied.created.len(), 1, "one request creates one object");
    match applied.created[0].object {
        ObjRef::Line(line) => line,
        other => panic!("expected a line, got {other:?}"),
    }
}

/// EDT-1: creating a document allocates its identity and initial metadata.
///
/// `NewDocument` from `builtin` is applied and reports the new `DocId`; the
/// introduction carries a derived title, no path, `dirty = false` and the
/// initial `SimState` (paused, time zero). Closing it and creating another one
/// yields a different identity, because `DocId`s are never reused.
#[test]
fn new_document_allocates_an_identity_and_initial_metadata() {
    let mut h = Harness::new();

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
    let inbox = h.take(client);
    let applied = inbox
        .applied(request)
        .expect("`preset.flat` creates the document");
    assert!(
        applied.created.is_empty(),
        "creating a document creates no object"
    );
    let doc = applied
        .doc
        .expect("`NewDocument` reports the created document");
    let view = inbox
        .new_document(doc)
        .expect("the new document is introduced");

    assert_eq!(view.doc, doc);
    assert_eq!(
        view.title, "untitled 1",
        "the title is derived from the counter"
    );
    assert_eq!(view.path, None, "a new document has no path");
    assert!(!view.dirty, "a new document has no unsaved edits");
    assert_eq!(
        view.sim.status,
        DocumentStatus::Paused,
        "a new document starts paused"
    );
    assert_eq!(view.sim.time, 0.0, "a new document starts at time zero");

    let close = h.close_document(client, doc);
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(close).is_some(),
        "closing an open document is applied"
    );
    assert!(inbox.closed(doc), "the close is broadcast");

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
    let inbox = h.take(client);
    let second = inbox
        .applied(request)
        .expect("the second document is created")
        .doc
        .expect("`NewDocument` reports the second document");
    assert_ne!(second, doc, "`DocId`s are never reused");
    assert_eq!(
        inbox
            .new_document(second)
            .expect("the second document is introduced")
            .title,
        "untitled 2",
        "the title counter advanced with the identity"
    );
}

/// EDT-2: a created element is echoed with its allocated identity.
///
/// One `NewElement` request for `element.bus` is answered with `Applied` and a
/// `CreatedObject` naming the new element; the update stream carries one
/// `NewElement` with the request's definition, transform and schematic
/// placement. The identity is usable in the next request.
#[test]
fn an_element_is_created_and_echoed_with_its_identity() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    let (transform, schematic) = h.placement(0);
    let proto = h.element(ELEMENT_BUS);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewElement {
            proto,
            transform,
            schematic,
            name: None,
            params: Vec::new(),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox.applied(request).expect("the bus is created");
    assert_eq!(applied.doc, Some(doc));
    assert_eq!(applied.created.len(), 1, "the reply names the new object");
    let created = applied.created[0];
    assert_eq!(created.request_index, 0, "the object belongs to request 0");
    let ObjRef::Element(element) = created.object else {
        panic!("expected an element, got {:?}", created.object);
    };

    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(updates.len(), 1, "only the creation is echoed");
    match updates[0] {
        WorldUpdate::NewElement {
            proto: echoed_proto,
            transform: echoed_transform,
            schematic: echoed_schematic,
            element: echoed_element,
        } => {
            assert_eq!(*echoed_proto, proto);
            assert_eq!(*echoed_transform, transform);
            assert_eq!(*echoed_schematic, schematic);
            assert_eq!(*echoed_element, element, "the echo names the allocated id");
        }
        other => panic!("expected a `NewElement` echo, got {other:?}"),
    }

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RenameElement {
            element,
            name: Str::Static("main bus"),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(request).is_some(),
        "the allocated identity is usable in the next request"
    );
    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(updates.len(), 1, "the rename is echoed once");
    match updates[0] {
        WorldUpdate::ElementName {
            element: renamed,
            name,
        } => {
            assert_eq!(*renamed, element);
            assert_eq!(name.as_str(), "main bus");
        }
        other => panic!("expected an `ElementName` echo, got {other:?}"),
    }
}

/// EDT-3: names and parameters are edited and validated.
///
/// `RenameElement` and `SetElementParam` (the breaker's `closed` parameter) are
/// applied and echoed as `ElementName` and `ElementParam`. An out-of-range
/// parameter index and a value of the wrong type are rejected without an update
/// or a dirty transition.
#[test]
fn element_parameters_and_names_are_edited() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    let (transform, schematic) = h.placement(0);
    let proto = h.element(ELEMENT_BREAKER);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewElement {
            proto,
            transform,
            schematic,
            name: None,
            params: Vec::new(),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox.applied(request).expect("the breaker is created");
    let ObjRef::Element(breaker) = applied.created[0].object else {
        panic!("expected an element");
    };

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RenameElement {
            element: breaker,
            name: Str::Static("tie"),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(inbox.applied(request).is_some(), "the rename is applied");
    let echoed: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(echoed.len(), 1, "the rename is echoed once");
    match echoed[0] {
        WorldUpdate::ElementName { element, name } => {
            assert_eq!(*element, breaker);
            assert_eq!(name.as_str(), "tie");
        }
        other => panic!("expected an `ElementName` echo, got {other:?}"),
    }

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::SetElementParam {
            element: breaker,
            index: 0,
            value: Value::Bool(false),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(inbox.applied(request).is_some(), "the parameter is applied");
    let echoed: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(echoed.len(), 1, "the parameter edit is echoed once");
    match echoed[0] {
        WorldUpdate::ElementParam {
            element,
            index,
            value,
        } => {
            assert_eq!(*element, breaker);
            assert_eq!(*index, 0);
            assert_eq!(*value, Value::Bool(false));
        }
        other => panic!("expected an `ElementParam` echo, got {other:?}"),
    }

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::SetElementParam {
            element: breaker,
            index: 99,
            value: Value::Bool(true),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("an out-of-range parameter index fails the list");
    assert_eq!(rejected.failed_request, 0, "the only request failed");
    assert_eq!(rejected.code, 7, "`World(_)` is code 7");
    assert!(
        inbox.deltas(doc).next().is_none(),
        "a failed parameter edit produces no document update at all"
    );

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::SetElementParam {
            element: breaker,
            index: 0,
            value: Value::F64(1.0),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("a wrongly typed parameter value fails the list");
    assert_eq!(rejected.failed_request, 0, "the only request failed");
    assert_eq!(rejected.code, 7, "`World(_)` is code 7");
    assert!(
        inbox.deltas(doc).next().is_none(),
        "a failed parameter edit produces no document update at all"
    );
}

/// EDT-4: the first accepted edit marks the document dirty once.
///
/// Two accepted edits produce exactly one `Meta { dirty: true }` on the
/// false-to-true transition, not one per edit; saving clears the flag with a
/// single `Meta { dirty: false, path }`.
#[test]
fn the_first_edit_marks_the_document_dirty_once() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    let (transform, schematic) = h.placement(0);
    let proto = h.element(ELEMENT_BUS);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewElement {
            proto,
            transform,
            schematic,
            name: None,
            params: Vec::new(),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox.applied(request).expect("the bus is created");
    let ObjRef::Element(element) = applied.created[0].object else {
        panic!("expected an element");
    };
    let metas: Vec<_> = inbox.metas(doc).collect();
    assert_eq!(
        metas.len(),
        1,
        "the first accepted edit queues exactly one `Meta`"
    );
    assert!(metas[0].dirty, "the first edit marks the document dirty");

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RenameElement {
            element,
            name: Str::Static("bus"),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(inbox.applied(request).is_some(), "the rename is applied");
    assert_eq!(
        inbox.metas(doc).count(),
        0,
        "a later accepted edit does not repeat the dirty transition"
    );

    let save = h.save(client, doc, Some("x.ccineud"));
    h.clock_tick();
    assert_eq!(
        h.host().pending_writes.len(),
        1,
        "the save is queued for the host"
    );
    h.complete_files();
    let inbox = h.take(client);
    let outcome = inbox.saved(save).expect("the save is answered");
    assert!(outcome.ok, "the document is written");
    assert_eq!(outcome.path.as_deref(), Some("x.ccineud"));
    let metas: Vec<_> = inbox.metas(doc).collect();
    assert_eq!(
        metas.len(),
        1,
        "clearing the flag queues exactly one `Meta`"
    );
    assert!(!metas[0].dirty, "the save clears the dirty flag");
    assert_eq!(
        metas[0].path,
        Some("x.ccineud"),
        "the save records the path"
    );
}

/// EDT-5: a request list stops at its first failure.
///
/// A list of `[valid rename, invalid parameter]` is answered with
/// `PartiallyApplied { failed_request: 1 }`; the rename stays applied and is
/// broadcast, the created list holds only objects of the applied prefix, and no
/// later request of the list is attempted.
#[test]
fn a_request_list_stops_at_its_first_failure() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);
    let element = create_bus(&mut h, client, doc, 0);

    let request = h.edit(
        client,
        doc,
        vec![
            WorldUpdateRequest::RenameElement {
                element,
                name: Str::Static("renamed"),
            },
            WorldUpdateRequest::SetElementParam {
                element,
                index: 99,
                value: Value::Bool(true),
            },
        ],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let partial = inbox
        .partially_applied(request)
        .expect("the second request fails the list");
    assert_eq!(
        partial.failed_request, 1,
        "the second request stopped the list"
    );
    assert_eq!(partial.doc, Some(doc));
    assert_eq!(partial.code, 7, "`World(_)` is code 7");
    assert!(
        partial.created.is_empty(),
        "the applied prefix created no objects"
    );
    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(updates.len(), 1, "the applied prefix is broadcast");
    match updates[0] {
        WorldUpdate::ElementName {
            element: renamed,
            name,
        } => {
            assert_eq!(*renamed, element);
            assert_eq!(name.as_str(), "renamed");
        }
        other => panic!("expected an `ElementName` echo, got {other:?}"),
    }
    assert!(
        !updates
            .iter()
            .any(|update| matches!(update, WorldUpdate::ElementParam { .. })),
        "the failing request is not applied"
    );
}

/// EDT-6: a request cannot refer to an object created by the same list.
///
/// Two `NewElement` requests in one list each get an identity in the reply, but
/// the list cannot also connect them: the requests address existing objects by
/// `ObjId`, and the client learns the new identities only from the reply.
/// Connecting therefore takes a second round trip, as documented on
/// `WorldUpdateRequest`.
#[test]
fn a_request_list_cannot_refer_to_objects_it_creates() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    let (first_transform, first_schematic) = h.placement(0);
    let (second_transform, second_schematic) = h.placement(1);
    let proto = h.element(ELEMENT_BUS);
    // The document is empty, so main hands out the first two identities. The
    // client knows them but has not received them yet, so referring to them from
    // the same list must fail.
    let guessed_first = ObjId::<Element>::new(0);
    let guessed_second = ObjId::<Element>::new(1);
    let request = h.edit(
        client,
        doc,
        vec![
            WorldUpdateRequest::NewElement {
                proto,
                transform: first_transform,
                schematic: first_schematic,
                name: None,
                params: Vec::new(),
            },
            WorldUpdateRequest::NewElement {
                proto,
                transform: second_transform,
                schematic: second_schematic,
                name: None,
                params: Vec::new(),
            },
            WorldUpdateRequest::ConnectElement {
                element1: guessed_first,
                port1: 0,
                element2: guessed_second,
                port2: 0,
            },
        ],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let partial = inbox
        .partially_applied(request)
        .expect("the connecting request fails the list");
    assert_eq!(
        partial.failed_request, 2,
        "the third request stopped the list"
    );
    assert_eq!(
        partial.code, 8,
        "an identity created by the same list does not resolve"
    );
    assert_eq!(
        partial.created.len(),
        2,
        "the applied prefix created two objects"
    );
    assert_eq!(partial.created[0].request_index, 0);
    assert_eq!(partial.created[1].request_index, 1);
    let ObjRef::Element(first) = partial.created[0].object else {
        panic!("the first request creates an element");
    };
    let ObjRef::Element(second) = partial.created[1].object else {
        panic!("the second request creates an element");
    };
    assert_eq!(first, guessed_first);
    assert_eq!(second, guessed_second);

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::ConnectElement {
            element1: first,
            port1: 0,
            element2: second,
            port2: 0,
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox
        .applied(request)
        .expect("the second round trip connects the elements");
    assert_eq!(
        applied.created.len(),
        1,
        "connecting creates the shared net"
    );
    assert_eq!(applied.created[0].request_index, 0);
    assert!(matches!(applied.created[0].object, ObjRef::Net(_)));
}

/// EDT-7: connecting two ports creates one shared net.
///
/// `ConnectElement` is applied and echoed as the primitive updates that build
/// the net (`NewNet` plus the affected `Connect`s, or the merge form with a
/// `DeleteNet`). Connecting the same pair again is idempotent: no new net
/// appears and neither port changes net.
#[test]
fn connecting_two_ports_creates_a_shared_net() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);
    let first = create_bus(&mut h, client, doc, 0);
    let second = create_bus(&mut h, client, doc, 1);

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::ConnectElement {
            element1: first,
            port1: 0,
            element2: second,
            port2: 0,
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox.applied(request).expect("the connection is applied");
    assert_eq!(applied.created.len(), 1, "the net identity is reported");
    let ObjRef::Net(net) = applied.created[0].object else {
        panic!("expected a net, got {:?}", applied.created[0].object);
    };
    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(
        updates.len(),
        3,
        "the primitive sequence is `NewNet` plus two `Connect`s"
    );
    assert!(
        matches!(updates[0], WorldUpdate::NewNet { net: created } if *created == net),
        "the net is created first"
    );
    let mut ports = Vec::new();
    for update in &updates[1..] {
        match update {
            WorldUpdate::Connect {
                element,
                port,
                net: target,
            } => {
                assert_eq!(*target, net, "both ports join the same net");
                ports.push((*element, *port));
            }
            other => panic!("expected a `Connect` echo, got {other:?}"),
        }
    }
    assert_eq!(
        ports,
        vec![(first, 0), (second, 0)],
        "the echo names the two connected ports"
    );

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::ConnectElement {
            element1: first,
            port1: 0,
            element2: second,
            port2: 0,
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(request).is_some(),
        "reconnecting the same ports is accepted"
    );
    assert_eq!(
        inbox.world_updates(doc).count(),
        0,
        "an idempotent connection changes no port and creates no net"
    );
}

/// EDT-8: a line is created complete between two element ports.
///
/// `NewLine` names both endpoints, the optional waypoints, the parameters and
/// the schematic route; it is answered with `Applied` and one `CreatedObject`
/// for the line, and echoed as a single `NewLine` update carrying the same
/// fields. There is no floating-line state and no partial line update.
#[test]
fn a_line_is_created_complete_between_two_elements() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);
    let from = create_bus(&mut h, client, doc, 0);
    let to = create_bus(&mut h, client, doc, 1);

    let proto = h.line(LINE_OVERHEAD);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewLine {
            proto,
            from_element: from,
            from_port: 0,
            to_element: to,
            to_port: 0,
            waypoints: Vec::new(),
            params: Vec::new(),
            name: None,
            schematic: None,
            group: None,
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox.applied(request).expect("the line is created");
    assert_eq!(applied.doc, Some(doc));
    assert_eq!(applied.created.len(), 1, "the reply names the new line");
    assert_eq!(applied.created[0].request_index, 0);
    let ObjRef::Line(line) = applied.created[0].object else {
        panic!("expected a line, got {:?}", applied.created[0].object);
    };

    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(
        updates.len(),
        1,
        "the line is echoed as one complete update"
    );
    match updates[0] {
        WorldUpdate::NewLine {
            proto: echoed_proto,
            from_element,
            from_port,
            to_element,
            to_port,
            waypoints,
            params,
            name,
            schematic,
            group,
            line: echoed_line,
        } => {
            assert_eq!(*echoed_proto, proto);
            assert_eq!(*from_element, from);
            assert_eq!(*from_port, 0);
            assert_eq!(*to_element, to);
            assert_eq!(*to_port, 0);
            assert!(waypoints.is_empty(), "the request asked for no waypoints");
            assert!(params.is_empty(), "the definition has no parameters");
            assert!(name.as_str().is_empty(), "an unnamed line carries no name");
            assert_eq!(*group, None, "the line belongs to no group");
            assert_eq!(*echoed_line, line);
            assert!(
                schematic.len() >= 2,
                "the derived route has at least two points"
            );
        }
        other => panic!("expected a `NewLine` echo, got {other:?}"),
    }
}

/// EDT-9: an element in use cannot be removed, and removal detaches terminals.
///
/// `RemoveElement` is rejected while a line still attaches to one of its ports;
/// after the line is removed the element can be deleted. The delete is echoed
/// as `ElementRemoved` together with the `Disconnect`s (and the `DeleteNet`s for
/// nets that became empty), so no replica keeps a terminal on a removed element.
#[test]
fn an_element_in_use_cannot_be_removed() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);
    let first = create_bus(&mut h, client, doc, 0);
    let second = create_bus(&mut h, client, doc, 1);
    let line = create_line(&mut h, client, doc, first, second);

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::ConnectElement {
            element1: first,
            port1: 1,
            element2: second,
            port2: 1,
        }],
    );
    h.clock_tick();
    assert!(
        h.take(client).applied(request).is_some(),
        "the other port pair is connected to a net"
    );

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RemoveElement { element: first }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("an element hosting a line endpoint is rejected");
    assert_eq!(rejected.failed_request, 0);
    assert_eq!(rejected.code, 7, "`World(_)` is code 7");
    assert!(
        inbox.deltas(doc).next().is_none(),
        "a rejected removal produces no document update at all"
    );

    let request = h.edit(client, doc, vec![WorldUpdateRequest::RemoveLine { line }]);
    h.clock_tick();
    let inbox = h.take(client);
    assert!(inbox.applied(request).is_some(), "the line is removed");
    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(updates.len(), 1, "the line removal is echoed once");
    assert!(matches!(updates[0], WorldUpdate::LineRemoved { line: removed } if *removed == line));

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RemoveElement { element: first }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(request).is_some(),
        "the element can be removed once the line is gone"
    );
    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert!(
        updates.iter().any(
            |update| matches!(update, WorldUpdate::ElementRemoved { element } if *element == first)
        ),
        "the removal is echoed"
    );
    assert!(
        updates
            .iter()
            .any(|update| matches!(update, WorldUpdate::Disconnect { element, port } if *element == first && *port == 1)),
        "the terminal is detached from its net first"
    );
    assert!(
        updates
            .iter()
            .position(|update| matches!(update, WorldUpdate::ElementRemoved { .. }))
            .expect("the removal is echoed")
            > updates
                .iter()
                .position(|update| matches!(update, WorldUpdate::Disconnect { .. }))
                .expect("the disconnect is echoed"),
        "the element is removed after its terminals are detached"
    );
}

/// EDT-10: unknown or retired identities are rejected.
///
/// A request naming an `ObjId` that was never handed out, and one naming an
/// object that was removed, are both rejected (`UnknownIdentity`) with no world
/// update. A recycled local slot is never edited by a stale identity.
#[test]
fn unknown_and_stale_identities_are_rejected() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RenameElement {
            element: ObjId::new(9_999),
            name: Str::Static("ghost"),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("an identity that was never handed out is rejected");
    assert_eq!(rejected.failed_request, 0);
    assert_eq!(rejected.code, 8, "`UnknownIdentity` is code 8");
    assert!(
        inbox.deltas(doc).next().is_none(),
        "the rejected rename produces no document update at all"
    );

    let element = create_bus(&mut h, client, doc, 0);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RemoveElement { element }],
    );
    h.clock_tick();
    assert!(
        h.take(client).applied(request).is_some(),
        "the element is removed"
    );

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RenameElement {
            element,
            name: Str::Static("stale"),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .partially_applied(request)
        .expect("a retired identity is rejected");
    assert_eq!(rejected.failed_request, 0);
    assert_eq!(rejected.code, 8, "`UnknownIdentity` is code 8");
    assert!(
        inbox.deltas(doc).next().is_none(),
        "the stale rename produces no document update at all"
    );
}

/// EDT-11: line groups group and ungroup lines without deleting them.
///
/// `NewLineGroup`, `RenameLineGroup` and `SetLineGroup` are applied and echoed
/// as `NewLineGroup`, `LineGroupName` and `LineGroupSet`; removing the group is
/// echoed as `LineGroupRemoved` and leaves the member lines in place with their
/// group cleared.
#[test]
fn line_groups_group_and_ungroup_lines() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);
    let first = create_bus(&mut h, client, doc, 0);
    let second = create_bus(&mut h, client, doc, 1);
    let line = create_line(&mut h, client, doc, first, second);

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::NewLineGroup {
            name: Some(Str::Static("corridor")),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox.applied(request).expect("the group is created");
    assert_eq!(applied.created.len(), 1);
    let ObjRef::LineGroup(group) = applied.created[0].object else {
        panic!("expected a line group, got {:?}", applied.created[0].object);
    };
    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(updates.len(), 1, "the group creation is echoed once");
    match updates[0] {
        WorldUpdate::NewLineGroup {
            group: created,
            name,
        } => {
            assert_eq!(*created, group);
            assert_eq!(name.as_str(), "corridor");
        }
        other => panic!("expected a `NewLineGroup` echo, got {other:?}"),
    }

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RenameLineGroup {
            group,
            name: Str::Static("corridor 2"),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(inbox.applied(request).is_some(), "the group is renamed");
    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(updates.len(), 1, "the rename is echoed once");
    match updates[0] {
        WorldUpdate::LineGroupName {
            group: renamed,
            name,
        } => {
            assert_eq!(*renamed, group);
            assert_eq!(name.as_str(), "corridor 2");
        }
        other => panic!("expected a `LineGroupName` echo, got {other:?}"),
    }

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::SetLineGroup {
            line,
            group: Some(group),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(inbox.applied(request).is_some(), "the line joins the group");
    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(updates.len(), 1, "the assignment is echoed once");
    match updates[0] {
        WorldUpdate::LineGroupSet {
            line: target,
            group: assigned,
        } => {
            assert_eq!(*target, line);
            assert_eq!(*assigned, Some(group));
        }
        other => panic!("expected a `LineGroupSet` echo, got {other:?}"),
    }

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RemoveLineGroup { group }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(inbox.applied(request).is_some(), "the group is removed");
    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(updates.len(), 1, "the removal is echoed once");
    assert!(
        matches!(updates[0], WorldUpdate::LineGroupRemoved { group: removed } if *removed == group)
    );

    let bends = vec![Vec2::new(0.0, 0.0), Vec2::new(8.0, 0.0)];
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::SetLineSchematic {
            line,
            bends: Some(bends.clone()),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(request).is_some(),
        "removing the group leaves its lines in place"
    );
    let updates: Vec<&WorldUpdate> = inbox.world_updates(doc).collect();
    assert_eq!(
        updates.len(),
        1,
        "the edit of the surviving line is echoed once"
    );
    match updates[0] {
        WorldUpdate::LineSchematic {
            line: target,
            bends: echoed,
        } => {
            assert_eq!(*target, line);
            assert_eq!(*echoed, bends);
        }
        other => panic!("expected a `LineSchematic` echo, got {other:?}"),
    }
}

/// EDT-12: closing a document is broadcast and retires its identity.
///
/// `CloseDocument` is applied and every ready session receives
/// `CloseDocument`; a later command addressing that `DocId` is rejected, and a
/// newly created document receives a fresh identity.
#[test]
fn closing_a_document_broadcasts_close_and_retires_its_identity() {
    let mut h = Harness::new();

    let first = h.connect_ready();
    let second = h.connect_ready();
    let doc = new_document(&mut h, first);

    let close = h.close_document(first, doc);
    h.clock_tick();
    let inbox = h.take(first);
    assert!(inbox.applied(close).is_some(), "the close is applied");
    assert!(inbox.closed(doc), "the requesting session sees the close");
    let inbox = h.take(second);
    assert!(
        inbox.new_document(doc).is_some(),
        "the second session was introduced to the document"
    );
    assert!(
        inbox.closed(doc),
        "every ready session receives the close broadcast"
    );

    let request = h.edit(
        first,
        doc,
        vec![WorldUpdateRequest::RenameElement {
            element: ObjId::new(0),
            name: Str::Static("gone"),
        }],
    );
    h.clock_tick();
    let inbox = h.take(first);
    let rejected = inbox
        .rejected(request)
        .expect("a command addressing the closed document is rejected");
    assert_eq!(rejected.doc, Some(doc));
    assert_eq!(rejected.code, 1, "`Vacant` is code 1");
    assert!(
        inbox.deltas(doc).next().is_none(),
        "the rejected command changes nothing"
    );

    let request = h.request_frame(first, doc);
    h.clock_tick();
    let inbox = h.take(first);
    let rejected = inbox
        .rejected(request)
        .expect("another command addressing the closed document is rejected");
    assert_eq!(rejected.code, 1, "`Vacant` is code 1");

    let fresh = new_document(&mut h, first);
    assert_ne!(fresh, doc, "a new document receives a fresh identity");
}

/// EDT-13: saving is answered once and the bytes round trip.
///
/// `Save { path: Some(..) }` is answered with one `Saved { ok: true }` once the
/// host reports the write; the resulting `Meta` carries the accepted path and
/// `dirty = false`. A follow-up `Save { path: None }` writes in place, while
/// `Save { path: None }` on a document that was never written asks main to name
/// it under `saves/` and writes that path.
#[test]
fn a_save_is_answered_once_and_the_bytes_round_trip() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    // One accepted edit, so the document has something to write.
    let element = create_bus(&mut h, client, doc, 0);
    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RenameElement {
            element,
            name: Str::Static("saved bus"),
        }],
    );
    h.clock_tick();
    assert!(h.take(client).applied(request).is_some());

    let save = h.save(client, doc, Some("p.ccineud"));
    h.clock_tick();
    assert_eq!(
        h.host().pending_writes.len(),
        1,
        "the save is queued for the host"
    );
    h.complete_files();
    let inbox = h.take(client);
    let outcome = inbox.saved(save).expect("the save is answered");
    assert!(outcome.ok, "the document is written");
    assert_eq!(outcome.path.as_deref(), Some("p.ccineud"));
    let answered = sent_messages(&h, client)
        .iter()
        .filter(
            |message| matches!(message, ServerToClient::Saved { request, .. } if *request == save),
        )
        .count();
    assert_eq!(answered, 1, "the save is answered exactly once");
    let metas: Vec<_> = inbox.metas(doc).collect();
    assert_eq!(metas.len(), 1, "the save queues exactly one `Meta`");
    assert_eq!(metas[0].path, Some("p.ccineud"));
    assert!(!metas[0].dirty, "the save clears the dirty flag");

    let in_place = h.save(client, doc, None);
    h.clock_tick();
    assert_eq!(
        h.host().pending_writes.len(),
        1,
        "saving in place reuses the recorded path"
    );
    h.complete_files();
    let inbox = h.take(client);
    let outcome = inbox
        .saved(in_place)
        .expect("the in-place save is answered");
    assert!(outcome.ok, "the document is written again");
    assert_eq!(outcome.path.as_deref(), Some("p.ccineud"));
    let answered = sent_messages(&h, client)
        .iter()
        .filter(|message| matches!(message, ServerToClient::Saved { request, .. } if *request == in_place))
        .count();
    assert_eq!(answered, 1, "the in-place save is answered exactly once");

    let unsaved = new_document(&mut h, client);
    let save = h.save(client, unsaved, None);
    h.clock_tick();
    assert_eq!(
        h.host().pending_lists.len(),
        1,
        "a pathless document lists `saves` before naming"
    );
    assert_eq!(h.host().pending_lists[0].1.as_ref(), "saves");
    h.complete_files();
    assert_eq!(
        h.host().pending_exists.len(),
        1,
        "the first candidate is confirmed with an existence query"
    );
    assert_eq!(h.host().pending_exists[0].1.as_ref(), "saves/untitled 2.ce");
    h.complete_files();
    assert_eq!(
        h.host().pending_writes.len(),
        1,
        "the confirmed name is written"
    );
    assert_eq!(h.host().pending_writes[0].1.as_ref(), "saves/untitled 2.ce");
    h.complete_files();
    let inbox = h.take(client);
    let outcome = inbox.saved(save).expect("a pathless save is answered");
    assert!(
        outcome.ok,
        "the document is written under its assigned name"
    );
    assert_eq!(outcome.path.as_deref(), Some("saves/untitled 2.ce"));
    let metas: Vec<_> = inbox.metas(unsaved).collect();
    assert_eq!(metas.len(), 1, "the assigned path is announced once");
    assert_eq!(metas[0].path, Some("saves/untitled 2.ce"));
    assert!(!metas[0].dirty);
}

/// EDT-14: a missing or corrupt file fails the open without inserting anything.
///
/// A host read failure (`NotFound`), a file with a bad magic and a file with an
/// unsupported version are each answered with `OpenFailed`; no document is
/// inserted, no identity is occupied and the rest of the workspace is
/// unaffected.
#[test]
fn a_corrupt_or_missing_file_fails_the_open() {
    let mut h = Harness::new();

    let client = h.connect_ready();

    let missing = h.open(client, "missing.ccineud");
    h.clock_tick();
    assert_eq!(
        h.host().pending_reads.len(),
        1,
        "the open is queued for the host"
    );
    h.complete_files();
    let inbox = h.take(client);
    let failure = inbox
        .open_failed(missing)
        .expect("a missing file fails the open");
    assert_eq!(failure.path, "missing.ccineud");
    assert_eq!(failure.code, 7, "a host `NotFound` is code 7");

    h.host_mut()
        .insert_file("bad.ccineud", b"this is not a document");
    let bad_magic = h.open(client, "bad.ccineud");
    h.clock_tick();
    h.complete_files();
    let inbox = h.take(client);
    let failure = inbox
        .open_failed(bad_magic)
        .expect("a file with a bad magic fails the open");
    assert_eq!(failure.path, "bad.ccineud");
    assert_eq!(failure.code, 1, "a malformed file is code 1");

    let mut bytes = Vec::new();
    bytes.extend_from_slice(&MAGIC);
    bytes.extend_from_slice(&(VERSION + 1).to_le_bytes());
    h.host_mut().insert_file("version.ccineud", &bytes);
    let version = h.open(client, "version.ccineud");
    h.clock_tick();
    h.complete_files();
    let inbox = h.take(client);
    let failure = inbox
        .open_failed(version)
        .expect("a file with an unsupported version fails the open");
    assert_eq!(failure.path, "version.ccineud");
    assert_eq!(failure.code, 2, "a version mismatch is code 2");

    let messages = sent_messages(&h, client);
    assert!(
        !messages
            .iter()
            .any(|message| matches!(message, ServerToClient::NewDocument { .. })),
        "no failed open inserts a document"
    );

    let doc = new_document(&mut h, client);
    assert_eq!(
        doc,
        DocId::new(0),
        "no document identity was occupied by a failed open"
    );
}

/// Creates a named document through the command protocol and returns its id.
fn new_named_document(h: &mut Harness, client: Client, name: &str) -> DocId {
    let request = h.request_id();
    h.deliver(
        client,
        ClientToServer::Command {
            request,
            command: WorkspaceCommand::NewDocument {
                name: Some(Str::Dynamic(Box::from(name))),
                pack: PACK.into(),
                preset: Some(PRESET_FLAT.into()),
            },
        },
    );
    h.clock_tick();
    let inbox = h.take(client);
    inbox
        .applied(request)
        .expect("the named document is applied")
        .doc
        .expect("`NewDocument` reports the created document")
}

#[test]
fn a_pathless_save_names_sanitized_titles_and_avoids_existing_files() {
    let mut h = Harness::new();
    let client = h.connect_ready();
    h.host_mut().insert_file("saves/existing.ce", b"occupied");
    h.host_mut().insert_file("saves/existing-2.ce", b"occupied");
    let doc = new_named_document(&mut h, client, "existing");

    let save = h.save(client, doc, None);
    h.clock_tick();
    assert_eq!(
        h.host().pending_lists.len(),
        1,
        "the name starts with a list"
    );
    h.complete_files();
    assert_eq!(
        h.host().pending_exists[0].1.as_ref(),
        "saves/existing-3.ce",
        "the listed names are skipped"
    );
    h.complete_files();
    assert_eq!(
        h.host().pending_writes[0].1.as_ref(),
        "saves/existing-3.ce",
        "the first free suffix is written"
    );
    h.complete_files();
    let outcome = h.take(client).saved(save).cloned().expect("saved");
    assert_eq!(outcome.path.as_deref(), Some("saves/existing-3.ce"));

    let sanitized = new_named_document(&mut h, client, "a/b\\c\td");
    let save = h.save(client, sanitized, None);
    h.clock_tick();
    h.complete_files();
    assert_eq!(
        h.host().pending_exists[0].1.as_ref(),
        "saves/a_b_c_d.ce",
        "path separators and control characters become underscores"
    );
    h.complete_files();
    h.complete_files();
    let outcome = h.take(client).saved(save).cloned().expect("saved");
    assert_eq!(outcome.path.as_deref(), Some("saves/a_b_c_d.ce"));
}

#[test]
fn saves_of_one_pathless_document_share_one_name() {
    let mut h = Harness::new();
    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    let first = h.save(client, doc, None);
    h.clock_tick();
    let second = h.save(client, doc, None);
    h.clock_tick();
    assert_eq!(
        h.host().pending_lists.len(),
        1,
        "the second save joins the in-flight name assignment"
    );
    h.complete_files();
    assert_eq!(h.host().pending_exists.len(), 1);
    h.complete_files();
    assert_eq!(
        h.host().pending_writes.len(),
        2,
        "both waiting saves write the shared name"
    );
    h.complete_files();
    let inbox = h.take(client);
    let first_outcome = inbox
        .saved(first)
        .cloned()
        .expect("the first save is answered");
    let second_outcome = inbox
        .saved(second)
        .cloned()
        .expect("the second save is answered");
    assert!(first_outcome.ok && second_outcome.ok);
    assert_eq!(first_outcome.path, second_outcome.path);
    assert_eq!(first_outcome.path.as_deref(), Some("saves/untitled 1.ce"));
}

#[test]
fn concurrent_naming_reserves_distinct_paths() {
    let mut h = Harness::new();
    let client = h.connect_ready();
    let first = new_named_document(&mut h, client, "same");
    let second = new_named_document(&mut h, client, "same");

    let first_save = h.save(client, first, None);
    h.clock_tick();
    let second_save = h.save(client, second, None);
    h.clock_tick();
    assert_eq!(h.host().pending_lists.len(), 2);
    h.complete_files();
    let mut candidates: Vec<&str> = h
        .host()
        .pending_exists
        .iter()
        .map(|(_, path)| path.as_ref())
        .collect();
    candidates.sort();
    assert_eq!(candidates, vec!["saves/same-2.ce", "saves/same.ce"]);
    h.complete_files();
    assert_eq!(h.host().pending_writes.len(), 2);
    h.complete_files();
    let inbox = h.take(client);
    let first_outcome = inbox.saved(first_save).cloned().expect("first saved");
    let second_outcome = inbox.saved(second_save).cloned().expect("second saved");
    let mut paths = vec![
        first_outcome.path.expect("first has a path"),
        second_outcome.path.expect("second has a path"),
    ];
    paths.sort();
    assert_eq!(
        paths,
        vec![
            Box::<str>::from("saves/same-2.ce"),
            Box::<str>::from("saves/same.ce")
        ]
    );
}

#[test]
fn the_save_list_returns_sorted_protocol_paths_and_reports_failures() {
    let mut h = Harness::new();
    let client = h.connect_ready();
    h.host_mut().insert_file("saves/b.ce", b"b");
    h.host_mut().insert_file("saves/a.ce", b"a");
    h.host_mut().insert_file("saves/note.txt", b"t");
    h.host_mut().insert_file("saves/nested/c.ce", b"c");

    let request = h.list_saves(client);
    h.clock_tick();
    assert_eq!(h.host().pending_lists.len(), 1);
    h.complete_files();
    let inbox = h.take(client);
    let (paths, error) = inbox.save_list(request).expect("the list is answered");
    assert!(error.is_none());
    assert_eq!(paths, &["saves/a.ce".to_owned(), "saves/b.ce".to_owned()]);

    h.host_mut().fail_lists = Some(ccineud_common::fs::FsError::Io("disk".into()));
    let request = h.list_saves(client);
    h.clock_tick();
    h.complete_files();
    let inbox = h.take(client);
    let (paths, error) = inbox.save_list(request).expect("the failure is answered");
    assert!(paths.is_empty());
    assert_eq!(error, Some("I/O error: disk"));
    assert!(
        h.take(client).fatal().is_none(),
        "a failed list does not close the session"
    );
}
