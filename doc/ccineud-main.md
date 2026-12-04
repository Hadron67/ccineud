# ccineud-main 架构文档

本文是游戏逻辑 crate `ccineud-main` 的架构文档，同时也包含 `ccineud-common`（消息与注册表数据结构、内容包）需要定义的结构。渲染与交互见 `doc/ccineud-render.md`；计算核心见 `doc/ccineud-core.md`；底层库（主循环、消息、存档）见 `doc/ccineud-lib.md`；集成测试方案与 test harness 见 `doc/integration-test.md`；crate 级分工与依赖方向见 `doc/implementations.md`，冲突时以后者为准。

本文是初稿：接口形状、职责边界与消息结构按此确定，实现时补出的细节记到进度文档。文中的具体数值（杆塔档距、互感阈值、限额的细分）是首版标定值，调整它们不改变本文的结构。

类型与接口声明用 Rust 式语法书写：代码块里的 `struct` / `enum` / `trait` 只示意字段、变体与方法，可见性修饰一律省略，`&mut self` 就是接收者。`u32`、`f64`、`String`、`Vec`、`Option<T>`、`u64` 只是占位：整数、浮点、字符串、动态列表、可空值与 64 位标识，实现按自己的类型替换。`Id<T>` 是定义在 `ccineud-util` 的带类型标记的索引句柄（`u32` 下标）：main 用它同时表示竞技场槽位（`Id<Element>` 等）与注册表/元件定义内的稠密下标（`Id<ElementDef>`、`Id<Tile>`、`Id<Metric>`、`Id<ParamDef>` 等），`T` 只是类型标记，不拥有也不借用对象。`Id<ElementDef>` 这类注册表下标由内容按稳定键排序后分配。`ObjId` 是跨 crate 的对象编号（`u64` 自增，只在运行时有效、不进存档），不是索引句柄。分工见「句柄与竞技场」与「对象编号（ObjId）」。本文里 core 的 `World` 一律写 `core::World`，游戏世界状态根写 `GameWorld`，其世界模型写 `WorldModel`。按仓库约定，本文的实现不使用 `Rc`、`Arc`、`Cell`、`RefCell` 与 `unsafe`；共享只经消息，所有权单向。

本文的核心约定是**内容与引擎分离**：main 的引擎只认识对象角色、原语、计划与规则求值器，不知道有哪些元件、哪种地块、哪个建筑；全部内容定义在注册表里：注册表的数据结构定义在 `ccineud-common`，同 crate 的 `content` 模块负责构造它，main 负责校验与解释。新增一种元件、结构元件、地图物、地块类型、符号、地图模型或地图端子锚点属于**内容改动**，不修改 main 与 render 的代码；只有新增原语或新增状态行为才需要改引擎（见「注册表与元件定义」与「扩展点」）。

## 定位与约束

`ccineud-main` 是游戏规则的唯一权威：它为每个打开的文档持有世界（地图、元件、线路、引脚、地图物、显示分组）、时钟、开关与分接头状态、统计、告警、撤销栈与存档内容，把玩家的编辑翻译成 `ccineud-core` 的网表编辑与推进，把结果整理成给渲染的显示数据。

- **平台无关。** 不引用窗口、绘制、输入、音频与 DOM，也不直接读写文件、线程与系统时钟；web 上整棵 Rust 依赖编译进 Worker 的 wasm 实例（`ccineud-lib` 的 main 部分 + `ccineud-core` + `ccineud-main` + `ccineud-common` 及其 `content` feature）。所有平台能力经 `ccineud-lib` 的 `MainLoop` / `MainCtx` / `Storage` 与 `ccineud-common` 的消息取得。
- **只实现 `MainHandler::step`。** 没有其它生命周期回调；`step` 在 Worker 线程上被 `MainLoop` 调用（原生是 `MainLoop::spawn` 起的后台线程），一 tick 处理一批消息、若干仿真刻与一批出站消息。
- **不吃电气规则。** 电压、潮流、连通性、参考点、孤岛、求解与诊断全部由 `ccineud-core` 给出；main 不判断「这样接行不行」，也不在操作前做电气检查。main 只做「装配」：把游戏对象翻译成 core 的节点、元件与端子，并在编辑时维护这层映射。
- **内容与引擎分离。** 引擎里没有 `ElementKind`、`TileKind`、`Building` 这类内容枚举。元件、线路、地图物、地块类型、符号、参数 schema、度量与告警规则都是注册表里的数据；装配是「元件定义 → 原语子图」的通用解释，编辑与显示按 `Id<ElementDef> + 参数 + 状态` 处理。引擎保留的闭集只有四样：对象角色、电气/结构/空间/数值原语、状态行为、规则求值器。
- **原语边界是硬的。** 内容只能用 `ccineud-core` 的内置电气原语（`Resistor`、`Capacitor`、`ResistorNetwork`、`CapacitorNetwork`、`MutualNetwork`、`Source`、`Generator`、`Vsc`、`Lcc`）组合，不能引入新变体；core 的 `Dynamic` 变体不可存档，main 不使用。需要新物理行为时改 core 并升存档版本，这是有意的边界（见「扩展点」）。
- **确定性。** 同一份文件 + 同一串输入（命令、运行操作、流速，以及每个 tick 的 `dt` 序列）给出逐位相同的轨迹。为此装配顺序、计划展开顺序、槽位与 `ObjId` 的分配、遍历顺序、刷新顺序与**推进刻数**都只由模型、注册表与输入决定，不依赖哈希表遍历、地址、耗时预算或随机数。唯一的墙钟依赖是 `dt` 序列本身（见「仿真与时序」）：真实游玩时 `dt` 来自墙钟，所以不同机器的轨迹不可逐位比较；测试与回放一律注入固定的 `dt` 序列。地图生成用种子上的纯哈希函数与固定图层顺序，不用系统随机。
- **不设容量上限。** 引擎与 core 都不设 `MAX_*` 一类的容量常量：端子数、相数、导体数、互感端口数、计划行数都按参数实际展开。校验只查**结构合法性**（端口与网络绑定、表达式类型与引用、参数范围），不查数量上限；规模风险由内容作者与玩家参数共同决定，非法参数以诊断返回而不是 panic 或截断。
- **暂停不冻结编辑。** 暂停只停止该文档的推进，编辑、开关操作、参数查看照常生效；恢复后从当前状态继续。不同文档的暂停互不影响。
- **不 panic。** 非法输入、失效的对象编号、无法求解的网表都以诊断或错误消息返回；OOM 与 lib 的致命错误除外。

### 规模与预算

| 指标 | 目标 | 说明 |
|:--|:--|:--|
| 仿真刻 | 10 Hz（0.1 s） | 与 `features.md` 的 tps 一致；core 内部可退到更小步长 |
| 主循环 tick | 60 Hz（`MainConfig.tick_hz`） | 回调节奏，不等于仿真步长 |
| 单 tick 参考上限 | ≤ 8 ms | 用户操作到可见反馈的延迟目标（含消息编解码，其中仿真耗时目标 ≤ 6 ms）；**只作性能观测，不参与推进刻数与轨迹判定**（见「仿真与时序」） |
| 地形预算 | 2 块 / tick 且不超过仿真之后剩余的 tick 时间 | 32 × 32 地块；生成、覆盖与打包在同一 tick 内完成；地形不是仿真输入，少生成只影响显示 |
| 世界规模 | 数万元件、数千负荷 | 与首版验收场景一致 |
| 快照尺寸 | 数万–数十万行 × 4 B | 显示表行数 = 显示对象 × 声明量；10 Hz 出帧 |
| 存档 | 单文件数 MB 量级 | `GameSession` 直接编码：core 世界（含配置）+ 模型 + 绑定表 + 运行状态 + 渲染 UI blob |

主循环与仿真的时间都由 main 决定：core 的 `t` 是仿真时间，`MainCtx.time` / `dt` 是墙钟；main 用墙钟决定「本 tick 该推进几个仿真刻」，见「仿真与时序」。

### 分工表

| 职责 | main | render | core | lib |
|:--|:--:|:--:|:--:|:--:|
| 世界内容、元件参数、开关与分接头状态 | ✅ | ❌ | ❌ | ❌ |
| 电气求解、连通性、参考点、诊断 | 只转发 | ❌ | ✅ | ❌ |
| 装配（游戏对象 → 网表） | ✅ | ❌ | ❌ | ❌ |
| 推进节奏、流速、暂停、失败处理 | ✅ | 只发操作 | 只执行 | ❌ |
| 电压/频率/负载率等告警判定 | ✅ | ❌ | 只给原始量 | ❌ |
| 统计、历史曲线、目标清单 | ✅ | 只显示 | ❌ | ❌ |
| 页面、布局、颜色、符号、动画、命中测试 | ❌ | ✅ | ❌ | ❌ |
| 存档格式与读写流程 | ✅ | 只提供 UI blob | 只存状态 | 只存字节 |
| 键鼠/触屏输入的解释 | 只收语义命令 | ✅ | ❌ | 只发原始事件 |
| 元件/地块/符号的**种类与数据** | 只解释 | 只消费 | ❌ | ❌ |

内容层是 `ccineud-common` 的 `content` 模块：它与消息、注册表数据结构在同一个 crate 里（三者共享同一份 schema），由 Cargo feature `content` 门控、只有 main 启用；它只依赖同 crate 的 `proto`/`registry` 数据结构，负责构造注册表：

| 内容 | 例子 | 消费者 |
|:--|:--|:--|
| 元件定义 | 母线、断路器、变压器、居民楼、地图物 | main 装配/编辑；render 面板/表单 |
| 地块类型与场景预设 | 草地、水泥地、街道、河流、江湾·空地、海湾·示例电网 | main 生成；render 绘制 |
| 符号与地图模型 | 断路器符号、变压器符号、冷却塔三维模型 | render 三角化 |
| 度量与规则 | 电压偏差、负载率、未取电、无接地 | main 求值；render 格式化 |
| 数据表 | 线路型号、电压配色、限额、文本 | 两侧只读（负荷曲线留待后续，首版不接入求值） |
| 预设与场景 | 220 kV 户外断路器、Dyn11 配变、江湾·种子电网 | main 构造 |

### 分层

```mermaid
flowchart TB
    runtime["runtime<br/>Game、AppMode、消息分发、文档路由"] --> workspace["workspace<br/>Workspace、Document、DocId、激活"]
    runtime --> edit["edit<br/>命令批、校验、撤销"]
    runtime --> sim["sim<br/>时钟、推进、注入刷新、显示表、统计"]
    runtime --> file["file<br/>文件索引、读写、自动保存"]
    runtime --> session["session<br/>GameSession、注册表克隆、剪贴板"]
    workspace --> session
    workspace --> loading["loading<br/>LoadingJob、分阶段构造"]
    workspace --> game["game<br/>GameWorld 状态根与只读视图"]
    session --> game
    edit --> game
    edit --> model["model<br/>WorldModel：地图、元件、线路、引脚、地图物、显示分组"]
    edit --> assemble["assemble<br/>装配、增量维护、绑定表"]
    sim --> assemble
    sim --> model
    game --> model
    game --> sim
    model --> registry["registry<br/>注册表、地块类型、度量、规则"]
    assemble --> plan["plan<br/>元件定义 × 维度 → 构建计划"]
    plan --> prim["prim<br/>原语、表达式、栈式程序"]
    plan --> registry
    assemble --> core["ccineud-core::World"]
    prim --> core
    runtime --> common["ccineud-common<br/>proto 消息 · registry 注册表结构 · content 内容包"]
    session --> registry
    loading --> session
    file --> session
    file --> lib["ccineud-lib<br/>MainLoop / MainCtx / Storage"]
```

依赖单向向下：`registry` 与 `prim` 是纯数据与纯函数；`plan` 依赖 `registry`/`prim`；`model` 里的 `WorldModel` 依赖 `registry`（只读），`model/map` 的 `TerrainCache` 只依赖 `registry` 的 `mapgen` 与模型的地图状态；`assemble` 依赖 `model`、`plan`、`core`；`sim` 依赖 `assemble`、`core`、`registry`；`game` 组合 `model`（含区块缓存）/`assemble`/`sim` 并定义状态根 `GameWorld`；`game/view` 只读借用 `model`/`assemble`/`sim` 的字段、不提供可变入口，也不被 `edit`/`file`/`runtime` 依赖；`session` 是单个文档的会话（`GameSession`：`GameWorld` + 注册表克隆 + 剪贴板）；`workspace` 持有全部打开的 `Document`、激活文档与 `DocId` 发号，只做文档级生命周期与激活，不解释世界；`loading` 把 `LoadingJob` 分 tick 推进成 `GameSession`；`edit` 依赖 `game`、`model`、`assemble`、`registry`；`sim` 依赖 `assemble`/`core`；`file` 负责文件索引（`FileEntry`/`FileId`）、`GameSession::to_bytes` 的读写、自动保存与退出冲刷，依赖 `session`/`game`/`core`/`common` 与 `lib` 的 `Storage`；`runtime` 组装全部并实现 `MainHandler`，把消息按 `DocId` 路由到对应文档。`common::proto` 不依赖 `model`（消息是扁平数据），由 `runtime` 做双向转换；`content` 只依赖同 crate 的 `proto`/`registry`，由产品侧的 `ContentSource` 在启动时调用 `content::build()`，`Game` 负责加载、校验与刷新；render 依赖 `ccineud-common` 但只用 `proto`/`registry`，不启用 `content` feature，仍从消息里拿注册表。`registry` 里另有两个纯函数子模块：`mapgen`（图层求值、地块规则、区块生成、起始场景与放置谓词求值）与 `line_geometry`（挂点解析、识别骨架、长度折线与折线长度），main 与 render 都调用同一份实现，保证预览与权威校验不分叉。

### 模块清单

| 模块 | 内容 |
|:--|:--|
| `id` | 句柄、竞技场（`Slab<Slot<T>>`）、`ObjId` 分配与反查、墓碑 |
| `registry` | 注册表、元件定义索引、地块类型/度量/标签/数据表、规则、内容哈希、启动校验 |
| `prim` | 原语定义、表达式 AST 与栈式程序、维度展开辅助 |
| `plan` | 元件定义 × 维度 → `BuildPlan`、计划缓存、部件编号 |
| `model` | `WorldModel`、模型版本、对象注册与 `ObjId` 反查 |
| `model/map` | 区块缓存与加载/卸载、`ChunkEdit` 应用、地块查询；区块生成、图层求值与放置谓词委托给 `common::registry::mapgen` |
| `model/element` | 元件实例（含杆塔等结构元件）、端口、抽头、架空线挂点、地图端口锚点、放置、单线图分组 |
| `model/line` | 线路、路由节点（含挂点引用）、导体型号、线路组识别（纯派生） |
| `model/prop` | 地图物（装饰、外观件） |
| `model/connect` | 引脚（含地图锚点）、电气网络推导 |
| `model/bundle` | 显示分组 |
| `model/params` | 参数值、状态值 |
| `assemble` | 装配入口、增量维护、绑定表 |
| `assemble/line` | 线路组的多相 π 型装配、短线路的纯电阻装配与矩阵重算 |
| `assemble/net` | 内部网络节点分配与 `NetKey` 索引 |
| `assemble/binding` | 绑定表（网络/部件 ↔ core 句柄、所有权）、校验与重映射 |
| `sim` | 时钟与流速、推进、注入刷新、显示表、告警、统计、历史 |
| `sim/scene` | 显示表与快照抽取（度量访问器） |
| `edit` | 命令批、校验、提交、撤销栈 |
| `game` | `GameWorld` 状态根 |
| `game/view` | `GameWorld` 的只读 getter 族与 `ObjId` 反查（mod API 面） |
| `session` | 单个文档的 `GameSession`（世界 + 注册表克隆 + 剪贴板） |
| `workspace` | `Workspace`、`Document`、`DocId` 发号、打开/关闭/激活与文档状态 |
| `loading` | `LoadingJob` 的分阶段构造（新文件、打开文件）、`Busy` 进度 |
| `file` | 文件索引 `FileEntry`/`FileId`、`FileKind` 识别、读写/删除/改名、自动保存、`settings` 与 `recent` |
| `store` | `GameSession` 的二进制编解码与打开文件解码（文件字节 ↔ `GameWorld`） |
| `runtime` | `Game`（`MainHandler`）、`AppMode`、`ContentSource`、`GameConfig`、消息路由（按 `DocId`）、出站队列 |
| `common` | `ccineud-common` 的再导出、注册表适配、`mapgen`/`line_geometry` 的再导出、`ErrorCode` ↔ 本地化文本键的查询与 `ObjId` ↔ 句柄转换（消息、错误码与注册表类型定义在 `ccineud-common`） |

## 术语映射

| 概念 | 代码 |
|:--|:--|
| 游戏实例（组合根） | `Game`：实现 `MainHandler`；持有内容来源、注册表、`GameConfig`、`Workspace`、编号高水位与协议状态；不直接持有世界 |
| 全局模式 | `AppMode`：`Boot` / `Workspace` / `Fatal { error }`；没有「主菜单」这一世界生命周期，起始页是工作区没有文档时的渲染页 |
| 工作区 | `Workspace`：全部打开的 `Document`、激活文档与 `DocId` 发号；工作区可以为空（起始页），也可以同时打开多个文档 |
| 文档 | `Document`：一个打开的标签页 = 一份文件；带 `DocKind`/`EditorKind`/标题/绑定文件/脏标记/`DocState`，内容为 `Loading { job }` 或 `Loaded { session }` |
| 文档编号 | `DocId`：跨 crate 的打开实例编号（`u64` 自增、实例内不复用、不进文件），渲染的标签页与全部文档级消息用它路由 |
| 文件 | `FileEntry`：`Storage` 里的一份持久化文档；`FileId` 是它的编号，`FileKind` 是类型，`name` 是显示名；文件内容由 `GameSession::to_bytes` 编码 |
| 文件类型 | `FileKind`：`Save`（存档文件，游戏编辑器打开）与 `Map`（地图文件，场景编辑器打开；首版不实现）；`EditorKind` 是打开它的编辑器 |
| 文档状态 | `DocState`：`Loading` / `Running` / `Paused` / `Failed` / `CoreInvalid`；按单个文档派生，不改变其它标签页 |
| 游戏会话 | `GameSession`：一个文档的一次打开生命周期；持有世界、注册表克隆与剪贴板；关标签即销毁 |
| 状态根 | `GameWorld`：`WorldModel` + `TerrainCache`（区块缓存，运行期）+ `Simulator`（含 `SceneCache`）+ `RunState`（含撤销栈、告警、历史、统计）+ 渲染 UI blob；存档只编码 `WorldModel`、`Simulator` 的持久段、`RunState` 的持久段与 UI blob |
| 剪贴板 | `Clipboard`：`CopySelection` 写、`Paste` 读的临时对象集合（两个视图的位置与相对偏移）；由 `GameSession` 持有，运行期状态，不进存档；跨文档粘贴留作扩展 |
| 只读世界视图 | `GameWorld` 的 getter 族（`game/view`）：世界元素、线路组、绑定表与运行状态的只读入口，测试与 mod API 共用 |
| 世界模型（内容） | `WorldModel`：地图、元件、线路、地图物、引脚、显示分组与模型版本 |
| 运行状态（时钟与运行） | `RunState`：仿真时间、流速、暂停、撤销栈、告警表、历史环与统计缓存；由 `GameWorld` 持有，只有 `mode`/`start_of_day`/`sim_time`/`speed`/`paused`/`load_level`/`objectives` 进文件 |
| 会话仿真配置 | `core::Config`：由 `GameWorld.sim.core` 持有并随 core 存档 blob 保存；产品路径不改，testkit 只注入运行时可调项 |
| 游戏配置 | `GameConfig`：新建文件时的配置模板（`default_sim`）与上次场景预设；`last_map` 从 `settings` 刷新，不进文件；由 `Game` 持有。流速与暂停是每个文档自己的运行状态，不再全局记忆 |
| 仿真器 | `Simulator`：持有一份 `core::World`、装配映射、绑定表与 `SceneCache`；由 `GameWorld` 持有 |
| 注册表 | `Registry`：元件定义、地块类型、度量、单位、标签、数据表、规则；不可变，带内容哈希；`Game` 持有主副本，打开文档时克隆给 `GameSession`；一个进程内全部打开的文档共享同一 `content` 哈希 |
| 元件定义 | `ElementDef`：一种元件/线路/地图物的数据定义；`Id<ElementDef>` 是它的稠密下标 |
| 预设 | `Preset`：元件定义的参数默认值集合（如「220 kV 户外断路器」「Dyn11」） |
| 维度 | `Dims`：元件定义声明的结构维度（导体数、相数……）的取值 |
| 参数 | `ParamSet`：按元件定义 schema 的定长值表（建造参数） |
| 状态 | `StateSet`：按元件定义状态槽的定长值表（开关、分接头、机组、投切） |
| 原语 | 电气原语（core 的 `ElementData` 变体）、结构原语、空间原语、数值原语 |
| 构建计划 | `BuildPlan`：元件定义 × 维度展开出的扁平原语序列与表达式程序 |
| 装配 | `assemble(&WorldModel, &Registry) -> (Netlist, Assembly)`（纯函数整体装配）与增量维护的 `Assembly` |
| 元件实例 | `Element`：元件定义 + 维度 + 参数 + 状态 + 端口 + 挂点 + 两个视图的放置 + 分组；所有元件同构，没有站址归属 |
| 线路 | `Line`：连接两个引脚的单导线两端电气支路，路由由拐点与「杆塔 + 挂点」给出；长度低于阈值时按纯电阻装配 |
| 线路组 | `LineGroup`：装配期由模型自动识别的多相线路，成员是若干 `Line`；`Mutual` 组按 $n$ 端口 π 型装配，`Resistive` 组按每组 $n$ 只电阻装配；派生结构，不是对象、不进存档 |
| 识别键 | `RouteKey`：线路组的成因——两端端锚点 + 识别骨架（`Waypoint` 坐标 + 塔的 `Id<Element>`）；塔位与挂点不进识别键，所以挪塔不拆组 |
| 长度折线 | 组长度 $\ell$ 的取值折线：两端元件占地中心 + `Waypoint` + 塔位中心；只服务电气参数与模式判定，不参与识别 |
| 杆塔 | `Element`：结构元件，没有电气端口与电气原语，但有架空线挂点；被线路的路由节点引用，可多回共用 |
| 路由节点 | `RouteNode`：线路路径上的一项，无杆塔的拐点，或对杆塔元件上某个挂点的引用 |
| 挂点 | `RoutePort`：结构元件上的架空线几何锚点（不是引脚、不导电）；一个结构元件可有多个，`route_port` 是它在元件内的下标 |
| 地图物 | `Prop`：纯地图外观对象（树、围栏、车辆） |
| 端口 | `Port`：元件的对外连接点；分固定端口与抽头 |
| 引脚 | `Pin`：端口的运行时连接点，线路接在引脚上 |
| 地图锚点 | `Pin.map`：引脚在地图上的三维位置，由注册表端口锚点与元件放置解析；抽头没有地图锚点 |
| 子树/抽头 | 元件定义内部网络上的动态连接点（母线、接地网、电缆接头） |
| 电气网络（节点） | `Net`：同一元件内「内部网络 + 绑定端口 + 抽头」的等价类；一个内部网络对应一个 core 节点，元件之间只经 `Line` 的支路相连 |
| 地 | 全局「地节点」（core 参考节点）与全局「接地网节点」 |
| 分组 | `GroupId`：元件的单线图分组标记，同 id 的元件用一个派生方框框在一起；不是对象、不进装配 |
| 显示分组 | `Bundle`：三相回路、单线/展开、成组/拆组的显示单位 |
| 地块类型 | `Tile`：地块的表面类型、属性标签与放置闸门（按 `Element`/`Prop` 的标签决定能放什么） |
| 地块格子 | `TileCell`：`Id<Tile>` + 高程 + 外观变体；区块的解码形态 |
| 区块 | `LoadedChunk`：32 × 32 地块的 `ChunkTerrain` + 缓存元数据；只含地形，不含对象；缓存不进存档 |
| 区块缓存 | `TerrainCache`：已加载区块、加载队列与淘汰状态；派生自 `(seed, MapSpec, ChunkEdit)`，不进存档 |
| 地图规格 | `MapSpec`：地形生成器、图层、高程层与地块规则；不可变，可被多个场景预设共享 |
| 场景预设 | `MapPreset`：完整开局场景 = `MapSpec` + 起始场景；「新建文件」dialog 选择它，没有单独的「开局」维度 |
| 标签 | `Tag`：字符串键；注册表分配 `Id<TagDef>`，运行时用 `TagSet` 位集；`ElementDef.tags` 是放置闸门的输入 |
| 显示表 | `SceneTable`：给渲染的量表（行 = 对象 × 度量） |
| 度量 | `Metric`：一条可取值的量定义（单位、小数位、取值来源） |
| 快照值 | `SceneValues`：与显示表逐行对齐的一组 `f32` |
| 绑定表 | `Binding`：网络/部件 ↔ core 句柄的读数索引与所有权表，随 `GameWorld` 一起编码 |
| 对象编号 | `ObjId`：跨 crate 的对象身份，全进程自增、永不复用、不进存档；多个打开的文档共享同一发号空间 |
| 命令 | `CmdOp`：建造/接线/参数/改名等进入撤销栈的编辑；随 `Cmd` 消息成批下发 |
| 运行操作 | `RuntimeOp`：状态槽、流速等不进撤销栈的操作 |
| 诊断 | `Diag`（core 的 `Diagnostic` 映射）与 `Alarm`（main 按规则判定） |
| 文档状态（线协议） | `SessionState`：每个文档的 `Loading/Running/Paused/Failed/CoreInvalid`，由 `DocState` 与 `RunState` 派生；`Boot`/`Fatal` 是全局 `AppMode` |

## 世界模型

### 基础类型与常量

```rust
struct DiagramPos { x: i32, y: i32 }        // 单线图坐标，1/4 图面单位
struct GeoPos { x: f64, y: f64 }            // 地图平面坐标，米；地块边长 16 m
struct GeoPos3 { x: f64, y: f64, z: f64 }   // 地图三维坐标：平面 x/y + 离地高度 z（米，不含地形高程）
struct TileRect { x: i32, y: i32, w: i32, h: i32 }
enum End { From, To }
struct RoutePort { pos: GeoPos, height: f32 }  // 架空线挂点：相对元件占地中心的未旋转偏移 + 离地高度
struct GroupId(u32)                         // 单线图分组标记：同 id 的元件画一个方框
struct ConductorType(u16)                   // 线路/电缆型号：注册表数据表的行号
struct Dims(Vec<u32>)                       // 按元件定义的 dims 顺序；导体数、相数等
// 全部索引句柄都是 `ccineud-util` 的 `Id<T>`，T 只是类型标记：`Id<ElementDef>`、`Id<MapSpec>`、
// `Id<MapPreset>`（场景预设）、`Id<Tile>`、`Id<TagDef>`、`Id<Metric>`、`Id<Element>`……
```

地块边长 16 m 是首版常量，写在内容里以便调整；地图与单线图的单位换算只发生在装配与视图边界，模型内部不混用两种坐标。

### 句柄与竞技场

main 的句柄与 `ccineud-core` 同形：一个 `u32` 槽位下标，不带代数（generation）；两侧的句柄与槽位容器都来自 `ccineud-util`。`Id<T>` 同时服务两类下标：竞技场槽位（`Id<Element>` 等，由 `Slab` 分配并复用）与注册表/元件定义内的稠密下标（`Id<ElementDef>`、`Id<Tile>`、`Id<ParamDef>` 等，只由内容按稳定键排序分配、之后不可变）；两者都是 `u32` 下标，靠 `T` 区分。无代数的代价是槽位复用后旧句柄会静默指向新对象，所以句柄只在 main 内部短距离使用，生命周期由 main 自己维护；跨 crate 的对象身份另用 `ObjId`（见下节）。

```rust
struct Id<T> { index: u32 }                  // 已定义在 `ccineud-util`；这里只示意形状，T 只是类型标记
struct Slot<T> { obj: ObjId, value: T }      // `Slab` 槽位里的载荷：对象 + 它的编号
// 每个对象类一个竞技场：`elements: Slab<Slot<Element>>` 等（`Slab` 来自 `ccineud-util`）
```

- 分配优先复用空闲槽位（空闲链，后进先出），新对象带着 `WorldModel` 分配的 `ObjId` 一起作为 `Slot<T>` 写进 `Slab`；删除把整个槽位交还空闲链。`Slab` 自己不发号。
- 句柄不带代数：槽位空时解引用被拒绝（越界或空槽都算「不存在」），槽位一旦被复用就无从分辨旧句柄。main 自己的规则是**删除对象时同步清掉模型里对它的全部句柄与引用**，撤销持有对象快照、异步存档持有 `GameSession::to_bytes` 编出的字节，不靠句柄判活（见「撤销与重做」）。
- 各对象的句柄直接写 `Id<Element>`、`Id<Line>`、`Id<Prop>`、`Id<Pin>`、`Id<Bundle>`，不另起别名。竞技场按类型分开（元件、线路、地图物、引脚、显示分组），每个是独立的 `Slab`，句柄类型互不通用。
- 遍历一律按 `index` 升序（`Slab` 的迭代器天然如此）；需要「按内容排序」时用显式排序键（如 `(def, element)`），不用哈希。
- 不提供跨竞技场的对象图；引用一律是句柄，解引用时只判越界/空槽并转成诊断或忽略。

### 对象编号（ObjId）

渲染不能持有 main 的槽位句柄：槽位会被复用，渲染发出的旧下标在 main 侧无法分辨。因此 main 给每个对象另发一个自增编号，作用与 Minecraft 实体的 networkId 相同；它只是两侧同步用的编号，不写进存档：

```rust
struct ObjId(u64)                            // main 实例内自增、永不复用；不进存档
enum ObjSlot { Element(Id<Element>), Line(Id<Line>), Prop(Id<Prop>),
               Pin(Id<Pin>), Bundle(Id<Bundle>) }
```

- **分配**：对象创建时从所属文档的 `WorldModel.next_obj` 取号并 +1；`Game.ids` 是全进程的高水位，处理每个文档的操作前把它的 `next_obj` 置为 `Game.ids`，操作后回写，因此多个文档共享同一个编号空间。进程刚起时为 0；新建文件、打开文件与撤销恢复都以当前高水位续号，文档关闭也不回退。删除不退号，撤销不换号；打开文件按固定顺序给读入对象重新发号，结束后把 `Game.ids` 推到该值。一个编号在本实例内只属于一个逻辑对象：撤销恢复同一对象是唯一的重现，其余情况下编号永不落到另一个对象上，跨过打开/关闭文档的旧命令也只会解析失败。分配顺序只由模型与 `DocId` 升序决定（新建按创建顺序、打开按竞技场类型顺序 + 槽位升序）。
- **存址**：每个占用槽位记住自己对象的 `ObjId`（槽位载荷 `Slot.obj`），`WorldModel.objects` 是 `ObjId → ObjSlot` 的反查索引。两者都只服务消息边界、都是运行期状态：不存进文件，打开文件时随发号一起重建。
- **边界**：出站消息（`WorldFull` / `WorldDelta` / `Table` 的 `Subject` / `Ack` / `Diag` / `Alarms` / `Log`）与入站命令（`Cmd` 里的 `CmdOp`、`Ops` 里的 `RuntimeOp`）一律用 `ObjId` 指代对象；`runtime` 做 `ObjId ↔ 句柄` 的翻译，其余模块只见句柄。渲染侧同理：对外只认 `ObjId`，内部用自己竞技场的普通句柄（见 `ccineud-render.md`）。
- **撤销保留编号**：撤销重建对象时沿用墓碑里的 `ObjId`，槽位空闲就写回原槽位、否则分配新槽位并重写模型内引用；渲染手里的编号与选择因此一直有效，不需要重同步。
- **解析失败即报错**：已删除对象的 `ObjId` 只有在撤销/重做把它恢复之前查不到；恢复后重新可见，并且仍是同一对象。同一编号不会命中新对象，所以渲染发来真正失效的编号时返回 `UnknownObject`。
- **编号用尽**：`next_obj` 到达 `u64::MAX` 时新对象创建以 `IdExhausted` 失败（不 panic、不回绕、不复用）；已存在的对象仍可编辑、撤销与存档。

骨架：

```rust
struct WorldModel {
    seed: u64,
    map: TileMap,
    elements: Slab<Slot<Element>>,       // 全部元件（电气设备、居民楼、杆塔等结构元件）
    lines: Slab<Slot<Line>>,
    props: Slab<Slot<Prop>>,             // 纯地图外观
    pins: Slab<Slot<Pin>>,
    bundles: Slab<Slot<Bundle>>,
    next_obj: u64,                       // 下一个 `ObjId`；运行期状态，不进存档
    objects: BTreeMap<ObjId, ObjSlot>,   // 派生反查索引，打开文件时重建
    version: u64,                        // 对象模型版本：任何一批对象/装配相关改动或状态槽写入提交后 +1（不论 core 的 `finish_edits` 是否接受）；纯地块覆盖只递增 TileMap.edit_epoch
}
```

`WorldModel.version` 是**对象模型版本**而不是 core 提交版本：只要有对象/装配相关改动就递增，消息里带它用于重同步与「显示表是否过期」的判定（见「消息协议」）。纯 `SetMapEdit` 批只递增 `TileMap.edit_epoch`，不推进 `WorldModel.version` 与 `Binding.world_version`，也不发 `WorldDelta`；地形同步走 `Terrain` 消息。`finish_edits` 被拒时版本仍前进、增量照发，但 `Table` 延迟到下一次成功提交；失败语义见「提交与重建」。`GameWorld` 是包住 `WorldModel`、`TerrainCache`、`Simulator`、`RunState` 与 UI blob 的状态根，见「文件、存档与设置」。

### 地块与地图

地图是无限的，按地块（tile）组织；每个地块的类型是注册表里的 `Tile`（草地、水泥地、街道、河流……），地块格子只记录「类型 + 高程 + 变体」。生成、缓存与加载以「块」（chunk）为单位，一块 32 × 32 地块：

```rust
struct ChunkKey { cx: i32, cy: i32 }
const CHUNK: i32 = 32;                                  // 32 × 32 地块
const TILES_PER_CHUNK: u32 = 1024;

struct TileCell { tile: Id<Tile>, elevation: u8, variant: u8 }    // 解码形态，4 B
// Tile 与 TilePlace 是注册表条目（地块类型与放置闸门），见「地块与场景预设」

struct TileMap {                 // 存档内容；种子在 WorldModel.seed
    map: MapSpec,                // 创建时从 MapPreset 解析并拷贝；打开文件随存档恢复
    edits: BTreeMap<ChunkKey, ChunkEdit>,
    edit_epoch: u64,             // 每次 SetMapEdit 递增；区块缓存据此判断覆盖是否失效
}
struct ChunkEdit {
    tiles: BTreeMap<u32, Id<Tile>>, // 块内下标（ly * CHUNK + lx）→ 覆盖的地块类型
}
struct ChunkEditPatch {           // 命令里的增量修改；不进存档
    set: BTreeMap<u32, Id<Tile>>,   // 写入/改写覆盖
    clear: BTreeSet<u32>,         // 删除覆盖，回到生成值
}
```

