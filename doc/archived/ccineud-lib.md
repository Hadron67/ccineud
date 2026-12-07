# ccineud-lib 架构

本文记录跨平台底层库 `ccineud-lib` 的代码架构。游戏逻辑由 `ccineud-main` 负责（web 端运行于 worker），界面与交互由 `ccineud-render` 负责（运行于窗口线程），两者经 `ccineud-common` 的消息通信。本库提供底层能力：消息主循环、窗口、GPU 绘制、文字渲染、输入、音频输出、存档与时钟；并按宿主拆成两部分——窗口、绘制、文字、输入与音频只属于 render 侧，存档只属于 main 侧，消息通道两侧共用。游戏内 UI（菜单、对话框、表单、表格、日志）的控件与布局由 render 绘制，其中的文字由本库渲染；main 只使用本库的存档与消息循环。

`ccineud-core` 的架构见 `doc/ccineud-core.md`；各 crate 的分工、线程划分与依赖方向见 `doc/implementations.md`。后者给出 crate 级结论，本文细化 `ccineud-lib` 的内部结构、公开 API 与两部分的边界；两者冲突时以 `doc/implementations.md` 为准。本文是初稿：接口形状与职责边界按此确定，实现时补出的细节记到进度文档。

类型与接口声明用 Rust 式语法书写：代码块里的 `struct` / `enum` / `trait` 只示意字段、变体与方法，可见性修饰一律省略，`&mut self` 就是接收者。`u32`、`f32`、`String`、`Vec`、`Option<T>`、`&'static str` 只是占位：整数、浮点、字符串、动态列表、可空值、静态字符串，实现按自己的类型替换。后端类型不出现在公开 API 里。

## 定位与约束

`ccineud-lib` 是 main、render 与平台之间的薄层。它不知道电路、不知道快照、不知道游戏状态，也不知道「界面」长什么样；它把平台能力与文字渲染收成一组显式、可测试的调用，并给两侧各提供主循环：render 侧是窗口线程上的帧回调，main 侧是 worker 线程上的 tick 循环。除了消息与存档是异步交付（消息在回调边界成批投递，存档提交请求后经完成事件返回，见「消息通道」与「存档」），其余调用都是同步的。

- **不是 UI 工具包。** 没有控件、界面布局、主题、焦点树、z 序、动画、菜单、对话框、弹窗、消息框、通知。所有这些都在 render 里，用本库的三角形与纹理画出来。
- **文字是渲染原语，不是控件。** 字体解析、字形光栅化、图集、断行与对齐在本库；render 只给字体字节、文本、样式与位置。输入框、光标、选区、文本编辑与输入法候选窗仍不在本库（IME 只作为输入事件透传）。文字断行是排版，不是界面布局。
- **没有生命周期。** 宿主只实现两个回调：render 的 `FrameHandler::frame` 与 main 的 `MainHandler::step`。没有 `on_start` / `on_resume` / `on_pause` / `on_destroy`，没有事件回调，没有「控件获得焦点」一类的状态机。
- **没有隐藏状态。** 没有全局单例、线程局部与静态可变状态；`Platform` 与 `MainLoop` 各持有自己那一半的服务。按键状态由 render 自己维护，本库不提供「某个键是否按下」的查询。两侧不共享内存，只经消息通道交换字节。Web 上主线程与 worker 各有一个 wasm 实例，各自的实例指针 `inst` 由各自的 TypeScript 保存并显式传给每个入口，不放进 Rust 全局或线程局部。
- **显式资源。** 纹理用 `TextureId` 标识，显式创建、上传、销毁；没有自动回收、没有 GC、没有引用计数。
- **帧内顺序即绘制顺序。** `Gfx` 不合批、不重排、不延迟提交；几何合批是 render 的事。开启深度测试后，同一像素的遮挡由深度决定，但半透明混合仍按提交顺序。`Text` 只把一次 `draw_batch` 内的字形按 `(图集页, clip)` 合并，不改变调用顺序。
- **错误返回，不 panic。** 可失败调用返回 `Result`；非法参数在 debug 构建断言，release 下忽略或返回错误。OOM 与后端不可恢复错误除外。
- **两侧各自单线程。** render 的公开调用都在窗口线程上，main 的都在 worker 线程上；两侧之间只有消息。后端内部可以有音频线程与存档 I/O 线程：音频线程只读写环形缓冲，I/O 线程只按序执行文件读写，两者都不回调宿主、不碰宿主的状态，结果经本库的队列在回调边界交付。
- **平台无关的公开 API。** 公开类型里没有 DOM、GL、winit、cpal 的类型；平台相关的 crate 只出现在 `backend` 内部，字体光栅器是跨平台的、放在 `text`；wasm 端只有 Rust 侧的导入声明，DOM/WebGL 代码在 TypeScript 侧。
- **规模目标**：1920×1080、60 fps；单帧 draw 数在百量级，顶点上传在万级四边形量级。超过这个量级依靠 render 的分层缓存与 LOD，扩展点见「扩展点」。

线程模型：render 的「取输入、收消息、绘制」发生在窗口线程的同一帧里；main 的「收消息、推进仿真、提交存档」发生在 worker 线程的循环里。两侧唯一的数据通道是 `ccineud-common` 定义消息的编码字节——本库只搬运，不解释内容、不持有共享状态。这样 web 上 main 可以直接跑在 Web Worker 自己的 wasm 实例里，原生上也可以用同一个线程布局（render 在窗口线程，main 在后台线程）；core 的单步开销见 `progress.md` 的性能数字。存档 I/O 线程属于 main 侧：它把 main 提交的请求按序做完，再把结果交回 main 的队列。

## 分层

| 层 | 内容 | 归属 | 变化频率 |
|:--|:--|:--|:--|
| `runtime/render` | `Platform`、`Config`、`FrameCtx`、帧序、输入事件队列、服务组装 | render | 每帧 |
| `runtime/main` | `MainLoop`、`MainConfig`、`MainCtx`、tick 循环与唤醒 | main | 每 tick |
| `runtime/message` | 消息通道、两侧的收发队列与唤醒（只搬不透明字节） | 两侧 | 每帧 |
| `window` | 尺寸、DPI、标题、全屏、光标、IME 定位 | render | 低频 |
| `gfx` | 纹理、顶点批次、帧与离屏目标、呈现 | render | 每帧 |
| `text` | 字体解析、字形光栅化、图集、断行、对齐、文字绘制 | render | 图集按需增长，每帧提交 |
| `input` | 事件类型与平台事件规范化 | render | 每帧 |
| `audio` | PCM 环形缓冲、设备输出 | render | 每帧 |
| `storage` | 异步键值 blob：请求队列、完成事件、键规则 | main | 低频 |
| `backend/native` | winit + GL + cpal + 文件系统（存档 I/O 线程）+ 线程唤醒 | 不出现于公开类型 | — |
| `backend/web` | wasm 导入声明；`web/` 的 TypeScript 实现 DOM / WebGL2 / AudioWorklet（render 实例）与 Worker 消息 / IndexedDB（main 实例） | 同上 | — |
| `backend/null` | 记录型空后端：虚拟时钟、内存存档与故障注入、捕获绘制、注入事件与消息、完成顺序日志 | 测试 | — |

```mermaid
flowchart TB
    render["ccineud-render<br/>页面、输入解释、合批"] --> rapi["ccineud-lib render 部分<br/>Platform / FrameCtx / window·gfx·text·input·audio"]
    main["ccineud-main<br/>游戏逻辑、推进仿真、存档"] --> mapi["ccineud-lib main 部分<br/>MainLoop / MainCtx / storage"]
    render <-->|"ccineud-common 消息（本库只搬字节）"| main
    rapi --> rsvc["render 侧服务<br/>window / gfx / text / input / audio"]
    mapi --> msvc["main 侧服务<br/>storage / 消息通道"]
    rsvc --> native["backend/native<br/>winit + GL + cpal"]
    rsvc --> web["backend/web<br/>wasm 导入声明"]
    web --> ts["web/ 的 TypeScript<br/>DOM / WebGL2 / AudioWorklet"]
    msvc --> native
    msvc --> webmain["backend/web<br/>worker 里的 wasm 实例"]
    webmain --> tsmain["web/ 的 TypeScript<br/>Worker 消息 / IndexedDB"]
    rsvc --> null["backend/null<br/>记录绘制、内存存档、注入事件"]
    msvc --> null
```

依赖方向：`runtime` 依赖各服务的类型；`backend/*` 实现它们；`window`、`gfx`、`input`、`audio`、`storage` 只依赖标准库与彼此的数据类型；`text` 建在 `gfx` 之上，`gfx` 不依赖 `text`，后端也不需要知道文字的存在。`ccineud-lib` 不依赖 `ccineud-core`、`ccineud-main`、`ccineud-render` 与 `ccineud-common`：消息通道只搬不透明字节，编解码由 `ccineud-common` 负责，两侧各自依赖它。render 依赖 lib 与 common，main 依赖 lib、common 与 core，main 与 render 互不依赖。`backend/web` 的 Rust 部分只做 ABI 与编解码，真正的平台代码在 TypeScript。

## 术语映射

| 概念 | 代码 |
|:--|:--|
| render 侧实例（组合根） | `Platform` |
| render 帧回调 | `FrameHandler::frame(&mut self, ctx: &mut FrameCtx<'_>) -> Flow` |
| main 侧实例（组合根） | `MainLoop` |
| main 循环回调 | `MainHandler::step(&mut self, ctx: &mut MainCtx<'_>) -> Flow` |
| render 一帧的上下文 | `FrameCtx`：输入事件、来自 main 的消息、`time`、`dt` 与各服务 |
| main 一 tick 的上下文 | `MainCtx`：来自 render 的消息、存档完成事件、`time`、`dt` 与 `Storage` |
| 消息通道 | `Outbox` / `Inbox`：只搬不透明字节，编解码在 `ccineud-common` |
| 窗口 | `Window` |
| 渲染 | `Gfx` |
| 文字渲染 | `Text`：字体、光栅化、图集、断行、绘制 |
| 字体 | `FontId` |
| 文字样式 | `TextStyle` |
| 一条文字 | `TextRun` |
| 文字度量 | `TextMetrics` |
| 文字布局 | `TextLayout` / `LineMetrics`：显示行、光标矩形与命中测试 |
| 输入事件 | `Event`（只交付给 render） |
| 物理像素 | 事件坐标、裁剪与默认目标尺寸的单位 |
| 缩放因子 | `Window::scale_factor`，逻辑点到物理像素 |
| 纹理 | `TextureId` + `TextureDesc` |
| 绘制批次 | `Draw`：一段三角形 + 纹理 + 变换 + 裁剪 + 深度 + 混合 |
| 变换 | `Mat4x4f`：列主序 4×4 矩阵，把顶点映到裁剪空间 |
| 深度测试 | `DepthMode`：不测试 / 只测试 / 测试并写 |
| 离屏目标 | `target = true` 的 `Rgba8` 纹理（可带深度附件），由 `FrameDesc.target` 指定 |
| 音频 | `Audio`：PCM 输出，不做合成与混音 |
| 存档 | `Storage`：异步键值 blob，提交请求并拿 `OpId`（main 侧） |
| 存档完成事件 | `StorageEvent`：随 `MainCtx.storage_events` 交付的读、写、删除与列表结果 |
| 空后端 | `backend::null` 与 `Headless`：记录绘制、内存存档与虚拟时钟、注入事件、存档故障与完成顺序日志 |

## 运行时对象与主循环

### 构造

