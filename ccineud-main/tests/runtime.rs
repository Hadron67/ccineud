//! Protocol-level tests of the composition root.
//!
//! These drive `Game` exactly like the real main loop: encoded inbound frames,
//! virtual clock ticks and decoded outbound frames. Nothing here reaches into
//! the model except through the documented read-only accessors.

use ccineud_common::proto::{self, DocState, FileKind, MainMsg, RenderMsg};
use ccineud_common::registry::{Key, Registry};
use ccineud_lib::headless::Headless;
use ccineud_lib::message::Message;
use ccineud_lib::runtime::main::{Flow, MainConfig};
use ccineud_main::runtime::{BuildInfo, FixedContent, Game, GameConfig, GameEnv};

struct Fixture {
    headless: Headless,
    game: Game,
    seq: u32,
    messages: Vec<MainMsg>,
}

impl Fixture {
    fn new() -> Fixture {
        let registry = ccineud_common::content::build();
        // Keep a copy for lookups before handing the registry to the game.
        let game = Game::with_env(GameEnv {
            content: Box::new(FixedContent::new(registry)),
            config: GameConfig::default(),
            build: BuildInfo::default(),
        });
        Fixture {
            headless: Headless::new(MainConfig::new("ccineud-main-test")),
            game,
            seq: 0,
            messages: Vec::new(),
        }
    }

    fn send(&mut self, message: RenderMsg) {
        self.seq += 1;
        let bytes = proto::encode_render(&message, self.seq);
        self.headless.push_message(Message::new(bytes));
    }

    fn tick(&mut self) {
        self.headless.set_clock(0.0, 1.0 / 60.0);
        let flow = self.headless.tick(&mut self.game);
        assert_eq!(flow, Flow::Continue);
        for message in self.headless.take_to_render() {
            let (_, decoded) = proto::decode_main(message.as_bytes()).expect("decodes");
            self.messages.push(decoded);
        }
    }

    fn take(&mut self) -> Vec<MainMsg> {
        std::mem::take(&mut self.messages)
    }

    fn boot(&mut self) {
        self.send(RenderMsg::Ready {
            proto: proto::PROTO,
        });
        // The first tick sends `Welcome`; the `files`/`settings` reads complete
        // on the next tick, which is when the workspace is announced.
        for _ in 0..3 {
            self.tick();
            if !matches!(self.game.mode(), ccineud_main::runtime::AppMode::Boot) {
                break;
            }
        }
        let messages = self.take();
        assert!(
            matches!(messages.first(), Some(MainMsg::Welcome { .. })),
            "the first message is Welcome: {messages:?}"
        );
        assert!(messages
            .iter()
            .any(|m| matches!(m, MainMsg::RegistryMeta { .. })));
        assert!(messages.iter().any(|m| matches!(
            m,
            MainMsg::Workspace { docs, active } if docs.is_empty() && active.is_none()
        )));
        assert!(matches!(
            self.game.mode(),
            ccineud_main::runtime::AppMode::Workspace
        ));
    }
}

fn preset(registry: &Registry, key: &str) -> ccineud_util::Id<ccineud_common::registry::MapPreset> {
    ccineud_util::Id::new(
        registry
            .map_presets
            .iter()
            .position(|preset| preset.key == Key::new(key))
            .expect("preset") as u32,
    )
}

#[test]
fn boot_sends_welcome_registry_and_an_empty_workspace() {
    let mut fixture = Fixture::new();
    fixture.boot();
}

#[test]
fn boot_rejects_messages_before_the_handshake() {
    let mut fixture = Fixture::new();
    // A new-file request in `Boot` is answered with `NotReady`.
    fixture.send(RenderMsg::FileCmd {
        req: 1,
        op: proto::FileOp::ListFiles { kind: None },
    });
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|m| matches!(
        m,
        MainMsg::FileResult {
            req: 1,
            result: Err(proto::ErrorCode::NOT_READY),
            ..
        }
    )));
}

