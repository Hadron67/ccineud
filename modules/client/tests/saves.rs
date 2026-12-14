//! End-to-end tests of the welcome save list and document saves.
//!
//! The host records the bytes the client sends and the text it draws; the
//! client decodes encoded `ServerToClient` messages, drives its widget tree
//! through real pointer clicks and encodes the requests those clicks produce.

use ccineud_client::gfx::{Mat4, Primitive, RenderApi, TextRun, Vertex, Viewport};
use ccineud_client::host::{ClientEvent, ClientHost, CursorIcon};
use ccineud_client::input::InputEvent;
use ccineud_client::resources::builtin_pack;
use ccineud_client::Client;
use ccineud_common::content::{BuiltinContent, ContentSource};
use ccineud_common::proto::buffer::ChannelBuffer;
use ccineud_common::proto::c2s::{ClientToServer, WorkspaceCommand};
use ccineud_common::proto::s2c::{CommandResult, SaveOutcome, ServerToClient};
use ccineud_common::proto::{ContentPackInfo, PresetInfo, RequestId};
use ccineud_common::registry::RegistryKey;
use ccineud_common::world::terrain::Terrain;
use ccineud_common::world::{DocId, SimState};
use ccineud_ui::TextMetrics;
use ccineud_util::input::{Modifiers, PointerButton};
use ccineud_util::math::{Rect, Rgba, Vec2};
use ccineud_util::str::Str;

/// A host that records drawing text and the outgoing protocol bytes.
#[derive(Default)]
struct RecordingHost {
    texts: Vec<String>,
    sent: Vec<u8>,
}

impl TextMetrics for RecordingHost {
    fn measure(&self, text: &str, size: f32) -> ccineud_ui::Size {
        ccineud_ui::Size {
            w: text.chars().count() as f32 * size * 0.5,
            h: size,
        }
    }
}

impl RenderApi for RecordingHost {
    fn clear(&mut self, _color: Rgba) {}

    fn set_transform(&mut self, _transform: &Mat4) {}

    fn set_depth_test(&mut self, _enabled: bool) {}

    fn set_scissor(&mut self, _rect: Option<Rect>) {}

    fn draw(&mut self, _primitive: Primitive, _vertices: &[Vertex]) {}

    fn draw_text(&mut self, text: &TextRun<'_>) {
        self.texts.push(text.text.to_owned());
    }
}

impl ClientHost for RecordingHost {
    fn begin_frame(&mut self, _viewport: Viewport) {}

    fn end_frame(&mut self) {}

    fn send(&mut self, frame: &[u8]) {
        self.sent.extend_from_slice(frame);
    }

    fn set_cursor(&mut self, _cursor: CursorIcon) {}
}

fn resized() -> ClientEvent {
    ClientEvent::Resized(Viewport {
        width: 800.0,
        height: 600.0,
        scale: 1.0,
    })
}

fn message(message: ServerToClient) -> ClientEvent {
    let mut buffer = ChannelBuffer::new();
    buffer.write(message).expect("the test message encodes");
    ClientEvent::Message {
        frame: buffer.take_outbox().into_boxed_slice(),
    }
}

fn press(pos: Vec2<f32>) -> ClientEvent {
    ClientEvent::Input(InputEvent::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    })
}

fn drain(host: &mut RecordingHost) -> Vec<ClientToServer> {
    let bytes = core::mem::take(&mut host.sent);
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut buffer = ChannelBuffer::new();
    buffer
        .on_data::<ClientToServer>(&bytes)
        .expect("the client stream decodes")
}

fn ready(client: &mut Client, host: &mut RecordingHost) -> RequestId {
    client.main_loop(host, vec![resized(), ClientEvent::Connected]);
    client.main_loop(host, vec![message(ServerToClient::Welcome)]);
    let messages = drain(host);
    messages
        .iter()
        .find_map(|message| match message {
            ClientToServer::ListSaves { request } => Some(*request),
            _ => None,
        })
        .expect("welcome requests the save list")
}

fn flat_presets() -> Vec<PresetInfo> {
    vec![
        PresetInfo {
            key: "preset.flat".into(),
            name: RegistryKey::from_lit("l10n.preset.flat.name"),
            tile_size_m: 10.0,
        },
        PresetInfo {
            key: "preset.hills".into(),
            name: RegistryKey::from_lit("l10n.preset.hills.name"),
            tile_size_m: 20.0,
        },
    ]
}