```rust
struct Config {
    title: String,
    size: (u32, u32),          // 逻辑点，启动默认值；render 在收到 main 的设置消息后 set_size
    min_size: (u32, u32),      // 逻辑点
    resizable: bool,
    vsync: bool,
    max_fps: Option<u32>,      // 原生限帧；web 由 rAF 限制，忽略此项
    audio: bool,               // false = 完全不初始化音频设备
}

struct MainConfig {
    namespace: String,         // 存档命名空间；[A-Za-z0-9._-]，1–63 字节，拒绝 . / .. / 路径分隔符
    data_dir: Option<PathBuf>, // 原生存档根目录（不再拼 namespace）；None = 平台默认目录，web 忽略
    tick_hz: Option<u32>,      // worker 循环的回调节奏，默认 60；不定义仿真步长
}

impl Platform {
    fn new(config: Config) -> Result<Platform, Error>;
    fn caps(&self) -> Caps;
    fn run<H: FrameHandler + 'static>(self, handler: H) -> Result<(), Error>;
}

impl MainLoop {
    fn new(config: MainConfig) -> Result<MainLoop, MainError>;
    fn spawn<H: MainHandler + 'static>(self, handler: H) -> Result<MainHandle, MainError>;
}

impl MainHandle {
    fn join(self) -> Result<(), MainError>;   // 原生等待 main 结束；web 上 spawn 已交给 Worker，join 立即返回
}

trait FrameHandler {
    fn frame(&mut self, ctx: &mut FrameCtx<'_>) -> Flow;
}

trait MainHandler {
    fn step(&mut self, ctx: &mut MainCtx<'_>) -> Flow;
}

enum Flow { Continue, Exit }

struct FrameCtx<'a> {
    events: &'a [Event],           // 自上一帧以来的平台事件，按发生顺序
    messages: &'a [Message],       // 自上一帧以来来自 main 的消息，按发送顺序
    time: f64,                     // 平台单调时钟，秒，自启动起算
    dt: f32,                       // 上一帧到本帧的墙钟差，未钳制
    window: &'a mut Window,
    gfx: &'a mut Gfx,
    text: &'a mut Text,            // 建在 Gfx 之上的文字服务
    audio: &'a mut Audio,
    outbox: &'a mut Outbox,        // 发往 main 的消息；帧末按 push 顺序投递
}

struct MainCtx<'a> {
    messages: &'a [Message],       // 自上一 tick 以来来自 render 的消息，按发送顺序
    storage_events: &'a [StorageEvent], // 待交付的存档完成事件，按提交顺序
    time: f64,
    dt: f32,
    storage: &'a mut Storage,
    outbox: &'a mut Outbox,        // 发往 render 的消息；tick 末按 push 顺序投递
}

struct Message(Vec<u8>);           // 一条 `ccineud-common` 消息的编码字节；本库不解释内容
```

平台事件不混进 `FrameCtx.messages`，存档完成事件也不混进 `Event`：`Event` 是平台输入（窗口、键盘、指针、IME），消息是两侧之间经 `ccineud-common` 交换的数据，存档是 main 自己发起的请求的回执。三者的交付时机相同：都在各自回调开始时取定、回调结束后清空，都没有回调。`Message` 只在本库内部搬运，main 与 render 用 `ccineud-common` 的编解码把它变成各自的消息类型。

启动失败的处理：窗口或 GPU 上下文创建失败是致命的（`Error::Init`）；音频失败降级为静音，不阻止启动；`MainLoop::new` 只校验配置，`namespace` 非法（空、超长、含路径分隔符或 `.` / `..`）返回 `MainError::Init`；存档不可用（浏览器禁用存储、数据目录不可写）不阻止启动——提交照常被接受，错误从完成事件返回（见「存档」），`data_dir` 不可写时存档请求以 `Unavailable` 完成。`Config.audio = false` 直接得到静音后端。`Text` 随 `Platform` 创建，初始没有字体；render 在首帧通过 `load_font` 载入字体字节，然后用 `ctx.text.draw(ctx.gfx, …)` 绘制（`text` 与 `gfx` 是 `FrameCtx` 的两个独立字段，可以直接这样借用）。main 侧没有窗口、绘制与音频服务，它的 `MainLoop::spawn` 失败（线程或 Worker 起不来）返回 `MainError`。

设置读取：存档在 main 侧，所以 main 启动后可以先读设置，再发消息让 render `set_size` / `set_title` / `set_fullscreen`；render 先用默认 `Config` 起窗口，收到消息后再应用。这样「先默认、后应用」的时序不再依赖帧内读取存档。

### 主循环在谁手里

两侧都不写 `loop`：render 只实现 `frame`，main 只实现 `step`。循环、投递与唤醒由本库负责：

- 原生：`Platform::run` 在窗口线程上阻塞运行 winit 事件循环，直到 `Flow::Exit`、窗口关闭或不可恢复错误；`MainLoop::spawn` 起一个后台线程跑 main 的 tick 循环，消息经通道在两侧之间投递，唤醒用 `EventLoopProxy` 与线程通道。
- web：`Platform::run` 把「`Platform` + handler」装箱成实例，经 `js_attach(inst)` 交给主线程的 TS，TS 起 rAF 后立即返回；`MainLoop::spawn` 把「`MainLoop` + handler」交给 Worker 的 TS，由定时器驱动 tick，也立即返回。两个 wasm 实例分别只链接自己那一侧的 lib 部分。

注意返回时机：原生上 `Platform::run` 返回时游戏已经退出；web 上两侧的 `run` / `spawn` 都在启动后立刻返回，之后的代码会马上执行，而不是退出后执行。宿主的退出清理（保存设置、释放资源、日志收尾）必须放在 `flow == Exit` 之前或回调内，不能放在 `run` 之后；web 侧退出后由主线程 TS 停 rAF、由 worker TS 停 tick，并调用各自的 `destroy(inst)`。

一次 `FrameHandler::frame` 调用是本文说的「一帧」，一次 `MainHandler::step` 调用是 main 的「一 tick」：

```
render 每帧:
  平台事件规范化 + 注入事件（仅测试/工具），按序入队
  来自 main 的消息，按发送顺序入队
  time, dt ← 单调时钟
  flow ← handler.frame(FrameCtx { events, messages, time, dt, window, gfx, text, audio, outbox })
      ├─ 消费事件与消息、更新界面状态
      ├─ [可选] gfx.begin_frame({ target: 离屏 }) … end_frame   （可多次）
      └─ gfx.begin_frame({ target: None, clear: Some(背景) })
           → 几何 draw… → text.draw / text.draw_batch… → end_frame（呈现）
  投递 outbox 到 main
  若 main 已结束：关闭窗口并返回

main 每 tick:
  来自 render 的消息，按发送顺序入队
  存档完成 ← 待交付的存档完成事件，按提交顺序入队
  time, dt ← 单调时钟
  flow ← handler.step(MainCtx { messages, storage_events, time, dt, storage, outbox })
      └─ 推进仿真、处理消息、提交存档请求
  投递 outbox 到 render
  if flow == Exit: 冲刷已提交的存档写，向 render 发内部退出通知，结束
```

- 本库不自动调用 `begin_frame` / `end_frame`：离屏 pass 与多 pass 需要 render 自己排；debug 构建检查配对与「一帧最多一次默认目标」。
- 服务只在回调期间可用：render 的 `FrameCtx` 暴露 `Window`、`Gfx`、`Text`、`Audio`，main 的 `MainCtx` 暴露 `Storage`；`run` / `spawn` 之前没有它们的入口。启动期的资源加载与加载页绘制放在 render 的首帧；存档请求只在 main 的 `step` 内提交。
- 消息只在回调期间可见，回调结束后队列清空。没有回调重入：本帧 / 本 tick push 的消息最早在对方下一次回调看到；存档完成事件同理，本 tick 发起的请求不会在本 tick 看到结果。
- 没有固定步长、没有插值、没有暂停语义；两侧的 `dt` 都是墙钟差，钳制与暂停由宿主自己处理。render 按 vsync / rAF 出帧，main 按 `MainConfig.tick_hz` 与消息唤醒跑 tick，仿真推进多少由 main 在 `step` 里决定。
- 原生后端可以因最小化或遮挡暂停出帧（等待事件）；恢复后的 `dt` 可能很大。web 标签页隐藏时 rAF 暂停，消息要等恢复出帧才交付；worker 的定时器也可能被降频。
- 退出由 main 决定：`Event::Close`（点关闭按钮、Alt+F4）只是 render 侧「请求关闭」的消息，本库不自行销毁窗口，main 可以回消息让 render 弹确认框；main 返回 `Exit` 才真正退出。main 返回 `Exit` 后本库冲刷已提交的写与删除（原生在 `MainLoop` 析构时让 I/O 线程按序做完队列，web 的事务由 Worker 里的 TS 持有、本库结束 main 的 wasm 不会取消它），未完成的读与 `list` 直接丢弃，已经产生但尚未交付的完成事件也丢弃；随后向 render 发内部退出通知，render 关闭窗口、`run` 返回。render 侧只有无法继续出帧（例如上下文丢失后无法恢复）时才自己返回 `Exit`，此时本库停掉 main。退出后没有服务入口。

### 消息通道

两侧各有一个发送队列（`Outbox`）与接收队列（`Inbox`），由本库在构造时接好；消息是不透明字节（`Message`），内容由 `ccineud-common` 编解码：

- `FrameCtx.messages` / `MainCtx.messages` 是本次回调要处理的入站消息，按对方 push 的顺序排列；回调结束后清空，本帧 / 本 tick 不会再看到新消息。
- `ctx.outbox.push(msg)` 入队，本库在回调结束时按 push 顺序一次性投递；投递期间对方新 push 的消息排在下一批。
- 通道的实现按平台：原生用线程通道 + `EventLoopProxy` / 线程唤醒，web 用 `postMessage` 加可转移的 `ArrayBuffer`；对方实例还没就绪时先缓冲，不丢消息。
- 本库不解析消息、也不定义背压；队列积压时旧消息仍在，宿主需要丢弃过期消息时在消息里带序号或时间戳，由解码侧判断。

### 窗口

```rust
struct Window { ... }

impl Window {
    fn size(&self) -> (u32, u32);              // 物理像素，等于默认目标的尺寸
    fn scale_factor(&self) -> f32;             // 逻辑点 → 物理像素
    fn focused(&self) -> bool;
    fn fullscreen(&self) -> bool;              // 当前是否全屏
    fn set_title(&mut self, title: &str);
    fn set_size(&mut self, size: (u32, u32));  // 逻辑点；web 上改画布 CSS 尺寸
    fn set_fullscreen(&mut self, on: bool) -> Result<(), WindowError>;
    fn set_cursor(&mut self, cursor: Cursor);
    fn set_cursor_visible(&mut self, visible: bool);
    fn set_ime_active(&mut self, active: bool, caret: Option<Rect>);
}

enum Cursor { Default, Pointer, Text, Grab, Grabbing, Crosshair, Move,
              ResizeH, ResizeV, ResizeNWSE, ResizeNESW, NotAllowed, Wait }
```

- 窗口只在 render 侧存在：main 不持有 `Window`，标题、尺寸、全屏、光标与 IME 这些操作都由 render 在 `frame` 里调用本库，main 需要时经消息请求。
- 尺寸单位：`Config` 与 `set_size` 用逻辑点（用户视角的窗口大小），`size()`、事件坐标、裁剪矩形与默认目标尺寸用物理像素。web 上物理尺寸是画布缓冲尺寸、逻辑尺寸是 CSS 尺寸；原生上物理尺寸是后缓冲尺寸。`set_size` 在 web 上设置画布 CSS 尺寸（由 ResizeObserver 更新缓冲），不改变浏览器窗口；原生上设置窗口内容区尺寸。
- `set_title` 在 web 上是 `document.title`。
- 全屏是 best-effort：web 需要用户手势，失败返回 `WindowError::NotAllowed`。`fullscreen()` 返回当前状态；web 监听 `fullscreenchange` 同步，用户按 Esc 退出全屏时 render 也能查到，需要让 main 知道时由 render 发消息。
- 光标形状供电路编辑的抓手与十字准星使用；没有自定义光标图片。
- `set_ime_active` 打开或关闭文本输入，并给出光标的物理像素位置，用于候选窗与隐藏输入框定位（见「输入」）。
- 没有最小化、最大化、置顶、多窗口、自定义装饰、图标与拖放。

## 渲染

### 契约

