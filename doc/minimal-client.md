# 最小可运行 wasm 客户端（WebGL2 欢迎页）

## 目标与验收

新增 `ccineud-wasm`（`modules/wasm`），包含两个 wasm bin：

- `ccineud-front`：主线程，运行 `ccineud-client`，只渲染客户端外壳的标签栏 + 欢迎页；渲染后端为 **WebGL2**。
- `ccineud-server`：Web Worker 中的占位 bin，只导出 boot 入口，证明双实例架构可行，不实现协议与仿真。

JS 侧只做平台绑定：创建 WebGL2 context，并把 `RenderApi` 需要的全部 WebGL API 逐个以 `env` 导入提供给 wasm；wasm 内用这些导入实现 `RenderApi`（shader、VAO/VBO、纹理、绘制、状态）。不引入 wasm-bindgen 或 npm 依赖；wasm 侧只在 `imports.rs` 的 extern 调用与两个 bin 的 `#[no_mangle]` 导出属性上保留最小 `unsafe`，其余代码不出现 `unsafe`。

验收：

- `cargo build -p ccineud-wasm --target wasm32-unknown-unknown --release --bins` 产出 `ccineud-front.wasm` 与 `ccineud-server.wasm`。
- 浏览器打开页面后能看到标签栏（“欢迎”）与居中的欢迎卡片（`ccineud`、`新建文档`、`打开文档`），窗口缩放时重新布局，指针按下/抬起有按钮视觉反馈；全部由 WebGL2 绘制。
- Worker 能加载 `ccineud-server.wasm` 并回报 ready；前端继续运行。
- 没有服务端连接、没有文档、没有世界视图时 `Client::main_loop` 不 panic；`DialogState::None` 不吞点击。
- `cargo test --workspace` 全绿；新增 UI、derive、client 帧测试；Node WebGL mock smoke 与 Edge headless 截图验证通过。
- 除 `modules/wasm/src/frontend/imports.rs` 的 extern 调用与两个 bin 的 `#[no_mangle]` 导出属性外，新代码不含 `unsafe`；`Rc`、`Arc`、`Cell`、`RefCell` 仍为零。

## 范围与明确不做

本轮实现：

- `ccineud-ui` 中欢迎页路径需要的控件与容器：`Label`、`Button`、`Vec`、`Option`、`Box`、tuple、`Row`、`Columns`、`Stack`、`Region`，以及 `IndexedEvents`。`Vec`/tuple 固定横向、gap 0；`Row`/`Columns`/`Stack` 直接持有子元素 `Vec`，`Row`/`Columns` 各自持有 gap。
- `ccineud-ui-macros` 生成的 `Measure/Layout/Render/HitTest/Focus::is_focused`；`Click`/`Input`/`clear_focus` 已实现，保持不动。
- `ccineud-client` 的渲染与外壳最小链路：`gfx`、`InputState`、`Session`、`Resources`、`ClientDocumentPart::new`、`Shell` 欢迎页帧、`Client::{new,set_limits,set_resource_pack,main_loop}`。
- `ccineud-wasm` 的 WebGL2 `Renderer`、ABI、双 bin、JS/HTML/构建/服务/smoke 脚本、文档与进度记录。

本轮不做：

- WebSocket/消息协议、`Connected`/`Message` 事件、worker 与前端通信、资源包加载。
- 文档镜像 `workspace::apply`、世界/单线图视图、游戏标签与游戏面板。
- 新建/打开对话框及其表单。欢迎页两个按钮的 handler 本轮为空实现并注明延期原因：没有服务端时 `catalog`/`presets` 为空，表单无可填可提交的内容；按钮仍有按下/抬起视觉与完整事件分派。
- 键盘、文本输入、滚轮、IME；本轮只接 resize、指针移动/按下/抬起/离开、时钟。
- WebGL1 回退、MSAA 以外的抗锯齿策略、深度排序策略、多行文本、粗线 `Primitive::Lines`（WebGL 线宽固定 1）。

## 架构决策

