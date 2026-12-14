# 客户端连接与基础游玩实施方案

## 目标

当前浏览器已经能加载前端 wasm 并渲染欢迎页，但欢迎页永远停在只读状态：前端没有连接入口，worker 只是 boot 占位，`ContentCatalog` 无法送达。本方案补上这条链路，让玩家从欢迎页新建游戏存档或打开已有存档，进入世界后能平移缩放、切换视图、放置元件、接线、运行/暂停仿真并保存。

本轮完成后的最小可玩闭环：

1. 页面加载后自动连接 worker，完成 `Hello`/`Welcome` 握手并收到内容目录。
2. 欢迎页的“新建文档”可用；选择内容包与地图预设后，服务端创建文档，客户端打开游戏标签并显示地形与初始帧。
3. 新文档创建后自动保存一次，由服务端确定唯一存档名并写入应用存储；工具栏“保存”在非只读时可用，无路径时同样由服务端命名，因此首次自动保存失败后可以手动重试。
4. 玩家可以在两个视图之间切换、平移缩放、放置元件、接线，编辑后点击“保存”把改动写回文件并清除脏标记，并通过运行/暂停按钮推进仿真。
5. 关闭标签时服务端收到 `CloseDocument`；刷新页面后欢迎页列出应用存储里的存档。
6. 欢迎页直接列出全部存档；点击一项即由服务端读取并打开对应的游戏标签，内容与保存时一致。

本轮不实现另存为、最近文件、删除存档、存档排序与元数据展示、未保存关闭确认、键盘/IME 与文本输入。打开存档不再经过 `OpenForm`，而是由欢迎页的存档列表直接发起；`OpenForm`/`SaveAsForm` 表单本身继续不打开。`doc/todo.md` 中“文件列表与打开进度”还剩最近文件与打开进度。

## 现状与缺口

协议层和两端业务层已经基本齐全，缺的是平台层与连接入口；打开存档的协议已经存在，存档列表需要新增一对请求与应答消息。

| 层 | 现状 | 本轮缺口 |
|:--|:--|:--|
| `ccineud-common` | `Hello`/`Welcome`、`ContentCatalog`、`PresetList`、`NewDocument`、`OpenDocument`、`OpenFailed`、`DocumentUpdate`、`Save`、`CloseDocument` 与编解码全部存在；尚无文件系统接口与存档列表消息 | 新增与传输无关的 `FsApi`/`FsEvent`；新增 `ListSaves`/`SaveList` 消息 |
| `ccineud-main` | `Game`、`ConnectionManager`、`ServerWorkspace`、`Host` 与存档编解码及打开流程已实现；`Host` 同时承担文件请求 | `Game` 的生命周期不适合长期存放在 wasm 中；文件系统接口要拆到 common 的 `FsApi`/`FsEvent` 并补 `list_files`/`file_exists`；没有服务端存档名规则；没有存档列表处理 |
| `ccineud-client` | `Session` 握手/编解码、欢迎页、新建表单、`GameScreen` 与视图已实现；“打开文档”按钮禁用 | 没有连接入口；保存/运行按钮不可用；没有存档列表与直接打开入口；存档路径将由服务端给出 |
| `ccineud-wasm` 前端 | 有 `ccineud_frame`、指针、滚轮与 WebGL2 | 没有 connected/message/outbox 的 ABI |
| `ccineud-wasm` worker | `ccineud_server_boot` 返回 1 的占位 | 必须运行 `Game`，并实现 `Host + FsApi`、tick 与文件 I/O（含目录列举与存在性查询） |
| `web/` | 页面启动 front wasm、创建 worker、只记录 `ready` | 没有 postMessage 桥、没有错误回传、没有 OPFS |
| 存档 UI | 工具栏“保存/另存为”被强制禁用；欢迎页“打开文档”按钮禁用 | “新建”之后没有路径，也没有自动保存；首次保存要等服务端确定名字；欢迎页不显示存档列表 |

协议已经按“命令只回执、状态走增量流”设计。本轮新增 `ClientToServer::ListSaves` 与 `ServerToClient::SaveList`，其余消息不变；`OpenDocument`/`OpenFailed` 已存在，直接复用。预发布阶段 `PROTOCOL_VERSION` 按 common 的现有约定保持 1。

## 总体设计

沿用现有架构：`ccineud-front` 在主线程运行 `Client`，`ccineud-server` 在 worker 中运行 `Game`，两者之间只交换协议字节流。浏览器只负责三件事：搬运字节、驱动 worker 的时钟、提供应用存储。

```mermaid
flowchart LR
    P["页面 main.js<br/>DOM / rAF / 事件"] --> F["ccineud-front.wasm<br/>Client + Session"]
    F -->|"post_stream 导入"| W["worker.js<br/>postMessage 桥"]
    W -->|"ccineud_server_input_*"| S["ccineud-server.wasm<br/>Game + WasmHost"]
    S -->|"post_stream 导入"| W
    W -->|"ccineud_input_*"| F
    S -->|"读/写/列目录/查存在"| O["OPFS<br/>ccineud/saves/*.ce"]
```

关键取舍：

