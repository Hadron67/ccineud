//! Simulation tests: run state, stepping, frames and phase handling.
//!
//! A document advances `SimState::steps_per_tick` nominal steps per loop tick
//! while running, and one paused `Step` consumes the requested time across as
//! many ticks as it needs. Frames are transient and carry the simulation time
//! plus one terminal-major column per element and line; the mirrored run state
//! travels as `DocumentDelta::Sim`. Simulation progress never marks a document
//! dirty.

mod harness;

use ccineud_common::proto::c2s::{ClientToServer, SimCommand, WorkspaceCommand};
use ccineud_common::proto::element::WorldUpdateRequest;
use ccineud_common::proto::s2c::{DocumentDelta, Frame, FrameTarget, ServerToClient};
use ccineud_common::proto::{ObjId, ObjRef};
use ccineud_common::world::{DocId, DocumentStatus, Element, Line, SimState};
use ccineud_main::host::HostEvent;
use ccineud_util::io::{Decode, Encode};
use ccineud_util::packet::{write_packet, Splitter};
use ccineud_util::str::Str;

use harness::{
    Client, Harness, ELEMENT_BREAKER, ELEMENT_BUS, ELEMENT_GENERATOR, ELEMENT_LOAD, LINE_OVERHEAD,
    PACK, PRESET_FLAT,
};

/// Decodes every frame one connection has ever received, in arrival order.
///
/// [`Inbox`](harness::Inbox) already decoded the same bytes, but its per-variant
/// queries hide the order, which the count assertions of this suite need.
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

/// Prefixes one encoded client message with the wire length prefix.
fn packet(message: ClientToServer) -> Box<[u8]> {
    let mut payload = Vec::new();
    message
        .encode(&mut payload)
        .expect("a client message encodes into its payload");
    let mut frame = Vec::new();
    write_packet(&mut frame, &payload).expect("the payload gets its length prefix");
    frame.into_boxed_slice()
}

/// Every frame of `doc` one connection has ever received, in arrival order.
fn frames_of(h: &Harness, client: Client, doc: DocId) -> Vec<Frame> {
    sent_messages(h, client)
        .into_iter()
        .filter_map(|message| match message {
            ServerToClient::Frame { doc: target, frame } if target == doc => Some(*frame),
            _ => None,
        })
        .collect()
}