- 目录按用户确认使用 `modules/wasm`，包名 `ccineud-wasm`；workspace `members` 增加该目录。
- bin 名 `ccineud-front`、`ccineud-server`；输出文件同名。两个 bin 的 `fn main() {}` 只是占位，不会被自动执行；初始化走显式导出函数。
- 共享实现放 `modules/wasm/src/lib.rs` 的普通 Rust 函数，`#[no_mangle]` 包装只放在各自 bin，避免前端 ABI 泄漏到 worker。
- 不用 wasm-bindgen：Rust 用 `#[link(wasm_import_module = "env")] extern "C"` 在 `imports.rs` 声明导入，并封装成安全函数；JS 用 `WebAssembly.instantiate` 的 `env` 对象提供。所有 WebGL 状态与绘制调用都从 wasm 发起；JS 只做参数转接。
- 全局状态用 `OnceLock<Mutex<Option<Front>>>`，`Front { client, renderer, pending_events }`；`Client: Send`。JS import 内禁止回调 wasm 导出，避免锁重入。
- 矩阵变换、齐次除法、NDC 计算在 Rust 完成；shader 只接收 clip 坐标，不接收 `Mat4`。文本尺寸与基线的屏幕空间定位也在 Rust 完成。
- `unsafe` 只允许出现在两个地方：`imports.rs` 的 extern 声明/调用（文件级 `#![allow(unsafe_code)]`），以及两个 bin 的 `#[no_mangle]` 导出函数（逐函数 `#[allow(unsafe_code)]`）。`lib.rs` 用 `#![deny(unsafe_code)]`，`render.rs`/`mod.rs`/`abi.rs` 不出现 `unsafe`。不实现 JS→Rust 字符串的 alloc/free；本轮没有文本输入。Rust→JS 只传只读切片指针，JS 立即消费，不保存 view。
- 文本是唯一非 WebGL 的光栅化：WebGL 没有字形光栅器，由 JS 用 Canvas2D 把一段文字画成 RGBA 像素并导入为纹理；wasm 负责创建/上传纹理、构造四边形、着色与绘制。`TextMetrics` 也由 JS `measureText` 提供。这是平台层的字体缝，不把 UI 绘制交给 Canvas2D。

## UI 与 UI 宏

### `ccineud-ui`

`modules/ui/src/controls.rs`：

- 把单一 `leaf_widget!` 宏拆成按控件生成的实现；本轮实现 `Label`、`Button`，其余 `TextInput`、`Checkbox`、`Select`、`RadioGroup`、`Slider` 继续保留 `todo!()` stub 宏。
- 不定义全局 padding 常量：padding 是 `Button` 的字段 `padding: Vec2`，由每个按钮各自持有，不同按钮可以用不同 padding（`Button` 构造时给定具体值）。
- `Label`：measure 用 `TextMetrics::measure(text, font_size)`；layout 保存 rect；render 以 `rect.center().y + font_size * 0.35` 为基线左对齐；hit 恒 false；focus/click/input no-op。
- `Button`：measure 为文字尺寸加自身的 `padding`（宽高各加两倍 padding）；layout 保存 rect；render 在 pressed && enabled 时填充 `theme.accent`，否则 `theme.panel`，文字按 painter 度量水平居中；`hit_test = enabled && rect.contains(pos)`；`on_click` 仅在 enabled 时置 `pressed = true`；`on_input` 收到 `PointerButton { pressed: false }` 或 `PointerLeft` 时清 `pressed`；focus 恒 false。
- Label/Button 共用私有基线辅助函数。

`modules/ui/src/seq.rs`：

- `Vec<T>`：固定横向排布、gap 0；measure 取宽度和与最大高度，layout 从左到右分配 rect；render 顺序、hit any、focus 聚合、click/input 顺序转发。需要纵向或 gap 时使用 `Row`/`Columns`。
- `IndexedEvents`：`hit_index` 反向扫描；`on_click_at` 越界静默返回。
- `Option<T>`：None 零尺寸、全部 no-op/false；Some 完全转发。
- `Box<T>`：全部转发。
- tuple：用宏生成 1..=8 元；与 `Vec` 一样固定横向、gap 0，解构引用后按字段顺序 measure/layout/转发。

`modules/ui/src/container.rs`：

- `Row<T>`/`Columns<T>`/`Stack<T>` 的 `children: Vec<T>`（`T` 是元素类型）：Row 横向、Columns 纵向并各自使用字段 `gap`，Stack 所有 child 同一 rect；容器的 measure/layout 自己迭代子元素，不再通过上下文传 layout/gap。`sequence_container!` 只用于 Row/Columns 的公共转发，Stack 单独实现。容器的 `IndexedEvents` 按 `T: HitTest + Click<C>` 实现，`path` 可直接指向这些容器。
- `Region<T>`：measure 委托 child；layout 忽略父 rect、只用自己的 `rect`；render 先画 `background` 再画 child；hit 用自身 `rect`；click 先检查 `self.rect.contains(event.position)` 再转发 child；focus/input/IndexedEvents 转发。
- `Dialog<T>` 本轮保留 `todo!()`（modal 恒 `None`，不可达）。

### `ccineud-ui-macros`

在 `modules/ui-macros/src/lib.rs` 生成：