```rust
struct Gfx { ... }

impl Gfx {
    fn max_texture_size(&self) -> u32;
    fn create_texture(&mut self, desc: TextureDesc, pixels: Option<&[u8]>) -> Result<TextureId, GfxError>;
    fn write_texture(&mut self, id: TextureId, origin: (u32, u32), size: (u32, u32), pixels: &[u8]) -> Result<(), GfxError>;
    fn destroy_texture(&mut self, id: TextureId);
    fn begin_frame(&mut self, desc: FrameDesc) -> Result<(), GfxError>;
    fn draw(&mut self, draw: Draw<'_>) -> Result<(), GfxError>;
    fn end_frame(&mut self) -> Result<(), GfxError>;
}

struct TextureId(u32);       // 不透明句柄；实现可带代计数，供 debug 校验
struct Rect { x: f32, y: f32, w: f32, h: f32 }
struct Color { r: u8, g: u8, b: u8, a: u8 }
struct Mat4x4f([f32; 16]);   // 4×4 列主序，m[列 × 4 + 行]，与 GLSL mat4 的内存布局一致

impl Mat4x4f {
    const IDENTITY: Mat4x4f;
    fn from_cols(cols: [[f32; 4]; 4]) -> Mat4x4f;
    fn mul(self, rhs: Mat4x4f) -> Mat4x4f;             // self × rhs：先应用 rhs，再应用 self
    fn pixel_projection(width: f32, height: f32) -> Mat4x4f;  // 目标像素坐标 → 裁剪空间
}

struct TextureDesc {
    size: (u32, u32),
    format: TexFormat,
    filter: Filter,
    wrap: Wrap,
    target: bool,        // 可作离屏渲染目标
    depth: bool,         // 作目标时附带 24 位深度缓冲；target = false 时无意义
}

enum TexFormat { Rgba8, R8 }
enum Filter { Nearest, Linear }
enum Wrap { Clamp, Repeat }

struct FrameDesc {
    clear: Option<Color>,        // 默认目标必须 Some；None 只用于离屏目标（保留上次内容，首次未定义）
    clear_depth: Option<f32>,    // Some = 清深度到该值（窗口空间 [0, 1]，1 最远）；None = 保留
    target: Option<TextureId>,   // None = 窗口后缓冲
}

struct Draw<'a> {
    transform: Mat4x4f,          // 对象坐标 → 裁剪空间，相当于 gl_Position 的矩阵
    clip: Option<Rect>,          // 目标像素坐标的 scissor，与 transform 无关
    texture: Option<TextureId>,
    blend: Blend,
    depth: DepthMode,
    vertices: &'a [Vertex],
}

struct Vertex {
    pos: [f32; 3],       // 对象坐标；齐次分量 w 隐含为 1
    uv: [f32; 2],
    color: [u8; 4],
}

enum Blend { None, Alpha, Premultiplied, Additive }
enum DepthMode { Off, Test, TestWrite }
```

- `Rgba8` 每像素 4 字节、`R8` 每像素 1 字节，行优先、紧凑。`pixels` 的长度必须等于 `宽 × 高 × 每像素字节`；`write_texture` 的 `pixels` 只覆盖给定矩形。
- `R8` 供文字图集与其它覆盖率纹理使用：采样时取 `.r` 当透明度，RGB 由顶点色给出，不来自纹理，最终 alpha = `tex.r × 顶点色.a`。`Rgba8` 的采样结果与顶点色逐通道相乘（直通 alpha）。
- `Draw.texture = None` 等价于采样白色 `(1,1,1,1)`，因此只输出顶点色；render 画纯色几何时不必创建 1×1 纹理。
- `Mat4x4f` 是列主序的 4×4 `f32` 矩阵（`m[列 × 4 + 行]`）；`mul` 是矩阵乘法，`a.mul(b)` 先应用 `b` 再应用 `a`。`IDENTITY` 不改变顶点，即顶点直接给在裁剪空间，通常只用于全屏矩形与调试；常规 2D 绘制用 `Mat4x4f::pixel_projection(w, h)`。
- `Mat4x4f::pixel_projection(w, h)` 把目标像素坐标映到裁剪空间：`(0, 0)` 在左上、`(w, h)` 在右下，`z ∈ [0, 1]` 原样成为窗口深度（`0` 最近）。这正是「顶点已是像素坐标」的矩阵，没有单独的仿射类型。
- `DepthMode::Off` 不测试也不写深度；`Test` 只测试不写（覆盖层）；`TestWrite` 测试并写（普通几何）。深度函数固定 `LessEqual`（同深度按提交顺序覆盖），不暴露其它比较函数。
- `target = true` 的纹理可作离屏目标，只支持 `Rgba8`；`depth = true` 时同时分配与颜色同尺寸的 24 位深度缓冲，随纹理销毁。`target = false` 时 `depth` 无意义，debug 断言。
- `clear_depth = Some(v)` 把深度清成 `v`（窗口空间，`0` 最近、`1` 最远）；`None` 保留上一次内容。`Some` 要求目标带深度缓冲。在没有深度缓冲的目标上给 `clear_depth = Some`（`begin_frame`）或使用 `Test` / `TestWrite`（`draw`）在 debug 构建断言，release 下返回 `GfxError::InvalidTarget`。
- `Draw` 是值，`vertices` 的借用只在 `draw` 调用期间有效：后端当场上传或拷进暂存，不保存切片。销毁后继续使用 `TextureId` 在 debug 构建断言，release 下 `draw` 返回 `GfxError::InvalidTexture`。
- 没有 mipmap、sRGB 纹理、压缩格式、数组纹理与立方体纹理。

### 坐标与变换

- 顶点位置 `pos` 是 3 个 `f32` 的对象坐标，齐次分量 `w` 隐含为 1；`Draw.transform` 是 4×4 列主序矩阵，后端在顶点着色器里算出 `transform × vec4(pos, 1)` 作为四维齐次裁剪坐标（`gl_Position` 语义）。透视除法（除以 `w`）、`-w ≤ x, y, z ≤ w` 的裁剪与视口变换都由 GL 完成，本库不另写一套。
- 裁剪空间 `x, y ∈ [-1, 1]`（原点在中心、y 向上）映射到目标的物理像素（原点左上、y 向下），`z ∈ [-1, 1]` 映射到窗口深度 `[0, 1]`；视口总是整个目标，没有子视口。
- 以目标像素坐标绘制（render 与 `Text` 的常规路径）用 `Mat4x4f::pixel_projection(w, h)`：它把 `(0, 0)` 映到左上、`(w, h)` 映到右下，并把 `z ∈ [0, 1]` 当作窗口深度。render 自己的模型矩阵（平移、缩放、旋转、相机、透视）与它相乘后作为 `transform`，例如 `Mat4x4f::pixel_projection(w, h).mul(model)`。
- 所有 `Draw` 共用同一个顶点格式；没有「世界坐标」「屏幕坐标」类型，两者只差一个 `transform`。
- `clip` 是目标像素坐标下的矩形，与 `transform` 无关，后端用 scissor 实现：与目标边界求交后按包含式取整（左/上向下取整，右/下向上取整）。注意这里的「裁剪」是 scissor，与顶点的裁剪空间（clip space）是两件事；没有圆角、任意形状裁剪与模板。
- 相机是 render 的；为避免 `f32` 精度问题，render 应以相机相对坐标提交顶点。
- 缩放因子只影响 render 的布局与字号选择，本库不做 DPI 缩放。

### 颜色与混合

- `Color` 与顶点色是 8 位 sRGB 数值，不做线性化（与 Canvas2D 的表现一致），混合在 sRGB 空间做。
- 两端使用同一色彩管线：不做线性化；WebGL2 使用默认 sRGB 绘制缓冲（`drawingBufferColorSpace = 'srgb'`），原生默认 framebuffer 为 RGBA8 且关闭 `GL_FRAMEBUFFER_SRGB`；关闭 `GL_DITHER` 与默认 framebuffer 的 MSAA。
- 四个混合模式：不混合（覆盖）、直通 alpha（`src·a + dst·(1−a)`）、预乘 alpha（`src + dst·(1−a)`）、加法（`src + dst`）。
- 没有模板与多重采样；深度测试可选（见「深度测试」）。关闭深度时一切按提交顺序画（画家算法）；开启后遮挡由窗口空间深度决定，但半透明混合仍按提交顺序做，深度测试不替 render 排序透明几何。线的抗锯齿是 render 的几何问题（四边形羽化），字形抗锯齿由 `Text` 的光栅化给出，`Gfx` 不做。
- 颜色空间、HDR 与色调映射不在本库范围。

### 深度测试

- 深度函数固定为 `LessEqual`（窗口空间深度越小越近；相等时后来者通过并覆盖，所以共面几何仍按提交顺序），深度范围固定 `[0, 1]`；不暴露 `glDepthFunc`、深度范围、`gl_FragDepth` 与深度回读。
- `Draw.depth = Off` 不测试也不写深度，适合文字、覆盖层与已经按顺序排好的 2D 内容；`Test` 只测试不写，适合要被已有几何遮挡、但不遮挡后续绘制的覆盖层；`TestWrite` 测试并写，适合普通几何。三种模式分别对应 `GL_DEPTH_TEST` 与 `glDepthMask` 的组合，后端在每次 `draw` 时按需切换。
- 深度缓冲与颜色缓冲同尺寸：默认目标随窗口创建（24 位），由窗口系统提供；离屏目标在 `TextureDesc.depth = true` 时创建，销毁纹理时一并销毁。目标被采样时只采样颜色，深度不暴露为纹理。
- `begin_frame` 的 `clear_depth = Some(v)` 清深度，`None` 保留；清深度只影响深度缓冲。默认目标交换后深度内容未定义，因此其中使用深度测试的 pass 必须给 `Some`（debug 断言，release 下画面不保证）。离屏目标首次使用前内容未定义，render 应先清。
- 深度测试只解决像素级遮挡，不替 render 排序半透明几何；需要「先写深度、再着色」时，render 用深度预 pass 或自己排绘制顺序。
- 没有模板测试、深度纹理、深度回读与可配置深度函数；这些是扩展点。

### 帧与离屏目标

- `begin_frame` 的 `target = None` 是窗口后缓冲（尺寸等于 `Window::size()`），`Some(id)` 是离屏纹理。
- `clear = Some(c)` 清成该颜色。默认目标必须给 `Some`：后缓冲在交换后的内容按规范未定义，WebGL 默认 `preserveDrawingBuffer: false` 也会在合成后清空，所以「保留上一帧」不可移植；默认目标传 `None` 返回 `GfxError::InvalidTarget`。`None` 只对离屏目标有意义，表示不清空、保留它上一次的内容；离屏目标首次使用前内容未定义，render 应先清。
- 深度缓冲与 `clear_depth` 的规则见「深度测试」：默认目标的深度随窗口创建，离屏目标只有 `TextureDesc.depth = true` 才有；`clear_depth` 只对带深度缓冲的目标有效。
- 一帧内离屏 pass 可以任意多次；默认目标的 pass 最多一次，且必须是最后一次。`end_frame` 对默认目标呈现（原生交换缓冲，web 让出给浏览器合成），对离屏目标只是结束。
- 同一帧里不得采样正在被渲染的目标（GL 的反馈回路）；需要「先渲染、后使用」时，把它放到下一帧。
- 默认目标的颜色与深度缓冲随窗口尺寸自动重建；离屏目标（含深度附件）不随窗口尺寸自动重建，resize 后由 render 销毁重建。
- 典型用途：render 的静态层缓存（网格、母线、符号几何）渲染到离屏纹理，之后每帧采样；需要深度比较的分层场景渲染到带 `depth` 的离屏目标；文字图集由 `Text` 管理，只被采样、不会被渲染。

### 后端内部

- 单一条内部管线：4×4 变换 → 裁剪空间 + UV + 8 位顶点色 + 单纹理槽 + scissor + 固定混合 + 可选深度。没有可编程管线的公开入口。
- 原生后端用 OpenGL 3.3 core（或 GLES 3.0）经 `glow` 调用；web 后端用 WebGL2 与 GLSL ES 3.0。两条着色器语义相同：`gl_Position = u_transform * vec4(pos, 1.0)`（矩阵按列主序上传，不做转置），采样纹理、乘顶点色、按模式混合；深度由 `GL_DEPTH_TEST` + `glDepthFunc(GL_LEQUAL)` + `glDepthMask` 完成，片元着色器不写深度。
- WebGL2 上下文用 `alpha: false, antialias: false, depth: true, stencil: false, premultipliedAlpha: false, preserveDrawingBuffer: false` 创建，绘制缓冲色彩空间为 sRGB（`drawingBufferColorSpace = 'srgb'`）；原生 GL 配置要求 24 位深度，关闭 `GL_FRAMEBUFFER_SRGB`、`GL_DITHER` 与默认 framebuffer 的 MSAA。两端的混合公式、深度函数、深度范围与 8 位量化一致。
- 离屏目标的深度用 `DEPTH_COMPONENT24` 的 renderbuffer 附到 FBO 上，只在 `TextureDesc.depth = true` 时创建；默认目标的深度由窗口系统提供。清颜色与清深度分别按 `glClear` 的位掩码进行。
- 每次 `draw` = 设置状态 + 流式上传顶点 + 一次 draw call。`Gfx` 不缓存顶点、不合并批次；render 按 (texture, blend, clip, transform, depth) 分组后才会有更少的 draw。
- 顶点暂存缓冲按最大批次增长并复用，稳态不再分配。
- 纹理创建与上传同步执行，不走 PBO/fence；文字图集的小块更新在 draw 之前按调用顺序生效。
- 只暴露能力数值（`max_texture_size`），不暴露扩展字符串与驱动信息。

