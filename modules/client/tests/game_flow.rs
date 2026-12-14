//! End-to-end frame tests of a document session.
//!
//! The host only records the drawing calls; the client decodes encoded
//! `ServerToClient` frames, mirrors them into a `GameScreen`, draws it and
//! encodes the requests its input produces. This is the executable form of the
//! "新建 → 看 → 放" loop of the rendering plan.

use ccineud_client::gfx::{Mat4, Primitive, RenderApi, TextRun, Vertex, Viewport};
use ccineud_client::host::{ClientEvent, ClientHost, CursorIcon};
use ccineud_client::input::InputEvent;
use ccineud_client::resources::builtin_pack;
use ccineud_client::Client;
use ccineud_common::content::{BuiltinContent, ContentSource};
use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
use ccineud_common::proto::buffer::ChannelBuffer;
use ccineud_common::proto::element::WorldUpdate;
use ccineud_common::proto::s2c::{DocumentDelta, ServerToClient};
use ccineud_common::proto::{ContentPackInfo, ObjId};
use ccineud_common::registry::{BehaviorPack, RegistryKey};
use ccineud_common::world::terrain::Terrain;
use ccineud_common::world::{DocId, SimState, World};
use ccineud_ui::TextMetrics;
use ccineud_util::input::{Modifiers, PointerButton};
use ccineud_util::math::{Rect, Rgba, Vec2};
use ccineud_util::str::Str;

/// A host that records the drawing calls of one frame.
#[derive(Default)]
struct RecordingHost {
    draws: usize,
    texts: Vec<String>,
    depths: Vec<bool>,
    sent: Vec<usize>,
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

    fn set_depth_test(&mut self, enabled: bool) {
        self.depths.push(enabled);
    }

    fn set_scissor(&mut self, _rect: Option<Rect>) {}

    fn draw(&mut self, _primitive: Primitive, vertices: &[Vertex]) {
        if !vertices.is_empty() {
            self.draws += 1;
        }
    }

    fn draw_text(&mut self, text: &TextRun<'_>) {
        self.texts.push(text.text.to_owned());
    }
}

impl ClientHost for RecordingHost {
    fn begin_frame(&mut self, _viewport: Viewport) {}

    fn end_frame(&mut self) {}

    fn send(&mut self, frame: &[u8]) {
        self.sent.push(frame.len());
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

/// The first behavior pack plus a generated terrain and two placed objects.
fn document() -> (BehaviorPack, Terrain, Vec<ServerToClient>) {
    let pack = BuiltinContent.build().expect("the built-in content builds");
    let mut world = World::new(pack.clone());
    let preset = pack
        .map_preset
        .resolve(&RegistryKey::from_lit("preset.flat"))
        .expect("the flat preset exists");
    world.apply_preset(preset).expect("the preset applies");
    let terrain = world.data.terrain.clone();

    let bus = pack
        .element_def
        .find("element.bus")
        .expect("the bus definition exists");
    let load = pack
        .element_def
        .find("element.load")
        .expect("the load definition exists");
    let line = pack
        .line_def
        .find("line.overhead")
        .expect("the line definition exists");
    let updates = vec![
        ServerToClient::DocumentUpdate {
            doc: DocId::new(1),
            update: DocumentDelta::World(WorldUpdate::NewElement {
                proto: bus,
                transform: Transform::at(Vec3::new(20.0, 20.0, 0.0)),
                schematic: SchematicPlacement {
                    pos: Vec2::new(20.0, 20.0),
                    yaw: 0.0,
                },
                element: ObjId::new(0),
            }),
        },
        ServerToClient::DocumentUpdate {
            doc: DocId::new(1),
            update: DocumentDelta::World(WorldUpdate::NewElement {
                proto: load,
                transform: Transform::at(Vec3::new(50.0, 40.0, 0.0)),
                schematic: SchematicPlacement {
                    pos: Vec2::new(50.0, 40.0),
                    yaw: 0.0,
                },
                element: ObjId::new(1),
            }),
        },
        ServerToClient::DocumentUpdate {
            doc: DocId::new(1),
            update: DocumentDelta::World(WorldUpdate::NewLine {
                proto: line,
                from_element: ObjId::new(0),
                from_port: 0,
                to_element: ObjId::new(1),
                to_port: 1,
                waypoints: Vec::new(),
                params: Vec::new(),
                name: Str::Static(""),
                schematic: vec![Vec2::new(20.0, 20.0), Vec2::new(50.0, 40.0)],
                group: None,
                line: ObjId::new(0),
            }),
        },
    ];
    (pack, terrain, updates)
}

fn ready(client: &mut Client, host: &mut RecordingHost) {
    client.main_loop(host, vec![resized(), ClientEvent::Connected]);
    client.main_loop(host, vec![message(ServerToClient::Welcome)]);
}

#[test]
fn a_new_document_is_drawn_with_terrain_elements_and_a_line() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(builtin_pack());
    ready(&mut client, &mut host);

    client.main_loop(
        &mut host,
        vec![message(ServerToClient::ContentCatalog {
            packs: vec![ContentPackInfo {
                name: "base".into(),
                default_preset: Some("preset.flat".into()),
            }],
        })],
    );
    let (pack, terrain, updates) = document();
    client.main_loop(
        &mut host,
        vec![message(ServerToClient::NewDocument {
            doc: DocId::new(1),
            behavior: pack,
            terrain,
            sim: SimState::new(),
            title: Str::Static("doc"),
            path: None,
            dirty: false,
        })],
    );
    for update in updates {
        client.main_loop(&mut host, vec![message(update)]);
    }

    host.draws = 0;
    host.texts.clear();
    client.main_loop(
        &mut host,
        vec![resized(), ClientEvent::Clock { now_millis: 16 }],
    );

    assert!(
        host.draws > 0,
        "the map draws terrain, objects and the line"
    );
    assert!(
        host.texts.iter().any(|text| text.contains("母线")),
        "the bus label comes from the built-in resource pack: {:?}",
        host.texts
    );
    assert!(
        host.texts.iter().any(|text| text.contains("架空线")),
        "the line label comes from the built-in resource pack: {:?}",
        host.texts
    );
    assert!(
        host.depths.contains(&true),
        "the map enables the depth test for its geometry"
    );
}

#[test]
fn palette_and_view_clicks_send_a_placement_request() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(builtin_pack());
    ready(&mut client, &mut host);
    let (pack, terrain, updates) = document();
    client.main_loop(
        &mut host,
        vec![message(ServerToClient::NewDocument {
            doc: DocId::new(1),
            behavior: pack,
            terrain,
            sim: SimState::new(),
            title: Str::Static("doc"),
            path: None,
            dirty: false,
        })],
    );
    for update in updates {
        client.main_loop(&mut host, vec![message(update)]);
    }
    // One frame lays the page out and pushes the palette captions into it.
    client.main_loop(
        &mut host,
        vec![resized(), ClientEvent::Clock { now_millis: 16 }],
    );

