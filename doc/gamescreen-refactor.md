# 客户端文档状态收敛到 GamePage 与 TabHost

> 状态：方案，尚未实施。
>
> 范围：`modules/client` 的文档状态归属重构，以及 `modules/ui`、`modules/ui-macros` 的标签宿主、渲染 trait 泛化和上下文映射。把每个打开文档的 `World`、镜像身份表、帧/诊断、标签页元数据、视图状态、元件 palette 和游戏控件收进同一个 `GameScreen`，由 `TabHost<GamePage>` 统一管理标签；删除客户端的 `Workspace<T>` 文档容器、挂载/卸载特判、全局 `SurfaceId` 和 `SurfaceDrawer`，让每个页面自己用 `Render<dyn RenderApi>` 画自己的视图。不实现世界更新镜像与地图/单线图绘制。

## 目标与成功标准

把“一个打开文档”的全部状态和它的游戏界面控件收进同一个 `GameScreen`。`modules/ui` 新增通用 `TabHost<T>`，负责标签条、活动页、点击选择、关闭请求和关闭后的回退；`shell.rs` 只保存 `TabHost<GamePage>`，不再维护 `TabEntry`、活动文档屏幕或每文档的 `ViewState` 表。`GamePage` 是 `ScreenState` 改名后的每标签页面：欢迎页或某个文档的 `GameScreen`。

`TabHost` 是唯一知道“哪个标签是活动页”的地方。活动页和非活动页都一直留在自己的标签里，标签切换不搬运 `GameScreen`、不需要“挂载屏幕”的不变式，也没有 `mounted_doc`/`mount_active` 之类只在帧边界成立的临时状态。`Shell` 只在服务器消息到达时增删标签，并把整棵树交给一个带 `RenderApi` 的渲染器；不调用 `GameScreen` 的 `measure`/`layout`/`render`/`on_click`/`on_input`，也不再手工查找活动文档并调用 `ViewState::render`。

渲染 trait 改为按渲染器泛型：

```rust
pub trait Render<R: ?Sized> {
    fn render(&self, theme: &Theme, renderer: &mut R);
}
```

`RenderCtx` 删除。ui 的控件实现 `impl<R: Painter> Render<R> for ...`；客户端的 surface 实现 `impl Render<dyn RenderApi> for ...`。这样视图 surface 不再是全局 id + 全局 drawer，而是由拥有数据的页面在渲染过程中直接画出来；同一棵树里有多个 `TabHost`、一个页面里有多个视图，都不需要注册全局 `SurfaceId`。

成功标准：

- 客户端代码不再出现 `ClientDocumentPart`、`ClientDocument`、`ClientWorkspace`、`Workspace<...>`。
- 不再出现 `SurfaceId`、`Painter::surface`、`SurfaceDrawer`、`TabSurfaces`；`ViewPane` 不再保存视图身份，`ViewKind` 不再提供 surface id。
- `RenderCtx` 从 `modules/ui` 删除；`Render<R>` 是唯一的渲染入口，`Theme` 和渲染器都通过参数传入。
- ui 的每个控件、容器和 derive 生成的实现都是 `Render<R>`（`R: Painter`）；`WidgetBase` 不再包含 `Render`，`Widget<R, C>` 同时表达渲染器和事件 context。
- 客户端 `ViewSurface` 实现 `Render<dyn RenderApi>`；`GameScreen` 手写 `Render<HostPainter<'_, H>>`，先渲染控件，再用自己的 `view` 和 `ViewPane.rect` 内联绘制视图。`GamePage`/`AppUi` 也手写 `Render<HostPainter<'_, H>>`，把具体的客户端渲染器向上传递。
- 多个 `TabHost`、多个视图 pane 同一帧渲染时互不依赖全局 id；每个 `GameScreen` 只画自己的 surface。
- `ShellState` 不再有 `active`、`views`、`palette`、`pending_active`、`actions` 等字段；`catalog`/`presets` 仍为全局。
- 每个打开的文档恰好对应一个 `GameScreen`；`GameScreen` 直接持有 `World`、`DocumentIds`、帧/诊断、标题/path/dirty、`ViewState`、palette 和 `DocId`。
- 每个标签恰好对应一个 `GamePage`；欢迎标签是 `GamePage::Welcome`，游戏标签是 `GamePage::Game(GameScreen)`。`TabHost` 负责活动索引、选择延迟、关闭请求和关闭回退。
- `Shell` 中不存在 `TabEntry`、`TabBar`、`ScreenState`、`Activation`、`mounted_doc`、`mount_active`、`doc_game`、`sync_documents`，也不存在手工调用 `ViewState::render` 的代码。
- 游戏控件通过 `ui-macro` 的字段级 `ctx_map` 拿到 `GameRenderContext`，可以直接读写所属文档的状态并排队请求；不再需要 `GameAction` 队列。
- 现有行为不变：欢迎页、空视口、连接/断线流程继续通过测试；不新增可达的 `todo!()`。
- `cargo test -p ccineud-ui`、`cargo test -p ccineud-ui-macros`、`cargo test -p ccineud-client`、`cargo check --workspace --all-targets`、`cargo clippy -p ccineud-ui -p ccineud-ui-macros -p ccineud-client --all-targets`、`cargo fmt --check` 通过。

## 目标结构

`Shell` 持有控件树和会话状态：

```rust
struct Shell {
    app: AppUi,
    state: ShellState,
    input: InputState,
    theme: Theme,
}

struct ShellState {
    commands: Vec<Request>,
    pending: Vec<(RequestId, PendingKind)>,
    catalog: Vec<ContentPackInfo>, // 全局，保持在 Shell
    presets: Vec<PresetInfo>,      // 全局，保持在 Shell
    dialog: Option<DialogRequest>,
    now_millis: u64,
    read_only: bool,
}
```

控件树只有标签宿主和模态框：

```rust
#[derive(Widget)]
#[ui(ctx = ShellState, layout = stack, render = manual)]
struct AppUi {
    #[ui(widget)]
    tabs: TabHost<GamePage>,
    #[ui(widget)]
    modal: DialogState,
}
```

`GamePage` 由 `ScreenState` 改名，仍然是一个普通控件枚举：

```rust
#[derive(Widget)]
#[ui(ctx = ShellState, render = manual)]
enum GamePage {
    Welcome(Center<Panel<WelcomePage>>),
    Game(GameScreen),
}
```

`GameScreen` 是文档数据和该文档控件树的唯一所有者。它手写 `Render`，所以 derive 跳过生成的渲染实现：

```rust
#[derive(Widget)]
#[ui(ctx = ShellState, layout = column, render = manual)]
struct GameScreen {
    // 文档数据：普通字段，绝不标记 #[ui(widget)]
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

    // 文档自己的控件；toolbar/middle 需要文档数据，跨到 GameRenderContext
    #[ui(widget, ctx_map = GameRenderContext::new)]
    toolbar: Toolbar,
    #[ui(widget, flex = 1.0, ctx_map = GameRenderContext::new)]
    middle: GameMiddle,
    #[ui(widget)]
    bottom: LogPanel,
    #[ui(widget)]
    status: StatusBar,
}
```

