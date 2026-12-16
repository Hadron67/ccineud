//! Frame-level tests of the minimal client shell.
//!
//! The recording host only remembers the drawing calls in order; the shell is
//! expected to clear and draw the welcome page for a non-empty window and to
//! keep the frame pipeline alive for a zero-sized one.

use ccineud_client::gfx::{Mat4, Primitive, RenderApi, TextRun, Vertex, Viewport};
use ccineud_client::host::{ClientEvent, ClientHost, CursorIcon};
use ccineud_client::Client;
use ccineud_common::registry::element::ElementMeta;
use ccineud_common::registry::model::Model3DDef;
use ccineud_common::registry::symbol::OneLineModelDef;
use ccineud_common::registry::{L10nKey, ResourcePack};
use ccineud_resources::registry::Registry;
use ccineud_ui::{Size, TextMetrics};
use ccineud_util::math::{Rect, Rgba, Vec2};

/// A host that records the order of the calls the shell makes.
#[derive(Default)]
struct RecordingHost {
    calls: Vec<&'static str>,
    begun: Vec<Viewport>,
    sent: Vec<usize>,
    rects: Vec<Rect>,
}

impl RecordingHost {
    fn count(&self, call: &str) -> usize {
        self.calls
            .iter()
            .filter(|candidate| **candidate == call)
            .count()
    }
}

impl TextMetrics for RecordingHost {
    fn measure(&self, text: &str, size: f32) -> Size {
        Size {
            w: text.chars().count() as f32 * size * 0.5,
            h: size,
        }
    }
}

impl RenderApi for RecordingHost {
    fn clear(&mut self, _color: Rgba) {
        self.calls.push("clear");
    }

    fn set_transform(&mut self, _transform: &Mat4) {
        self.calls.push("set_transform");
    }

    fn set_depth_test(&mut self, _enabled: bool) {
        self.calls.push("set_depth_test");
    }

    fn set_depth_write(&mut self, _enabled: bool) {}

    fn set_scissor(&mut self, _rect: Option<Rect>) {
        self.calls.push("set_scissor");
    }

    fn draw(&mut self, _primitive: Primitive, vertices: &[Vertex]) {
        if !vertices.is_empty() {
            self.calls.push("draw");
        }
        let mut bounds = Rect::EMPTY;
        for vertex in vertices {
            bounds = Rect::from_corners(
                Vec2::new(
                    bounds.min.x.min(vertex.pos.x),
                    bounds.min.y.min(vertex.pos.y),
                ),
                Vec2::new(
                    bounds.max.x.max(vertex.pos.x),
                    bounds.max.y.max(vertex.pos.y),
                ),
            );
        }
        self.rects.push(bounds);
    }

    fn draw_text(&mut self, _text: &TextRun<'_>) {
        self.calls.push("draw_text");
    }
}

impl ClientHost for RecordingHost {
    fn begin_frame(&mut self, viewport: Viewport) {
        self.calls.push("begin_frame");
        self.begun.push(viewport);
    }

    fn end_frame(&mut self) {
        self.calls.push("end_frame");
    }

    fn send(&mut self, frame: &[u8]) {
        self.calls.push("send");
        self.sent.push(frame.len());
    }

    fn set_cursor(&mut self, _cursor: CursorIcon) {}
}

fn empty_pack() -> ResourcePack {
    ResourcePack {
        l10n: Registry::<L10nKey>::default(),
        element_meta: Registry::<ElementMeta>::default(),
        one_line_model: Registry::<OneLineModelDef>::default(),
        model: Registry::<Model3DDef>::default(),
        symbol_shape: Registry::default(),
        model_geometry: Registry::default(),
    }
}

fn resize(width: f32, height: f32) -> ClientEvent {
    ClientEvent::Resized(Viewport {
        width,
        height,
        scale: 1.0,
    })
}

fn clock(now_millis: u64) -> ClientEvent {
    ClientEvent::Clock { now_millis }
}

#[test]
fn a_window_frame_clears_and_draws_the_welcome_page() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(empty_pack());

    client.main_loop(&mut host, vec![resize(800.0, 600.0), clock(0)]);

    assert_eq!(host.calls.first(), Some(&"begin_frame"));
    assert_eq!(host.calls.last(), Some(&"end_frame"));
    let clear = host
        .calls
        .iter()
        .position(|call| *call == "clear")
        .expect("the frame clears the window");
    assert!(clear > 0);
    assert!(host.count("draw") > 0, "the welcome page draws geometry");
    assert!(
        host.count("draw_text") > 0,
        "the welcome page draws the tab and card captions"
    );
    assert!(host.sent.is_empty(), "a closed session sends nothing");
    assert_eq!(
        host.begun,
        vec![Viewport {
            width: 800.0,
            height: 600.0,
            scale: 1.0,
        }]
    );
}

#[test]
fn a_zero_sized_frame_skips_clearing_and_drawing() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(empty_pack());

    client.main_loop(&mut host, vec![resize(0.0, 0.0), clock(0)]);

    assert_eq!(host.count("begin_frame"), 1);
    assert_eq!(host.count("end_frame"), 1);
    assert_eq!(host.count("clear"), 0);
    assert_eq!(host.count("draw"), 0);
    assert_eq!(host.count("draw_text"), 0);
}

#[test]
fn the_welcome_card_is_the_preferred_size_centred_in_the_content_area() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(empty_pack());

    client.main_loop(&mut host, vec![resize(800.0, 600.0), clock(0)]);

    let tabs = Rect::from_corners(Vec2::new(0.0, 0.0), Vec2::new(800.0, 26.0));
    assert!(
        host.rects.contains(&tabs),
        "the tab strip is as tall as its buttons and spans the window: {:?}",
        host.rects
    );

    let card = Rect::from_corners(Vec2::new(220.0, 213.0), Vec2::new(580.0, 413.0));
    assert!(
        host.rects.contains(&card),
        "the card is 360x200 and centred in the content area: {:?}",
        host.rects
    );
}

#[test]
fn repeated_frames_stay_stable() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(empty_pack());

    client.main_loop(&mut host, vec![resize(800.0, 600.0), clock(0)]);
    client.main_loop(&mut host, vec![resize(800.0, 600.0), clock(1)]);

    assert_eq!(host.count("begin_frame"), 2);
    assert_eq!(host.count("end_frame"), 2);
    assert_eq!(host.count("clear"), 2);
    assert!(host.count("draw") > 0);
    assert!(host.count("draw_text") > 0);
}

#[test]
fn connecting_flushes_the_hello() {
    let mut host = RecordingHost::default();
    let mut client = Client::new(empty_pack());

    client.main_loop(
        &mut host,
        vec![resize(800.0, 600.0), ClientEvent::Connected, clock(0)],
    );

    assert_eq!(host.sent.len(), 1, "the handshake is flushed once");
    assert!(host.sent[0] > 0, "the hello frame is not empty");
}
