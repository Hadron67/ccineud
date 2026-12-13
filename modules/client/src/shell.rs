//! The presentation shell: the static widget tree, the application state and
//! the per-frame pipeline.
//!
//! The shell is a tab host: the first tab is the permanent welcome tab and
//! every open document has one game tab behind it. A tab is either the welcome
//! page or the game screen of exactly one document; the welcome tab carries no
//! close control, so it cannot be closed. `Shell` owns the concrete [`AppUi`]
//! tree and the [`ShellState`] its handlers mutate. The two are separate fields
//! so an event handler can borrow the tree and the application state at the
//! same time. The shell is the only module that knows both views and controls:
//! it routes input, translates [`ViewAction`](crate::view::ViewAction) values
//! and queued [`Request`] values into session requests, and draws the active
//! game view before the controls.

use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::proto::{ContentPackInfo, PresetInfo, RequestId};
use ccineud_common::registry::element::ElementDef;
use ccineud_common::registry::RegistryId;
use ccineud_common::world::DocId;
use ccineud_ui::{
    Button, ClickEvent, Columns, Dialog, Label, Region, Row, Select, TextInput, Theme,
};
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
    /// Control colours and font size used by the measure, layout and render
    /// passes of every frame.
    theme: Theme,
}

/// Application state passed to every widget handler.
///
/// Handlers mutate this value directly; the frame loop drains `commands` before
/// and after the event pass and sends them through the session.
struct ShellState {
    /// Requests queued by handlers or by `on_server_message`.
    commands: Vec<Request>,
    /// Requests already sent, by id.
    pending: Vec<(RequestId, PendingKind)>,
    /// Active tab: the document of the active game tab, or `None` for the
    /// welcome tab.
    active: Option<DocId>,
    /// View state of every open document.
    views: Vec<(DocId, ViewState)>,
    /// Element definitions the build panel offers, in button order.
    palette: Vec<RegistryId<ElementDef>>,
    /// Content packs announced by main.
    catalog: Vec<ContentPackInfo>,
    /// Map presets of the currently selected pack.
    presets: Vec<PresetInfo>,
    /// Dialog a handler asked for; the next frame applies it to `AppUi::modal`.
    ///
    /// Handlers only borrow the owner of their own widget node and this state,
    /// never `AppUi`, so the switch is queued instead of applied in place.
    dialog: Option<DialogRequest>,
    /// Last clock value used by animations.
    now_millis: u64,
    /// Whether the connection is gone and the last frame is read-only.
    read_only: bool,
    /// Document whose activation waits for the mirror to introduce it.
    pending_active: Option<DocId>,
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
    /// The request closes a document (the close button of a game tab).
    Close,
}

/// A shell-owned dialog a handler asks for.
///
/// `Close` closes the current dialog; the other variants replace it. The shell
/// applies the request at the start of the next frame.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum DialogRequest {
    /// New-document form.
    NewDocument,
    /// Open-file form.
    Open,
    /// Save-as form of the active document.
    SaveAs,
    /// Close the current dialog.
    Close,
}

impl Shell {
    /// A shell with only the welcome tab.
    pub fn new() -> Shell {
        todo!()
    }

    /// Drops every tab, every per-document view and every pending request, and
    /// returns to the welcome tab.
    ///
    /// The mirrored workspace belongs to [`crate::Client`] and is cleared there
    /// before this call.
    pub fn on_connected(&mut self) {
        todo!()
    }

    /// Enters the read-only state and keeps the current tab visible.
    pub fn on_disconnected(&mut self) {
        todo!()
    }

    /// Shows `message` as a fatal dialog and stops issuing requests.
    ///
    /// This is the entry for session and mirror failures, which reach the
    /// client as errors rather than as a server message.
    pub fn on_failure(&mut self, message: &str) {
        todo!()
    }

    /// Handles one non-document server message.
    pub fn on_server_message(&mut self, message: ServerToClient) {
        todo!()
    }

    /// Runs one display frame: input, view, controls and outgoing requests.
    ///
    /// The measure and layout passes run on every call; widget animations
    /// advance there from the latest clock value, so the shell keeps no
    /// animation state of its own.
    ///
    /// Queued requests are sent in two drains: the ones queued by
    /// [`Shell::on_server_message`] go out before the event pass, the ones
    /// queued by this frame's handlers after it.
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
    screen: ScreenState,
    #[ui(widget)]
    modal: Region<DialogState>,
}

/// Content of the active tab.
#[derive(Widget)]
#[ui(ctx = ShellState)]
enum ScreenState {
    /// Start page of the welcome tab; its region is the content area.
    Welcome(Region<WelcomePage>),
    /// Game screen of the active document.
    Game(GameScreen),
}

/// The tab strip.
///
/// Every tab is a [`TabEntry`]; the welcome tab is the entry with no document
/// and no close control and is always kept first.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = row)]
struct TabBar {
    #[ui(widget)]
    tabs: Row<TabEntry>,
}