- `Measure`：不读写 `MeasureCtx` 的布局字段；按本类型的 `#[ui(layout)]`/`#[ui(gap)]` 对 widget 字段求和或取最大，struct 按字段求和/取最大，enum 按 variant 转发，unit 为零尺寸。字段里直接放的 `Vec`/tuple 按自身固定横向、gap 0 测量；需要纵向集合时必须显式包 `Columns`。
- `Layout`：同样不读写上下文布局字段；按本类型的 layout/gap 给每个 widget 字段重新 measure 后分配 rect；Row 交叉轴铺满高度、Column 交叉轴铺满宽度、Stack 同 rect；enum 转发。
- `Render`：按字段/variant 顺序转发。
- `HitTest`：任一 widget 字段命中；unit variant/无字段为 false。
- `Focus::is_focused`：任一 widget 字段为真；enum 转发，unit 为 false。
- `Layout` 的泛型上界从 `T: Layout` 改为 `T: Measure + Layout`（layout 内要重新 measure），与 `Vec`/tuple/容器的既有上界一致。
- `WidgetSpec::arrangement`/`gap` 只作为编译期字段排布规格，由生成的 Measure/Layout 直接使用，不写入任何上下文；移除 `dead_code` 标记。
- `#[ui(layout)]`/`#[ui(gap)]` 在解析期校验取值，生成体按它们排布字段。

## `ccineud-client` 最小链路

### `gfx.rs`

- 实现 `Mat4::mul`、`Mat4::transform`（列主序）。
- `screen_transform(viewport)`：`x' = 2x/w - 1`、`y' = 1 - 2y/h`、`w' = 1`；宽/高非正时返回安全矩阵，避免除零。
- `HostPainter::new` 设置屏幕矩阵并关闭深度；`measure` 转发宿主；`rect` 用两个三角形；`line` 按宽度在屏幕空间拆成四边形；`text` 左对齐。
- UI 的 `rect`/`text` 最终变成 `RenderApi` 的顶点与文字调用，由 wasm 的 WebGL Renderer 消费。

### `input.rs` / `session.rs` / `resources.rs` / `document.rs`

- `InputState`：实现 `new`、`update`（PointerMoved/Left/Button/Wheel/Key/Text 更新位置、inside、按键、modifiers）、`is_pressed`。
- `Session`：完整实现 `new/set_limits/on_events/issue/is_ready/take_outbox`，使用 common 已实现的 `ChannelBuffer`。Closed 状态下 `on_events` 对非连接事件返回空、`Message` 防御性忽略，`issue` 返回 `NotConnected`，`take_outbox` 为空；Connected 时重建 channel、写 `Hello { protocol_version: PROTOCOL_VERSION }` 并进入 Handshaking；Welcome 后 Ready。本轮不会有 Connected，但实现保持安全。
- `Resources`：实现 `new/replace/text/element_meta/symbol/model`，全部走 `Registry::resolve`/`find`，不缓存。
- `ClientDocumentPart::new`：`DocumentIds::new()`、空 frame/diagnostics。
- `workspace::apply` 保留 `todo!()`，由 `Client::main_loop` 拦截文档消息，不调用它。

### `shell.rs`

- `Shell::new`：构建只有欢迎标签的 `AppUi`；`tabs` Region 背景 `theme.panel`，`screen` 为 `ScreenState::Welcome(Region { background: Some(panel), .. })`，该 Region 的 `rect` 就是居中的欢迎卡片（不是整个内容区，`frame` 每帧设置），`modal` 为 `Region { rect: Rect::EMPTY, child: DialogState::None, .. }`；`ShellState.read_only = true`，所有集合为空；`InputState::new`；`Theme::default()`。
- widget 树的集合字段按容器新语义组织：`TabBar.tabs: Row<TabEntry>`；`BuildPanel.palette: Columns<Button>`、`LogPanel.rows: Columns<Label>` 保持纵向（游戏面板本轮不可达，类型仍是编译契约的一部分）。
- `on_connected`：整体重置 app/state/input，然后 `read_only = false`。
- `on_disconnected`：`read_only = true`，清空 commands/pending。
- `on_failure`：最小实现——置 `read_only`、清空 commands/pending；消息对话框本轮不做，不 panic。
- `on_server_message`：最小安全实现——`ContentCatalog` 记录 catalog，`PresetList` 记录 presets，`Fatal` 走 `on_failure`，其余（Welcome/Pong/CommandResult/Saved/OpenFailed）忽略；文档类消息由 main_loop 拦截，不进入这里。
- 欢迎页两个 handler：空实现并写清“对话框与请求留待服务端/表单轮次”；`TabEntry::on_select` 实现 `active = doc`；`on_close` 保留 `todo!()`（欢迎标签 close 为 None，命中不到）。
- `Shell::frame`：
  1. 遍历事件更新 `InputState` 与 `state.now_millis`；`dialog.take()` 只处理 `Close`，其余变体丢弃。
  2. 空 workspace：`active` 若为 Some 则清回 None；确保 `ScreenState::Welcome`；标签栏保留欢迎项。
  3. 计算 rect：标签栏高 `theme.font_size + 16.0`；内容区为标签栏下方；在内容区内取居中的欢迎卡片 rect（`width = min(360, content_width)`、`height = min(200, content_height)`，居中；目标 360×200），把 `screen` 的 `Region.rect` 设为该卡片；`modal.rect = Rect::EMPTY`。
  4. 用 `host` 构造 `MeasureCtx`/`LayoutCtx`（只含 `text`/`scale`/`font_size`，`LayoutCtx` 另含 `now_millis`）执行每帧 measure + layout。
  5. 事件路由：先把每个 `InputEvent` 原样交给 `on_input`（modal 非空时给 modal，否则给 `app`），保证 `Input<C>` 收到完整事件流；再对 `PointerButton { pressed: true, button: Primary }` 额外合成 `ClickEvent` 交给同一目标的 `on_click`。按钮抬起清 `pressed` 依靠前一条的完整事件流。
  6. 前后各 drain 一次 `state.commands` 经 `session.issue`；本轮为空；失败调用 `on_failure` 静态文案。
  7. `viewport.width > 0 && height > 0` 时 `host.clear(Rgba::rgb(18,20,24))`，用 `HostPainter` + `RenderCtx` 渲染 `app`；零尺寸跳过。
