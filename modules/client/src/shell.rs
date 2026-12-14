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
//! The tree computes its own rectangles: only the window rectangle comes from
//! the viewport, everything else is laid out by the measure and layout passes.

use ccineud_common::proto::c2s::WorkspaceCommand;
use ccineud_common::proto::s2c::{DiagnosticWire, DocumentDelta, Frame, ServerToClient};
use ccineud_common::proto::{ContentPackInfo, DocumentIds, PresetInfo, RequestId};
use ccineud_common::registry::element::ElementDef;
use ccineud_common::registry::RegistryId;
use ccineud_common::world::{DocId, World};
use ccineud_ui::tab::{Tab, TabHost};
use ccineud_ui::{
    Align, Button, Center, Click, ClickEvent, Columns, Dialog, Input, Label, Layout, LayoutCtx,
    Measure, MeasureCtx, Panel, Render, Select, TextInput, Theme,
};
use ccineud_ui_macros::Widget;
use ccineud_util::math::{Rect, Rgba, Vec2};
use ccineud_util::str::Str;

use crate::gfx::{HostPainter, Viewport};
use crate::host::{ClientEvent, ClientHost};
use crate::input::{InputEvent, InputState, PointerButton};
use crate::resources::Resources;
use crate::session::{Request, Session};
use crate::view::{Tool, ViewDocument, ViewKind, ViewPane, ViewRenderer, ViewState};
use crate::workspace::{self, ApplyError};

