# 实施进度

## 本轮：客户端连接与基础游玩

### 状态

按 `doc/basic-playing.md` 实现完毕：

- `ccineud-common` 新增 `fs` 模块（`FsApi`/`FsEvent`/`FsError`/`FileRequestId`），协议新增 `ClientToServer::ListSaves`/`ServerToClient::SaveList`。
- `ccineud-main` 的 `Game` 改为拥有 `ContentProvider`，`main_loop` 同时接收宿主事件与 `FsEvent`；`Host` 只保留发送与关闭连接；`FileIoManager` 统一发布读、写、列举与存在性查询；`ServerWorkspace` 负责按标题分配唯一存档名、在途保留、`SaveList` 应答与打开失败处理。
- `ccineud-client` 完成新文档自动保存、无路径手动保存与失败重试、保存按钮在途禁用、运行/暂停按钮、状态栏仿真时间、欢迎页 `SavesList` 按精确协议路径打开、列表刷新合并与断线清理。
- `ccineud-wasm` 用 `front`/`server` 两个互斥 feature 拆分依赖图；前端实现 `FrontHost`、受控输入缓冲与 `worker_connected`/`worker_disconnected`/`input_*` ABI；server 运行 `Game<BuiltinProvider>`，实现 `Host + FsApi` 与全部文件完成、tick、连接 ABI。
- `web/main.js` 与 `web/worker.js` 完成协议字节桥、10 ms tick、OPFS 映射（`ccineud/saves/*.ce`）、错误浮层与断线通知；`cargo xtask build` 分两次构建两个 wasm。
- `doc/implementations.md` 与 `doc/todo.md` 已同步本轮变化。

### 已验证

- `cargo test --workspace`：通过（含新增的 main 命名/避让/并发命名/`SaveList` 用例与 client 自动保存/列表/打开失败/重试用例）。
- `cargo check --workspace --all-targets`：通过，仅有既有框架期 warning（`document.rs::ids`、`widget_ui.rs::ComposedDialog::None`）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown`：通过。
- `cargo check -p ccineud-wasm --no-default-features --features server --target wasm32-unknown-unknown`：通过。
- `cargo xtask build`：两个 wasm 产物写入 `web/pkg/`。
- `node web/smoke.mjs`：`smoke ok`；断言了 front/server 导入导出表、独立内存、`start/connect/tick`、空目录与文件名列表的完成、`SaveList` 编解码与协议路径排序、服务端在假文件系统上请求命名并写入 `saves/untitled 1-2.ce`、Front 产生的 Hello 经服务端 `post_stream` 得到非空响应，以及 Front 收到 Welcome 后发出 `ListSaves`。
- `cargo fmt --all --check`：通过；`cargo clippy -p ccineud-wasm --all-targets` 无新增 wasm 告警（client 既有 3 条框架期 lint 仍在）。
- Edge（headless + CDP，`http://127.0.0.1:8099/`）实测通过：打开存档后视图只绘制在 `ViewPane` 内，左侧面板、工具栏、底部状态栏正常可见；放置模式下按住左键拖动可平移且不误放置，单击可放置元件；模拟运行/暂停、仿真时间更新、保存清除脏标记正常；单线图浅色底纸、文字方向与标签位置正常；关闭标签回欢迎页后存档列表正常显示；全程无错误浮层。为此补了视图裁剪与 UI 变换恢复、左键拖动平移、单线图底纸/文字翻正与状态栏间距的修正。

### 与文档/既有实现的偏移

1. 协议 `SaveList.paths` 使用 `Vec<String>`（common 没有 `Vec<Box<str>>` 的 `Decode` 实现，线上编码等价）；客户端欢迎页列表仍保存 `Vec<Box<str>>` 的精确路径。
2. 文档要求把 `Server` 放进 `OnceLock<Mutex<Option<Server>>>`，因此 `Server` 必须 `Send`。为使 `Game<BuiltinProvider>` 满足该约束，给 `ccineud-core` 的 `ElementOp` 增加了 `Send` 约束（所有现有实现者自动满足）；该改动不在文档改动清单中。
3. 网络层/页面不解析协议；`web/smoke.mjs` 仅在测试辅助函数里手工编码了少量 `NewDocument`/`Save` 报文以驱动服务端命名与列表流程，Hello 与 `ListSaves` 仍由 front 产生，正式页面与 worker 不包含协议编号。
4. 客户端运行/暂停命令复用 `PendingKind::Edit`；`SavesList` 在按钮列之外增加一个 `empty: Label` 字段显示“暂无存档”；切回欢迎页后的列表刷新在下一帧检查并发出（文档只要求时机正确，未规定具体帧）。
5. `web/worker.js` 收到服务端 `close_connection` 后停止 tick 定时器并通知页面 `closed`；页面进入只读，不自动重连。