- 游戏标签、`ViewState`、中央视图、`DialogState` 非 None variant、游戏面板 handler 均保留未实现，靠 `active == None` 与欢迎页 handler 空实现保证不可达。

### `lib.rs`

- `Client::new(resources)`：`Session::new(PacketLimits::default())`、`ClientWorkspace::new()`、`Resources::new(resources)`、`Shell::new()`、`Viewport::default()`。
- `set_limits`/`set_resource_pack` 委托。
- `main_loop`：
  - 先按事件更新 viewport；`Connected` 时清空镜像并调 `shell.on_connected`；`Disconnected` 时只调 `shell.on_disconnected`（保留当前标签只读，不清镜像）。
  - `session.on_events(&events)`；Err 时 `shell.on_failure(静态文案)` 并继续。
  - 文档类消息（NewDocument/DocumentUpdate/CloseDocument/Frame/Diagnostics）本轮不应用：调用 `shell.on_failure("document mirror is not implemented")` 并停止本帧后续消息，避免进入 `workspace::apply` 的 `todo!()`；其余消息交 `shell.on_server_message`。
  - `host.begin_frame(viewport)` → `shell.frame(...)` → `host.end_frame()` → outbox 非空时 `host.send(&outbox)`。

## `ccineud-wasm` crate 与 WebGL2 渲染器

### 文件与 Cargo

```text
modules/wasm/
├── Cargo.toml
├── src/
│   ├── lib.rs               # #[cfg(wasm32)] pub mod frontend; crate 文档
│   └── frontend/
│       ├── mod.rs           # Front、OnceLock<Mutex> 状态、init/resize/frame/pointer
│       ├── imports.rs       # cfg(wasm32) 的 extern "C" 声明与安全包装（文件级 allow(unsafe_code)）
│       ├── render.rs        # Renderer: RenderApi + TextMetrics + ClientHost、shader/VAO/纹理/缓存
│       └── abi.rs           # 状态码、GL 常量、枚举 tag、颜色转换
└── src/bin/
    ├── front.rs             # #[no_mangle] 导出（逐函数 allow(unsafe_code)）+ 空 main
    └── server.rs            # ccineud_server_boot（逐函数 allow(unsafe_code)）+ 空 main
```

- `Cargo.toml`：`[lib] crate-type = ["rlib"]`；两个 `[[bin]]`；依赖 `ccineud-client`、`ccineud-common`、`ccineud-ui`、`ccineud-util`，无外部依赖。
- wasm-only 代码用 `#[cfg(target_arch = "wasm32")]` 隔离，保证原生 `cargo check/test/build` 不因未定义 extern 符号失败。
- `lib.rs` 与两个 bin 用 `#![deny(unsafe_code)]`；`imports.rs` 用文件级 `#![allow(unsafe_code)]` 包住 extern 声明与调用，两个 bin 的每个 `#[no_mangle]` 导出函数加 `#[allow(unsafe_code)]`。`render.rs`/`mod.rs`/`abi.rs` 不出现 `unsafe`。

### 前端导出 ABI

全部返回 `u32` 状态：0 OK、1 未初始化、2 参数非法、3 渲染器初始化失败。

```text
ccineud_init(width: f32, height: f32, scale: f32) -> u32
ccineud_resize(width: f32, height: f32, scale: f32) -> u32
ccineud_frame(now_millis: f64) -> u32
ccineud_pointer_move(x: f32, y: f32) -> u32
ccineud_pointer_button(x: f32, y: f32, button: u32, pressed: u32, modifiers: u32) -> u32
ccineud_pointer_leave() -> u32
```

