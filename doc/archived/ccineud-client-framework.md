# 客户端与 UI crate 代码框架

## 目标与验收

建立平台无关的 `ccineud-client`、`ccineud-ui` 与 `ccineud-ui-macros` 代码框架：`Client::main_loop` 接收一批 `ClientEvent` 和 `ClientHost`，完成协议收发、世界镜像、视图输入、控件 UI 与一帧渲染。代码框架阶段函数体留 `todo!()`，本文件先固定静态 UI 类型、trait 与 derive 宏契约；实现后工作区必须能编译。

验收标准：

- `cargo check --workspace` 通过；既有 390 个测试不受影响。
- `modules/client`、`modules/ui` 与 `modules/ui-macros` 无 `unsafe`、`Rc`、`Arc`、`Cell`、`RefCell`。
- 依赖方向单向：client 不依赖 `ccineud-core`，不启用 `ccineud-common` 的 `content` feature；`ccineud-ui` 只依赖 `ccineud-util`；`ccineud-ui-macros` 只使用编译期宏库。
- 3D 正交地图、单线图通过 `ClientHost` 提供的类 OpenGL 接口绘制；控件 UI 只通过 `ccineud_ui::Painter` 绘制，由 `HostPainter` 适配到 `RenderApi`。
- UI 是由具体类型组成的静态树：trait 表示测量/布局/渲染/命中/事件能力，`#[derive(Widget)]` 生成基础 impl 和编译期事件分派；`Box<dyn Widget<C>>`/`Vec<Box<dyn Widget<C>>>` 承载动态节点。
- `ccineud-ui` 不定义应用上下文类型：`Click<C>`/`Input<C>` 的 `C` 由上层应用提供、无任何 bound，handler 通过 `&mut C` 修改应用数据。
- 每个子模块只依赖相邻层，不出现 shell/view/session 互相调用 `tick` 或共享可变全局状态；view/session/document/workspace 不导入 `ccineud-ui`。

## 命名与明确假设

- 客户端 crate 包名 `ccineud-client`，目录 `modules/client/`。
- UI crate 包名 `ccineud-ui`，目录 `modules/ui/`；它只依赖 `ccineud-util`。
- UI proc macro crate 包名 `ccineud-ui-macros`，目录 `modules/ui-macros/`；它不依赖任何 ccineud crate。
- 用 `ccineud-client` 取代文档中的 `ccineud-render` 名称；角色描述可保留“渲染端/前端”，但 crate 与目录统一为 client。
- 客户端一次只维护一条到 main 的连接；多连接不在首版范围。
- `Client` 不分配 `DocId`/`ObjId`，只绑定 main 发来的身份。
- `Client::main_loop` 是“一次显示帧”，不像 `Game::main_loop` 那样按 tps 调度 tick；宿主决定何时调用，客户端从不请求帧。时钟事件只更新时间，控件在自己的 `Layout` 里推进动画。
- UI 是具体类型树；`#[derive(Widget)]` 生成 Measure/Layout/Render/HitTest/Focus 和 `Click<C>`/`Input<C>` 分派；`Box<dyn Widget<C>>`/`Vec<Box<dyn Widget<C>>>` 承载动态节点。
- 事件 handler 是父节点上的方法，拿 `&mut self` 和 `&mut C`；`C` 是上层应用传入的上下文，UI 不施加任何约束，handler 直接借它修改应用数据。父节点生成的 `on_click` 默认先调用 target 的 `on_click`，再调用父级 handler；背景 handler 标在最外层拥有背景区域的 struct 上。
- UI crate 不定义命令队列、剪贴板、时钟等上下文类型；应用把需要的数据放进自己的 `C`（client 用 `ShellState`）。
- 派生结构体是透明组合节点，宏不添加字段；布局状态只存在叶子和需要 rect 的容器；`title` 属于 `Dialog<T>` 容器，不是内容 struct 的字段。
- 渲染控件时不限制控件的渲染范围：布局规则一般应保证子控件不会渲染出父控件的范围，但真的越界也不会被裁剪。`RenderApi` 不提供 scissor，`Painter` 也没有 clip 栈。
- `Vec<T>` 直接实现所有 trait；动态结构用 `Vec`/`Option`/`enum`/`Box<dyn Widget<C>>`。
- 本轮只修订本文件，不创建 crate、不改 Cargo；crate 创建与实现按本文件后续执行。
- 共享叶子类型在 `ccineud-util`：`Scalar`、`Vec2<T>`、`Rect`、`Rgba` 在 `ccineud_util::math`，`InputEvent`、`Modifiers`、`PointerButton`、`Key` 在 `ccineud_util::input`。`Vec3`、`Aabb`、`Transform`、`SchematicPlacement` 属于 `ccineud-common::math`。
- `gfx` 的顶点与文本锚点使用四维射影坐标 `Vec4<f32>`，视图与宿主使用列主序 `Mat4`；这两个是渲染词汇，定义在 `client::gfx`，不放进 `ccineud-util`。`ccineud-common::math::Transform` 是世界放置变换，与裁剪空间的 `Mat4` 不是一回事。
- 运行时 crate 不引入外部依赖；`ccineud-ui-macros` 使用 `proc-macro2`/`quote`/`syn`，只在编译期生效。

## 工作区与 Cargo 变更

`Cargo.toml`：

- 在 `members` 加入 `modules/client`、`modules/ui`、`modules/ui-macros`。
- 其余 workspace 配置不动。

`modules/client/Cargo.toml`：

- `crate-type = ["rlib", "cdylib"]`。
- 依赖 `ccineud-common`（不启用 `content`）、`ccineud-util`、`ccineud-ui`、`ccineud-ui-macros`。
- 不依赖 `ccineud-core`、`ccineud-main`。

`modules/ui/Cargo.toml`：

- 默认 `rlib`，不增加 `cdylib`。
- 唯一依赖 `ccineud-util = { path = "../util" }`；不引入外部依赖。
- 不依赖 `ccineud-client`、`ccineud-common`、`ccineud-core`、`ccineud-main`，也不依赖 `ccineud-ui-macros`。

`modules/ui-macros/Cargo.toml`：

- `[lib] proc-macro = true`。
- 依赖 `proc-macro2`、`quote`、`syn`（启用 `full`）；这些只在编译期使用，不进入 client 运行时或 wasm 产物。
- 不依赖任何 ccineud crate；它只生成 `::ccineud_ui::...` 的 token，由使用方的依赖提供 `ccineud-ui`。

`modules/util/Cargo.toml` 与 `modules/common/Cargo.toml` 不新增依赖：

- util 提供 `math`、`input` 模块；common 的 `math` 只含 `Vec3`、`Aabb`、`Transform`、`SchematicPlacement`。

## 模块划分与耦合方向

`ccineud-client`：

```text
lib.rs (Client)
├── host        ClientHost, ClientEvent, CursorIcon
├── gfx         RenderApi, HostPainter, Vec4, Mat4, screen_transform, Viewport, Vertex, TextRun, TextAlign
├── input       InputState（重导出 util 的 InputEvent/Key/Modifiers/PointerButton）
├── session     Session, Request, SessionError          → common::proto
├── document    ClientDocumentPart, ClientDocument       → common::world/proto
├── workspace   apply(ServerToClient), ApplyError        → document, common
├── resources   Resources                                → common::registry
├── view        ViewState, ViewCamera, Hit, ViewAction   → gfx, input, document, resources, common::world
└── shell       Shell, AppUi, ShellState, frame pipeline  → 以上全部 + session + ccineud-ui
```

`ccineud-ui`：

```text
lib.rs
├── paint       Painter, TextMetrics, Theme, Size
├── input       ClickEvent, Click<C>, Input<C>
├── widget      Measure/Layout/Render/HitTest/Focus/Widget<C> traits
├── controls    Label, Button, TextInput, Checkbox, Select, RadioGroup, Slider
├── container   Row, Columns, Dialog, Region, Stack
└── seq         tuple/Vec/Box/Option impls, IndexedEvents
```

`ccineud-ui-macros` 是独立的 proc-macro crate，为使用方的类型生成 `ccineud-ui` trait 的 impl 和事件分派；它不进入运行时依赖图。

约束：

- `ccineud-ui` 只依赖 `ccineud-util`；它不知道 `ClientHost`、`gfx::RenderApi`、协议或世界。
- client 的 `gfx` 依赖 `ccineud-ui`，由 `HostPainter` 实现 `ccineud_ui::Painter`；ui 不反向依赖 gfx。
- `view` 不知道 UI 的控件/布局、`session`、协议；只读 `World`/`ClientDocumentPart`/`Resources`，编辑意图以 `ViewAction`（本地 `Id`）返回。输入事件由 `crate::input` 重导出 util 类型，view 不导入 `ccineud-ui`。
- `workspace` 只做协议镜像，不知道渲染、UI、输入。
- `session` 只做连接、握手、编解码、请求 id 分配，不知道 workspace 和 UI。
- `shell` 是表现层组合根，负责 `AppUi` 的布局/事件路由，并把 `ViewAction` 与 `ShellState::commands` 转成 `Request`。
- `Client` 只负责事件路由、帧顺序和持有成员，不实现业务。