`DocId` 放在 `GameScreen`，不再放在标签项里：页面不再搬进搬出，标签身份和屏幕身份始终一致。`GameScreen` 的数据字段都不是 widget 字段；标签条只测量/绘制 `TabHost` 自己的标题与关闭控件，不会把整个游戏界面排进标签条。

## TabHost 的职责与 API

`modules/ui/src/tab.rs` 新增两个类型。`TabHost<T>` 只依赖 `ccineud-util` 和 ui 自己的控件词汇，不知道 client、文档或 `DocId`。

```rust
pub struct Tab<T> {
    /// 标签条上的标题。
    pub title: String,
    /// 是否显示关闭控件；欢迎标签为 false。
    pub closeable: bool,
    /// 页面内容。
    pub content: T,
    /// 标签条中的矩形，layout 填写。
    rect: Rect,
    /// 关闭控件的矩形，不可关闭时为空。
    close_rect: Rect,
}

pub struct TabHost<T> {
    tabs: Vec<Tab<T>>,
    active: Option<usize>,
    /// 输入阶段选中的标签；下一次 begin_frame 生效。
    pending_active: Option<usize>,
    /// 输入阶段点击的关闭控件；由应用取走。
    close_requested: Option<usize>,
    /// 父容器分配的矩形。
    rect: Rect,
}
```

`Tab<T>` 的矩形由 `TabHost` 自己填写，所以构造函数是唯一的创建入口：

```rust
impl<T> Tab<T> {
    pub fn new(title: impl Into<String>, closeable: bool, content: T) -> Tab<T>;
}
```

公开操作只覆盖标签宿主自己的逻辑：

```rust
impl<T> TabHost<T> {
    pub fn new() -> Self;
    pub fn tabs(&self) -> &[Tab<T>];
    pub fn tabs_mut(&mut self) -> &mut [Tab<T>];
    pub fn tab(&self, index: usize) -> Option<&Tab<T>>;
    pub fn active(&self) -> Option<&Tab<T>>;
    pub fn active_content(&self) -> Option<&T>;
    /// 追加标签；宿主为空时顺带激活它。返回新标签的下标。
    pub fn push(&mut self, tab: Tab<T>) -> usize;
    /// 立即激活，用于 NewDocument 这类帧外操作；越界忽略。
    pub fn activate(&mut self, index: usize);
    /// 移除标签；若移除的是活动页，优先选同位置的下一个，否则前一个。
    pub fn remove(&mut self, index: usize) -> Option<Tab<T>>;
    /// 应用输入阶段排队的标签点击。Shell 在每帧 measure 之前调用。
    pub fn begin_frame(&mut self);
    /// 取走本帧的关闭请求；TabHost 不自行移除标签。
    pub fn take_close_request(&mut self) -> Option<usize>;
}
```

`TabHost` 自己实现 `Measure`、`Layout`、`Render<R: Painter>`、`HitTest`、`Focus`、`Click<C>` 和 `Input<C>`：

- `measure` 报告标签条和活动页的期望尺寸；`stretchable` 在两个轴上都为 `true`，因为宿主总是拿满父容器给它的矩形。
- `layout` 先算标签条（高度保持现有 26 px，以保持欢迎页卡片几何和 `minimal_frame.rs` 的断言），再计算每个 `Tab.rect`/`close_rect`，最后只布局活动页。非活动页不 measure/layout/render，但内容一直留在 `tabs` 里。
- `render` 先画标签条，再调用活动页的 `Render<R>`；标签条只使用 `Painter` 的矩形/直线/文本，不接触 `RenderApi`。
- 标签条点击只设置 `pending_active`；关闭控件点击只设置 `close_requested`，不转发给页面。点击落在页面区域时转发给活动页的 content。
- `Input` 只转发给活动页。
- `begin_frame` 在 index 仍有效时把 `pending_active` 应用到 `active`，然后清空它；无效 index 直接丢弃。这样标签切换在输入阶段不会改变本帧的布局/命中目标，和原来的“延迟一帧”语义一致，但状态完全在 `TabHost` 内部。
- `remove` 负责活动页回退：删掉活动标签时选同位置的下一个，没有下一个则选前一个；删掉活动标签之前的标签时活动索引减一；没有标签时 `active = None`。它同时修正/清空 `pending_active` 和 `close_requested` 中受下标移动影响的项。

`Shell::new` 创建欢迎标签：

```rust
let mut tabs = TabHost::new();
tabs.push(Tab::new(
    "欢迎",
    false,
    GamePage::Welcome(welcome_page(&theme)),
));
tabs.activate(0);
```

`TabHost` 不把“欢迎标签必须第一且不可关闭”写死；这是 client 创建标签时的选择。欢迎标签永远保留，因此 `remove` 只需处理游戏标签。

## GamePage、GameScreen 与文档查找

`GamePage` 负责页面级的只读入口：

```rust
impl GamePage {
    fn doc(&self) -> Option<DocId>;
    fn tab_title(&self) -> String;
}
```

- `doc`：欢迎页返回 `None`，游戏页返回 `GameScreen.doc`。
- `tab_title`：欢迎页返回固定标题；游戏页返回 `GameScreen::tab_title()`（标题加 dirty 星号）。

`Shell` 不再有活动文档字段，也不需要“挂载/未挂载”两套查找路径。按文档找页面就是扫描标签：

```rust
fn game(&self, doc: DocId) -> Option<&GameScreen>;
fn game_mut(&mut self, doc: DocId) -> Option<&mut GameScreen>;
fn tab_index(&self, doc: DocId) -> Option<usize>;
```

这比原来的 `doc_game`/`mounted_doc` 简单：活动页和非活动页是同一种状态，服务器消息无论先于还是晚于标签切换到达，都能找到对应 `GameScreen`。

`DocumentUpdate::Meta` 更新 `GameScreen.title/path/dirty`；`Shell` 在帧内的 `sync_pages` 里比较 `GamePage::tab_title()` 和 `Tab.title`，只有变化时才改写标签标题，避免每帧覆盖按钮按压状态。`sync_pages` 同时遍历所有标签，对每个 `GameScreen` 调用 `sync(resources, read_only)`，同步 palette 按钮、工具栏 enabled、状态栏 path 和日志行；它从不移动页面，也没有“只同步活动页”的特判。

## Render 泛化与 surface 内联

### Render trait

`Render` 不再接收固定的 `RenderCtx`，而是对渲染器泛型：

```rust
pub trait Render<R: ?Sized> {
    fn render(&self, theme: &Theme, renderer: &mut R);
}
```