#[test]
fn the_welcome_list_shows_file_names_and_opens_the_clicked_path() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(builtin_pack());
    let list_id = ready(&mut client, &mut host);

    host.texts.clear();
    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::SaveList {
                request: list_id,
                paths: vec!["saves/alpha.ce".to_owned(), "saves/beta-2.ce".to_owned()],
                error: None,
            }),
            resized(),
        ],
    );
    assert!(host.texts.iter().any(|text| text == "alpha"));
    assert!(host.texts.iter().any(|text| text == "beta-2"));
    assert!(!host.texts.iter().any(|text| text == "暂无存档"));
    assert!(
        drain(&mut host).is_empty(),
        "showing the list sends no request"
    );

    client.main_loop(&mut host, vec![resized(), press(Vec2::new(400.0, 320.0))]);
    let open_request = drain(&mut host)
        .iter()
        .find_map(|message| match message {
            ClientToServer::OpenDocument { request, path } => {
                assert_eq!(path.as_ref(), "saves/beta-2.ce");
                Some(*request)
            }
            _ => None,
        })
        .expect("the clicked entry sends its exact path");

    let pack = BuiltinContent.build().expect("the built-in content builds");
    let doc = DocId::new(1);
    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::NewDocument {
                doc,
                behavior: pack,
                terrain: Terrain::default(),
                sim: SimState::new(),
                title: Str::Static("beta-2"),
                path: Some(Str::Static("saves/beta-2.ce")),
                dirty: false,
            }),
            message(ServerToClient::CommandResult {
                request: open_request,
                result: CommandResult::Applied {
                    doc: Some(doc),
                    created: Vec::new(),
                },
            }),
            resized(),
        ],
    );
    let sent = drain(&mut host);
    assert!(
        sent.iter()
            .all(|message| !matches!(message, ClientToServer::Save { .. })),
        "an opened document is not auto-saved"
    );
    client.main_loop(&mut host, vec![resized()]);
    assert!(
        drain(&mut host).is_empty(),
        "no save follows on later frames either"
    );
}

#[test]
fn a_failed_open_shows_a_message_and_refreshes_the_list() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(builtin_pack());
    let list_id = ready(&mut client, &mut host);
    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::SaveList {
                request: list_id,
                paths: vec!["saves/gone.ce".to_owned()],
                error: None,
            }),
            resized(),
        ],
    );
    assert!(host.texts.iter().any(|text| text == "gone"));
    let _ = drain(&mut host);

    client.main_loop(&mut host, vec![resized(), press(Vec2::new(400.0, 290.0))]);
    let open_request = drain(&mut host)
        .iter()
        .find_map(|message| match message {
            ClientToServer::OpenDocument { request, path } => {
                assert_eq!(path.as_ref(), "saves/gone.ce");
                Some(*request)
            }
            _ => None,
        })
        .expect("the entry opens its exact path");

    host.texts.clear();
    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::OpenFailed {
                request: open_request,
                path: "saves/gone.ce".into(),
                code: 1,
                message: "not found".into(),
            }),
            resized(),
        ],
    );
    assert!(host.texts.iter().any(|text| text == "not found"));
    assert!(
        !host.texts.iter().any(|text| text == "视图"),
        "no game tab is created"
    );
    let sent = drain(&mut host);
    let refresh_id = sent
        .iter()
        .find_map(|message| match message {
            ClientToServer::ListSaves { request } => Some(*request),
            _ => None,
        })
        .expect("the failed open refreshes the list");

    host.texts.clear();
    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::SaveList {
                request: refresh_id,
                paths: Vec::new(),
                error: None,
            }),
            resized(),
        ],
    );
    assert!(!host.texts.iter().any(|text| text == "gone"));
    assert!(host.texts.iter().any(|text| text == "暂无存档"));
    assert!(drain(&mut host).is_empty());
}