- **不在 JS 里解析协议**。页面与 worker 之间传的是完整的字节流（可能包含多条 length-prefix 帧），解码仍由两端的 `ChannelBuffer`/`Session` 完成。这样协议只有一个实现，JS 不需要知道消息编号。
- **不使用 `SharedArrayBuffer`**。它需要 COOP/COEP 响应头，而当前 `cargo xtask serve` 不设置这些头；`postMessage` 复制一份 ArrayBuffer 已经足够，协议流量在本轮规模下不是瓶颈。
- **一个页面一个 worker、一个连接**。worker 内部固定使用 `ConnectionId(0)`；将来做多会话时再扩展 ABI 里的 connection 字段即可。
- **main 保持确定性**。时钟与网络通过 `HostEvent`、文件完成通过 `FsEvent` 进入 `Game`；wasm 平台层只实现请求并回传结果，不直接改世界状态。
- **存档名不归平台层**。客户端和各后端都不生成路径；main 通过 `FsApi` 的目录列举与存在性查询决定名字，浏览器与原生后端共用这一逻辑。
- **列表走协议**。浏览器不直接枚举 OPFS 拼存档列表；main 通过 `FsApi` 列举 `saves/`，用 `SaveList` 把协议路径交给客户端，打开则复用 `OpenDocument`。

### wasm 平台层的两个构建

`ccineud-front` 不应链接 `ccineud-main` 与内置内容包：main 的 `Cargo.toml` 明确只有它自己启用 `content` feature，render 只从协议接收行为包。如果直接把 `ccineud-main` 加进 `ccineud-wasm` 的普通依赖，Cargo 的 feature 合并会让前端构建也编译 content，破坏这条分层。

因此 `ccineud-wasm` 用两个互斥的 feature 分离：

- `front`（默认）：依赖 `ccineud-client`/`ccineud-ui`/`ccineud-common`/`ccineud-util`，产出 `ccineud-front`；
- `server`：依赖 `ccineud-main`，产出 `ccineud-server`；

两个 bin 都设置 `required-features`，`cargo xtask build` 分两次构建，不在同一次构建里同时启用两者。目录仍保持在 `modules/wasm/`，但两个产物不共享依赖图。

## 传输层

### 消息流

```mermaid
sequenceDiagram
    participant Page as main.js
    participant Front as ccineud-front
    participant Worker as worker.js
    participant Server as ccineud-server

    Page->>Front: ccineud_init / 后续每个 rAF 调 ccineud_frame
    Page->>Worker: new Worker
    Worker->>Server: ccineud_server_start
    Worker->>Server: ccineud_server_connect(0)
    Worker->>Page: { type: "ready" }
    Page->>Front: ccineud_worker_connected()
    Front->>Front: 下一帧 Session 发送 Hello
    Front-->>Page: post_stream(Hello bytes)
    Page->>Worker: { type: "stream", data }
    Worker->>Server: reserve / 拷贝 / input_message(0, len)
    Worker->>Server: ccineud_server_tick(performance.now())
    Server-->>Worker: post_stream(0, Welcome + Catalog bytes)
    Worker->>Page: { type: "stream", data }
    Page->>Front: reserve / 拷贝 / input_message(len)
    Front->>Front: 下一帧解码，Shell 解除只读
```

后续的新建、编辑、保存、仿真帧都沿同一条字节流双向传递，不再逐条设计 JS 消息。

客户端收到 `Welcome` 后由 Shell 发送 `ListSaves`，服务端列目录并回复 `SaveList`；之后点击存档只需发送 `OpenDocument`，再等待 `NewDocument` 与 `CommandResult`/`OpenFailed`。

### 前端 ABI

在 `modules/wasm/src/bin/front.rs` 增加以下导出，具体逻辑放在 `modules/wasm/src/frontend/`：

| 导出 | 参数 | 返回 | 作用 |
|:--|:--|:--|:--|
| `ccineud_worker_connected` | 无 | 状态码 | 向 `Front.pending_events` 加入 `ClientEvent::Connected` |
| `ccineud_worker_disconnected` | 无 | 状态码 | 加入 `ClientEvent::Disconnected`，让 Shell 进入只读 |
| `ccineud_input_reserve` | `u32` 字节数 | wasm 内存指针 | 把内部输入缓冲 resize 到该长度并返回指针；`0` 表示失败 |
| `ccineud_input_message` | `u32` 字节数 | 状态码 | 把输入缓冲的前 `len` 字节复制成一条 `ClientEvent::Message` |

新增一个 `env` 导入 `post_stream(ptr, len)`：`ClientHost::send` 在每帧末尾把 outbox 交给它。现有 `ccineud_frame`、指针、滚轮导出保持不变，时间仍由 `ccineud_frame` 的参数传入。`post_stream` 由 `main.js` 合并到 `createWebGLImports` 的返回值后一起传给 `WebAssembly.instantiate`，`webgl.js` 仍然只负责 GL 与文字。

### worker ABI

重写 `modules/wasm/src/bin/server.rs`，删除 `ccineud_server_boot` 占位（`web/smoke.mjs` 同步修改）。新增导出：

| 导出 | 参数 | 返回 | 作用 |
|:--|:--|:--|:--|
| `ccineud_server_start` | 无 | 状态码 | 用 `BuiltinProvider` 与默认 `Settings` 构造 `Game` 与 `WasmHost`（实现 `Host + FsApi`） |
| `ccineud_server_tick` | `f64` 当前时间 | 状态码 | 把当前时间作为 `Clock` 与缓存的事件一起交给 `Game::main_loop` |
| `ccineud_server_connect` | `u32` 连接号 | 状态码 | 加入 `HostEvent::Connected` |
| `ccineud_server_disconnect` | `u32` 连接号 | 状态码 | 加入 `HostEvent::Disconnected` |
| `ccineud_server_input_reserve` | `u32` 字节数 | wasm 内存指针 | 为一条入站字节流、一次文件读取或一次目录列举准备缓冲；`0` 表示失败 |
| `ccineud_server_input_message` | `u32` 连接号、`u32` 字节数 | 状态码 | 把缓冲内容变成 `HostEvent::Message` |
| `ccineud_server_file_read` | `u64` 请求号、`u32` 状态、`u32` 字节数 | 状态码 | 完成一次 `FsApi::read_file` |
| `ccineud_server_file_written` | `u64` 请求号、`u32` 状态 | 状态码 | 完成一次 `FsApi::write_file` |
| `ccineud_server_files_listed` | `u64` 请求号、`u32` 状态、`u32` 字节数 | 状态码 | 完成一次 `FsApi::list_files`；成功时缓冲中是 NUL 分隔的 UTF-8 文件名 |
| `ccineud_server_file_exists` | `u64` 请求号、`u32` 状态、`u32` 是否存在 | 状态码 | 完成一次 `FsApi::file_exists`；状态为 `0` 时是否存在由第三个参数给出 |