### 未做/未验证

- 文档浏览器验收中与 OPFS 文件内容检查、页面刷新后重开、同名避让以及失败注入相关的步骤仍以单元测试和 Node 冒烟为主，未在 Edge 中逐项执行；Edge 验证覆盖了视图裁剪、拖动/放置、运行/保存/关闭标签/欢迎页列表与单线图显示。
- 失败路径中的真实 OPFS 配额/权限/非安全上下文错误未在浏览器中注入验证；对应 worker 状态码与 main 失败应答由代码路径和单元/冒烟测试覆盖。
- 单线图首次适应视图仍按元件位置包围盒而非符号 `bounds` 计算（既有偏移，未改动）；`另存为` 按钮保持禁用，按钮禁用态暂无独立外观。

## 上一轮：xtask 与浏览器验收

### 状态

`cargo xtask build` 把 `ccineud-front`/`ccineud-server` 以 release 编到 `wasm32-unknown-unknown` 并拷进 `web/pkg/`；`cargo xtask serve` 构建后在 `127.0.0.1:8099` 提供 `web/`。`web/build.mjs` 与 `web/serve.mjs` 已删除，`.cargo/config.toml` 增加 `xtask` alias，`doc/implementations.md` 同步。

在本地服务器上用 edge MCP（headless Edge + CDP）做了浏览器验收：欢迎页在真实 WebGL2（ANGLE Metal、Apple M2）下正常渲染，窗口缩放、指针与滚轮输入、worker 启动都正常，全新标签页控制台无错误。文档级功能（新建、视图切换、放置、接线）在浏览器中仍不可达：`ccineud-server` 只是 boot 占位、前端没有会话/协议入口，`ContentCatalog` 永不送达，欢迎页的「新建文档」因此按设计保持禁用。

### 已验证

- `cargo xtask build`：两个 wasm 落到 `web/pkg/`（front 600413 字节）。
- `cargo xtask serve`：`/` 与 `/pkg/*.wasm` 返回 200 与正确 MIME；缺失 404、`POST` 405、`..` 与 `%2e%2e` 403。
- edge MCP 工具链路：`browser_status`、`open_tab`、`list_tabs`、`evaluate`、`screenshot`、`cdp_command` 可用；页面 `dataset.status == "ready"`、`frameCount` 持续增长、`__ccineudWorkerReady == true`、错误浮层隐藏。
- WebGL2：`ANGLE (Apple, ANGLE Metal Renderer: Apple M2, Unspecified Version)`；drawing buffer 与窗口同步。
- 窗口 1440×900 → 992×616：canvas 尺寸同步，欢迎卡片重新居中。
- 指针移动/按下/松开/滚轮：帧循环不中断、无错误浮层（按钮禁用时不接受命中，按下不变色符合现状）。
- 新标签页从 `about:blank` 加载：`Runtime`/`Log` 无 console/log 条目（此前两条 404 是旧标签页的 favicon；Canvas2D 的 `willReadFrequently` 提示已修）。
- `cargo test --workspace`、`cargo check --workspace --all-targets`、`cargo check -p ccineud-wasm --target wasm32-unknown-unknown`、`node web/smoke.mjs`：通过；`cargo fmt --all --check` 通过；`cargo clippy -p xtask --all-targets` 无告警。

### 与文档/旧实现的偏移

1. `doc/implementations.md` 原先计划的 `build.js`（构建并运行本地服务器）由 `cargo xtask` 取代；`web/build.mjs`、`web/serve.mjs` 删除，构建与服务只保留一条路径。
2. `web/index.html` 加 `data:` favicon，`web/webgl.js` 的字体 2D 上下文加 `willReadFrequently: true`，消除浏览器控制台噪声。
3. 浏览器验收只覆盖 headless Edge、DPR=1、Metal 后端；有头窗口、高 DPI、Firefox/Safari 与其他 GPU 后端未测。

### 未做/未验证

- 浏览器中的新建、视图切换、相机拖动/缩放、放置、接线：需要让 `ccineud-server` 运行 `ccineud-main` 并通过 postMessage 与前端交换协议字节；当前 worker 只导出 boot 占位，前端也没有消息入口，无法进入游戏页。
- 地图/单线图渲染、放置与接线请求目前只在 Rust 集成测试与 Node smoke 中覆盖，未在真实浏览器中看到画面。

## 客户端基础渲染（上一轮）

### 状态

按 `doc/client-game-basic-rendering.md` 实现完毕：文档镜像、固定正交 3D 地图、单线图、相机、命中、新建文档表单、元件/导线列表、放置、接线，以及 wasm/网页的滚轮输入与内置资源包。所有本轮可达路径不再有 `todo!()`（仅 `ccineud-ui` 中未接线的 `TextInput`/`Select` 等控件保留占位，open/save-as 表单本轮不打开，因此不可达）。

