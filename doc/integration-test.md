# ccineud 集成测试方案与 test harness 架构

本文定义 `ccineud-main` 的集成测试方案：test harness 的分层与接口、测试夹具与 oracle、确定性与故障注入手段、全部游戏操作对应的测试用例清单、端到端验收场景、执行与 CI 策略、以及对其它 crate 的测试钩子要求。

语义冲突时以 [`ccineud-main.md`](ccineud-main.md) 为准，crate 级分工以 [`implementations.md`](implementations.md) 为准；本文只规定「怎么测」，不改变被测定语义。文中 `CmdOp`、`RuntimeOp`、`FileCmd`、`DocId`、`FileId`、消息名、错误码、`GameWorld`、`Binding`、`UnitKey`、`PartKey`、`NodeKey` 等均沿用 main 文档的定义。

本文共给出 482 条具体用例（`IT-*` 474 条、`E2E-*` 8 条）与 21 条通用负例/后置模板（`NEG` 14 条、`POST` 7 条，其中 `POST-02` 按 `POST-02a/02b` 两种批语义展开），覆盖 main 文档定义的全部 `CmdOp`、`RuntimeOp`、`FileCmd`、消息与文档状态；计数由 `IT-BND-008` 的脚本按表格编号核对，增删用例时同步更新本行。本文是测试方案初稿：文中的用例编号（`IT-*`）是稳定标识，测试函数名必须带这个编号；harness 的 Rust 类型只示意接口形状，实现时按仓库约定（不使用 `Rc`/`Arc`/`Cell`/`RefCell`/`unsafe`，迭代优先于递归）落地，细节记到 `progress.md`。

## 定位与范围

### 测什么

集成测试验证的是**跨模块契约**，不是单个函数的实现细节：

| 层 | 被测对象 | 驱动方式 | 主要断言来源 |
|:--|:--|:--|:--|
| L0 单元 | 各 crate 内模块 | 直接调用 | 模块内部状态（各 crate 自己的 `#[cfg(test)]`） |
| **L1 main 内部集成** | `GameSession` + `GameWorld` + `WorldModel` + `Assembler` + `Simulator` + `RunState` | main 的只读视图与 testkit 入口 | 只读世界视图、绑定表报告、core 状态、装配等价检查 |
| **L2 协议集成** | `MainHandler` + `ccineud-common` 协议 + `ccineud-lib` 主循环 | `Headless` + 假渲染端 | 收发的消息、镜像、显示表、快照、文件字节 |
| **L3 双端契约** | main 与 render 共用的 proto/registry 线格式 | 用 render 共用的、不含 `content` 的解码路径解码 main 消息 | 解码成功、字段、`RegistryMeta` 表现子集 |
| **L4 验收** | 完整游戏会话 | L2 harness 跑脚本 | 电压/频率/负载率/统计/告警/文件续跑 |

集成测试**不**验证：

- core 的数值正确性（由 `ccineud-core` 自己的回归与解析解对照负责，见 [`ccineud-core.md`](ccineud-core.md)）；
- render 的像素、布局、命中测试与输入解释（由 render 自己的测试与空后端 `Draw` 列表快照负责，见 [`ccineud-render.md`](ccineud-render.md)）；
- lib 的窗口、GPU、音频与真实文件系统（由 lib 的空后端与平台冒烟负责）。

render 本地的纯界面动作（标签切换、相机、选择、面板、LOD、悬停）不产生协议消息，不属于本文的用例；它们与 main 的**边界**（哪些动作发哪条消息）由「操作覆盖矩阵」核对。

### 与 main 文档不变量章节的关系

[`ccineud-main.md`](ccineud-main.md) 的「不变量与测试」列出的每条架构不变量，本文都指定可执行载体：

| 不变量组 | 本文载体 |
|:--|:--|
| 领域边界、内容边界、原语边界 | `IT-BND`、`IT-REG-012`、`IT-REG-018` |
| 组合根、工作区、文档与标签页 | `INV-LIFE`、`INV-DOC`、`IT-SESS`、`IT-DOC` |
| 文件与文件索引 | `INV-FILE`、`IT-FILE`、`IT-SAVE` |
| 配置分层、内容刷新 | `INV-LIFE`、`IT-FILE`、`IT-REG` |
| 注册表确定性、内容哈希 | `IT-REG-001/002/013` |
| 确定性、句柄与 `ObjId` | `IT-DET`、`IT-UNDO-007/010`、`IT-FILE-017` |
| 端口与网络、地节点 | `IT-WIRE`、`IT-ASM-010/011` |
| 线路几何、多相线路组 | `IT-LINE`、`IT-GEO` |
| 地图生成 | `IT-MAP`、`IT-REG-015/016` |
| 装配、绑定表、增量等价 | `IT-ASM`、`IT-BIND` |
| 开关、时间、负荷注入 | `IT-OPS` |
| 显示表、告警、统计 | `IT-SCENE`、`IT-ALARM` |
| 编辑、撤销 | `IT-PLACE`..`IT-CLIP`、`IT-UNDO` |
| 存档 | `IT-SAVE`、`IT-FILE` |
| 消息 | `IT-PROTO`、`IT-SESS`、`IT-DOC` |
| 资源与预算 | `IT-PERF`、`IT-ROBUST` |

## 测试目标与门禁

### 量化目标

| 目标 | 指标 | 门禁 |
|:--|:--|:--|
| 操作覆盖 | 「操作覆盖矩阵」中每个 `CmdOp`/`RuntimeOp`/`FileOp` 至少一条正例、一条负例；「消息覆盖」中每条消息至少被一条 `IT-PROTO`/`IT-SESS`/`IT-DOC`/`IT-FILE`/`IT-SAVE`/`IT-MAP`/`IT-ALARM` 用例覆盖 | 100%，缺项即失败 |
| 不变量覆盖 | 「断言与不变量 oracle」每条 `INV-*` 至少被一个用例显式断言 | 100% |
| 错误路径 | main 文档「错误码」表里的每个 `ErrorCode` 至少一条用例触发（`NEG` 模板算命中） | 100% |
| 确定性 | 同一脚本两次运行的归一化轨迹逐位相同 | 每个用例组至少一条 |
| 文件 | 每个世界夹具 `save→close→open→save` 字节相同；打开后续跑与原地续跑逐位相同；文件索引与数据一致 | 全夹具 |
| 装配等价 | 增量维护结果与整体重装逐项相同 | 每个随机编辑序列 |
| 无 panic | fuzz 解码、畸形消息、极端命令不 panic | 全部 |
| 预算 | 单文档目标规模下单 tick 耗时目标 ≤ 8 ms、其中仿真 ≤ 6 ms（release，参考机）；多文档总开销随打开数线性增长。**只记录数值，不作门禁，也不参与任何语义断言** | nightly，记录数值 |

### 通过标准

一个用例只有同时满足下列条件才算通过：

1. 命令/操作的 `Ack` 与请求号一一对应，结果码符合期望；
2. 出站消息的版本、序号、表-快照配对满足「断言与不变量 oracle」的 `INV-PROTO-*`；
3. 「断言与不变量 oracle」的 `INV-*` 全量检查通过；
4. 用例声明的模型、电气、显示、告警、文件后置条件全部命中；
5. 同一用例重复运行两次（或按「确定性与重放测试」重放）得到相同归一化轨迹；
6. 测试进程内没有未捕获 panic、没有断言外的日志/Warning（`ContentError`、`FrequencyUpdateSkipped` 等预期警告需在用例里显式登记）。

## Harness 总体架构

### 组成与依赖

```mermaid
flowchart TB
    subgraph suites["测试套件（ccineud-testkit/tests/*.rs）"]
        it1["it_edit / it_line / it_ops / it_save ..."]
        e2e["e2e_acceptance / e2e_three_phase ..."]
        fuzz["it_random / it_perf"]
    end
    subgraph kit["ccineud-testkit（dev-only 库）"]
        driver["Harness 驱动<br/>虚拟时钟 · tick · 消息泵"]
        peer["Peer 假渲染端<br/>编解码 · 镜像 · 待确认对账"]
        store["MemStorage 适配<br/>字节注入 · 故障注入"]
        fixture["Fixture 内容夹具<br/>baseline / minimal / extended / stress / invalid"]
        scenario["Scenario 场景构造器<br/>世界/站/元件/线路/杆塔 DSL"]
        oracle["Oracle 不变量检查<br/>模型 · 装配 · 表 · 协议"]
        trace["Trace 轨迹与摘要<br/>golden · 确定性重放"]
        rng["确定性 RNG<br/>随机编辑序列 + 前缀收缩"]
    end
    subgraph sut["被测系统"]
        main["ccineud-main<br/>Game + GameSession + GameWorld"]
        common["ccineud-common<br/>proto + registry + content"]
        core["ccineud-core<br/>World + restore/export"]
        lib["ccineud-lib<br/>Headless + Storage"]
    end
    it1 --> driver
    e2e --> driver
    fuzz --> rng
    fuzz --> driver
    driver --> peer
    driver --> store
    driver --> fixture
    driver --> scenario
    driver --> oracle
    driver --> trace
    driver --> lib
    peer --> common
    fixture --> common
    scenario --> common
    driver --> main
    main --> common
    main --> core
    main --> lib
```

- `ccineud-testkit` 是 **workspace 成员、`publish = false` 的 dev-only crate**，不被任何产品 crate 依赖；产品依赖方向不变。
- 依赖：`ccineud-main`（启用 `testkit` feature）、`ccineud-common`（启用 `content`）、`ccineud-core`、`ccineud-util`、`ccineud-lib`（启用 `headless`）。不使用第三方测试框架与随机库；断言用 `std`，RNG 自写。
- harness 本身不使用 `Rc`/`Arc`/`Cell`/`RefCell`/`unsafe`；夹具与镜像用拥有所有权的 `Vec`/`BTreeMap` 和下标引用。

### 两条驱动路径

| 路径 | 入口 | 用途 | 何时用 |
|:--|:--|:--|:--|
| **`Harness`（协议路径）** | `Headless::tick(MainHandler)` | 全部 L2/L4 用例：命令、消息、会话状态机、存档请求、告警、显示表 | 默认；也是验收脚本的唯一入口 |
| **`Sim`（直连路径）** | main 的产品只读视图与 testkit 直连入口（先打开一个文档） | L1 用例：装配等价、绑定表、内部计数、极端规模、强制求解失败 | 需要看协议之外的内部状态时 |

两条路径共用 `Fixture`、`Scenario`、`Oracle` 与 `Trace`。**同一语义必须只在一个层次断言一次**：能用协议断言的不下沉到 `Sim`；`Sim` 只用于协议看不到的东西（装配等价、绑定所有权、topo epoch、计划缓存大小）。

不把真实 `ccineud-render` 拉进集成测试的原因：

- render 需要窗口、GPU 上下文与帧循环，测试会变成平台冒烟，且结果不可逐位比较；
- main 与 render 的契约是 `ccineud-common` 的消息，用同一个编解码器构造/解析就能覆盖字段、版本与顺序，不需要绘制；
- 假渲染端可以主动构造畸形消息、跳号与重同步，真实 render 不会产生这些输入；
- 需要验证真实 render 的镜像与绘制时，另设浏览器/原生端到端冒烟（不属于本文门禁）。

### `Harness` 生命周期

```rust
pub struct Harness {
    fixture: FixtureView,      // name + RegistryMeta；Registry 主副本在 Game 里
    headless: Headless,        // 虚拟时钟 + 内存 Storage + 消息队列
    game: Game,                // ccineud-main 的 MainHandler 实现与组合根
    clock: VirtualClock,
    peer: Peer,                // 假渲染端：编码入站、解码出站、按 DocId 维护镜像
    req: u32,                  // 渲染侧请求号（FileCmd/Cmd/Ops 共用），从 1 开始
    trace: Trace,
}

impl Harness {
    pub fn new(fixture: Fixture) -> Harness;
    pub fn new_with_id_base(fixture: Fixture, id_base: u64) -> Harness;
    pub fn boot(&mut self) -> BootInfo;                    // Welcome / RegistryMeta / Workspace{[]}
    pub fn new_file(&mut self, spec: &NewFileSpec) -> DocId; // FileCmd::New，等文档 Running
    pub fn open_file(&mut self, file: FileId) -> DocId;      // FileCmd::Open，等文档 Running
    pub fn close_doc(&mut self, doc: DocId, save: bool) -> FileView; // FileCmd::Close
    pub fn activate(&mut self, doc: DocId);                  // FileCmd::Activate
    pub fn save(&mut self, doc: DocId) -> FileView;          // FileCmd::Save（已绑定文件）
    pub fn save_as(&mut self, doc: DocId, name: &str) -> FileView; // FileCmd::SaveAs
    pub fn list_files(&mut self) -> Vec<FileEntry>;          // FileCmd::ListFiles
    pub fn delete_file(&mut self, file: FileId) -> FileView;
    pub fn rename_file(&mut self, file: FileId, name: &str) -> FileView;
    pub fn quit(&mut self, force: bool) -> bool;             // 返回 main 是否 Exit
    pub fn cmd(&mut self, doc: DocId, cmds: &[CmdOp]) -> AckView;   // 一条 Cmd 消息
    pub fn ops(&mut self, doc: DocId, ops: &[RuntimeOp]) -> AckView; // 一条 Ops 消息
    pub fn tick(&mut self);                                  // dt = 1/60 s
    pub fn tick_dt(&mut self, dt: f64);
    pub fn tick_until(&mut self, pred: impl Fn(&Peer) -> bool, max_ticks: u32);
    pub fn run_wall(&mut self, secs: f64);
    pub fn run_sim(&mut self, doc: DocId, sim_secs: f64);    // 推进该文档到 sim_time 增长指定值
    pub fn terrain_request(&mut self, doc: DocId, focus: ChunkKey,
                           visible: &[ChunkKey]) -> Vec<ChunkTerrain>;
    pub fn history(&mut self, doc: DocId, range: HistoryRange) -> History;
    pub fn resync(&mut self, doc: DocId);
    pub fn doc_ui(&mut self, doc: DocId, blob: &[u8]);
    pub fn settings(&mut self, blob: &[u8]);
    pub fn seed_file(&mut self, name: &str, kind: FileKind, bytes: &[u8]) -> FileId; // 直接写 MemStorage + 索引
    pub fn game(&self) -> &Game;                             // testkit feature 钩子
    pub fn workspace(&self) -> &Workspace;
    pub fn active_doc(&self) -> Option<DocId>;
    pub fn session(&self, doc: DocId) -> &GameSession;       // 仅 Loaded 文档
    pub fn session_mut(&mut self, doc: DocId) -> &mut GameSession; // 给 Sim 用
    pub fn registry(&self) -> &Registry;
    pub fn peer(&self) -> &Peer;
    pub fn debug(&self) -> DebugSummary;
    pub fn assert_invariants(&self);
}
```

约定：

- `boot` 发 `Ready`，等 `Welcome + RegistryMeta + Workspace { docs: [], active: None }`；**空工作区没有世界**，此时 `WorldFull/Table/Snapshot` 一条都不允许出现。`session()` 不可调用，`registry()` 可用。
- `new_file` 发 `FileCmd::New { kind: Save, map, load_level, start_of_day }`，等 `Workspace` 出现一个 `Loading` 文档 → 若干 `Busy`（`progress` 单调不减）→ 该文档 `Running/Paused` + `WorldFull + Table + Snapshot + SimStatus + Alarms + Objectives`；返回新 `DocId`。`NewFileSpec` 与 main 文档的 `FileOp::New` 字段一一对应。沿途 `Busy` 收进 `Trace`。
- `open_file` 发 `FileCmd::Open { file }`，等同一个 `DocId` 的 `Loading` + `Busy` → `Running` + 世界消息；失败时等 `FileResult { Err }` 与 `Workspace` 移除该文档，harness 直接返回错误而不是猜。
- `close_doc(save)` 发 `FileCmd::Close`；`save = true` 时先等 `FileResult` 处理写入，再等 `Workspace` 中该文档消失；`save = false` 直接等移除。关闭激活文档后 `Workspace.active` 必须等于 main 规则选出的下一个。
- `save`/`save_as` 发 `FileCmd`，等 `FileResult`；成功时断言 `Workspace` 里的 `dirty == false`、`file` 已绑定/更新，`MemStorage` 的 `files` 索引出现/更新条目。`save_as` 成功后标签页标题更新为新名字。
- `list_files` 发 `ListFiles`，等 `FileList` 与 `FileResult`；条目按 `FileId` 升序。`delete_file`/`rename_file` 同理。
- `cmd`/`ops` 发一条带 `doc` 的消息，内部循环 `tick` 直到收到同一 `doc`/`req` 的 `Ack`（上限 16 tick），并收齐同一 step 投递的该文档 `WorldDelta`/`Table`/`Snapshot`；以「收到答案后再连续两个 tick 无新消息」为静止条件。`AckView` 携带该批触发的增量/表/快照，用例直接断言。
- `tick` 的语义与 lib 一致：入站消息在 tick 开始取定，出站消息在 tick 末投递。**测试不得在一个 tick 内看到本 tick 发出的消息**；时间只经 `Headless::set_clock` 注入，不读系统时钟。
- **所有 `Loaded` 文档每 tick 都推进**：`cmd`/`ops`/`tick` 期间，其它文档的 `sim_time` 也会按它们自己的 speed 前进。用例若关心某一个文档，应使用 `run_sim(doc, …)` 并显式对齐其它文档的时钟；`SimStatus`/`Snapshot` 只来自激活文档。`tick_until` 的谓词拿到整个 `Peer`，可以同时检查多个文档。
- `run_sim(doc, secs)` 按该文档的 `SimStatus.speed` 换算墙钟并 tick，同时断言该文档 `sim_time` 的步进是 0.1 s 的整数倍、暂停时不前进；其它文档按各自速度前进，harness 把它们的 `DocStatus` 记进 `Trace`。
- `quit(force)`：`force = false` 时若无脏文档应返回 `Exit`；有脏文档时 main 回 `DirtyDocuments`，harness 断言 `Exit` 未发生；`force = true` 丢弃未保存修改并退出。退出时 `Loading` 文档被取消，已提交的写由 lib 冲刷。
- 错误状态下 harness 直接断言失败，不替用例猜语义（例如对 `Loading` 文档发 `Cmd` 用 `NotLoaded`，对已关闭 `DocId` 发消息用 `UnknownDoc`）。
- 多文档用例可以同时持有多个 `DocId`；`Peer` 按 `DocId` 分开断言，`session(doc)` 取对应世界，`Sim` 也必须绑定到某个 `DocId`。

### `Peer` 假渲染端

`Peer` 不是「随便发消息的客户端」，它是一个**检查型对端**：入站消息由 testkit 用 `ccineud-common` 的编码器生成，出站消息用 `ccineud-common` 的解码器解码，并在解码前后验证协议不变量。

```rust
pub struct Peer {
    docs: BTreeMap<DocId, DocMirror>,     // 打开过的文档；关闭即移除
    active: Option<DocId>,
    registry: Registry,                   // 全局表现子集
    files: Vec<FileEntry>,                // 最近一次 FileList
    settings: Option<Vec<u8>>,            // 最近一次 Settings 的全局 UI blob
    recent: Vec<FileEntry>,               // 最近文件
    out_seq: u32,                         // 发往 main 的 seq
    in_seq: u32,                          // 收到的 main seq（必须连续）
    pending: BTreeMap<DocId, Pending>,    // 每个文档已发未 Ack 的命令批/操作批
    acks: BTreeMap<(DocId, u32), AckRecord>,
    protocol: ProtocolLog,
}

pub struct DocMirror {
    info: DocInfo,                        // Workspace 里的权威元数据
    mirror: Mirror,                       // 该文档的对象、表、快照、告警、统计、日志
    sim: Option<SimStatus>,
    status: Option<DocStatus>,
    load: LoadProgress,                   // Busy 的进度与阶段
}

impl Peer {
    pub fn send(&mut self, msg: RenderMsg);
    pub fn ingest(&mut self, bytes: &[u8]);            // 解码 + 校验 + 按 DocId 更新
    pub fn workspace(&self) -> &[(DocInfo, DocMirror)]; // 按 DocId 升序
    pub fn active(&self) -> Option<&DocMirror>;
    pub fn doc(&self, doc: DocId) -> Option<&DocMirror>;
    pub fn mirror(&self, doc: DocId) -> Option<&Mirror>;
    pub fn object(&self, doc: DocId, id: ObjId) -> Option<&ObjView>;
    pub fn rows(&self, doc: DocId, subject: SubjectRef) -> Option<&[SceneRow]>;
    pub fn value(&self, doc: DocId, subject: SubjectRef, metric: MetricId) -> Option<f32>;
    pub fn files(&self) -> &[FileEntry];
    pub fn assert_no_pending(&self);                    // 每个文档的每个请求都有 Ack
}
```

`Mirror` 的职责与 render 的「文档视图」一致，但断言更严：

- `Workspace` 是唯一的标签页权威：按 `DocId` 增删 `DocMirror`，`active` 必须存在且已加载或正在加载；关闭的文档立即移除，之后任何带该 `DocId` 的消息都是失败。
- `RegistryMeta` 整体替换 `Peer.registry` 并清空所有注册表派生缓存；它只允许在启动与空工作区内容重载时出现，有文档时收到即协议错误。
- 空工作区（`Workspace.docs` 为空）不允许出现 `WorldFull/WorldDelta/Table/Snapshot/Terrain`；`Loading` 文档只允许 `Busy` 与该文档的 `WorldFull/Table/Snapshot/RestoreUi` 在完成 tick 同批到达。`WorldFull` 之前收到该文档的 `WorldDelta/Table/Snapshot` 立即失败。
- 每个文档的 `WorldFull` 整体替换该文档镜像，并重建 `ObjId → ObjView` 索引；`WorldDelta` 只接受该文档 `world_version == 当前 + 1` 的增量，逐条应用 `Add/Update/Remove`。
- 每个文档的 `Table` 按 `table_version` 整体替换并重建 `Subject → 行区间`；`Snapshot` 断言 `doc` 是激活文档、`values.len() == 该文档表行数`、`table_version == 该文档当前表版本`、所有值 finite。
- `SessionState`、`SimStatus`、`DocStatus`、`Alarms`、`Stats`、`Log`、`Objectives`、`RestoreUi`、`Busy` 都按 `doc` 写进对应的 `DocMirror`；`SimStatus` 只来自激活文档，`DocStatus` 覆盖全部已加载文档。
- `FileList`/`FileResult` 按 `req` 对账：除成功的 `Quit` 直接退出外，每个 `FileCmd` 恰好一个 `FileResult`；`Open`/`New` 成功时对应 `DocId` 的 `Workspace` 条目必须已存在；失败时不得留下标签页。
- 收到未知 `DocId`、未知 `ObjKind`/`ElementDefId`/`MetricId` 立即失败（不是跳过），对应 main 文档的「解析失败即拒绝」。
- 记录每个出站消息的 `(tick, doc, kind, seq)`，供 `Trace` 与「先 delta 后 table」「先 table 后 snapshot」断言使用。

镜像不是权威状态：用例可以先断言消息，再用 `debug()` 断言模型。两者不一致就是失败（这条本身是 `INV-PROTO-11`）。

### 虚拟时钟与 tick 预算

`VirtualClock` 是确定性的唯一时间来源：

```rust
pub struct VirtualClock { wall: f64, dt: f64, tick: u64, sim_origin: f64 }
```

- 默认 `dt = 1.0 / 60.0`，每次 `tick` 精确加这个值；`tick_dt` 用于测试大 dt（标签页恢复、卡顿）、零 dt、负 dt（lib 未钳制时的防御路径）。
- harness 通过 lib 的 `Headless::set_clock(time, dt)` 注入 `time`/`dt`，不读系统时钟，也不能用 `std::thread::sleep` 绕过；接口与语义见「对其它 crate 的测试钩子要求」的 lib 小节。
- 时间断言：一次仿真刻恰为 0.1 s；1× 流速约 10 刻/墙钟秒；暂停时 `sim_time` 不变；失败步不计入；高流速下快照仍按墙钟 10 Hz。
- 预算只记录、不门禁：`DebugSummary` 与 `LatencyStats` 暴露每 tick 的消息数、仿真刻数、耗时（release 下用 `Instant` 采样，仅 perf 用例比较），默认测试只断言**确定性**的量——推进刻数等于 `f(dt 序列, speed)`、注入刷新不超过 256 次 / tick、消息编码字节数——不按机器绝对时间判定，也不断言「8 ms / 6 ms」。

### `Sim` 直连路径

`Sim` 绕过消息，直接持有某个文档的 `GameSession`，用于测试协议不可见的性质；调用前必须先通过 `Harness::new_file` 或 `Harness::open_file` 打开一个文档，并保持其它文档的时钟可预期：

```rust
pub struct Sim<'a> { session: &'a mut GameSession, tick: u64 }
impl<'a> Sim<'a> {
    pub fn new(session: &'a mut GameSession) -> Sim<'a>;         // 世界已由 new_file/open_file 建好
    pub fn apply(&mut self, cmds: &[CmdOp]) -> EditReportView;   // 与 step 共用同一命令应用函数
    pub fn advance(&mut self, sim_secs: f64) -> SimSummary;      // 与 tick 内推进共用同一函数
    pub fn assembly(&self) -> AssemblySummary;                   // 见「对其它 crate 的测试钩子要求」的 main 小节
    pub fn rebuild_and_compare(&mut self) -> AssemblyEquivalence; // 整体重装 vs 当前增量
    pub fn world(&self) -> &GameWorld;                           // 产品只读视图，oracle 在此之上
    pub fn force_solver_failure(&mut self);
    pub fn set_solver_config(&mut self, patch: SolverConfigPatch);
}
// 仅运行时可调项；`None` 保持原值。构造期的 step_levels/omega_ref/init 不在 patch 里。
pub struct SolverConfigPatch {
    pub atol: Option<f64>, pub rtol: Option<f64>,
    pub max_iter: Option<u32>, pub max_attempts: Option<u32>,
    pub implicit_euler_window: Option<f64>,
    pub omega_update_interval: Option<f64>,
    pub h_mode: Option<HMode>,
    pub event_capacity: Option<usize>,
}
```

`Sim::world()` 返回产品只读视图（即 `GameSession::world`），oracle 与组识别只经它读模型，不再有 `ModelView` 投影；getter 清单见 [`ccineud-main.md`](ccineud-main.md)「只读世界视图（mod API）」。`apply`/`advance`/`assembly`/`rebuild_and_compare` 与注入方法来自 main 的 `testkit` feature（「对其它 crate 的测试钩子要求」的 main 小节），其中 `apply`/`advance` 必须复用 `step` 的同一条命令应用与推进函数，不能是第二套语义。`Sim` 不做消息编解码，因此**不能**用来验证 `Ack`/`Table`/`Snapshot`/协议版本；那些必须走 `Harness`。`set_solver_config` 经 `World::set_config` 改的是当前会话 `world.sim.core` 的运行时可调项，只影响当前会话；配置不再存在于 `GameSession` 的字段里。

## Harness 组件详设

### `Fixture`：注册表与内容夹具

```rust
pub struct Fixture {
    pub name: &'static str,
    pub registry: Registry,        // 不可变；Harness::new 时包成 FixedContent 交给 GameEnv
    pub meta: RegistryMeta,        // render 表现子集，供 Peer 解码用
}
pub struct FixtureView {          // Harness 保留的部分
    pub name: &'static str,
    pub meta: RegistryMeta,
}
```

| 夹具 | 内容 | 用途 |
|:--|:--|:--|
| `baseline()` | `ccineud-common::content::build()` 的完整首版内容 | 绝大多数用例；与真实内容一致 |
| `minimal()` | 1 个元件定义（含单线图符号、地图模型与端子锚点）、1 个结构元件定义（2 挂点）、1 个线路定义、1 个地图物、1 地块类型、1 个 `Uniform` 地图规格、1 个场景预设、1 度量、1 规则、1 单位、1 标签 | 手算期望值与小型黄金网表；避免完整内容变化导致断言脆弱 |
| `extended()` | `baseline` + 避雷器元件定义 + 新塔型（64 挂点）+ 新地块类型 + 新地图物 + 新符号 + 新地图模型/端子锚点 + 新度量/规则 + 新场景预设 | 内容边界验收：只改内容，main/render 零改动 |
| `stress()` | `baseline` + 高维元件定义（64 相、128 固定端口、64 挂点、16 内部网络） | 无容量上限、线性展开、计划缓存 |
| `invalid(rule)` | 对 11 条启动校验各造一份违规注册表（`rule: RuleId`，1..=11；「规范编码稳定」不是校验项，见 main 文档） | `IT-REG` 负例；每份只违反一条，便于定位 |
| `alternate_thresholds()` | `baseline` + 改过的电压/频率/负载阈值表 | 告警规则数据驱动 |