服务端：`ccineud_server_boot() -> u32`（返回 1 表示占位已启动）。

- `ccineud_init` 构造空 `ResourcePack`、`Client` 和 `Renderer`；若 shader/程序创建失败返回 3。`ResourcePack` 没有 `Default`，用四个公开的 `Registry` 字段构造空表。`ccineud_init` 必须把 `width/height/scale` 作为 `ClientEvent::Resized(Viewport { .. })` 放入待处理事件队列（或由 `Front` 保存并在首帧前应用），否则 `Client::new` 的零尺寸 viewport 会让首帧跳过绘制；`ccineud_resize` 同样入队。
- `ccineud_frame` 在入口追加唯一 `Clock{now_millis}`，drain 事件队列，然后调用 `Client::main_loop`。
- tag：PointerButton 0 Primary/1 Secondary/2 Middle；Modifiers 1 shift/2 ctrl/4 alt/8 meta；CursorIcon 与 client 枚举顺序一致。

### WebGL2 导入（JS → wasm）

所有导入集中在 `imports.rs`，模块名 `env`。JS 侧只做参数转接，不保存 wasm 指针。JS 侧维护两张句柄表：一张给 `text_raster`，一张给 WebGL 对象（shader/program/buffer/VAO/texture）。以下 `gl_create_* -> u32` 的返回值都是 JS 句柄表下标，`0` 表示创建失败；所有接收对象的导入先查表，`gl_delete_texture` 清槽。

GL 状态与绘制：

```text
gl_create_shader(kind) -> u32
gl_shader_source(shader, ptr, len)
gl_compile_shader(shader)
gl_get_shader_parameter(shader, pname) -> i32
gl_create_program() -> u32
gl_attach_shader(program, shader)
gl_link_program(program)
gl_get_program_parameter(program, pname) -> i32
gl_use_program(program)
gl_create_buffer() -> u32
gl_bind_buffer(target, buffer)
gl_buffer_data(target, ptr, byte_len, usage)
gl_create_vertex_array() -> u32
gl_bind_vertex_array(vao)
gl_enable_vertex_attrib_array(index)
gl_vertex_attrib_pointer(index, size, type, normalized, stride, offset)
gl_draw_arrays(mode, first, count)
gl_enable(cap)
gl_disable(cap)
gl_depth_func(func)
gl_clear_color(r, g, b, a)
gl_clear(mask)
gl_viewport(x, y, w, h)
gl_blend_func(sf, df)
gl_create_texture() -> u32
gl_bind_texture(target, texture)
gl_tex_parameteri(target, pname, value)
gl_tex_image_2d(target, level, internalformat, width, height, border, format, type, ptr)
gl_delete_texture(texture)
set_cursor(icon)
```

非 WebGL 的字体缝：

```text
measure_text(ptr, len, size) -> f32
text_raster(ptr, len, size, scale) -> u32
text_raster_width(handle) -> f32
text_raster_height(handle) -> f32
text_raster_baseline(handle) -> f32
text_raster_pixel_width(handle) -> u32
text_raster_pixel_height(handle) -> u32
text_raster_pixels_len(handle) -> u32
text_raster_pixels(handle, out_ptr)
text_raster_release(handle)
```

- `text_raster` 用 Canvas2D 在 `scale` 倍分辨率下把白色文字画到透明画布，返回 RGBA 像素与逻辑尺寸/基线；wasm 取像素后自行创建/上传纹理。`measure_text` 供 `TextMetrics`。字体固定为 `${size * scale}px sans-serif`，保证 measure 与 raster 使用同一字体族；`text_raster` 返回 `0` 表示失败，Renderer 跳过该段文本。
- 所有导入每次调用都重新从 `instance.exports.memory.buffer` 建视图，不缓存 view。
- JS import 内不调用任何 wasm 导出。

### `Renderer`

`Renderer` 实现 `RenderApi + TextMetrics + ClientHost`，由 `Front` 长期持有：

```text
Renderer {
  transform: Mat4,
  depth: bool,
  viewport: Viewport,
  shape_program, text_program,
  shape_vao, shape_vbo, text_vao, text_vbo,
  text_cache: Vec<TextTexture>,
  vertex_buf: Vec<f32>,
  pixel_buf: Vec<u8>,
}
```

初始化：

