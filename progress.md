# 进度记录

## 本轮范围

按 `doc/minimal-client.md` 实现最小可运行 wasm 客户端（WebGL2 欢迎页）：

- `ccineud-ui`：`Label`/`Button`、`Vec`/`Option`/`Box`/tuple、`Row`/`Columns`/`Stack`/`Region`、`IndexedEvents`；`Dialog<T>` 与未实现控件保留 `todo!()`。
- `ccineud-ui-macros`：`#[derive(Widget)]` 生成 `Measure`/`Layout`/`Render`/`HitTest`/`Focus::is_focused`，字段按 `#[ui(layout = row|column|stack)]` 与 `#[ui(gap = N)]` 排布。
- `ccineud-client`：`gfx`、`InputState`、`Session`、`Resources`、`ClientDocumentPart::new`、`Shell` 欢迎页帧、`Client::{new,set_limits,set_resource_pack,main_loop}`。
- `ccineud-wasm`：WebGL2 `Renderer`、ABI、`ccineud-front`/`ccineud-server` 双 bin。
- `web/`：页面、WebGL 绑定、worker 占位、构建/服务/Node smoke 脚本。
- 新增 `doc/ccineud-wasm.md`，更新 `doc/implementations.md`。

不包含：WebSocket/消息协议、文档镜像、世界/单线图视图、游戏标签与面板、新建/打开对话框与表单、键盘/文本输入/滚轮/IME。

## 架构决策

- **WebGL2-first**：`RenderApi` 以 `Mat4`、齐次坐标和 clip 空间为中心，WebGL2 直接消费；Canvas2D 只作为字形光栅器（字体缝），不承担 UI 绘制。没有 WebGL1/Canvas2D 回退。
- **不用 wasm-bindgen / npm 依赖**：Rust 用 `#[link(wasm_import_module = "env")] extern "C"` 声明导入，JS 用 `WebAssembly.instantiate` 的 `env` 对象提供；所有 WebGL 状态与绘制都从 wasm 发起，JS 只做参数转接。
- **unsafe 收敛**：只允许在 `modules/wasm/src/frontend/imports.rs`（文件级 `allow`）和两个 bin 的 `#[no_mangle]` 导出（逐函数 `allow`）；`lib.rs`/`mod.rs`/`render.rs`/`abi.rs` 无 `unsafe`。全仓库新增代码无 `Rc`/`Arc`/`Cell`/`RefCell`。
- **全局状态**：`OnceLock<Mutex<Option<Front>>>`，`Front { client, renderer, pending_events }`；JS import 内不回调 wasm 导出，避免锁重入。
- **文本**：`(text, size, scale)` 缓存最多 64 条纹理；JS 用 Canvas2D 把白色文字画成透明 RGBA，wasm 建纹理、构造 quad，shader 只采样 alpha。
- **最小 failure 路径**：收到文档类消息时 `Shell::on_failure("document mirror is not implemented")` 并停止本帧后续消息，不进入 `workspace::apply`；`DialogState::None` 的 modal Region 恒为 `Rect::EMPTY`，不吞点击。

## 验证结果

已实际运行并通过：

```text
cargo test --workspace                                  # 全部通过
cargo check --workspace --all-targets                   # 通过
cargo build -p ccineud-wasm --target wasm32-unknown-unknown --release --bins
node web/build.mjs                                      # 产出 web/pkg/ccineud-{front,server}.wasm
node web/smoke.mjs                                      # smoke ok
cargo check -p ccineud-client --target wasm32-unknown-unknown
cargo clippy -p ccineud-ui -p ccineud-ui-macros -p ccineud-client -p ccineud-wasm --all-targets
rustfmt --edition 2021 --check <所有新增/修改的 .rs 文件>
```

测试明细：`ccineud-ui` 1 + 18 个测试；`ccineud-ui-macros` 16 个；`ccineud-client` 库 16 个 + `minimal_frame` 4 个 + `widget_ui` 18 个；其余 crate 既有测试继续通过。

浏览器验证：

- `node web/serve.mjs` 后 Edge headless（`--headless=new --no-sandbox --use-angle=swiftshader --enable-unsafe-swiftshader --disable-gpu --window-size=1280,720 --virtual-time-budget=5000`）截图显示标签栏“欢迎”、居中 360×200 欢迎卡片与“ccineud / 新建文档 / 打开文档”。
- `--dump-dom` 为 `body[data-status="ready"]`，`#error` 带 `hidden`。
- 通过 CDP 在“打开文档”按钮上按下/抬起：按下时整行填充 `theme.accent` 蓝色，抬起后恢复；确认指针事件经 wasm 到 WebGL 的完整链路有效。

## 与文档的偏移 / 遗留

- `measure_text(ptr, len, size)` 的 ABI 没有 `scale` 参数；JS 侧通过闭包读取当前 DPR，用 `${size * scale}px sans-serif` 测量后除以 `scale`，与 `text_raster` 使用同一字体字符串。未改 ABI。
- `text_raster_pixels` 的 JS 导入多一个 `out_len` 参数，用于在 JS 侧安全建 view；文档允许包装层多看一个长度。
- 文档导入表没有 `gl_delete_shader`/`gl_delete_program`；编译/链接失败时由 `webgl.js` 打印 info log 并删除对象，wasm 通过 `get_*_parameter` 返回状态 `3`。`Renderer::new` 第二个程序失败时可能遗留第一个程序/VAO；`ccineud_init` 重复调用不会释放旧 GL 对象（页面只 init 一次）。
- `on_failure` 本轮只置 `read_only` 并清空命令，不显示消息对话框（文档允许最小实现）。
- 派生 `Layout` 对多 widget 字段 enum variant 回退到类型级 `layout`/`gap`；当前代码库中的 enum variant 都是 0/1 个 widget 字段，该分支未被测试覆盖。
- `HostPainter` 保留 scaffold 的 `viewport` 字段但当前无读者，产生 dead_code warning；不影响行为。
- worker 的 ready 在 `web/smoke.mjs` 中通过直接实例化 server wasm 验证；浏览器页面只验证前端 ready，worker 失败按设计只 `console.warn`。
- 欢迎卡片内容按 `WelcomePage` 的 column 布局顶对齐；文档没有给 Region 定义内边距，按钮未按下时与卡片同为 `theme.panel`，视觉上只显示文字。按下反馈由 accent 填充提供。