## `lib.rs`：`Client`

```rust
pub struct Client {
    session: Session,
    workspace: ClientWorkspace,
    resources: Resources,
    shell: Shell,
    viewport: Viewport,
}

impl Client {
    pub fn new(resources: ResourcePack) -> Client;
    pub fn set_limits(&mut self, limits: PacketLimits);
    pub fn set_resource_pack(&mut self, pack: ResourcePack);
    pub fn main_loop<H: ClientHost>(&mut self, host: &mut H, events: Vec<ClientEvent>);
}
```

`main_loop` 的固定顺序：

1. 扫描控制事件：`Resized` 更新 `viewport`；`Connected` 清空镜像 workspace、把 shell 重置回只有欢迎标签的起始状态并清空对话框/在途请求、重置 input；`Disconnected` 通知 shell 进入只读/断开状态；`Clock` 更新时间，供下一次 layout 推进控件动画。
2. `session.on_events(&events)` 解码协议消息；解码失败时 `shell.on_failure(..)`，本帧继续渲染。
3. 逐条路由 `ServerToClient`：
   - `NewDocument`、`DocumentUpdate`、`CloseDocument`、`Frame`、`Diagnostics` → `workspace::apply`；
   - 其余（`Welcome`、`ContentCatalog`、`PresetList`、`CommandResult`、`Saved`、`OpenFailed`、`Fatal`、`Pong`）→ `shell.on_server_message`。
   - workspace 一旦返回 `ApplyError`，标记为协议分叉、`shell.on_failure(..)` 并停止应用本帧后续文档消息。
4. `host.begin_frame(viewport)`。
5. `shell.frame(host, viewport, &events, &workspace, &resources, &mut session)`：输入、视图渲染、UI 渲染、发出请求。
6. `host.end_frame()`。
7. `session.take_outbox()` 非空时 `host.send(&outbox)`。

不缓存事件批次，不做 tps 调度；宿主每帧调用一次即可。客户端不请求下一帧：动画是控件自己的状态，`shell.frame` 每次调用都跑 measure/layout，没有时钟推进时动画停在上次的值。

## `host.rs` 与 `gfx.rs`

`ClientHost` 是平台缝，`ccineud-lib` 实现；client 不直接读时钟、文件、socket，也不创建线程。`gfx` 中的 `Vec2`/`Rect`/`Rgba` 统一来自 `ccineud_util::math`；`Vec4<f32>`、列主序 `Mat4`、`screen_transform` 与 `TextAlign` 是渲染词汇，留在 `gfx`。渲染 API 不定义相机，调用方用 `Mat4` 描述变换。

```rust
pub trait ClientHost: RenderApi + ccineud_ui::TextMetrics {
    fn begin_frame(&mut self, viewport: Viewport);
    fn end_frame(&mut self);
    fn send(&mut self, frame: &[u8]);
    fn set_cursor(&mut self, cursor: CursorIcon);
}
```

宿主决定何时跑下一帧，`ClientHost` 没有请求重绘的入口；客户端被动执行 `main_loop`。

`RenderApi` 是类 OpenGL 的立即式绘制子集：不做相机、纹理、着色器、状态机命名；后端可替换为 Canvas2D 或 WebGL2。`ClientHost` 同时实现 `ccineud_ui::TextMetrics`：`MeasureCtx`/`LayoutCtx` 的文字度量与 `HostPainter` 的转发都来自宿主。

```rust
#[derive(Copy, Clone, Debug)]
pub struct Vec4<T> {
    pub x: T,
    pub y: T,
    pub z: T,
    pub w: T,
}

#[derive(Copy, Clone, Debug)]
pub struct Mat4 {
    pub cols: [Vec4<f32>; 4],
}

impl<T> Vec4<T> {
    pub const fn new(x: T, y: T, z: T, w: T) -> Vec4<T>;
}

impl Vec4<f32> {
    pub const fn point(x: f32, y: f32, z: f32) -> Vec4<f32>;
}

impl Mat4 {
    pub const IDENTITY: Mat4;
    pub fn mul(self, rhs: Mat4) -> Mat4;
    pub fn transform(self, v: Vec4<f32>) -> Vec4<f32>;
}

pub trait RenderApi {
    fn clear(&mut self, color: Rgba);
    fn set_transform(&mut self, transform: &Mat4);
    fn set_depth_test(&mut self, enabled: bool);
    fn draw(&mut self, primitive: Primitive, vertices: &[Vertex]);
    fn draw_text(&mut self, text: &TextRun<'_>);
}

pub fn screen_transform(viewport: Rect) -> Mat4;
```

- `Vec4` 是四维齐次坐标，`Vec4::point` 取 w=1；`Mat4` 是列主序 4×4 矩阵（`cols[i]` 是第 i 列），`transform` 计算 `m × v`。
- `Primitive::{Triangles, Lines}`；`Vertex { pos: Vec4<f32>, color: Rgba }`，顶点按非索引批次提交；粗线由调用方拆成四边形。
- `RenderApi::set_transform` 指定后续 `draw`/`draw_text` 的当前空间 → 裁剪空间矩阵：后端计算 `m × pos`，再按 `w` 做齐次除法。裁剪空间为 x,y ∈ [-1,1]、y 向上、z ∈ [-1,1]（GLSL/WebGL 约定），深度测试比较 `z/w`；`w <= 0` 或坐标非有限的顶点不绘制。矩阵只影响坐标，不影响颜色与字号。
- `TextRun { pos: Vec4<f32>, text: &str, size: f32, color: Rgba, align: TextAlign }`：矩阵只变换锚点，`size` 始终是屏幕逻辑像素，`align` 在屏幕空间按字号生效；宿主只负责字形光栅化。
- `screen_transform(viewport: Rect)` 把逻辑像素矩形（左上原点、y 向下、z=0）映到裁剪空间；3D/单线图标签先投影到屏幕再用它绘制，控件 UI 也用它。
- `RenderApi` 没有裁剪矩形（不提供 scissor）：绘制范围只由顶点坐标与 viewport 决定，UI 不做裁剪。布局规则一般能保证子控件落在父控件范围内，越界也照常绘制、不被裁剪。
- `Painter` 定义在 `ccineud-ui`：`rect`、`line`、`text`；`text` 左对齐，不接收 `TextAlign`。`HostPainter<'a, H>` 实现 `ccineud_ui::Painter`，内部用 `screen_transform` 设置屏幕矩阵、关闭深度；UI 不直接接触 `RenderApi`。
- `Viewport { width, height, scale }` 为逻辑像素；DPI 由宿主处理。

`ClientEvent`：

```rust
pub enum ClientEvent {
    Connected,
    Disconnected,
    Message { frame: Box<[u8]> },
    Clock { now_millis: u64 },
    Input(InputEvent),
    Resized(Viewport),
}
```

`InputEvent`（PointerMoved/PointerButton/PointerLeft/Wheel/Key/Text）、`Modifiers`、`PointerButton`、`Key` 定义在 `ccineud-util::input`；`input.rs` 只重导出它们并定义 `InputState`。`InputState` 保存当前指针位置、按键、修饰键和是否在窗口内；`Shell` 每帧更新一次，view 读它，UI 只从事件流读取边沿。

## `session.rs`

```rust
pub enum Request {
    ListPresets { pack: Box<str> },
    OpenDocument { path: Box<str> },
    Command(WorkspaceCommand),
    Save { doc: DocId, path: Option<Box<str>> },
}

pub enum SessionError {
    NotConnected,
    Protocol(&'static str),
    Decode(ChannelError),
    Outbox(ChannelError),
}

enum SessionState {
    Closed,
    Handshaking,
    Ready,
}

pub struct Session {
    state: SessionState,
    limits: PacketLimits,
    channel: ChannelBuffer,
    next_request: RequestId,
}

impl Session {
    pub fn new(limits: PacketLimits) -> Session;
    pub fn set_limits(&mut self, limits: PacketLimits);
    pub fn on_events(&mut self, events: &[ClientEvent]) -> Result<Vec<ServerToClient>, SessionError>;
    pub fn issue(&mut self, request: Request) -> Result<RequestId, SessionError>;
    pub fn is_ready(&self) -> bool;
    pub fn take_outbox(&mut self) -> Vec<u8>;
}
```