- 编译两个 GLSL 300 es 程序；shape 顶点 `[x,y,z,r,g,b,a]`，text 顶点 `[x,y,u,v,r,g,b,a]`；属性用 `layout(location = N)` 固定，不用查 location。
- 创建 VAO/VBO 并配置属性；`gl_enable(BLEND)` + `gl_blend_func(SRC_ALPHA, ONE_MINUS_SRC_ALPHA)`；`gl_depth_func(LEQUAL)`；纹理默认单元 0、sampler 默认 0。
- shader 编译/链接状态由 wasm 检查；JS 包装在失败时把 `getShaderInfoLog`/`getProgramInfoLog` 打到 console，wasm 返回 3。
- 初始深度关闭，`clear` 同时清 COLOR 和 DEPTH，`begin_frame` 用 `viewport.width * viewport.scale` 调 `gl_viewport`。

`set_transform`/`set_depth_test` 只记录状态；`clear` 调 `gl_clear_color` + `gl_clear(COLOR|DEPTH)`。

`draw(primitive, vertices)`：

- 按 Triangles（3 点一组）/Lines（2 点一组）分组；任一点矩阵变换后非有限或 `w <= 0` 则整组丢弃。
- 组内每点除以 `w` 得到 clip 坐标，打包 7 个 f32：`x, y, z, r, g, b, a`（颜色 0..1）。
- 绑定 shape VAO/VBO，`buffer_data(DYNAMIC_DRAW)` 上传，`use_program(shape)`，按需 enable/disable DEPTH_TEST，`draw_arrays(TRIANGLES|LINES)`。
- `Lines` 使用 WebGL 默认 1 像素线宽；`HostPainter::line` 已拆成三角形，因此 UI 线宽不受影响。

`draw_text(TextRun)`：

- 锚点按当前矩阵变换并除 `w`；非法则跳过；空串跳过。
- 以 `(text, size, viewport.scale)` 查 `text_cache`；未命中时调用 `text_raster`，读取逻辑宽高与基线、像素尺寸，取 RGBA 像素到 `pixel_buf`，创建纹理并设置 `LINEAR`/`CLAMP_TO_EDGE`，`gl_tex_image_2d(RGBA, UNSIGNED_BYTE)`，释放 JS handle；缓存满 64 条时删除最旧纹理。
- 锚点从 clip 转回逻辑像素，按 `TextAlign` 计算左/右/中，quad 顶边为 `anchor_y - baseline`；6 个逻辑像素角点再逐个用当前矩阵变换并除 `w` 得到 clip 坐标（text shader 没有 uniform 矩阵，不能直接传逻辑坐标），写入 `[x,y,u,v,r,g,b,a]`，顶边 UV `v=0`、底边 `v=1`（原始像素首行是文字顶部）；任一角点非法则整段跳过。
- 绑定 text VAO/VBO、绑纹理到单元 0、`use_program(text)`、按当前深度状态绘制 `TRIANGLES`；shader 输出 `vec4(color.rgb, color.a * texture(u_tex, uv).a)`，颜色由顶点色提供，文字纹理只提供 alpha。

`TextMetrics::measure`：调用 `measure_text` 取宽度，高度取 `size`。

`ClientHost`：`begin_frame` 保存 viewport 并设 `gl_viewport`；`end_frame` no-op；`send` no-op（本轮无连接）；`set_cursor` 调导入。

GL 常量与 shader 源码放 `abi.rs`/`render.rs`；shader 不依赖 uniform 矩阵，避免把 `Mat4` 上传。

## Web 前端

```text
web/
├── index.html
├── style.css
├── main.js          # 加载 front wasm、WebGL2 context、resize、指针事件、rAF、错误覆盖层
├── webgl.js         # env 导入实现（WebGL API 薄包装 + GL 对象句柄表 + 字体光栅缝）
├── worker.js        # 加载 server wasm、boot、postMessage ready
├── build.mjs        # cargo build + 拷贝两个 wasm 到 web/pkg
├── serve.mjs        # 零依赖静态服务器，.wasm -> application/wasm
└── smoke.mjs        # Node mock WebGL imports 双实例 smoke
```