新增 `env` 导入：

| 导入 | 参数 | 作用 |
|:--|:--|:--|
| `post_stream` | `u32` 连接号、`u32` 指针、`u32` 长度 | 把 wasm 的 outbox 字节流交给页面 |
| `close_connection` | `u32` 连接号 | 通知页面服务端关闭了会话 |
| `read_file` | `u64` 请求号、`u32` 路径指针、`u32` 路径长度 | 请求 worker 从 OPFS 读取 |
| `write_file` | `u64` 请求号、`u32` 路径指针、`u32` 路径长度、`u32` 数据指针、`u32` 数据长度 | 请求 worker 写入 OPFS |
| `list_files` | `u64` 请求号、`u32` 路径指针、`u32` 路径长度 | 请求 worker 列出 OPFS 目录下的直接文件 |
| `file_exists` | `u64` 请求号、`u32` 路径指针、`u32` 路径长度 | 请求 worker 查询 OPFS 文件是否存在 |

`u64` 在 JS 中是 `BigInt`；路径与数据只在导入调用期间有效，worker 必须立即复制或异步操作前复制。

### 内存所有权规则

两端都不导出通用分配器，只暴露一个受控输入缓冲：

1. JS 调用 `input_reserve(len)`；Rust 把内部 `Vec<u8>` resize 到 `len` 并返回指针。
2. JS **重新读取** `exports.memory.buffer`（resize 可能触发内存增长，旧的 `ArrayBuffer` 会失效），把字节复制到该指针。
3. JS 立即调用 `input_message(len)`，Rust 复制成 `Box<[u8]>` 后加入事件队列。
4. 在 `input_reserve` 与 `input_message` 之间不得调用任何其他 wasm 导出，也不得并发等待异步任务；页面与 worker 都是单线程，按这个顺序同步执行即可。

`len == 0` 是合法的成功结果：跳过 `input_reserve` 与拷贝，直接以长度 `0` 调用对应的消息或完成导出；`input_reserve` 的返回值 `0` 只表示非零长度的分配失败。

反向方向由 Rust 在导入调用返回前把字节复制到 JS（`new Uint8Array(memory.buffer, ptr, len).slice()`），JS 不持有 wasm 内存指针。Rust 侧不需要 `unsafe`：导出指针由 `Vec::as_mut_ptr` 得到，读取前检查 `len` 不超过缓冲长度。

### 启动、时钟与断线

- worker 加载 wasm 后调用 `start`，再调用 `connect(0)`，启动 10 ms 定时器调用 `tick(performance.now())`。默认目标是 10 tps，10 ms 的通知节奏不会让 `TickRateManager` 系统性少 tick。
- worker 在 wasm 与 `start` 完成前先缓存收到的 `stream`，启动后按到达顺序喂给 server，避免握手字节早于实例化完成而丢失。
- 页面收到 `ready` 后才调用 `ccineud_worker_connected`；前端下一帧才发 `Hello`，因此 worker 的 tick 早于握手没有副作用。
- worker 的 `tick` 把缓存的宿主事件（连接、消息、时钟）与文件系统事件（OPFS 完成）一起交给 `Game::main_loop`。文件系统事件不会触发 tick；没有到期 tick 时，`Game` 自己缓存两类事件，这与现有 main 的 tick 模型一致。
- worker 发出 `{ type: "closed" }` 或页面收到 worker `error` 时，页面调用 `ccineud_worker_disconnected`，Shell 进入只读，保留当前标签与画面，不尝试重连。重连留到后续。

## 服务端 worker

### 文件系统接口与事件

文件系统请求不再属于 main 的 `Host`：

- common 增加 `FsApi`：`read_file`、`write_file`、`list_files`、`file_exists` 四个异步请求，请求号使用共用的 `FileRequestId`；完成以 `FsEvent` 回到 main，结果使用从 main 移入 common 的 `FsError`（NotFound、Io、TooLarge、Cancelled）。`list_files` 返回目录下的直接文件名。
- `Host` 只保留 `send` 与 `close_connection`，`HostEvent` 只保留 `Connected`/`Disconnected`/`Message`/`Clock`。`FileIoManager` 仍留在 main，负责请求号分配与排队，并新增列表和存在性请求；发布时接收 `FsApi`。
- `Game` 中接收宿主的入口约束为 `Host + FsApi`。`main_loop` 同时接收两类事件：文件系统事件不触发 tick，只与宿主事件一起在下一个到期 tick 被消费；tick 中先处理断线，再处理文件系统完成，连接层只读宿主事件，文件请求通过 `FsApi` 发布。

common 只声明这些接口与值类型，不包含它们的实现；请求的排队、命名与结果处理都在 main。接口放在 common 是因为客户端以后加载资源包也会使用同一组文件系统请求。

### 让 Game 拥有 provider

`Game<'a, R>` 目前持有 `&'a mut R` 以便 `reload_content`，无法作为 `'static` 值长期放在 worker 的全局槽里。最直接的修正是让 `Game` 拥有 provider：