- `state` 是连接阶段：`new` 返回 `Closed`；`Connected` 进入 `Handshaking`，重建 `ChannelBuffer`、清零 `next_request` 并写出 `Hello { protocol_version: PROTOCOL_VERSION }`；`Welcome` 后进入 `Ready`；`Disconnected` 与任何错误进入 `Closed`。
- `limits` 保存 `PacketLimits`；`set_limits` 只覆盖配置，下一次 `Connected` 重建 `ChannelBuffer` 时生效，避免中途改限破坏分包状态。
- `channel` 是 `common::proto::buffer::ChannelBuffer`，同时承担入站分包解码（`on_data::<ServerToClient>`）与出站编码累积；`take_outbox` 直接转发给它，一帧的连续字节流交给 `host.send`。
- `next_request` 是请求 id 计数器：`issue` 用当前值发请求并自增，`Connected` 时归零；`NotConnected`/`Closed` 状态下 `issue` 返回 `NotConnected`。
- `on_events` 只处理 `Connected`/`Disconnected`/`Message`，其余事件（输入、时钟、resize）原样跳过。
- 未握手前收到业务消息为 `Protocol` 错误（`Handshaking` 只接受 `Welcome`）。
- `issue` 只构造 `ClientToServer` 并写 outbox，返回 `RequestId`；不跟踪回复，回复由 shell 按 id 匹配。

## `document.rs` 与 `workspace.rs`

```rust
pub struct ClientDocumentPart {
    pub ids: DocumentIds,
    pub frame: Option<Frame>,
    pub diagnostics: Vec<DiagnosticWire>,
}

pub type ClientDocument = Document<ClientDocumentPart>;
pub type ClientWorkspace = Workspace<ClientDocumentPart>;

pub enum ApplyError {
    NotDocumentMessage,
    DuplicateDocument(DocId),
    UnknownDocument(DocId),
    UnknownObject(ObjRef),
    StaleIdentity(ObjRef),
    World(WorldError),
    Terrain(TerrainError),
    Invariant,
}

pub fn apply(workspace: &mut ClientWorkspace, message: ServerToClient) -> Result<(), ApplyError>;
```

- `NewDocument`：用 `World::new(behavior)` 建镜像，安装 `terrain`/`sim`，插入 `Document { shared, extra: ClientDocumentPart::new() }`。
- `DocumentUpdate`：`Meta`/`Sim` 改 shared；`World(WorldUpdate)` 逐变体应用，`New*` 先 `is_fresh` 再 `bind`，编辑类先 `resolve`；解析失败返回 `StaleIdentity`/`UnknownObject`。
- `CloseDocument`：移除文档；`Frame`/`Diagnostics`：替换 `extra` 中的帧/诊断；未知文档的过期帧忽略，不视为分叉。
- 客户端不分配身份、不做事务回滚；顺序流是唯一同步机制，分叉即致命错误并停止后续应用。
- `view` 只读 `ClientDocumentPart`，不反向写入。

## `resources.rs`

```rust
pub struct Resources {
    pack: ResourcePack,
}

impl Resources {
    pub fn new(pack: ResourcePack) -> Resources;
    pub fn replace(&mut self, pack: ResourcePack);
    pub fn text(&self, key: &RegistryKey<L10nKey>) -> Option<&str>;
    pub fn element_meta(&self, key: &str) -> Option<&ElementMeta>;
    pub fn symbol(&self, key: &str) -> Option<&OneLineSymbolDef>;
    pub fn model(&self, key: &str) -> Option<&Model3DDef>;
}
```

- `pack` 保存当前 `ResourcePack`（`l10n`/`element_meta`/`symbol`/`model` 四张表）；`new`/`replace` 整体替换，不做增量更新。
- 查询方法只是按稳定键在对应表里 `resolve` 并返回借用：`text` 查 `l10n`，`element_meta`/`symbol`/`model` 用元素定义的稳定键查三张表；不复制条目，也不缓存解析出的 `RegistryId`。
- 返回的引用只在下一次 `replace` 前有效，view 只在本次渲染中使用，不跨帧保存借用。
- 资源按行为定义的稳定键绑定：view 用 `world.behavior_pack().element_def.key_of(proto)` 找到键，再查 `symbol`/`model`/`element_meta`。缺失资源回退到稳定键或跳过图元，不 panic。

## `view/`

```rust
pub enum ViewKind { Map, Schematic }

pub enum Tool {
    Select,
    Pan,
    Connect,
    PlaceElement(RegistryId<ElementDef>),
}

pub enum Selection { Element(Id<Element>), Line(Id<Line>) }

pub enum Hit {
    Element(Id<Element>),
    ElementPort(ElementPortRef),
    Line(Id<Line>),
    Terrain(TilePos),
}

pub enum ViewAction {
    MoveElementOnMap { element: Id<Element>, transform: Transform },
    MoveElementInSchematic { element: Id<Element>, placement: SchematicPlacement },
    SetLineSchematic { line: Id<Line>, bends: Vec<Vec2<f32>> },
    Connect { from: ElementPortRef, to: ElementPortRef },
    PlaceElement {
        proto: RegistryId<ElementDef>,
        transform: Transform,
        schematic: SchematicPlacement,
    },
}

pub struct ViewState {
    pub kind: ViewKind,
    pub map_camera: ViewCamera,
    pub schematic_camera: ViewCamera,
    pub selection: Vec<Selection>,
    pub hover: Option<Hit>,
    pub tool: Tool,
    pub draft: Option<Draft>,
}

pub enum Draft {
    MoveElement { element: Id<Element>, transform: Transform, placement: SchematicPlacement },
    Connect { from: ElementPortRef },
    BoxSelect { anchor: Vec2<f32> },
}

impl ViewState {
    pub fn new() -> ViewState;
    pub fn input(
        &mut self,
        viewport: Rect,
        events: &[InputEvent],
        input: &InputState,
        world: &World,
        document: &ClientDocumentPart,
        resources: &Resources,
    ) -> Vec<ViewAction>;
    pub fn render<H: RenderApi>(
        &self,
        host: &mut H,
        viewport: Rect,
        world: &World,
        document: &ClientDocumentPart,
        resources: &Resources,
    );
}
```

- `ViewCamera { center: Vec2<f32>, zoom: f32 }` 只是导航状态：`project`/`unproject_ground`/`pan`/`zoom_at`/`fit` 负责命中测试与平移缩放；`view_projection(viewport: Rect, basis: &Mat4) -> Mat4` 把固定视角基（地图 45° 方位、约 30° 俯角；单线图俯视）与中心/缩放组合成 world→clip 矩阵，不再产生相机对象。
- 固定视角基是 `map.rs`/`schematic.rs` 中的 `Mat4` 常量；`ViewCamera` 只保存导航状态，不持有视角基。`project`/`unproject_ground` 与 `view_projection` 接收同一个 `basis`，用同一矩阵（或其逆）做命中测试，保证绘制与命中一致。地图与单线图都只能平移/缩放，不旋转。
- `map.rs`：地形区域/地块、元件 3D 模型（`Model3DDef` 的挤出/盒/圆柱/线段）、线路端点与拐点、端子、标签、选中/悬停；标签用 `view_projection` 投影到屏幕后，以 `screen_transform` 绘制。
- `schematic.rs`：`OneLineSymbolDef` 的变体选择与 `DrawInst` 回放（路径填充/描边、圆、文本）、`Line::schematic` 路线与元件端子连接段、节点圆点、标签、LOD。
- `hit.rs`：屏幕空间命中测试与包围盒计算；地图用投影后的 bounds/端口，单线图用 `SymbolVariant::bounds` 与线段距离；选中/框选/吸附都在这里。命中与绘制共用同一个 `document`（`Frame` + 身份表），所以选中的符号变体一致。
- 文本/符号中的表达式用 `ccineud_common::expression::EvalScope` 实现：以元件参数与当前 `FrameColumn` 为 scope，求 `SymbolVariant::predicate` 与 `TextPart`；不依赖 core。
- 编辑先只改本地 `ViewState::draft`（拖动预览、移动元件、连线、框选三种进行中的手势），松手后才产出 `ViewAction` 并清空草稿；shell 再把本地 `Id` 翻译成 `ObjId` 并发出请求。
- 输入事件类型来自 `crate::input` 重导出的 util 词汇；view 不导入 `ccineud-ui`，也不依赖 UI 的控件、布局或 `Painter`。

## `ccineud-ui`：静态控件与编译期事件分派

`ccineud-ui` 是独立 crate，只依赖 `ccineud-util`：它不知道 client、协议、世界或 `RenderApi`。crate 内部按 `paint`（`Painter`/`TextMetrics`/`Theme`）、`input`（`ClickEvent`/`Click<C>`/`Input<C>`）、`widget`（基础 trait 与 `Widget<C>`）、`controls`、`container`、`seq` 划分。UI crate 不定义应用上下文类型，事件 handler 拿到的是应用自己传入的 `&mut C`。