- `index.html`：全窗口 canvas、隐藏错误覆盖层、加载 `main.js`（`type="module"`）；初始化成功后设置 `document.body.dataset.status = "ready"`。
- `main.js`：`canvas.getContext('webgl2', { alpha: false, antialias: true, depth: true, premultipliedAlpha: false })`，失败直接显示错误；按 DPR 设置 backing store，不设置 2D transform（WebGL 自行 viewport）；resize 调用 `ccineud_resize`，初始化后立刻用当前尺寸调用一次 `ccineud_resize` 作为 `ccineud_init` 入队事件的双保险；指针事件映射为逻辑坐标与按键/modifiers；rAF 调 `ccineud_frame`；所有导出调用 try/catch，失败显示覆盖层并停止 rAF；启动 worker，失败只 warn。
- `webgl.js`：创建 context 后提供全部 `env` 导入；维护 GL 对象句柄表（`WebGLShader`/`WebGLProgram`/`WebGLBuffer`/`WebGLVertexArrayObject`/`WebGLTexture` 映射到 `u32`，`0` 无效，`gl_create_*` 创建失败返回 `0`，`gl_delete_texture` 清槽）；`gl_shader_source` 等把 wasm 指针读为 UTF-8；`gl_buffer_data`/`gl_tex_image_2d` 用临时 `ArrayBuffer` 视图立即上传；`text_raster` 用 OffscreenCanvas/Canvas2D 把白色文字画成透明 RGBA，返回 handle 表项（逻辑宽高、基线、像素宽高、像素数组），`text_raster_pixels` 把像素写回 wasm 内存，`release` 释放句柄。
- Worker：`instantiate` 返回 `{ module, instance }`；调用 `ccineud_server_boot`；`postMessage({ type: "ready" })`。
- `build.mjs`：`cargo build -p ccineud-wasm --target wasm32-unknown-unknown --release --bins`，拷贝到 `web/pkg/`。
- `serve.mjs`：默认 `127.0.0.1:8099`，正确 MIME、`cache-control: no-store`、防目录穿越。
- `smoke.mjs`：用 mock WebGL imports 实例化 front，断言导入/导出集合、`init(800,600,1)` 与 `frame` 成功、首帧确实发生绘制（`gl_buffer_data`/`gl_draw_arrays`/`gl_tex_image_2d` 被调用）、shader 源码被传入、GL 句柄非零且 `gl_attach_shader`/`gl_bind_buffer` 收到稳定句柄、text 顶点落在 clip 空间 `[-1, 1]`；实例化 server 并调用 boot；断言两个 memory 不同。
- `.gitignore` 增加 `web/pkg/`，不提交 wasm 产物。

## 错误、边界与失败模式

- 未初始化时任何导出返回 1；JS 在 init 前不调用 frame。
- WebGL2 context 创建失败、shader 编译/链接失败、渲染器初始化失败：`ccineud_init` 返回 3，JS 显示错误覆盖层并停帧。
- 零/极小视口：仍跑事件与 measure/layout，但跳过 clear/render；`screen_transform` 不对零尺寸除零。
- `DialogState::None` 时 modal Region 必须 `Rect::EMPTY`，否则按字段反向命中会吞掉所有点击。
- 每个 `InputEvent` 都转发给 `on_input`；`Primary` 按下额外合成 `ClickEvent`。抬起与 `PointerLeft` 都进入完整事件流，保证 `Button::pressed` 复位。
- 禁用 Button 的 `hit_test` 为 false，父级 handler 不会被误触发。
- 欢迎页按钮本轮空实现，不产生 dialog/命令；`session.issue` 的 `NotConnected` 路径不进入。
- 空 workspace 不创建 `ViewState`；`active` 恒 None；游戏标签/视图/dialog 表单的未实现路径保持不可达。
- 收到文档类消息时显示最小 failure 状态（read_only + 清命令），不调用 `workspace::apply`/`ViewState` 的 `todo!()`。
- WebGL 内存：`memory.grow` 后旧视图失效，所有 import 内重新建 view；`gl_buffer_data`/`gl_tex_image_2d` 的源视图只在调用期间有效。
- wasm panic 是 trap：JS 捕获后显示错误并停帧；本轮可达路径不留 `todo!()`/`unwrap()`。不可达的 `Dialog<T>`、`workspace::apply`、游戏面板 handler 与未实现控件仍保留 `todo!()` stub，由 `active == None`、modal 恒 `None` 和 `main_loop` 的文档消息拦截保证不可达。
- 字体度量因浏览器而异：UI 布局不假设固定像素宽度；文本纹理按 `(text,size,scale)` 缓存，DPR 变化自然失效。
- 文本只支持单行；`fillText` 不处理换行；`TextRun` 无 baseline 字段，固定 alphabetic 基线。
- `Lines` 固定 1 逻辑像素；粗线必须由调用方拆三角形（UI 的 `Painter::line` 已这样做）。
- WebGL2 是硬要求，不提供 WebGL1/Canvas2D 回退；不支持时显示错误说明。
- 页面必须经 HTTP 提供；`serve.mjs` 显式设置 `application/wasm`。
- 本机 Edge headless 已确认 WebGL2 可用（SwiftShader），截图验证使用 `--use-angle=swiftshader --enable-unsafe-swiftshader --disable-gpu`。

## 测试与验证

新增测试：