- `Theme` 仍然来自 `ccineud_ui::paint`，作为独立参数传入。
- `R` 是渲染器。ui 的控件只需要 `R: Painter`；客户端的视图 surface 需要 `R = dyn RenderApi`。
- `R: ?Sized` 允许 `dyn RenderApi` 作为渲染器，这正是内联 surface 的关键。

ui 的控件和容器统一写成：

```rust
impl<R: Painter> Render<R> for Button { ... }
impl<R: Painter, T: Render<R>> Render<R> for Row<T> { ... }
```

`Vec`、`Option`、`Box`、元组、`Panel`、`Center`、`Dialog`、`Stack` 和所有叶子控件都按同样方式改。`Painter` 仍是 ui 的绘制接口，继续继承 `TextMetrics`。

`WidgetBase` 不再包含 `Render`，因为 `Render` 现在带渲染器参数：

```rust
pub trait WidgetBase: Measure + Layout + HitTest + Focus {}
impl<T: Measure + Layout + HitTest + Focus> WidgetBase for T {}

pub trait Widget<R: Painter, C>:
    WidgetBase + Render<R> + Click<C> + Input<C>
{
}

impl<R: Painter, C, T> Widget<R, C> for T where
    T: WidgetBase + Render<R> + Click<C> + Input<C>
{
}
```

原来写 `Widget<C>` 的地方改成 `Widget<R, C>`，或者只约束实际需要的 `Click<C>`/`Input<C>`。`Shell::route` 只需要事件 trait，不受影响。

### derive 的 Render 实现

`#[derive(Widget)]` 默认生成：

```rust
impl<R: Painter> Render<R> for T
where
    /* 每个 widget 字段 */: Render<R>,
{
    fn render(&self, theme: &Theme, renderer: &mut R) {
        // 按字段顺序调用 Render::render(theme, renderer)
    }
}
```

`R` 需要作为 derive 生成的额外泛型参数；如果类型本身已有同名泛型，使用内部的新名字。枚举的每个变体同样按绑定字段生成。

`#[ui(render = manual)]`：跳过生成的 `Render` 实现，由类型自己写。`GameScreen`、`GamePage`、`AppUi` 都使用它，因为它们要针对客户端的具体渲染器 `HostPainter` 实现 `Render`。其余 widget 继续用默认的 `impl<R: Painter> Render<R>`。

`Render` 的字段约束随渲染器一起变化：`Field: Render<R>`，不是 `Field: Render`。`Measure`/`Layout`/`HitTest`/`Focus`/`Click`/`Input` 的生成不受影响。

### 客户端渲染器

ui 不知道 `RenderApi`，所以客户端提供一个同时满足两种渲染器的适配器：

```rust
pub struct HostPainter<'a, H: RenderApi> {
    api: &'a mut H,
    viewport: Rect,
    resources: &'a Resources,
    /// 当前是否存在有效的 UI 屏幕变换/深度状态。
    ui_valid: bool,
}

impl<'a, H: RenderApi> HostPainter<'a, H> {
    pub fn new(api: &'a mut H, viewport: Rect, resources: &'a Resources) -> Self;

    /// 返回资源包引用，生命周期是渲染器自身的 `'a`，不是 `&self` 的借用。
    pub fn resources(&self) -> &'a Resources {
        self.resources
    }
}
```

- `HostPainter` 实现 `Painter`，供 ui 控件绘制矩形、直线和文本。
- `HostPainter` 实现 `RenderApi`，转发 `clear`/`set_transform`/`set_depth_test`/`draw`/`draw_text`，供视图 surface 绘制。
- `HostPainter::new` 先设置 UI 的 `screen_transform(viewport)` 并关闭深度。
- `Painter` 的每个绘制方法在绘制前调用 `ensure_ui()`；`RenderApi::set_transform`/`set_depth_test` 把 `ui_valid` 置为 false。这样视图画完后，下一个 UI 控件会自动恢复屏幕变换和深度状态，不需要旧的 `SurfaceDrawer` 在回调后手工恢复。
- `HostPainter::resources` 的返回生命周期写成 `'a` 而不是 `&self` 的生命周期。这一点很关键：`GameScreen` 可以先拷出 `&'a Resources`，再可变借用同一个 `HostPainter` 画视图，不会触发“不可变借用尚未结束”的错误。若把返回类型写成 `&Resources`（隐含绑定 `&self`），就画不了。
- UI 状态恢复是渲染器自己的职责，不是 `GameScreen` 的职责；多个 `TabHost`、多个视图连续绘制时都成立。

### GameScreen、GamePage 与 AppUi 的 Render

客户端页面只针对具体的 `HostPainter` 渲染，不要求任意 `R: Painter`：

```rust
impl<'a, H: RenderApi> Render<HostPainter<'a, H>> for GameScreen {
    fn render(&self, theme: &Theme, renderer: &mut HostPainter<'a, H>) {
        self.toolbar.render(theme, renderer);
        self.middle.render(theme, renderer);
        self.bottom.render(theme, renderer);
        self.status.render(theme, renderer);

        // 拷贝出 'a 生命周期的资源引用，之后才能可变借用 renderer。
        let resources = renderer.resources();
        let surface = ViewSurface {
            screen: self,
            rect: self.middle.view.rect,
            resources,
        };
        Render::<dyn RenderApi>::render(&surface, theme, renderer);
    }
}
```

`GamePage` 和 `AppUi` 同样手写具体渲染器：

```rust
impl<'a, H: RenderApi> Render<HostPainter<'a, H>> for GamePage {
    fn render(&self, theme: &Theme, renderer: &mut HostPainter<'a, H>) {
        match self {
            GamePage::Welcome(page) => page.render(theme, renderer),
            GamePage::Game(screen) => screen.render(theme, renderer),
        }
    }
}

impl<'a, H: RenderApi> Render<HostPainter<'a, H>> for AppUi {
    fn render(&self, theme: &Theme, renderer: &mut HostPainter<'a, H>) {
        self.tabs.render(theme, renderer);
        self.modal.render(theme, renderer);
    }
}
```

`TabHost<GamePage>` 仍然用通用的 `impl<R: Painter, T: Render<R>> Render<R>`；当 `R = HostPainter<'a, H>` 时，`GamePage` 的具体实现满足 `T: Render<R>`。`GameMiddle`、`Toolbar`、`BuildPanel`、`Inspector`、`DialogState` 等只使用 `R: Painter`，默认 derive 的 `Render` 就足够。

### ViewPane 与 ViewSurface

`ViewPane` 退化为只占布局位置的控件：

```rust
pub struct ViewPane {
    /// 父容器分配的中央视图矩形。
    pub rect: Rect,
}

impl<R: Painter> Render<R> for ViewPane {
    fn render(&self, _theme: &Theme, _renderer: &mut R) {}
}
```

它不再保存 `ViewKind`，也不再发布 surface id；`GameScreen` 自己知道当前 `view.kind`，并在渲染时用 `ViewPane.rect` 画视图。`ViewPane` 的 `Measure`/`Layout`/`HitTest`/`Focus`/`Click`/`Input` 保留；`Click`/`Input` 仍是 no-op，指针路由仍不搬进控件树。

