//! The presentation shell: the static widget tree, the application state and
//! the per-frame pipeline.
//!
//! The shell owns the tab host: the first tab is the permanent welcome tab and
//! every open document has one game tab behind it. A tab is either the welcome
//! page or the game screen of exactly one document; the welcome tab carries no
//! close control, so it cannot be closed. `Shell` owns the concrete [`AppUi`]
//! tree and the [`ShellState`] its handlers mutate. The two are separate fields
//! so an event handler can borrow the tree and the application state at the
//! same time.
//!
//! The active page lives in [`TabHost`] and never moves: opening or closing a
//! document adds or removes a tab, switching tabs only changes the active index.
//! The shell only adds and removes pages when a server message arrives, and it
//! hands the whole tree to one renderer; it never measures, lays out, renders or
//! clicks the page of a document itself. Each page derives its own render
//! context from its data, so several tab hosts may render in the same frame
//! without sharing a page table.
//!
//! Input enters the widget tree once per event: the modal when it is open,
//! otherwise the tab host. The view input is part of that forwarding: the
//! owning page translates the events it receives into [`crate::view::ViewAction`]
//! values, and this module turns their local handles into wire identities and
//! queues the corresponding workspace requests. Overlapping containers perform
//! the hit tests in `ccineud-ui`.
//!
//! The tree computes its own rectangles: only the window rectangle comes from
//! the viewport, everything else is laid out by the measure and layout passes.

use ccineud_common::expression::{Type, Value};
use ccineud_common::proto::c2s::{SimCommand, WorkspaceCommand};
use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
use ccineud_common::proto::s2c::{
    CommandResult, DiagnosticWire, DocumentDelta, Frame, FrameColumn, FrameTarget, ServerToClient,
};
use ccineud_common::proto::{ContentPackInfo, DocumentIds, ObjId, PresetInfo, RequestId};
use ccineud_common::registry::bindings::ResourceBindings;
use ccineud_common::registry::element::ElementDef;
use ccineud_common::registry::line::LineDef;
use ccineud_common::registry::param::ParamDef;
use ccineud_common::registry::BehaviorPack;
use ccineud_common::world::{DocId, DocumentStatus, Element, Line, World};
use ccineud_resources::registry::RegistryId;
use ccineud_ui::tab::{Tab, TabHost};
use ccineud_ui::{
    Align, Button, Center, Click, ClickEvent, Columns, Dialog, Input, Label, Layout, LayoutCtx,
    Measure, MeasureCtx, Panel, Render, SeekBar, Switch, TextInput, Theme,
};
use ccineud_ui_macros::Widget;
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Rgba, Vec2};
use ccineud_util::str::Str;

use std::ops::{Deref, DerefMut};

use crate::gfx::{HostPainter, Viewport};
use crate::host::{ClientEvent, ClientHost, CursorIcon};
use crate::input::{InputEvent, InputState, PointerButton};
use crate::resources::Resources;
use crate::schematic::merge::{LineClosure, MergeView};
use crate::schematic::SchematicRoutes;
use crate::session::{Request, Session};
use crate::view::{
    self, Draft, Tool, ViewAction, ViewDocument, ViewKind, ViewPane, ViewRenderer, ViewState,
};
use crate::workspace::{self, ApplyError};

/// Title of the permanent welcome tab.
const WELCOME_TITLE: &str = "欢迎";
/// Preferred size of the centred welcome card.
const WELCOME_CARD_SIZE: Vec2<f32> = Vec2::new(360.0, 200.0);
/// Preferred size of the new-document dialog.
const NEW_DOCUMENT_SIZE: Vec2<f32> = Vec2::new(420.0, 320.0);
/// Preferred size of the message dialog.
const MESSAGE_SIZE: Vec2<f32> = Vec2::new(420.0, 180.0);
/// Preferred size of the delete confirmation.
const DELETE_SIZE: Vec2<f32> = Vec2::new(420.0, 180.0);
/// Number of latest diagnostics shown in the log panel.
const LOG_ROWS: usize = 3;

/// The client shell.
pub struct Shell {
    app: AppUi,
    state: ShellState,
    input: InputState,
    /// Control colours and font size used by the measure, layout and render
    /// passes of every frame.
    theme: Theme,
}

/// Session state passed to every widget handler.
///
/// Handlers mutate this value directly; the frame loop drains `commands` before
/// and after the event pass and sends them through the session. Document state
/// is not here: each document has its own [`GameScreen`].
struct ShellState {
    /// Requests queued by handlers or by `on_server_message`, with the kind of
    /// reply they expect.
    commands: Vec<(PendingKind, Request)>,
    /// Requests already sent, by id.
    pending: Vec<(RequestId, PendingKind)>,
    /// Content packs announced by main.
    catalog: Vec<ContentPackInfo>,
    /// Map presets of the currently selected pack.
    presets: Vec<PresetInfo>,
    /// Stable name of the pack selected in the new-document form.
    selected_pack: Option<Box<str>>,
    /// Default preset key of the selected pack, applied once the preset list
    /// arrives.
    default_preset: Option<Box<str>>,
    /// Index of the preset selected in the new-document form.
    selected_preset: Option<usize>,
    /// Dialog a handler asked for; the next frame applies it to `AppUi::modal`.
    ///
    /// Handlers only borrow the owner of their own widget node and this state,
    /// never `AppUi`, so the switch is queued instead of applied in place.
    dialog: Option<DialogRequest>,
    /// Last clock value used by animations.
    now_millis: u64,
    /// Whether the connection is gone and the last frame is read-only.
    read_only: bool,
    /// Documents created this frame whose first save must be queued.
    save_queue: Vec<DocId>,
    /// Whether another save list is wanted after the in-flight one returns.
    saves_refresh: bool,
    /// Whether the active page was the welcome page last time it was checked.
    welcome_visible: bool,
}

/// Per-frame event context handed to the widget tree.
///
/// It pairs the durable application state with the frame inputs that widget
/// handlers need but must not store: the resource tables and the accumulated
/// input state. It dereferences to [`ShellState`] so handlers keep accessing
/// the application state directly.
struct ShellCtx<'a> {
    /// Durable application state.
    state: &'a mut ShellState,
    /// Resource tables of the current frame.
    resources: &'a Resources,
    /// Input state accumulated from the frame's event stream.
    input: &'a InputState,
}

impl<'a> ShellCtx<'a> {
    /// A context over the given state and frame inputs.
    fn new(
        state: &'a mut ShellState,
        resources: &'a Resources,
        input: &'a InputState,
    ) -> ShellCtx<'a> {
        ShellCtx {
            state,
            resources,
            input,
        }
    }
}

impl Deref for ShellCtx<'_> {
    type Target = ShellState;

    fn deref(&self) -> &ShellState {
        self.state
    }
}

impl DerefMut for ShellCtx<'_> {
    fn deref_mut(&mut self) -> &mut ShellState {
        self.state
    }
}

impl ShellState {
    /// Whether a request of `kind` is queued or already sent.
    fn is_in_flight(&self, kind: PendingKind) -> bool {
        self.pending.iter().any(|(_, pending)| *pending == kind)
            || self.commands.iter().any(|(queued, _)| *queued == kind)
    }
}

/// What a pending request expects back.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum PendingKind {
    /// The request creates a document.
    NewDocument,
    /// The request opens a file.
    Open,
    /// The request saves the named document.
    Save(DocId),
    /// The request lists the saves.
    ListSaves,
    /// The request lists presets.
    ListPresets,
    /// The request edits a document.
    Edit,
    /// The request closes a document (the close control of a game tab).
    Close,
}

/// A shell-owned dialog a handler asks for.
///
/// `Close` closes the current dialog; `Message` replaces it with a read-only
/// notice; the other variants replace it with a form. The shell applies the
/// request at the start of the next frame.
#[derive(Clone, Debug, PartialEq)]
enum DialogRequest {
    /// New-document form.
    NewDocument,
    /// Open-file form.
    ///
    /// The form is part of the shell vocabulary but is not opened this round.
    #[allow(dead_code)]
    Open,
    /// Save-as form of the active document.
    ///
    /// The form is part of the shell vocabulary but is not opened this round.
    #[allow(dead_code)]
    SaveAs,
    /// Read-only message dialog.
    Message(String),
    /// Confirmation for deleting an element or a line.
    Delete {
        /// Document the target belongs to.
        doc: DocId,
        /// Object the deletion names.
        target: DeleteTarget,
        /// Body text of the confirmation.
        message: String,
    },
    /// Close the current dialog.
    Close,
}

/// The object a deletion request names.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum DeleteTarget {
    /// An element, deleted together with its lines.
    Element(ObjId<Element>),
    /// A line.
    Line(ObjId<Line>),
}

impl Default for Shell {
    /// A shell with only the welcome tab, like [`Shell::new`].
    fn default() -> Shell {
        Shell::new()
    }
}

impl Shell {
    /// A shell with only the welcome tab.
    pub fn new() -> Shell {
        let theme = Theme::default();
        let mut tabs = TabHost::new();
        tabs.push(Tab::new(
            WELCOME_TITLE,
            false,
            GamePage::Welcome(welcome_page(&theme)),
        ));
        tabs.activate(0);
        Shell {
            app: AppUi {
                tabs,
                modal: DialogState::None,
            },
            state: ShellState {
                commands: Vec::new(),
                pending: Vec::new(),
                catalog: Vec::new(),
                presets: Vec::new(),
                selected_pack: None,
                default_preset: None,
                selected_preset: None,
                dialog: None,
                now_millis: 0,
                read_only: true,
                save_queue: Vec::new(),
                saves_refresh: false,
                welcome_visible: true,
            },
            input: InputState::new(),
            theme,
        }
    }

    /// Behavior pack of the active document, if any.
    pub fn active_behavior(&self) -> Option<&BehaviorPack> {
        let Some(tab) = self.app.tabs.active() else {
            return None;
        };
        match &tab.content {
            GamePage::Welcome(_) => None,
            GamePage::Game(screen) => Some(screen.data.world.behavior_pack()),
        }
    }

    /// Drops every tab and every pending request, and returns to the welcome
    /// tab.
    pub fn on_connected(&mut self) {
        *self = Shell::new();
        self.state.read_only = false;
    }

    /// Enters the read-only state and keeps the current tab visible.
    pub fn on_disconnected(&mut self) {
        self.state.read_only = true;
        self.state.commands.clear();
        self.state.pending.clear();
        self.state.dialog = None;
        self.state.save_queue.clear();
        self.state.saves_refresh = false;
    }

    /// Enters the read-only state and drops queued requests.
    ///
    /// This is the entry for session and replica failures, which reach the
    /// client as errors rather than as a server message.
    pub fn on_failure(&mut self, _message: &str) {
        self.state.read_only = true;
        self.state.commands.clear();
        self.state.pending.clear();
        self.state.dialog = None;
        self.state.save_queue.clear();
        self.state.saves_refresh = false;
    }

    /// Handles one server message.
    ///
    /// Document messages create, update and remove the game page of exactly
    /// that document; a message that names an unknown document, or introduces
    /// one twice, is a divergence of the replica.
    pub fn on_server_message(&mut self, message: ServerToClient) -> Result<(), ApplyError> {
        match message {
            ServerToClient::Welcome => {
                self.request_save_list();
                Ok(())
            }
            ServerToClient::ContentCatalog { packs } => {
                self.state.catalog = packs;
                if let Some(selected) = &self.state.selected_pack {
                    if !self
                        .state
                        .catalog
                        .iter()
                        .any(|pack| pack.name.as_ref() == selected.as_ref())
                    {
                        self.state.selected_pack = None;
                        self.state.default_preset = None;
                        self.state.selected_preset = None;
                        self.state.presets.clear();
                    }
                }
                Ok(())
            }
            ServerToClient::PresetList {
                request,
                pack,
                presets,
                error,
            } => {
                self.take_pending(request);
                // A reply for a pack the form no longer selects is stale.
                if self.state.selected_pack.as_deref() != Some(pack.as_ref()) {
                    return Ok(());
                }
                if let Some(error) = error {
                    self.state.dialog = Some(DialogRequest::Message(error.to_string()));
                    return Ok(());
                }
                self.state.presets = presets;
                // Select the pack's declared default preset; a pack without one
                // leaves the choice to the user, so the confirm button stays
                // disabled until a preset is clicked.
                self.state.selected_preset = self.state.default_preset.as_ref().and_then(|key| {
                    self.state
                        .presets
                        .iter()
                        .position(|preset| preset.key.as_ref() == key.as_ref())
                });
                Ok(())
            }
            ServerToClient::CommandResult { request, result } => {
                let kind = self.take_pending(request);
                match result {
                    CommandResult::Applied { doc, .. } => {
                        if kind == Some(PendingKind::NewDocument) {
                            if let Some(doc) = doc {
                                self.state.save_queue.push(doc);
                            }
                        }
                    }
                    CommandResult::PartiallyApplied { message, .. }
                    | CommandResult::Rejected { message, .. } => {
                        self.state.dialog = Some(DialogRequest::Message(message.to_string()));
                    }
                }
                Ok(())
            }
            ServerToClient::Fatal { message, .. } => {
                self.on_failure(&message);
                Ok(())
            }
            ServerToClient::NewDocument {
                doc,
                behavior,
                terrain,
                sim,
                title,
                path,
                dirty,
            } => {
                if self.game(doc).is_some() {
                    return Err(ApplyError::DuplicateDocument(doc));
                }
                let mut world = World::new(behavior);
                world.data.terrain = terrain;
                world.data.sim = sim;
                let screen = GameScreen::new(
                    GameScreenData::new(doc, world, title, path, dirty),
                    &self.theme,
                );
                let title = screen.data.tab_title();
                let index = self
                    .app
                    .tabs
                    .push(Tab::new(title, true, GamePage::Game(screen)));
                self.app.tabs.activate(index);
                self.sync_welcome_visibility();
                Ok(())
            }
            ServerToClient::DocumentUpdate { doc, update } => {
                let screen = self.game_mut(doc).ok_or(ApplyError::UnknownDocument(doc))?;
                screen.data.apply_delta(update)
            }
            ServerToClient::CloseDocument { doc } => {
                let index = self
                    .tab_index(doc)
                    .ok_or(ApplyError::UnknownDocument(doc))?;
                self.app.tabs.remove(index);
                self.sync_welcome_visibility();
                Ok(())
            }
            ServerToClient::Frame { doc, frame } => {
                let screen = self.game_mut(doc).ok_or(ApplyError::UnknownDocument(doc))?;
                screen.data.frame = Some(*frame);
                Ok(())
            }
            ServerToClient::Diagnostics { doc, list } => {
                let screen = self.game_mut(doc).ok_or(ApplyError::UnknownDocument(doc))?;
                screen.data.diagnostics = list;
                Ok(())
            }
            ServerToClient::Saved {
                request,
                doc,
                outcome,
            } => {
                self.take_pending(request);
                if !outcome.ok {
                    let message = outcome.message.as_deref().unwrap_or("保存失败").to_owned();
                    self.state.dialog = Some(DialogRequest::Message(message));
                } else if matches!(self.app.tabs.active_content(), Some(GamePage::Welcome(_))) {
                    self.request_save_list();
                }
                let _ = doc;
                Ok(())
            }
            ServerToClient::OpenFailed {
                request, message, ..
            } => {
                self.take_pending(request);
                self.state.dialog = Some(DialogRequest::Message(message.to_string()));
                self.request_save_list();
                Ok(())
            }
            ServerToClient::SaveList {
                request,
                paths,
                error,
            } => {
                self.take_pending(request);
                match error {
                    Some(error) => {
                        self.state.dialog = Some(DialogRequest::Message(error.to_string()));
                    }
                    None => self.set_saves_list(&paths),
                }
                if self.state.saves_refresh {
                    self.state.saves_refresh = false;
                    self.request_save_list();
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Runs one display frame: input, pages, controls and outgoing requests.
    ///
    /// The measure and layout passes run on every call; widget animations
    /// advance there from the latest clock value, so the shell keeps no
    /// animation state of its own.
    ///
    /// Queued requests are sent in two drains: the ones queued by
    /// [`Shell::on_server_message`] and by the dialog application go out before
    /// the event pass, the ones queued by this frame's handlers after it.
    pub fn frame<H: ClientHost>(
        &mut self,
        host: &mut H,
        viewport: Viewport,
        events: &[ClientEvent],
        resources: &Resources,
        session: &mut Session,
    ) {
        for event in events {
            match event {
                ClientEvent::Clock { now_millis } => self.state.now_millis = *now_millis,
                _ => {}
            }
        }
        if let Some(request) = self.state.dialog.take() {
            self.apply_dialog(request);
        }

        self.app.tabs.begin_frame();
        self.sync_welcome_visibility();
        for doc in core::mem::take(&mut self.state.save_queue) {
            self.state
                .commands
                .push((PendingKind::Save(doc), Request::Save { doc, path: None }));
        }
        self.ensure_bindings(resources);
        self.refresh_merge_views(resources);
        self.sync_pages(resources);
        self.sync_dialog(resources);

        let window = Rect {
            min: Vec2::ZERO,
            max: Vec2::new(viewport.width, viewport.height),
        };
        let scale = viewport.scale;
        let font_size = self.theme.font_size;
        {
            let mut cx = MeasureCtx {
                text: host,
                scale,
                font_size,
            };
            self.app.measure(&mut cx);
        }
        {
            let mut cx = LayoutCtx {
                scale,
                text: host,
                font_size,
                now_millis: self.state.now_millis,
            };
            self.app.layout(window, &mut cx);
        }
        self.refresh_active_routes(resources);
        self.fit_active_view();

        self.send_commands(session);
        let modal_active = !matches!(&self.app.modal, DialogState::None);
        for event in events {
            if let ClientEvent::Input(input) = event {
                self.input.update(input);
                let mut ctx = ShellCtx::new(&mut self.state, resources, &self.input);
                if modal_active {
                    Self::route(&mut self.app.modal, &mut ctx, input);
                } else {
                    Self::route(&mut self.app, &mut ctx, input);
                }
            }
        }
        self.refresh_active_routes(resources);
        self.drain_close_request(session);
        self.send_commands(session);

        self.sync_preview_pointer();
        self.update_cursor(host, modal_active);

        if viewport.width > 0.0 && viewport.height > 0.0 {
            host.clear(Rgba::rgb(18, 20, 24));
            let mut painter = HostPainter::new(host, window, resources);
            self.app.render(&self.theme, &mut painter, &());
        }
    }

    /// Applies one queued dialog request to the modal slot.
    fn apply_dialog(&mut self, request: DialogRequest) {
        match request {
            DialogRequest::NewDocument => self.open_new_document(),
            DialogRequest::Open | DialogRequest::SaveAs => {
                // This round does not open these forms; the buttons stay
                // disabled, so the requests are unreachable.
            }
            DialogRequest::Message(text) => {
                self.app.modal = DialogState::Message(Center {
                    size: MESSAGE_SIZE,
                    child: Dialog {
                        title: "提示".to_owned(),
                        child: MessageDialog::new(text),
                        rect: Rect::EMPTY,
                    },
                });
            }
            DialogRequest::Delete {
                doc,
                target,
                message,
            } => {
                self.app.modal = DialogState::Delete(Center {
                    size: DELETE_SIZE,
                    child: Dialog {
                        title: "删除".to_owned(),
                        child: DeleteDialog::new(doc, target, message),
                        rect: Rect::EMPTY,
                    },
                });
            }
            DialogRequest::Close => self.app.modal = DialogState::None,
        }
    }

    /// Opens the new-document form and asks main for the first pack's presets.
    fn open_new_document(&mut self) {
        if self.state.read_only || self.state.catalog.is_empty() {
            return;
        }
        let Some(first) = self.state.catalog.first() else {
            return;
        };
        self.state.selected_pack = Some(first.name.clone());
        self.state.default_preset = first.default_preset.clone();
        self.state.selected_preset = None;
        self.state.presets.clear();
        self.app.modal = DialogState::New(Center {
            size: NEW_DOCUMENT_SIZE,
            child: Dialog {
                title: "新建文档".to_owned(),
                child: NewDocumentForm::new(),
                rect: Rect::EMPTY,
            },
        });
        self.state.commands.push((
            PendingKind::ListPresets,
            Request::ListPresets {
                pack: first.name.clone(),
            },
        ));
    }

    /// Sends every request the handlers queued since the last drain.
    ///
    /// The requests are moved out before they are issued so that a failure can
    /// call [`Shell::on_failure`] without keeping a borrow of the queue.
    fn send_commands(&mut self, session: &mut Session) {
        let commands = core::mem::take(&mut self.state.commands);
        for (kind, request) in commands {
            match session.issue(request) {
                Ok(id) => self.state.pending.push((id, kind)),
                Err(_) => {
                    self.on_failure("not connected");
                    break;
                }
            }
        }
    }

    /// Removes the pending entry of a replied request.
    fn take_pending(&mut self, request: RequestId) -> Option<PendingKind> {
        let index = self
            .state
            .pending
            .iter()
            .position(|(id, _)| *id == request)?;
        Some(self.state.pending.remove(index).1)
    }

    /// Requests the save list, merging with a request already in flight.
    fn request_save_list(&mut self) {
        if self.state.read_only {
            return;
        }
        if self.state.is_in_flight(PendingKind::ListSaves) {
            self.state.saves_refresh = true;
            return;
        }
        self.state
            .commands
            .push((PendingKind::ListSaves, Request::ListSaves));
    }

    /// Requests a refresh when the active page has just become the welcome
    /// page.
    fn sync_welcome_visibility(&mut self) {
        let welcome = matches!(self.app.tabs.active_content(), Some(GamePage::Welcome(_)));
        if welcome && !self.state.welcome_visible {
            self.request_save_list();
        }
        self.state.welcome_visible = welcome;
    }

    /// Replaces the save list shown on the welcome page.
    fn set_saves_list(&mut self, paths: &[String]) {
        for tab in self.app.tabs.tabs_mut() {
            if let GamePage::Welcome(page) = &mut tab.content {
                page.child.child.saves.set_paths(paths);
            }
        }
    }

    /// Asks main to close the document of the clicked tab.
    ///
    /// The close control only records a request; the tab goes away when the
    /// authoritative `CloseDocument` removes it. In the read-only state the
    /// request is ignored.
    fn drain_close_request(&mut self, _session: &mut Session) {
        let Some(index) = self.app.tabs.take_close_request() else {
            return;
        };
        if self.state.read_only {
            return;
        }
        let Some(doc) = self.app.tabs.tab(index).and_then(|tab| tab.content.doc()) else {
            return;
        };
        self.state.commands.push((
            PendingKind::Close,
            Request::Command(WorkspaceCommand::CloseDocument { doc }),
        ));
    }

    /// Pushes the state of every game page and its tab into the controls.
    ///
    /// Only the tab title and closeability are copied onto the strip; pages are
    /// never moved or re-created here.
    fn sync_pages(&mut self, resources: &Resources) {
        let read_only = self.state.read_only;
        let has_catalog = !self.state.catalog.is_empty();
        let opening = self.state.is_in_flight(PendingKind::Open);
        for tab in self.app.tabs.tabs_mut() {
            match &mut tab.content {
                GamePage::Welcome(page) => {
                    page.child.child.new_document.enabled = !read_only && has_catalog;
                    for entry in &mut page.child.child.saves.btns.children {
                        entry.enabled = !read_only && !opening;
                    }
                }
                GamePage::Game(screen) => {
                    let doc = screen.data.doc;
                    let saving = self.state.is_in_flight(PendingKind::Save(doc));
                    let editing = self.state.is_in_flight(PendingKind::Edit);
                    screen.sync(resources, read_only, saving, editing);
                    tab.closeable = !read_only;
                }
            }
            let title = tab.content.tab_title();
            if tab.title != title {
                tab.title = title;
            }
        }
    }

    /// Rebuilds the derived merge view of every open document after the
    /// authoritative updates of a frame have been applied.
    fn refresh_merge_views(&mut self, resources: &Resources) {
        for tab in self.app.tabs.tabs_mut() {
            if let GamePage::Game(screen) = &mut tab.content {
                screen.data.refresh_merge(resources);
            }
        }
    }

    /// Rebuilds the bindings of every open document.
    pub(crate) fn rebuild_bindings(&mut self, resources: &Resources) {
        for tab in self.app.tabs.tabs_mut() {
            if let GamePage::Game(screen) = &mut tab.content {
                screen.data.rebind(resources);
            }
        }
    }

    /// Ensures every open document has bindings for the current resource pack.
    fn ensure_bindings(&mut self, resources: &Resources) {
        for tab in self.app.tabs.tabs_mut() {
            if let GamePage::Game(screen) = &mut tab.content {
                screen.data.ensure_bindings(resources);
            }
        }
    }

    /// Pushes the session state of the open dialog into its controls.
    ///
    /// Button captions, the selected marker and the enabled states are updated
    /// in place; the form is only rebuilt when the underlying lists change
    /// length, so a click never loses its visual state.
    fn sync_dialog(&mut self, resources: &Resources) {
        let read_only = self.state.read_only;
        let preset_count = self.state.presets.len();
        let selected_pack = self.state.selected_pack.clone();
        let selected_preset = self.state.selected_preset;
        let pack_captions: Vec<String> = self
            .state
            .catalog
            .iter()
            .map(|pack| {
                let selected = selected_pack.as_deref() == Some(pack.name.as_ref());
                if selected {
                    format!("● {}", pack.name)
                } else {
                    pack.name.to_string()
                }
            })
            .collect();
        let preset_captions: Vec<String> = self
            .state
            .presets
            .iter()
            .enumerate()
            .map(|(index, preset)| {
                let name = resources
                    .text(&preset.name)
                    .map(|text| text.to_owned())
                    .unwrap_or_else(|| preset.key.to_string());
                if selected_preset == Some(index) {
                    format!("● {name}")
                } else {
                    name
                }
            })
            .collect();

        let DialogState::New(center) = &mut self.app.modal else {
            return;
        };
        let form = &mut center.child.child;
        sync_buttons(&mut form.packs, &pack_captions, !read_only);
        sync_buttons(&mut form.presets, &preset_captions, !read_only);
        form.confirm.enabled =
            !read_only && selected_pack.is_some() && selected_preset.is_some() && preset_count > 0;
        form.cancel.enabled = !read_only;
    }

    /// Fits the active view once its pane has an area.
    fn fit_active_view(&mut self) {
        let Some(doc) = self.app.tabs.active().and_then(|tab| tab.content.doc()) else {
            return;
        };
        let Some(screen) = self.game_mut(doc) else {
            return;
        };
        let pane = screen.middle.view.rect;
        if !view::valid_pane(pane) {
            return;
        }
        let data = &mut screen.data;
        let frame = data.frame.as_ref();
        let document = ViewDocument {
            world: &data.world,
            ids: &data.ids,
            frame,
            diagnostics: &data.diagnostics,
            routes: &data.routes,
            merge: &data.merge,
            bindings: &data.bindings,
        };
        data.view.fit_once(pane, document);
    }

    /// Refreshes the derived single-line layout of the active document when
    /// the single-line view is the one being consumed.
    fn refresh_active_routes(&mut self, resources: &Resources) {
        let Some(doc) = self.app.tabs.active().and_then(|tab| tab.content.doc()) else {
            return;
        };
        let Some(screen) = self.game_mut(doc) else {
            return;
        };
        if screen.data.view.kind != ViewKind::Schematic {
            return;
        }
        let candidate = match &screen.data.view.draft {
            Some(Draft::MoveElement {
                element, placement, ..
            }) => Some((*element, *placement)),
            _ => None,
        };
        let data = &mut screen.data;
        data.refresh_merge(resources);
        data.routes.refresh(
            &data.world,
            resources,
            &data.bindings,
            &data.merge,
            candidate,
        );
    }

    /// Makes the active view's pointer-following preview agree with the
    /// current window pointer and editing mode.
    ///
    /// This runs every frame rather than on pointer events, so a preview also
    /// disappears when a dialog opens or the client becomes read-only without
    /// any further event. Whether the pointer is over the view is tracked by
    /// the view from the input events forwarded by the widget tree. Background
    /// views are not rendered and are synchronized when they become active.
    fn sync_preview_pointer(&mut self) {
        let Some(doc) = self.app.tabs.active().and_then(|tab| tab.content.doc()) else {
            return;
        };
        let Some(pointer_over) = self.game(doc).map(|screen| screen.data.view.pointer_over())
        else {
            return;
        };
        let editable = !self.state.read_only && matches!(self.app.modal, DialogState::None);
        let pointer = (editable && self.input.inside && pointer_over).then_some(self.input.pointer);
        if let Some(screen) = self.game_mut(doc) {
            screen.data.view.set_preview_pointer(pointer);
        }
    }

    /// Requests the cursor shape implied by the current mode and pointer.
    fn update_cursor<H: ClientHost>(&mut self, host: &mut H, modal_active: bool) {
        if modal_active {
            host.set_cursor(CursorIcon::Default);
            return;
        }
        let Some(doc) = self.app.tabs.active().and_then(|tab| tab.content.doc()) else {
            host.set_cursor(CursorIcon::Default);
            return;
        };
        let Some(screen) = self.game(doc) else {
            host.set_cursor(CursorIcon::Default);
            return;
        };
        if !self.input.inside || !screen.data.view.pointer_over() {
            host.set_cursor(CursorIcon::Default);
            return;
        }
        let cursor = match (&screen.data.view.draft, screen.data.view.tool) {
            (Some(crate::view::Draft::Pan { .. } | crate::view::Draft::MoveElement { .. }), _) => {
                CursorIcon::Grabbing
            }
            (_, Tool::PlaceElement(_)) | (_, Tool::PlaceWire { .. }) => CursorIcon::Crosshair,
            _ => CursorIcon::Grab,
        };
        host.set_cursor(cursor);
    }

    /// The game page of `doc`, if the document is open.
    fn game(&self, doc: DocId) -> Option<&GameScreen> {
        self.app
            .tabs
            .tabs()
            .iter()
            .find_map(|tab| match &tab.content {
                GamePage::Game(screen) if screen.data.doc == doc => Some(screen),
                _ => None,
            })
    }

    /// The mutable game page of `doc`, if the document is open.
    fn game_mut(&mut self, doc: DocId) -> Option<&mut GameScreen> {
        self.app
            .tabs
            .tabs_mut()
            .iter_mut()
            .find_map(|tab| match &mut tab.content {
                GamePage::Game(screen) if screen.data.doc == doc => Some(screen),
                _ => None,
            })
    }

    /// Index of the tab that shows `doc`, if the document is open.
    fn tab_index(&self, doc: DocId) -> Option<usize> {
        self.app
            .tabs
            .tabs()
            .iter()
            .position(|tab| tab.content.doc() == Some(doc))
    }

    /// Forwards one input event, synthesizing a click on a primary press.
    fn route<'a, W: Input<ShellCtx<'a>> + Click<ShellCtx<'a>>>(
        widget: &mut W,
        state: &mut ShellCtx<'a>,
        event: &InputEvent,
    ) {
        widget.on_input(state, event);
        if let InputEvent::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers,
        } = event
        {
            let click = ClickEvent {
                position: *pos,
                button: PointerButton::Primary,
                modifiers: *modifiers,
            };
            widget.on_click(state, &click);
        }
    }
}

/// Sets the children of a button column to `captions`, rebuilding the column
/// only when the count changed.
fn sync_buttons(buttons: &mut Columns<Button>, captions: &[String], enabled: bool) {
    if buttons.children.len() != captions.len() {
        buttons.children = captions.iter().map(|caption| button(caption)).collect();
    }
    for (entry, caption) in buttons.children.iter_mut().zip(captions.iter()) {
        if &entry.label != caption {
            entry.label = caption.clone();
        }
        entry.enabled = enabled;
    }
}

/// A button with the standard padding, initially enabled.
fn button(label: &str) -> Button {
    Button {
        rect: Rect::EMPTY,
        label: label.to_owned(),
        enabled: true,
        visible: true,
        pressed: false,
        padding: Vec2::new(12.0, 6.0),
    }
}

/// An empty label.
fn label(text: &str) -> Label {
    Label {
        rect: Rect::EMPTY,
        text: text.to_owned(),
    }
}

/// A label that takes the remaining width of a parameter row.
fn stretch_label() -> Panel<Label> {
    Panel {
        rect: Rect::EMPTY,
        background: None,
        child: label(""),
    }
}

/// Text shown for the selected line's merge state.
fn merge_state_label(closure: Option<&LineClosure>) -> &'static str {
    match closure {
        None => "合并状态不可用",
        Some(closure) if closure.active && closure.foldable => "已合并",
        Some(closure) if closure.active => "已设置合并，当前不可折叠",
        Some(closure) if closure.foldable => "未合并",
        Some(_) => "未合并，当前不可折叠",
    }
}

/// Display name of an element: its own name, then the resource metadata, then
/// the stable key.
fn element_label(resources: &Resources, world: &World, element: Id<Element>) -> String {
    let pack = world.behavior_pack();
    let Some(instance) = world.data.elements.get(element.index()) else {
        return String::new();
    };
    if !instance.display_name.is_empty() {
        return instance.display_name.to_string();
    }
    let key = pack.element_def.key_of(instance.proto);
    key.and_then(|key| {
        resources
            .element_meta(key)
            .and_then(|meta| resources.l10n_text(meta.name))
            .map(|text| text.to_owned())
            .or_else(|| Some(key.to_owned()))
    })
    .unwrap_or_default()
}

/// Display name of a line: its own name, then the definition name, then the
/// stable key.
fn line_label(resources: &Resources, world: &World, line: Id<Line>) -> String {
    let pack = world.behavior_pack();
    let Some(instance) = world.data.lines.get(line.index()) else {
        return String::new();
    };
    if !instance.display_name.is_empty() {
        return instance.display_name.to_string();
    }
    let key = pack.line_def.key_of(instance.proto);
    key.and_then(|key| {
        pack.line_def
            .get(instance.proto)
            .and_then(|definition| resources.text(&definition.name))
            .map(|text| text.to_owned())
            .or_else(|| Some(key.to_owned()))
    })
    .unwrap_or_default()
}

/// The welcome tab content: a card of the preferred size centred in the tab.
fn welcome_page(theme: &Theme) -> Center<Panel<WelcomePage>> {
    Center {
        size: WELCOME_CARD_SIZE,
        child: Panel {
            rect: Rect::EMPTY,
            background: Some(theme.panel),
            child: WelcomePage {
                title: label("ccineud"),
                new_document: button("新建文档"),
                saves: SavesList {
                    paths: Vec::new(),
                    btns: Columns {
                        children: Vec::new(),
                        gap: 4.0,
                        align: Align::Stretch,
                        flex: 0.0,
                    },
                    empty: label("暂无存档"),
                },
            },
        },
    }
}

/// The static widget tree of the shell.
///
/// The `stack` layout gives the tab host and the modal the window rectangle;
/// only the modal is routed directly when it is open, otherwise the tab host
/// receives the input and forwards it to the active page.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>, layout = stack)]
struct AppUi {
    #[ui(widget)]
    tabs: TabHost<GamePage>,
    #[ui(widget)]
    modal: DialogState,
}

/// One page of the tab host: the start page or one open document.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>)]
enum GamePage {
    /// Start page of the welcome tab: a card centred in the content area.
    Welcome(Center<Panel<WelcomePage>>),
    /// Game screen of one open document.
    Game(GameScreen),
}

impl GamePage {
    /// Document shown by this page; `None` on the welcome page.
    fn doc(&self) -> Option<DocId> {
        match self {
            GamePage::Welcome(_) => None,
            GamePage::Game(screen) => Some(screen.data.doc),
        }
    }