- `pub struct Game<R> { reg_provider: R, ... }`，`Game::new(source: R, settings)`。
- worker 使用 `Game<BuiltinProvider>`，不依赖任何借用生命周期。

测试 harness 直接随所有权调整，不为借用形式补 `ContentProvider` blanket 实现：`Harness` 去掉生命周期参数，内部持有 `Game<BuiltinProvider>`；构造器调用 `Game::new(BuiltinProvider::new(), settings)`，让 `Game` 拥有 provider，不再借用测试里的 provider。`Harness::new()` 与 `Harness::with_settings(settings)` 不再接收 provider，`game()` 返回 `&Game<BuiltinProvider>`。测试调用点删除临时的 `provider` 变量及其构造和调用参数，改为直接调用无参的 `Harness::new()` 或只带 settings 的 `Harness::with_settings`；辅助函数的 `&Harness<'_>` 改为 `&Harness`，并删除因此不再使用的 `BuiltinProvider` 导入。

这只是 main 公共形状变化的一部分：`Host` 的文件系统职责还要拆到 common 的 `FsApi`/`FsEvent`，`Game` 的宿主约束改为 `Host + FsApi`，`ServerWorkspace` 增加服务端存档名分配。`ConnectionManager` 与协议不变。

### WasmHost

在 `modules/wasm/src/server/` 新增一个和 `FakeHost` 同职责的实现：

```rust
struct WasmHost;

impl Host for WasmHost {
    fn send(&mut self, connection: ConnectionId, frame: &[u8]) {
        imports::post_stream(connection.0, frame);
    }
    fn close_connection(&mut self, connection: ConnectionId) {
        imports::close_connection(connection.0);
    }
}

impl FsApi for WasmHost {
    fn read_file(&mut self, request: FileRequestId, path: &str) {
        imports::read_file(request.0, path);
    }
    fn write_file(&mut self, request: FileRequestId, path: &str, bytes: &[u8]) {
        imports::write_file(request.0, path, bytes);
    }
    fn list_files(&mut self, request: FileRequestId, path: &str) {
        imports::list_files(request.0, path);
    }
    fn file_exists(&mut self, request: FileRequestId, path: &str) {
        imports::file_exists(request.0, path);
    }
}
```

`Server` 持有 `game: Game<BuiltinProvider>`、`host: WasmHost`、`pending: Vec<HostEvent>`、`pending_fs: Vec<FsEvent>`、`scratch: Vec<u8>`，放进 `OnceLock<Mutex<Option<Server>>>`，与前端 `FRONT` 的写法一致。`Game::main_loop(&mut server.host, host_events, fs_events)` 只借用两个无交集的字段。

文件接口的状态码直接映射 `FsError`：`0` 成功、`1` not found、`2` I/O、`3` too large、`4` cancelled。读成功且 `len > 0` 时从 `scratch` 复制字节，列表成功且 `len > 0` 时从 `scratch` 读取 NUL 分隔的文件名；失败时忽略缓冲内容。读或列表完成时，`len > 0` 先 `input_reserve(len)`、拷贝、再调用对应导出，不要绕过输入缓冲；`len == 0` 不调用 `input_reserve`，直接以成功状态和长度 `0` 调用对应导出。`list_files` 对不存在的目录给出空表，`file_exists` 对不存在的文件给出 `false`，两者都不算失败。

### 启动失败

`BuiltinProvider` 加载失败属于构建/内容错误，不在运行时恢复。`ccineud_server_start` 返回非零状态码，worker 通过 `{ type: "error", message }` 通知页面，页面显示错误浮层；不创建半初始化的 `Game`。

## 客户端连接

### FrontHost

目前 `Renderer` 直接实现 `ClientHost`，但 `send` 是空实现。本轮把它拆成一个很薄的宿主包装：

- `Renderer` 只保留 `RenderApi` + `TextMetrics`。
- `FrontHost { renderer: Renderer }` 实现 `ClientHost`，把绘制相关方法转发给 `renderer`。
- `FrontHost::send(frame)` 调用 `imports::post_stream(frame)`。

这样渲染器不关心传输，前端也只有一个平台宿主类型。`ClientHost` 不新增方法；客户端不生成存档路径，也不实现文件系统接口。

### Shell 状态

`Shell` 已经能在 `NewDocument` 到达时创建 `GameScreen`；需要补的是新文档的自动保存：

- `ShellState` 增加 `save_queue: Vec<DocId>`。
- `CommandResult::Applied { doc: Some(doc), .. }` 且 `take_pending(request) == Some(PendingKind::NewDocument)` 时，把 `doc` 放进 `save_queue`。不要对没有对应 pending 的 `Applied` 自动保存。
- `Shell::frame` 在事件派发前、`send_commands` 之前 drain `save_queue`，对每个 doc 排队 `(PendingKind::Save(doc), Request::Save { doc, path: None })`；路径由服务端在首次保存时确定。
- `on_connected`、`on_disconnected`、`on_failure` 清空 `save_queue`。

服务端写入成功后发 `Saved` 与 `Meta`，`GameScreenData` 更新 `path`/`dirty`；保存失败只弹消息对话框，文档继续可玩，仍没有路径，在途保存结束后玩家可以再次点击保存重试。

### 工具栏

- `保存`：非只读且该文档没有在途保存时启用，发送 `Save { doc, path: None }`；有路径时原位保存，无路径时由服务端命名，因此首次保存失败后可以再次点击保存重试。`PendingKind::Save(doc)` 记录在途保存的目标文档，按钮状态和点击处理都据此避免同一文档的重复保存。
- `另存为`：继续禁用，等待 `TextInput` 与文件名输入。
- 新增 `运行/暂停`：读取 `world.data.sim.status`，发送现有的 `WorkspaceCommand::Simulation { doc, command: Run/Pause }`；没有协议改动。按钮文字随权威 `DocumentDelta::Sim` 变化。状态栏补一个仿真时间标签，让运行结果可见、可验收。