### 性能与责任划分

- 每次 draw 的固定成本是状态切换与一次上传；draw 数是第一成本，顶点量第二。目标是每帧数百次 draw 以内。深度测试与深度写入的开关包含在状态切换里，不额外增加 draw。
- 一个四边形 = 2 个三角形 = 6 个顶点 × 24 字节 = 144 字节（`pos` 12 + `uv` 8 + 颜色 4）；万级四边形约 1.44 MB/帧。到十万级就要索引或实例化（见「扩展点」）。
- 深度缓冲每像素 4 字节：1080p 约 8.3 MB。默认目标固定付这份内存；离屏目标只在 `TextureDesc.depth = true` 时付。
- 合批、静态层缓存、LOD 与调度在 render；字形图集与文字绘制在 `Text`。`Gfx` 只保证「按调用顺序、低成本地执行」。
- 文字的成本是字形光栅化（首次出现或页淘汰后）、图集上传（只在新字形）与每组 `(图集页, clip)` 一次 draw；`draw_batch` 把大量短标签合批。预热见「文字」。
- 不做 GPU 计时与 draw call 统计 API；需要时用平台的 GPU 调试器，debug 构建可以在后端内部计数。

### 为什么不暴露更多

- 不暴露 shader/GLSL：暴露后每个后端都要实现两套 GLSL，render 也得写 GLSL；单管线（4×4 变换 + 纹理 + 顶点色 + 混合 + 可选深度）已覆盖全部需求，换后端（未来的 wgpu/Metal）只需重写内部管线。
- 不暴露 VBO/VAO：顶点批次是一次性的；句柄化的缓冲会把 render 的批处理与 GPU 生命周期绑在一起，收益在这个规模上为零。
- 不暴露 framebuffer 句柄：离屏目标就是「带 target / depth 标记的纹理」，没有额外对象。
- 文字不进 `Gfx` 的 GL 契约：字体解析、断行与图集是建在 `Gfx` 之上的独立 `Text` 服务，后端只需要 R8 纹理与三角形批次，不需要知道文字。
- 不做可编程管线、实例化、计算与可配置深度状态（深度函数、模板、深度纹理、深度回读）：需要时按扩展点加，不塞进主接口。
- 3D 只是矩阵：本库提供 4×4 变换与深度测试，但不提供相机、光照、视锥裁剪、3D 图元与模型加载；这些在 render 或扩展点。

## 文字

文字是渲染原语，不是控件。本库负责把一段 UTF-8 文本变成屏幕上的三角形：解析字体、光栅化字形、维护图集、断行与对齐、提交绘制。render 负责提供字体字节、文本、样式、位置与 z 序；输入框、光标、选区、文本编辑与输入法候选窗仍不在本库，但本库提供只读的排版查询（行布局、光标矩形、命中测试），供 render 实现这些控件。

### 字体与光栅化

- 字体：TrueType/OTF；用纯 Rust 的光栅器（如 `fontdue` / `ab_glyph`），不调用平台字体 API。同一份字体字节加同一取整字号，在原生与 web 上得到同一张字形位图。
- 字体字节由 render 在首帧经 `load_font` 传入；本库不读文件、不联网，也不绑定具体字体。render 可以选择子集化，以缩小 web 下载与 wasm 体积。
- 光栅化：灰度覆盖率位图（8 位 alpha），按整数物理像素字号光栅化；不做 hinting、不做 subpixel 定位、不做 LCD subpixel。字形坐标取整，避免图集抖动。
- 缺字回退到字体的 `.notdef`，不报错、不 panic；没有字体回退链（见扩展点）。

### 图集

- 字形位图写进 `R8` 图集（`Gfx` 的 `R8` 纹理），多页；页大小取 `min(2048, max_texture_size)`，用确定性的 shelf/skyline 装箱。图集用 `Nearest` 采样，字形位置与 UV 对齐到像素，保证 1:1 清晰；需要放大文字时用更大的字号，不放大字形。
- 缓存键是 `(字体, 码位, 取整字号)`；同一字号的不同颜色、不同文本共用同一字形。
- 页满时开新页；页数到上限后按 LRU 淘汰整页。淘汰延后到本次 `draw` / `draw_batch` 提交之后；单次调用需要超过页上限时允许临时超页，批后只淘汰本批未引用的页，不让已提交的顶点指向被回收的页。被淘汰的字形下次出现时重新光栅化。
- CPU 侧位图缓存按字节上限做 LRU，与图集页解耦。上下文丢失后，`Text` 在下一次使用（`draw` / `precache`）时发现 `Gfx` 的代计数变化，自动重建全部页：缓存里的位图重传，已淘汰的字形从字体字节重新光栅化；render 不需要手动重置。
- 上传只在新增字形时发生。需要避免首次出现时的光栅化抖动时，在加载页调 `precache`。

### 排版

- `\n` 强制换行；其余按贪心断行：CJK 字符之间、空格与连字符处可断，英文单词不拆（除非单行放不下）。
- 不做完整的 UAX #14、避头尾、双向文本与复杂文种 shaping；这些是扩展点。
- 对齐是水平的 `Left` / `Center` / `Right`，在 `max_width` 给定的宽度内对齐；未给定时 `origin` 是左边界，宽度取自然宽度。
- 行高默认 `1.25 × size_px`，可用 `line_height` 覆盖；`height = line_count × line_height`。
- `ellipsis` 只在「不换行 + 有 `max_width` + 溢出」时截断并加 `…`；需要限制行数时由 render 先截断文本。
- 文字排版不是界面布局：控件尺寸、列表行高、滚动与换行优先级仍由 render 决定。

### 光标与命中测试

render 的输入框、光标、选区与点击命中需要行级布局，`Text` 只读地提供这些查询；控件状态仍由 render 维护：

- `layout` 返回按显示行切分的 `LineMetrics`：行首/行尾的 UTF-8 字节下标、行左边缘（含对齐偏移）、行宽、基线 y（均相对文本框左上角）。
- `caret_rect` 把光标的字节下标映射成目标像素下的矩形（含行高，`origin` 为文本框左上角），供光标绘制与 `set_ime_active` 的 `caret` 使用。
- `hit_test` 把文本框内的目标像素点映射成最近的字节下标，供点击定位与拖选；`origin` 与 `caret_rect` 相同。
- 这三个查询不创建纹理、不产生绘制，可在 `begin_frame` 之前调用；换行、对齐与省略号规则与 `draw` 完全一致。可编辑文本不应使用 `ellipsis`，由 render 保证。

### 绘制

- `draw` / `draw_batch` 把字形转成带 UV 的三角形（`pos.z = 0`），用 `Draw { transform: Mat4x4f::pixel_projection(目标宽, 目标高), texture: Some(图集页), blend: Alpha, depth: DepthMode::Off, clip }` 提交；文字是 2D 覆盖层，不测试也不写深度，与几何的先后由调用顺序决定。`draw` 的 `clip` 是 `None`，`draw_batch` 按 `TextRun.clip` 分组。颜色写成顶点色，所以一批里可以混颜色与字号。需要文字参与 3D 遮挡时，render 先把文字画进带深度的离屏层，再把它作为纹理绘制。
- `draw_batch` 把多个 run 按 `(图集页, clip)` 合并成每组一次 draw，适合电路标签与表格；同一个 run 的字形可能分布在多页。合并会改变同一批内跨页/跨 clip 的绘制次序，render 不应在同一批里放相互重叠且依赖顺序的文字。
- 文字在调用处按画家顺序插入；render 先画几何再画文字，或按控件层次交错调用。
- 字号、行高、位置都是物理像素；render 用 `scale_factor` 换算。
- 不做下划线 / 删除线（render 用矩形画）、富文本 span、竖排与旋转文字（扩展点）。

```rust
struct Text { ... }
struct FontId(u32);
enum TextAlign { Left, Center, Right }

struct TextStyle {
    font: FontId,
    size_px: f32,              // 物理像素；布局与光栅化都用取整后的值
    color: Color,
    line_height: Option<f32>,  // 默认 1.25 × size_px
    align: TextAlign,
    wrap: bool,
    ellipsis: bool,
}

struct TextMetrics { width: f32, height: f32, line_count: u32 }

struct LineMetrics {
    start_byte: usize,         // 显示行的半开区间 [start_byte, end_byte)；end_byte 不含换行符
    end_byte: usize,
    x: f32,                    // 行左边缘，相对文本框左上角（含对齐偏移）
    width: f32,
    baseline: f32,             // 相对文本框顶部的物理像素
}

struct TextLayout { lines: Vec<LineMetrics> }

struct TextRun<'a> {
    text: &'a str,
    style: &'a TextStyle,
    origin: (f32, f32),        // 文本框左上角，物理像素
    max_width: Option<f32>,    // 断行宽度；None 表示不限制
    clip: Option<Rect>,        // 该 run 的目标像素裁剪；None 表示不裁
}

impl Text {
    fn load_font(&mut self, bytes: &[u8]) -> Result<FontId, TextError>;
    fn measure(&mut self, style: &TextStyle, text: &str, max_width: Option<f32>) -> TextMetrics;
    fn layout(&mut self, style: &TextStyle, text: &str, max_width: Option<f32>) -> TextLayout;
    fn caret_rect(&mut self, style: &TextStyle, text: &str, origin: (f32, f32),
                  max_width: Option<f32>, byte_index: usize) -> Rect;
    fn hit_test(&mut self, style: &TextStyle, text: &str, origin: (f32, f32),
                max_width: Option<f32>, pos: (f32, f32)) -> Option<usize>;
    fn precache(&mut self, gfx: &mut Gfx, style: &TextStyle, text: &str) -> Result<(), TextError>;
    fn draw(&mut self, gfx: &mut Gfx, style: &TextStyle, text: &str,
            origin: (f32, f32), max_width: Option<f32>) -> Result<TextMetrics, TextError>;
    fn draw_batch(&mut self, gfx: &mut Gfx, runs: &[TextRun<'_>]) -> Result<(), TextError>;
}

enum TextError { FontParse(String), Gfx(GfxError) }
```

- `measure` 只用字体度量与断行，不创建纹理、不产生绘制；可以在画任何东西之前调用。
- `layout` / `caret_rect` / `hit_test` 同样只读，使用与 `measure` / `draw` 相同的断行、对齐与取整规则。`layout` 的行区间是 `[start_byte, end_byte)`，不含换行符；空行也占一行。`caret_rect` 对越界下标做钳制；`hit_test` 在文本框外返回 `None`。`caret_rect` 与 `hit_test` 的 `origin` 与 `draw` 的文本框左上角一致。
- `precache` 只光栅化并上传字形，不画；`draw` / `draw_batch` 只产生 `Draw`，呈现仍由 `Gfx::end_frame` 完成。
- `draw` 顺便返回度量，避免调用方再算一次；`draw_batch` 需要度量时先逐个 `measure`。`TextMetrics.width` 是最宽一行的宽度（含省略号），`height` 是 `line_count × line_height`，显式换行也计入 `line_count`。
- `draw` / `draw_batch` 必须在 `gfx.begin_frame` 之后调用；`load_font` 与 `precache` 不画，可以在 `begin_frame` 之前调用。
- `draw` 不带裁剪；需要裁剪的文本（滚动列表、日志）给 `TextRun.clip` 并用 `draw_batch` 提交。`draw_batch` 的一次调用可以混用不同 `clip`，按 `(图集页, clip)` 分组。
- `FontId` 在 `Text` 生命周期内有效：`load_font` 成功后就一直可用，传入无效 id 在 debug 构建断言，release 下按空文本处理。字体解析失败返回 `TextError::FontParse`，render 决定回退到别的字体或报错。