/// Every mirrored simulation state of `doc` one connection has ever received.
fn sims_of(h: &Harness, client: Client, doc: DocId) -> Vec<SimState> {
    sent_messages(h, client)
        .into_iter()
        .filter_map(|message| match message {
            ServerToClient::DocumentUpdate {
                doc: target,
                update,
            } if target == doc => match update {
                DocumentDelta::Sim(sim) => Some(sim),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Creates one flat-preset document through the ordering harness helper.
fn new_document(h: &mut Harness, client: Client) -> DocId {
    h.new_document(client, PACK, Some(PRESET_FLAT))
}

/// Creates one element of the given built-in definition and returns its
/// allocated identity.
fn create_element(
    h: &mut Harness,
    client: Client,
    doc: DocId,
    key: &str,
    index: u32,
) -> ObjId<Element> {
    let (transform, schematic) = h.placement(index);
    let proto = h.element(key);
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
    let applied = inbox.applied(request).expect("the element is created");
    assert_eq!(applied.created.len(), 1, "one request creates one object");
    match applied.created[0].object {
        ObjRef::Element(element) => element,
        other => panic!("expected an element, got {other:?}"),
    }
}

/// Creates one overhead line between two element ports and returns its
/// identity.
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

/// Delivers one simulation command, applies it and asserts it is accepted and
/// mirrored, returning the mirror of the command itself.
///
/// The tick that applies the command also runs the document tick, so an accepted
/// `Run` or `Step` has already advanced the document when the reply arrives. The
/// first `Sim` delta of that tick is the command's mirror; the later ones belong
/// to the document tick.
fn accepted_sim(h: &mut Harness, client: Client, doc: DocId, command: SimCommand) -> SimState {
    let request = h.simulate(client, doc, command);
    // The message iteration is a tick too: a running document advances in it,
    // and only the mirror of the command queued by the applying tick is wanted.
    h.take(client);
    h.clock_tick();
    let inbox = h.take(client);
    let applied = inbox
        .applied(request)
        .expect("the simulation command is accepted");
    assert_eq!(applied.doc, Some(doc));
    assert!(
        applied.created.is_empty(),
        "a simulation command creates no object"
    );
    let mirrored = inbox
        .sims(doc)
        .next()
        .cloned()
        .expect("the accepted command is mirrored as a `Sim` delta");
    mirrored
}

/// Delivers one simulation command, applies it and asserts it is rejected with
/// the stable bad-parameter code without touching the document.
fn rejected_sim(h: &mut Harness, client: Client, doc: DocId, command: SimCommand) {
    let request = h.simulate(client, doc, command);
    h.clock_tick();
    let inbox = h.take(client);
    let rejected = inbox
        .rejected(request)
        .expect("the simulation command is rejected");
    assert_eq!(rejected.doc, Some(doc));
    assert_eq!(rejected.code, 10, "`BadParameter` is code 10");
    assert!(
        inbox.deltas(doc).next().is_none(),
        "a rejected command produces no document update at all"
    );
}

/// SIM-1: a new document is paused and produces a first frame.
///
/// The introduction carries `SimState` at phase `Paused`, time `0`,
/// `start_time_of_day = 6:00` and the default `steps_per_tick`; the tick that
/// applies the creation also runs the first document tick, which produces one
/// frame at time `0` of the empty document. A `RequestFrame` after the objects
/// exist produces a frame in which every element contributes one column per
/// external port of its definition and every line one two-terminal column, each
/// terminal carrying six finite values.
#[test]
fn a_new_document_is_paused_and_produces_a_first_frame() {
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
    let doc = inbox
        .applied(request)
        .expect("`preset.flat` creates the document")
        .doc
        .expect("`NewDocument` reports the created document");
    let view = inbox
        .new_document(doc)
        .expect("the new document is introduced");
    assert_eq!(
        view.sim.status,
        DocumentStatus::Paused,
        "a new document starts paused"
    );
    assert_eq!(view.sim.time, 0.0, "a new document starts at time zero");
    assert_eq!(
        view.sim.start_time_of_day,
        6.0 * 3600.0,
        "the default start time of day is 6:00"
    );
    assert_eq!(
        view.sim.steps_per_tick, 10,
        "the default step count is ten nominal steps per loop tick"
    );

    let frames: Vec<&Frame> = inbox.frames(doc).collect();
    assert_eq!(
        frames.len(),
        1,
        "the tick that applies the creation produces exactly one frame"
    );
    assert_eq!(frames[0].time, 0.0, "the first frame carries time zero");
    assert!(
        frames[0].columns.is_empty(),
        "the first frame of the empty document has no column"
    );
    assert!(
        inbox.sims(doc).next().is_none(),
        "a paused document queues no `Sim` delta for a frame-only tick"
    );

    let bus = create_element(&mut h, client, doc, ELEMENT_BUS, 0);
    let breaker = create_element(&mut h, client, doc, ELEMENT_BREAKER, 1);
    let load = create_element(&mut h, client, doc, ELEMENT_LOAD, 2);
    let generator = create_element(&mut h, client, doc, ELEMENT_GENERATOR, 3);
    let line = create_line(&mut h, client, doc, bus, breaker);

    let frame_request = h.request_frame(client, doc);
    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.applied(frame_request).is_some(),
        "the frame request is applied"
    );
    let frames: Vec<&Frame> = inbox.frames(doc).collect();
    assert_eq!(
        frames.len(),
        1,
        "the frame request produces exactly one frame"
    );
    let frame = frames[0];
    assert_eq!(frame.time, 0.0, "the frame carries the current time");

    // Elements come first in arena-slot order, then lines; every built-in
    // element definition of this document exposes two external ports.
    let expected = [
        (FrameTarget::Element(bus), 2u32),
        (FrameTarget::Element(breaker), 2),
        (FrameTarget::Element(load), 2),
        (FrameTarget::Element(generator), 2),
        (FrameTarget::Line(line), 2),
    ];
    assert_eq!(
        frame.columns.len(),
        expected.len(),
        "one column per element plus one per line"
    );
    for (index, (target, terminal_count)) in expected.iter().enumerate() {
        let column = &frame.columns[index];
        assert_eq!(
            column.target, *target,
            "columns are ordered by target identity"
        );
        assert_eq!(
            column.terminal_count, *terminal_count,
            "an element has one terminal per external port, a line two"
        );
        assert_eq!(
            column.values.len(),
            *terminal_count as usize * 6,
            "every terminal carries six values"
        );
        assert!(
            column.values.iter().all(|value| value.is_finite()),
            "every frame value is finite"
        );
    }
}

/// SIM-2: `Run` advances exactly one tick worth of steps per tick.
///
/// With the default target rate of 10 tps and ten steps per tick, the tick that
/// applies `Run` already advances `1 / target_tps` seconds, and every later
/// clock iteration advances the same: after the applying tick and `n` more clock
/// ticks `sim.time` is `(n + 1) / 10` and exactly one frame per tick was
/// received, with `frame.time` equal to the mirrored simulation time and
/// non-decreasing between frames.
#[test]
fn run_advances_steps_per_tick_per_tick() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    // The tick that applies `Run` advances the document and produces a frame;
    // the helper that accepts the command consumes both.
    let sim = accepted_sim(&mut h, client, doc, SimCommand::Run);
    assert_eq!(sim.status, DocumentStatus::Running);
    assert!(
        sim.running(),
        "the mirrored state reports a running document"
    );
    assert_eq!(sim.time, 0.0, "`Run` itself advances no time");

    let mut previous = 0.0;
    for iteration in 1..=6u32 {
        h.clock_tick();
        let inbox = h.take(client);
        let frames: Vec<&Frame> = inbox.frames(doc).collect();
        assert_eq!(
            frames.len(),
            1,
            "iteration {iteration} produces exactly one frame"
        );
        let sims: Vec<&SimState> = inbox.sims(doc).collect();
        assert_eq!(
            sims.len(),
            1,
            "iteration {iteration} queues exactly one `Sim` delta"
        );
        let expected = (f64::from(iteration) + 1.0) / 10.0;
        assert!(
            (sims[0].time - expected).abs() < 1e-9,
            "iteration {iteration}: simulation time is {}, expected {expected}",
            sims[0].time
        );
        assert!(
            sims[0].time >= previous,
            "simulation time never goes backwards"
        );
        assert!(
            (frames[0].time - sims[0].time).abs() < 1e-12,
            "the frame carries the mirrored simulation time"
        );
        previous = sims[0].time;
    }
    assert!(
        (previous - 0.7).abs() < 1e-9,
        "the applying tick and six running iterations advance 0.7 s"
    );
}

/// SIM-3: an iteration without a clock notification advances nothing.
///
/// A running document steps only from a tick, and a tick is scheduled only by a
/// clock notification that is due at the target rate: an iteration that carries
/// a message (or nothing at all) but no notification produces no frame and no
/// `Sim` delta, and the message stays buffered. The next clock iteration decodes
/// the buffered message and advances exactly one tick.
#[test]
fn an_iteration_without_a_clock_notification_does_not_advance() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    let sim = accepted_sim(&mut h, client, doc, SimCommand::Run);
    assert_eq!(sim.status, DocumentStatus::Running);
    let time_before = sims_of(&h, client, doc)
        .last()
        .expect("the applying tick is mirrored")
        .time;

    h.tick(vec![HostEvent::Message {
        connection: client.connection,
        frame: packet(ClientToServer::Ping {
            nonce: 0x51_4C_0C_C1,
        }),
    }]);
    let inbox = h.take(client);
    assert!(
        inbox.is_empty(),
        "an iteration without a clock notification sends nothing at all"
    );

    h.idle_tick();
    let inbox = h.take(client);
    assert!(inbox.is_empty(), "an empty iteration sends nothing at all");

    h.clock_tick();
    let inbox = h.take(client);
    assert_eq!(
        inbox.pong(),
        Some(0x51_4C_0C_C1),
        "the buffered message is answered by the tick"
    );
    let frames: Vec<&Frame> = inbox.frames(doc).collect();
    assert_eq!(frames.len(), 1, "the clock iteration produces one frame");
    assert!(
        (frames[0].time - (time_before + 0.1)).abs() < 1e-9,
        "exactly one tick's worth of time was advanced, was {}",
        frames[0].time
    );
}

/// SIM-4: `Pause` stops the document and keeps its state.
///
/// After `Pause` the mirrored phase is `Paused` with the time reached so far;
/// later clock iterations send nothing, and a later `Run` resumes from that
/// time instead of from a recomputed wall-clock value.
#[test]
fn pause_stops_the_document_and_keeps_the_state() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    h.clock_tick();
    h.take(client);

    accepted_sim(&mut h, client, doc, SimCommand::Run);
    h.run_ticks(3);
    let inbox = h.take(client);
    assert_eq!(
        inbox.frames(doc).count(),
        3,
        "three running iterations produce three frames"
    );
    let frames: Vec<&Frame> = inbox.frames(doc).collect();
    assert!(
        (frames[2].time - 0.4).abs() < 1e-9,
        "the applying tick and three running iterations advance 0.4 s"
    );

    let paused = accepted_sim(&mut h, client, doc, SimCommand::Pause);
    assert_eq!(paused.status, DocumentStatus::Paused);
    assert!(
        (paused.time - 0.5).abs() < 1e-9,
        "`Pause` keeps the time reached so far, was {}",
        paused.time
    );

    for _ in 0..3 {
        h.clock_tick();
    }
    let inbox = h.take(client);
    assert!(
        inbox.is_empty(),
        "clock iterations send nothing while the document is paused"
    );

    accepted_sim(&mut h, client, doc, SimCommand::Run);
    h.clock_tick();
    let inbox = h.take(client);
    let frames: Vec<&Frame> = inbox.frames(doc).collect();
    assert_eq!(frames.len(), 1, "the resumed document produces one frame");
    assert!(
        (frames[0].time - 0.7).abs() < 1e-9,
        "`Run` resumes from the paused time instead of restarting, was {}",
        frames[0].time
    );
}