客户端 surface 是一个短生命周期的渲染适配器：

```rust
struct ViewSurface<'a, 'b> {
    screen: &'a GameScreen,
    rect: Rect,
    resources: &'b Resources,
}

impl Render<dyn RenderApi> for ViewSurface<'_, '_> {
    fn render(&self, _theme: &Theme, renderer: &mut dyn RenderApi) {
        let document = ViewDocument {
            world: &self.screen.world,
            ids: &self.screen.ids,
            frame: self.screen.frame.as_ref(),
            diagnostics: &self.screen.diagnostics,
        };
        self.screen.view.render(
            self.screen.view.kind,
            renderer,
            self.rect,
            document,
            self.resources,
        );
    }
}
```

`GameScreen` 先渲染自己的控件，再用 `middle.view.rect` 构造 `ViewSurface`，把它当作 `Render<dyn RenderApi>` 调用。`ViewSurface` 只借用 `GameScreen` 和资源包，不复制文档状态；视图画完后的 UI 状态由 `HostPainter` 的 `ensure_ui` 恢复。

### 多个 TabHost 与多个视图

旧的 `SurfaceId` 是全局命名空间：`ViewKind::Map`/`Schematic` 映射到固定 id，`SurfaceDrawer` 再凭 id 找数据。两个 `TabHost` 同时需要 surface 时，id 会冲突，drawer 也无法知道该取哪个页面的数据。

新结构没有这个问题：

- 每个 `GameScreen` 只画自己的 `ViewSurface`，不存在跨页面的 surface 查找。
- 同一棵树里的多个 `TabHost` 各自渲染活动页；每个活动 `GameScreen` 在自己的 `render` 里画自己的视图，互不共享 id。
- 同一页面以后要同时显示地图和单线图时，为每个 pane 构造一个 `ViewSurface`，依次用 `Render<dyn RenderApi>` 画即可；不需要注册/解析 id。
- 非活动页不渲染，因此不会画不可见的视图。

### 资源与渲染器约束

`ViewState::render` 需要 `Resources`。`Render<R>` 的签名只有 `theme` 和 `renderer`，所以 `GameScreen` 通过 `HostPainter::resources()` 取资源，再把它存进短生命周期的 `ViewSurface`。返回 `&'a Resources` 的方法签名让资源引用独立于 `&mut HostPainter` 的借用；这是把“取资源”和“画视图”放在同一次渲染调用里的关键。

`GamePage` 和 `AppUi` 不需要额外的渲染器 bound；它们直接为 `HostPainter<'a, H>` 手写 `Render`，把具体渲染器一路传到 `GameScreen`。`TabHost<T>` 不感知 client 的 `HostPainter` 或 `RenderApi`，只在 `T: Render<R>` 时实现 `Render<R>`，因此 ui crate 保持独立。

## GameRenderContext 与 ctx_map

游戏控件需要同时访问文档数据和会话状态。给 `GameScreen` 的每个控件都传 `&mut ShellState` 不够，因为它们在 handler 里拿不到所属 `GameScreen`；给每个控件都加一个 `GameScreen` 字段又会重复状态。`ui-macro` 增加字段级 `ctx_map`：父控件把自己的 context 映射成子控件声明的 context，只影响事件分派。

```rust
struct GameRenderContext<'a, 'b> {
    shell: &'a mut ShellState,
    screen: &'b mut GameScreen,
}

impl<'a, 'b> GameRenderContext<'a, 'b> {
    fn new(shell: &'a mut ShellState, screen: &'b mut GameScreen) -> Self {
        GameRenderContext { shell, screen }
    }
}
```

上下文只在一次 `on_click`/`on_input` 调用期间存在，不存进控件。`Render` 也不接收应用 context，所以 `ctx_map` 和渲染是两条独立的路径：`Render<R>` 只负责用渲染器画，`ctx_map` 只负责在事件分派时换 context。

`GameMiddle` 和它下面的控件使用该 context：

```rust
#[derive(Widget)]
#[ui(ctx = GameRenderContext<'_, '_>, layout = row, align = center)]
struct GameMiddle {
    #[ui(widget)]
    left: BuildPanel,
    /// Takes every pixel the side panels leave.
    #[ui(widget, flex = 1.0)]
    view: ViewPane,
    #[ui(widget)]
    right: Inspector,
}
```

`Toolbar`、`BuildPanel`、`Inspector` 的 `#[ui(ctx = ...)]` 也改为 `GameRenderContext<'_, '_>`。`GameScreen` 的 `toolbar` 和 `middle` 字段用 `ctx_map = GameRenderContext::new`；`bottom`/`status` 不处理事件，继续用 `ShellState`，它们的文本由 `GameScreen::sync` 推送。

`Toolbar::on_save` 直接在上下文里排队请求，`BuildPanel::on_select`/`on_palette` 直接改 `ctx.screen.view`：

```rust
impl Toolbar {
    fn on_save(&mut self, ctx: &mut GameRenderContext<'_, '_>, _event: &ClickEvent) {
        if ctx.shell.read_only {
            return;
        }
        ctx.shell.commands.push(Request::Save {
            doc: ctx.screen.doc,
            path: None,
        });
    }
}
```

这样 `ShellState` 不再需要 `active`，也不需要 `GameAction` 队列和“输入结束后由 Shell 应用到活动屏幕”的第二步。

### ui-macro 的 ctx_map 展开

字段属性新增一种形式：

```rust
#[ui(widget, ctx_map = Path)]
```

语义：

- `Path` 是表达式路径，宏生成 `Path(ctx, self)` 调用，返回子控件声明的 context。
- 只有当字段被命中并需要向子控件分派 `Click`/`Input` 时才构造映射 context；未命中的字段不构造。
- `ctx_map` 只适用于结构体字段，不能用于枚举变体字段（枚举变体本来也不支持 handler）；`ctx_map` 隐含 `widget`。
- 子控件仍然用自己的 `#[ui(ctx = T)]` 实现 `Click<T>`/`Input<T>`，宏不需要知道 `T` 的名字，调用处由 `Path` 的返回类型推断。

`GameScreen::middle` 的 `on_click` 大致展开为：

```rust
if HitTest::hit_test(&self.middle, event.position) {
    let mut middle = ::core::mem::take(&mut self.middle);
    {
        let mut mapped = GameRenderContext::new(ctx, self);
        Click::on_click(&mut middle, &mut mapped, event);
    }
    self.middle = middle;
    return;
}
```

`on_input` 同样先取出字段、构造映射 context、分派、再放回。这里有两个额外要求：