/// One tab: a title and, for a game tab, a close button.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = row)]
struct TabEntry {
    #[ui(widget)]
    #[ui(on_click = Self::on_select)]
    title: Button,
    /// `None` on the welcome tab, which is therefore not closable.
    #[ui(widget)]
    #[ui(on_click = Self::on_close)]
    close: Option<Button>,
    /// Document shown by this tab; `None` on the welcome tab.
    doc: Option<DocId>,
}

impl TabEntry {
    /// Makes this tab active.
    fn on_select(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }

    /// Asks main to close the document of this tab; the tab goes away when the
    /// authoritative `CloseDocument` is applied to the mirror.
    fn on_close(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }
}

/// Start page of the welcome tab.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct WelcomePage {
    #[ui(widget)]
    title: Label,
    #[ui(widget)]
    #[ui(on_click = Self::on_new_document)]
    new_document: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_open_document)]
    open_document: Button,
}

impl WelcomePage {
    /// Queues the new-document dialog.
    fn on_new_document(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }

    /// Queues the open-file dialog.
    fn on_open_document(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }
}

/// Game screen of one document: toolbar, side panels, log and status bar.
///
/// The central 3D or single-line view is drawn by the shell; the regions do not
/// cover it, so pointer events inside it reach the view instead of the controls.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = stack)]
struct GameScreen {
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
}

/// Main toolbar of the game screen.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = row)]
struct Toolbar {
    #[ui(widget)]
    #[ui(on_click = Self::on_save)]
    save: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_save_as)]
    save_as: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_toggle_view)]
    view: Button,
}

impl Toolbar {
    /// Saves the active document.
    fn on_save(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }

    /// Queues the save-as dialog of the active document.
    fn on_save_as(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }

    /// Switches the active document between the map and the single-line view.
    fn on_toggle_view(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }
}

/// Element palette and placement tools.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct BuildPanel {
    #[ui(widget)]
    #[ui(on_click = Self::on_select)]
    select: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_place)]
    place: Button,
    /// One button per definition of `ShellState::palette`; `frame` keeps the
    /// captions in sync with the active document.
    #[ui(widget)]
    #[ui(on_click = Self::on_palette, path = [..])]
    palette: Columns<Button>,
}

impl BuildPanel {
    /// Switches the active view to the select tool.
    fn on_select(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }

    /// Starts placing the first definition of the palette.
    fn on_place(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }

    /// Starts placing the definition at `index` of `ShellState::palette`.
    fn on_palette(&mut self, _ctx: &mut ShellState, _index: usize, _event: &ClickEvent) {
        todo!()
    }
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
    rows: Columns<Label>,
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
/// rebuilt. The dialog box itself is a `Dialog<T>`: the region rectangle is
/// sized and centred by the shell, the dialog owns the title and the chrome.
#[derive(Widget)]
#[ui(ctx = ShellState)]
enum DialogState {
    /// No dialog.
    None,
    /// New-document form.
    New(Dialog<NewDocumentForm>),
    /// Open-file form.
    Open(Dialog<OpenForm>),
    /// Save-as form.
    SaveAs(Dialog<SaveAsForm>),
    /// Fatal error, rejection or open/save failure.
    Message(Dialog<MessageDialog>),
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
    #[ui(on_click = Self::on_pack)]
    pack: Select,
    #[ui(widget)]
    preset: Select,
    #[ui(widget)]
    #[ui(on_click = Self::on_confirm)]
    confirm: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_cancel)]
    cancel: Button,
}

impl NewDocumentForm {
    /// Queues the preset list of the selected pack; asking again for an
    /// unchanged pack is harmless.
    fn on_pack(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }

    /// Queues the new document with the values of the form.
    fn on_confirm(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }

    /// Closes the dialog without sending anything.
    fn on_cancel(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }
}

/// Open-file form.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct OpenForm {
    #[ui(widget)]
    path: TextInput,
    #[ui(widget)]
    #[ui(on_click = Self::on_confirm)]
    confirm: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_cancel)]
    cancel: Button,
}

impl OpenForm {
    /// Queues opening the typed path.
    fn on_confirm(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }

    /// Closes the dialog without sending anything.
    fn on_cancel(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }
}

/// Save-as form.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct SaveAsForm {
    #[ui(widget)]
    path: TextInput,
    #[ui(widget)]
    #[ui(on_click = Self::on_confirm)]
    confirm: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_cancel)]
    cancel: Button,
}

impl SaveAsForm {
    /// Queues saving the active document to the typed path.
    fn on_confirm(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }

    /// Closes the dialog without sending anything.
    fn on_cancel(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }
}

/// Read-only message dialog.
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct MessageDialog {
    #[ui(widget)]
    body: Label,
    /// `None` on a fatal message, which cannot be dismissed.
    #[ui(widget)]
    #[ui(on_click = Self::on_close)]
    close: Option<Button>,
}

impl MessageDialog {
    /// Closes the dialog.
    fn on_close(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        todo!()
    }
}