/// SIM-5: `Step` advances a paused document by the requested time.
///
/// `Step { seconds: 0.5 }` is accepted while paused; the nominal step size is
/// `1 / (target_tps * steps_per_tick) = 0.01 s`, so the tick that applies the
/// command and four more ticks consume exactly the requested time and produce
/// five frames. A request that is not a whole number of steps is reached exactly
/// in the tick that applies it: every nominal step is clamped to the remaining
/// request, so the mirrored `sim.time` never overshoots.
#[test]
fn step_advances_a_paused_document_by_the_requested_time() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    let step = accepted_sim(&mut h, client, doc, SimCommand::Step { seconds: 0.5 });
    assert_eq!(step.status, DocumentStatus::Paused);
    assert_eq!(step.time, 0.0, "`Step` itself advances no time");

    for iteration in 1..=4u32 {
        h.clock_tick();
        let inbox = h.take(client);
        let frames: Vec<&Frame> = inbox.frames(doc).collect();
        assert_eq!(
            frames.len(),
            1,
            "iteration {iteration} consumes ten nominal steps and sends one frame"
        );
        let expected = (f64::from(iteration) + 1.0) / 10.0;
        assert!(
            (frames[0].time - expected).abs() < 1e-9,
            "iteration {iteration}: frame time is {}, expected {expected}",
            frames[0].time
        );
    }

    for _ in 0..3 {
        h.clock_tick();
    }
    let inbox = h.take(client);
    assert!(
        inbox.is_empty(),
        "the spent paused step produces no further frame"
    );
    let sims = sims_of(&h, client, doc);
    let last = sims.last().expect("the step progress is mirrored");
    assert!(
        (last.time - 0.5).abs() < 1e-9,
        "the applying tick and four more consume the whole request, time is {}",
        last.time
    );

    // `0.055 s` is five and a half nominal steps. The tick that applies the
    // command runs the ten nominal steps, clamping each to the remaining
    // request, so the request is reached exactly instead of being rounded up to
    // a sixth nominal step.
    let step = accepted_sim(&mut h, client, doc, SimCommand::Step { seconds: 0.055 });
    assert!(
        (step.time - 0.5).abs() < 1e-9,
        "`Step` itself advances no time"
    );
    let sims = sims_of(&h, client, doc);
    let last = sims.last().expect("the consumed step is mirrored");
    assert!(
        (last.time - 0.555).abs() < 1e-12,
        "the request is reached exactly, not rounded up to a nominal step, was {}",
        last.time
    );
    assert!(
        last.time <= 0.555 + 1e-12,
        "the advance never overshoots the request, was {}",
        last.time
    );

    h.clock_tick();
    let inbox = h.take(client);
    assert!(
        inbox.is_empty(),
        "the fractional request leaves no pending time"
    );
}

