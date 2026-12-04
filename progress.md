# 实现进度

对应任务：按 `doc/ccineud-main.md`、`doc/ccineud-lib.md`、`doc/integration-test.md` 实现 `ccineud-main`、`ccineud-common`、`ccineud-lib`。

本文件记录每轮的完成项、实现时补出的取舍与下一步。文档冲突时仍以 `doc/implementations.md` 的 crate 分工为准。

## 本轮完成（第 2 轮）

### 内容：变压器的 Y/Δ 接法与中性点内部连线（按文档补齐）

- `element.transformer2w` 由「每相一只 2 端口 `MutualNetwork`、没有内部连线」改为真正的 Dyn11 接线，接法完全写在构建计划里（引擎仍不认识变压器）：
  - 每相一只 **2 端口** `MutualNetwork`：端口 0 是低压绕组（`lv_k` ↔ 中性点），端口 1 是高压绕组（`hv_k` ↔ `hv_(k+1)`），因而高压侧是三角形（三只绕组首尾相接）、低压侧是星形（三只绕组尾端汇到中性点网络）。
  - 中性点网络经一只 `Resistor` 接到全局接地网节点（`NetDef::WorldGround`），参数 `param.neutral_ground_ohm` 给出接地电阻：直接接地 1e-3 Ω、不接地 1e12 Ω。
  - 电感矩阵按文档 `L = [[Lk + Lm, a·Lm], [a·Lm, a²(Lk + Lm)]]`，`a = u1/u2` 为高压/低压电压比；`Z_base = u2²/S`、`L_base = Z_base/(2π·50)`，`Lk = uk/2·L_base`、`Lm = 200·L_base`；`R = diag(r_lv, a²·r_lv)`，`r_lv = 0.05·uk·Z_base`。该矩阵对任意合法参数对称正定（`det = a²·Lk(Lk+2Lm) > 0`）。
  - 端口共 7 个：高压 3 相、低压 3 相、低压中性点（`port.transformer.0..6`）；参数扩为 5 个（`u1_kv`、`u2_kv`、`uk`、`s_mva`、`neutral_ground_ohm`），`preset.transformer.dyn11` 默认 10/0.4 kV、0.4 MVA、uk 6%、中性点直接接地。
- 同步修正首版内容里两处与文档不符的数据：
  - **居民负荷的中性点网络**：原来三相 Source 各自建了独立的中性点网络、却把所有中性点端口绑到 1 号网络，导致另两个中性点网络成为悬空节点（core 报 `PotentialNotConnected`）。改为 4 个网络（3 相 + 共用中性点），三相电流源都回到同一中性点网络。
  - **场景规则旋转**：`mapgen` 的规则旋转原来写 `90`（度），与模型/几何的「四分之一圈计数 0..=3」不一致；改为 `1`（90°），占地交换按 `rotation % 2` 判断。
- `example_fixture` 改为三相接线：发电机→母线→断路器→变压器高压侧各 3 条线、变压器低压侧→负荷各 3 条线，外加中性点（端口 6 → 负荷中性点）、母线接地、发电机中性点接地。
- 启动校验（第 2 条）加严：`MutualNetwork` 的端口数必须为偶数且矩阵维数 = 端口数/2；`ResistorNetwork`/`CapacitorNetwork` 的矩阵维数 = 端子数-1；原语端子指向不存在的网络报错。新增回归：**每个元件定义的每个预设都能编译出构建计划**（原来变压器的 3 项对称矩阵在 2 端口下会编译失败）。
- 装配：线路端接在 `Earth`/`WorldGround` 网络上的引脚现在解析为两个全局节点（原来报 `FieldNotSupported`，导致「母线—接地网」这类连线无法装配）。
- 测试：`ccineud-common` 增加「变压器表达 Δ/Y 与中性点」结构断言；`ccineud-main` 增加「变压器展开为 3 只绕组 + 1 只接地电阻」与「示例场景整体装配通过 core 校验」测试。

### `ccineud-main`：M0 组合根、工作区与新建文件