- **字段类型必须实现 `Default`。** 映射上下文需要 `&mut self`，同时又要把被分派的子字段从 `self` 里移出来，才能通过借用检查。`Toolbar`/`GameMiddle` 需要手写 `Default`；它们只用于占位，不携带文档数据。也可以改用“数据字段拆借”的方案，但那要求 `ctx_map` 指定数据投影，语法和宏复杂度更高，本轮不采用。
- **`ctx` 类型带生命周期时，`#[ui(ctx = ...)]` 必须写出 `'_`。** 例如 `#[ui(ctx = GameRenderContext<'_, '_>)]`。Rust 允许 `impl Click<GameRenderContext<'_, '_>> for GameMiddle`，匿名的 `'_` 在 impl 头里就是新的生命周期参数；写成裸的 `GameRenderContext` 会触发 E0726。宏应把 `'_` 原样保留，并给出清晰错误提示，而不是尝试猜测生命周期个数。

映射字段的 where 约束也要调整：不能再要求 `Field: Click<父级 Context>`，否则 `Toolbar`/`GameMiddle` 不满足。宏对映射字段只保留 `HitTest` 这类与 context 无关的约束，让具体调用点检查 `Field: Click<子级 Context>`。由于 `ctx_map` 的调用处可以推断子 context 类型，这要求父类型在 derive 时是具体的（本轮所有使用点都是非泛型的 `GameScreen`）；如果以后要在泛型结构体上用，需要再引入显式的子 context 类型参数，不在本轮范围。

## 关键决策

**TabHost 拥有标签状态，Shell 只增删页面。** `active`、`pending_active`、`close_requested`、标签条布局、活动页回退都在 `TabHost` 内。`Shell` 不再写 `state.active`，不再检查“哪个标签的 `game == None`”，也不再在帧边界搬运 `GameScreen`。`NewDocument` 只做 `push` + `activate`，`CloseDocument` 只做 `remove`。

**标签点击延迟一帧。** `TabHost::on_click` 只写 `pending_active`；`Shell::frame` 在 `sync_pages` 和 measure 之前调用 `begin_frame`。这样输入阶段内布局、命中、渲染始终针对同一个活动页；下一帧才换页。`NewDocument`/`CloseDocument` 是帧外消息，直接 `activate`/`remove`，没有待处理状态。

**关闭是请求，不是立即移除。** 关闭控件只写 `close_requested`；`Shell` 在输入结束后取走它，向 session 排 `WorkspaceCommand::CloseDocument { doc }`，标签等权威 `CloseDocument` 到达后再由 `remove` 删除。只读时 `Shell` 忽略该请求，`sync_pages` 同时把游戏标签的 `closeable` 设为 `false`。

**GamePage 与 GameScreen 分离。** `GamePage` 是 `TabHost` 的元素，负责欢迎页/游戏页的分派；`GameScreen` 是文档数据和游戏控件。`DocId` 属于 `GameScreen`，标签项不再重复保存文档身份。这样删除 `TabEntry` 后，标签逻辑和文档逻辑没有交叉字段。

**渲染器泛型化，surface 内联。** `Render<R>` 让控件声明自己需要的渲染器。ui 控件统一 `R: Painter`；客户端 `ViewSurface` 用 `R = dyn RenderApi`；`GameScreen` 是唯一同时认识 `Painter` 和 `RenderApi` 的页面，手写 `Render` 把两者接起来。全局 `SurfaceId`/`SurfaceDrawer` 删除，多个 `TabHost` 和多个 pane 不再共享命名空间。

**GameScreen、GamePage、AppUi 手写 Render。** `GameScreen` 先渲染 toolbar/middle/bottom/status，再用 `middle.view.rect` 和 `self.view` 构造 `ViewSurface` 内联画视图。`GamePage`/`AppUi` 直接把同一个 `HostPainter` 传给子控件。三者的其他 trait 仍由 derive 生成；`#[ui(render = manual)]` 只跳过 `Render`。`TabHost` 在 ui 中保持 client 无关。

**palette、title/path/dirty 留在 GameScreen。** 行为包在 `World` 内不可变，palette 在 `GameScreen::new` 时从 `world.behavior_pack().element_def` 生成一次。`tab_title` 从 `title + dirty` 派生；`Tab.title` 只是 UI 副本，由 `sync_pages` 在变化时更新。`path` 显示在状态栏。

**视图数据用借用参数包传递。** 删除 `ClientDocumentPart` 后，view 仍需要 `world`/`ids`/`frame`/`diagnostics`；在 `view/mod.rs` 定义只在调用期间构造的借用包，避免 8–9 个参数：

```rust
/// 一次绘制/命中所需的只读文档数据；从所属 GameScreen 临时借用，不存储。
pub struct ViewDocument<'a> {
    pub world: &'a World,
    pub ids: &'a DocumentIds,
    pub frame: Option<&'a Frame>,
    pub diagnostics: &'a [DiagnosticWire],
}
```

`ViewState::input`、`ViewState::render`、`map::render`、`schematic::render`、`hit::pick` 改为接收 `ViewDocument<'_>`。它不是文档状态容器，状态仍然只在 `GameScreen` 中。

**视图输入本轮不搬进控件树。** `ctx_map` 给工具栏和建造面板提供了文档上下文；`ViewPane` 仍然只占布局位置，指针输入路由留到视图实现那一轮。这样本轮不需要把 `Resources`/`InputState` 塞进 `GameRenderContext`，也不会在标签重构里顺带改视图输入状态机。

**文档路径暂时仍不可达。** `view::map::render`、`view::schematic::render`、`view::hit::pick` 和 `workspace::apply_world_update` 仍是 `todo!()`。如果现在让文档消息走通并在第一帧绘制活动游戏标签，就会命中视图的 `todo!()`。因此本轮保留 `Client::main_loop` 对文档消息的现有拦截；`Shell::on_server_message` 的文档分支完整实现并由单元测试直接调用，等视图和世界镜像落地后删除拦截即可启用。

## 逐文件改动

`modules/ui/src/widget.rs`

- `Render` 改为 `Render<R: ?Sized>`，删除 `RenderCtx`。
- `WidgetBase` 去掉 `Render`；新增 `Widget<R: Painter, C>` 别名。
- 文档更新：`Render` 的渲染器参数、`WidgetBase` 与 `Widget` 的区别。

`modules/ui/src/paint.rs`

- 删除 `SurfaceId` 和 `Painter::surface`；`Painter` 只剩 `rect`/`line`/`text`，继续继承 `TextMetrics`。
- 更新模块文档，删掉“surface 由 host 解析”的段落。

`modules/ui/src/controls.rs`、`modules/ui/src/container.rs`、`modules/ui/src/seq.rs`

- 所有 `Render` 实现改为 `impl<R: Painter> Render<R>`（容器带 `T: Render<R>`）。
- `Render` 方法签名改为 `fn render(&self, theme: &Theme, renderer: &mut R)`。
- 删除对 `RenderCtx` 的引用。

`modules/ui/src/lib.rs`

- 导出 `Render`，不再导出 `RenderCtx`、`SurfaceId`；不新增 `pub use`。
- 更新 crate 文档：渲染器泛型、无全局 surface。