### 已验证

- `cargo test --workspace`：通过。
- `cargo check --workspace --all-targets`：通过（仅既有框架期 warning）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown`：通过。
- `cargo xtask build && node web/smoke.mjs`：通过（`smoke ok`）。
- `cargo fmt --all`：已格式化。
- `cargo clippy -p ccineud-client --all-targets`：客户端仅剩框架期的 `Mat4::mul` 命名、`InputState` 缺 `Default`、`GamePage` 枚举尺寸三条 warning。

新增测试：相机/投影/平移/缩放/fit/深度/视口裁剪/透视矩阵兼容、视图输入状态机、`apply_world_update` 全变体镜像、内置资源绑定、`Dialog`、新建/预设/命令结果流程、放置/接线请求转换、视图点击路由、`Client::main_loop` 端到端（编码后的 `Welcome`/`ContentCatalog`/`NewDocument`/`DocumentUpdate`/`CloseDocument`）。

### 与文档的偏移

1. `ViewCamera::fit(viewport, bounds)` 没有 `basis` 参数，因此按轴对齐地面基投影四个角来计算屏幕范围。地图基是地面平面的旋转，结果偏保守（内容必定落在视口内，但略小），单线图基即轴对齐。
2. 首次 fit 用两个每文档布尔量（地图/单线图各一次），而不是文档说的一个布尔量；这样切换视图时各自首次显示都会 fit，切换标签不重置相机。
3. `ViewState::input` 增加 `editable: bool` 参数；更接近文档“弹窗/只读只允许相机操作”的职责划分，shell 传 `!read_only && !modal`。
4. `view_projection` 是新增的 `pub(crate)` 统一入口（含 `depth_range`），`depth_range` 因而带 `resources`/`basis`/`center` 参数，以便把模型 `bounds`、地形区域和导线路径投影到 `f` 轴；文档只写了 `depth_range(document)` 的名字。
5. `Tool`/`Draft`/`ViewAction` 按文档收敛为 `Select`/`PlaceElement`/`PlaceWire`、`Pan`/`Wire`、`PlaceElement`/`PlaceWire`；删除框架期的 `Connect`、`MoveElement`、`BoxSelect`、`SetLineSchematic` 等占位变体。
6. 新建对话框在预设列表到达后只按 `default_preset` 预选；包没有默认预设时确认按钮保持禁用，必须显式点选预设（文档只要求“包、预设都选定后可用”，未规定缺省行为）。
7. 内置资源包 `builtin_pack()` 用 `expect` 构造静态表：重复/空键属于内容编码错误而非运行时资源缺失；资源缺失的运行时兜底仍在各视图内生效。
8. `draw_text` 的字形纹理固定按 16 逻辑像素光栅化，quad 再按 `TextRun.size` 缩放；`web/smoke.mjs` 的文本 quad 断言相应改为检查正尺寸与上限，不再假定固定宽度。新增 `ccineud_wheel` 导出与 `wheel` 输入入口，不新增 GL 导入。
9. 内置资源包的美术是程序化占位（母线粗线、断路器方块、负荷箭头、发电机圆内 G；模型为简单体块），未引入外部美术管线。
10. 地图标签/单线图标签的隐藏阈值、端口/节点标记尺寸、覆盖描边宽度等首版取值属于实现细节，文档只给了量级（6–8 px 命中、像素描边）。
11. `Dialog` 的标题条高度 28 px、内边距 12 px 为新增常量；公开字段未变。
12. “保存/另存为”按钮保持禁用，不打开对应对话框；`PendingKind::Open/Save` 与 `DialogState::Open/SaveAs` 作为框架词汇保留并标注不可达。
13. 放置元件的落点十字/轮廓预览未画（`ViewState` 只保留悬停对象，未保留悬停地面点）；放置请求与权威更新流程不受影响。
14. 单线图的首次 fit 只使用元件示意坐标与导线路径的包围盒，没有把符号 `bounds` 并入；文档在“符号选择”一节提到 bounds 可作为 fit 输入，与前面“fit 到示意坐标与导线路径”的表述略有出入。
15. 多条导线共用端口时，地图/单线图按线各画一次端点标记；标记完全重叠，视觉上等价于只画一个节点，但未做显式去重。

### 未做/未验证

- 文档中的浏览器手动验收：本轮完成了欢迎页部分；新建、拖动、缩放、放置、接线的浏览器验收仍被 worker 占位阻塞（见上一节）。
- 未接入键盘通道，`Esc` 退出放置模式按文档留待后续；右键与建造栏「选择」已实现退出。
- 地图自由 waypoint、元件移动/旋转/删除、撤销/重做、保存/打开、检查器参数、帧值着色、告警配色等按文档范围排除。