- `runtime`：`Game`（实现 `MainHandler::step`）、`AppMode::{Boot, Workspace, Fatal}`、`ContentSource` + `BuiltinContent`/`FixedContent`、`GameEnv`/`GameConfig`/`BuildInfo`、出站序号与队列、存储完成事件处理。
  - 首 tick 发 `Welcome`；收到 `Ready`（协议号校验）后发 `RegistryMeta` + `Workspace { docs: [], active: None }`；内容校验失败/协议不符发 `Fatal` 并停止处理文档命令。
  - `FileCmd` 路由：`New`（参数校验 → 建 `Loading` 标签 → 分阶段构造 → 世界消息）、`Activate`、`Close { save: false }`（含取消 `Loading` 构造）、`ListFiles`、`DeleteFile`、`RenameFile`、`ReloadContent`（仅空工作区，成功重发 `RegistryMeta`，失败 `Fatal`）、`Quit`（脏文档 `DirtyDocuments`，`force` 丢弃并 `Flow::Exit`）。
  - `DocUi` 缓存进文档（加载完成后转入会话世界）；`TerrainRequest` 按需生成并回 `Terrain`（地块覆盖生效）；`RequestResync` 重发 `WorldFull`；`RequestHistory` 回空样本；`Cmd`/`Ops` 先回 `Ack { field_not_supported }`（编辑下一轮实现）。
  - `settings`/`files` 两个键在首 tick 提交读取；`files` 读完后才进入工作区（起始页可用时索引已就绪）。`SaveSettings` 写回 `settings` 并在写完成后回 `Settings`。
- `workspace`：`Workspace`（`Slab<Document>` + `DocId` 反查 + 激活项 + `DocId` 发号）、`Document`（`kind`/`editor`/`title`/`file`/`state`/脏 epoch/UI blob）、`DocBody::{Loading, Loaded}`、关闭激活文档后的顺延规则（更大最小者 → 更小最大者 → 无）、`Workspace` 消息快照。
- `game`：`GameWorld`（模型 + `Simulator` + `RunState` + UI blob）、`Simulator`（`core::World` + `Assembly`）、`RunState`（`start_of_day`/`sim_time`/`speed`/`paused`/`load_level`/`objectives`/`wall_acc`/`achieved_speed`/`solver`）、`SolverState` 与 `DocState` 投影（`CoreInvalid > Failed > Paused > Running`）、`default_core_config()`（`step_levels = [0.1, 0.05, 0.025, 0.0125]`、`omega_ref = 2π·50`、空初始方案）。
- `session`：`GameSession`（`GameWorld` + 注册表克隆）。
- `file`：`FileIndex`（`next` + 按 `FileId` 升序条目、编码/解码、名字唯一性检查）、`AppSettings`（UI blob、上次场景预设、最近文件去重/截断到 16）与 `files`/`settings`/`file.<id>` 键、文件名规则（1–64 字符、无控制字符与路径分隔符）。
- `loading`：`LoadingJob` 三阶段 `GenerateWorld → Assemble → Load`，每 tick 一份工作并发 `Busy`（0 → 0.5 → 0.9 → 1.0）；新建文件从场景预设解析 `MapSpec`、跑 `mapgen::build_startup_scene` 并按固定顺序落成普通对象（fixture 放置 → 规则放置 → fixture 连线）、`assemble_all` + `finish_edits`；完成时发 `WorldFull` + `SessionState` + `SimStatus` + `FileResult(Ok)` + `Workspace`。
- `model::create`：`place_element`/`place_prop`/`draw_line`（角色、预设、维度/参数/状态 schema、名字、旋转、占地重叠、线路两端、导体型号、路由杆塔与重复塔校验；创建引脚并解析布局/长度）。启动场景与将来的编辑共用。
- `ObjId` 全进程高水位：加载阶段开始时把新模型的 `next_obj` 置为 `Game.ids`，每阶段结束回写；两个文档同时加载也不会重号（有回归测试）。
- 测试：`ccineud-main` 17 个单元测试 + 10 个协议级集成测试（`tests/runtime.rs`：启动握手、`Boot` 阶段 `NotReady`、新建空世界/示例世界、非法参数、未知预设、关闭顺延、跨文档 `ObjId`、设置往返、干净工作区退出）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-lib` 9、`ccineud-main` 17 单元 + 10 集成（`ccineud-core` 不受影响）。
- `cargo build --workspace --all-targets` 无警告。

## 本轮完成（第 1 轮）

### 基线

- 工作区新增成员：`ccineud-common`、`ccineud-lib`、`ccineud-main`（`Cargo.toml`）。
- 全部 crate 保持：`#![forbid(unsafe_code)]`、不使用 `Rc`/`Arc`/`Cell`/`RefCell`；公开类型不泄漏平台类型。
- `cargo test --workspace --features ccineud-lib/headless` 全绿；`cargo build --workspace` 无警告。
- 测试数量：`ccineud-common` 24、`ccineud-lib` 9、`ccineud-main` 10（原有 `ccineud-core` 的测试不受影响）。