- `Fixture` 只负责构造数据并记录哈希，**不调用 `Registry::validate`**；语义校验由 `Game` 在启动时统一执行（`ContentSource::load` 之后）。`minimal`/`invalid` 用 `ccineud-common` 的**构造器 API**直接搭数据，不经过 `content::build()`，所以它们和产品内容走同一条 `Game` 启动校验路径；`IT-REG-002` 测的是真正的启动校验。
- 夹具按值传给 `Harness`：`Harness::new` 把 `fixture.registry` 包成 `FixedContent`（`ContentSource`）放进 `GameEnv`，只保留 `FixtureView`。一个 `Fixture` 只建立一个 `Harness`；需要两个实例的用例分别构造两份夹具（或从同一份内容重新构造），不得共享同一份 `Registry`（禁用 `Rc`/`Arc`）。
- `baseline` 的构造如果测下来太慢，允许缓存**构造模板**并据此重建注册表，但缓存项本身不可变，且不跨测试共享可变引用。
- 每个夹具记录 `content` 哈希与 `schema`，`IT-REG-001` 断言同一份内容两次构造哈希相同、`ElementDefId` 顺序相同。

### `Scenario`：世界构造 DSL

`Scenario` 把「用户动作序列」写成可读的 Rust 构建器，所有方法都返回 `ObjId`，内部只发某个文档的协议命令：

```rust
let mut s = Scenario::new(&mut h, doc);
let bus = s.element("element.bus", preset("220kV"), dims(&[3]), map(tiles(10, 10, 8, 8)), params(...));
let brk = s.element("element.breaker", preset("220kV"), dims(&[3]), map(tiles(20, 10, 2, 2)), params(...));
let tw = s.tower("element.tower.double", params(...), map(tiles(60, 10, 2, 2)));
s.line(bus, 0, brk, 0, "line.overhead", "LGJ-240", route(&[tower(&tw, 0)]));
s.tap(bus, 0);                                   // 母线第 0 个导体上开抽头
s.state(brk, "closed", true);
s.group(&[bus, brk], Some(1));                   // SetGroup
s.tick_until_ack();
```

约定：

- 每个构造方法展开成**一条** `CmdOp`：`element`/`tower` 是 `Place`（杆塔是无单线图位置的结构元件），`line` 是 `DrawLine`，`tap` 是 `AddTap`，`state` 是 `SetState`，`group` 是 `SetGroup`；并立即断言 `Ack` 成功；失败时打印命令原文与错误码，便于定位。
- `line(a, a_port, b, b_port, …)` 按「元件 + 端口序号」定位引脚（经只读视图的 `Element.ports` 与 `Pin.owner` 取到 `ObjId`），再发一条两端引脚分属不同元件的 `DrawLine`；需要直接给引脚编号时用 `line_by_pins(...)`。
- 需要测「一条命令失败」时不用 `Scenario`，直接调 `Harness::cmd` 拿 `AckView`。
- 标准世界夹具（也是验收场景的积木；`h` 是已经 `boot` 到空工作区的 `&mut Harness`，`doc` 是某个已打开文档）：
  - `empty(h, map)`：`new_file` 一个只有地形的空文档；
  - `island(h)`：1 台发电机 + 母线 + 断路器 + 居民楼负荷 + 接地网，全部元件靠 `Line` 相连，单连通片可解；
  - `two_bus_line(h)`：两组「母线 + 断路器」，一条 220 kV 架空线跨接；长度低于阈值时按 `Resistive` 装配；
  - `three_phase_feeder(h)`：发电站元件组 → 升压变 → 10 kV 三回馈线（每条 3 相线路组）→ 3 个台区的配变与居民楼；
  - `double_circuit_tower(h)`：一座塔、6 个挂点、两组三相挂同一塔（两端元件不同）；
  - `scale(h, elements, loads)`：目标规模世界（默认 3000 元件 / 2000 负荷，没有站址容器）；
  - `save_corpus(h)`：一组状态（空、建好、运行中、暂停、求解失败、撤销栈非空、含塔/线路组/分组框/地图改动），每个状态都经「已加载文档 `SaveAs` → `Close` → `Open`」得到字节，供文件往返遍历；另有一份「损坏/不合法文件」语料（含 `CoreInvalid` 时保存失败的期望），供打开失败遍历。

### `MemStorage` 与文件字节访问

`Headless` 自带内存 `Storage`；文件是 `files` 索引 + `file.<id>` 两个键。harness 需要六件事，全部通过 lib 的 headless 扩展取得（「对其它 crate 的测试钩子要求」的 lib 小节）：

1. `storage().get(key) -> Option<&[u8]>` / `storage().entries()`：读出 `to_bytes` 的原始字节与索引，按字节序枚举键，用于字节级比较与损坏注入；
2. `storage_mut().inject(key, bytes)`：塞入任意字节（损坏档、空值、坏索引），在 `Open` 之前调用；
3. `fail_next_storage(err) / fail_storage(fault, err)`：让下一个或按 `kind`/键前缀匹配的读写以 `Quota`/`Unavailable`/`Io` 完成；
4. `set_clock(time, dt)`：虚拟时钟；harness 的 `tick`/`tick_dt` 每次推进前调用它；
5. `storage_trace()` / `take_storage_trace()`：观察提交、完成、交付与退出丢弃的顺序，断言 FIFO 与「完成不早于下一 tick」；
6. `seed_file(name, kind, bytes)`（harness 辅助）：直接写 `file.<id>` 与 `files` 索引，返回 `FileId`，用于构造「已存在的文件」语料；`read_file(file)` 读回字节。

文件请求的固定节奏（与真实后端一致）：

```
save():        [Loaded] 发 DocUi → 发 FileCmd::Save → tick()（提交，无结果）
               → tick()（收到 Write 完成 + FileResult）→ Workspace 的 dirty 清除
save_as():     [Loaded] 发 DocUi → FileCmd::SaveAs { name } → tick() → tick()
               （FileResult + Workspace 标题/file 更新 + files 索引更新）
open():        [空工作区或任意工作区] seed_file / 已有文件 → 发 FileCmd::Open
               → tick()（Workspace 出现 Loading 标签）→ 每 tick 一条 Busy 直到四阶段走完
               → WorldFull/Table/Snapshot + RestoreUi 与 SessionState::Running 同批
close(save):   [Loaded] FileCmd::Close { save } → tick()（提交写入）
               → tick()（FileResult + Workspace 移除该文档 + 激活项顺延）
close(discard):[Loaded] FileCmd::Close { save: false } → tick() → tick()
quit():        [任意工作区] FileCmd::Quit → tick() → 返回 Exit；
               有脏文档时先收到 FileResult(DirtyDocuments)，渲染侧应先保存或 force
```

`Harness::save`/`open_file`/`close_doc`/`quit` 把这些 tick 封装起来，同时断言「完成事件不早于提交的下一 tick」「每个请求恰好一个 FileResult」「完成顺序等于提交顺序」「Workspace 与 FileResult 一致」。关闭最后一个文档后 `Workspace.docs` 必须为空，且之后不允许再出现世界消息。

文件字节用例的固定步骤：

- 往返：`save_as` → 记录 `file.<id>` 字节 → `close` → `open_file` → 再 `save_as` 到新文件 → 两次字节相同；
- 损坏：直接 `inject("file.<id>", 坏字节)`，`Open` 必须失败并且不留下标签页；
- 索引损坏：`inject("files", 坏索引)`，启动后以空索引运行，已有 `file.*` 作为孤儿不显示，不 panic；
- 索引指向缺失：索引里有条目但没有 `file.<id>`，`Open` 返回 `FileNotFound`，清掉标签页与索引条目（或提示修复）。

### `Trace`：轨迹、归一化与 golden

```rust
pub struct Trace { events: Vec<Ev>, digest: u64 }
pub enum Ev {
    Msg { tick: u64, doc: Option<DocId>, dir: Dir, kind: MsgKind, seq: u32 },
    File { tick: u64, req: u32, op: FileOp, ok: bool },
    Workspace { tick: u64, docs: Vec<(DocId, DocState, bool)>, active: Option<DocId> },
    Ack { tick: u64, doc: DocId, req: u32, ok: bool, cmd_index: u32 },
    Delta { tick: u64, doc: DocId, version: u64, ops: Vec<OpSummary> },
    Table { tick: u64, doc: DocId, version: u64, rows: u32 },
    Snapshot { tick: u64, doc: DocId, table: u64, len: u32, digest: u64 },
    DocStatus { tick: u64, doc: DocId, sim_time: f64, solver: u8, alarms: u16 },
    Debug { tick: u64, summary: DebugSummary },
    Alarm { tick: u64, doc: DocId, add: u16, update: u16, del: u16 },
}
```

- 归一化：`DocId`、`FileId` 与 `ObjId` 都按**首次出现顺序**映射成 `#1,#2,…`；`Table`/`Snapshot` 的数值按 `f32::to_bits` 参与摘要；容器遍历一律升序，不依赖哈希。
- `Trace::digest()` 用 FNV-1a 累计；`Trace::dump()` 输出逐行文本，供 golden 文件与失败 diff。
- golden 文件放在 `ccineud-testkit/tests/golden/<case>.txt`，默认比较；`UPDATE_GOLDEN=1` 时重写，且更新必须在 review 中单独可见。
- golden 只用于**小世界**（`minimal` + 1–2 个元件）与协议形状；大世界用摘要与不变量，不存逐帧 golden，避免测试脆弱。

### `Rng` 与随机编辑序列测试

不引入 `proptest`/`rand`，自写 splitmix64：

```rust
pub struct Rng(u64);
impl Rng {
    pub fn next_u64(&mut self) -> u64;
    pub fn below(&mut self, n: u32) -> u32;
    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T;
}
```

随机序列测试（`IT-RAND`）的流程：

1. 从 `Scenario` 建一个通过 `INV-*` 的初始世界；
2. 生成 `N` 个「合法形状」的操作：从当前镜像里任选仍存在的对象，按角色挑可用 `CmdOp`，参数在 schema 范围内随机取值，偶尔故意越界；
3. 每步之后跑 oracle；每 8 步跑一次 `Sim::rebuild_and_compare`（装配等价）；
4. 记录这些操作，失败时用「前缀减半 + 单步最小化」收缩到最小复现序列并打印成 `Scenario` 代码；
5. 同一 seed 在两条独立 `Harness` 上重放，轨迹摘要相同。

随机测试默认跑固定 seed 集（例如 `0..64`，每个 200 步），CI 全跑；另有一个 `#[ignore]` 的长跑（`0..4096`，每 1000 步），nightly 执行。**不使用系统随机**，种子写进用例名与失败信息。

## 断言与不变量 oracle

`Oracle` 在**每个 tick 之后**、每次命令批之后、每次打开文件之后运行；开销大的检查（整体重装对照、全量绑定校验）只在用例显式调用时跑。

### 模型不变量（`INV-MODEL-*`）

| 编号 | 断言 |
|:--|:--|
| `INV-MODEL-01` | 每个占用槽位的 `ObjId` 唯一；一个 `ObjId` 只对应一个逻辑对象 |
| `INV-MODEL-02` | `Game.ids` 大于本实例发出过的任何 `ObjId`，跨会话单调；会话内 `WorldModel.next_obj` 与它一致；删除/撤销不使其回退 |
| `INV-MODEL-03` | `objects` 反查表与竞技场双向一致：`ObjId → ObjSlot → 槽位.obj` 闭合；`ObjSlot` 只有 `Element/Line/Prop/Pin/Bundle` 五类 |
| `INV-MODEL-04` | 引用全部有效：`Element.ports`/`taps` 是引脚且 `Pin.owner` 指回本元件、`Pin.at` 与端口/抽头下标一致；`Line.a`/`b` 是存在的引脚且属于**不同**元件；`Line.route` 里的 `Tower` 是结构元件、`route_port` 在它的 `route_ports` 界内且同一条线路里同一座塔至多一次；`Bundle.members` 的句柄类型与成员标记一致 |
| `INV-MODEL-05` | `Pin.owner` 指向存在的元件；`Pin.map` 只有固定端口有值（抽头为 `None`）；每个固定端口恰有一个引脚；`Element.group`/`bundle` 只在存在时为 `Some`；地图物没有端口与引脚 |
| `INV-MODEL-06` | 角色结构：电气元件有端口、`dims` 与 `Placement.diagram`；结构元件没有端口/抽头/电气原语、`Placement.diagram = None`、`route_ports` 非空；`Line` 两端是不同元件的引脚；`Prop` 无端口、无单线图位置；模型里没有站址/子框/导线这类容器对象或连接对象 |
| `INV-MODEL-07` | `model.version` 单调；一批有模型改动或状态槽写入时恰好 +1；状态写入同时使 `Binding.world_version` 同步；暂停/流速不改版本；状态空操作不改版本 |
| `INV-MODEL-08` | 抽头只挂在 `ElementDef.taps` 声明的网络槽上（`Internal` 或 `WorldGround`）；挂点只出现在结构元件上；`grounding` 元件定义可有多个实例（并联接地），每个实例的计划恰有一个 `WorldGround` 与一个 `Earth` 槽 |
| `INV-MODEL-09` | 地图 `ChunkEdit` 的地块类型存在、块内下标在 `0..TILES_PER_CHUNK` 内；越界或未知地块类型被拒绝；地块覆盖不产生世界对象、对象数不变 |
| `INV-MODEL-10` | 删除对象后，模型里不再有指向它的句柄（墓碑除外）；撤销只经墓碑恢复 |
| `INV-MODEL-11` | 每个对象（元件、线路、引脚、地图物、显示分组）的 `ObjId` 在删除后到撤销前解析失败，撤销后仍是同一编号 |
| `INV-MODEL-12` | 每个元件都有且只有一个地图位置（`Placement.map` 必填），有电气端口的元件还有一个单线图位置；元件之间没有自动排版，位置只由命令决定；`group_id` 只是元件上的整数，不是对象 |
| `INV-MODEL-13` | 每个固定端口的 `Pin.map`（x/y 由锚点 + 元件矩形 + 旋转解析，z 就是锚点的离地高度、不含地形高程）随 `MoveMap`/旋转/`SetParams` 更新；`MoveDiagram` 只重算 `Pin.frame`、不改 `Pin.map`；抽头的 `Pin.map = None`；线路端点的地图几何取该端引脚的 `Pin.map`，抽头端取所属元件占地中心 |

### 装配与绑定不变量（`INV-ASM-*`）

| 编号 | 断言 |
|:--|:--|
| `INV-ASM-01` | 绑定表覆盖每个元件与每个线路组各一条 `UnitBinding`（允许空）；不重复；`UnitKey` 只有 `Element`/`LineGroup` 两种 |
| `INV-ASM-02` | 每个 `NodeKey`/`PartKey` 的句柄在界内且槽位占用、类型正确 |
| `INV-ASM-03` | 所有权唯一：每个元件拥有自己的全部 `ElementDefNet` 节点与计划部件；线路组只拥有部件、`nodes` 恒为空；`earth`/`ground` 两个全局节点不归任何单位 |
| `INV-ASM-04` | `Mutual` 组恰有 3 个 `PartKey`（`Series`、`CapFrom`、`CapTo`），`Resistive` 组的部件数等于成员数（`Resistor(0..n-1)`）；组键 = 组内最小 `LineId`；成员按 `LineId` 升序 |
| `INV-ASM-05` | 每个部件的每个非悬空端子都指向存在的节点；计划里标记为悬空的端子为 `None`（不做隐式连接）；端子顺序与 `LinePart`/元件定义原语声明一致 |
| `INV-ASM-06` | 地节点与接地网节点各唯一，地节点是偏好参考点；每个 `Internal` 网络槽恰有一个 `ElementDefNet` 节点（含无引脚的内部网络）；`WorldGround`/`Earth` 槽分别映射到 `Binding.ground`/`Binding.earth`；空抽头不建节点 |
| `INV-ASM-07` | 装配顺序确定：两个全局节点 → 元件按 `ElementId` 升序（网络槽 → 原语顺序）→ 线路组按组键升序；同一模型两次整体装配逐字节相同 |
| `INV-ASM-08` | 增量维护结果与 `assemble(&WorldModel, &Registry)` 整体重装逐项一致（`Sim::rebuild_and_compare`） |
| `INV-ASM-09` | 不生成 `Dynamic`、不生成 `R = 0` 支路（开关用小/大电阻，短线路电阻有 1e-6 Ω 下限）；生成的原语只属于 core 内置变体 |
| `INV-ASM-10` | `Mutual` 组矩阵对称正定；`n` 端口网络端子数 = `2n`，电容网络 `n+1` 且参考端接同一个地节点；`Resistive` 组每个成员一只 `Resistor` 且 `R ≥ 1e-6 Ω` |
| `INV-ASM-11` | 结构元件不产生 core 节点、元件或引脚；挂点不产生装配对象；移动/旋转/改参/删除结构元件只重算线路几何与线路组的 $\ell$、模式与矩阵 |
| `INV-ASM-12` | `compact` 后全部句柄经 `Remap` 重写（含 `earth`/`ground`）、绑定校验通过、状态逐位保留 |

### 生命周期与组合根不变量（`INV-LIFE-*`）

| 编号 | 断言 |
|:--|:--|
| `INV-LIFE-01` | `Boot` 没有文档与世界；`Workspace` 有 0..n 个文档，每个 `Loaded` 文档恰有一个 `GameSession`，`Loading` 文档的构造产物只在 `LoadingJob` 里；`Fatal` 两者都没有 |
| `INV-LIFE-02` | 每个文档的 `SessionState` 与 `DocState`/`RunState` 一致；激活项必须是存在的文档；`Loading` 文档不出现该文档的 `WorldFull/Table/Snapshot`（完成 tick 除外）；已关闭 `DocId` 之后不再出现任何带它的消息 |
| `INV-LIFE-03` | `RegistryMeta` 只在启动与空工作区 `ReloadContent` 后发；有文档打开时不发；所有已打开文档的 `content` 哈希相同；一个 `GameSession` 内 `registry` 与 `world.sim.core` 的配置不变（testkit 注入除外） |
| `INV-LIFE-04` | `New`/`Open` 只改一个文档并自动激活；`Activate` 对存在的文档合法（含 `Loading`）；`Close` 对任意存在的文档合法；`Quit` 任意时刻可受理（脏文档需 `force` 或先保存）；`Loading` 文档的消息结果严格等于 main 的「消息在各状态下的唯一结果」表（`Close`/`Activate`/`DocUi`/`Quit` 受理，`Save`/`SaveAs` → `InvalidTransition`，`Cmd`/`Ops` → `NotLoaded`，查询类消息静默丢弃）；非法迁移拒绝且状态不变 |
| `INV-LIFE-05` | `Quit` 在任一文档有未保存修改时返回 `DirtyDocuments`（除非 `force`）；`force` 丢弃未保存修改、取消 `Loading` 文档；已提交的写由 lib 冲刷 |
| `INV-LIFE-06` | `GameConfig` 只影响下一次 `New`；每个文档的 `core::Config` 随自己的 `StateBlob` 保存、只经显式注入改运行时可调项 |
| `INV-LIFE-07` | `DocId`/`FileId`/`ObjId` 在实例内单调且不复用；打开文件与新建文件都从当前高水位续号；关闭文档不回退任何编号 |
| `INV-LIFE-08` | 只有空工作区接受 `ReloadContent`；重载成功整体替换注册表并重发 `RegistryMeta`，失败进入 `Fatal`；有文档时返回 `DocumentsOpen` |
| `INV-LIFE-09` | 每个 `Loading` 文档每 tick 只推进一份构造工作并发自己的 `Busy`；`progress` 单调不减、阶段只前进；成功才建立 `GameSession` 并发世界消息；失败只关该文档，注册表与其它文档不变 |
| `INV-LIFE-10` | 所有 `Loaded` 文档每 tick 各自推进；`Snapshot` 只来自激活文档；激活切换时立即补发 `Snapshot`；`DocStatus` 覆盖全部已加载文档；文档遍历按 `DocId` 升序 |

### 文档与标签页不变量（`INV-DOC-*`）

| 编号 | 断言 |
|:--|:--|
| `INV-DOC-01` | `Workspace.docs` 按 `DocId` 升序、无重复；`active` 为 `None` 或其中一个 `DocId`；渲染的标签集合与它一一对应（顺序可不同） |
| `INV-DOC-02` | `New`/`Open` 受理后新文档立刻出现在 `Workspace` 并成为 `active`；失败时标签页被移除且不留下 `GameSession` |
| `INV-DOC-03` | 关闭激活文档后，新激活项是「`DocId` 更大的最小者 → 更小的最大者 → `None`」；关闭非激活文档不改变 `active` |
| `INV-DOC-04` | 后台文档的仿真继续推进，但其 `Snapshot` 不发送；切回时 `Snapshot`/`SimStatus`/`Stats` 立即补发；后台文档的 `DocStatus` 每秒更新 |
| `INV-DOC-05` | 每个文档的编辑、撤销、待确认、选择、相机、`DocUi` 互不串；一个文档的失败不改变另一个文档的 `DocState` |
| `INV-DOC-06` | `Loading` 文档没有 `GameSession`、不接受 `Cmd`/`Ops`/`Save`；`Loaded` 文档的 `SessionState` 按 `CoreInvalid > Failed > Paused > Running` 投影 |
| `INV-DOC-07` | `dirty` 只由成功的编辑/运行操作/撤销/重做/地图覆盖置位；保存成功只清除提交时的那个 epoch；被动推进、相机与选择不置脏 |
| `INV-DOC-08` | 标签顺序是渲染本地状态，不进入 `Workspace`、不改变 `DocId`/激活/世界；`Workspace` 重发不重置已有标签的镜像、相机与选择 |

### 文件与文件索引不变量（`INV-FILE-*`）

| 编号 | 断言 |
|:--|:--|
| `INV-FILE-01` | `FileIndex` 每个 `FileId` 恰一个条目、按 id 升序、名字唯一；`next` 大于所有已发 `FileId`；文件内容只由 `file.<id>` 引用 |
| `INV-FILE-02` | 文件名 1–64 字符、非空、无控制字符与路径分隔符；重名 `FileNameTaken`、非法名 `FileNameInvalid`；索引的 `kind` 与文件 magic 一致，否则 `SaveKindMismatch` |
| `INV-FILE-03` | 写入先 `file.<id>` 后 `files`；删除先 `files` 后数据；崩溃注入后不会出现「索引指向半份文件」，最多孤儿字节或可清理的缺失条目 |
| `INV-FILE-04` | `Save` 只写文档已绑定的文件；未命名文档返回 `UntitledDocument`；`SaveAs` 分配新 `FileId`、更新索引与绑定；失败不改变原绑定与脏标记 |
| `INV-FILE-05` | 同一文档同时只有一个进行中的写入，重复请求返回 `DocBusy`；写完成事件按提交顺序交付；不早于提交的下一 tick |
| `INV-FILE-06` | 除成功的 `Quit` 直接退出外，每个 `FileCmd` 恰好一个 `FileResult`；`Open`/`New` 成功时 `Workspace` 出现对应文档，失败时不留下文档；`ListFiles` 结果按 `FileId` 升序且只含索引条目 |
| `INV-FILE-07` | 自动保存只对已绑定文件、有未保存修改、`state != CoreInvalid`、无进行中写入的文档触发；每个 tick 最多一份；失败只记日志，不改变绑定与脏标记 |
| `INV-FILE-08` | 未命名文档不自动保存；关闭/退出时由渲染确认；`Quit` 不隐式保存 |
| `INV-FILE-09` | 最近文件只保存存在的 `FileId`，去重、先进先出、最多 16 个；删除文件后清理索引与最近文件 |
| `INV-FILE-10` | `FileKind::Map` 可列出但 `Open` 返回 `EditorUnavailable`；未知 magic 返回 `UnsupportedFileKind`；首版不创建地图文档 |

### 文档仿真不变量（`INV-SIM-*`）

| 编号 | 断言 |
|:--|:--|
| `INV-SIM-01` | 每个文档的仿真刻恒 0.1 s；该文档 `sim_time` 是 0.1 的整数倍（浮点按容差）；不同文档的 `sim_time` 互相独立 |
| `INV-SIM-02` | 暂停只停该文档：暂停时该文档 `sim_time` 不变；暂停期间的编辑、开关、参数、保存全部生效；其它文档照常推进 |
| `INV-SIM-03` | 某文档求解失败时该文档时间停住、`solver = Failed`、不静默推进；编辑成功后自动重试一次并可能恢复；其它文档不受影响 |
| `INV-SIM-04` | `finish_edits` 被拒时该文档 `solver = CoreInvalid`；本 tick 该文档推进 0 刻；`to_bytes` 返回 `EditsPending`；修复后恢复 |
| `INV-SIM-05` | 推进刻数只由规范化后的 `dt` 序列与 `speed` 决定（`dt` 为负或 `NaN` 按 0，超过 `MAX_TICK_DT` 按 `MAX_TICK_DT` 计），不因耗时截断、不留欠账：Σ 刻数 = `f(Σdt)`；注入刷新每 tick 至多 256 次，且按 `(sim_time, Id<Element>, prim, sub)` 升序确定性轮转；耗时与多文档总开销只记录，不进断言 |
| `INV-SIM-06` | 只有激活文档按墙钟 10 Hz 出快照，与流速无关；结构提交成功后立即补一发；激活切换时立即补发 |
| `INV-SIM-07` | 激活文档统计每 1 s 墙钟一发；历史每 10 刻（1 s 仿真）一个样本；`DocStatus` 每秒覆盖全部已加载文档 |
| `INV-SIM-08` | 状态变化只产生数值级失效；开关任意分合都不产生结构错误；数值突变后请求 0.5 s 隐式欧拉窗口 |
| `INV-SIM-09` | 负荷注入写 `Complex(Const(re), Const(im))`，符号正确；`abs(U) < 0.05 U_N` 时冻结并告警 |
| `INV-SIM-10` | 编辑先于推进：同一 tick 内先提交编辑再推进；`finish_edits` 是唯一提交点；每个文档的编辑只作用于自己的世界 |

### 显示与告警不变量（`INV-SCENE-*`）

| 编号 | 断言 |
|:--|:--|
| `INV-SCENE-01` | 行集合 = 元件定义的度量 × 实例 + 端口通用度量 + 系统汇总；行顺序确定（主体编号、度量编号升序） |
| `INV-SCENE-02` | 快照长度 = 表行数；`table_version` 配对；值全 finite，无意义写 0 |
| `INV-SCENE-03` | 结构变化且 `finish_edits` 成功后表版本 +1；失败时保留旧表，失效行取 0，模型增量照发 |
| `INV-SCENE-04` | 表中主体可用 `ObjId` 解析；撤销恢复的同一对象行继续有效；打开文件后按新编号重建 |
| `INV-SCENE-05` | 告警 id = `hash(code, 主体集合)`，条件持续时不抖动；消失即删；级别取主体最高级；规则程序只读 `Arg`/`Stat`/`Limit` 并返回 bool |
| `INV-SCENE-06` | 阈值来自注册表：0.4 kV +7%/−10%、10 kV ±7%、35/110/220/500 kV ±10%；频率 49.8–50.2 Hz；负载率 80/100% |
| `INV-SCENE-07` | 未取电按元件定义（`GroupBy::ElementDef`）+ `load`/`dwelling` 标签聚合，不逐栋发告警；聚合计数与逐对象求和一致 |
| `INV-SCENE-08` | `Snapshot` 里交流量是 RMS（峰值 /√2），功率 `½Re(UI*)`；线路电流在 `Mutual` 组取所属组串联网络的端口 $k$、在 `Resistive` 组取该成员电阻的支路电流，方向按规范方向 |

### 协议与文档不变量（`INV-PROTO-*`）