## 输入

### 事件

```rust
enum Event {
    Close,
    Resize { size: (u32, u32), scale: f32 },
    Focus(bool),
    Key { code: Key, pressed: bool, repeat: bool, mods: Mods },
    Text(String),
    Ime { preedit: String, cursor: Option<u32> },
    Pointer { id: u32, source: PointerSource, phase: PointerPhase,
              pos: (f32, f32), button: Option<Button>, mods: Mods },
    Wheel { delta: (f32, f32), pos: (f32, f32), mods: Mods },
    GfxLost,
    GfxRestored,
}

enum PointerSource { Mouse, Touch, Pen }
enum PointerPhase { Down, Move, Up, Cancel, Enter, Leave }
enum Button { Primary, Secondary, Middle, Back, Forward }
struct Mods { shift: bool, ctrl: bool, alt: bool, logo: bool }
enum Key { KeyA, KeyW, KeyS, KeyD, Digit1, Escape, Enter, Tab, Space, ... }   // 物理位置
```

- 平台事件只交付给 render：`FrameCtx.events` 是唯一的入口。main 看到的是 render 解释后的消息（命令、选择、文本提交、相机与界面状态等），本库不替 render 做「输入 → 游戏语义」的映射，也不向 main 转发原始事件。
- 事件按发生顺序进入队列，在下一帧一次性交付；`Resize` 在 `frame` 之前已作用到窗口尺寸与后缓冲，`Window::size()` 返回新值。
- `Key` 用物理位置（按 US 布局命名，如 `KeyW`、`Digit1`、`ArrowLeft`），与键盘布局无关；字符输入走 `Event::Text`。`repeat` 是自动重复。
- `Event::Text` 只在文本输入激活时发送；按键事件照常发送（取消、确认与快捷键仍走 `Key`）。
- `Ime` 给出组合中的串与光标（`preedit` 的 UTF-8 字节下标）；提交后发 `Event::Text`。后端不支持组合输入时退回「按键 → ASCII 字符」。
- 指针事件统一鼠标、触摸与笔：`id` 区分多指，`source` 区分设备；`phase` 为 `Down/Move/Up/Cancel/Enter/Leave`；`button` 在按下与抬起时给出，移动时为 `None`（触摸按下算主键）。按下即捕获该指针，抬起或取消时释放，拖出窗口仍能收到移动。
- `Wheel` 归一化为像素，正值表示向下/向右：网页的行模式乘以行高常量、页模式乘以窗口高度，原生行增量按同一常量换算。捏合的 `ctrl` 保留在 `mods` 里，由 render 解释。
- `Focus` 只表示窗口级焦点；没有控件焦点树。
- `GfxLost` / `GfxRestored` 只在 web 上出现：丢失后全部 `TextureId` 失效；恢复后 render 重建自己的纹理，文字图集由 `Text` 自动重建。
- 没有键盘状态查询、手柄、剪贴板、拖放与 OS 级输入法候选窗控制（候选窗由平台画）。

### 文本输入与输入法

- `Window::set_ime_active(true, caret)` 打开文本输入：web 后端把隐藏输入框聚焦并移到 `caret`（物理像素），浏览器据此弹出软键盘与候选窗；原生后端把 `caret` 交给平台 IME。
- 关闭（`false`）时清掉组合串，停止发送 `Event::Text` 与 `Event::Ime`。
- `Caps.ime` 表示后端是否真正支持组合输入；为 `false` 时 render 只能得到 ASCII 的 `Event::Text`，中文输入需要 render 自己提供方案。
- 平台弹窗（输入法候选窗）是唯一不由 render 绘制的 UI。

## 声音

本库是 PCM 输出端，不是声音引擎。解码、合成、混音、限幅、声道处理与音乐流式播放都在 render；main 不持有 `Audio`，需要播放、停止、调音量或暂停时发消息给 render，由 render 解释并 push PCM。`Config.audio = false` 时整个音频设备不初始化。

```rust
struct AudioFormat { sample_rate: u32, channels: u16 }   // 立体声交织 f32，channels 固定为 2
enum AudioState { Running, Suspended, Unavailable }

impl Audio {
    fn format(&self) -> AudioFormat;
    fn state(&self) -> AudioState;
    fn free_frames(&self) -> usize;                   // 环形缓冲还能写多少帧
    fn push(&mut self, samples: &[f32]) -> usize;     // 返回实际写入的帧数
    fn set_volume(&mut self, gain: f32);
    fn set_paused(&mut self, paused: bool);
    fn set_target_latency(&mut self, ms: u32);        // 目标缓冲，50–500 ms
    fn resume(&mut self) -> Result<(), AudioError>;
}
```

- 采样率在启动时由设备决定并保持不变；render 以 `format().sample_rate` 合成，不假设 48 kHz。单声道素材由 render 展开成立体声。
- 缓冲：后端维持约 50–100 ms 的可配置环形缓冲（默认 80 ms）；UI 音效需要更低延迟，抗抖动可以调大。render 每帧 push 一帧的量（约 `dt × rate` 帧）。写不下就少写，render 保留余量下一帧再写；欠载补静音，不阻塞、不回调。
- `set_target_latency` 运行期调整目标缓冲；实现可以逐步逼近，不保证立即生效。
- `free_frames` 是近似值（web 上跨 worklet 的队列长度异步更新），只用于限流，不作精确同步。
- `set_paused` 用于失焦与菜单暂停；`resume` 用于 web 的自动播放策略（后端在第一个用户手势里也会自动尝试）。
- web 后端：AudioWorklet 通过 `postMessage` 收 PCM 分块，不要求 SharedArrayBuffer 与 COOP/COEP；没有 AudioWorklet 的环境退化为 `ScriptProcessorNode`（可用，延迟更大）。
- 原生后端：设备回调线程从无锁 SPSC 环形缓冲取数据；音频线程不碰 render 的任何状态，也不回调。
- 音频初始化失败不阻止游戏启动：`state` 为 `Unavailable`，`push` 直接丢弃并返回 0；`Config.audio = false` 得到同样的静音后端。
- 不支持设备热切换、声道定位、滤波、混响与录音。

## 存档

文件与存档是 main 侧的服务：main 在 `step` 内提交请求，拿到一个 `OpId`，结果在后续 tick 经 `MainCtx.storage_events` 交付。这样 web 后端可以在 Worker 里直接用 IndexedDB 的异步事务，原生后端用 main 侧的 I/O 线程，两端的 API、错误路径与 main 的代码完全一致。render 不接触文件/存档，也不经手字节；文件列表、最近文件与错误码由 main 编成消息发给 render。

```rust
impl Storage {
    fn read(&mut self, key: &str) -> Result<OpId, StorageError>;
    fn write(&mut self, key: &str, bytes: &[u8]) -> Result<OpId, StorageError>;
    fn remove(&mut self, key: &str) -> Result<OpId, StorageError>;
    fn list(&mut self) -> Result<OpId, StorageError>;
}

struct OpId(u64);          // 不透明请求句柄；由 Storage 单调分配，同一会话内不复用

struct EntryInfo { key: String, size: u64 }

enum StorageEvent {
    Read { op: OpId, key: String, result: Result<Option<Vec<u8>>, StorageError> },
    Write { op: OpId, key: String, result: Result<(), StorageError> },
    Remove { op: OpId, key: String, result: Result<(), StorageError> },
    List { op: OpId, result: Result<Vec<EntryInfo>, StorageError> },
}
```

- 提交只做校验与入队：`write` 当场把字节拷进本库，之后 main 可以立刻复用缓冲区；提交只在键非法时返回 `InvalidKey`（debug 构建还会断言），配额、不可用与 IO 错误都从完成事件返回。
- 每个被接受的请求在 main 结束前恰好产生一个完成事件，唯一例外是 `Flow::Exit` 时仍未完成的读与 `list`：它们被丢弃，不产生完成事件；已经产生但尚未交付的完成事件（例如为保序而暂存在队列里的）也在退出时一起丢弃（写与删除仍会落盘，见「主循环」）。完成事件最早在提交之后的下一 tick 可见：`storage_events` 在 tick 开始时取定，本 tick 提交的请求不可能出现在本 tick 的切片里。main 用 `OpId` 关联请求与结果。
- 完成的顺序等于提交的顺序：请求按全局 FIFO 执行（Web 后端允许 IndexedDB 事务乱序完成，但 Rust 按 `OpId` 缓冲后按提交顺序交付），跨键也一样。所以「先提交写内容块、再提交写索引」是安全的，依赖「先写后读」也能读到新值；但这不是事务，只是顺序保证。
- `list` 结果按键的字节序升序，原生与 web 一致，便于测试与 UI 稳定排序。
- 请求不能取消；不再需要的读结果仍会到达，由 main 丢弃。没有「等待全部完成」的阻塞入口：等待就是继续跑 tick 直到收齐。
- 键是 `[a-z0-9._-]` 的 1–63 字节串；main 用固定键（文件索引 `files`、文件数据 `file.<id>`、设置 `settings`、回放 `replay.<…>`），本库不解释语义。
- 值是任意字节；存档格式、版本号、迁移、校验、压缩与加密都是 main 的事。
- 单键写入在进程内是原子的：正常运行时只会读到旧值或新值，不会读到半写值。没有跨键事务；多键一致性靠上面的提交顺序。不做 fsync，断电/崩溃时可能丢失最近一次写或留下临时文件（见「两端的实现」）。
- 读取不存在的键给 `Ok(None)`；其它失败给错误，完成事件仍带 `OpId`，不 panic。
- 打开文件流程：提交 `read` → 记下 `OpId` → main 照常跑 tick（并通过消息让 render 画标签页的加载页）→ 收到 `Read` 完成事件后解析并 `import_state`，失败则关闭该标签页并提示。主循环不因等待文件停下，loading 是 main 自己的文档状态。

为什么是异步：`localStorage` 虽是同步 API，但容量只有几 MB、只能存字符串、写大 blob 会卡住渲染；IndexedDB 容量大、直接存字节、但只有异步事务。把接口统一成「请求 + 完成事件」后，web 用 IDB、原生用 I/O 线程即可，公开 API 里没有 `async fn`、`Future`、`Promise` 与异步运行时依赖——完成事件就是普通的 tick 内事件，和消息一样在回调边界拉取。存档放在 main 侧还保证了写大文件时不占用窗口线程，render 的帧预算不受存档影响。

两端的实现：

- web：IndexedDB，跑在 main 所在的 Worker 里。数据库名取自 `MainConfig.namespace`（已按上面的字符集校验，数据库本身按 namespace 隔离），一个对象存储 `kv`，键是 key 字符串，值是 `ArrayBuffer`（不 base64、不转字符串）。数据库在第一次存档请求时异步打开；打开失败（禁用存储、私密模式、配额为 0）时该请求及之后的请求都以 `Unavailable` 完成，不阻止启动。配额不足（`QuotaExceededError`）以 `Quota` 完成；`list` 扫整个对象存储；`size` 取值的字节长度。Rust 侧按 `OpId` 暂存乱序完成的结果，按提交序号交付，因而单个 `MainLoop` 内保证提交顺序；不跨标签页加锁；浏览器在存储压力下可能清除站点数据，本库不申请持久化。worker 的定时器被降频或暂停时 tick 变慢，完成事件要等恢复后才交付，但事务在后台照常提交。
- 原生：`MainConfig.data_dir = Some(dir)` 时直接把 `dir` 作为存档根目录（不再拼 namespace）；为 `None` 时用平台数据目录下的 `ccineud/<namespace>`。`namespace` 必须是 `[A-Za-z0-9._-]` 的 1–63 字节串，显式拒绝 `.` / `..` 与路径分隔符，避免越出数据目录。目录下每个键一个文件，键字符集保证文件名安全；写到同目录临时文件再 rename 覆盖；`list` 扫目录并忽略临时文件。I/O 在 main 侧的专属线程上按提交顺序执行，结果经通道回到 main 的 tick 循环；完成后唤醒 main 的线程，避免窗口最小化或遮挡带来的卡顿扩散到 worker。不引入异步运行时。不做 fsync，因此崩溃/断电可能丢失最近一次写或留下临时文件；进程内单键写入仍是原子的。
- 没有系统文件选择器、导入/导出、云同步与目录 API；首版的「文件」是 `Storage` 里的应用内文档（`files` 索引 + `file.<id>`），由 main 负责命名、索引与读写，render 只经消息展示。真实文件对话框与导入/导出留给后续版本。