### `ccineud-common`（已完成首版）

- `codec`：小端、定长、无填充的 `Encode`/`Decode`；字符串 `u16` 长度 + UTF-8、列表 `u32` 计数、可选值与枚举 tag；非有限浮点被拒绝；截断输入返回 `DecodeError`，不 panic、不部分应用。`wire_struct!` 宏按字段顺序生成编解码。
- `proto`：`DocId`/`FileId`/`ObjId`/`ObjKind`/`ObjRef`、`FileKind`/`EditorKind`/`DocState`/`RuleId`、完整 `ErrorCode` 表（含 `err.<snake_name>` 文本键）与全部 main→render / render→main 消息、线格式世界对象（`ElementWire` 等）、`SceneTable`、告警/诊断/状态/文件条目、`CmdOp`/`RuntimeOp`/`FileOp`、帧编解码（`u32 len | u16 kind | u16 flags | u32 seq`）。
- `registry`：`Registry`（schema、content 哈希、按稳定键排序的元件定义/地块/度量/单位/标签/符号/地图规格/场景预设、程序与规则、数据表、hatch）、`ElementDef`/`BuildSpec`/`PrimDef`（覆盖 Resistor、Capacitor、ResistorNetwork、CapacitorNetwork、MutualNetwork、Source、Generator、Vsc、Lcc）、参数/状态/维度 schema、`Expr`/`Instr` 指令集、度量来源、规则与阈值、符号与地图模型、地块/地块闸门/图层/谓词/地图规格/场景预设/起始场景。
- `RegistryBuilder`：插入顺序分配下标，`build()` 按稳定键排序并**重映射全部引用**（元件定义、地块、度量、单位、符号、地图规格、场景预设与起始场景、规则 args、度量来源）；标签必须在构造器初始化时声明（位集在构建期即最终）。
- 内容哈希：覆盖表达式与矩阵的规范编码（迭代、非递归），FNV-1a。
- `mapgen`：确定性 splitmix64 哈希、图层求值（Constant/Hash/ValueNoise/Ridge/Combine/Slope/Distance）、地块规则、`generate_chunk`、起始场景 `build_startup_scene`（fixture 先放 → 规则按 `(cy,cx)` 升序扫描 → fixture 连线）、放置谓词迭代求值、地块闸门。
- `chunk`：`PackedIntArray` + `PalettedArray` + `ChunkTerrain`，`compact` 规范化，单元测试覆盖跨字读写与逐位一致。
- `line_geometry`：旋转偏移、挂点解析、地图锚点解析、折线长度/公里、pin 端点。
- `content`（feature，main 启用）：首版内容包——母线、断路器、隔离开关、接地开关、接地网、双绕组变压器、居民负荷、同步发电机、杆塔（3 挂点）、架空线、树；4 种地块、2 个地图规格、3 个场景预设（空地、种子、示例电网）；符号、地图模型、单位、数据表、度量、规则（频率告警 + 统计 + 阈值表）。
- 测试：编解码往返/截断/非有限/荒谬长度、注册表构造确定性、内容包确定性、地图生成确定性、地块打包、线路几何。