UI 是由具体类型组成的静态树：

- 叶子和容器都是 struct，能力由 trait 表示；
- tuple/`Row`/`Columns`/`Vec` 组合静态子树；
- `Box<dyn Widget<C>>`/`Vec<Box<dyn Widget<C>>>` 承载动态节点；
- `#[derive(Widget)]` 生成基础 trait 和 `Click<C>`/`Input<C>` 分派；
- 布局状态只存在叶子和需要 chrome 的容器，派生结构体是透明组合节点。

下文的 `Vec2`/`Rect`/`Rgba` 均来自 `ccineud_util::math`；`Painter` 与 `TextMetrics` 由本 crate 定义，分别由 client 的 `HostPainter` 与宿主的字体度量实现实现。

### 基础 trait

```rust
pub struct Size { pub w: f32, pub h: f32 }

pub struct Theme {
    pub text: Rgba,
    pub panel: Rgba,
    pub accent: Rgba,
    pub font_size: f32,
}

pub enum Axis { Row, Column }

pub enum Arrangement { Row, Column, Stack }

pub struct MeasureCtx<'a> {
    pub text: &'a dyn TextMetrics,
    pub scale: f32,
    pub font_size: f32,
    pub arrangement: Arrangement,
    pub gap: f32,
}

pub struct LayoutCtx<'a> {
    pub scale: f32,
    pub text: &'a dyn TextMetrics,
    pub font_size: f32,
    pub arrangement: Arrangement,
    pub gap: f32,
    pub now_millis: u64,
}

pub struct RenderCtx<'a> {
    pub painter: &'a mut dyn Painter,
    pub theme: &'a Theme,
}

pub trait Measure {
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size;
}

pub trait Layout {
    // rect 是父级算好的最终位置；容器在这里算子控件矩形
    // 这是每帧唯一的 &mut 遍历，控件用自己的 now_millis 推进动画状态
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>);
}

pub trait Render {
    fn render(&self, cx: &mut RenderCtx<'_>);
}

pub trait HitTest {
    fn hit_test(&self, pos: Vec2<f32>) -> bool;
}

pub trait Focus {
    fn clear_focus(&mut self);
    fn is_focused(&self) -> bool;
}

pub trait WidgetBase: Measure + Layout + Render + HitTest + Focus {}
impl<T: Measure + Layout + Render + HitTest + Focus> WidgetBase for T {}

pub trait TextMetrics {
    fn measure(&self, text: &str, size: f32) -> Size;
}

pub trait Painter: TextMetrics {
    fn rect(&mut self, rect: Rect, color: Rgba);
    fn line(&mut self, from: Vec2<f32>, to: Vec2<f32>, width: f32, color: Rgba);
    fn text(&mut self, pos: Vec2<f32>, text: &str, size: f32, color: Rgba);
}
```

`Measure` 只算尺寸，`Layout` 才算位置；叶子在 `layout` 里保存 `self.rect = rect`，容器在 `layout` 里算 child rect 并调用 `child.layout(child_rect, cx)`。派生结构体不需要自己的 `rect`，除非它自己画背景/整块命中。

`Arrangement` 是「这次遍历怎么排」：tuple/`Vec` 按上下文的 arrangement/gap 排布自己，`Row`/`Columns`/`Stack` 只是把 arrangement 设好后转发给子控件。`font_size` 让度量/布局能算出与渲染一致的文字尺寸（`Select` 弹层行高、`Button` 文本高度等）；`now_millis` 只出现在 layout 上下文里，控件动画状态在 `Layout` 内推进，`Render` 只读推进后的值。

`RenderCtx` 持 `&mut dyn Painter` 和 `&Theme`；`Theme` 只含 UI 颜色与字号，地图/单线图配色仍在 `view` 内部，不引入跨层主题类型；`Theme::default()` 给出中性深色主题，`Shell` 持有一份，按需替换。`TextMetrics` 由宿主字体实现，`MeasureCtx` 与 `LayoutCtx` 用它算文本尺寸：容器在 `layout` 里重新 `measure` 子控件来分配矩形，叶子不缓存尺寸。`Painter: TextMetrics`，渲染期用 `cx.painter.measure(..)` 算居中/右对齐位置（`RenderCtx` 不另带 `text`，否则 `HostPainter` 持有 `&mut H` 时无法再借 `&H`）；`Painter::text` 仍左对齐，因此 UI 不依赖 `gfx::TextAlign`。

### 事件 trait 与上层上下文

```rust
pub struct ClickEvent {
    pub position: Vec2<f32>,
    pub button: PointerButton,
    pub modifiers: Modifiers,
}

pub trait Click<C> {
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent);
}

pub trait Input<C> {
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent);
}

pub trait Widget<C>: WidgetBase + Click<C> + Input<C> {}
impl<T, C> Widget<C> for T where T: WidgetBase + Click<C> + Input<C> {}
```

`C` 由上层应用选择，`ccineud-ui` 对它没有任何 bound：它可以是应用的状态结构体、应用自建的上下文，也可以是 `&mut AppState` 这类借用类型。UI crate 不定义命令队列、剪贴板或时钟；handler 拿 `&mut C` 直接读写应用数据，是否排队、如何分发由应用自己决定。

`Box<dyn Widget<C>>` 只要求被装箱的 widget 类型满足 trait object 默认的 `'static`，`C` 只作为 trait 参数出现。若 `C` 含生命周期（如 `&mut AppState`），含 `C` 的 trait object 类型也会带上该生命周期；需要跨帧保存动态节点时用拥有型 `C`（如 shell 的 `ShellState`）。

`C` 不能借用拥有控件树的那个结构体自身（shell 的 `C = &mut Shell` 会自引用借用）；把应用状态放成与控件树并列的字段（`Shell { app, state }`）再传 `&mut state` 即可。

`ClickEvent` 的 `Vec2`/`PointerButton`/`Modifiers` 与 `Input::on_input` 的 `InputEvent` 都来自 `ccineud-util`；UI 不重复定义输入事件枚举，也不定义应用上下文类型。

### 控件类型

```rust
pub struct Label { pub rect: Rect, pub text: String }
pub struct Button {
    pub rect: Rect,
    pub label: String,
    pub enabled: bool,
    pub pressed: bool,
}
pub struct TextInput {
    pub rect: Rect,
    pub text: String,
    pub cursor: usize,
    pub focused: bool,
}
pub struct Checkbox { pub rect: Rect, pub label: String, pub checked: bool }
pub struct Select { pub rect: Rect, pub options: Vec<Box<str>>, pub selected: usize, pub open: bool, pub popup: Rect }
pub struct RadioGroup { pub rect: Rect, pub axis: Axis, pub options: Vec<Box<str>>, pub selected: usize }
pub struct Slider { pub rect: Rect, pub label: String, pub value: f32, pub min: f32, pub max: f32, pub step: f32, pub dragging: bool }

pub struct Row<T> { pub children: T, pub gap: f32 }
pub struct Columns<T> { pub children: T, pub gap: f32 }
pub struct Dialog<T> { pub title: String, pub child: T, pub rect: Rect }
pub struct Region<T> { pub rect: Rect, pub background: Option<Rgba>, pub child: T }
pub struct Stack<T> { pub children: T }
```

- 叶子自己保存 `rect`；`Button`/`TextInput` 等实现 `HitTest`，`Label` 的 `hit_test` 返回 false（除非明确要它可点）。
- 非交互控件（如 `Label`）对任意 `C` 实现 no-op 的 `Click<C>`/`Input<C>`；派生宏因此可以对所有 `#[ui(widget)]` 字段统一生成 `target.on_click` 转发。
- `Button::on_click` 更新 `pressed` 等自身视觉状态；业务动作由父级 handler 做。`TextInput::on_click` 设置 `focused = true`；`TextInput::on_input` 处理文本和键盘。叶子控件对任意 `C` 实现事件 trait，`C` 不进入自身状态。
- 焦点由控件自身的 `focused` 状态表示，不使用全局 ID：生成的父级 `on_click` 先调用 `self.clear_focus()`，再让 target 的 `on_click` 把自己设为 focused。`Focus::is_focused` 供父级 `on_input` handler 判断；容器/`Vec`/`Box`/enum 转发。
- 事件模型：`Click<C>` 是一次按下（shell 在 `PointerButton { pressed: true }` 时合成 `ClickEvent`），`Input<C>` 收到完整的 `InputEvent` 流。派生的 `on_input` 把每个事件按声明顺序转发给所有 widget 字段，叶子自己过滤（`TextInput` 看 `focused`，`Button` 在抬起时清 `pressed`，`Slider` 看 `dragging`）；因此 `Button`/`Slider`/`Select` 不需要可聚焦。
- 每个节点的 `on_click` 都先自检命中再动作：`Row`/`Columns`/`Stack` 与 `Vec` 都是整段转发，命中判断在节点自身。
- `Select` 的 `open`/`popup` 与 `Slider` 的 `dragging` 是交互状态字段：打开时弹层在 `measure`/`layout` 里占布局空间（行高按 `font_size` 算、行数按 options.len()），命中时用 `popup.h / options.len()` 换算行号，因此弹层不会压住后续兄弟控件。
- `Dialog<T>` 的标题属于容器；内容结构体不写 `title` 字段。
- `Region<T>` 是 shell 的绝对布局单元：shell 每帧更新它的 `rect`；`Layout` 忽略父级传入的矩形，只把自己的 `rect` 交给 child，`Region` 用自己的 `rect` 命中和渲染。`Stack<T>` 给每个 child 同一个窗口矩形，常与 `Region` 搭配。
- 中央 3D/单线图不是 `Region` 的一部分：活动标签是游戏标签时，shell 先在标签栏与各面板之间的中央视图矩形里画该文档的视图，再画标签栏/面板等 `Region` 组成的控件树；欢迎标签下没有中央视图，欢迎页自己占满内容区。