/// SIM-6: `CancelStep` discards the unspent paused-step time.
///
/// After `Step { seconds: 1.0 }` and one more tick, `CancelStep` is applied and
/// the remaining pending time is dropped: later iterations stop at the accepted
/// amount, and no further frames are produced until another command arrives.
#[test]
fn cancel_step_discards_the_unconsumed_time() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    accepted_sim(&mut h, client, doc, SimCommand::Step { seconds: 1.0 });

    h.clock_tick();
    let inbox = h.take(client);
    let frames: Vec<&Frame> = inbox.frames(doc).collect();
    assert_eq!(frames.len(), 1, "the iteration consumes ten steps");
    assert!(
        (frames[0].time - 0.2).abs() < 1e-9,
        "the applying tick and one more advance 0.2 s, was {}",
        frames[0].time
    );

    let cancelled = accepted_sim(&mut h, client, doc, SimCommand::CancelStep);
    assert_eq!(cancelled.status, DocumentStatus::Paused);
    assert!(
        (cancelled.time - 0.3).abs() < 1e-9,
        "`CancelStep` keeps the accepted time, was {}",
        cancelled.time
    );

    let frames_before = frames_of(&h, client, doc);
    for _ in 0..5 {
        h.clock_tick();
    }
    let inbox = h.take(client);
    assert!(
        inbox.is_empty(),
        "the cancelled remainder produces no further frame"
    );
    assert_eq!(
        frames_of(&h, client, doc),
        frames_before,
        "no further frame is produced until another command arrives"
    );
    let last = frames_before.last().expect("the document ticked");
    assert!(
        (last.time - 0.3).abs() < 1e-9,
        "the document stops at the accepted amount, was {}",
        last.time
    );
}