### `ccineud-lib`（main 侧完成首版）

- `runtime::main`：`MainLoop`（校验 namespace，起 worker 线程，60 Hz 可配）、`MainCtx`（messages / storage_events / time / dt / storage / outbox）、`MainHandler::step` + `Flow`、`MainHandle`（send/try_recv/join）。
- `storage`：异步键值协议（`read/write/remove/list` → `OpId`；完成事件在**下一 tick** 开始按提交序交付）、键规则 `[a-z0-9._-]{1,63}`、全局 FIFO、内存后端与原生文件后端（每键一文件，临时文件 + rename）、故障注入与完成顺序钩子、`Exit` 时执行写/删除并丢弃完成事件。
- `message`：`Message` 不透明字节与 `Outbox`。
- `headless`（feature）：虚拟时钟（原样传入，不钳制）、`tick` 驱动、内存存档 `storage()/storage_mut()/inject`、`fail_next_storage`/`fail_storage`/`clear_storage_faults`、`CompletionOrder::{Fifo,Reverse}`、提交/完成/交付/丢弃 trace。
- 未实现（明确留给 render 侧/后续）：`Platform`、`Window`、`Gfx`、`Text`、`Audio`、输入事件与 web 后端。它们只被 `ccineud-render` 使用，不在本轮范围内；`Headless::new` 仍接受 `RenderConfig` 以保持接口形状。

### `ccineud-main`（基础层完成，文档生命周期未开始）

- `id`：`ObjSlot`、`Slot<T>`、按对象类的 `Arena`（`Slab<Slot<T>>`）、`ObjId` 分配（`u64::MAX` → `IdExhausted`）、反查表维护。
- `model`：`WorldModel`（seed、`TileMap`、五个竞技场、`next_obj`、`objects`、`version`）、`Element`/`Placement`/`RoutePort`、`Line`/`RouteNode`、`Prop`、`Pin`/`PortRef`、`Bundle`、`ChunkEdit`；引脚/线路查询、占地重叠、总长、计数。
- `model::params`：维度/参数/状态/名字/旋转校验（类型、有限性、范围、步长、枚举/表取值、名称 0–64 无控制字符）。
- `model::layout`：按元件定义 + 参数/状态/维度解析挂点、`Pin.frame`、`Pin.map`（锚点表达式求值 + 旋转 + 占地中心），并重算受影响线路长度。
- `model::line_groups`：线路组识别（规范方向、端锚点、识别骨架只含 `Waypoint` 坐标与塔的 `Id<Element>`、成员按 `Id<Line>` 升序、组长度折线、`Resistive`/`Mutual` 模式、导体行读取）。
- `prim::program`：表达式 → 栈式程序（迭代、类型导向、必要时插 `ToReal`）与求值（`Arg`/`Stat`/`Limit`/表/布尔/整数/实数），除零按 0。
- `plan`：`(Id<ElementDef>, Dims)` → `BuildPlan`（网络槽、端口绑定、抽头槽、每个原语编译后的数值程序、矩阵元数据、部件编号），带 `PlanCache`。
- `registry`：启动校验（11 条规则的可行部分）：端口/网络、表达式编译、维度/预设、放置/符号、挂点、地接（需要 `grounding` 标签）、线路导体表、地块与地图规格、场景预设。
- `assemble`：`NetKey`/`UnitKey`/`NodeKey`/`PartKey`/`LinePart`、`Binding` 草案、整体装配（地球 → 接地网 → 元件按 `Id<Element>` → 线路组按组键）、元件单位增删、线路组重建（`Mutual` 三只部件 / `Resistive` 每成员一只电阻）、`finish_edits` 调用点；测试用「基线内容包通过启动校验」。
- 尚未实现（下一轮）：`sim`（`Simulator`/`RunState`/注入/显示表/告警/历史）、`edit`（命令批/撤销/剪贴板）、`game`（`GameWorld` 与只读视图）、`session`（`GameSession`/编解码）、`workspace`/`loading`/`file`/`store`/`runtime`（`Game` 实现 `MainHandler`、消息路由、文件索引、打开/保存）、`testkit` feature。装配器已写好但尚无「构造模型 → 整体装配 → 推进」的端到端测试，因为构造入口在文档生命周期里。