| 编号 | 断言 |
|:--|:--|
| `INV-PROTO-01` | 每方向 `seq` 从 1 单调 +1；跳变触发 `RequestResync`（按文档） |
| `INV-PROTO-02` | 每个文档 `WorldDelta.version == 该文档当前 + 1`；`WorldFull` 可任意重置该文档；过期增量被拒；一个文档的跳号不污染其它文档 |
| `INV-PROTO-03` | 同一文档 `Table` 先于依赖它的 `Snapshot`；模型增量可先于新表，此时旧表继续服务 |
| `INV-PROTO-04` | 每个 `Cmd`/`Ops` 批恰好一个带同 `doc`/`req` 的 `Ack`；失败带 `cmd_index` 与稳定错误码；`Ack` 中的新建对象与增量一致；除成功的 `Quit` 直接退出外，每个 `FileCmd` 恰好一个 `FileResult` |
| `INV-PROTO-05` | 消息编解码往返逐字节一致；非法帧不 panic、不部分应用；未知 `DocId`/`ObjKind`/`ElementDefId`/`MetricId` 整体拒绝 |
| `INV-PROTO-06` | 全局 `Boot → Workspace → Fatal` 与每个文档的 `Loading → Running/Paused → Failed/CoreInvalid → 关闭` 合法迁移；非法迁移拒绝且状态不变；`Fatal` 后不再响应命令 |
| `INV-PROTO-07` | `Welcome` 只在连接后一次；`RegistryMeta` 只在启动与空工作区内容重载时发；`Fatal` 后不再发命令 |
| `INV-PROTO-08` | `ObjId` 在消息里全进程永不复用；同号必指同一逻辑对象；打开文件后按固定顺序重新发号，旧编号只可能在该文档里失效 |
| `INV-PROTO-09` | `RegistryMeta` 只含表现子集；render 侧类型可独立解码，不依赖 `content` feature |
| `INV-PROTO-10` | 消息编码字节数在预算内（`WorldFull` 随规模线性、`Delta` 数百 B–数 KB、`Snapshot` 行数 × 4 B、`Workspace` 随文档数线性）；只断言编码字节数，不断言耗时 |
| `INV-PROTO-11` | 每个已加载文档的镜像与 `DebugSummary`/`GameWorld` 只读视图逐项一致：对象集合、版本、`next_obj`、表行集合；`Loading` 文档没有镜像；空工作区没有镜像 |
| `INV-PROTO-12` | 入站积压：每 tick 把 `MainCtx.messages` 全量拷入 `link.inbox`；`FileCmd`/`Cmd`/`Ops` 批不跨 tick 拆分；除幂等的 `TerrainRequest` 外不丢消息、不改相对顺序；`Ack`/`FileResult` 与被处理批次同 tick |
| `INV-PROTO-13` | `Workspace` 与 `FileResult` 一致：`Open` 成功必有文档、失败必无；`Close` 成功必移除；`SaveAs` 成功必更新绑定与标题；`Quit` 被拒时不退出且文档不变 |
| `INV-PROTO-14` | 文档级消息只影响 `doc` 指定的文档；激活文档的 `Snapshot` 是其表行数的值；后台文档只更新 `DocStatus`/增量，不收到快照 |

### 文件与存储不变量（`INV-SAVE-*`）

| 编号 | 断言 |
|:--|:--|
| `INV-SAVE-01` | `GameSession::to_bytes → 打开解码 → to_bytes` 字节相同（同一状态、同一注册表、无编辑无推进） |
| `INV-SAVE-02` | 往返后模型、core 世界（含配置）、绑定表、运行状态与 UI blob 逐位一致；运行期字段重置 |
| `INV-SAVE-03` | 头部 magic/version/proto/schema/content/digest 任一不符整体拒绝；只关该标签页，工作区、其它文档与注册表不动 |
| `INV-SAVE-04` | 绑定表校验：句柄、单位覆盖、组键/成员数/模式/部件、`world_version` 任一不符整档失败 |
| `INV-SAVE-05` | 打开后从 `Game.ids` 起重新发号；旧编号在该文档中 `UnknownObject`；新对象编号继续增长；撤销栈清空；跨文档/跨打开不复用 |
| `INV-SAVE-06` | 每次写入/读取恰好一个完成事件；FIFO；退出时已提交的写不丢、未完成的读/文件列表丢弃 |
| `INV-SAVE-07` | `files` 索引写入进程内原子：只读到旧索引或新索引；`file.<id>` 与索引的先后顺序满足 `INV-FILE-03` |
| `INV-SAVE-08` | 自动保存只在已绑定文件、`Loaded`、无待提交编辑、非 `CoreInvalid` 时触发；失败只记日志 |
| `INV-SAVE-09` | 关闭/退出不隐式保存；`Close { save: true }` 先写后关，失败保留文档；`Quit` 不写任何文件 |
| `INV-SAVE-10` | 多个文档各自保存/打开互不影响；同一文件被打开多次时后写覆盖先写，读取各自得到完整旧/新字节；文件字节相同不依赖 `DocId`/`ObjId` |

## 确定性与重放测试

### 三条确定性通道

1. **同实例重复**：同一 `Harness` 上把同一脚本跑两遍（中间关闭全部文档、回到空工作区，再重新新建/打开），轨迹摘要相同。
2. **跨实例**：两个独立 `Harness`（`new_with_id_base(.., 0)` 与 `new_with_id_base(.., 10000)`，各自一份 `Fixture`）按同一打开顺序跑同一脚本，归一化轨迹相同、最终文件字节相同（`DocId`/`FileId`/`ObjId` 不进文件）。
3. **文件续跑**：A 工作区跑脚本一半 → 保存 → 关闭 → 重新打开 → 继续；B 工作区原地继续。两者的后续快照序列逐位相同（`sim_time` 对齐、编号归一化）。
4. **多文档调度**：同时打开多个文档时，所有已加载文档每 tick 各自推进；同一打开顺序与同一 `dt` 序列下，每个文档的 `sim_time`、快照序列与单独打开时相同（切不切换标签页不影响轨迹）。