/// SIM-7: simulation commands are rejected in the wrong phase or with bad
/// parameters.
///
/// `Step` while running, `Run` while running, `Pause` while paused, and `Step`
/// with `0`, a negative value, `NaN` or infinity are each rejected with the
/// stable bad-parameter code and queue no document update of their own. While
/// running, the document keeps advancing from its ticks; while paused, nothing
/// changes at all.
#[test]
fn simulation_commands_are_rejected_in_the_wrong_phase() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    accepted_sim(&mut h, client, doc, SimCommand::Run);

    // While running, a rejected command leaves the phase alone; the only `Sim`
    // deltas of its applying tick belong to the document tick.
    for command in [SimCommand::Step { seconds: 0.5 }, SimCommand::Run] {
        let request = h.simulate(client, doc, command);
        h.clock_tick();
        let inbox = h.take(client);
        let rejected = inbox
            .rejected(request)
            .expect("the command is rejected while running");
        assert_eq!(rejected.doc, Some(doc));
        assert_eq!(rejected.code, 10, "`BadParameter` is code 10");
        assert!(
            inbox
                .sims(doc)
                .all(|sim| sim.status == DocumentStatus::Running),
            "a rejected command does not change the phase"
        );
    }

    let paused = accepted_sim(&mut h, client, doc, SimCommand::Pause);
    assert_eq!(paused.status, DocumentStatus::Paused);
    let frames_before = frames_of(&h, client, doc);
    let sims_before = sims_of(&h, client, doc);
    let last = sims_before.last().expect("the paused state is mirrored");
    assert_eq!(last.status, DocumentStatus::Paused);
    assert!(last.time > 0.0, "the document ran before it was paused");

    rejected_sim(&mut h, client, doc, SimCommand::Pause);
    for seconds in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        rejected_sim(&mut h, client, doc, SimCommand::Step { seconds });
    }
    assert_eq!(
        frames_of(&h, client, doc),
        frames_before,
        "no rejected command sends a frame"
    );
    assert_eq!(
        sims_of(&h, client, doc),
        sims_before,
        "no rejected command changes the mirrored state"
    );
}

