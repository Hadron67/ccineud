# 实现进度

对应任务：按 `doc/ccineud-main.md`、`doc/ccineud-lib.md`、`doc/integration-test.md` 实现 `ccineud-main`、`ccineud-common`、`ccineud-lib`。

本文件记录每轮的完成项、实现时补出的取舍与下一步。文档冲突时仍以 `doc/implementations.md` 的 crate 分工为准。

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

## 下一步（建议顺序）

1. **M0 收尾**：`runtime::Game`（`MainHandler`）、`AppMode`、`ContentSource`/`GameEnv`、`Workspace`/`Document`、`RegistryMeta`/`Welcome`/`Workspace` 消息、`Game::new`/`with_env` 的启动校验与空工作区；`testkit` 的 `FixedContent` 入口。
2. **M1 模型与编辑**：`edit`（`Place`/`Remove`/`Move*`/`Rename`/`SetParams`/`SetGroup`/`AddTap`/`RemoveTap`/`DrawLine`/`RemoveLine`/`SetLine*`/`SetMapEdit`/剪贴板/成组）、撤销栈（墓碑 + `ObjId` 保留）、`GameSession::apply_cmd_batch`、`Sim` 直连入口。
3. **M2 装配闭环**：新文件构造（`mapgen::build_startup_scene` → `Place`/`DrawLine` 路径）→ `assemble_all` → `finish_edits`；黄金网表与「整体 vs 增量」等价测试；线路组矩阵性质。
4. **M3 仿真与显示**：`Simulator`、`RunState`（时钟/流速/暂停/负荷水平）、10 Hz 推进、注入刷新（256 次预算与轮转）、显示表与快照、告警/统计/历史。
5. **M4 存档**：`store` 二进制（magic/version/proto/schema/content + `WorldModel` + `RunState` + `Binding` + core `StateBlob` + UI blob + digest）、打开分阶段校验、绑定表对账。
6. **M5 文件与多文档**：`FileIndex`、`file.<id>`/`files`/`settings`、保存/另存/改名/删除/自动保存、关闭/退出语义、`Terrain` 消息与区块缓存。
7. **M6 规模与长跑**：`testkit` 与 `doc/integration-test.md` 的用例、性能观测（只记录不作门禁）。

每轮完成后更新本文件的「本轮完成」与差异清单，并保持 `cargo test --workspace` 全绿。