### tuple、Vec、Box、Option、enum

- 序列本身就是控件：tuple 与 `Vec<T>` 直接实现 Measure/Layout/Render/HitTest/Focus/Click/Input，排布方式来自上下文的 `arrangement`/`gap`；`Row<T>`/`Columns<T>`/`Stack<T>` 只是设置 arrangement 的委托包装（分别为 Row/Column/Stack），没有独立的序列 trait。

```rust
pub trait IndexedEvents<C> {
    fn hit_index(&self, pos: Vec2<f32>) -> Option<usize>;
    fn on_click_at(&mut self, index: usize, ctx: &mut C, event: &ClickEvent);
}
```
- tuple 的 impl 由宏按 arity 1..=N 生成；tuple/`Vec` 的 `Layout` 要求元素 `Measure + Layout`（排布要尺寸）。
- 根上下文默认 `Column`/gap 0；横向用 `Row<Vec<T>>`，带 gap 的纵向用 `Columns<Vec<T>>`。`Vec<Box<dyn Widget<C>>>` 支持异构动态列表。
- `Box<T: ?Sized>` 对每个 trait 转发；`Box<dyn Widget<C>>` 因此自动满足 `Widget<C>`。
- `Option<T>` 实现所有 trait：`None` 时 measure 0、layout/render no-op、click/input 返回 false。
- `IndexedEvents<C>` 是按下标分派的点击路径：`Vec<T>`（`T: HitTest + Click<C>`）按反向顺序找命中下标并只派发给该元素，`Box` 与 `Row`/`Columns`/`Stack`/`Dialog`/`Region` 转发给 children/child。派生宏的 `path` 字段只对字段类型加 `IndexedEvents<C>` 上界并用全限定调用，所以泛型元素类型也能展开。
- `#[derive(Widget)]` 也用于 enum：unit variant no-op、单字段 tuple variant 转发、struct variant 按 `#[ui(widget)]` 字段转发；自动 `match`。

## `shell.rs`

`Shell` 持有具体的 `AppUi` 静态类型、应用状态 `ShellState`、输入状态和控件主题 `Theme`；`AppUi` 的事件上下文就是 `ShellState`。控件与 trait 来自 `ccineud_ui`，`Widget` derive 来自 `ccineud_ui_macros`。整个窗口是 tab host：欢迎标签也是普通的 `TabEntry`（`doc = None`、`close = None`），每个打开的文档一个游戏标签（`doc = Some(doc)`、`close = Some(按钮)`）；标签顺序是「欢迎标签 + `workspace.docs` 顺序」，由 shell 每帧与镜像同步。

```rust
use ccineud_ui::{Region, Row, Widget};
use ccineud_ui_macros::Widget;

pub struct Shell {
    app: AppUi,
    state: ShellState,
    input: InputState,
    /// 控件颜色与字号；measure/layout/render 三趟都用它。
    theme: Theme,
}

/// 事件上下文：应用状态，与控件树并列持有；handler 通过 `&mut ShellState` 直接改它。
struct ShellState {
    /// handler 或 `on_server_message` 排队的请求。
    commands: Vec<Request>,
    pending: Vec<(RequestId, PendingKind)>,
    /// 活动标签：活动文档；`None` 表示欢迎标签。
    active: Option<DocId>,
    views: Vec<(DocId, ViewState)>,
    /// 建造面板提供的元件定义，按按钮顺序。
    palette: Vec<RegistryId<ElementDef>>,
    catalog: Vec<ContentPackInfo>,
    presets: Vec<PresetInfo>,
    /// handler 请求打开/关闭的对话框；下一帧开头应用。
    dialog: Option<DialogRequest>,
    now_millis: u64,
    /// 连接不可用时的只读状态。
    read_only: bool,
    /// 回复已到、但镜像还没引入的新建文档；引入后再激活。
    pending_active: Option<DocId>,
}

enum PendingKind { NewDocument, Open, Save, ListPresets, Edit, Close, Frame, Simulation }

/// handler 不持有 `AppUi`，对话框的打开/关闭经这里排队。
enum DialogRequest { NewDocument, Open, SaveAs, Close }

impl Shell {
    pub fn new() -> Shell;
    pub fn on_connected(&mut self);
    pub fn on_disconnected(&mut self);
    pub fn on_failure(&mut self, message: &str);
    pub fn on_server_message(&mut self, message: ServerToClient);
    pub fn frame<H: ClientHost>(
        &mut self,
        host: &mut H,
        viewport: Viewport,
        events: &[ClientEvent],
        workspace: &ClientWorkspace,
        resources: &Resources,
        session: &mut Session,
    );
}

#[derive(Widget)]
#[ui(ctx = ShellState, layout = stack)]
struct AppUi {
    #[ui(widget)] tabs: Region<TabBar>,
    #[ui(widget)] screen: ScreenState,
    #[ui(widget)] modal: Region<DialogState>,
}

#[derive(Widget)]
#[ui(ctx = ShellState)]
enum ScreenState {
    Welcome(Region<WelcomePage>),
    Game(GameScreen),
}

#[derive(Widget)]
#[ui(ctx = ShellState, layout = row)]
struct TabBar {
    #[ui(widget)] tabs: Row<Vec<TabEntry>>,
}

#[derive(Widget)]
#[ui(ctx = ShellState, layout = row)]
struct TabEntry {
    #[ui(widget)]
    #[ui(on_click = Self::on_select)]
    title: Button,
    /// 欢迎标签为 `None`，不可关闭。
    #[ui(widget)]
    #[ui(on_click = Self::on_close)]
    close: Option<Button>,
    doc: Option<DocId>,
}

#[derive(Widget)]
#[ui(ctx = ShellState, layout = column)]
struct WelcomePage {
    #[ui(widget)] title: Label,
    #[ui(widget)]
    #[ui(on_click = Self::on_new_document)]
    new_document: Button,
    #[ui(widget)]
    #[ui(on_click = Self::on_open_document)]
    open_document: Button,
}

#[derive(Widget)]
#[ui(ctx = ShellState, layout = stack)]
struct GameScreen {
    #[ui(widget)] toolbar: Region<Toolbar>,
    #[ui(widget)] left: Region<BuildPanel>,
    #[ui(widget)] right: Region<Inspector>,
    #[ui(widget)] bottom: Region<LogPanel>,
    #[ui(widget)] status: Region<StatusBar>,
}
```

`AppUi` 是静态类型树；`Region` 的 rect 由 shell 每帧按 viewport 更新，`Stack` 布局把窗口矩形传给每个 child，`Region` 忽略这个矩形、只用自己的 rect 命中和布置 child。`TabBar`/`TabEntry`/`WelcomePage`/`GameScreen`/`Toolbar`/`BuildPanel`/`Inspector`/`LogPanel`/`StatusBar` 是 shell 私有的具体控件类型（内部用 `Row`/`Columns`/`Vec`/`Option` 等组合）。`DialogState` 是 `#[derive(Widget)]` 的 enum（`#[ui(ctx = ShellState)]`，`None`/`New`/`Open`/`SaveAs`/`Message`），每个非 `None` variant 装一个 `Dialog<表单>`：外壳 Region 由 shell 按内容尺寸居中，`Dialog` 负责标题与边框；打开/关闭对话框只切换 variant，不重建树。