    /// Title of the tab that shows this page.
    fn tab_title(&self) -> String {
        match self {
            GamePage::Welcome(_) => WELCOME_TITLE.to_owned(),
            GamePage::Game(screen) => screen.data.tab_title(),
        }
    }
}

/// Start page of the welcome tab.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>, layout = column, gap = 12.0)]
struct WelcomePage {
    #[ui(widget)]
    title: Label,
    #[ui(widget)]
    #[ui(on_click = Self::on_new_document)]
    new_document: Button,
    #[ui(widget)]
    saves: SavesList,
}

impl WelcomePage {
    /// Queues the new-document dialog.
    fn on_new_document(&mut self, ctx: &mut ShellCtx<'_>, _event: &ClickEvent) {
        if ctx.read_only || ctx.catalog.is_empty() {
            return;
        }
        ctx.dialog = Some(DialogRequest::NewDocument);
    }
}

/// Saves listed on the welcome page.
///
/// `paths` holds the exact protocol paths in the order main sent them; the
/// buttons show only the file names and open the path at the clicked index.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>, layout = column, gap = 4.0)]
struct SavesList {
    paths: Vec<Box<str>>,
    #[ui(widget, on_click = Self::on_save_btn_clicked, path = [..])]
    btns: Columns<Button>,
    #[ui(widget)]
    empty: Label,
}

impl SavesList {
    /// Replaces the listed paths and rebuilds one button per path.
    fn set_paths(&mut self, paths: &[String]) {
        self.paths = paths.iter().map(|path| Box::from(path.as_str())).collect();
        let mut children = Vec::with_capacity(self.paths.len());
        for path in &self.paths {
            let name = path.strip_prefix("saves/").unwrap_or(path);
            let name = name.strip_suffix(".ce").unwrap_or(name);
            children.push(button(name));
        }
        self.btns.children = children;
        self.empty.text = if self.paths.is_empty() {
            "暂无存档".to_owned()
        } else {
            String::new()
        };
    }

    /// Queues the open request of the save at `index`.
    fn on_save_btn_clicked(&mut self, ctx: &mut ShellCtx<'_>, index: usize, _event: &ClickEvent) {
        if ctx.read_only || ctx.is_in_flight(PendingKind::Open) {
            return;
        }
        let Some(path) = self.paths.get(index).cloned() else {
            return;
        };
        ctx.commands
            .push((PendingKind::Open, Request::OpenDocument { path }));
    }
}

/// Session state and the document data of the page being dispatched.
///
/// It exists only during one `on_click`/`on_input` call of the owning
/// [`GameScreen`]; a handler reads and writes the document data directly and
/// queues its request on the shell.
struct GameEventContext<'a, 'b> {
    shell: &'a mut ShellCtx<'b>,
    data: &'a mut GameScreenData,
}

impl<'a, 'b> GameEventContext<'a, 'b> {
    /// Pairs the session state with the page data being dispatched.
    fn new(shell: &'a mut ShellCtx<'b>, data: &'a mut GameScreenData) -> GameEventContext<'a, 'b> {
        GameEventContext { shell, data }
    }

    /// Dispatches one raw input event to the page's view and applies the
    /// resulting editing intents.
    ///
    /// The widget tree has already performed the hit tests: the owning page
    /// only forwards events that `ccineud-ui` delivered to the view or to the
    /// whole stack. `editable` follows the read-only state; camera navigation
    /// remains available in a read-only client.
    fn handle_view_input(&mut self, viewport: Rect, event: &InputEvent) {
        let editable = !self.shell.state.read_only;
        let actions = {
            let data = &mut *self.data;
            let frame = data.frame.as_ref();
            let document = ViewDocument {
                world: &data.world,
                ids: &data.ids,
                frame,
                diagnostics: &data.diagnostics,
                routes: &data.routes,
                merge: &data.merge,
                bindings: &data.bindings,
            };
            data.view.input(
                viewport,
                core::slice::from_ref(event),
                self.shell.input,
                document,
                self.shell.resources,
                editable,
            )
        };
        for action in actions {
            self.apply_view_action(action);
        }
    }

    /// Translates one view action into a queued workspace request.
    ///
    /// Local element handles are replaced by the wire identities of the
    /// document; an action whose identity no longer resolves is dropped.
    fn apply_view_action(&mut self, action: ViewAction) {
        if self.shell.state.read_only {
            return;
        }
        match action {
            ViewAction::PlaceElement {
                proto,
                transform,
                schematic,
            } => {
                self.queue_document_request(WorldUpdateRequest::NewElement {
                    proto,
                    transform,
                    schematic,
                    name: None,
                    params: Vec::new(),
                });
            }
            ViewAction::PlaceWire { wire, from, to } => {
                let ids = &self.data.ids;
                let from_element = ids.identity_element(from.element);
                let to_element = ids.identity_element(to.element);
                let (Some(from_element), Some(to_element)) = (from_element, to_element) else {
                    return;
                };
                self.queue_document_request(WorldUpdateRequest::NewLine {
                    proto: wire,
                    from_element,
                    from_port: u32::from(from.port.index()),
                    to_element,
                    to_port: u32::from(to.port.index()),
                    waypoints: Vec::new(),
                    params: Vec::new(),
                    name: None,
                });
            }
            ViewAction::MoveElement { element, schematic } => {
                let Some(element) = self.data.ids.identity_element(element) else {
                    return;
                };
                self.queue_document_request(WorldUpdateRequest::SetElementSchematic {
                    element,
                    placement: schematic,
                });
            }
        }
    }

    /// Queues one document edit request.
    fn queue_document_request(&mut self, request: WorldUpdateRequest) {
        let doc = self.data.doc;
        self.shell.state.commands.push((
            PendingKind::Edit,
            Request::Command(WorkspaceCommand::DocumentRequest {
                doc,
                request: vec![request],
            }),
        ));
    }
}

/// All pure data of one open document.
///
/// The controls of the page render it and its handlers mutate it, but none of
/// it is a widget: the page builds its render context from it.
struct GameScreenData {
    doc: DocId,
    world: World,
    ids: DocumentIds,
    bindings: ResourceBindings,
    bindings_generation: u64,
    routes: SchematicRoutes,
    merge: MergeView,
    frame: Option<Frame>,
    diagnostics: Vec<DiagnosticWire>,
    title: Str,
    path: Option<Str>,
    dirty: bool,
    view: ViewState,
    palette: Vec<RegistryId<ElementDef>>,
    wires: Vec<RegistryId<LineDef>>,
}

impl GameScreenData {
    /// Data of a newly introduced document.
    fn new(doc: DocId, world: World, title: Str, path: Option<Str>, dirty: bool) -> GameScreenData {
        let pack = world.behavior_pack();
        let palette: Vec<RegistryId<ElementDef>> =
            pack.element_def.iter().map(|(id, _)| id).collect();
        let wires: Vec<RegistryId<LineDef>> = pack.line_def.iter().map(|(id, _)| id).collect();
        GameScreenData {
            doc,
            world,
            ids: DocumentIds::new(),
            bindings: ResourceBindings::default(),
            bindings_generation: u64::MAX,
            routes: SchematicRoutes::new(),
            merge: MergeView::new(),
            frame: None,
            diagnostics: Vec::new(),
            title,
            path,
            dirty,
            view: ViewState::new(),
            palette,
            wires,
        }
    }

    /// Rebuilds this document's bindings against the current resource pack.
    fn rebind(&mut self, resources: &Resources) {
        self.bindings = ResourceBindings::new(self.world.behavior_pack(), resources.pack());
        self.bindings_generation = resources.generation();
    }

    /// Rebuilds the bindings when the resource pack generation changed.
    fn ensure_bindings(&mut self, resources: &Resources) {
        if self.bindings_generation != resources.generation() {
            self.rebind(resources);
        }
    }

    /// Title shown on the tab: the document title plus the unsaved marker.
    fn tab_title(&self) -> String {
        if self.dirty {
            format!("{}*", self.title.as_str())
        } else {
            self.title.as_str().to_owned()
        }
    }

    /// Currently selected physical line, if the selection is a line.
    fn selected_line(&self) -> Option<Id<Line>> {
        match self.view.selection.first().copied() {
            Some(crate::view::Selection::Line(line)) => Some(line),
            _ => None,
        }
    }

    /// Refreshes the merge view and hands its invalidations to the route cache.
    fn refresh_merge(&mut self, resources: &Resources) {
        let changes = self.merge.refresh(&self.world, resources, &self.bindings);
        if !changes.is_empty() {
            self.routes.apply_merge_changes(&changes, &self.merge);
        }
    }

    /// Applies one authoritative change of this document.
    fn apply_delta(&mut self, delta: DocumentDelta) -> Result<(), ApplyError> {
        match delta {
            DocumentDelta::World(update) => {
                let new_element = match &update {
                    WorldUpdate::NewElement { element, .. } => Some(*element),
                    _ => None,
                };
                self.discard_view_references(&update);
                self.invalidate_before_update(&update);
                workspace::apply_world_update(&mut self.world, &mut self.ids, update)?;
                if let Some(element) = new_element {
                    if let Some(handle) = self.ids.resolve_element(element) {
                        self.routes.element_changed(handle);
                    }
                }
                Ok(())
            }
            DocumentDelta::Meta { title, path, dirty } => {
                self.title = title;
                self.path = path;
                self.dirty = dirty;
                Ok(())
            }
            DocumentDelta::Sim(sim) => {
                self.world.data.sim = sim;
                Ok(())
            }
        }
    }

    /// Drops view state that still names an object removed by this update.
    fn discard_view_references(&mut self, update: &WorldUpdate) {
        match update {
            WorldUpdate::ElementRemoved { element } => {
                if let Some(handle) = self.ids.resolve_element(*element) {
                    self.view.discard_element(handle);
                }
            }
            WorldUpdate::LineRemoved { line } => {
                if let Some(handle) = self.ids.resolve_line(*line) {
                    self.view.discard_line(handle);
                }
            }
            _ => {}
        }
    }

    /// Registers routing invalidations known before an update is applied.
    fn invalidate_before_update(&mut self, update: &WorldUpdate) {
        match update {
            WorldUpdate::NewElement { .. } => self.merge.invalidate(),
            WorldUpdate::NewLine { .. } => self.merge.invalidate(),
            WorldUpdate::ElementName { .. }
            | WorldUpdate::ElementMoved { .. }
            | WorldUpdate::LineName { .. }
            | WorldUpdate::NewTerrainRegion { .. }
            | WorldUpdate::TerrainRegionRemoved { .. }
            | WorldUpdate::SetTiles { .. }
            | WorldUpdate::NewNet { .. } => {}
            WorldUpdate::LineParam { line, .. } => {
                if let Some(handle) = self.ids.resolve_line(*line) {
                    if let Some(segment) = self.merge.segment_for_line(handle) {
                        self.routes.segment_changed(segment.key);
                    }
                }
            }
            WorldUpdate::ElementParam { element, .. }
            | WorldUpdate::ElementSchematic { element, .. } => {
                if let Some(handle) = self.ids.resolve_element(*element) {
                    self.routes.element_changed(handle);
                }
                if matches!(update, WorldUpdate::ElementParam { .. }) {
                    self.merge.invalidate();
                }
            }
            WorldUpdate::ElementRemoved { element } => {
                if let Some(handle) = self.ids.resolve_element(*element) {
                    self.routes.element_removed(handle);
                }
                self.merge.invalidate();
            }
            WorldUpdate::LineAttachStart { line, .. } | WorldUpdate::LineAttachEnd { line, .. } => {
                if let Some(handle) = self.ids.resolve_line(*line) {
                    if let Some(segment) = self.merge.segment_for_line(handle) {
                        self.routes.segment_changed(segment.key);
                    }
                }
                self.merge.invalidate();
            }
            WorldUpdate::LineInsertWaypoint { line, .. }
            | WorldUpdate::LineDeleteWaypoint { line, .. } => {
                if let Some(handle) = self.ids.resolve_line(*line) {
                    if let Some(segment) = self.merge.segment_for_line(handle) {
                        self.routes.segment_changed(segment.key);
                    }
                }
            }
            WorldUpdate::LineRemoved { line } => {
                if let Some(handle) = self.ids.resolve_line(*line) {
                    if let Some(segment) = self.merge.segment_for_line(handle) {
                        self.routes.segment_removed(segment.key);
                    }
                }
                self.merge.invalidate();
            }
            WorldUpdate::LineMergeAnchor { .. } => {
                self.merge.invalidate();
            }
            WorldUpdate::DeleteNet { net } => {
                if let Some(handle) = self.ids.resolve_net(*net) {
                    self.routes.net_removed(handle);
                }
            }
            WorldUpdate::Connect { net, .. } => {
                if let Some(handle) = self.ids.resolve_net(*net) {
                    self.routes.net_changed(handle);
                }
            }
            WorldUpdate::Disconnect { element, port } => {
                if let Some(handle) = self.ids.resolve_element(*element) {
                    let port = usize::try_from(*port).ok();
                    if let Some(net) = port.and_then(|port| {
                        self.world
                            .data
                            .elements
                            .get(handle.index())
                            .and_then(|instance| instance.nets.get(port))
                            .copied()
                            .flatten()
                    }) {
                        self.routes.net_changed(net);
                    }
                }
            }
        }
    }
}

/// One document page: its data and its own control tree.
///
/// The data are plain fields, not widget fields: handlers reach them through
/// [`GameEventContext`], and the render pass borrows them as the page's render
/// context. The central view is a [`ViewPane`] that only holds the rectangle the
/// middle row assigned; the pane asks the frame renderer to draw the page's view
/// from that context. The renderer bound is what lets the pane reach the host
/// drawing seam while the page impl stays derive-generated.
#[derive(Widget)]
#[ui(
    event_ctx = ShellCtx<'_>,
    layout = column,
    render_bound = crate::view::ViewRenderer
)]
struct GameScreen {
    // Document data.
    data: GameScreenData,

    // Controls of this document.
    #[ui(widget, event_ctx = ctx => GameEventContext::new(ctx, &mut self.data))]
    toolbar: Toolbar,
    /// Takes every pixel the fixed strips leave.
    #[ui(
        widget,
        flex = 1.0,
        event_ctx = ctx => GameEventContext::new(ctx, &mut self.data),
        render_ctx = ctx => &self.data,
    )]
    middle: GameMiddle,
    #[ui(widget)]
    bottom: LogPanel,
    #[ui(widget, event_ctx = ctx => GameEventContext::new(ctx, &mut self.data))]
    status: StatusBar,
}