这样新文档创建后能看到首帧，也能让玩家推进仿真；否则世界永远停在 0 秒的暂停状态，“进入世界游玩”不完整。

## 新建游戏存档

### 流程

1. 服务端握手时发送 `Welcome` 与 `ContentCatalog`，客户端解除只读；欢迎页“新建文档”按现有逻辑打开表单。
2. 表单用 `ListPresets` 拿预设；确认后发送 `NewDocument { name: None, pack, preset }`。
3. `ServerWorkspace` 创建文档，向会话广播 `NewDocument`（含行为包、地形、`SimState`），并回 `CommandResult::Applied { doc }`；客户端把新文档变成活动 `GameScreen`。
4. 客户端在下一帧为新 doc 排队发送 `Save { doc, path: None }`。
5. 服务端发现文档没有路径，通过 `FsApi` 查询 `saves` 目录并确定唯一存档名；worker 用 OPFS 写入后，客户端收到 `Saved`，`Meta` 把 `path` 同步到标签，状态栏显示路径，保存按钮保持可用。
6. 服务端文档 tick 产出首帧；客户端把它存进 `GameScreenData.frame`，视图显示地形与对象。逐端子电压/电流的绘制不在本轮。

第 3 步与第 4 步是分开的请求：`NewDocument` 不负责确定路径或写入文件，保存仍然走现有的 `Save` 路径。这样 main 不需要把“创建文档”和“写文件”耦合在一起，客户端也能在保存失败时保留可玩的文档。

### 存档名由服务端确定

文档尚无路径时，`Save { path: None }` 由 main 决定目标路径；`Save { path: Some(path) }` 仍使用调用方给出的显式目标，已有路径的文档仍原位保存。命名逻辑放在 main，因为所有后端共用同一套文件系统语义，它不应依赖浏览器时钟、随机数或 wasm 特有行为。

- main 以文档标题生成候选名 `saves/<标题>.ce`。标题中的路径分隔符与控制字符替换为下划线，空标题退回 `untitled`；候选名已被占用时依次尝试 `<标题>-2.ce`、`<标题>-3.ce`。
- 先用 `FsApi::list_files("saves")` 取得已有直接文件名，结合 main 为在途命名保留的路径选出候选，再用 `FsApi::file_exists` 确认候选不存在；返回存在时递增序号继续确认。main 的保留集合避免同时发起的新文档保存互相重名，等待同一文档命名的多个保存请求共用一次命名。
- 目录不存在时列表为空，`file_exists` 对不存在的文件返回 `false`；列举或查询失败则相应的 `Save` 失败，不写入文件，文档继续可玩且仍无路径。
- 路径只在写入成功后随 `Meta` 提交到文档；写入失败时文档仍无路径，在途保存结束后保存按钮重新可用，下次保存重新命名。

存档的列举、欢迎页展示与直接打开见下一节。

### OPFS 布局

worker 把协议路径映射到应用私有存储：

| 层 | 值 |
|:--|:--|
| 协议路径 | `saves/<标题>[-序号].ce` |
| OPFS | `ccineud/saves/<标题>[-序号].ce` |
| 文件内容 | 现有 `storage::encode` 产物（magic + version + shared + circuit） |

`worker.js` 负责：

- `navigator.storage.getDirectory()` 取根目录；
- 拒绝空段、`.`、`..`、绝对路径与反斜杠；
- 写入时逐级 `getDirectoryHandle(..., { create: true })`，读取、列举与存在性查询不创建目录；
- 读失败 `NotFoundError` → `1`，其余异常 → `2`；列目录时 `NotFoundError` 视为空列表，存在性查询时 `NotFoundError` 视为不存在；
- 读完成后把字节写进 `ccineud_server_input_reserve` 缓冲，再调用 `ccineud_server_file_read`；列表完成后把 NUL 分隔的文件名写进缓冲，再调用 `ccineud_server_files_listed`；空文件或空列表（0 字节）不调用 `input_reserve`，直接以长度 `0` 调用对应完成导出；存在性查询完成后调用 `ccineud_server_file_exists`；写完成后只调用 `ccineud_server_file_written`。

OPFS 不可用（非安全上下文、旧浏览器或配额错误）时，保存请求失败并弹消息；新建与游玩不受影响。首版不引入索引数据库回退，也不使用系统文件选择器，符合 `doc/features.md` 中“首版文件存在应用存储里”的定位。

## 打开存档与欢迎页列表

### 协议

新增两个消息，均追加在各自枚举末尾：

- `ClientToServer::ListSaves { request }`：请求应用存储 `saves/` 中的存档列表。
- `ServerToClient::SaveList { request, paths, error }`：`paths` 是 `saves/` 下的协议路径，按路径升序；`error` 为失败原因，失败时 `paths` 为空，不关闭会话。

打开沿用现有 `OpenDocument { request, path }` 与失败应答 `OpenFailed`；成功仍由 `NewDocument`（含 `path` 与标题）、重放流和 `CommandResult::Applied` 表达。`ListSaves` 是只读查询，不进入 `WorkspaceCommand`，也不影响文档状态。`PROTOCOL_VERSION` 按预发布约定保持 1。

### 服务端