`ScreenState` 是活动标签的内容：`active == None` 时是 `Welcome(Region<WelcomePage>)`，欢迎页 Region 的矩形是标签栏下方的内容区；`active == Some(doc)` 时是 `Game(GameScreen)`，它的五个 Region 由 shell 按 viewport 定位，中央 3D/单线图矩形不归任何 Region。游戏标签之间切换复用同一个 `GameScreen` 控件树，只从活动文档刷新；每文档的相机/选择/工具在 `ShellState::views`。欢迎页的「新建」「打开」按钮把 `ShellState::dialog` 设为 `NewDocument`/`Open`，由 `frame` 切到 `DialogState`。欢迎标签与游戏标签都是 `TabEntry`：`doc = None, close = None` 的欢迎标签固定在 `Vec` 首位，`frame` 从不删除它；游戏标签的关闭按钮排队 `Request::Command(WorkspaceCommand::CloseDocument { doc })`，标签在权威 `CloseDocument` 应用到镜像后才移除。

`frame` 的顺序：

1. 更新 `InputState`/`state.now_millis`；应用上一帧排队的 `state.dialog`（切换 `AppUi::modal`）；按 `workspace.docs` 同步标签栏（保证欢迎标签还在首位、增删游戏标签、刷新标题/脏标记/关闭按钮），修复 `active`（活动文档被关掉时选下一个游戏标签，没有则选上一个，再没有就回到欢迎标签；`pending_active` 存在时不回退），切换 `ScreenState` variant；按 viewport 计算各 `Region` 的 `rect` 与中央视图矩形；`pending_active` 指向的文档已在镜像中时把它设为活动标签；更新动态字段（`app.status.time.text`、`app.toolbar.save.enabled`、欢迎页入口 enabled 等）。标签增删只改 `Vec`，不重建类型。`state.palette` 与 `BuildPanel::palette` 的按钮标题按活动文档行为包的 `element_def` 槽位序刷新。
2. `app.measure`/`app.layout(window_rect)`；每帧都跑（O(节点)、无堆分配）：`Layout` 是控件动画唯一能推进的地方，上下文带 `now_millis`。
3. 先把 `state.commands` 里 `on_server_message` 排队的请求发出并清空；每个 `PointerButton { pressed: true }` 合成一个 `ClickEvent`。有打开中的 modal 时只把指针事件交给 `app.modal`；否则中央视图矩形内、且活动标签是游戏标签的指针事件交给该文档的 `ViewState::input`，其余指针事件交给 `app.on_click(&mut self.state, event)`。键盘/文本事件：modal 打开时只给 `app.modal`；否则控件树 `Focus::is_focused()` 为真时只给 `app.on_input`（不触发视图快捷键）；否则同时交给活动文档的 `ViewState::input` 和 `app.on_input`。把 `ViewState::input` 返回的 `ViewAction` 翻译成 `Request`；事件 pass 结束后再把新增的 `state.commands` 经 `session.issue` 发出，并把 `pending` 记录到 `state.pending`。
4. 渲染：`host.clear`；活动标签是游戏标签时先在中央视图矩形里画该文档的 3D/单线图；`app.render`（标签栏、欢迎页或游戏面板、对话框）。客户端不请求下一帧，宿主决定何时再调用 `frame`。

`self.app` 与 `self.state` 是 `Shell` 的不相交字段，分派事件时只借用这两者；`session`、`workspace` 在事件 pass 之后才使用，所以 handler 既不需要持有 `&mut Session`，也不会和 frame 的其余步骤抢借用。

`Shell` 的控件状态就是 `AppUi` 的字段，应用状态在 `ShellState`；handler 拿 `&mut self` 与 `&mut ShellState`，两边都可以直接改。`DialogState`/表单的值也保存在对应 struct 字段里；`on_server_message` 直接改这些字段或切 variant。

`Dialog` 内部类型（不公开）：

- `NewDocumentForm { name, pack, preset, confirm, cancel }`：由欢迎页的「新建」请求打开；包列表来自 `catalog`，预设来自 `presets`；点包列表时 `Request::ListPresets`（包未变时重复请求无害），确认时 `Command(WorkspaceCommand::NewDocument)`，取消只关对话框。
- `OpenForm { path, confirm, cancel }`：由欢迎页的「打开」请求打开；确认时 `Request::OpenDocument`。
- `SaveAsForm { path, confirm, cancel }`：由工具栏的「另存为」请求打开，确认时 `Request::Save { doc, path: Some(path) }`。
- `MessageDialog { body, close }`：致命错误、拒绝原因、打开/保存失败；标题由外层 `Dialog<MessageDialog>` 提供，`close` 为 `None` 时不可关闭。

工具栏有 `save`、`save_as`、`view` 三个按钮：另存为排队 `DialogRequest::SaveAs`，视图按钮切换活动文档的 `ViewState.kind`。建造面板的 `select`/`place` 切换工具，`palette` 的每个按钮按 `path = [..]` 取下标并以 `ShellState::palette[index]` 进入 `Tool::PlaceElement`。

handler 只拿到自己的控件节点和 `ShellState`，看不到 `AppUi`；`DialogRequest` 因此是单槽队列：`frame` 在开头取走它并设置 `AppUi::modal`（`Close` 设为 `DialogState::None`）。打开对话框因此有一帧延迟。

`PendingKind` 记录新建、打开、保存、列预设、编辑、关闭、请求帧与仿真控制；`RequestFrame`/`Simulation` 的回复没有后续动作，`on_server_message` 忽略即可。`on_server_message` 按 `RequestId` 匹配：

- `CommandResult::Applied`：新建按回复里的 `doc` 关闭对话框并记入 `pending_active`，等镜像引入该文档后再激活；关闭忽略；编辑类再发 `RequestFrame`。
- `PartiallyApplied`/`Rejected`：弹 `Message`，带 code 与英文兜底。
- `Saved`/`OpenFailed`：成功关闭对话框，失败弹 `Message`。
- `PresetList`：更新 `presets`；错误弹 `Message`。
- `Fatal`：弹不可关闭的 `Message`，禁止继续发命令。

`on_connected` 清空 `AppUi` 与 `ShellState`（标签栏回到只有欢迎标签、`active = None`、在途请求、`commands`、catalog/presets、`dialog` 等）；`on_disconnected` 关闭在途请求并显示断开状态，保留当前标签为只读。`on_failure(message)` 是会话错误与镜像分叉的入口：切到不可关闭的 `MessageDialog` 并置 `read_only`，`on_server_message` 的 `Fatal` 复用它。

## `ccineud-ui-macros`

`ccineud-ui-macros` 是独立的 proc-macro crate（目录 `modules/ui-macros/`），只依赖 `syn`/`quote`/`proc-macro2`，不依赖任何 ccineud crate。`#[derive(Widget)]` 是静态 UI 的核心：解析 struct/enum 和 `#[ui]` 属性，生成 Measure/Layout/Render/HitTest/Focus 以及 `Click<C>`/`Input<C>` 的编译期分派；`C` 由 `#[ui(ctx = T)]` 指定，derive 不给 `T` 加任何 bound。生成代码统一使用绝对路径 `::ccineud_ui::...`，由使用方（如 `ccineud-client`）提供 `ccineud-ui` 依赖。

字段属性（derive helper 只能是单段 `ui`，所以统一写成 `#[ui(...)]`）：

- `#[ui(widget)]`：子控件；参与 measure/layout/render/hit test，并自动参与事件转发。未标记字段是普通字段，derive 完全忽略。
- `#[ui(on_click = Self::handler)]`：给该子控件加父级 handler。命中时**默认先调用 `target.on_click(ctx, event)`**，再调用 `Self::handler`；target 先更新自身视觉/焦点状态。
- `#[ui(on_click = Self::handler, no_child)]`：跳过 target 的自动 `on_click`，只调用父级 handler；用于 target 的 `on_click` 也做业务、避免重复处理的场景。
- `#[ui(on_click = Self::handler, path = children[..])]`：按下标分派，用于 `Vec` 等动态列表。`path` 以被标注字段为起点，`children` 是该字段上的子集合字段；`[..]` 绑定被点中元素的下标，handler 签名变为 `fn(&mut self, ctx: &mut C, index: usize, event: &ClickEvent)`。路径只允许一个 `[..]` 且必须在末尾。展开对**字段类型**加 `ccineud_ui::seq::IndexedEvents<C>` 上界并用全限定调用（容器与 `Box` 转发到自己的子集合），不直接索引元素，所以泛型元素类型也能展开；命中时只调用被点中元素的 `on_click`，不调用字段自身的 `on_click`，再调用父级 handler。
- `#[ui(on_input = Self::handler)]`：键盘/指针 handler；每个事件先调用 target 的 `on_input`，再调用父级 handler，是否适用由 handler 自己用 `is_focused` 等状态判断。`on_input` 暂不支持 `path`。
- `#[ui(layout)]`：该字段保存结构体自己的 rect；只有结构体需要背景/整块命中时才加。它是用户显式字段，宏不添加字段。