impl GameScreen {
    /// A page for newly introduced document data.
    fn new(data: GameScreenData, theme: &Theme) -> GameScreen {
        let middle = GameMiddle::new(&data.palette, &data.wires, theme.panel);
        GameScreen {
            data,
            toolbar: Toolbar::default(),
            middle,
            bottom: LogPanel::default(),
            status: StatusBar::default(),
        }
    }

    /// Pushes the document state into the controls of this page.
    ///
    /// The palette and wire buttons follow the definitions of the document's
    /// behavior pack; the toolbar, the build panel and the wire list are
    /// disabled while the client is read-only. The log shows the latest
    /// diagnostics and the status bar shows the path and the current hint.
    fn sync(&mut self, resources: &Resources, read_only: bool, saving: bool, editing: bool) {
        let world = &self.data.world;
        let pack = world.behavior_pack();
        let palette_captions: Vec<String> = self
            .data
            .palette
            .iter()
            .map(|id| {
                let key = pack.element_def.key_of(*id);
                key.and_then(|key| {
                    resources
                        .element_meta(key)
                        .and_then(|meta| resources.l10n_text(meta.name))
                        .map(|text| text.to_owned())
                        .or_else(|| Some(key.to_owned()))
                })
                .unwrap_or_default()
            })
            .collect();
        let tool = self.data.view.tool;
        let wire_captions: Vec<String> = self
            .data
            .wires
            .iter()
            .map(|id| {
                let key = pack.line_def.key_of(*id);
                let name = pack
                    .line_def
                    .get(*id)
                    .and_then(|definition| resources.text(&definition.name))
                    .map(|text| text.to_owned())
                    .or_else(|| key.map(|key| key.to_owned()))
                    .unwrap_or_default();
                match tool {
                    Tool::PlaceWire { wire } if wire == *id => format!("● {name}"),
                    _ => name,
                }
            })
            .collect();
        let selection = self.data.view.selection.first().copied();
        let selected_label = match selection {
            Some(crate::view::Selection::Element(element)) => {
                element_label(resources, world, element)
            }
            Some(crate::view::Selection::Line(line)) => line_label(resources, world, line),
            None => String::new(),
        };
        let mut messages: Vec<String> = self
            .data
            .diagnostics
            .iter()
            .map(|row| row.message.to_string())
            .collect();
        messages.extend(
            self.data
                .merge
                .errors()
                .iter()
                .map(|error| error.message.to_string()),
        );
        let diagnostics: Vec<Label> = messages
            .iter()
            .rev()
            .take(LOG_ROWS)
            .rev()
            .map(|message| label(message))
            .collect();
        let path = self
            .data
            .path
            .as_ref()
            .map(|path| path.as_str().to_owned())
            .unwrap_or_default();
        let hint = match tool {
            Tool::PlaceWire { .. } => match &self.data.view.draft {
                Some(crate::view::Draft::Wire { .. }) => "接线：点击第二个端子；右键退出",
                _ => "接线：点击第一个端子",
            },
            Tool::PlaceElement(_) => "放置元件：点击视图中的地面",
            Tool::Select
                if matches!(self.data.view.hover, Some(crate::view::Hit::ElementPort(_))) =>
            {
                "请先选择导线（点击左侧导线列表）"
            }
            Tool::Select => "选择工具",
        }
        .to_owned();
        for (entry, caption) in self
            .middle
            .left
            .child
            .palette
            .children
            .iter_mut()
            .zip(palette_captions)
        {
            if entry.label != caption {
                entry.label = caption;
            }
            entry.enabled = !read_only;
        }
        for (entry, caption) in self
            .middle
            .left
            .child
            .wires
            .children
            .iter_mut()
            .zip(wire_captions)
        {
            if entry.label != caption {
                entry.label = caption;
            }
            entry.enabled = !read_only;
        }
        let running = matches!(self.data.world.data.sim.status, DocumentStatus::Running);
        self.toolbar.save.enabled = !read_only && !saving;
        self.toolbar.save_as.enabled = false;
        self.toolbar.run.enabled = !read_only;
        let run_label = if running { "暂停" } else { "运行" };
        if self.toolbar.run.label != run_label {
            self.toolbar.run.label = run_label.to_owned();
        }
        self.toolbar.view.enabled = !read_only;
        self.middle.left.child.select.enabled = !read_only;
        let selected_line = self.data.selected_line();
        let closure = selected_line.and_then(|line| self.data.merge.line_closure(line));
        if selection.is_none() {
            self.middle.right = None;
        } else {
            let panel = self.middle.object_panel();
            panel.name.text = selected_label;
            match selection {
                Some(crate::view::Selection::Element(element)) => {
                    if !matches!(&panel.controls, ObjectPanelControls::Element(_)) {
                        panel.controls = ObjectPanelControls::Element(ElementControls::default());
                    }
                    let column = self.data.frame.as_ref().and_then(|frame| {
                        let identity = self.data.ids.identity_element(element)?;
                        frame
                            .columns
                            .iter()
                            .find(|column| column.target == FrameTarget::Element(identity))
                    });
                    if let ObjectPanelControls::Element(controls) = &mut panel.controls {
                        controls.delete.enabled = !read_only && !editing;
                        let params_caption = if controls.show_params {
                            "隐藏参数"
                        } else {
                            "显示参数"
                        };
                        if controls.toggle_params.label != params_caption {
                            controls.toggle_params.label = params_caption.to_owned();
                        }
                        let ports_caption = if controls.show_ports {
                            "隐藏端口"
                        } else {
                            "显示端口"
                        };
                        if controls.toggle_ports.label != ports_caption {
                            controls.toggle_ports.label = ports_caption.to_owned();
                        }
                        controls.readouts.sync(world, element, column);
                        controls.params.sync(resources, world, element, !read_only);
                    }
                }
                Some(crate::view::Selection::Line(_)) => {
                    if !matches!(&panel.controls, ObjectPanelControls::Line(_)) {
                        panel.controls = ObjectPanelControls::Line(LineControls::default());
                    }
                    if let ObjectPanelControls::Line(controls) = &mut panel.controls {
                        let text = merge_state_label(closure);
                        if controls.state.text != text {
                            controls.state.text = text.to_owned();
                        }
                        controls.merge.enabled = !read_only
                            && !editing
                            && closure.is_some_and(|closure| !closure.active && closure.foldable);
                        controls.unmerge.enabled =
                            !read_only && !editing && closure.is_some_and(|closure| closure.active);
                        controls.delete.enabled = !read_only && !editing;
                    }
                }
                None => {}
            }
        }
        self.status.path.text = path;
        self.status.sim_time.text = format!("仿真时间 {:.2} s", self.data.world.data.sim.time);
        let frequency = match self.data.frame.as_ref() {
            Some(frame) => format!(
                "参考频率 f_ref {:.2} Hz",
                frame.omega / std::f64::consts::TAU
            ),
            None => "参考频率 f_ref —".to_owned(),
        };
        set_text(&mut self.status.frequency, &frequency);
        self.status.hint.text = hint;
        self.bottom.rows.children = diagnostics;
    }
}

impl<R: ViewRenderer> Render<R, GameScreenData> for ViewPane {
    /// Asks the frame renderer to draw this page's view in the pane.
    fn render(&self, _theme: &Theme, renderer: &mut R, ctx: &GameScreenData) {
        renderer.draw_view(
            self.rect,
            &ctx.view,
            ViewDocument {
                world: &ctx.world,
                ids: &ctx.ids,
                frame: ctx.frame.as_ref(),
                diagnostics: &ctx.diagnostics,
                routes: &ctx.routes,
                merge: &ctx.merge,
                bindings: &ctx.bindings,
            },
        );
    }
}

/// Side panels overlaid on the central view.
///
/// The view fills the whole area; the panels are positioned at the top-left
/// and top-right corners by the stack's two alignments. Later fields render on
/// top and are hit-tested first. The right panel exists only while an object is
/// selected, so without a selection it neither covers the view nor receives
/// its input.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = stack)]
struct GameMiddle {
    /// Fills the whole middle area behind the panels.
    #[ui(widget, align_x = stretch, align_y = stretch)]
    #[ui(on_input = Self::on_view_input)]
    view: ViewPane,
    #[ui(widget, align_x = start, align_y = start)]
    left: Panel<BuildPanel>,
    #[ui(widget, align_x = end, align_y = start)]
    right: Option<Panel<ObjectPanel>>,
}

impl GameMiddle {
    /// Builds the left panel around an empty pane, one button per definition
    /// and one button per wire type. The right panel appears on selection.
    fn new(
        palette: &[RegistryId<ElementDef>],
        wires: &[RegistryId<LineDef>],
        background: Rgba,
    ) -> GameMiddle {
        GameMiddle {
            view: ViewPane { rect: Rect::EMPTY },
            left: Panel {
                rect: Rect::EMPTY,
                background: Some(background),
                child: BuildPanel::new(palette, wires),
            },
            right: None,
        }
    }

    /// Creates the right panel on first use and returns its content.
    fn object_panel(&mut self) -> &mut ObjectPanel {
        if self.right.is_none() {
            self.right = Some(Panel {
                rect: Rect::EMPTY,
                background: self.left.background,
                child: ObjectPanel::default(),
            });
        }
        &mut self
            .right
            .as_mut()
            .expect("the object panel was just created")
            .child
    }

    /// Forwards one input event to the view.
    ///
    /// The stack already routed the event by hit testing: the view receives
    /// pointer events only while it is the topmost hit field, plus the
    /// synthetic leave and release events that clear or finish its gestures.
    fn on_view_input(&mut self, ctx: &mut GameEventContext<'_, '_>, event: &InputEvent) {
        match event {
            InputEvent::Key { .. } | InputEvent::Text { .. } => {}
            _ => ctx.handle_view_input(self.view.rect, event),
        }
    }
}

impl Default for GameMiddle {
    /// The placeholder a mapped dispatch moves the field out with; it carries
    /// no document data, so the reset value is the empty pane.
    fn default() -> GameMiddle {
        GameMiddle::new(&[], &[], Theme::default().panel)
    }
}

/// Main toolbar of the game screen.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = row, align = center)]
struct Toolbar {
    #[ui(widget)]
    #[ui(on_click = Self::on_save)]
    save: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_save_as)]
    save_as: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_toggle_run)]
    run: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_toggle_view)]
    view: Button,
}

impl Default for Toolbar {
    /// Buttons of the game toolbar, without document data.
    fn default() -> Toolbar {
        Toolbar {
            save: button("保存"),
            save_as: button("另存为"),
            run: button("运行"),
            view: button("视图"),
        }
    }
}

impl Toolbar {
    /// Queues a save of the page's document without a destination path.
    fn on_save(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        if ctx.shell.read_only {
            return;
        }
        let doc = ctx.data.doc;
        if ctx.shell.is_in_flight(PendingKind::Save(doc)) {
            return;
        }
        ctx.shell
            .commands
            .push((PendingKind::Save(doc), Request::Save { doc, path: None }));
    }

    /// The save-as dialog is out of scope for this round.
    fn on_save_as(&mut self, _ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {}

    /// Starts or pauses the simulation of the page's document.
    fn on_toggle_run(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        if ctx.shell.read_only {
            return;
        }
        let doc = ctx.data.doc;
        let command = if matches!(ctx.data.world.data.sim.status, DocumentStatus::Running) {
            SimCommand::Pause
        } else {
            SimCommand::Run
        };
        ctx.shell.commands.push((
            PendingKind::Edit,
            Request::Command(WorkspaceCommand::Simulation { doc, command }),
        ));
    }

    /// Switches the document between the map and the single-line view.
    fn on_toggle_view(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        ctx.data.view.kind = match ctx.data.view.kind {
            ViewKind::Map => ViewKind::Schematic,
            ViewKind::Schematic => ViewKind::Map,
        };
    }
}

/// Element palette and wire list.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = column, gap = 6.0)]
struct BuildPanel {
    #[ui(widget)]
    #[ui(on_click = Self::on_select)]
    select: Button,
    /// One button per element definition; `sync` keeps the captions in step
    /// with the resource pack.
    #[ui(widget)]
    #[ui(on_click = Self::on_palette, path = [..])]
    palette: Columns<Button>,
    /// One selectable wire type per line definition.
    #[ui(widget)]
    #[ui(on_click = Self::on_wire, path = [..])]
    wires: Columns<Button>,
}

impl BuildPanel {
    /// One button per definition, with the captions still unset.
    fn new(palette: &[RegistryId<ElementDef>], wires: &[RegistryId<LineDef>]) -> BuildPanel {
        BuildPanel {
            select: button("选择"),
            palette: Columns {
                children: palette.iter().map(|_| button("")).collect(),
                gap: 4.0,
                align: Align::Stretch,
                flex: 0.0,
            },
            wires: Columns {
                children: wires.iter().map(|_| button("")).collect(),
                gap: 4.0,
                align: Align::Stretch,
                flex: 0.0,
            },
        }
    }

    /// Switches the view to the select tool and clears an unfinished wire.
    fn on_select(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        if ctx.shell.read_only {
            return;
        }
        ctx.data.view.tool = Tool::Select;
        ctx.data.view.draft = None;
    }

    /// Starts placing the definition at `index` of the palette.
    fn on_palette(
        &mut self,
        ctx: &mut GameEventContext<'_, '_>,
        index: usize,
        _event: &ClickEvent,
    ) {
        if ctx.shell.read_only {
            return;
        }
        if let Some(proto) = ctx.data.palette.get(index).copied() {
            ctx.data.view.tool = Tool::PlaceElement(proto);
        }
    }

    /// Starts wiring with the wire type at `index` and clears any draft from a
    /// previous wire.
    fn on_wire(&mut self, ctx: &mut GameEventContext<'_, '_>, index: usize, _event: &ClickEvent) {
        if ctx.shell.read_only {
            return;
        }
        let Some(wire) = ctx.data.wires.get(index).copied() else {
            return;
        };
        ctx.data.view.draft = None;
        ctx.data.view.tool = Tool::PlaceWire { wire };
    }
}

/// State and available controls of the selected object.
///
/// The panel is only in the tree while an object is selected. Its name is
/// always present; the controls are the variant for the selected object.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = column)]
struct ObjectPanel {
    #[ui(widget)]
    name: Label,
    #[ui(widget)]
    controls: ObjectPanelControls,
}

/// Controls that depend on the kind of selected object.
#[derive(Widget, Default)]
#[ui(event_ctx = GameEventContext<'_, '_>)]
enum ObjectPanelControls {
    /// No controls, also the placeholder used while dispatching input.
    #[default]
    None,
    /// Controls for an element.
    Element(ElementControls),
    /// Controls for a line.
    Line(LineControls),
}

/// Controls for a selected element.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = column)]
struct ElementControls {
    #[ui(widget, on_click = Self::on_toggle_params)]
    toggle_params: Button,
    #[ui(widget, on_click = Self::on_toggle_ports)]
    toggle_ports: Button,
    show_params: bool,
    show_ports: bool,
    #[ui(widget, visible = self.show_ports)]
    readouts: PortReadouts,
    #[ui(widget, visible = self.show_params)]
    params: ParameterList,
    #[ui(widget, on_click = Self::on_delete)]
    delete: Button,
}

impl Default for ElementControls {
    /// Both sections shown, without rows or a selection to fill them.
    fn default() -> ElementControls {
        ElementControls {
            toggle_params: button("隐藏参数"),
            toggle_ports: button("隐藏端口"),
            show_params: true,
            show_ports: true,
            readouts: PortReadouts::default(),
            params: ParameterList::default(),
            delete: button("删除"),
        }
    }
}

impl ElementControls {
    /// Shows or hides the parameter list.
    fn on_toggle_params(&mut self, _ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        self.show_params = !self.show_params;
    }

    /// Shows or hides the port readouts.
    fn on_toggle_ports(&mut self, _ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        self.show_ports = !self.show_ports;
    }

    /// Opens the confirmation for deleting the selected element.
    fn on_delete(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        if ctx.shell.read_only || ctx.shell.is_in_flight(PendingKind::Edit) {
            return;
        }
        let Some(crate::view::Selection::Element(element)) =
            ctx.data.view.selection.first().copied()
        else {
            return;
        };
        let Some(target) = ctx.data.ids.identity_element(element) else {
            return;
        };
        let name = element_label(ctx.shell.resources, &ctx.data.world, element);
        ctx.shell.dialog = Some(DialogRequest::Delete {
            doc: ctx.data.doc,
            target: DeleteTarget::Element(target),
            message: format!("确定删除元件「{name}」吗？与它相连的接线也会一并删除。"),
        });
    }
}

/// Voltage and current readouts of the selected element's external ports.
///
/// The rows follow the definition's external port order. They are rebuilt only
/// when the selected element or its definition changes; every new frame
/// rewrites the texts in place. A port without a value in the latest frame
/// shows a dash.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = column, gap = 6.0)]
struct PortReadouts {
    selected: Option<Id<Element>>,
    proto: Option<RegistryId<ElementDef>>,
    #[ui(widget)]
    rows: Columns<PortReadout>,
}

impl Default for PortReadouts {
    /// A readout list without rows, rebuilt by `sync` for the selected element.
    fn default() -> PortReadouts {
        PortReadouts {
            selected: None,
            proto: None,
            rows: Columns {
                children: Vec::new(),
                gap: 6.0,
                align: Align::Stretch,
                flex: 0.0,
            },
        }
    }
}

impl PortReadouts {
    /// Rebuilds or updates the rows from the selected element's definition and
    /// the latest frame column of that element.
    fn sync(&mut self, world: &World, element: Id<Element>, column: Option<&FrameColumn>) {
        let Some(instance) = world.data.elements.get(element.index()) else {
            return;
        };
        let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
            return;
        };
        let same_schema = self.selected == Some(element)
            && self.proto == Some(instance.proto)
            && self.rows.children.len() == definition.ports.len();
        if !same_schema {
            self.rows.children = (0..definition.ports.len())
                .map(|index| PortReadout::new(index + 1))
                .collect();
            self.selected = Some(element);
            self.proto = Some(instance.proto);
        }
        for (index, row) in self.rows.children.iter_mut().enumerate() {
            let values = column.and_then(|column| column.values.get(index * 6..index * 6 + 6));
            match values {
                Some(values) => row.sync(
                    Some((values[0], values[1], values[2])),
                    Some((values[3], values[4], values[5])),
                ),
                None => row.sync(None, None),
            }
        }
    }
}

/// One external port of the selected element.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = column, gap = 2.0)]
struct PortReadout {
    #[ui(widget)]
    name: Label,
    #[ui(widget)]
    voltage: Label,
    #[ui(widget)]
    current: Label,
}

impl PortReadout {
    /// A row for port `number` (one based) without a frame value yet.
    fn new(number: usize) -> PortReadout {
        PortReadout {
            name: label(&format!("端口 {number}")),
            voltage: label("电压 —"),
            current: label("电流 —"),
        }
    }

    /// Rewrites the voltage and current texts from the dc and AC envelope
    /// components of one terminal, or from `None` when the frame has none.
    fn sync(&mut self, voltage: Option<(f64, f64, f64)>, current: Option<(f64, f64, f64)>) {
        let voltage = match voltage {
            Some((dc, re, im)) => format_phase_quantity("电压", dc, re, im, "V"),
            None => "电压 —".to_owned(),
        };
        let current = match current {
            Some((dc, re, im)) => format_phase_quantity("电流", dc, re, im, "A"),
            None => "电流 —".to_owned(),
        };
        set_text(&mut self.voltage, &voltage);
        set_text(&mut self.current, &current);
    }
}

/// Parameter controls of the selected element.
///
/// The rows follow the definition's parameter list. They are rebuilt only when
/// the selected object, its definition or the declared parameter types change;
/// an ordinary value update rewrites the controls in place so a drag is not
/// interrupted by the frame's synchronization pass.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = column, gap = 8.0)]
struct ParameterList {
    selected: Option<Id<Element>>,
    proto: Option<RegistryId<ElementDef>>,
    schema: Vec<Type>,
    #[ui(widget, on_click = Self::on_row_click, path = [..])]
    #[ui(on_input = Self::on_row_input)]
    rows: Columns<ParamRow>,
}

impl Default for ParameterList {
    /// A list without rows, rebuilt by `sync` for the selected element.
    fn default() -> ParameterList {
        ParameterList {
            selected: None,
            proto: None,
            schema: Vec::new(),
            rows: Columns {
                children: Vec::new(),
                gap: 8.0,
                align: Align::Stretch,
                flex: 0.0,
            },
        }
    }
}

impl ParameterList {
    /// Rebuilds or updates the rows from the selected element's definition and
    /// current parameter values.
    ///
    /// Parameter edits are applied to the local world immediately, so values
    /// read from it already include every change this client has sent.
    fn sync(&mut self, resources: &Resources, world: &World, element: Id<Element>, editable: bool) {
        let Some(instance) = world.data.elements.get(element.index()) else {
            return;
        };
        let Some(definition) = world.behavior_pack().element_def.get(instance.proto) else {
            return;
        };
        let same_schema = self.selected == Some(element)
            && self.proto == Some(instance.proto)
            && self.rows.children.len() == definition.params.len()
            && self.schema.len() == definition.params.len()
            && self
                .schema
                .iter()
                .zip(definition.params.iter())
                .all(|(stored, param)| *stored == param.typ);
        if !same_schema {
            self.rows.children = definition
                .params
                .iter()
                .enumerate()
                .map(|(index, param)| ParamRow::new(index as u32, param))
                .collect();
            self.schema = definition.params.iter().map(|param| param.typ).collect();
            self.selected = Some(element);
            self.proto = Some(instance.proto);
        }
        for (position, row) in self.rows.children.iter_mut().enumerate() {
            let Some(param) = definition.params.get(position) else {
                break;
            };
            let value = instance.params.get(position).unwrap_or(&param.default);
            row.sync(param, value, resources, editable);
        }
    }

    /// Sends the change produced by clicking the row at `index`, if any.
    fn on_row_click(
        &mut self,
        ctx: &mut GameEventContext<'_, '_>,
        index: usize,
        _event: &ClickEvent,
    ) {
        if ctx.shell.read_only {
            return;
        }
        let change = self
            .rows
            .children
            .get_mut(index)
            .and_then(ParamRow::take_commit);
        if let Some((param_index, value)) = change {
            self.send_param(ctx, param_index, value);
        }
    }

    /// Sends changes completed by pointer input, such as a seek bar release.
    fn on_row_input(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &InputEvent) {
        if ctx.shell.read_only {
            return;
        }
        let mut changes = Vec::new();
        for row in &mut self.rows.children {
            if let Some((param_index, value)) = row.take_commit() {
                changes.push((param_index, value));
            }
        }
        for (param_index, value) in changes {
            self.send_param(ctx, param_index, value);
        }
    }

    /// Queues one parameter edit for the element the rows were built for.
    fn send_param(&mut self, ctx: &mut GameEventContext<'_, '_>, param_index: u32, value: Value) {
        let Some(selected) = self.selected else {
            return;
        };
        let Some(crate::view::Selection::Element(current)) = ctx.data.view.selection.first() else {
            return;
        };
        if *current != selected {
            return;
        }
        let Some(instance) = ctx.data.world.data.elements.get(selected.index()) else {
            return;
        };
        if instance.params.get(param_index as usize) == Some(&value) {
            return;
        }
        let Some(element) = ctx.data.ids.identity_element(selected) else {
            return;
        };
        if ctx
            .data
            .world
            .set_element_param_at(selected, param_index, value.clone())
            .is_err()
        {
            return;
        }
        ctx.shell.commands.push((
            PendingKind::Edit,
            Request::Command(WorkspaceCommand::DocumentRequest {
                doc: ctx.data.doc,
                request: vec![WorldUpdateRequest::SetElementParam {
                    element,
                    index: param_index,
                    value,
                }],
            }),
        ));
    }
}

/// Controls for one parameter kind.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>)]
enum ParamRow {
    Bool(BoolParam),
    Float(FloatParam),
    Integer(IntegerParam),
    ReadOnly(ReadOnlyParam),
}

/// One boolean parameter: a caption and a switch.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = row, align = center, gap = 8.0)]
struct BoolParam {
    #[ui(widget, flex = 1.0)]
    name: Panel<Label>,
    #[ui(widget)]
    switch: Switch,
    index: u32,
}

/// One floating-point parameter: a caption, a value readout and a seek bar.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = column, gap = 4.0)]
struct FloatParam {
    #[ui(widget)]
    header: ParamHeader,
    #[ui(widget)]
    bar: SeekBar,
    index: u32,
    unit: String,
}

/// Caption and current value of a parameter row.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = row, align = center, gap = 8.0)]
struct ParamHeader {
    #[ui(widget, flex = 1.0)]
    name: Panel<Label>,
    #[ui(widget)]
    value: Label,
}

/// One integer parameter: a caption, the value and two step buttons.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = row, align = center, gap = 6.0)]
struct IntegerParam {
    #[ui(widget, flex = 1.0)]
    name: Panel<Label>,
    #[ui(widget, on_click = Self::on_decrement)]
    decrement: Button,
    #[ui(widget)]
    value: Label,
    #[ui(widget, on_click = Self::on_increment)]
    increment: Button,
    index: u32,
    typ: Type,
    unit: String,
    min: i64,
    max: i64,
    number: i64,
    editable: bool,
    changed: bool,
}