- **区块只保存地形。** 区块数据（生成结果、缓存、`ChunkEdit`）里没有元件、建筑、线路或地图物：居民楼、厂房、开关、杆塔、树木、围栏都是 `WorldModel` 的 `Element`/`Prop` 对象，始终完全加载，与区块加载/卸载无关。地形生成器不创建世界对象；起始区域的既有设施由场景预设的起始场景一次性生成为普通对象（见「地块与场景预设」的「起始场景」）。地块类型、区块与 `ChunkEdit` 都不是 `WorldModel` 对象，没有 `ObjId`、不进 `objects`、不参与命令的对象引用。
- **地块类型在注册表里。** `Id<Tile>` 是 `Registry.tiles` 的稠密下标；每种地块有外观、属性标签与放置策略。`Tile.tags` 是地块自身的属性（水面、道路、可建设、保护区……），供地图生成规则与放置谓词引用；`Tile.place` 是**放置闸门**，按 `Element`/`Prop` 元件定义的标签决定这一块能放什么、不能放什么。
- **标签是字符串键。** 内容用字符串声明标签（如 `"building"`、`"tower"`、`"water"`），注册表按稳定键排序分配 `Id<TagDef>`，运行时用 `TagSet` 位集；`TagDef` 带字符串键与本地化键。`Element` 与 `Prop` 的标签来自元件定义（`ElementDef.tags`），实例不单独带标签。
- **放置 = 地块闸门 + 元件定义的谓词。** 放置或移动时，对占地的**每个地块**先求值 `Tile.place`：`deny` 命中即拒绝；`allow = Some(非空)` 时元件定义的标签必须至少命中一个；`None` 不限；`Some(空)` 一律拒绝。通过后再求值元件定义的 `PlaceRules.predicate`（坡度、高程、占用、邻接等）。`Line` 不做地块闸门；杆塔作为 `Element` 照常校验。
- **地图生成。** 地形、水系、道路、土地利用由 `(MapSpec, seed, chunk)` 经确定性哈希与图层求值生成：没有系统随机、没有外部资源文件，同一份种子在任何平台生成同一块地。每个场景预设引用一份 `MapSpec`；生成算法、图层与规则见「地块与场景预设」。
- **区块生命周期由视口驱动。** main 按 render 的 `TerrainRequest.focus`（地图视图相机焦点的块坐标）与可见块列表维护加载集：可见块加一圈余量进入加载队列，按到焦点的距离排序并在每 tick 的地形预算内生成；不再被请求的块在迟滞窗口后卸载。加载/卸载只影响地形缓存，不影响模型、仿真与存档。
- **玩家改动是稀疏覆盖。** 铺地只记 `ChunkEdit.tiles` 的「块内下标 → 覆盖类型」，覆盖在生成结果上。首版只允许覆盖地块类型；高程与变体编辑留作扩展。存档只需要种子、`MapSpec` 与覆盖，不需要整块地图或区块缓存；拆房/拆建筑走普通的 `Remove`，因为它们是对象。

#### 区块存储（`PackedIntArray` + 调色板）

区块的地形按三个通道分别存储，每个通道是一个调色板容器；1024 个格子压进 `u64` 数组，不保存 `Vec<TileCell>`：

```rust
struct PackedIntArray {
    bits: u8,          // 每项位数；0 = 单值/空
    len: u32,          // 项数，区块固定 TILES_PER_CHUNK
    words: Vec<u64>,   // 紧密打包，低位在前；一个项可以跨两个字
}

struct PalettedArray<T> {
    palette: Vec<T>,   // 空 = 直接模式（索引就是值）；单值容器长度为 1
    data: PackedIntArray,
}

struct ChunkTerrain {
    tiles: PalettedArray<Id<Tile>>,      // 地块类型
    elevation: PalettedArray<u8>,      // 高程（米，u8）
    variant: PalettedArray<u8>,        // 外观变体
}
```

- **打包**：第 `i` 项的位起点是 `i * bits`，读写所需的一个或两个 `u64` 字并处理跨字；`fill`/`get`/`set`/`from_fn` 都按项数线性遍历，不做逐项分配。
- **三种形态**：单值（`bits = 0`，整块同值）、局部调色板（`bits = max(1, ceil_log2(palette.len()))`，索引指向 `palette`）、直接模式（`palette` 为空，索引就是值本身）。写入新值时先查调色板；局部调色板放不下（超过 256 项或位数超过 8）就整体转直接模式。
- **三个通道**：地块类型通常只要 4–8 位；高程取值多、很快转 8 位直接模式；变体只有少数几种、保持小调色板。整块同类型的水面或同一高程会压成单值容器（几乎零数据）。
- **规范化**：导出或逐位比较前把调色板按值升序重排并重映射索引（`compact`），单值容器压成 `bits = 0`；运行时调色板保持首次出现顺序。生成器按固定的单元格顺序写出，首次出现顺序因此是确定的，所以同一块卸载后重载逐位相同。
- **内存**：1024 项 × 每通道 4–16 位，典型 1–4 KB/块；缓存预算只影响内存，不改变任何语义。

#### 区块加载、卸载与地形生成

```rust
struct TerrainCache {                  // GameWorld 的运行期缓存；不进存档
    seed: u64,                                 // 缓存对应的世界种子
    map_hash: u64,                             // 缓存对应的 MapSpec 规范化哈希
    loaded: BTreeMap<ChunkKey, LoadedChunk>,   // 按 key 升序，便于稳定遍历
    pending: VecDeque<ChunkKey>,               // 待生成队列，按到焦点的距离排序
    focus: ChunkKey,                           // 最近一次 TerrainRequest 的视口中心
    use_clock: u64,                            // 单调递增的访问序号，给 LoadedChunk.last_used 发号
}

struct LoadedChunk {
    key: ChunkKey,
    terrain: ChunkTerrain,
    edit_epoch: u64,                           // 生成时应用的 ChunkEdit 版本
    dirty: bool,                               // 有编辑待回发 Terrain
    last_used: u64,
}
```

`map_hash` 是 `MapSpec` 的规范化哈希，只用于缓存失效，不参与存档或协议；`generate_chunk` 仍接收完整的 `&MapSpec`。

- **坐标换算**：地块坐标 `(tx, ty)` 到块键 `(tx.div_euclid(CHUNK), ty.div_euclid(CHUNK))`；块内局部坐标是 `tx.rem_euclid(CHUNK)`、`ty.rem_euclid(CHUNK)`，下标 `idx = ly * CHUNK + lx`。负坐标一律用欧几里得除法，跨原点不会出现负数下标；块键到绝对坐标的乘法用 `i64` 中间值，`i32::MIN/MAX` 附近的键不溢出（越出 `i32` 地块坐标时以 `CoordinateOutOfRange` 拒绝）。
- **请求**：render 发 `TerrainRequest { req, focus, visible }`；`focus` 是地图视图焦点的块坐标，`visible` 是当前需要 LOD0 地形的块列表。游戏没有独立的玩家实体，这里的「玩家位置」就是地图视图焦点；main 不另存相机或角色位置。main 把 `visible` 当请求，加载集是 `visible` 加以 `focus` 为中心的一圈余量（首版 1 块）。
- **排队与预算**：缺块按到 `focus` 的切比雪夫距离升序、同距离按 `(cy, cx)` 升序进队列；每 tick 在仿真之后、出站消息之前用剩余预算生成（首版 2 块 / tick），生成的块立即入缓存并回 `Terrain`。
- **生成**：`mapgen::generate_chunk(map: &MapSpec, seed, key) -> ChunkTerrain` 是纯函数：`Uniform(Id<Tile>)` 直接填同一地块（高程 0、变体 0）；`Seed(u64)` 按固定图层顺序求值每个地块的高程与地块规则，再应用 `ChunkEdit`。生成只依赖世界坐标、种子与 `MapSpec`，不读相邻块的运行期状态，所以与加载顺序无关、块边界连续。
- **覆盖**：`ChunkEdit` 在生成时覆盖；块已加载时收到 `SetMapEdit` 就直接改受影响的格子并回发该块 `Terrain`，不整块重生成。改变地块类型不会移动或删除已有对象；之后放置按新类型校验。
- **卸载**：连续 `UNLOAD_DELAY`（首版 300 tick = 5 s）没有被请求且不在焦点余量里的块被移出缓存；缓存超过预算（首版 4096 块，是缓存预算而非语义上限）时按最近使用时间淘汰。卸载只丢地形缓存，`ChunkEdit` 留在模型里，重载后覆盖照旧生效。
- **换图/打开文件**：`WorldFull` 换种子或 `MapSpec` 时清空缓存与队列；同一 `(seed, map_hash)` 的重同步保留缓存。缓存条目按 `(seed, map_hash, ChunkKey)` 校验，`ChunkEdit` 变化使对应块失效。
- **命令需要地形**：放置、移动校验所需的块若不在缓存里，同步生成这一块（单块、不走队列）并在本批命令期间钉住；校验完成即可正常淘汰。`SetMapEdit` 只写覆盖，不需要预先加载块；块已加载时顺手修补并回发 `Terrain`。命令结果因此不依赖 render 是否刚好请求过该块。
- **地形不是仿真输入**：装配、推进、统计、告警都不读地形；区块加载/卸载不会改变任何电气结果或确定性轨迹。

#### 起始场景

起始区域的既有城镇、居民楼、树木、围栏与种子/示例电网是普通世界对象，不是区块里的装饰：

- `MapPreset.startup` 给出有限起始区域、有序 `SceneRule` 列表与可选的 authored `fixture`；`mapgen::build_startup_scene(preset: Id<MapPreset>, seed, &Registry)` 只在新世界创建时跑一次，输出有序的 `StartupPlan`。
- `SceneRule` 是程序化规则：按规则声明顺序、`(cy, cx)` 升序遍历起始区域；候选地块满足 `density` 哈希、`spacing`、占地完全落在 `startup.region` 内、地块闸门、元件定义的谓词且不重叠时，按元件定义预设的维度/参数/状态生成一个 `ScenePlacement`，单线图位置由 `SceneRule.diagram` 的 `DiagramGrid` 按第 k 个实例顺延。它适合城镇、居民楼、树木、围栏等可随地形落位的装饰/建筑。
- `fixture` 是 authored 场景程序：`SceneOp::Place` 给出精确元件定义、预设、维度、参数、状态、地图占地与单线图位置，`SceneOp::Connect` 用局部对象 id + 端口下标给出线路两端、导体型号、路由与参数。种子电网、示例电网这类需要精确拓扑的场景必须走它，因为程序化规则无法表达“这条线接这两个元件的这两个端口”。首版 `SceneEndpoint` 只引用固定端口；抽头等动态连接点留作扩展。
- 生成顺序固定：先执行 `fixture` 的 `Place`，再按 `SceneRule` 扫描，最后执行 `fixture` 的 `Connect`。这样精确电网先占住站址，城镇规则按 `Free` 绕开；连线在所有引脚存在后统一建立。`StartupPlan` 依次给出 `fixture_places`、`rule_placements`、`fixture_connects`。
- main 对 `fixture` 的 `Place` 用与 `Place` 相同的校验与模型注册，对 `Connect` 用与 `DrawLine` 相同的校验与注册（线路角色、导体表、端点端口、路由杆塔、参数 schema 全部照常检查）；这些初始对象不进撤销栈。命令需要地形时同步生成区块，起始场景的执行也不依赖区块缓存是否已就绪。
- 生成结果只由 `(MapPreset, seed)` 决定；`fixture` 顺序与规则扫描顺序都固定，所以槽位与 `ObjId` 分配确定。产物与普通对象没有区别：可选中、可拆除、随存档保存、始终加载。
- 打开文件不重跑起始场景，也不保存 `StartupScene`；产物就是存档里的普通 `Element`/`Prop`/`Line`。起始区域之外没有既有设施，只有地形。

### 放置与单线图分组

引擎里没有站址、厂站、负荷区这一类容器对象：每个元件都是独立的地图对象与单线图对象，位置、朝向、参数与分组都直接存在元件上（结构见下节「元件与线路」）。由此：

- 元件之间没有从属、归属或容器关系；放置、移动、旋转、改参数、删除、撤销、存档与消息对全部元件走同一条通用路径。厂站外观（围墙、道路、主控楼、冷却塔等）由普通元件与地图物手工摆放，不再有「站址外观块」；也不再自动扩建、自动打包或自动找空位。
- **地块决定能放什么。** `Element`/`Prop` 的元件定义标签（`ElementDef.tags`）与占地下每个地块的 `Tile.place` 求值：`deny` 命中即拒绝，`allow` 非空时至少命中一个才可放。通过闸门后再求值 `PlaceRules.predicate`；地块类型本身不是对象、不进模型，也不因放置而改变。
- 元件的地图位置是**必填**的（`Placement.map`），单线图位置对**有电气端口的元件**是必填的（`Placement.diagram`）；没有电气端口的结构元件（首版是杆塔）可以不落单线图。
- 接地不再有「站」这个单位：世界只有一个全局**接地网节点**与一个全局**地节点**，详见「电气装配」。带 `grounding` 标签的元件定义（首版是接地网）用一只 `Resistor` 把接地网节点接到地节点；世界里有几个接地网元件就有几条并联的接地电阻。

```rust
struct GroupId(u32)                    // 单线图分组标记；不是对象、不进装配
```

- **分组只影响单线图绘制。** `Element.group: Option<GroupId>` 是元件上的一个普通整数字段：同一个 `group_id` 的元件在单线图上用一个方框框在一起。方框是**派生几何**（成员符号外接矩形 + 内边距，`Visuals.size` 与 `Placement.diagram` 决定），不进模型、不进存档、没有自己的对象与 `ObjId`；main 在装配、校验、存档、告警里都不看它，render 按自己的镜像计算并绘制。
- **分组不是容器。** 同组元件不共享电气网络、放置、生命周期或撤销项；删除一个元件不影响同组其它元件，把元件移进移出分组只是改一个字段。
- `group_id` 由命令给出（渲染维护本地自增编号，打开文件后按现存最大值续号）；main 不分配、不去重。同一个 id 被两组元件用时它们就画在同一个框里，这只会影响外观，不构成错误。
- `SetGroup` 的成员只能是元件：空成员列表是空操作（成功、不改任何字段）；重复成员去重；出现线路/引脚/地图物成员时整条命令失败（`RoleMismatch`，`cmd_index` 指向该成员）；`group = None` 清除这批成员的组。

### 元件与线路

**元件实例。** 一个 `Element` 就是「元件定义 + 维度 + 参数 + 状态 + 端口 + 挂点 + 两个视图的位置 + 分组」。母线、开关、变压器、居民楼、站用变、分布式电源与杆塔等结构元件都走同一套结构，彼此完全独立：

```rust
struct Element {
    def: Id<ElementDef>,
    preset: u16,                      // 元件定义里的预设索引：参数默认值 + 显示名
    name: String,                     // 玩家起的名字；空 = 显示预设/元件定义名
    dims: Dims,                       // 导体数/相数等结构维度
    placement: Placement,             // 地图与单线图的位置互相独立
    params: ParamSet,                 // 建造参数，按元件定义 schema
    states: StateSet,                 // 运行状态，按元件定义的状态槽
    ports: Vec<Id<Pin>>,                // 固定端口，按元件定义的端口顺序
    taps: Vec<Id<Pin>>,                 // 抽头：挂在元件定义声明的内部网络上
    route_ports: Vec<RoutePort>,      // 架空线挂点（结构元件），按元件定义顺序即 `route_port` 下标
    group: Option<GroupId>,           // 单线图分组框标记
    bundle: Option<Id<Bundle>>,         // 显示分组
}

struct Placement {
    diagram: Option<(DiagramPos, u8)>,     // 单线图坐标 + 旋转；None = 不落单线图（无电气端口的结构元件）
    map: (TileRect, u8),                   // 地图占地 + 旋转；全部元件必填
}
```

- `dims` 决定结构（导体数/相数），与 `features.md` 的「端子而非相」一致：引擎只认维度值，不认「三相」这个语义；三相只是「维度 = 3 + 元件定义的接法展开」。线路不在此列：一条 `Line` 是单导线，三相线路是三条独立的 `Line`（装配时识别成一组多相线路组，见「多相线路组」）。
- `params` 是建造参数（容量、电压比、阻抗、户数、曲线……），进撤销栈；`states` 是运行状态（开关位置、分接头、机组出力/励磁、投切组数），不进撤销栈。
- **每个元件都有地图模型与地图端子锚点。** 地图模型是 `Visuals.map` 的 `MapShape`（挤出体/圆柱/圆锥/广告牌组合），地图端子锚点是 `Visuals.map_ports` 的局部三维位置；两者都是注册表数据，引擎与 render 都不按类型选图。创建、`SetParams`、`MoveMap` 与旋转后，main 把每个固定端口解析成 `Pin.map`（地图绝对坐标，见「端口、引脚与电气网络」）。**每个固定端口都必须有地图锚点**，所以任何元件都能在地图上接线。
- 居民楼就是「带地图占地与 `load`/`dwelling` 标签的元件」：地图视图画建筑轮廓，单线图在 `Placement.diagram` 画负荷符号；电气上就是每相一只电流注入。消息、存档、显示表里都只有一种元件。
- **结构元件也是元件。** 首版是杆塔：没有电气端口、抽头与电气原语，不进装配，也不落单线图（`Placement.diagram = None`）；它只有地图占地、参数（塔型、高度、横担）、外观与**架空线挂点**（`route_ports`）。放置、移动、旋转、改参数、删除、撤销、存档与消息全部走 `Place`/`MoveMap`/`SetParams`/`Remove` 的通用路径，引擎里没有「杆塔」分支，`tower` 只是内容里的标签。
- **挂点只属于结构元件。** `route_ports` 在元件创建时按元件定义 `route_ports` 的顺序解析成形（偏移与高度由参数表达式求值），顺序即 `route_port` 下标，`SetParams` 后重新求值；挂点的条数与顺序是元件定义结构，与端口一样是稳定契约，参数只能改位置与高度、不能增删挂点，不同塔型用不同元件定义或预设表达。挂点不是引脚：不参与网络合并、不产生 core 节点、不能接线路，也不进显示表与告警主体；它只是「架空线挂在塔上哪个点」的几何锚点。带电气端口或电气原语的元件定义声明挂点是内容错误（见「校验、哈希与版本」）。
- 单线图表示完全由数据决定：元件定义的 `visuals` 给出符号 id、状态变体、端口布局与默认图面尺寸；`Placement.diagram` 由玩家给出（有电气端口的元件必填）。地图表示同样完全由数据决定：`visuals.map` 是三维模型，`visuals.map_ports` 是端子锚点，`Placement.map` 给出放置。两个视图的图形互不推导，引擎不按类型选图形，也没有「居民楼画法」这类代码。
- 端口顺序由元件定义声明且稳定：装配、绑定表、显示表都按这个顺序编号，打开文件与增量重建依赖它不变。

**线路。** 线路是唯一的连接对象，也是唯一的电气支路：任何两个引脚之间的连接都是一条 `Line`，没有零阻抗的「导线」对象。一条 `Line` 是一根单导线，它的电气等效电路由装配期识别出的**线路组**给出（见下文「多相线路组」）：

```rust
struct Line {
    def: Id<ElementDef>,                // 线路定义：型号默认值与参数 schema；不声明端口与原语
    name: String,                     // 玩家起的名字；空 = 显示型号/元件定义名
    a: Id<Pin>, b: Id<Pin>,               // 两端所接的引脚（必须属于不同元件）
    conductor: ConductorType,         // 线路/电缆型号（注册表数据表行号）
    route: Vec<RouteNode>,            // a → b 的路由：拐点与「杆塔 + 挂点」
    params: ParamSet,                 // 高级参数覆盖：单位电阻/电抗/电容/相间耦合系数/载流量
    bundle: Option<Id<Bundle>>,         // 同一回路的显示分组
    length_km: f64,                   // 派生：`line_geometry` 给出的折线长度（成员自己的挂点折线）
}

enum RouteNode {
    Waypoint(GeoPos),                 // 无杆塔的路径拐点（电缆沟、架空线拐弯）
    Tower { tower: Id<Element>, route_port: u32 },   // 杆塔元件 + 该元件上的挂点下标（`Element.route_ports` 的下标）
}
```

- 一条 `Line` 是一根单导线；三相线路是三条独立的 `Line`，同一回路的三个 `Line` 默认放进同一个 `Bundle`，单线图按分组只画一条。线路没有 `dims`；装配不按导体展开，而是把同一回路的多条 `Line` 识别成一组，装成一只 $n$ 端口 π 型网络或一组纯电阻（见下文）。
- **建线即两端确定。** 两端引脚必须已存在、属于不同元件、不是同一个引脚；线路没有悬空端。删除元件会连带删除接在它引脚上的全部线路；删除抽头会连带删除接在该抽头上的线路（撤销时一起恢复）。同一个引脚可以接多条线路（多条并联支路），用来表达「一台上多条出线」。
- **路由节点的坐标由挂点给出。** 先把每个路由节点解析成地图坐标与高度（`Vec<(GeoPos, f32)>`）：`Waypoint` 就是自身坐标、离地高度记 0；`Tower { tower, route_port }` 是「塔位（该元件 `Placement.map` 占地的中心）+ 按放置旋转后的挂点偏移」，由共享的 `line_geometry::route_point` 求出，高度取挂点的 `height`。`route_port` 越界（或该元件没有挂点）即拒绝该批命令（`BadRoutePort`）。`line_geometry` 吃这份序列，返回带各点高度的折线与长度；render 用同一份折线与高度画悬链线。同一份实现另给出**识别骨架**（挂点下标与塔位不进骨架）与**长度折线**（含塔位中心），前者供线路组识别、后者供组的电气长度使用（见下文）。
- 线路的地图几何由 `ccineud-common::registry::line_geometry` 纯函数给出，main 与 render 调用同一份实现；`length_km`、组长度折线与电气参数都从它求出。折线上的高度都是离地高度，地形高程由 render 按区块叠加（`Waypoint` 的离地高度为 0，画悬链线时按地面高度起算）。折线的两端就是两个端引脚的 `Pin.map`（所属元件的地图锚点）；引脚没有地图锚点（抽头）时取所属元件占地中心、高度记 0。弧垂不计入电气长度，`length_km` 是两端点之间二维折线的长度（挂点高度不参与电气长度）。没有站址足迹求交这一步，线路端点不会落在元件内部：它就从引脚锚点出发。
- 弧垂与档距的显示参数属于导体型号的数据表（`ConductorType` 行的 `sag_ratio` 等列），只用于 render 画悬链线，不改电气参数；具体列由内容定义。相邻两个挂点之间的档按两端离地高度悬垂，档内含 `Waypoint` 时首版按离地高度 0（地面）处理。
- 杆塔是结构元件（没有电气端口与原语，只有挂点）；一个杆塔元件可以被多条线路的 `route` 引用，各条线路按 `route_port` 挂到不同的挂点上，所以多相塔（以及双回共塔）是「一个结构、多个挂点、多条线路」，不需要线路内部的杆塔数组。挂点不是引脚，不做占用校验（同一挂点被两条线路引用只在几何上重叠），由工具挑选未用的挂点。塔的放置/旋转/移动/改参数/删除走 `Place`/`MoveMap`/`SetParams`/`Remove`，引擎里没有杆塔类型分支。
- 自动立塔是编辑工具的行为：按内容里的档距与塔型沿临时路径调用 `Place` 放好杆塔元件，再把它们的编号与挑好的挂点下标写进 `DrawLine`/`SetLineRoute` 的 `route`；三相工具只放一次塔，三条线路共用，各自挂到塔型给出的三个相挂点上。main 只校验结构（结构元件、挂点下标存在、可立塔谓词、一条线路里同一座塔只出现一次），不生成杆塔、也不替工具挑挂点。
- 移动、旋转或改参数（塔型、高度、横担）会改变所有引用它的线路的挂点位置，从而改变它们的 `route` 几何与成员长度 `length_km`；组的长度折线里塔位中心也变了，所以 $\ell$ 与矩阵重算。塔位不进识别骨架（`route_key` 只取塔的 `Id<Element>`），所以组不拆不并，只有 $\ell$ 跨过 `mutual_min_km` 时 `mode` 翻转、按结构脏重建（见「提交与重建」）。删除塔会把该节点从各线路的 `route` 里摘掉，识别骨架随之变化，那才是拆组/并组的路径。
- 一条线路的 `route` 里同一座塔至多出现一次；同一座塔的不同挂点留给不同线路（三相、多回）。
- 路由节点类型不按导体型号校验：电缆与架空线的 `route` 都可以同时出现 `Waypoint` 与 `Tower`。「电缆通常只用 `Waypoint`、架空线主要用 `Tower`」是内容与工具的约定，main 不据此拒绝命令（只查结构元件与挂点下标）。
- `bundle` 只影响显示；展开/收起由 `Bundle.expanded` 决定，`Line` 自己不再有 `expanded`。

**多相线路组。** 同一物理回路上的多条 `Line` 在装配时自动识别成同一组。组有两种装配模式：长线路按 `simulation.md` 的输电线模型装成一段 $n$ 端口 π 型网络——串联一只 `MutualNetwork`（$\mathbf R$ 逐端口对角、$\mathbf L$ 满阵），两端各一只对地 `CapacitorNetwork`（$\mathbf C/2$，参考端接地节点）；**短线路按纯电阻处理**，每个成员各自一只 `Resistor`，不建互感与电容：

```rust
struct LineGroup {
    lead: Id<Line>,                    // 组内最小 `Id<Line>`，也是组键（`UnitKey::LineGroup`）
    members: Vec<Id<Line>>,            // 升序；下标即相序号
    anchors: [Id<Element>; 2],         // 规范方向后的两端元件
    route_key: Vec<RouteShape>,      // 识别骨架：Waypoint 坐标 + 塔的 Id<Element>（不含塔位与挂点）
    length_km: f64,                  // 组长度 $\ell$：由长度折线（两端元件占地中心 + Waypoint + 塔位中心）求出
    mode: LineMode,                  // 由 $\ell$ 与型号阈值决定
}
enum RouteShape { Waypoint(GeoPos), Tower { tower: Id<Element> } }
enum LineMode { Resistive, Mutual }  // 纯电阻 / $n$ 端口 π 型
```

- **规范化方向。** 线路端有 `a`/`b` 两个方向；识别前先把每条线路规范到「`Id<Element>` 较小的一端为 0 端」（两端元件不同由建造校验保证）。绘制方向相反的成员因此仍然并组：比较识别骨架时把它的路由反序，装配时对调组的端口两端；`Line.a`/`b` 与度量口径本身不变。
- **识别键（`RouteKey`）。** 规范方向后取两项：两端的**端锚点**与**识别骨架**（`LineGroup.route_key`）。端锚点就是该端引脚所属元件的 `Id<Element>`（不看是固定端口还是抽头）。三条线接到同一个三相断路器的三个极时，两端的端锚点都是「断路器 → 另一台元件」，因此成组；接到三个不同断路器时端锚点不同，各自成线。识别骨架只保留几何拓扑：`Waypoint` 取自身坐标，`Tower` 只取塔的 `Id<Element>`（`route_port` 挂点下标与塔位中心都不进识别骨架，因为相与相本来就要挂在不同挂点上、而塔挪动不应拆组）。键完全相同的线路归入同一组；端锚点、识别骨架或成员数只要有一项不同，就拆成各自独立的组——这就是「两端接在同一个元件、中间挂点都在同一座塔上才算一组；挂点不是同一座塔或两端元件不同，就各自成线」。
- **端点必然有元件。** 线路两端都接在元件引脚上（没有悬空端），所以不存在「端锚点为空」的组；同一元件的两个引脚之间不允许建线（见「命令批」），两端元件必不相同，组键因此总是确定的。
- **成员顺序就是相序号。** 组内成员按 `Id<Line>` 升序编号为 $0..n-1$，对应 π 型网络的端口序号；$n=1$ 退化为单导线：`Mutual` 模式下是每端一只「1 个输入端子 + 参考端」的 `CapacitorNetwork`，`Resistive` 模式下是一只电阻。$n$ 不设上限（例如双回塔上两组三相共六条线接在同一对元件上时就是 6 端口）。
- **识别骨架与长度折线是两样东西。** 组的电气参数用**长度折线**的二维折线长度 $\ell$：长度折线取「两端元件的占地中心 + 全部 `Waypoint` + 全部塔位中心（不含挂点偏移）」，由 `line_geometry::group_length` 从模型求出。识别骨架（`route_key`）只含 `Waypoint` 坐标与塔的 `Id<Element>`，不含塔位；所以移动/旋转/改参数一座塔只改 $\ell$ 与矩阵，不改变组识别键，组不拆不并（只有 $\ell$ 跨过阈值时 `mode` 翻转，见「提交与重建」）。成员的 `length_km` 仍是各自挂点折线的长度，用于显示、载流量、纯电阻阻值与告警率定，它与 $\ell$ 只差塔上挂点偏移（数米级）。组的矩阵统一用 $\ell$ 计算：同一物理段要有一个确定的长度基准，否则相间互感会随「用哪条成员的长度」而任意；统一 $\ell$ 也保证 $\mathbf L$、$\mathbf C$ 对称。
- **长短决定装配模式。** `mode` 由 $\ell$ 与型号数据表里的 `mutual_min_km`（阈值，首版标定 1 km）决定：组的阈值取成员型号阈值的**最大值**（保守：任一成员认为该长度还不需要建模互感时整组都按电阻处理）；$\ell <$ 阈值 → `Resistive`，否则 `Mutual`。`Resistive` 组里每个成员一只 `Resistor`，$R = \max(r_0\ell_k,\ 10^{-6}\ \Omega)$（下限用于避免零阻抗支路，见「电气装配」）；`Mutual` 组只生成「一只串联互感网络 + 两只电容网络」三只部件。两种模式共用同一份组识别，模式变化表现为组**结构脏**（见「提交与重建」）。
- **不是对象。** 组是派生结构：不进 `WorldModel`、不进存档、没有 `ObjId`、不产生消息与显示表行。识别是对 `WorldModel` 与注册表的纯函数（`line_groups(&WorldModel, &Registry) -> Vec<LineGroup>`，按组内最小 `Id<Line>` 升序返回；长度用 `line_geometry` 的纯函数算，阈值来自型号数据），装配、绑定校验、增量维护与显示表共用同一份实现，不允许各自推断。

组的相间耦合系数与单位参数来自线路/电缆型号的数据表，高级参数可逐条覆盖；$\mathbf L$、$\mathbf C$ 的构造见「电气装配」，只在 `Mutual` 模式下使用。

**地图物。** 纯外观（树、围栏、车辆等）用 `Prop`，没有电气含义：

```rust
struct Prop { def: Id<ElementDef>, name: String, placement: (TileRect, u8), params: ParamSet }
```

地图物与元件共用元件定义机制（参数 schema、外观、放置谓词），只是没有端口、挂点、分组、不参与装配；存档与消息按对象角色分开，避免给电气路径增加分支。杆塔不是地图物：它被线路引用，是结构元件。

### 端口、引脚与电气网络

连接模型只有一种对象：**引脚**（端点）。引脚归属于元件，线路接在引脚上：

```rust
enum PortRef { Port(u16), TapNet(u16) }   // 固定端口序号 / 元件定义内部网络上的抽头
struct Pin {
    owner: Id<Element>,
    at: PortRef,
    frame: DiagramPos,                    // 单线图位置；固定端口由元件定义布局 + 元件放置算出（不可单独拖动），抽头由命令给出
    map: Option<GeoPos3>,                 // 地图位置（三维锚点）；None = 抽头这类不落图的连接点
    label: String,
}
```

- **固定端口**：元件定义声明的对外连接点（开关的两端、变压器的各侧、母线的各导体引出、负荷的相/中性）。单线图位置存在 `Pin.frame` 里，由元件定义的端口布局（`Visuals.ports`）与元件放置共同决定：创建时取布局，`MoveDiagram`/旋转后按同一布局重算，首版不允许单独拖动某个引脚。地图位置存在 `Pin.map` 里，创建时取元件定义的 `Visuals.map_ports[port]` 表达式，叠加元件的地图矩形与旋转解析成**相对地面**的绝对坐标；`z` 是离地高度（元件没有离地高度字段，放置不改 `z`），地形高程由 render 绘制时叠加（见「线路几何」）。`MoveMap`、旋转与 `SetParams`（锚点表达式可引用参数）后重算。每个固定端口都必须有地图锚点（内容校验），因此每个元件都能在地图上接线。
- **抽头**：元件定义把某个内部网络声明为可接线（母线导体、接地网、电缆接头），玩家在它上面加连接点；抽头的 `at = TapNet(net)`，同一 `(owner, net)` 上的全部抽头属于同一电气网络。母线的导体数改变时抽头随计划重建并给出告警。抽头没有地图锚点（`map = None`）：它只是单线图上的连接点；接在抽头上的线路在地图上以所属元件的占地中心为端点，渲染也只在那里汇聚。要把抽头也放到地图上，是「扩展点」里的后续工作。
- **地图与单线图是同一组引脚的两个位置。** 地图接线与单线图接线是同一条 `DrawLine`，校验规则完全不变；地图只显示 `Pin.map` 非空的引脚。线路是视图无关的模型对象，两个视图各自按手里的数据画：地图用两端引脚锚点 + 路由节点的三维折线，单线图用两端 `Pin.frame` 画布线（具体走线由 render 决定）。抽头的 `map` 为空只影响地图交互，不影响电气合法性。
- 电气网络是同一元件内「内部网络 + 绑定端口 + 抽头」的等价类，每个内部网络对应一个 core 节点；元件之间**不共享节点**——任何跨元件的连接都是 `Line` 这条支路。固定端口的引脚通过它的 `PortBind` 与内部网络同类，所以母线的固定端口与同一导体的抽头必然合并。元件内部连接（变压器接法、星形中性点、发电机定子接法）只在计划里表达，不在这里。
- 地不是「站」的属性：计划里声明为 `WorldGround` 的网络与地接端口并入全局接地网节点，声明为 `Earth` 的网络并入全局地节点（见「电气装配」）；两个节点各只有一个。地接端口自动与接地网节点同类，不需要玩家拉线。
- 网络是派生结构，不是存档内容；每次装配重建（或按元件增量更新）。
- 没有接线的固定端口仍有节点，照常得到 core 节点，只是没有电流，界面上给出「未接线端子」告警；空抽头不产生节点。
- **挂点不是引脚。** 结构元件的架空线挂点（`RoutePort`）只是线路路由的几何锚点：不产生 `Pin`、不参与网络合并、不产生 core 节点，也不进显示表；`DrawLine` 只认引脚，不能接到挂点上。挂点与引脚的唯一共同点是「都在元件上、编号稳定」。

### 显示分组

`Bundle` 把「同一回路的线路或导体」绑成一个显示单位：

```rust
struct Bundle { label: String, expanded: bool, members: Vec<BundleMember> }
enum BundleMember { Element(Id<Element>), Line(Id<Line>), Pin(Id<Pin>) }
```

- 三相断路器 = 一个 `Element` 带三个导体，天然是同一对象；三相线路 = 三个独立的 `Line`（各自单导线），默认放进同一个 `Bundle` 并共享杆塔元件（各自挂在塔上不同的挂点）；跨对象的成组/拆组用 `Bundle`。`Bundle` 只是显示分组，与装配期自动识别的线路组无关：线路组看的是端锚点与识别骨架，不看成组。
- 单线/展开只是显示切换：`Bundle.expanded` 决定渲染画单线还是逐条线路/逐导体，不改变引脚、线路与装配。不属于任何 `Bundle` 的单体（母线、开关）的展开与分组框的显示样式是 render 本地的显示状态（按 `ObjId`/`GroupId` 记，打开文件清空），不进模型、不进存档。
- 成组是**整体替换**：`MakeBundle` 先把成员从它们原有的 `Bundle` 里摘下（摘空的分组自动删除），再写入新分组的 `members`，`expanded` 取命令给的值；成员种类只能是元件/线路/引脚，出现其它种类或去重后为空则整条命令失败（`RoleMismatch`/`BadRequest`）。
- 删除成员对象时自动从 `Bundle.members` 摘除；摘空的分组自动删除。删除分组不删除成员：`Bundle` 是可随便删的显示对象。

### 参数、状态与表达式