## 实现中确定/补出的语义（与文档的差异）

1. **旋转编码**：文档写 `rot: u8` 且取值 `0/90/180/270`，但 `u8` 容不下 180/270。实现把 `u8` 解释为四分之一圈计数 `0..=3`；`line_geometry::rotate_offset` 与 `model::params::validate_rotation` 都按此实现，越界返回 `RotationInvalid`。消息字段仍是 `u8`。
2. **构建计划不按维度自动展开原语**：文档的 `BuildPlan` 描述「元件定义 × 维度展开」，但没有字段说明按哪个维度展开、端口数又不随维度变化（内容声明的端口数固定）。首版内容把每极/每相的原语与网络**显式声明**，`Dims` 只进入表达式（`Dim(n)`）与 `Generator.n`。这样内容与端口顺序一致、计划展开仍是线性的；代价是改变导体数不会自动增删原语，后续若要「维度改变结构」需要给 `PrimDef` 增加展开因子字段并升 schema。
3. **调色板容器不做直接模式**：只实现「单值」与「局部调色板」两种形态。高程是 `u8`（最多 256 种）、地块与变体种类少，局部调色板足够；`compact` 把调色板按值排序并重映射，单值压成 `bits = 0`。
4. **`generate_chunk` 不接收 `ChunkEdit`**：`ChunkEdit` 属于模型，模型在生成结果上叠加覆盖；`mapgen::generate_chunk(spec, seed, key, registry)` 仍是纯函数。`registry` 参数是文档签名之外新增的（地块规则要读地块定义），已由 main 与将来的 render 共用。
5. **`Distance` 图层**使用确定性哈希场按半径归一（不是到最近地块的真实距离），`Slope` 用高度层邻点差分；都保持纯函数与确定性，后续可替换为更精确的求值而不改接口。
6. **内容包简化**：变压器每相一只 2 端口 `MutualNetwork`，未在计划里表达 Y/Δ 接法与中性点内部连线；发电机用 core `Generator`，励磁/调速参数来自参数与状态表达式；VSC/LCC 变体在注册表 schema 中存在、校验会报「本构建不支持」，首版内容不使用。这些是内容层的数据，不影响引擎结构。
7. **`CmdOp::Place` 多带一个 `name` 字段**（文档表格只列 `Rename` 的名字）。放置时允许直接命名，`Rename` 仍是改名入口；两者共用 `NameInvalid` 规则。
8. **`lib` 的原生存档是同步 I/O**（每键一文件、临时文件 + rename），未起 I/O 线程；接口、FIFO、「完成不早于提交的下一 tick」与故障语义已按文档实现。web 后端（IndexedDB）未实现。
9. **`RegistryBuilder` 的标签**必须在 `new(&[...])` 时声明：注册表按稳定键排序分配 `Id<TagDef>`，位集在构造期就是最终形态。内容包与将来的夹具都用这个入口。
10. **`HistoryRange` 定义在 `proto`**（文档把它列为消息字段），`registry` 不重复定义。
11. **`assemble` 的绑定表**首版放在 `Assembly.binding`（`BindingDraft`，含地球/接地网槽位与单位表），保存用的是句柄；打开文件的完整校验（逐句柄、逐线路组对账）留到 `store` 轮，届时再决定是否把绑定表独立成 `Binding` 类型。
12. **变压器矩阵的端口顺序**：端口 0 = 低压绕组、端口 1 = 高压绕组，`a = u1/u2`（高压/低压电压比），于是端口 1 的电压在理想极限下是端口 0 的 `a` 倍，与文档给出的 `L` 形式一致。高压侧为 Δ、低压侧为 Y（Dyn11），中性点网络与接地电阻都是内容数据。
13. **新建世界的种子**：文档没有规定种子的来源。实现用 `splitmix64(DocId)` 作为新世界的种子——确定、无系统随机、与打开文件无关；同一 `DocId` 序列得到同一组世界。
14. **`files`/`settings` 在首 tick 读取**：lib 只把 `Storage` 交给 `step`，构造期拿不到存储，所以 `Game::with_env` 只做内容加载与校验，两个键在第一个 tick 提交读取，`files` 读完后才进入 `Workspace`（`Ready` 早到也会等索引就绪再发 `RegistryMeta`/`Workspace`）。寄存 `Game.ids` 的高水位在加载阶段内逐阶段回写，保证并发加载不重号。
15. **`Cmd`/`Ops` 暂回 `Ack { field_not_supported }`**：编辑与运行操作要到 M1；`Ack` 的形状、`cmd_index` 与错误码位置已按文档留好，替换的是成功路径。
16. **`Open`/`Save`/`SaveAs`/`Close { save: true }` 暂回 `BadRequest`**：二进制存档编解码（`store`）尚未实现；这些命令的受理条件（`UntitledDocument`、`InvalidTransition`、未知文件、重名）已经按文档实现。`DeleteFile`/`RenameFile` 目前只改内存索引并提交 `files` 写，`file.<id>` 的删除留到真正写文件之后（现在还没有文件字节）。
17. **`TerrainCache` 尚未实现**：`TerrainRequest` 现在按请求同步生成可见块（应用 `ChunkEdit`）并直接回 `Terrain`，没有缓存、预算与卸载；`WorldFull` 的 `chunk_edits` 目前为空（尚无 `SetMapEdit` 命令）。
18. **新建文档的 `Table`/`Snapshot`/`Alarms`/`Objectives` 暂未发送**：显示表、快照、统计、告警、目标都属于 M3；构造完成先发 `WorldFull` + `SessionState` + `SimStatus` + `FileResult`，`Table` 随显示表一起接入，`Peer` 侧断言在那一轮补齐。
19. **`GameWorld` 的运行期字段是分轮次的**：本轮只有 `model`/`sim`/`run`/`ui_blob`；`TerrainCache`、撤销栈、告警表、历史环与统计缓存在各自里程碑加入，不提前造空结构。
20. **`SimStatus` 的求解诊断码**用 `ErrorCode` 的数值填入 `DiagItem.code`（core 诊断尚未映射成 `DiagItem`），`latency` 先填 0；仿真推进在 M3 接入后替换。