`modules/ui/src/tab.rs`

- 新增 `Tab<T>`、`TabHost<T>` 和上面的公开操作。
- `Render<R: Painter>`：画标签条，再调用活动页的 `Render<R>`；不接触 `RenderApi`。
- 手写 `Measure`/`Layout`/`HitTest`/`Focus`/`Click<C>`/`Input<C>`。
- 标签条高度保持 26 px；标签宽度由标题文本测量 + 内边距 + 关闭控件宽度决定；`layout` 保存每个标签和关闭控件的矩形。
- 活动标签用 `theme.accent` 做轻量标识；不做拖动/重排。
- 测试：空宿主、push/activate、延迟选择、关闭请求、活动页回退、只布局/渲染活动页、点击标签不转发给页面、点击页面转发给活动页。

`modules/ui-macros/src/lib.rs`

- `Render` 生成改为带 fresh 渲染器泛型 `impl<R: Painter> Render<R> for T where Field: Render<R>`。
- 类型属性新增 `render = manual`（跳过生成的 `Render`）；其余 trait 照常生成。
- 更新 `Widget<C>` 相关文档为 `Widget<R, C>`；不影响 `ctx_map` 生成的事件分派。
- `ctx_map`：字段属性解析、`uses_events`、映射字段的 where 约束、`click_check`/`input_call` 的 `mem::take` 展开、生命周期 `'_` 处理，均按“GameRenderContext 与 ctx_map”一节实现。
- 测试：结构体字段接受 `ctx_map`、枚举变体字段拒绝、带生命周期的 context 能展开、展开结果包含 `mem::take`；默认 `Render` 生成带 `R: Painter`；`render = manual` 不生成 `Render`。

`modules/client/src/shell.rs`

- 删除 `TabBar`、`TabEntry`、`ScreenState`、`Activation`、`GameAction`。
- `AppUi` 改为 `tabs: TabHost<GamePage>` + `modal`；删除 `ShellBody`。
- `AppUi`、`GamePage`、`GameScreen` 都加 `#[ui(render = manual)]`，分别手写 `Render<HostPainter<'_, H>>`。
- `ShellState` 删除 `active`、`views`、`palette`、`pending_active`、`actions`。
- 新增 `GamePage`（`ScreenState` 改名）与 `GameScreen` 的数据字段、`DocId`。
- `welcome_screen` 改为 `welcome_page(theme) -> Center<Panel<WelcomePage>>`，由 `GamePage::Welcome` 包装。
- 新增 `GameRenderContext`；`Toolbar`/`GameMiddle`/`BuildPanel`/`Inspector` 的 ctx 改为 `GameRenderContext<'_, '_>`，`Toolbar`/`GameMiddle` 手写 `Default`。
- `GameScreen::new(doc, world, title, path, dirty) -> GameScreen`：
  - 从行为包生成 palette；
  - 构造 `Toolbar`、`GameMiddle`（`BuildPanel` 的 palette 按钮按定义生成）、`LogPanel`、`StatusBar`；
  - `ViewState::new()`、`ViewPane { rect: Rect::EMPTY }`；
  - `ids: DocumentIds::new()`、`frame: None`、`diagnostics: Vec::new()`。
- `GameScreen::sync(&mut self, resources: &Resources, read_only: bool)`：
  - 同步 palette 按钮数量/文案（资源缺失时用稳定 key 兜底）与 `enabled`；
  - 同步工具栏按钮 enabled、状态栏 path、日志行。
  - 不再同步 `middle.view.kind`；`ViewPane` 没有 kind。
- `GameScreen::tab_title(&self) -> String`：`title` + dirty 标记。
- `GameScreen::apply_delta(&mut self, delta: DocumentDelta) -> Result<(), ApplyError>`：
  - `World(update)` → `workspace::apply_world_update(&mut self.world, &mut self.ids, update)`；
  - `Meta { title, path, dirty }` → 更新字段；
  - `Sim(sim)` → `self.world.data.sim = sim`。
- 手写 `impl<'a, H: RenderApi> Render<HostPainter<'a, H>> for GameScreen`：按顺序渲染 `toolbar`/`middle`/`bottom`/`status`，然后用 `ViewSurface` 内联画视图。
- 手写 `impl<'a, H: RenderApi> Render<HostPainter<'a, H>> for GamePage` 和 `AppUi`：前者匹配欢迎页/游戏页，后者依次渲染 `tabs` 和 `modal`。
- 新增 `ViewSurface<'a, 'b>`，实现 `Render<dyn RenderApi>`，只持有 `&GameScreen`、`rect`、`&Resources`。
- `GamePage` 的 `doc`/`tab_title`；不再有 `draw_surface`。
- 新增私有辅助：
  - `game`、`game_mut`、`tab_index`；
  - `sync_pages`（遍历 `TabHost`，同步每个 `GameScreen` 和 `Tab.title/closeable`）。
  - 不再有 `mounted_doc`/`mount_active`/`doc_game`/`sync_documents`。
- `Toolbar::on_save` 用 `ctx.screen.doc` 排 `Request::Save`；`on_save_as` 排对话框；`on_toggle_view` 改 `ctx.screen.view.kind`。
- `BuildPanel::on_select`/`on_place`/`on_palette` 直接改 `ctx.screen.view.tool`，`Palette(index)` 从 `ctx.screen.palette` 解析。
- `Shell::on_server_message` 返回 `Result<(), ApplyError>`：
  - `ContentCatalog`/`PresetList` 仍更新 Shell 全局状态；`Fatal` 走 `on_failure`；
  - `NewDocument`：拒绝重复 doc；`World::new(behavior)` 后安装 `terrain`/`sim`；创建 `GameScreen`，`TabHost::push(Tab::new(title, true, GamePage::Game(game)))`，再 `activate` 新下标；
  - `DocumentUpdate`：`game_mut(doc)` 后 `apply_delta`；
  - `CloseDocument`：`tab_index(doc)` 后 `tabs.remove(index)`；未知 doc 返回 `UnknownDocument`；
  - `Frame`/`Diagnostics`：写入对应 `GameScreen`；
  - 未知文档返回 `UnknownDocument`。
- `Shell::frame`：
  1. 处理输入/时钟、对话框关闭；
  2. `self.app.tabs.begin_frame()`；
  3. `sync_pages(resources)`（可能更新标签标题/关闭态，但不移动页面）；
  4. `self.app.measure` / `self.app.layout(window)`（只有活动页被布局）；
  5. 发送事件前命令；
  6. 按模态状态把输入分派给 `self.app.modal` 或 `self.app`（`TabHost` 自己处理标签点击并转发活动页）；
  7. 取走 `close_requested`，非只读时按对应 doc 排 `WorkspaceCommand::CloseDocument`，并按现有 `send_commands` 逻辑登记 `PendingKind::Close`；
  8. 发送事件后命令；
  9. 非空视口：清屏，构造 `HostPainter::new(host, window, resources)`，调用 `self.app.render(&self.theme, &mut painter)`。视图在树内由活动 `GameScreen` 自己画，不再有单独的 surface pass。