- 会话层把 `ListSaves` 转成一次文件列表意图，由 `ServerWorkspace` 排队 `FileIoManager::list("saves")`；它与命名用的列举共用 `FsApi`，但用途和待处理请求分开记录。
- 列表完成时只保留 `saves/` 下的直接 `.ce` 文件，补上 `saves/` 前缀并按路径排序，向请求会话回复 `SaveList`。列举失败时回复非空的 `error` 和空列表；请求会话在完成前断开则丢弃结果。
- 存档命名的列举、欢迎页的列举与打开用的读取分别在 `pending_files` 中记录用途和请求会话；`FsEvent` 只按请求号路由，不能把列表结果当成命名结果。
- `OpenDocument` 继续走现有读取与解码：成功时插入文档，标题取文件 stem，`path` 取请求路径，`dirty = false`，广播 `NewDocument` 与重放流，并向请求会话回 `CommandResult::Applied`；读取或解码失败回 `OpenFailed`，不改工作区。打开不写文件，也不自动触发保存。

### 客户端

- `Session` 增加 `Request::ListSaves`，编码为 `ClientToServer::ListSaves`；`SaveList` 到达后更新欢迎页列表。`PendingKind::ListSaves` 记录未完成的列表请求，同一时刻只保留一个，并在 `ShellState` 中保留一个待刷新标记用于合并后续刷新请求。
- `Shell` 在收到 `Welcome` 后请求第一次列表（此时 `Session` 已经就绪，不依赖连接事件）；活动页切到欢迎页、关闭最后一个文档标签，以及欢迎页可见时保存成功（`Saved` 的成功结果）时也触发刷新。已有未完成列表请求时不重复发送，只标记待刷新，等 `SaveList` 返回后再补发一次，避免请求并发和结果乱序。列表请求失败时保留现有列表并显示消息，不进入只读；连接断开时清空列表请求和待刷新标记。
- 存档列表不放在 `ShellState`。移除欢迎页原来的“打开文档”按钮，欢迎页新增 `#[derive(Widget)] struct SavesList { paths: Vec<Box<str>>, #[ui(widget, on_click = Self::on_save_btn_clicked, path = [..])] btns: Columns<Button> }`；`SaveList` 到达时，Shell 同时重建 `paths` 与 `btns.children`，按钮文字只用于显示（路径去掉 `saves/` 前缀与 `.ce` 后缀后的文件名），空列表时按钮为空，并显示“暂无存档”提示。行顺序保持服务端给出的顺序。
- `SavesList::on_save_btn_clicked` 用点击下标从 `paths` 取出精确的协议路径，直接排队 `OpenDocument { path }`，不打开 `OpenForm`，也不从按钮文字反推路径；`PendingKind::Open` 记录等待中的打开。打开请求等待期间列表按钮保持禁用，避免重复发送。
- `NewDocument` 到达照旧创建并激活游戏标签；打开的请求收到 `CommandResult::Applied` 时清除 pending，收到 `OpenFailed` 时弹消息对话框并重新请求列表，去掉可能已失效的条目。打开期间欢迎页和列表保持可见。
- 打开成功的文档已有路径，不进入自动保存队列；状态栏显示路径，保存按钮可用。

### 已知限制

欢迎页列表只展示 `saves/` 下的文件名，不读取存档内容，因此不显示存档内标题、保存时间或修改时间，也不支持排序、重命名和删除。打开后的标题仍由文件名生成，文件名带序号时标题也带序号。

## 失败处理

| 场景 | 表现 |
|:--|:--|
| worker wasm 加载/实例化失败 | 页面错误浮层；前端不连接 |
| `ccineud_server_start` 内容加载失败 | worker 发 `error`；页面错误浮层 |
| 协议版本不匹配、坏包、包过大 | 服务端 `Fatal` 后关闭会话；前端只读，保留画面 |
| worker 崩溃或 `onerror` | 页面调用 `ccineud_worker_disconnected`，显示浮层，不自动重连 |
| OPFS 读/写/列举/存在性查询失败 | `OpenFailed`/`Saved` 失败消息；文档继续可玩 |
| 首次保存时目录列举或存在性查询失败 | `Saved` 失败消息；文档保持无路径，不写入文件，之后可重试保存 |
| 欢迎页列表请求失败 | `SaveList` 带错误；弹消息并保留现有列表；新建与游玩不受影响 |
| 打开已失效或损坏的存档 | `OpenFailed`；弹消息，不创建空标签；重新请求列表（已删除的条目消失，损坏但存在的条目仍在） |
| 页面刷新 | worker 终止，应用存储保留；不自动恢复文档，欢迎页重新列出存档供手动打开 |

所有平台错误都是值（`FsError`/状态码），不得让 wasm 因用户输入 trap；唯一允许的 trap 是 OOM 或内部 bug。

## 改动清单