```rust
enum ParamValue { Real(f64), Int(i32), Bool(bool), Enum(u16), Table(u16), Text(String) }
struct ParamSet { values: Vec<ParamValue> }        // 顺序 = 元件定义的参数顺序

enum StateValue { Bool(bool), Int(i32), Enum(u16), Real(f64) }
struct StateSet { values: Vec<StateValue> }        // 顺序 = 元件定义的状态槽顺序

enum Expr {                                       // 建造期表达式：参数/状态/维度/全局量/常数
    Lit(f64), Int(i32), Bool(bool),
    Param(Id<ParamDef>), State(Id<StateSlotDef>), Dim(Id<DimDef>), Global(GlobalId),
    Add(Box<Expr>, Box<Expr>), Sub(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>), Div(Box<Expr>, Box<Expr>),
    Min(Box<Expr>, Box<Expr>), Max(Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
    Cmp(CmpOp, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>), Or(Box<Expr>, Box<Expr>), Not(Box<Expr>),
    Select(Box<Expr>, Box<Expr>, Box<Expr>),          // 条件 / 真值 / 假值；条件必须是 bool
    Table { table: u16, row: Box<Expr>, col: u8 },    // 行由整数表达式给出
}

enum CmpOp { Lt, Le, Gt, Ge, Eq, Ne }
enum GlobalId { LoadLevel }                          // 闭集；首版只有负荷水平，新增属于引擎改动
enum LimitKind {                                     // 规则程序读取 RuleSet.thresholds 的闭集
    VoltagePlus, VoltageMinus,                       // 弹出额定电压 f64，返回该区间的 +/− 限额
    FrequencyLow, FrequencyHigh, LoadingWarn, LoadingError,
}

enum Instr {                                       // 扁平栈式程序的一条指令；计划、派生度量与规则共用
    Push(f64), PushInt(i32), PushBool(bool),
    Param(u16), State(u16), Dim(u16), Global(GlobalId),
    Arg(u16), Stat(Id<StatRule>),                          // 规则/派生度量：args 的第 n 项 / RuleSet.stats 的下标
    Limit(LimitKind),                                // 规则程序：按额定电压或全局常量读阈值
    ToReal, Neg, Add, Sub, Mul, Div, Min, Max,
    Cmp(CmpOp), And, Or, Not, Select,
    Table { table: u16, col: u8 },                   // 弹出整数行号，压入 f64
}
```

- `ParamSet` 只存值；单位、上下界、步长、枚举标签、文本键都在元件定义 schema 里。渲染按 schema 生成表单，并按 schema 做输入过滤；main 校验后再写入。
- `Table(u16)` 是数据表行号（线路型号、曲线、外观变体……）；它在表达式里以 `Table { row, col }` 出现，`row` 是整数表达式（通常是 `Param(Table)` 或整数参数），正好覆盖「型号 → 单位参数/载流量」「曲线 → 系数」这类查表。
- **类型只有三种**：`f64`、`i32`、`bool`。`Lit` 是 `f64`、`Int` 是 `i32`、`Bool` 是 `bool`；`Param` 的类型由 `ParamType` 决定（`Real → f64`、`Int/Enum/Table → i32`、`Bool → bool`、`Text` 不参与表达式），`State` 的类型由状态槽决定，`Dim` 与表行是 `i32`，`Global(LoadLevel)` 是 `f64`。数值运算允许把 `i32` 在另一侧为 `f64` 时提升为 `f64`（结果 `f64`；程序里由 `ToReal` 完成），两侧都是 `i32` 时结果为 `i32`（`Div` 向零截断）；`Cmp` 同样按提升规则比较，`Eq/Ne` 也允许 `bool`；`And/Or/Not` 只接受 `bool`；`Select` 的条件必须是 `bool`、两个分支按同一提升规则取同类型。`Table` 的行必须是整数结果（不做截断）。除数为 0 是内容/参数错误：编译期报内容错误，运行期以诊断返回并按 0 处理，不产生 NaN/Inf。
- **两套程序共用一个指令集**：`BuildPlan.program` 只允许计划子集（`Param/State/Dim/Global` 与算术/比较/逻辑/表，不含 `Arg`/`Stat`/`Limit`）；`Registry.programs` 里的派生度量程序只允许 `Arg`（按 `args: Vec<Id<Metric>>` 取度量），规则程序允许 `Arg`/`Stat`/`Limit`，二者都可使用常数、算术、比较、逻辑与表。程序执行到末尾时栈上恰好一个值；固定栈、迭代、不分配。
- **没有 `ElementState` 枚举**：状态槽由元件定义声明（bool/int/enum/real），开关、分接头、机组、投切都只是「状态槽 + 表达式」；引擎只负责把状态值交给表达式，再按表达式结果调 `modify_element`。
- 参数分两类：**建造参数**（容量、电压比、户数……）进撤销栈；**运行设定**（机组出力、励磁、投切组数）与状态槽一起作为运行操作，不进撤销栈。分接头在 `features.md` 里明确不进撤销栈。
- 参数改动与状态改动都走同一条路径：重算该元件计划的数值，比较后调 `modify_element`；失效等级由 core 自动判定（见「电气装配」），main 不需要按类型分类。

### 撤销与重做

只有建造类命令进撤销栈，开关/分接头/机组/流速不进。栈由 `RunState.undo` 持有：`UndoStack` 的深度、内存上限与墓碑都在这里，跟着会话走、不进存档。

```rust
struct UndoStack { undo: Vec<UndoEntry>, redo: Vec<UndoEntry>, limit: usize }
struct UndoEntry { label: String, forward: Vec<UndoItem>, inverse: Vec<UndoItem> }

enum UndoItem {
    Object(Tombstone),                                   // 元件/线路/地图物/引脚/分组
    Tiles { chunk: ChunkKey, cells: BTreeMap<u32, Option<Id<Tile>>> },  // 铺地：None = 原本没有覆盖
}
struct Tombstone { kind: ObjKind, slot: u32, obj: ObjId, value: Option<ObjBlob> }
```

- 每条命令在应用时把它触及的对象（含新分配的对象与整个子图：元件（含结构元件及其挂点） + 引脚 + 线路 + 地图物）记成对象墓碑，墓碑同时记下槽位下标与 `ObjId`；铺地只记受影响格子的旧地块类型（`UndoItem::Tiles`），不把整块地形写进撤销栈。撤销把撤销项按反向顺序写回，重做再写一次；地块项写回后使对应区块缓存失效并按需回发 `Terrain`。
- `ObjBlob` 是对象的通用编码：元件定义键、预设、名字、维度、参数、状态、放置、分组、解析后的挂点几何与引脚地图锚点，以及它对其它对象与槽位的**全部**引用（`Element.ports`/`taps`/`group`/`bundle`/`route_ports`、`Line.a`/`b`/`route` 里的塔与挂点下标、`Pin.owner`/`map`、`Bundle.members`）。引擎不按对象的语义解释它，但字段级恢复必须覆盖所有字段；元件定义键与维度决定恢复后如何重新装配，全部引用按墓碑里的「旧槽位 → 新槽位」映射改写。挂点几何与地图锚点虽可由元件定义、放置与参数重算，墓碑仍按快照写回，避免撤销跨越参数改动时与重算结果不一致。
- 删除元件会连带删除接在它引脚上的线路（含抽头上的线路），这些线路与元件、引脚、抽头一起进墓碑与撤销；移动/旋转/改参数/删除杆塔时，引用它的线路也记进墓碑（`route`、`length_km` 与数值一起恢复），所以撤销杆塔操作会把受影响线路的状态一并写回。
- 撤销重建对象时沿用原 `ObjId`（渲染的选择与编号保持有效），槽位若仍空就用 `Slab::insert_at` 写回原下标，模型内引用不必重写；槽位若已被别的对象占用，则分配新槽位、写回同一 `ObjId`，并按墓碑里的「旧槽位 → 新槽位」映射改写指向它的引用（装配会整体重建那一片）。
- 栈深 100 条、总内存上限 16 MB；超出丢最旧的。`Undo { count }`/`Redo { count }` 大于可用条数时按可用条数执行（不报错、不 panic）。撤销/重做各触发一次提交：对象类项发该文档的 `WorldDelta`；只含铺地项（`UndoItem::Tiles`）时递增 `TileMap.edit_epoch`、**不发** `WorldDelta`，只回发受影响区块的 `Terrain`。受影响的对象若没有拓扑变化，就只做数值更新（见「提交与重建」）。
- 撤销栈不存档：墓碑带 `ObjId`，而打开文件会按固定顺序重新发号，所以打开文件成功后撤销栈与重做栈都清空。

## 注册表与元件定义

注册表是全部游戏内容的唯一来源，也是 main 与 render 的「内容契约」。它是不可变数据：启动时由 `ccineud-common` 的 `content` 模块构造、main 校验并算内容哈希，之后只读；引擎不按名字分支，只按 `Id<ElementDef>`、标签、度量与规则工作。

```rust
struct Registry {
    schema: u16,                     // 注册表 schema 版本（数据结构版本）
    content: u64,                    // 规范化内容哈希（标识一整份内容）
    element_defs: Vec<ElementDef>,   // 按稳定键排序，下标即 Id<ElementDef>
    by_key: BTreeMap<ElementDefKey, Id<ElementDef>>,
    tiles: Vec<Tile>,                // 按稳定键排序，下标即 Id<Tile>
    map_specs: Vec<MapSpec>,         // 地图规格：地形生成器、图层、高程层与地块规则；可被多个场景预设共享
    map_presets: Vec<MapPreset>,     // 场景预设：完整开局场景（MapSpec + 起始场景），新建文件时选它
    metrics: Vec<Metric>,            // 全部度量定义；下面两组是引擎套用到对象上的通用度量
    port_metrics: Vec<Id<Metric>>,     // 每个端口/抽头都出一行（电压、电流）
    system_metrics: Vec<Id<Metric>>,   // 系统一行（频率、总加、全网聚合）
    units: Vec<UnitDef>,
    tags: Vec<TagDef>,               // 按稳定键排序，下标即 Id<TagDef>
    tables: Vec<DataTable>,          // 线路型号、电压配色、限额、文本……（负荷曲线留待后续）
    programs: Vec<ExprProgram>,      // 派生度量与规则共用的表达式程序
    rules: RuleSet,                  // 告警、目标、统计聚合
    symbols: Vec<SymbolDef>,         // 单线图符号；按 owner 元件定义分组（地图模型在 ElementDef.visuals.map）
}

struct Key(String);                  // 稳定字符串键："element.breaker" / "prop.tree"
type ElementDefKey = Key;            // 元件定义、地块类型、度量、预设、地图规格、场景预设各有自己的命名空间

struct L10nKey(String);              // 本地化键，渲染负责翻译
struct TagSet(BitSet);               // 标签位集；位 id 由注册表按标签字符串的稳定键分配
struct TagDef { key: Key, name_key: L10nKey }   // key 是标签字符串（"building"/"tower"/"water"……）

struct UnitDef { key: Key, decimals: u8 }
struct DataTable { key: Key, columns: Vec<u8>, rows: Vec<Vec<f64>> }
struct ExprProgram { instrs: Vec<Instr> }   // 指令集与栈类型见「参数、状态与表达式」
```

**内容形态待定。** 首版用 `ccineud-common` 的 `content` 模块里的构造器（Rust 代码）生成注册表；注册表本身是纯数据，可以作为内嵌数据文件（JSON/RON 等）加载，具体形式留待实现时决定。无论哪种形式，schema 里都不出现闭包、函数指针或平台类型，内容哈希覆盖同一份数据。

### 元件定义

```rust
enum Role { Element, Line, Prop }              // 角色是闭集，只决定存储与宿主语义

struct ElementDef {
    key: ElementDefKey,
    role: Role,
    name_key: L10nKey,               // 文本不写死，由渲染本地化
    tags: TagSet,                    // 内容标签："load"、"grounding"、"switch"、"dwelling"、"building"、"tower"……；也是地块放置闸门的输入
    presets: Vec<Preset>,            // 参数默认值 + 显示名
    dims: Vec<DimDef>,               // 维度名与默认值（不设上下限）
    params: Vec<ParamDef>,           // 用户参数 schema（类型/单位/范围/步长/是否进撤销栈）
    states: Vec<StateSlotDef>,       // 运行状态槽（bool/int/enum/real）
    build: BuildSpec,                // 原语图（纯数据）
    behaviors: Vec<Behavior>,        // 闭集行为（首版只有注入）
    ports: Vec<PortDef>,             // 对外端口：名字键（顺序即下标）
    taps: Vec<u16>,                  // 可动态接线的内部网络下标
    route_ports: Vec<RoutePortDef>,  // 架空线挂点（结构元件；顺序即 `route_port` 下标，电气元件定义必须为空）
    metrics: Vec<Id<Metric>>,          // 该元件定义声明的度量
    visuals: Visuals,                // 单线图符号与端口布局、地图模型与端口锚点、地图外观
    place: PlaceRules,               // 占地、地块闸门之外的放置谓词（坡度/占用/邻接等）与吸附
    anim: Vec<AnimRule>,             // 通用动画（旋转、闪烁、潮流）
}
```

- **角色是闭集。** `Element`/`Line`/`Prop` 决定对象存在哪个竞技场、是否进装配、是否参与显示表；内容不能新增角色（这是引擎结构，不是内容）。**没有站址角色**：容器与归属关系不在引擎里。
- **标签在元件定义上。** `ElementDef.tags` 同时服务规则过滤与地块放置闸门：`Element`/`Prop` 的全部实例继承同一组标签，实例不单独带标签。内容必须给可放置的 `Element`/`Prop` 打上与用途相符的标签（`"building"`、`"tower"`、`"tree"`……），否则它只能放在 `TilePlace.allow = None` 的地块上。
- **结构元件用同一套元件定义。** 杆塔定义是 `Role::Element`：`build`/`ports`/`taps` 为空，有 `visuals`、`place`、参数与 `route_ports`；没有电气端口与原语，不参与装配，也不落单线图。引擎不按 `tower` 标签分支，只按「结构元件没有端口与原语、可以有挂点」这条结构规则校验。
- **线路定义的电气结构由引擎给出。** `Role::Line` 的元件定义不声明原语图：`build` 为空、`ports`/`taps` 为空，也不声明 `dims`/`route_ports`。组有两种拓扑、都由引擎的线路组装配规则生成：长线路（组长度折线长度达到型号阈值）是 $n$ 端口 π 型（一只 $n$ 端口互感网络 + 两端各一只 $n+1$ 端子电容网络），短线路是每组 $n$ 只独立电阻。内容只提供型号数据（单位 $r_0$、$x_0$、$c_0$、相间耦合系数 $k_x$、$k_c$、载流量、弧垂比、互感阈值 `mutual_min_km`）与高级参数覆盖。这是唯一由引擎固定拓扑的元件定义类别：`simulation.md` 的输电线模型就是 π 型，不允许内容把它改成别的网络形状；架空线与电缆、长短线路的差别仍完全由型号行与参数表达。
- **挂点是内容数据，不是连接点。** `RoutePortDef` 只描述几何（局部偏移与离地高度）；`circuit`/`phase` 供自动立塔与三相工具挑选挂点，引擎不解释它的电路与相别。挂点不进 `build`，不产生引脚、内部网络或 core 元件；带电气端口或原语的元件定义声明挂点属于内容错误。
- **维度没有数量上限，但每一项必须 ≥ 1。** `dims` 只声明名字与默认值；玩家/内容给多少就展开多少，但 `Dims` 的条数必须等于 `ElementDef.dims.len()`、每一项必须至少为 1（0 导体没有意义）。违反时命令以 `DimsInvalid` 拒绝，内容侧由启动校验第 2 条的 `dims` schema 检查覆盖。这要求计划展开是线性的，不能按维度预分配巨大的定长表。
- **参数区间是内容，不是引擎限制。** `ParamDef` 的上下界决定玩家能输入什么，引擎不另设全局上限。
- **预设**是参数的具名默认值集合，例如「户外瓷柱式断路器」「Dyn11 配变」「三相三线负荷」；预设不改变元件定义结构，只改参数与显示名。

元件定义里用到的辅助数据（字段只示意）：

```rust
struct Preset { key: Key, name_key: L10nKey, dims: Dims, params: ParamSet, states: StateSet }
struct DimDef { key: Key, default: u32 }
struct ParamDef { key: L10nKey, ty: ParamType, unit: Option<Id<UnitDef>>,
                  min: Option<f64>, max: Option<f64>, step: Option<f64>, undoable: bool }
struct StateSlotDef { key: L10nKey, ty: StateType, default: StateValue }
struct PartMeta { prim: u16, sub: u16, kind: PartKind }
struct PlaceRules { footprint: (u16, u16), predicate: Predicate, rotate: bool }
struct RoutePortDef { key: Key, name_key: L10nKey, circuit: u16, phase: u8,
                      pos: (Expr, Expr, Expr) }   // x/y 局部偏移（米，未旋转）+ 离地高度
struct Visuals {
    symbol: Id<SymbolDef>,                      // 单线图符号
    map: Option<MapShape>,                 // 地图三维模型（Role::Element/Prop 必须有）
    ports: Vec<PortMark>,                  // 单线图端口布局（顺序 = ElementDef.ports）
    map_ports: Vec<MapPortMark>,           // 地图端口锚点（顺序 = ElementDef.ports，每个固定端口都必须有）
    size: (i16, i16),
    audio: Option<AudioKey>,
}
struct MapPortMark { pos: (Expr, Expr, Expr) }   // 局部未旋转偏移 x/y（米）+ 离地高度 z
struct AnimRule { kind: AnimKind, target: u16 }
enum ParamType { Real, Int, Bool, Enum, Table, Text }
enum StateType { Bool, Int, Enum, Real }
```

- **元件的地图模型与地图端子锚点也是内容数据。** `Visuals.map` 用封闭图元表达三维模型（见「符号与地图模型」），`Visuals.map_ports` 给出每个固定端口的局部三维锚点；两者与单线图的 `symbol`/`ports` 互相独立，引擎不从一个推导另一个。`Role::Element` 必须有 `Visuals.map`；`Role::Prop` 也必须有地图外观；线路定义的 `visuals` 不参与绘制。
- `MapPortMark.pos` 的三个表达式都是 f64、只引用本元件定义的参数（与 `RoutePortDef` 同规则）；锚点相对元件的占地中心、未旋转，`x`/`y` 在解析 `Pin.map` 时叠加元件的地图矩形与旋转，`z` 直接作为离地高度写出（不叠加地形高程）。`map_ports.len()` 必须等于 `ports.len()`，且不允许缺省——所有固定端口都必须能在地图上接线。

### 原语与构建计划

内容用四类原语搭出元件：

| 原语类 | 内容 | 来源 |
|:--|:--|:--|
| 电气原语 | `Resistor`、`Capacitor`、`ResistorNetwork`、`CapacitorNetwork`、`MutualNetwork`、`Source`、`Generator`、`Vsc`、`Lcc` | `ccineud-core` 的 `ElementData` |
| 结构原语 | 内部网络、固定端口、抽头、全局地节点、全局接地网节点 | main |
| 空间原语 | 地块类型/高程/变体、占地矩形、放置谓词 | main |
| 数值原语 | 参数、状态、维度、表达式、数据表 | main |

```rust
struct BuildSpec {
    prims: Vec<PrimDef>,             // 原语实例；下标即稳定部件编号
    nets: Vec<NetDef>,               // 网络槽（内部网络或两个全局节点；端口经 PortBind 绑到它）
    port_binds: Vec<PortBind>,       // 长度 = ElementDef.ports；对外端口 → 网络槽
}

enum NetDef {                                       // 计划里的网络槽
    Internal { conns: Vec<PrimTerm> },              // 普通内部网络：由若干原语端子并成
    WorldGround,                                    // 全局接地网节点（接地端子、接地网元件）
    Earth,                                          // 全局地节点（core 参考节点；只能由 grounding 元件定义使用）
}
struct PrimTerm { prim: u16, terminal: u16 }         // 原语实例的端子序号
struct PortBind { port: u16, net: u16 }              // 对外端口 → 网络槽
struct PortDef { name_key: L10nKey }                 // 顺序即端口 index；地接由 NetDef::WorldGround 表达

enum PrimDef {                                    // 变体里的 a/b/ports 都是 `nets` 下标
    Resistor   { r: Expr, a: u16, b: u16 },
    Capacitor  { c: Expr, a: u16, b: u16 },
    MutualNetwork { r: Vec<Expr>, l0: Expr, l0_mat: MatSpec, ports: Vec<u16> },
    Source     { form: SourceForm, dc: Option<Waveform>, ac: Option<Waveform>, a: u16, b: u16 },  // Waveform 是 core 的封闭枚举
    Generator  { n: Id<DimDef>, phi: Expr, pm: Expr, p: Expr, j: Expr, d: Expr, kg: Expr, t_max: Expr, freq_w: Expr },
    Vsc        { /* 同名字段按 core 的变体给出 */ },
    Lcc        { /* 同上 */ },
}

enum MatSpec { Explicit(Vec<Expr>), Symmetric(Vec<Expr>) }   // 行优先 / 上三角

// 状态行为的闭集：首版只有注入；新增行为属于引擎改动。
enum Behavior {
    Injection { prim: u16, p: Expr, q: Expr },
}
```

**构建计划**把元件定义与维度展开成可执行结构，只在启动或首次用到 `(Id<ElementDef>, dims)` 时编译一次并缓存：

```rust
struct BuildPlan {
    key: (Id<ElementDef>, DimsKey),
    prims: Vec<PrimStep>,            // 原语类型 + 数值程序区间 + 端口 → 网络槽
    nets: Vec<NetSlot>,              // 网络槽：内部网络 / 接地网节点 / 地节点
    ports: Vec<PortSlot>,            // 对外端口 → 网络槽
    taps: Vec<TapSlot>,
    program: Vec<Instr>,             // 全部表达式拼成一段栈式程序
    parts: Vec<PartMeta>,            // 部件编号（度量、绑定、存档共用）
}
```

- 表达式用**扁平栈式程序**求值（固定栈、迭代、不递归、不分配），符合仓库对非递归实现的偏好。
- 部件编号 `prim` 是元件定义内下标，`sub` 区分同一原语展开出的多个 core 元件（如互感网络的各相、电流源的分组）；绑定表、度量、存档都只依赖这个局部编号。
- 计划是 `(Id<ElementDef>, dims)` 的确定函数；内容哈希变化时缓存作废。计划编译失败（端口未绑定、表达式类型错、引用了不存在的表）是内容错误，启动校验阶段就应报出来。
- 每个计划至多一个 `NetDef::WorldGround` 与至多一个 `NetDef::Earth`；这两个槽不产生元件自己的节点，装配时分别映射到 `Binding.ground` 与 `Binding.earth`。`NetDef::Earth` 只允许出现在带 `grounding` 标签的元件定义里。
- **线路不走 `BuildPlan`。** `Role::Line` 的元件定义没有原语图：`Mutual` 组的 $n$ 端口 π 型与 `Resistive` 组的每成员一只电阻都由装配的线路组规则现场生成；它不属于 `(Id<ElementDef>, dims)` 缓存，所以组的矩阵只在组建立、模式变化与数值刷新时重算。

### 端口与抽头

端口与抽头的类型见上节的 `PortDef`、`NetDef`、`PortBind`、`PrimTerm`。`ElementDef.taps` 是「哪些网络可抽头」的唯一来源（内部网络与 `WorldGround` 都行），`BuildSpec.port_binds` 是「每个端口绑到哪个网络槽」的唯一来源；抽头数量不设上限。

- 固定端口按 `ElementDef.ports` 的顺序展开；抽头没有固定数量，由玩家在可接线的网络上创建。线路定义没有端口。
- 地接不需要玩家拉线：把端口的 `PortBind` 指向某个 `NetDef::WorldGround`，该引脚自动并入全局接地网节点。接地网元件在自己的计划里把 `WorldGround` 与一只 `Resistor`（$R_g$）连到 `Earth`；世界里有几个接地网元件就有几条并联的接地电阻。没有接地网元件时接地网节点浮空，main 给「无接地」告警（与 `features.md` 一致）。
- 每个元件定义的端口顺序是稳定契约：装配、绑定、度量、存档、消息都按它编号；`PortBind` 的条数必须等于 `ElementDef.ports.len()`（`Role::Line` 没有端口）。
- 抽头的动态创建/删除只影响所属元件的装配（该元件的网络节点与接在上面的线路），不改元件定义结构。
- **挂点不在端口与网络体系里。** `ElementDef.route_ports` 不参与 `port_binds`、不建 `NetDef`、不产生 `Pin`；装配、绑定表、显示表都不知道挂点的存在，只有模型（`Element.route_ports`）与 `line_geometry` 用它。

### 度量

```rust
struct Metric {
    key: Key,
    name_key: L10nKey,
    unit: Id<UnitDef>,
    decimals: u8,
    source: MetricSource,
    display: bool,                       // 是否进显示表；Param/State 等规则专用量为 false
}

struct ElementDefNetRef { net: u16 }                  // 元件定义内部网络
struct ElementDefPartRef { prim: u16, sub: u8 }       // 元件定义原语部件
// 表达式程序与统计规则的下标同样是 `Id<T>`：`Id<ExprProgram>` 指向 `Registry.programs`，
// `Id<StatRule>` 指向 `RuleSet.stats`（稠密下标）

enum MetricSource {
    NodeVoltage   { net: ElementDefNetRef, qty: VoltageQty },  // RMS / 偏差 / 相角
    PinVoltage    { qty: VoltageQty },                          // 端口/抽头自身的电压
    PinCurrent,                                                // 端口/抽头的流入电流
    PinConnected,                                              // 1 = 引脚至少接一条线路，0 = 未接线
    LineVoltage   { end: End, qty: VoltageQty },               // 该端引脚所在网络的节点电压
    LineCurrent   { end: End },                                // 该线路导体的串联端口组电流
    BranchCurrent { part: ElementDefPartRef, terminal: u16 },
    CoreColumn    { part: ElementDefPartRef, column: u16 },    // core 快照列
    Param         { param: Id<ParamDef> },
    State         { slot: Id<StateSlotDef> },                           // 状态槽：Bool→0/1，Int/Enum→数值，Real→值
    ObjectCount   { role: Role, filter: TagFilter },           // 全网范围内匹配的对象数
    System        { qty: SystemQty },                          // 频率、总发电/总负荷/损耗
    Derived       { program: Id<ExprProgram>, args: Vec<Id<Metric>> },     // 负载率、损耗、比例；程序用 Arg(k) 取 args[k]
    Aggregate     { filter: TagFilter, metric: Id<Metric>, op: Sum | Max | Min | Avg | Count },
}

struct TagFilter { all: TagSet, any: TagSet, none: TagSet }
```

- **度量分两层**：元件定义声明的量（`ElementDef.metrics`，引用元件定义内的网络/部件/参数/状态）与端口/抽头的通用量（`port_metrics`，引擎对每个端口各出一行）；系统汇总（`system_metrics`，用 `Aggregate`/`ObjectCount`/`System` 求值）只有一行，作用于全网。同一份定义对所有实例生效。
- **规则只读度量与统计量。** 告警与目标程序通过 `Arg(k)` 读 `args[k]` 的度量、通过 `Stat(s)` 读统计量；`arg` 的度量为 `ElementDef.metrics` 声明的量或该主体的通用/汇总量（见「规则」）。`PinConnected` 与 `ObjectCount` 是首版「未接线端子」「无接地」「总户数」这类规则的输入；状态类告警（如机组停机）用 `State` 把状态槽暴露成度量。`display = false` 的度量（如 `State`）只服务规则程序，不生成显示表行；参数与状态仍只随模型增量同步。
- **线路的量按成员解析。** 线路的电气部件属于线路组，端口序号随组成员排序变化，所以线路定义不用 `ElementDefPartRef`：`LineVoltage { end }` 取该端引脚所在网络的节点电压，`LineCurrent { end }` 在解析时查出该线路在所属组里的相序号 $k$ 与规范方向，取组串联网络端口 $k$ 的组电流（`Resistive` 组则取该成员电阻的支路电流）；有功/无功/负载率由 `Derived` 组合这两条与型号载流量；线路两端引脚上的通用端口量（`PinVoltage`/`PinCurrent`）也按同一解析走该引脚所属线路的那一端。$n$ 相组里每条线路仍是独立的 `Subject::Line` 行。
- 不再有站址作用域：`ObjectCount`、`Aggregate` 与 `System` 一律统计全网，`TagFilter` 再按标签筛选。`ObjectCount` 数匹配的对象个数，`Aggregate` 的 `Count` 数该度量在全网的行数；「总户数」用前者，「未取电 N 户」用带 `load`/`dwelling` 标签的 `ObjectCount` 或聚合计数。
- 建显示表时把来源解析成**访问器**（带具体 core 句柄/列下标），快照抽取只走访问器，不做字符串或表查找。
- 派生量用同一套表达式程序；10 Hz 路径上只跑定长小程序，不分配。
- 系统级量（频率、总发电/总负荷、损耗）由规则集里的聚合定义给出，不写死在代码里。

### 符号与地图模型

美术也是注册表数据，新增外观不需要改 render：

```rust
struct SymbolDef {
    id: Id<SymbolDef>,
    owner: ElementDefKey,                  // 拥有该符号的元件定义；变体条件只按 owner 的状态槽解析
    anchor: (i16, i16),
    shapes: Vec<Shape>,                    // 默认图形
    variants: Vec<SymbolVariant>,          // 状态/详细度变体，首个匹配生效
    ports: Vec<PortMark>,                  // 端口相对位置（单线图绘制与调试用）
}

struct SymbolVariant { when: VariantCond, shapes: Vec<Shape> }
enum VariantCond { Always, State { slot: u16, equals: StateValue }, Detail(DetailLevel) }
enum DetailLevel { Full, Compact, Glyph }

enum Shape {
    Polyline { points: Vec<Pt>, width: f32, paint: Paint, dash: Option<Dash>, cap: Cap, join: Join },
    Polygon  { points: Vec<Pt>, fill: Paint, stroke: Option<(f32, Paint)> },
    Circle   { center: Pt, r: f32, fill: Paint, stroke: Option<(f32, Paint)> },
    Arc      { center: Pt, r: f32, from_deg: f32, to_deg: f32, width: f32, paint: Paint },
    Rect     { rect: Rect, radius: f32, fill: Paint, stroke: Option<(f32, Paint)> },
    Group    { transform: Transform2D, shapes: Vec<Shape> },
}

enum Paint { Solid(Rgba), Theme(ThemeSlot), ByVoltage, ByState(u16), Hatch(Id<Hatch>) }   // ByState 的槽号按符号 owner 解析
```

- `ThemeSlot` 是封闭小集合（描边、母线、带电、失电、警告、错误、信息、文字、背景、选中、幽灵）；内容只引用槽位，主题与色盲模式仍然生效。
- 地图外观用同一份矢量图元的**挤出体**子集：

```rust
struct MapShape {
    footprint: Vec<Pt>,                 // 平面轮廓
    height: f32,                        // 拉伸高度
    wall: Paint, roof: Paint,
    extras: Vec<MapPrim>,
}
enum MapPrim {
    Extrude  { footprint: Vec<Pt>, height: f32, paint: Paint },
    Cylinder { center: Pt, r: f32, height: f32, paint: Paint },
    Cone     { center: Pt, r: f32, height: f32, paint: Paint },
    Billboard { symbol: Id<SymbolDef>, size: (f32, f32) },
}
```

- 文本不进符号：设备名、电压、功率由标签系统按参数/度量生成，符号只画图形。
- **地图模型与单线图符号是两个独立字段。** `Visuals.symbol` 引用单线图符号，`Visuals.map` 是地图三维模型；同一元件在两个视图的图形、尺寸与端子位置各自配置，内容可以只改一个视图的外观，引擎不从一个推导另一个。`MapShape` 的局部坐标以占地中心为原点、未旋转，单位米；`PlaceRules.footprint` 是占地格数（16 m/格），内容应让模型轮廓与占地一致，main 不从模型尺寸推导占地。
- **地图端子锚点是单独的注册表字段。** `Visuals.map_ports` 按端口顺序给出局部三维锚点，main 在创建、改参数、移动、旋转时解析成 `Pin.map`（见「端口、引脚与电气网络」）；`MapShape` 本身不含端口，也不引用 `SymbolDef`。
- `Visuals` 把单线图符号、地图模型、两个视图的端口布局、默认图面尺寸、状态→变体映射绑在一起；单线图的表示由 `Visuals.symbol`/`ports` 与 `Placement.diagram` 决定，地图的表示由 `Visuals.map`/`map_ports` 与 `Placement.map` 决定，引擎不按类型选图。
- `Visuals.symbol` 只能引用 `owner` 等于该元件定义的符号；`VariantCond::State`、`Paint::ByState` 与 `AnimRule.target` 里的槽号一律按 owner 元件定义的状态槽解析。一个 `SymbolDef` 不能被两个元件定义共享。
- 符号校验：多边形闭合、坐标在范围内、形状/点数不做容量限制但要结构合法、颜色引用存在、`owner` 存在、变体条件引用 owner 存在的状态槽。
- 图元集合是封闭的：新外观只能用这些图元组合；需要渐变、贴图、外部 3D 网格、粒子时属于 render 扩展（见「扩展点」）。元件的地图模型只由 `MapShape` 的封闭图元拼出，不读外部资源文件。

### 地块与场景预设

```rust
struct SurfaceAppearance {
    base: Paint,                          // 底色（Solid/Theme/…）
    hatch: Option<Id<Hatch>>,               // 可选图案
    scale: f32,                           // 图案缩放
}
struct Tile {
    key: Key,
    appearance: SurfaceAppearance,        // 颜色 + 图案（Paint/Hatch 子集）
    tags: TagSet,                         // 属性标签，供生成规则与放置谓词引用
    place: TilePlace,                     // 放置闸门，按 Element/Prop 的标签求值
}

struct TilePlace {
    allow: Option<TagSet>,                // None = 不限；Some(空) = 一律不许；Some(非空) = 至少命中一个
    deny: TagSet,                         // 命中任一即禁止；优先于 allow
}

struct MapSpec {
    key: Key,
    generator: TileGenerator,             // Uniform：全图同一地块；Seed：用本规格的图层/规则 + 固定种子
    layers: Vec<LayerDef>,                // 仅 Seed 使用；按依赖顺序求值
    elevation: Option<Id<LayerDef>>,           // 仅 Seed 使用；按米求值后量化到 u8
    tiles: Vec<TileRule>,                 // 仅 Seed 使用；有序谓词 → 地块类型，首个命中
    fallback: Option<Id<Tile>>,             // 仅 Seed 使用；全部规则都不命中时的地块类型
}
enum TileGenerator {
    Uniform(Id<Tile>),                      // 全图单地块；高程 0、变体 0；layers/tiles 为空
    Seed(u64),                            // 用本 MapSpec 的 layers/elevation/tiles/fallback，种子固定
}

struct MapPreset {
    key: Key,
    name_key: L10nKey,                    // 新建文件对话框里的显示名
    map: Id<MapSpec>,                       // 地形规格；同一地形的多个场景预设共享它
    startup: StartupScene,                // 起始区域的既有设施/装饰/电网（一次性生成成对象）
}

struct TileRule { when: Predicate, tile: Id<Tile> }

struct StartupScene {
    region: TileRect,                     // 起始区域（地块坐标，有限）；为空则不生成程序化起始场景
    rules: Vec<SceneRule>,                // 程序化规则，按声明顺序生成
    fixture: Vec<SceneOp>,                // authored 精确对象与连线；种子/示例电网用
}
struct SceneRule {
    when: Predicate,
    def: Id<ElementDef>,                    // Role::Element 或 Role::Prop
    preset: u16,
    spacing: u16,                         // 同类最小间距（地块）
    density: f32,                         // 0..1，由 (seed, 规则, 地块) 哈希命中
    max_count: Option<u32>,
    rotate: bool,                         // 允许 90° 旋转
    diagram: Option<DiagramGrid>,         // 需要单线图的元件定义必须给出；无电气端口的元件定义可为 None
}
struct DiagramGrid {                      // 同一规则的第 k 个实例的单线图落点
    origin: DiagramPos,
    step: DiagramPos,
    columns: u16,
    rotation: u8,
}

enum SceneOp {
    Place(SceneObject),                   // 精确对象
    Connect(SceneConnect),                // 精确线路；端点引用前面 Place 的局部 id
}
struct SceneLocalId(u16);                 // fixture 内局部对象 id，只用于场景引用
struct SceneObject {
    id: SceneLocalId,
    def: Id<ElementDef>, preset: u16, dims: Dims,
    params: ParamSet, states: StateSet,
    map: (TileRect, u8), diagram: Option<(DiagramPos, u8)>,
    group: Option<GroupId>,
}
struct SceneEndpoint { obj: SceneLocalId, port: u16 }
struct SceneConnect {
    a: SceneEndpoint, b: SceneEndpoint,
    line: Id<ElementDef>,                   // Role::Line
    conductor: ConductorType,
    route: Vec<SceneRoute>,
    params: ParamSet,
}
enum SceneRoute {
    Waypoint(GeoPos),
    Tower { obj: SceneLocalId, route_port: u16 },
}

struct ScenePlacement {                   // mapgen 的输出；main 按 Place 路径注册
    def: Id<ElementDef>, preset: u16, dims: Dims, params: ParamSet, states: StateSet,
    map: (TileRect, u8), diagram: Option<(DiagramPos, u8)>,
}
struct StartupPlan {                      // main 按此顺序执行：先精确对象，再程序化对象，最后连线
    fixture_places: Vec<SceneObject>,
    rule_placements: Vec<ScenePlacement>,
    fixture_connects: Vec<SceneConnect>,
}

enum LayerDef {
    Constant(f32),
    Hash { salt: u16, scale: f32 },
    ValueNoise { salt: u16, scale: f32, octaves: u8, gain: f32, lacunarity: f32 },
    Ridge { source: Id<LayerDef>, /* ... */ },
    Combine { op: Add | Mul | Min | Max | Blend | Select, a: Id<LayerDef>, b: Id<LayerDef>, k: f32 },
    Slope { height: Id<LayerDef> },
    Distance { tile: Id<Tile>, radius: u16 },
}

enum Predicate {
    LayerCmp { layer: Id<LayerDef>, op: Lt | Le | Gt | Ge, value: f32 },
    CellHasTag(Id<TagDef>),                                      // 当前地块类型的属性标签
    Elevation { op: Lt | Le | Gt | Ge, value: f32 },
    Slope { op: Lt | Le | Gt | Ge, value: f32 },
    Free,                                                   // 当前地块没有被元件/地图物占用
    NearTile { tile: Id<Tile>, within: u16 },
    TileHasTag { tile: Id<Tile>, tag: Id<TagDef> },                // 常量检查
    All(Vec<Predicate>), Any(Vec<Predicate>), Not(Box<Predicate>),
}
```