struct/enum 属性：

- `#[ui(ctx = T)]`：`T` 是上层应用传入的事件上下文类型（即 trait 的 `C`），生成具体的 `impl Click<T>`/`Input<T>`；handler 固定签名 `fn(&mut self, ctx: &mut T, event: &ClickEvent)`（`on_input` 用 `&InputEvent`，带 `path` 的 `on_click` 在 `ctx` 与 `event` 之间多一个 `usize`）。derive 不要求 `T` 满足任何 trait，也不规定 `T` 里放什么。
- `#[ui(layout = column | row | stack, gap = ...)]`：多个 widget 字段的布局，默认 column；`stack` 用于 `Region` 的绝对布局。
- `#[ui(on_click_background = Self::on_background)]`：所有 widget target 都未命中时的 fallback。标在**最外层、真正拥有背景/空白区域的 struct** 上；不要标在内层内容 struct 或普通字段上。若背景由 `Region<T>`/`Dialog<T>` 绘制，容器需要显式的 handler 字段，或者由包含它的外层 struct 处理；泛型容器不能引用外层的 `Self::on_background`。enum 上不支持该属性。

示例：

```rust
#[derive(Widget)]
#[ui(ctx = AppState, layout = column, gap = 6.0, on_click_background = Self::on_background)]
struct Foo {
    #[ui(widget)] label: Label,
    #[ui(widget)]
    #[ui(on_click = Self::on_btn1_clicked)]
    btn1: Button,
}

#[derive(Widget)]
#[ui(ctx = AppState, layout = row)]
struct TabBar {
    #[ui(widget)]
    #[ui(on_click = Self::on_tab_clicked, path = children[..])]
    tabs: Row<Vec<Button>>,
}

impl Foo {
    fn on_btn1_clicked(&mut self, ctx: &mut AppState, event: &ClickEvent) {
        self.label.text = "clicked".into();
        self.btn1.enabled = false;
        ctx.selected = None; // 直接改应用状态
    }

    fn on_background(&mut self, ctx: &mut AppState, event: &ClickEvent) { /* ... */ }
}

impl TabBar {
    fn on_tab_clicked(&mut self, ctx: &mut AppState, index: usize, event: &ClickEvent) {
        // index 是被点中 Button 在 tabs.children 中的下标
    }
}
```

生成的 `Click<AppState>`：

```rust
impl Click<AppState> for Foo {
    fn on_click(&mut self, ctx: &mut AppState, event: &ClickEvent) {
        self.clear_focus(); // 点击先清焦点；TextInput 的 on_click 会重新设置
        // 反向字段顺序：后画的先命中
        if self.btn1.hit_test(event.position) {
            self.btn1.on_click(ctx, event);      // 默认自动调用 target
            self.on_btn1_clicked(ctx, event);    // 父级 handler
            return;
        }
        if self.label.hit_test(event.position) {
            self.label.on_click(ctx, event);
            return;
        }
        self.on_background(ctx, event);
    }
}
```

带 `path` 的字段把上面的命中检查换成按下标分派：

```rust
if let Some(index) = IndexedEvents::<AppState>::hit_index(&self.tabs, event.position) {
    IndexedEvents::<AppState>::on_click_at(&mut self.tabs, index, ctx, event); // no_child 时省略
    self.on_tab_clicked(ctx, index, event);
    return;
}
```

其他生成规则：

- `Measure`：多个 widget 字段按 `#[ui(layout)]` 求和/取最大；`column` 为高度求和、宽度取最大，`stack` 取逐元素最大；`gap` 只加在 Row/Column 的相邻字段之间。
- `Layout`：按 `#[ui(layout)]` 给 widget 字段分配 child rect 并调用它们的 `layout`；`stack` 给每个字段同一个矩形。派生结构体不保存 rect。
- 宏在 `WidgetSpec` 里保存 `layout`/`gap`（`stack` 也合法），生成的 Measure/Layout 先把 arrangement/gap 写进上下文再委托字段；tuple/`Vec` 因此能按父级的排布方式排自己。
- `Render`：按字段顺序渲染 widget 字段；普通字段不渲染。
- `HitTest`：任一 widget 字段命中即命中；没有 widget 字段时为 false。
- `Focus`：转发 `clear_focus`；`is_focused` 聚合任一 widget 字段（供 shell 判断键盘事件是否该跳过视图快捷键）。`clear_focus` 在 on_click 分派前调用。
- `Input`：按声明顺序把每个 `InputEvent` 转发给所有 widget 字段，字段带 `on_input` 时再调用父级 handler；enum 按 variant 转发。叶子自己决定是否处理该事件。
- 生成的转发一律用全限定调用（`Click::<C>::on_click(..)`、`HitTest::hit_test(..)`、`Focus::clear_focus(..)`），`Click` 的 impl 另加 `Self: Focus` 上界，因此泛型字段不会在方法解析上歧义。
- 生成的 `on_click` 在所有 target 检查之前调用 `self.clear_focus()`；TextInput 的 `on_click` 再把自己设为 focused。焦点不需要全局 focus ID。
- 带 `path` 的集合按反向顺序扫描（后画的先命中）；`no_child` 只跳过元素自身的 `on_click`，父级 handler 仍收到下标。handler 在元素的 `on_click` 之后调用，元素 handler 不应在点击时增删集合元素，否则 `index` 可能失效。
- enum：unit variant 生成 no-op/零尺寸，tuple variant 与 struct variant 只对 widget 字段转发；enum variant 字段上的 `on_click`/`on_input`/`path`/`no_child` 与 enum 上的 `on_click_background` 在展开期报错。
- 多个 handler 按字段/声明顺序反向生成命中检查；重叠时最后画的最先处理。
- target/handler 只通过字段属性声明；derive 只读取字段，不扫描 `impl` 块，所有分派都由字段顺序在编译期生成。
- 宏不添加字段；需要自身 rect 用显式 `#[ui(layout)]` 字段或 `Dialog<T>`/`Region<T>` 容器。`title` 属于 `Dialog<T>`，内容 struct 不写 `title`。
- 测试：`ccineud-ui-macros` 不 dev-depend `ccineud-ui`（保持“只依赖 util”的依赖上限）；宏 crate 自身保留解析/展开单测，端到端 derive 展开测试放在 `modules/client/tests/widget_ui.rs`，用本地 stub 控件验证分派。

## 渲染与输入管线

- 一帧内只有 `ClientHost::begin_frame` 与 `end_frame` 之间允许绘制；所有绘制最终由 `RenderApi` 完成，控件 UI 经 `ccineud_ui::Painter`/`HostPainter` 适配。
- 地图：视图的 `view_projection` 矩阵 + 深度测试；先画地形/模型/线路，再切 `screen_transform`（关闭深度）画标签和选中覆盖层。
- 单线图：俯视的 `view_projection` 矩阵 + 深度测试（或关闭）；符号/线路/节点，再切 `screen_transform`（关闭深度）画标签。
- 控件 UI：`screen_transform`、关闭深度；`HostPainter` 把 `ccineud_ui::Painter` 适配到 `RenderApi`，不做裁剪。在 view 之后绘制。UI 是静态类型树：每帧 `measure/layout`（控件动画在这一步推进）→ `on_click`/`on_input` → `render`。标签栏、面板与欢迎页的 `Region` 绝对定位；活动标签是游戏标签时先画中央 3D/单线图。
- 输入：宿主事件 → `ClientEvent::Input(ccineud-util 的 InputEvent)` → `client::input` 更新 `InputState` → view 与 shell/ui 共享事件流；UI 只从事件流读取边沿。modal 打开时指针与键盘/文本事件只给 modal；控件树有焦点时键盘/文本事件不再触发视图快捷键。协议与存档不参与 UI。
- 批处理：按材质/图元类型合并相邻 `draw` 调用；顶点是四维齐次坐标，同一批次内 `set_transform` 不变；不产生每帧对象树之外的临时几何缓存；后续可按 doc 要求加静态层/动态层缓存，但框架不预先引入。
- 后端只需要实现三角形/线段、四维齐次顶点和文本光栅化；坐标变换由 `Mat4` 与齐次除法完成；Canvas2D 与 WebGL2 共用该接口。

## 错误、边界与失败模式