/// SIM-8: the start time of day is validated, mirrored and can be queried.
///
/// `SetStartTime { seconds }` is accepted in `[0, 86400)` and echoed as a `Sim`
/// delta; a value outside that range is rejected and leaves the state untouched.
/// The time of day wraps around midnight as `sim.time` grows, so a start at
/// 23:30 plus two hours reports 01:30.
#[test]
fn start_time_of_day_is_validated_and_mirrored() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    let start = 23.5 * 3600.0;
    let sim = accepted_sim(
        &mut h,
        client,
        doc,
        SimCommand::SetStartTime { seconds: start },
    );
    assert_eq!(sim.status, DocumentStatus::Paused);
    assert_eq!(sim.time, 0.0, "setting the start time advances no time");
    assert!(
        (sim.start_time_of_day - start).abs() < 1e-9,
        "the accepted start time is mirrored, was {}",
        sim.start_time_of_day
    );
    assert!(
        (sim.time_of_day() - start).abs() < 1e-9,
        "the time of day is the start time at time zero, was {}",
        sim.time_of_day()
    );

    for seconds in [-1.0, 86_400.0, f64::NAN] {
        rejected_sim(&mut h, client, doc, SimCommand::SetStartTime { seconds });
    }
    let sims = sims_of(&h, client, doc);
    assert_eq!(sims.len(), 1, "rejected start times produce no `Sim` delta");
    assert!(
        (sims[0].start_time_of_day - start).abs() < 1e-9,
        "a rejected start time leaves the state untouched"
    );

    // `time_of_day()` is `(start_time_of_day + time) mod 86400`, so a start just
    // before midnight plus the small advance below is the same formula as a
    // start at 23:30 plus two hours (which would need 72 000 loop iterations).
    let start = 86_399.9;
    accepted_sim(
        &mut h,
        client,
        doc,
        SimCommand::SetStartTime { seconds: start },
    );
    accepted_sim(&mut h, client, doc, SimCommand::Step { seconds: 0.2 });
    h.clock_tick();
    let inbox = h.take(client);
    assert_eq!(
        inbox.frames(doc).count(),
        1,
        "the applying tick and one more consume the two-tenths request"
    );
    let sims: Vec<&SimState> = inbox.sims(doc).collect();
    let last = sims.last().expect("the consumed step is mirrored");
    assert!(
        (last.time - 0.2).abs() < 1e-9,
        "the document advanced two-tenths of a second, was {}",
        last.time
    );
    assert!(
        (last.time_of_day() - 0.1).abs() < 1e-9,
        "23:59:59.9 plus 0.2 s wraps to after midnight, was {}",
        last.time_of_day()
    );
}