/// One parameter with a type that has no control of its own.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = row, align = center, gap = 8.0)]
struct ReadOnlyParam {
    #[ui(widget, flex = 1.0)]
    name: Panel<Label>,
    #[ui(widget)]
    value: Label,
}

impl ParamRow {
    /// Builds the empty control row for `param`; `sync` fills it.
    fn new(index: u32, param: &ParamDef) -> ParamRow {
        match param.typ {
            Type::Bool => ParamRow::Bool(BoolParam {
                name: stretch_label(),
                switch: Switch {
                    rect: Rect::EMPTY,
                    value: false,
                    enabled: false,
                    changed: false,
                },
                index,
            }),
            Type::F64 => ParamRow::Float(FloatParam {
                header: ParamHeader {
                    name: stretch_label(),
                    value: label(""),
                },
                bar: SeekBar {
                    rect: Rect::EMPTY,
                    value: 0.0,
                    min: 0.0,
                    max: 0.0,
                    step: 0.0,
                    enabled: false,
                    dragging: false,
                    commit: None,
                },
                index,
                unit: String::new(),
            }),
            Type::I32 | Type::U32 => ParamRow::Integer(IntegerParam {
                name: stretch_label(),
                decrement: button("-"),
                value: label(""),
                increment: button("+"),
                index,
                typ: param.typ,
                unit: String::new(),
                min: 0,
                max: 0,
                number: 0,
                editable: false,
                changed: false,
            }),
            Type::Text | Type::Matrix { .. } => ParamRow::ReadOnly(ReadOnlyParam {
                name: stretch_label(),
                value: label(""),
            }),
        }
    }

    /// Updates the row from the authoritative value and parameter metadata.
    fn sync(&mut self, param: &ParamDef, value: &Value, resources: &Resources, editable: bool) {
        let title = param_title(param, resources);
        let unit = param.unit.as_ref().map(Str::as_str).unwrap_or("");
        match self {
            ParamRow::Bool(row) => {
                set_text(&mut row.name.child, &title);
                let valid = match value {
                    Value::Bool(next) => {
                        row.switch.value = *next;
                        row.switch.changed = false;
                        true
                    }
                    _ => false,
                };
                if !valid {
                    row.switch.value = false;
                    row.switch.changed = false;
                }
                row.switch.enabled = editable && valid;
            }
            ParamRow::Float(row) => {
                set_text(&mut row.header.name.child, &title);
                row.unit = unit.to_owned();
                let min = param
                    .min
                    .as_ref()
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite());
                let max = param
                    .max
                    .as_ref()
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite());
                let current = value.as_f64();
                let (min, max) = float_range(param, min, max);
                row.bar.min = min;
                row.bar.max = max;
                row.bar.step = (max - min) / 1000.0;
                if !row.bar.dragging {
                    row.bar.value = current.unwrap_or(f64::NAN);
                    row.bar.commit = None;
                }
                row.bar.enabled = editable && current.is_some_and(f64::is_finite);
                row.update_value();
            }
            ParamRow::Integer(row) => row.sync(param, &title, unit, value, editable),
            ParamRow::ReadOnly(row) => {
                set_text(&mut row.name.child, &title);
                let mut text = format_value(value);
                append_unit(&mut text, unit);
                set_text(&mut row.value, &text);
            }
        }
    }

    /// Takes the value produced by a click or a finished drag.
    ///
    /// The returned pair is the definition index and the new value.
    fn take_commit(&mut self) -> Option<(u32, Value)> {
        match self {
            ParamRow::Bool(row) => {
                if row.switch.changed {
                    row.switch.changed = false;
                    Some((row.index, Value::Bool(row.switch.value)))
                } else {
                    None
                }
            }
            ParamRow::Float(row) => {
                let value = row.bar.commit.take()?;
                row.update_value();
                Some((row.index, Value::F64(value)))
            }
            ParamRow::Integer(row) => row.take_commit(),
            ParamRow::ReadOnly(_) => None,
        }
    }
}

impl FloatParam {
    /// Rewrites the numeric readout from the bar's current value.
    fn update_value(&mut self) {
        let mut text = format_float(self.bar.value, self.bar.step);
        append_unit(&mut text, &self.unit);
        set_text(&mut self.header.value, &text);
    }
}

impl IntegerParam {
    /// Updates the row from the authoritative integer and its bounds.
    fn sync(&mut self, param: &ParamDef, title: &str, unit: &str, value: &Value, editable: bool) {
        set_text(&mut self.name.child, title);
        self.unit = unit.to_owned();
        let current = match (self.typ, value) {
            (Type::I32, Value::I32(value)) => Some(i64::from(*value)),
            (Type::U32, Value::U32(value)) => Some(i64::from(*value)),
            _ => None,
        };
        let limits = integer_limits(param, self.typ);
        let valid = current.is_some() && limits.is_some();
        if let (Some(_), Some((min, max))) = (current, limits) {
            self.changed = false;
            self.min = min;
            self.max = max;
        } else {
            self.changed = false;
        }
        self.editable = editable && valid;
        match current {
            Some(current) if valid => {
                self.number = current;
                self.update_text();
            }
            Some(current) if !valid => {
                self.number = current;
                self.update_text();
            }
            _ => {
                let mut text = format_value(value);
                append_unit(&mut text, unit);
                set_text(&mut self.value, &text);
            }
        }
        self.update_buttons();
    }

    /// Moves the displayed integer toward the nearest allowed value.
    fn step(&mut self, delta: i64) {
        if !self.editable {
            return;
        }
        let next = self.number.saturating_add(delta).clamp(self.min, self.max);
        if next == self.number {
            return;
        }
        self.number = next;
        self.changed = true;
        self.update_text();
        self.update_buttons();
    }

    /// Handles the decrement button.
    fn on_decrement(&mut self, _ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        self.step(-1);
    }

    /// Handles the increment button.
    fn on_increment(&mut self, _ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        self.step(1);
    }

    /// Rewrites the value label from the displayed integer.
    fn update_text(&mut self) {
        let mut text = self.number.to_string();
        append_unit(&mut text, &self.unit);
        set_text(&mut self.value, &text);
    }

    /// Enables each button only when it can move the value further inside the
    /// allowed range.
    fn update_buttons(&mut self) {
        if !self.editable {
            self.decrement.enabled = false;
            self.increment.enabled = false;
            return;
        }
        self.decrement.enabled = self.number > self.min;
        self.increment.enabled = self.number < self.max;
    }

    /// Takes the pending integer edit, if the user changed it.
    fn take_commit(&mut self) -> Option<(u32, Value)> {
        if !self.changed {
            return None;
        }
        self.changed = false;
        let value = match self.typ {
            Type::I32 => Value::I32(self.number as i32),
            Type::U32 => Value::U32(self.number as u32),
            _ => return None,
        };
        Some((self.index, value))
    }
}

/// Localized caption of a parameter, falling back to its stable name.
fn param_title(param: &ParamDef, resources: &Resources) -> String {
    resources
        .text(&param.display_name)
        .filter(|text| !text.is_empty())
        .unwrap_or(param.name.as_str())
        .to_owned()
}

/// Appends a unit to a formatted value.
fn append_unit(text: &mut String, unit: &str) {
    if !unit.is_empty() {
        text.push(' ');
        text.push_str(unit);
    }
}

/// Sets a label's text, avoiding a new allocation when it already matches.
fn set_text(label: &mut Label, text: &str) {
    if label.text != text {
        label.text = text.to_owned();
    }
}

/// Formats a float with enough decimals to distinguish adjacent bar steps.
fn format_float(value: f64, step: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value.is_sign_positive() {
            "∞".to_owned()
        } else {
            "-∞".to_owned()
        };
    }
    let places = if step.is_finite() && step > 0.0 {
        let places = (-step.log10()).ceil();
        places.clamp(0.0, 9.0) as usize
    } else {
        3
    };
    format!("{value:.places$}")
}

/// Formats one terminal quantity as its DC component plus the amplitude and
/// phase angle of its AC envelope, in the reference frame.
fn format_phase_quantity(prefix: &str, dc: f64, re: f64, im: f64, unit: &str) -> String {
    format!(
        "{prefix} {} {unit}，交流 {} {unit}∠{:.1}°",
        format_float(dc, 0.0),
        format_float(re.hypot(im), 0.0),
        im.atan2(re).to_degrees(),
    )
}

/// Formats an unsupported parameter value as read-only text.
fn format_value(value: &Value) -> String {
    match value {
        Value::F64(value) => format_float(*value, 0.0),
        Value::I32(value) => value.to_string(),
        Value::U32(value) => value.to_string(),
        Value::Bool(value) => {
            if *value {
                "开".to_owned()
            } else {
                "关".to_owned()
            }
        }
        Value::Text(text) => text.to_string(),
        Value::Matrix { rows, cols, .. } => format!("{rows}×{cols} 矩阵"),
    }
}

/// Editing range of a float seek bar.
///
/// A complete declared range is authoritative. When content omits an endpoint,
/// the bar still needs a finite range, so the missing side is derived from the
/// default value instead of disabling the control. Built-in numeric parameters
/// declare both bounds; this fallback keeps older or partially described packs
/// editable.
fn float_range(param: &ParamDef, min: Option<f64>, max: Option<f64>) -> (f64, f64) {
    if let (Some(min), Some(max)) = (min, max) {
        if max > min {
            return (min, max);
        }
    }
    let default = param
        .default
        .as_f64()
        .filter(|value| value.is_finite())
        .unwrap_or(0.0);
    let scale = default.abs().max(1.0);
    let mut span = scale * 10.0;
    if !span.is_finite() {
        span = 10.0;
    }
    let (min, max) = match (min, max) {
        (Some(min), _) => (min, min + span),
        (None, Some(max)) => (max - span, max),
        (None, None) if default > 0.0 => (0.0, default * 10.0),
        (None, None) if default < 0.0 => (default * 10.0, 0.0),
        (None, None) => (-span, span),
    };
    if min.is_finite() && max.is_finite() && max > min {
        (min, max)
    } else {
        (-span, span)
    }
}

/// Converts a numeric bound of an integer parameter, rounding into the
/// inclusive range.
fn integer_bound(value: &Value, round_up: bool) -> Option<i64> {
    match value {
        Value::I32(value) => Some(i64::from(*value)),
        Value::U32(value) => Some(i64::from(*value)),
        Value::F64(value) if value.is_finite() => Some(if round_up {
            value.ceil() as i64
        } else {
            value.floor() as i64
        }),
        _ => None,
    }
}

/// Allowed integer range: the declared bounds on top of the type's own range.
fn integer_limits(param: &ParamDef, typ: Type) -> Option<(i64, i64)> {
    let (mut min, mut max) = match typ {
        Type::I32 => (i64::from(i32::MIN), i64::from(i32::MAX)),
        Type::U32 => (0, i64::from(u32::MAX)),
        _ => return None,
    };
    if let Some(bound) = param
        .min
        .as_ref()
        .and_then(|value| integer_bound(value, true))
    {
        min = min.max(bound);
    }
    if let Some(bound) = param
        .max
        .as_ref()
        .and_then(|value| integer_bound(value, false))
    {
        max = max.min(bound);
    }
    (min <= max).then_some((min, max))
}

/// Controls for a selected line.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = column)]
struct LineControls {
    #[ui(widget)]
    state: Label,
    #[ui(widget, on_click = Self::on_merge_lines)]
    merge: Button,
    #[ui(widget, on_click = Self::on_unmerge_lines)]
    unmerge: Button,
    #[ui(widget, on_click = Self::on_delete)]
    delete: Button,
}

impl Default for LineControls {
    /// A line control group whose state and availability are filled by `sync`.
    fn default() -> LineControls {
        LineControls {
            state: label(""),
            merge: button("合并线路"),
            unmerge: button("解合并"),
            delete: button("删除"),
        }
    }
}

impl LineControls {
    /// Sends the anchor change that merges the selected line's closure.
    fn on_merge_lines(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        if ctx.shell.read_only || ctx.shell.is_in_flight(PendingKind::Edit) {
            return;
        }
        let Some(line) = ctx.data.selected_line() else {
            return;
        };
        let Some(closure) = ctx.data.merge.line_closure(line).cloned() else {
            ctx.shell.dialog = Some(DialogRequest::Message(
                "线路缺少有效的单线图模型，无法合并".to_owned(),
            ));
            return;
        };
        if closure.active {
            return;
        }
        if !closure.foldable {
            ctx.shell.dialog = Some(DialogRequest::Message(
                "线路所在合并闭包不可折叠".to_owned(),
            ));
            return;
        }
        let Some(line_obj) = ctx.data.ids.identity_line(line) else {
            return;
        };
        ctx.shell.commands.push((
            PendingKind::Edit,
            Request::Command(WorkspaceCommand::DocumentRequest {
                doc: ctx.data.doc,
                request: vec![WorldUpdateRequest::SetLineMergeAnchors {
                    changes: vec![(line_obj, true)],
                }],
            }),
        ));
    }

    /// Sends one request clearing every anchor of the selected line's closure.
    fn on_unmerge_lines(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        if ctx.shell.read_only || ctx.shell.is_in_flight(PendingKind::Edit) {
            return;
        }
        let Some(line) = ctx.data.selected_line() else {
            return;
        };
        let Some(closure) = ctx.data.merge.line_closure(line).cloned() else {
            return;
        };
        if !closure.active {
            return;
        }
        let mut changes = Vec::with_capacity(closure.lines.len());
        for member in closure.lines {
            let Some(identity) = ctx.data.ids.identity_line(member) else {
                return;
            };
            changes.push((identity, false));
        }
        ctx.shell.commands.push((
            PendingKind::Edit,
            Request::Command(WorkspaceCommand::DocumentRequest {
                doc: ctx.data.doc,
                request: vec![WorldUpdateRequest::SetLineMergeAnchors { changes }],
            }),
        ));
    }

    /// Opens the confirmation for deleting the selected line.
    fn on_delete(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        if ctx.shell.read_only || ctx.shell.is_in_flight(PendingKind::Edit) {
            return;
        }
        let Some(line) = ctx.data.selected_line() else {
            return;
        };
        let Some(target) = ctx.data.ids.identity_line(line) else {
            return;
        };
        let name = line_label(ctx.shell.resources, &ctx.data.world, line);
        ctx.shell.dialog = Some(DialogRequest::Delete {
            doc: ctx.data.doc,
            target: DeleteTarget::Line(target),
            message: format!("确定删除线路「{name}」吗？"),
        });
    }
}

impl Default for ObjectPanel {
    /// An object panel whose name and controls are filled by `GameScreen::sync`.
    fn default() -> ObjectPanel {
        ObjectPanel {
            name: label(""),
            controls: ObjectPanelControls::default(),
        }
    }
}

/// Diagnostics and messages.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>, layout = column)]
struct LogPanel {
    #[ui(widget)]
    rows: Columns<Label>,
}

impl Default for LogPanel {
    /// A log without rows.
    fn default() -> LogPanel {
        LogPanel {
            rows: Columns {
                children: Vec::new(),
                gap: 2.0,
                align: Align::Stretch,
                flex: 0.0,
            },
        }
    }
}

/// Bottom status line.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = row, align = center, gap = 16.0)]
struct StatusBar {
    #[ui(widget)]
    path: Label,
    #[ui(widget)]
    sim_time: Label,
    #[ui(widget)]
    frequency: Label,
    #[ui(widget)]
    hint: Label,
}

impl Default for StatusBar {
    /// A status line without a path or hint.
    fn default() -> StatusBar {
        StatusBar {
            path: label(""),
            sim_time: label(""),
            frequency: label(""),
            hint: label(""),
        }
    }
}

/// The open dialog, or `None`.
///
/// Opening and closing a dialog only switches the variant; the tree is never
/// rebuilt. The dialog box itself is a `Dialog<T>` centred by a `Center<T>` of
/// the preferred size, so the ui crate places it and the dialog owns the title
/// and the chrome. `None` takes no space and does not swallow pointer input.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>)]
enum DialogState {
    /// No dialog.
    None,
    /// New-document form.
    New(Center<Dialog<NewDocumentForm>>),
    /// Open-file form.
    ///
    /// Only `apply_dialog` would create it, and that request is not applied
    /// this round; the variant keeps the tree shape complete.
    #[allow(dead_code)]
    Open(Center<Dialog<OpenForm>>),
    /// Save-as form.
    ///
    /// See the `Open` variant: not reachable this round.
    #[allow(dead_code)]
    SaveAs(Center<Dialog<SaveAsForm>>),
    /// Read-only message.
    Message(Center<Dialog<MessageDialog>>),
    /// Delete confirmation.
    Delete(Center<Dialog<DeleteDialog>>),
}

/// New-document form.
///
/// Two columns of buttons select the content pack and the map preset; the
/// session state owns both selections so the form itself stays a plain widget.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>, layout = column, gap = 8.0)]
struct NewDocumentForm {
    #[ui(widget)]
    #[ui(on_click = Self::on_pack, path = [..])]
    packs: Columns<Button>,
    #[ui(widget)]
    #[ui(on_click = Self::on_preset, path = [..])]
    presets: Columns<Button>,
    #[ui(widget)]
    #[ui(on_click = Self::on_confirm)]
    confirm: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_cancel)]
    cancel: Button,
}

impl NewDocumentForm {
    /// An empty form; `sync_dialog` fills both columns from the session state.
    fn new() -> NewDocumentForm {
        NewDocumentForm {
            packs: Columns {
                children: Vec::new(),
                gap: 4.0,
                align: Align::Stretch,
                flex: 0.0,
            },
            presets: Columns {
                children: Vec::new(),
                gap: 4.0,
                align: Align::Stretch,
                flex: 0.0,
            },
            confirm: button("确定"),
            cancel: button("取消"),
        }
    }

    /// Selects a pack and queues its preset list.
    fn on_pack(&mut self, ctx: &mut ShellCtx<'_>, index: usize, _event: &ClickEvent) {
        let Some((name, default_preset)) = ctx
            .catalog
            .get(index)
            .map(|pack| (pack.name.clone(), pack.default_preset.clone()))
        else {
            return;
        };
        ctx.selected_pack = Some(name.clone());
        ctx.default_preset = default_preset;
        ctx.presets.clear();
        ctx.selected_preset = None;
        ctx.commands.push((
            PendingKind::ListPresets,
            Request::ListPresets { pack: name },
        ));
    }

    /// Selects the preset at `index`.
    fn on_preset(&mut self, ctx: &mut ShellCtx<'_>, index: usize, _event: &ClickEvent) {
        if index < ctx.presets.len() {
            ctx.selected_preset = Some(index);
        }
    }

    /// Queues the new document with the selected pack and preset.
    fn on_confirm(&mut self, ctx: &mut ShellCtx<'_>, _event: &ClickEvent) {
        let Some(pack) = ctx.selected_pack.clone() else {
            return;
        };
        let Some(preset) = ctx
            .selected_preset
            .and_then(|index| ctx.presets.get(index))
            .map(|preset| preset.key.clone())
        else {
            return;
        };
        ctx.commands.push((
            PendingKind::NewDocument,
            Request::Command(WorkspaceCommand::NewDocument {
                name: None,
                pack,
                preset: Some(preset),
            }),
        ));
        ctx.dialog = Some(DialogRequest::Close);
    }

    /// Closes the dialog without sending anything.
    fn on_cancel(&mut self, ctx: &mut ShellCtx<'_>, _event: &ClickEvent) {
        ctx.dialog = Some(DialogRequest::Close);
    }
}

/// Open-file form.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>, layout = column)]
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
    /// The open form is out of scope for this round; closing is harmless.
    fn on_confirm(&mut self, _ctx: &mut ShellCtx<'_>, _event: &ClickEvent) {}

    /// Closes the dialog without sending anything.
    fn on_cancel(&mut self, ctx: &mut ShellCtx<'_>, _event: &ClickEvent) {
        ctx.dialog = Some(DialogRequest::Close);
    }
}

/// Save-as form.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>, layout = column)]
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
    /// The save-as form is out of scope for this round; closing is harmless.
    fn on_confirm(&mut self, _ctx: &mut ShellCtx<'_>, _event: &ClickEvent) {}

    /// Closes the dialog without sending anything.
    fn on_cancel(&mut self, ctx: &mut ShellCtx<'_>, _event: &ClickEvent) {
        ctx.dialog = Some(DialogRequest::Close);
    }
}

/// Read-only message dialog.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>, layout = column)]
struct MessageDialog {
    #[ui(widget)]
    body: Label,
    /// `None` on a fatal message, which cannot be dismissed.
    #[ui(widget)]
    #[ui(on_click = Self::on_close)]
    close: Option<Button>,
}

impl MessageDialog {
    /// A dismissable message.
    fn new(text: String) -> MessageDialog {
        MessageDialog {
            body: label(&text),
            close: Some(button("确定")),
        }
    }
}

impl MessageDialog {
    /// Closes the dialog.
    fn on_close(&mut self, ctx: &mut ShellCtx<'_>, _event: &ClickEvent) {
        ctx.dialog = Some(DialogRequest::Close);
    }
}

/// Confirmation of one element or line deletion.
#[derive(Widget)]
#[ui(event_ctx = ShellCtx<'_>, layout = column)]
struct DeleteDialog {
    #[ui(widget)]
    body: Label,
    #[ui(widget, on_click = Self::on_confirm)]
    confirm: Button,
    #[ui(widget, on_click = Self::on_cancel)]
    cancel: Button,
    /// Document the captured target belongs to.
    doc: DocId,
    /// Captured target identity.
    target: DeleteTarget,
}

impl DeleteDialog {
    /// A confirmation for the given target.
    fn new(doc: DocId, target: DeleteTarget, message: String) -> DeleteDialog {
        DeleteDialog {
            body: label(&message),
            confirm: button("删除"),
            cancel: button("取消"),
            doc,
            target,
        }
    }

    /// Queues the deletion of the captured target and closes the dialog.
    fn on_confirm(&mut self, ctx: &mut ShellCtx<'_>, _event: &ClickEvent) {
        if ctx.read_only || ctx.is_in_flight(PendingKind::Edit) {
            return;
        }
        let request = match self.target {
            DeleteTarget::Element(element) => WorldUpdateRequest::RemoveElement { element },
            DeleteTarget::Line(line) => WorldUpdateRequest::RemoveLine { line },
        };
        ctx.commands.push((
            PendingKind::Edit,
            Request::Command(WorkspaceCommand::DocumentRequest {
                doc: self.doc,
                request: vec![request],
            }),
        ));
        ctx.dialog = Some(DialogRequest::Close);
    }