#[test]
fn a_new_file_becomes_a_running_document() {
    let mut fixture = Fixture::new();
    fixture.boot();
    let registry = fixture.game.registry().expect("registry").clone();
    let map = preset(&registry, "preset.example");
    fixture.send(RenderMsg::FileCmd {
        req: 2,
        op: proto::FileOp::New {
            kind: FileKind::Save,
            map,
            load_level: 1.0,
            start_of_day: 6.0 * 3600.0,
        },
    });
    // New file construction takes a few ticks (generate, assemble, load).
    let mut running = false;
    let mut world = None;
    let mut ok = false;
    for _ in 0..8 {
        fixture.tick();
        let messages = fixture.take();
        for message in &messages {
            match message {
                MainMsg::SessionState { state, .. } => {
                    if *state == DocState::Running {
                        running = true;
                    }
                }
                MainMsg::FileResult { req: 2, result, .. } => {
                    assert_eq!(*result, Ok(()));
                    ok = true;
                }
                MainMsg::WorldFull {
                    elements, lines, ..
                } => {
                    world = Some((elements.len(), lines.len()));
                }
                _ => {}
            }
        }
        if running && world.is_some() && ok {
            break;
        }
    }
    assert!(running, "the document reaches Running");
    assert!(ok, "the new-file request is acknowledged");
    let (elements, lines) = world.expect("WorldFull arrives");
    // generator, bus, breaker, transformer, load, grounding grid
    assert_eq!(elements, 6);
    // three phases on each of the four links, the neutral, the bus ground and
    // the generator neutral
    assert_eq!(lines, 15);

    let ids = fixture.game.workspace().ids();
    assert_eq!(ids.len(), 1);
    let document = fixture.game.workspace().get(ids[0]).expect("document");
    assert_eq!(document.state, DocState::Running);
    assert!(!document.dirty());
    assert_eq!(fixture.game.workspace().active(), Some(ids[0]));

    let session = fixture.game.session(ids[0]).expect("session");
    assert_eq!(session.world.model.seed, ccineud_main_seed(ids[0]));
    // The transformer's three windings and neutral resistor reached the core.
    assert!(session.world.sim.core.netlist().element_count() >= 4);
}

/// Duplicates the documented deterministic seed derivation (splitmix64 of the
/// document id) so the test pins it down.
fn ccineud_main_seed(doc: proto::DocId) -> u64 {
    let mut z = doc.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[test]
fn an_empty_preset_world_has_no_objects() {
    let mut fixture = Fixture::new();
    fixture.boot();
    let registry = fixture.game.registry().expect("registry").clone();
    let map = preset(&registry, "preset.empty");
    fixture.send(RenderMsg::FileCmd {
        req: 3,
        op: proto::FileOp::New {
            kind: FileKind::Save,
            map,
            load_level: 1.5,
            start_of_day: 0.0,
        },
    });
    let mut world = None;
    for _ in 0..8 {
        fixture.tick();
        for message in fixture.take() {
            if let MainMsg::WorldFull {
                elements,
                lines,
                props,
                pins,
                ..
            } = message
            {
                world = Some((elements.len(), lines.len(), props.len(), pins.len()));
            }
        }
        if world.is_some() {
            break;
        }
    }
    assert_eq!(world, Some((0, 0, 0, 0)));
    let ids = fixture.game.workspace().ids();
    let session = fixture.game.session(ids[0]).expect("session");
    assert_eq!(session.world.run.load_level, 1.5);
    assert_eq!(session.world.model.next_obj, 0);
}

#[test]
fn an_unknown_scene_preset_is_rejected_without_a_tab() {
    let mut fixture = Fixture::new();
    fixture.boot();
    fixture.send(RenderMsg::FileCmd {
        req: 4,
        op: proto::FileOp::New {
            kind: FileKind::Save,
            map: ccineud_util::Id::new(999),
            load_level: 1.0,
            start_of_day: 0.0,
        },
    });
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|m| matches!(
        m,
        MainMsg::FileResult {
            req: 4,
            result: Err(proto::ErrorCode::UNKNOWN_MAP_PRESET),
            ..
        }
    )));
    assert!(fixture.game.workspace().is_empty());
}

#[test]
fn invalid_new_file_parameters_are_rejected() {
    let mut fixture = Fixture::new();
    fixture.boot();
    let registry = fixture.game.registry().expect("registry").clone();
    let map = preset(&registry, "preset.empty");
    for (req, load_level, start_of_day) in [(5, 0.1, 0.0), (6, 1.0, 90000.0)] {
        fixture.send(RenderMsg::FileCmd {
            req,
            op: proto::FileOp::New {
                kind: FileKind::Save,
                map,
                load_level,
                start_of_day,
            },
        });
        fixture.tick();
        let messages = fixture.take();
        assert!(messages.iter().any(|m| matches!(
            m,
            MainMsg::FileResult { req: r, result: Err(proto::ErrorCode::INVALID_NEW_FILE_PARAM), .. } if *r == req
        )));
    }
    assert!(fixture.game.workspace().is_empty());
}