/// Title of the permanent welcome tab.
const WELCOME_TITLE: &str = "欢迎";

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
    /// Requests queued by handlers or by `on_server_message`.
    commands: Vec<Request>,
    /// Requests already sent, by id.
    pending: Vec<(RequestId, PendingKind)>,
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
    /// The request closes a document (the close control of a game tab).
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
                dialog: None,
                now_millis: 0,
                read_only: true,
            },
            input: InputState::new(),
            theme,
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
    }

    /// Enters the read-only state and drops queued requests.
    ///
    /// This is the entry for session and replica failures, which reach the
    /// client as errors rather than as a server message. The message dialog is
    /// deferred to the server/form round, so `message` is not displayed yet.
    pub fn on_failure(&mut self, _message: &str) {
        self.state.read_only = true;
        self.state.commands.clear();
        self.state.pending.clear();
    }

    /// Handles one server message.
    ///
    /// Document messages create, update and remove the game page of exactly
    /// that document; a message that names an unknown document, or introduces
    /// one twice, is a divergence of the replica.
    pub fn on_server_message(&mut self, message: ServerToClient) -> Result<(), ApplyError> {
        match message {
            ServerToClient::ContentCatalog { packs } => {
                self.state.catalog = packs;
                Ok(())
            }
            ServerToClient::PresetList { presets, .. } => {
                self.state.presets = presets;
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
                let screen = GameScreen::new(GameScreenData::new(doc, world, title, path, dirty));
                let title = screen.data.tab_title();
                let index = self
                    .app
                    .tabs
                    .push(Tab::new(title, true, GamePage::Game(screen)));
                self.app.tabs.activate(index);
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
    /// [`Shell::on_server_message`] go out before the event pass, the ones
    /// queued by this frame's handlers after it.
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
                ClientEvent::Input(input) => self.input.update(input),
                ClientEvent::Clock { now_millis } => self.state.now_millis = *now_millis,
                _ => {}
            }
        }
        if let Some(request) = self.state.dialog.take() {
            if request == DialogRequest::Close {
                self.app.modal = DialogState::None;
            }
        }

        self.app.tabs.begin_frame();
        self.sync_pages(resources);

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

        self.send_commands(session);
        let modal_active = !matches!(&self.app.modal, DialogState::None);
        for event in events {
            if let ClientEvent::Input(input) = event {
                if modal_active {
                    Self::route(&mut self.app.modal, &mut self.state, input);
                } else {
                    Self::route(&mut self.app, &mut self.state, input);
                }
            }
        }
        self.drain_close_request(session);
        self.send_commands(session);

        if viewport.width > 0.0 && viewport.height > 0.0 {
            host.clear(Rgba::rgb(18, 20, 24));
            let mut painter = HostPainter::new(host, window, resources);
            self.app.render(&self.theme, &mut painter, &());
        }
    }

    /// Sends every request the handlers queued since the last drain.
    ///
    /// The requests are moved out before they are issued so that a failure can
    /// call [`Shell::on_failure`] without keeping a borrow of the queue.
    fn send_commands(&mut self, session: &mut Session) {
        let commands: Vec<Request> = self.state.commands.drain(..).collect();
        for request in commands {
            if session.issue(request).is_err() {
                self.on_failure("not connected");
            }
        }
    }

    /// Asks main to close the document of the clicked tab.
    ///
    /// The close control only records a request; the tab goes away when the
    /// authoritative `CloseDocument` removes it. In the read-only state the
    /// request is ignored.
    fn drain_close_request(&mut self, session: &mut Session) {
        let Some(index) = self.app.tabs.take_close_request() else {
            return;
        };
        if self.state.read_only {
            return;
        }
        let Some(doc) = self.app.tabs.tab(index).and_then(|tab| tab.content.doc()) else {
            return;
        };
        let request = Request::Command(WorkspaceCommand::CloseDocument { doc });
        match session.issue(request) {
            Ok(id) => self.state.pending.push((id, PendingKind::Close)),
            Err(_) => self.on_failure("not connected"),
        }
    }

    /// Pushes the state of every game page and its tab into the controls.
    ///
    /// Only the tab title and closeability are copied onto the strip; pages are
    /// never moved or re-created here.
    fn sync_pages(&mut self, resources: &Resources) {
        let read_only = self.state.read_only;
        for tab in self.app.tabs.tabs_mut() {
            if let GamePage::Game(screen) = &mut tab.content {
                screen.sync(resources, read_only);
                tab.closeable = !read_only;
            }
            let title = tab.content.tab_title();
            if tab.title != title {
                tab.title = title;
            }
        }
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
    fn route<W: Input<ShellState> + Click<ShellState>>(
        widget: &mut W,
        state: &mut ShellState,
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

/// A button with the standard padding, initially enabled.
fn button(label: &str) -> Button {
    Button {
        rect: Rect::EMPTY,
        label: label.to_owned(),
        enabled: true,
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

/// Caption of one palette button: the localized element name, or its stable key
/// when the resource pack has no metadata for it.
fn palette_label(resources: &Resources, key: Option<&str>) -> String {
    let Some(key) = key else {
        return String::new();
    };
    resources
        .element_meta(key)
        .and_then(|meta| resources.text(&meta.name))
        .unwrap_or(key)
        .to_owned()
}

/// Preferred size of the centred welcome card.
const WELCOME_CARD_SIZE: Vec2<f32> = Vec2::new(360.0, 200.0);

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
                open_document: button("打开文档"),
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
#[ui(event_ctx = ShellState, layout = stack)]
struct AppUi {
    #[ui(widget)]
    tabs: TabHost<GamePage>,
    #[ui(widget)]
    modal: DialogState,
}

/// One page of the tab host: the start page or one open document.
#[derive(Widget)]
#[ui(event_ctx = ShellState)]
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
#[ui(event_ctx = ShellState, layout = column, gap = 12.0)]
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
        // The dialog and its request are deferred to the server/form round:
        // without a connection the server catalog is empty and the form has
        // nothing to offer or submit.
    }

    /// Queues the open-file dialog.
    fn on_open_document(&mut self, _ctx: &mut ShellState, _event: &ClickEvent) {
        // The dialog and its request are deferred to the server/form round.
    }
}

/// Session state and the document data of the page being dispatched.
///
/// It exists only during one `on_click`/`on_input` call of the owning
/// [`GameScreen`]; a handler reads and writes the document data directly and
/// queues its request on the shell.
struct GameEventContext<'a, 'b> {
    shell: &'a mut ShellState,
    data: &'b mut GameScreenData,
}

impl<'a, 'b> GameEventContext<'a, 'b> {
    /// Pairs the session state with the page data being dispatched.
    fn new(shell: &'a mut ShellState, data: &'b mut GameScreenData) -> GameEventContext<'a, 'b> {
        GameEventContext { shell, data }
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
    frame: Option<Frame>,
    diagnostics: Vec<DiagnosticWire>,
    title: Str,
    path: Option<Str>,
    dirty: bool,
    view: ViewState,
    palette: Vec<RegistryId<ElementDef>>,
}

impl GameScreenData {
    /// Data of a newly introduced document.
    fn new(doc: DocId, world: World, title: Str, path: Option<Str>, dirty: bool) -> GameScreenData {
        let palette: Vec<RegistryId<ElementDef>> = world
            .behavior_pack()
            .element_def
            .iter()
            .map(|(id, _)| id)
            .collect();
        GameScreenData {
            doc,
            world,
            ids: DocumentIds::new(),
            frame: None,
            diagnostics: Vec::new(),
            title,
            path,
            dirty,
            view: ViewState::new(),
            palette,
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

    /// Applies one authoritative change of this document.
    fn apply_delta(&mut self, delta: DocumentDelta) -> Result<(), ApplyError> {
        match delta {
            DocumentDelta::World(update) => {
                workspace::apply_world_update(&mut self.world, &mut self.ids, update)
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
    event_ctx = ShellState,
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
    #[ui(widget)]
    status: StatusBar,
}

impl GameScreen {
    /// A page for newly introduced document data.
    fn new(data: GameScreenData) -> GameScreen {
        let middle = GameMiddle::new(&data.palette);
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
    /// The palette buttons follow the definitions of the document's behavior
    /// pack; the toolbar and the build panel are disabled while the client is
    /// read-only, and the status bar shows the file path.
    fn sync(&mut self, resources: &Resources, read_only: bool) {
        let pack = self.data.world.behavior_pack();
        let captions: Vec<String> = self
            .data
            .palette
            .iter()
            .map(|id| palette_label(resources, pack.element_def.key_of(*id)))
            .collect();
        for (entry, caption) in self.middle.left.palette.children.iter_mut().zip(captions) {
            entry.label = caption;
            entry.enabled = !read_only;
        }
        self.toolbar.save.enabled = !read_only;
        self.toolbar.save_as.enabled = !read_only;
        self.toolbar.view.enabled = !read_only;
        self.middle.left.select.enabled = !read_only;
        self.middle.left.place.enabled = !read_only;
        self.status.path.text = self
            .data
            .path
            .as_ref()
            .map(|path| path.as_str().to_owned())
            .unwrap_or_default();
        self.bottom.rows.children = self
            .data
            .diagnostics
            .iter()
            .map(|row| label(&row.message))
            .collect();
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
            },
        );
    }
}

/// Side panels around the central view.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = row, align = center)]
struct GameMiddle {
    #[ui(widget)]
    left: BuildPanel,
    /// Takes every pixel the side panels leave.
    #[ui(widget, flex = 1.0)]
    view: ViewPane,
    #[ui(widget)]
    right: Inspector,
}

impl GameMiddle {
    /// Builds the side panels around an empty pane, one palette button per
    /// definition.
    fn new(palette: &[RegistryId<ElementDef>]) -> GameMiddle {
        GameMiddle {
            left: BuildPanel::new(palette),
            view: ViewPane { rect: Rect::EMPTY },
            right: Inspector::default(),
        }
    }
}

impl Default for GameMiddle {
    /// The placeholder a mapped dispatch moves the field out with; it carries
    /// no document data, so the reset value is the empty pane.
    fn default() -> GameMiddle {
        GameMiddle::new(&[])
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
    #[ui(on_click = Self::on_toggle_view)]
    view: Button,
}

impl Default for Toolbar {
    /// Buttons of the game toolbar, without document data.
    fn default() -> Toolbar {
        Toolbar {
            save: button("保存"),
            save_as: button("另存为"),
            view: button("视图"),
        }
    }
}

impl Toolbar {
    /// Saves the document of this page.
    fn on_save(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        if ctx.shell.read_only {
            return;
        }
        ctx.shell.commands.push(Request::Save {
            doc: ctx.data.doc,
            path: None,
        });
    }

    /// Queues the save-as dialog of the document of this page.
    fn on_save_as(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        if ctx.shell.read_only {
            return;
        }
        ctx.shell.dialog = Some(DialogRequest::SaveAs);
    }

    /// Switches the document between the map and the single-line view.
    fn on_toggle_view(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        ctx.data.view.kind = match ctx.data.view.kind {
            ViewKind::Map => ViewKind::Schematic,
            ViewKind::Schematic => ViewKind::Map,
        };
    }
}

/// Element palette and placement tools.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = column)]
struct BuildPanel {
    #[ui(widget)]
    #[ui(on_click = Self::on_select)]
    select: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_place)]
    place: Button,
    /// One button per definition of the palette; `sync` keeps the captions in
    /// step with the resource pack.
    #[ui(widget)]
    #[ui(on_click = Self::on_palette, path = [..])]
    palette: Columns<Button>,
}

impl BuildPanel {
    /// One palette button per definition, with the captions still unset.
    fn new(palette: &[RegistryId<ElementDef>]) -> BuildPanel {
        BuildPanel {
            select: button("选择"),
            place: button("放置"),
            palette: Columns {
                children: palette.iter().map(|_| button("")).collect(),
                gap: 4.0,
                align: Align::Stretch,
                flex: 0.0,
            },
        }
    }
}

impl BuildPanel {
    /// Switches the view to the select tool.
    fn on_select(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        ctx.data.view.tool = Tool::Select;
    }

    /// Starts placing the first definition of the palette.
    fn on_place(&mut self, ctx: &mut GameEventContext<'_, '_>, _event: &ClickEvent) {
        if let Some(proto) = ctx.data.palette.first().copied() {
            ctx.data.view.tool = Tool::PlaceElement(proto);
        }
    }

    /// Starts placing the definition at `index` of the palette.
    fn on_palette(
        &mut self,
        ctx: &mut GameEventContext<'_, '_>,
        index: usize,
        _event: &ClickEvent,
    ) {
        if let Some(proto) = ctx.data.palette.get(index).copied() {
            ctx.data.view.tool = Tool::PlaceElement(proto);
        }
    }
}

/// Selected object inspector.
#[derive(Widget)]
#[ui(event_ctx = GameEventContext<'_, '_>, layout = column)]
struct Inspector {
    #[ui(widget)]
    name: Label,
}

impl Default for Inspector {
    /// An inspector without a selection.
    fn default() -> Inspector {
        Inspector { name: label("") }
    }
}

/// Diagnostics and messages.
#[derive(Widget)]
#[ui(event_ctx = ShellState, layout = column)]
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
#[ui(event_ctx = ShellState, layout = row, align = center)]
struct StatusBar {
    #[ui(widget)]
    path: Label,
}

impl Default for StatusBar {
    /// A status line without a path.
    fn default() -> StatusBar {
        StatusBar { path: label("") }
    }
}

/// The open dialog, or `None`.
///
/// Opening and closing a dialog only switches the variant; the tree is never
/// rebuilt. The dialog box itself is a `Dialog<T>` centred by a `Center<T>` of
/// the preferred size, so the ui crate places it and the dialog owns the title
/// and the chrome. `None` takes no space and does not swallow pointer input.
#[derive(Widget)]
#[ui(event_ctx = ShellState)]
enum DialogState {
    /// No dialog.
    None,
    /// New-document form.
    New(Center<Dialog<NewDocumentForm>>),
    /// Open-file form.
    Open(Center<Dialog<OpenForm>>),
    /// Save-as form.
    SaveAs(Center<Dialog<SaveAsForm>>),
    /// Fatal error, rejection or open/save failure.
    Message(Center<Dialog<MessageDialog>>),
}

/// New-document form.
///
/// The pack list comes from `ShellState::catalog` and the presets from
/// `ShellState::presets`.
#[derive(Widget)]
#[ui(event_ctx = ShellState, layout = column)]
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
#[ui(event_ctx = ShellState, layout = column)]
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
#[ui(event_ctx = ShellState, layout = column)]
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
#[ui(event_ctx = ShellState, layout = column)]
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

#[cfg(test)]
mod tests {
    use super::{GamePage, GameScreen, GameScreenData, PendingKind, Shell, WELCOME_TITLE};
    use ccineud_common::proto::buffer::{ChannelBuffer, PacketLimits};
    use ccineud_common::proto::s2c::{
        DiagnosticWire, DocumentDelta, Frame, ServerToClient, Severity,
    };
    use ccineud_common::registry::tile::TileRegistry;
    use ccineud_common::registry::{
        BehaviorPack, ContentHash, Registry, ResourcePack, SCHEMA_VERSION,
    };
    use ccineud_common::world::terrain::Terrain;
    use ccineud_common::world::{DocId, SimState};
    use ccineud_ui::tab::{Tab, TabHost};
    use ccineud_ui::{
        Click, ClickEvent, Layout, LayoutCtx, Painter, Render, Size, TextMetrics, Theme,
    };
    use ccineud_util::input::{Modifiers, PointerButton};
    use ccineud_util::math::{Rect, Rgba, Vec2};
    use ccineud_util::str::Str;

    use crate::gfx::{Mat4, Primitive, RenderApi, TextRun, Vertex};
    use crate::host::ClientEvent;
    use crate::resources::Resources;
    use crate::session::{Request, Session};
    use crate::view::{ViewDocument, ViewRenderer, ViewState};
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
            symbol: Registry::default(),
            model: Registry::default(),
        }
    }

    fn empty_behavior_pack() -> BehaviorPack {
        BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            element_def: Registry::default(),
            line_def: Registry::default(),
        }
    }

    fn new_document(doc: u64) -> ServerToClient {
        ServerToClient::NewDocument {
            doc: DocId::new(doc),
            behavior: empty_behavior_pack(),
            terrain: Terrain::default(),
            sim: SimState::new(),
            title: Str::Static("doc"),
            path: None,
            dirty: false,
        }
    }

    fn meta(title: &'static str, dirty: bool) -> DocumentDelta {
        DocumentDelta::Meta {
            title: Str::Static(title),
            path: None,
            dirty,
        }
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

    fn layout(shell: &mut Shell) {
        let metrics = TestMetrics;
        shell.app.layout(
            Rect {
                min: Vec2::ZERO,
                max: Vec2::new(400.0, 300.0),
            },
            &mut LayoutCtx {
                text: &metrics,
                scale: 1.0,
                font_size: FONT,
                now_millis: 0,
            },
        );
    }

    fn click(shell: &mut Shell, x: f32, y: f32) {
        let event = ClickEvent {
            position: Vec2::new(x, y),
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        Click::on_click(&mut shell.app, &mut shell.state, &event);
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

        shell
            .on_server_message(new_document(7))
            .expect("a new document is accepted");

        assert_eq!(shell.app.tabs.tabs().len(), 2);
        assert_eq!(game_tabs(&shell), vec![WELCOME_TITLE, "doc"]);
        assert_eq!(
            shell.app.tabs.active_content().and_then(GamePage::doc),
            Some(DocId::new(7))
        );
        let screen = shell.game(DocId::new(7)).expect("the page exists");
        let mut world = ccineud_common::world::World::new(empty_behavior_pack());
        world.data.sim = SimState::new();
        assert_eq!(screen.data.world, world);
        assert_eq!(screen.data.title.as_str(), "doc");
        assert_eq!(screen.data.path, None);
        assert!(!screen.data.dirty);
        assert!(screen.data.palette.is_empty());
        assert_eq!(screen.data.view.map_camera.zoom, 1.0);
    }

    #[test]
    fn a_duplicate_new_document_is_rejected() {
        let mut shell = Shell::new();
        shell.on_server_message(new_document(7)).expect("first");

        match shell.on_server_message(new_document(7)) {
            Err(ApplyError::DuplicateDocument(doc)) => assert_eq!(doc, DocId::new(7)),
            other => panic!("expected DuplicateDocument, got {other:?}"),
        }
        assert_eq!(shell.app.tabs.tabs().len(), 2);
    }

    #[test]
    fn updates_write_only_their_own_document() {
        let mut shell = Shell::new();
        shell.on_server_message(new_document(1)).expect("first");
        shell.on_server_message(new_document(2)).expect("second");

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
        shell.on_server_message(new_document(1)).expect("first");
        shell.on_server_message(new_document(2)).expect("second");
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
    fn sync_pages_updates_titles_and_the_read_only_state() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell.on_server_message(new_document(1)).expect("first");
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

        shell.state.read_only = true;
        shell.sync_pages(&resources);
        assert!(!shell.app.tabs.tabs()[1].closeable);
        let screen = shell.game(DocId::new(1)).expect("the page exists");
        assert!(!screen.toolbar.save.enabled);
        assert!(!screen.middle.left.place.enabled);
    }

    #[test]
    fn the_welcome_page_reports_no_document() {
        let page = GamePage::Welcome(super::welcome_page(&Default::default()));

        assert_eq!(page.doc(), None);
        assert_eq!(page.tab_title(), WELCOME_TITLE);
    }

    #[test]
    fn a_close_click_issues_a_close_command_and_registers_it() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell.on_server_message(new_document(1)).expect("first");
        layout(&mut shell);

        let metrics = TestMetrics;
        let welcome = metrics.measure(WELCOME_TITLE, FONT).w + 24.0;
        let game = metrics.measure("doc", FONT).w + 44.0;
        click(&mut shell, welcome + 4.0 + game - 10.0, 13.0);

        let mut session = ready_session();
        shell.drain_close_request(&mut session);

        assert_eq!(shell.app.tabs.tabs().len(), 2, "the tab waits for main");
        assert_eq!(shell.state.pending.len(), 1);
        assert_eq!(shell.state.pending[0].1, PendingKind::Close);
        assert!(!session.take_outbox().is_empty(), "a close was sent");
    }

    #[test]
    fn saving_uses_the_document_of_the_clicked_page() {
        let mut shell = Shell::new();
        shell.state.read_only = false;
        shell.on_server_message(new_document(4)).expect("first");
        layout(&mut shell);

        click(&mut shell, 19.0, 39.0);

        assert_eq!(shell.state.commands.len(), 1);
        match &shell.state.commands[0] {
            Request::Save { doc, path } => {
                assert_eq!(*doc, DocId::new(4));
                assert!(path.is_none());
            }
            other => panic!("expected a save request, got {other:?}"),
        }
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

        fn draw(&mut self, _primitive: Primitive, _vertices: &[Vertex]) {}

        fn draw_text(&mut self, _text: &TextRun<'_>) {}
    }

    impl ViewRenderer for FakeRenderer {
        fn draw_view(&mut self, _rect: Rect, _view: &ViewState, document: ViewDocument<'_>) {
            self.views.push(document.world.data.sim.time);
        }
    }

    fn game_page(doc: u64, sim_time: f64) -> GamePage {
        let mut world = ccineud_common::world::World::new(empty_behavior_pack());
        world.data.sim.time = sim_time;
        GamePage::Game(GameScreen::new(GameScreenData::new(
            DocId::new(doc),
            world,
            Str::Static("doc"),
            None,
            false,
        )))
    }

    #[test]
    fn each_tab_host_renders_its_own_page_view() {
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
}