    /// Closes the dialog without deleting anything.
    fn on_cancel(&mut self, ctx: &mut ShellCtx<'_>, _event: &ClickEvent) {
        ctx.dialog = Some(DialogRequest::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        float_range, format_phase_quantity, merge_state_label, DeleteDialog, DeleteTarget,
        ElementControls, GameEventContext, GamePage, GameScreen, GameScreenData, LineControls,
        NewDocumentForm, ObjectPanelControls, ParamRow, PendingKind, SavesList, Shell, ShellCtx,
        ShellState, WELCOME_TITLE,
    };
    use ccineud_common::expression::{Function, FunctionType, Inst, Type, Value};
    use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
    use ccineud_common::proto::buffer::{ChannelBuffer, PacketLimits};
    use ccineud_common::proto::c2s::{SimCommand, WorkspaceCommand};
    use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
    use ccineud_common::proto::s2c::{
        CommandResult, DiagnosticWire, DocumentDelta, Frame, FrameColumn, FrameTarget, SaveOutcome,
        ServerToClient, Severity,
    };
    use ccineud_common::proto::{ContentPackInfo, ObjId, PresetInfo, RequestId};
    use ccineud_common::registry::element::{ElementDef, ElementMeta, ElementPort, PortDef};
    use ccineud_common::registry::line::{Characteristics, LineDef};
    use ccineud_common::registry::param::ParamDef;
    use ccineud_common::registry::symbol::{OneLineModelDef, PortGroupDef, SymbolPort};
    use ccineud_common::registry::tag::TagSet;
    use ccineud_common::registry::tile::TileRegistry;
    use ccineud_common::registry::{
        BehaviorPack, ContentHash, RegistryKey, ResourcePack, SCHEMA_VERSION,
    };
    use ccineud_common::world::terrain::Terrain;
    use ccineud_common::world::{
        DocId, DocumentStatus, Element, ElementPortRef, Line, SimState, World,
    };
    use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
    use ccineud_ui::tab::{Tab, TabHost};
    use ccineud_ui::{
        Click, ClickEvent, Layout, LayoutCtx, Painter, Render, Size, TextMetrics, Theme,
    };
    use ccineud_util::id::Id;
    use ccineud_util::input::{Modifiers, PointerButton};
    use ccineud_util::math::{Rect, Rgba, Vec2};
    use ccineud_util::str::Str;

    use crate::gfx::{Mat4, Primitive, RenderApi, TextRun, Vertex, Viewport};
    use crate::host::{ClientEvent, ClientHost, CursorIcon};
    use crate::input::{InputEvent, InputState};
    use crate::resources::Resources;
    use crate::schematic::merge::LineClosure;
    use crate::session::{Request, Session};
    use crate::view::{
        Draft, Hit, Selection, Tool, ViewAction, ViewDocument, ViewKind, ViewRenderer, ViewState,
    };
    use crate::workspace::ApplyError;

    const FONT: f32 = 14.0;

    struct TestMetrics;

    impl TextMetrics for TestMetrics {
        fn measure(&self, text: &str, size: f32) -> Size {
            Size {
                w: text.chars().count() as f32 * size * 0.5,
                h: size,
            }
        }
    }

    fn empty_pack() -> ResourcePack {
        ResourcePack {
            l10n: Registry::default(),
            element_meta: Registry::default(),
            one_line_model: Registry::default(),
            model: Registry::default(),
            symbol_shape: Registry::default(),
            model_geometry: Registry::default(),
        }
    }

    fn merge_resources() -> Resources {
        let mut models = RegistryBuilder::new();
        let mut metas = RegistryBuilder::new();
        for key in ["element.bus", "element.load"] {
            models.add(
                key,
                OneLineModelDef {
                    drawing: ccineud_resources::shape::SymbolShape::default(),
                    labels: Vec::new(),
                    ports: vec![
                        SymbolPort {
                            pos: Vec2::new(-1.0, 0.0),
                            direction: Vec2::new(-1.0, 0.0),
                        },
                        SymbolPort {
                            pos: Vec2::new(1.0, 0.0),
                            direction: Vec2::new(1.0, 0.0),
                        },
                    ],
                    bounds: Rect::from_corners(Vec2::new(-1.0, -1.0), Vec2::new(1.0, 1.0)),
                    params: Vec::new(),
                    port_group: vec![0, 1],
                    port_group_def: vec![
                        PortGroupDef {
                            merge_group: 0,
                            main_port: 0,
                        },
                        PortGroupDef {
                            merge_group: 1,
                            main_port: 1,
                        },
                    ],
                },
            );
            metas.add(
                key,
                ElementMeta {
                    name: RegistryId::new(0),
                    desc: RegistryId::new(0),
                    one_line_model: Some(RegistryKey::from_str(key)),
                    model: None,
                },
            );
        }
        Resources::new(ResourcePack {
            l10n: Registry::default(),
            element_meta: metas.finish().expect("unique test keys"),
            one_line_model: models.finish().expect("unique test keys"),
            model: Registry::default(),
            symbol_shape: Registry::default(),
            model_geometry: Registry::default(),
        })
    }

    fn shell_state() -> ShellState {
        ShellState {
            commands: Vec::new(),
            pending: Vec::new(),
            catalog: Vec::new(),
            presets: Vec::new(),
            selected_pack: None,
            default_preset: None,
            selected_preset: None,
            dialog: None,
            now_millis: 0,
            read_only: false,
            save_queue: Vec::new(),
            saves_refresh: false,
            welcome_visible: true,
        }
    }

    /// Runs `f` with an event context over `state` and dummy frame inputs.
    fn with_shell_ctx<R>(state: &mut ShellState, f: impl FnOnce(&mut ShellCtx<'_>) -> R) -> R {
        let resources = Resources::new(empty_pack());
        let input = InputState::new();
        let mut ctx = ShellCtx::new(state, &resources, &input);
        f(&mut ctx)
    }

    /// Runs `f` with a document event context over `state` and `data`.
    fn with_game_ctx<R>(
        state: &mut ShellState,
        data: &mut GameScreenData,
        f: impl FnOnce(&mut GameEventContext<'_, '_>) -> R,
    ) -> R {
        let resources = Resources::new(empty_pack());
        let input = InputState::new();
        let mut shell = ShellCtx::new(state, &resources, &input);
        let mut ctx = GameEventContext::new(&mut shell, data);
        f(&mut ctx)
    }

    fn game_tabs(shell: &Shell) -> Vec<&str> {
        shell
            .app
            .tabs
            .tabs()
            .iter()
            .map(|tab| tab.title.as_str())
            .collect()
    }

    fn welcome_saves(shell: &Shell) -> &SavesList {
        match &shell.app.tabs.tabs()[0].content {
            GamePage::Welcome(page) => &page.child.child.saves,
            _ => panic!("the first tab is the welcome page"),
        }
    }

    fn game_and_state_mut(shell: &mut Shell, doc: DocId) -> (&mut GameScreen, &mut ShellState) {
        let Shell { app, state, .. } = shell;
        let screen = app
            .tabs
            .tabs_mut()
            .iter_mut()
            .find_map(|tab| match &mut tab.content {
                GamePage::Game(screen) if screen.data.doc == doc => Some(screen),
                _ => None,
            })
            .expect("the game page exists");
        (screen, state)
    }

    /// Applies one view action through the document's event context.
    fn apply_view_action(shell: &mut Shell, doc: DocId, action: ViewAction) {
        let (screen, state) = game_and_state_mut(shell, doc);
        with_game_ctx(state, &mut screen.data, |ctx| {
            ctx.apply_view_action(action);
        });
    }

    /// Clicks the save button of `doc` through its event context.
    fn click_toolbar_save(shell: &mut Shell, doc: DocId) {
        let (screen, state) = game_and_state_mut(shell, doc);
        let GameScreen { data, toolbar, .. } = screen;
        with_game_ctx(state, data, |ctx| {
            super::Toolbar::on_save(toolbar, ctx, &click_event());
        });
    }

    /// Clicks the run/pause button of `doc` through its event context.
    fn click_toolbar_run(shell: &mut Shell, doc: DocId) {
        let (screen, state) = game_and_state_mut(shell, doc);
        let GameScreen { data, toolbar, .. } = screen;
        with_game_ctx(state, data, |ctx| {
            super::Toolbar::on_toggle_run(toolbar, ctx, &click_event());
        });
    }

    fn click_event() -> ClickEvent {
        ClickEvent {
            position: Vec2::ZERO,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        }
    }

    fn ready_session() -> Session {
        let mut session = Session::new(PacketLimits::default());
        session
            .on_events(&[ClientEvent::Connected])
            .expect("connecting cannot fail");
        let mut sender = ChannelBuffer::new();
        sender
            .write(ServerToClient::Welcome)
            .expect("welcome encodes");
        session
            .on_events(&[ClientEvent::Message {
                frame: sender.take_outbox().into_boxed_slice(),
            }])
            .expect("a welcome frame decodes");
        let _ = session.take_outbox();
        session
    }

    fn constant(value: f64) -> Function {
        Function::new(
            FunctionType {
                formal_args: Vec::new(),
                outputs: vec![Type::F64],
            },
            vec![Inst::PushF64(value)],
        )
    }

    fn behavior_pack() -> BehaviorPack {
        let mut elements = RegistryBuilder::new();
        for key in ["element.bus", "element.load"] {
            elements.add(
                key,
                ElementDef {
                    bounding_box: ccineud_common::math::BoundingBox {
                        lower: ccineud_common::math::Vec3::new(-0.05, -0.05, -0.05),
                        upper: ccineud_common::math::Vec3::new(0.05, 0.05, 0.05),
                    },
                    tags: TagSet::new(),
                    ports: vec![PortDef::default(), PortDef::default()],
                    waypoint_count: 0,
                    primitives: Vec::new(),
                    params: Vec::new(),
                    outputs: Vec::new(),
                },
            );
        }
        let element_def = elements.finish().expect("unique element keys");
        let mut lines = RegistryBuilder::new();
        lines.add(
            "line.overhead",
            LineDef {
                name: RegistryKey::from_lit("l10n.line.overhead.name"),
                desc: RegistryKey::from_lit("l10n.line.overhead.desc"),
                tags: TagSet::new(),
                params: Vec::new(),
                outputs: Vec::new(),
                characteristics: Characteristics {
                    resistance: constant(0.0),
                    l: constant(0.0),
                    shunt_capacitance: constant(0.0),
                    grounding_resistance: constant(0.0),
                },
            },
        );
        let line_def = lines.finish().expect("unique line key");
        BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            default_preset: None,
            element_def,
            line_def,
        }
    }

    fn empty_behavior_pack() -> BehaviorPack {
        BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            default_preset: None,
            element_def: Registry::default(),
            line_def: Registry::default(),
        }
    }