#[test]
fn closing_a_clean_document_moves_the_active_tab() {
    let mut fixture = Fixture::new();
    fixture.boot();
    let registry = fixture.game.registry().expect("registry").clone();
    let map = preset(&registry, "preset.empty");
    for req in [7, 8] {
        fixture.send(RenderMsg::FileCmd {
            req,
            op: proto::FileOp::New {
                kind: FileKind::Save,
                map,
                load_level: 1.0,
                start_of_day: 0.0,
            },
        });
    }
    for _ in 0..10 {
        fixture.tick();
        fixture.take();
        if fixture.game.workspace().len() == 2
            && fixture
                .game
                .workspace()
                .iter()
                .all(|(_, doc)| doc.state == DocState::Running)
        {
            break;
        }
    }
    let ids = fixture.game.workspace().ids();
    assert_eq!(ids.len(), 2);
    let second = ids[1];
    fixture.send(RenderMsg::FileCmd {
        req: 9,
        op: proto::FileOp::Close {
            doc: second,
            save: false,
        },
    });
    fixture.tick();
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|m| matches!(
        m,
        MainMsg::FileResult {
            req: 9,
            result: Ok(()),
            ..
        }
    )));
    assert_eq!(fixture.game.workspace().ids(), vec![ids[0]]);
    assert_eq!(fixture.game.workspace().active(), Some(ids[0]));
}

#[test]
fn object_ids_are_process_wide_and_monotonic() {
    let mut fixture = Fixture::new();
    fixture.boot();
    let registry = fixture.game.registry().expect("registry").clone();
    let map = preset(&registry, "preset.example");
    for req in [11, 12] {
        fixture.send(RenderMsg::FileCmd {
            req,
            op: proto::FileOp::New {
                kind: FileKind::Save,
                map,
                load_level: 1.0,
                start_of_day: 0.0,
            },
        });
    }
    for _ in 0..16 {
        fixture.tick();
        fixture.take();
        if fixture
            .game
            .workspace()
            .iter()
            .filter(|(_, doc)| doc.state == DocState::Running)
            .count()
            == 2
        {
            break;
        }
    }
    let ids = fixture.game.workspace().ids();
    assert_eq!(ids.len(), 2);
    let first = fixture.game.session(ids[0]).expect("first");
    let second = fixture.game.session(ids[1]).expect("second");
    assert!(first.world.model.next_obj > 0);
    assert_eq!(
        second.world.model.next_obj - first.world.model.next_obj,
        first.world.model.next_obj
    );
    let first_max = first.world.model.objects.keys().map(|id| id.0).max();
    let second_min = second.world.model.objects.keys().map(|id| id.0).min();
    assert!(first_max.is_some() && second_min.is_some());
    assert!(second_min > first_max);
    assert!(fixture.game.next_obj() >= second.world.model.next_obj);
}

#[test]
fn settings_round_trip_through_storage() {
    let mut fixture = Fixture::new();
    fixture.boot();
    fixture.send(RenderMsg::SaveSettings {
        blob: b"ui-blob".to_vec(),
    });
    fixture.tick();
    fixture.tick();
    fixture.take();
    assert_eq!(fixture.game.settings().ui_blob, b"ui-blob");

    // A fresh game reads the same bytes back on boot.
    let mut second = Fixture::new();
    let bytes = fixture
        .headless
        .storage()
        .get("settings")
        .expect("settings written")
        .to_vec();
    second
        .headless
        .storage_mut()
        .inject("settings", &bytes)
        .unwrap();
    second.boot();
    assert_eq!(second.game.settings().ui_blob, b"ui-blob");
}

#[test]
fn quitting_with_a_clean_workspace_exits_without_a_result() {
    let mut fixture = Fixture::new();
    fixture.boot();
    fixture.send(RenderMsg::FileCmd {
        req: 10,
        op: proto::FileOp::Quit { force: false },
    });
    fixture.headless.set_clock(0.0, 1.0 / 60.0);
    let flow = fixture.headless.tick(&mut fixture.game);
    assert_eq!(flow, Flow::Exit);
    let messages = fixture.take();
    assert!(!messages
        .iter()
        .any(|m| matches!(m, MainMsg::FileResult { req: 10, .. })));
}

// ---------------------------------------------------------------------------
// editing through the protocol
// ---------------------------------------------------------------------------

fn def_of(registry: &Registry, key: &str) -> ccineud_util::Id<ccineud_common::registry::ElementDef> {
    *registry
        .by_key
        .get(&Key::new(key))
        .unwrap_or_else(|| panic!("{key}"))
}