/// SIM-9: simulation progress does not mark the document dirty.
///
/// After the edit that sets `dirty` is saved, `Run`, `Pause`, `Step`,
/// `CancelStep` and `SetStartTime` produce `Sim` deltas but no `Meta` with
/// `dirty = true`; only an edit does.
#[test]
fn simulation_progress_does_not_mark_the_document_dirty() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);

    let element = create_element(&mut h, client, doc, ELEMENT_BUS, 0);
    let save = h.save(client, doc, Some("sim.ccineud"));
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
    let metas: Vec<bool> = inbox.metas(doc).map(|meta| meta.dirty).collect();
    assert_eq!(
        metas,
        vec![false],
        "the save clears the dirty flag it queued once"
    );

    accepted_sim(&mut h, client, doc, SimCommand::Run);
    accepted_sim(&mut h, client, doc, SimCommand::Pause);
    accepted_sim(&mut h, client, doc, SimCommand::Step { seconds: 0.5 });
    accepted_sim(&mut h, client, doc, SimCommand::CancelStep);
    accepted_sim(
        &mut h,
        client,
        doc,
        SimCommand::SetStartTime { seconds: 0.0 },
    );

    // Every accepted command is mirrored; the point of this case is that none
    // of them touched the tab metadata.
    let metas: Vec<Option<bool>> = sent_messages(&h, client)
        .into_iter()
        .filter_map(|message| match message {
            ServerToClient::DocumentUpdate {
                doc: target,
                update,
            } if target == doc => match update {
                DocumentDelta::Meta { dirty, .. } => Some(Some(dirty)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        metas,
        vec![Some(true), Some(false)],
        "only the edit and the save changed the metadata"
    );

    let request = h.edit(
        client,
        doc,
        vec![WorldUpdateRequest::RenameElement {
            element,
            name: Str::Static("renamed"),
        }],
    );
    h.clock_tick();
    let inbox = h.take(client);
    assert!(inbox.applied(request).is_some(), "the rename is applied");
    let metas: Vec<bool> = inbox.metas(doc).map(|meta| meta.dirty).collect();
    assert_eq!(
        metas,
        vec![true],
        "an accepted edit is what marks the document dirty"
    );
}

/// SIM-10: every ready session receives the same frames.
///
/// Two ready sessions watching the same running document receive the same
/// sequence of `Frame` values for the same iterations, and the broadcast order
/// follows ascending connection ids. This is the delivery guarantee the render
/// replica depends on.
#[test]
fn two_ready_sessions_receive_the_same_frames() {
    let mut h = Harness::new();

    let first = h.connect_ready();
    let doc = new_document(&mut h, first);
    let second = h.connect_ready();
    assert!(
        first.connection < second.connection,
        "the harness keys sessions by ascending connection ids"
    );
    // The second session was introduced to the document by its handshake, and
    // the first session received nothing for the second connection.
    assert!(h.take(first).is_empty());

    create_element(&mut h, first, doc, ELEMENT_BUS, 0);

    accepted_sim(&mut h, first, doc, SimCommand::Run);
    h.take(first);
    h.take(second);

    let mut seen_first: Vec<Frame> = Vec::new();
    for iteration in 0..5u32 {
        h.clock_tick();
        let inbox_first = h.take(first);
        let inbox_second = h.take(second);
        let frames_first: Vec<Frame> = inbox_first.frames(doc).cloned().collect();
        let frames_second: Vec<Frame> = inbox_second.frames(doc).cloned().collect();
        assert_eq!(
            frames_first.len(),
            1,
            "iteration {iteration} sends one frame per session"
        );
        assert_eq!(
            frames_first, frames_second,
            "iteration {iteration} sends the same frame to both sessions"
        );
        if let Some(previous) = seen_first.last() {
            assert!(
                frames_first[0].time >= previous.time,
                "iteration {iteration}: frame times are non-decreasing"
            );
        }
        seen_first.extend(frames_first);
    }

    let all_first = frames_of(&h, first, doc);
    let all_second = frames_of(&h, second, doc);
    assert_eq!(
        &all_first[all_first.len() - 5..],
        &all_second[all_second.len() - 5..],
        "both sessions received the same sampled frame sequence"
    );
    assert_eq!(
        &all_first[all_first.len() - 5..],
        seen_first.as_slice(),
        "no frame was lost or reordered for the first session"
    );
    assert_eq!(
        &all_second[all_second.len() - 5..],
        seen_first.as_slice(),
        "the second session received the same sampled frames"
    );
    assert_eq!(
        all_first.len(),
        all_second.len() + 1,
        "only the creation frame of the document precedes the second session"
    );
}

/// SIM-11: a clock notification inside the tick period schedules no tick.
///
/// At the default 10 tps a tick is due every 100 ms: a notification 50 ms after
/// the previous one only advances the schedule, and the one that reaches the
/// period advances exactly one tick.
#[test]
fn a_tick_needs_a_full_period() {
    let mut h = Harness::new();

    let client = h.connect_ready();
    let doc = new_document(&mut h, client);
    let sim = accepted_sim(&mut h, client, doc, SimCommand::Run);
    assert_eq!(sim.status, DocumentStatus::Running);
    h.take(client);

    h.clock_tick_after(50);
    let inbox = h.take(client);
    assert!(inbox.is_empty(), "half a period schedules no tick");

    h.clock_tick_after(50);
    let inbox = h.take(client);
    let frames: Vec<&Frame> = inbox.frames(doc).collect();
    assert_eq!(
        frames.len(),
        1,
        "reaching the period schedules exactly one tick"
    );
    assert!(
        (frames[0].time - 0.2).abs() < 1e-9,
        "the tick advances 0.1 s, was {}",
        frames[0].time
    );
}

/// The grounded-neutral workshop star generator is assembled from the built-in
/// behavior pack with exactly three external terminals and advances normally.
#[test]
fn workshop_generator_exposes_three_terminals_and_runs() {
    let mut h = Harness::new();
    let client = h.connect_ready();
    let doc = new_document(&mut h, client);
    let workshop = create_element(&mut h, client, doc, "element.generator.workshop", 0);
    let sim = accepted_sim(&mut h, client, doc, SimCommand::Run);
    assert_eq!(sim.status, DocumentStatus::Running);
    h.take(client);

    h.clock_tick();
    let inbox = h.take(client);
    let frames: Vec<&Frame> = inbox.frames(doc).collect();
    let frame = *frames.last().expect("a running tick produces a frame");
    let columns: Vec<_> = frame
        .columns
        .iter()
        .filter(|column| column.target == FrameTarget::Element(workshop))
        .collect();
    assert_eq!(columns.len(), 1, "one column for the workshop element");
    assert_eq!(columns[0].terminal_count, 3);
    assert_eq!(columns[0].values.len(), 18);
    assert!(columns[0].values.iter().all(|value| value.is_finite()));
}