- **地块类型是注册表内容。** 草地、水泥地、街道、河流都是 `Tile` 条目：`key` 是稳定字符串键，`appearance` 决定颜色与图案，`tags` 是地块自身的属性位（可建设、水面、道路、保护区……），`place` 是这一块能放什么、不能放什么的闸门。引擎与规则不认具体地块名字。
- **放置闸门按标签求值。** `Element`/`Prop` 的元件定义有一组标签（`ElementDef.tags`，如 `"building"`、`"tower"`、`"tree"`）；放置或移动时对占地的每个地块求值该地块的 `TilePlace`：`deny` 命中即拒绝；`allow = Some(非空)` 时元件定义的标签必须至少命中一个；`None` 不限；`Some(空)` 一律拒绝。通过闸门后再求值元件定义的 `PlaceRules.predicate`（坡度、高程、占用、邻接等），最后查占地与已有对象是否重叠。`Line` 不在地块上放置，不做闸门；杆塔是 `Element`，照常求值。
- **标签是字符串。** 内容用字符串写标签，注册表按稳定键排序分配 `Id<TagDef>`，运行时用 `TagSet` 位集；`TagDef` 同时带字符串键与本地化键。标签在元件定义上，实例不单独带标签：同一元件定义的所有实例能放在同一类地块上。
- **`MapSpec` 只描述地形。** `generator` 决定生成方式：`Uniform(Id<Tile>)` 全图同一地块（高程 0、变体 0，忽略图层/规则）；`Seed(u64)` 用 `layers`、`elevation`、`tiles`、`fallback` 按依赖顺序求值。生成结果按 `(MapSpec, seed, chunk)` 缓存，图层求值只计算被规则引用到的层。`MapSpec` 不包含起始场景，可由多个 `MapPreset` 共享。
- **`MapPreset` 是完整开局场景。** 一个 `MapPreset` = 一份 `MapSpec` + 一份 `StartupScene`；新建文件时选择的是 `MapPreset`，没有单独的 `start` 维度。空地/种子/示例是同一地形上的三个不同 `MapPreset`，它们共享 `MapSpec`，只有 `startup` 不同；两张地形 × 三种开局就是六个 `MapPreset`。内容构造器负责复用 `MapSpec` 与公共城镇规则。
- **地块规则与谓词。** `CellHasTag(Id<TagDef>)` 读当前地块类型的属性；`NearTile`/`Distance` 用到指定地块类型的距离；`TileHasTag` 是常量检查；`Free` 在放置与起始场景求值时查占用。`All`/`Any` 只表达单个地块内的逻辑组合。地块规则只能用层/高程/坡度组合（`LayerCmp`/`Elevation`/`Slope` 与 `All`/`Any`/`Not`）；`CellHasTag`、`Free`、`NearTile`、`TileHasTag` 只在放置与起始场景谓词里使用，因为那时地块类型已经生成。
- **起始场景只跑一次。** `mapgen::build_startup_scene(preset: Id<MapPreset>, seed, &Registry)` 在新世界创建时先跑 `fixture` 的 `Place`，再按 `SceneRule` 顺序、`(cy, cx)` 升序扫描 `startup.region`，最后跑 `fixture` 的 `Connect`。程序化候选通过 `density` 哈希、`spacing`、地块闸门、元件定义的谓词与占用检查后，按 `ScenePlacement` 产出元件定义预设的维度/参数/状态；`fixture` 的每个对象与连线则直接给出精确数据。main 用与 `Place`/`DrawLine` 相同的校验与注册写成普通 `Element`/`Prop`/`Line`。产物与普通对象完全一样：可选中、可拆除、随存档保存、始终加载；打开文件不重跑，起始区域之外没有既有设施。
- **生成器不外传对象。** 区块生成只产 `ChunkTerrain`，起始场景产普通世界对象（元件、地图物与线路）；两者都不在区块数据里保存对象，也不把装饰数组塞进 `Terrain` 消息。
- **共享纯函数。** 生成器（图层、地块规则、起始场景）与谓词求值器都在 `ccineud-common` 的 `mapgen` 里，是纯函数；main 是权威，render 用同一份实现做放置预览。求值顺序与图层依赖由注册表在加载时定死，保证确定性。

### 规则

```rust
struct RuleSet {
    alarms: Vec<AlarmRule>,
    stats: Vec<StatRule>,              // 下标即 Id<StatRule>，规则程序用 Stat(s) 读取
    objectives: Vec<ObjectiveRule>,
    thresholds: Thresholds,            // 电压/频率/负载率的阈值表（纯数据）
}

struct AlarmRule {
    code: u16, level: AlarmLevel,
    subject: AlarmSubject,
    filter: TagFilter,                 // 例如「标签含 load」
    program: Id<ExprProgram>,                   // 返回 bool；Arg(k) 绑定 args[k]
    args: Vec<Id<Metric>>,               // 按主体解析的度量；Arg 下标不得越界
    group: Option<GroupBy>,            // 按元件定义等聚合
    text_key: L10nKey,
}
enum AlarmSubject { Element, Line, Pin, System }   // Pin 用于「未接线端子」，System 用于频率等系统级规则

struct StatRule { key: Key, filter: TagFilter, metric: Id<Metric>, op: AggOp }
struct ObjectiveRule {
    code: u16,
    program: Id<ExprProgram>,                   // 返回 bool；Arg(k) 绑定 args[k]
    args: Vec<Id<Metric>>,
    duration: Option<f64>,             // 条件连续为真的秒数；None = 即时
    text_key: L10nKey,
}
enum GroupBy { ElementDef, None }
enum AggOp { Sum, Max, Min, Avg, Count }

struct Thresholds {
    voltage: Vec<VoltageLimit>,        // 按额定电压区间匹配
    frequency: (f64, f64),
    loading_warn: f64, loading_error: f64,
}
struct VoltageLimit { nominal: (f64, f64), plus: f64, minus: f64 }

```

- 告警、统计、目标都是规则求值，不写「居民楼专用」分支；「无接地」「未取电 N 户」「总户数」「线路总长」都只是对标签 + 度量 + 参数的不同组合。规则程序只能通过 `Arg(k)` 读度量、通过 `Stat(s)` 读统计量、通过 `Limit(kind)` 读阈值，比较与逻辑在程序里表达；`AlarmRule`/`ObjectiveRule` 不再携带 `when: Expr` 这样的 AST。
- 规则程序返回 `bool`；`args` 的来源由主体决定：`Element`/`Line` 用匹配元件定义的 `ElementDef.metrics`，`Pin` 用端口通用量（`filter` 作用于引脚所属元件的元件定义），`System` 用 `system_metrics`；`ObjectiveRule` 的 `args` 可用系统汇总量，统计量另经 `Stat`。`ObjectCount` 统计全网匹配的对象，`Aggregate` 的 `Count` 统计全网度量行数，二者分工见「度量」。
- 阈值只经 `Limit(kind)` 读取：`VoltagePlus`/`VoltageMinus` 先从栈上取额定电压，其余四项直接返回全局阈值；额定电压不落在任何 `VoltageLimit` 区间时是内容/参数错误。目标用 `duration` 表达「连续 N 秒」；`None` 表示瞬时条件。`StatRule` 在 `RuleSet.stats` 里的下标就是 `Id<StatRule>`，规则程序用 `Stat(s)` 读取。
- `code` 由内容分配并保持稳定；渲染按 code + 文本键本地化。core 的诊断码与 main 的命令错误码各占一段保留区间，三者不混用（见「错误码」）。
- 去重、聚合、`since` 与 id 规则与现在的设计一致（`hash(code, 主体集合)`），实现不变。

### 校验、哈希与版本

启动时对注册表做一次校验，失败就 `Fatal`（不 panic，不进入工作区）：

1. 端口/网络：`port_binds.len() == ElementDef.ports.len()`（`Role::Line` 没有端口、`port_binds` 为空）；每个固定端口恰好绑到一个存在的网络槽；每个 `Internal` 网络至少有一个原语端子或一个端口绑定；每个原语端子恰好出现在一个网络槽的连接里（或有明确的悬空标记）；`ElementDef.taps` 指向存在的网络槽；每个计划至多一个 `NetDef::WorldGround` 与一个 `NetDef::Earth`；`NetDef::Earth` 只出现在带 `grounding` 标签的元件定义里；`WorldGround` 至少有一个端子或端口绑定；不存在别名环。
2. 表达式与程序：`Expr` 类型正确（f64/i32/bool）、引用存在、无环；编译成 `Instr` 后逐指令检查栈类型、栈深与最终栈顶唯一；计划程序只能使用 `Param/State/Dim/Global` 与算术/比较/逻辑/表（不含 `Arg`/`Stat`/`Limit`），派生度量程序只能使用 `Arg`；规则程序只能使用 `Arg/Stat/Limit`；二者都可使用常数/算术/比较/逻辑/表，`Arg`/`Stat` 下标在界内；使用同一套确定性算子；`ElementDef.dims` 的每个 `DimDef.default` ≥ 1，`Preset.dims` 与 `SceneOp`/`ScenePlacement` 的 `Dims` 条数等于元件定义的维度数且每项 ≥ 1。
3. 状态：每个槽位有默认值；被表达式引用的槽位存在；状态默认值在 schema 范围内。
4. 度量/规则：引用的元件定义、网络、部件、参数、表、标签、单位存在；聚合不跨角色；度量引用（`Derived.args`、`Aggregate.metric`、`ObjectCount` 的过滤）无环；`ObjectCount`/`System`/`Aggregate` 只能出现在 `system_metrics` 或规则 `args`，不进入 `ElementDef.metrics`；`Param`/`State` 来源的度量必须 `display = false`；规则的 `args` 必须按 `subject` 在对应来源里可解析（`Element`/`Line` 还要在所有可能匹配 `filter` 的元件定义上都有该度量，`Pin` 只引用端口通用量），不能靠默认 0 兜底；规则程序返回 bool，`ObjectiveRule.duration` 非负有限。
5. 放置：占地非空、谓词只引用定义的叶子（地块标签/高程/坡度/占用/距离/图层）、图层引用无环；`TilePlace.allow`/`deny` 只引用存在的标签；`Role::Element`/`Role::Prop` 有 `Visuals.map`；`map_ports` 与 `ports` 等长**且每一项都存在**，三个表达式类型为 f64 且只引用本元件定义参数。
6. 符号与地图模型：图元结构合法、颜色与状态引用存在、`owner` 存在且被引用的元件定义与之一致、地图外观可挤出、地图端口锚点是有限值；`Role::Prop` 有地图外观。
7. 不存在跨实例引用（元件只能引用自己的原语与网络）。
8. 地块与场景预设：标签键唯一，地块键唯一，`Tile.appearance` 合法，`Tile.tags`、`TilePlace` 只引用存在的标签；`map_specs` 与 `map_presets` 按稳定键排序、键唯一；`MapSpec.generator` 为 `Uniform` 时 `elevation = None`、`layers` 与 `tiles` 为空；为 `Seed` 时 `elevation` 存在、图层依赖有序无环、`tiles` 与 `fallback` 指向存在的地块，地块规则只使用 `LayerCmp`/`Elevation`/`Slope` 与 `All`/`Any`/`Not`，其余叶子在放置/起始场景谓词里使用；`MapPreset.map` 指向存在的 `MapSpec`，键与 `name_key` 合法；`startup.region` 有界（为空表示跳过程序化起始场景，此时规则可为空），`SceneRule.def` 存在、角色为 `Element`/`Prop`、`preset` 在元件定义内、`density ∈ [0,1]`、`spacing`/`max_count` 合法，有电气端口的元件定义必须给出 `diagram`（无端口的元件定义必须为 `None`，`DiagramGrid.columns > 0`）；`SceneOp::Place` 的局部 id 唯一，`def` 存在且角色为 `Element`/`Prop`、`preset`/`dims`/`params`/`states` 合法、`diagram` 规则同上；`SceneOp::Connect` 的两端引用前面出现过的局部对象、端口下标存在且属于该元件定义、线路角色为 `Line`、导体型号在数据表内、路由杆塔引用已定义的局部对象且 `route_port` 在塔型范围内、同一条线不重复引用同一塔、`params` 合法；`StartupScene` 只产 `Element`/`Prop`/`Line`，地块规则只产地形。
9. 挂点：只有结构元件定义（`build`/`ports`/`taps` 皆空）可以声明 `route_ports`，带电气端口或原语的元件定义声明即内容错误；挂点键在元件定义内唯一，`pos` 的三个表达式类型为 f64、只引用本元件定义的参数、不引用状态与维度；结构元件定义至少要有一个挂点（没有挂点的结构元件无法被线路引用）。
10. 地接：`WorldGround`/`Earth` 槽的连接合法；`grounding` 标签只加在带 `Earth` 槽与「`WorldGround` ↔ `Earth` 的 `Resistor`」的元件定义上（首版是接地网）；允许多个接地网元件实例，它们并联接地。
11. 线路：`Role::Line` 的 `build`/`ports`/`taps` 为空，不声明 `dims`/`route_ports`；线路/电缆型号数据表的列齐备（$r_0$、$x_0$、$c_0$、$k_x$、$k_c$、载流量、弧垂比、`mutual_min_km`），`mutual_min_km > 0`，$0 \le k_x < 1$、$0 \le k_c < 1$（耦合系数越界会让组的 $\mathbf L$、$\mathbf C$ 失去正定性），$r_0,x_0,c_0 \ge 0$ 且 $r_0$、$x_0$ 不同时为 0；高级参数的覆盖范围由同一 schema 校验。

**规范编码不是校验项。** 按稳定键排序、参数按 schema 顺序、浮点按位模式、FNV-1a 得到 `content` 哈希；「同一份内容两次构造得到同一哈希」是构造器与编码的确定性属性——不存在能违反它的注册表，所以不列入启动校验，由 `IT-REG-001`/`IT-DET-*` 的重复构造断言。

启动校验只有上面 11 条。`RuleId` 是这条清单的下标（1..=11），不带负载；清单编号与它一一对应，用于 `Fatal.items[].rule`、`invalid(rule)` 与 `IT-REG-002` 的定位：

| `RuleId` | 校验项 |
|:--|:--|
| 1 | 端口/网络 |
| 2 | 表达式与程序 |
| 3 | 状态 |
| 4 | 度量/规则 |
| 5 | 放置 |
| 6 | 符号与地图模型 |
| 7 | 无跨实例引用 |
| 8 | 地块与场景预设 |
| 9 | 挂点 |
| 10 | 地接 |
| 11 | 线路 |

```rust
struct RuleId(u8)      // 1..=11，即启动校验清单的下标；定义在 `ccineud-common`（`proto` 与 `registry` 共用）
```

**版本策略**：`schema` 是注册表数据结构版本，`content` 是内容哈希。存档同时记录两者；打开文件时 schema 或 content 不符就拒绝（pre-alpha 策略），并指出不符项。`RegistryMeta` 也带两者：render 只校验 `schema` 与它的解码实现相容（不相容进入错误页），`content` 由 main 在会话与打开文件时校验。

**不设容量限制**：校验只查结构合法性，不查端子数、原语数、维度规模（只查每项 ≥ 1）、符号点数、计划行数；这些由内容作者与玩家参数决定。计划展开与符号三角化都必须是线性的，不能按一个巨大的维度预分配定长表。下标宽度（`sub: u16`、`LinePart::Resistor(u16)`、`footprint: (u16, u16)` 等）是表示上限，不是引擎的容量常量。

**空内容合法**：注册表允许没有元件定义、地块类型或场景预设（校验只查已声明项之间的结构合法性）；此时可以进入工作区（起始页），但 `FileCmd::New` 因找不到 `MapPreset` 以 `UnknownMapPreset` 失败，打开已有文件仍可用。

## 电气装配

装配是 main 与 core 之间唯一的口子：把 `WorldModel` 通过注册表解释成 `core::Netlist`，并在编辑后维护这层映射。

### 原则

- **纯函数优先。** `assemble(&WorldModel, &Registry) -> (Netlist, Assembly)` 用于新建世界；打开文件不重新装配（见「存档」）。运行时编辑走增量维护（按**元件**与**线路组**为单位删除重建），结果必须与「重新整体装配」逐项一致（可测试）。
- **确定性。** 节点与元件按固定顺序创建：先地节点与接地网节点，再按 `Id<Element>` 升序逐元件（元件内按「网络槽 → 原语顺序」），线路组在全部元件之后按组键（组内最小 `Id<Line>`）升序。原语顺序是元件定义里的声明顺序（内容决定、固定不变），组成员按 `Id<Line>` 升序定相序，所以同一份注册表与模型永远得到逐字节相同的网表。
- **网络层无相。** 每根导体一条独立链路；元件里的多相只是「同样的计划做 n 遍 + 内部按接法连线」。引擎里没有「相」的判断，只有维度值、元件定义内部的网络表与线路组的成员数 $n$。线路组是网络层唯一的多导体聚合：$n$ 个成员在 `Mutual` 模式下接成一只 $n$ 端口 π 型网络（相间耦合来自 $\mathbf L$、$\mathbf C$ 的满阵），在 `Resistive` 模式下各是一只独立电阻；两者都不是 core 的「相」概念。
- **结构元件不参与装配。** 没有电气端口与电气原语的元件定义（首版是杆塔）不产生 core 节点或元件；挂点同样不是引脚、不产生节点。移动/旋转/改参数/删除杆塔只改模型的挂点几何与线路长度，以及线路组的长度折线（可能跨过阈值改变装配模式，见「提交与重建」）。
- **两个全局节点。** 全局一个**地节点**（core 参考节点，`is_prefered_reference = true`）与一个**接地网节点**。地接端口与计划里的 `NetDef::WorldGround` 并入接地网节点；`grounding` 元件定义用一只从接地网节点到地节点的 `Resistor`（$R_g$）表示接地。世界里有几个接地网元件就有几条并联的接地电阻；没有接地网元件时接地网节点不连地，main 给「无接地」告警。
- **连接即是支路。** 没有零阻抗的理想连接，也没有节点合并：所有跨元件连接都是 `Line`，装配成 core 元件。短线路以极小电阻近似理想连接（见「短线路的纯电阻装配」）。
- **只用内置变体。** 装配只生成 core 的固定变体；不使用 `Dynamic`（不可存档），不生成 `R = 0` 的支路（core 会按零阻抗处理并做回路检查，且升到结构级）。

### 装配顺序

1. 建两个全局节点：地节点（参考节点）与接地网节点。
2. 按 `Id<Element>` 升序给每个元件分配节点：取 `(def, dims)` 的计划，对计划里的每个网络槽分配节点并记键：`Internal` 槽按 `ElementDefNet { element, net }` 建一个 core 节点，`WorldGround` 槽映射到接地网节点，`Earth` 槽映射到地节点。然后按 `PortBind` 记 `Id<Pin> -> NetKey`（地接端口的引脚因此直接落在接地网节点上），抽头引脚按其网络槽记键。结构元件与地图物没有网络，跳过。
3. 按 `Id<Element>` 升序：对每个元件求值参数/状态/维度，按计划创建原语；每个原语端子按它所属的网络槽取第 2 步的节点并 `connect`（这里不新建节点，计划里的每个网络槽都已有节点）。元件单位在这一步确定它拥有的节点与部件。
4. 识别线路组（规则见「元件与线路」的「多相线路组」），按组键（组内最小 `Id<Line>`）升序装配。设组有 $n$ 个成员（按 `Id<Line>` 升序编号 $0..n-1$；规范方向下 0 端取 `Id<Element>` 较小的一端），成员 $k$ 的两端引脚节点取自第 2 步的 `Id<Pin> -> NetKey`：
   - `mode == Mutual`：
     - 串联部分是一只 `MutualNetwork`：$2n$ 个端子，端口 $k$ 的端子 $2k$（输入）接成员 $k$ 的 0 端节点、端子 $2k+1$（回流端）接 1 端节点；
     - 两端各一只 `CapacitorNetwork`：$n+1$ 个端子，前 $n$ 个接该端各成员的网络节点、最后一个（参考端、回流端）接地节点；$\mathbf C$ 取 $\mathbf C_{\rm mat}/2$。
   - `mode == Resistive`：每个成员一只 `Resistor`，$R = \max(r_0\ell_k,\ 10^{-6}\ \Omega)$，两端接成员自己的两个引脚节点；不建互感与电容。
   
   线路组只拥有它创建的部件、不拥有任何节点（两端节点都属于元件单位）。
5. 记录 `Assembly`：`NetKey -> NodeId`、`Id<Pin> -> NetKey`、`(Id<Element>, prim, sub) -> core 句柄`、`(组键, LinePart) -> core 句柄`、线路组成员、组长度与模式（度量与数值重算用）、反查表（core 句柄 → 模型对象，用于把 core 诊断映射回游戏对象），以及**所有权表**——按「元件拥有它自己的 `ElementDefNet` 节点与计划部件；地节点与接地网节点是全局的，不属于任何单位；线路组只拥有自己的部件」的规则，记录每个元件/线路组拥有哪些 core 节点与元件（增量重建要按它删除与重写，存档时它就是绑定表）。
6. `world.finish_edits()`（新建世界时用 `world.load(netlist)`；打开文件不走这里，见「存档」），把诊断映射成 `Diag`。

```rust
enum NetKey {
    Earth,
    WorldGround,
    ElementDefNet { element: Id<Element>, net: u16 },
}

enum LinePart {                  // 线路组的部件局部编号
    Series,                      // Mutual：串联互感网络
    CapFrom, CapTo,              // Mutual：两端电容网络
    Resistor(u16),               // Resistive：第 k 个成员的电阻
}
```

`NetKey` 是网络的稳定键，只由模型决定：每个 `Internal` 网络对应且只对应一个 `ElementDefNet` 键，两个全局节点分别是 `Earth` 与 `WorldGround`。没有「多引脚合并」出来的 `Net(Id<Pin>)` 一类键，因为元件之间不再共享节点。它进绑定表：`Earth` 与 `WorldGround` 单独存为 `Binding.earth`/`Binding.ground`，`ElementDefNet` 与 `NodeKey` 同名。打开文件后用它把电学量对回 core 节点。


### 元件定义的原语组合（首版内容包示例）

下表是首版内容包里各元件定义的组合方式；除线路行外它是**内容数据**，不是引擎代码——线路的拓扑由引擎固定（见上节「线路定义的电气结构由引擎给出」），只有型号数据与参数来自内容。$n$ 为元件的导体数/相数（线路的 $n$ 不是元件定义的维度，而是线路组的成员数，见下表的线路行与补充），$U_N$ 为该侧额定电压（RMS），常数是首版默认值，写在元件定义的表达式与数据表里。

| 元件定义 | 原语组合 | 端口 | 关键参数与换算 |
|:--|:--|:--|:--|
| 母线 | 无电气原语（纯结构） | 每导体一个网络，可加抽头 | 每根导体一个网络；额定电压/电流只用于显示与告警 |
| 断路器 | `Resistor` + `Capacitor`（并联），每极一套 | 二端 × $n$ | 合闸 `R = 2e-4 Ω`、分闸 `R = 1e9 Ω`；并联杂散电容按电压等级取 0.1–2 nF；$n$ 极同分同合（同一状态槽） |
| 隔离开关 | 同断路器 | 二端 × $n$ | 闭合阻值取 5e-4 Ω，并联杂散电容取更小值（0.05–0.5 nF） |
| 接地开关 | `Resistor`，导体网络 ↔ 接地网节点，每极一套 | 二端 × $n$ | 合闸 2e-4 Ω，分闸 1e9 Ω |
| 双绕组变压器 | $n$ × `MutualNetwork`（每相一个 2 端口）+ 内部节点 | 2 侧 × $n$（+ 中性点） | $\mathbf R = \mathrm{diag}(R_1, R_2)$；$\mathbf L = \begin{bmatrix} L_{k1}+L_m & aL_m \\ aL_m & L_{k2}+a^2L_m\end{bmatrix}$，$a = U_1/U_2$；Y 侧三个绕组尾端接中性点节点，Δ 侧首尾相连；中性点经 `Resistor` 接地（直接接地取 1e-3 Ω，不接地取 1e12 Ω） |
| 三绕组变压器 | $n$ × `MutualNetwork`（3 端口）+ 内部节点 | 3 侧 × $n$ | 3×3 电感矩阵由三侧容量与三对短路阻抗给出，对角加励磁项；接法与中性点处理同上 |
| 配电变压器 | 同双绕组变压器（Dyn11 预设） | 高压 3 相、低压 3 相 + 中性点 | 低压侧 4 线，中性点接地方式作为参数 |
| 同步发电机 | `Generator`（相数取维度 0） | 机端 $n$ 相 + 中性点 | `Generator` 的 `n`（`PrimDef` 里绑定到维度 0）、`Φ`、`p`、`J`、`D`、`k_g`、`P_m`、`T_max`、`freq_weight` 都由参数/状态表达式给出；内电势 $\Phi = \sqrt2\,U_{\text{机端}}/(p\,\omega_{\rm ref})$，元件参数 `omega_ref = 2π·50/p`；`P_m`、`Φ`（励磁）随状态槽改。注意这与 `core::Config.omega_ref` 不是同一项：后者是 `State.omega` 的全局初值，属于会话配置 |
| 架空线路/电缆（线路组） | `Mutual`：每组 1 × `MutualNetwork`（$n$ 端口，串联 $\mathbf R$、$\mathbf L$）+ 2 × `CapacitorNetwork`（$n+1$ 端子，$\mathbf C/2$ 对地）；`Resistive`：每组 $n$ × `Resistor` | 每成员两端引脚；组的互感网络 $2n$ 个端子（$n$ 个端口） | `Mutual`：$\mathbf R = \mathrm{diag}(r_k\ell)$；$L_{kk} = x_k\ell/\omega$、$L_{jk} = k_x\sqrt{L_{jj}L_{kk}}$；$C^{(e)}_{kk} = c_k\ell/2$、$C^{(e)}_{jk} = -k_c\sqrt{C_{jj}C_{kk}}$；$\ell$ 为组长度折线长度，$r,x,c$ 与 $k_x,k_c$ 来自型号行，高级参数可覆盖；$n=1$ 即单导线 π 型。`Resistive`（$\ell <$ `mutual_min_km`）：$R_k = \max(r_k\ell_k, 10^{-6}\ \Omega)$ |
| 串联电抗器 | `MutualNetwork`（1 端口），串在两网络之间 | 2 | $L = X/\omega$、$R$ 取损耗；三相三台 |
| 并联电容器 | `Capacitor`（每相一支，相 ↔ 地或中性） | 2 × $n$ | $C = Q_g/(\omega U_N^2)$；分组投切用「每组一支 `Capacitor`，退出组把 $C$ 置 0」 |
| 并联电抗器 | `MutualNetwork`（1 端口，相 ↔ 地） | 2 × $n$ | $L = U_N^2/(\omega Q)$ |
| 接地网 | `Resistor`（接地网节点 ↔ 地节点） | 1 个接地端子（+ 抽头） | $R_g$ 由土壤电阻率、面积与网格数按简化公式算，可在参数里覆盖；计划里用 `NetDef::WorldGround` 与 `NetDef::Earth` 两个槽；抽头可以开在接地网上 |
| 居民楼/辅助负荷 | 每相一只 `Source`（`form = Current`，直流通道为空） | 相 ↔ 中性（2 × $n$） | 恒功率电流注入，见「负荷注入」；居民楼的参数与 `load`/`dwelling` 标签由元件定义给出 |
| 杆塔 | 无（结构元件） | 无电气端口 | 只有地图占地、`MapShape`、塔型/高度参数与架空线挂点（`route_ports`）；没有电气端口与原语、只有挂点；线路的 `route` 用「塔 + 挂点」引用它，三相/多回线路共用一座塔的不同挂点 |
| 显示分组、地图物、分组框 | 无 | — | 纯显示/外观；分组框是派生的，不是对象 |

补充：

- **线路组的长短两种装配。** $n$ 由识别给出、不设上限。`Mutual` 模式用 $n$ 端口 π 型：$\mathbf L$、$\mathbf C$ 的满阵来自线路/电缆型号行的相间耦合系数 $k_x$、$k_c\in[0,1)$（$k=0$ 即解耦），组取成员中的较小者（保守：任一成员声明解耦，整组都按解耦算；组内不同成员用不同型号时也不会因取值不同而挑不出一个数）。记 $D_L = \mathrm{diag}(L_{kk})$、$D_C = \mathrm{diag}(C_{kk})$，则 $\mathbf L = (1-k_x)D_L + k_x\sqrt{D_L}\,\mathbf 1\mathbf 1^\top\sqrt{D_L}$、$\mathbf C^{(e)} = (1-k_c)D_C - k_c\sqrt{D_C}\,\mathbf 1\mathbf 1^\top\sqrt{D_C}$；$(1-k)D$ 正定、$k\sqrt{D}\,\mathbf 1\mathbf 1^\top\sqrt{D}$ 半正定，所以 $k<1$ 时两者都正定（不依赖 $n$ 的大小）。`MutualNetwork` 取 $l_0 = 1$、$\mathbf L_0 = \mathbf L$（H），$\omega$ 取线路额定角频率（首版 $2\pi\cdot50$）；两只 `CapacitorNetwork` 的参考端都接全局地节点，与 `simulation.md` 的「参考端口接地」一致。串联 $\mathbf R$、$\mathbf L$ 与并联 $\mathbf C$ 都随 $\ell$ 缩放，所以 $n=1$ 时的电气模型就是「串联 RL + 两端各一只对地电容」。
- **短线路的纯电阻装配。** 组长度 $\ell$ 低于型号阈值 `mutual_min_km` 时整组按纯电阻处理：每个成员一只 `Resistor`，$R = \max(r_0\ell_k, 10^{-6}\ \Omega)$，不带 $L$、$C$ 与相间耦合。下限保证支路阻抗非零（core 拒绝零阻抗支路）；短线路因此是「接近理想连接的小电阻」，而不是节点合并。
- **分裂导线不展开到子导体。** 分裂数只进型号行的等效单位参数（$r_0$、$x_0$、$c_0$ 与耦合系数），不产生子导体节点；多相耦合只看组成员，不由分裂数生成。
- **变压器默认满秩。** 装配给每侧留漏抗与励磁支路，`MutualNetwork` 的端口电流本身就是状态量；core 世界整份存档，将来若引入带额外未知量的元件，打开文件同样能原样复原。
- **不生成 `R = 0` 的支路。** 开关与接地开关都用「小电阻 / 大电阻」两档，短线路的电阻有下限，避免结构级重建与零欧环。
- **不使用 `Dynamic` 变体。** 游戏元件全部由 core 的内置变体拼出。这条是硬约束：core 的 `export_state` 不能序列化含 `Dynamic` 的网表，而首版存档直接用 `export_state`。
- **不使用 `Source` 的直流通道。** 首版网络是纯交流的；直流通道块按 core 的跳空判据整块跳过。

### 计划编译与缓存

- 编译单元是 `(Id<ElementDef>, dims)`：把元件定义的原语表按维度展开（每个维度位置生成一份原语/网络槽），再把全部表达式拼成一段栈式程序。展开是线性的，不能按维度预分配定长大表。
- 计划缓存放在 `Assembly` 里（`BTreeMap<(Id<ElementDef>, DimsKey), BuildPlan>`），只随注册表哈希或读取模型时重建；编辑路径只查表与求值。
- 计划里的部件编号 `(prim, sub)` 是存档与绑定表的一部分：只要元件定义内容不变，编号就稳定；内容哈希变了，旧档被拒绝，不存在「编号漂移」。
- 计划编译失败是内容错误：启动校验应发现绝大多数（端口未绑定、表达式引用不存在），运行期再遇到则报 `ContentError` 并拒绝该批编辑，不 panic。

### 地节点与参考点

- 地节点是 core 网表里的一个普通节点，标为偏好参考节点；它只挂各接地网元件的 $R_g$ 与各 `Mutual` 线路组两端电容网络的参考端。
- 一个岛若含地节点，参考节点就是地节点，节点电压即对地电压。首版里接地网与线路组两端电容都接到地节点，所以凡是有接地网或有长线路的连通片，其电压都有物理参考；既没有接地网、也没有任何长线路的连通片自成浮空岛，core 任选参考点，main 给「无接地」告警，检查器把该片电压标注为相对值。
- `features.md` 的「接地网缺失只是提示、不阻止运行」落在这里：没有接地网元件时，接地网节点照旧合并全部地接端子，但不连地；main 只给告警。

### 装配的增量维护

整体重装 = 全量重编译，代价高，不能用在每次连线上。增量维护按「元件」与「线路组」两种单位：

- 一个元件的全部内部网络只属于它自己，不与别的元件共享 core 节点。重建一个元件 = 删掉它拥有的 core 节点/部件 → 对每个接在它引脚上的线路组成员端，把组在该端的端子（串联网络的该端口或电阻的该端 + 该端电容网络的输入）`disconnect` → 重新分配它的网络节点 → 重新执行它的计划并 `connect` → 把这些线路端子重新 `connect` 到新节点；其它元件与组的 core 句柄不变。
- 线路组单位只拥有自己的部件、不拥有节点。改线路 = 重识别受影响的组：删旧组 → 按新组键建部件 → 把各成员两端的端子接到元件已有的节点上；**不重建元件**。识别结果变化（组成员、组键、$n$ 或 `mode` 变了）走同一条路径：按旧 `UnitBinding` 的键删除、按新键写入，所以「拆组/并组/跨阈值」与「改一条线路」是同一种操作。
- 删除元件先删接在它引脚上的线路（及其组），再删元件单位；删除抽头同样先删接在该抽头上的线路。归属规则只有一条：元件拥有自己的 `ElementDefNet` 节点与计划部件，线路组只拥有部件；地节点与接地网节点是全局的，不归任何单位。
- 元件/线路的新增与删除、任意搬移都按上面两条组合；`finish_edits` 只在批末调一次；重写范围同时落在该单位的 `UnitBinding` 上。
- 元件定义的原语不能跨实例共享（注册表校验的第 7 条），所以「删掉这个单位拥有的 core 对象」就是完整的回收；被重新 `connect` 的线路组端子不改组的 `PartKey`，因此不用重写它的 `UnitBinding`。
- 目标是把「一次连线/一次放元件」的重编译范围限制在一个元件或一个线路组内，而不是全网。

core 句柄可能被复用的风险由「重建后整片重写映射」消除：重建的元件/线路组对应的映射项全部替换，其它映射项不动；core 诊断里的句柄先经反查表转成游戏对象与 `ObjId`，找不到时只保留文本。

### 绑定表