- 解码失败、握手前业务消息、版本不符：session 进入关闭态，`Shell::on_failure` 弹致命消息，不再发命令；本帧继续渲染。
- `DocumentUpdate` 引用未知/过期身份、重复文档、未知文档：`ApplyError`，视为副本分叉，停止应用并经 `Shell::on_failure` 显示致命错误；不做静默重同步。
- 过期 `Frame`/`Diagnostics`：忽略；不视为分叉。
- 资源缺失：`Resources` 返回 `None`，view 回退到稳定键或跳过该图元；不 panic。
- 空 workspace：只剩欢迎标签，不渲染 3D/单线图；欢迎页的新建/打开入口可用。
- 关闭活动文档：按标签顺序选相邻游戏标签，没有则回到欢迎标签；对应 `ViewState` 清除；欢迎标签没有关闭控件。
- 连接断开/重连：断开后只读；下一次 `Connected` 清空镜像并重新握手，避免旧文档与新快照重复。
- 窗口尺寸为 0 或极小：跳过 view/UI 绘制，但仍处理协议消息。
- 顶点/文本锚点经矩阵后 `w <= 0` 或坐标非有限：后端丢弃该顶点或图元；view 保证 `zoom > 0`，不构造退化矩阵。
- 请求 outbox 满/过大：`SessionError::Outbox`，弹消息，不重试、不静默丢弃。
- 资源包热替换：下一帧按稳定键重新查找；view 不跨帧持有资源引用。
- UI crate 只依赖 util；不得为复用 client 类型而反向依赖。需要宿主能力时用 trait（`Painter`/`TextMetrics`）或泛型参数，不把 `ClientHost`、`RenderApi`、协议类型带进 UI。
- 共享几何/颜色/输入词汇只在 util 中定义一份，不复制同名类型，避免跨 crate 转换。
- 派生结构体没有 layout/measure 字段：透明组合节点只转发；需要自身 rect/背景时用显式 `#[ui(layout)]` 字段或 `Dialog<T>`/`Region<T>` 容器。derive 不能添加隐藏字段。
- `#[ui(on_click = Self::handler)]` 默认先调用 target 的 `on_click`；如果 target 的 handler 也做业务，用 `no_child` 避免重复处理。target 的 handler 应主要是视觉/焦点等自身状态。
- `#[ui(on_click_background = Self::handler)]` 标在最外层拥有背景区域的 struct；内层内容结构体或普通字段不适合作为背景 fallback。若背景属于泛型 `Region<T>`，给它显式 handler 字段或由外层 struct 处理。
- 如果容器的 `hit_test` 覆盖整个 Region，它会消费该区域的点击，外层 `on_click_background` 不会再执行；背景 handler 应放在该容器自身（或其内容 struct）上。需要向外层冒泡时，把 `on_click` 改成返回 `bool` 或让容器的 `hit_test` 只命中实际子控件。
- 中央视图矩形内的指针事件不经过 `AppUi` 的 background handler，直接交给活动文档的 `ViewState::input`；否则中央视图点击会被 UI 吃掉。shell 只把该矩形之外的指针事件交给 `app.on_click`；欢迎标签下没有该矩形，全部指针事件都给控件树。
- 命中测试必须在 layout 之后；target 用自身 rect 判断命中，渲染越界不会扩大或转移命中区域。
- `Box<dyn Widget<C>>`/`Vec<Box<dyn Widget<C>>>` 只要求被装箱的 widget 类型满足默认 `'static`，`C` 本身不受限；`C` 可以是应用状态、自建上下文或 `&mut AppState`，但不能借用拥有控件树的那个结构体自身（自引用借用），应用状态应放成与控件树并列的字段（shell 的 `ShellState`）。若 `C` 含生命周期，含 `C` 的 trait object 类型也会带上该生命周期，需要跨帧保存动态节点时改用拥有型 `C`。UI crate 不定义命令队列/剪贴板/时钟：请求由应用在 `C` 中收集（shell 收集在 `ShellState::commands`）。动态列表要精确到元素时用 `#[ui(on_click = ..., path = children[..])]`；没有 `path` 的 `Vec`/`Box` target 仍是整个序列，只有 handler 不需要区分元素时才这样用。
- measure/layout 每帧都跑，handler 改影响布局的字段不需要额外标记；焦点/文本光标状态保存在控件自身，modal 打开时指针与键盘/文本事件都只交给 modal。
- 客户端被动执行 `main_loop`：没有 `request_redraw`，也不存在「还有动画/在途请求」的判断；动画状态属于控件自身，在 `Layout` 里用 `now_millis` 推进。
- `Region` 的 rect 归 shell 所有，`Layout` 忽略父级传入的矩形；否则 stack 布局会把所有面板撑成整窗。
- 所有用户可达路径不得 panic；不使用 `unwrap`/`expect` 处理协议/资源数据。

## 验证与提交

实现后运行：

- `cargo check --workspace`
- `cargo test --workspace`（既有测试全部通过；`widget_ui` 覆盖 derive 展开，控件本体仍无行为测试）
- `cargo test -p ccineud-ui-macros`：解析/展开单测（属性组合与错误路径）。
- `cargo test -p ccineud-client --test widget_ui`：字段属性、auto target call、`no_child`、background、enum match、`path` 下标分派、`Vec`/`Box<dyn Widget<C>>` 的 derive 展开测试。`ccineud-ui-macros` 不 dev-depend `ccineud-ui`，端到端展开测试放在 client 的测试目标。
- `cargo clippy -p ccineud-client -p ccineud-ui -p ccineud-ui-macros --all-targets`（允许框架期未使用字段/参数的 warning，不允许 error）
- 对新增文件做 `rustfmt --check`
- `rg -n "WidgetSequence|request_redraw|layout_dirty" modules` 应为空
- `rg -n "unsafe|Rc<|Arc<|RefCell|Cell<" modules/client modules/ui modules/ui-macros` 应为空
- `rg -n "set_camera|host_camera|Camera::screen|屏幕相机|世界相机|俯视相机" modules/client` 应为空；`ViewCamera` 是唯一保留的相机命名，且只作 view 的导航状态
- `rg -n 'Vertex \{ pos: Vec3<f32>|TextRun \{ pos: Vec2<f32>' modules/client` 应为空
- `cargo tree -p ccineud-ui` 只出现 `ccineud-util`；`cargo tree -p ccineud-ui-macros` 只出现 `proc-macro2`/`quote`/`syn`，无 ccineud crate；`cargo tree -p ccineud-client` 确认没有 `ccineud-core` 和 `content` feature
- `cargo test -p ccineud-util -p ccineud-common -p ccineud-main`：确认协议与地形的编解码结果不变
- `rg -n "ccineud-render|modules/render" doc/implementations.md doc/features.md` 应只剩有意保留的角色描述或为空

只提交本次新增/修改的 client、ui、ui-macros 文件、`Cargo.toml`、`Cargo.lock` 与本次同步的文档；工作区中已有的 core/main 未提交改动不纳入提交。提交信息按仓库风格，例如 `client: split the widget ui into ccineud-ui crates`。

## 文档同步

- 本轮只改 `doc/ccineud-client-framework.md` 与 `progress.md`（追加一节「框架阻塞项与两项设计变更」），不改 `doc/implementations.md`/`doc/features.md` 的既有内容。
- 不修改 `modules/common`、`modules/main`、`modules/core` 的产品代码。

## 明确不做

- 本轮只改框架签名/字段/文档：不实现 `todo!()`，不改 `modules/common`/`modules/main`/`modules/core`。
- 不实现任何渲染、布局、命中测试、编辑、协议应用、UI 交互的真实逻辑；全部留 `todo!()`。
- 不做平台层 `ccineud-lib`、web/wasm、Canvas2D/WebGL 后端。
- 不做 derive 扫描 `impl` 块；target/handler 只通过字段属性声明。
- 不做宏添加隐藏布局字段；不自动把普通字段绑定到控件。
- 不做纹理、字体图集、着色器、持久化渲染缓存、静态/动态层分离。
- 不做 `WidgetSequence` 之类的序列 trait：序列本身就是控件，容器只设置 arrangement。
- 不做客户端主动请求帧（`request_redraw`）或 shell 级动画列表。
- 不做控件渲染裁剪：不提供 scissor/clip 栈，越界绘制照常输出。
- 不做相机对象、相机栈或每对象相机：`gfx` 只提供 `Vec4`/`Mat4`/`screen_transform`/`RenderApi` 等渲染词汇，没有 `Camera`；`ViewCamera` 只存在于 view 内部。
- 不做菜单栏下拉、表格/数千行虚拟列表、撤销/重做、复制粘贴、拖放、右键菜单、设置对话框。
- 不做 UI 侧事件上下文抽象（`UiContext`、`Ctx<Cmd>` 之类）：`Click<C>`/`Input<C>` 的 `C` 只由上层应用定义，需要的数据由应用自己放进 `C`。
- 不做站址/站框/线路端子/台区子框等首版文档已移出的功能。
- 运行时 crate 不新增外部依赖；宏 crate 的 `syn`/`quote` 只在编译期。不引入 `unsafe`、`Rc`/`Arc`/`Cell`/`RefCell`。