- 删除 `ActiveView`、`TabSurfaces`、`GamePage::draw_surface` 及所有手工查找活动文档/`ViewState` 的代码。
- `on_connected`/`on_disconnected`/`on_failure`：重置/只读逻辑不变；`on_connected` 重置时整个 `TabHost` 和所有 `GameScreen` 一起丢弃。
- 更新模块、`GamePage`、`GameScreen`、`TabHost` 使用点的注释，明确“活动页在 TabHost 内”“页面从不搬进搬出”“视图由 GameScreen 内联渲染”。

`modules/client/src/gfx.rs`

- 删除 `SurfaceDrawer`；`HostPainter` 不再持有 `surfaces`。
- `HostPainter::new(api, viewport, resources)`；字段增加 `resources` 和 `ui_valid`。
- `HostPainter` 实现 `Painter`、`RenderApi`：
  - `Painter` 方法先 `ensure_ui()`，再走 `api`；
  - `RenderApi::set_transform`/`set_depth_test` 把 `ui_valid` 置 false；`draw`/`draw_text`/`clear` 转发；
  - `ensure_ui` 重新设置 `screen_transform(viewport)` 并关闭深度。
- `HostPainter::resources(&self) -> &'a Resources` 返回带渲染器生命周期 `'a` 的引用，而不是绑定 `&self` 的引用；这是 `GameScreen` 先取资源、再可变借用渲染器画视图的前提。
- 删除 `surface` 相关的测试，新增“视图绘制后 UI 状态被恢复”和“HostPainter 可直接作为 RenderApi”的测试。

`modules/client/src/view/mod.rs`、`map.rs`、`schematic.rs`、`hit.rs`

- 删除对 `crate::document::ClientDocumentPart` 的依赖。
- 新增 `ViewDocument<'a>` 借用参数包。
- `ViewPane` 只保留 `rect`，删除 `kind`；`Render<R: Painter>` 是 no-op；`ViewKind` 删除 `surface_id`/`from_surface_id`。
- 更新签名：

```rust
ViewState::input(&mut self, viewport, events, input, document: ViewDocument<'_>, resources) -> Vec<ViewAction>
ViewState::render(&self, kind, host, viewport, document: ViewDocument<'_>, resources)
map::render(host, viewport, view, document, resources)
schematic::render(host, viewport, view, document, resources)
hit::pick(view, viewport, document, resources, pos)
```

- 实现 `ViewCamera::new` 和 `ViewState::new`，因为 `GameScreen::new` 需要实例化它们；其余相机/绘制/命中仍是 TODO。
- 更新 `ViewPane` 注释：每个文档的 `GameScreen` 拥有自己的 pane；pane 只占布局位置，视图由 `GameScreen` 在渲染中间栏之后内联绘制。

`modules/client/src/lib.rs`

- 删除 `pub mod document;` 和 `workspace: ClientWorkspace` 字段。
- `Client::new` 只创建 session、resources、shell、viewport。
- `Client::main_loop` 保留对 `NewDocument | DocumentUpdate | CloseDocument | Frame | Diagnostics` 的拦截和 `on_failure`，更新注释：镜像和视图仍是 TODO，文档路径由 shell 单测覆盖。
- 其余消息调用新的 `Shell::on_server_message(message) -> Result<(), ApplyError>`；返回 `Err` 时 `on_failure` 并停止本帧消息处理。
- `Shell::frame` 调用去掉 `workspace` 参数。
- 更新 crate 文档：不再有 “mirrored workspace”，改为每个文档的 `GameScreen` 挂在 `TabHost` 里。

`modules/client/src/document.rs`

- 删除整个文件；`ClientDocumentPart` 的字段并入 `GameScreen`。

`modules/client/src/workspace.rs`

- 不再出现 `ClientWorkspace`；模块只做权威 `WorldUpdate` 到本地副本的镜像。
- 函数改为：

```rust
pub fn apply_world_update(
    world: &mut World,
    ids: &mut DocumentIds,
    update: WorldUpdate,
) -> Result<(), ApplyError>
```

- `ApplyError` 去掉 `NotDocumentMessage`；保留 `DuplicateDocument`/`UnknownDocument` 供 Shell 路由使用，以及 `UnknownObject`/`StaleIdentity`/`World`/`Terrain`/`Invariant`。
- `apply_world_update` 本轮仍是 `todo!()`，由 `GameScreen::apply_delta` 调用；`Client` 拦截保证运行时不可达。
- 更新模块文档：客户端没有 workspace 类型，每个文档的 `World` 和 `DocumentIds` 在 `GameScreen` 中。

`modules/client/src/session.rs`

- 仅更新注释中的 “workspace” 为文档/镜像概念，不改协议或 API。

`modules/client/tests`

- `minimal_frame.rs` 的欢迎页/空视口/连接流程保持语义；`Client::main_loop` 的渲染路径改为 `AppUi::render(theme, HostPainter)`。
- `widget_ui.rs` 的 local stub 控件改为 `impl<R: Painter> Render<R>`；如果用到 `Widget<C>`，改成 `Widget<R, C>`。
- 新增多 `TabHost` 渲染测试：两个 `TabHost` 各挂一个带 surface 的测试页，各自的内联视图都被画到自己的区域，不依赖全局 id。

## 边界情况与失败模式

- 重复 `NewDocument`、未知 doc 的 `DocumentUpdate`/`CloseDocument`/`Frame`/`Diagnostics`：返回 `ApplyError`，由 `Client` 进入只读并停止本帧。
- 关闭活动文档：`TabHost::remove` 按同位置下一个、否则前一个回退；欢迎标签一直在，所以最坏回到欢迎页。页面内容不需要先切到 `Welcome` 再挂载。
- 关闭非活动文档：只移除对应 `Tab`；若其下标小于活动下标，`TabHost` 自动把活动索引减一。
- 标签点击到已关闭文档：`pending_active` 只存 index；`begin_frame` 发现越界就丢弃，保留当前活动页。
- 消息在标签切换后到达：`game`/`game_mut` 扫描所有标签，不依赖活动页，消息顺序不影响归属。
- 只读状态：关闭控件隐藏且关闭请求被忽略；工具栏/建造面板按钮 `sync` 为 disabled，handler 也检查 `read_only`；标签切换仍可用。
- 资源包缺少某元素的元数据/本地化：palette 按钮回退到稳定 key，不 panic。
- 零尺寸视口：照常 measure/layout（标签条和页面矩形为 0），跳过 clear/render；不触发视图 TODO。
- 文档消息在运行时仍被 `Client` 拦截：不会因为新的 `GamePage` 路径而让 `view`/`apply_world_update` 的 TODO 变得可达。
- `TabHost` 为空（理论上只有测试会构造）：`active = None`，measure 为零，不渲染；client 永远至少有一个欢迎标签。
- `ctx_map` 字段被分派期间，该字段在父结构里是 `Default` 占位值；handler 不应读取 `ctx.screen.toolbar`/`ctx.screen.middle` 自身。当前 handler 只读其他数据字段，不违反这一点。
- 视图渲染后、后续 UI 绘制前，`HostPainter` 的 `ui_valid == false`；下一个 `Painter` 方法恢复屏幕变换和深度。多个 `TabHost`、多个视图连续绘制时不会把视图的镜头状态泄漏给控件。
- 多个 `TabHost`：每个活动页只画自己的 `ViewSurface`，不共享 `SurfaceId`；不再存在“id 属于哪个页面”的歧义。
- 同一 `GameScreen` 多个视图：每个 pane 各构造一个 `ViewSurface`，按顺序调用 `Render<dyn RenderApi>`；渲染器状态由 `HostPainter` 在 UI 绘制前恢复。