装配在内存里维护四样东西：网络到 `NodeId` 的索引、部件到 `core::ElementId` 的读数索引、线路组（成员、组长度、模式与部件，可由模型重算的派生缓存），以及按元件/线路组归属的**所有权表**（增量重建按它删除旧对象）。打开文件不重新装配，所以网络、部件与所有权表都要从存档里恢复，统一放在绑定表里；线路组不进存档，打开文件时由模型重新识别并与绑定表对照：

```rust
struct Binding {
    world_version: u64,                     // 与该批提交后的模型版本一致（失败批与状态槽批也更新）
    earth: NodeId,                          // 全局地节点
    ground: NodeId,                         // 全局接地网节点
    units: Vec<UnitBinding>,                // 按装配单位分组，顺序即装配顺序
}
struct UnitBinding {
    unit: UnitKey,                          // 元件或线路组
    nodes: Vec<(NodeKey, NodeId)>,          // 该单位**拥有**的全部 core 节点
    parts: Vec<(PartKey, core::ElementId)>, // 该单位创建的全部 core 元件
}
enum UnitKey { Element(Id<Element>), LineGroup(Id<Line>) }   // 线路组的键 = 组内最小 Id<Line>
enum NodeKey {
    ElementDefNet { element: Id<Element>, net: u16 },   // 元件内部网络（含地接与中性点网络之外的全部网络）
}
enum PartKey {
    Prim { element: Id<Element>, prim: u16, sub: u16 },
    LineGroupPart { group: Id<Line>, part: LinePart },   // LinePart 见「装配顺序」
}
```

- 键只由模型与元件定义局部编号决定，与 core 槽位无关；`NodeId`/`core::ElementId` 才是 core 槽位下标，打开文件后原样使用。
- `UnitKey::LineGroup` 的键是组内最小的 `Id<Line>`：组成员由模型重新识别得到，键随成员集合变化（删掉最小的成员就会换键），所以拆分/合并/改成员都表现为「删旧键、写新键」。
- 线路组单位的 `nodes` 恒为空：组的端子都接在元件侧的节点上（组不拥有节点）；`parts` 在 `Mutual` 模式下恒为 3 条，在 `Resistive` 模式下等于成员数。
- `NodeKey::ElementDefNet` 是元件内部网络（母线网络、变压器内部节点、中性点等）的键；**每个 `Internal` 网络槽都必有一个节点**，`WorldGround`/`Earth` 槽不产生自己的节点、分别映射到 `Binding.ground`/`Binding.earth`。打开文件不需要解释它的语义，只要所有权表完整，增量重建就能按原样删掉再建。
- **校验**：逐条检查句柄在界内且槽位占用、节点确实是节点、元件确实是元件；每个单位的节点/部件都按元件定义与模型可重算（端口顺序、原语数、内部网络数与特殊网络槽；只算模型侧集合，不创建 core 对象），且每个 `PartKey` 的每个端子都指向存在的节点或 `None`；每个元件/线路组都有一条 `UnitBinding`（允许空），但**不要求**它覆盖别的单位拥有的节点。线路组另按模型重识别一次，组键（= 组内最小 `Id<Line>`）、成员集合、$n$、模式与端子表都必须逐项对上。任何一条不符都视为「模型与 core 世界不一致」，整次打开文件失败（事务性）。
- **维护**：元件/线路组的增量重建只重写该单位的 `UnitBinding`，其它单位不动；元件重建时被重新 `connect` 的线路组端子只改 core 网表，不改 `Binding`。`world.compact()` 返回 `Remap`，按它重写 `Binding` 里的全部 `NodeId`/`core::ElementId`（含 `earth`/`ground`）。
- 绑定表只存句柄与局部编号，不存参数：电气参数以 core 网表为准；main 的 `WorldModel` 存玩家可见的参数与状态，每次编辑同时写两边。

### 开关为什么不是拓扑编辑

`ccineud-core` 的「理想开关」用拓扑编辑实现（`connect` / `disconnect` / 增删元件），代价是结构级重建：符号分解、数值分解、`Hy` 全部重做，大网一次代价很高。分合闸在游戏里是高频操作，不能每次都全量重算。所以：

- 开关、隔离开关、接地开关都是「小电阻/大电阻」两档的普通电阻，分合只改 `R`，失效等级是**数值级**：只重做所在块的数值分解，符号分解与编号不动。
- 代价是合闸有微小的接触电阻压降与损耗（2e-4 Ω 在 1000 A 下压降 0.2 V、损耗 200 W），分闸有极小泄漏（1e9 Ω 在 220 kV 下约 0.2 mA）。首版接受这两个代价。
- 好处是没有零阻抗回路的新触发面：任意合闸组合都不会让 core 报结构错误；接地开关合在带电线路上会得到巨大的电流与告警，而不是编译失败。
- 这条规则不是引擎对「开关」的识别，而是内容写出来的：元件定义的 `R` 表达式使用状态槽，`Select(closed, 2e-4, 1e9)`；引擎只做「状态变化 → 重算 → `modify_element`」。

### 维护与整理

- 删除留下的空洞不主动整理：core 的槽位空洞不影响正确性，只影响快照数组的稀疏度，而 main 通过自己的映射读取，不依赖稠密下标。空洞比例超过 1/4 时（不足 1/4 不触发），在暂停状态下、没有待提交编辑时调 `world.compact()`（它会整体重编译，不要放在运行中的 tick 里），按返回的 `Remap` 重写 `Assembly` 与 `Binding` 里的 core 句柄；模型 id 不变，渲染无感。
- `world.load` 只在新建世界时调用；打开文件走 `World::restore`，运行期一律用编辑方法 + `finish_edits`。

## 仿真与时序

### 时钟与流速

```rust
struct RunState {               // 原 Session
    mode: RunMode,              // Sandbox（首版唯一）；后续加 Mission/Career
    start_of_day: f64,          // 秒，0..86400；默认 06:00；只用于显示游戏内时刻，不参与电气求值
    sim_time: f64,              // 自世界创建起的仿真秒数（core 的 t 之外的另一份记账）
    speed: u16,                 // 0/1/10/60/600；0 = 不推进（等同暂停但不改 paused）
    paused: bool,
    load_level: f32,            // 负荷水平 0.5–2.0
    objectives: Vec<u16>,       // 已完成的目标清单条目；随存档保存
    wall_acc: f64,              // 墙钟余量，满 0.1 s 跑一个仿真刻
    achieved_speed: f32,        // 最近一秒实际完成的仿真秒数 / 墙钟秒
    solver: SolverState,        // Ok | Failed(Diag) | CoreInvalid(Diag)
    undo: UndoStack,            // 撤销/重做栈；运行期状态，不进存档
    alarms: AlarmTable,         // 当前告警与级别聚合；运行期状态，不进存档
    history: HistoryRing,       // 历史曲线环形缓冲；运行期状态，不进存档
    stats: StatsCache,          // 最近一次统计汇总；运行期状态，不进存档
}
```

- 会话内没有主侧的 core 配置镜像：唯一的 `core::Config` 由 `GameWorld.sim.core` 持有（`World::config()`），main 不另存副本，只在新建文件时把模板交给 `World::new`。产品路径不在运行期改它；testkit 的受控注入也只改运行时求解参数（见「与 testkit 的分工」）。
- 新会话的初始配置来自 `GameConfig.default_sim`（一个 `core::Config`）：main 以 `core::Config::default()` 为底，在一处覆盖游戏默认值（`step_levels = [0.1, 0.05, 0.025, 0.0125]`、`omega_ref = 2π·50` 等）；新建文件时把 `init` 归一化为空方案并校验，失败则不创建文档。
- `omega_ref` 是 `Config` 的字段（`State.omega` 的初值），不是 `init` 的一部分；`init` 首版恒为空。`event_capacity` 用 core 默认值，main 不使用 core 事件表。
- 配置随 `core::World::export_state()` 的 blob 保存，打开文件由 `World::restore(blob)` 整份还原；main 既不单独编码配置，也不在 `GameSession` 里保留第二份。
- **仿真刻恒为 0.1 s。** 一个仿真刻 = `core::World::advance_for(0.1)`；core 内部可以退到更小的步长档位，但游戏时间与显示节拍以 0.1 s 为单位。
- **流速是「每个墙钟秒跑多少个仿真刻」**：0 → 不推进，1× → 10，10× → 100，60× → 600，600× → 6000。main 每 tick 把规范化后的 `MainCtx.dt` 累加进 `RunState.wall_acc`，按流速算出应跑的刻数并**整份跑完**（见下）。`speed = 0` 与 `paused` 的区别：前者仍允许编辑与存档、`SimStatus.speed` 为 0；后者改 `paused` 标志。
- **推进刻数只由时间决定，不按耗时预算截断。** `MainCtx.dt` 先规范化：负值、`NaN` 按 0；超过 `MAX_TICK_DT` 按 `MAX_TICK_DT`（`MainConfig` 的常量，首版 0.25 s），超出的墙钟丢弃、不补刻。应跑刻数 `n = floor(wall_acc × speed / 0.1)`，`wall_acc` 只保留不足一刻的余数；`n` 必须整份跑完，既不截断也不留欠账。这样同一 `dt` 序列 + 同一命令/操作序列给出逐位相同的轨迹，推进结果与机器快慢无关。8 ms / 6 ms 是性能目标：超支只体现在 `LatencyStats` 与 `achieved_speed` 上（卡顿后 `dt` 被截断时 `achieved_speed` 会下降），不改变 `n`。不设刻数上限。
- **暂停**只停止推进：编辑、开关、分接头、参数查看、存档照常；`sim_time` 不动。
- 时间只影响运行，不影响建造：建造即时完成，不消耗时间。

### 一个 tick 的顺序

每个 tick 的骨架：先收消息与文件完成事件，再按文档应用编辑/操作，再推进所有已加载文档的仿真，最后给激活文档做地形与采样并发出站消息。

```
step(ctx):
  1. 收消息：把 `MainCtx.messages` 全部拷进 `link.inbox`，按优先级与预算消费；未消费的留到下 tick
  2. 处理文件/存储完成事件（打开读完成 → 进入该文档的分阶段构造；保存/另存完成 → 回执与脏标记；自动保存完成）
  3. 应用命令批与运行操作（按 `DocId` 升序，命令与操作都自带 `doc`）：
       - 命令：校验 → 写模型 → 记墓碑/地块撤销项 → 标脏 → 装配增量 → finish_edits；
         布局脏重算受影响引脚的 `Pin.map`
       - 运行操作：写状态槽 → 重算该元件的数值表达式 → modify_element → 标脏
       - 批末：该文档有模型改动就发它的 `WorldDelta`；`finish_edits` 成功且结构变化时重建显示表并随增量发 `Table`；
         失败时保留旧表、只发该文档的 `Ack` + `Diag`
  4. 推进每个 `Loading` 文档的一份构造工作，发各自的 `Busy`（`progress` 单调不减；完成时发该文档的
     `WorldFull + Table + Snapshot + RestoreUi` 与 `SessionState`）
  5. 若某文档上一刻求解失败或 core 结构待修复，且本批编辑成功：清失败、重试一次推进
  6. 按 `DocId` 升序推进每个 `Loaded` 文档的仿真：
       a. 按该文档的规范化 `dt`、`speed`、`paused` 决定本 tick 跑几个仿真刻；`speed = 0` 与 `paused` 都不推进
       b. 每个仿真刻：刷新到期注入 → advance_for(0.1) → 失败则把该文档置 `Failed`；每 10 刻取统计样本
       c. 应跑刻数整份跑完，不设刻数上限、不因耗时截断；单 tick 耗时只进延迟统计与 `achieved_speed` 观测
  7. 地形：只为激活文档处理 `TerrainRequest` 与地块覆盖，用本 tick 剩余预算生成缺失区块并回 `Terrain`
  8. 采样显示值：只有激活文档按墙钟 10 Hz（或刚提交结构编辑）抽取 SceneValues、判定告警、发 `Snapshot`；
     其它已加载文档只累计到下次被激活时补发
  9. 发 `SimStatus`（激活文档，有变化时）、`DocStatus`（每个已加载文档，每秒）、`Alarms`/`Log`/`Objectives`
     （按文档，有变化时）、`Stats`（激活文档，每秒），以及文件/标签页相关回执
```

要点：

- **消息积压由 main 持有。** `link.inbox` 是 `VecDeque<Inbound>`：`FileCmd`/`Ready`/`DocUi`/`SaveSettings`/`Quit` 先于编辑批处理，`Cmd`/`Ops` 整批原子（不拆开跨 tick）；`TerrainRequest` 是幂等的视口请求，只保留每个文档最新一条（旧的丢弃）。其余消息每 tick 按「条数预算 + 剩余 tick 预算」消费，超出部分顺延：不丢、不改顺序，`Ack`/`FileResult` 在对应批被处理的那一 tick 发出。`Quit`/`Flow::Exit` 之后不再消费。
- **编辑先于推进。** 同一 tick 里先提交编辑再推进，玩家看到的是「改完就生效」；core 的 `finish_edits` 是唯一提交点。编辑批按文档归属应用，不会串到别的世界。
- **多文档推进是串行的。** 每个文档各跑自己的时钟；`ObjId` 发号与模型修改都按 `DocId` 升序串行，文档之间不交错分配。一个文档的求解失败不阻塞其它文档。
- **加载与仿真同 tick。** 先给每个 `Loading` 文档推进一份构造，再推进已加载文档；加载失败只移除该文档，不影响仿真。
- **地形只用仿真之后剩余的 tick 时间。** 地形生成排在仿真之后，只服务激活文档；仿真超支时本 tick 可能一块都生成不了，生成不完整时下一 tick 继续（地形不是仿真输入，少生成只影响显示）。
- **采样与推进解耦。** 激活文档的快照按墙钟 10 Hz 取，不随流速变化（600× 时也是 10 Hz）。
- **一 tick 内不做全量扫描。** 显示值抽取与告警判定都按显示表与规则表做线性扫描（与显示对象数、规则数成正比，不做网络遍历）。

### 推进与失败

- core 的 `advance_for` 返回 `StepReport` 或诊断。被拒步由 core 内部重试；main 只关心最终结果与警告。
- 失败（重试到底仍不收敛、出现非有限值）时：该文档 `solver = Failed`，时间停住，诊断转成错误告警高亮问题对象，`SimStatus` 带失败标志。玩家可以继续编辑/操作；每次成功的编辑批之后 main 自动重试一次 `advance_for(0.1)`，成功则恢复运行。
- `finish_edits` 被拒是**结构错误**，不是求解失败：`solver = CoreInvalid(diag)`，core 仍处「编辑中」，`advance` 会返回 `EditsPending`，所以本 tick 的推进刻数为 0；模型与 core 都保留这批编辑，玩家继续修改，下一次 `finish_edits` 成功即恢复。此时保存不可用（`export_state` 返回 `EditsPending`），界面要明确提示「先修复结构再存档」，而不是显示成求解失败。
- 求解失败不影响存档与撤销：状态停在最后一个被接受的刻，编辑与撤销都照常。

### 隐式欧拉窗口

core 只在「事件替换」之后自动切一段隐式欧拉，用来压掉拓扑突变后的梯形法振铃；main 的开关操作是数值级编辑、不是 core 事件，所以需要 main 主动请求：

- **首选接口**：core 提供显式入口（如 `World::set_scheme_window(Scheme::ImplicitEuler, 0.5)`），main 在每次状态变化导致数值突变（开关/接地开关/投切）后调用。
- **过渡手段**（core 提供该入口之前）：在操作时刻往 core 事件表里塞一条「把该原语换成同参数数据」的事件。core 应用它时会按 `modify_element` 分级判为「无」，但会切隐式欧拉窗口；事件只用于触发格式切换，不改变网表。
- 窗口时长取 0.5 s（5 个仿真刻），可按电压等级配置。

### 负荷注入

负荷按 `features.md` 的「恒功率」处理，但**不做界面元件**。这是 main 里唯一的反馈回路，做成注册表里的闭集行为 `Behavior::Injection`（定义见「原语与构建计划」）。

- 每个负荷元件定义在计划里声明一组注入原语（首版是每相一只 `Source`，`form = Current`，直流通道为空）；注入的 P/Q 由参数与负荷水平表达式给出，表达式用 `Global(LoadLevel)` 读取 `RunState.load_level`，由 `SetLoadLevel` 改变后下一批刷新生效。
- 刷新公式与现在一致：`S_k = (P + jQ)/n`；`U_k` 取上一次接受步的节点交流包络（峰值复相量）；`I_k = 2·conj(S_k)/conj(U_k)`；注入网络为正，负荷取负。写回该 `Source` 的交流源值为 `Complex(Const(Re(I_k)), Const(Im(I_k)))`、`dc = None`——**不能写 `Const` 单值**：core 的 `Const(f64)` 在交流通道只有实部，会把负荷的无功分量静默丢掉。换波形变体只改右端源值，`modify_element` 的失效等级必须仍是右端级；用一条黄金用例（给定电压相量与 S = P + jQ）断言注入电流的实部/虚部与功率因数。
- 刷新时机（纯函数，不依赖运行期簿记）：先按 `I*_k = 2·conj(S_k)/conj(U_k)` 算出理想注入电流，与 core 里该 `Source` 现存的交流源值比较，差值超过请求功率的 0.5% 即刷新；另在「开关/拓扑提交之后」与「`floor(sim_time/0.1) % 50 == 0`」（每 5 s）无条件刷新。判定只读 core 状态、模型参数与 `sim_time`，不保存「上次刷新时的电压」，所以存档往返后的推进与原地续跑逐位相同，文件格式不需要额外的注入字段。
- 刷新预算：每 tick 最多 256 次 `modify_element`，其余跨 tick 分摊。轮转顺序由 `(sim_time, Id<Element>, prim, sub)` 升序决定，不保存游标；大网与高流速下注入会滞后几刻，表现为负荷功率慢几拍跟随电压，不产生错误解，也不影响确定性。
- 电压保护：$|U_k| < 0.05 U_N$ 时冻结为上一次电流（避免 $1/U$ 发散），并由告警标记「负荷失电」。
- 直流通道不注入（`dc = None`）。
- **为什么不做界面元件**：core 的 Newton 分量按「共享求解块」合并，一个配电网的所有负荷与发电机会落进同一个分量，Jacobian 是全部界面未知量的稠密矩阵——数千负荷时规模与 $O(n^2)$ 内存都不可接受；而电流注入的刷新只改 `Data` 源值（右端级），不重分解。
- 为什么不用 `Dynamic` 变体：core 的 `Dynamic` 网表不能直接序列化；另外界面未知量同样会进稠密分量。

### 显示表与快照

main 不把 core 的 `Snapshot` 原样发给渲染：渲染关心的是「这个游戏对象在那个量上是多少」，而不是 core 的槽位布局。于是 main 维护一张**显示表**：

```rust
struct SceneTable {                 // `proto` 线格式；main 另存一份按行对齐的内部取值索引
    version: u64,                      // 结构版本：行集合变化时 +1
    world_version: u64,                // 对应 WorldModel.version
    rows: Vec<SceneRow>,
}
struct SceneRow { subject: Subject, metric: Id<Metric>, idx: u16 }
enum Subject { System, Element(ObjId), Pin(ObjId), Line(ObjId) }   // proto 类型

struct SceneCache {                 // `Simulator.scene`：`SceneTable` + 行对齐的取值索引
    table: SceneTable,              // 线格式的显示表
    rows: Vec<RowAccess>,           // 每行的句柄、部件/网络局部编号与取值入口
}
```

- 行集合由「元件定义声明的 `display = true` 度量 × 实例」「端口通用度量 × 端口/抽头」「系统汇总」生成；规则专用的度量（`display = false`）不产生行。表是 `proto` 类型：`Subject` 里的对象一律是 `ObjId`，`metric` 是注册表下标。
- main 另外保存一份与行对齐的内部取值索引（`SceneCache.rows`：每行的句柄、部件/网络局部编号与取值入口），建表时一次算出；快照抽取只走这份索引，不逐行查编号。`SceneCache` 由 `GameWorld.sim` 持有，结构提交成功时整体重建，失败时保留旧的表与索引。
- 行集合只在结构变化且 `finish_edits` 成功后重建；失败时保留旧表（见「提交与重建」）。渲染拿到表后建立 `subject -> 行区间` 的索引，快照只是一段与行对齐的 `f32`。
- 取值为 `Vec<f32>`，顺序 = 行顺序；单位由注册表的 `UnitDef` 固定，数值一律非 NaN（无意义时写 0 并在告警里说明）。交流量由 core 的峰值复相量换算成 RMS：$U_{\rm rms} = |U|/\sqrt2$、$I_{\rm rms} = |I|/\sqrt2$，功率 $P = \tfrac12\mathrm{Re}(UI^\ast)$。
- 首版内容包声明的量：

| 量 | 对象 | 来源 |
|:--|:--|:--|
| 电压（RMS kV、偏差 %、相角 deg） | 引脚、母线抽头 | 节点交流包络 |
| 电流（RMS A） | 引脚、端子、线路 | 组电流（`Mutual` 组取所属组串联网络的端口电流，`Resistive` 组取该成员电阻的支路电流） |
| 有功/无功（MW/Mvar）与负载率（%） | 元件、线路 | 组电流 × 电压，或快照列 |
| 机组功角、转速、出力/无功 | 发电机元件定义 | 快照列 $\delta,\Omega,P_e,Q_e$ |
| 负荷实际功率与取电比例 | 负荷元件定义 | 注入电流 × 电压 |
| 系统频率、总发电/总负荷/总损耗、极值、计数 | `System` | `StateInfo.omega` 与聚合 |
| 告警级别（0 无 / 1 信息 / 2 警告 / 3 错误） | 元件、线路、引脚 | 规则求值结果聚合 |

- 状态与参数不进显示表：它们随模型增量同步，渲染从镜像读。
- 快照采样：按墙钟 ≥ 100 ms 一次，成功提交结构后立即补一发；`finish_edits` 失败期间继续用旧表（失效行取 0）。渲染按最新值显示，首版不做插值。

### 告警与诊断

```rust
struct Diag { severity: Severity, code: u16, subjects: Vec<Subject>, params: Vec<f64> }
struct Alarm { id: u32, level: AlarmLevel, code: u16, subjects: Vec<Subject>, since: f64, params: Vec<f64> }
```

- **容器**：main 在 `RunState.alarms`（`AlarmTable`）里维护当前告警：按 id 索引的告警行、按主体聚合的级别、以及上一轮下发给渲染的集合；运行期状态，不进存档。
- **来源**：core 的 `Diagnostic`（装配/结构/求解）经反查表映射到游戏对象；main 自己的判定完全由注册表规则给出（电压越限、过载、频率、未取电、无接地、悬空端子、机组停机……都是 `AlarmRule`，主体是 `AlarmSubject`，条件由规则程序表达）。
- **阈值**（`features.md`）：0.4 kV 侧 +7%/−10%，10 kV ±7%，35/110/220/500 kV ±10%；频率 49.8–50.2 Hz；负载率 80% 黄、100% 红。这些是注册表 `thresholds` 数据表，规则按额定电压查表。
- **去重与稳定 id**：告警 id = 哈希 `(code, 主体集合)`，条件持续时沿用同一 id 只更新 `since`；条件消失即删除。渲染按 id 做增删，不重排列表。
- **聚合**：每个对象最多一条「最高级别」告警行显示在对象上；完整列表按级别与时间排序。数千负荷同时失电时不逐栋发告警——按元件定义聚合成一条「未取电 N 户」。
- **本地化**：`code` 是稳定编号，`params` 是数字参数；文本由渲染按注册表的 `text_key` 本地化。
- 规则可以引用标签（`load`、`dwelling`、`grounding`……），所以「居民楼」「接地网」这类概念只存在于内容，不进入引擎分支。

### 统计与历史

- 每 10 个仿真刻（1 s 仿真时间）采一个样本进环形缓冲 `RunState.history`（`HistoryRing`：按 `Id<StatRule>` 分列的定长环，容量来自内容/配置）；总负荷、总出力、频率、最高/最低电压偏差、过载元件数、未取电户数等具体量由统计规则给出。
- 最近一次汇总放在 `RunState.stats`（`StatsCache`），每墙钟秒刷新并随 `Stats` 下发；两者都是运行期状态，不进存档。
- 曲线数据在渲染打开统计面板时按需请求（`RequestHistory`）。
- 沙盒附加统计（元件数、线路条数与总长、负荷数/户数）在结构变化后重算一次，随 `Stats` 下发；它们同样是标签 + 聚合的结果。

## 编辑

### 命令批

渲染把一次用户动作（或一串合并的动作）编成一批命令，带请求号；main 按顺序应用，整批共享一次 `finish_edits`：

```rust
struct Cmd { req: u32, ops: Vec<CmdOp> }    // proto 类型：一条消息 = 一个命令批 = 一个请求号；对象引用一律是 ObjId
enum CmdOp {
    Place { def: Id<ElementDef>, preset: u16,
            diagram: Option<(DiagramPos, u8)>, map: (TileRect, u8),
            dims: Dims, params: ParamSet, states: StateSet, group: Option<GroupId> },
    Remove { obj: ObjId },
    MoveDiagram { obj: ObjId, pos: DiagramPos, rot: u8 },
    MoveMap { obj: ObjId, tiles: TileRect, rot: u8 },
    SetMapEdit { chunk: ChunkKey, edit: ChunkEditPatch },   // 铺地：增量写覆盖/清除覆盖
    Rename { obj: ObjId, name: String },               // 元件/线路/地图物
    SetParams { obj: ObjId, params: ParamSet },
    SetGroup { members: Vec<ObjRef>, group: Option<GroupId> },   // 指定/清除单线图分组
    AddTap { element: ObjId, net: u16, pos: DiagramPos },
    RemoveTap { tap: ObjId },
    DrawLine { a: ObjId, b: ObjId, def: Id<ElementDef>, conductor: ConductorType,
               route: Vec<RouteNodeRef>, params: ParamSet },
    RemoveLine { line: ObjId },
    SetLineParams { line: ObjId, params: ParamSet },
    SetLineRoute { line: ObjId, route: Vec<RouteNodeRef> },
    SetLineEnds { line: ObjId, a: ObjId, b: ObjId },   // 改接两端引脚
    CopySelection { members: Vec<ObjRef> },       // 写入 `GameSession.clipboard`（拥有所有权的快照）
    Paste { at: DiagramPos, at_map: (i32, i32) },   // 粘贴：单线图锚点 → at，地图锚点 → at_map
    MakeBundle { members: Vec<ObjRef>, expanded: bool },   // 新建或替换成组
    SetBundleExpanded { bundle: ObjId, expanded: bool },   // 改展开/收起
    DissolveBundle { bundle: ObjId },                      // 拆组
    Undo { count: u32 }, Redo { count: u32 },
}

enum RouteNodeRef { Waypoint(GeoPos), Tower { tower: ObjId, route_port: u32 } }   // 命令里的路由节点；main 换成 RouteNode
```

- **请求号在消息上。** `Cmd` 与 `Ops` 各带一个 `req`，批内每条操作共享它；`Ack` 回带的 `req` 就是该消息的请求号，`cmd_index` 是 `ops` 下标。渲染侧的请求号单调递增、不复用，`Cmd` 与 `Ops` 共用同一个计数器，到 `u32::MAX` 后回绕到 1（不回绕到 0）；一条消息只回一条 `Ack`。存储请求不带请求号，结果按提交顺序回发（见「消息字段」）。
- **没有「放置某种元件」的命令**：`Place` 只带元件定义、预设、维度、参数与两个视图的位置；角色与合法性由元件定义决定。元件与地图物走同一条命令，线路走 `DrawLine`；结构元件（杆塔）也是 `Place`，只是没有单线图位置。
- **杆塔没有专用命令**：放置、移动、旋转、改参数、删除分别走 `Place`/`MoveMap`/`SetParams`/`Remove`；把塔挂到线路上是 `SetLineRoute`，每条线路要指明挂在哪个挂点。`Remove` 一座被线路引用的塔不会删除线路，只把这些线路 `route` 里的该节点摘掉（模型引用清理），撤销时塔与线路一起恢复。
- **线路路由**：`DrawLine` 与 `SetLineRoute` 里的 `RouteNodeRef` 按 a → b 排列；`Tower` 引用已经存在的结构元件并带挂点下标，`Waypoint` 是无杆塔的拐点。删除线路不删除杆塔（塔是普通元件）；自动立塔的塔由工具在不再被引用时另行删除。
- **编号先换成句柄**：main 收到一批命令后先逐条把 `ObjId` 经 `WorldModel.objects` 换成内部句柄，再做校验与应用；编号查不到或类型不符（例如拿元件编号当地图物用）就是该条命令失败。
- **地图接线与单线图接线是同一条命令。** `DrawLine` 不携带视图信息；main 只按引脚与元件规则校验，不看两端是否有地图锚点。`Pin.map` 为空只影响地图交互，不影响电气合法性；渲染在本地按当前视图的锚点做吸附与预览。
- **校验只在 main，且由注册表驱动**：对象存在、角色匹配、地块不重叠、地块放置闸门（`TilePlace`，按元件定义的标签）与放置谓词（地块标签/坡度/占用）、维度条数与取值（`Dims` 每项 ≥ 1，见「元件定义」）与参数在 schema 范围内、端口存在、抽头网络存在、线路两端是不同元件的不同引脚、抽头只能建在元件定义声明的网络上、结构元件没有电气端口与原语且只有地图放置、地图物没有单线图位置、`route` 里的塔存在且是结构元件、`route_port` 是它的挂点下标（否则 `BadRoutePort`）、同一条线路里同一座塔不重复、`SetMapEdit` 的 `set`/`clear` 下标在 `0..TILES_PER_CHUNK` 内且 `set` 的地块类型存在。电气合理性一律不查；挂点是否已被别的线路占用也不查。元件的 `Place` 必须带地图矩形；有电气端口的元件必须带单线图位置；`PlaceRules.rotate = false` 的元件定义只接受 `rot = 0`（否则 `RotationInvalid`）；`SetParams` 只接受元件（线路用 `SetLineParams`，否则 `RoleMismatch`），`SetState` 只接受带该状态槽的元件；`MoveMap`/`MoveDiagram` 直接写放置，`MoveDiagram` 按元件定义的端口布局重算 `Pin.frame`，两者都重算该元件全部引脚的 `Pin.map` 与引用它的线路几何。
- **对象名规则。** `Place`/`Rename` 里的名字是 0–64 个字符、允许为空（空 = 显示预设/元件定义名）、不含控制字符；**允许重名**，列表与消息按 `ObjId` 区分。超长或含控制字符返回 `NameInvalid`，其余情况一律接受（不做唯一性检查、不做空白裁剪）。
- **铺地是增量补丁。** `SetMapEdit.edit` 是 `ChunkEditPatch`：`set` 写覆盖、`clear` 删除覆盖（回到生成值）；同一格同时出现在两者时先 `clear` 后 `set`，`set` 生效。main 把补丁合并进 `TileMap.edits[chunk]`，结果为空时删除该块条目。撤销记录被 `set`/`clear` 触及格子的旧值（`UndoItem::Tiles`）。
- **删除的连带范围**：`Remove` 一个元件会先删除接在它引脚上的全部线路（以及它的抽头）；`RemoveTap` 会先删除接在该抽头上的线路。撤销时元件、引脚、抽头、线路一起恢复。
- **剪贴板是两个视图的拥有所有权快照。** `CopySelection` 把选中的元件/线路/地图物/显示分组按原样拷成 `ClipObject` 列表（元件定义、预设、维度、参数、状态、两个视图的位置、`group`、线路两端的成员下标与路由里的塔成员下标、分组成员下标），**不含 `ObjId` 与槽位句柄**；`GameSession.clipboard` 只保存这份快照，文档关闭即销毁；空选择把剪贴板清空并成功返回（不报错）。`Paste` 以快照的包围盒最小角为锚点，把有单线图位置的对象整体平移到 `at`、有地图位置的对象平移到 `at_map`，然后按普通 `Place`/`DrawLine` 逐条校验并注册（新 `ObjId`、新槽位）；成员里的线路若另一端不在选择内则**跳过该线路**（不整批失败），同一 `group_id` 沿用原值。
- **显示分组的重建。** `Paste` 在注册完成员对象后，对快照里的每个 `Bundle` 按「旧成员下标 → 新 `ObjId`」映射重建一个新 `Bundle`（`label` 沿用），新分组的 `expanded` 取命令给的值；`Bundle` 没有放置，不参与上面的平移计算，成员映射后为空的分组不创建。新建的 `Bundle` 与其他新对象一样出现在 `Ok` 的 `Ack.created`（`ObjRef`）里。
- **失败语义**：批内命令按顺序应用，遇到第一条失败即停止，返回 `Ack { req, created, error: Some(AckError { cmd_index, code }) }`（`req` 是该批 `Cmd` 的请求号，`cmd_index` 是 `ops` 下标，`code` 是「错误码」里的 `ErrorCode`）；已应用的命令**不回滚**（与 `features.md` 的「自由与后果」一致），但会提交并回该批的实际增量（对象增量和/或 `Terrain`），渲染刷新到实际状态。渲染对可预判的错误在本地先拦，减少往返回合。
- **一次用户动作 = 一批命令**：例如「删除元件」展开成删线路 → 删抽头 → 删引脚 → 删元件；「设置分组」就是对选中的元件发一条 `SetGroup`，共享一次装配提交。

### 提交与重建

1. 命令应用后，按触及的元件/线路标脏，批末重算受影响的线路组：组成员、任一端锚点、识别骨架（`route_key`）、$n$ 或 `mode` 变了都让组**结构脏**（删旧组、建新组）；杆塔的移动/旋转/改参数（只改挂点几何与长度折线，识别键不变）与 `SetLineParams` 只改 $\ell$、$\mathbf R$、$\mathbf L$、$\mathbf C$（以及 `Resistive` 组的 $R$），标为**数值脏**，不重建组——除非 $\ell$ 跨过了阈值、使 `mode` 改变，那仍是结构脏。
2. 装配增量：删旧 core 对象 → 重建这些元件与结构脏的线路组 → `finish_edits()`；数值脏的组按新长度/参数重算矩阵并 `modify_element`，不动拓扑（失效等级由 core 判定：耦合系数从 0 变为非 0 会改变 $\mathbf L_0$ 的零模式，core 可能判为结构级，main 仍只调 `modify_element`）。
3. 只要批内有对象/装配相关改动或状态槽写入，`WorldModel.version + 1` 并累计本批的 `ModelOp`；`Binding.world_version` 同步更新（状态槽写入也同步，即使 core 侧只有数值级 `modify_element`）。纯地图批只递增 `TileMap.edit_epoch`，不推进这两个版本。
4. **布局脏独立于结构脏。** `Place`/`MoveMap`/`MoveDiagram`/`Remove`/`SetParams` 等都标脏相关元件；批末重算受影响引脚的 `Pin.map`（锚点表达式引用参数，所以改参数也要重算）与引用它的线路几何，作为 `Pin` 的普通模型更新随 `WorldDelta` 下发。这一步是显示与地图交互的数据，不依赖 `finish_edits` 是否成功；元件之间没有自动排版，位置只由命令决定。
5. **地图脏独立于装配。** `SetMapEdit` 把补丁合并进 `ChunkEdit` 并递增 `TileMap.edit_epoch`，失效或就地修补受影响的已加载区块、回发这些块的 `Terrain`；不改元件/线路，也不标装配脏。覆盖只影响之后的地块闸门与地形显示，已有对象保持原位。
6. 出站：先发 `WorldDelta`（模型增量，含新对象的 `ObjId` 与更新对象）。`finish_edits` 成功且结构变化时，再重建 `SceneTable`、重算统计口径并发 `Table`；之后下一发 `Snapshot` 带新 `table_version`。
7. `finish_edits` 失败：模型与 core 都保留编辑后的样子（core 仍在编辑中），`solver = CoreInvalid(diag)`；`Ack` 带诊断，渲染显示错误并允许继续修改。此时**保留旧 `SceneTable`**：表中引用已删对象/新增对象的行由 main 的取值索引写 0，`Snapshot` 继续用旧 `table_version`；下一次 `finish_edits` 成功才重建表。因为 core 处于编辑中，`export_state` 返回 `EditsPending`，存档在修复前不可用。

### 运行操作

