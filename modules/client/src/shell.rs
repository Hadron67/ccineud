//! The presentation shell: the static widget tree, the application state and
//! the per-frame pipeline.
//!
//! `Shell` owns the concrete [`AppUi`] tree and the [`ShellState`] its handlers
//! mutate. The two are separate fields so an event handler can borrow the tree
//! and the application state at the same time. The shell is the only module
//! that knows both views and controls: it routes input, translates
//! [`ViewAction`](crate::view::ViewAction) values and queued [`Request`] values
//! into session requests, and draws the view before the controls.

use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::proto::{ContentPackInfo, PresetInfo, RequestId};
use ccineud_common::world::DocId;
use ccineud_ui::{Button, ClickEvent, Label, Region, Row, Select, TextInput};
use ccineud_ui_macros::Widget;

use crate::document::ClientWorkspace;
use crate::gfx::Viewport;
use crate::host::{ClientEvent, ClientHost};
use crate::input::InputState;
use crate::resources::Resources;
use crate::session::{Request, Session};
use crate::view::ViewState;

/// The client shell.
pub struct Shell {
    app: AppUi,
    state: ShellState,
    input: InputState,
}

/// Application state passed to every widget handler.
///
/// Handlers mutate this value directly; the frame loop drains `commands` after
/// the event pass and sends them through the session.
struct ShellState {
    /// Requests queued by handlers during the event pass.
    commands: Vec<Request>,
    /// Requests already sent, by id.
    pending: Vec<(RequestId, PendingKind)>,
    /// Active document, if any.
    active: Option<DocId>,
    /// View state of every open document.
    views: Vec<(DocId, ViewState)>,
    /// Content packs announced by main.
    catalog: Vec<ContentPackInfo>,
    /// Map presets of the currently selected pack.
    presets: Vec<PresetInfo>,
    /// Last clock value used by animations.
    now_millis: u64,
    /// Whether the connection is gone and the last frame is read-only.
    read_only: bool,
    /// Set by a handler that changed layout-affecting fields.
    layout_dirty: bool,
}

/// What a pending request expects back.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum PendingKind {
    /// The request creates a document.
    NewDocument,
    /// The request opens a file.
    Open,
    /// The request saves a document.
    Save,
    /// The request lists presets.
    ListPresets,
    /// The request edits a document.
    Edit,
}

impl Shell {
    /// An empty shell before the first connection.
    pub fn new() -> Shell {
        todo!()
    }

    /// Drops every mirrored document, view and pending request.
    pub fn on_connected(&mut self) {
        todo!()
    }

    /// Enters the read-only state and keeps the last frame visible.
    pub fn on_disconnected(&mut self) {
        todo!()
    }

    /// Handles one non-document server message.
    pub fn on_server_message(&mut self, message: ServerToClient) {
        todo!()
    }

    /// Runs one display frame: input, view, controls and outgoing requests.
    pub fn frame<H: ClientHost>(
        &mut self,
        host: &mut H,
        viewport: Viewport,
        events: &[ClientEvent],
        workspace: &ClientWorkspace,
        resources: &Resources,
        session: &mut Session,
    ) {
        todo!()
    }
}

/// The static widget tree of the shell.
///
/// `Region` rectangles are updated every frame; the `stack` layout passes the
/// window rectangle to each region, which hit-tests with its own rectangle.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = stack)]
struct AppUi {
    #[ui(widget)]
    tabs: Region<TabBar>,
    #[ui(widget)]
    toolbar: Region<Toolbar>,
    #[ui(widget)]
    left: Region<BuildPanel>,
    #[ui(widget)]
    right: Region<Inspector>,
    #[ui(widget)]
    bottom: Region<LogPanel>,
    #[ui(widget)]
    status: Region<StatusBar>,
    #[ui(widget)]
    modal: DialogState,
}

/// Document tabs.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = row)]
struct TabBar {
    #[ui(widget)]
    #[ui(on_click = Self::on_btn_clicked, path = children[..])]
    tabs: Row<Vec<Button>>,
}

impl TabBar {
    /// Activates the tab at `index`.
    fn on_btn_clicked(&mut self, _ctx: &mut ShellState, _index: usize, _event: &ClickEvent) {
        todo!()
    }
}

/// Main toolbar.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = row)]
struct Toolbar {
    #[ui(widget)]
    new: Button,
    #[ui(widget)]
    open: Button,
    #[ui(widget)]
    save: Button,
}

/// Element palette and placement tools.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct BuildPanel {
    #[ui(widget)]
    select: Button,
    #[ui(widget)]
    place: Button,
}

/// Selected object inspector.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct Inspector {
    #[ui(widget)]
    name: Label,
}

/// Diagnostics and messages.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct LogPanel {
    #[ui(widget)]
    rows: Vec<Label>,
}

/// Bottom status line.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = row)]
struct StatusBar {
    #[ui(widget)]
    time: Label,
}

/// The open dialog, or `None`.
///
/// Opening and closing a dialog only switches the variant; the tree is never
/// rebuilt.
#[derive(Widget)]
#[ui(ctx = ShellState)]
enum DialogState {
    /// No dialog.
    None,
    /// New-document form.
    New(NewDocumentForm),
    /// Open-file form.
    Open(OpenForm),
    /// Save-as form.
    SaveAs(SaveAsForm),
    /// Fatal error, rejection or open/save failure.
    Message(MessageDialog),
    /// A caller-provided modal.
    Custom(Box<dyn ccineud_ui::Widget<ShellState>>),
}

/// New-document form.
///
/// The pack list comes from `ShellState::catalog` and the presets from
/// `ShellState::presets`.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct NewDocumentForm {
    #[ui(widget)]
    name: TextInput,
    #[ui(widget)]
    pack: Select,
    #[ui(widget)]
    preset: Select,
}

/// Open-file form.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct OpenForm {
    #[ui(widget)]
    path: TextInput,
}

/// Save-as form.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct SaveAsForm {
    #[ui(widget)]
    path: TextInput,
}

/// Read-only message dialog.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct MessageDialog {
    #[ui(widget)]
    title: Label,
    #[ui(widget)]
    body: Label,
}