## 测试

`modules/ui` 的渲染与 `TabHost` 测试：

- 一个 `TestPainter` 实现 `Painter`；`Button`/`Label`/`Row`/`Panel`/`Center` 的 `Render<TestPainter>` 产生预期图元。
- `TabHost` 的 `Render<TestPainter>` 只渲染活动页，标签条先于页面。
- 空宿主 measure 为零、`active == None`；`push` 首个标签自动激活。
- `begin_frame` 应用 `pending_active`；越界 index 被丢弃。
- 关闭控件点击只写 `close_requested`，不删除标签。
- 删除活动标签选同位置下一个，否则前一个；删除活动标签之前的标签会使活动索引减一。
- 标签条点击不转发给页面；页面区域点击转发给活动页。
- measure/layout 只布局活动页，非活动页保留内容且未被重排。
- 标签条高度、欢迎页内容矩形保持现有 26 px 的几何。

`modules/ui-macros` 的展开测试：

- 默认 `Render` 生成 `impl<R: Painter> Render<R>`，每个 widget 字段约束为 `Render<R>`。
- `#[ui(render = manual)]` 不生成 `Render` impl，但其他 trait 仍生成。
- 结构体字段接受 `#[ui(ctx_map = Path)]`；枚举变体字段拒绝 `ctx_map`。
- `#[ui(ctx = D<'_, '_>)]` 能生成可编译的 impl。
- 展开结果包含 `::core::mem::take`，且映射分派只发生在事件路径。

`modules/client` 的渲染与 shell 测试：

- `HostPainter` 同时作为 `Painter` 和 `RenderApi` 可用；视图绘制后下一次 `Painter::rect` 会恢复屏幕变换/深度。
- `ViewSurface`/`GameScreen::render` 的端到端测试要等 `ViewState::render` 落地；本轮只做类型级验证（`ViewSurface: Render<dyn RenderApi>`、`GameScreen: Render<HostPainter>`）和 `HostPainter` 的 `RenderApi` 转发/状态恢复测试。
- 多个 `TabHost` 用普通 `Render<TestPainter>` 内容验证各自的标签条与活动页互不干扰；同一帧不会共享渲染状态。
- 空 `BehaviorPack` 构造的 `NewDocument` 创建标签：`GameScreen.world.data.terrain/sim`、`title/path/dirty`、`ids`、`palette` 正确，active 指向该标签。
- 两个文档切换：页面内容不移动，切换后一帧活动页变化，`Meta`/`Sim`/`Frame`/`Diagnostics` 写各自文档互不影响。
- 重复 `NewDocument` 返回 `DuplicateDocument`。
- 关闭活动/非活动文档：标签移除、活动索引正确回退；未知 doc 返回 `UnknownDocument`。
- `TabHost` 的 `pending_active` 生效且延迟一帧；关闭请求被取走后生成 `CloseDocument`。
- `Toolbar::on_save` 通过 `GameRenderContext` 取到 `GameScreen.doc` 并排 `Request::Save`；`BuildPanel` 的 palette 动作改的是所属 `GameScreen.view`。
- `sync_pages` 更新活动/非活动标签标题、关闭态和 palette 文案；空 `Resources` 安全执行，只读时按钮禁用。
- 现有 `minimal_frame.rs`/`widget_ui.rs` 更新到新 `Render` 签名后继续通过。

验收命令：

```text
cargo test -p ccineud-ui
cargo test -p ccineud-ui-macros
cargo test -p ccineud-client
cargo check --workspace --all-targets
cargo clippy -p ccineud-ui -p ccineud-ui-macros -p ccineud-client --all-targets
cargo fmt --check
```

可选 wasm 检查：`cargo check -p ccineud-wasm --target wasm32-unknown-unknown`。

## 文档与提交

- 更新 `doc/implementations.md`：
  - 客户端不再持有 `Workspace<...>`，每个文档由 `TabHost<GamePage>` 中的 `GameScreen` 表示；
  - 活动页由 `TabHost` 管理，页面从不搬进搬出；
  - 渲染改为 `Render<R>`，视图由 `GameScreen` 内联绘制，不再有 `SurfaceId`/`SurfaceDrawer`；
  - `catalog`/`presets` 是会话级；
  - 文档消息仍在 `Client` 拦截，剩余 TODO 位置更新为 `workspace::apply_world_update` 和视图模块。
- 更新 `doc/client-game-basic-rendering.md` 中与新结构冲突的段落：模块边界、每帧流水线、shell 状态同步、文件级改动、阶段 B；把“共享 GameScreen”改为“每个文档一个 GameScreen，由 TabHost 挂活动页”。
- 全部通过后按仓库历史风格提交一次，例如：`client: render game surfaces through the widget tree`。

## 明确不做

- 不实现 `workspace::apply_world_update` 的世界更新镜像（保持 `todo!()`）。
- 不实现地图/单线图投影、绘制和命中（保持 `todo!()`），因此不解除 `Client` 的文档消息拦截。
- 不把 `ViewState::input` 的指针路由搬进 `ViewPane`；本轮只处理标签和控件事件。
- 不保留 `SurfaceId`/`SurfaceDrawer`/`TabSurfaces` 兼容层，也不引入全局 surface 注册表。
- 不把应用 context 塞进 `Render<R>`；`Render` 只有 `theme` 和渲染器，`GameRenderContext` 继续只用于事件分派。
- 不实现保存/另存为/打开/新建对话框及其表单控件；`on_save_as` 和欢迎页按钮保持现状。
- 不做标签拖动/重排、标签滚动和复杂的标签视觉设计；`TabHost` 只做活动标识。
- 不修改 `ccineud-common`、`ccineud-main`、`ccineud-ui` 的宿主缝或协议；`modules/ui` 只新增 `tab.rs`，`modules/ui-macros` 只新增 `ctx_map` 和 `render = manual` 两个属性并调整默认 `Render` 生成。