| 文件/目录 | 改动 |
|:--|:--|
| `modules/common/src/fs.rs` | 新增 `FsApi`、`FsEvent`、`FileRequestId` 与文件错误类型，说明异步请求与完成事件的契约 |
| `modules/common/src/lib.rs` | 导出文件系统接口模块，并把公共层规则收敛为“不含 I/O、时钟、线程、随机数与平台 API 的具体实现” |
| `modules/common/src/proto/c2s.rs` | 新增 `ListSaves` 请求；更新 `Save` 的文档注释：无路径文档的 `None` 表示由服务端命名 |
| `modules/common/src/proto/s2c.rs` | 新增 `SaveList` 应答 |
| `modules/common/src/proto/mod.rs` | 在协议导览中说明 `ListSaves`/`SaveList` 与预发布版本策略 |
| `modules/main/src/host.rs` | `Host` 只保留发送与关闭连接，`HostEvent` 去掉文件完成；`FileIoManager` 增加列表与存在性请求并面向 `FsApi` 发布，移出文件请求类型 |
| `modules/main/src/game.rs` | `Game` 拥有 provider，去掉生命周期；宿主约束改为 `Host + FsApi`；`main_loop`/`tick` 接收宿主事件与文件系统事件两类输入 |
| `modules/main/src/connection.rs` | 把 `ListSaves` 转成文件列表意图；保留打开与保存的现有意图 |
| `modules/main/src/document.rs` | 处理 `FsEvent`；实现服务端存档名分配、在途路径保留与失败应答；处理存档列表完成并回复 `SaveList` |
| `modules/main/tests/harness/mod.rs` | `Harness` 去掉生命周期并构造、拥有 `BuiltinProvider`；构造器去掉 provider 参数，`game()` 返回 `Game<BuiltinProvider>` |
| `modules/main/tests/harness/host.rs` | `FakeHost` 实现 `FsApi`，记录列表与存在性请求并回传对应 `FsEvent` |
| `modules/main/tests/*` | 调用点删除 provider 变量与参数、`Harness<'_>` 改为 `Harness`，清理无用导入；新增服务端命名、同名避让、在途命名等待、列表应答与打开失败用例 |
| `modules/client/src/session.rs` | 增加 `ListSaves` 请求的编码 |
| `modules/client/src/shell.rs` | 新文档自动保存队列发送无路径保存；欢迎页 `SavesList` 持有精确路径与按钮并按索引打开；`PendingKind::ListSaves`/`Save(DocId)`、列表刷新合并、`Welcome` 后与切回欢迎页/保存成功后的列表请求、保存按钮对无路径文档可用、运行/暂停按钮、状态栏仿真时间、`save_queue` 清理 |
| `modules/client/tests/*` | 新增自动保存、首次保存失败后重试、`SavesList` 的路径保存与按索引打开、列表刷新合并、打开失败与损坏条目保留用例；客户端宿主实现不再需要提供存档路径 |
| `modules/wasm/Cargo.toml` | 增加 `front`/`server` feature、可选依赖与 bin 的 `required-features`；server 才依赖 `ccineud-main` |
| `modules/wasm/src/lib.rs` | 按 feature 分别导出 `frontend`/`server`，删除 `server_boot` |
| `modules/wasm/src/server/mod.rs` | `Server` 状态与两类事件队列、`Host + FsApi`、ABI 实现 |
| `modules/wasm/src/server/imports.rs` | 服务端 `env` 导入声明与安全包装，含文件列举与存在性查询 |
| `modules/wasm/src/bin/server.rs` | 导出 `start/tick/connect/...`，删除 boot 占位 |
| `modules/wasm/src/frontend/mod.rs` | `FrontHost`（不生成存档路径）、输入缓冲、connected/message 导出 |
| `modules/wasm/src/frontend/imports.rs` | `post_stream` |
| `modules/wasm/src/frontend/render.rs` | 移除 `ClientHost` 空 `send`，只保留渲染与文本度量 |
| `modules/wasm/src/bin/front.rs` | 新导出包装 |
| `modules/xtask/src/main.rs` | `build` 分两次编译 front 与 server，保留 `web/pkg` 拷贝 |
| `web/main.js` | worker 生命周期、字节桥、错误浮层、断线通知，以及把 `post_stream` 合并进 `env` |
| `web/worker.js` | server wasm、env 导入、tick、OPFS 读/写/列举/存在性查询 |
| `web/smoke.mjs` | 导入/导出表（含文件列举与存在性）、空目录的零长度列表、server 启停与独立内存断言 |
| `doc/implementations.md` | 实现后同步公共文件系统接口、wasm 平台层与服务端存档命名说明 |

## 测试与验收

### 原生与编译

- `cargo test --workspace`：`Game` 所有权调整、`FsApi`/`FsEvent` 拆分、服务端存档命名与在途冲突、存档列表应答、欢迎页列表与打开失败流程、客户端自动保存与首次保存失败后重试、列表刷新合并、现有主框架用例全部通过。
- `cargo check --workspace --all-targets`。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown`。
- `cargo check -p ccineud-wasm --no-default-features --features server --target wasm32-unknown-unknown`。
- `cargo fmt --all --check`，`cargo clippy -p ccineud-wasm --all-targets`（至少不新增告警）。

### Node 冒烟

- `cargo xtask build && node web/smoke.mjs`。
- 断言 front 的 `env` 导入包含 `post_stream`，导出包含四个新入口。
- 断言 server 的 `env` 导入包含读、写、列举与存在性查询，导出包含两个文件完成和两个目录查询完成入口。
- 实例化 server wasm，断言其与 front 内存独立、`start`/`connect`/`tick` 返回 0；用假的文件导入回应列表与存在性查询（包含空目录返回 0 字节列表的成功结果），断言保存路径由 server 请求命名，而不是由调用方预先写入。
- 验证 `ListSaves`/`SaveList` 的编解码，以及假文件系统返回 `saves` 文件名时 server 生成排序后的协议路径并回复给会话。
- 用 front 产生的 `Hello` 字节流喂给 server，再 tick，断言 `post_stream` 捕获到非空响应；不依赖手写协议字节。

### 浏览器验收

用 `cargo xtask serve` 打开 `http://127.0.0.1:8099/`，在真实 WebGL2 下检查：