```rust
struct Ops { req: u32, ops: Vec<RuntimeOp> }   // 一条 `Ops` 消息 = 一个运行操作批 = 一个请求号
enum RuntimeOp {                    // proto 类型：对象引用一律是 ObjId
    SetState { obj: ObjId, slot: u16, value: StateValue },
    SetSpeed { speed: u16 },
    SetPaused { paused: bool },
    SetLoadLevel { scale: f64 },          // 0.5–2.0
}
```

- 一个 `Ops` 消息在批末统一提交一次，成功或失败各回一条 `Ack`（`req` 是该消息的请求号，`cmd_index` 是 `ops` 下标）；失败只影响该条操作，前面的操作保留。
- **状态写入是模型改动。** 状态槽的值有变化时，批末 `WorldModel.version + 1`、同步 `Binding.world_version`，并发只含受影响元件 `Update` 的 `WorldDelta`（渲染侧据此覆盖镜像，见「消息协议」）；写入值与现值相同是空操作，不标脏、不发增量。状态写入**不进撤销栈、不改 `SceneTable` 版本**，参数与状态仍不进显示表。
- 开关、分接头、机组、投切都只是「写状态槽」：main 重算该元件计划的数值，调 `modify_element`，失效等级由 core 自动判定；随后按「隐式欧拉窗口」请求格式切换（只对数值突变的状态变化）。
- 参数与状态分离不变：`SetParams` 是建造参数（进撤销栈），`SetState` 是运行设定（不进撤销栈）。
- 流速与暂停只改 `RunState`，不动网表；`SetLoadLevel` 写 `RunState.load_level`，改的是全部负荷请求功率的全局缩放，下一批刷新时生效。
- 运行操作不进撤销栈。

### 撤销栈的边界

- 进栈：放置/删除/移动/旋转/改名/改参数（建造参数）、接线（含线路两端改接）、抽头、线路路由（含杆塔与挂点）、杆塔的放置、移动与旋转、单线图分组、显示分组、地图物、地图铺地（`SetMapEdit`；撤销记录受影响格子的旧地块类型）。
- 不进栈：状态槽（开关、分接头、机组出力/励磁、投切）、流速、暂停、选择、相机、面板。
- 撤销不会倒回游戏时间，也不会恢复开关位置。

## 组合根、工作区与文件

### `Game`、`AppMode` 与 `Workspace`

main 侧实现 lib `MainHandler` 的唯一类型叫 `Game`，它是整个 main crate 的组合根：从 `ContentSource` 取得注册表、维护 `GameConfig` 与全局设置、维护跨文档单调的编号高水位，并持有 `Workspace`。它自己不再持有某个世界，也不存在「主菜单 vs 游戏中」的全局状态机：启动后进入工作区，工作区可以有 0 个、1 个或多个打开的文档；每个文档是一份文件对应的编辑/运行会话。

```rust
struct Game {
    build: BuildInfo,                 // 协议版本、构建号，进 Welcome
    content: Box<dyn ContentSource>,  // 唯一内容来源
    registry: Option<Registry>,       // 内容主副本；打开文档时克隆给会话；仅 Fatal 为 None
    config: GameConfig,               // 新建文件的模板与上次场景预设
    workspace: Workspace,             // 打开的文档与激活文档
    files: FileIndex,                 // 文件索引缓存；启动时从 `files` 键读入
    ids: NextObj,                     // 全进程单调的 ObjId 高水位
    settings: AppSettings,            // 全局 UI blob、最近文件、上次预设
    link: LinkState,                  // 序号、待 Ack、出站队列与入站积压 `inbox`
    pending: PendingFileIo,           // 已提交、尚未完成的文件读写与自动保存
}

enum AppMode {
    Boot,                               // 已完成加载与校验，等握手
    Workspace,                          // 可打开 0..n 个文档
    Fatal { error: BootError },         // 不可恢复；不再处理文档命令
}

struct Workspace {
    docs: Slab<Document>,               // 槽位下标；标签顺序由渲染决定
    by_id: BTreeMap<DocId, Id<Document>>,// `DocId` 反查；与 docs 同步维护
    active: Option<Id<Document>>,       // 标签页当前激活项；可以为空（起始页）
    next_doc: u64,                      // `DocId` 发号；实例内不复用
}

struct Document {
    id: DocId,                          // 跨 crate 的打开实例编号，不进文件
    kind: FileKind,                     // Save / Map
    editor: EditorKind,                 // Game / Scene；由 kind 决定
    title: String,                      // 文件名或「未命名-N」
    file: Option<FileId>,               // None = 尚未保存的未命名文档
    state: DocState,                    // Loading / Running / Paused / Failed / CoreInvalid
    dirty_epoch: u64,                   // 成功的模型/运行状态修改 +1
    saved_epoch: u64,                   // 最近一次成功写入时的 dirty_epoch
    body: DocBody,
}

enum DocBody {
    Loading { job: LoadingJob },        // 构造产物在 job 里，不是会话
    Loaded { session: GameSession },    // 一个文档一个会话
}

enum DocState { Loading, Running, Paused, Failed, CoreInvalid }
enum FileKind { Save, Map }
enum EditorKind { Game, Scene }

struct DocId(u64);                           // 打开实例编号；实例内单调、不复用
struct FileId(u64);                          // 文件编号；实例内单调、不复用
enum AppModeView { Boot, Workspace, Fatal { code: u16 } }
```

- `DocId` 是打开实例的身份，`FileId` 是持久化文件的身份；两者都是 `u64` 自增、实例内不复用、不进文件内容。`DocId` 只服务消息边界与渲染的标签页；关标签后编号作废，重新打开同一文件得到新的 `DocId`，但 `FileId` 不变。
- 工作区可以为空。空工作区就是起始页：没有世界、没有 `WorldFull/Table/Snapshot`，只有文件列表、最近文件与「新建/打开」；它不是一种「游戏模式」，而是 `Workspace.docs` 为空时的渲染表现。
- `Game` 不把注册表或配置作为构造参数接收。`Game::new()` 使用内置内容与默认配置；`Game::with_env(GameEnv)` 供工具、测试与将来的外部内容包使用。两者都先 `ContentSource::load`、再调用 main 的启动校验；失败进入 `Fatal`，不 panic。
- 注册表由 `Game` 持有主副本，打开文档时 `Registry::clone()` 给 `GameSession`。不使用 `Rc`/`Arc` 的约定下，这是多文档共享内容的最直接做法：克隆是不可变内容的深拷贝，开销只发生在打开文件时；一个进程内所有打开的文档共享同一 `content` 哈希，于是文件头校验、`ObjId` 与渲染侧的注册表解释都只有一套。
- `GameConfig` 只影响下一次新建文件：

```rust
struct GameConfig {
    default_sim: core::Config,        // 新建文件的配置模板；不进 settings，可由 GameEnv 注入
    last_map: Id<MapPreset>,          // 上次新建时选的场景预设，来自 settings
}
struct AppSettings {
    ui_blob: Vec<u8>,                 // 渲染的全局 UI 设置（音量、键位、主题、UI 缩放）
    last_map: Id<MapPreset>,
    recent: Vec<FileId>,              // 最近文件，最多 16 个
}
```

- 单文档的 `DocState` 由 `RunState` 投影，规则与旧版单会话一致：`solver == CoreInvalid` 报 `CoreInvalid`，否则 `Failed` 报 `Failed`，否则 `paused` 报 `Paused`，否则 `Running`；`Loading` 由 `DocBody::Loading` 决定。`SessionState` 消息按 `DocId` 发送，全局只有 `AppMode::{Boot, Workspace, Fatal}`。
- `ObjId` 是全进程唯一的命名空间：`Game.ids` 是唯一高水位，多个文档不各自发号。处理任何可能创建对象的文档操作（命令批、加载阶段、撤销恢复）之前，把该文档 `WorldModel.next_obj` 置为 `Game.ids`，操作结束后把 `Game.ids` 回写为 `next_obj`；`step` 内文档按 `DocId` 升序串行处理，所以不会有两个文档交错取号。关文档、撤销、打开文件都不回退高水位。
- `Game.registry` 与 `Game.settings` 是进程级状态；`Game.workspace` 是文档级状态；两者不混。任何时刻 `AppMode::Workspace` 下 `Workspace` 与 `Game.registry` 都存在（`Some`）；`AppMode::Fatal` 下不再服务，`registry` 可为 `None`。

### `ContentSource` 与内容刷新

```rust
trait ContentSource {
    fn load(&self) -> Result<Registry, ContentError>;   // 只产数据；语义校验由 main 做
}
struct GameEnv {                  // 工具/测试/未来外部内容包的注入面
    content: Box<dyn ContentSource>,
    config: GameConfig,
    build: BuildInfo,
}
```

| 阶段 | 行为 |
|:--|:--|
| 启动 | `load` + `Registry::validate`；失败 `Fatal`。校验通过后注册表存入 `Game.registry` |
| 空工作区 | 显式 `FileCmd::ReloadContent` 时重新 `load + validate`；成功替换 `Game.registry` 并重发 `RegistryMeta`，失败 `Fatal` |
| 有文档打开 | 不检查、不换注册表；返回 `DocumentsOpen`。内容在编辑器里固定，换内容必须关闭全部文档或重启 |

- `RegistryMeta` 不是「连接后只发一次」：启动发一次，之后只在空工作区内容重载时重发；有文档时永远不发。
- `Welcome` 只带协议版本、会话号与构建号；schema/content 由 `RegistryMeta` 携带。
- 同一份 `RegistryMeta` 之后建立/打开的文档，其 `WorldFull/Table/Snapshot` 必须来自同一注册表；每个 `GameSession` 建立时都检查这一点。
- 首版没有内容 stamp 轮询：不在 tick 里检查内容变化，避免多个打开的文档与内容热更交叉。

### 文档生命周期

文档有两种入口（新建、打开）和一种出口（关闭）：

```rust
enum LoadingWork {
    NewFile { map: Id<MapPreset>, seed: u64, config: core::Config,
              model: Box<WorldModel>, startup: StartupPlan, cursor: u32, assembled: bool },
    OpenFile { file: FileId, bytes: Vec<u8>, stage: LoadStage,
               decoded: Option<Box<DecodedSave>> },
}
struct LoadingJob {
    phase: BusyPhase,                 // GenerateWorld / Assemble / Load
    progress: f32,                    // 0..1，单调不减
    work: LoadingWork,
}
enum LoadStage { Header, WorldModel, Restore, BindCheck }
struct DecodedSave { model: WorldModel, run: RunState, binding: Binding,
                     core_state: Vec<u8>, ui_blob: Vec<u8> }
```

| 动作 | 受理条件 | 过程 | 结果 |
|:--|:--|:--|:--|
| 新建文件 | `AppMode::Workspace`；参数合法 | 创建一个未命名文档（`DocId` 立即分配，标签页立即出现，`state = Loading`），生成 `LoadingJob::NewFile`；每个 tick 做一份有界工作并发 `Busy` | 成功后 `state = Running`，文件绑定为 `None`，标题为「未命名-N」；`WorldFull + Table + Snapshot + Alarms + Objectives + SimStatus` 一次发齐 |
| 打开文件 | 文件存在、类型受支持、当前内容哈希兼容 | 分配 `DocId` 与标签页（`Loading`），提交 `Storage::read("file.<id>")`；读完成后校验头部并进入 `LoadingJob::OpenFile`，每 tick 推进 `Header → WorldModel → Restore → BindCheck` | 成功后绑定 `FileId`、标题取文件名，`RestoreUi` 紧跟在世界消息之后；失败则关闭该标签页并发 `FileResult` 错误 |
| 关闭文档 | 文档存在；需要保存时保存成功 | 有未保存修改时由渲染先确认；`Close { save }` 在 main 侧编码并提交写入，写完成后移除文档；选择「不保存」则直接移除 | 标签页消失；激活项按规则顺延；关到最后一个文档时回到起始页 |
| 激活文档 | 文档存在（`Loading` 也可激活，显示加载页） | 更新 `Workspace.active`，发 `Workspace`；已加载文档立即补一发 `Snapshot`、`Stats` 与 `SimStatus` | 只有激活文档出快照；所有已加载文档继续各自推进 |

- 新建与打开可以在同一 tick 受理多个；每个 tick 按 `DocId` 升序给每个 `Loading` 文档推进一份工作，各自发自己的 `Busy`。总加载开销随同时打开的数量线性增长，这是用户可控的行为，不设并发上限；加载阶段仍允许单阶段超预算。
- 新建文件只在受理时做廉价校验：`map` 是存在的 `Id<MapPreset>`；`load_level` 在 0.5..2.0；`start_of_day` 在 0..86400；`GameConfig.default_sim` 克隆后 `init` 归一化为空方案并校验。失败直接拒绝，不创建标签页、不进入 `Loading`。
- 打开文件在受理时先查内存里的 `FileIndex`，读完成后再校验 magic/version/proto/schema/content/digest；任一不符都整体拒绝。打开文件是事务性的：先解码出 `GameWorld`，任何一步失败都不产生半个会话；已经分配的 `ObjId` 高水位不回退（编号只前进）。
- `Loading` 文档的消息结果严格按「应用与文档状态机」的唯一结果表执行（`Close` 取消构造、`Activate`、`DocUi`、`Quit` 受理；`Cmd`/`Ops` 以 `NotLoaded` 拒绝；存档类文件命令以 `InvalidTransition` 拒绝；查询类消息静默丢弃）。加载失败不进入 `Fatal`：关标签、发 `FileResult`，工作区与其它文档不受影响。
- `Fatal` 只在启动或显式内容重载时出现；文档级错误（文件损坏、绑定校验失败、求解失败）都是文档级结果，不把整个工作区打成错误页。
- 关闭激活文档后的新激活项按固定规则选：`DocId` 大于它的最小文档；没有则小于它的最大文档；都没有则 `None`。这样不依赖渲染的标签顺序，重放与测试可复现。
- 文档关闭即销毁 `GameSession`：撤销栈、剪贴板、地形缓存、告警、历史都随之释放；文件字节是唯一持久化载体。`Game.ids` 不回退。

### 标签页、激活与仿真调度

- 标签页的顺序是渲染本地状态（用户拖拽排序不进 main、不持久化）；main 的 `Workspace.docs` 顺序是打开顺序，`Workspace` 消息按 `DocId` 升序给出全部文档，渲染按自己的顺序显示。新建/打开/关闭只改文档集合，不要求渲染重排已有标签。
- 同一时刻只有一个激活文档。渲染只对激活文档发 `Cmd`/`Ops`/`TerrainRequest`/`RequestHistory`/`RequestResync`；main 接受非激活文档的编辑（协议不禁止），但正常 UI 不会产生这种输入。
- **所有已加载文档都推进仿真**：每个 tick，main 按 `DocId` 升序遍历 `Loaded` 文档，各自按自己的 `RunState`（`wall_acc`、`speed`、`paused`、`start_of_day`）推进自己的 `core::World`。后台标签页不因未激活而冻结，切回来时时间已经前进；每个文档的时钟、流速、暂停与失败状态互相独立。
- **只有激活文档出快照**：`Snapshot` 10 Hz、与流速无关，只发给激活文档；后台文档的显示值在切换时由 main 立即补一发 `Snapshot`。后台标签页需要的时间、求解状态与告警数走 1 Hz 的 `DocStatus` 汇总，不逐帧发快照。
- `WorldFull/WorldDelta/Table` 只在该文档变化时发；编辑只发生在激活文档，所以后台文档通常只有时间推进。`Alarms`、`Objectives`、`Log` 对每个已加载文档都发（增量、体积小），保证后台标签页的徽标与切回时一致；`Stats`、`History` 只对激活文档发，激活时补发当前值。
- 每 tick 的仿真总开销随打开文档数线性增长；单文档以 6 ms 为性能目标，但**没有刻数上限、也不因预算跳过任何文档的应推进刻**：刻数只由各文档自己的规范化 `dt` 与 `speed` 决定，所以打开几个文档只影响延迟，不影响轨迹与 `sim_time`。宁可这一 tick 超时，也不改变推进刻数。
- 加载与仿真同 tick 时先处理全部加载工作，再按文档顺序推进仿真，最后发快照与出站消息；文档的创建顺序与 `ObjId` 分配只由输入顺序决定，不受标签顺序或渲染帧率影响。
- `DocStatus` 是后台标签页的唯一周期消息：

```rust
struct DocStatus { doc: DocId, sim_time: f64, solver: SolverView, alarms: u16 }
```

### 文件模型与存储

文件是 `ccineud-lib` 的 `Storage` 里的命名条目，不是操作系统的目录树；原生后端把每个键落成数据目录下的一个文件，web 后端落成 IndexedDB 的一条记录。main 只在 `Storage` 上实现一层文档索引与命名规则：

```rust
struct FileEntry { file: FileId, kind: FileKind, name: String, size: u64 }
struct FileIndex { next: u64, entries: Vec<FileEntry> }   // entries 按 FileId 升序
```

| 键 | 内容 |
|:--|:--|
| `files` | `FileIndex` 编码：`next` 高水位 + 全部 `FileEntry`；启动时读入内存，之后每次变更整份回写 |
| `file.<id>` | 一份文件的字节：存档文件是 `GameSession::to_bytes`，地图文件由场景编辑器定义；`<id>` 是十进制且不含其它字符 |
| `settings` | 全局设置：渲染的全局 UI blob（音量、快捷键、主题、UI 缩放）、上次场景预设、最近文件 `Vec<FileId>`（最多 16 个） |

- `FileId` 从 `FileIndex.next` 发号，单调递增、不回收；文件名 `name` 是去掉扩展名的显示名（1–64 个字符，非空、无控制字符、无路径分隔符），全局唯一；显示时按 `kind` 补 `.ccsave` / `.ccmap` 后缀。重名返回 `FileNameTaken`，非法名返回 `FileNameInvalid`。
- 文件类型由内容 magic 决定：存档文件 `CCSV`，地图文件 `CCMV`。索引也记录 `kind`，打开时先信索引、再用 magic 复核；两者不一致按 `SaveCorrupt` 拒绝。首版只接受 `FileKind::Save`；`Map` 文件可被列出，但打开时返回 `EditorUnavailable`（场景编辑器未实现，见「地图文件与场景编辑器」）。
- 写入顺序：先写 `file.<id>`，成功后再回写 `files` 索引；删除时先改索引、再删数据。进程在两步之间崩溃只会留下无索引的孤儿字节（启动时忽略）或索引里指向缺失数据的条目（打开时报 `FileNotFound`，并可从索引中清理），不会出现「索引指向半份文件」。
- 保存与另存：保存写回文档绑定的 `FileId`；另存分配新的 `FileId`、写入、更新索引，并把文档绑定到新文件。两者成功后都把 `saved_epoch` 更新为提交时的 `dirty_epoch`（异步写期间又有编辑时仍保持脏）。
- 脏标记：`dirty = dirty_epoch != saved_epoch`。成功的 `Cmd` 批（至少一条生效）、成功的 `Ops`（改变持久运行状态：开关、分接头、流速、暂停、负荷水平等）、撤销/重做、地图覆盖写入都会使 `dirty_epoch + 1`；被动的时间推进、相机/选择/面板变化、标签切换不置脏。因此关闭一个只运行过、没有编辑的文档不会提示保存，这段时间进度丢弃；自动保存只在有未保存修改时触发，不会因为时间前进而写盘。文件改名只改索引，不置脏。
- 自动保存：每个有绑定的文档每 5 分钟墙钟检查一次；只在该文档有未保存修改、`state != CoreInvalid`、且没有进行中的写入时触发，写回自己的文件。每个 tick 最多编码一份自动保存，按「激活文档优先、其余按 `DocId` 升序」轮转，避免多个文档同一 tick 一起卡顿；失败只记日志，不打断仿真、不改变绑定。
- 未命名文档不自动保存；用户关闭未命名文档时由渲染询问「另存 / 不保存 / 取消」。
- 最近文件：打开、保存、另存成功后把 `FileId` 移到 `settings.recent` 队首并去重、截断；`ListFiles` 时顺带清理指向已不存在文件的条目。起始页只展示最近文件与全部文件列表。
- 文件列表是内存索引的快照；`ListFiles` 不从 `Storage::list` 重扫，因为 `Storage::list` 会包含 `settings` 等非文件键。索引本身在启动时从 `files` 键读入，缺失或损坏时以空索引启动（已存在的 `file.*` 视为孤儿，用户可通过将来的「修复索引」扩展找回）。
- 文件不携带自己的路径或文件名：路径是索引的属性，复制/改名/移动文件只改索引与字节，不改文件内容。这样同一份字节可以在不同名字下存在（另存），也便于将来的导入/导出。

### 地图文件与场景编辑器

- 游戏有两类文件：**存档文件**（`FileKind::Save`，游戏编辑器打开）与**地图文件**（`FileKind::Map`，场景编辑器打开）。存档文件自包含：地图规格、种子、地块覆盖、起始场景产物都在 `GameSession` 里，打开存档不依赖任何地图文件；地图文件是独立资产，供场景编辑器编辑，并作为将来「从地图新建存档」的来源。
- 首版只实现存档文件与游戏编辑器。文件系统与协议里已经保留 `FileKind::Map`、`EditorKind::Scene` 与 `.ccmap` 后缀；`ListFiles` 会列出地图文件，`Open` 对地图文件返回 `EditorUnavailable`，不创建标签页。场景编辑器（含 `CCMV` 文件格式、地图文件 ↔ `MapSpec`/`ChunkEdit`/`StartupScene` 的映射）在后续版本接入同一个工作区与标签页，不改变存档文件格式与游戏编辑器。
- 场景编辑器将来打开地图文件时，走与游戏编辑器相同的标签页生命周期：`Workspace` 出现新标签 → `Loading → Running`，只是 `Document.editor = Scene`、`DocBody` 换成场景编辑器自己的文档状态；世界/仿真/显示表消息不适用于它，文件消息、`Workspace`（含激活项）、`Quit` 共用。首版不让 `DocBody` 泛化，避免为未实现的编辑器引入空分支。

### 启动、退出与内容重载

- 启动：`Game::new`/`with_env` 先读 `settings` 与 `files` 索引，再 `ContentSource::load + validate`；成功进入 `AppMode::Workspace` 并只发 `Welcome`。收到 `Ready` 后发 `RegistryMeta` 与 `Workspace { docs: [], active: None }`；起始页没有任何世界消息。
- 退出：`FileCmd::Quit` 在所有文档都已加载完成、没有未保存修改、没有进行中的读写时返回 `Exit`；任一文档脏则返回 `DirtyDocuments`，由渲染询问「保存全部 / 不保存 / 取消」。`Quit { force: true }` 丢弃未保存修改、取消所有 `Loading` 文档并退出；已提交的写由 lib 冲刷。退出时不自动保存（自动保存只按周期触发），避免关窗口时隐式写盘。
- 内容重载：`FileCmd::ReloadContent` 只允许在工作区没有任何文档时受理；重新 `load + validate`，成功则整体替换注册表并重发 `RegistryMeta`，失败进入 `Fatal`。有文档打开时返回 `DocumentsOpen`。首版不再做按 stamp 轮询的隐式刷新：编辑器打开文档后内容固定，换内容必须关掉全部文档或重启。
- `Welcome` 只带协议版本、会话号与构建号；schema/content 由 `RegistryMeta` 携带。`RegistryMeta` 在启动与空工作区内容重载时发；有文档打开时不发。
- `Ready` 幂等；`Boot` 中除 `Ready` 与 `LoadSettings` 外的消息按 `NotReady` 拒绝（有回执的回 `NotReady`，无回执的静默丢弃，见「应用与文档状态机」的状态表）；`Fatal` 后连接终止，全部入站消息静默丢弃。

## 文件、存档与设置

### 文件格式

存档文件由 `GameSession` 编码：`GameSession::to_bytes(&self) -> Result<Vec<u8>, SaveError>` 把世界与运行状态一起写成字节；core 的配置在 `Simulator.core` 的 `StateBlob` 内，main 不单独编码。没有为文件另设镜像结构；注册表只写标识（schema/content），不写内容本身。打开文件在 `Loading` 中分阶段校验并解码出 `GameWorld`（见「打开文件流程」），失败时标签页关闭，工作区与其它文档不动。

```rust
struct GameSession {
    world: GameWorld,
    registry: Registry,              // 打开时从 Game.registry 克隆；本会话恒定的内容副本
    clipboard: Clipboard,            // 运行期状态，不进文件；关标签销毁
}
struct GameWorld {                   // 状态根：世界状态的主体
    model: WorldModel,               // 地图（种子、MapSpec 与 ChunkEdit）、元件、线路、地图物、引脚、显示分组与模型版本
    terrain: TerrainCache,           // 区块缓存与加载队列；派生数据，不进文件
    sim: Simulator,                  // core::World（含配置）、装配映射、绑定表
    run: RunState,                   // 时钟、流速、暂停、负荷水平、目标、撤销栈、告警、历史与统计
    ui_blob: Vec<u8>,                // 该文档的渲染 UI 状态（相机/面板/视图），main 只存放与回发
}
struct Simulator {
    core: core::World,
    assembly: Assembly,              // 网络/部件读数索引、线路组与反查表；打开时从 Binding 重建
    binding: Binding,
    scene: SceneCache,               // 显示表 + 取值索引；打开后重建，不进文件
}
```

字节流按固定顺序写成（无外层结构）：

```
magic | version | proto | schema | content
| WorldModel | RunState | Binding | core_len + core_state
| ui_len + ui_blob | digest
```

- `magic` 区分文件类型：存档文件 `CCSV`，地图文件 `CCMV`（首版不实现后者）。`version`/`proto`/`schema`/`content` 的语义与原存档头部相同；`digest` 覆盖它之前的全部字节。
- **字段顺序固定。** 每段按声明顺序写，容器按槽位/索引升序写，不依赖哈希遍历；同一状态重复保存得到相同字节（与 `ObjId`、`FileId` 无关）。
- **`WorldModel` 直接编码。** 每个竞技场按槽位顺序写占用标记与对象载荷（含元件解析后的挂点几何与引脚地图锚点）；地图写 `MapSpec`、`seed`、`ChunkEdit` 稀疏覆盖与 `edit_epoch`，不写区块缓存；`StartupScene` 不写，起始场景生成的建筑、装饰与线路是普通对象。`Slot.obj`、`WorldModel.next_obj`、`WorldModel.objects` 不写；打开时按「竞技场类型顺序 + 槽位升序」从 `Game.ids` 起重新发号，结束后回写高水位。
- **区块缓存不进文件。** `TerrainCache` 是 `(MapSpec, seed, ChunkEdit)` 的派生缓存，打开后按需重建；重新生成的地形与保存前逐位相同。
- **`Simulator` 只编码世界侧。** `Binding` 按 `UnitKey`/`NodeKey`/`PartKey` 的稳定顺序写；core 世界调 `sim.core.export_state()` 得到 `StateBlob` 整份写进 `core_state`，配置在 blob 内部；`World::restore(blob)` 从同一份 blob 还原配置、网表与状态。
- **`RunState` 只写持久字段。** `mode`、`start_of_day`、`sim_time`、`speed`、`paused`、`load_level`、已完成的目标等写入；`wall_acc`、`achieved_speed`、`solver`、`undo`、`alarms`、`history`、`stats` 不写，打开后按默认值重建。注入刷新没有独立簿记（判定是 core 状态、模型参数与 `sim_time` 的纯函数，见「负荷注入」），所以重建 `wall_acc` 也不改变后续轨迹。`SceneCache` 与 `clipboard` 同样不进文件。
- **`ui_blob` 直接写。** 渲染编码、main 不解释；打开后原样回发。
- **注册表标识在头部。** `schema` 与 `content` 由 `session.registry` 写入；打开时逐项与 `Game.registry` 比较，不符整体拒绝。元件定义以 `Id<ElementDef>` 直接编码：内容哈希不符时整档拒绝。
- **编号不进文件。** `ObjId` 只服务 main 与渲染之间的同步，打开后按全局高水位重新发号，再发 `WorldFull`。
- **文件不含显示表、告警、历史与装配缓存。** 绑定表只保存推导结果对到 core 的句柄；网络、线路组（由模型重新识别）、`SceneCache`、告警表、历史缓冲、统计缓存、撤销栈与剪贴板在打开时由模型与绑定表重建。

### 保存、另存与关闭

- **保存**：先把本 tick 的编辑批提交完（`to_bytes` 要求没有待提交编辑，否则以 `EditsPending` 失败），再取该文档最新的 `ui_blob`，调用 `session.to_bytes()`。它内部调 `sim.core.export_state()`；网表含 `Dynamic` 时 core 返回诊断，`to_bytes` 把它当成保存失败上报，不写坏档。编码是同步的，大网下要几十毫秒：手动保存、关闭与另存允许这一次卡顿；自动保存按墙钟节流并每 tick 最多一份。
- 保存前若 `solver = CoreInvalid`（上一次 `finish_edits` 被拒），`export_state` 返回 `EditsPending`，本次保存直接失败并提示先修复结构；文档保持打开、脏标记不变。
- 写入是异步的：`to_bytes` 成功后提交 `Storage::write`，完成事件在后续 tick 到达；成功时更新 `saved_epoch`（只对提交时的 `dirty_epoch` 生效），失败时保留脏标记并回 `FileResult` 错误。同一文档同时只允许一个进行中的写入，重复保存返回 `DocBusy`。
- **另存**：`SaveAs { doc, name }` 分配新的 `FileId`，写入字节并更新索引，成功后把文档绑定到新文件、标题更新为新名字；失败不改变原绑定与脏标记。另存不要求文档当前已绑定文件，未命名文档就是这样获得第一个文件。
- **关闭**：`Close { doc, save }`。`save = true` 时先保存再关闭；未命名文档返回 `UntitledDocument`，由渲染先弹「另存」对话框，拿不到名字就取消关闭。保存失败时文档保持打开并停在当前状态。`save = false` 时直接丢弃未保存修改（渲染已确认）。关闭 `Loading` 文档取消构造并移除标签页，不产生 `FileResult` 之外的错误。
- **退出**：`Quit` 见「启动、退出与内容重载」；退出不隐式保存，未保存修改要么由渲染逐个保存，要么 `force` 丢弃。
- 保存成功后不清空撤销栈、不重置时钟、不换会话；只是把当前字节写到文件。连续两次「无编辑、无推进」的保存得到相同字节。

### 打开文件流程

```
1. 渲染发 FileCmd::Open { req, file }；main 查内存 FileIndex，确认存在且 kind 受支持
2. 分配 DocId、创建标签页（DocInfo: state = Loading），发 Workspace；提交 Storage::read("file.<id>")
3. Read 完成：确认文档仍存在且仍为 Loading；**按层校验，每层有自己的错误码**：
   ① digest（覆盖它之前的全部字节，失败 `SaveCorrupt`）→ ② magic / version / proto（失败 `SaveCorrupt` 或
   `SaveKindMismatch`）→ ③ schema / content（失败 `SaveIncompatible`）。任何一层失败都不进入段解码
4. 失败 → 移除该文档、发 Workspace + FileResult { Err }；工作区与其它文档不动
5. 成功：进入 LoadingJob::OpenFile，每 tick 推进一个阶段并发 Busy：
   a. Header：头部已校验，进入解码
   b. WorldModel：解码 WorldModel（按固定顺序重新发号，含地图种子/MapSpec 与 ChunkEdit）、
      RunState、Binding、core_state、ui_blob
   c. Restore：World::restore(core_state)（配置在 blob 内）
   d. BindCheck：用 Binding 校验句柄并重建内存里的 Assembly（网络、线路组、部件、反查表）；
      校验 Binding.world_version 与 WorldModel.version 一致，按模型重算一次网络键与线路组
6. 成功：把 DocBody 换成 Loaded { session }（registry 用 Game.registry.clone()），
   发 WorldFull → Table → Snapshot → RestoreUi → Alarms → Objectives → SimStatus；
   文档 state 按 RunState 给出；如果它是当前激活文档则快照立即可见，否则等激活时补发
```

- **校验是分层的，`digest` 在最前。** 因为 `digest` 覆盖它之前的全部字节，任何字节改动（包括头部字段、`WorldModel`、`Binding`、`core_state`）在没有重算 `digest` 时都会先被 `SaveCorrupt` 拦下，达不到 `SaveIncompatible`/`SaveKindMismatch`/`BindingInvalid`/`CoreRestoreFailed` 这几层。测试要验证后面的层，必须在篡改后重算 `digest`（见 [integration-test.md](integration-test.md) 的 `SaveCorruptor`）。
- 打开不重建 core 网表、不重放编辑与运行操作：core 世界与 main 模型都是文件里的样子，绑定表把它们接起来。校验绑定表时会按模型重算一次网络键与线路组（只算模型侧的网络槽与成员集合，不创建 core 对象），确认每个 `NodeKey`、`UnitKey::LineGroup` 的键/成员数/模式与 `PartKey` 都还对得上。
- 还原后比较 core 的 `state().t` 与文件里的 `sim_time`：不一致以 core 的 `t` 为准、把 `sim_time` 对齐，并记一条诊断。
- core 的 `World::restore(blob)` 在空 World 上整体还原配置、网表与状态。
- 打开期间文档不可编辑；同一 tick 可以打开多个文件，它们各自的 `LoadingJob` 按 `DocId` 顺序推进。失败只影响该文档。
- 打开成功后文档的 `dirty_epoch = saved_epoch = 0`（刚读入的状态视为已保存）；此后第一次成功编辑把 `dirty_epoch` 推到 1。

### 设置与全局 UI

- `settings` 键：主体是渲染的全局 UI blob（音量、缩放、键位、色盲模式、主题等），加上 main 自己的少量项（上次场景预设、最近文件）。每个文档的相机/面板/视图在文件自己的 `ui_blob` 里，不进 `settings`。
- 渲染发 `SaveSettings { blob }`（每 2 s 一次、退出前一次）写全局设置；`DocUi { doc, blob }` 更新该文档的 UI 状态（切换标签、保存前、节流）。`LoadSettings` 在启动时读一次并回 `Settings` 结果。
- 全局 UI blob 与文档 UI blob 的编码都由渲染定义，main 不解释；`version` 由渲染自己处理兼容。
- 版本迁移：首版不做；`version`、`proto`、`schema` 或 `content` 不符直接拒绝并提示（pre-alpha 策略）。
- 文件列表、最近文件、设置三者互不影响；删除文件不删设置，另存不覆盖原文件。

## 只读世界视图（mod API）

`GameWorld` 是状态根，也是引擎对外的**唯一产品只读访问面**（`testkit` 的 `model()`/`core()` 原始借用是测试专用例外）：集成测试的 oracle 与将来的 mod API 都只经这套 getter 读世界，**不再有 `ModelView` 这类归一化投影**。投影会引入第二份字段布局，模型每改一处就要同步两处，mod 拿到的也不是活数据；getter 直接借用 `GameWorld` 里的活结构。

### 原则

- **只读。** 全部 `&self`、返回借用；不提供 `&mut GameWorld`，也不返回可写句柄。改世界的唯一入口仍是命令批与运行操作，确定性、撤销栈与模型增量因此不会被绕开；mod 将来的写入路径也只能是「发命令」，不是直接改模型。
- **不分配、不排序、不 panic。** 迭代按槽位下标升序（`Slab` 天然如此）或按 `ObjId`/`ChunkKey` 升序；不建临时 `Vec`、不按内容排序、不做哈希遍历；越界与空槽返回 `None` 或空迭代器。需要内容序的调用方自己排。
- **借用期限。** 返回值与 `&GameWorld` 同寿，下一次 `&mut GameWorld`（下一条命令批、下一 tick）后失效；与 `core::World::netlist()` 的约定一致，跨 tick 使用要自己拷贝。
- **稳定契约。** 这些类型与 getter 是公开 API：只加字段与方法，不删、不改已有语义。新增元件、地块、建筑或地图物种类不需要新 getter——种类是注册表数据，getter 只回 `Id<ElementDef>`、`Id<Tile>`、`Id<Metric>` 这类下标。
- 只读视图集中在 `game/view.rs`，写成 `GameWorld` 的固有方法，不另设包装类型，也不为测试单开一套读法。

### 世界元素