### 确定性用例

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-DET-001` | `minimal` 夹具建两个元件一条线路，执行 100 条混合命令后关闭全部文档 + 重新新建/打开重跑 | 两次 `Trace::digest()` 相同 |
| `IT-DET-002` | 同一脚本（含新建、打开、编辑、切换标签、保存）在两个 `Harness`（编号基数 0/10000，各自一份夹具）上运行 | 归一化轨迹相同；同名文件的字节相同 |
| `IT-DET-003` | 运行中保存 → 关闭 → 重新打开续跑 300 tick，对比另一实例原地续跑 | 该文档 `Snapshot` 摘要逐位相同 |
| `IT-DET-004` | 同一模型连续两次整体装配 | 网表逐字节相同 |
| `IT-DET-005` | 同一模型「整体装配」与「逐元件/逐线路组增量维护」 | 按 `NodeKey`/`PartKey` 归属与端子连接逐项相同（不比较槽位下标） |
| `IT-DET-006` | 随机编辑序列固定 64 个 seed，每 seed 200 步 | 每步 oracle 通过；最终模型/表/文件一致 |
| `IT-DET-007` | 计划展开：同一 `(ElementDefId, dims)` 编译两次、不同实例各一次 | 程序与部件编号逐项相同 |
| `IT-DET-008` | 地图生成：同一 `(MapSpec, seed, chunk)` 在 main 与 render 侧 `mapgen` 各求一次 | `ChunkTerrain` 逐位相同；起始场景放置（含 `SceneOp` 连线）逐项相同 |
| `IT-DET-009` | 线路几何：main 与 render 侧 `line_geometry` 各求一次 | 端点、折线、长度、骨架逐项相同 |
| `IT-DET-010` | 高流速 600× 下连续 10 s 墙钟（单文档） | 快照仍 10 Hz；`sim_time` 与 `achieved_speed` 一致；无 NaN |
| `IT-DET-011` | 录制「空工作区 → 新建/打开 → 编辑/切换标签 → 保存/关闭 → 退出」的消息与命令/操作流，在全新实例上重放 | 每步 `Ack`/`FileResult`、`Workspace`/世界消息序列与轨迹摘要相同；最终文件字节相同 |
| `IT-DET-012` | 同时打开 3 个文档（不同场景预设），同一脚本推进 600 tick；分别在「一直激活 A」与「每 10 tick 轮换激活」两种模式下跑 | 每个文档的 `sim_time` 与最终 `save` 字节相同；快照序列按激活文档分别比较相同 |
| `IT-DET-013` | 打开同一文件两次（两个 `DocId`），分别编辑、分别保存到不同名字 | 两个文档互不影响；保存字节各自可复现；同一文件写两次得到确定的后写字节 |
| `IT-DET-014` | 同一脚本在 `Workspace` 重发/标签本地重排后继续 | 不改变任何 `DocId`、世界、`sim_time` 与后续轨迹 |

### 重放与回放

命令与操作流本身就是回放输入（main 文档「扩展点」）。harness 提供 `ReplayFile`：记录 `(tick, req, msg)`（消息里自带 `doc`/`file`），重放时忽略 `tick` 只按顺序重发，并在每步核对 `Ack`/`FileResult`。用例 `IT-DET-011` 断言「录制 → 重放 → 轨迹相同」。回放文件不进文件、不参与产品协议，只是测试/工具格式。

## 故障注入

### 注入点

| 类别 | 注入手段 | 用例 |
|:--|:--|:--|
| 传输 | 丢帧、重排、重复、截断、改 `seq`、改 `kind`、超长 payload、未知 `DocId` | `IT-PROTO-005/013/017`、`IT-ROBUST-*` |
| 存储 | `Quota`/`Unavailable`/`Io`；`inject` 损坏文件/坏索引；缺失键；空字节；索引指向缺失数据 | `IT-FILE-020/021`、`IT-SAVE-029`、`IT-STOR-007` |
| 注册表 | schema/content 不符；`invalid` 夹具；`RegistryMeta` 截断 | `IT-REG-*`、`IT-SESS-009/010` |
| core | `max_iter`/`atol` 极端值强制失败；测试内容造 `CoreInvalid`；篡改 `core_state` | `IT-OPS-015/016`、`IT-SAVE-014` |
| 时钟 | `dt = 0`、极大 `dt`、负 `dt`、长时间不 tick 后一次大 `dt`；多文档不同速度 | `IT-OPS-010`、`IT-ROBUST-*`、`IT-DOC-014` |
| 文件 | 打开/保存/另存/关闭/退出中的存储错误；同一文档重复保存；文件被删除后保存；未命名保存 | `IT-FILE-*` |
| 规模 | 一次 tick 灌 10k 消息、10k 命令、64 相元件、同时打开 8 个文档 | `IT-PERF-*`、`IT-ROBUST-*`、`IT-DOC-016` |

### 损坏文件的构造

`SaveCorruptor` 按 main 文档的字节流顺序定位每一段：

```
magic | version | proto | schema | content
| WorldModel | RunState | Binding | core_len + core_state
| ui_len + ui_blob | digest
```

`core_state` 内部自带配置（`version | digest | config | netlist | events | state`）；main 损坏器只按段翻转，不解析 core 段内部。

**有意改字段必须先重算 `digest`。** main 的 `digest` 覆盖它之前的全部字节（含头部、`WorldModel`、`Binding`、`core_state`），所以任何字段篡改在未重算 `digest` 时都会先被 `SaveCorrupt` 拦下，达不到后面的层。因此用例分两类：

- **digest 层**：单字节翻转、截断、追加、`BadDigest`——不重算 `digest`，期望一律 `SaveCorrupt`，只验证「整档避雷」与事务性，不验证具体段；
- **字段层**：`BadMagic`/`BadVersion`/`BadSchema`/`BadContent`/`BadElementDef`/`BadCoreLen`/`BadUiLen`/`TamperBinding`/`TamperObjId`——改字段后**重算 `digest`**（`SaveCorruptor::reseal`），才可能得到 `SaveKindMismatch`/`SaveIncompatible`/`BindingInvalid`/`CoreRestoreFailed` 这些目标码。

提供：

```rust
pub enum Corrupt { FlipByte(usize), Truncate(usize), Append(&'static [u8]),
                   BadMagic, BadVersion(u32), BadElementDef(u32), BadSchema(u16),
                   BadContent(u64), BadDigest, BadCoreLen, BadUiLen,
                   TamperBinding(BindingField), TamperObjId,
                   BadIndex, IndexMissingEntry, IndexDanglingEntry }
impl SaveCorruptor {
    pub fn reseal(bytes: &mut [u8]);   // 按 main 的 digest 规则重算末段，用于「字段层」篡改
}
```

用例要求：**digest 层的每一种改动都被拒绝并报 `SaveCorrupt`**；**字段层的每一种篡改（已 reseal）都命中各自的错误码**；两类拒绝后 `Harness` 的工作区摘要不变（事务性），`Game.ids` 不变，其它标签页不受影响，随后一次合法 `Open` 仍成功。索引损坏/缺失/悬空条目按 `INV-FILE-03` 处理：不 panic、不误开、可继续工作。

### 失败语义的断言

- 命令批：失败即停，已应用不回滚；`Ack { doc, cmd_index, code }`；增量如实反映已应用部分；撤销栈只记已应用命令。
- `finish_edits` 失败：该文档 `CoreInvalid`；旧表保留；失效行取 0；`Snapshot` 仍用旧 `table_version`；保存失败 `EditsPending`；修复后表重建。
- 求解失败：该文档 `Failed`；时间停；诊断→错误告警；编辑成功后自动重试一次；恢复或继续失败；其它文档不受影响。
- 打开失败：只关闭该标签页，工作区、其它文档与注册表都不变；不产生半个会话；随后一次合法 `Open` 仍成功。
- 保存失败：不写坏档；已存在旧档保持可读；`Close { save: true }` 失败时保留文档，只显示错误。
- 退出：脏文档未保存时 `Quit` 返回 `DirtyDocuments`；`force` 丢弃修改并退出；已提交的写冲刷完成。

## 用例组织、命名与通用模板

### 编号与文件

| 前缀 | 主题 | 目录 |
|:--|:--|:--|
| `IT-SESS` | 全局握手、AppMode、注册表、Fatal、空工作区 | `tests/it_session.rs` |
| `IT-DOC` | 文档生命周期、标签页、激活、后台仿真、重同步 | `tests/it_doc.rs` |
| `IT-FILE` | 文件索引、新建/打开/保存/另存/关闭/退出、自动保存 | `tests/it_file.rs` |
| `IT-REG` | 注册表、校验、哈希、内容夹具 | `tests/it_registry.rs` |
| `IT-MAP` | 地形、地图编辑、生成确定性 | `tests/it_map.rs` |
| `IT-PLACE` | 放置（元件、结构元件、地图物） | `tests/it_place_remove.rs` |
| `IT-REMOVE` | 删除与级联 | `tests/it_place_remove.rs` |
| `IT-MOVE` | 移动、旋转、引脚锚点、地块 | `tests/it_move.rs` |
| `IT-ATTR` | 改名、参数、单线图分组 | `tests/it_attr.rs` |
| `IT-WIRE` | 端口、抽头、网络、接地 | `tests/it_wire.rs` |
| `IT-LINE` | 线路、杆塔、路由、多相线路组 | `tests/it_line.rs` |
| `IT-GEO` | `line_geometry`/`mapgen` 与 render 共源 | `tests/it_geo.rs` |
| `IT-BUNDLE` | 显示分组 | `tests/it_bundle.rs` |
| `IT-CLIP` | 复制、粘贴、剪贴板 | `tests/it_clipboard.rs` |
| `IT-UNDO` | 撤销/重做与墓碑 | `tests/it_undo.rs` |
| `IT-OPS` | 运行操作、时钟、注入、失败恢复 | `tests/it_ops.rs` |
| `IT-ASM` | 装配、增量等价、黄金网表 | `tests/it_assembly.rs` |
| `IT-BIND` | 绑定表校验与所有权 | `tests/it_assembly.rs` |
| `IT-SCENE` | 显示表、快照、度量 | `tests/it_scene.rs` |
| `IT-ALARM` | 告警、诊断、日志、统计、目标 | `tests/it_alarm.rs` |
| `IT-PROTO` | 消息编解码、版本、重同步 | `tests/it_proto.rs` |
| `IT-SAVE` | 文件/存档往返、损坏、多文档、设置 | `tests/it_save.rs` |
| `IT-STOR` | 存储请求完成、FIFO、退出冲刷 | `tests/it_storage.rs` |
| `IT-PERF` | 规模、预算、泄漏、compact | `tests/it_perf.rs`（`#[ignore]` 长跑） |
| `IT-ROBUST` | 极端输入、不 panic、fuzz | `tests/it_robust.rs` |
| `IT-RAND` | 随机编辑序列 | `tests/it_random.rs` |
| `IT-BND` | crate 依赖边界、无禁用特性 | `tests/it_boundary.rs` |
| `E2E-*` | 验收场景 | `tests/e2e_*.rs` |

测试函数名：`it_line_012_reversed_members_join_group`——编号在前、短英文描述在后；一个用例函数只对应本文一行。允许一个测试函数驱动多组参数（例如所有 `ParamType`），但失败信息必须打印当前参数。

### 通用负例模板 `NEG`

所有接受对象的命令都必须过一遍下面这组负例，本文后续用例表只列**特有**负例，不重复这 14 条：

| ID | 场景 | 期望 |
|:--|:--|:--|
| `NEG-01` | 引用从未分配过的 `ObjId`（0、`u64::MAX`、本实例未用号） | `Ack` 失败，错误码 `UnknownObject`，`cmd_index` 正确 |
| `NEG-02` | 类型不符：拿元件编号当引脚、拿引脚编号当线路、拿线路编号当元件、拿地图物编号当元件等 | 按 main 的判定顺序给**唯一**码：`ObjRef.kind` 与实际类型不符 → `ObjKindMismatch`；`ObjRef.kind` 相符但命令角色不对（如对地图物发只接受元件的命令） → `RoleMismatch`；不 panic、不误用 |
| `NEG-03` | 引用上一会话/打开文件前的旧 `ObjId` | `UnknownObject`；不会命中新对象 |
| `NEG-04` | 指向已删除对象的编号（撤销窗口内） | `UnknownObject`；撤销恢复后可再用 |
| `NEG-05` | `params` 条数不等于 schema、类型不符、越界、步长不符、NaN/Inf、枚举 tag 越界、表行越界、文本超长 | `ParamCount`/`ParamType`/`ParamRange`/`ParamStep`/`ParamNotFinite`/`ParamValueInvalid`；对象不创建/不改 |
| `NEG-06` | `rot` 不是 0/90/180/270 | `RotationInvalid`；状态不变 |
| `NEG-07` | 坐标为 `i32::MIN/MAX`、宽高为 0/负、矩形溢出 | `CoordinateOutOfRange`（越出 `i32` 地块坐标）/`FootprintInvalid`（宽高为 0、负或矩形溢出）；不 panic |
| `NEG-08` | 同一批 10 000 条命令 | 在预算内逐条处理；失败即停；不改语义 |
| `NEG-09` | 重复发完全相同的命令 | 不幂等去重：重复的 `Place` 第二次因占地重叠返回 `FootprintOverlap`；重复的 `Rename` 两次都成功且结果相同；结果确定 |
| `NEG-10` | 文档在 `Loading`/已关闭、全局在 `Boot`/`Fatal` 时发编辑命令 | 按 main 的状态表：`Loading` → `NotLoaded`；已关闭 → `UnknownDoc`；`Boot` → `NotReady`（有回执的回执该码，无回执的静默丢弃）；`Fatal` → 静默丢弃、不再回任何消息；全部保持原状态 |
| `NEG-11` | 未知 `ElementDefId`/`preset`/`ConductorType`/`TileId`/`MetricId` | `UnknownElementDef`/`UnknownPreset`/`UnknownConductor`/`UnknownTile`/`UnknownMetric`；不猜测、不默认 0 |
| `NEG-12` | 批内前一条命令删除了后一条要引用的对象 | 后一条失败；已应用部分保留；`cmd_index` 指向后一条 |
| `NEG-13` | 同一批内对同一对象做两次互斥操作（删除两次、改两次） | 第一次生效；第二次按「对象已不存在」返回 `UnknownObject`，改两次则两条都按当前状态成功；结果确定、不依赖顺序猜测 |
| `NEG-14` | 命令引用的对象在批内被前一条命令移动后，后一条仍用旧坐标/旧引用 | 按当前模型状态校验；不 read-ahead |

### 通用后置模板 `POST`

每条成功的编辑命令都断言（`POST-02` 按批语义分两支：纯 `SetMapEdit` 用 `POST-02b`，其余用 `POST-02a`）：

| ID | 期望 |
|:--|:--|
| `POST-01` | 恰好一个 `Ack`，`req` 匹配；成功结果 |
| `POST-02a` | 批内有对象/装配相关改动或状态槽写入时：`model.version + 1`、`Binding.world_version` 同步；`WorldDelta` 版本连续、只含本批改动；新增对象带 `ObjRef` |
| `POST-02b` | 纯 `SetMapEdit` 批：`TileMap.edit_epoch + 1`，`model.version` 与 `Binding.world_version` **不变**，**不发** `WorldDelta`，只回发受影响区块的 `Terrain`（`req = 0`） |
| `POST-03` | 模型不变量 `INV-MODEL-*` 全过 |
| `POST-04` | 若结构变化且 `finish_edits` 成功：`Table` 新版本、`Snapshot` 在下一 tick 前补发；否则表版本不变 |
| `POST-05` | 若命令可撤销：撤销栈 +1（粒度为一条命令），墓碑覆盖全部触及对象 |
| `POST-06` | 镜像与 `DebugSummary` 一致（对象数、版本、`next_obj`） |
| `POST-07` | 同一命令重放在另一实例上得到相同模型（`ObjId` 归一化） |

### 通用运行操作后置 `POST-OP`

- 每个 `Ops` 批恰好一个 `Ack`；状态写入模型/仿真：值有变化时 `model.version` +1 并发只含受影响元件 `Update` 的 `WorldDelta`，同时同步 `Binding.world_version`；值未变是空操作、不发增量；暂停/流速不改版本；
- 不进撤销栈；
- 数值变化后下一 tick 的快照反映新值；开关类操作会请求隐式欧拉窗口；
- 失败只影响该条操作，`Ack` 带索引与错误码，前面的操作保留。

## 用例清单（一）：会话、注册表、地图

### 全局会话与工作区 `IT-SESS`

前置：`baseline` 夹具，空 `Storage`。

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-SESS-001` | 启动握手：首 tick 发 `Welcome`，`Ready` 后发 `RegistryMeta` 与 `Workspace { docs: [], active: None }` | 字段齐全（协议版本、会话号、构建号；`RegistryMeta` 带 schema/content）；`RegistryMeta` 可被 render 子集类型解码；**空工作区没有世界**，`WorldFull/Table/Snapshot` 一条都没有；`ListFiles` 可用 |
| `IT-SESS-002` | `Ready` 之前渲染发 `Cmd`/`Ops`/`FileCmd` | 拒绝，错误码 `NotReady`；保持 `Boot`；不 panic；不创建文档 |
| `IT-SESS-003` | 重复 `Ready` | 幂等；不得重复发 `Welcome`、不得建文档；已发的 `RegistryMeta` 不因重复 `Ready` 重发 |
| `IT-SESS-004` | 空工作区下发送 `DocUi`/`Cmd`/`Ops`/`TerrainRequest`/`RequestResync` | `Cmd`/`Ops` 回 `Ack { Err: UnknownDoc }`；`DocUi`/`TerrainRequest`/`RequestResync` 静默丢弃（无任何出站消息、状态不变）；不发世界消息；空工作区保持 |
| `IT-SESS-005` | 内容校验失败（启动、`invalid(rule)` 夹具） | `Fatal { code: ContentInvalid, items }`：`items` 非空、`items[0].rule` 指向被违反的 `RuleId`、`detail` 非空；不进入工作区；不建文档；不 panic |
| `IT-SESS-006` | 协议版本不符 / `Ready` 协议版本不符 | `Fatal`；渲染进入错误页；此后不再发命令 |
| `IT-SESS-007` | 注册表 schema 不符 / content 与实现不符 | 启动时 `Fatal`；错误码区分 `SchemaMismatch` 与内容校验；不进入工作区 |
| `IT-SESS-008` | 空工作区 `ReloadContent`：成功、失败、有文档时 | 成功：重新加载 + 校验并重发 `RegistryMeta`，无世界消息；失败：`Fatal`；有文档：`DocumentsOpen`，不换注册表 |
| `IT-SESS-009` | `Fatal` 后发送 `FileCmd`/`Cmd`/`Ready` | 全部拒绝/忽略；不再发任何消息；不 panic |
| `IT-SESS-010` | 退出：空工作区、有待完成写/删除、有 `Loading` 文档 | `Quit` 返回 `Exit`；已提交的写完成、未完成的读/列表丢弃；`Loading` 文档被取消；`FileResult` 或退出路径确定 |

### 文档与标签页 `IT-DOC`

前置：`baseline` 夹具；`new_file` 与 `seed_file` 辅助；无存储故障时默认成功。

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-DOC-001` | `New` 六种场景预设 × `load_level`（0.5/1.0/2.0）× `start_of_day`（0/21600/86399） | 每个新文档经 `Loading`（≥1 条 `Busy`，`progress` 单调到 1）进入 `Running`；`WorldFull + Table + Snapshot`；起始对象数与拓扑和 `MapPreset.startup` 一致；`start_of_day` 只影响显示时刻 |
| `IT-DOC-002` | `New` 参数非法：`map` 未知、`load_level` 越界、`start_of_day` 越界或 NaN、`default_sim` 非法 | `InvalidNewFileParam`/`UnknownMapPreset`；不创建标签页、不发 `Busy`；工作区不变 |
| `IT-DOC-003` | `Open` 合法文件 | 标签页以 `Loading` 出现；四阶段各至少一 tick；完成后 `Running/Paused` + `WorldFull/Table/Snapshot/RestoreUi`；文档成为激活项 |
| `IT-DOC-004` | 同一 tick 受理 `New`、`Open`、`Activate` | 按消息顺序处理；每个文档独立构造；`Workspace` 反映最新集合与激活项；无串世界 |
| `IT-DOC-005` | `Open` 失败：文件不存在、坏 magic、坏 digest、schema/content 不符、绑定校验失败 | 只移除该标签页；`FileResult` 给出对应错误；其它文档、注册表与 `Game.ids` 不变 |
| `IT-DOC-006` | `Loading` 文档发 `Cmd`/`Ops`/`Save`/`SaveAs`/`RequestResync` | `Cmd`/`Ops` → `Ack { Err: NotLoaded }`；`Save`/`SaveAs` → `FileResult { Err: InvalidTransition }`；`RequestResync` 静默丢弃；三者都不改变加载进度；`Activate`/`Close`/`DocUi` 仍可用 |
| `IT-DOC-007` | 关闭激活文档（运行中、暂停中、失败中、`CoreInvalid`） | 先按 `save` 决定保存/丢弃，再移除标签页；新激活项按「`DocId` 更大的最小者 → 更小的最大者 → `None`」；`Workspace` 与标签页一致 |
| `IT-DOC-008` | 关闭非激活文档 / 关闭 `Loading` 文档 | 非激活项关闭不改变 `active`；`Loading` 文档取消构造并移除；其它文档照常推进 |
| `IT-DOC-009` | 关闭最后一个文档 | `Workspace.docs` 为空、`active = None`；之后不允许出现任何世界消息；起始页可用 |
| `IT-DOC-010` | 同时打开 3 个文档，分别建不同对象 | 每个文档的模型、表、编号、撤销栈独立；`ObjId` 全进程唯一；编辑一个文档不改其它文档 |
| `IT-DOC-011` | 同时加载 3 个文档（不同大小） | 每个文档每 tick 推进一份工作、各自 `Busy`；进度单调；完成顺序与 `DocId` 升序一致；失败只影响自己 |
| `IT-DOC-012` | 激活切换：有快照、无快照、加载中、刚打开 | 切到已加载文档立即收到 `Snapshot`/`SimStatus`/`Stats`；切到 `Loading` 文档只显示加载页；切走前 `DocUi` 发送；不触发重同步 |
| `IT-DOC-013` | 3 个文档同时推进 600 tick，不切换激活 | 三个文档 `sim_time` 都前进；只有激活文档发 `Snapshot`；`DocStatus` 覆盖全部三个；后台文档 `sim_time` 与单独打开时一致 |
| `IT-DOC-014` | 每个文档不同速度/暂停：A 1×、B 10×、C 暂停 | C 的 `sim_time` 不变，A/B 按各自速度前进；`SimStatus` 只描述激活文档，`DocStatus` 各自正确；切换不改变速度 |
| `IT-DOC-015` | 一个文档求解失败/`CoreInvalid`，其它文档正常 | 失败只影响该文档的 `SessionState`/横幅；其它文档继续推进与编辑；修复后该文档恢复 |
| `IT-DOC-016` | 同时打开 8 个文档并各推进 600 tick | 无泄漏、无 panic；每个文档编号/时间正确；总耗时线性增长；只出一份快照 |
| `IT-DOC-017` | 重发 `Workspace`（标题/脏标记/激活变化） | 渲染侧标签页集合、标题、脏标记与激活项更新；已有标签的镜像、相机、选择、待确认不重置 |
| `IT-DOC-018` | 某文档序号跳变/增量版本跳号，另一文档正常 | 只对该文档 `RequestResync`，回它的 `WorldFull + Table + Snapshot`；另一文档消息不受影响 |
| `IT-DOC-019` | 连续 `RequestResync` 100 次（激活文档/后台文档） | 每次一致（幂等，不节流）；无状态泄漏；只替换该文档镜像；除该文档的 `WorldFull/Table/Snapshot` 序列外不改变任何状态 |
| `IT-DOC-020` | `DocUi`/`RestoreUi` 往返：相机、面板、视图 | 关闭后重开恢复；激活切换不丢；选择与展开清空；不影响世界与表 |
| `IT-DOC-021`（长跑） | 连续 100 000 tick，反复新建/打开/关闭/切换，含暂停/恢复/流速切换 | 无泄漏；`sim_time` 无漂移；告警/历史/统计缓冲有界；文档与 `Workspace` 一致；`ObjId` 单调 |

### 文件与标签页文件操作 `IT-FILE`

前置：`baseline`；`MemStorage` 可注入；默认单实例。

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-FILE-001` | 新建未命名文档 → `SaveAs("江湾示例")` | 文档 `file` 从 `None` 变为新 `FileId`；标题更新；`files` 索引新增条目；`file.<id>` 可读；脏标记清除 |
| `IT-FILE-002` | 已绑定文档修改后 `Save` | 写回同一 `FileId`；索引 `size` 更新；脏标记清除；`DocId`、时钟、撤销栈不变 |
| `IT-FILE-003` | 保存期间继续编辑，再完成写入 | 写入的字节对应提交时的 epoch；写完成后仍为脏；下一次保存可清 |
| `IT-FILE-004` | 打开地图文件 / 未知 magic | `EditorUnavailable` / `UnsupportedFileKind`；不创建标签页；列表仍显示地图文件 |
| `IT-FILE-005` | `New` 找不到场景预设（空内容） | `UnknownMapPreset`；不创建文档；`Open` 仍可用 |
| `IT-FILE-006` | `ListFiles`（全部/按类型） | 按 `FileId` 升序；只含索引条目；`kind` 过滤正确；不混入 `settings`/`file.*` 原始键 |
| `IT-FILE-007` | `DeleteFile` 存在/不存在；删除后打开 | 存在：索引与最近文件清理，数据删除；不存在：`FileNotFound`（不做幂等删除，索引与最近文件不变）；随后 `Open` 返回 `FileNotFound` |
| `IT-FILE-008` | `Quit`：无脏、有脏、`force` | 无脏返回 `Exit`；有脏返回 `DirtyDocuments` 且不退出；`force` 丢弃修改并退出；`Loading` 被取消 |
| `IT-FILE-009` | 文件名：空、超长、控制字符、路径分隔符、重名 | `FileNameInvalid`/`FileNameTaken`；索引不变；不写坏文件 |
| `IT-FILE-010` | 未命名文档 `Save` / `Close { save: true }` | `UntitledDocument`；文档保留；渲染应先走另存为；保存成功后才关闭 |
| `IT-FILE-011` | 同一文档连续两次 `Save`；同一文件被两个文档打开后同时保存 | 第一次未完成时第二个 `Save` 返回 `DocBusy`；两个文档各自保存成功时以后写为准，字节完整；`FileResult` 一一对应 |
| `IT-FILE-012` | 索引 `kind` 与 magic 不符 | `SaveKindMismatch`；不打开标签页；索引可清理 |
| `IT-FILE-013` | 索引指向缺失的 `file.<id>` | `Open` 返回 `FileNotFound`；移除该索引项；不 panic |
| `IT-FILE-014` | `RenameFile`：合法/重名/不存在 | 索引与 `Workspace` 标题更新；重名 `FileNameTaken`；不存在 `FileNotFound`；不改变 `FileId` 与内容 |
| `IT-FILE-015` | 最近文件：打开/保存/另存/删除后 | `Settings.recent` 去重置顶、最多 16 个、只含存在文件；删除后清理 |
| `IT-FILE-016` | 自动保存：5 分钟墙钟、脏/不脏、未命名、`CoreInvalid`、有进行中写入 | 只有「已绑定文件 + 脏 + 非 `CoreInvalid` + 无写入」时写回；每 tick 最多一份；失败只记日志；不改变绑定与脏标记 |
| `IT-FILE-017` | 多文档 `ObjId` 分配：新建 A、打开 B、在 A/B 交替建对象 | `ObjId` 全进程单调、不重复；B 从 A 的高水位续号；关闭文档不回退 |
| `IT-FILE-018` | 索引崩溃：`file.*` 有孤儿、索引缺失、索引悬空 | 启动以空/可清理索引运行；孤儿不显示；悬空条目 `Open` 报 `FileNotFound`；不 panic；可继续新建/保存 |
| `IT-FILE-019` | 多文档保存/打开互不影响：A 存、B 存、A 打开旧文件 | 字节完整；标题/绑定正确；一个失败不影响另一个；`Workspace` 只更新对应文档 |
| `IT-FILE-020` | 存储错误注入：`Quota`/`Unavailable`/`Io` 于保存、另存、打开、删除、自动保存 | `FileResult` 对应错误；不写坏档；旧档可读；文档保留（保存失败）或标签页移除（打开失败）；可重试 |
| `IT-FILE-021` | 大文件（数 MB）：保存、关闭、打开、再保存 | 字节可复现；在允许的卡顿内完成；`Export/Open` 状态正确；区块缓存不参与 |
| `IT-FILE-022` | `Close { save: true }` 保存失败 | 文档保留、脏标记不变、错误显示；不丢失编辑；随后可重试 |

### 注册表与内容 `IT-REG`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-REG-001` | `baseline` 构造两次、校验、比较哈希 | 两次 `content` 相同；`ElementDefId` 分配顺序相同；`by_key` 一致 |
| `IT-REG-002` | main 文档「校验、哈希与版本」的 11 条启动校验逐条用 `invalid(rule)`，经 `Game::with_env` 正常启动 | 每条都 `Fatal { code: ContentInvalid }`，`items` 恰含一条且 `items[0].rule` 等于该条编号；不进入工作区、不建会话；不 panic。fixture 自身不做校验，走的是产品同一条启动校验路径 |
| `IT-REG-003` | 元件定义排序：键乱序输入 | 按稳定键排序后 `ElementDefId` 稠密；同一内容不同构造顺序得到同序 |
| `IT-REG-004` | 线路定义约束：`build`/`ports`/`taps` 非空、声明 `dims`/`route_ports`、型号表缺 `mutual_min_km` | 逐条拒绝（校验第 11 条） |
| `IT-REG-005` | 挂点约束：带电气端口或原语的元件定义声明挂点、挂点键重复、位置表达式引用状态/维度、结构元件 0 挂点 | 逐条拒绝（校验第 9 条） |
| `IT-REG-006` | 型号数据表：`r0/x0/c0` 为负、两者同时为 0、`k_x/k_c` 为负或 ≥1、列缺失 | 逐条拒绝（校验第 11 条） |
| `IT-REG-007` | 接地网：`Earth` 槽出现在非 `grounding` 元件定义上、`grounding` 元件定义缺 `WorldGround`↔`Earth` 的 `Resistor`、同一计划出现两个 `Earth` 或两个 `WorldGround` 槽 | 拒绝（校验第 10 条） |
| `IT-REG-008` | 地图规格与场景预设：`MapSpec` 图层依赖成环、`Seed` 时 `elevation` 层不存在、`tiles`/`fallback` 地块类型不存在、`Uniform` 却带图层/规则、`MapPreset.map` 不存在、`SceneRule.def` 非 `Element`/`Prop`、有端口的元件定义缺 `diagram`、`SceneOp` 局部 id 重复/端点未定义/端口越界/线路角色错误/杆塔引用未定义 | 逐条拒绝（校验第 8 条） |
| `IT-REG-009` | 符号：多边形不闭合、颜色引用不存在、`owner` 不存在/不匹配、变体引用不存在状态槽 | 逐条拒绝（校验第 6 条） |
| `IT-REG-010` | 全部元件定义 × 预设 × 维度组合编译计划 | 无 `ContentError`；计划缓存的键覆盖全部组合 |
| `IT-REG-011` | 同一 `(ElementDefId, dims)` 编译两次 | 程序、部件编号、端子数逐项相同 |
| `IT-REG-012` | `extended` 夹具：避雷器 + 64 挂点塔 + 新地块类型/新地图物/新符号/地图模型/端子锚点/度量 + 新场景预设 | 放置、接线、架线、仿真、告警、显示表、存档、打开文件、渲染子集解码全部可用；main/render 无新增类型分支（以 `IT-BND-003` 的 grep 门禁配合） |
| `IT-REG-013` | `RegistryMeta` 编解码：用 render 子集类型 + 无 `content` feature 的解码器 | 成功；不含构建计划/表达式程序（含地图端口锚点表达式）/矩阵规格/媒体数据；含 schema/content、`MapSpec`（生成器/图层/高程层/地块规则）、`MapPreset` 列表（键/名称/MapSpecId）、挂点描述、单线图符号与地图模型；不含 `StartupScene`；同一注册表重发字节相同 |
| `IT-REG-014` | 存档的 content/schema 与当前注册表不符 | 打开文件整体拒绝并指出不符项；空工作区与注册表不动，无会话产生 |
| `IT-REG-015` | 地图生成确定性：同一 `(MapSpec, seed, chunk)` 两次、负坐标块、跨块边界 | `ChunkTerrain` 逐位相同；起始场景（含 `SceneOp` 精确对象与连线）产物是普通对象/线路、随存档保存，不随区块 |
| `IT-REG-016` | `line_geometry` 黄金值：端点取两端 `Pin.map`、抽头端退化到元件占地中心、`Waypoint`/`Tower` 混排、旋转 90/180/270 | 与手算值一致（容差 1e-9）；`BadRoutePort` 等拒绝规则返回诊断 |
| `IT-REG-017` | 计划缓存：重复 `(ElementDefId,dims)` 不新增；不同 dims 各一条；内容哈希变化后旧缓存失效 | 缓存条目数与组合数一致；哈希变化触发 `ContentError` 拒绝旧档 |
| `IT-REG-018` | `stress` 夹具：64 相、128 端口、64 挂点、16 内部网络 | 计划展开与装配线性完成（时间上限宽松，只防二次方）；无容量常量截断 |
| `IT-REG-019` | 单位/小数位/标签/文本键完整性 | 每条度量引用的单位存在；每个规则 `text_key` 存在；未知标签引用被校验拒绝 |
| `IT-REG-020` | 表达式与程序：`Expr` 类型正确、引用存在、无环；编译成 `Instr` 后栈类型与栈深正确；计划程序不含 `Arg`/`Stat`/`Limit`，派生度量只经 `Arg`，规则程序只经 `Arg`/`Stat`/`Limit`；`Arg`/`Stat` 下标与规则返回类型正确 | 随机表达式/程序 1000 例与 AST 参考求值一致（容差 1e-12）；越界 `Arg`/`Stat`、类型错与规则返回非 bool 在启动校验期拒绝 |
| `IT-REG-021` | `ContentSource` 生命周期：启动加载一次；`ReloadContent` 只在空工作区受理 | 不做隐式 stamp 轮询；空工作区显式重载时重新 `load` + 校验并重发 `RegistryMeta`；有文档时 `DocumentsOpen`；失败进 `Fatal` |
| `IT-REG-022` | 内容刷新前后计划缓存 | 内容哈希变化后旧计划缓存作废；新注册表下同一 `(ElementDefId, dims)` 重新编译；不跨注册表复用计划 |
| `IT-REG-023` | 地图模型与端子锚点：元件缺 `Visuals.map`、`map_ports.len() != ports.len()`、某个固定端口缺锚点、锚点表达式引用状态/维度、锚点非有限值 | 逐条拒绝（校验第 5/6 条）；合法内容的地图模型与锚点通过，`RegistryMeta` 的表现子集不含 `map_ports` 表达式 |

### 地图与地块 `IT-MAP`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-MAP-001` | `TerrainRequest` 单块/多块/重复块 | 每个可见块恰好一条 `Terrain`（`req` 回显、`ChunkKey`、32×32 LOD0 `TileCell` 数组）；焦点余量块可能额外推送（`req` 同）；顺序确定；`visible` 里的重复块只生成一次 |
| `IT-MAP-002` | 负坐标块、远离原点块、`i32::MIN/MAX` 块键 | 正常生成；不 panic；不溢出 |
| `IT-MAP-003` | 同一块连续请求两次 | 内容相同；缓存命中、不重复生成；两次请求各自至少一条 `Terrain`（`req` 分别回显），非请求触发的推送 `req = 0` |
| `IT-MAP-004` | `SetMapEdit`：`set` 写单块/多块、同一块多次、`clear` 删除覆盖 | 覆盖按补丁合并生效；`clear` 回到生成值；`Terrain` 重发反映；撤销恢复旧覆盖集合；全程按 `POST-02b`：`edit_epoch` 递增、`model.version`/`Binding.world_version` 不变、不发 `WorldDelta` |
| `IT-MAP-005` | `SetMapEdit` 非法下标/未知地块类型：越界下标、未注册 `TileId` | 越界下标 → `MapEditIndexOutOfRange`；未注册地块 → `UnknownTile`；世界不变 |
| `IT-MAP-006` | 覆盖地块类型为水面/道路后放置元件与地图物 | 地块闸门按新地块类型与元件定义的标签拒绝/允许；不读生成原值 |
| `IT-MAP-007` | `SetMapEdit` 的 `chunk` 与 `edit` 不匹配（编辑越出块内下标范围） | 拒绝（`MapEditIndexOutOfRange`）；世界不变 |
| `IT-MAP-008` | 地表修改与存档：改地块类型后保存打开 | 覆盖保留；区块缓存重建后与存档前逐位一致；地图对象都在 `WorldModel`、不混入区块 |
| `IT-MAP-009` | 元件/地图物占用与 `Free` 谓词 | 占用由模型派生（不进地形）；删除后地块可再放置 |
| `IT-MAP-010` | 区块加载/卸载不影响对象：加载区块、卸载再重载、清空缓存 | `WorldModel` 对象与仿真结果不变；重载后 `ChunkTerrain` 逐位相同 |
| `IT-MAP-011` | 元件地图放置与 `Pin.map` 更新：`Place` 给矩形、`MoveMap`/旋转/`SetParams` 之后（`MoveDiagram` 只改 `Pin.frame`） | `Pin.map` 的 x/y 与 `Visuals.map_ports` + 放置一致（容差 1e-9）、z 等于锚点离地高度且不含地形高程；抽头保持 `None`；引用它的线路 `length_km` 同步更新；没有自动排版 |
| `IT-MAP-012` | 地图模型与端子投影：`Visuals.map` 三角化、`Pin.map` 投到屏幕 | 元件模型按 `Placement.map` 绘制；端子屏幕位置与 `Pin.map` 投影一致；没有地图锚点的引脚（抽头）不画 |
| `IT-MAP-013` | `PackedIntArray` 与调色板容器：单值、局部调色板、直接模式、跨字读写、调色板增长/转直接模式、`compact` | 每一步读出的 `TileCell` 与逐项写入一致；`compact` 前后语义不变；同一块导出字节固定 |
| `IT-MAP-014` | 起始场景：同一 `(MapPreset, seed)` 生成两次；换种子；打开文件 | 执行顺序固定（fixture Place → 规则 → fixture Connect）；放置列表与连线列表逐项相同（元件定义/预设/占地/单线图位置/发号顺序）；种子/示例的线路拓扑与端点一致；产物是普通 `Element`/`Prop`/`Line`、可删除、随存档往返；打开文件不重跑 |

## 用例清单（二）：编辑命令

> 本节每条命令默认还要叠加 `NEG-01..14`、`POST-01`、`POST-03..07`；纯 `SetMapEdit` 叠加 `POST-02b`，其余命令叠加 `POST-02a`；只在有特有负例/后置时另列。

### 放置 `IT-PLACE`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-PLACE-001` | 在可建设地块放置电气元件（母线/断路器/居民楼），四个旋转角 | 成功；`Element` 有 `placement.map`/`placement.diagram`/`ports`；镜像出现；表出现元件定义的度量行与端口行 |
| `IT-PLACE-002` | 在不可建设地块（水面/道路/保护区/坡度过大）放置元件 | 拒绝，`TileDenied`；不创建任何对象 |
| `IT-PLACE-003` | 与既有元件/地图物占地重叠 | 拒绝，`FootprintOverlap`；占用由模型派生 |
| `IT-PLACE-004` | 放在负坐标、远离原点、跨 chunk 边界 | 允许（地图无界）；chunk 覆盖完整；不越界 |
| `IT-PLACE-005` | 维度 `dims`：条数不符、某一项为 0、64 | 条数不符与某一项为 0 都拒绝（`DimsInvalid`）；64 成功且线性展开、不预分配巨大表；不 panic |
| `IT-PLACE-006` | 电气元件只给 `diagram`、只给 `map`、两者都给 | 前两者拒绝（`PlacementMissing`：两个视图位置都必填）；都给成功 |
| `IT-PLACE-007` | `Place` 的 `map` 矩形越界/宽高为 0/为负 | 宽高为 0 或负 → `FootprintInvalid`；矩形溢出 `i32` → `CoordinateOutOfRange`；不创建对象 |
| `IT-PLACE-008` | 结构元件（杆塔）：只给 `map`、给 `diagram` | 前者成功且 `placement.diagram = None`；后者拒绝（`PlacementForbidden`） |
| `IT-PLACE-009` | 结构元件的 `route_ports` | 数量与元件定义一致、几何由参数表达式求值；没有端口/抽头/引脚/电气原语；不产生 core 对象 |
| `IT-PLACE-010` | 地图物 `Prop`：只有 `map`、带 `diagram`、参数边界 | 只有 `map` 成功；带 `diagram` 拒绝（`PlacementForbidden`）；不产生端口/表电气行 |
| `IT-PLACE-011` | 预设索引非法、`ParamType` 边界：实数 min/max/step、整数、布尔、枚举 tag、表行、文本 | 合法成功；越界/类型错拒绝；`ParamSet` 顺序 = schema 顺序 |
| `IT-PLACE-012` | `Place` 携带初始 `states`：合法、越界、类型错 | 合法成功；非法拒绝整条命令 |
| `IT-PLACE-013` | `Place` 携带 `group`：`Some(id)`、`None`、与既有元件同 id | 成功；`Element.group` 写入；同 id 不报错、不去重（只影响绘制） |
| `IT-PLACE-014` | 未知 `ElementDefId`/`preset` | 拒绝；不默认 0 |
| `IT-PLACE-015` | 元件定义的 `rotate = false` 仍传 90° | 拒绝，错误码 `RotationInvalid`；对象不创建 |
| `IT-PLACE-016` | n 导体母线（n = 1、3、64） | 每导体一个网络槽与引脚；无抽头时固定端口仍建节点；表行数 = n × 端口度量 + 元件定义的度量 |
| `IT-PLACE-017` | `Ack.created` 与 `WorldDelta.Add` 一一对应 | 元件与它的引脚都在增量里且带 `ObjRef`；`created` 与增量一致 |
| `IT-PLACE-018` | 连续放置 1000 个元件（一批/多批） | 在预算内；版本逐批 +1；表在成功批末重建一次（不是每对象一次） |
| `IT-PLACE-019` | 撤销放置 | 元件与引脚/表行消失；`redo` 恢复同一 `ObjId` 与同一槽位（若空闲） |
| `IT-PLACE-020` | 在 `空工作区`/`Loading`/`Fatal` 状态 `Place` | 拒绝（`UnknownDoc`/`NotLoaded`/`InvalidTransition`）；不建对象 |
| `IT-PLACE-021` | 居民楼（`load`/`dwelling` 标签的元件） | 允许；地图有建筑轮廓、单线图有负荷符号；`load` 标签规则生效；世界里没有站址容器 |

### 删除与级联 `IT-REMOVE`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-REMOVE-001` | 删除带线路的元件 | 先删接在它引脚上的全部线路，再删它的抽头与引脚；`Element` 移除；分组成员移除；表行移除 |
| `IT-REMOVE-002` | 删除被线路接到的元件（另一端元件保留） | 该端线路全部级联删除；另一端元件与其网络不变；组解散或收缩；无悬空引用 |
| `IT-REMOVE-003` | 删除被线路路由引用的杆塔 | 所有引用它的 `route` 摘除该 `Tower` 节点；线路保留；`length_km` 重算；组重识别；塔对象删除 |
| `IT-REMOVE-004` | 删除未被引用的杆塔 | 直接删除；其他对象不变 |
| `IT-REMOVE-005` | 删除线路 | 两端引脚保留（属于元件）；塔保留；组解散/成员减少；表行删除 |
| `IT-REMOVE-006` | 删除线路组中 `LineId` 最小的成员 | 组键换成新最小成员；旧 `UnitBinding` 删除、新键写入；端口相序与 `Resistor(k)` 重排 |
| `IT-REMOVE-007` | 删除抽头 | 接在它上面的线路先删；抽头引脚删除；所属元件其余网络与其它线路不变 |
| `IT-REMOVE-008` | 删除地图物 | 成功；地块释放；不触发装配 |
| `IT-REMOVE-009` | 删除显示分组 | 只删分组；成员保留；装配与表不变 |
| `IT-REMOVE-010` | 删除最后一个接地网元件 | 接地网节点仍存在且合并全部地接引脚，但不连地；「无接地」告警出现 |
| `IT-REMOVE-011` | 删除元件的全部线路后 | 元件仍有自己的 `ElementDefNet` 节点与部件；只是没有电流；表行值与告警更新 |
| `IT-REMOVE-012` | 删除后撤销，引用恢复顺序随机 | 全部引用按墓碑映射写回；`ObjId` 相同；装配等价 |
| `IT-REMOVE-013` | 一批删除 1000 个元件 | 预算内；一次 `finish_edits`；增量只发一次 |
| `IT-REMOVE-014` | 求解失败/`CoreInvalid` 时删除 | 模型照改；`CoreInvalid` 下仍保留编辑；修复后恢复；存档仍不可用直到修复 |
| `IT-REMOVE-015` | 删除不存在的对象/已删除对象 | `UnknownObject`；无副作用 |
| `IT-REMOVE-016` | 删除线路的杆塔节点（`SetLineRoute` 移除）与删除塔对象 | 前者只改路由（塔保留），后者删塔并改所有线路；两条路径的线路几何与组一致 |
| `IT-REMOVE-017` | 删除一条线路一端的最后一个元件 | 线路级联删除；没有「悬空端」状态；组删除 |

### 移动、旋转与几何 `IT-MOVE`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-MOVE-001` | `MoveDiagram` 元件（单/多选） | 只改 `Placement.diagram`；`Pin.frame` 按元件定义的端口布局随元件平移/旋转重算；不改电气与 `Pin.map`；不能单独拖动某个引脚 |
| `IT-MOVE-002` | `MoveDiagram` 作用于结构元件/地图物 | 拒绝（没有单线图位置）；状态不变 |
| `IT-MOVE-003` | `MoveMap` 元件在地块内/跨地块 | 成功；占地谓词重查；与其他元件/地图物重叠拒绝 |
| `IT-MOVE-004` | `MoveMap` 杆塔 | 引用线路的挂点世界坐标变化 → `length_km`、组长度与矩阵重算；塔位中心只进长度折线、不进识别骨架，所以不拆并组（跨阈值时 `mode` 翻转） |
| `IT-MOVE-005` | 旋转杆塔 90/180/270 | 挂点按放置旋转；线路长度变化；`route_port` 下标不变 |
| `IT-MOVE-006` | `MoveMap`/`MoveDiagram` 后 `Pin.map` 重算 | 每个固定端口的新 `Pin.map` 与锚点表达式 + 新放置一致（容差 1e-9）；引用它的线路端点与之相同 |
| `IT-MOVE-007` | `SetMapEdit` 移动式铺地：同一 chunk 多次 `set`/`clear` | 后写覆盖前写、`clear` 删除对应覆盖；撤销回到上一状态；区块缓存重发一致 |
| `IT-MOVE-008` | 移动/旋转到相同位置（no-op） | 按正常命令接受；版本 +1、撤销 +1（与状态空操作不同），模型/装配结果相同 |
| `IT-MOVE-009` | 拖动过程的 20 条 `MoveDiagram` 作为一批/多批 | 每条一个 `Ack`；多批各一个撤销项；最终位置正确；无中间态泄漏 |
| `IT-MOVE-010` | 混合选择元件/结构元件/地图物移动 | `MoveMap`/`MoveDiagram` 分别只作用于有对应放置的对象；角色不符的条目失败并给出索引 |
| `IT-MOVE-011` | 移动后移动回原位 | 模型/长度/表值恢复到原值（逐位，浮点按容差）；撤销栈各记两项 |
| `IT-MOVE-012` | 移动元件改变组长度，跨过 `mutual_min_km` | 模式翻转、组按结构脏重建；旧键删除、新键写入；表版本前进 |

### 参数、分组与属性 `IT-ATTR`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-ATTR-001` | `Rename` 元件/线路/地图物：普通、空串、64 字符、中文、65 字符、控制字符 | 普通/空串/64 字符/中文都成功；65 字符或含控制字符返回 `NameInvalid`；**允许重名**（两个同名对象并存）；不触发装配 |
| `IT-ATTR-002` | `Rename` 未知对象/类型不符 | `UnknownObject` |
| `IT-ATTR-003` | `SetParams` 元件：每种参数类型、边界、越界、步长、条数、只读参数 | 成功则重算计划数值并 `modify_element`；失效等级由 core 判；撤销 +1 |
| `IT-ATTR-004` | `SetParams` 杆塔：塔型/高度/横担变化 | 挂点重新求值；引用线路长度/矩阵更新；组可能跨阈值变模式；拓扑按 core 判定 |
| `IT-ATTR-005` | `SetParams` 应用到线路 | 拒绝，错误码 `RoleMismatch`；提示用 `SetLineParams` |
| `IT-ATTR-006` | `SetParams` 发电机容量/阻抗等建造参数 | 成功；状态槽（P/Φ）不变；仿真值更新 |
| `IT-ATTR-007` | 尝试改 `dims`（导体数/相数） | 没有命令支持 → 拒绝；需删除重建；测试断言不会静默改结构 |
| `IT-ATTR-008` | `SetLineParams`：导体型号、单位参数覆盖、`k_x/k_c` 边界、载流量、弧垂比、`mutual_min_km` | 合法成功；负值/越界拒绝；矩阵重算；模式可能翻转；撤销恢复 |
| `IT-ATTR-009` | `SetLineParams` 把 `k_x` 从 0 改为非 0 | main 只 `modify_element`；core 判结构级时自行重建数值；网表与组不变 |
| `IT-ATTR-010` | `SetGroup` 给一组元件指定/清除 `group_id`；成员混入线路/引脚/地图物 | 元件成功只改字段；非元件成员拒绝并给出索引；撤销 +1；不触发装配与表版本 |
| `IT-ATTR-011` | `SetGroup` 空成员、重复成员、`group = None` | 空成员是空操作（成功、不改字段）；重复去重；`None` 清除全部成员的组；不删对象 |
| `IT-ATTR-012` | 参数改动后保存打开 | 新参数保留；派生长度/矩阵由 core 状态保留；打开文件后继续推进一致 |
| `IT-ATTR-013` | 同一批改两个参数（一次 `SetParams` 整份） | 只产生一个撤销项；只提交一次；不出现半更新 |

### 端口、抽头与网络 `IT-WIRE`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-WIRE-001` | `AddTap` 在母线每个导体、接地网、电缆接头上 | 成功；抽头是引脚（`Pin.at = TapNet(net)`、`Pin.map = None`）；同一 `(owner, net)` 的抽头同属该元件的同一个 `ElementDefNet` 节点；表出现抽头端口行 |
| `IT-WIRE-002` | `AddTap` 到未声明可抽头的网络槽/越界 net/角色不符 | 分别拒绝：未声明的网络 → `TapNotDeclared`；下标越界 → `TapNetOutOfRange`；对非元件对象 → `RoleMismatch`；不建引脚 |
| `IT-WIRE-003` | `RemoveTap`：无线路、带线路 | 无线路直接删；带线路级联删线路；撤销恢复抽头与线路（同 `ObjId`） |
| `IT-WIRE-004` | 两个元件之间用 `DrawLine` 连接端口 | 不产生共享节点：两个元件各保留自己的 `ElementDefNet` 节点，连接只是一只核心支路（线路组）；表值更新 |
| `IT-WIRE-005` | 同一元件的两个引脚之间 `DrawLine` | 拒绝（`LineSameElement`）；不创建线路 |
| `IT-WIRE-006` | 线路两端分别是固定端口与抽头、但同属一个元件 | 拒绝；同一元件的任意两个引脚都不能直接建线 |
| `IT-WIRE-007` | 同一个引脚接多条线路 | 允许（并联支路）；每条一个组/成员，端口节点不复制；删除一条不影响其它 |
| `IT-WIRE-008` | 线路两端为同一引脚 | 拒绝；不产生自环 |
| `IT-WIRE-009` | 未接线的固定端口 | 仍有自己的节点与表行；「未接线端子」告警；值为 0 |
| `IT-WIRE-010` | 带 `Ground` 类端口（`NetDef::WorldGround`）的元件 | 引脚直接落在全局接地网节点上；无需玩家拉线；不重复建节点；抽头也可开在接地网上 |
| `IT-WIRE-011` | 世界有/无接地网元件 | 两种情况都有全局接地网节点；有则经 `Resistor` 连地，无则「无接地」告警；地接端口行为一致 |
| `IT-WIRE-012` | 多个接地网元件 | 允许；多个并联 `Resistor`；每个元件单位各拥有自己的 `WorldGround`↔`Earth` 部件 |
| `IT-WIRE-013` | 删除元件级联引脚/抽头/线路 | 全部删除；撤销恢复全部且网络键一致；表行恢复 |
| `IT-WIRE-014` | `MakeBundle` 包含引脚成员 | 分组只影响显示；装配不变；删除分组不删成员 |
| `IT-WIRE-015` | 批内先 `AddTap` 成功、后一条非法 | 前者保留；`Ack.cmd_index` 指向后者；增量只含前者 |
| `IT-WIRE-016` | 一批添加 100 个抽头 | 预算内；一次 `finish_edits`；每个 `Internal` 网络槽仍恰有一个节点 |
| `IT-WIRE-017` | 单个引脚 `Pin.frame` 拖动 | 首版不支持：没有对应 `CmdOp`；`Pin.frame` 只随 `MoveDiagram`/旋转按元件定义的端口布局重算，不改电气与 `Pin.map` |
| `IT-WIRE-018` | 结构元件上没有可抽头网络与引脚 | `AddTap`/`DrawLine` 引用它即拒绝；挂点不能当引脚用 |
| `IT-WIRE-019` | 网络 oracle：从镜像重算「每个元件的网络槽 → 节点 + 两个全局节点」 | 与 `DebugSummary` 的节点数/`NodeKey` 集合逐项相同（`IT-ASM` 配合） |
| `IT-WIRE-020` | 同一对引脚分别在地图与单线图拉线 | 两次发出的 `DrawLine` 逐字段相同；main 的校验不看视图；`WorldDelta` 只产生一条线路 |
| `IT-WIRE-021` | 地图端子锚点更新：`MoveMap`/旋转/`SetParams`（改单线图位置只动 `Pin.frame`） | `Pin.map` 的 x/y 与 `Visuals.map_ports` + 放置一致（容差 1e-9）、z 为离地高度；线路端点与之一致；抽头保持 `None` |

### 线路、杆塔与多相线路组 `IT-LINE`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-LINE-001` | 两个元件的端口之间 `DrawLine`，`route` 只有 `Waypoint` | 成功；`length_km` = 两端 `Pin.map` 加拐点折线的二维长度；`Line.a`/`b` 是两端引脚；表出现线路行 |
| `IT-LINE-002` | 无 `route` 的直线连接 | 长度 = 两个引脚锚点之间的距离；非负；与黄金值一致 |
| `IT-LINE-003` | 一端引脚的 `Pin.map = None`（抽头） | 该端点取所属元件占地中心、高度 0；长度非负；不拒绝 |
| `IT-LINE-004` | 两端引脚属于同一元件 / 是同一个引脚 | 分别拒绝：`LineSameElement` / `LineSamePin`；不创建 |
| `IT-LINE-005` | `route` 含杆塔：合法挂点、混合 `Waypoint`/`Tower`、重复 `Waypoint` | 几何 = 塔位（`Placement.map` 占地中心）+ 按放置旋转后的挂点偏移；高度取挂点；顺序保持；长度正确 |
| `IT-LINE-006` | `route` 非法：塔不存在、塔是电气元件（有端口/原语）、`route_port` 越界、同一塔出现两次、塔无挂点、跨世界编号 | 逐条拒绝：塔不存在/跨世界 → `UnknownObject`；塔是电气元件 → `RoleMismatch`；`route_port` 越界或塔无挂点 → `BadRoutePort`；同塔两次 → `DuplicateTower`；不创建线路 |
| `IT-LINE-007` | `conductor` 型号非法/越界；高级参数覆盖 | 非法拒绝；覆盖合法值成功，矩阵按覆盖值算 |
| `IT-LINE-008` | `DrawLine` 的 `def` 非 `Role::Line` | 拒绝（`BadLineDef`） |
| `IT-LINE-009` | 三条单导线、同两端元件、同塔、不同挂点，长度 ≥ 阈值 | 识别成 1 组 3 相 `Mutual`；3 只 core 元件（`Series`/`CapFrom`/`CapTo`）；串联网络 6 端子、两个电容网络各 4 端子；成员按 `LineId` 升序 |
| `IT-LINE-010` | 三条中一条 `a/b` 反向绘制 | 规范方向后仍成组；组端口对端正确；成员 `length_km` 各自正确 |
| `IT-LINE-011` | 三条两端接不同元件 / 中间塔不同 / 骨架不同 | 各自成组（n=1）；不误并 |
| `IT-LINE-012` | 两条线路端锚点相同、骨架相同、型号不同 | 并组；`mode` 取成员阈值的最大值；`k_x`/`k_c` 取较小者 |
| `IT-LINE-013` | 双回共塔：两组三相、两端元件不同 | 两组各 n=3；不合并成 6；组间互感不建模 |
| `IT-LINE-014` | 两组三相两端元件相同、共塔 | 允许按 6 端口成组（main 文档语义）；矩阵 6×6 正定 |
| `IT-LINE-015` | `n=1` 组与单导线 π 型黄金等值（`Mutual`） | 3 只 core 元件；每端电容网络 1 输入 + 参考端；数值与黄金一致 |
| `IT-LINE-016` | 组长度低于 `mutual_min_km`（`Resistive`） | 每组 n 只 `Resistor`、不建互感与电容；`R = max(r_0 ℓ_k, 1e-6)`；没有 `Series`/`Cap*` 部件 |
| `IT-LINE-017` | 组长度跨过阈值（改路由、改参数或移动塔改变 ℓ） | 模式翻转、组按结构脏重建：旧 `UnitBinding` 按旧键删除、新键写入；部件从 3 只变 n 只（或反之） |
| `IT-LINE-018` | `SetLineRoute` 改 `Waypoint`，骨架不变 | 组不拆；长度重算；数值级失效；表值更新 |
| `IT-LINE-019` | `SetLineRoute` 增加/删除塔节点，骨架变化 | 组重识别：旧 `UnitBinding` 删除、新键写入；可能拆/并组；成员相序重排 |
| `IT-LINE-020` | `SetLineRoute` 同一塔换 `route_port` | 骨架不变（不含挂点下标）、组不变；成员 `length_km` 因挂点偏移略变；矩阵重算 |
| `IT-LINE-021` | `SetLineEnds` 改接一端引脚 | 旧端组可能解散、新端可能并组；两端仍必须不同元件；`line_groups` 与绑定按键重写 |
| `IT-LINE-022` | `SetLineEnds` 改到同一元件或同一引脚 | 拒绝；原线路不变 |
| `IT-LINE-023` | `RemoveLine`：组中非最小/最小成员、组唯一成员 | 非最小：组收缩、相序重排；最小：组键变化；唯一：组删除、部件回收 |
| `IT-LINE-024` | 删除线路不删除共享塔 | 塔保留；其他线路路由不变 |
| `IT-LINE-025` | 塔 `MoveMap`/旋转/`SetParams` | 识别键（`route_key`）不变、组不拆不并；所有引用线路的成员长度、组长度折线 $\ell$ 与矩阵重算；跨 `mutual_min_km` 时 `mode` 翻转并按结构脏重建；表刷新；撤销恢复全部受影响线路 |
| `IT-LINE-026` | 塔 `Remove` | 所有线路摘除该节点并重算；组可能拆；撤销恢复塔与全部线路路由/长度 |
| `IT-LINE-027` | 电缆 `route` 只含 `Waypoint`；给电缆加 `Tower` | 两种都接受（引擎不按导体型号校验路由节点类型）；长度按折线；挂点越界仍拒绝 |
| `IT-LINE-028` | 自动立塔模拟：一批 `Place` 5 座塔 + 3 条 `DrawLine` | 塔共享一次；三条用不同挂点；同批末成组；预算内；撤销一批恢复 |
| `IT-LINE-029` | 线路跨越水面/道路/其他线路 | 允许（交叉不连接）；长度按路径；无碰撞拒绝 |
| `IT-LINE-030` | 路由自交、共线、重复点 | 允许；长度为折线长度；不 panic；几何预览与 main 一致 |
| `IT-LINE-031` | 线路一端元件被删除 | 线路级联删除；另一端与塔保留；组重识别 |
| `IT-LINE-032` | 线路组属性：`L`/`C` 对称正定，`k_x/k_c ∈ [0,1)` | 随机 1000 组参数性质测试通过；越界在内容校验阶段拒绝 |
| `IT-LINE-033` | 组内成员型号不同、`k` 不同 | 组取成员中较小的 `k`（保守）；矩阵仍正定；测试断言该规则 |
| `IT-LINE-034` | 组长度折线 vs 成员长度 | 组长度用「两端元件占地中心 + Waypoint + 塔位中心」；成员长度用挂点折线；二者差值 = 挂点偏移量级 |
| `IT-LINE-035` | `Line.length_km` 在删除塔/改路径后更新 | 非负；与 `line_geometry` 重算值一致（容差 1e-9）；表值同步 |
| `IT-LINE-036` | 组识别是纯函数 | 同一模型连续两次识别结果逐项相同；顺序按组内最小 `LineId` 升序；`line_groups(&model, &registry)` 与装配、绑定校验是同一份结果 |
| `IT-LINE-037` | 组在存档/打开文件后重新识别 | 与 `Binding` 的组键、成员数、模式与 `PartKey` 逐项一致；不一致则拒绝整档 |
| `IT-LINE-038` | 撤销并组/拆组/跨阈值 | 恢复原组键、成员、模式、端口相序与部件；装配等价 |
| `IT-LINE-039` | 端锚点 oracle：从镜像取两端元件编号 | `line_groups()` 与 `DebugSummary` 的组集合逐项相同 |
| `IT-LINE-040` | 塔平移 100 m（组长度与 `mode` 都可能变化） | `route_key` 不变、组键与成员不变、组不拆不并；只重算 $\ell$、矩阵与成员长度；$\ell$ 跨阈值时 `mode` 翻转并按结构脏重建 |

### 显示分组 `IT-BUNDLE`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-BUNDLE-001` | `MakeBundle`：元件、线路、引脚成员，`expanded = false/true` | 成功；一个 `Bundle` 对象；`expanded` 随模型存档；装配不变 |
| `IT-BUNDLE-002` | `MakeBundle` 成员已在别的分组 | 整体替换：成员从旧分组摘下（摘空则删旧分组），写入新分组；无重复成员 |
| `IT-BUNDLE-003` | `MakeBundle` 空成员/重复成员/非法 `ObjRef` 种类 | 去重后为空则拒绝（`BadRequest`）；重复去重；种类不符拒绝（`RoleMismatch`） |
| `IT-BUNDLE-004` | `SetBundleExpanded` 切换 | 只改显示字段；版本 +1；装配/表不变；撤销 +1 |
| `IT-BUNDLE-005` | `DissolveBundle` | 分组删除；成员保留；装配/表不变；撤销恢复分组 |
| `IT-BUNDLE-006` | 删除成员对象 | 分组自动去掉该成员；空分组自动删除 |
| `IT-BUNDLE-007` | 删除分组 | 不删除成员（显式） |
| `IT-BUNDLE-008` | 三相工具一批：3 条线路 + 1 个分组 | 分组只影响显示；线路组识别独立于分组；拆组不影响多相 π 型 |
| `IT-BUNDLE-009` | 分组与存档 | 成员/`expanded`/`label` 往返一致；打开文件后渲染本地展开状态清空（模型字段保留） |
| `IT-BUNDLE-010` | 分组引用线路后删除线路 | 成员自动清理；无悬空 |

### 复制、粘贴与剪贴板 `IT-CLIP`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-CLIP-001` | 复制「元件 + 抽头 + 线路 + `group_id`」并粘贴到新位置 | 新元件/引脚/抽头/线路；`ObjId` 全新；内部引用重映射；单线图位置平移到 `at`、地图位置平移到 `at_map`；`group_id` 沿用剪贴板里的值 |
| `IT-CLIP-002` | 复制含线路的选择（另一端元件不在选择内） | 跳过该线路（不整批失败）；不产生悬空端 |
| `IT-CLIP-003` | 复制「塔 + 引用它的线路」 | 塔只复制一次并落在 `at_map` 平移后的位置；线路路由指向新塔；组按新 `LineId` 重识别 |
| `IT-CLIP-004` | 未复制就 `Paste`；连续 `Paste` 两次 | 前者拒绝；后者产生两套结构、`ObjId` 互不相同 |
| `IT-CLIP-005` | 粘贴到已占用位置 | 按 `Place` 谓词失败；已应用部分保留；`cmd_index` 指向失败条目 |
| `IT-CLIP-006` | `CopySelection` 空/未知/已删除编号 | 空选择清空剪贴板并成功；未知/已删除编号报 `UnknownObject`；不 panic |
| `IT-CLIP-007` | `CopySelection` 顺序与去重 | 成员按输入顺序保存；重复去重；不依赖哈希 |
| `IT-CLIP-008` | 撤销/重做粘贴 | 撤销删除整批新对象；重做恢复同一批 `ObjId` |
| `IT-CLIP-009` | 剪贴板与存档 | 剪贴板不存档；打开文件后清空；`Paste` 在另一个世界不产生跨世界引用 |
| `IT-CLIP-010` | 粘贴到负坐标、跨 `chunk`、单线图远端 | 两个视图分别按 `at`/`at_map` 平移；坐标不溢出；两个视图的位置都合法 |
| `IT-CLIP-011` | 复制三相组/双回塔 | 复制的线路重新识别成组；挂点 → 新塔挂点；组键按新 `LineId`；模式按新的 ℓ 重算 |
| `IT-CLIP-012` | 复制一组同 `group_id` 的元件 | 新元件沿用同一 `group_id`（与原体同框，符合「同 id 不报错」）；分组框仍是派生几何 |
| `IT-CLIP-013` | 复制含显示分组（`Bundle`）的选择并粘贴 | 新 `Bundle` 按「旧成员下标 → 新 `ObjId`」重建、`label` 沿用、`expanded` 取命令给的值；`Bundle` 不参与平移；出现在 `Ack.created`（`ObjRef`）；成员映射后为空的分组不创建；装配与表行不受影响 |

### 撤销与重做 `IT-UNDO`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-UNDO-001` | 每种可撤销命令各一次 `Undo`：`Place`、`Remove`、`MoveDiagram`、`MoveMap`、`SetMapEdit`、`Rename`、`SetParams`、`SetGroup`、`AddTap`、`RemoveTap`、`DrawLine`、`RemoveLine`、`SetLineParams`、`SetLineRoute`、`SetLineEnds`、`Paste`、`MakeBundle`、`SetBundleExpanded`、`DissolveBundle` | 每次 `Undo` 精确回退一条命令；模型、表、绑定、告警、镜像全部回到命令前状态；`redo` 再前进 |
| `IT-UNDO-002` | 运行操作：`SetState`、`SetSpeed`、`SetPaused`、`SetLoadLevel` | 不产生撤销项；`Undo` 跳过它们 |
| `IT-UNDO-003` | `Undo { count }` 大于栈深 | 按可用条数撤销（不报错）；不 panic；重做栈正确 |
| `IT-UNDO-004` | 撤销若干步后执行新命令 | 重做栈清空；旧重做项不可达 |
| `IT-UNDO-005` | 连续 101 条命令后 `Undo` | 最多保留 100 条；最旧一条不可撤销；栈内存不增长 |
| `IT-UNDO-006` | 大批量命令（总墓碑 > 16 MB） | 超出内存上限时丢最旧项；不 OOM；仍可撤销最近命令 |
| `IT-UNDO-007` | 槽位复用：删除对象 A → 放置对象 B 占其槽 → `Undo` 恢复 A | A 分配新槽位、沿用原 `ObjId`；所有指向 A 的引用改写；B 不受影响 |
| `IT-UNDO-008` | 批内第 2 条命令失败 | 只有第 1 条进撤销栈；`Undo` 只回退第 1 条；`Redo` 只重放第 1 条 |
| `IT-UNDO-009` | 塔移动/旋转/改参/删除的撤销 | 受影响线路的 `route`/`length_km`/数值一并恢复；组键/成员恢复 |
| `IT-UNDO-010` | 线路路由变化导致拆组/并组后的撤销 | 旧 `UnitBinding` 重建；组键/成员/模式与原状态一致；部件集合正确 |
| `IT-UNDO-011` | 撤销 `SetMapEdit` / `Paste` / `MakeBundle` / `SetGroup` | 地块覆盖、复制对象、显示分组、单线图分组标记精确回退 |
| `IT-UNDO-012` | 撤销不倒退时间/状态 | `sim_time` 不变；开关/分接头/出力不变；流速/暂停不变 |
| `IT-UNDO-013` | 暂停中、求解失败中、`CoreInvalid` 中撤销 | 撤销可用；`CoreInvalid` 下仍保留编辑；修复后恢复；存档仍不可用 |
| `IT-UNDO-014` | 打开文件后撤销栈/重做栈 | 两者清空；`Undo` 无操作；旧墓碑不可用 |
| `IT-UNDO-015` | 无编辑时 `Undo` | 无操作；不报错、不推进版本 |
| `IT-UNDO-016` | 放置后撤销，再重做 | 表行随对象出现/消失；同一 `ObjId` 行号区间稳定（行位置可重排但语义正确） |
| `IT-UNDO-017` | 1000 次「放置→撤销→重做」循环 | 竞技场无泄漏；`next_obj` 单调；表版本合法；内存不增长 |
| `IT-UNDO-018` | 一批移动多个对象后撤销 | 按墓碑反向顺序写回；最终位置与批前逐位相同 |

## 用例清单（三）：运行、装配、显示、存档

### 运行操作、时钟与仿真 `IT-OPS`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-OPS-001` | `SetState` 断路器分/合 | 状态槽写入；`model.version` +1、发只含该元件 `Update` 的 `WorldDelta`、`Binding.world_version` 同步；无撤销项、表版本不变；`modify_element` 判数值级、`topo_epoch` 不前进；下一 tick 电压/电流变化 |
| `IT-OPS-002` | 隔离开关分/合、带负荷拉开 | 同断路器；不模拟电弧；无结构错误；电流按新拓扑 |
| `IT-OPS-003` | 接地开关在带电导体上合闸 | 合闸成功；出现大电流/电压异常与告警；不 `CoreInvalid`、不 panic |
| `IT-OPS-004` | 发电机状态槽：机械功率、励磁、投退 | 频率/电压按物理响应；退出后不出力；不检查同期；无撤销项 |
| `IT-OPS-005` | 电容器/电抗器分组投切（int 槽） | 投切组数变化；无功变化；表值更新；无撤销项 |
| `IT-OPS-006` | 分接头状态（int/enum 档位） | 变比变化；电压变化；边界档拒绝；无撤销项 |
| `IT-OPS-007` | `SetState` 非法：槽不存在、类型错、值越界、对象角色不符、未知对象 | 逐条 `Ack` 失败（含索引与错误码）；前面合法操作保留 |
| `IT-OPS-008` | 开关状态变化后的隐式欧拉窗口 | `DebugSummary` 显示随后 0.5 s（5 刻）为 `ImplicitEuler`，之后回梯形法；无操作时不请求 |
| `IT-OPS-009` | 任意分合组合（2^N 组合，N ≤ 4） | 全部可执行；无结构错误；无非有限值；电流/电压符合网络方程 |
| `IT-OPS-010` | `SetSpeed`：0、1、10、60、600、非法值 | 合法集合生效；`SimStatus` 上报；非法拒绝；`speed = 0` 不推进且不改 `paused`（与 `SetPaused(true)` 区分） |
| `IT-OPS-011` | `SetPaused`：暂停/恢复/重复暂停 | `sim_time` 冻结；编辑/开关/参数/存档照常；恢复从当前状态继续；`SimStatus` 正确 |
| `IT-OPS-012` | `SetLoadLevel`：0.5、1.0、2.0、越界 | 全部负荷请求功率按全局比例缩放；下一批注入刷新生效；越界拒绝 |
| `IT-OPS-013` | 1×/10×/60×/600× 各跑 1 s 墙钟（注入固定 `dt` 序列） | 每个档位的推进刻数等于 `f(dt 序列, speed)`（不因耗时少跑、不留欠账）；`achieved_speed` 与实际完成一致；同一 `dt` 序列重跑刻数逐 tick 相同 |
| `IT-OPS-014` | 600× 下快照/统计/历史节奏 | 快照仍墙钟 10 Hz；统计 1 Hz；历史 10 刻一个样本；不随流速稀疏 |
| `IT-OPS-015` | 负荷注入黄金用例：给定 `U`、`S = P + jQ`、`n` | `z = 2·conj(S/n)/conj(U)` 的实部/虚部正确；负荷取负；功率因数正确；写 `Complex(Const,Const)` 且 `dc = None` |
| `IT-OPS-016` | 注入刷新触发：理想电流与现存源值差 > 0.5%、拓扑提交后、`floor(sim_time/0.1) % 50 == 0` | 各自触发；无变化不刷新；判定只依赖 core 状态、参数与 `sim_time`（不保存游标与「上次电压」）；预算 256 次 / tick，其余按 `(sim_time, Id<Element>, prim, sub)` 升序顺延，不超过 256 |
| `IT-OPS-017` | 低电压保护：`abs(U) < 0.05 U_N` | 注入冻结为上次电流；标「负荷失电」；恢复电压后解冻 |
| `IT-OPS-018` | 强制求解失败（`max_iter`/`atol` 极端） | `solver = Failed`；时间停；诊断→错误告警；`SimStatus` 带失败；编辑后自动重试一次 |
| `IT-OPS-019` | 失败后做一次成功编辑 | 清失败、重试推进；成功则恢复 `Running`；时间从最后接受刻继续 |
| `IT-OPS-020` | 构造 `finish_edits` 被拒（测试内容/结构错误） | `solver = CoreInvalid`；本 tick 0 刻；`advance` 返回 `EditsPending`；存档失败；旧表保留；修复后恢复 |
| `IT-OPS-021` | `CoreInvalid` 期间继续编辑并修复 | 模型与 core 保留编辑；下一次成功提交重建表并清状态；`Snapshot` 用新表版本 |
| `IT-OPS-022` | 暂停中批量 `SetState` 20 条 | 全部写入；一次 `Ack`；恢复后一次推进；无撤销项 |
| `IT-OPS-023` | 同一状态重复设置（no-op） | 不产生数值失效、不请求欧拉窗口、`SimStatus` 不变、`model.version` 不变、不发 `WorldDelta` |
| `IT-OPS-024` | 运行操作与编辑同 tick 到达 | 按消息顺序：先应用的先提交；同一 tick 先提交编辑再推进；结果确定 |
| `IT-OPS-025` | 大 `dt`（标签页恢复 10 s） | `dt` 先按 `MAX_TICK_DT`（0.25 s）截断：只按 0.25 s 补刻，多余墙钟丢弃、不补刻，`sim_time` 不会爆炸；刻数确定且可复现；`achieved_speed` 下降并上报；tick 耗时只记录 |
| `IT-OPS-026` | `dt = 0` / 负 `dt` / `NaN` | 一律按 0 处理（不推进）；不 panic；不影响后续 tick |
| `IT-OPS-027` | 仿真时间与 core `t` 一致性 | 存档时二者同源；打开文件后以 `sim_time` 显示、core 用 blob `t` 继续；不一致时对齐并诊断 |
| `IT-OPS-028` | 求解失败时存档/撤销 | 存档成功（状态停在最后接受刻）；撤销照常；不静默推进 |
| `IT-OPS-029` | 事件表不被 main 使用 | 存档中事件表为空；打开文件后为空；`event_capacity` 只与 core 配置对齐 |
| `IT-OPS-030` | 注入符号回归：负荷与发电机同时存在 | 系统总功率平衡 `ΣP_gen − ΣP_load − P_loss ≈ 0`（容差按 core）；负荷符号为负 |

### 装配、绑定与增量维护 `IT-ASM` / `IT-BIND`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-ASM-001` | `minimal` 单元件整体装配 | 与手写黄金网表逐项一致：两个全局节点、每个 `Internal` 网络槽一个节点、每个原语的端子连接 |
| `IT-ASM-002` | 元件升序装配顺序 | 节点/元件创建顺序与 `ElementId` 升序一致；元件内「网络槽 → 原语顺序」 |
| `IT-ASM-003` | 线路组在全部元件之后装配，按组键升序 | 顺序与组内最小 `LineId` 升序一致；与成员顺序区分 |
| `IT-ASM-004` | 同一模型两次整体装配 | 网表逐字节相同；绑定表逐项相同 |
| `IT-ASM-005` | 改一个元件后增量维护 | 只重建该元件单位；其他元件与线路组的 core 句柄不变（`DebugSummary` 对比） |
| `IT-ASM-006` | 改一条线路的挂点后增量维护 | 只重建该线路组；两端元件节点不变；组的部件替换；绑定按键重写 |
| `IT-ASM-007` | 拆组/并组/跨阈值 | 旧 `UnitKey` 删除、新键写入；部件数与类型变化；节点所有权不变 |
| `IT-ASM-008` | 增量维护 vs 整体重装 | `Sim::rebuild_and_compare` 对每个随机编辑序列返回相等（节点/部件/端子/所有权） |
| `IT-ASM-009` | 结构元件装配 | 不产生 core 节点/元件/引脚；移动/旋转/改参/删除只改长度、模式与矩阵 |
| `IT-ASM-010` | 两个全局节点 | 地节点唯一且偏好参考；接地网节点唯一；`Binding.earth`/`Binding.ground` 指向它们；没有接地网元件时接地网节点存在但不连地 |
| `IT-ASM-011` | `Internal` 网络槽 | 每个槽恰有一个 `ElementDefNet` 节点（含无引脚的内部网络）；`WorldGround`/`Earth` 槽不建自己的节点；空抽头不建节点 |
| `IT-ASM-012` | 不生成 `Dynamic` / `R = 0` | 遍历网表断言；若内容试图生成则装配拒绝并 `CoreInvalid`；`Resistive` 电阻不低于 1e-6 Ω |
| `IT-ASM-013` | 变压器满秩、互感网络端口 | 每相 2/3 端口；励磁与漏抗存在；额外未知量正确 |
| `IT-ASM-014` | `Mutual` 组矩阵：`L = (1-k_x)D_L + k_x√D_L 11ᵀ√D_L`、`C` 同理 | 与公式逐元素一致；对称正定；`n=1` 退化为对角 |
| `IT-ASM-015` | 组端子接法 | 串联网络 `2k`/`2k+1` 接成员 `k` 两端的元件节点；电容网络前 `n` 接各端、最后接同一个地节点；所有端子都非 `None` |
| `IT-ASM-016` | `Resistive` 组装配 | 每成员一只 `Resistor`，接在自己两个引脚节点上；阻值与 `max(r_0ℓ_k, 1e-6)` 一致；不产生耦合矩阵与电容 |
| `IT-ASM-017` | 无引脚的内部网络（变压器中性点等）的节点归属与回收 | 每个 `Internal` 槽恰有一个节点、归属该元件的 `UnitBinding.nodes`；重建/删除元件后旧节点被删除、新节点重建；`compact` 后句柄有效 |
| `IT-BIND-001` | 每个元件/线路组一条 `UnitBinding` | 数量与模型单位数一致；允许空；不重复 |
| `IT-BIND-002` | 节点所有权 | 每个 `NodeKey` 只属于一个元件；元件拥有自己全部 `ElementDefNet` 节点；线路组单位 `nodes` 为空；`earth`/`ground` 不归任何单位 |
| `IT-BIND-003` | 部件所有权 | 元件 `PartKey::Prim(element, prim, sub)`；`Mutual` 组恰 3 个 `LineGroupPart`（`Series`/`CapFrom`/`CapTo`）；`Resistive` 组等于成员数（`Resistor(k)`） |
| `IT-BIND-004` | 句柄有效性 | 所有 `NodeId`/`ElementId` 在界内且槽位占用、类型正确；每个部件端子指向存在节点 |
| `IT-BIND-005` | `Binding.world_version` | 与 `WorldModel.version` 一致（失败批也更新） |
| `IT-BIND-006` | 篡改绑定表逐字段 | `NodeId`/`ElementId` 越界、空槽、类型错、单位缺失/重复、组键错、成员数错、模式错、`world_version` 错 → 打开文件整体失败 |
| `IT-BIND-007` | `compact` | 空洞比例 > 1/4、暂停、无待提交编辑时触发；`Remap` 重写全部句柄（含 `earth`/`ground`）；校验通过；状态逐位保留 |
| `IT-BIND-008` | 空洞比例不足时 `compact` | 不触发；不改变语义 |
| `IT-BIND-009` | 元件重建后线路组端子重连 | 只改 core 网表，不改 `Binding` 的 `PartKey`；校验通过 |
| `IT-BIND-010` | core 句柄复用风险 | 重建后该单位映射整片重写；其他单位不动；诊断里的旧句柄经反查表映射到游戏对象或只保留文本 |
| `IT-BIND-011` | 绑定表与内存 `Assembly` 一致 | `DebugSummary.assembly` 与 `Binding` 逐项相同（单位、节点、部件、地、接地网） |
| `IT-BIND-012` | 打开文件绑定校验的模型侧重算 | 按模型重算网络键与线路组（含模式），与 `Binding` 对照；不一致整档失败 |

**几何共源用例 `IT-GEO`**（main 与 render 调用同一份纯函数；render 侧只做只读调用，不依赖 main）：

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-GEO-001` | 线路端点：两端取 `Pin.map` | 折线首末点等于两个引脚锚点；与手算一致 |
| `IT-GEO-002` | 抽头端点的退化规则 | 端点取所属元件占地中心、高度 0；长度非负；不拒绝 |
| `IT-GEO-003` | `route_point`：塔位 + 未旋转挂点偏移 + 放置旋转 | 90/180/270 与手算一致；与 render 预览一致 |
| `IT-GEO-004` | 识别骨架：`Waypoint` 坐标 + `Tower` 只取塔编号（不含塔位与挂点） | 同一线路换 `route_port` 或挪塔时识别骨架不变；组长度折线随之变化 |
| `IT-GEO-005` | 组长度折线：两端元件占地中心 + 全部 `Waypoint` + 全部塔位中心 | 与成员挂点折线长度只差挂点偏移量级；`length_km` 非负 |
| `IT-GEO-006` | 弧垂与挂点高度 | 弧垂/挂点高度不参与电气长度；`length_km` 是二维折线长度；组长度用同一规则 |

### 显示表与快照 `IT-SCENE`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-SCENE-001` | 各对象类型的行集合 | 元件定义 `display = true` 的度量 × 实例、端口/抽头通用度量、系统汇总都出现；`display = false` 的规则专用度量不成行；数量与夹具声明一致 |
| `IT-SCENE-002` | 行顺序 | 按主体编号与 `MetricId` 升序；同一模型重复建表顺序相同 |
| `IT-SCENE-003` | 快照对齐 | `values.len() == rows.len()`；`table_version` 配对；行数变化时表先到 |
| `IT-SCENE-004` | 数值有限 | 全部 finite；无意义写 0；无 NaN/Inf |
| `IT-SCENE-005` | 交流量换算 | 电压/电流为 RMS；功率 `½Re(UI*)`；相角单位/小数位符合注册表 |
| `IT-SCENE-006` | 结构提交后立即补发快照 | 不等待 100 ms；新表版本与新快照同时/紧邻到达 |
| `IT-SCENE-007` | 数值/状态操作后 | 表版本不变；下一发快照值更新 |
| `IT-SCENE-008` | `finish_edits` 失败期间 | 旧表保留；已删对象的行取 0；新增对象无行；模型增量照发；`Snapshot` 仍用旧表版本 |
| `IT-SCENE-009` | 撤销/重做后的行 | 同一 `ObjId` 行恢复；删除对象行消失；行区间重建但值正确 |
| `IT-SCENE-010` | 打开文件后的行 | 按新 `ObjId` 重建；行集合与存档前语义相同；旧编号行不再可见 |
| `IT-SCENE-011` | 线路组成员电流 | `Mutual` 组每条线路取所属组串联网络端口 `k` 的组电流，`Resistive` 组取该成员电阻的支路电流；方向按规范方向；与 core 快照逐项一致 |
| `IT-SCENE-012` | 元件汇总与派生量 | `Derived`/`Aggregate` 程序按注册表求值（负载率、总加）；`ObjectCount`/`Aggregate` 统计全网，不按站聚合；结果与逐量计算一致 |
| `IT-SCENE-013` | 系统量 | 频率、总发电/总负荷/总损耗、极值、计数与 core `StateInfo` + 聚合一致 |
| `IT-SCENE-014` | 参数/状态不进表 | 表中没有参数/状态行；它们只在模型增量里同步 |
| `IT-SCENE-015` | 空世界/菜单 | 表为空或只有系统行；快照长度匹配；无 panic |
| `IT-SCENE-016` | 50000 行快照 | 编码/解码在预算内；值缓冲复用；10 Hz 不分配增长（release） |
| `IT-SCENE-017` | 表-快照版本异常 | 旧快照被丢弃；表丢失触发 `RequestResync`；行数不符按协议错误处理 |
| `IT-SCENE-018` | `MetricSource` 解析 | 每条进入显示表的度量都能解析为访问器；规则专用的 `State`/`PinConnected`/`ObjectCount` 在规则上下文解析；引用不存在的网络/部件/参数在启动校验期拒绝 |

### 告警、诊断、日志、统计与目标 `IT-ALARM`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-ALARM-001` | 电压上/下限：0.4 kV（+7%/−10%）、10 kV（±7%）、35/110/220/500 kV（±10%） | 等于边界不告警；超过/低于才告警；级别按规则；按额定电压查表 |
| `IT-ALARM-002` | 频率 49.8/50.2 Hz 边界 | 内不告警，外告警；持续时 id 稳定 |
| `IT-ALARM-003` | 负载率 80%/100% 边界（线路、变压器、母线） | <80 无；80 ≤ x < 100 黄；≥100 红；不自动跳闸 |
| `IT-ALARM-004` | 未接线端子、线路末端悬空 | 由 `AlarmSubject::Pin` + `PinConnected` 规则判定；接线后消失；同一对象只显示最高级 |
| `IT-ALARM-005` | 无接地 | `System` 规则用 `ObjectCount`（`grounding` 标签）判定全网接地网元件数为 0；信息/警告级提示；不阻止运行；加接地网后消失 |
| `IT-ALARM-006` | 负荷未取电 | 按元件定义（`GroupBy::ElementDef`）聚合成一条「未取电 N 户」；计数 = 逐栋求和；不逐栋发 |
| `IT-ALARM-007` | 告警去重与生命周期 | 条件持续时同一 id、`since` 不变；消失即删；再次出现得到同一 id（id 只由 `(code, 主体集合)` 决定）、`since` 为新出现时刻 |
| `IT-ALARM-008` | 告警主体与参数 | `subjects` 是 `ObjId`；`params` 是数字；`text_key` 可在注册表解析 |
| `IT-ALARM-009` | core 诊断映射 | 诊断里的 core 句柄经反查表映射到元件/线路/引脚；找不到时保留文本；不误映射到新对象 |
| `IT-ALARM-010` | `finish_edits` 失败诊断 | `Diag` 带结构错误；`Ack` 带同码；对象高亮主体正确；`CoreInvalid` 状态 |
| `IT-ALARM-011` | 求解失败诊断 | 错误级告警；主体为问题区域；时间停；恢复后告警消失 |
| `IT-ALARM-012` | 日志 | 每次编辑/操作/存档/告警产生日志条目（时间、主体、结果）；顺序正确；不重复；打开文件后运行期日志清空 |
| `IT-ALARM-013` | 统计：每墙钟秒 | 总负荷/总出力/频率/极值/过载数/未取电户数；结构变化后沙盒计数重算一次 |
| `IT-ALARM-014` | 历史：每 10 刻一个样本 | 10 分钟范围请求返回正确点数；环形缓冲覆盖最旧；暂停时不新增 |
| `IT-ALARM-015` | 目标清单 | 规则就绪时完成；完成只记录不强制；`Objectives` 增量正确；随存档保存 |
| `IT-ALARM-016` | 阈值数据驱动 | `alternate_thresholds` 夹具下同一世界告警结果随表变化；main 无硬编码阈值 |
| `IT-ALARM-017` | 告警级别聚合 | 对象上最多一条最高级；列表按级别与时间排序；删除告警后徽标清除 |
| `IT-ALARM-018` | 告警风暴 | 1000 个负荷同时失电：按元件定义聚合后消息量有界；不卡 tick；id 稳定 |

### 消息协议与编解码 `IT-PROTO`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-PROTO-001` | main→render 全部消息各一条 | 编码→解码→再编码逐字节一致；字段顺序与 main 文档「消息字段」一致；字段值保留 |
| `IT-PROTO-002` | render→main 全部消息各一条 | 同上 |
| `IT-PROTO-003` | 字符串/列表/枚举/可选值边界 | 空串/最长串、0 项/超大 count、未知 tag、`None`/`Some` 正确 |
| `IT-PROTO-004` | 浮点：`-0.0`、极值、NaN、Inf | 编码侧拒绝 NaN/Inf（debug 断言、release 返回错误）；解码侧 NaN 按 0 + 协议警告；不 panic |
| `IT-PROTO-005` | 帧头：长度不足/超出、零长、未知 kind、未知 flags、`seq = 0` | 拒绝并计协议错误；不部分应用；不 panic |
| `IT-PROTO-006` | 超 16 MiB 单消息 | 记警告（软阈值），不截断；`WorldFull` 仍可送达 |
| `IT-PROTO-007` | `seq` 跳变/重复 | 跳变触发 `RequestResync`；重复按协议错误；顺序仍确定 |
| `IT-PROTO-008` | `WorldDelta` 版本：+1、跳号、重复、回退 | 只有 +1 接受；其余拒绝并请求重同步 |
| `IT-PROTO-009` | `WorldDelta` 整对象 `Add/Update` | `Update` 带完整对象；应用后镜像与模型一致；无半更新 |
| `IT-PROTO-010` | 增量先于新表 | 旧表继续服务；新增对象取不到值时按 0；`Table` 迟到不触发重同步 |
| `IT-PROTO-011` | 表/快照顺序：表先于快照、快照先到、表丢失 | 第一种正常；第二种丢弃；第三种请求重同步 |
| `IT-PROTO-012` | `WorldFull` 重同步 | 镜像整体替换；选择/派生缓存按新编号校验；地形缓存种子不变时复用 |
| `IT-PROTO-013` | 未知 `ElementDefId`/`MetricId`/`TileId`/`ObjKind` | 整条对象/消息拒绝；不猜测、不默认 0 |
| `IT-PROTO-014` | `Ack` 对账 | 每条 `Cmd`/`Ops` 恰好一个 `Ack`；`Ack.req` 等于该消息的 `req`，`cmd_index` 是批内 `ops` 下标；超时未到按同步错误处理 |
| `IT-PROTO-015` | `ObjRef` 种类不符 | `ObjKindMismatch`；不应用到错误竞技场 |
| `IT-PROTO-016` | `RegistryMeta` 表现子集 | 用 render 类型解码；无 `content` feature；含 schema/content、符号/地块类型/`MapSpec`/`MapPreset` 列表/挂点描述，不含 `StartupScene`；同一注册表重复编码字节相同 |
| `IT-PROTO-017` | 随机字节 fuzz 10 000 例 | 解码不 panic；错误有界；内存不爆炸 |
| `IT-PROTO-018` | 随机「形状合法、内容非法」消息 fuzz 5 000 例 | main 不 panic；错误码稳定；会话状态不乱 |
| `IT-PROTO-019` | 消息量预算 | `WorldDelta` 数百 B–数 KB；`Table` 数十–数百 KB；`Snapshot` 行数 × 4 B；`WorldFull` 线性 |
| `IT-PROTO-020` | `Fatal` 后行为 | 不再处理命令/操作；不重复发 `Fatal`；渲染停止发消息 |
| `IT-PROTO-021` | `RegistryMeta` 时机 | 启动一次；空工作区内容重载时重发；`Loaded` 中收到即协议错误；`WorldFull/Table/Snapshot` 与最近一次 meta 的 schema/content 配对 |

### 文件、存档、设置与存储 `IT-SAVE` / `IT-STOR`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-SAVE-001` | 空世界：`SaveAs → Close → Open → SaveAs` | 两次 `file.<id>` 字节相同；打开后空世界可编辑、可推进 |
| `IT-SAVE-002` | `save_corpus` 每个夹具状态往返（`SaveAs → Close → Open`） | 模型、core（含配置）、绑定、运行状态与 UI blob 逐位一致；运行期字段重置 |
| `IT-SAVE-003` | 运行中保存 → 关闭 → 重新打开续跑，对比另一实例原地续跑 | `sim_time`/core `t` 同源；该文档快照逐位相同 |
| `IT-SAVE-004` | 暂停中保存 | `paused`/`speed` 持久化；打开后仍暂停 |
| `IT-SAVE-005` | 求解失败中保存 | 成功（状态停在最后接受刻）；`solver` 是运行期状态不进文件，打开后为 `Ok` 并从 blob 的 `t` 继续；不重放失败步 |
| `IT-SAVE-006` | `CoreInvalid` 中保存 | 失败 `EditsPending`；提示先修复；不写坏档；旧档仍可读 |
| `IT-SAVE-007` | 有未提交编辑时 `to_bytes` | 失败 `EditsPending`；修复/提交后可存 |
| `IT-SAVE-008` | 同一状态保存两次 | 字节相同；与实例的 `DocId`/`FileId`/`ObjId` 基数无关 |
| `IT-SAVE-009` | 字节布局：按段单字节翻转（不重算 `digest`） | 每一段至少翻转一次，全部以 `SaveCorrupt` 拒绝（digest 在段解码之前，不做段内解释）；事务性不变，随后合法 `Open` 仍成功 |
| `IT-SAVE-010` | 截断/追加/超长 `core_len`/`ui_len`（不重算 `digest`；重算后长度仍不符） | 一律 `SaveCorrupt`；不读越界；不 panic |
| `IT-SAVE-011` | 头部版本/schema/content 不符（改字段后 `SaveCorruptor::reseal`） | 按字段给出 `SaveIncompatible`/`SaveKindMismatch` 并指出不符项；只关该标签页，工作区、注册表与 `Game.ids` 不动 |
| `IT-SAVE-012` | `ui_blob` | 空、1 B、1 MB 往返一致；main 不解释内容；打开后原样 `RestoreUi` |
| `IT-SAVE-013` | `ObjId` 与全局高水位 | 打开从 `Game.ids` 起重新发号；该文档旧编号 `UnknownObject`；新对象编号继续增长；撤销栈清空；跨文档/跨打开不复用 |
| `IT-SAVE-014` | 绑定表篡改（第 `IT-BIND-006` 的字段，改后 `reseal`） | `BindingInvalid`，整档失败、事务性；错误定位到单位/键；其它文档不受影响 |
| `IT-SAVE-015` | 绑定表 `world_version` 与模型不符（改后 `reseal`） | `BindingInvalid` 拒绝 |
| `IT-SAVE-016` | 线路组不存档、打开重识别 | 组键/成员数/模式与部件集合（`Mutual` 3 个、`Resistive` 等于成员数）和 `Binding` 一致；不一致整档失败 |
| `IT-SAVE-017` | `sim_time` 与 core `t` 不一致 | 以 core `t` 为准对齐 `sim_time`，记诊断；不崩溃 |
| `IT-SAVE-018` | `core_state` 损坏（翻转 core 段内部并 `reseal`，否则先被 digest 拦成 `SaveCorrupt`） | `World::restore` 失败 → `CoreRestoreFailed`；整档拒绝；只关该标签页 |
| `IT-SAVE-019` | 文件索引：`SaveAs` 新文件、覆盖保存、改名 | `files` 索引每次更新 `name`/`size`/`kind`；`next` 只前进；`FileId` 不变（改名）或新增（另存）；无重复条目 |
| `IT-SAVE-020` | `ListFiles` | 按 `FileId` 升序；只含索引条目；带类型/名称/大小；空工作区与有文档时都可用 |
| `IT-SAVE-021` | `DeleteFile` 存在/不存在 | 存在：先索引后数据，回执成功；不存在：`FileNotFound`（不做幂等删除）；列表与最近文件只在实际删除时更新 |
| `IT-SAVE-022` | 打开不存在的文件/已被删除的文件 | `FileNotFound`；不产生标签页；工作区不变 |
| `IT-SAVE-023` | 自动保存：5 分钟墙钟 | 只在已绑定文件、`Loaded`、无待提交编辑、非 `CoreInvalid` 时写回；失败只记日志、不打断；不改变绑定 |
| `IT-SAVE-024` | 自动保存跳过条件 | 未命名/有待提交编辑/`CoreInvalid`/有进行中写入时不写；下一次满足条件再写；每 tick 最多一份 |
| `IT-SAVE-025` | 设置键 `settings` | 全局 UI blob + main 小项（上次场景预设、最近文件）分段；不含默认仿真配置；与 `files`/`file.*` 互不影响 |
| `IT-SAVE-026` | `LoadSettings`/`Settings` 时序 | 启动先读设置再应用；`Settings` 每 2 s 节流；退出前一次；只影响全局设置与 `GameConfig.last_map` |
| `IT-SAVE-027` | 同一文档连续两次 `Save`；两个文档同时 `Save` | 同一文档第二个返回 `DocBusy`；不同文档互不阻塞；请求按 FIFO 完成；无半写 |
| `IT-SAVE-028` | 大世界文件 | 数 MB 量级；`export_state` 成功；保存/打开在允许的卡顿内；字节可复现 |
| `IT-SAVE-029` | 存储错误注入：`Quota`/`Unavailable`/`Io` | `FileResult` 对应错误；保存失败不产生坏档；打开失败只关标签页；可重试 |
| `IT-SAVE-030` | 退出时未完成的请求 | 写/删除落盘；读/列表丢弃；不产生完成事件；重进可读到 |
| `IT-SAVE-031` | `Close { save: true }` 与 `Quit` | 关闭先写后关；`Quit` 不写文件；有脏文档时 `Quit` 被拒，`force` 丢弃 |
| `IT-SAVE-032` | 关闭时保存失败 | `EditsPending`/`Quota`/`Unavailable` 时文档保留、显示错误、脏标记不变；不丢失编辑；随后可重试 |
| `IT-SAVE-033` | 多文档：A 保存、B 保存、A 打开旧文件 | 字节与索引各自正确；一个失败不影响另一个；`Workspace` 只更新对应文档 |
| `IT-SAVE-034` | 保存 epoch：提交写入期间继续编辑 | 成功完成后仍为脏；再次保存写入新状态；不丢编辑 |
| `IT-SAVE-035` | 同一文件被两个文档打开，分别保存 | 两次写都完整；后写覆盖；两个文档的字节各自可复现；读取得到完整旧/新版本，不出现半写 |
| `IT-STOR-001` | 每个被接受的请求恰好一个完成事件 | 无重复、无丢失；`OpId` 不复用 |
| `IT-STOR-002` | 完成不早于提交的下一 tick | 本 tick 提交、下 tick 可见；与真实后端一致 |
| `IT-STOR-003` | 完成顺序 = 提交顺序 | 跨键、乱序完成的后端下仍 FIFO 交付 |
| `IT-STOR-004` | 键规则 | `[a-z0-9._-]`、1–63 字节；`files`/`file.<id>`/`settings` 合法；非法键 `StorageInvalidKey`（lib 的 `InvalidKey`）；`..`/路径分隔符拒绝 |
| `IT-STOR-005` | 单键进程内原子 | 读只看到旧值或新值；不读半写 |
| `IT-STOR-006` | `list` 排序 | 字节序升序；原生与 web 一致；忽略临时文件；用于启动时孤儿自检 |
| `IT-STOR-007` | 存储不可用时启动 | 不阻止启动；进入空工作区；`ListFiles`/`Open`/`Save` 以 `Unavailable` 完成；新建文件仍可玩；退出不损坏任何东西 |
| `IT-STOR-008` | 空值 vs `None` | `Some(空字节)` 与 `None` 可区分；打开把空字节当损坏档拒绝 |

## 用例清单（四）：规模、边界与健壮性

### 性能与资源 `IT-PERF`（`#[ignore]`，nightly）

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-PERF-001` | `scale(3000 元件, 2000 负荷)` 建世界 + 1× 运行 60 s | 记录单 tick 耗时 p99 与仿真耗时 p99（release，参考机），与基线比较后打印差值；**超目标只告警、不失败** |
| `IT-PERF-002` | 600× 高流速 | 刻数由 `dt` 序列与 `speed` 决定、完整推进（不截断）；`achieved_speed` 如实；快照仍 10 Hz；tick 耗时只记录 |
| `IT-PERF-003` | 50000 行表 + 快照 | 建表/编码在预算内；每帧无堆增长（release，独立进程 + 全局分配计数，`--test-threads=1`） |
| `IT-PERF-004` | 大世界存档/打开文件 | 数 MB；时间记录；往返字节相同 |
| `IT-PERF-005` | 10000 次放置/删除循环 | 竞技场占用回到基线；`next_obj` 单调；无内存增长趋势 |
| `IT-PERF-006` | 计划缓存 | 条目数 = 不同 `(ElementDefId, dims)` 组合；不随实例增长；哈希变化清空 |
| `IT-PERF-007` | 256 次 / tick 注入刷新 | 2000 个脏负荷在 8 tick 内全部刷新；无饥饿；顺序按 `(sim_time, Id<Element>, prim, sub)` 升序、跨 tick 不重复不跳过；同一 `dt` 序列重跑得到相同刷新顺序 |
| `IT-PERF-008` | `compact` | 空洞 > 1/4、暂停、无待提交时触发；`Remap` 全量重写；语义不变 |
| `IT-PERF-009` | 64 相 × 128 端口 × 64 挂点元件定义 | 计划展开与装配近线性；无预分配巨表；时间上限防二次方 |
| `IT-PERF-010` | 单 tick 10 000 条消息 | 全部拷入 `link.inbox`；按预算消费，剩余顺延到下一 tick；`Cmd`/`Ops` 批不拆分；除 `TerrainRequest` 外不丢、不乱序；不 panic（`INV-PROTO-12`） |
| `IT-PERF-011` | 1000 个地形块请求 | 每 tick 有界；缓存复用；不阻塞仿真推进 |
| `IT-PERF-012` | 长时间运行 1 h 仿真 | 历史/告警/日志/统计有界；无累积泄漏；确定性不漂移 |

### 健壮性与不 panic `IT-ROBUST`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-ROBUST-001` | 每条命令用 `i32::MIN/MAX` 坐标、`u64::MAX` 编号、`u16::MAX` 索引、空字符串、1 MB 字符串 | 一律按对应校验码拒绝（坐标 → `CoordinateOutOfRange`、名字 → `NameInvalid`、编号 → `UnknownObject` 等）；不 panic；不越界；不留下部分对象 |
| `IT-ROBUST-002` | NaN/Inf 出现在参数/状态/坐标/路由 | 按字段拒绝该条（`ParamNotFinite`/`FootprintInvalid` 等）；不污染模型 |
| `IT-ROBUST-003` | 空列表/空批命令/空 `route`/空 `members`/空 `new_file` 字段 | 空 `Cmd`/`Ops` 批 → `BadRequest`；`SetGroup` 空成员 = 空操作成功；`MakeBundle` 去重后为空 → `BadRequest`；空 `route` = 两引脚直线段；不 panic；`Ack` 正常 |
| `IT-ROBUST-004` | 10 000 条消息一次性灌入 | 进 `link.inbox` 后跨多个 tick 消费；不丢失、不乱序；不 OOM；会话状态不乱（`INV-PROTO-12`） |
| `IT-ROBUST-005` | 重复/乱序/回绕的请求号与序号 | 请求号 `u32::MAX` 后回绕到 1（不回到 0）；重复/乱序的请求号一律 `BadRequest` 拒绝（不忽略）、不串批、不把结果给错请求 |
| `IT-ROBUST-006` | 未知错误码/新增枚举变体的解码 | 拒绝并计协议错误；不 panic |
| `IT-ROBUST-007` | 空世界/空注册表子集/无场景预设 | 空内容合法：可进入 `空工作区`；没有 `MapPreset` 时 `New` 以 `UnknownMapPreset` 拒绝、`Load` 仍可用；不崩溃 |
| `IT-ROBUST-008` | 32 位/wasm 指针与 `usize` 假设 | `cargo build --target wasm32-unknown-unknown` 通过；无平台类型泄漏 |
| `IT-ROBUST-009` | 所有错误路径 | 每个失败结果都是「错误码」表里的 `ErrorCode`；文本键 `err.*` 存在；无 unwrap/expect 触发 panic |
| `IT-ROBUST-010`（长跑） | fuzz 随机命令序列 4096 seed × 1000 步 | oracle 每步通过；失败可收缩；无 panic |
| `IT-ROBUST-011` | 极端 `dt` 序列（0、1e-9、10、负、`NaN`）交替 | 负值与 `NaN` 按 0、超过 `MAX_TICK_DT` 按 0.25 s；时间记账不溢出；`sim_time` 单调不减；刻数确定、可复现；不 panic |
| `IT-ROBUST-012` | 对象编号回绕（`next_obj` 构造到 `u64::MAX` 附近） | 新对象创建以 `IdExhausted` 拒绝；不回绕、不复用；已存在对象仍可编辑/撤销/存档 |

### 随机编辑序列 `IT-RAND`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-RAND-001` | 固定 seed 0–63，每 seed 200 步合法形状操作 | 每步 oracle 通过；最终装配等价 |
| `IT-RAND-002` | 同一 seed 混入 10% 越界参数 | 越界命令被拒；后续操作仍作用于正确模型；无 panic |
| `IT-RAND-003` | 失败序列前缀减半 + 单步最小化 | 收缩后仍复现，且打印成可编译的 `Scenario` 代码 |
| `IT-RAND-004` | 随机序列中穿插撤销/重做 | 撤销/重做后的模型与另一条「只做净效果」的序列一致 |
| `IT-RAND-005` | 随机序列包含运行操作（开关/分接头/流速） | 不产生撤销项；仿真不崩；时间语义正确 |
| `IT-RAND-006` | 同一 seed 在两个实例上重放 | 归一化轨迹与存档字节相同 |
| `IT-RAND-007` | `#[ignore]` 长跑：4096 seed × 1000 步 | nightly 通过；内存/竞技场有界 |
| `IT-RAND-008` | 随机切换 `baseline`/`extended`/`stress` 夹具（按内容可用的元件定义） | 跨内容夹具的用例各自通过；不依赖元件定义键名 |

### crate 边界与工程门禁 `IT-BND`

| ID | 场景 | 期望 |
|:--|:--|:--|
| `IT-BND-001` | `ccineud-main` 依赖 | 只依赖 `ccineud-core`/`ccineud-common`/`ccineud-lib`/`ccineud-util`；不依赖 render；不引用窗口/绘制/输入/音频/文件/线程/系统时钟 |
| `IT-BND-002` | `ccineud-testkit` 依赖 | 独立 workspace 成员、`publish = false`；产品 crate 的 normal/build 依赖不出现它；不形成依赖环 |
| `IT-BND-003` | 内容边界 grep 门禁 | main 源码不含元件/地块/建筑/符号具体种类名（白名单：键名常量只出现在测试夹具与内容包）；新增内容只改 `content` |
| `IT-BND-004` | 禁用特性 grep 门禁 | main 与 testkit 不含 `Rc`/`Arc`/`Cell`/`RefCell`/`UnsafeCell`/`unsafe`（`#[forbid(unsafe_code)]`） |
| `IT-BND-005` | wasm 构建 | `cargo build -p ccineud-main --target wasm32-unknown-unknown` 通过；测试 harness 不进入 wasm 产物 |
| `IT-BND-006` | 依赖方向 | `cargo tree` 无环；`common` 不依赖 main/render；`lib` 不依赖 main/render/common |
| `IT-BND-007` | 公开 API 面 | 产品 API = 构造面（`Game::new()`/`Game::with_env(GameEnv)`、`MainHandler`、`ContentSource`）+ 只读查询面（`Game::workspace/documents/document/session/registry/app_mode`、`GameSession::world/registry`、`GameWorld` getter 族）；只读 getter 全部 `&self`、不对外提供 `&mut GameWorld`，也不暴露 `core::Config`（其 `init` 带 core 句柄）；testkit 的原始借用、派生报告与注入只在 `testkit` feature 下可见，不另设 `new(registry, config)` |
| `IT-BND-008` | 文档一致性 | 本文每条用例编号都有对应测试函数；`cargo test` 列表与「编号与文件」的前缀一致 |

## 端到端验收场景 `E2E`

E2E 用例全部跑在 `Harness` 上，并复用「通用后置模板 `POST`」。每个场景都要额外断言：**同脚本重跑轨迹一致**、**文件保存/打开往返后继续一致**。

### `E2E-001` 首版验收链路（`features.md` 的「验收场景」）

步骤与断言：

1. 启动进入空工作区，再 `New`：选择「江湾·空地」场景预设、06:00、负荷水平 1.0；断言出现一个未命名标签页；
2. 建 220 kV 发电站：发电机、升压变、母线、出线断路器、厂用负荷、接地网逐个 `Place`，厂站外观（围墙、道路、主控楼）用普通元件与地图物手工摆放；断言元件数、端口数、接地网元件存在、世界里没有任何站址容器；
3. 架 220 kV 架空线到 220/110/10 kV 变电站侧（三绕组变、母线、进出线断路器、无功补偿、接地网）；断言线路长度非零、组 n=1、两端引脚锚点在地图上有位置；
4. 从变电站送两条 10 kV 线路到两个负荷区，各若干居民楼与低压网络；断言 3 相线路组识别（若用三相工具）、同 `group_id` 的元件画在一个框里、居民楼 `load` 标签与端口；
5. 合闸（发电机出口、线路断路器、配变高压侧、低压馈线）；推进 10 s 仿真；
6. 断言：所有居民楼端口电压在限值内、负荷电流非零、主要设备负载率 < 80%、频率 49.8–50.2 Hz、无错误级告警；
7. 调分接头或投电容器，把一处电压偏差调回限值；断言操作不进撤销栈、告警消失；
8. 分合一条馈线断路器，断言负荷端电压/电流/告警变化、无结构错误、欧拉窗口请求；
9. `SaveAs("首版验收")` → 关闭标签页 → 起始页 `Open` 重新进入；断言世界、时间、表与保存前一致（告警/历史是运行期状态，打开文件后按规则重算并收敛到等价集合），继续推进 10 s 与原地一致；
10. 在起始页断言文件列表里有「首版验收」，最近文件包含它；`Quit` 时无脏文档，直接退出。

### `E2E-002` 三相配电台区

发电机 → GSU → 3 条 220 kV 同塔线路（组 n=3）→ 变电站 → 10 kV 三相馈线 → 3 个台区（Dyn11 配变）→ 低压母线 → 居民楼。断言：

- 组 n=3 的 `Mutual` 装配（长度 ≥ `mutual_min_km`）：3 只 core 元件、6/4/4 端子、矩阵正定；
- 配变低压侧 4 线（3 相 + 中性点）接线正确，中性点接地方式生效；
- 每栋居民楼取电比例 > 0，未取电告警不出现；
- 系统功率平衡在容差内；
- 保存 → 关闭 → 打开后组重新识别一致。

### `E2E-003` 双回共塔（6 相）

一座塔 6 个挂点、两组三相、两端元件不同。断言：

- 两组各 n=3，不合并为 6；
- 两组的 `route` 都引用同一塔的不同挂点；
- 移动/旋转塔后两条线路长度都更新；识别键（`route_key`）不含塔位，所以移动/旋转都不拆组、不并组，只有组长度折线 $\ell$ 与矩阵变化；
- 删除塔后两组都摘除该路由节点、长度重算，组键/成员按新骨架重新识别；撤销恢复。

### `E2E-004` 内容扩展（零引擎改动）

`extended` 夹具：新增避雷器、新塔型（64 挂点）、新地块类型、新地图物、新符号、新地图模型/端子锚点、新度量/规则、新场景预设。断言：

- 启动校验通过、`content` 哈希不同；
- 放置、接线、架线、仿真、告警、显示表、保存、打开文件、`RegistryMeta` 解码全部可用；
- 关闭全部文档回到空工作区，`ReloadContent` 切回 `baseline` 时重发 `RegistryMeta`；旧 `extended` 文件打开被拒绝（内容不符）；
- main/render 源码无改动（以 `IT-BND-003` 配合）。

### `E2E-005` 故障与恢复

`CoreInvalid` → 修结构 → 恢复 → 保存成功；求解失败 → 编辑 → 自动重试 → 恢复；文件损坏 → 打开失败且只关该标签页；存储 `Quota` → 手动保存失败 → 另存到新名字成功；`Close { save: true }` 失败 → 文档保留 → 修复后保存；`Quit` 有脏文档 → 被拒 → 保存全部 → 退出。断言：状态机、时间、告警、日志、表版本、标签页集合与工作区状态全部正确。

### `E2E-006` 六种场景预设

在起始页 `New` 六个 `MapPreset`（两张地形 × 空地/种子/示例；每个预设自带地形与起始场景），每种各跑 60 s 仿真后关闭再开下一种（空地可能无电源，允许电压为零）：

- 种子电网/示例电网：对象数、线路数、拓扑、初始告警与 `MapPreset.startup` 的声明一致；
- 空地：只有城镇与居民楼对象，无电气对象；
- 全部可保存、关闭、从起始页打开、继续；同一 `MapSpec` + seed 则地形一致；跨文档 `ObjId` 不复用。

### `E2E-007` 时间、流速与暂停

单文档 1× → 10× → 60× → 600× → 暂停 → 编辑 → 恢复：断言 `sim_time` 与墙钟关系、快照 10 Hz、统计 1 Hz、暂停编辑生效、恢复后连续。

### `E2E-008` 多文件标签页

打开三个文件（不同场景预设），同时推进 60 s：

- 三个标签页都在、激活项正确；三个文档的 `sim_time` 都前进；
- 切换标签页立即显示对应世界与快照，相机/选择独立；后台文档不构建场景；
- 在 A 编辑、B 暂停、C 调速度，互不影响；关闭 B 后 A/C 继续，激活项顺延；
- 在 A 保存、C 另存，文件列表与 `files` 索引正确；退出时保存全部/不保存/取消三条路径都符合预期；
- 同一脚本重跑，三个文档的最终字节与 `sim_time` 逐位一致。

## 操作覆盖矩阵

下表把 [`features.md`](features.md) 与 [`ccineud-render.md`](ccineud-render.md) 里的每个游戏操作映射到协议命令与用例组。**render 本地动作**（相机、选择、面板、LOD、提示、声音）不产生协议消息，只列边界。

### 编辑操作

| 游戏操作 | 命令/消息 | 用例组 |
|:--|:--|:--|
| 放置元件（电气设备 / 居民楼） | `Place`（`Role::Element`，`map` 与 `diagram` 都必填） | `IT-PLACE-001..007/011..021` |
| 放置结构元件（杆塔） | `Place`（无端口与原语，`diagram = None`） | `IT-PLACE-008/009`、`IT-LINE-025/026` |
| 放置地图物 | `Place`（`Role::Prop`，只有 `map`） | `IT-PLACE-010` |
| 移动/旋转元件（单线图） | `MoveDiagram` | `IT-MOVE-001/002/009` |
| 移动/旋转元件（地图） | `MoveMap` | `IT-MOVE-003/004/005/006`、`IT-MAP-011/012` |
| 拖动端子位置 | 首版不支持：`Pin.frame` 随 `MoveDiagram`/旋转按元件定义的端口布局重算 | `IT-WIRE-017` |
| 铺地 | `SetMapEdit` | `IT-MAP-004..008` |
| 拆房 / 删装饰 | `Remove` | `IT-MOVE-001..` |
| 画单导线线路（地图或单线图） | `DrawLine`（`a`/`b` 是引脚） | `IT-LINE-001..008`、`IT-WIRE-020` |
| 画三相线路 / 自动立塔 | `Place` × N + `DrawLine` × 3 | `IT-LINE-009/028` |
| 调整线路路径 / 挂点 | `SetLineRoute` | `IT-LINE-018..020` |
| 改接线路两端 | `SetLineEnds` | `IT-LINE-021/022` |
| 改导体型号 / 高级参数 | `SetLineParams` | `IT-LINE-007`、`IT-ATTR-008/009` |
| 删除线路 | `RemoveLine` | `IT-REMOVE-005/006`、`IT-LINE-023/024` |
| 加/删抽头 | `AddTap`/`RemoveTap` | `IT-WIRE-001..003` |
| 改元件参数（容量/变比/阻抗/户数/曲线） | `SetParams` | `IT-ATTR-003..007` |
| 设置单线图分组框 | `SetGroup` | `IT-ATTR-010/011`、`IT-PLACE-013` |
| 改名 | `Rename` | `IT-ATTR-001/002` |
| 成组 / 拆组 / 展开 | `MakeBundle`/`DissolveBundle`/`SetBundleExpanded` | `IT-BUNDLE-001..010` |
| 框选复制 / 粘贴 | `CopySelection`/`Paste` | `IT-CLIP-001..012` |
| 撤销 / 重做 | `Undo`/`Redo` | `IT-UNDO-001..018` |

### 运行操作

| 游戏操作 | 命令/消息 | 用例组 |
|:--|:--|:--|
| 断路器分/合（单线图、地图近景） | `SetState` | `IT-OPS-001/009` |
| 隔离开关分/合 | `SetState` | `IT-OPS-002` |
| 接地开关分/合 | `SetState` | `IT-OPS-003` |
| 分接头调整 | `SetState` | `IT-OPS-006` |
| 发电机接入/退出/出力/励磁 | `SetState` | `IT-OPS-004` |
| 电容器/电抗器投切 | `SetState` | `IT-OPS-005` |
| 暂停/继续 | `SetPaused` | `IT-OPS-011` |
| 流速 1/10/60/600 | `SetSpeed` | `IT-OPS-010/013/014` |
| 负荷水平 0.5–2.0 | `SetLoadLevel` | `IT-OPS-012` |

### 会话、文件与查询

| 游戏操作 | 命令/消息 | 用例组 |
|:--|:--|:--|
| 新建文件（场景预设/负荷/时刻） | `FileCmd::New` → `Loading` | `IT-DOC-001/002`、`E2E-006` |
| 打开文件 | `FileCmd::Open` → `Loading` | `IT-DOC-003/005`、`IT-SAVE-001..018` |
| 切换标签页 | `FileCmd::Activate` + `Workspace` | `IT-DOC-012/013`、`E2E-008` |
| 关闭标签页（保存/丢弃） | `FileCmd::Close` | `IT-DOC-007/008/009`、`IT-FILE-022` |
| 保存 / 另存为 | `FileCmd::Save` / `SaveAs` | `IT-FILE-001/002/003/011`、`IT-SAVE-027/034` |
| 文件列表 / 删除 / 改名 | `FileCmd::ListFiles` / `DeleteFile` / `RenameFile` | `IT-FILE-006/007/014`、`IT-SAVE-019/020/021` |
| 退出（含脏文档确认） | `FileCmd::Quit` | `IT-FILE-008`、`IT-SESS-010` |
| 空工作区内容刷新 | `FileCmd::ReloadContent` + `RegistryMeta` | `IT-SESS-008`、`IT-REG-021/022` |
| 视口移动取地形 | `TerrainRequest` → `Terrain` | `IT-MAP-001..003`、`IT-PERF-011` |
| 打开统计面板 | `RequestHistory` → `History` | `IT-ALARM-014` |
| 文档 UI 状态 | `DocUi` → 文件 `ui_blob` / `RestoreUi` | `IT-DOC-020`、`IT-SAVE-012` |
| 全局设置 | `SaveSettings` / `LoadSettings` | `IT-SAVE-025/026` |
| 序号跳变/版本不符 | `RequestResync { doc }` | `IT-DOC-018/019`、`IT-PROTO-012` |
| 首次帧 | `Ready` | `IT-SESS-001/002` |
| 长操作进度 | `Busy`（每文档 `Loading`） | `IT-DOC-001/011` |

### 消息覆盖

每条消息至少被下列用例之一覆盖（编解码往返统一由 `IT-PROTO-001/002` 覆盖，这里只列语义用例）：

| 消息 | 方向 | 覆盖用例 |
|:--|:--|:--|
| `Welcome` | main→render | `IT-SESS-001/003`、`IT-PROTO-001` |
| `RegistryMeta` | main→render | `IT-SESS-001/008`、`IT-REG-013`、`IT-PROTO-016/021` |
| `Workspace` | main→render | `IT-DOC-004/007/009/017`、`IT-FILE-001/019` |
| `SessionState` | main→render | `IT-DOC-003/006/012/015`、`IT-SESS-002/009`、`INV-PROTO-06` |
| `Busy` | main→render | `IT-DOC-001/011` |
| `WorldFull` | main→render | `IT-DOC-003/018`、`IT-PROTO-012` |
| `WorldDelta` | main→render | `IT-PLACE-017`、`IT-OPS-001`、`IT-PROTO-008/009/010` |
| `Table` | main→render | `IT-SCENE-003/006/008`、`IT-PROTO-010/011` |
| `Snapshot` | main→render | `IT-SCENE-002/003/017`、`IT-DOC-012/013`、`IT-PROTO-011` |
| `SimStatus` | main→render | `IT-OPS-010/013/018`、`IT-DOC-012/014` |
| `DocStatus` | main→render | `IT-DOC-013/014/016` |
| `Terrain` | main→render | `IT-MAP-001/002/003/004` |
| `Diag` | main→render | `IT-ALARM-009/010`、`IT-OPS-020` |
| `Alarms` | main→render | `IT-ALARM-007/012/017`、`IT-DOC-013` |
| `Stats` | main→render | `IT-ALARM-013`、`IT-PERF-001` |
| `History` | main→render | `IT-ALARM-014` |
| `Log` | main→render | `IT-ALARM-012` |
| `Objectives` | main→render | `IT-ALARM-015` |
| `FileList` | main→render | `IT-FILE-006`、`IT-SAVE-020` |
| `FileResult` | main→render | `IT-FILE-001..022`、`IT-SAVE-027..035` |
| `Settings`（全局设置回发） | main→render | `IT-SAVE-025/026` |
| `RestoreUi` | main→render | `IT-SAVE-002/012`、`IT-DOC-020` |
| `Ack` | main→render | `IT-PROTO-014`、`IT-PLACE-017`、`NEG-01..14` |
| `Fatal` | main→render | `IT-SESS-005/006/009`、`IT-PROTO-020` |
| `Ready` | render→main | `IT-SESS-001/002/003` |
| `FileCmd`（New/Open/Activate/Close/Save/SaveAs/ListFiles/DeleteFile/RenameFile/ReloadContent/Quit） | render→main | `IT-DOC-001..021`、`IT-FILE-001..022`、`IT-SESS-008/010` |
| `Cmd` | render→main | `IT-PROTO-002/014`、`IT-PLACE-001` |
| `Ops` | render→main | `IT-PROTO-002/014`、`IT-OPS-001/022` |
| `TerrainRequest` | render→main | `IT-MAP-001/002/003` |
| `RequestHistory` | render→main | `IT-ALARM-014` |
| `DocUi` | render→main | `IT-DOC-020`、`IT-SAVE-012` |
| `SaveSettings` | render→main | `IT-SAVE-025/026` |
| `LoadSettings` | render→main | `IT-SAVE-026` |
| `RequestResync` | render→main | `IT-DOC-018/019` |

### 覆盖检查规则

CI 跑 `IT-BND-008`：解析本文表格中所有 `IT-*` 编号，与测试二进制里的测试函数名集合双向比对；缺函数或函数无编号即失败。新增 `CmdOp`/`RuntimeOp`/消息变体时，必须同时在本矩阵、「消息覆盖」与用例表中加行，否则评审不通过。已从协议删除的命令（`MoveSite`/`SetSiteFrame`/`SetSiteLayout`/`SetSubBox`/`RemoveSubBox`/`AddWire`/`RemoveWire`/`SetLineAttach`）不得在本文与源码里出现，一并纳入 `IT-BND-003` 的源码 grep 门禁。

## 执行策略、目录与 CI

### 目录

```
ccineud-testkit/
  Cargo.toml                 # publish = false; dev-only
  src/
    lib.rs
    fixture.rs               # Fixture 与内容夹具
    scenario.rs              # 世界构造 DSL 与标准场景
    driver.rs                # Harness、VirtualClock、Sim
    peer.rs                  # Peer、Mirror、Pending、协议对账
    storage.rs               # MemStorage 适配与损坏注入
    oracle.rs                # INV-* 全量检查
    trace.rs                 # Trace、摘要、golden
    rng.rs                   # splitmix64 与随机序列
    corrupt.rs               # SaveCorruptor
    assert.rs                # 断言宏与失败打印
  tests/
    it_session.rs  it_registry.rs  it_map.rs  it_place_remove.rs
    it_move.rs  it_attr.rs  it_wire.rs  it_line.rs  it_geo.rs
    it_bundle.rs  it_clipboard.rs  it_undo.rs  it_ops.rs
    it_assembly.rs  it_scene.rs  it_alarm.rs  it_proto.rs
    it_save.rs  it_storage.rs  it_perf.rs  it_robust.rs
    it_random.rs  it_boundary.rs
    e2e_acceptance.rs  e2e_three_phase.rs  e2e_double_circuit.rs
    e2e_content.rs  e2e_recovery.rs  e2e_start_maps.rs  e2e_time.rs
    golden/                  # Trace::dump 的文本 golden
  data/
    corrupt/                 # 固定损坏档样本（可选，主要由 SaveCorruptor 生成）
```

根 `Cargo.toml` 的 `workspace.members` 增加 `ccineud-testkit`，`default-members` 不变；它只被测试目标使用，不进入 `dist/` 与 wasm 产物。

### 命令

```bash
# 日常（PR）：全部集成测试；长跑/性能用例标了 #[ignore]，默认不跑
cargo test -p ccineud-testkit

# 单组
cargo test -p ccineud-testkit --test it_line
cargo test -p ccineud-testkit it_line_009

# golden 更新（必须单独提交并 review diff）
UPDATE_GOLDEN=1 cargo test -p ccineud-testkit --test it_line

# 随机序列（固定 seed 集）
cargo test -p ccineud-testkit --test it_random
CCINEUD_FUZZ_SEEDS=0..4096 cargo test -p ccineud-testkit --test it_random -- --ignored --nocapture

# 性能与长跑（nightly，release）
cargo test -p ccineud-testkit --release --test it_perf -- --ignored --nocapture

# 工程门禁
cargo clippy --workspace --all-targets --all-features
cargo build -p ccineud-main --target wasm32-unknown-unknown
cargo test --workspace
```

### CI 阶段

| 阶段 | 内容 | 触发 |
|:--|:--|:--|
| `check` | fmt、clippy、`IT-BND-*` 静态门禁、wasm 构建 | 每个 PR |
| `test-fast` | 全部 `it_*`（`#[ignore]` 的长跑/性能默认不跑）、golden 比对 | 每个 PR |
| `test-random` | 固定 64 seed × 200 步 | 每个 PR |
| `test-nightly` | 4096 seed 长跑、perf、1 h 仿真、大世界存档 | 每日 |
| `test-release` | release 下零分配与预算断言 | 每周/发布前 |

失败处理：打印用例编号、seed、命令序列、最近 20 条消息、`DebugSummary`、`Trace::dump()` 尾部；随机失败必须能收缩成最小序列并加入回归用例。

### 测试隔离与并行

- 每个测试拥有独立 `Fixture`、`Harness`、内存存储与进程内无全局可变状态；`cargo test` 默认并行安全。
- 静态只读夹具模板允许缓存；每个 `Harness` 仍从模板得到自己的 `Registry`（重建或按值复制），测试不得共享同一个 `Registry` 实例。
- 性能/内存测量用例使用 `--test-threads=1` 或独立进程（`#[ignore]` + CI 单跑），避免相互干扰。
- 测试超时：默认用例 10 s，随机/长跑 120 s；超时视为失败并打印当前步骤。

## 对其它 crate 的测试钩子要求

### `ccineud-lib`

lib 的钩子全部落在 `headless` 特性下的空后端 `Headless` 上：给空后端补「可注入的时间、可直接读写的内存存档、可注入的故障、可观察的完成顺序与退出冲刷」。产品的 `Platform`/`MainLoop`/`Storage`、`FrameCtx`/`MainCtx` 的字段、消息与存档协议、tick 的投递时序都不变，真实后端仍用单调时钟、IndexedDB 与 I/O 线程；这些钩子只扩展空后端，**不构成架构变更**。实现时若发现必须改产品路径（例如给 `MainLoop` 也加时钟或存储访问），先停下来改本节并向架构确认，不得在 lib 里另写一套语义。

lib 文档的「空后端」小节已按本节同步接口形状与语义；两处冲突时以更严格者为准，并在实现时回写两侧。

| 钩子 | 内容 | 用途 | 优先级 |
|:--|:--|:--|:--|
| `set_clock(time, dt)` / `clock()` | 注入下一次 `frame`/`tick` 的 `time`/`dt`（`f64`/`f32`）；不钳制、不自动推进、不读系统时钟 | 全部时间、流速、暂停、预算用例 | P0，阻塞 L2 |
| `storage() -> StorageView` | 内存存档只读访问：`get(key) -> Option<&[u8]>`、`entries() -> Vec<EntryInfo>` | 存档字节比较、损坏档构造、列表与往返断言 | P0 |
| `storage_mut() -> StorageMut` | 内存存档直写：`inject(key, bytes) -> Result<(), StorageError>`，只在两次 tick 之间调用 | 打开文件前注入任意字节（含损坏档、空值） | P0 |
| `fail_next_storage(err)` | 下一个被接受的请求以 `Quota`/`Unavailable`/`Io` 完成；请求仍被接受、完成仍恰一次且仍在下一 tick | 失败路径与可重试性 | P0 |
| `fail_storage(fault, err)` / `clear_storage_faults()` | 按 `StorageFault { kind, key_prefix }` 持续匹配；只改完成结果，不改提交校验与键规则 | 只让 `file.` 前缀的写失败、只让 `list` 不可用等定向故障 | P0 |
| `set_completion_order(CompletionOrder)` | 改变后端**通知完成**的顺序（默认 `Fifo`；`Reverse` 为确定性倒序），执行与可见性仍严格按提交顺序；交付顺序始终按提交顺序 | `IT-STOR-003` 的乱序完成后端 | P1 |
| `storage_trace()` / `take_storage_trace()` | `(tick, OpId, kind, key, phase)` 的提交/完成/交付/丢弃日志；`take_*` 取走并清空 | FIFO、恰好一次、下一 tick、退出丢弃的显式断言 | P1 |
| 退出后只读查询 | `tick` 返回 `Exit` 后写/删除已落盘，未交付的完成事件被丢弃；之后只能读 `storage()`/`storage_trace()`/`frames()`/`to_*`/`clock()` | `IT-FILE-008`、`IT-SESS-010`、`IT-SAVE-030/032/033` | P1 |

#### 虚拟时钟

```rust
impl Headless {
    fn set_clock(&mut self, time: f64, dt: f32);
    fn clock(&self) -> (f64, f32);
    fn tick_index(&self) -> u64;
}
```

- `frame` 与 `tick` 都从最近一次 `set_clock` 取值填 `FrameCtx.time/dt` 与 `MainCtx.time/dt`；`tick` 不自行累加时间，由 harness 每次推进前显式设定，`run_wall`/`run_sim` 才能自由选择步长。
- 原样传递：`dt = 0`、负值、极大值、`NaN`/`Inf` 都不得被空后端钳制、取整或拒绝；钳制、暂停与失败步由 main 处理，lib 只负责搬运。这是 `IT-OPS-010` 能测「lib 未钳制时的防御路径」的前提。
- `tick_index` 从 0 开始、每次 `tick` 加一（`frame` 不计），`StorageTraceEntry.tick` 用它；断言只看相对关系（`Delivered.tick > Submitted.tick`、同一 tick 内的顺序），不依赖它与 `VirtualClock.tick` 的绝对起点。
- 空后端不得调用 `Instant::now`、`std::time` 或 sleep；测试超时由测试框架负责，不在 lib 里造时间。`Headless::new` 的初始时钟为 `(0.0, 0.0)`。

#### 内存存档访问与故障注入

```rust
pub struct StorageView<'a> { /* 借用内存存档，不复制整份 */ }
impl<'a> StorageView<'a> {
    pub fn get(&self, key: &str) -> Option<&[u8]>;
    pub fn entries(&self) -> Vec<EntryInfo>;
}
pub struct StorageMut<'a> { /* ... */ }
impl<'a> StorageMut<'a> {
    pub fn inject(&mut self, key: &str, bytes: &[u8]) -> Result<(), StorageError>;
}
pub struct StorageFault {
    pub kind: Option<StorageOpKind>,       // None = 任意请求
    pub key_prefix: Option<&'static str>,  // 只匹配 Read/Write/Remove 的键；List 不匹配
}
pub enum StorageOpKind { Read, Write, Remove, List }
impl Headless {
    fn fail_next_storage(&mut self, err: StorageError);
    fn fail_storage(&mut self, fault: StorageFault, err: StorageError);
    fn clear_storage_faults(&mut self);
}
```

- `get` 区分 `Some(&[])` 与 `None`；`entries` 与 `Storage::list` 同序（键字节序升序）、`size` 是字节长度、`key`/`size` 可直接读，内存后端没有临时文件可忽略。每个 `Headless` 一份独立内存存档，`new` 时为空，不跨实例共享、不落盘。
- `inject` 立即改内存存档：按字节拷贝、不产生完成事件、不进 trace；它绕过「请求 + 完成事件」只为摆好初始状态，不能让用例跳过存档协议。只允许在两次 tick 之间调用：此时本 tick 的请求已在 tick 末执行完，注入不会改写已生成的完成事件。非法键返回 `InvalidKey`，不走后门（键规则仍由 `IT-STOR-004` 经 `Storage` 请求测）。
- `fail_next_storage(err)` 是「下一个被接受的请求」的一次性形式；`fail_storage` 的匹配按提交顺序逐个消费、不限次数，匹配不到就保留到 `clear_storage_faults()`。故障只改**请求的完成结果**：提交仍成功、`OpId` 仍分配、完成仍恰一次且仍在提交的下一 tick。
- 失败的事务性：`Write` 失败不改旧值、不产生半写；`Remove` 失败不删键；`Read`/`List` 失败不回退到旧值或空列表。清除故障后同一请求必须能成功（`IT-SAVE-029`、`IT-STOR-007`）。
- 错误按变体比较（`Quota`/`Unavailable`/`Io`），不比较 `Io(String)` 的文本；协议只传稳定码。

#### 完成顺序、交付顺序与退出冲刷

```rust
pub enum CompletionOrder { Fifo, Reverse }
pub enum StorageTracePhase {
    Submitted,
    Completed { result: Result<(), StorageError> },  // 后端通知完成的顺序
    Delivered,                                        // 进入 MainCtx.storage_events 的顺序
    Discarded,                                        // Exit 丢弃
}
pub struct StorageTraceEntry {
    pub tick: u64,
    pub op: OpId,
    pub kind: StorageOpKind,
    pub key: Option<String>,   // List 为 None
    pub phase: StorageTracePhase,
}
```

- 每个被接受的请求按阶段记一条或多条：`Submitted`（提交 tick）、`Completed`（tick 末执行）、`Delivered`（下一次 tick 开始时交付）、`Discarded`（退出丢弃）。`OpId` 仍是不透明句柄，trace 是测试唯一需要读它的地方。
- `Reverse` 只改变「后端通知完成」的顺序：执行与可见性仍严格按提交顺序（同 tick 内先 `Write` 后 `Read` 必须读到新值），`Delivered` 也必须按提交顺序。空后端必须复用产品侧「按 `OpId` 缓冲、按提交序交付」的同一段完成队列逻辑，不得在空后端另写一条直接按提交序放过的路径，否则 `IT-STOR-003` 会退化成空断言。
- 三条断言：每个请求的 `Delivered` 恰一次且 `Delivered.tick > Submitted.tick`（`IT-STOR-001/002`）；`Delivered` 顺序等于 `Submitted` 顺序，即使 `Completed` 在 `Reverse` 下相反（`IT-STOR-003`）。
- `Exit`：`tick` 返回前执行本 tick 已提交的写与删除（因此 `storage()` 能看到它们），本 tick 的完成事件一律记 `Discarded` 而不交付；内存后端在 tick 末同步执行，所以不存在「尚未执行」的请求，「未完成」表现为完成事件未交付、读/列表结果消失。之后只允许只读查询；harness 不再调用 `tick`/`frame`，`Headless` 在 debug 构建断言、release 返回 `Exit` 且不再回调 handler。
- 长跑用例（`IT-DOC-021`）用 `take_storage_trace()` 在每个断言窗口取走并清空；trace 不设隐式上限，避免「日志截断」变成新的不确定性来源。

#### 约束与归属

- 全部钩子只在 `#[cfg(feature = "headless")]` 下编译，不用 `#[cfg(test)]`（testkit 是外部 crate，需要真实链接）；产品构建与真实后端不出现这些类型，`IT-BND-007` 的 main 公开面白名单不因本节变化，`IT-BND-006` 的依赖方向也不变。
- 不改变产品 API 与语义：`Platform`、`MainLoop`、`Storage` 的签名、键规则、FIFO、完成事件时序与退出冲刷都与 lib 文档一致；真实后端仍用单调时钟与真实存储，故障注入只存在于空后端。
- 不用 `Rc`/`Arc`/`Cell`/`RefCell`/`unsafe`；内存存档用 `BTreeMap<String, Vec<u8>>`，trace 用 `Vec`，`StorageView` 只借用；`inject` 拷入调用方字节，调用方可立即复用缓冲区。
- 确定性：不读系统时钟、不起线程、不遍历哈希容器；全部顺序由提交序与 tick 序定义，`Reverse` 也是确定性倒序。
- 钩子不得改变 main 可见的协议消息、错误码与 `StorageError` 到稳定码的换算；这些仍属于 main 与 `ccineud-common`。

#### 与用例的对应

| 钩子 | 用例 |
|:--|:--|
| `set_clock` / `clock` / `tick_index` | `INV-SIM-01/02/05/06/07`、`IT-OPS-010`、`IT-DET-010`、`IT-PERF-002`、`IT-ROBUST-*`（dt 极端） |
| `storage().get` | `IT-SAVE-001/002/008/009..012/018/028/031`、`INV-SAVE-01` |
| `storage().entries` | `IT-SAVE-019/020/021`、`IT-STOR-006/008` |
| `storage_mut().inject` | `IT-SAVE-009..012/014..016/018`、`IT-STOR-008` |
| `fail_next_storage` / `fail_storage` | `IT-SAVE-029/032`、`IT-STOR-007` |
| `set_completion_order` | `IT-SAVE-027`、`IT-STOR-001/002/003/005` |
| `storage_trace` | `IT-STOR-001..003/005`、`IT-FILE-008`、`IT-SAVE-030/033` |
| 退出后只读查询 | `IT-FILE-008`、`IT-SESS-010`、`IT-SAVE-030/031/032/033` |

### `ccineud-main`（`testkit` feature）

只读世界视图（`Game::workspace/documents/document/session/registry/app_mode`、`GameSession::world/registry`、`GameWorld` 的 getter 族）是**产品 API**，不受 `testkit` 门控；配置不进产品读 API，测试用 testkit 的 `core().config()`。getter 清单与语义见 [`ccineud-main.md`](ccineud-main.md)「只读世界视图（mod API）」。下表把这些读取入口与 testkit 钩子放在一起列出，只为说明测试用哪一条；只有标注「仅测试」的行才受 `testkit` feature 约束。

| 钩子 | 内容 | 用途 |
|:--|:--|:--|
| `Game::new()` / `Game::with_env(GameEnv)` | 产品组合根；测试用 `GameEnv` 注入 `ContentSource` 与 `GameConfig`，不接收现成 registry/config | 全部 L2/L1 |
| `GameEnv { content: Box<dyn ContentSource>, config: GameConfig, build: BuildInfo }` | 正常产品 API（非 testkit 钩子）；测试提供 `FixedContent` | `Harness::new`、`IT-REG-*` |
| `Game::session(doc) -> Option<&GameSession>` | 产品只读 API；仅该文档 `Loaded` 时返回会话，`Loading`/已关闭/`Fatal` 为 `None` | `Sim`、oracle |
| `Game::registry() -> Option<&Registry>` | 产品只读 API；`Boot`/`空工作区`/`Loaded` 的当前注册表，`Fatal` 为 `None` | `Scenario`、oracle |
| `Game::workspace()` / `Game::documents()` / `Game::document(doc)` / `Game::app_mode()` | 产品只读 API；工作区、按 `DocId` 升序的文档、单个文档与全局 `AppMode` 的可查询视图 | `INV-LIFE-*`、`INV-DOC-*`、`IT-SESS`、`IT-DOC` |
| `GameSession::world/registry` | 产品只读 API；会话的世界视图与注册表；配置不暴露（`core::Config.init` 带 core 句柄，配置断言走 testkit 的 `core().config()`） | `Sim`、oracle |
| `GameWorld` getter 族 | 产品只读 API；定义见 main 文档「只读世界视图（mod API）」 | oracle、组识别、镜像对照 |
| `Game::session_mut(doc) -> &mut GameSession` | 仅测试；只作为 `Sim` 的接收者，测试不得直接改会话字段 | `Sim` |
| `Game::replace_content_source(Box<dyn ContentSource>)` | 仅测试；只在空工作区替换，随后显式 `ReloadContent` 或直接生效并重发 `RegistryMeta`；有文档时先关闭全部文档 | `IT-SESS-008`、`IT-REG-021` |
| `GameSession::apply_cmd_batch(&[CmdOp]) -> EditReportView` | 仅测试；与 `step` 共用同一命令应用函数（校验、写模型、墓碑、标脏、增量、`finish_edits`），不另写一套 | `Sim::apply` |
| `GameSession::advance_sim(sim_secs) -> SimSummary` | 仅测试；与 tick 内推进共用同一函数，不读墙钟、不改流速与暂停 | `Sim::advance` |
| `Game::debug_summary() -> DebugSummary` | 仅测试；全局 `AppMode`、注册表 content/schema、跨文档编号高水位、文档集合与激活项；每个文档的状态、模型版本、`next_obj`、各竞技场占用、`topo_epoch`、求解器状态、仿真时间/流速/实际流速、表版本、绑定版本、计划缓存条目数、撤销栈深度与内存占用、告警条数、历史样本数 | oracle 与 `POST` |
| `GameSession::binding_report() -> BindingReport` | 仅测试；拥有所有权的诊断：单位、节点、部件与端子、地/接地网、所有权与绑定校验结果（仅 `Loaded`） | `IT-BIND-*` |
| `GameSession::assembly_summary() -> AssemblySummary` | 仅测试；网络键→节点、部件→句柄、组键/成员/长度/模式 | `IT-ASM-*`、`IT-BIND-*` |
| `GameSession::rebuild_and_compare() -> AssemblyEquivalence` | 仅测试；整体重装 vs 当前增量，返回差异列表（需要会话里的注册表） | `IT-ASM-008` |
| `GameSession::model() -> &WorldModel` / `GameSession::core() -> &core::World` | 仅测试；原始借用，只用于整体装配对照、等价检查与 core 状态断言；字段布局不是产品契约 | `IT-DET-004/005`、`IT-ASM-010` |
| `GameSession::force_solver_failure(bool)` | 仅测试；让下一次推进失败一次，诊断来自 core（见下「一次性注入的语义」） | `IT-OPS-018..021` |
| `GameSession::set_solver_config(SolverConfigPatch)` | 仅测试；patch 经 `World::set_config` 作用于当前会话 core 的运行时可调项，构造期字段不在 patch 里，产品路径不改配置 | `IT-OPS-*` |
| `GameSession::set_pending_edit(bool)` / `GameSession::force_core_invalid(bool)` | 仅测试；一次性注入，构造 core「编辑中」与「提交被拒」（见下） | `IT-SAVE-006/007`、`IT-OPS-020` |
| `Game::set_next_obj(base)` | 仅测试；设置 `Game.ids` 的起点，只在 `Boot`/`空工作区` 合法 | `IT-DET-002` |

约束：

- 只读视图是产品 API，不属于 testkit：`IT-BND-007` 的公开 API 面因此是「构造面 + 只读查询面」两项白名单，并且要求 getter 全部 `&self`、不对外提供 `&mut GameWorld`。
- `testkit` feature 只增加**原始借用、派生报告、编号起点设置与显式故障注入**，不改变默认语义；release 构建不启用；钩子函数不得被产品路径调用（`IT-BND-007` 静态检查）。
- 不提供 `&mut GameWorld`：需要改模型时只能走 `apply_cmd_batch`，它与 `step` 是同一条实现；`Sim` 因此也不能绕过命令校验直接改模型。
- `TestOverrides`、计数器与报告结构都用 `#[cfg(feature = "testkit")]`，不进存档；`to_bytes` 的字节序列在 feature 开/关两种构建下必须逐位相同，`INV-SAVE-01` 在两种构建下各跑一次。
- `Game::with_env`/`ContentSource` 是正常产品构造面，不属于 testkit 钩子；测试通过它注入内容，不引入第二套构造语义。

#### 一次性注入的语义

`set_pending_edit`、`force_core_invalid`、`force_solver_failure` 都是**只影响下一个批次或下一次推进**的一次性注入，触发后自动清除，不做持久开关；三者由 `#[cfg(feature = "testkit")] TestOverrides { skip_commit, reject_commit, fail_next_advance }` 承载：

- `set_pending_edit(true)`：本批只写模型、跳过 `finish_edits`，core 停在「编辑中」，`to_bytes` 由 core 返回 `EditsPending`；
- `force_core_invalid(true)`：本批跳过 `finish_edits` 并置 `solver = CoreInvalid(testkit 固定诊断码)`，用于无法用内容构造真实拒绝的用例；真实拒绝路径由 `IT-OPS-020` 的内容夹具覆盖；
- `force_solver_failure(true)`：下一次推进临时通过 `World::set_config` 套用一组稳定失败的极端运行时可调项（`max_iter`/`atol`/`max_attempts`），`advance` 返回后无论成败都恢复原配置，所以失败状态与 `Diag` 都来自 core，不是伪造；
- 三个标志在各自作用的那一批/那一次推进之后清除；`false` 用于在触发前撤销。

#### `ccineud-main` 只读视图与用例的对应

getter 的签名与语义只在 main 文档里维护；这里只记「哪一组 getter 被哪些用例用」，避免在本文重复接口定义。

| getter 组 | 用例 |
|:--|:--|
| 身份与版本（`Game::id_high_water`、`model_version`/`next_obj`/`objects`/`obj`） | `INV-MODEL-01/02/03`、`INV-SCENE-04`、`INV-SAVE-05`、`NEG-01..04` |
| 地图（`map_spec`/`chunk_edit(s)`） | `INV-MODEL-09`、`IT-MAP-004..008` |
| 元件（`elements`/`element`） | `INV-MODEL-04..08/10..13`、`IT-PLACE`、`IT-MOVE`、`IT-ATTR`、`IT-BUNDLE` |
| 线路（`lines`/`line`） | `INV-MODEL-04/06`、`IT-LINE`、`E2E-002/003` |
| 地图物（`props`/`prop`） | `INV-MODEL-05/06`、`IT-PLACE-010` |
| 连接（`pins`/`pin`） | `INV-MODEL-04/05/10/13`、`IT-WIRE` |
| 显示分组（`bundles`/`bundle`） | `INV-MODEL-04/05`、`IT-BUNDLE` |
| 线路组（`line_groups`） | `INV-ASM-04`、`IT-LINE-009/014/028`、`IT-DET-005`、`E2E-003` |
| 运行状态（`run`） | `INV-SIM-01..09`、`IT-OPS` |

绑定表与装配等价（`INV-ASM-*`、`IT-BIND-*`）不走 getter：它们看的是 core 句柄与增量对照，用 `testkit` 的 `binding_report`/`assembly_summary`/`rebuild_and_compare`；这些报告是拥有所有权的快照，不暴露 `&Binding`，避免把 core 句柄命名空间带进产品 API。

同一语义只在一个层次断言：能在协议消息里看到的（对象集合、`version`、表与快照）用 `Mirror` 断言，`GameWorld` 只读视图用于协议看不到的部分（引用闭合、组识别、识别骨架、运行状态）；`debug_summary` 只补计数与版本号，不复制模型内容。

### `ccineud-common`

| 需求 | 用途 |
|:--|:--|
| `RegistryBuilder`（不做语义校验，允许构造非法夹具） | `Fixture::minimal/invalid/extended` |
| `RegistryMeta` 的独立解码路径（不依赖 `content` feature） | `IT-PROTO-016`、`IT-REG-013` |
| 纯函数 `mapgen`/`line_geometry` 可从测试直接调用 | `IT-REG-015/016`、`IT-DET-008/009` |
| 稳定的错误码/文本键枚举 | `IT-ALARM-008`、`IT-ROBUST-009` |

### `ccineud-core`

| 需求 | 用途 | 现状 |
|:--|:--|:--|
| `World::restore(blob)`（配置在 blob 内） | 打开文件 | 已有 |
| `World::set_config(config)`，构造期字段返回 `ConfigImmutable` | `IT-OPS-018/019`、`set_solver_config`/`force_solver_failure` | 已有 |
| `set_scheme_window(scheme, window)` | 隐式欧拉窗口断言 | 已有（窗口从当前时刻起算；`Trapezoidal` 或零窗口清除） |
| `export_state` 拒绝 `Dynamic`/`EditsPending` 的诊断可断言 | `IT-ASM-012`、`IT-OPS-020` | 已有（两种拒绝均有单测） |
| 求解失败可被 `max_iter`/`atol` 稳定触发 | `IT-OPS-018` | 已有（`NewtonNotConverged`，失败步不提交） |
| 可选：`topo_epoch`/`numeric.rebuilds` 等计数 | `IT-OPS-001/008`、`IT-ASM-005` | main 侧镜像（`StateInfo.topo_epoch`/`refactorizations` 可用） |

## 分阶段落地计划

| 里程碑 | 前置 | 交付 | 退出门槛 |
|:--|:--|:--|:--|
| **M0 Harness 骨架** | `ccineud-common` 有 `proto`/`registry`/`content`；lib `headless` 可跑 `tick` | `ccineud-testkit` 骨架、`Fixture::baseline/minimal`、`Game`/`AppMode`/`ContentSource`/`GameEnv`/`Workspace`/`Document`、`Peer` 编解码、`Trace`、`Harness::boot`、`IT-PROTO-001..021`、`IT-REG-001..022`、`IT-SESS-001..010` | 启动握手、空工作区（无世界）与注册表用例全绿；golden 机制可用 |
| **M1 模型与编辑** | main 有 `GameWorld`、`GameSession`、`model`、`edit` 最小闭环 | `Scenario`、`Sim(&mut GameSession)`、`Oracle` 模型不变量、`IT-PLACE/REMOVE/MOVE/ATTR/WIRE/BUNDLE/CLIP/UNDO` | 每条 `CmdOp` 正负例可跑；撤销/重做往返 |
| **M2 装配与线路组** | main 有 `assemble`、`line_groups`、绑定表 | `IT-ASM/BIND/LINE/GEO`、黄金网表、增量等价、组矩阵性质 | 整体 vs 增量逐项一致；组识别全覆盖 |
| **M3 仿真与显示** | core 推进可用、`Simulator`、显示表、告警 | `IT-OPS/SCENE/ALARM`、注入黄金用例、失败恢复 | 时间/流速/注入/表/告警全绿 |
| **M4 文件与索引** | `GameSession::to_bytes`/打开文件解码、core `restore`、`FileIndex` | `IT-FILE/SAVE/STOR`、`SaveCorruptor`、`save_corpus`、自动保存、关闭/退出 | 往返字节相同；每段损坏被拒；索引一致；关闭失败保留文档 |
| **M5 文档与协议** | `Workspace`/`Document` 生命周期、消息全量 | `IT-DOC`、`IT-SESS`、`E2E-001..008`、多标签页、重同步、空工作区内容刷新 | 验收链路全绿；多文档独立推进；关闭/退出语义正确 |
| **M6 规模与长跑** | M1–M5 | `IT-PERF/ROBUST/RAND`、CI 分阶段、golden 回归 | 单文档预算达标；4096 seed 长跑；1 h 无泄漏；8 标签页稳定 |

每个里程碑结束时把实现中新增的取舍补进 `progress.md`；本文不再保留「固定一种」的待定语义——原先待定的 `Pin.frame` 拖动、`SetParams` 作用于线路、`MakeBundle` 替换、空分组、撤销粒度、`speed = 0`、`ObjId` 回绕、`compact` 触发条件等都已写进 main 文档。

## 开放问题与风险

已在正文收口的条目（原 `OPEN-03..07/09..12`）从下表移除；新增的多文档与文件模型已在 main 文档与本文用例里写定。

| 编号 | 问题 | 影响 | 建议 |
|:--|:--|:--|:--|
| `OPEN-01` | `Headless` 的时钟、存储字节访问、定向故障与完成顺序接口已有文档（`ccineud-lib.md`「空后端」），但 lib 尚未实现 | 时间/文件用例无法确定性地跑 | 按「对其它 crate 的测试钩子要求」的 lib 小节实现（P0） |
| `OPEN-02` | `main` 尚无 `Game`/`AppMode` 组合根、`Workspace`/`Document`、`FileIndex`、`ContentSource`/`GameEnv` 与 `GameSession` 生命周期（含每文档 `Loading`） | L2 无法启动，L1 无文档可驱动 | M0 先实现 `Game::new/with_env` + 启动→空工作区 + 新建/打开占位；M1 实现 `GameSession`；M5 完成多文档/关闭/退出语义 |
| `OPEN-03` | 地图文件与场景编辑器（`EditorKind::Scene`、`CCMV` 格式）尚未设计到可实现的字段级 | 首版只能列出/拒绝地图文件 | 首版按 `EditorUnavailable` 拒绝；场景编辑器作为独立后续设计，复用工作区/文件消息 |
| `OPEN-04` | 大世界性能阈值依机器而异；多文档总预算没有硬上限 | CI 不稳定 | 只断言单文档预算与相对退化；多文档记录数值不门禁 |
| `OPEN-05` | 跨文档剪贴板与真实文件导入/导出未实现 | 用户预期可能不同 | 首版按文档内剪贴板 + 应用内文件列表；扩展点已列 |

## 附：harness 关键接口汇总

```rust
// ---- 夹具 ----
pub struct Fixture { pub name: &'static str, pub registry: Registry, pub meta: RegistryMeta }
pub struct FixtureView { pub name: &'static str, pub meta: RegistryMeta }
pub fn baseline() -> Fixture;
pub fn minimal() -> Fixture;
pub fn extended() -> Fixture;
pub fn stress() -> Fixture;
pub fn invalid(rule: RuleId) -> Fixture;

// ---- 组合根、工作区与文档 ----
pub struct Game { /* build, content, registry: Option<Registry>, config, workspace, files, ids, settings, link, pending */ }
pub enum AppMode {
    Boot,
    Workspace,
    Fatal { error: BootError },
}
pub struct Workspace { pub docs: Slab<Document>, pub by_id: BTreeMap<DocId, Id<Document>>,
                       pub active: Option<Id<Document>>, pub next_doc: u64 }
pub struct Document {
    pub id: DocId,
    pub kind: FileKind,
    pub editor: EditorKind,
    pub title: String,
    pub file: Option<FileId>,
    pub state: DocState,
    pub dirty_epoch: u64,
    pub saved_epoch: u64,
    pub body: DocBody,
}
pub enum DocBody { Loading { job: LoadingJob }, Loaded { session: GameSession } }
pub enum DocState { Loading, Running, Paused, Failed, CoreInvalid }
pub enum FileKind { Save, Map }
pub enum EditorKind { Game, Scene }
pub struct GameEnv { pub content: Box<dyn ContentSource>, pub config: GameConfig, pub build: BuildInfo }
pub trait ContentSource {
    fn load(&self) -> Result<Registry, ContentError>;
}
pub struct GameSession { pub world: GameWorld, pub registry: Registry, pub clipboard: Clipboard }
impl Game {
    pub fn new() -> Game;
    pub fn with_env(env: GameEnv) -> Game;
    // 只读 API（产品）：工作区、文档与注册表
    pub fn workspace(&self) -> &Workspace;
    pub fn document(&self, doc: DocId) -> Option<&Document>;
    pub fn session(&self, doc: DocId) -> Option<&GameSession>;
    pub fn registry(&self) -> Option<&Registry>;
    pub fn app_mode(&self) -> AppModeView;
}
impl GameSession {
    pub fn world(&self) -> &GameWorld;
    pub fn registry(&self) -> &Registry;
}
// GameWorld 的只读 getter 族见 main 文档「只读世界视图（mod API）」

// ---- 驱动 ----
pub struct NewFileSpec {
    pub kind: FileKind,        // 首版只接受 Save
    pub map: Id<MapPreset>,    // 完整场景预设；没有单独的 start
    pub load_level: f64,
    pub start_of_day: f64,
}
pub struct Harness { /* fixture, headless, game, clock, peer, req, trace */ }
impl Harness {
    pub fn new(fixture: Fixture) -> Harness;
    pub fn new_with_id_base(fixture: Fixture, id_base: u64) -> Harness;  // 测试用编号起点
    pub fn boot(&mut self) -> BootInfo;                    // Welcome / RegistryMeta / Workspace{[]}
    pub fn new_file(&mut self, spec: &NewFileSpec) -> DocId;   // New → Loading → Running
    pub fn open_file(&mut self, file: FileId) -> DocId;    // Open → Loading → Running
    pub fn close_doc(&mut self, doc: DocId, save: bool) -> FileView;
    pub fn activate(&mut self, doc: DocId);
    pub fn save(&mut self, doc: DocId) -> FileView;
    pub fn save_as(&mut self, doc: DocId, name: &str) -> FileView;
    pub fn list_files(&mut self) -> Vec<FileEntry>;
    pub fn delete_file(&mut self, file: FileId) -> FileView;
    pub fn rename_file(&mut self, file: FileId, name: &str) -> FileView;
    pub fn quit(&mut self, force: bool) -> bool;
    pub fn cmd(&mut self, doc: DocId, cmds: &[CmdOp]) -> AckView;
    pub fn ops(&mut self, doc: DocId, ops: &[RuntimeOp]) -> AckView;
    pub fn tick(&mut self);
    pub fn tick_dt(&mut self, dt: f64);
    pub fn run_wall(&mut self, secs: f64);
    pub fn run_sim(&mut self, doc: DocId, sim_secs: f64);
    pub fn terrain_request(&mut self, doc: DocId, focus: ChunkKey,
                           visible: &[ChunkKey]) -> Vec<ChunkTerrain>;
    pub fn history(&mut self, doc: DocId, range: HistoryRange) -> History;
    pub fn doc_ui(&mut self, doc: DocId, blob: &[u8]);
    pub fn settings(&mut self, blob: &[u8]);
    pub fn seed_file(&mut self, name: &str, kind: FileKind, bytes: &[u8]) -> FileId;
    pub fn resync(&mut self, doc: DocId);
    pub fn game(&self) -> &Game;
    pub fn workspace(&self) -> &Workspace;
    pub fn active_doc(&self) -> Option<DocId>;
    pub fn session(&self, doc: DocId) -> &GameSession;
    pub fn session_mut(&mut self, doc: DocId) -> &mut GameSession;
    pub fn registry(&self) -> &Registry;
    pub fn peer(&self) -> &Peer;
    pub fn debug(&self) -> DebugSummary;
    pub fn assert_invariants(&self);
}

// ---- 假渲染端 ----
pub struct Peer { /* docs, active, registry, files, settings, pending, seqs, protocol */ }
impl Peer {
    pub fn send(&mut self, msg: RenderMsg);
    pub fn ingest(&mut self, bytes: &[u8]);
    pub fn workspace(&self) -> &[(DocInfo, DocMirror)];
    pub fn active(&self) -> Option<&DocMirror>;
    pub fn doc(&self, doc: DocId) -> Option<&DocMirror>;
    pub fn mirror(&self, doc: DocId) -> Option<&Mirror>;
    pub fn object(&self, doc: DocId, id: ObjId) -> Option<&ObjView>;
    pub fn value(&self, doc: DocId, subject: SubjectRef, metric: MetricId) -> Option<f32>;
    pub fn files(&self) -> &[FileEntry];
    pub fn assert_no_pending(&self);
}

// ---- 直连路径 ----
pub struct Sim<'a> { /* session: &'a mut GameSession, tick */ }
impl<'a> Sim<'a> {
    pub fn new(session: &'a mut GameSession) -> Sim<'a>;
    pub fn apply(&mut self, cmds: &[CmdOp]) -> EditReportView;
    pub fn advance(&mut self, sim_secs: f64) -> SimSummary;
    pub fn world(&self) -> &GameWorld;                     // 产品只读视图
    pub fn assembly(&self) -> AssemblySummary;
    pub fn rebuild_and_compare(&mut self) -> AssemblyEquivalence;
    pub fn force_solver_failure(&mut self);
    pub fn set_solver_config(&mut self, patch: SolverConfigPatch);
}

// ---- 轨迹 ----
pub struct Trace { /* events, digest */ }
impl Trace {
    pub fn digest(&self) -> u64;
    pub fn dump(&self) -> String;
    pub fn assert_same(&self, other: &Trace);
}

// ---- 损坏注入 ----
pub struct SaveCorruptor;
impl SaveCorruptor {
    pub fn flip_byte(bytes: &mut [u8], section: Section, offset: usize);
    pub fn truncate(bytes: &mut Vec<u8>, at: usize);
    pub fn bad_header(bytes: &mut [u8], field: HeaderField);
    pub fn tamper_binding(bytes: &mut [u8], field: BindingField);
    pub fn bad_index(bytes: &mut [u8]);
}
```

实现约定：

1. 所有测试断言失败信息必须包含用例编号、当前 tick、当前 `DocId`、最近一条请求号、失败命令原文与期望/实际码。
2. `Harness` 的每个公开方法都在内部跑 `assert_invariants` 的轻量版（模型不变量 + 协议版本 + 工作区一致性），重量版由用例显式调用；这样失败定位在第一个违反点。
3. 不在 harness 里使用 `unwrap`/`expect` 处理用户输入路径；错误一律转成带错误码的断言失败。
4. 新增 `CmdOp`/`RuntimeOp`/`FileOp`/消息时，先在本文「操作覆盖矩阵」加行，再实现 harness 方法，最后写用例；顺序反了会在评审被打回。