    /// A pack whose one element declares every parameter kind the panel shows.
    fn parameter_pack() -> BehaviorPack {
        let mut elements = RegistryBuilder::new();
        elements.add(
            "element.test",
            ElementDef {
                bounding_box: ccineud_common::math::BoundingBox {
                    lower: ccineud_common::math::Vec3::new(-0.05, -0.05, -0.05),
                    upper: ccineud_common::math::Vec3::new(0.05, 0.05, 0.05),
                },
                tags: TagSet::new(),
                ports: vec![PortDef::default(), PortDef::default()],
                waypoint_count: 0,
                primitives: Vec::new(),
                params: vec![
                    ParamDef {
                        name: Str::Static("closed"),
                        display_name: RegistryKey::from_lit("l10n.test.closed"),
                        typ: Type::Bool,
                        default: Value::Bool(true),
                        min: None,
                        max: None,
                        unit: None,
                    },
                    ParamDef {
                        name: Str::Static("gain"),
                        display_name: RegistryKey::from_lit("l10n.test.gain"),
                        typ: Type::F64,
                        default: Value::F64(1.0),
                        min: Some(Value::F64(0.0)),
                        max: Some(Value::F64(10.0)),
                        unit: Some(Str::Static("pu")),
                    },
                    ParamDef {
                        name: Str::Static("poles"),
                        display_name: RegistryKey::from_lit("l10n.test.poles"),
                        typ: Type::U32,
                        default: Value::U32(2),
                        min: Some(Value::U32(1)),
                        max: Some(Value::U32(4)),
                        unit: None,
                    },
                    ParamDef {
                        name: Str::Static("free"),
                        display_name: RegistryKey::from_lit("l10n.test.free"),
                        typ: Type::F64,
                        default: Value::F64(0.5),
                        min: None,
                        max: None,
                        unit: None,
                    },
                    ParamDef {
                        name: Str::Static("note"),
                        display_name: RegistryKey::from_lit("l10n.test.note"),
                        typ: Type::Text,
                        default: Value::Text("note".into()),
                        min: None,
                        max: None,
                        unit: None,
                    },
                ],
                outputs: Vec::new(),
            },
        );
        BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            default_preset: None,
            element_def: elements.finish().expect("unique element keys"),
            line_def: Registry::default(),
        }
    }

    /// Opens a document with one selected element from [`parameter_pack`].
    fn open_parameter_document(shell: &mut Shell) -> (DocId, Id<Element>) {
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, parameter_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        let proto = shell
            .game(doc)
            .expect("the page exists")
            .data
            .world
            .behavior_pack()
            .element_def
            .find("element.test")
            .expect("the element exists");
        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc,
                update: DocumentDelta::World(WorldUpdate::NewElement {
                    proto,
                    transform: Transform::at(Vec3::ZERO),
                    schematic: SchematicPlacement {
                        pos: Vec2::ZERO,
                        yaw: 0.0,
                    },
                    element: ObjId::new(10),
                }),
            })
            .expect("the element applies");
        let element = shell
            .game(doc)
            .expect("the page exists")
            .data
            .ids
            .resolve_element(ObjId::new(10))
            .expect("the element has a local handle");
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.view.selection = vec![Selection::Element(element)];
        }
        shell.sync_pages(&Resources::new(empty_pack()));
        layout(shell, 1200.0, 900.0);
        (doc, element)
    }

    fn new_document(doc: u64, behavior: BehaviorPack) -> ServerToClient {
        ServerToClient::NewDocument {
            doc: DocId::new(doc),
            behavior,
            terrain: Terrain::default(),
            sim: SimState::new(),
            title: Str::Static("doc"),
            path: None,
            dirty: false,
        }
    }

    /// Opens a document with two buses and one line between them.
    fn open_document_with_line(shell: &mut Shell) -> DocId {
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        let (bus, line) = {
            let pack = shell
                .game(doc)
                .expect("the page exists")
                .data
                .world
                .behavior_pack();
            (
                pack.element_def
                    .find("element.bus")
                    .expect("the bus exists"),
                pack.line_def
                    .find("line.overhead")
                    .expect("the line exists"),
            )
        };
        for (x, id) in [(-5.0, 10u64), (5.0, 11)] {
            shell
                .on_server_message(ServerToClient::DocumentUpdate {
                    doc,
                    update: DocumentDelta::World(WorldUpdate::NewElement {
                        proto: bus,
                        transform: Transform::at(Vec3::ZERO),
                        schematic: SchematicPlacement {
                            pos: Vec2::new(x, 0.0),
                            yaw: 0.0,
                        },
                        element: ObjId::new(id),
                    }),
                })
                .expect("the element applies");
        }
        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc,
                update: DocumentDelta::World(WorldUpdate::NewLine {
                    proto: line,
                    from_element: ObjId::new(10),
                    from_port: 1,
                    to_element: ObjId::new(11),
                    to_port: 0,
                    waypoints: Vec::new(),
                    params: Vec::new(),
                    name: Str::Static("line"),
                    line: ObjId::new(20),
                }),
            })
            .expect("the line applies");
        doc
    }

    fn meta(title: &'static str, dirty: bool) -> DocumentDelta {
        DocumentDelta::Meta {
            title: Str::Static(title),
            path: None,
            dirty,
        }
    }

    fn layout(shell: &mut Shell, width: f32, height: f32) {
        let metrics = TestMetrics;
        shell.app.layout(
            Rect {
                min: Vec2::ZERO,
                max: Vec2::new(width, height),
            },
            &mut LayoutCtx {
                text: &metrics,
                scale: 1.0,
                font_size: FONT,
                now_millis: 0,
            },
        );
    }

    /// Lays out a game page with a non-empty object panel and returns the view,
    /// left panel and right panel rectangles.
    fn overlay_rects(shell: &mut Shell, doc: DocId, width: f32, height: f32) -> (Rect, Rect, Rect) {
        if let Some(screen) = shell.game_mut(doc) {
            screen.middle.object_panel().name.text = "选中".to_owned();
        }
        layout(shell, width, height);
        let screen = shell.game(doc).expect("the game page exists");
        (
            screen.middle.view.rect,
            screen.middle.left.rect,
            screen
                .middle
                .right
                .as_ref()
                .expect("the object panel exists")
                .rect,
        )
    }

    fn click(shell: &mut Shell, x: f32, y: f32) {
        let event = ClickEvent {
            position: Vec2::new(x, y),
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let resources = Resources::new(empty_pack());
        let input = InputState::new();
        let mut ctx = ShellCtx::new(&mut shell.state, &resources, &input);
        Click::on_click(&mut shell.app, &mut ctx, &event);
    }

    /// Routes one input event through the shell's widget tree.
    fn route_input(shell: &mut Shell, input: &InputEvent) {
        let resources = Resources::new(empty_pack());
        shell.input.update(input);
        let mut ctx = ShellCtx::new(&mut shell.state, &resources, &shell.input);
        super::Shell::route(&mut shell.app, &mut ctx, input);
    }

    fn catalog() -> Vec<ContentPackInfo> {
        vec![ContentPackInfo {
            name: "base".into(),
            default_preset: Some("flat".into()),
        }]
    }

    fn presets() -> Vec<PresetInfo> {
        vec![
            PresetInfo {
                key: "flat".into(),
                name: RegistryKey::from_lit("l10n.preset.flat.name"),
                tile_size_m: 10.0,
            },
            PresetInfo {
                key: "hills".into(),
                name: RegistryKey::from_lit("l10n.preset.hills.name"),
                tile_size_m: 20.0,
            },
        ]
    }

    #[test]
    fn the_welcome_tab_is_first_and_not_closeable() {
        let shell = Shell::new();

        assert_eq!(shell.app.tabs.tabs().len(), 1);
        assert_eq!(shell.app.tabs.tabs()[0].title, WELCOME_TITLE);
        assert!(!shell.app.tabs.tabs()[0].closeable);
        assert!(matches!(
            shell.app.tabs.tabs()[0].content,
            GamePage::Welcome(_)
        ));
    }

    #[test]
    fn a_new_document_becomes_the_active_game_tab() {
        let mut shell = Shell::new();
        shell.state.read_only = false;

        shell
            .on_server_message(new_document(7, behavior_pack()))
            .expect("a new document is accepted");

        assert_eq!(shell.app.tabs.tabs().len(), 2);
        assert_eq!(game_tabs(&shell), vec![WELCOME_TITLE, "doc"]);
        assert_eq!(
            shell.app.tabs.active_content().and_then(GamePage::doc),
            Some(DocId::new(7))
        );
        let screen = shell.game(DocId::new(7)).expect("the page exists");
        assert_eq!(screen.data.title.as_str(), "doc");
        assert_eq!(screen.data.path, None);
        assert!(!screen.data.dirty);
        assert_eq!(screen.data.palette.len(), 2);
        assert_eq!(screen.data.wires.len(), 1);
        assert_eq!(screen.middle.left.child.palette.children.len(), 2);
        assert_eq!(screen.middle.left.child.wires.children.len(), 1);
        assert_eq!(screen.data.view.map_camera.zoom, 1.0);
    }

    #[test]
    fn a_view_receives_a_preview_pointer_only_while_it_can_edit() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(7, behavior_pack()))
            .expect("a new document is accepted");
        layout(&mut shell, 1000.0, 700.0);
        let doc = DocId::new(7);
        let proto = shell.game(doc).expect("the page exists").data.palette[0];
        shell.game_mut(doc).expect("the page exists").data.view.tool = Tool::PlaceElement(proto);
        let pane = shell.game(doc).expect("the page exists").middle.view.rect;
        let has_preview = |shell: &Shell| {
            let screen = shell.game(doc).expect("the page exists");
            let projection = screen.data.view.map_camera.view_projection(
                pane,
                &crate::view::basis_of(ViewKind::Map),
                -1.0,
                1.0,
            );
            screen
                .data
                .view
                .placement_preview(pane, &projection, &screen.data.world)
                .is_some()
        };

        route_input(&mut shell, &InputEvent::PointerMoved { pos: pane.center() });
        shell.sync_preview_pointer();
        assert!(
            has_preview(&shell),
            "a pointer inside the pane shows a preview"
        );

        route_input(
            &mut shell,
            &InputEvent::PointerMoved {
                pos: Vec2::new(pane.max.x + 20.0, pane.max.y + 20.0),
            },
        );
        shell.sync_preview_pointer();
        assert!(
            !has_preview(&shell),
            "moving the pointer to the panels drops the preview"
        );

        route_input(&mut shell, &InputEvent::PointerMoved { pos: pane.center() });
        shell.state.read_only = true;
        shell.sync_preview_pointer();
        assert!(
            !has_preview(&shell),
            "a read-only client draws no placement preview"
        );
        shell.state.read_only = false;
        shell.sync_preview_pointer();
        assert!(
            has_preview(&shell),
            "the preview returns without another pointer event"
        );
    }

    #[test]
    fn side_panels_overlay_the_whole_view() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        let (view, left, right) = overlay_rects(&mut shell, doc, 1000.0, 700.0);

        assert_eq!(view.min.x, 0.0);
        assert_eq!(view.max.x, 1000.0);
        assert_eq!(left.min.x, view.min.x);
        assert_eq!(left.min.y, view.min.y);
        assert_eq!(right.max.x, view.max.x);
        assert_eq!(right.min.y, view.min.y);
        assert!(left.max.x > left.min.x);
        assert!(right.max.x > right.min.x);
        assert!(left.max.x <= right.min.x);

        let screen = shell.game(doc).expect("the page exists");
        assert_eq!(screen.middle.left.background, Some(Theme::default().panel));
        assert_eq!(
            screen.middle.right.as_ref().map(|panel| panel.background),
            Some(Some(Theme::default().panel))
        );
    }

    #[test]
    fn pointer_input_passes_through_where_the_panel_would_be() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        layout(&mut shell, 1000.0, 700.0);
        let view = shell.game(doc).expect("the page exists").middle.view.rect;
        assert!(shell
            .game(doc)
            .expect("the page exists")
            .middle
            .right
            .is_none());
        let pos = Vec2::new(view.max.x - 30.0, view.center().y);
        let zoom = shell
            .game(doc)
            .expect("the page exists")
            .data
            .view
            .map_camera
            .zoom;

        route_input(
            &mut shell,
            &InputEvent::Wheel {
                pos,
                delta: Vec2::new(0.0, 40.0),
                modifiers: Modifiers::NONE,
            },
        );
        assert_ne!(
            shell
                .game(doc)
                .expect("the page exists")
                .data
                .view
                .map_camera
                .zoom,
            zoom,
            "the view receives input where no object panel is shown"
        );
    }

    #[test]
    fn panel_pointer_input_does_not_reach_the_view() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        let proto = shell.game(doc).expect("the page exists").data.palette[0];
        shell.game_mut(doc).expect("the page exists").data.view.tool = Tool::PlaceElement(proto);
        let (view, _left, right) = overlay_rects(&mut shell, doc, 1000.0, 700.0);
        let panel = right.center();

        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: panel,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        );
        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: panel,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        );
        assert!(
            shell.state.commands.is_empty(),
            "a click on the panel never clicks the view underneath"
        );

        let zoom = shell
            .game(doc)
            .expect("the page exists")
            .data
            .view
            .map_camera
            .zoom;
        route_input(
            &mut shell,
            &InputEvent::Wheel {
                pos: panel,
                delta: Vec2::new(0.0, 40.0),
                modifiers: Modifiers::NONE,
            },
        );
        assert_eq!(
            shell
                .game(doc)
                .expect("the page exists")
                .data
                .view
                .map_camera
                .zoom,
            zoom,
            "the wheel over a panel does not zoom the view"
        );

        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: view.center(),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        );
        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: view.center(),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        );
        assert!(!shell.state.commands.is_empty());
    }

    #[test]
    fn view_gestures_finish_over_a_panel_without_clicking_the_view() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        let proto = shell.game(doc).expect("the page exists").data.palette[0];
        shell.game_mut(doc).expect("the page exists").data.view.tool = Tool::PlaceElement(proto);
        let (view, _left, right) = overlay_rects(&mut shell, doc, 1000.0, 700.0);

        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: view.center(),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        );
        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: right.center(),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        );
        assert!(
            shell.state.commands.is_empty(),
            "a press in the view released over a panel is not a view click"
        );

        shell.game_mut(doc).expect("the page exists").data.view.tool = Tool::Select;
        let center = shell
            .game(doc)
            .expect("the page exists")
            .data
            .view
            .map_camera
            .center;
        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: view.center(),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        );
        route_input(
            &mut shell,
            &InputEvent::PointerMoved {
                pos: view.center() + Vec2::new(40.0, 0.0),
            },
        );
        route_input(
            &mut shell,
            &InputEvent::PointerMoved {
                pos: right.center(),
            },
        );
        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: right.center(),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        );
        let screen = shell.game(doc).expect("the page exists");
        assert!(screen.data.view.draft.is_none());
        assert_ne!(screen.data.view.map_camera.center, center);
    }

    #[test]
    fn pointer_over_a_panel_hides_the_preview_and_uses_the_default_cursor() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        let proto = shell.game(doc).expect("the page exists").data.palette[0];
        shell.game_mut(doc).expect("the page exists").data.view.tool = Tool::PlaceElement(proto);
        let (view, _left, right) = overlay_rects(&mut shell, doc, 1000.0, 700.0);
        let has_preview = |shell: &Shell| {
            let screen = shell.game(doc).expect("the page exists");
            let projection = screen.data.view.map_camera.view_projection(
                view,
                &crate::view::basis_of(ViewKind::Map),
                -1.0,
                1.0,
            );
            screen
                .data
                .view
                .placement_preview(view, &projection, &screen.data.world)
                .is_some()
        };
        let mut host = RecordingHost::default();

        route_input(&mut shell, &InputEvent::PointerMoved { pos: view.center() });
        shell.sync_preview_pointer();
        shell.update_cursor(&mut host, false);
        assert!(has_preview(&shell));
        assert_eq!(host.cursor, CursorIcon::Crosshair);

        route_input(
            &mut shell,
            &InputEvent::PointerMoved {
                pos: right.center(),
            },
        );
        shell.sync_preview_pointer();
        shell.update_cursor(&mut host, false);
        assert!(!has_preview(&shell));
        assert_eq!(host.cursor, CursorIcon::Default);
    }

    #[test]
    fn a_duplicate_new_document_is_rejected() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(7, empty_behavior_pack()))
            .expect("first");

        match shell.on_server_message(new_document(7, empty_behavior_pack())) {
            Err(ApplyError::DuplicateDocument(doc)) => assert_eq!(doc, DocId::new(7)),
            other => panic!("expected DuplicateDocument, got {other:?}"),
        }
        assert_eq!(shell.app.tabs.tabs().len(), 2);
    }

    #[test]
    fn updates_write_only_their_own_document() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, empty_behavior_pack()))
            .expect("first");
        shell
            .on_server_message(new_document(2, empty_behavior_pack()))
            .expect("second");

        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc: DocId::new(1),
                update: meta("renamed", true),
            })
            .expect("meta applies");
        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc: DocId::new(2),
                update: DocumentDelta::Sim(SimState {
                    time: 5.0,
                    ..SimState::new()
                }),
            })
            .expect("sim applies");
        shell
            .on_server_message(ServerToClient::Frame {
                doc: DocId::new(2),
                frame: Box::new(Frame {
                    time: 5.0,
                    omega: 0.0,
                    columns: Vec::new(),
                }),
            })
            .expect("a frame applies");
        shell
            .on_server_message(ServerToClient::Diagnostics {
                doc: DocId::new(1),
                list: vec![DiagnosticWire {
                    severity: Severity::Warning,
                    code: 1,
                    message: "check".into(),
                    time: 0.0,
                    target: None,
                }],
            })
            .expect("diagnostics apply");

        let first = shell.game(DocId::new(1)).expect("first page");
        assert_eq!(first.data.title.as_str(), "renamed");
        assert!(first.data.dirty);
        assert_eq!(first.data.diagnostics.len(), 1);
        assert_eq!(first.data.world.data.sim.time, 0.0);

        let second = shell.game(DocId::new(2)).expect("second page");
        assert_eq!(second.data.title.as_str(), "doc");
        assert!(!second.data.dirty);
        assert!(second.data.diagnostics.is_empty());
        assert_eq!(second.data.world.data.sim.time, 5.0);
        assert!(second.data.frame.is_some());
    }

    #[test]
    fn updates_of_unknown_documents_are_rejected() {
        let mut shell = Shell::new();

        match shell.on_server_message(ServerToClient::DocumentUpdate {
            doc: DocId::new(9),
            update: meta("x", false),
        }) {
            Err(ApplyError::UnknownDocument(doc)) => assert_eq!(doc, DocId::new(9)),
            other => panic!("expected UnknownDocument, got {other:?}"),
        }
        match shell.on_server_message(ServerToClient::CloseDocument { doc: DocId::new(9) }) {
            Err(ApplyError::UnknownDocument(doc)) => assert_eq!(doc, DocId::new(9)),
            other => panic!("expected UnknownDocument, got {other:?}"),
        }
    }

    #[test]
    fn closing_a_document_removes_its_tab_and_falls_back_to_a_neighbour() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, empty_behavior_pack()))
            .expect("first");
        shell
            .on_server_message(new_document(2, empty_behavior_pack()))
            .expect("second");
        shell.app.tabs.activate(1);

        shell
            .on_server_message(ServerToClient::CloseDocument { doc: DocId::new(1) })
            .expect("closing an inactive document works");
        assert_eq!(game_tabs(&shell), vec![WELCOME_TITLE, "doc"]);
        assert_eq!(
            shell.app.tabs.active_content().and_then(GamePage::doc),
            Some(DocId::new(2))
        );

        shell
            .on_server_message(ServerToClient::CloseDocument { doc: DocId::new(2) })
            .expect("closing the active document works");
        assert_eq!(game_tabs(&shell), vec![WELCOME_TITLE]);
        assert_eq!(
            shell.app.tabs.active_content().and_then(GamePage::doc),
            None
        );
    }

    #[test]
    fn sync_pages_updates_titles_buttons_and_the_object_panel() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("first");
        let resources = Resources::new(empty_pack());

        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc: DocId::new(1),
                update: meta("renamed", true),
            })
            .expect("meta applies");
        shell.sync_pages(&resources);
        assert_eq!(game_tabs(&shell), vec![WELCOME_TITLE, "renamed*"]);
        assert!(shell.app.tabs.tabs()[1].closeable);

        let screen = shell.game(DocId::new(1)).expect("the page exists");
        assert!(screen.middle.left.child.palette.children[0].enabled);
        assert!(screen.toolbar.view.enabled);
        assert!(screen.toolbar.save.enabled, "a new document can be saved");
        assert!(!screen.toolbar.save_as.enabled, "saving as is out of scope");
        assert!(screen.toolbar.run.enabled);
        assert_eq!(screen.toolbar.run.label, "运行");

        shell.state.read_only = true;
        shell.sync_pages(&resources);
        assert!(!shell.app.tabs.tabs()[1].closeable);
        let screen = shell.game(DocId::new(1)).expect("the page exists");
        assert!(!screen.toolbar.view.enabled);
        assert!(!screen.toolbar.save.enabled);
        assert!(!screen.toolbar.run.enabled);
        assert!(!screen.middle.left.child.palette.children[0].enabled);
        assert!(!screen.middle.left.child.wires.children[0].enabled);
        assert!(
            screen.middle.right.is_none(),
            "an empty selection has no object panel"
        );
    }

    #[test]
    fn the_object_panel_follows_the_selection() {
        assert!(matches!(
            ObjectPanelControls::default(),
            ObjectPanelControls::None
        ));
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        let resources = Resources::new(empty_pack());
        let proto = shell
            .game(doc)
            .expect("the page exists")
            .data
            .world
            .behavior_pack()
            .element_def
            .find("element.bus")
            .expect("the pack defines a bus");
        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc,
                update: DocumentDelta::World(WorldUpdate::NewElement {
                    proto,
                    transform: Transform::at(Vec3::ZERO),
                    schematic: SchematicPlacement {
                        pos: Vec2::ZERO,
                        yaw: 0.0,
                    },
                    element: ObjId::new(10),
                }),
            })
            .expect("the element applies");
        let element = shell
            .game(doc)
            .expect("the page exists")
            .data
            .ids
            .resolve_element(ObjId::new(10))
            .expect("the element has a local handle");
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.view.selection = vec![Selection::Element(element)];
        }
        shell.sync_pages(&resources);
        let screen = shell.game(doc).expect("the page exists");
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("a selection shows the panel")
            .child;
        assert!(!panel.name.text.is_empty());
        let ObjectPanelControls::Element(controls) = &panel.controls else {
            panic!("an element selection shows the element controls");
        };
        assert!(controls.delete.enabled);
        if let Some(screen) = shell.game_mut(doc) {
            screen.sync(&resources, true, false, false);
        }
        let screen = shell.game(doc).expect("the page exists");
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("a selection shows the panel")
            .child;
        let ObjectPanelControls::Element(controls) = &panel.controls else {
            panic!("the element controls remain");
        };
        assert!(!controls.delete.enabled);

        shell
            .game_mut(doc)
            .expect("the page exists")
            .data
            .view
            .selection
            .clear();
        shell.sync_pages(&resources);
        let screen = shell.game(doc).expect("the page exists");
        assert!(screen.middle.right.is_none());
    }

    #[test]
    fn deleting_an_element_or_line_waits_for_confirmation() {
        let mut shell = Shell::new();
        let doc = open_document_with_line(&mut shell);
        let (element_handle, line_handle) = {
            let data = &shell.game(doc).expect("the page exists").data;
            (
                data.ids
                    .resolve_element(ObjId::new(10))
                    .expect("the element has a local handle"),
                data.ids
                    .resolve_line(ObjId::new(20))
                    .expect("the line has a local handle"),
            )
        };

        if let Some(screen) = shell.game_mut(doc) {
            screen.data.view.selection = vec![Selection::Line(line_handle)];
        }
        let (screen, state) = game_and_state_mut(&mut shell, doc);
        let mut controls = LineControls::default();
        with_game_ctx(state, &mut screen.data, |ctx| {
            LineControls::on_delete(&mut controls, ctx, &click_event());
        });
        assert!(
            shell.state.commands.is_empty(),
            "delete waits for confirmation"
        );
        let request = shell.state.dialog.take().expect("a confirmation is queued");
        let super::DialogRequest::Delete {
            doc: dialog_doc,
            target,
            message,
        } = &request
        else {
            panic!("the delete confirmation is queued");
        };
        assert_eq!(*dialog_doc, doc);
        assert_eq!(*target, DeleteTarget::Line(ObjId::new(20)));
        assert!(message.contains("线路"));
        shell.apply_dialog(request);
        let super::DialogState::Delete(center) = &mut shell.app.modal else {
            panic!("the delete confirmation is open");
        };
        with_shell_ctx(&mut shell.state, |ctx| {
            DeleteDialog::on_confirm(&mut center.child.child, ctx, &click_event());
        });
        assert_eq!(shell.state.dialog, Some(super::DialogRequest::Close));
        match &shell.state.commands[0] {
            (
                PendingKind::Edit,
                Request::Command(WorkspaceCommand::DocumentRequest {
                    doc: queued_doc,
                    request,
                }),
            ) => {
                assert_eq!(*queued_doc, doc);
                assert!(matches!(
                    request.as_slice(),
                    [WorldUpdateRequest::RemoveLine { line }] if *line == ObjId::new(20)
                ));
            }
            other => panic!("expected one remove-line request, got {other:?}"),
        }

        shell.state.commands.clear();
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.view.selection = vec![Selection::Element(element_handle)];
        }
        let (screen, state) = game_and_state_mut(&mut shell, doc);
        let mut controls = ElementControls::default();
        with_game_ctx(state, &mut screen.data, |ctx| {
            ElementControls::on_delete(&mut controls, ctx, &click_event());
        });
        assert!(
            shell.state.commands.is_empty(),
            "delete waits for confirmation"
        );
        let request = shell.state.dialog.take().expect("a confirmation is queued");
        let super::DialogRequest::Delete {
            doc: dialog_doc,
            target,
            message,
        } = &request
        else {
            panic!("the delete confirmation is queued");
        };
        assert_eq!(*dialog_doc, doc);
        assert_eq!(*target, DeleteTarget::Element(ObjId::new(10)));
        assert!(message.contains("接线"));
        shell.apply_dialog(request);
        let super::DialogState::Delete(center) = &mut shell.app.modal else {
            panic!("the delete confirmation is open");
        };
        with_shell_ctx(&mut shell.state, |ctx| {
            DeleteDialog::on_confirm(&mut center.child.child, ctx, &click_event());
        });
        assert_eq!(shell.state.dialog, Some(super::DialogRequest::Close));
        match &shell.state.commands[0] {
            (
                PendingKind::Edit,
                Request::Command(WorkspaceCommand::DocumentRequest {
                    doc: queued_doc,
                    request,
                }),
            ) => {
                assert_eq!(*queued_doc, doc);
                assert!(matches!(
                    request.as_slice(),
                    [WorldUpdateRequest::RemoveElement { element }]
                        if *element == ObjId::new(10)
                ));
            }
            other => panic!("expected one remove-element request, got {other:?}"),
        }
    }

    #[test]
    fn cancelling_a_delete_confirmation_sends_nothing() {
        let mut shell = Shell::new();
        let mut dialog = DeleteDialog::new(
            DocId::new(1),
            DeleteTarget::Element(ObjId::new(10)),
            "确定删除吗".to_owned(),
        );
        shell.state.read_only = true;
        with_shell_ctx(&mut shell.state, |ctx| {
            DeleteDialog::on_confirm(&mut dialog, ctx, &click_event());
        });
        assert!(shell.state.commands.is_empty());
        assert!(shell.state.dialog.is_none());
        shell.state.read_only = false;
        with_shell_ctx(&mut shell.state, |ctx| {
            DeleteDialog::on_cancel(&mut dialog, ctx, &click_event());
        });
        assert!(shell.state.commands.is_empty());
        assert_eq!(shell.state.dialog, Some(super::DialogRequest::Close));
    }

    #[test]
    fn removed_objects_are_dropped_from_selection_hover_and_draft() {
        let mut shell = Shell::new();
        let doc = open_document_with_line(&mut shell);
        let (element, line) = {
            let data = &shell.game(doc).expect("the page exists").data;
            (
                data.ids
                    .resolve_element(ObjId::new(10))
                    .expect("the element has a local handle"),
                data.ids
                    .resolve_line(ObjId::new(20))
                    .expect("the line has a local handle"),
            )
        };
        let port = ElementPortRef {
            element,
            port: ElementPort::new(0),
        };
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.view.selection = vec![Selection::Element(element), Selection::Line(line)];
            screen.data.view.hover = Some(Hit::ElementPort(port));
            screen.data.view.draft = Some(Draft::Wire { from: port });
        }

        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc,
                update: DocumentDelta::World(WorldUpdate::LineRemoved {
                    line: ObjId::new(20),
                }),
            })
            .expect("the line removal applies");
        {
            let screen = shell.game(doc).expect("the page exists");
            assert_eq!(
                screen.data.view.selection,
                vec![Selection::Element(element)]
            );
            assert_eq!(screen.data.view.hover, Some(Hit::ElementPort(port)));
            assert!(screen.data.view.draft.is_some());
        }

        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc,
                update: DocumentDelta::World(WorldUpdate::ElementRemoved {
                    element: ObjId::new(10),
                }),
            })
            .expect("the element removal applies");
        let screen = shell.game(doc).expect("the page exists");
        assert!(screen.data.view.selection.is_empty());
        assert!(screen.data.view.hover.is_none());
        assert!(screen.data.view.draft.is_none());
    }

    #[test]
    fn merge_panel_text_distinguishes_active_and_nonfoldable_closures() {
        assert_eq!(merge_state_label(None), "合并状态不可用");
        for (active, foldable, text) in [
            (false, true, "未合并"),
            (true, true, "已合并"),
            (true, false, "已设置合并，当前不可折叠"),
            (false, false, "未合并，当前不可折叠"),
        ] {
            let closure = LineClosure {
                active,
                foldable,
                lines: Vec::new(),
            };
            assert_eq!(merge_state_label(Some(&closure)), text);
        }
    }

    #[test]
    fn the_welcome_page_reports_no_document() {
        let page = GamePage::Welcome(super::welcome_page(&Default::default()));

        assert_eq!(page.doc(), None);
        assert_eq!(page.tab_title(), WELCOME_TITLE);
    }

    #[test]
    fn a_close_click_queues_a_close_command() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, empty_behavior_pack()))
            .expect("first");
        layout(&mut shell, 400.0, 300.0);

        let metrics = TestMetrics;
        let welcome = metrics.measure(WELCOME_TITLE, FONT).w + 24.0;
        let game = metrics.measure("doc", FONT).w + 44.0;
        click(&mut shell, welcome + 4.0 + game - 10.0, 13.0);

        let mut session = ready_session();
        shell.drain_close_request(&mut session);
        shell.send_commands(&mut session);

        assert_eq!(shell.app.tabs.tabs().len(), 2, "the tab waits for main");
        assert_eq!(shell.state.pending.len(), 1);
        assert_eq!(shell.state.pending[0].1, PendingKind::Close);
        assert!(!session.take_outbox().is_empty(), "a close was sent");
    }

    #[test]
    fn a_welcome_click_opens_the_new_document_form_and_lists_presets() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(ServerToClient::ContentCatalog { packs: catalog() })
            .expect("catalog applies");
        layout(&mut shell, 400.0, 300.0);
        click(&mut shell, 200.0, 100.0);

        let request = shell.state.dialog.take().expect("a dialog was queued");
        shell.apply_dialog(request);

        assert!(matches!(shell.app.modal, super::DialogState::New(_)));
        assert_eq!(shell.state.selected_pack.as_deref(), Some("base"));
        assert_eq!(shell.state.default_preset.as_deref(), Some("flat"));
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::ListPresets);
        assert!(matches!(
            &shell.state.commands[0].1,
            Request::ListPresets { pack } if pack.as_ref() == "base"
        ));
    }

    #[test]
    fn a_preset_list_selects_the_default_and_a_stale_one_is_dropped() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(ServerToClient::ContentCatalog { packs: catalog() })
            .expect("catalog applies");
        let request = super::DialogRequest::NewDocument;
        shell.apply_dialog(request);
        let resources = Resources::new(empty_pack());
        shell.sync_dialog(&resources);

        // A reply for another pack must not replace the form's preset list.
        shell
            .on_server_message(ServerToClient::PresetList {
                request: RequestId::new(0),
                pack: "other".into(),
                presets: presets(),
                error: None,
            })
            .expect("a stale reply is ignored");
        assert!(shell.state.presets.is_empty());

        shell
            .on_server_message(ServerToClient::PresetList {
                request: RequestId::new(1),
                pack: "base".into(),
                presets: presets(),
                error: None,
            })
            .expect("the selected pack's presets apply");
        assert_eq!(shell.state.presets.len(), 2);
        assert_eq!(shell.state.selected_preset, Some(0), "the default preset");

        shell.sync_dialog(&resources);
        let super::DialogState::New(center) = &shell.app.modal else {
            panic!("the form stayed open");
        };
        assert!(center.child.child.confirm.enabled);
        assert_eq!(center.child.child.presets.children.len(), 2);
        assert!(center.child.child.presets.children[0]
            .label
            .starts_with('●'));
    }

    #[test]
    fn a_preset_error_opens_a_message_dialog() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell.state.selected_pack = Some("base".into());
        shell
            .on_server_message(ServerToClient::PresetList {
                request: RequestId::new(0),
                pack: "base".into(),
                presets: Vec::new(),
                error: Some("missing".into()),
            })
            .expect("the error is reported");

        let request = shell.state.dialog.take().expect("a message is queued");
        shell.apply_dialog(request);
        assert!(matches!(shell.app.modal, super::DialogState::Message(_)));
    }

    #[test]
    fn confirming_the_form_queues_the_new_document() {
        let mut shell = Shell::new();
        let mut form = NewDocumentForm::new();
        shell.state.selected_pack = Some("base".into());
        shell.state.presets = presets();
        shell.state.selected_preset = Some(1);
        let event = ClickEvent {
            position: Vec2::ZERO,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        with_shell_ctx(&mut shell.state, |ctx| {
            NewDocumentForm::on_confirm(&mut form, ctx, &event);
        });

        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::NewDocument);
        match &shell.state.commands[0].1 {
            Request::Command(WorkspaceCommand::NewDocument { name, pack, preset }) => {
                assert!(name.is_none());
                assert_eq!(pack.as_ref(), "base");
                assert_eq!(preset.as_deref(), Some("hills"));
            }
            other => panic!("expected a new-document command, got {other:?}"),
        }
        assert_eq!(shell.state.dialog, Some(super::DialogRequest::Close));
    }

    #[test]
    fn a_rejected_command_clears_pending_and_opens_a_message() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .state
            .pending
            .push((RequestId::new(4), PendingKind::Edit));

        shell
            .on_server_message(ServerToClient::CommandResult {
                request: RequestId::new(4),
                result: CommandResult::Rejected {
                    doc: Some(DocId::new(1)),
                    code: 1,
                    message: "rejected".into(),
                },
            })
            .expect("the rejection applies");

        assert!(shell.state.pending.is_empty());
        let request = shell.state.dialog.take().expect("a message is queued");
        shell.apply_dialog(request);
        let super::DialogState::Message(center) = &shell.app.modal else {
            panic!("a message dialog is open");
        };
        assert_eq!(center.child.child.body.text, "rejected");
    }

    #[test]
    fn clicking_a_wire_starts_wire_placement_and_clears_the_draft() {
        let mut data = GameScreenData::new(
            DocId::new(1),
            World::new(behavior_pack()),
            Str::Static("doc"),
            None,
            false,
        );
        data.view.draft = Some(Draft::Pan { last: Vec2::ZERO });
        let wire = data.wires[0];
        let mut screen = GameScreen::new(data, &Theme::default());
        let mut state = shell_state();
        let event = ClickEvent {
            position: Vec2::ZERO,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        {
            let GameScreen { data, middle, .. } = &mut screen;
            with_game_ctx(&mut state, data, |ctx| {
                super::BuildPanel::on_wire(&mut middle.left.child, ctx, 0, &event);
            });
        }

        assert_eq!(screen.data.view.tool, Tool::PlaceWire { wire });
        assert!(screen.data.view.draft.is_none());
    }

    #[test]
    fn clicking_the_palette_starts_element_placement() {
        let data = GameScreenData::new(
            DocId::new(1),
            World::new(behavior_pack()),
            Str::Static("doc"),
            None,
            false,
        );
        let proto = data.palette[1];
        let mut screen = GameScreen::new(data, &Theme::default());
        let mut state = shell_state();
        let event = ClickEvent {
            position: Vec2::ZERO,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        {
            let GameScreen { data, middle, .. } = &mut screen;
            with_game_ctx(&mut state, data, |ctx| {
                super::BuildPanel::on_palette(&mut middle.left.child, ctx, 1, &event);
            });
        }
        assert_eq!(screen.data.view.tool, Tool::PlaceElement(proto));
    }

    #[test]
    fn placing_an_element_becomes_a_document_request() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("first");
        let proto = shell.game(DocId::new(1)).expect("the page").data.palette[0];

        apply_view_action(
            &mut shell,
            DocId::new(1),
            ViewAction::PlaceElement {
                proto,
                transform: Transform::at(Vec3::new(3.0, 4.0, 0.0)),
                schematic: SchematicPlacement {
                    pos: Vec2::new(3.0, 4.0),
                    yaw: 0.0,
                },
            },
        );

        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::Edit);
        match &shell.state.commands[0].1 {
            Request::Command(WorkspaceCommand::DocumentRequest { doc, request }) => {
                assert_eq!(*doc, DocId::new(1));
                match request.as_slice() {
                    [WorldUpdateRequest::NewElement {
                        proto: request_proto,
                        transform,
                        schematic,
                        name,
                        params,
                    }] => {
                        assert_eq!(*request_proto, proto);
                        assert_eq!(*transform, Transform::at(Vec3::new(3.0, 4.0, 0.0)));
                        assert_eq!(schematic.pos, Vec2::new(3.0, 4.0));
                        assert!(name.is_none());
                        assert!(params.is_empty());
                    }
                    other => panic!("expected one NewElement, got {other:?}"),
                }
            }
            other => panic!("expected a document request, got {other:?}"),
        }
    }

    #[test]
    fn wiring_two_ports_becomes_a_new_line_request() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("first");
        let doc = DocId::new(1);
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.ids.elements.bind(Id::new(0), ObjId::new(4));
            screen.data.ids.elements.bind(Id::new(1), ObjId::new(5));
        }
        let wire = shell.game(doc).expect("the page").data.wires[0];
        let from = ccineud_common::world::ElementPortRef {
            element: Id::new(0),
            port: ElementPort::new(0),
        };
        let to = ccineud_common::world::ElementPortRef {
            element: Id::new(1),
            port: ElementPort::new(1),
        };
        apply_view_action(&mut shell, doc, ViewAction::PlaceWire { wire, from, to });

        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::Edit);
        match &shell.state.commands[0].1 {
            Request::Command(WorkspaceCommand::DocumentRequest { request, .. }) => {
                match request.as_slice() {
                    [WorldUpdateRequest::NewLine {
                        proto,
                        from_element,
                        from_port,
                        to_element,
                        to_port,
                        waypoints,
                        ..
                    }] => {
                        assert_eq!(*proto, wire);
                        assert_eq!(*from_element, ObjId::new(4));
                        assert_eq!(*from_port, 0);
                        assert_eq!(*to_element, ObjId::new(5));
                        assert_eq!(*to_port, 1);
                        assert!(waypoints.is_empty());
                    }
                    other => panic!("expected one NewLine, got {other:?}"),
                }
            }
            other => panic!("expected a document request, got {other:?}"),
        }
    }

    #[test]
    fn moving_an_element_becomes_a_schematic_update_with_the_wire_identity() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("first");
        let doc = DocId::new(1);
        let local = Id::new(0);
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.ids.elements.bind(local, ObjId::new(7));
        }
        apply_view_action(
            &mut shell,
            doc,
            ViewAction::MoveElement {
                element: local,
                schematic: SchematicPlacement {
                    pos: Vec2::new(3.0, 4.0),
                    yaw: 0.5,
                },
            },
        );

        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::Edit);
        match &shell.state.commands[0].1 {
            Request::Command(WorkspaceCommand::DocumentRequest { request, .. }) => {
                match request.as_slice() {
                    [WorldUpdateRequest::SetElementSchematic { element, placement }] => {
                        assert_eq!(*element, ObjId::new(7));
                        assert_eq!(placement.pos, Vec2::new(3.0, 4.0));
                        assert_eq!(placement.yaw, 0.5);
                    }
                    other => panic!("expected one SetElementSchematic, got {other:?}"),
                }
            }
            other => panic!("expected a document request, got {other:?}"),
        }

        apply_view_action(
            &mut shell,
            doc,
            ViewAction::MoveElement {
                element: Id::new(99),
                schematic: SchematicPlacement::IDENTITY,
            },
        );
        assert_eq!(
            shell.state.commands.len(),
            1,
            "an element without a wire identity is dropped"
        );
    }

    #[test]
    fn view_clicks_are_routed_to_the_active_document() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("first");
        layout(&mut shell, 400.0, 300.0);
        let resources = Resources::new(empty_pack());
        let (doc, pane) = {
            let screen = shell.game_mut(DocId::new(1)).expect("the page");
            proto_setup(screen);
            (screen.data.doc, screen.middle.view.rect)
        };
        let events = [
            ClientEvent::Input(InputEvent::PointerButton {
                pos: pane.center(),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }),
            ClientEvent::Input(InputEvent::PointerButton {
                pos: pane.center(),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }),
        ];
        for event in &events {
            let ClientEvent::Input(input) = event else {
                continue;
            };
            shell.input.update(input);
            let mut ctx = ShellCtx::new(&mut shell.state, &resources, &shell.input);
            super::Shell::route(&mut shell.app, &mut ctx, input);
        }

        assert!(!shell.state.commands.is_empty());
        assert_eq!(doc, DocId::new(1));
        assert!(shell
            .state
            .commands
            .iter()
            .any(|(kind, request)| *kind == PendingKind::Edit
                && matches!(
                    request,
                    Request::Command(WorkspaceCommand::DocumentRequest { request, .. })
                        if matches!(request.as_slice(), [WorldUpdateRequest::NewElement { .. }])
                )));
    }

    fn proto_setup(screen: &mut GameScreen) {
        screen.data.view.tool = Tool::PlaceElement(screen.data.palette[0]);
    }

    #[test]
    fn merge_buttons_request_anchor_changes_for_the_selected_line_closure() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        let (bus, line_proto) = {
            let pack = shell
                .game(doc)
                .expect("the page")
                .data
                .world
                .behavior_pack();
            (
                pack.element_def.find("element.bus").unwrap(),
                pack.line_def.find("line.overhead").unwrap(),
            )
        };
        for (element, x, id) in [(bus, -5.0, 10u64), (bus, 5.0, 11u64)] {
            shell
                .on_server_message(ServerToClient::DocumentUpdate {
                    doc,
                    update: DocumentDelta::World(WorldUpdate::NewElement {
                        proto: element,
                        transform: Transform::at(Vec3::ZERO),
                        schematic: SchematicPlacement {
                            pos: Vec2::new(x, 0.0),
                            yaw: 0.0,
                        },
                        element: ObjId::new(id),
                    }),
                })
                .expect("the element applies");
        }
        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc,
                update: DocumentDelta::World(WorldUpdate::NewLine {
                    proto: line_proto,
                    from_element: ObjId::new(10),
                    from_port: 1,
                    to_element: ObjId::new(11),
                    to_port: 0,
                    waypoints: Vec::new(),
                    params: Vec::new(),
                    name: Str::Static("line"),
                    line: ObjId::new(20),
                }),
            })
            .expect("the line applies");
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.view.kind = ViewKind::Schematic;
        }
        let resources = merge_resources();
        let line_handle = shell
            .game(doc)
            .expect("the page")
            .data
            .ids
            .resolve_line(ObjId::new(20))
            .expect("the line has a local handle");
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.view.selection = vec![Selection::Line(line_handle)];
        }
        let mut host = RecordingHost::default();
        let mut session = ready_session();
        let viewport = Viewport {
            width: 800.0,
            height: 600.0,
            scale: 1.0,
        };
        shell.frame(&mut host, viewport, &[], &resources, &mut session);
        let (screen, _) = game_and_state_mut(&mut shell, doc);
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("the panel exists")
            .child;
        let ObjectPanelControls::Line(controls) = &panel.controls else {
            panic!("a selected line shows the line controls");
        };
        assert!(
            controls.merge.enabled,
            "the inactive foldable closure can merge"
        );
        assert!(!controls.unmerge.enabled, "there is no anchor to clear yet");
        assert_eq!(controls.state.text, "未合并");
        let merge_button = controls.merge.rect.center();
        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: merge_button,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        );
        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: merge_button,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        );
        assert!(shell_state_has_line_anchor_request(
            &shell,
            doc,
            ObjId::new(20),
            true
        ));

        shell.state.commands.clear();
        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc,
                update: DocumentDelta::World(WorldUpdate::LineMergeAnchor {
                    line: ObjId::new(20),
                    anchored: true,
                }),
            })
            .expect("the anchor applies");
        shell.frame(&mut host, viewport, &[], &resources, &mut session);
        let (screen, state) = game_and_state_mut(&mut shell, doc);
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("the panel exists")
            .child;
        let ObjectPanelControls::Line(controls) = &panel.controls else {
            panic!("the line controls remain selected");
        };
        assert!(
            !controls.merge.enabled,
            "an active closure cannot merge again"
        );
        assert!(
            controls.unmerge.enabled,
            "an active closure can be unmerged"
        );
        assert_eq!(controls.state.text, "已合并");
        {
            let GameScreen { data, middle, .. } = screen;
            let panel = &mut middle.right.as_mut().expect("the panel exists").child;
            let ObjectPanelControls::Line(controls) = &mut panel.controls else {
                panic!("the line controls remain selected");
            };
            with_game_ctx(state, data, |ctx| {
                LineControls::on_unmerge_lines(controls, ctx, &click_event());
            });
        }
        assert!(shell_state_has_line_anchor_request(
            &shell,
            doc,
            ObjId::new(20),
            false
        ));

        let (screen, _) = game_and_state_mut(&mut shell, doc);
        screen.sync(&resources, true, false, false);
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("the panel exists")
            .child;
        let ObjectPanelControls::Line(controls) = &panel.controls else {
            panic!("the line controls remain selected");
        };
        assert!(!controls.merge.enabled);
        assert!(!controls.unmerge.enabled);
        assert!(!controls.delete.enabled);
        screen.sync(&resources, false, false, true);
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("the panel exists")
            .child;
        let ObjectPanelControls::Line(controls) = &panel.controls else {
            panic!("the line controls remain selected");
        };
        assert!(!controls.merge.enabled);
        assert!(!controls.unmerge.enabled);
        assert!(!controls.delete.enabled);
    }

    fn shell_state_has_line_anchor_request(
        shell: &Shell,
        doc: DocId,
        line: ObjId<Line>,
        anchored: bool,
    ) -> bool {
        shell.state.commands.iter().any(|(kind, request)| {
            *kind == PendingKind::Edit
                && matches!(
                    request,
                    Request::Command(WorkspaceCommand::DocumentRequest {
                        doc: requested,
                        request,
                    }) if *requested == doc
                        && matches!(
                            request.as_slice(),
                            [WorldUpdateRequest::SetLineMergeAnchors { changes }]
                                if changes == &vec![(line, anchored)]
                        )
                )
        })
    }

    #[test]
    fn only_the_active_schematic_view_refreshes_derived_routes() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        let (bus, load, line_proto) = {
            let pack = shell
                .game(doc)
                .expect("the page")
                .data
                .world
                .behavior_pack();
            (
                pack.element_def.find("element.bus").unwrap(),
                pack.element_def.find("element.load").unwrap(),
                pack.line_def.find("line.overhead").unwrap(),
            )
        };
        for (proto, x, id) in [(bus, -5.0, 10u64), (load, 5.0, 11u64)] {
            shell
                .on_server_message(ServerToClient::DocumentUpdate {
                    doc,
                    update: DocumentDelta::World(WorldUpdate::NewElement {
                        proto,
                        transform: Transform::at(Vec3::ZERO),
                        schematic: SchematicPlacement {
                            pos: Vec2::new(x, 0.0),
                            yaw: 0.0,
                        },
                        element: ObjId::new(id),
                    }),
                })
                .expect("the element applies");
        }
        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc,
                update: DocumentDelta::World(WorldUpdate::NewLine {
                    proto: line_proto,
                    from_element: ObjId::new(10),
                    from_port: 1,
                    to_element: ObjId::new(11),
                    to_port: 0,
                    waypoints: Vec::new(),
                    params: Vec::new(),
                    name: Str::Static("first"),
                    line: ObjId::new(20),
                }),
            })
            .expect("the first line applies");
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.view.kind = ViewKind::Schematic;
        }
        let resources = Resources::new(empty_pack());
        let mut host = RecordingHost::default();
        let mut session = ready_session();
        let viewport = Viewport {
            width: 800.0,
            height: 600.0,
            scale: 1.0,
        };
        shell.frame(&mut host, viewport, &[], &resources, &mut session);
        assert!(
            shell
                .game(doc)
                .unwrap()
                .data
                .routes
                .line_route(Id::new(0), &shell.game(doc).unwrap().data.merge)
                .is_some(),
            "the active schematic view refreshes its layout in the frame"
        );

        // A new line arrives while the map is shown: the background document
        // keeps the invalidation and is not refreshed by the map frame.
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.view.kind = ViewKind::Map;
        }
        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc,
                update: DocumentDelta::World(WorldUpdate::NewLine {
                    proto: line_proto,
                    from_element: ObjId::new(10),
                    from_port: 0,
                    to_element: ObjId::new(11),
                    to_port: 1,
                    waypoints: Vec::new(),
                    params: Vec::new(),
                    name: Str::Static("second"),
                    line: ObjId::new(21),
                }),
            })
            .expect("the second line applies");
        shell.frame(&mut host, viewport, &[], &resources, &mut session);
        assert!(
            shell
                .game(doc)
                .unwrap()
                .data
                .routes
                .line_route(Id::new(1), &shell.game(doc).unwrap().data.merge)
                .is_none(),
            "a map frame leaves the inactive schematic layout dirty"
        );
        if let Some(screen) = shell.game_mut(doc) {
            screen.data.view.kind = ViewKind::Schematic;
        }
        shell.frame(&mut host, viewport, &[], &resources, &mut session);
        assert!(
            shell
                .game(doc)
                .unwrap()
                .data
                .routes
                .line_route(Id::new(1), &shell.game(doc).unwrap().data.merge)
                .is_some(),
            "switching back to the schematic catches the dirty entry up"
        );
    }

    #[test]
    fn the_first_fit_runs_once_per_view() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("first");
        let proto = shell.game(DocId::new(1)).expect("the page").data.palette[0];
        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc: DocId::new(1),
                update: DocumentDelta::World(WorldUpdate::NewElement {
                    proto,
                    transform: Transform::at(Vec3::new(20.0, 30.0, 0.0)),
                    schematic: SchematicPlacement {
                        pos: Vec2::new(5.0, 6.0),
                        yaw: 0.0,
                    },
                    element: ObjId::new(0),
                }),
            })
            .expect("the element applies");
        layout(&mut shell, 400.0, 300.0);

        shell.fit_active_view();
        let screen = shell.game(DocId::new(1)).expect("the page");
        assert!(screen.data.view.map_camera.center.x > 19.0);
        assert!(screen.data.view.map_camera.center.y > 29.0);
        assert!(
            screen.data.view.map_camera.zoom > 1.0,
            "the element bounds fit"
        );

        // A second call must not move the camera again.
        let camera = shell
            .game(DocId::new(1))
            .expect("the page")
            .data
            .view
            .map_camera;
        shell.fit_active_view();
        assert_eq!(
            shell
                .game(DocId::new(1))
                .expect("the page")
                .data
                .view
                .map_camera,
            camera
        );

        // The single-line view fits its own camera once it is shown.
        if let Some(screen) = shell.game_mut(DocId::new(1)) {
            screen.data.view.kind = ViewKind::Schematic;
        }
        shell.fit_active_view();
        let view = &shell.game(DocId::new(1)).expect("the page").data.view;
        assert!(view.schematic_camera.center.x > 4.0);
        assert!(view.schematic_camera.center.y > 5.0);
    }

    #[test]
    fn a_zero_sized_frame_is_safe() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        let mut host = RecordingHost::default();
        let mut session = ready_session();
        let resources = Resources::new(empty_pack());
        shell.frame(
            &mut host,
            crate::gfx::Viewport {
                width: 0.0,
                height: 0.0,
                scale: 1.0,
            },
            &[],
            &resources,
            &mut session,
        );
        assert_eq!(host.clears, 0);
    }

    #[test]
    fn each_tab_renders_its_own_page_view() {
        let mut first = TabHost::new();
        first.push(Tab::new("a", true, game_page(1, 1.0)));
        let mut second = TabHost::new();
        second.push(Tab::new("b", true, game_page(2, 2.0)));

        let metrics = TestMetrics;
        let window = Rect {
            min: Vec2::ZERO,
            max: Vec2::new(400.0, 300.0),
        };
        let mut cx = LayoutCtx {
            text: &metrics,
            scale: 1.0,
            font_size: FONT,
            now_millis: 0,
        };
        first.layout(window, &mut cx);
        second.layout(window, &mut cx);

        let mut renderer = FakeRenderer::default();
        let theme = Theme::default();
        first.render(&theme, &mut renderer, &());
        second.render(&theme, &mut renderer, &());

        assert_eq!(
            renderer.views,
            vec![1.0, 2.0],
            "each pane draws its own page's view"
        );
        assert!(renderer.controls > 0, "both pages render their controls");
    }

    fn game_page(doc: u64, sim_time: f64) -> GamePage {
        let mut world = World::new(empty_behavior_pack());
        world.data.sim.time = sim_time;
        GamePage::Game(GameScreen::new(
            GameScreenData::new(DocId::new(doc), world, Str::Static("doc"), None, false),
            &Theme::default(),
        ))
    }

    /// A renderer that records which page's view it was asked to draw.
    #[derive(Default)]
    struct FakeRenderer {
        views: Vec<f64>,
        controls: usize,
    }

    impl TextMetrics for FakeRenderer {
        fn measure(&self, text: &str, size: f32) -> Size {
            TestMetrics.measure(text, size)
        }
    }

    impl Painter for FakeRenderer {
        fn rect(&mut self, _rect: Rect, _color: Rgba) {
            self.controls += 1;
        }

        fn line(&mut self, _from: Vec2<f32>, _to: Vec2<f32>, _width: f32, _color: Rgba) {
            self.controls += 1;
        }

        fn text(&mut self, _pos: Vec2<f32>, _text: &str, _size: f32, _color: Rgba) {
            self.controls += 1;
        }
    }

    impl RenderApi for FakeRenderer {
        fn clear(&mut self, _color: Rgba) {}

        fn set_transform(&mut self, _transform: &Mat4) {}

        fn set_depth_test(&mut self, _enabled: bool) {}

        fn set_depth_write(&mut self, _enabled: bool) {}

        fn set_scissor(&mut self, _rect: Option<Rect>) {}

        fn draw(&mut self, _primitive: Primitive, _vertices: &[Vertex]) {}

        fn draw_text(&mut self, _text: &TextRun<'_>) {}
    }

    impl ViewRenderer for FakeRenderer {
        fn draw_view(&mut self, _rect: Rect, _view: &ViewState, document: ViewDocument<'_>) {
            self.views.push(document.world.data.sim.time);
        }
    }

    #[derive(Default)]
    struct RecordingHost {
        clears: usize,
        sent: Vec<usize>,
        cursor: CursorIcon,
    }

    impl TextMetrics for RecordingHost {
        fn measure(&self, text: &str, size: f32) -> Size {
            TestMetrics.measure(text, size)
        }
    }

    impl RenderApi for RecordingHost {
        fn clear(&mut self, _color: Rgba) {
            self.clears += 1;
        }

        fn set_transform(&mut self, _transform: &Mat4) {}

        fn set_depth_test(&mut self, _enabled: bool) {}

        fn set_depth_write(&mut self, _enabled: bool) {}

        fn set_scissor(&mut self, _rect: Option<Rect>) {}

        fn draw(&mut self, _primitive: Primitive, _vertices: &[Vertex]) {}

        fn draw_text(&mut self, _text: &TextRun<'_>) {}
    }

    impl ClientHost for RecordingHost {
        fn begin_frame(&mut self, _viewport: crate::gfx::Viewport) {}

        fn end_frame(&mut self) {}

        fn send(&mut self, frame: &[u8]) {
            self.sent.push(frame.len());
        }

        fn set_cursor(&mut self, cursor: CursorIcon) {
            self.cursor = cursor;
        }
    }

    #[test]
    fn only_an_applied_new_document_queues_an_autosave() {
        let mut shell = Shell::new();
        shell.on_connected();
        let doc = DocId::new(5);
        shell
            .state
            .pending
            .push((RequestId::new(0), PendingKind::NewDocument));
        shell
            .on_server_message(ServerToClient::CommandResult {
                request: RequestId::new(0),
                result: CommandResult::Applied {
                    doc: Some(doc),
                    created: Vec::new(),
                },
            })
            .expect("the applied command is handled");
        assert_eq!(shell.state.save_queue, vec![doc]);

        shell
            .state
            .pending
            .push((RequestId::new(1), PendingKind::Edit));
        shell
            .on_server_message(ServerToClient::CommandResult {
                request: RequestId::new(1),
                result: CommandResult::Applied {
                    doc: Some(doc),
                    created: Vec::new(),
                },
            })
            .expect("the applied command is handled");
        assert_eq!(
            shell.state.save_queue,
            vec![doc],
            "an applied edit queues no save"
        );

        shell
            .state
            .pending
            .push((RequestId::new(2), PendingKind::NewDocument));
        shell
            .on_server_message(ServerToClient::CommandResult {
                request: RequestId::new(2),
                result: CommandResult::Applied {
                    doc: None,
                    created: Vec::new(),
                },
            })
            .expect("the applied command is handled");
        assert_eq!(
            shell.state.save_queue,
            vec![doc],
            "a reply without a document queues nothing"
        );
    }

    #[test]
    fn the_frame_queues_a_pathless_save_for_a_queued_document() {
        let mut shell = Shell::new();
        shell.on_connected();
        let doc = DocId::new(5);
        shell.state.save_queue.push(doc);
        let mut session = ready_session();
        let resources = Resources::new(empty_pack());
        let mut host = RecordingHost::default();

        shell.frame(
            &mut host,
            crate::gfx::Viewport {
                width: 0.0,
                height: 0.0,
                scale: 1.0,
            },
            &[],
            &resources,
            &mut session,
        );

        assert!(shell.state.save_queue.is_empty());
        assert_eq!(shell.state.pending.len(), 1);
        assert_eq!(shell.state.pending[0].1, PendingKind::Save(doc));
        assert!(!session.take_outbox().is_empty(), "the save was sent");
    }

    #[test]
    fn the_save_button_sends_a_pathless_save_and_ignores_duplicates() {
        let mut shell = Shell::new();
        shell.on_connected();
        let doc = DocId::new(2);
        shell
            .on_server_message(new_document(2, behavior_pack()))
            .expect("the document opens");
        let resources = Resources::new(empty_pack());
        shell.sync_pages(&resources);
        assert!(shell.game(doc).expect("the page").toolbar.save.enabled);

        click_toolbar_save(&mut shell, doc);
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::Save(doc));
        match &shell.state.commands[0].1 {
            Request::Save { doc: target, path } => {
                assert_eq!(*target, doc);
                assert!(path.is_none());
            }
            other => panic!("expected a save, got {other:?}"),
        }

        let mut session = ready_session();
        shell.send_commands(&mut session);
        shell.sync_pages(&resources);
        assert!(
            !shell.game(doc).expect("the page").toolbar.save.enabled,
            "an in-flight save disables the button"
        );
        click_toolbar_save(&mut shell, doc);
        assert!(
            shell.state.commands.is_empty(),
            "a duplicate save is not queued"
        );
    }

    #[test]
    fn a_failed_first_save_keeps_the_document_and_allows_a_manual_retry() {
        let mut shell = Shell::new();
        shell.on_connected();
        let doc = DocId::new(4);
        shell
            .on_server_message(new_document(4, behavior_pack()))
            .expect("the document opens");
        shell
            .state
            .pending
            .push((RequestId::new(0), PendingKind::Save(doc)));
        let resources = Resources::new(empty_pack());
        shell.sync_pages(&resources);
        assert!(!shell.game(doc).expect("the page").toolbar.save.enabled);

        click_toolbar_save(&mut shell, doc);
        assert!(
            shell.state.commands.is_empty(),
            "the click waits for the in-flight save"
        );

        shell
            .on_server_message(ServerToClient::Saved {
                request: RequestId::new(0),
                doc,
                outcome: SaveOutcome {
                    ok: false,
                    code: 1,
                    path: None,
                    message: Some("disk full".into()),
                },
            })
            .expect("the failed save is reported");
        assert!(shell.state.pending.is_empty());
        assert_eq!(
            shell.state.dialog,
            Some(super::DialogRequest::Message("disk full".to_owned()))
        );
        assert!(
            shell.state.save_queue.is_empty(),
            "a failed save is not retried automatically"
        );
        shell.sync_pages(&resources);
        let screen = shell.game(doc).expect("the document stays open");
        assert!(screen.toolbar.save.enabled);
        assert!(screen.toolbar.view.enabled);

        click_toolbar_save(&mut shell, doc);
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::Save(doc));
        match &shell.state.commands[0].1 {
            Request::Save { doc: target, path } => {
                assert_eq!(*target, doc);
                assert!(path.is_none());
            }
            other => panic!("expected a retried save, got {other:?}"),
        }
    }

    #[test]
    fn the_save_list_merges_refreshes_while_a_request_is_in_flight() {
        let mut shell = Shell::new();
        shell.on_connected();
        shell
            .on_server_message(ServerToClient::Welcome)
            .expect("the handshake applies");
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::ListSaves);
        assert!(matches!(shell.state.commands[0].1, Request::ListSaves));

        shell
            .on_server_message(ServerToClient::Saved {
                request: RequestId::new(99),
                doc: DocId::new(1),
                outcome: SaveOutcome {
                    ok: true,
                    code: 0,
                    path: None,
                    message: None,
                },
            })
            .expect("a successful save while welcome is visible applies");
        assert_eq!(
            shell.state.commands.len(),
            1,
            "the queued list request is kept"
        );
        assert!(shell.state.saves_refresh);

        let mut session = ready_session();
        shell.send_commands(&mut session);
        assert_eq!(shell.state.commands.len(), 0);
        let list_id = shell
            .state
            .pending
            .iter()
            .find_map(|(id, kind)| (*kind == PendingKind::ListSaves).then_some(*id))
            .expect("the list request is pending");

        shell
            .on_server_message(ServerToClient::Saved {
                request: RequestId::new(98),
                doc: DocId::new(1),
                outcome: SaveOutcome {
                    ok: true,
                    code: 0,
                    path: None,
                    message: None,
                },
            })
            .expect("another successful save applies");
        assert!(shell.state.commands.is_empty());
        assert!(shell.state.saves_refresh);

        shell
            .on_server_message(ServerToClient::SaveList {
                request: list_id,
                paths: vec!["saves/a.ce".to_owned()],
                error: None,
            })
            .expect("the list applies");
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::ListSaves);
        assert!(!shell.state.saves_refresh);
        assert_eq!(welcome_saves(&shell).paths.len(), 1);

        shell.send_commands(&mut session);
        let refresh_id = shell
            .state
            .pending
            .iter()
            .find_map(|(id, kind)| (*kind == PendingKind::ListSaves).then_some(*id))
            .expect("the merged refresh is pending");
        shell
            .on_server_message(ServerToClient::SaveList {
                request: refresh_id,
                paths: vec!["saves/a.ce".to_owned()],
                error: None,
            })
            .expect("the refreshed list applies");
        assert!(
            shell.state.commands.is_empty(),
            "no third request is queued"
        );
    }

    #[test]
    fn the_saves_list_keeps_exact_paths_and_opens_by_clicked_index() {
        let mut shell = Shell::new();
        shell.on_connected();
        shell
            .on_server_message(ServerToClient::Welcome)
            .expect("the handshake applies");
        let mut session = ready_session();
        shell.send_commands(&mut session);
        let list_id = shell.state.pending[0].0;
        assert_eq!(shell.state.pending[0].1, PendingKind::ListSaves);
        shell
            .on_server_message(ServerToClient::SaveList {
                request: list_id,
                paths: vec!["saves/alpha.ce".to_owned(), "saves/beta-2.ce".to_owned()],
                error: None,
            })
            .expect("the list applies");
        {
            let saves = welcome_saves(&shell);
            assert_eq!(saves.paths.len(), 2);
            assert_eq!(saves.paths[0].as_ref(), "saves/alpha.ce");
            assert_eq!(saves.paths[1].as_ref(), "saves/beta-2.ce");
            assert_eq!(saves.btns.children.len(), 2);
            assert_eq!(saves.btns.children[0].label, "alpha");
            assert_eq!(saves.btns.children[1].label, "beta-2");
            assert_eq!(saves.empty.text, "");
        }

        let click = click_event();
        {
            let Shell { app, state, .. } = &mut shell;
            let saves = match &mut app.tabs.tabs_mut()[0].content {
                GamePage::Welcome(page) => &mut page.child.child.saves,
                _ => panic!("the first tab is the welcome page"),
            };
            with_shell_ctx(state, |ctx| {
                SavesList::on_save_btn_clicked(saves, ctx, 1, &click);
            });
        }
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::Open);
        match &shell.state.commands[0].1 {
            Request::OpenDocument { path } => assert_eq!(path.as_ref(), "saves/beta-2.ce"),
            other => panic!("expected an open request, got {other:?}"),
        }
        assert!(shell.state.dialog.is_none());

        shell.send_commands(&mut session);
        let open_id = shell.state.pending[0].0;
        assert_eq!(shell.state.pending[0].1, PendingKind::Open);
        let resources = Resources::new(empty_pack());
        shell.sync_pages(&resources);
        assert!(welcome_saves(&shell)
            .btns
            .children
            .iter()
            .all(|entry| !entry.enabled));

        {
            let Shell { app, state, .. } = &mut shell;
            let saves = match &mut app.tabs.tabs_mut()[0].content {
                GamePage::Welcome(page) => &mut page.child.child.saves,
                _ => panic!("the first tab is the welcome page"),
            };
            with_shell_ctx(state, |ctx| {
                SavesList::on_save_btn_clicked(saves, ctx, 0, &click);
            });
        }
        assert!(
            shell.state.commands.is_empty(),
            "the second click waits for the open reply"
        );
        shell
            .on_server_message(ServerToClient::CommandResult {
                request: open_id,
                result: CommandResult::Applied {
                    doc: Some(DocId::new(9)),
                    created: Vec::new(),
                },
            })
            .expect("the open reply applies");
        assert!(shell.state.pending.is_empty());
        assert!(
            shell.state.save_queue.is_empty(),
            "an opened document is not auto-saved"
        );
    }

    #[test]
    fn an_empty_list_shows_a_hint_and_a_save_success_refreshes_it() {
        let mut shell = Shell::new();
        shell.on_connected();
        shell
            .state
            .pending
            .push((RequestId::new(0), PendingKind::ListSaves));
        shell
            .on_server_message(ServerToClient::SaveList {
                request: RequestId::new(0),
                paths: Vec::new(),
                error: None,
            })
            .expect("the empty list applies");
        {
            let saves = welcome_saves(&shell);
            assert!(saves.paths.is_empty());
            assert!(saves.btns.children.is_empty());
            assert_eq!(saves.empty.text, "暂无存档");
        }

        shell
            .on_server_message(ServerToClient::Saved {
                request: RequestId::new(9),
                doc: DocId::new(1),
                outcome: SaveOutcome {
                    ok: true,
                    code: 0,
                    path: Some("saves/a.ce".into()),
                    message: None,
                },
            })
            .expect("the successful save while welcome is visible applies");
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::ListSaves);
        let mut session = ready_session();
        shell.send_commands(&mut session);
        let list_id = shell.state.pending[0].0;
        shell
            .on_server_message(ServerToClient::SaveList {
                request: list_id,
                paths: vec!["saves/a.ce".to_owned()],
                error: None,
            })
            .expect("the refreshed list applies");
        let saves = welcome_saves(&shell);
        assert_eq!(saves.paths.len(), 1);
        assert_eq!(saves.btns.children.len(), 1);
        assert_eq!(saves.btns.children[0].label, "a");
        assert_eq!(saves.empty.text, "");
    }

    #[test]
    fn a_failed_save_list_keeps_the_current_list_and_stays_writable() {
        let mut shell = Shell::new();
        shell.on_connected();
        shell
            .state
            .pending
            .push((RequestId::new(0), PendingKind::ListSaves));
        shell
            .on_server_message(ServerToClient::SaveList {
                request: RequestId::new(0),
                paths: vec!["saves/a.ce".to_owned()],
                error: None,
            })
            .expect("the list applies");
        shell
            .state
            .pending
            .push((RequestId::new(1), PendingKind::ListSaves));
        shell
            .on_server_message(ServerToClient::SaveList {
                request: RequestId::new(1),
                paths: Vec::new(),
                error: Some("cannot list".into()),
            })
            .expect("the list error applies");
        assert!(!shell.state.read_only);
        assert_eq!(
            shell.state.dialog,
            Some(super::DialogRequest::Message("cannot list".to_owned()))
        );
        let saves = welcome_saves(&shell);
        assert_eq!(saves.paths.len(), 1);
        assert_eq!(saves.paths[0].as_ref(), "saves/a.ce");
        assert!(shell.state.commands.is_empty());
    }

    #[test]
    fn an_open_failure_shows_a_message_and_refreshes_the_list() {
        let mut shell = Shell::new();
        shell.on_connected();
        shell
            .state
            .pending
            .push((RequestId::new(0), PendingKind::ListSaves));
        shell
            .on_server_message(ServerToClient::SaveList {
                request: RequestId::new(0),
                paths: vec!["saves/a.ce".to_owned()],
                error: None,
            })
            .expect("the list applies");
        shell
            .state
            .pending
            .push((RequestId::new(1), PendingKind::Open));
        shell
            .on_server_message(ServerToClient::OpenFailed {
                request: RequestId::new(1),
                path: "saves/a.ce".into(),
                code: 1,
                message: "not found".into(),
            })
            .expect("the open failure applies");
        assert!(shell.state.pending.is_empty());
        assert!(!shell.state.read_only);
        assert_eq!(
            shell.state.dialog,
            Some(super::DialogRequest::Message("not found".to_owned()))
        );
        assert_eq!(
            welcome_saves(&shell).paths.len(),
            1,
            "the list stays until the refresh arrives"
        );
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::ListSaves);
        assert_eq!(shell.app.tabs.tabs().len(), 1, "no empty tab is created");
    }

    #[test]
    fn the_run_button_sends_simulation_commands_and_shows_the_sim_time() {
        let mut shell = Shell::new();
        shell.on_connected();
        let doc = DocId::new(2);
        shell
            .on_server_message(new_document(2, empty_behavior_pack()))
            .expect("the document opens");
        let resources = Resources::new(empty_pack());
        shell.sync_pages(&resources);
        {
            let screen = shell.game(doc).expect("the page");
            assert_eq!(screen.toolbar.run.label, "运行");
            assert!(screen.toolbar.run.enabled);
            assert_eq!(screen.status.sim_time.text, "仿真时间 0.00 s");
        }

        click_toolbar_run(&mut shell, doc);
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::Edit);
        match &shell.state.commands[0].1 {
            Request::Command(WorkspaceCommand::Simulation {
                doc: target,
                command,
            }) => {
                assert_eq!(*target, doc);
                assert_eq!(*command, SimCommand::Run);
            }
            other => panic!("expected a simulation command, got {other:?}"),
        }

        shell
            .on_server_message(ServerToClient::DocumentUpdate {
                doc,
                update: DocumentDelta::Sim(SimState {
                    status: DocumentStatus::Running,
                    time: 1.234,
                    ..SimState::new()
                }),
            })
            .expect("the sim update applies");
        shell.sync_pages(&resources);
        {
            let screen = shell.game(doc).expect("the page");
            assert_eq!(screen.toolbar.run.label, "暂停");
            assert_eq!(screen.status.sim_time.text, "仿真时间 1.23 s");
        }

        shell.state.commands.clear();
        click_toolbar_run(&mut shell, doc);
        match &shell.state.commands[0].1 {
            Request::Command(WorkspaceCommand::Simulation { command, .. }) => {
                assert_eq!(*command, SimCommand::Pause);
            }
            other => panic!("expected a pause command, got {other:?}"),
        }

        shell.state.read_only = true;
        shell.sync_pages(&resources);
        let screen = shell.game(doc).expect("the page");
        assert!(!screen.toolbar.run.enabled);
        assert!(!screen.toolbar.save.enabled);
    }

    #[test]
    fn closing_the_last_document_refreshes_the_save_list_on_the_welcome_page() {
        let mut shell = Shell::new();
        shell.on_connected();
        shell
            .on_server_message(new_document(1, empty_behavior_pack()))
            .expect("the document opens");
        assert!(!shell.state.welcome_visible);
        shell
            .on_server_message(ServerToClient::CloseDocument { doc: DocId::new(1) })
            .expect("the document closes");
        assert!(shell.state.welcome_visible);
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::ListSaves);
    }

    #[test]
    fn selecting_the_welcome_tab_refreshes_the_save_list() {
        let mut shell = Shell::new();
        shell.on_connected();
        shell
            .on_server_message(new_document(1, empty_behavior_pack()))
            .expect("the document opens");
        shell.app.tabs.activate(0);
        shell.sync_welcome_visibility();
        assert_eq!(shell.state.commands.len(), 1);
        assert_eq!(shell.state.commands[0].0, PendingKind::ListSaves);
        shell.sync_welcome_visibility();
        assert_eq!(
            shell.state.commands.len(),
            1,
            "staying on the welcome page does not request again"
        );
    }

    #[test]
    fn disconnecting_clears_the_save_queue_and_list_refresh_state() {
        let mut shell = Shell::new();
        shell.on_connected();
        shell.state.save_queue.push(DocId::new(1));
        shell.state.saves_refresh = true;
        shell
            .state
            .pending
            .push((RequestId::new(0), PendingKind::ListSaves));
        shell
            .state
            .commands
            .push((PendingKind::ListSaves, Request::ListSaves));
        shell.on_disconnected();
        assert!(shell.state.save_queue.is_empty());
        assert!(!shell.state.saves_refresh);
        assert!(shell.state.pending.is_empty());
        assert!(shell.state.commands.is_empty());
        assert!(shell.state.read_only);
    }

    #[test]
    fn element_port_readouts_and_reference_frequency_follow_frames() {
        let mut shell = Shell::new();
        let (doc, _element) = open_parameter_document(&mut shell);
        let resources = Resources::new(empty_pack());
        {
            let screen = shell.game(doc).expect("the page exists");
            let controls = element_controls(screen);
            assert_eq!(controls.readouts.rows.children.len(), 2);
            assert_eq!(controls.readouts.rows.children[0].name.text, "端口 1");
            assert_eq!(controls.readouts.rows.children[0].voltage.text, "电压 —");
            assert_eq!(controls.readouts.rows.children[0].current.text, "电流 —");
            assert_eq!(screen.status.frequency.text, "参考频率 f_ref —");
        }

        let frame = |omega: f64, values: Vec<f64>| Frame {
            time: 0.5,
            omega,
            columns: vec![FrameColumn {
                target: FrameTarget::Element(ObjId::new(10)),
                terminal_count: 2,
                values,
            }],
        };
        shell
            .on_server_message(ServerToClient::Frame {
                doc,
                frame: Box::new(frame(
                    std::f64::consts::TAU * 50.0,
                    vec![1.0, 3.0, 4.0, 0.5, 0.0, -2.0, 7.0, -1.0, 0.0, 0.0, 0.0, 0.0],
                )),
            })
            .expect("the frame applies");
        shell.sync_pages(&resources);
        {
            let screen = shell.game(doc).expect("the page exists");
            let controls = element_controls(screen);
            assert_eq!(
                controls.readouts.rows.children[0].voltage.text,
                "电压 1.000 V，交流 5.000 V∠53.1°"
            );
            assert_eq!(
                controls.readouts.rows.children[0].current.text,
                "电流 0.500 A，交流 2.000 A∠-90.0°"
            );
            assert_eq!(
                controls.readouts.rows.children[1].voltage.text,
                "电压 7.000 V，交流 1.000 V∠180.0°"
            );
            assert_eq!(
                controls.readouts.rows.children[1].current.text,
                "电流 0.000 A，交流 0.000 A∠0.0°"
            );
            assert_eq!(screen.status.frequency.text, "参考频率 f_ref 50.00 Hz");
        }

        shell
            .on_server_message(ServerToClient::Frame {
                doc,
                frame: Box::new(frame(
                    std::f64::consts::TAU * 60.0,
                    vec![2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                )),
            })
            .expect("the frame applies");
        shell.sync_pages(&resources);
        {
            let screen = shell.game(doc).expect("the page exists");
            let controls = element_controls(screen);
            assert_eq!(controls.readouts.rows.children.len(), 2);
            assert_eq!(
                controls.readouts.rows.children[0].voltage.text,
                "电压 2.000 V，交流 0.000 V∠0.0°"
            );
            assert_eq!(screen.status.frequency.text, "参考频率 f_ref 60.00 Hz");
        }

        shell
            .on_server_message(ServerToClient::Frame {
                doc,
                frame: Box::new(Frame {
                    time: 0.6,
                    omega: std::f64::consts::TAU * 50.0,
                    columns: Vec::new(),
                }),
            })
            .expect("an empty frame applies");
        shell.sync_pages(&resources);
        let screen = shell.game(doc).expect("the page exists");
        let controls = element_controls(screen);
        assert_eq!(controls.readouts.rows.children[1].voltage.text, "电压 —");
        assert_eq!(controls.readouts.rows.children[1].current.text, "电流 —");
    }

    #[test]
    fn element_controls_buttons_toggle_parameters_and_port_readouts() {
        let mut shell = Shell::new();
        let (doc, _element) = open_parameter_document(&mut shell);
        let resources = Resources::new(empty_pack());
        shell.state.read_only = true;
        let (params_center, ports_center) = {
            let screen = shell.game(doc).expect("the page exists");
            let controls = element_controls(screen);
            (
                controls.toggle_params.rect.center(),
                controls.toggle_ports.rect.center(),
            )
        };

        click(&mut shell, params_center.x, params_center.y);
        shell.sync_pages(&resources);
        {
            let controls = element_controls(shell.game(doc).expect("the page exists"));
            assert!(!controls.show_params);
            assert_eq!(controls.toggle_params.label, "显示参数");
            assert!(controls.show_ports);
        }

        click(&mut shell, ports_center.x, ports_center.y);
        shell.sync_pages(&resources);
        {
            let controls = element_controls(shell.game(doc).expect("the page exists"));
            assert!(!controls.show_params);
            assert!(!controls.show_ports);
            assert_eq!(controls.toggle_ports.label, "显示端口");
        }

        click(&mut shell, params_center.x, params_center.y);
        shell.sync_pages(&resources);
        let controls = element_controls(shell.game(doc).expect("the page exists"));
        assert!(controls.show_params);
        assert_eq!(controls.toggle_params.label, "隐藏参数");
    }

    #[test]
    fn phase_quantities_format_dc_amplitude_and_phase() {
        assert_eq!(
            format_phase_quantity("电压", 0.0, 0.0, 0.0, "V"),
            "电压 0.000 V，交流 0.000 V∠0.0°"
        );
        assert_eq!(
            format_phase_quantity("电流", 1.5, 1.0, -1.0, "A"),
            "电流 1.500 A，交流 1.414 A∠-45.0°"
        );
        assert_eq!(
            format_phase_quantity("电压", f64::NAN, f64::NAN, f64::NAN, "V"),
            "电压 NaN V，交流 NaN V∠NaN°"
        );
    }

    fn element_controls(screen: &GameScreen) -> &ElementControls {
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("a selection shows the panel")
            .child;
        let ObjectPanelControls::Element(controls) = &panel.controls else {
            panic!("an element selection shows the element controls");
        };
        controls
    }

    #[test]
    fn element_parameters_get_controls_for_their_declared_types() {
        let mut shell = Shell::new();
        let (doc, _) = open_parameter_document(&mut shell);
        let screen = shell.game(doc).expect("the page exists");
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("a selection shows the panel")
            .child;
        let ObjectPanelControls::Element(controls) = &panel.controls else {
            panic!("the element controls are shown");
        };
        let rows = &controls.params.rows.children;
        assert_eq!(rows.len(), 5);

        let ParamRow::Bool(closed) = &rows[0] else {
            panic!("the boolean parameter uses a switch");
        };
        assert_eq!(closed.name.child.text, "closed");
        assert!(closed.switch.enabled);
        assert!(closed.switch.value);

        let ParamRow::Float(gain) = &rows[1] else {
            panic!("the float parameter uses a seek bar");
        };
        assert_eq!(gain.header.name.child.text, "gain");
        assert_eq!(gain.header.value.text, "1.00 pu");
        assert_eq!((gain.bar.min, gain.bar.max), (0.0, 10.0));
        assert!(gain.bar.enabled);

        let ParamRow::Integer(poles) = &rows[2] else {
            panic!("the unsigned parameter uses step buttons");
        };
        assert_eq!(poles.name.child.text, "poles");
        assert_eq!(poles.value.text, "2");
        assert!(poles.decrement.enabled);
        assert!(poles.increment.enabled);

        let ParamRow::Float(free) = &rows[3] else {
            panic!("an unbounded float still has a float row");
        };
        assert_eq!(free.header.value.text, "0.500");
        assert!(free.bar.enabled, "an unbounded float still gets a range");
        assert_eq!(
            (free.bar.min, free.bar.max),
            (0.0, 5.0),
            "the fallback range is based on the default value"
        );

        let ParamRow::ReadOnly(note) = &rows[4] else {
            panic!("text uses a read-only row");
        };
        assert_eq!(note.name.child.text, "note");
        assert_eq!(note.value.text, "note");
    }

    #[test]
    fn a_float_without_complete_bounds_still_gets_an_editing_range() {
        let param = |default: f64| ParamDef {
            name: Str::Static("value"),
            display_name: RegistryKey::from_lit("l10n.test.value"),
            typ: Type::F64,
            default: Value::F64(default),
            min: None,
            max: None,
            unit: None,
        };
        assert_eq!(float_range(&param(0.0), None, None), (-10.0, 10.0));
        assert_eq!(float_range(&param(2.0), None, None), (0.0, 20.0));
        assert_eq!(float_range(&param(-2.0), None, None), (-20.0, 0.0));
        assert_eq!(float_range(&param(0.0), Some(0.0), None), (0.0, 10.0));
        assert_eq!(float_range(&param(0.0), None, Some(1.0)), (-9.0, 1.0));
        assert_eq!(float_range(&param(1.0), Some(0.0), Some(10.0)), (0.0, 10.0));
    }

    #[test]
    fn clicking_a_parameter_control_sends_one_set_param_request() {
        let mut shell = Shell::new();
        let (doc, _) = open_parameter_document(&mut shell);

        let position = {
            let screen = shell.game(doc).expect("the page exists");
            let panel = &screen
                .middle
                .right
                .as_ref()
                .expect("the panel exists")
                .child;
            let ObjectPanelControls::Element(controls) = &panel.controls else {
                panic!("the element controls are shown");
            };
            let ParamRow::Integer(poles) = &controls.params.rows.children[2] else {
                panic!("the unsigned row exists");
            };
            poles.increment.rect.center()
        };
        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: position,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        );

        assert_eq!(shell.state.commands.len(), 1);
        let (kind, request) = &shell.state.commands[0];
        assert_eq!(*kind, PendingKind::Edit);
        let Request::Command(WorkspaceCommand::DocumentRequest {
            doc: queued_doc,
            request,
        }) = request
        else {
            panic!("one document request is queued");
        };
        assert_eq!(*queued_doc, doc);
        assert!(matches!(
            request.as_slice(),
            [WorldUpdateRequest::SetElementParam {
                element,
                index: 2,
                value: Value::U32(3),
            }] if *element == ObjId::new(10)
        ));
    }

    #[test]
    fn dragging_a_float_parameter_sends_only_the_released_value() {
        let mut shell = Shell::new();
        let (doc, _) = open_parameter_document(&mut shell);

        let bar = {
            let screen = shell.game(doc).expect("the page exists");
            let panel = &screen
                .middle
                .right
                .as_ref()
                .expect("the panel exists")
                .child;
            let ObjectPanelControls::Element(controls) = &panel.controls else {
                panic!("the element controls are shown");
            };
            let ParamRow::Float(gain) = &controls.params.rows.children[1] else {
                panic!("the float row exists");
            };
            gain.bar.rect
        };
        let x_at = |fraction: f32| bar.min.x + (bar.max.x - bar.min.x) * fraction;
        let y = bar.center().y;

        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: Vec2::new(x_at(0.5), y),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        );
        assert!(shell.state.commands.is_empty());
        route_input(
            &mut shell,
            &InputEvent::PointerMoved {
                pos: Vec2::new(x_at(0.9), y),
            },
        );
        assert!(
            shell.state.commands.is_empty(),
            "dragging shows a preview without sending edits"
        );
        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: Vec2::new(x_at(0.9), y),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        );

        assert_eq!(shell.state.commands.len(), 1);
        let Request::Command(WorkspaceCommand::DocumentRequest { request, .. }) =
            &shell.state.commands[0].1
        else {
            panic!("one document request is queued");
        };
        assert!(matches!(
            request.as_slice(),
            [WorldUpdateRequest::SetElementParam {
                index: 1,
                value: Value::F64(value),
                ..
            }] if (*value - 9.0).abs() < 1.0e-9
        ));
        let screen = shell.game(doc).expect("the page exists");
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("the panel exists")
            .child;
        let ObjectPanelControls::Element(controls) = &panel.controls else {
            panic!("the element controls are shown");
        };
        let ParamRow::Float(gain) = &controls.params.rows.children[1] else {
            panic!("the float row exists");
        };
        assert_eq!(
            gain.header.value.text, "9.00 pu",
            "the value readout updates before the next synchronization pass"
        );
    }

    #[test]
    fn a_read_only_document_disables_parameter_controls() {
        let mut shell = Shell::new();
        let (doc, _) = open_parameter_document(&mut shell);
        shell.state.read_only = true;
        shell.sync_pages(&Resources::new(empty_pack()));

        let screen = shell.game(doc).expect("the page exists");
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("the panel exists")
            .child;
        let ObjectPanelControls::Element(controls) = &panel.controls else {
            panic!("the element controls are shown");
        };
        let rows = &controls.params.rows.children;
        let ParamRow::Bool(closed) = &rows[0] else {
            panic!("the boolean row exists");
        };
        let ParamRow::Float(gain) = &rows[1] else {
            panic!("the float row exists");
        };
        let ParamRow::Integer(poles) = &rows[2] else {
            panic!("the integer row exists");
        };
        assert!(!closed.switch.enabled);
        assert!(!gain.bar.enabled);
        assert!(!poles.decrement.enabled);
        assert!(!poles.increment.enabled);

        shell.state.read_only = false;
        shell.sync_pages(&Resources::new(empty_pack()));
        let screen = shell.game(doc).expect("the page exists");
        let panel = &screen
            .middle
            .right
            .as_ref()
            .expect("the panel exists")
            .child;
        let ObjectPanelControls::Element(controls) = &panel.controls else {
            panic!("the element controls are shown");
        };
        let ParamRow::Bool(closed) = &controls.params.rows.children[0] else {
            panic!("the boolean row exists");
        };
        assert!(closed.switch.enabled);
    }

    #[test]
    fn a_parameter_can_be_changed_while_an_earlier_edit_is_pending() {
        let mut shell = Shell::new();
        let (doc, element) = open_parameter_document(&mut shell);
        let position = {
            let screen = shell.game(doc).expect("the page exists");
            let panel = &screen
                .middle
                .right
                .as_ref()
                .expect("the panel exists")
                .child;
            let ObjectPanelControls::Element(controls) = &panel.controls else {
                panic!("the element controls are shown");
            };
            let ParamRow::Bool(closed) = &controls.params.rows.children[0] else {
                panic!("the boolean row exists");
            };
            closed.switch.rect.center()
        };
        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: position,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        );
        assert_eq!(shell.state.commands.len(), 1);
        let Request::Command(WorkspaceCommand::DocumentRequest { request, .. }) =
            &shell.state.commands[0].1
        else {
            panic!("one document request is queued");
        };
        assert!(matches!(
            request.as_slice(),
            [WorldUpdateRequest::SetElementParam {
                index: 0,
                value: Value::Bool(false),
                ..
            }]
        ));
        {
            let screen = shell.game(doc).expect("the page exists");
            let instance = screen
                .data
                .world
                .data
                .elements
                .get(element.index())
                .expect("the element exists");
            assert_eq!(instance.params[0], Value::Bool(false));
        }
        shell.state.commands.clear();
        shell
            .state
            .pending
            .push((RequestId::new(0), PendingKind::Edit));

        shell.sync_pages(&Resources::new(empty_pack()));
        {
            let screen = shell.game(doc).expect("the page exists");
            let panel = &screen
                .middle
                .right
                .as_ref()
                .expect("the panel exists")
                .child;
            let ObjectPanelControls::Element(controls) = &panel.controls else {
                panic!("the element controls are shown");
            };
            let ParamRow::Bool(closed) = &controls.params.rows.children[0] else {
                panic!("the boolean row exists");
            };
            assert!(
                !closed.switch.value,
                "the local world already has the submitted value"
            );
            assert!(
                closed.switch.enabled,
                "a request in flight does not disable parameter controls"
            );
        }

        route_input(
            &mut shell,
            &InputEvent::PointerButton {
                pos: position,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        );
        assert_eq!(shell.state.commands.len(), 1);
        let Request::Command(WorkspaceCommand::DocumentRequest { request, .. }) =
            &shell.state.commands[0].1
        else {
            panic!("a second document request is queued");
        };
        assert!(matches!(
            request.as_slice(),
            [WorldUpdateRequest::SetElementParam {
                index: 0,
                value: Value::Bool(true),
                ..
            }]
        ));
        let screen = shell.game(doc).expect("the page exists");
        let instance = screen
            .data
            .world
            .data
            .elements
            .get(element.index())
            .expect("the element exists");
        assert_eq!(instance.params[0], Value::Bool(true));
    }

    #[test]
    fn a_content_catalog_update_keeps_an_open_document_behavior_pack() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell
            .on_server_message(new_document(1, behavior_pack()))
            .expect("the document opens");
        let doc = DocId::new(1);
        let original = shell
            .game(doc)
            .expect("the page exists")
            .data
            .world
            .behavior_pack()
            .clone();

        shell
            .on_server_message(ServerToClient::ContentCatalog {
                packs: vec![ContentPackInfo {
                    name: "replacement".into(),
                    default_preset: None,
                }],
            })
            .expect("the catalog update applies");

        assert_eq!(
            shell
                .game(doc)
                .expect("the document stays open")
                .data
                .world
                .behavior_pack(),
            &original
        );
    }
}