fn place_op(
    registry: &Registry,
    def: ccineud_util::Id<ccineud_common::registry::ElementDef>,
    map: ccineud_common::registry::TileRect,
    diagram: Option<(ccineud_common::registry::DiagramPos, u8)>,
) -> proto::CmdOp {
    let preset = registry
        .element_def(def)
        .expect("definition")
        .presets
        .first()
        .expect("preset")
        .clone();
    proto::CmdOp::Place {
        def,
        preset: 0,
        diagram,
        map: (map, 0),
        dims: preset.dims,
        params: preset.params,
        states: preset.states,
        group: None,
        name: String::new(),
    }
}

/// Creates a document and drains the construction messages; returns its id.
fn new_document(fixture: &mut Fixture, req: u32, preset_key: &str) -> proto::DocId {
    let registry = fixture.game.registry().expect("registry").clone();
    let map = preset(&registry, preset_key);
    fixture.send(RenderMsg::FileCmd {
        req,
        op: proto::FileOp::New {
            kind: FileKind::Save,
            map,
            load_level: 1.0,
            start_of_day: 0.0,
        },
    });
    for _ in 0..8 {
        fixture.tick();
        let messages = fixture.take();
        if messages
            .iter()
            .any(|message| matches!(message, MainMsg::SessionState { state: DocState::Running, .. }))
        {
            break;
        }
    }
    fixture.game.workspace().ids()[0]
}

#[test]
fn an_edit_batch_is_acknowledged_with_a_world_delta() {
    let mut fixture = Fixture::new();
    fixture.boot();
    let doc = new_document(&mut fixture, 20, "preset.empty");
    let registry = fixture.game.registry().expect("registry").clone();
    let bus = def_of(&registry, "element.bus");
    let op = place_op(
        &registry,
        bus,
        ccineud_common::registry::TileRect::new(100, 100, 8, 2),
        Some((ccineud_common::registry::DiagramPos::new(0, 0), 0)),
    );
    fixture.send(RenderMsg::Cmd {
        doc,
        req: 30,
        ops: vec![op.clone()],
    });
    fixture.tick();
    let messages = fixture.take();
    let ack = messages
        .iter()
        .find_map(|message| match message {
            MainMsg::Ack {
                doc: ack_doc,
                req,
                created,
                error,
            } if *ack_doc == doc && *req == 30 => Some((created.clone(), *error)),
            _ => None,
        })
        .expect("ack");
    assert!(ack.1.is_none(), "the placement succeeds");
    assert_eq!(ack.0.len(), 4, "the element and its three pins");
    let delta = messages
        .iter()
        .find_map(|message| match message {
            MainMsg::WorldDelta {
                doc: delta_doc,
                ops,
                ..
            } if *delta_doc == doc => Some(ops.clone()),
            _ => None,
        })
        .expect("world delta");
    assert_eq!(delta.len(), 4);
    assert!(delta
        .iter()
        .all(|op| op.op == proto::Op::Add && op.payload.is_some()));
    let document = fixture.game.workspace().get(doc).expect("document");
    assert!(document.dirty());
    let session = fixture.game.session(doc).expect("session");
    assert_eq!(session.world.model.counts().0, 1);
    let version = session.world.model.version;

    // Undo is another batch: one removal delta, no created objects.
    fixture.send(RenderMsg::Cmd {
        doc,
        req: 31,
        ops: vec![proto::CmdOp::Undo { count: 1 }],
    });
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|message| matches!(
        message,
        MainMsg::Ack { doc: ack_doc, req: 31, error: None, .. } if *ack_doc == doc
    )));
    let delta = messages
        .iter()
        .find_map(|message| match message {
            MainMsg::WorldDelta {
                doc: delta_doc,
                ops,
                ..
            } if *delta_doc == doc => Some(ops.clone()),
            _ => None,
        })
        .expect("undo delta");
    assert_eq!(delta.len(), 4);
    assert!(delta.iter().all(|op| op.op == proto::Op::Remove));
    let session = fixture.game.session(doc).expect("session");
    assert_eq!(session.world.model.counts().0, 0);
    assert_eq!(session.world.model.version, version + 1);
}