## 时间与帧率

- `FrameCtx.time` 与 `MainCtx.time` 来自同一套平台单调时钟（秒，自启动起算），各自只用于本侧的动画与计时；仿真时间由 core 的 `t` 决定，本库不参与。
- 两侧的 `dt` 都是上一次回调到本次回调的墙钟差，未钳制；宿主自己钳制（比如上限 0.25 s）并处理失焦暂停。
- render：原生默认开 vsync（交换间隔 1）；`vsync = false` 且给了 `max_fps` 时后端在帧间休眠限速。web 由 rAF 限速，`max_fps` 忽略。
- main：原生由 `MainConfig.tick_hz` 与消息唤醒决定 tick 节奏；web 由 Worker 的定时器驱动。tick 只是回调节奏，仿真步长、加速与暂停由 main 在 `step` 内决定。
- 最小化或遮挡时原生可能不出帧（等待事件），恢复后 render 的 `dt` 会很大，main 的 tick 不因此停摆；web 标签页隐藏时 rAF 暂停，worker 定时器可能被降频，消息与完成事件都等恢复后交付。没有定时器与动画 API。

## 错误、能力与上下文丢失

```rust
struct Caps {
    backend: &'static str,      // "webgl2" / "gl3.3" / "null"，用于日志
    max_texture_size: u32,
    touch: bool,
    ime: bool,
}

enum Error { Init(String), Window(WindowError), Gfx(GfxError), Audio(AudioError) }   // render 侧
enum WindowError { NotAllowed, Backend(String) }
enum GfxError { Unsupported, InvalidTexture, InvalidTarget, OutOfMemory, Lost, Backend(String) }
enum AudioError { Unavailable, Backend(String) }
enum MainError { Init(String) }                        // main 侧：配置错误、线程/Worker 启动失败
enum StorageError { InvalidKey, Quota, Unavailable, Io(String) }
```

`Caps` 只在 render 侧有（窗口、触摸与 IME 都是它的能力）；`MainError` 只在 main 侧有，启动后存档的运行期错误经 `StorageEvent` 返回。`StorageError` 在 web ABI 里用稳定码传输：0=Ok，1=InvalidKey，2=Quota，3=Unavailable，4=Io；TS 只做映射，不解释文本。

- 启动失败：render 的窗口或 GPU 上下文创建失败是致命的（`Error::Init`）；音频失败降级；main 的 `MainLoop::new` 只校验配置（`namespace` 非法等），`spawn` 失败（线程或 Worker 起不来）返回 `MainError`。存档不可用不阻止启动，它以 `StorageEvent` 里的 `Unavailable` 报给 main（见「存档」）。顶层 `Error` 里没有存档：提交时的键错误直接由 `Storage` 的方法返回，运行期错误经完成事件返回。
- 文字失败用 `TextError`（见「文字」）：字体解析失败由 render 决定回退或报错；缺字只回退 `.notdef`，不算错误；图集页满时按 LRU 淘汰，也不报错。
- 绘制期间的后端错误（GL 错误、非法纹理）经 `draw` / `begin_frame` / `end_frame` 的 `Result` 返回；debug 构建断言并记录，release 下 render 可以忽略并继续出帧。公开 API 不因绘制失败而 panic。
- web 上下文丢失只影响 render：发 `GfxLost`，全部纹理失效；浏览器恢复后发 `GfxRestored`，本库重建内部管线，render 重建自己的纹理，文字图集由 `Text` 按代计数自动重建。丢失期间 `draw` 调用被丢弃。main 不受影响，继续跑仿真与存档。
- 日志：本库不写日志文件、不输出到控制台（后端断言除外）；错误带稳定错误码与文本，由各自的宿主（render 的界面 / main 的状态机）决定展示与本地化。
- 没有遥测、崩溃上报与性能统计 API。

## 职责边界

| 职责 | render | main | lib |
|:--|:--:|:--:|:--:|
| 窗口、全屏、标题、光标、DPI | 调用 | 经消息请求 | 实现 |
| GPU 管线、纹理上传、呈现 | 提交 `Draw` | ❌ | 实现 |
| 图元与顶点生成、合批、静态层缓存、相机、命中测试 | ✅ | ❌ | ❌ |
| 文字：字体选择与字节、文本内容、样式、位置、z 序 | ✅ | ❌ | ❌ |
| 文字：字体解析、光栅化、图集、断行、对齐、绘制 | ❌ | ❌ | ✅ |
| 页面内容、控件、菜单、对话框、表单、表格、焦点、z 序 | ✅ | 经消息决定内容 | ❌ |
| 输入事件接收、解释、快捷键映射、拖拽状态机 | ✅ | 只收解释后的消息 | 只发原始事件 |
| 快照与场景数据的绘制组织（图元、LOD、缓存） | ✅ | 只产出快照与状态 | ❌ |
| 仿真推进、游戏规则、存档格式与迁移 | ❌ | ✅ | 只存字节 |
| 声音合成、混音、解码、播放 | ✅ | 只发播放/停止消息 | 只输出 PCM |
| 消息编解码 | `ccineud-common` | `ccineud-common` | 只搬运字节 |
| 本地化、主题、无障碍 | ✅ | 提供文本与状态 | ❌ |

**文字。** render 负责选择字体、提供字体字节（可子集化）、组织文本与样式、决定位置与 z 序；本库负责解析字体、光栅化字形、维护图集、断行、对齐与提交绘制。字体不经过平台字体 API：web 与原生用同一份纯 Rust 光栅器，字形位图一致。这样 render 不必带字体引擎与图集，文字也与其他绘制走同一条 GL 管线；代价是本库多一个字体光栅器依赖与图集管理，字体字节的来源（编译进二进制、宿主资源、下载）仍属于 render 的资源管理。main 不接触字体与文字。

**对话框。** render 自己的控件、布局、焦点、模态与弹窗栈；本库没有 `show_dialog`、没有消息框、没有文件选择器。唯一的平台弹窗是输入法候选窗（见「输入」）。对话框的排版、动画与快捷键都在 render 一处，游戏侧只需要收「确认/取消/输入值」这样的消息。

**批处理。** render 的几何层负责把几何图元转成三角形、按状态分组、维护静态层缓存；`Gfx` 按调用顺序执行、不重排。文字由 `Text` 按 `(图集页, clip)` 合并，仍在调用点插入。

**仿真。** main 在 `step` 里推进 core；core 产出的快照与状态由 main 编码成消息交给 render，render 把它们变成顶点。本库不接触 netlist、snapshot 与句柄，也不做快照到顶点的转换。

### 与 `implementations.md` 的关系

本文的初稿按「main 在窗口线程里同时做仿真与绘制、界面由 main 自绘」写；`implementations.md` 后来把架构改成 B/S 式：`ccineud-main`（worker）与 `ccineud-render`（窗口线程）分离，经 `ccineud-common` 通信，main 不直接调用渲染、输入与声音。本文据此改写，原来的「界面渲染」一节已被 `implementations.md` 删除，不再作为对照。

| 初稿的说法 | 现在 |
|:--|:--|
| 一个 `Platform` 在一帧里处理输入、推进仿真并绘制 | 两侧各一个实例：render 按帧跑、main 按 tick 跑，只经消息通信 |
| 游戏内界面由 main 自绘 | 页面内容与全部界面由 render 绘制；main 只决定游戏行为 |
| main 直接调用 `Gfx` / `Text` / `Window` / `Audio` | main 只能调用 `Storage` 与消息循环；其余服务属于 render |
| 存档在窗口线程，键盘状态在 main | 存档在 main 侧（web 在 Worker 里调 IndexedDB，原生用 main 侧 I/O 线程）；键盘状态在 render |
| wasm 单实例、UI 在窗口线程 | render 与 main 分别是独立的 wasm 实例（主线程与 Worker） |
| `ccineud-ui` 承担 UI | crate 名为 `ccineud-render` |

仍然有效的结论：web 端只用 WebGL2（不做 Canvas2D 后端），`web/` 只装启动、加载页与绑定代码；文字用纯 Rust 光栅器与自建图集，不依赖系统字体；空后端记录每帧的 `Draw` 列表与消息，用于快照测试。

## 模块划分

```
ccineud-lib/
  Cargo.toml          平台 crate 只在 backend；字体光栅器只在 text
  src/
    lib.rs
    runtime/
      render.rs       Platform、Config、FrameCtx、FrameHandler、Flow、事件队列
      main.rs         MainLoop、MainConfig、MainCtx、MainHandler、MainHandle、tick 循环
      message.rs      Message、Outbox、Inbox、跨线程通道与唤醒
    window.rs         Window、Cursor、全屏与 IME 定位
    gfx/
      mod.rs          Gfx、TextureDesc、Draw、Vertex、Mat4x4f、Blend、DepthMode、FrameDesc
      mat.rs          4×4 矩阵、乘法、像素投影
    text/
      mod.rs          Text、TextStyle、TextRun、TextMetrics、TextLayout、LineMetrics、TextError
      font.rs         字体解析、cmap、度量
      raster.rs       字形光栅化
      atlas.rs        图集、装箱、脏块上传、上下文丢失重建
      layout.rs       断行、对齐、省略号、光标与命中测试
      draw.rs         字形四边形与 Draw 提交
    input.rs          Event、Key、Mods、Pointer、IME 事件
    audio.rs          Audio、AudioFormat、AudioState
    storage.rs        Storage、OpId、StorageEvent、键规则、EntryInfo、请求队列
    clock.rs          单调时钟、vsync / max_fps 与 tick 的 pacing
    error.rs          Error、MainError 与各服务的错误类型
    backend/
      mod.rs
      native/         winit + GL 上下文 + glow + cpal + std::fs + 线程
      web/            wasm 导入声明、事件解码、线性内存、render 与 main 两套导出入口
      null/           记录型空后端
web/
  src/render/         TypeScript 的 render 实例绑定：DOM / WebGL2 / 输入 / IME / AudioWorklet
  src/main/           TypeScript 的 main 实例绑定：Worker 启动、消息转发、IndexedDB
```

依赖方向：`runtime` 依赖各服务类型；`text` 依赖 `gfx` 与纯 Rust 字体光栅器，`gfx` 不依赖 `text`；`runtime/render` 只装配 window / gfx / text / input / audio，`runtime/main` 只装配 storage 与消息通道，二者互不依赖；`backend/native` 与 `backend/web` 按 `cfg(target_arch)` 互斥选择，`backend/null` 常驻；公开类型不泄露后端。`unsafe` 只允许出现在 `backend/` 的 GL/FFI/ABI 边界（`backend/native` 的 GL 上下文与 FFI、`backend/web` 的 `extern "C"` 与线性内存访问）；公开 API 全部安全。

### 原生后端

- render 侧：`winit`（窗口、事件、IME）+ `glutin` 或等价（GL 上下文）+ `glow`（GL 函数）+ `cpal`（音频）。main 侧：`std::thread` + 通道 + `std::fs`（存档）。这些依赖只出现在 `backend/native`，不向上泄漏。
- 线程布局：render 在窗口线程（macOS 必须在主线程），`MainLoop::spawn` 起后台线程跑 main。消息经一对线程通道双向投递；render 侧用 `EventLoopProxy` 唤醒事件循环，main 侧由自己的定时器与通道唤醒。两侧不共享可变状态，`Message` 的字节在投递时整体 move 过去。
- 存档 I/O 线程属于 main 侧：`std::thread` + 通道，按提交顺序执行读、写、删除与列表；结果经 `std::sync::mpsc` 回到 main 的 tick 循环，在 tick 开始时并入 `storage_events`。`MainLoop` 析构（或 main 返回 `Exit`）时先停止接收新请求，再让线程把队列做完（写与删除不丢）后 join。
- 文字用同一份纯 Rust 光栅器，不链接 FreeType / CoreText / DirectWrite，也不读系统字体；字形位图只取决于 render 传入的字体字节。
- OpenGL 3.3 core 或 GLES 3.0；创建失败时启动报明确错误，不静默降级。
- Wayland/X11 的 DPI 与输入法差异只落在后端。
- GL 上下文丢失按致命错误处理（原生平台很少发生）；音频设备线程与 render 线程通过环形缓冲通信。