```rust
impl GameWorld {
    // 身份与版本
    fn model_version(&self) -> u64;
    fn next_obj(&self) -> u64;
    fn seed(&self) -> u64;
    fn objects(&self) -> impl Iterator<Item = (ObjId, ObjSlot)>;          // 按 ObjId 升序
    fn obj(&self, id: ObjId) -> Option<ObjSlot>;                          // 唯一的 ObjId 反查入口

    // 地图
    fn map_spec(&self) -> &MapSpec;
    fn chunk_edit(&self, key: ChunkKey) -> Option<&ChunkEdit>;
    fn chunk_edits(&self) -> impl Iterator<Item = (ChunkKey, &ChunkEdit)>;  // 按 (cx, cy) 升序

    // 元件、线路、地图物
    fn elements(&self) -> impl Iterator<Item = (Id<Element>, &Element)>;
    fn element(&self, id: Id<Element>) -> Option<&Element>;
    fn lines(&self) -> impl Iterator<Item = (Id<Line>, &Line)>;
    fn line(&self, id: Id<Line>) -> Option<&Line>;
    fn props(&self) -> impl Iterator<Item = (Id<Prop>, &Prop)>;
    fn prop(&self, id: Id<Prop>) -> Option<&Prop>;

    // 连接：引脚（线路经 `Line.a`/`b` 引用引脚）
    fn pins(&self) -> impl Iterator<Item = (Id<Pin>, &Pin)>;
    fn pin(&self, id: Id<Pin>) -> Option<&Pin>;

    // 显示分组
    fn bundles(&self) -> impl Iterator<Item = (Id<Bundle>, &Bundle)>;
    fn bundle(&self, id: Id<Bundle>) -> Option<&Bundle>;

    // 派生结构：线路组（与装配同一份实现，不重算）
    fn line_groups(&self) -> &[LineGroup];

    // 运行状态：时钟、流速、暂停、负荷水平、求解器状态、目标
    fn run(&self) -> &RunState;
}

impl GameSession {
    fn world(&self) -> &GameWorld;
    fn registry(&self) -> &Registry;
}

impl Game {
    fn workspace(&self) -> &Workspace;
    fn documents(&self) -> impl Iterator<Item = (DocId, &Document)>;   // 按 DocId 升序
    fn document(&self, doc: DocId) -> Option<&Document>;
    fn active_document(&self) -> Option<&Document>;
    fn session(&self, doc: DocId) -> Option<&GameSession>;             // 仅 Loaded 文档
    fn registry(&self) -> Option<&Registry>;                           // Boot/Workspace；Fatal 为 None
    fn app_mode(&self) -> AppModeView;
    fn id_high_water(&self) -> u64;                                    // 全进程 `ObjId` 高水位 `Game.ids`
}
```

- `workspace()`/`documents()`/`document()` 是文档级只读入口；`session(doc)` 只对 `Loaded` 文档返回 `Some`。多文档共享的注册表只经 `Game::registry()` 读，不要求每个会话暴露自己的克隆。
- 其余 getter 与语义不变。

- `line_groups()` 返回装配增量维护的那份识别结果，不在 getter 里重算：组识别只有一份实现（见「多相线路组」），测试、mod、装配与绑定校验读到的必须是同一份结果。
- 绑定表不进产品读 API：它的键与值都带 core 的 `NodeId`/`core::ElementId`，直接暴露会把 core 的句柄命名空间带进 mod 契约；读电气结果的产品路径是显示表与快照，测试用 `testkit` 的 `binding_report()` 看单位、节点、部件与所有权。
- `run()` 只暴露运行状态的只读字段；计数与 `testkit` 注入字段不属于存档，也不在这套 getter 里。
- 地形、显示表与快照不进这套 getter：地形由 `mapgen` 纯函数按 `(&MapSpec, seed, chunk)` 加上 `ChunkEdit` 重算，`TerrainCache` 是运行期派生数据，显示表与快照是消息契约，测试分别经 `TerrainRequest` 与 `Table`/`Snapshot` 断言，同一语义不在两处各留一份。
- `core::World` 不进产品读 API：它带第二套句柄命名空间，读电气结果的产品路径是显示表与快照；测试要直接看 core 时走 `testkit` 的 `core()`（见 [integration-test.md](integration-test.md)）。
- 会话配置也不进产品读 API：`core::Config` 的 `init` 带 `NodeId`/`core::ElementId`，暴露它等于把 core 句柄命名空间带进 mod 契约。需要断言配置时走 testkit 的 `core().config()`；产品侧唯一需要知道的是「配置由 world 持有、随存档走」。
- 只读视图不随数据复制：`Element.ports`、`Line.a`/`b`、`Line.route`、`Pin.owner` 这些引用字段以句柄形式直接暴露，调用方按需二次查表；越界引用由模型不变量保证不会出现，getter 不做额外校验。

### 与 testkit 的分工

`testkit` feature 只加三样东西，不重复只读视图：

1. **原始借用**：`model()`（`&WorldModel`）与 `core()`（`&core::World`），只用于整体/增量等价检查与 core 状态断言；字段布局不是产品契约。
2. **派生报告**：`debug_summary`（模式、版本号、各竞技场占用、撤销栈深度与内存占用、告警条数、历史样本数、计划缓存条目数等计数）、`binding_report`（单位、节点、部件与端子、地、所有权与校验结果）、`assembly_summary`（网络/部件/组键）与 `rebuild_and_compare`（整体 vs 增量）。报告是拥有所有权的诊断结构，放在数据所属模块（`runtime`、`assemble`、`sim` 等），feature 关闭时不编译。
3. **注入**：内容源替换、故障注入（`TestOverrides`）、编号起点、运行时配置注入（`GameSession::set_solver_config(SolverConfigPatch)` → `World::set_config`，patch 只含运行时可调项），以及 `Sim` 的直连入口（`apply_cmd_batch`/`advance_sim`）。
   `force_solver_failure` 内部对 `World::set_config` 做「改极端 `max_iter`/`atol` → 推进 → 无论成败恢复原配置」，保证失败诊断来自 core 的真实求解路径；配置不是 `TestOverrides` 的持久字段，恢复后 `to_bytes` 与未注入时逐位相同。

派生报告与注入点都不进存档：`TestOverrides`、计数器与报告结构都用 `#[cfg(feature = "testkit")]`，关闭时不存在；`to_bytes` 的字节序列在两种 feature 设置下必须逐位相同（`INV-SAVE-01`）。直连入口必须复用 `step` 的同一条命令应用与推进函数，不得出现第二套编辑或推进语义。

## 消息协议（ccineud-common）

`ccineud-common` 的 `proto` 模块只放消息、线格式对象、稳定错误码 `ErrorCode` 与编解码，不含语义：main 与 render 各自把消息翻译成自己的类型。本文「世界模型」与「注册表与元件定义」写的是 main 的数据形状；`proto` 的公开类型是它的线格式镜像——字段一一对应，对象引用一律换成 `ObjId`。两份定义由同一份字段表生成（宏或代码生成），手写两份也可以。注册表的数据结构放在同一 crate 的 `registry` 模块（元件定义、地块类型、标签、度量、符号、规则、表达式、原语、地图规格与场景预设数据），`RegistryMeta` 等消息按需引用它们；`content` 模块放首版内容包。`content` 不参与编解码，render 只需要 `registry` 里的表现子集类型。

### 编码与分帧

- 小端、定长整数、无对齐填充；`Packet` = `u32 len | u16 kind | u16 flags | u32 seq | payload`，`len` 是 payload 字节数（不含头）。`proto` **不分片**：一条消息就是一个 `Packet`，由 lib 的 `Message` 整块搬运（lib 不设大小限制）；实现只在单条消息超过 16 MiB 时记一条警告（软阈值，不是协议上限），`WorldFull` 随世界规模线性增长。
- 字符串 = `u16 len + UTF-8`；列表 = `u32 count + 元素`；枚举 = `u8 tag + 负载`；可选值 = `u8 tag + 值`；`f32/f64` 按 IEEE-754 位模式。
- 浮点一律 finite；NaN 不编码（main 侧保证不产生，render 侧解码后按 0 处理并计一次协议警告）。
- `seq` 每方向独立单调递增，从 1 开始；渲染发现序号跳变就请求重同步。
- 编解码必须是纯函数、无分配池、可 fuzz：解码失败返回错误，不 panic，不部分应用。

### 对象编号

`proto` 模块里不出现 main 的槽位句柄，所有对象引用都是 `ObjId`；注册表下标（`Id<MapPreset>`、`Id<ElementDef>`、`Id<Metric>` 等）是内容下标，不是对象引用，直接沿用 `ccineud-util` 的 `Id<T>`：

```rust
struct ObjId(u64)                   // main 实例内自增、永不复用、不进存档
enum ObjKind { Element, Line, Prop, Pin, Bundle }
struct ObjRef { kind: ObjKind, obj: ObjId }
```

- 单值引用直接写 `ObjId`；需要自带类型的引用用 `ObjRef`（显示分组成员、剪贴板成员等）。
- `runtime` 只在边界上翻译：出站从槽位里取 `ObjId`，入站经 `WorldModel.objects` 反查句柄；查不到就返回 `UnknownObject`。
- 渲染侧为每类对象维护自己的竞技场与 `ObjId → 本地句柄` 的映射；镜像、绘制、命中测试与缓存都用本地句柄。
- 编号在删除后不复用，所以「渲染拿着已删除对象的编号发命令」是确定的失败。

### 应用与文档状态机

全局状态只有三个阶段：

```mermaid
stateDiagram-v2
    [*] --> Boot
    Boot --> Workspace: Ready + Welcome + RegistryMeta + Workspace{docs: []}
    Boot --> Fatal: 内容校验失败 / 协议不符
    Workspace --> Fatal: 空工作区内容重载失败
```

- `Boot`：内容已加载、等握手；没有文档、没有世界。
- `Workspace`：工作区可打开 0..n 个文档；`docs` 为空时渲染显示起始页，没有任何世界消息。打开和关闭文档不改变全局状态。
- `Fatal`：不可恢复（启动内容校验失败、空工作区重载内容失败、协议版本不符）；之后不再处理文档/文件命令。

每个文档有自己的状态：

```mermaid
stateDiagram-v2
    [*] --> Loading: New / Open 受理
    Loading --> Running: 构造完成（文档变为激活）
    Loading --> Paused: 构造完成且文件里 paused
    Loading --> [*]: 失败 / 关闭标签
    Running --> Paused: SetPaused
    Paused --> Running: SetPaused
    Running --> Failed: 推进失败
    Paused --> Failed: 推进失败
    Failed --> Running: 编辑成功后重试成功
    Running --> CoreInvalid: finish_edits 被拒
    Failed --> CoreInvalid: finish_edits 被拒
    CoreInvalid --> Running: 下一次成功提交
    Running --> [*]: Close
    Paused --> [*]: Close
    Failed --> [*]: Close
    CoreInvalid --> [*]: Close
```

- `SessionState` 是文档级枚举：`Loading / Running / Paused / Failed / CoreInvalid`，由 `DocState` 与 `RunState` 派生（投影优先级 `CoreInvalid > Failed > Paused > Running`，`Loading` 由 `DocBody` 决定）。全局 `Boot`/`Workspace`/`Fatal` 不放进 `SessionState`；`Fatal` 单独用 `Fatal` 消息。
- New/Open 受理时新文档自动成为激活文档，发 `Workspace`（新标签页立即可见）；构造完成时发 `SessionState` 与文档级世界消息。关闭激活文档时按「`DocId` 更大的最小者 → 更小的最大者 → 无」选新激活项，再发 `Workspace`。
- 运行状态内的迁移与旧版单会话一致：`SetPaused` 只切暂停位；推进失败是 `Ok → Failed`，成功编辑后重试成功是 `Failed → Ok`；`finish_edits` 被拒是 `Ok/Failed → CoreInvalid`，下一次成功提交是 `CoreInvalid → Ok`。不同文档的迁移互不影响。
- 每条入站消息在每个全局/文档状态下的结果唯一，不保留「忽略或拒绝」的二义；下表是唯一权威：

| 消息 | `Boot` | `DocId` 不存在（空工作区或已关闭） | `Loading` 文档 | `Loaded` 文档 | `Fatal` |
|:--|:--|:--|:--|:--|:--|
| `Ready` | 进入 `Workspace` | 幂等，无副作用 | 幂等，无副作用 | 幂等，无副作用 | 静默丢弃 |
| `LoadSettings` | 受理，回 `Settings` | 受理 | 受理 | 受理 | 静默丢弃 |
| `SaveSettings` | 静默丢弃 | 受理（无回执） | 受理（无回执） | 受理（无回执） | 静默丢弃 |
| `FileCmd`：`New`/`Open`/`ListFiles`/`DeleteFile`/`RenameFile`/`ReloadContent`/`Quit` | `FileResult { Err: NotReady }` | 受理（前置条件见「文件模型与存储」） | 受理（`Quit` 取消构造） | 受理 | 静默丢弃 |
| `FileCmd`：`Activate`/`Close`/`Save`/`SaveAs` | `FileResult { Err: NotReady }` | `FileResult { Err: UnknownDoc }` | `Activate`/`Close` 受理；`Save`/`SaveAs` `InvalidTransition` | 受理 | 静默丢弃 |
| `Cmd`/`Ops` | `Ack { Err: NotReady }` | `Ack { Err: UnknownDoc }` | `Ack { Err: NotLoaded }` | 受理 | 静默丢弃 |
| `DocUi` | 静默丢弃 | 静默丢弃 | 受理（记进该文档的 UI 缓存） | 受理 | 静默丢弃 |
| `TerrainRequest`/`RequestHistory`/`RequestResync` | 静默丢弃 | 静默丢弃 | 静默丢弃 | 受理 | 静默丢弃 |

- 「静默丢弃」= 不产生任何出站消息、不改变任何状态；它只用于幂等的查询类消息（视口、历史、重同步、设置），这些消息渲染本来就可以重发。命令与文件请求永远有回执，绝不静默。
- 不带 `doc` 的消息（`New`/`Open`/`ListFiles`/`DeleteFile`/`RenameFile`/`ReloadContent`/`Quit`/`SaveSettings`/`LoadSettings`/`Ready`）只看 `Boot` 与 `Fatal` 两列，其余列一律按「受理」处理；带 `doc` 的消息才按文档状态分列。
- `Fatal` 之后连接终止：全部入站消息静默丢弃，不再发 `Fatal`，也不再发任何世界消息。
- 文档级非法迁移只返回表中给出的那一个码，且不改变文档状态。
- `Activate` 任意存在的文档（含 `Loading`）都合法；激活 `Loading` 文档只是显示它的加载页。激活不改变 `DocState`，也不发 `SessionState`。
- `Workspace` 是唯一的文档列表权威：任何新建、打开、关闭、标题变化、脏标记变化、激活变化都发一整份 `Workspace`；文档数很小，不做增量。渲染收到后重建标签列表，对已存在的 `DocId` 保留本地视图状态。

### main → render

| 消息 | 时机 | 内容 |
|:--|:--|:--|
| `Welcome` | 首次 tick | 协议版本、会话号、构建号 |
| `RegistryMeta` | 启动一次；空工作区内容重载时重发；有文档打开时不发 | `schema`/`content` 与注册表的**表现子集**：元件定义（键、角色、标签、预设、参数 schema、状态槽、端口与单线图端口布局、挂点的键/文本键/回路相号、地图模型、度量、符号、放置规则）、地块类型（外观、属性标签、放置闸门）、**地图规格（生成器、图层、高程层、地块规则）与场景预设列表（键、名称、`Id<MapSpec>`；不含 StartupScene）**、单位、标签、数据表、渲染需要的规则与文本键 |
| `Workspace` | 文档集合、标题、脏标记或激活项变化 | `docs: Vec<DocInfo>`（按 `DocId` 升序）+ `active: Option<DocId>`；空工作区就是起始页 |
| `SessionState` | 文档状态变化 | `doc` + `Loading/Running/Paused/Failed/CoreInvalid`；失败与 `CoreInvalid` 的细节在 `SimStatus`/`Diag` |
| `Busy` | `Loading` 文档的每个 tick | `doc` + 阶段（`GenerateWorld`/`Assemble`/`Load`）+ 进度（0..1，单调不减） |
| `WorldFull` | 文档新建/打开/重同步 | `doc` + 世界全量（线格式对象、引用为 `ObjId`，含地形种子、`MapSpec` 与地块覆盖版本）+ `world_version` |
| `WorldDelta` | 该文档有对象/装配相关改动或状态槽写入时（含 `finish_edits` 失败的批；纯地图批不发） | `doc` + `Vec<ModelOp>` + `world_version` |
| `Table` | 该文档结构变化且 `finish_edits` 成功后 | `doc` + `SceneTable`（`table_version`、`world_version`、行集合） |
| `Snapshot` | 激活文档 ≥ 100 ms 墙钟；激活时立即补一发 | `doc` + `table_version` + `sim_time` + `Vec<f32>` 值 |
| `SimStatus` | 激活文档有变化时 | `doc` + 流速、暂停、实际流速、游戏时间、求解状态（含 `CoreInvalid`）、延迟统计 |
| `DocStatus` | 每个已加载文档每秒 | `doc` + `sim_time` + `solver` + `alarms` 计数；后台标签页的时间/状态/徽标 |
| `Terrain` | 响应请求 / 地块覆盖变化后 | `doc` + `req`（0 = 非请求触发的推送）+ `ChunkKey` + LOD0 地块数组；不含对象 |
| `Diag` | 该文档装配/求解后 | `doc` + 诊断列表 |
| `Alarms` | 该文档告警变化时 | `doc` + 增量：新增/更新/删除的告警 |
| `Stats` | 激活文档每秒；激活时补发 | `doc` + 汇总、沙盒计数 |
| `History` | 响应请求 | `doc` + 环形缓冲的曲线数据 |
| `Log` | 该文档有事件时 | `doc` + 事件日志条目 |
| `Objectives` | 文档变化时 | `doc` + 目标清单状态 |
| `FileList` | 响应 `ListFiles` | `req` + `Vec<FileEntry>` |
| `FileResult` | 除成功的 `Quit` 外每个 `FileCmd` 一个 | `req` + `op` + `doc: Option<DocId>` + `file: Option<FileId>` + `Result<(), ErrorCode>` |
| `Settings` | 响应 `LoadSettings` / 写设置后 | 全局 UI blob（`Option<Vec<u8>>`）+ 最近文件 `Vec<FileEntry>` |
| `RestoreUi` | 打开文件完成后 | `doc` + 该文档的 UI blob 原样返回 |
| `Ack` | 每批命令与运行操作 | `doc` + `req` + `created: Vec<ObjRef>` + 失败时 `error = Some(AckError { cmd_index, code })` |
| `Fatal` | 协议/内容不可恢复错误 | `ErrorCode` + 失败条目（`items: Vec<ContentErrorItem>`：`rule`、可选内容键、说明）；渲染显示错误页并停止发命令 |

```rust
struct DocInfo {
    doc: DocId,
    kind: FileKind,
    editor: EditorKind,
    title: String,
    file: Option<FileId>,
    state: DocState,
    dirty: bool,
}
struct ModelOp { doc: DocId, kind: ObjKind, obj: ObjId, op: Op }
enum Op { Add, Remove, Update }                          // Add/Update 带完整对象；Remove 只带 obj
enum FileOp { New, Open, Activate, Close, Save, SaveAs, ListFiles, DeleteFile, RenameFile, ReloadContent, Quit }
```

- `WorldFull` 的 `doc` 决定它替换哪个文档的镜像；渲染按 `DocId` 维护每个标签页的镜像，不把不同文档的消息混进同一个世界。
- `WorldDelta` 的 `version` 仍是**该文档**的模型版本；渲染对每个文档独立维护版本。
- `Snapshot` 只对激活文档发；后台文档在激活时由 main 立即补发，渲染不需要为后台文档保留实时显示值，但保留其表与镜像。
- `DocStatus` 是后台标签页唯一的周期消息；激活文档另有完整 `SimStatus` 与 `Snapshot`。
- `Alarms`、`Objectives`、`Log` 对每个已加载文档都发；`Stats`/`History` 只对激活文档发，激活时补发当前值。
- `FileList` 的条目按 `FileId` 升序；`name` 是显示名（不含扩展名），渲染按 `kind` 补后缀。最近文件在 `Settings.recent` 里（已解析成条目），不在 `FileList` 里重复。
- `FileResult` 与 `FileList` 是文件请求的唯一回执；`Workspace` 不替代它们（打开失败时 `Workspace` 少一个文档，`FileResult` 给出错误）。除「成功的 `Quit` 直接退出、不发回执」外，每个 `FileCmd` 恰好一个 `FileResult`；`ListFiles` 恰好一个 `FileList` 与一个 `FileResult`（成功/失败）。
- `RestoreUi` 在 `WorldFull` 之后、`SessionState` 的 `Running/Paused` 同批或紧邻发送；渲染按 `doc` 恢复相机与面板。

### render → main

| 消息 | 时机 | 内容 |
|:--|:--|:--|
| `Ready` | 首帧 | 协议版本 |
| `FileCmd` | 文件/标签页操作 | `req` + `FileOp`：`New` / `Open` / `Activate` / `Close` / `Save` / `SaveAs` / `ListFiles` / `DeleteFile` / `RenameFile` / `ReloadContent` / `Quit` |
| `Cmd` | 用户编辑 | `doc` + `req` + `CmdOp` 批；仅 `Loaded` 文档 |
| `Ops` | 用户操作/时间控制 | `doc` + `req` + `RuntimeOp` 批；仅 `Loaded` 文档 |
| `TerrainRequest` | 激活文档视口变化 | `doc` + `req` + `focus`（视口中心块坐标）+ 可见块列表 |
| `RequestHistory` | 打开统计面板 | `doc` + 曲线范围 |
| `DocUi` | 该文档 UI 状态变化/切换标签/保存前 | `doc` + UI blob（相机、面板、视图、折叠集合）；main 存进文档，保存时写入 `ui_blob` |
| `SaveSettings` | 全局设置变化/退出前 | 全局 UI blob（音量、快捷键、主题、UI 缩放）；main 写进 `settings` |
| `LoadSettings` | 启动首帧 | 请求全局设置 |
| `RequestResync` | 序列号跳变/版本不符 | `doc` + 期望的 `world_version`；仅 `Loaded` 文档 |

`FileOp` 的字段：

```rust
enum FileOp {
    New { kind: FileKind, map: Id<MapPreset>, load_level: f64, start_of_day: f64 },
    Open { file: FileId },
    Activate { doc: DocId },
    Close { doc: DocId, save: bool },
    Save { doc: DocId },
    SaveAs { doc: DocId, name: String },
    ListFiles { kind: Option<FileKind> },
    DeleteFile { file: FileId },
    RenameFile { file: FileId, name: String },
    ReloadContent,
    Quit { force: bool },
}
```

- `New` 首版只接受 `kind = Save`；`map`/`load_level`/`start_of_day` 与旧版新建参数语义相同。地图文件的新建留给场景编辑器。
- `Close { save: true }` 对未命名文档返回 `UntitledDocument`；渲染应先弹另存对话框，再以 `SaveAs` + 关闭意图处理（见渲染文档）。
- `Quit` 在任一新标签有未保存修改时返回 `DirtyDocuments`；`force = true` 丢弃未保存修改并退出。`Loading` 文档在退出时取消构造。
- `ListFiles` 可带 `kind` 过滤（`None` = 全部）；结果与请求 `req` 对应。
- `DocUi` 与 `SaveSettings` 都是尽力而为的节流更新：渲染切走标签、保存前、退出前各强制发一次；main 不收不到就丢，只在保存时使用当前缓存的 blob。

### 消息字段

两张消息表里的每条消息都有固定字段顺序；世界对象是模型结构的线格式镜像，其余消息的字段如下（顺序即编码顺序，计数宽度见「编码与分帧」）。

```rust
// —— main → render ——
struct Welcome { proto: u16, session: u32, build: u32 }
struct Fatal { code: ErrorCode, items: Vec<ContentErrorItem> }
struct ContentErrorItem { rule: RuleId, key: Option<Key>, detail: String }
struct RegistryMeta { schema: u16, content: u64, view: RegistryView }
struct Workspace { docs: Vec<DocInfo>, active: Option<DocId> }
struct DocInfo { doc: DocId, kind: FileKind, editor: EditorKind, title: String,
                 file: Option<FileId>, state: DocState, dirty: bool }
struct SessionState { doc: DocId, state: DocState }
enum DocState { Loading, Running, Paused, Failed, CoreInvalid }
struct Busy { doc: DocId, phase: BusyPhase, progress: f32 }
enum BusyPhase { GenerateWorld, Assemble, Load }
struct WorldFull {
    doc: DocId,
    world_version: u64,
    seed: u64,
    map: MapSpec,
    edit_epoch: u64,
    chunk_edits: Vec<(ChunkKey, ChunkEdit)>,
    elements: Vec<ElementWire>,
    lines: Vec<LineWire>,
    props: Vec<PropWire>,
    pins: Vec<PinWire>,
    bundles: Vec<BundleWire>,
}
struct WorldDelta { doc: DocId, world_version: u64, ops: Vec<ModelOp> }
struct Table { doc: DocId, table: SceneTable }
struct Snapshot { doc: DocId, table_version: u64, sim_time: f64, values: Vec<f32> }
struct SimStatus { doc: DocId, speed: u16, paused: bool, achieved_speed: f32, sim_time: f64,
                   solver: SolverView, latency: LatencyStats }
struct DocStatus { doc: DocId, sim_time: f64, solver: SolverView, alarms: u16 }
enum SolverView { Ok, Failed { diag: DiagItem }, CoreInvalid { diag: DiagItem } }
struct LatencyStats { ticks: u16, msg_in: u32, msg_out: u32, sim_ms: f32, tick_ms: f32 }
struct Terrain { doc: DocId, req: u32, chunk: ChunkKey, cells: Vec<TileCell> }
struct Diag { doc: DocId, items: Vec<DiagItem> }
struct Alarms { doc: DocId, add: Vec<Alarm>, update: Vec<Alarm>, remove: Vec<u32> }
struct Stats { doc: DocId, values: Vec<f32>, sandbox: SandboxCounts }
struct SandboxCounts { elements: u32, lines: u32, line_km: f32, loads: u32, dwellings: u32 }
struct History { doc: DocId, range: HistoryRange, samples: Vec<HistorySample> }
struct HistorySample { sim_time: f64, values: Vec<f32> }
struct Log { doc: DocId, entries: Vec<LogEntry> }
struct LogEntry { sim_time: f64, kind: LogKind, subjects: Vec<ObjId>, code: Option<u16> }
enum LogKind { Edit, Op, Storage, Alarm, Diagnostic, Session }
struct Objectives { doc: DocId, changed: Vec<ObjectiveState> }
struct ObjectiveState { code: u16, done: bool, since: Option<f64> }
struct FileList { req: u32, entries: Vec<FileEntry> }
struct FileResult { req: u32, op: FileOp, doc: Option<DocId>, file: Option<FileId>,
                    result: Result<(), ErrorCode> }
struct Settings { blob: Option<Vec<u8>>, recent: Vec<FileEntry> }
struct RestoreUi { doc: DocId, blob: Vec<u8> }
struct Ack { doc: DocId, req: u32, created: Vec<ObjRef>, error: Option<AckError> }
struct AckError { cmd_index: u32, code: ErrorCode }

// —— render → main ——
struct Ready { proto: u16 }
struct FileCmd { req: u32, op: FileOp }
struct Cmd { doc: DocId, req: u32, ops: Vec<CmdOp> }
struct Ops { doc: DocId, req: u32, ops: Vec<RuntimeOp> }
struct TerrainRequest { doc: DocId, req: u32, focus: ChunkKey, visible: Vec<ChunkKey> }
struct RequestHistory { doc: DocId, range: HistoryRange }
struct DocUi { doc: DocId, blob: Vec<u8> }
struct SaveSettings { blob: Vec<u8> }
struct LoadSettings { req: u32 }
struct RequestResync { doc: DocId, world_version: u64 }
```

- `SessionState` 不再含 `Boot`/`Menu`/`Fatal`：全局阶段由 `Workspace` 消息与 `Fatal` 表达。
- `RegistryView` 的字段是 `element_defs`/`tiles`/`map_specs`/`map_presets`/`units`/`tags`/`tables`/`metrics`/`port_metrics`/`system_metrics`/`symbols`/`rules`；`ElementDefView`/`TileView`/`MapPresetView`/`RuleView` 是注册表同名结构的线格式子集，去掉 `build`、`behaviors`、表达式与程序、矩阵规格；`ElementDefView.visuals` 不带 `map_ports`，`MapPresetView` 不含 `StartupScene`。
- `ElementWire`/`LineWire`/`PropWire`/`PinWire`/`BundleWire` 是模型对象的线格式镜像，字段一一对应、引用换成 `ObjId`：元件带解析后的 `route_ports` 与每个固定端口的 `Pin.map`；线路带 `length_km`；引脚带 `owner`/`at`/`frame`/`map`/`label`；显示分组带 `label`/`expanded`/`members: Vec<ObjRef>`。
- `FileEntry` 由 `ccineud-lib` 的存储层与 main 的文件索引共同定义：`{ file: FileId, kind: FileKind, name: String, size: u64 }`；`FileId` 是 `u64`。`FileOp` 是文件请求的操作种类，回执原样带回。
- `Table` 的负载就是「显示表与快照」里的 `SceneTable`；`DiagItem` 就是「告警与诊断」里的 `Diag`；`Alarm`、`ModelOp`、`TileCell`、`ChunkKey`、`MapSpec`、`ChunkEdit`、`ObjRef` 沿用前文；`HistoryRange` 是 `{ from_sim: f64, to_sim: f64 }`。
- `Stats.values` 与 `HistorySample.values` 的顺序都等于 `RuleSet.stats` 的下标顺序，单位由统计规则引用的度量决定。
- `Terrain.req` 对应 `TerrainRequest.req`；非请求触发的推送（铺地、换图后的重发）用 `req = 0`。
- 文件请求按提交顺序回发（lib 保证完成事件按提交序交付），渲染侧用 FIFO 对账；`FileResult.req` 与 `FileCmd.req` 一一对应。
- 四个版本号各管一件事：`version` 是文件格式版本，`proto` 是消息线格式版本（`Ready`/`Welcome` 交换，不符即进 `Fatal`），`schema` 是注册表数据结构版本（决定解码实现是否相容），`content` 是内容哈希（决定文件与当前内容是否同一份）。四者独立演进：加字段升 `proto`，改注册表结构升 `schema`，只改内容数据只动 `content`，改文件布局升 `version`。

### 错误码

所有失败结果都带一个 `u16` 稳定码；闭集定义在 `ccineud-common` 的 `proto`，文本键由同一份表固定（形如 `err.unknown_object`），渲染按码直接索引本地化，不经注册表。

```rust
struct ErrorCode(u16)        // 0 = Ok
```

`u16` 分段互不重叠：

| 区间 | 归属 | 用途 |
|:--|:--|:--|
| `0x0000`–`0x0FFF` | 内容 | `AlarmRule.code`/`ObjectiveRule.code`，内容分配、稳定不变 |
| `0x1000`–`0x1FFF` | main | `Ack`、`FileResult`、`Session` 与 `Fatal` 的失败码（下表） |
| `0x2000`–`0x2FFF` | main | 启动与内容校验（`Fatal`） |
| `0x3000`–`0x3FFF` | core | core `Diagnostic` 码（`Diag.code`、`SimStatus.solver` 里的 `DiagItem.code`），main 只映射不重编号 |
| `0x7FFF` 以上 | 保留 | 不分配 |

命令与对象：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1000` | `UnknownObject` | 编号查不到：未分配、已删除未撤销、其它文档或打开前 | `NEG-01/03/04`、`IT-REMOVE-015` |
| `0x1001` | `ObjKindMismatch` | `ObjRef.kind` 与编号实际类型不符 | `NEG-02`、`IT-PROTO-015` |
| `0x1002` | `RoleMismatch` | 命令与对象角色不符 | `IT-MOVE-002/010`、`IT-ATTR-005`、`IT-WIRE-018`、`IT-BUNDLE-003`、`IT-OPS-007` |
| `0x1003` | `UnknownElementDef` | `Id<ElementDef>` 不在注册表 | `IT-PLACE-014`、`NEG-11` |
| `0x1004` | `UnknownPreset` | 预设下标在元件定义内越界 | `IT-PLACE-011/014`、`NEG-11` |
| `0x1005` | `UnknownConductor` | 导体型号行不存在 | `IT-LINE-007`、`NEG-11` |
| `0x1006` | `UnknownTile` | `Id<Tile>` 不存在 | `IT-MAP-005`、`NEG-11` |
| `0x1007` | `UnknownMetric` | `Id<Metric>` 在消息或表里解析失败 | `IT-PROTO-013`、`NEG-11` |
| `0x1008` | `UnknownMapPreset` | `New.map` 不存在 | `IT-FILE-005` |
| `0x1009` | `FieldNotSupported` | 命令不支持的字段 | `IT-ATTR-003/007` |
| `0x100A` | `ClipboardEmpty` | 未复制就 `Paste` | `IT-CLIP-004` |
| `0x100C` | `IdExhausted` | `next_obj` 到达 `u64::MAX` | `IT-ROBUST-012` |
| `0x100D` | `NameInvalid` | 对象名超过 64 字符或含控制字符 | `IT-ATTR-001` |

`0x100B` 保留不分配（避免与既有文档的码冲突）；新增码从各段末尾续号。

参数与状态：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1020` | `ParamCount` | `ParamSet` 条数不等于 schema | `NEG-05` |
| `0x1021` | `ParamType` | 参数类型与 schema 不符 | `NEG-05`、`IT-PLACE-011` |
| `0x1022` | `ParamRange` | 参数越界 | `NEG-05`、`IT-PLACE-011` |
| `0x1023` | `ParamStep` | 参数不符合步长 | `NEG-05` |
| `0x1024` | `ParamNotFinite` | 参数为 NaN/Inf | `NEG-05`、`IT-ROBUST-002` |
| `0x1025` | `ParamValueInvalid` | 枚举 tag 越界、表行越界、文本超长等取值非法 | `NEG-05`、`IT-PLACE-011` |
| `0x1026` | `DimsInvalid` | `Dims` 条数与元件定义不符，或某一项为 0 | `IT-PLACE-005` |
| `0x1027` | `StateSlotOutOfRange` | 状态槽下标越界 | `IT-OPS-007` |
| `0x1028` | `StateTypeMismatch` | 状态值类型与槽类型不符 | `IT-OPS-007` |
| `0x1029` | `StateOutOfRange` | 状态值越界 | `IT-OPS-006/007` |

放置与地图：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1040` | `TileDenied` | 地块闸门（`TilePlace`）拒绝 | `IT-PLACE-002`、`IT-MAP-006` |
| `0x1041` | `FootprintOverlap` | 占地与既有元件/地图物重叠 | `IT-PLACE-003`、`IT-MOVE-003` |
| `0x1042` | `FootprintInvalid` | 宽高为 0 或负 | `IT-PLACE-007`、`NEG-07` |
| `0x1043` | `CoordinateOutOfRange` | 坐标或占地矩形越出 `i32` 地块范围 | `NEG-07` |
| `0x1044` | `PlacementMissing` | 元件缺地图位置，或有电气端口的元件缺单线图位置 | `IT-PLACE-006` |
| `0x1045` | `PlacementForbidden` | 该元件定义不允许的视图位置（结构元件/地图物带 `diagram`） | `IT-PLACE-008/010` |
| `0x1046` | `RotationInvalid` | `rot` 不是 0/90/180/270，或元件定义 `rotate = false` 时给了旋转 | `NEG-06`、`IT-PLACE-015` |
| `0x1047` | `MapEditIndexOutOfRange` | `SetMapEdit` 的块内下标越界 | `IT-MAP-005/007` |

线路与网络：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1060` | `LineSameElement` | 两端引脚属于同一元件 | `IT-WIRE-005/006`、`IT-LINE-004` |
| `0x1061` | `LineSamePin` | 两端是同一个引脚 | `IT-WIRE-008`、`IT-LINE-004` |
| `0x1062` | `BadLineDef` | `DrawLine` 的 `def` 不是 `Role::Line` | `IT-LINE-008` |
| `0x1063` | `BadRoutePort` | `route_port` 越界，或该结构元件没有挂点 | `IT-LINE-006`、`IT-REG-016` |
| `0x1064` | `DuplicateTower` | 同一线路的 `route` 里同一座塔出现两次 | `IT-LINE-006` |
| `0x1065` | `TapNotDeclared` | 抽头建在元件定义未声明可抽头的网络上 | `IT-WIRE-002` |
| `0x1066` | `TapNetOutOfRange` | 抽头网络下标越界 | `IT-WIRE-002` |