## 下一步（建议顺序）

1. **M1 编辑与撤销**：`edit`（`Place`/`Remove`/`Move*`/`Rename`/`SetParams`/`SetGroup`/`AddTap`/`RemoveTap`/`DrawLine`/`RemoveLine`/`SetLine*`/`SetMapEdit`/剪贴板/成组）、撤销栈（墓碑 + `ObjId` 保留）、`GameSession::apply_cmd_batch`、增量装配调用点、`Ack` 的成功路径与 `WorldDelta`。
2. **M2 装配闭环**：整体重装 vs 增量维护的等价测试（`rebuild_and_compare` 的直连入口）、线路组矩阵性质、`finish_edits` 拒绝时的 `CoreInvalid` 路径。
3. **M3 仿真与显示**：`Simulator` 的 10 Hz 推进、`RunState` 时钟/流速/暂停、注入刷新（256 次预算轮转）、显示表与快照（`Table`/`Snapshot` 接入新文件完成消息）、告警/统计/历史、`TerrainCache`。
4. **M4 存档**：`store` 二进制（magic/version/proto/schema/content + `WorldModel` + `RunState` + `Binding` + core `StateBlob` + UI blob + digest）、打开分阶段校验、绑定表对账；`Open`/`Save`/`SaveAs` 换掉临时 `BadRequest`。
5. **M5 文件与多文档**：`file.<id>` 写入与删除、自动保存、关闭/退出语义、`FileResult` 与写完成顺序、`DocStatus` 每秒汇总。
6. **M6 规模与长跑**：`testkit` 与 `doc/integration-test.md` 的用例、性能观测（只记录不作门禁）。

每轮完成后更新本文件的「本轮完成」与差异清单，并保持 `cargo test --workspace` 全绿。