### web 绑定

web 上有两个独立的 wasm 实例：主线程的 render 实例（链接 lib 的 render 部分 + `ccineud-render`）与 Worker 里的 main 实例（链接 lib 的 main 部分 + `ccineud-main` + `ccineud-core`）。两侧的 TypeScript 只做「启动 + 平台绑定」，不含游戏逻辑，也不解释消息内容——消息的编解码在 Rust 侧。

- 不用 `wasm-bindgen`：Rust 侧用 `extern "C"` 声明导入、用 `#[no_mangle] extern "C"` 导出入口；TypeScript 用 `WebAssembly.instantiateStreaming` 组装 imports。主线程 TS 先创建 Worker 并启动其中的 main 实例，再启动 render 实例；本库的消息通道在对方还没就绪时缓冲，不丢消息。
- 实例与 ABI：`Platform::run` 与 `MainLoop::spawn` 在 web 上都把「实例 + 已装箱的 handler」变成 `inst`，经导入 `js_attach(inst)` 交给各自的 TS；TS 只保存这个指针，render 侧在 `js_attach` 里启动 rAF、main 侧启动 tick 定时器，之后每次调用都显式传回。render 的导出是 `render_frame(inst, timestamp_ms)`、`render_push_*(inst, ...)`、`render_destroy(inst)` 与内存管理入口；main 的导出是 `main_tick(inst, timestamp_ms)`、`main_push_message(inst, ptr, len)`、`main_storage_result(inst, op, status, has_value, ptr, len)`、`main_destroy(inst)` 与内存管理入口。所有导入也都带 `inst`；Rust 不用全局或线程局部保存实例。完整签名表由 `backend/web` 的 `abi.rs` 与 `web/src/render/abi.ts`、`web/src/main/abi.ts` 共同维护。
- 消息通道：render 侧的 Rust 在帧末把待发消息交给导入 `js_send_to_main(inst, ptr, len)`，TS 复制成 `ArrayBuffer` 后 `postMessage` 给 Worker（可转移所有权，零拷贝）；Worker 收到后调 `main_push_message(inst, ptr, len)` 写入 main 的队列。反方向由 `js_send_to_render(inst, ptr, len)` 与 `postMessage` 回到主线程。TS 不解析、不改写这些字节。
- 窗口与帧（render）：`js_window_set_title(inst, ptr, len)`、`js_window_set_size(inst, w, h)`、`js_window_set_fullscreen(inst, on)`、`js_window_set_cursor(inst, cursor)`、`js_window_set_cursor_visible(inst, visible)`、`js_window_set_ime_active(inst, active, caret_ptr)`；`js_gfx_begin_frame(inst, desc_ptr)`、`js_gfx_end_frame(inst)`、`js_gfx_create_texture(inst, desc_ptr, pixels_ptr, len)`、`js_gfx_write_texture(...)`、`js_gfx_destroy_texture(...)`。
- 数据通道：所有 `(指针, 长度)` 对只在本次调用期间有效；TS 每次调用都重新取 `memory.buffer` 的视图（内存增长会让旧视图失效）。顶点与像素数据直接在 wasm 线性内存里读，不先复制到 JS 堆。
- 内存分配：TS → Rust 的字符串与字节（输入事件、消息、存档结果）通过各实例的 `alloc(inst, len) -> ptr` / `free(inst, ptr, len)` 写入线性内存；也可以使用单次调用暂存区（`scratch(inst, len) -> ptr`），指针在本次调用期间有效。Rust → TS 的数据（`Draw` 顶点、纹理像素、PCM、消息字节）仍只在调用期间有效，TS 需要保留时必须自己拷贝。
- 绘制（render）：Rust 侧每次 `draw` 调一次 `js_gfx_draw(inst, ...)`，参数是状态（含 16 个 `f32` 的变换矩阵与深度模式）与顶点区间的 `(ptr, count)`；TS 用 `Float32Array` / `Uint8Array` 视图读取后调 WebGL2。纹理创建与更新同理。
- 文字（render）：字体字节由 render 传进 wasm，本库在 wasm 内光栅化字形，并用同一套 `js_gfx_*` 上传 `R8` 图集；TS 不参与文字光栅化，也不使用 Canvas2D 文本。
- 输入（render）：TS 在 DOM 事件里立即调 `render_push_*(inst, ...)`，Rust 按到达顺序入队；字符串以 UTF-8 指针加长度传入。rAF 每次调 `render_frame(inst, timestamp_ms)`，Rust 侧跑一帧。
- 音频（render）：一次 `js_audio_push(inst, ptr, frames)`，TS 复制后 `postMessage` 给 AudioWorklet；不依赖 SharedArrayBuffer，因而不需要 COOP/COEP 响应头。自动播放策略：TS 在第一个 `pointerdown` / `keydown` 里尝试 `AudioContext.resume()`。
- 存档（main，Worker 里）：四个导入 `js_storage_read(inst, op, key_ptr, key_len)` / `js_storage_write(inst, op, key_ptr, key_len, ptr, len)` / `js_storage_remove(inst, op, key_ptr, key_len)` / `js_storage_list(inst, op)`，外加导出 `main_storage_result(inst, op, status, has_value, ptr, len)`。`has_value` 只对 Read 有意义：1 = `Some`（包括空字节值），0 = `None`；其它请求传 0。`ptr/len` 的内容：Read 是原始字节；List 是小端 `u32 count`，随后每项 `u32 key_len + key bytes + u64 size`；Write/Remove 无负载。`op` 由 Rust 的 `Storage` 分配并传入，TS 原样回传；TS 在导入里立即把键与字节拷成 JS 值、开 IndexedDB 事务，事务结束（`onsuccess` / `onerror` / `onabort`）时把结果或错误码经导出交回 Rust 的完成队列。Rust 侧按 `op` 暂存乱序完成的结果，按提交序号交付，保证全局 FIFO；Web 后端也可以只保留一个 in-flight 请求。`status` 是 `StorageError` 的稳定枚举码（0=Ok，1=InvalidKey，2=Quota，3=Unavailable，4=Io）。字节不经 base64、不转字符串。禁用存储、打开失败映射为 `Unavailable`，配额错误映射为 `Quota`。`Flow::Exit` 之后状态被销毁，TS 不再调用 `main_storage_result`（事务照常提交，结果丢弃）。Rust 侧不直接触 DOM 或 IndexedDB。
- 运行状态：TS 保存 `js_attach(inst)` 交出的指针，每次回调把它传回来；main 先返回 `Exit` 时，本库经内部通知让 render 结束帧循环，主线程 TS 停掉 rAF 并调用 `render_destroy(inst)`，Worker 侧在退出后停止定时器并调用 `main_destroy(inst)`；render 侧无法继续出帧而返回 `Exit` 时本库停掉 main。之后两侧忽略所有 DOM、消息与 IDB 回调。已发起给 IndexedDB 的事务不因 wasm 状态销毁而取消（字节在提交时已拷进 JS 堆）；只有 TS 主动终止 Worker 时才会中断。
- 上下文丢失（render）：TS 监听 `webglcontextlost` / `webglcontextrestored`，转发 `GfxLost` / `GfxRestored` 并在恢复后重建 GL 对象；render 自己的纹理由 render 重建，文字图集由 `Text` 自动重建。
- 启动错误与 wasm trap：各自侧的 TS 捕获后显示加载页错误或 Worker 内的日志，停掉 rAF / 定时器；若已经 `js_attach`，调用对应的 `destroy(inst)` 释放；不把异常抛回 Rust。

### 空后端

`Headless` 由 `headless` 特性启用（接口测试与工具用），在同一进程里同时提供 render 与 main 两侧的空实现：`frame` 跑 render 的一帧，`tick` 跑 main 的一 tick，消息在两者之间手动传递。驱动之外，它还提供虚拟时钟、内存存档的字节级访问、存档故障注入与完成顺序日志，让时间、存档、故障与投递时序都能被确定性地驱动：

```rust
struct Headless { ... }

impl Headless {
    fn new(render: Config, main: MainConfig) -> Headless;

    // 驱动
    fn frame<H: FrameHandler>(&mut self, handler: &mut H, events: &[Event], to_render: &[Message]) -> Flow;
    fn tick<H: MainHandler>(&mut self, handler: &mut H, to_main: &[Message]) -> Flow;

    // 虚拟时钟
    fn set_clock(&mut self, time: f64, dt: f32);
    fn clock(&self) -> (f64, f32);
    fn tick_index(&self) -> u64;

    // 内存存档访问
    fn storage(&self) -> StorageView<'_>;
    fn storage_mut(&mut self) -> StorageMut<'_>;

    // 存档故障注入与完成顺序
    fn fail_next_storage(&mut self, err: StorageError);
    fn fail_storage(&mut self, fault: StorageFault, err: StorageError);
    fn clear_storage_faults(&mut self);
    fn set_completion_order(&mut self, order: CompletionOrder);

    // 观察
    fn frames(&self) -> &[FrameRecord];      // 每帧的 Draw 拷贝（含顶点）
    fn to_main(&self) -> &[Message];         // 最近一次 frame 期间 push 的消息
    fn to_render(&self) -> &[Message];       // 最近一次 tick 期间 push 的消息
    fn storage_trace(&self) -> &[StorageTraceEntry];
    fn take_storage_trace(&mut self) -> Vec<StorageTraceEntry>;
}

struct StorageView<'a> { ... }
impl<'a> StorageView<'a> {
    fn get(&self, key: &str) -> Option<&[u8]>;
    fn entries(&self) -> Vec<EntryInfo>;     // 键字节序升序，size = 字节长度
}

struct StorageMut<'a> { ... }
impl<'a> StorageMut<'a> {
    fn inject(&mut self, key: &str, bytes: &[u8]) -> Result<(), StorageError>;
}

struct StorageFault {
    kind: Option<StorageOpKind>,       // None = 任意请求
    key_prefix: Option<&'static str>,  // 只匹配 Read/Write/Remove 的键
}

enum StorageOpKind { Read, Write, Remove, List }
enum CompletionOrder { Fifo, Reverse }

enum StorageTracePhase {
    Submitted,                                      // 提交
    Completed { result: Result<(), StorageError> }, // 后端通知完成（可能乱序）
    Delivered,                                      // 进入 MainCtx.storage_events
    Discarded,                                      // 退出时丢弃
}

struct StorageTraceEntry {
    tick: u64,
    op: OpId,
    kind: StorageOpKind,
    key: Option<String>,   // List 为 None
    phase: StorageTracePhase,
}
```

固定窗口尺寸、内存存档、丢弃音频、记录纹理创建与绘制。文字光栅化在 CPU 侧完成，`Text` 的图集与字形四边形同样记录进 `Draw` 列表，可以直接断言文字布局。render 的单元测试与 UI 布局快照跑在 `frame` 上；main 的存档与状态机测试跑在 `tick` 上；两侧联调时把一侧的 `to_*` 喂给另一侧，不需要 GPU、线程与窗口。

内存存档同样是异步的：`tick` 结束时按提交顺序执行本 tick 的请求，完成事件入队，下一次 `tick` 交付。于是测试里「提交 → `tick` 一次 → 断言没有结果 → 再 `tick` 一次 → 收到完成事件」与真实后端一致。执行与可见性始终严格按提交顺序（同一 tick 内先 `Write` 后 `Read` 必须读到新值）；`set_completion_order(Reverse)` 只把「后端通知完成」的顺序倒过来，用来验证按 `OpId` 缓冲、按提交序交付的完成队列：空后端必须复用与真实后端同一段队列逻辑，不得在空后端另写一条直接按提交序放过的路径，否则乱序用例会退化成空断言。

虚拟时钟是空后端唯一的时间来源：`frame` 与 `tick` 都把最近一次 `set_clock` 的 `time`/`dt` 填进 `FrameCtx`/`MainCtx`，`tick` 不自行累加时间，也不读系统时钟；`time` 是自启动起的秒数，`dt` 是墙钟差。原样传递，不钳制、不取整、不拒绝 `dt = 0`、负值、极大值与 `NaN`/`Inf`，钳制与暂停仍由宿主（这里是测试）处理。`tick_index` 从 0 开始、每次 `tick` 加一（`frame` 不计），`StorageTraceEntry.tick` 用它；断言只看相对关系，不依赖绝对起点。`Headless::new` 的初始时钟为 `(0.0, 0.0)`。