#[test]
fn editing_an_unknown_or_loading_document_is_rejected() {
    let mut fixture = Fixture::new();
    fixture.boot();
    fixture.send(RenderMsg::Cmd {
        doc: proto::DocId(999),
        req: 40,
        ops: vec![proto::CmdOp::Undo { count: 1 }],
    });
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|message| matches!(
        message,
        MainMsg::Ack { req: 40, error: Some(error), .. } if error.code == proto::ErrorCode::UNKNOWN_DOC
    )));

    // A loading document answers `NotLoaded`.
    let registry = fixture.game.registry().expect("registry").clone();
    let map = preset(&registry, "preset.empty");
    fixture.send(RenderMsg::FileCmd {
        req: 41,
        op: proto::FileOp::New {
            kind: FileKind::Save,
            map,
            load_level: 1.0,
            start_of_day: 0.0,
        },
    });
    fixture.tick();
    let doc = fixture.game.workspace().ids()[0];
    fixture.send(RenderMsg::Cmd {
        doc,
        req: 42,
        ops: vec![proto::CmdOp::Undo { count: 1 }],
    });
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|message| matches!(
        message,
        MainMsg::Ack { req: 42, error: Some(error), .. } if error.code == proto::ErrorCode::NOT_LOADED
    )));
}

#[test]
fn runtime_operations_write_states_without_undo_entries() {
    let mut fixture = Fixture::new();
    fixture.boot();
    let doc = new_document(&mut fixture, 50, "preset.example");
    let registry = fixture.game.registry().expect("registry").clone();
    let breaker_def = def_of(&registry, "element.breaker");
    let breaker = {
        let session = fixture.game.session(doc).expect("session");
        let mut found = None;
        for (handle, element) in session.world.model.elements() {
            if element.def == breaker_def {
                found = Some(handle);
            }
        }
        let handle = found.expect("the example scene has a breaker");
        session.world.model.element_id(handle).expect("object id")
    };
    let version = fixture.game.session(doc).expect("session").world.model.version;
    fixture.send(RenderMsg::Ops {
        doc,
        req: 60,
        ops: vec![proto::RuntimeOp::SetState {
            obj: breaker,
            slot: 0,
            value: ccineud_common::registry::StateValue::Bool(false),
        }],
    });
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|message| matches!(
        message,
        MainMsg::Ack { req: 60, error: None, created, .. } if created.is_empty()
    )));
    let delta = messages
        .iter()
        .find_map(|message| match message {
            MainMsg::WorldDelta { doc: delta_doc, ops, .. } if *delta_doc == doc => Some(ops.clone()),
            _ => None,
        })
        .expect("state write delta");
    assert_eq!(delta.len(), 1);
    assert_eq!(delta[0].op, proto::Op::Update);
    let session = fixture.game.session(doc).expect("session");
    assert_eq!(session.world.model.version, version + 1);
    assert_eq!(session.world.run.undo.depth(), 0);

    // Invalid speed is rejected without changing the run state.
    fixture.send(RenderMsg::Ops {
        doc,
        req: 61,
        ops: vec![proto::RuntimeOp::SetSpeed { speed: 7 }],
    });
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|message| matches!(
        message,
        MainMsg::Ack { req: 61, error: Some(error), .. } if error.code == proto::ErrorCode::BAD_REQUEST
    )));
    assert_eq!(fixture.game.session(doc).expect("session").world.run.speed, 1);
}

#[test]
fn duplicate_and_out_of_order_request_numbers_are_rejected() {
    let mut fixture = Fixture::new();
    fixture.boot();
    let doc = new_document(&mut fixture, 70, "preset.empty");
    let registry = fixture.game.registry().expect("registry").clone();
    let bus = def_of(&registry, "element.bus");
    let op = place_op(
        &registry,
        bus,
        ccineud_common::registry::TileRect::new(200, 200, 8, 2),
        Some((ccineud_common::registry::DiagramPos::new(0, 0), 0)),
    );

    // One accepted request.
    fixture.send(RenderMsg::Cmd {
        doc,
        req: 71,
        ops: vec![op.clone()],
    });
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|message| matches!(
        message,
        MainMsg::Ack { req: 71, error: None, .. }
    )));
    let version = fixture
        .game
        .session(doc)
        .expect("session")
        .world
        .model
        .version;

    // The same number again is rejected and never reaches the model.
    fixture.send(RenderMsg::Cmd {
        doc,
        req: 71,
        ops: vec![op.clone()],
    });
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|message| matches!(
        message,
        MainMsg::Ack { req: 71, error: Some(error), .. } if error.code == proto::ErrorCode::BAD_REQUEST
    )));
    assert_eq!(
        fixture
            .game
            .session(doc)
            .expect("session")
            .world
            .model
            .version,
        version,
        "a duplicate request number changed the model"
    );

    // A number from the past is out of order.
    fixture.send(RenderMsg::Cmd {
        doc,
        req: 70,
        ops: vec![op],
    });
    fixture.tick();
    let messages = fixture.take();
    assert!(messages.iter().any(|message| matches!(
        message,
        MainMsg::Ack { req: 70, error: Some(error), .. } if error.code == proto::ErrorCode::BAD_REQUEST
    )));
}