- `modules/ui/tests/widgets.rs`：自建 `TestMetrics` 与记录型 `Painter`，覆盖 Label/Button 的 measure/layout/hit/click/release、Vec/tuple 固定横向 gap 0、Option None、Row/Columns 使用自身 gap、Stack 同 rect、Region 绝对定位/背景/点击门控、IndexedEvents 反向命中与越界安全、Focus 聚合、容器直接持有 `Vec<T>` 的排布。
- `modules/client/tests/widget_ui.rs`：新增 derive 的 column/row/stack measure/layout 断言（含字段间 gap 与交叉轴铺满）、Option None 仍按一个字段占位（派生布局按字段顺序排布，与 `Vec` 元素无关）、enum unit/单字段转发。
- `modules/client/tests/minimal_frame.rs`：记录型 `ClientHost`；`Client::new(空 ResourcePack)` + `Resized(800×600)` + `Clock` 调 `main_loop`，断言 `begin_frame → clear → 至少一次 draw/draw_text → end_frame`、`send` 0 次；零尺寸帧不绘制；重复帧稳定。
- 派生 `Measure`/`Layout` 的字段排布：新增“`#[ui(layout = column)]` struct 直接含 `Vec` 字段”等用例，断言 `Vec` 按自身固定横向、gap 0 排布，字段之间使用本类型 layout/gap；需要纵向集合时显式包 `Columns<...>`。
- `gfx`、`input`、`session` 模块内单元测试：screen_transform 四角映射、Mat4 乘/变换、指针状态、Session Closed/NotConnected 与 Connected Hello。
- `web/smoke.mjs`：双 wasm 实例化、WebGL import 调用计数、绘制与文本纹理上传 smoke。

验证命令：

```bash
cargo check --workspace --all-targets
cargo test --workspace
cargo build -p ccineud-wasm --target wasm32-unknown-unknown --release --bins
node web/build.mjs
node web/smoke.mjs
node web/serve.mjs   # 后台，127.0.0.1:8099
```

浏览器验证：

- Edge headless 打开 `http://127.0.0.1:8099/`，参数含 `--headless=new --no-sandbox --use-angle=swiftshader --enable-unsafe-swiftshader --disable-gpu --window-size=1280,720 --virtual-time-budget=5000 --screenshot=/tmp/ccineud-webgl.png`；用图片查看工具确认标签栏、欢迎卡片、中文文字与按钮布局；`--dump-dom` 检查 `body[data-status="ready"]` 和错误覆盖层隐藏。
- 手工在普通浏览器中缩放窗口、点击按钮，确认无控制台错误、无 WebGL 警告/黑洞。

静态门禁：

- `cargo clippy -p ccineud-ui -p ccineud-ui-macros -p ccineud-client -p ccineud-wasm --all-targets` 无 error。
- 新增/修改文件 `rustfmt --check`。
- 用 `grep -RIn`/`git grep -n`（本机没有 `rg`）核对：`unsafe` 只允许命中 `modules/wasm/src/frontend/imports.rs` 的 `#![allow(unsafe_code)]`/`unsafe` 块、`lib.rs` 与两个 bin 的 `deny(unsafe_code)`、两个 bin 导出函数的 `#[allow(unsafe_code)]`，以及 `modules/ui`/`modules/client`/`modules/ui-macros` 既有的 `#![forbid(unsafe_code)]` 行；除此之外没有 `unsafe`/`Rc<`/`Arc<`/`Cell<`/`RefCell`。
- `cargo check -p ccineud-client --target wasm32-unknown-unknown` 保持通过。

## 文档与提交

- 新增 `doc/ccineud-wasm.md`：双 bin、WebGL2 导入 ABI、文本光栅缝、构建/运行方式、headless 参数、限制（单行文本、1px Lines、无 WebGL1 回退）与本轮范围。
- 更新 `doc/implementations.md`：加入 `modules/wasm/` 与已落地的 `web/`，说明前端 WebGL2 平台层与 worker 占位，并记录本轮选择 WebGL2-first 的决定及理由（与既有“Canvas2D 先跑通”段落对齐，避免两份文档互相矛盾）。
- 追加 `progress.md` 阶段记录：范围、WebGL 决策、验证、遗留。
- 不改 `modules/common`、`modules/core`、`modules/main`，不改协议、Schema、存档格式。
- 任务完成后按仓库历史风格提交，建议信息：`wasm: render the client welcome page with webgl2`。

## 实施顺序与并行

- 工作流 A：`ccineud-ui` + `ccineud-ui-macros`（控件、容器、序列、derive 生成体、测试）。
- 工作流 B：`ccineud-client`（`gfx`/`input`/`session`/`resources`/`shell`/`main_loop`、测试），在 A 的 trait 契约不变的前提下可与 A 并行。
- 工作流 C：`ccineud-wasm` 的 WebGL Renderer + ABI + web 绑定，依赖 `ccineud-client` 已定义的类型；可与 A/B 并行做骨架，最后联调。
- 根部集成：workspace Cargo、文档、全量测试、wasm 构建、Node smoke、Edge 截图、修复与提交。并行子 agent 各管一组文件，避免同时编辑 `Cargo.toml`/`progress.md`。