会话、文档与文件：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1200` | `NotReady` | `Boot` 中除 `Ready`/`LoadSettings` 外的消息 | `IT-SESS-002` |
| `0x1201` | `InvalidTransition` | 文档级非法迁移：对 `Loading` 文档 `Save`/`SaveAs`，以及其它与该文档状态不相容的文件操作（`DocId` 不存在或已关闭一律用 `UnknownDoc`） | `IT-DOC-006` |
| `0x1202` | `NotLoaded` | 仅 `Loaded` 文档可用的命令（`Cmd`/`Ops`）打到了 `Loading` 文档 | `NEG-10`、`IT-DOC-006` |
| `0x1203` | `UnknownDoc` | `DocId` 不存在或已关闭 | `NEG-10`、`IT-SESS-004` |
| `0x1204` | `BadRequest` | 请求号重复/乱序、帧头非法、空批、表-快照不匹配 | `IT-ROBUST-005/006`、`IT-PROTO-005` |
| `0x1205` | `InvalidNewFileParam` | `New` 的 `load_level`/`start_of_day`/`default_sim` 非法 | `IT-DOC-002` |
| `0x1206` | `DocumentsOpen` | 有文档打开时请求 `ReloadContent` | `IT-SESS-008` |
| `0x1207` | `DirtyDocuments` | 有未保存修改时 `Quit`（未 `force`） | `IT-FILE-008` |
| `0x1208` | `DocBusy` | 同一文档已有进行中的读写/保存，重复请求 | `IT-FILE-011` |
| `0x1209` | `EditorUnavailable` | 打开地图文件但场景编辑器未实现（首版） | `IT-FILE-004` |
| `0x120A` | `UnsupportedFileKind` | 文件类型不受支持/未知 magic | `IT-FILE-004` |

存档与存储：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1280` | `EditsPending` | core 仍处「编辑中」（`CoreInvalid` 未修复） | `IT-SAVE-006/007`、`IT-OPS-020` |
| `0x1281` | `SaveCorrupt` | magic/version/proto/digest 不符或截断 | `IT-SAVE-009/010` |
| `0x1282` | `SaveIncompatible` | `schema` 或 `content` 不符 | `IT-SAVE-011`、`IT-REG-014` |
| `0x1283` | `BindingInvalid` | 绑定表句柄、键、成员数或 `world_version` 不符 | `IT-SAVE-014/015`、`IT-BIND-006` |
| `0x1284` | `CoreRestoreFailed` | `World::restore` 返回诊断 | `IT-SAVE-018` |
| `0x1285` | `FileNotFound` | 读/删/改名不存在的文件；索引指向缺失数据 | `IT-FILE-013/014` |
| `0x1286` | `StorageQuota` | 配额不足 | `IT-SAVE-029` |
| `0x1287` | `StorageUnavailable` | 存储不可用 | `IT-STOR-007`、`IT-SAVE-029` |
| `0x1288` | `StorageIo` | IO 失败 | `IT-SAVE-029` |
| `0x1289` | `StorageInvalidKey` | 键不合规（lib 的 `InvalidKey`） | `IT-STOR-004` |
| `0x128A` | `FileNameInvalid` | 文件名为空/超长/含控制字符或路径分隔符 | `IT-FILE-009` |
| `0x128B` | `FileNameTaken` | 同名文件已存在（另存/改名） | `IT-FILE-009` |
| `0x128C` | `UntitledDocument` | 未命名文档直接保存或带保存关闭 | `IT-FILE-010` |
| `0x128D` | `SaveKindMismatch` | 索引的 `kind` 与文件 magic 不符 | `IT-FILE-012` |

仿真：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x12A0` | `SolverFailed` | 推进失败到重试上限 | `IT-OPS-018/019` |
| `0x12A1` | `CoreInvalid` | `finish_edits` 被拒 | `IT-OPS-020/021` |

启动与内容：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x2000` | `ContentInvalid` | 11 条启动校验任一失败（具体条目见 `Fatal.items`） | `IT-REG-002` |
| `0x2001` | `ProtocolVersionMismatch` | 握手/`Ready` 协议版本不符 | `IT-SESS-006` |
| `0x2002` | `SchemaMismatch` | 注册表 `schema` 与解码实现不符 | `IT-SESS-007` |

- `GameSession::to_bytes` 的 `SaveError`、`Game::new`/`with_env` 的 `BootError`、`Ack` 的失败结果、`FileResult` 与 `Fatal` 都只带 `ErrorCode` 与数字参数；内容校验失败统一报 `ContentInvalid`，具体条目随 `Fatal.items` 下发（`Log` 是文档级消息，不承载启动失败；`BootError` 同样带条目）。
- 每个码在 `ccineud-common` 里都有固定文本键（`err.<snake_name>`）与一行说明，测试方案的门禁按这张表核对覆盖；新增失败路径必须先加码，再写用例。

### 渲染侧的重同步

- 重同步按文档进行，只对 `Loaded` 文档有意义；`Loading` 文档收到 `WorldDelta/Table/Snapshot` 按协议错误处理，空工作区收到任何世界消息也是协议错误。
- 渲染为每个文档维护 `world_version` 与 `table_version`。`WorldDelta` 的版本必须是该文档当前值 +1；否则丢弃该文档的全部增量并 `RequestResync { doc }`。
- `Table` 与 `Snapshot` 按文档与版本配对：`Snapshot.table_version` 小于该文档手里的表版本就丢弃这一帧；大于说明表丢失，请求该文档重同步；`Table` 的版本比手里的新就整体替换并重建该文档的索引（模型增量可以先于新表到达，此时旧表继续服务）。
- `Snapshot` 的行数必须等于该文档表行数；否则按「表-快照不匹配」处理。
- 重同步 = 该文档的 `WorldFull` + `Table` + 立即一发 `Snapshot`，随后照常；不影响其它文档。
- 激活文档切换不触发重同步：渲染已经持有该文档的镜像/表；只需要 main 补发的 `Snapshot`/`SimStatus`/`Stats`。

### 消息量预算

| 消息 | 典型大小 | 频率 |
|:--|:--|:--|
| `RegistryMeta` | 数十 KB–数百 KB（含符号与地块类型） | 启动一次；空工作区内容重载时重发 |
| `Workspace` | 数百 B | 标签页集合/标题/脏标记/激活变化 |
| `WorldFull` | 数百 KB–数十 MB（随世界规模线性增长） | 每个文档新建/打开/重同步 |
| `WorldDelta` | 数百 B–数 KB | 该文档每次提交 |
| `Table` | 数十–数百 KB | 该文档结构变化且成功提交 |
| `Snapshot` | 行数 × 4 B（5 万行 ≈ 200 KB） | 激活文档 10 Hz |
| `DocStatus` | 数十 B | 每个已加载文档 1 Hz |
| `Terrain` | 4 KB（32×32，LOD0，`TileCell` 数组） | 激活文档视口移动 / 铺地 |

打开多个文档时，快照仍只服务激活文档；后台文档的周期开销只有 `DocStatus` 与告警/日志增量。若将来需要压缩，可在 `Snapshot` 上加「只发变化行」的增量变体（首版不做）。

## 游戏规则与文件

首版只实现沙盒（与 `features.md` 一致），但世界、元件与界面从第一天起按三种模式共用：

- **新建文件**：`FileCmd::New { kind: Save, map, load_level, start_of_day }`。`map` 是 `Id<MapPreset>`，每个预设已经包含地形（`MapSpec`）和开局设施（`StartupScene`）；空地、种子、示例是不同预设，没有单独的 `start` 维度。`start_of_day` 是秒（0..86400），渲染把对话框里的起始时刻换算成它。种子与示例世界由内容包里的场景构造器用同一套元件定义与 `SceneOp` 搭出来（普通对象与 `Line`，不走特殊路径），所以它们也能被玩家拆改。
- **打开文件**：从文件索引里选一份存档文件，在标签页里打开；同一份文件可以同时被打开多次（得到不同的 `DocId` 与独立会话），保存时后写覆盖先写；文件系统没有锁，也不做跨实例互斥（首版单实例）。
- **地图文件**：首版只识别类型与列表展示，打开返回 `EditorUnavailable`；场景编辑器接入后由它打开（见「地图文件与场景编辑器」）。
- **目标清单**：注册表里一组声明式规则（如「给 1000 户居民供电」「建成一条 500 kV 线路」「连续 1 小时电压合格」），由统计值与模型事件求值，随 `Objectives` 下发；完成只记录，不强制。
- **教学**：教学脚本是渲染侧的一串卡片与高亮，判断条件用目标清单的同一套条件；main 不做教学状态机。
- **任务/生涯**（后续）：在 `GameWorld` 外增加预算、合同、工期等层，不改变世界与仿真；预留 `RunState.mode` 与 `GameSession` 的扩展段。

## 首版范围

与 `features.md` 的「首版包含」对齐，main 首版交付：

- 注册表与内容包：元件定义、地块类型、符号、度量、规则、数据表、预设、地图规格与场景预设；启动校验与内容哈希；内容形态待定（首版用 `ccineud-common` 的 `content` 模块构造器）。
- 沙盒模式：两张起始地形的确定性地形生成、地面覆盖编辑（铺地）、起始区域的既有设施/装饰/电网生成成普通对象、六种场景预设（两张地形 × 空地/种子/示例）；没有独立的开局选择维度。
- 全部元件彼此独立：没有站址/厂站/负荷区容器，元件库（母线、开关、变压器、发电机、无功设备、线路、负荷、接地网）、杆塔这类结构元件及其架空线挂点、引脚与线路、单线图分组框、显示分组、地图物；居民楼是普通元件。
- 元件的地图三维模型与地图端子锚点（注册表数据，所有固定端口都有锚点）、显式的两视图放置、地图上的端子显示与接线；抽头只在单线图创建与接线（地图上按元件中心汇聚）。
- 地形：无限地图的区块加载/卸载与地形生成，`PackedIntArray` + 调色板的区块缓存，稀疏 `ChunkEdit`，按标签的地块放置闸门。
- 装配与仿真：元件定义计划编译、线路组的多相 π 型装配与短线路纯电阻装配、元件级与线路组级增量装配、10 Hz 推进、流速与暂停、负荷注入、显示表与快照、告警规则、统计与历史。
- 编辑：通用命令批、注册表驱动的校验、撤销/重做、状态槽运行操作。
- 组合根与工作区：启动即进入空工作区（起始页）；新建/打开在标签页里建立 `GameSession`；可同时打开多个文件，全部已加载文档各自推进仿真，只有激活文档出快照；关闭标签页销毁会话，未保存的修改由渲染询问。
- 文件：`Storage` 里的文件索引与 `file.<id>` 条目；新建、打开、保存、另存、改名、删除、关闭、退出；每个有文件的文档自动保存；未命名文档不自动保存。没有固定槽位、没有 `save.auto`、没有「退出到主菜单」。
- 存档：`GameSession::to_bytes` / 打开时解码直接往返，core 世界用 `export_state` 整份保存（配置在 blob 内）、`World::restore` 整份还原，模型、运行状态、绑定表与 UI blob 一起编码；地形存 `MapSpec`、`seed` 与 `ChunkEdit`，区块缓存不存档。
- 消息协议：本文定义的全部消息、文档级增量与重同步、标签页列表、文件请求/回执、地形块按需生成与加载/卸载、注册表表现子集下发。
- 地图文件：只保留类型、索引与错误路径；场景编辑器与 `CCMV` 格式不在首版。

不做（与 `features.md` 的首版排除项一致）：地图文件的实际编辑、场景编辑器、真实操作系统文件选择器与导入/导出、跨文档剪贴板、任务与生涯、经济与合同、保护与故障、AVR/AGC、HVDC/FACTS、新能源与储能、商业/工业负荷、T 接与跨回路互感、时变负荷、多人。

## 模块划分

```
ccineud-main/
  src/
    lib.rs
    id.rs            句柄、竞技场（`Slab<Slot<T>>`）、`ObjId` 分配与反查、墓碑
    registry/
      mod.rs         注册表、元件定义/地块索引、内容哈希、查询
      element_def.rs  元件定义、参数/状态/维度 schema、预设
      tile.rs        地块类型、图层、放置闸门与谓词
      metric.rs      度量、单位、标签、数据表
      rule.rs        告警/统计/目标规则
      validate.rs    启动校验
    prim/
      mod.rs         原语分类、`BuildSpec`
      expr.rs        表达式 AST 与栈式程序
    plan/
      mod.rs         元件定义 × 维度 → `BuildPlan`、缓存
    model/
      mod.rs         WorldModel、版本、对象注册
      map.rs         区块缓存、加载/卸载队列、区块生成入口、地块查询、ChunkEdit 应用
      element.rs     元件实例（含居民楼与结构元件）、端口、抽头、架空线挂点、地图端口锚点、放置、分组
      line.rs        线路、路由节点（含挂点引用）、导体型号、线路组识别
      prop.rs        地图物
      connect.rs     引脚（含地图锚点）、网络推导
      bundle.rs      显示分组
      params.rs      参数值、状态值
    assemble/
      mod.rs         装配入口、增量维护
      line.rs        线路组的多相 π 型/纯电阻装配与矩阵重算
      net.rs         `NetKey` 与节点分配
      binding.rs     绑定表（网络/部件 ↔ core 句柄、所有权）、校验与重映射
    sim/
      mod.rs         Simulator、RunState 推进
      tick.rs        tick 顺序、文档轮转与推进刻数
      load.rs        注入刷新
      scene.rs       显示表与快照抽取
      metrics.rs     告警、统计、历史
    edit/
      mod.rs         命令、校验、提交
      undo.rs        撤销栈
    workspace/
      mod.rs         Workspace、Document、DocId、激活与文档状态
      loading.rs     LoadingJob 与新文件/打开文件的分阶段构造
    file/
      mod.rs         文件索引、FileEntry/FileId/FileKind、命名与最近文件
      io.rs          读写、另存、删除、自动保存、`settings`
    store/
      codec.rs       GameSession / WorldModel / Binding 的二进制编解码（跳过 `TerrainCache`）
      load.rs        打开文件：GameSession 解码、core 世界还原、注册表/绑定校验
    game/
      mod.rs         GameWorld 状态根
      view.rs        GameWorld 只读 getter 与 ObjId 反查（mod API 面）
    session.rs       GameSession、剪贴板、注册表克隆
    runtime.rs       Game（MainHandler）、AppMode、ContentSource、GameConfig、按 DocId 的消息分发、出站队列
    common.rs        `ccineud-common` 的再导出、注册表适配、`ObjId` ↔ 句柄转换
```

依赖方向：`id`、`registry`、`prim` 是底座；`plan` 依赖前两者；`model` 里的 `WorldModel` 依赖 `registry`，`model/map` 的 `TerrainCache` 只依赖 `mapgen` 与地图状态；`assemble` 依赖 `model`/`plan`/`core`（并产出绑定表）；`sim` 依赖 `assemble`/`registry`/`core`；`game` 组合 `model`（含区块缓存）/`assemble`/`sim` 并定义 `GameWorld`，其 `view` 子模块只读借用这些字段（不提供可变入口）；`session` 组合 `game`、`Registry` 克隆与剪贴板；`runtime` 持有 `ContentSource`/`GameConfig`；`workspace` 持有 `Document`（`LoadingJob` 或 `GameSession`）与 `DocId`，不解释世界；`loading` 只构造 `GameSession`；`edit` 依赖 `game`/`model`/`assemble`/`registry`；`file` 依赖 `session`/`game`/`core`/`common` 与 `lib` 的 `Storage`；`runtime` 依赖全部并实现 `MainHandler`。`main` 不依赖 `ccineud-render`，通过 `ccineud-common` 的线格式解耦；`ccineud-common` 的 `content` 模块只依赖同 crate 的 `proto`/`registry`，由产品侧的 `ContentSource` 在启动时调用 `content::build()` 取得注册表，`Game` 负责加载、校验与刷新；render 只用 `proto`/`registry`。

## 不变量与测试

架构层面必须守住的不变量（都可测试）：

- **领域边界**：main 不引用任何渲染/平台类型；不读写文件、线程、系统时钟；只经 `MainHandler::step` 被调用；所有出站数据经 `ccineud-common` 的 `proto` 类型；文件只经 `lib::Storage`。
- **组合根与工作区**：`Game` 是唯一 `MainHandler`，构造不接收现成的 registry/config；`AppMode::Workspace` 下工作区可以是 0..n 个文档，`active` 只能是其中已存在的文档或 `None`；每个文档恰好一个 `GameSession`（`Loaded` 时）；新建/打开/关闭只改一个文档与 `Workspace`，不影响其它文档；关掉最后一个文档回到起始页；`DocId`/`FileId` 在实例内单调且不复用；`ObjId` 高水位全进程单调、跨文档不回退。
- **文档状态**：每个文档的 `DocState` 只由自己的 `RunState` 派生；后台文档的状态变化不改变激活文档；`SessionState` 按 `DocId` 精确路由；`Loading` 文档没有 `GameSession`、不发世界消息。
- **仿真调度**：所有 `Loaded` 文档每个 tick 各推进自己的时钟，非激活文档不冻结；只有激活文档发 `Snapshot`；切回时立即补发；`DocStatus` 每秒覆盖全部已加载文档；文档遍历按 `DocId` 升序，`ObjId` 分配不交错。
- **文件**：`FileIndex` 每个 `FileId` 恰好一个条目、名字唯一、类型与 magic 一致；写入先数据后索引、删除先索引后数据；`file.<id>` 只由索引引用；打开失败只影响该文档；`dirty_epoch`/`saved_epoch` 的语义与「保存成功只清提交时的那个 epoch」一致；未命名文档不能直接保存/带保存关闭；自动保存只写已绑定文件且每 tick 最多一份。
- **消息积压**：每 tick 把 `MainCtx.messages` 全量拷进 `link.inbox`；`FileCmd`/`Cmd`/`Ops` 批不跨 tick 拆分，`TerrainRequest` 只保留最新一条；除 `TerrainRequest` 外不丢消息、不改相对顺序，`Ack`/`FileResult` 与被处理的批次同 tick。
- **加载**：每个 `Loading` 文档每 tick 只推进一份构造工作并发自己的 `Busy`；`progress` 单调不减、阶段只前进；失败只关该文档，`Game.registry` 与其它文档不变；`Game.ids` 只前进不回退。
- **只读视图**：`GameWorld` 的 getter 全部 `&self`、无分配、不排序、不 panic，失效句柄返回 `None`；不对外提供 `&mut GameWorld`；`line_groups()` 与装配、绑定校验是同一份识别结果；`obj(ObjId)` 与 `objects()` 互相一致；测试与 mod 只经这套 getter 读模型，`testkit` 的 `model()`/`core()` 只用于等价检查与 core 断言。公开的读 API 与公开的构造 API 一样受 `IT-BND-007` 静态门禁约束。
- **注册表-文档绑定**：一个 `GameSession` 内 `registry` 不变；所有已打开文档的 `content` 哈希与最近一次 `RegistryMeta` 一致；`RegistryMeta` 只在启动与空工作区内容重载时发，有文档打开时不发；`WorldFull/Table/Snapshot` 的 schema/content 与它配对。
- **配置分层**：`GameConfig` 不进文件、只影响下一次 `New`；每个文档的 `core::Config` 在 `GameWorld.sim.core` 内随 `StateBlob` 保存，产品路径不改，只有 testkit 的显式注入会改运行时可调项。
- **内容刷新**：工作区没有文档时才接受 `ReloadContent`，重新加载 + 校验并重发 `RegistryMeta`；有文档时返回 `DocumentsOpen`；刷新失败进入 `Fatal`。
- **内容边界**：引擎代码里没有元件/地块/建筑/符号的具体种类分支；元件的地图模型、单线图符号与两个视图的端子位置都由注册表数据给出。新增一种元件、结构元件、地块类型、地图物、符号或地图模型/端子锚点只改 `ccineud-common` 的 `content` 模块。验收测试：给内容包加一个「避雷器」元件定义、一个「杆塔」元件定义（含多个挂点）、一个新地块类型、一个新地图物、一个新符号，放置、接线、架线、仿真、告警、存档、渲染全部可用，main 与 render 的代码零改动。
- **注册表确定性**：同一份内容两次构造得到同一 `content` 哈希；元件定义与地块类型按稳定键排序，`Id<ElementDef>`/`Id<Tile>` 分配可复现；`schema`/`content` 不符的文件与注册表被拒绝。
- **原语边界**：装配只生成 core 内置变体；不生成 `Dynamic`；不生成 `R = 0`；任何内容都无法绕过注册表校验把任意表达式送进 core。
- **确定性**：同一文件 + 同一命令/操作序列 → 逐位相同的模型、网表、快照序列；文档遍历、装配顺序、计划展开顺序、槽位与 `ObjId` 分配、遍历顺序与刷新轮转全部可复现；打开多个文档时发号按 `DocId` 升序串行；哈希表不参与顺序决定。
- **句柄**：main 内部句柄不带代数、与 core 同形；删除后立即从模型里摘除，越界与空槽被拒绝。跨 crate 一律用 `ObjId`：一个编号全进程只属于一个逻辑对象；撤销恢复同一对象时编号重现，删除后到恢复前解析失败，恢复后仍是同一对象而不会命中新对象；打开文件后按固定顺序重新发号。
- **端口与网络**：固定端口顺序与元件定义的声明一致；每个固定端口恰好一条 `PortBind`，抽头只挂在 `ElementDef.taps` 声明的网络上；端口引脚与其绑定的网络同类，所以母线端口与同一导体的抽头必然合并；每个 `Internal` 网络槽恰有一个 `ElementDefNet` 节点，`WorldGround`/`Earth` 槽分别映射到唯一的接地网节点与地节点；元件之间不共享 core 节点，任何跨元件连接都是 `Line`；地节点唯一且是偏好参考点。
- **线路几何**：`line_geometry` 是 main 与 render 共用的纯函数；`length_km` 等于「两端引脚锚点 + 路由节点」折线的二维长度、非负；两端引脚必须属于不同元件。`route_port` 解析出的挂点位置随放置旋转变化，`Waypoint` 与挂点混排时折线顺序不变。识别骨架与长度折线是两套结构：同一线路换挂点或挪塔只改长度折线，不改变识别键。
- **地图生成与区块**：`mapgen` 是 main 与 render 共用的纯函数；同一 `(MapSpec, seed, chunk)` 得到逐位相同的 `ChunkTerrain`，同一 `(MapPreset, seed)` 得到同一组起始场景放置；区块只含地形，不含任何对象；区块卸载再加载、或缓存全清后重算，结果逐位相同；缓存状态不影响模型、装配、仿真与文件。
- **放置闸门**：`Tile.place` 按元件定义的标签求值，`deny` 优先于 `allow`；足迹的每个地块都要通过；放置与移动走同一套校验；`Line` 不做地块闸门，杆塔作为 `Element` 照常求值。
- **起始场景**：只在新建文件时运行，产物是普通 `Element`/`Prop`/`Line`，进模型、进文件、可删除、始终加载；`SceneOp` 的顺序固定，打开文件不重跑；起始区域外没有既有设施。
- **地图模型与端子**：每个元件有地图模型，每个固定端口都有地图锚点，由注册表锚点与元件放置解析，随 `MoveMap`/旋转更新；抽头没有地图锚点，线路在那一端取元件占地中心。地图接线与单线图接线是同一条 `DrawLine`，main 的校验不看视图。
- **分组与独立放置**：`group_id` 只是元件上的一个整数，分组框是纯派生几何，不进模型、不进文件、不影响装配与校验；同组元件不共享电气、放置或生命周期。
- **装配**：同一模型整体装配与增量维护结果逐项一致；计划编译与手写「黄金网表」逐项一致；结构元件不产生 core 节点或元件，挂点也不产生引脚或节点；带额外未知量的元件定义随 core 状态一起存档、不破坏绑定。
- **多相线路组**：识别是模型上的纯函数，方向规范化、相序（按 `Id<Line>` 升序）、组键都只由模型决定；`Mutual` 组只生成 3 只 core 元件，`Resistive` 组每个成员一只 `Resistor`；模式翻转与拆组/并组的两条路径都与整体重装一致。
- **杆塔与多相**：杆塔是普通 `Element`，`Line` 只通过 `route` 的 `Tower` 节点引用它并带挂点下标；同一杆塔可被多条线路引用；挂点本身不产生引脚、节点或电气对象；删除塔会从所有引用它的 `route` 里摘除。
- **开关**：状态变化只产生数值级失效，不推进 `topoEpoch`；任意分合组合都不触发结构检查错误；分合后请求隐式欧拉窗口。
- **时间**：仿真刻恒 0.1 s；推进刻数只由规范化后的 `dt` 序列与 `speed` 决定（负值/`NaN` 按 0，超过 `MAX_TICK_DT` 按 `MAX_TICK_DT`），不因耗时截断、不留欠账；`achieved_speed` 与实际一致；暂停不推进但编辑生效；高流速下快照仍 10 Hz；求解失败时时间停住、状态不被静默推进；后台文档按自己的时钟推进，不受激活状态影响。
- **负荷注入**：刷新判定与轮转顺序只依赖 core 状态、模型参数与 `sim_time`（无运行期游标、无需额外存档字段），因此存档往返后续跑与原地续跑逐位一致；刷新在每 tick 256 次预算内、轮转覆盖所有脏负荷；注入电流以 `Complex(Const(re), Const(im))` 写入；注入功率符号正确；低电压保护生效。
- **显示表**：行与快照一一对齐；行数、单位、度量编号稳定；结构变化且 `finish_edits` 成功后 `table_version` 前进；`finish_edits` 失败时保留旧表、模型增量照发、表中失效行取 0；`Snapshot` 不出现 NaN/Inf。
- **告警**：规则求值不按类型分支；id 由 `(code, 主体集合)` 决定、条件持续时不抖动；聚合规则生效；阈值与 `features.md` 一致。
- **编辑**：命令短路时已应用部分不回滚且模型增量如实反映；撤销/重做只覆盖建造类命令；状态操作不产生撤销项；同一元件的两个引脚之间、同一引脚两端的线路被拒绝；删除元件会连带删除接在其引脚上的线路，撤销后一起恢复。
- **文件**：`GameSession::to_bytes` → 打开解码往返后模型、core 世界（含配置）、绑定表、运行状态与 UI blob 逐位一致；区块缓存不参与比较、打开后从空缓存重建，且重新生成的地形与保存前逐位相同；`ObjId` 不参与比较，打开后按固定顺序重新发号且撤销栈清空；两次「无编辑、无推进」的保存得到相同字节；损坏的 digest/版本/内容哈希被拒；`core 处编辑中` 时 `to_bytes` 以 `EditsPending` 失败；`World::restore` 失败或绑定表任一句柄不合法时打开整体失败、工作区不变。线路组不进文件：打开后按模型重新识别，必须与 `Binding` 里的组键、成员数、模式与 `PartKey` 逐项一致，不一致即整档失败。
- **绑定表**：每个节点的归属唯一；每个单位只列自己拥有的节点与元件（允许空单位）；元件拥有自己的全部 `ElementDefNet` 节点与计划部件，线路组不拥有节点；`WorldGround`/`Earth` 槽对到 `Binding.ground`/`Binding.earth`；线路组单位的部件数等于其模式决定的数目，键等于组内最小 `Id<Line>`；`compact` 与增量重建之后句柄全部有效；绑定表与内存里的 `Assembly` 逐项相同。
- **消息**：编解码往返逐字节一致；非法帧不 panic；序号跳变触发重同步；增量版本不连续被拒绝；模型增量先于 `Table` 到达时旧表继续可用；重同步后状态一致；消息里的 `DocId` 必须解析到存在的文档，对象里的 `Id<ElementDef>`、表中的 `Id<Metric>` 必须解析得到，失败时整条消息被拒绝而不是猜测。
- **资源**：单文档单 tick 仿真耗时以 6 ms 为目标（只观测，不参与语义）；多文档总开销随打开数线性增长；推进刻数只由 `dt` 序列与 `speed` 决定、不因耗时截断；注入刷新每 tick 至多 256 次，且按 `(sim_time, Id<Element>, prim, sub)` 升序确定性轮转（不保存游标）；竞技场无泄漏；`ObjId` 单调递增且一个编号只对应一个逻辑对象；撤销栈有上限。引擎不设容量常量，但计划编译、符号三角化、图层求值都必须是线性或近线性的。

测试手段：注册表用「构造 → 校验 → 哈希稳定」的纯单测；装配用「元件定义 + 手写黄金网表」对照与「整体 vs 增量」对照；内容边界用一条端到端用例；地形用「生成 → 打包 → 解包 → `compact` → 卸载重载」的逐位对照与放置闸门用例；仿真语义用「固定小世界 + 固定操作序列」的逐位重放；文件用往返与损坏注入；多文档用「同时打开 N 个文件、切换激活、各自推进」的脚本；消息用编解码 fuzz 与「两端对接」的空实现；与 `features.md` 的验收场景对照做一条端到端脚本（新建文件 → 放元件 → 接线 → 架线 → 送电 → 保存 → 关闭 → 重新打开）。

上述手段的 test harness 架构、测试夹具、不变量 oracle、全部游戏操作对应的用例编号与执行策略见 [integration-test.md](integration-test.md)；本文只规定必须守住的不变量，不重复展开用例。

## 与其它 crate 的接口要求

| 对象 | 要求 | 现状 |
|:--|:--|:--|
| `ccineud-core` | 提供内置电气原语与自动失效分级；显式请求「隐式欧拉窗口」（`set_scheme_window`） | 原语 ✅；窗口 ✅ |
| `ccineud-core` | `export_state` 已能整份导出配置、网表、事件与状态；需要 `World::restore(blob)` 在空 World 上整体还原（配置与网表都在 blob 内）与 `World::set_config` 受控改写运行时可调项 | `export_state` ✅；`restore(blob)` ✅；`set_config` ✅ |
| `ccineud-core` | 读显示值只用 `Snapshot` / `Layout` / `StateInfo`；不需要知道游戏对象、元件定义与状态；`Dynamic` 不可存档，main 不使用 | ✅ |
| `ccineud-core` | 不设容量上限；规模由上层内容与参数决定，非法声明以诊断返回 | ✅ |
| `ccineud-util` | `Id<T>` 类型化索引句柄（竞技场槽位与注册表/元件定义内的稠密下标共用同一个类型，`T` 只是标记）与带空闲链的 `Slab<T>`（含 `Entry` 与按指定空闲槽位写回的 `insert_at`）；只依赖 `std`，平台无关；句柄不带代数，生命周期由持有者维护 | ✅ 已有 |
| `ccineud-common` | 消息类型、编解码与线格式对象、稳定错误码 `ErrorCode`（含文本键与码段划分）；注册表数据结构（元件定义、地块类型、标签、度量、单线图符号、地图模型与地图端口锚点、规则与规则程序、表达式与 `Instr` 指令集、原语、地图规格与场景预设、起始场景与 `SceneOp`、结构元件的挂点定义）；纯函数 `mapgen`（图层求值、`generate_chunk`、`build_startup_scene`、放置谓词求值）与 `line_geometry`（挂点解析、识别骨架、长度折线与折线长度）；`content` 模块的 `build() -> Registry`：首版内容包（元件定义、地块类型、符号、度量、规则、预设、地图规格、场景预设与场景构造器）。只依赖 `std` 与 `ccineud-util`（注册表下标统一用 `Id<T>`），编解码确定性与可 fuzz；`content` 由 Cargo feature 门控、只由 main 启用 | 新建 |
| `ccineud-lib` | 只使用 main 部分：`MainLoop` / `MainConfig` / `MainCtx` / `Storage` / `Outbox`；不碰 window/gfx/text/audio。文件索引、`file.<id>` 与 `settings` 都只是 `Storage` 的键；`list` 用于启动时的索引自检，不要求目录、路径或文件对话框 | ✅ 已有 |
| `ccineud-render` | 只经 `ccineud-common` 的 `proto`/`registry` 类型；消费 `RegistryMeta` 的符号、地图模型、地块类型、地图规格、场景预设与挂点描述，以及对象载荷里的引脚地图锚点；按 `DocId` 维护每个标签页的镜像、表与快照，进程内只有一个注册表；工作区为空时显示起始页；把 `RegistryMeta` 当作可整体替换的注册表（启动一次，空工作区内容重载时重发）；用同一份 `mapgen`/`line_geometry`（含 `route_point`）做预览；不假设 main 的 tick 与帧对齐 | — |

## 扩展点

- **内容扩展（无需改引擎）**：加元件/线路/地图物/地块类型/标签/符号/地图模型/地图端子锚点/度量/告警规则/统计/地图规格/场景预设/起始场景。验收标准见「不变量与测试」。
- **新原语或新行为**：需要新的电气变体时改 `ccineud-core`（并升存档版本）；需要新的状态驱动器时改 main 的闭集 `Behavior`（首版只有注入）。这是有意的边界，不做脚本化。
- **抽头的地图锚点**：抽头目前只在单线图上创建与接线，接在抽头上的线路在地图上以元件中心为端点；要让它在地图上也有位置，需要给内部网络声明一组可放置的锚点（内容结构）并扩展 `AddTap` 与线路几何，首版不做。
- **图元集合扩展**：渐变、贴图、3D 网格、粒子属于 render 扩展；内容只能用封闭的矢量与挤出图元组合。
- **内容形态**：首版是 Rust 构造器；将来可以换成内嵌数据文件或外部内容包（仍走同一份 schema 与哈希），该决定待定。
- **mod API**：首版先落地只读世界视图（`GameWorld` 的 getter 族）与命令流，二者合起来就是完整的 mod 接口：读走 getter，写走 `Cmd`/`Ops`（`CmdOp`/`RuntimeOp`），不开放可变借用；动态库或 wasm 插件那类外部打包方式在这层之上再加序列化边界，不改 getter 的语义。
- **更多元件**：新元件 = 新元件定义的原语组合；只有无法用内置原语表达时（真非线性、新界面元件）才需要 core 变体。
- **保护与故障**：在内容层加继电器元件定义与规则；故障用 `Source`/`Resistor` 的切换实现，事件表可用于定时投切。
- **同塔双回、T 接**：杆塔已是可共享元件且每座塔可声明多个挂点，多回共塔只需内容提供多回塔型（挂点按 `circuit` 分组），把各回线路的 `route` 指向同一批塔的不同挂点并加显示分组；两回两端接在同一对元件上时按「多相线路组」整体成组（双回塔上的六相），接在不同元件上时各自成组、组间互感不建模。T 接需要在线路上增加分支点（线路仍是两端元件），每组自己仍是两端网络。
- **场景编辑器与地图文件**：接入 `EditorKind::Scene` 与 `CCMV` 格式，把地图文件映射成 `MapSpec`/`ChunkEdit`/`StartupScene`，并允许「从地图文件新建存档」；工作区、标签页、文件索引与存档文件格式不变。
- **跨文档剪贴板**：把 `Clipboard` 提升为工作区级、用与文档无关的对象快照表示；粘贴时在目标文档重新发号。当前剪贴板随文档销毁，跨标签复制需要新增消息与校验。
- **真实文件与导入/导出**：在 `ccineud-lib` 增加平台文件选择器/目录 API，或渲染侧用 web 的 File System Access/上传下载；`FileId` 索引可以保留，作为「最近文件」缓存，真实路径不进入 `GameSession`。
- **标签页顺序与布局持久化**：标签顺序目前是渲染本地状态；需要恢复上次打开的标签时，把 `Vec<FileId>` 与每标签的 UI blob 放进 `settings`。
- **后台文档的预算调度**：首版所有已加载文档每 tick 都完整推进；打开很多文档时可改为按文档预算轮转或降速，但这会改变轨迹对调度顺序的依赖，必须同时重新定义确定性测试。
- **存档压缩与分片**：`GameSession::to_bytes` 的输出里 `core_state` 是体积主体，可在不改变语义的前提下压缩或分片。
- **回放与录像**：命令与操作流本身就是确定性输入；`schema`/`content` 哈希保证重放时元件定义解析一致。
- **多人/云端**：main 是唯一权威，命令流是天然的同步单位。