内存存档的读写：`get` 区分 `Some(&[])` 与 `None`，`entries` 与 `Storage::list` 同序；每个 `Headless` 一份独立存档，`new` 时为空，不跨实例共享、不落盘。`inject` 立即改内存存档，按字节拷贝、不产生完成事件、不进 trace，只为在打开文件前摆好初始状态；它绕过「请求 + 完成事件」但仍在 `Storage` 的键规则内，非法键返回 `InvalidKey`，且只能在 tick 之间（含首 tick 之前）调用（此时本 tick 的请求已执行完，不会改写已生成的完成事件）。

存档故障只改请求的完成结果，不改提交校验：`fail_next_storage` 只作用于下一个被接受的请求；`fail_storage` 按 `kind` 与 `key_prefix` 匹配、按提交顺序逐个消费、不限次数，直到 `clear_storage_faults()`。请求仍被接受、`OpId` 仍分配、完成仍恰一次且仍在提交的下一 tick。失败保持事务性：`Write` 失败不改旧值与不产生半写，`Remove` 失败不删键，`Read`/`List` 失败不回退到旧值或空列表；清除故障后同一请求必须能成功。错误按变体比较，不比较 `Io(String)` 的文本。

`storage_trace` 记录每个请求的阶段：`Submitted`、`Completed`（tick 末执行，`Reverse` 时同 tick 内倒序）、`Delivered`（下一次 tick 开始交付）、`Discarded`（退出丢弃）。`Delivered` 恰好一次、晚于 `Submitted`、且顺序等于提交顺序。`tick` 返回 `Exit` 时，本 tick 已提交的写与删除照常执行并落盘，但完成事件不交付、一律记 `Discarded`；内存后端在 tick 末同步执行，所以不存在「尚未执行」的请求，「未完成」表现为完成事件未交付、读/列表结果消失。退出后只允许只读查询（`storage()`、`storage_trace()`、`frames()`、`to_*`、`clock()`），不再调用 `tick`/`frame`。长跑测试用 `take_storage_trace()` 取走并清空日志，避免无界增长。

这些钩子与产品的 `Platform`/`MainLoop`/`Storage`、`FrameCtx`/`MainCtx`、消息与存档协议、tick 时序完全隔离：它们只在 `#[cfg(feature = "headless")]` 下编译，真实后端仍用单调时钟与真实存储，产品路径不因空后端而多出分支，也不引入 `Rc`/`Arc`/`Cell`/`RefCell`/`unsafe`。集成测试使用的具体接口与语义见 `doc/integration-test.md` 的 lib 小节，两处冲突时以那边的测试要求与本文的产品语义中更严格者为准，并在实现时收口。

## 不变量与测试

架构层面必须守住的不变量（都可测试）：

- **依赖边界**：`ccineud-lib` 不依赖 `ccineud-core`、`ccineud-main`、`ccineud-render` 与 `ccineud-common`；公开 API 不出现平台类型；两侧只经公开 API 使用本库，render 与 main 互不依赖。
- **API 面**：公开类型里没有控件、界面布局、对话框、菜单、文件选择器；文字只有 `Text` / `TextStyle` / `TextRun` / `TextLayout` 这类渲染原语（排版查询是只读的），没有输入框、编辑、选区与控件焦点；`FrameHandler` 与 `MainHandler` 各只有一个方法；main 侧没有 `Gfx` / `Text` / `Window` / `Audio`。
- **无生命周期**：除 `FrameHandler::frame` 与 `MainHandler::step` 外没有回调；输入事件只经 `FrameCtx.events`、消息只经 `FrameCtx.messages` / `MainCtx.messages`、存档完成只经 `MainCtx.storage_events` 拉取，都在回调后清空；没有 start/stop/resume/pause 事件。
- **帧与 tick**：`begin_frame` 与 `end_frame` 配对；`draw` 只在帧内；一帧最多一次默认目标且必须是最后一次；同一帧不得采样正在渲染的目标；离屏目标尺寸等于目标纹理尺寸且其 `TextureDesc.target = true`；默认目标的 `clear` 必须是 `Some`；使用深度测试的默认目标 pass 必须给 `clear_depth`。
- **消息**：本库只搬运不透明字节，不解析、不改写；`push` 的顺序就是投递顺序，对方在下一次回调按序交付，回调期间不可见；两侧不共享内存，也没有跨侧的回调重入；一方结束时不丢已投递的消息（退出通知除外）。
- **坐标**：全部事件、裁剪与默认目标尺寸用物理像素、y 向下；`Window::size()` 等于默认目标尺寸；`scale_factor` 与后缓冲尺寸一致；`Mat4x4f::pixel_projection(w, h)` 与后端的视口变换一致（像素 `(0, 0)` 在左上，`z ∈ [0, 1]` 即窗口深度）。
- **顺序**：`Gfx` 的调用顺序等于绘制顺序，不合批、不重排；深度测试开启时遮挡由深度决定，但混合仍按提交顺序；`Text::draw_batch` 只在一次调用内按 `(图集页, clip)` 合并字形，不跨调用重排。
- **深度**：深度缓冲只存在于默认目标与 `TextureDesc.depth = true` 的离屏目标上，尺寸与颜色一致、随目标销毁；深度函数固定 `LessEqual`，`Off` / `Test` / `TestWrite` 与 `glDepthMask` 的组合一致；无深度目标上的深度操作在 debug 断言、release 返回 `InvalidTarget`。
- **纹理**：`TextureId` 有明确生命周期；写越界、格式不符与未初始化目标返回错误；上下文丢失后全部失效；`R8` 与 `Rgba8` 的采样语义与本文一致；离屏目标的深度附件随 `target + depth` 创建与销毁。
- **颜色与混合**：各后端公式、sRGB 状态、深度函数与深度范围、dither/MSAA 设置一致；同一 `Draw` 列表在原生与 web 上得到同一画面（截图比对允许 ≤1 LSB 的颜色误差）。
- **文字**：`Text` 建在 `Gfx` 之上，`Gfx` 没有字体 / 文字 API；图集是 `R8`，文字一律 `Blend::Alpha` + 顶点色 + `DepthMode::Off`；字形上传在引用它的 `draw` 之前；`measure` / `layout` / `caret_rect` / `hit_test` 不产生纹理与绘制，且与 `draw` 使用同一套断行与取整规则；同一字体字节加同一取整字号在各平台得到同一字形位图；缺字回退 `.notdef`，不 panic；图集淘汰延后到本次 `draw` / `draw_batch` 提交之后，批内可临时超页但同一批已引用的页不回收；CPU 位图缓存有上限，淘汰后可从字体字节重光栅化；上下文丢失后按 `Gfx` 代计数自动重建，不留失效 `TextureId`。
- **输入**：只交付给 render；每帧一次、按序、不丢；resize 在帧前生效；`Event::Text` 仅在文本输入激活时发；指针捕获与释放正确；多指 `id` 稳定。
- **IME**：组合串与光标下标正确；关闭后不再发 `Event::Text` 与 `Event::Ime`；候选窗位置随 `caret`。
- **音频**：只在 render 侧；`push` 记账正确（返回写入帧数，不越界）；欠载静音；暂停与静音后端不阻塞；音频线程不回调、不碰 render 状态。
- **存档**：只在 main 侧；键规则；进程内单键原子；请求按提交顺序（全局 FIFO）执行；main 结束前除 Exit 丢弃的未完成 Read/List 与已产生未交付的完成事件外，每个被接受的请求恰好一个完成事件、`OpId` 不复用不混淆；完成不早于提交的下一 tick；往返一致；`write` 提交后即可复用调用方的缓冲区；配额与不可用错误经完成事件可恢复；退出后已提交的写与删除不丢；原生正常退出时不留临时文件（崩溃除外）。
- **空后端**：能跑 render 的一帧与 main 的一 tick，两侧消息可以手动串联；`Draw` 与消息列表快照稳定；时间与 `dt` 完全由 `set_clock` 注入、不读系统时钟；内存存档可字节级读写并注入损坏档；可注入定向存档故障（配额、不可用、IO）；完成、交付与丢弃的顺序可观察，且复用产品同一条完成队列；退出后写与删除已落盘、未交付的完成事件被丢弃；全部钩子只在 `headless` 特性下。
- **不 panic**：非法参数在 debug 断言，release 返回错误或忽略；绘制失败不 panic。
- **线程**：render 的公开调用都在窗口线程，main 的都在自己的 worker 线程；音频线程只碰环形缓冲；存档 I/O 线程只碰自己的队列与文件，完成结果经队列回 main；两侧之间只有消息字节。
- **web 绑定**：Rust 不触 DOM / Worker API；TS 无游戏逻辑、不解释消息；所有导出/导入都以 `inst` 显式传递，Rust 无全局/线程局部实例；两侧各经 `js_attach` 交指针、各自的 `destroy` 释放；TS→Rust 的字符串/字节经 `alloc`/`free` 或调用期暂存区，Rust→TS 的指针只在调用期有效；不要求 SharedArrayBuffer；消息经 `postMessage` 转移；IndexedDB 字节往返（不经 base64）；Read 用 `has_value` 区分 `None` 与空值；存档按 `op` 乱序完成、按提交顺序交付，配额错误映射；上下文丢失与恢复；内存增长后重建视图。
- **性能**：draw 数与顶点量在预算内；staging 复用，稳态无堆分配（render 侧）；不因每帧创建纹理而增长；存档的搬运不阻塞 render 的帧。
- **单窗口、单上下文**：一个 `Platform` 对应一个窗口与一个 GPU 上下文；一个进程只有一个 `MainLoop`。

测试手段：空后端跑 render 的 UI 场景并比对 `Draw` 列表，跑 main 的状态机并比对消息；main 的时间、存档字节、故障与完成顺序用空后端的虚拟时钟与内存存档钩子验证；原生的开窗冒烟（画一帧、人工看）；web 端用浏览器手工或端到端脚本验证输入、IME、音频、存档（含异步完成与配额拒绝）、resize、上下文丢失（`WEBGL_lose_context`）与两侧消息往返；音频记账与存档往返（多步 `tick` + 完成事件）用空后端单测；文字用空后端做断行、对齐、省略号、缺字、光标矩形与命中测试的单测，以及字形 `Draw` 列表快照；固定 `Draw` 列表在原生与 web 上截图比对，颜色误差允许 ≤1 LSB。

## 扩展点

- **新后端**：实现同一组服务即可（wgpu、Metal、Direct3D、EGL/ANGLE、移动端、主机）。公开契约与 GL 解耦，后端可以换实现方式。
- **索引与实例化**：`Draw` 增加索引或 `DrawInstanced`，现有的无索引批次接口不变。
- **深度扩展**：可配置深度函数、模板测试、深度纹理与回读、MSAA 目标、子视口与多视口。
- **更多纹理格式**：sRGB、RGBA4444、A8、mipmap、压缩纹理。
- **文字能力**：字体回退链、复杂文种 shaping（阿拉伯文、天城文等）、双向文本、竖排与旋转、富文本 span、下划线 / 删除线、subpixel 定位、hinting、SDF/MSDF、可变字体、系统字体后端。
- **剪贴板、文件选择器、通知**：作为独立平台服务加，不混进窗口与绘制。剪贴板与通知天然属于 render 侧；文件选择器由 render 弹平台对话框、把选中的字节或路径编成消息交给 main。
- **存档扩展**：批量提交与多键事务、导入/导出文件、云同步、容量查询（`navigator.storage.estimate`）与持久化申请（`navigator.storage.persist`）；都可以在现有「请求 + 完成事件」之上加请求类型与事件变体，不改已有调用。
- **消息通道扩展**：压缩、批量合并、丢弃过期消息的序号约定、共享内存（SharedArrayBuffer）与结构化传输；都在通道内部实现，`Message` 的字节契约不变。
- **手柄、震动与触觉**：输入事件与设备服务扩展。
- **截图与回读**：`read_pixels(target)` 一类只读入口，供 golden test 与截图功能。
- **多窗口**：目前明确不做；单窗口单上下文是当前的约束。
- **WebGPU 后端**：实现同一契约即可，不需要改公开 API。