1. 页面 `dataset.status == "ready"`、`__ccineudWorkerReady == true`、无控制台错误。
2. 欢迎页“新建文档”可用并显示空的存档列表；打开表单能看到内容包与预设。
3. 确认后出现游戏标签，地图显示地形与网格；标签标题为 `untitled N`。
4. 等待自动保存后，状态栏路径以 `saves/` 开头且文件名来自文档标题；用页面脚本遍历 OPFS 确认 `ccineud/saves/*.ce` 存在且文件头为存档 magic。
5. 切换到单线图、滚轮缩放、拖拽平移；放置母线、发电机、负荷并接线，画面与日志更新，标签标题出现脏标记 `*`；点击保存并等待 `Saved` 成功，确认 `*` 消失且状态栏路径不变。
6. 点击运行，状态变为运行，状态栏仿真时间增长；再点击暂停。关闭标签回到欢迎页，存档列表出现刚保存的条目，名称与文件 stem 一致。
7. 重新加载页面：欢迎页仍可用，列表仍包含旧存档；点击该条目直接打开游戏标签，地图、地形与保存的电路恢复，标签标题取自文件名，且不会自动产生新存档。
8. 关闭标签，再新建一个文档并等待自动保存，确认新存档名避让已有文件且欢迎页列表同时列出两项；点击已有存档仍打开原来的内容。

### 失败路径

- 人为让 worker 的 `start` 失败（例如临时改坏返回码或让资源加载失败），确认错误浮层出现、前端不进入可写状态。
- 在 OPFS 写入时注入异常（例如把路径改成非法），确认 `Saved` 失败消息出现，文档仍可编辑。
- 让 OPFS 目录列举或存在性查询失败，确认首次保存返回失败消息、没有创建文件，文档仍可编辑并可再次保存。
- 让欢迎页的目录列举失败，确认列表显示错误消息但不关闭会话，新建与游玩仍可用。
- 删除列表中的存档后点击它，确认 `OpenFailed` 消息出现、不创建空标签，列表刷新后不再包含该条目。
- 破坏（但保留）列表中的存档后点击它，确认 `OpenFailed` 消息出现、不创建空标签，列表刷新后该条目仍在（`saves/` 下仍有该 `.ce` 文件），删除文件后才会消失。

## 分阶段实施

1. **main 公共形状与 server 骨架**：`Game` 拥有 provider；common 增加 `FsApi`/`FsEvent`，main 的 `Host` 拆出文件请求且 `Game` 约束改为 `Host + FsApi`；wasm crate 依赖 main；server 模块 + `WasmHost` + start/connect/tick；Node 冒烟能启动。
2. **传输 ABI**：前端 `FrontHost`、输入缓冲、connected/message；worker 与页面的字节桥；浏览器能完成握手并收到 `ContentCatalog`。
3. **新建与进入世界**：确认 `NewDocument` → `GameScreen` → 首帧的链路；浏览器截图验证地图、单线图、放置、接线。
4. **存档**：服务端存档命名（列举、存在性查询与在途保留）、无路径保存、自动保存、编辑后手动保存、保存失败重试、OPFS；验收文件存在且同名标题不互相覆盖。
5. **运行/暂停**：工具栏按钮与 `SimCommand`；验收帧时间推进。
6. **打开存档与欢迎页列表**：`ListSaves`/`SaveList`、服务端列表应答、欢迎页列出全部存档并点击打开；验收打开后的标签与保存内容一致。
7. **测试与文档**：全量测试、浏览器验收、`doc/implementations.md` 与 `progress.md` 同步。

每一阶段都以“可独立验证的退出条件”结束；第三阶段完成后即使存档尚未接通，也应能在浏览器中新建并游玩，第四阶段只补持久化，第六阶段只补列表与打开，不改变存档格式与进入世界的链路。

## 风险与备选

| 风险 | 应对 |
|:--|:--|
| `Game` 所有权改动波及测试 | 不新增借用形式的 blanket 实现；让 `Harness` 自己构造并拥有 `BuiltinProvider`，机械调整测试调用点，不改业务断言 |
| wasm 体积/编译时间上升 | 只把 `ccineud-main` 链入 server；release + `lto = "thin"`；必要时后续再裁剪 |
| OPFS 在目标浏览器不可用 | 保存失败提示；游玩不受影响；后续可加 IndexedDB 回退 |
| postMessage 复制大文档卡顿 | 本轮单文档、空世界；后续再评估分片或 SAB |
| worker 定时器被后台节流 | 不做追帧；恢复时只推进到下一次到期 tick，符合现有 `TickRateManager` 语义 |
| 首次保存需要额外的目录列举与存在性查询 | 只在文档尚无路径时发生；列表结果与在途保留避免逐名查询；查询失败不创建文件，可重试 |
| 标题含路径字符或与已有文件重名 | 清洗标题、固定 `saves/` 前缀并追加序号；保存路径仍由 main 确定 |
| 保存失败后没有路径 | 保存按钮在请求结束后保持可用，点击时重新命名并写入；玩家可继续编辑 |
| 列表条目在请求后失效 | 打开失败回 `OpenFailed` 并重新请求列表；不创建空标签 |
| 同一存档被重复点击 | 客户端在打开请求等待期间禁用存档按钮；服务端不额外去重，按收到的打开请求处理 |
| 欢迎页列表请求失败 | 保留现有列表并提示，不改变可写状态；下次回到欢迎页或重新握手再请求 |

## 暂不在本轮

- 另存为、最近文件、重命名、删除存档、存档排序与元数据展示。
- 键盘/IME 与 `TextInput`/`Select` 的完整实现；因此另存为表单仍不可达，打开存档由欢迎页列表直接发起。
- 未保存关闭确认、退出确认、崩溃恢复与自动重连。
- 多页面/多会话、多人游戏、网络 WebSocket 服务端。
- 存档分片、压缩、增量保存与保存/打开进度。
- 撤销/重做、站址/站框、地图双坐标等既有 `doc/todo.md` 条目。