#[test]
fn a_new_document_is_auto_saved_and_retried_after_a_failed_first_save() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(builtin_pack());
    let list_id = ready(&mut client, &mut host);

    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::SaveList {
                request: list_id,
                paths: Vec::new(),
                error: None,
            }),
            message(ServerToClient::ContentCatalog {
                packs: vec![ContentPackInfo {
                    name: "base".into(),
                    default_preset: Some("preset.flat".into()),
                }],
            }),
            resized(),
            ClientEvent::Clock { now_millis: 1 },
        ],
    );
    assert!(drain(&mut host).is_empty());

    // The new-document button of the welcome card.
    client.main_loop(&mut host, vec![resized(), press(Vec2::new(400.0, 252.0))]);
    client.main_loop(&mut host, vec![resized()]);
    let preset_request = drain(&mut host)
        .iter()
        .find_map(|message| match message {
            ClientToServer::ListPresets { request, pack } => {
                assert_eq!(pack.as_ref(), "base");
                Some(*request)
            }
            _ => None,
        })
        .expect("opening the form requests the presets");

    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::PresetList {
                request: preset_request,
                pack: "base".into(),
                presets: flat_presets(),
                error: None,
            }),
            resized(),
        ],
    );
    assert!(drain(&mut host).is_empty());

    // The confirm button of the new-document dialog.
    client.main_loop(&mut host, vec![resized(), press(Vec2::new(400.0, 291.0))]);
    let new_request = drain(&mut host)
        .iter()
        .find_map(|message| match message {
            ClientToServer::Command {
                request,
                command: WorkspaceCommand::NewDocument { .. },
            } => Some(*request),
            _ => None,
        })
        .expect("confirming sends NewDocument");

    let pack = BuiltinContent.build().expect("the built-in content builds");
    let doc = DocId::new(1);
    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::NewDocument {
                doc,
                behavior: pack,
                terrain: Terrain::default(),
                sim: SimState::new(),
                title: Str::Static("doc"),
                path: None,
                dirty: false,
            }),
            message(ServerToClient::CommandResult {
                request: new_request,
                result: CommandResult::Applied {
                    doc: Some(doc),
                    created: Vec::new(),
                },
            }),
            resized(),
        ],
    );
    let save_request = drain(&mut host)
        .iter()
        .find_map(|message| match message {
            ClientToServer::Save {
                request,
                doc: target,
                path,
            } => {
                assert_eq!(*target, doc);
                assert!(path.is_none());
                Some(*request)
            }
            _ => None,
        })
        .expect("a new document is auto-saved without a path");

    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::Saved {
                request: save_request,
                doc,
                outcome: SaveOutcome {
                    ok: false,
                    code: 2,
                    path: None,
                    message: Some("disk full".into()),
                },
            }),
            resized(),
        ],
    );
    assert!(host.texts.iter().any(|text| text == "disk full"));
    let sent = drain(&mut host);
    assert!(
        sent.iter()
            .all(|message| !matches!(message, ClientToServer::Save { .. })),
        "a failed save is not retried automatically"
    );

    // Close the message dialog, then click the toolbar save button.
    client.main_loop(&mut host, vec![resized(), press(Vec2::new(400.0, 277.0))]);
    assert!(drain(&mut host).is_empty());
    client.main_loop(&mut host, vec![resized()]);
    assert!(drain(&mut host).is_empty());
    client.main_loop(&mut host, vec![resized(), press(Vec2::new(19.0, 39.0))]);
    let retry = drain(&mut host)
        .iter()
        .find_map(|message| match message {
            ClientToServer::Save {
                request,
                doc: target,
                path,
            } => {
                assert_eq!(*target, doc);
                assert!(path.is_none());
                Some(*request)
            }
            _ => None,
        })
        .expect("the save button retries the pathless save");
    assert_ne!(retry, save_request, "the retry is a new request");
}

#[test]
fn list_refreshes_are_merged_while_one_request_is_in_flight() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(builtin_pack());
    let list_id = ready(&mut client, &mut host);

    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::Saved {
                request: RequestId::new(99),
                doc: DocId::new(1),
                outcome: SaveOutcome {
                    ok: true,
                    code: 0,
                    path: Some("saves/a.ce".into()),
                    message: None,
                },
            }),
            resized(),
        ],
    );
    assert!(
        drain(&mut host).is_empty(),
        "no second list request while one is pending"
    );

    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::SaveList {
                request: list_id,
                paths: vec!["saves/a.ce".to_owned()],
                error: None,
            }),
            resized(),
        ],
    );
    let refresh_id = drain(&mut host)
        .iter()
        .find_map(|message| match message {
            ClientToServer::ListSaves { request } => Some(*request),
            _ => None,
        })
        .expect("the merged refresh is sent after the reply");

    client.main_loop(
        &mut host,
        vec![
            message(ServerToClient::SaveList {
                request: refresh_id,
                paths: vec!["saves/a.ce".to_owned()],
                error: None,
            }),
            resized(),
        ],
    );
    assert!(
        drain(&mut host).is_empty(),
        "the refreshed reply sends no third request"
    );
}