    let before = host.sent.len();
    let events = vec![
        ClientEvent::Input(InputEvent::PointerButton {
            // The first palette button sits below the toolbar and the select
            // button of the build panel.
            pos: Vec2::new(10.0, 95.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }),
        ClientEvent::Input(InputEvent::PointerButton {
            pos: Vec2::new(400.0, 150.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }),
        ClientEvent::Input(InputEvent::PointerButton {
            pos: Vec2::new(400.0, 150.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }),
    ];
    client.main_loop(&mut host, events);

    assert!(
        host.sent.len() > before,
        "the click queued a NewElement document request"
    );
}

#[test]
fn a_wheel_event_zooms_without_closing_the_session() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(builtin_pack());
    ready(&mut client, &mut host);
    let (pack, terrain, updates) = document();
    client.main_loop(
        &mut host,
        vec![message(ServerToClient::NewDocument {
            doc: DocId::new(1),
            behavior: pack,
            terrain,
            sim: SimState::new(),
            title: Str::Static("doc"),
            path: None,
            dirty: false,
        })],
    );
    for update in updates {
        client.main_loop(&mut host, vec![message(update)]);
    }
    client.main_loop(
        &mut host,
        vec![resized(), ClientEvent::Clock { now_millis: 16 }],
    );

    host.draws = 0;
    client.main_loop(
        &mut host,
        vec![
            resized(),
            ClientEvent::Input(InputEvent::PointerMoved {
                pos: Vec2::new(400.0, 150.0),
            }),
            ClientEvent::Input(InputEvent::Wheel {
                pos: Vec2::new(400.0, 150.0),
                delta: Vec2::new(0.0, -40.0),
                modifiers: Modifiers::NONE,
            }),
            ClientEvent::Clock { now_millis: 32 },
        ],
    );

    assert!(host.draws > 0, "the zoomed map still draws");
}

#[test]
fn closing_the_document_returns_to_the_welcome_page() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(builtin_pack());
    ready(&mut client, &mut host);
    let (pack, terrain, _) = document();
    client.main_loop(
        &mut host,
        vec![message(ServerToClient::NewDocument {
            doc: DocId::new(1),
            behavior: pack,
            terrain,
            sim: SimState::new(),
            title: Str::Static("doc"),
            path: None,
            dirty: false,
        })],
    );
    client.main_loop(
        &mut host,
        vec![message(ServerToClient::CloseDocument {
            doc: DocId::new(1),
        })],
    );
    host.texts.clear();
    client.main_loop(
        &mut host,
        vec![resized(), ClientEvent::Clock { now_millis: 48 }],
    );

    assert!(
        host.texts.iter().any(|text| text == "ccineud"),
        "the welcome card is drawn again: {:?}",
        host.texts
    );
}
