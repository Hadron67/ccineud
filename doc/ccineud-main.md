# ccineud-main 架构文档

本文是游戏逻辑 crate `ccineud-main` 的架构文档，同时也包含 `ccineud-common`（消息与注册表数据结构、内容包）需要定义的结构。渲染与交互见 `doc/ccineud-render.md`；计算核心见 `doc/ccineud-core.md`；底层库（主循环、消息、存档）见 `doc/ccineud-lib.md`；集成测试方案与 test harness 见 `doc/integration-test.md`；crate 级分工与依赖方向见 `doc/implementations.md`，冲突时以后者为准。

本文是初稿：接口形状、职责边界与消息结构按此确定，实现时补出的细节记到进度文档。文中的具体数值（杆塔档距、互感阈值、限额的细分）是首版标定值，调整它们不改变本文的结构。

类型与接口声明用 Rust 式语法书写：代码块里的 `struct` / `enum` / `trait` 只示意字段、变体与方法，可见性修饰一律省略，`&mut self` 就是接收者。`u32`、`f64`、`String`、`Vec`、`Option<T>`、`u64` 只是占位：整数、浮点、字符串、动态列表、可空值与 64 位标识，实现按自己的类型替换。`Id<T>` 是定义在 `ccineud-util` 的带类型标记的索引句柄（`u32` 下标）：main 用它同时表示竞技场槽位（`Id<Element>` 等）与注册表/原型内的稠密下标（`Id<Proto>`、`Id<Tile>`、`Id<Metric>`、`Id<ParamDef>` 等），`T` 只是类型标记，不拥有也不借用对象。`Id<Proto>` 这类注册表下标由内容按稳定键排序后分配。`ObjId` 是跨 crate 的对象编号（`u64` 自增，只在运行时有效、不进存档），不是索引句柄。分工见「句柄与竞技场」与「对象编号（ObjId）」。本文里 core 的 `World` 一律写 `core::World`，游戏世界状态根写 `GameWorld`，其世界模型写 `WorldModel`。按仓库约定，本文的实现不使用 `Rc`、`Arc`、`Cell`、`RefCell` 与 `unsafe`；共享只经消息，所有权单向。

本文的核心约定是**内容与引擎分离**：main 的引擎只认识对象角色、原语、计划与规则求值器，不知道有哪些元件、哪种地块、哪个建筑；全部内容定义在注册表里：注册表的数据结构定义在 `ccineud-common`，同 crate 的 `content` 模块负责构造它，main 负责校验与解释。新增一种元件、结构元件、地图物、地块类型、符号、地图模型或地图端子锚点属于**内容改动**，不修改 main 与 render 的代码；只有新增原语或新增状态行为才需要改引擎（见「注册表与原型」与「扩展点」）。

## 定位与约束

`ccineud-main` 是游戏规则的唯一权威：它持有世界（地图、元件、线路、引脚、地图物、显示分组）、时钟、开关与分接头状态、统计、告警、撤销栈与存档内容，把玩家的编辑翻译成 `ccineud-core` 的网表编辑与推进，把结果整理成给渲染的显示数据。

- **平台无关。** 不引用窗口、绘制、输入、音频与 DOM，也不直接读写文件、线程与系统时钟；web 上整棵 Rust 依赖编译进 Worker 的 wasm 实例（`ccineud-lib` 的 main 部分 + `ccineud-core` + `ccineud-main` + `ccineud-common` 及其 `content` feature）。所有平台能力经 `ccineud-lib` 的 `MainLoop` / `MainCtx` / `Storage` 与 `ccineud-common` 的消息取得。
- **只实现 `MainHandler::step`。** 没有其它生命周期回调；`step` 在 Worker 线程上被 `MainLoop` 调用（原生是 `MainLoop::spawn` 起的后台线程），一 tick 处理一批消息、若干仿真刻与一批出站消息。
- **不吃电气规则。** 电压、潮流、连通性、参考点、孤岛、求解与诊断全部由 `ccineud-core` 给出；main 不判断「这样接行不行」，也不在操作前做电气检查。main 只做「装配」：把游戏对象翻译成 core 的节点、元件与端子，并在编辑时维护这层映射。
- **内容与引擎分离。** 引擎里没有 `ElementKind`、`TileKind`、`Building` 这类内容枚举。元件、线路、地图物、地块类型、符号、参数 schema、度量与告警规则都是注册表里的数据；装配是「原型 → 原语子图」的通用解释，编辑与显示按 `Id<Proto> + 参数 + 状态` 处理。引擎保留的闭集只有四样：对象角色、电气/结构/空间/数值原语、状态行为、规则求值器。
- **原语边界是硬的。** 内容只能用 `ccineud-core` 的内置电气原语（`Resistor`、`Capacitor`、`ResistorNetwork`、`CapacitorNetwork`、`MutualNetwork`、`Source`、`Generator`、`Vsc`、`Lcc`）组合，不能引入新变体；core 的 `Dynamic` 变体不可存档，main 不使用。需要新物理行为时改 core 并升存档版本，这是有意的边界（见「扩展点」）。
- **确定性。** 同一份存档 + 同一串输入（命令、运行操作、流速）给出逐位相同的轨迹。为此装配顺序、计划展开顺序、槽位与 `ObjId` 的分配、遍历顺序与刷新顺序都只由模型与注册表的稳定键序决定，不依赖哈希表遍历、地址、墙钟或随机数；地图生成用种子上的纯哈希函数与固定图层顺序，不用系统随机。
- **不设容量上限。** 引擎与 core 都不设 `MAX_*` 一类的容量常量：端子数、相数、导体数、互感端口数、计划行数都按参数实际展开。校验只查**结构合法性**（端口与网络绑定、表达式类型与引用、参数范围），不查数量上限；规模风险由内容作者与玩家参数共同决定，非法参数以诊断返回而不是 panic 或截断。
- **暂停不冻结编辑。** 暂停只停止推进仿真，编辑、开关操作、参数查看照常生效；恢复后从当前状态继续。
- **不 panic。** 非法输入、失效的对象编号、无法求解的网表都以诊断或错误消息返回；OOM 与 lib 的致命错误除外。

### 规模与预算

| 指标 | 目标 | 说明 |
|:--|:--|:--|
| 仿真刻 | 10 Hz（0.1 s） | 与 `features.md` 的 tps 一致；core 内部可退到更小步长 |
| 主循环 tick | 60 Hz（`MainConfig.tick_hz`） | 回调节奏，不等于仿真步长 |
| 单 tick 预算 | ≤ 8 ms | 用户操作到可见反馈的延迟上限（含消息编解码）；其中仿真刻子预算 ≤ 6 ms |
| 地形预算 | 2 块 / tick 且不超过剩余预算 | 32 × 32 地块；生成、覆盖与打包在同一 tick 内完成 |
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
| 原型 | 母线、断路器、变压器、居民楼、地图物 | main 装配/编辑；render 面板/表单 |
| 地块类型与场景预设 | 草地、水泥地、街道、河流、江湾·空地、海湾·示例电网 | main 生成；render 绘制 |
| 符号与地图模型 | 断路器符号、变压器符号、冷却塔三维模型 | render 三角化 |
| 度量与规则 | 电压偏差、负载率、未取电、无接地 | main 求值；render 格式化 |
| 数据表 | 线路型号、电压配色、限额、文本 | 两侧只读（负荷曲线留待后续，首版不接入求值） |
| 预设与场景 | 220 kV 户外断路器、Dyn11 配变、江湾·种子电网 | main 构造 |

### 分层

```mermaid
flowchart TB
    runtime["runtime<br/>Game、模式状态机、消息分发"] --> edit["edit<br/>命令批、校验、撤销"]
    runtime --> sim["sim<br/>时钟、推进、注入刷新、显示表、统计"]
    runtime --> session["session<br/>GameSession、GameMode、ContentSource、GameConfig"]
    runtime --> store["store<br/>存档、设置、GameSession 字节流"]
    session --> game["game<br/>GameWorld 状态根与只读视图"]
    edit --> model["model<br/>WorldModel：地图、元件、线路、引脚、地图物、显示分组"]
    edit --> assemble["assemble<br/>装配、增量维护、绑定表"]
    edit --> game
    sim --> assemble
    sim --> model
    game --> model
    game --> sim
    model --> registry["registry<br/>注册表、地块类型、度量、规则"]
    assemble --> plan["plan<br/>原型 × 维度 → 构建计划"]
    plan --> prim["prim<br/>原语、表达式、栈式程序"]
    plan --> registry
    assemble --> core["ccineud-core::World"]
    prim --> core
    runtime --> common["ccineud-common<br/>proto 消息 · registry 注册表结构 · content 内容包"]
    session --> registry
    store --> session
    store --> game
    store --> lib["ccineud-lib<br/>MainLoop / MainCtx / Storage"]
```

依赖单向向下：`registry` 与 `prim` 是纯数据与纯函数；`plan` 依赖 `registry`/`prim`；`model` 里的 `WorldModel` 依赖 `registry`（只读），`model/map` 的 `TerrainCache` 只依赖 `registry` 的 `mapgen` 与模型的地图状态；`assemble` 依赖 `model`、`plan`、`core`；`sim` 依赖 `assemble`、`core`、`registry`；`game` 组合 `model`（含区块缓存）/`assemble`/`sim` 并定义状态根 `GameWorld`；`game/view` 只读借用 `model`/`assemble`/`sim` 的字段、不提供可变入口，也不被 `edit`/`store`/`runtime` 依赖；`session` 在 `game` 之上加 `Registry`、`GameConfig`、`GameMode` 与 `ContentSource`；`edit` 依赖 `game`、`model`、`assemble`、`registry`；`store` 依赖 `session`/`game`、`model`/`assemble`/`sim`（codec 读取字段）、`core`（`export_state` / `restore`）、`common` 的线格式与 `lib` 的 `Storage`；`runtime` 组装全部并实现 `MainHandler`。`common::proto` 不依赖 `model`（消息是扁平数据），由 `runtime` 做双向转换；`content` 只依赖同 crate 的 `proto`/`registry`，由产品侧的 `ContentSource` 在启动时调用 `content::build()`，`Game` 负责加载、校验与刷新；render 依赖 `ccineud-common` 但只用 `proto`/`registry`，不启用 `content` feature，仍从消息里拿注册表。`registry` 里另有两个纯函数子模块：`mapgen`（图层求值、地块规则、区块生成、起始场景与放置谓词求值）与 `line_geometry`（挂点解析、识别骨架、长度折线与折线长度），main 与 render 都调用同一份实现，保证预览与权威校验不分叉。

### 模块清单

| 模块 | 内容 |
|:--|:--|
| `id` | 句柄、竞技场（`Slab<Slot<T>>`）、`ObjId` 分配与反查、墓碑 |
| `registry` | 注册表、原型索引、地块类型/度量/标签/数据表、规则、内容哈希、启动校验 |
| `prim` | 原语定义、表达式 AST 与栈式程序、维度展开辅助 |
| `plan` | 原型 × 维度 → `BuildPlan`、计划缓存、部件编号 |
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
| `session` | `GameSession`、`GameMode`、`GameConfig`、`ContentSource` 与会话生命周期 |
| `store` | 存档入口、槽位、设置、`GameSession` 编解码与读档流程 |
| `runtime` | `Game`（`MainHandler`）、模式状态机、消息路由、出站队列 |
| `common` | `ccineud-common` 的再导出、注册表适配、`mapgen`/`line_geometry` 的再导出、`ErrorCode` ↔ 本地化文本键的查询与 `ObjId` ↔ 句柄转换（消息、错误码与注册表类型定义在 `ccineud-common`） |

## 术语映射

| 概念 | 代码 |
|:--|:--|
| 游戏实例（组合根） | `Game`：实现 `MainHandler`；持有内容来源、`GameConfig`、编号高水位、协议状态与当前 `GameMode`；不直接持有世界 |
| 游戏模式 | `GameMode`：`Boot { registry }` / `Menu { registry }` / `Loading { job, registry }` / `Playing { session, slot }` / `Fatal` |
| 游戏会话 | `GameSession`：一次「新建/读档 → 退出到主菜单」的生命周期；持有世界与注册表 |
| 状态根 | `GameWorld`：`WorldModel` + `TerrainCache`（区块缓存，运行期）+ `Simulator`（含 `SceneCache`）+ `RunState`（含撤销栈、告警、历史、统计）+ 渲染 UI blob；存档只编码 `WorldModel`、`Simulator` 的持久段、`RunState` 的持久段与 UI blob |
| 剪贴板 | `Clipboard`：`CopySelection` 写、`Paste` 读的临时对象集合（两个视图的位置与相对偏移）；由 `GameSession` 持有，运行期状态，不进存档 |
| 只读世界视图 | `GameWorld` 的 getter 族（`game/view`）：世界元素、线路组、绑定表与运行状态的只读入口，测试与 mod API 共用 |
| 世界模型（内容） | `WorldModel`：地图、元件、线路、地图物、引脚、显示分组与模型版本 |
| 运行状态（时钟与运行） | `RunState`：仿真时间、流速、暂停、撤销栈、告警表、历史环与统计缓存；由 `GameWorld` 持有，只有 `mode`/`start_of_day`/`sim_time`/`speed`/`paused`/`load_level`/`objectives` 进存档 |
| 会话仿真配置 | `core::Config`：由 `GameWorld.sim.core` 持有并随 core 存档 blob 保存；产品路径不改，testkit 只注入运行时可调项 |
| 游戏配置 | `GameConfig`：新会话的配置模板与上次流速/场景预设等；`last_speed`/`last_map` 从 `settings` 刷新，不进存档；由 `Game` 持有 |
| 仿真器 | `Simulator`：持有一份 `core::World`、装配映射、绑定表与 `SceneCache`；由 `GameWorld` 持有 |
| 注册表 | `Registry`：原型、地块类型、度量、单位、标签、数据表、规则；不可变，带内容哈希；`Boot`/`Menu`/`Loading` 时由 `Game` 持有，`Playing` 时移入 `GameSession` |
| 原型 | `Proto`：一种元件/线路/地图物的数据定义；`Id<Proto>` 是它的稠密下标 |
| 预设 | `Preset`：原型的参数默认值集合（如「220 kV 户外断路器」「Dyn11」） |
| 维度 | `Dims`：原型声明的结构维度（导体数、相数……）的取值 |
| 参数 | `ParamSet`：按原型 schema 的定长值表（建造参数） |
| 状态 | `StateSet`：按原型状态槽的定长值表（开关、分接头、机组、投切） |
| 原语 | 电气原语（core 的 `ElementData` 变体）、结构原语、空间原语、数值原语 |
| 构建计划 | `BuildPlan`：原型 × 维度展开出的扁平原语序列与表达式程序 |
| 装配 | `assemble(&WorldModel, &Registry) -> (Netlist, Assembly)`（纯函数整体装配）与增量维护的 `Assembly` |
| 元件实例 | `Element`：原型 + 维度 + 参数 + 状态 + 端口 + 挂点 + 两个视图的放置 + 分组；所有元件同构，没有站址归属 |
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
| 子树/抽头 | 原型内部网络上的动态连接点（母线、接地网、电缆接头） |
| 电气网络（节点） | `Net`：同一元件内「内部网络 + 绑定端口 + 抽头」的等价类；一个内部网络对应一个 core 节点，元件之间只经 `Line` 的支路相连 |
| 地 | 全局「地节点」（core 参考节点）与全局「接地网节点」 |
| 分组 | `GroupId`：元件的单线图分组标记，同 id 的元件用一个派生方框框在一起；不是对象、不进装配 |
| 显示分组 | `Bundle`：三相回路、单线/展开、成组/拆组的显示单位 |
| 地块类型 | `Tile`：地块的表面类型、属性标签与放置闸门（按 `Element`/`Prop` 的标签决定能放什么） |
| 地块格子 | `TileCell`：`Id<Tile>` + 高程 + 外观变体；区块的解码形态 |
| 区块 | `LoadedChunk`：32 × 32 地块的 `ChunkTerrain` + 缓存元数据；只含地形，不含对象；缓存不进存档 |
| 区块缓存 | `TerrainCache`：已加载区块、加载队列与淘汰状态；派生自 `(seed, MapSpec, ChunkEdit)`，不进存档 |
| 地图规格 | `MapSpec`：地形生成器、图层、高程层与地块规则；不可变，可被多个场景预设共享 |
| 场景预设 | `MapPreset`：完整开局场景 = `MapSpec` + 起始场景；主菜单选择它，没有单独的「开局」维度 |
| 标签 | `Tag`：字符串键；注册表分配 `Id<TagDef>`，运行时用 `TagSet` 位集；`Proto.tags` 是放置闸门的输入 |
| 显示表 | `SceneTable`：给渲染的量表（行 = 对象 × 度量） |
| 度量 | `Metric`：一条可取值的量定义（单位、小数位、取值来源） |
| 快照值 | `SceneValues`：与显示表逐行对齐的一组 `f32` |
| 绑定表 | `Binding`：网络/部件 ↔ core 句柄的读数索引与所有权表，随 `GameWorld` 一起编码 |
| 对象编号 | `ObjId`：跨 crate 的对象身份，运行时自增、永不复用、不进存档；main 内部仍用槽位句柄 |
| 命令 | `CmdOp`：建造/接线/参数/改名等进入撤销栈的编辑；随 `Cmd` 消息成批下发 |
| 运行操作 | `RuntimeOp`：状态槽、流速等不进撤销栈的操作 |
| 诊断 | `Diag`（core 的 `Diagnostic` 映射）与 `Alarm`（main 按规则判定） |
| 会话状态（线协议） | `SessionState`：引导、菜单、运行、错误；由 `GameMode` 与 `RunState` 派生 |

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
struct Dims(Vec<u32>)                       // 按原型的 dims 顺序；导体数、相数等
// 全部索引句柄都是 `ccineud-util` 的 `Id<T>`，T 只是类型标记：`Id<Proto>`、`Id<MapSpec>`、
// `Id<MapPreset>`（场景预设）、`Id<Tile>`、`Id<TagDef>`、`Id<Metric>`、`Id<Element>`……
```

地块边长 16 m 是首版常量，写在内容里以便调整；地图与单线图的单位换算只发生在装配与视图边界，模型内部不混用两种坐标。

### 句柄与竞技场

main 的句柄与 `ccineud-core` 同形：一个 `u32` 槽位下标，不带代数（generation）；两侧的句柄与槽位容器都来自 `ccineud-util`。`Id<T>` 同时服务两类下标：竞技场槽位（`Id<Element>` 等，由 `Slab` 分配并复用）与注册表/原型内的稠密下标（`Id<Proto>`、`Id<Tile>`、`Id<ParamDef>` 等，只由内容按稳定键排序分配、之后不可变）；两者都是 `u32` 下标，靠 `T` 区分。无代数的代价是槽位复用后旧句柄会静默指向新对象，所以句柄只在 main 内部短距离使用，生命周期由 main 自己维护；跨 crate 的对象身份另用 `ObjId`（见下节）。

```rust
struct Id<T> { index: u32 }                  // 已定义在 `ccineud-util`；这里只示意形状，T 只是类型标记
struct Slot<T> { obj: ObjId, value: T }      // `Slab` 槽位里的载荷：对象 + 它的编号
// 每个对象类一个竞技场：`elements: Slab<Slot<Element>>` 等（`Slab` 来自 `ccineud-util`）
```

- 分配优先复用空闲槽位（空闲链，后进先出），新对象带着 `WorldModel` 分配的 `ObjId` 一起作为 `Slot<T>` 写进 `Slab`；删除把整个槽位交还空闲链。`Slab` 自己不发号。
- 句柄不带代数：槽位空时解引用被拒绝（越界或空槽都算「不存在」），槽位一旦被复用就无从分辨旧句柄。main 自己的规则是**删除对象时同步清掉模型里对它的全部句柄与引用**，撤销持有对象快照、异步存档持有 `GameSession::to_bytes` 编出的字节，不靠句柄判活（见「撤销与重做」）。
- 各对象的句柄直接写 `Id<Element>`、`Id<Line>`、`Id<Prop>`、`Id<Pin>`、`Id<Bundle>`，不另起别名。竞技场按类型分开（元件、线路、地图物、引脚、显示分组），每个是独立的 `Slab`，句柄类型互不通用。
- 遍历一律按 `index` 升序（`Slab` 的迭代器天然如此）；需要「按内容排序」时用显式排序键（如 `(proto, element)`），不用哈希。
- 不提供跨竞技场的对象图；引用一律是句柄，解引用时只判越界/空槽并转成诊断或忽略。

### 对象编号（ObjId）

渲染不能持有 main 的槽位句柄：槽位会被复用，渲染发出的旧下标在 main 侧无法分辨。因此 main 给每个对象另发一个自增编号，作用与 Minecraft 实体的 networkId 相同；它只是两侧同步用的编号，不写进存档：

```rust
struct ObjId(u64)                            // main 实例内自增、永不复用；不进存档
enum ObjSlot { Element(Id<Element>), Line(Id<Line>), Prop(Id<Prop>),
               Pin(Id<Pin>), Bundle(Id<Bundle>) }
```

- **分配**：对象创建时从会话的 `WorldModel.next_obj` 取号并 +1；`Game.ids` 是跨会话的高水位，进程刚起时为 0，新建世界与读档都以它为 `id_base`，会话销毁也不回退。删除不退号，撤销不换号；读档按固定顺序给读入的对象重新发号，结束后 `next_obj = id_base + 读入对象数`，并把 `Game.ids` 推到该值。一个编号在本实例内只属于一个逻辑对象：撤销恢复同一对象是唯一的重现，其余情况下编号永不落到另一个对象上，跨过读档/跨会话的旧命令也只会解析失败。分配顺序只由模型决定（新建按创建顺序、读档按竞技场类型顺序 + 槽位升序）。
- **存址**：每个占用槽位记住自己对象的 `ObjId`（槽位载荷 `Slot.obj`），`WorldModel.objects` 是 `ObjId → ObjSlot` 的反查索引。两者都只服务消息边界、都是运行期状态：不存进存档，读档时随发号一起重建。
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
    objects: BTreeMap<ObjId, ObjSlot>,   // 派生反查索引，读档时重建
    version: u64,                        // 对象模型版本：任何一批对象/装配相关改动或状态槽写入提交后 +1（不论 core 的 `finish_edits` 是否接受）；纯地块覆盖只递增 TileMap.edit_epoch
}
```

`WorldModel.version` 是**对象模型版本**而不是 core 提交版本：只要有对象/装配相关改动就递增，消息里带它用于重同步与「显示表是否过期」的判定（见「消息协议」）。纯 `SetMapEdit` 批只递增 `TileMap.edit_epoch`，不推进 `WorldModel.version` 与 `Binding.world_version`，也不发 `WorldDelta`；地形同步走 `Terrain` 消息。`finish_edits` 被拒时版本仍前进、增量照发，但 `Table` 延迟到下一次成功提交；失败语义见「提交与重建」。`GameWorld` 是包住 `WorldModel`、`TerrainCache`、`Simulator`、`RunState` 与 UI blob 的状态根，见「存档与设置」。

### 地块与地图

地图是无限的，按地块（tile）组织；每个地块的类型是注册表里的 `Tile`（草地、水泥地、街道、河流……），地块格子只记录「类型 + 高程 + 变体」。生成、缓存与加载以「块」（chunk）为单位，一块 32 × 32 地块：

```rust
struct ChunkKey { cx: i32, cy: i32 }
const CHUNK: i32 = 32;                                  // 32 × 32 地块
const TILES_PER_CHUNK: u32 = 1024;

struct TileCell { tile: Id<Tile>, elevation: u8, variant: u8 }    // 解码形态，4 B
// Tile 与 TilePlace 是注册表条目（地块类型与放置闸门），见「地块与场景预设」

struct TileMap {                 // 存档内容；种子在 WorldModel.seed
    map: MapSpec,                // 创建时从 MapPreset 解析并拷贝；读档随存档恢复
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
- **地块类型在注册表里。** `Id<Tile>` 是 `Registry.tiles` 的稠密下标；每种地块有外观、属性标签与放置策略。`Tile.tags` 是地块自身的属性（水面、道路、可建设、保护区……），供地图生成规则与放置谓词引用；`Tile.place` 是**放置闸门**，按 `Element`/`Prop` 原型的标签决定这一块能放什么、不能放什么。
- **标签是字符串键。** 内容用字符串声明标签（如 `"building"`、`"tower"`、`"water"`），注册表按稳定键排序分配 `Id<TagDef>`，运行时用 `TagSet` 位集；`TagDef` 带字符串键与本地化键。`Element` 与 `Prop` 的标签来自原型（`Proto.tags`），实例不单独带标签。
- **放置 = 地块闸门 + 原型谓词。** 放置或移动时，对占地的**每个地块**先求值 `Tile.place`：`deny` 命中即拒绝；`allow = Some(非空)` 时原型标签必须至少命中一个；`None` 不限；`Some(空)` 一律拒绝。通过后再求值原型的 `PlaceRules.predicate`（坡度、高程、占用、邻接等）。`Line` 不做地块闸门；杆塔作为 `Element` 照常校验。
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
- **换图/读档**：`WorldFull` 换种子或 `MapSpec` 时清空缓存与队列；同一 `(seed, map_hash)` 的重同步保留缓存。缓存条目按 `(seed, map_hash, ChunkKey)` 校验，`ChunkEdit` 变化使对应块失效。
- **命令需要地形**：放置、移动校验所需的块若不在缓存里，同步生成这一块（单块、不走队列）并在本批命令期间钉住；校验完成即可正常淘汰。`SetMapEdit` 只写覆盖，不需要预先加载块；块已加载时顺手修补并回发 `Terrain`。命令结果因此不依赖 render 是否刚好请求过该块。
- **地形不是仿真输入**：装配、推进、统计、告警都不读地形；区块加载/卸载不会改变任何电气结果或确定性轨迹。

#### 起始场景

起始区域的既有城镇、居民楼、树木、围栏与种子/示例电网是普通世界对象，不是区块里的装饰：

- `MapPreset.startup` 给出有限起始区域、有序 `SceneRule` 列表与可选的 authored `fixture`；`mapgen::build_startup_scene(preset: Id<MapPreset>, seed, &Registry)` 只在新世界创建时跑一次，输出有序的 `StartupPlan`。
- `SceneRule` 是程序化规则：按规则声明顺序、`(cy, cx)` 升序遍历起始区域；候选地块满足 `density` 哈希、`spacing`、占地完全落在 `startup.region` 内、地块闸门、原型谓词且不重叠时，按原型预设的维度/参数/状态生成一个 `ScenePlacement`，单线图位置由 `SceneRule.diagram` 的 `DiagramGrid` 按第 k 个实例顺延。它适合城镇、居民楼、树木、围栏等可随地形落位的装饰/建筑。
- `fixture` 是 authored 场景程序：`SceneOp::Place` 给出精确原型、预设、维度、参数、状态、地图占地与单线图位置，`SceneOp::Connect` 用局部对象 id + 端口下标给出线路两端、导体型号、路由与参数。种子电网、示例电网这类需要精确拓扑的场景必须走它，因为程序化规则无法表达“这条线接这两个元件的这两个端口”。首版 `SceneEndpoint` 只引用固定端口；抽头等动态连接点留作扩展。
- 生成顺序固定：先执行 `fixture` 的 `Place`，再按 `SceneRule` 扫描，最后执行 `fixture` 的 `Connect`。这样精确电网先占住站址，城镇规则按 `Free` 绕开；连线在所有引脚存在后统一建立。`StartupPlan` 依次给出 `fixture_places`、`rule_placements`、`fixture_connects`。
- main 对 `fixture` 的 `Place` 用与 `Place` 相同的校验与模型注册，对 `Connect` 用与 `DrawLine` 相同的校验与注册（线路原型角色、导体表、端点端口、路由杆塔、参数 schema 全部照常检查）；这些初始对象不进撤销栈。命令需要地形时同步生成区块，起始场景的执行也不依赖区块缓存是否已就绪。
- 生成结果只由 `(MapPreset, seed)` 决定；`fixture` 顺序与规则扫描顺序都固定，所以槽位与 `ObjId` 分配确定。产物与普通对象没有区别：可选中、可拆除、随存档保存、始终加载。
- 读档不重跑起始场景，也不保存 `StartupScene`；产物就是存档里的普通 `Element`/`Prop`/`Line`。起始区域之外没有既有设施，只有地形。

### 放置与单线图分组

引擎里没有站址、厂站、负荷区这一类容器对象：每个元件都是独立的地图对象与单线图对象，位置、朝向、参数与分组都直接存在元件上（结构见下节「元件与线路」）。由此：

- 元件之间没有从属、归属或容器关系；放置、移动、旋转、改参数、删除、撤销、存档与消息对全部元件走同一条通用路径。厂站外观（围墙、道路、主控楼、冷却塔等）由普通元件与地图物手工摆放，不再有「站址外观块」；也不再自动扩建、自动打包或自动找空位。
- **地块决定能放什么。** `Element`/`Prop` 的原型标签（`Proto.tags`）与占地下每个地块的 `Tile.place` 求值：`deny` 命中即拒绝，`allow` 非空时至少命中一个才可放。通过闸门后再求值 `PlaceRules.predicate`；地块类型本身不是对象、不进模型，也不因放置而改变。
- 元件的地图位置是**必填**的（`Placement.map`），单线图位置对**有电气端口的元件**是必填的（`Placement.diagram`）；没有电气端口的结构元件（首版是杆塔）可以不落单线图。
- 接地不再有「站」这个单位：世界只有一个全局**接地网节点**与一个全局**地节点**，详见「电气装配」。带 `grounding` 标签的原型（首版是接地网）用一只 `Resistor` 把接地网节点接到地节点；世界里有几个接地网元件就有几条并联的接地电阻。

```rust
struct GroupId(u32)                    // 单线图分组标记；不是对象、不进装配
```

- **分组只影响单线图绘制。** `Element.group: Option<GroupId>` 是元件上的一个普通整数字段：同一个 `group_id` 的元件在单线图上用一个方框框在一起。方框是**派生几何**（成员符号外接矩形 + 内边距，`Visuals.size` 与 `Placement.diagram` 决定），不进模型、不进存档、没有自己的对象与 `ObjId`；main 在装配、校验、存档、告警里都不看它，render 按自己的镜像计算并绘制。
- **分组不是容器。** 同组元件不共享电气网络、放置、生命周期或撤销项；删除一个元件不影响同组其它元件，把元件移进移出分组只是改一个字段。
- `group_id` 由命令给出（渲染维护本地自增编号，读档后按现存最大值续号）；main 不分配、不去重。同一个 id 被两组元件用时它们就画在同一个框里，这只会影响外观，不构成错误。
- `SetGroup` 的成员只能是元件：空成员列表是空操作（成功、不改任何字段）；重复成员去重；出现线路/引脚/地图物成员时整条命令失败（`RoleMismatch`，`cmd_index` 指向该成员）；`group = None` 清除这批成员的组。

### 元件与线路

**元件实例。** 一个 `Element` 就是「原型 + 维度 + 参数 + 状态 + 端口 + 挂点 + 两个视图的位置 + 分组」。母线、开关、变压器、居民楼、站用变、分布式电源与杆塔等结构元件都走同一套结构，彼此完全独立：

```rust
struct Element {
    proto: Id<Proto>,
    preset: u16,                      // 原型里的预设索引：参数默认值 + 显示名
    name: String,                     // 玩家起的名字；空 = 显示预设/原型名
    dims: Dims,                       // 导体数/相数等结构维度
    placement: Placement,             // 地图与单线图的位置互相独立
    params: ParamSet,                 // 建造参数，按原型 schema
    states: StateSet,                 // 运行状态，按原型状态槽
    ports: Vec<Id<Pin>>,                // 固定端口，按原型端口顺序
    taps: Vec<Id<Pin>>,                 // 抽头：挂在原型声明的内部网络上
    route_ports: Vec<RoutePort>,      // 架空线挂点（结构元件），按原型顺序即 `route_port` 下标
    group: Option<GroupId>,           // 单线图分组框标记
    bundle: Option<Id<Bundle>>,         // 显示分组
}

struct Placement {
    diagram: Option<(DiagramPos, u8)>,     // 单线图坐标 + 旋转；None = 不落单线图（无电气端口的结构元件）
    map: (TileRect, u8),                   // 地图占地 + 旋转；全部元件必填
}
```

- `dims` 决定结构（导体数/相数），与 `features.md` 的「端子而非相」一致：引擎只认维度值，不认「三相」这个语义；三相只是「维度 = 3 + 原型的接法展开」。线路不在此列：一条 `Line` 是单导线，三相线路是三条独立的 `Line`（装配时识别成一组多相线路组，见「多相线路组」）。
- `params` 是建造参数（容量、电压比、阻抗、户数、曲线……），进撤销栈；`states` 是运行状态（开关位置、分接头、机组出力/励磁、投切组数），不进撤销栈。
- **每个元件都有地图模型与地图端子锚点。** 地图模型是 `Visuals.map` 的 `MapShape`（挤出体/圆柱/圆锥/广告牌组合），地图端子锚点是 `Visuals.map_ports` 的局部三维位置；两者都是注册表数据，引擎与 render 都不按类型选图。创建、`SetParams`、`MoveMap` 与旋转后，main 把每个固定端口解析成 `Pin.map`（地图绝对坐标，见「端口、引脚与电气网络」）。**每个固定端口都必须有地图锚点**，所以任何元件都能在地图上接线。
- 居民楼就是「带地图占地与 `load`/`dwelling` 标签的元件」：地图视图画建筑轮廓，单线图在 `Placement.diagram` 画负荷符号；电气上就是每相一只电流注入。消息、存档、显示表里都只有一种元件。
- **结构元件也是元件。** 首版是杆塔：没有电气端口、抽头与电气原语，不进装配，也不落单线图（`Placement.diagram = None`）；它只有地图占地、参数（塔型、高度、横担）、外观与**架空线挂点**（`route_ports`）。放置、移动、旋转、改参数、删除、撤销、存档与消息全部走 `Place`/`MoveMap`/`SetParams`/`Remove` 的通用路径，引擎里没有「杆塔」分支，`tower` 只是内容里的标签。
- **挂点只属于结构元件。** `route_ports` 在元件创建时按原型 `route_ports` 的顺序解析成形（偏移与高度由参数表达式求值），顺序即 `route_port` 下标，`SetParams` 后重新求值；挂点的条数与顺序是原型结构，与端口一样是稳定契约，参数只能改位置与高度、不能增删挂点，不同塔型用不同原型或预设表达。挂点不是引脚：不参与网络合并、不产生 core 节点、不能接线路，也不进显示表与告警主体；它只是「架空线挂在塔上哪个点」的几何锚点。带电气端口或电气原语的原型声明挂点是内容错误（见「校验、哈希与版本」）。
- 单线图表示完全由数据决定：原型的 `visuals` 给出符号 id、状态变体、端口布局与默认图面尺寸；`Placement.diagram` 由玩家给出（有电气端口的元件必填）。地图表示同样完全由数据决定：`visuals.map` 是三维模型，`visuals.map_ports` 是端子锚点，`Placement.map` 给出放置。两个视图的图形互不推导，引擎不按类型选图形，也没有「居民楼画法」这类代码。
- 端口顺序由原型声明且稳定：装配、绑定表、显示表都按这个顺序编号，读档与增量重建依赖它不变。

**线路。** 线路是唯一的连接对象，也是唯一的电气支路：任何两个引脚之间的连接都是一条 `Line`，没有零阻抗的「导线」对象。一条 `Line` 是一根单导线，它的电气等效电路由装配期识别出的**线路组**给出（见下文「多相线路组」）：

```rust
struct Line {
    proto: Id<Proto>,                   // 线路原型：型号默认值与参数 schema；不声明端口与原语
    name: String,                     // 玩家起的名字；空 = 显示型号/原型名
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
struct Prop { proto: Id<Proto>, name: String, placement: (TileRect, u8), params: ParamSet }
```

地图物与元件共用原型机制（参数 schema、外观、放置谓词），只是没有端口、挂点、分组、不参与装配；存档与消息按对象角色分开，避免给电气路径增加分支。杆塔不是地图物：它被线路引用，是结构元件。

### 端口、引脚与电气网络

连接模型只有一种对象：**引脚**（端点）。引脚归属于元件，线路接在引脚上：

```rust
enum PortRef { Port(u16), TapNet(u16) }   // 固定端口序号 / 原型内部网络上的抽头
struct Pin {
    owner: Id<Element>,
    at: PortRef,
    frame: DiagramPos,                    // 单线图位置；固定端口由原型布局 + 元件放置算出（不可单独拖动），抽头由命令给出
    map: Option<GeoPos3>,                 // 地图位置（三维锚点）；None = 抽头这类不落图的连接点
    label: String,
}
```

- **固定端口**：原型声明的对外连接点（开关的两端、变压器的各侧、母线的各导体引出、负荷的相/中性）。单线图位置存在 `Pin.frame` 里，由原型的端口布局（`Visuals.ports`）与元件放置共同决定：创建时取布局，`MoveDiagram`/旋转后按同一布局重算，首版不允许单独拖动某个引脚。地图位置存在 `Pin.map` 里，创建时取原型的 `Visuals.map_ports[port]` 表达式，叠加元件的地图矩形与旋转解析成**相对地面**的绝对坐标；`z` 是离地高度（元件没有离地高度字段，放置不改 `z`），地形高程由 render 绘制时叠加（见「线路几何」）。`MoveMap`、旋转与 `SetParams`（锚点表达式可引用参数）后重算。每个固定端口都必须有地图锚点（内容校验），因此每个元件都能在地图上接线。
- **抽头**：原型把某个内部网络声明为可接线（母线导体、接地网、电缆接头），玩家在它上面加连接点；抽头的 `at = TapNet(net)`，同一 `(owner, net)` 上的全部抽头属于同一电气网络。母线的导体数改变时抽头随计划重建并给出告警。抽头没有地图锚点（`map = None`）：它只是单线图上的连接点；接在抽头上的线路在地图上以所属元件的占地中心为端点，渲染也只在那里汇聚。要把抽头也放到地图上，是「扩展点」里的后续工作。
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
- 单线/展开只是显示切换：`Bundle.expanded` 决定渲染画单线还是逐条线路/逐导体，不改变引脚、线路与装配。不属于任何 `Bundle` 的单体（母线、开关）的展开与分组框的显示样式是 render 本地的显示状态（按 `ObjId`/`GroupId` 记，读档清空），不进模型、不进存档。
- 成组是**整体替换**：`MakeBundle` 先把成员从它们原有的 `Bundle` 里摘下（摘空的分组自动删除），再写入新分组的 `members`，`expanded` 取命令给的值；成员种类只能是元件/线路/引脚，出现其它种类或去重后为空则整条命令失败（`RoleMismatch`/`BadRequest`）。
- 删除成员对象时自动从 `Bundle.members` 摘除；摘空的分组自动删除。删除分组不删除成员：`Bundle` 是可随便删的显示对象。

### 参数、状态与表达式

```rust
enum ParamValue { Real(f64), Int(i32), Bool(bool), Enum(u16), Table(u16), Text(String) }
struct ParamSet { values: Vec<ParamValue> }        // 顺序 = 原型参数顺序

enum StateValue { Bool(bool), Int(i32), Enum(u16), Real(f64) }
struct StateSet { values: Vec<StateValue> }        // 顺序 = 原型状态槽顺序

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

- `ParamSet` 只存值；单位、上下界、步长、枚举标签、文本键都在原型 schema 里。渲染按 schema 生成表单，并按 schema 做输入过滤；main 校验后再写入。
- `Table(u16)` 是数据表行号（线路型号、曲线、外观变体……）；它在表达式里以 `Table { row, col }` 出现，`row` 是整数表达式（通常是 `Param(Table)` 或整数参数），正好覆盖「型号 → 单位参数/载流量」「曲线 → 系数」这类查表。
- **类型只有三种**：`f64`、`i32`、`bool`。`Lit` 是 `f64`、`Int` 是 `i32`、`Bool` 是 `bool`；`Param` 的类型由 `ParamType` 决定（`Real → f64`、`Int/Enum/Table → i32`、`Bool → bool`、`Text` 不参与表达式），`State` 的类型由状态槽决定，`Dim` 与表行是 `i32`，`Global(LoadLevel)` 是 `f64`。数值运算允许把 `i32` 在另一侧为 `f64` 时提升为 `f64`（结果 `f64`；程序里由 `ToReal` 完成），两侧都是 `i32` 时结果为 `i32`（`Div` 向零截断）；`Cmp` 同样按提升规则比较，`Eq/Ne` 也允许 `bool`；`And/Or/Not` 只接受 `bool`；`Select` 的条件必须是 `bool`、两个分支按同一提升规则取同类型。`Table` 的行必须是整数结果（不做截断）。除数为 0 是内容/参数错误：编译期报内容错误，运行期以诊断返回并按 0 处理，不产生 NaN/Inf。
- **两套程序共用一个指令集**：`BuildPlan.program` 只允许计划子集（`Param/State/Dim/Global` 与算术/比较/逻辑/表，不含 `Arg`/`Stat`/`Limit`）；`Registry.programs` 里的派生度量程序只允许 `Arg`（按 `args: Vec<Id<Metric>>` 取度量），规则程序允许 `Arg`/`Stat`/`Limit`，二者都可使用常数、算术、比较、逻辑与表。程序执行到末尾时栈上恰好一个值；固定栈、迭代、不分配。
- **没有 `ElementState` 枚举**：状态槽由原型声明（bool/int/enum/real），开关、分接头、机组、投切都只是「状态槽 + 表达式」；引擎只负责把状态值交给表达式，再按表达式结果调 `modify_element`。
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
- `ObjBlob` 是对象的通用编码：原型键、预设、名字、维度、参数、状态、放置、分组、解析后的挂点几何与引脚地图锚点，以及它对其它对象与槽位的**全部**引用（`Element.ports`/`taps`/`group`/`bundle`/`route_ports`、`Line.a`/`b`/`route` 里的塔与挂点下标、`Pin.owner`/`map`、`Bundle.members`）。引擎不按对象的语义解释它，但字段级恢复必须覆盖所有字段；原型键与维度决定恢复后如何重新装配，全部引用按墓碑里的「旧槽位 → 新槽位」映射改写。挂点几何与地图锚点虽可由原型、放置与参数重算，墓碑仍按快照写回，避免撤销跨越参数改动时与重算结果不一致。
- 删除元件会连带删除接在它引脚上的线路（含抽头上的线路），这些线路与元件、引脚、抽头一起进墓碑与撤销；移动/旋转/改参数/删除杆塔时，引用它的线路也记进墓碑（`route`、`length_km` 与数值一起恢复），所以撤销杆塔操作会把受影响线路的状态一并写回。
- 撤销重建对象时沿用原 `ObjId`（渲染的选择与编号保持有效），槽位若仍空就用 `Slab::insert_at` 写回原下标，模型内引用不必重写；槽位若已被别的对象占用，则分配新槽位、写回同一 `ObjId`，并按墓碑里的「旧槽位 → 新槽位」映射改写指向它的引用（装配会整体重建那一片）。
- 栈深 100 条、总内存上限 16 MB；超出丢最旧的。`Undo { count }`/`Redo { count }` 大于可用条数时按可用条数执行（不报错、不 panic）。撤销/重做各触发一次模型提交与增量；受影响的对象若没有拓扑变化，就只做数值更新（见「提交与重建」）。
- 撤销栈不存档：墓碑带 `ObjId`，而读档会按固定顺序重新发号，所以读档成功后撤销栈与重做栈都清空。

## 注册表与原型

注册表是全部游戏内容的唯一来源，也是 main 与 render 的「内容契约」。它是不可变数据：启动时由 `ccineud-common` 的 `content` 模块构造、main 校验并算内容哈希，之后只读；引擎不按名字分支，只按 `Id<Proto>`、标签、度量与规则工作。

```rust
struct Registry {
    schema: u16,                     // 注册表 schema 版本（数据结构版本）
    content: u64,                    // 规范化内容哈希（标识一整份内容）
    protos: Vec<Proto>,              // 按稳定键排序，下标即 Id<Proto>
    by_key: BTreeMap<ProtoKey, Id<Proto>>,
    tiles: Vec<Tile>,                // 按稳定键排序，下标即 Id<Tile>
    map_specs: Vec<MapSpec>,         // 地图规格：地形生成器、图层、高程层与地块规则；可被多个场景预设共享
    map_presets: Vec<MapPreset>,     // 场景预设：完整开局场景（MapSpec + 起始场景），主菜单选它
    metrics: Vec<Metric>,            // 全部度量定义；下面两组是引擎套用到对象上的通用度量
    port_metrics: Vec<Id<Metric>>,     // 每个端口/抽头都出一行（电压、电流）
    system_metrics: Vec<Id<Metric>>,   // 系统一行（频率、总加、全网聚合）
    units: Vec<UnitDef>,
    tags: Vec<TagDef>,               // 按稳定键排序，下标即 Id<TagDef>
    tables: Vec<DataTable>,          // 线路型号、电压配色、限额、文本……（负荷曲线留待后续）
    programs: Vec<ExprProgram>,      // 派生度量与规则共用的表达式程序
    rules: RuleSet,                  // 告警、目标、统计聚合
    symbols: Vec<SymbolDef>,         // 单线图符号；按 owner 原型分组（地图模型在 Proto.visuals.map）
}

struct Key(String);                  // 稳定字符串键："element.breaker" / "prop.tree"
type ProtoKey = Key;                 // 原型、地块类型、度量、预设、地图规格、场景预设各有自己的命名空间

struct L10nKey(String);              // 本地化键，渲染负责翻译
struct TagSet(BitSet);               // 标签位集；位 id 由注册表按标签字符串的稳定键分配
struct TagDef { key: Key, name_key: L10nKey }   // key 是标签字符串（"building"/"tower"/"water"……）

struct UnitDef { key: Key, decimals: u8 }
struct DataTable { key: Key, columns: Vec<u8>, rows: Vec<Vec<f64>> }
struct ExprProgram { instrs: Vec<Instr> }   // 指令集与栈类型见「参数、状态与表达式」
```

**内容形态待定。** 首版用 `ccineud-common` 的 `content` 模块里的构造器（Rust 代码）生成注册表；注册表本身是纯数据，可以作为内嵌数据文件（JSON/RON 等）加载，具体形式留待实现时决定。无论哪种形式，schema 里都不出现闭包、函数指针或平台类型，内容哈希覆盖同一份数据。

### 原型

```rust
enum Role { Element, Line, Prop }              // 角色是闭集，只决定存储与宿主语义

struct Proto {
    key: ProtoKey,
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
    route_ports: Vec<RoutePortDef>,  // 架空线挂点（结构元件；顺序即 `route_port` 下标，电气原型必须为空）
    metrics: Vec<Id<Metric>>,          // 该原型声明的度量
    visuals: Visuals,                // 单线图符号与端口布局、地图模型与端口锚点、地图外观
    place: PlaceRules,               // 占地、地块闸门之外的放置谓词（坡度/占用/邻接等）与吸附
    anim: Vec<AnimRule>,             // 通用动画（旋转、闪烁、潮流）
}
```

- **角色是闭集。** `Element`/`Line`/`Prop` 决定对象存在哪个竞技场、是否进装配、是否参与显示表；内容不能新增角色（这是引擎结构，不是内容）。**没有站址角色**：容器与归属关系不在引擎里。
- **标签在原型上。** `Proto.tags` 同时服务规则过滤与地块放置闸门：`Element`/`Prop` 的全部实例继承同一组标签，实例不单独带标签。内容必须给可放置的 `Element`/`Prop` 打上与用途相符的标签（`"building"`、`"tower"`、`"tree"`……），否则它只能放在 `TilePlace.allow = None` 的地块上。
- **结构元件用同一套原型。** 杆塔原型是 `Role::Element`：`build`/`ports`/`taps` 为空，有 `visuals`、`place`、参数与 `route_ports`；没有电气端口与原语，不参与装配，也不落单线图。引擎不按 `tower` 标签分支，只按「结构元件没有端口与原语、可以有挂点」这条结构规则校验。
- **线路原型的电气结构由引擎给出。** `Role::Line` 的原型不声明原语图：`build` 为空、`ports`/`taps` 为空，也不声明 `dims`/`route_ports`。组有两种拓扑、都由引擎的线路组装配规则生成：长线路（组长度折线长度达到型号阈值）是 $n$ 端口 π 型（一只 $n$ 端口互感网络 + 两端各一只 $n+1$ 端子电容网络），短线路是每组 $n$ 只独立电阻。内容只提供型号数据（单位 $r_0$、$x_0$、$c_0$、相间耦合系数 $k_x$、$k_c$、载流量、弧垂比、互感阈值 `mutual_min_km`）与高级参数覆盖。这是唯一由引擎固定拓扑的原型类别：`simulation.md` 的输电线模型就是 π 型，不允许内容把它改成别的网络形状；架空线与电缆、长短线路的差别仍完全由型号行与参数表达。
- **挂点是内容数据，不是连接点。** `RoutePortDef` 只描述几何（局部偏移与离地高度）；`circuit`/`phase` 供自动立塔与三相工具挑选挂点，引擎不解释它的电路与相别。挂点不进 `build`，不产生引脚、内部网络或 core 元件；带电气端口或原语的原型声明挂点属于内容错误。
- **维度没有上下限。** `dims` 只声明名字与默认值；玩家/内容给多少就展开多少。这要求计划展开是线性的，不能按维度预分配巨大的定长表。
- **参数区间是内容，不是引擎限制。** `ParamDef` 的上下界决定玩家能输入什么，引擎不另设全局上限。
- **预设**是参数的具名默认值集合，例如「户外瓷柱式断路器」「Dyn11 配变」「三相三线负荷」；预设不改变原型结构，只改参数与显示名。

原型里用到的辅助数据（字段只示意）：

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
    ports: Vec<PortMark>,                  // 单线图端口布局（顺序 = Proto.ports）
    map_ports: Vec<MapPortMark>,           // 地图端口锚点（顺序 = Proto.ports，每个固定端口都必须有）
    size: (i16, i16),
    audio: Option<AudioKey>,
}
struct MapPortMark { pos: (Expr, Expr, Expr) }   // 局部未旋转偏移 x/y（米）+ 离地高度 z
struct AnimRule { kind: AnimKind, target: u16 }
enum ParamType { Real, Int, Bool, Enum, Table, Text }
enum StateType { Bool, Int, Enum, Real }
```

- **元件的地图模型与地图端子锚点也是内容数据。** `Visuals.map` 用封闭图元表达三维模型（见「符号与地图模型」），`Visuals.map_ports` 给出每个固定端口的局部三维锚点；两者与单线图的 `symbol`/`ports` 互相独立，引擎不从一个推导另一个。`Role::Element` 必须有 `Visuals.map`；`Role::Prop` 也必须有地图外观；线路原型的 `visuals` 不参与绘制。
- `MapPortMark.pos` 的三个表达式都是 f64、只引用本原型的参数（与 `RoutePortDef` 同规则）；锚点相对元件的占地中心、未旋转，`x`/`y` 在解析 `Pin.map` 时叠加元件的地图矩形与旋转，`z` 直接作为离地高度写出（不叠加地形高程）。`map_ports.len()` 必须等于 `ports.len()`，且不允许缺省——所有固定端口都必须能在地图上接线。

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
    port_binds: Vec<PortBind>,       // 长度 = Proto.ports；对外端口 → 网络槽
}

enum NetDef {                                       // 计划里的网络槽
    Internal { conns: Vec<PrimTerm> },              // 普通内部网络：由若干原语端子并成
    WorldGround,                                    // 全局接地网节点（接地端子、接地网元件）
    Earth,                                          // 全局地节点（core 参考节点；只能由 grounding 原型使用）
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

**构建计划**把原型与维度展开成可执行结构，只在启动或首次用到 `(Id<Proto>, dims)` 时编译一次并缓存：

```rust
struct BuildPlan {
    key: (Id<Proto>, DimsKey),
    prims: Vec<PrimStep>,            // 原语类型 + 数值程序区间 + 端口 → 网络槽
    nets: Vec<NetSlot>,              // 网络槽：内部网络 / 接地网节点 / 地节点
    ports: Vec<PortSlot>,            // 对外端口 → 网络槽
    taps: Vec<TapSlot>,
    program: Vec<Instr>,             // 全部表达式拼成一段栈式程序
    parts: Vec<PartMeta>,            // 部件编号（度量、绑定、存档共用）
}
```

- 表达式用**扁平栈式程序**求值（固定栈、迭代、不递归、不分配），符合仓库对非递归实现的偏好。
- 部件编号 `prim` 是原型内下标，`sub` 区分同一原语展开出的多个 core 元件（如互感网络的各相、电流源的分组）；绑定表、度量、存档都只依赖这个局部编号。
- 计划是 `(Id<Proto>, dims)` 的确定函数；内容哈希变化时缓存作废。计划编译失败（端口未绑定、表达式类型错、引用了不存在的表）是内容错误，启动校验阶段就应报出来。
- 每个计划至多一个 `NetDef::WorldGround` 与至多一个 `NetDef::Earth`；这两个槽不产生元件自己的节点，装配时分别映射到 `Binding.ground` 与 `Binding.earth`。`NetDef::Earth` 只允许出现在带 `grounding` 标签的原型里。
- **线路不走 `BuildPlan`。** `Role::Line` 的原型没有原语图：`Mutual` 组的 $n$ 端口 π 型与 `Resistive` 组的每成员一只电阻都由装配的线路组规则现场生成；它不属于 `(Id<Proto>, dims)` 缓存，所以组的矩阵只在组建立、模式变化与数值刷新时重算。

### 端口与抽头

端口与抽头的类型见上节的 `PortDef`、`NetDef`、`PortBind`、`PrimTerm`。`Proto.taps` 是「哪些网络可抽头」的唯一来源（内部网络与 `WorldGround` 都行），`BuildSpec.port_binds` 是「每个端口绑到哪个网络槽」的唯一来源；抽头数量不设上限。

- 固定端口按 `Proto.ports` 的顺序展开；抽头没有固定数量，由玩家在可接线的网络上创建。线路原型没有端口。
- 地接不需要玩家拉线：把端口的 `PortBind` 指向某个 `NetDef::WorldGround`，该引脚自动并入全局接地网节点。接地网元件在自己的计划里把 `WorldGround` 与一只 `Resistor`（$R_g$）连到 `Earth`；世界里有几个接地网元件就有几条并联的接地电阻。没有接地网元件时接地网节点浮空，main 给「无接地」告警（与 `features.md` 一致）。
- 每个原型的端口顺序是稳定契约：装配、绑定、度量、存档、消息都按它编号；`PortBind` 的条数必须等于 `Proto.ports.len()`（`Role::Line` 没有端口）。
- 抽头的动态创建/删除只影响所属元件的装配（该元件的网络节点与接在上面的线路），不改原型结构。
- **挂点不在端口与网络体系里。** `Proto.route_ports` 不参与 `port_binds`、不建 `NetDef`、不产生 `Pin`；装配、绑定表、显示表都不知道挂点的存在，只有模型（`Element.route_ports`）与 `line_geometry` 用它。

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

struct ProtoNetRef { net: u16 }                       // 原型内部网络
struct ProtoPartRef { prim: u16, sub: u8 }            // 原型原语部件
// 表达式程序与统计规则的下标同样是 `Id<T>`：`Id<ExprProgram>` 指向 `Registry.programs`，
// `Id<StatRule>` 指向 `RuleSet.stats`（稠密下标）

enum MetricSource {
    NodeVoltage   { net: ProtoNetRef, qty: VoltageQty },       // RMS / 偏差 / 相角
    PinVoltage    { qty: VoltageQty },                          // 端口/抽头自身的电压
    PinCurrent,                                                // 端口/抽头的流入电流
    PinConnected,                                              // 1 = 引脚至少接一条线路，0 = 未接线
    LineVoltage   { end: End, qty: VoltageQty },               // 该端引脚所在网络的节点电压
    LineCurrent   { end: End },                                // 该线路导体的串联端口组电流
    BranchCurrent { part: ProtoPartRef, terminal: u16 },
    CoreColumn    { part: ProtoPartRef, column: u16 },         // core 快照列
    Param         { param: Id<ParamDef> },
    State         { slot: Id<StateSlotDef> },                           // 状态槽：Bool→0/1，Int/Enum→数值，Real→值
    ObjectCount   { role: Role, filter: TagFilter },           // 全网范围内匹配的对象数
    System        { qty: SystemQty },                          // 频率、总发电/总负荷/损耗
    Derived       { program: Id<ExprProgram>, args: Vec<Id<Metric>> },     // 负载率、损耗、比例；程序用 Arg(k) 取 args[k]
    Aggregate     { filter: TagFilter, metric: Id<Metric>, op: Sum | Max | Min | Avg | Count },
}

struct TagFilter { all: TagSet, any: TagSet, none: TagSet }
```

- **度量分两层**：原型声明的量（`Proto.metrics`，引用原型内的网络/部件/参数/状态）与端口/抽头的通用量（`port_metrics`，引擎对每个端口各出一行）；系统汇总（`system_metrics`，用 `Aggregate`/`ObjectCount`/`System` 求值）只有一行，作用于全网。同一份定义对所有实例生效。
- **规则只读度量与统计量。** 告警与目标程序通过 `Arg(k)` 读 `args[k]` 的度量、通过 `Stat(s)` 读统计量；`arg` 的度量为 `Proto.metrics` 声明的量或该主体的通用/汇总量（见「规则」）。`PinConnected` 与 `ObjectCount` 是首版「未接线端子」「无接地」「总户数」这类规则的输入；状态类告警（如机组停机）用 `State` 把状态槽暴露成度量。`display = false` 的度量（如 `State`）只服务规则程序，不生成显示表行；参数与状态仍只随模型增量同步。
- **线路的量按成员解析。** 线路的电气部件属于线路组，端口序号随组成员排序变化，所以线路原型不用 `ProtoPartRef`：`LineVoltage { end }` 取该端引脚所在网络的节点电压，`LineCurrent { end }` 在解析时查出该线路在所属组里的相序号 $k$ 与规范方向，取组串联网络端口 $k$ 的组电流（`Resistive` 组则取该成员电阻的支路电流）；有功/无功/负载率由 `Derived` 组合这两条与型号载流量；线路两端引脚上的通用端口量（`PinVoltage`/`PinCurrent`）也按同一解析走该引脚所属线路的那一端。$n$ 相组里每条线路仍是独立的 `Subject::Line` 行。
- 不再有站址作用域：`ObjectCount`、`Aggregate` 与 `System` 一律统计全网，`TagFilter` 再按标签筛选。`ObjectCount` 数匹配的对象个数，`Aggregate` 的 `Count` 数该度量在全网的行数；「总户数」用前者，「未取电 N 户」用带 `load`/`dwelling` 标签的 `ObjectCount` 或聚合计数。
- 建显示表时把来源解析成**访问器**（带具体 core 句柄/列下标），快照抽取只走访问器，不做字符串或表查找。
- 派生量用同一套表达式程序；10 Hz 路径上只跑定长小程序，不分配。
- 系统级量（频率、总发电/总负荷、损耗）由规则集里的聚合定义给出，不写死在代码里。

### 符号与地图模型

美术也是注册表数据，新增外观不需要改 render：

```rust
struct SymbolDef {
    id: Id<SymbolDef>,
    owner: ProtoKey,                       // 拥有该符号的原型；变体条件只按 owner 的状态槽解析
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
- `Visuals.symbol` 只能引用 `owner` 等于该原型的符号；`VariantCond::State`、`Paint::ByState` 与 `AnimRule.target` 里的槽号一律按 owner 原型的状态槽解析。一个 `SymbolDef` 不能被两个原型共享。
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
    name_key: L10nKey,                    // 主菜单显示名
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
    proto: Id<Proto>,                       // Role::Element 或 Role::Prop
    preset: u16,
    spacing: u16,                         // 同类最小间距（地块）
    density: f32,                         // 0..1，由 (seed, 规则, 地块) 哈希命中
    max_count: Option<u32>,
    rotate: bool,                         // 允许 90° 旋转
    diagram: Option<DiagramGrid>,         // 需要单线图的原型必须给出；无电气端口的原型可为 None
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
    proto: Id<Proto>, preset: u16, dims: Dims,
    params: ParamSet, states: StateSet,
    map: (TileRect, u8), diagram: Option<(DiagramPos, u8)>,
    group: Option<GroupId>,
}
struct SceneEndpoint { obj: SceneLocalId, port: u16 }
struct SceneConnect {
    a: SceneEndpoint, b: SceneEndpoint,
    line: Id<Proto>,                        // Role::Line
    conductor: ConductorType,
    route: Vec<SceneRoute>,
    params: ParamSet,
}
enum SceneRoute {
    Waypoint(GeoPos),
    Tower { obj: SceneLocalId, route_port: u16 },
}

struct ScenePlacement {                   // mapgen 的输出；main 按 Place 路径注册
    proto: Id<Proto>, preset: u16, dims: Dims, params: ParamSet, states: StateSet,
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
- **放置闸门按标签求值。** `Element`/`Prop` 的原型有一组标签（`Proto.tags`，如 `"building"`、`"tower"`、`"tree"`）；放置或移动时对占地的每个地块求值该地块的 `TilePlace`：`deny` 命中即拒绝；`allow = Some(非空)` 时原型标签必须至少命中一个；`None` 不限；`Some(空)` 一律拒绝。通过闸门后再求值原型的 `PlaceRules.predicate`（坡度、高程、占用、邻接等），最后查占地与已有对象是否重叠。`Line` 不在地块上放置，不做闸门；杆塔是 `Element`，照常求值。
- **标签是字符串。** 内容用字符串写标签，注册表按稳定键排序分配 `Id<TagDef>`，运行时用 `TagSet` 位集；`TagDef` 同时带字符串键与本地化键。标签在原型上，实例不单独带标签：同一原型的所有实例能放在同一类地块上。
- **`MapSpec` 只描述地形。** `generator` 决定生成方式：`Uniform(Id<Tile>)` 全图同一地块（高程 0、变体 0，忽略图层/规则）；`Seed(u64)` 用 `layers`、`elevation`、`tiles`、`fallback` 按依赖顺序求值。生成结果按 `(MapSpec, seed, chunk)` 缓存，图层求值只计算被规则引用到的层。`MapSpec` 不包含起始场景，可由多个 `MapPreset` 共享。
- **`MapPreset` 是完整开局场景。** 一个 `MapPreset` = 一份 `MapSpec` + 一份 `StartupScene`；主菜单选择的是 `MapPreset`，没有单独的 `start` 维度。空地/种子/示例是同一地形上的三个不同 `MapPreset`，它们共享 `MapSpec`，只有 `startup` 不同；两张地形 × 三种开局就是六个 `MapPreset`。内容构造器负责复用 `MapSpec` 与公共城镇规则。
- **地块规则与谓词。** `CellHasTag(Id<TagDef>)` 读当前地块类型的属性；`NearTile`/`Distance` 用到指定地块类型的距离；`TileHasTag` 是常量检查；`Free` 在放置与起始场景求值时查占用。`All`/`Any` 只表达单个地块内的逻辑组合。地块规则只能用层/高程/坡度组合（`LayerCmp`/`Elevation`/`Slope` 与 `All`/`Any`/`Not`）；`CellHasTag`、`Free`、`NearTile`、`TileHasTag` 只在放置与起始场景谓词里使用，因为那时地块类型已经生成。
- **起始场景只跑一次。** `mapgen::build_startup_scene(preset: Id<MapPreset>, seed, &Registry)` 在新世界创建时先跑 `fixture` 的 `Place`，再按 `SceneRule` 顺序、`(cy, cx)` 升序扫描 `startup.region`，最后跑 `fixture` 的 `Connect`。程序化候选通过 `density` 哈希、`spacing`、地块闸门、原型谓词与占用检查后，按 `ScenePlacement` 产出原型预设的维度/参数/状态；`fixture` 的每个对象与连线则直接给出精确数据。main 用与 `Place`/`DrawLine` 相同的校验与注册写成普通 `Element`/`Prop`/`Line`。产物与普通对象完全一样：可选中、可拆除、随存档保存、始终加载；读档不重跑，起始区域之外没有既有设施。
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
    group: Option<GroupBy>,            // 按原型等聚合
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
enum GroupBy { Proto, None }
enum AggOp { Sum, Max, Min, Avg, Count }

struct Thresholds {
    voltage: Vec<VoltageLimit>,        // 按额定电压区间匹配
    frequency: (f64, f64),
    loading_warn: f64, loading_error: f64,
}
struct VoltageLimit { nominal: (f64, f64), plus: f64, minus: f64 }

```

- 告警、统计、目标都是规则求值，不写「居民楼专用」分支；「无接地」「未取电 N 户」「总户数」「线路总长」都只是对标签 + 度量 + 参数的不同组合。规则程序只能通过 `Arg(k)` 读度量、通过 `Stat(s)` 读统计量、通过 `Limit(kind)` 读阈值，比较与逻辑在程序里表达；`AlarmRule`/`ObjectiveRule` 不再携带 `when: Expr` 这样的 AST。
- 规则程序返回 `bool`；`args` 的来源由主体决定：`Element`/`Line` 用匹配原型的 `Proto.metrics`，`Pin` 用端口通用量（`filter` 作用于引脚所属元件的原型），`System` 用 `system_metrics`；`ObjectiveRule` 的 `args` 可用系统汇总量，统计量另经 `Stat`。`ObjectCount` 统计全网匹配的对象，`Aggregate` 的 `Count` 统计全网度量行数，二者分工见「度量」。
- 阈值只经 `Limit(kind)` 读取：`VoltagePlus`/`VoltageMinus` 先从栈上取额定电压，其余四项直接返回全局阈值；额定电压不落在任何 `VoltageLimit` 区间时是内容/参数错误。目标用 `duration` 表达「连续 N 秒」；`None` 表示瞬时条件。`StatRule` 在 `RuleSet.stats` 里的下标就是 `Id<StatRule>`，规则程序用 `Stat(s)` 读取。
- `code` 由内容分配并保持稳定；渲染按 code + 文本键本地化。core 的诊断码与 main 的命令错误码各占一段保留区间，三者不混用（见「错误码」）。
- 去重、聚合、`since` 与 id 规则与现在的设计一致（`hash(code, 主体集合)`），实现不变。

### 校验、哈希与版本

启动时对注册表做一次校验，失败就 `Fatal`（不 panic，不进入菜单）：

1. 端口/网络：`port_binds.len() == Proto.ports.len()`（`Role::Line` 没有端口、`port_binds` 为空）；每个固定端口恰好绑到一个存在的网络槽；每个 `Internal` 网络至少有一个原语端子或一个端口绑定；每个原语端子恰好出现在一个网络槽的连接里（或有明确的悬空标记）；`Proto.taps` 指向存在的网络槽；每个计划至多一个 `NetDef::WorldGround` 与一个 `NetDef::Earth`；`NetDef::Earth` 只出现在带 `grounding` 标签的原型里；`WorldGround` 至少有一个端子或端口绑定；不存在别名环。
2. 表达式与程序：`Expr` 类型正确（f64/i32/bool）、引用存在、无环；编译成 `Instr` 后逐指令检查栈类型、栈深与最终栈顶唯一；计划程序只能使用 `Param/State/Dim/Global` 与算术/比较/逻辑/表（不含 `Arg`/`Stat`/`Limit`），派生度量程序只能使用 `Arg`；规则程序只能使用 `Arg/Stat/Limit`；二者都可使用常数/算术/比较/逻辑/表，`Arg`/`Stat` 下标在界内；使用同一套确定性算子。
3. 状态：每个槽位有默认值；被表达式引用的槽位存在；状态默认值在 schema 范围内。
4. 度量/规则：引用的原型、网络、部件、参数、表、标签、单位存在；聚合不跨角色；度量引用（`Derived.args`、`Aggregate.metric`、`ObjectCount` 的过滤）无环；`ObjectCount`/`System`/`Aggregate` 只能出现在 `system_metrics` 或规则 `args`，不进入 `Proto.metrics`；`Param`/`State` 来源的度量必须 `display = false`；规则的 `args` 必须按 `subject` 在对应来源里可解析（`Element`/`Line` 还要在所有可能匹配 `filter` 的原型上都有该度量，`Pin` 只引用端口通用量），不能靠默认 0 兜底；规则程序返回 bool，`ObjectiveRule.duration` 非负有限。
5. 放置：占地非空、谓词只引用定义的叶子（地块标签/高程/坡度/占用/距离/图层）、图层引用无环；`TilePlace.allow`/`deny` 只引用存在的标签；`Role::Element`/`Role::Prop` 有 `Visuals.map`；`map_ports` 与 `ports` 等长**且每一项都存在**，三个表达式类型为 f64 且只引用本原型参数。
6. 符号与地图模型：图元结构合法、颜色与状态引用存在、`owner` 存在且被引用的原型与之一致、地图外观可挤出、地图端口锚点是有限值；`Role::Prop` 有地图外观。
7. 不存在跨实例引用（元件只能引用自己的原语与网络）。
8. 地块与场景预设：标签键唯一，地块键唯一，`Tile.appearance` 合法，`Tile.tags`、`TilePlace` 只引用存在的标签；`map_specs` 与 `map_presets` 按稳定键排序、键唯一；`MapSpec.generator` 为 `Uniform` 时 `elevation = None`、`layers` 与 `tiles` 为空；为 `Seed` 时 `elevation` 存在、图层依赖有序无环、`tiles` 与 `fallback` 指向存在的地块，地块规则只使用 `LayerCmp`/`Elevation`/`Slope` 与 `All`/`Any`/`Not`，其余叶子在放置/起始场景谓词里使用；`MapPreset.map` 指向存在的 `MapSpec`，键与 `name_key` 合法；`startup.region` 有界（为空表示跳过程序化起始场景，此时规则可为空），`SceneRule.proto` 存在、角色为 `Element`/`Prop`、`preset` 在原型内、`density ∈ [0,1]`、`spacing`/`max_count` 合法，有电气端口的原型必须给出 `diagram`（无端口原型必须为 `None`，`DiagramGrid.columns > 0`）；`SceneOp::Place` 的局部 id 唯一，`proto` 存在且角色为 `Element`/`Prop`、`preset`/`dims`/`params`/`states` 合法、`diagram` 规则同上；`SceneOp::Connect` 的两端引用前面出现过的局部对象、端口下标存在且属于该原型、线路角色为 `Line`、导体型号在数据表内、路由杆塔引用已定义的局部对象且 `route_port` 在塔型范围内、同一条线不重复引用同一塔、`params` 合法；`StartupScene` 只产 `Element`/`Prop`/`Line`，地块规则只产地形。
9. 挂点：只有结构元件原型（`build`/`ports`/`taps` 皆空）可以声明 `route_ports`，带电气端口或原语的原型声明即内容错误；挂点键在原型内唯一，`pos` 的三个表达式类型为 f64、只引用本原型的参数、不引用状态与维度；结构元件原型至少要有一个挂点（没有挂点的结构元件无法被线路引用）。
10. 地接：`WorldGround`/`Earth` 槽的连接合法；`grounding` 标签只加在带 `Earth` 槽与「`WorldGround` ↔ `Earth` 的 `Resistor`」的原型上（首版是接地网）；允许多个接地网元件实例，它们并联接地。
11. 线路：`Role::Line` 的 `build`/`ports`/`taps` 为空，不声明 `dims`/`route_ports`；线路/电缆型号数据表的列齐备（$r_0$、$x_0$、$c_0$、$k_x$、$k_c$、载流量、弧垂比、`mutual_min_km`），`mutual_min_km > 0`，$0 \le k_x < 1$、$0 \le k_c < 1$（耦合系数越界会让组的 $\mathbf L$、$\mathbf C$ 失去正定性），$r_0,x_0,c_0 \ge 0$ 且 $r_0$、$x_0$ 不同时为 0；高级参数的覆盖范围由同一 schema 校验。
12. 规范编码稳定：按稳定键排序、参数按 schema 顺序、浮点按位模式，FNV-1a 得到 `content` 哈希；同一份内容两次构造得到同一哈希。

**版本策略**：`schema` 是注册表数据结构版本，`content` 是内容哈希。存档同时记录两者；读档时 schema 或 content 不符就拒绝（pre-alpha 策略），并指出不符项。`RegistryMeta` 也带两者：render 只校验 `schema` 与它的解码实现相容（不相容进入错误页），`content` 由 main 在会话与读档时校验。

**不设容量限制**：校验只查结构合法性，不查端子数、原语数、维度大小、符号点数、计划行数；这些由内容作者与玩家参数决定。计划展开与符号三角化都必须是线性的，不能按一个巨大的维度预分配定长表。下标宽度（`sub: u16`、`LinePart::Resistor(u16)`、`footprint: (u16, u16)` 等）是表示上限，不是引擎的容量常量。

**空内容合法**：注册表允许没有原型、地块类型或场景预设（校验只查已声明项之间的结构合法性）；此时可以进入主菜单，但 `NewWorld` 因找不到 `MapPreset` 以 `UnknownMapPreset` 失败，`Load` 仍可用。

## 电气装配

装配是 main 与 core 之间唯一的口子：把 `WorldModel` 通过注册表解释成 `core::Netlist`，并在编辑后维护这层映射。

### 原则

- **纯函数优先。** `assemble(&WorldModel, &Registry) -> (Netlist, Assembly)` 用于新建世界；读档不重新装配（见「存档」）。运行时编辑走增量维护（按**元件**与**线路组**为单位删除重建），结果必须与「重新整体装配」逐项一致（可测试）。
- **确定性。** 节点与元件按固定顺序创建：先地节点与接地网节点，再按 `Id<Element>` 升序逐元件（元件内按「网络槽 → 原语顺序」），线路组在全部元件之后按组键（组内最小 `Id<Line>`）升序。原语顺序是原型里的声明顺序（内容决定、固定不变），组成员按 `Id<Line>` 升序定相序，所以同一份注册表与模型永远得到逐字节相同的网表。
- **网络层无相。** 每根导体一条独立链路；元件里的多相只是「同样的计划做 n 遍 + 内部按接法连线」。引擎里没有「相」的判断，只有维度值、原型内部的网络表与线路组的成员数 $n$。线路组是网络层唯一的多导体聚合：$n$ 个成员在 `Mutual` 模式下接成一只 $n$ 端口 π 型网络（相间耦合来自 $\mathbf L$、$\mathbf C$ 的满阵），在 `Resistive` 模式下各是一只独立电阻；两者都不是 core 的「相」概念。
- **结构元件不参与装配。** 没有电气端口与电气原语的原型（首版是杆塔）不产生 core 节点或元件；挂点同样不是引脚、不产生节点。移动/旋转/改参数/删除杆塔只改模型的挂点几何与线路长度，以及线路组的长度折线（可能跨过阈值改变装配模式，见「提交与重建」）。
- **两个全局节点。** 全局一个**地节点**（core 参考节点，`is_prefered_reference = true`）与一个**接地网节点**。地接端口与计划里的 `NetDef::WorldGround` 并入接地网节点；`grounding` 原型用一只从接地网节点到地节点的 `Resistor`（$R_g$）表示接地。世界里有几个接地网元件就有几条并联的接地电阻；没有接地网元件时接地网节点不连地，main 给「无接地」告警。
- **连接即是支路。** 没有零阻抗的理想连接，也没有节点合并：所有跨元件连接都是 `Line`，装配成 core 元件。短线路以极小电阻近似理想连接（见「短线路的纯电阻装配」）。
- **只用内置变体。** 装配只生成 core 的固定变体；不使用 `Dynamic`（不可存档），不生成 `R = 0` 的支路（core 会按零阻抗处理并做回路检查，且升到结构级）。

### 装配顺序

1. 建两个全局节点：地节点（参考节点）与接地网节点。
2. 按 `Id<Element>` 升序给每个元件分配节点：取 `(proto, dims)` 的计划，对计划里的每个网络槽分配节点并记键：`Internal` 槽按 `ProtoNet { element, net }` 建一个 core 节点，`WorldGround` 槽映射到接地网节点，`Earth` 槽映射到地节点。然后按 `PortBind` 记 `Id<Pin> -> NetKey`（地接端口的引脚因此直接落在接地网节点上），抽头引脚按其网络槽记键。结构元件与地图物没有网络，跳过。
3. 按 `Id<Element>` 升序：对每个元件求值参数/状态/维度，按计划创建原语；每个原语端子按它所属的网络槽取第 2 步的节点并 `connect`（这里不新建节点，计划里的每个网络槽都已有节点）。元件单位在这一步确定它拥有的节点与部件。
4. 识别线路组（规则见「元件与线路」的「多相线路组」），按组键（组内最小 `Id<Line>`）升序装配。设组有 $n$ 个成员（按 `Id<Line>` 升序编号 $0..n-1$；规范方向下 0 端取 `Id<Element>` 较小的一端），成员 $k$ 的两端引脚节点取自第 2 步的 `Id<Pin> -> NetKey`：
   - `mode == Mutual`：
     - 串联部分是一只 `MutualNetwork`：$2n$ 个端子，端口 $k$ 的端子 $2k$（输入）接成员 $k$ 的 0 端节点、端子 $2k+1$（回流端）接 1 端节点；
     - 两端各一只 `CapacitorNetwork`：$n+1$ 个端子，前 $n$ 个接该端各成员的网络节点、最后一个（参考端、回流端）接地节点；$\mathbf C$ 取 $\mathbf C_{\rm mat}/2$。
   - `mode == Resistive`：每个成员一只 `Resistor`，$R = \max(r_0\ell_k,\ 10^{-6}\ \Omega)$，两端接成员自己的两个引脚节点；不建互感与电容。
   
   线路组只拥有它创建的部件、不拥有任何节点（两端节点都属于元件单位）。
5. 记录 `Assembly`：`NetKey -> NodeId`、`Id<Pin> -> NetKey`、`(Id<Element>, prim, sub) -> core 句柄`、`(组键, LinePart) -> core 句柄`、线路组成员、组长度与模式（度量与数值重算用）、反查表（core 句柄 → 模型对象，用于把 core 诊断映射回游戏对象），以及**所有权表**——按「元件拥有它自己的 `ProtoNet` 节点与计划部件；地节点与接地网节点是全局的，不属于任何单位；线路组只拥有自己的部件」的规则，记录每个元件/线路组拥有哪些 core 节点与元件（增量重建要按它删除与重写，存档时它就是绑定表）。
6. `world.finish_edits()`（新建世界时用 `world.load(netlist)`；读档不走这里，见「存档」），把诊断映射成 `Diag`。

```rust
enum NetKey {
    Earth,
    WorldGround,
    ProtoNet { element: Id<Element>, net: u16 },
}

enum LinePart {                  // 线路组的部件局部编号
    Series,                      // Mutual：串联互感网络
    CapFrom, CapTo,              // Mutual：两端电容网络
    Resistor(u16),               // Resistive：第 k 个成员的电阻
}
```

`NetKey` 是网络的稳定键，只由模型决定：每个 `Internal` 网络对应且只对应一个 `ProtoNet` 键，两个全局节点分别是 `Earth` 与 `WorldGround`。没有「多引脚合并」出来的 `Net(Id<Pin>)` 一类键，因为元件之间不再共享节点。它进绑定表：`Earth` 与 `WorldGround` 单独存为 `Binding.earth`/`Binding.ground`，`ProtoNet` 与 `NodeKey` 同名。读档后用它把电学量对回 core 节点。


### 原型的原语组合（首版内容包示例）

下表是首版内容包里各原型的组合方式；除线路行外它是**内容数据**，不是引擎代码——线路的拓扑由引擎固定（见上节「线路原型的电气结构由引擎给出」），只有型号数据与参数来自内容。$n$ 为元件的导体数/相数（线路的 $n$ 不是原型维度，而是线路组的成员数，见下表的线路行与补充），$U_N$ 为该侧额定电压（RMS），常数是首版默认值，写在原型的表达式与数据表里。

| 原型 | 原语组合 | 端口 | 关键参数与换算 |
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
| 居民楼/辅助负荷 | 每相一只 `Source`（`form = Current`，直流通道为空） | 相 ↔ 中性（2 × $n$） | 恒功率电流注入，见「负荷注入」；居民楼的参数与 `load`/`dwelling` 标签由原型给出 |
| 杆塔 | 无（结构元件） | 无电气端口 | 只有地图占地、`MapShape`、塔型/高度参数与架空线挂点（`route_ports`）；没有电气端口与原语、只有挂点；线路的 `route` 用「塔 + 挂点」引用它，三相/多回线路共用一座塔的不同挂点 |
| 显示分组、地图物、分组框 | 无 | — | 纯显示/外观；分组框是派生的，不是对象 |

补充：

- **线路组的长短两种装配。** $n$ 由识别给出、不设上限。`Mutual` 模式用 $n$ 端口 π 型：$\mathbf L$、$\mathbf C$ 的满阵来自线路/电缆型号行的相间耦合系数 $k_x$、$k_c\in[0,1)$（$k=0$ 即解耦），组取成员中的较小者（保守：任一成员声明解耦，整组都按解耦算；组内不同成员用不同型号时也不会因取值不同而挑不出一个数）。记 $D_L = \mathrm{diag}(L_{kk})$、$D_C = \mathrm{diag}(C_{kk})$，则 $\mathbf L = (1-k_x)D_L + k_x\sqrt{D_L}\,\mathbf 1\mathbf 1^\top\sqrt{D_L}$、$\mathbf C^{(e)} = (1-k_c)D_C - k_c\sqrt{D_C}\,\mathbf 1\mathbf 1^\top\sqrt{D_C}$；$(1-k)D$ 正定、$k\sqrt{D}\,\mathbf 1\mathbf 1^\top\sqrt{D}$ 半正定，所以 $k<1$ 时两者都正定（不依赖 $n$ 的大小）。`MutualNetwork` 取 $l_0 = 1$、$\mathbf L_0 = \mathbf L$（H），$\omega$ 取线路额定角频率（首版 $2\pi\cdot50$）；两只 `CapacitorNetwork` 的参考端都接全局地节点，与 `simulation.md` 的「参考端口接地」一致。串联 $\mathbf R$、$\mathbf L$ 与并联 $\mathbf C$ 都随 $\ell$ 缩放，所以 $n=1$ 时的电气模型就是「串联 RL + 两端各一只对地电容」。
- **短线路的纯电阻装配。** 组长度 $\ell$ 低于型号阈值 `mutual_min_km` 时整组按纯电阻处理：每个成员一只 `Resistor`，$R = \max(r_0\ell_k, 10^{-6}\ \Omega)$，不带 $L$、$C$ 与相间耦合。下限保证支路阻抗非零（core 拒绝零阻抗支路）；短线路因此是「接近理想连接的小电阻」，而不是节点合并。
- **分裂导线不展开到子导体。** 分裂数只进型号行的等效单位参数（$r_0$、$x_0$、$c_0$ 与耦合系数），不产生子导体节点；多相耦合只看组成员，不由分裂数生成。
- **变压器默认满秩。** 装配给每侧留漏抗与励磁支路，`MutualNetwork` 的端口电流本身就是状态量；core 世界整份存档，将来若引入带额外未知量的元件，读档同样能原样复原。
- **不生成 `R = 0` 的支路。** 开关与接地开关都用「小电阻 / 大电阻」两档，短线路的电阻有下限，避免结构级重建与零欧环。
- **不使用 `Dynamic` 变体。** 游戏元件全部由 core 的内置变体拼出。这条是硬约束：core 的 `export_state` 不能序列化含 `Dynamic` 的网表，而首版存档直接用 `export_state`。
- **不使用 `Source` 的直流通道。** 首版网络是纯交流的；直流通道块按 core 的跳空判据整块跳过。

### 计划编译与缓存

- 编译单元是 `(Id<Proto>, dims)`：把原型的原语表按维度展开（每个维度位置生成一份原语/网络槽），再把全部表达式拼成一段栈式程序。展开是线性的，不能按维度预分配定长大表。
- 计划缓存放在 `Assembly` 里（`BTreeMap<(Id<Proto>, DimsKey), BuildPlan>`），只随注册表哈希或读取模型时重建；编辑路径只查表与求值。
- 计划里的部件编号 `(prim, sub)` 是存档与绑定表的一部分：只要原型内容不变，编号就稳定；内容哈希变了，旧档被拒绝，不存在「编号漂移」。
- 计划编译失败是内容错误：启动校验应发现绝大多数（端口未绑定、表达式引用不存在），运行期再遇到则报 `ContentError` 并拒绝该批编辑，不 panic。

### 地节点与参考点

- 地节点是 core 网表里的一个普通节点，标为偏好参考节点；它只挂各接地网元件的 $R_g$ 与各 `Mutual` 线路组两端电容网络的参考端。
- 一个岛若含地节点，参考节点就是地节点，节点电压即对地电压。首版里接地网与线路组两端电容都接到地节点，所以凡是有接地网或有长线路的连通片，其电压都有物理参考；既没有接地网、也没有任何长线路的连通片自成浮空岛，core 任选参考点，main 给「无接地」告警，检查器把该片电压标注为相对值。
- `features.md` 的「接地网缺失只是提示、不阻止运行」落在这里：没有接地网元件时，接地网节点照旧合并全部地接端子，但不连地；main 只给告警。

### 装配的增量维护

整体重装 = 全量重编译，代价高，不能用在每次连线上。增量维护按「元件」与「线路组」两种单位：

- 一个元件的全部内部网络只属于它自己，不与别的元件共享 core 节点。重建一个元件 = 删掉它拥有的 core 节点/部件 → 对每个接在它引脚上的线路组成员端，把组在该端的端子（串联网络的该端口或电阻的该端 + 该端电容网络的输入）`disconnect` → 重新分配它的网络节点 → 重新执行它的计划并 `connect` → 把这些线路端子重新 `connect` 到新节点；其它元件与组的 core 句柄不变。
- 线路组单位只拥有自己的部件、不拥有节点。改线路 = 重识别受影响的组：删旧组 → 按新组键建部件 → 把各成员两端的端子接到元件已有的节点上；**不重建元件**。识别结果变化（组成员、组键、$n$ 或 `mode` 变了）走同一条路径：按旧 `UnitBinding` 的键删除、按新键写入，所以「拆组/并组/跨阈值」与「改一条线路」是同一种操作。
- 删除元件先删接在它引脚上的线路（及其组），再删元件单位；删除抽头同样先删接在该抽头上的线路。归属规则只有一条：元件拥有自己的 `ProtoNet` 节点与计划部件，线路组只拥有部件；地节点与接地网节点是全局的，不归任何单位。
- 元件/线路的新增与删除、任意搬移都按上面两条组合；`finish_edits` 只在批末调一次；重写范围同时落在该单位的 `UnitBinding` 上。
- 原型的原语不能跨实例共享（注册表校验的第 7 条），所以「删掉这个单位拥有的 core 对象」就是完整的回收；被重新 `connect` 的线路组端子不改组的 `PartKey`，因此不用重写它的 `UnitBinding`。
- 目标是把「一次连线/一次放元件」的重编译范围限制在一个元件或一个线路组内，而不是全网。

core 句柄可能被复用的风险由「重建后整片重写映射」消除：重建的元件/线路组对应的映射项全部替换，其它映射项不动；core 诊断里的句柄先经反查表转成游戏对象与 `ObjId`，找不到时只保留文本。

### 绑定表

装配在内存里维护四样东西：网络到 `NodeId` 的索引、部件到 `core::ElementId` 的读数索引、线路组（成员、组长度、模式与部件，可由模型重算的派生缓存），以及按元件/线路组归属的**所有权表**（增量重建按它删除旧对象）。读档不重新装配，所以网络、部件与所有权表都要从存档里恢复，统一放在绑定表里；线路组不进存档，读档时由模型重新识别并与绑定表对照：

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
    ProtoNet { element: Id<Element>, net: u16 },   // 元件内部网络（含地接与中性点网络之外的全部网络）
}
enum PartKey {
    Prim { element: Id<Element>, prim: u16, sub: u16 },
    LineGroupPart { group: Id<Line>, part: LinePart },   // LinePart 见「装配顺序」
}
```

- 键只由模型与原型局部编号决定，与 core 槽位无关；`NodeId`/`core::ElementId` 才是 core 槽位下标，读档后原样使用。
- `UnitKey::LineGroup` 的键是组内最小的 `Id<Line>`：组成员由模型重新识别得到，键随成员集合变化（删掉最小的成员就会换键），所以拆分/合并/改成员都表现为「删旧键、写新键」。
- 线路组单位的 `nodes` 恒为空：组的端子都接在元件侧的节点上（组不拥有节点）；`parts` 在 `Mutual` 模式下恒为 3 条，在 `Resistive` 模式下等于成员数。
- `NodeKey::ProtoNet` 是元件内部网络（母线网络、变压器内部节点、中性点等）的键；**每个 `Internal` 网络槽都必有一个节点**，`WorldGround`/`Earth` 槽不产生自己的节点、分别映射到 `Binding.ground`/`Binding.earth`。读档不需要解释它的语义，只要所有权表完整，增量重建就能按原样删掉再建。
- **校验**：逐条检查句柄在界内且槽位占用、节点确实是节点、元件确实是元件；每个单位的节点/部件都按原型与模型可重算（端口顺序、原语数、内部网络数与特殊网络槽；只算模型侧集合，不创建 core 对象），且每个 `PartKey` 的每个端子都指向存在的节点或 `None`；每个元件/线路组都有一条 `UnitBinding`（允许空），但**不要求**它覆盖别的单位拥有的节点。线路组另按模型重识别一次，组键（= 组内最小 `Id<Line>`）、成员集合、$n$、模式与端子表都必须逐项对上。任何一条不符都视为「模型与 core 世界不一致」，整次读档失败（事务性）。
- **维护**：元件/线路组的增量重建只重写该单位的 `UnitBinding`，其它单位不动；元件重建时被重新 `connect` 的线路组端子只改 core 网表，不改 `Binding`。`world.compact()` 返回 `Remap`，按它重写 `Binding` 里的全部 `NodeId`/`core::ElementId`（含 `earth`/`ground`）。
- 绑定表只存句柄与局部编号，不存参数：电气参数以 core 网表为准；main 的 `WorldModel` 存玩家可见的参数与状态，每次编辑同时写两边。

### 开关为什么不是拓扑编辑

`ccineud-core` 的「理想开关」用拓扑编辑实现（`connect` / `disconnect` / 增删元件），代价是结构级重建：符号分解、数值分解、`Hy` 全部重做，大网一次代价很高。分合闸在游戏里是高频操作，不能每次都全量重算。所以：

- 开关、隔离开关、接地开关都是「小电阻/大电阻」两档的普通电阻，分合只改 `R`，失效等级是**数值级**：只重做所在块的数值分解，符号分解与编号不动。
- 代价是合闸有微小的接触电阻压降与损耗（2e-4 Ω 在 1000 A 下压降 0.2 V、损耗 200 W），分闸有极小泄漏（1e9 Ω 在 220 kV 下约 0.2 mA）。首版接受这两个代价。
- 好处是没有零阻抗回路的新触发面：任意合闸组合都不会让 core 报结构错误；接地开关合在带电线路上会得到巨大的电流与告警，而不是编译失败。
- 这条规则不是引擎对「开关」的识别，而是内容写出来的：原型的 `R` 表达式使用状态槽，`Select(closed, 2e-4, 1e9)`；引擎只做「状态变化 → 重算 → `modify_element`」。

### 维护与整理

- 删除留下的空洞不主动整理：core 的槽位空洞不影响正确性，只影响快照数组的稀疏度，而 main 通过自己的映射读取，不依赖稠密下标。空洞比例超过 1/4 时（不足 1/4 不触发），在暂停状态下、没有待提交编辑时调 `world.compact()`（它会整体重编译，不要放在运行中的 tick 里），按返回的 `Remap` 重写 `Assembly` 与 `Binding` 里的 core 句柄；模型 id 不变，渲染无感。
- `world.load` 只在新建世界时调用；读档走 `World::restore`，运行期一律用编辑方法 + `finish_edits`。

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

- 会话内没有主侧的 core 配置镜像：唯一的 `core::Config` 由 `GameWorld.sim.core` 持有（`World::config()`），main 不另存副本，只在 `NewWorld` 时把模板交给 `World::new`。产品路径不在运行期改它；testkit 的受控注入也只改运行时求解参数（见「与 testkit 的分工」）。
- 新会话的初始配置来自 `GameConfig.default_sim`（一个 `core::Config`）：main 以 `core::Config::default()` 为底，在一处覆盖游戏默认值（`step_levels = [0.1, 0.05, 0.025, 0.0125]`、`omega_ref = 2π·50` 等）；`NewWorld` 把 `init` 归一化为空方案并校验，失败则不建会话。
- `omega_ref` 是 `Config` 的字段（`State.omega` 的初值），不是 `init` 的一部分；`init` 首版恒为空。`event_capacity` 用 core 默认值，main 不使用 core 事件表。
- 配置随 `core::World::export_state()` 的 blob 保存，读档由 `World::restore(blob)` 整份还原；main 既不单独编码配置，也不在 `GameSession` 里保留第二份。
- **仿真刻恒为 0.1 s。** 一个仿真刻 = `core::World::advance_for(0.1)`；core 内部可以退到更小的步长档位，但游戏时间与显示节拍以 0.1 s 为单位。
- **流速是「每个墙钟秒跑多少个仿真刻」**：0 → 不推进，1× → 10，10× → 100，60× → 600，600× → 6000。main 每 tick 用 `MainCtx.dt` 累加墙钟，按流速算出应跑的刻数，受预算限制（见下）。`speed = 0` 与 `paused` 的区别：前者仍允许编辑与存档、`SimStatus.speed` 为 0；后者改 `paused` 标志。
- **预算与降速。** 每个 `step` 最多用 6 ms 跑仿真刻（tick 总预算 8 ms，剩余留给消息与渲染节拍），单次上限 512 刻（只防病态情况长时间占用）。跑不完就少跑：`achieved_speed` 下降并随 `SimStatus` 上报，渲染显示「实际流速」。
- **暂停**只停止推进：编辑、开关、分接头、参数查看、存档照常；`sim_time` 不动。
- 时间只影响运行，不影响建造：建造即时完成，不消耗时间。

### 一个 tick 的顺序

`GameMode::Loading` 的 tick 只跑第 1 步（收消息）、第 2 步（存储完成事件）与第 9 步（发 `Busy`/`SessionState`），其中第 3 步只做一份构造工作；第 4–8 步跳过。其余状态的 tick 走完整流程：

```
step(ctx):
  1. 收消息：把 `MainCtx.messages` 全部拷进 `link.inbox`（lib 在回调结束后清空入站切片，main 必须自己持有积压），按优先级与预算消费；未消费的留到下 tick
  2. 处理存储完成事件（读档完成 → 进入 `Loading` 并开始分阶段构造；写档完成 → 回执）
  3. 应用命令批与运行操作：
       - 命令：校验 → 写模型 → 记墓碑/地块撤销项 → 标脏（结构/数值/布局/地图）→ 装配增量 → finish_edits；布局脏重算受影响引脚的 `Pin.map`（元件移动/旋转/改参数）
       - 运行操作：写状态槽 → 重算该元件的数值表达式 → modify_element → 标脏（值有变化时模型版本 +1）
       - 批末：只要模型有改动（含状态槽写入）就发模型增量（`version` 已 +1）；`finish_edits` 成功且结构变化时再重建显示表与统计口径并随增量发 `Table`；失败时保留旧表、只发 `Ack` + `Diag`
  4. 若上一刻求解失败或 core 结构待修复，且本批编辑成功：清失败、重试一次推进
  5. 时间控制：按 dt 与流速决定本 tick 跑几个仿真刻（core 处于编辑中时本批跑 0 刻）
  6. 每个仿真刻：
       a. 刷新到期的注入（按需，见「负荷注入」）
       b. advance_for(0.1)；失败则暂停并把诊断转成告警
       c. 每 10 刻取一次统计样本（历史曲线）
  7. 地形：按本 tick 的 `TerrainRequest` 更新加载集，用剩余预算生成缺失区块、就地应用 `ChunkEdit`、淘汰超时区块并回 `Terrain`；地形缓存不参与装配与推进
  8. 采样显示值：距上次快照 ≥ 100 ms 墙钟（或刚提交过结构编辑）→ 抽取 SceneValues、判定告警、发 Snapshot
  9. 发 SimStatus（有变化时）、Alarms（有变化时）、Stats（每秒）、Log、Objectives
```

要点：

- **消息积压由 main 持有。** `link.inbox` 是 `VecDeque<Inbound>`：`SessionCmd`/`StorageCmd`/`Ready`/`SaveUi`/`Quit` 先于编辑批处理，`Cmd`/`Ops` 整批原子（不拆开跨 tick）；`TerrainRequest` 是幂等的视口请求，只保留最新一条（旧的丢弃，不影响结果）。其余消息每 tick 按「条数预算 + 剩余 tick 预算」消费，超出部分顺延到下一 tick：不丢、不改顺序，`Ack` 在对应批被处理的那一 tick 发出。`Quit`/`Flow::Exit` 之后不再消费。
- **编辑先于推进。** 同一 tick 里先提交编辑再推进，玩家看到的是「改完就生效」；core 的 `finish_edits` 是唯一提交点。
- **地形只吃剩余预算。** 地形生成排在仿真之后，只使用本 tick 的剩余预算；生成不完整时下一 tick 继续，不推迟仿真、也不阻塞命令。
- **采样与推进解耦。** 快照按墙钟 10 Hz 取，不随流速变化（600× 时也是 10 Hz）。
- **一 tick 内不做全量扫描。** 显示值抽取与告警判定都按显示表与规则表做线性扫描（与显示对象数、规则数成正比，不做网络遍历）。

### 推进与失败

- core 的 `advance_for` 返回 `StepReport` 或诊断。被拒步由 core 内部重试；main 只关心最终结果与警告。
- 失败（重试到底仍不收敛、出现非有限值）时：会话 `solver = Failed`，时间停住，诊断转成错误告警高亮问题对象，`SimStatus` 带失败标志。玩家可以继续编辑/操作；每次成功的编辑批之后 main 自动重试一次 `advance_for(0.1)`，成功则恢复运行。
- `finish_edits` 被拒是**结构错误**，不是求解失败：`solver = CoreInvalid(diag)`，core 仍处「编辑中」，`advance` 会返回 `EditsPending`，所以本 tick 的推进刻数为 0；模型与 core 都保留这批编辑，玩家继续修改，下一次 `finish_edits` 成功即恢复。此时存档不可用（`export_state` 返回 `EditsPending`），界面要明确提示「先修复结构再存档」，而不是显示成求解失败。
- 求解失败不影响存档与撤销：状态停在最后一个被接受的刻，编辑与撤销都照常。

### 隐式欧拉窗口

core 只在「事件替换」之后自动切一段隐式欧拉，用来压掉拓扑突变后的梯形法振铃；main 的开关操作是数值级编辑、不是 core 事件，所以需要 main 主动请求：

- **首选接口**：core 提供显式入口（如 `World::set_scheme_window(Scheme::ImplicitEuler, 0.5)`），main 在每次状态变化导致数值突变（开关/接地开关/投切）后调用。
- **过渡手段**（core 提供该入口之前）：在操作时刻往 core 事件表里塞一条「把该原语换成同参数数据」的事件。core 应用它时会按 `modify_element` 分级判为「无」，但会切隐式欧拉窗口；事件只用于触发格式切换，不改变网表。
- 窗口时长取 0.5 s（5 个仿真刻），可按电压等级配置。

### 负荷注入

负荷按 `features.md` 的「恒功率」处理，但**不做界面元件**。这是 main 里唯一的反馈回路，做成注册表里的闭集行为 `Behavior::Injection`（定义见「原语与构建计划」）。

- 每个负荷原型在计划里声明一组注入原语（首版是每相一只 `Source`，`form = Current`，直流通道为空）；注入的 P/Q 由参数与负荷水平表达式给出，表达式用 `Global(LoadLevel)` 读取 `RunState.load_level`，由 `SetLoadLevel` 改变后下一批刷新生效。
- 刷新公式与现在一致：`S_k = (P + jQ)/n`；`U_k` 取上一次接受步的节点交流包络（峰值复相量）；`I_k = 2·conj(S_k)/conj(U_k)`；注入网络为正，负荷取负。写回该 `Source` 的交流源值为 `Complex(Const(Re(I_k)), Const(Im(I_k)))`、`dc = None`——**不能写 `Const` 单值**：core 的 `Const(f64)` 在交流通道只有实部，会把负荷的无功分量静默丢掉。换波形变体只改右端源值，`modify_element` 的失效等级必须仍是右端级；用一条黄金用例（给定电压相量与 S = P + jQ）断言注入电流的实部/虚部与功率因数。
- 刷新时机：请求功率变化超过 0.5%、上次电压变化超过 5%、开关/拓扑提交之后、或每 50 个仿真刻（5 s）无条件刷一次。
- 刷新预算：每 tick 最多 256 次 `modify_element`，其余按元件/原语轮转，跨 tick 分摊；大网与高流速下注入会滞后几刻，表现为负荷功率慢几拍跟随电压，不产生错误解。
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

- 行集合由「原型声明的 `display = true` 度量 × 实例」「端口通用度量 × 端口/抽头」「系统汇总」生成；规则专用的度量（`display = false`）不产生行。表是 `proto` 类型：`Subject` 里的对象一律是 `ObjId`，`metric` 是注册表下标。
- main 另外保存一份与行对齐的内部取值索引（`SceneCache.rows`：每行的句柄、部件/网络局部编号与取值入口），建表时一次算出；快照抽取只走这份索引，不逐行查编号。`SceneCache` 由 `GameWorld.sim` 持有，结构提交成功时整体重建，失败时保留旧的表与索引。
- 行集合只在结构变化且 `finish_edits` 成功后重建；失败时保留旧表（见「提交与重建」）。渲染拿到表后建立 `subject -> 行区间` 的索引，快照只是一段与行对齐的 `f32`。
- 取值为 `Vec<f32>`，顺序 = 行顺序；单位由注册表的 `UnitDef` 固定，数值一律非 NaN（无意义时写 0 并在告警里说明）。交流量由 core 的峰值复相量换算成 RMS：$U_{\rm rms} = |U|/\sqrt2$、$I_{\rm rms} = |I|/\sqrt2$，功率 $P = \tfrac12\mathrm{Re}(UI^\ast)$。
- 首版内容包声明的量：

| 量 | 对象 | 来源 |
|:--|:--|:--|
| 电压（RMS kV、偏差 %、相角 deg） | 引脚、母线抽头 | 节点交流包络 |
| 电流（RMS A） | 引脚、端子、线路 | 组电流（`Mutual` 组取所属组串联网络的端口电流，`Resistive` 组取该成员电阻的支路电流） |
| 有功/无功（MW/Mvar）与负载率（%） | 元件、线路 | 组电流 × 电压，或快照列 |
| 机组功角、转速、出力/无功 | 发电机原型 | 快照列 $\delta,\Omega,P_e,Q_e$ |
| 负荷实际功率与取电比例 | 负荷原型 | 注入电流 × 电压 |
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
- **聚合**：每个对象最多一条「最高级别」告警行显示在对象上；完整列表按级别与时间排序。数千负荷同时失电时不逐栋发告警——按原型聚合成一条「未取电 N 户」。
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
    Place { proto: Id<Proto>, preset: u16,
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
    DrawLine { a: ObjId, b: ObjId, proto: Id<Proto>, conductor: ConductorType,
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
- **没有「放置某种元件」的命令**：`Place` 只带原型、预设、维度、参数与两个视图的位置；角色与合法性由原型决定。元件与地图物走同一条命令，线路走 `DrawLine`；结构元件（杆塔）也是 `Place`，只是没有单线图位置。
- **杆塔没有专用命令**：放置、移动、旋转、改参数、删除分别走 `Place`/`MoveMap`/`SetParams`/`Remove`；把塔挂到线路上是 `SetLineRoute`，每条线路要指明挂在哪个挂点。`Remove` 一座被线路引用的塔不会删除线路，只把这些线路 `route` 里的该节点摘掉（模型引用清理），撤销时塔与线路一起恢复。
- **线路路由**：`DrawLine` 与 `SetLineRoute` 里的 `RouteNodeRef` 按 a → b 排列；`Tower` 引用已经存在的结构元件并带挂点下标，`Waypoint` 是无杆塔的拐点。删除线路不删除杆塔（塔是普通元件）；自动立塔的塔由工具在不再被引用时另行删除。
- **编号先换成句柄**：main 收到一批命令后先逐条把 `ObjId` 经 `WorldModel.objects` 换成内部句柄，再做校验与应用；编号查不到或类型不符（例如拿元件编号当地图物用）就是该条命令失败。
- **地图接线与单线图接线是同一条命令。** `DrawLine` 不携带视图信息；main 只按引脚与元件规则校验，不看两端是否有地图锚点。`Pin.map` 为空只影响地图交互，不影响电气合法性；渲染在本地按当前视图的锚点做吸附与预览。
- **校验只在 main，且由注册表驱动**：对象存在、角色匹配、地块不重叠、地块放置闸门（`TilePlace`，按原型标签）与放置谓词（地块标签/坡度/占用）、维度与参数在 schema 范围内、端口存在、抽头网络存在、线路两端是不同元件的不同引脚、抽头只能建在原型声明的网络上、结构元件没有电气端口与原语且只有地图放置、地图物没有单线图位置、`route` 里的塔存在且是结构元件、`route_port` 是它的挂点下标（否则 `BadRoutePort`）、同一条线路里同一座塔不重复、`SetMapEdit` 的 `set`/`clear` 下标在 `0..TILES_PER_CHUNK` 内且 `set` 的地块类型存在。电气合理性一律不查；挂点是否已被别的线路占用也不查。元件的 `Place` 必须带地图矩形；有电气端口的元件必须带单线图位置；`PlaceRules.rotate = false` 的原型只接受 `rot = 0`（否则 `RotationInvalid`）；`SetParams` 只接受元件（线路用 `SetLineParams`，否则 `RoleMismatch`），`SetState` 只接受带该状态槽的元件；`MoveMap`/`MoveDiagram` 直接写放置，`MoveDiagram` 按原型端口布局重算 `Pin.frame`，两者都重算该元件全部引脚的 `Pin.map` 与引用它的线路几何。
- **铺地是增量补丁。** `SetMapEdit.edit` 是 `ChunkEditPatch`：`set` 写覆盖、`clear` 删除覆盖（回到生成值）；同一格同时出现在两者时先 `clear` 后 `set`，`set` 生效。main 把补丁合并进 `TileMap.edits[chunk]`，结果为空时删除该块条目。撤销记录被 `set`/`clear` 触及格子的旧值（`UndoItem::Tiles`）。
- **删除的连带范围**：`Remove` 一个元件会先删除接在它引脚上的全部线路（以及它的抽头）；`RemoveTap` 会先删除接在该抽头上的线路。撤销时元件、引脚、抽头、线路一起恢复。
- **剪贴板是两个视图的拥有所有权快照。** `CopySelection` 把选中的元件/线路/地图物/显示分组按原样拷成 `ClipObject` 列表（原型、预设、维度、参数、状态、两个视图的位置、`group`、线路两端的成员下标与路由里的塔成员下标、分组成员下标），**不含 `ObjId` 与槽位句柄**；`GameSession.clipboard` 只保存这份快照，`NewWorld`/`Load`/`BackToMenu` 清空；空选择把剪贴板清空并成功返回（不报错）。`Paste` 以快照的包围盒最小角为锚点，把有单线图位置的对象整体平移到 `at`、有地图位置的对象平移到 `at_map`，然后按普通 `Place`/`DrawLine` 逐条校验并注册（新 `ObjId`、新槽位）；成员里的线路若另一端不在选择内则**跳过该线路**（不整批失败），同一 `group_id` 沿用原值。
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

## 组合根、模式与会话

### `Game` 与 `GameMode`

main 侧实现 lib `MainHandler` 的唯一类型叫 `Game`，它是整个 main crate 的组合根：从 `ContentSource` 取得注册表、维护 `GameConfig`（`last_speed`/`last_map` 从设置刷新，`default_sim` 是构造期模板）、维护跨会话单调的编号高水位，并持有当前 `GameMode`。它不把注册表或配置作为构造参数接收，也不在 `Playing` 之外持有世界。

```rust
struct Game {
    build: BuildInfo,                 // 协议版本、构建号，进 Welcome
    content: Box<dyn ContentSource>,  // 唯一内容来源
    config: GameConfig,               // 游戏级配置；last_speed/last_map 来自 settings，default_sim 是构造期模板
    mode: GameMode,                   // 见下
    ids: NextObj,                     // 跨会话单调的 ObjId 高水位
    link: LinkState,                  // 序号、待 Ack、出站队列与入站积压 `inbox`
    pending: PendingStorage,          // 已提交、尚未完成的存储请求
}

enum GameMode {
    Boot { registry: Registry },                       // 已完成加载与校验，等握手
    Menu { registry: Registry },                       // 主菜单：有注册表，没有世界
    Loading { job: LoadingJob, registry: Registry },    // 正在构造会话（新建或读档），每 tick 一份工作
    Playing { session: GameSession, slot: Option<SaveSlot> },
    Fatal { error: BootError },
}

struct LoadingJob {
    phase: BusyPhase,                                 // GenerateWorld / Assemble / Load
    progress: f32,                                    // 0..1，单调不减
    work: LoadingWork,
}
enum LoadingWork {
    NewWorld { map: Id<MapPreset>, seed: u64, id_base: u64, config: core::Config,
               model: Box<WorldModel>, startup: StartupPlan, cursor: u32, assembled: bool },
    Load { bytes: Vec<u8>, stage: LoadStage, slot: SaveSlot, id_base: u64,
           decoded: Option<Box<DecodedSave>> },
}
struct DecodedSave { model: WorldModel, run: RunState, binding: Binding,
                     core_state: Vec<u8>, ui_blob: Vec<u8> }
enum LoadStage { Header, WorldModel, Restore, BindCheck }

struct GameConfig {
    default_sim: core::Config,        // 新会话的配置模板；不进 settings，可由 GameEnv 注入
    last_speed: u16,                  // 上次流速，来自 settings
    last_map: Id<MapPreset>,            // 上次场景预设，来自 settings
}
```

- `Game::new()` 使用内置内容与默认配置；`Game::with_env(GameEnv)` 供工具、测试与将来的外部内容包使用。两者都先 `ContentSource::load`、再调用 main 的启动校验；失败进入 `Fatal`，不 panic，也不进入菜单。
- `GameMode` 的不变量：`Boot`/`Menu`/`Loading` 恰有注册表、没有 `GameSession`（`Loading` 的构造产物在 `job` 里，不是会话）；`Playing` 恰有一个会话、没有独立注册表；`Fatal` 两者都没有。退出到主菜单时注册表从会话移回 `Menu`，`ObjId` 高水位留在 `Game`，所以下一局不会复用上一局的编号。
- `SessionState` 是线协议上的八值枚举，由 `GameMode` 与 `RunState` 派生：`Boot → Boot`、`Menu → Menu`、`Loading → Loading`、`Fatal → Fatal`；`Playing` 按固定优先级取 `CoreInvalid > Failed > Paused > Running`——`solver == CoreInvalid` 时报 `CoreInvalid`，否则 `Failed` 时报 `Failed`，否则 `paused` 时报 `Paused`，否则 `Running`。

### `ContentSource` 与内容刷新

```rust
trait ContentSource {
    fn stamp(&self) -> ContentStamp;                    // schema + content 哈希，便宜且确定
    fn load(&self) -> Result<Registry, ContentError>;   // 只产数据；语义校验由 main 做
}
struct ContentStamp { schema: u16, content: u64 }
struct GameEnv {                  // 工具/测试/未来外部内容包的注入面
    content: Box<dyn ContentSource>,
    config: GameConfig,
    build: BuildInfo,
}
```

| 阶段 | 行为 |
|:--|:--|
| 启动 | `load` + `Registry::validate`；失败 `Fatal`。校验通过后注册表随 `GameMode::Boot` 持有 |
| `Menu` | 每 tick 检查 `stamp()`（实现可节流）。变化时重新 `load + validate`；成功则替换菜单里的注册表并重发 `RegistryMeta`；失败 `Fatal` |
| `Loading`/`Playing` | 不检查、不换注册表（`Loading` 用受理时的那份构造会话）。内容在游戏中被外部改动时，退出到主菜单后按 `Menu` 规则刷新 |

- `RegistryMeta` 不是「连接后只发一次」：启动发一次，之后只在 `Menu` 中注册表变化时重发；`Loading`/`Playing` 中永远不发（`Loading` 用受理时的注册表构造会话）。渲染把它当作整体替换，清空旧的注册表派生缓存；此时没有世界，所以不需要重建镜像。
- `Welcome` 只带协议版本、会话号与构建号；schema/content 由 `RegistryMeta` 携带，避免内容刷新后 `Welcome` 里的标识过期。
- 同一份 `RegistryMeta` 之后建立的世界，其 `WorldFull/Table/Snapshot` 必须来自同一注册表；每个 `GameSession` 建立时都检查这一点。

### `GameSession` 与配置归属

```rust
struct GameSession {
    world: GameWorld,
    registry: Registry,               // 本会话恒定；存档头的 schema/content 来源
    clipboard: Clipboard,             // 复制/粘贴的临时对象；运行期状态，不进存档
}
struct GameWorld {
    model: WorldModel,
    terrain: TerrainCache,            // 区块缓存与加载队列；派生，不进存档
    sim: Simulator,
    run: RunState,                    // 原 Session：时钟、运行状态、撤销栈、告警、历史与统计
    ui_blob: Vec<u8>,
}
struct Simulator {
    core: core::World,                // 持有本会话唯一的 core::Config
    assembly: Assembly,
    binding: Binding,
    scene: SceneCache,                // 显示表与取值索引；结构提交后重建，不进存档
}
```

- 一个 `GameSession` 对应一次「主菜单新建/读档 → 退出回到主菜单」。`GameSession` 只在 `GameMode::Playing` 中存在；主菜单不保留世界，也不保留上一局会话。
- 会话内 `registry` 不可变；仿真配置由 `world.sim.core` 持有，产品路径不在运行期改它。只有 testkit 的显式注入会通过 `World::set_config` 改运行时可调项（`atol`/`rtol`/`max_iter`/`max_attempts`/`implicit_euler_window`/`omega_update_interval`/`h_mode`/`event_capacity`）；`step_levels`、`omega_ref` 与 `init` 是构造期字段，注入时不能改。运行期只通过命令与运行操作修改 `WorldModel`、`TerrainCache`、`Simulator` 与 `RunState`。
- `Playing { slot }` 记录会话绑定的存档槽：读档时为读入的槽，手动保存成功后更新为该槽，新游戏为 `None`。`slot` 不进存档；退出时写 `slot`，没有绑定则写 `save.auto`。
- 世界与注册表同生共死（配置在 world 的 core 里），从类型上保证「一个世界只被一份注册表与一份配置解释」；建会话失败（新世界参数非法、配置非法、读档失败）时注册表留在主菜单，当前状态完全不动。
- 读档解码产物就是 `GameWorld`：core 的 `StateBlob` 自带配置，成功后才把注册表移入新的 `GameSession`，不再有单独的 `SessionParts`。

### 主菜单、进入游戏与退出

- 启动：首个 tick 发 `Welcome`；收到 `Ready` 后发 `RegistryMeta`，随后进入 `Menu` 并发 `SessionState::Menu`。主菜单没有 `WorldFull/Table/Snapshot`；渲染收到 `SessionState::Menu` 时清空世界镜像。
- 主菜单接受 `NewWorld` 与 `Load`，受理后进入 `Loading`（`GameMode::Loading`），每 tick 做一份有界工作并发 `Busy { phase, progress }`；**构造在 `Loading` 中分 tick 完成**，完成那一 tick 才建立 `GameSession` 并进入 `Playing`：
  - `NewWorld`（受理时完成廉价校验）：校验 `map` 是存在的 `Id<MapPreset>`；clone `GameConfig.default_sim`，把 `init` 归一化为空方案并校验（失败即拒绝、不进 `Loading`）；确定 `id_base = Game.ids` 与 `seed`（`Seed(s)` 用 `s`，`Uniform` 用 0），用 `mapgen::build_startup_scene` 生成 `StartupPlan`（这一步是纯函数，可能较慢，仍在一个 tick 内完成）；随后每个 tick 按“精确对象 → 程序化对象 → 连线”的顺序注册一批起始对象（与 `Place`/`DrawLine` 相同的校验与模型注册，发号顺序固定、不写撤销栈），最后整体装配；`slot = None`；
  - `Load`（受理时发起 `Storage::read`）：Read 完成事件在 `Menu` 到齐后校验头部并进入 `Loading`；`Loading` 的每个 tick 依次推进 `Header → WorldModel → Restore → BindCheck` 四个阶段（解码、`World::restore`、绑定校验与 `Assembly` 重建），阶段间不重入；成功后注册表移入新会话，`slot = Some(slot)`；
  - 完成 tick 先发最后一条 `Busy { progress: 1 }`，再发 `WorldFull + Table + Snapshot`（读档再发 `RestoreUi`）并进入 `Playing`；失败则回 `Menu`（`Load` 失败另回 `StorageResult::Load { result: Err }`），注册表留在主菜单手里，当前状态不动。
- `Loading` 中只接受 `Quit`（放弃构造并退出程序）、`SaveUi` 与重复的 `Ready`（幂等）；`Cmd`/`Ops` 以 `NotInPlaying` 拒绝，其余会话/存储/地形/重同步命令以 `InvalidTransition` 拒绝，`BackToMenu` 不可用（构造有界，首版不提供取消）。`Loading` 的最后一个阶段（整体装配或 `World::restore` + 绑定校验）可能让该 tick 超预算，这是唯一允许的例外，`Busy` 在该阶段报 `Assemble`/`Load` 并停在 0.9 左右。
- `NewWorld` 与 `Load` 只在 `Menu` 接受；`Loading`/`Playing` 中发送按非法迁移拒绝，当前状态不变。要换游戏必须先 `BackToMenu`。
- `BackToMenu` 只在 `Playing` 接受：先按当前会话编码并提交到绑定槽或 `save.auto`，然后销毁 `GameSession`、把注册表移回 `Menu`、发 `SessionState::Menu`。保存失败（`EditsPending`、存储错误）只记日志/诊断，仍然回主菜单，会话不保留。
- `Quit` 只在 `Menu` 与 `Loading` 接受；`Playing` 中拒绝。游戏内只有「退出到主菜单」，程序退出是主菜单的动作。退出时已提交的写由存储层完成，未完成的读/列表丢弃。
- 退出写档的完成事件在主菜单到达；`Game` 用 `PendingStorage` 继续对账，失败只记日志，不会把已经销毁的会话重新建出来。

## 只读世界视图（mod API）

`GameWorld` 是状态根，也是引擎对外的**唯一产品只读访问面**（`testkit` 的 `model()`/`core()` 原始借用是测试专用例外）：集成测试的 oracle 与将来的 mod API 都只经这套 getter 读世界，**不再有 `ModelView` 这类归一化投影**。投影会引入第二份字段布局，模型每改一处就要同步两处，mod 拿到的也不是活数据；getter 直接借用 `GameWorld` 里的活结构。

### 原则

- **只读。** 全部 `&self`、返回借用；不提供 `&mut GameWorld`，也不返回可写句柄。改世界的唯一入口仍是命令批与运行操作，确定性、撤销栈与模型增量因此不会被绕开；mod 将来的写入路径也只能是「发命令」，不是直接改模型。
- **不分配、不排序、不 panic。** 迭代按槽位下标升序（`Slab` 天然如此）或按 `ObjId`/`ChunkKey` 升序；不建临时 `Vec`、不按内容排序、不做哈希遍历；越界与空槽返回 `None` 或空迭代器。需要内容序的调用方自己排。
- **借用期限。** 返回值与 `&GameWorld` 同寿，下一次 `&mut GameWorld`（下一条命令批、下一 tick）后失效；与 `core::World::netlist()` 的约定一致，跨 tick 使用要自己拷贝。
- **稳定契约。** 这些类型与 getter 是公开 API：只加字段与方法，不删、不改已有语义。新增元件、地块、建筑或地图物种类不需要新 getter——种类是注册表数据，getter 只回 `Id<Proto>`、`Id<Tile>`、`Id<Metric>` 这类下标。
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
    fn session(&self) -> Option<&GameSession>;   // 仅 Playing
    fn registry(&self) -> Option<&Registry>;     // Boot/Menu/Playing；Fatal 为 None
    fn mode(&self) -> GameModeView;
    fn id_high_water(&self) -> u64;              // 跨会话的 `ObjId` 高水位 `Game.ids`
}
```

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

## 存档与设置

### 存档内容

存档由 `GameSession` 编码：`GameSession::to_bytes(&self) -> Result<Vec<u8>, SaveError>` 把世界与运行状态一起写成字节；core 的配置在 `Simulator.core` 的 `StateBlob` 内，main 不单独编码。读档在 `Loading` 中分阶段校验并解码出 `GameWorld`（见「读档流程」），成功后才把注册表移入新的 `GameSession`，失败时注册表仍留在主菜单手里。没有为存档另设镜像结构；注册表只写标识（schema/content），不写内容本身。

```rust
struct GameSession {
    world: GameWorld,
    registry: Registry,              // Boot/Menu/Loading 中由 Game 持有；进入 Playing 后移到这里
    clipboard: Clipboard,            // 运行期状态，不进存档；NewWorld/Load/BackToMenu 清空
}
struct GameWorld {                   // 状态根：世界状态的主体
    model: WorldModel,               // 地图（种子、MapSpec 与 ChunkEdit）、元件、线路、地图物、引脚、显示分组与模型版本
    terrain: TerrainCache,           // 区块缓存与加载队列；派生数据，不进存档
    sim: Simulator,                  // core::World（含配置）、装配映射、绑定表
    run: RunState,                   // 时钟、流速、暂停、负荷水平、目标、撤销栈、告警、历史与统计
    ui_blob: Vec<u8>,                // 渲染的 UI 状态，main 只存放与回发
}
struct Simulator {
    core: core::World,
    assembly: Assembly,              // 网络/部件读数索引、线路组与反查表；读档时从 Binding 重建
    binding: Binding,
    scene: SceneCache,               // 显示表 + 取值索引；读档后重建，不进存档
}
```

字节流按固定顺序写成（无外层结构）：

```
magic | version | proto | schema | content
| WorldModel | RunState | Binding | core_len + core_state
| ui_len + ui_blob | digest
```

- **字段顺序固定。** 每段按声明顺序写，容器按槽位/索引升序写，不依赖哈希遍历；同一状态重复保存得到相同字节。`digest` 覆盖它之前的全部字节，用于防损坏。
- **`WorldModel` 直接编码。** 每个竞技场按槽位顺序写占用标记与对象载荷（含元件解析后的挂点几何与引脚地图锚点——读档不重新求值内容表达式）；地图写 `TileMap` 的 `MapSpec`（完整地形定义）、`seed`（在 `WorldModel.seed`）、`ChunkEdit` 稀疏覆盖与 `edit_epoch`，不写区块缓存；`StartupScene` 不写，起始场景生成的建筑、装饰与线路是普通对象，随竞技场照常编码。`Slot.obj` 不写，`WorldModel.next_obj` 与 `WorldModel.objects` 也不写。读档时按「竞技场类型顺序 + 槽位升序」从 `id_base` 起重新发号，重建反查索引，结束后 `next_obj = id_base + 读入对象数`；`id_base` 由 `Game.ids` 传入当前实例的高水位，保证读档后不会重新使用本实例已经用过的编号。
- **区块缓存不进存档。** `TerrainCache`（已加载区块、队列、最近使用时间）是 `(MapSpec, seed, ChunkEdit)` 的派生缓存，读档后按需重建；存档里没有整块地形、没有调色板、也没有生成装饰表。世界重新打开时地形生成结果与存档前逐位相同，玩家改动由 `ChunkEdit` 恢复。
- **`Simulator` 只编码世界侧。** `Binding` 按 `UnitKey`、`NodeKey`、`PartKey` 的稳定顺序写；core 世界调 `sim.core.export_state()` 得到 `StateBlob`，整份写进 `core_state`，main 不翻译、不裁剪。配置在 `StateBlob` 内部（`version | digest | config | netlist | events | state`），main 既不读它的字段，也不另写一段；`World::restore(blob)` 从同一份 blob 还原配置、网表与状态。
- **`RunState` 只写持久字段。** `mode`、`start_of_day`、`sim_time`、`speed`、`paused`、`load_level`、已完成的目标等写入；`wall_acc`、`achieved_speed`、`solver`、`undo`、`alarms`、`history`、`stats` 都是运行期状态，不写，读档后按默认值重建。`SceneCache` 与 `clipboard` 同样不进存档。
- **`ui_blob` 直接写。** 渲染编码、main 不解释；读档后原样回发。
- **注册表标识在头部。** `schema` 与 `content` 由 `session.registry` 写入；读档时逐项与主菜单当前注册表比较，不符整体拒绝。原型以 `Id<Proto>` 直接编码：内容哈希不符时整档拒绝，所以同一份可接受的存档里 `Id<Proto>` 与原对象一一对应，不再另存原型键表。
- **编号不进存档。** `ObjId` 只服务 main 与渲染之间的同步，读档后按「对象编号」一节的规则重新发号，再发 `WorldFull`。
- **存档不含显示表、告警、历史与装配缓存。** 绑定表只保存推导结果对到 core 的句柄；网络、线路组（由模型重新识别）、`SceneCache`、告警表、历史缓冲、统计缓存、撤销栈与剪贴板在读档时由模型与绑定表重建。

### 保存与还原

- **保存**：先把本 tick 的编辑批提交完（`to_bytes` 要求没有待提交编辑，否则以 `EditsPending` 失败），再把渲染随 `StorageCmd::Save` 发来的 `ui_blob` 放进 `GameWorld.ui_blob`，调用 `session.to_bytes()`。它内部调 `sim.core.export_state()`；网表含 `Dynamic` 时 core 返回诊断（首版装配不产生 `Dynamic`），`to_bytes` 把这条诊断当成存档失败上报，不写坏档。编码是同步的，大网下要几十毫秒：手动存档与退出存档允许这一次卡顿；自动存档在墙钟节流下触发，见「槽位、设置与版本」。若 `solver = CoreInvalid`（上一次 `finish_edits` 被拒），`export_state` 返回 `EditsPending`，本次存档直接失败并提示先修复结构。
- **还原**：先按菜单里的注册表校验头部，再调 `core::World::restore(core_state)`；blob 自带配置与网表，core 先用「规范化配置 + 规范化网表」复核摘要，再在空 World 上装入配置、网表、事件表与状态；失败时整体不生效，返回诊断。它内部要对这份网表做一次编译，所以 `layout()`、`snapshot()` 与后续推进立即可用；编译产物只是缓存，状态仍以 blob 为准。这是 main 对 core 唯一新增的存档侧接口（见「与其它 crate 的接口要求」）。
- 事件表：main 不使用 core 的事件表（编辑与运行操作都在 tick 边界直接提交），所以 blob 里的事件表为空；还原后仍为空。
- `sim_time` 与 core 的 `t`：一次仿真刻恰好推进 0.1 s、失败不提交，所以两者在存档时同源；读档后以 `sim_time` 作为游戏时钟显示，core 用 blob 里的 `t` 继续推进。
- 读档是事务性的：先解码出 `GameWorld`，任何一步失败（头部校验、模型解码、core 还原、绑定校验、注册表不符）都返回错误，主菜单与其注册表不动，也不会产生半个会话。

### 读档流程

```
1. 主菜单收到 StorageCmd::Load { slot } → Storage::read("save.<slot>") → 记 OpId（仍在 Menu）
2. Read 完成事件：确认仍处于 Menu；用当前注册表校验 magic/version/proto/schema/content/digest
3. 失败 → StorageResult::Load { result: Err }，主菜单与注册表不动
4. 成功：进入 Loading（LoadStage::Header），每 tick 推进一个阶段并发 Busy：
   a. Header：头部已校验，进入解码
   b. WorldModel：解码 WorldModel（按固定顺序重新发号，含地图种子/MapSpec 与 ChunkEdit）、RunState、Binding、core_state、ui_blob
   c. Restore：World::restore(core_state)（配置在 blob 内，不再单独解码）
   d. BindCheck：用 Binding 校验句柄并重建内存里的 Assembly（网络、线路组、部件、反查表）；
      校验 Binding.world_version 与 WorldModel.version 一致，按模型重算一次网络键与线路组，
      确认每个 NodeKey、组键与 PartKey 都对得上
   任一阶段失败 → 回 Menu 并发 StorageResult::Load { result: Err }，注册表不动
5. BindCheck 成功：把菜单里的注册表移入新 GameSession，进入 Playing { slot: Some(slot) }
6. 发 WorldFull → Table → Snapshot；再发 RestoreUi(game.ui_blob)；SessionState 按 RunState 给出
```

- 读档不重建 core 网表、不重放编辑与运行操作：core 世界与 main 模型都是存档时的样子，绑定表把它们接起来。校验绑定表时会按模型重算一次网络键与线路组（只算模型侧的网络槽与成员集合，不创建 core 对象），用来确认每个 `NodeKey`、`UnitKey::LineGroup` 的键/成员数/模式与 `PartKey` 都还对得上。线路组不存档，读档后重新识别，所以「存档时的分组」与「读档后的分组」必须逐项相同；不同即视为模型与绑定表不一致，整次读档失败。
- 还原后比较 core 的 `state().t` 与存档的 `sim_time`：不一致以 core 的 `t` 为准、把 `sim_time` 对齐，并记一条诊断。
- core 的 `World::restore(blob)` 在空 World 上整体还原配置、网表与状态；不再使用「按绑定表重建网表→`load`→`import_state`」的退路。
- 读档只在主菜单接受；`Loading`/`Playing` 中发 `Load` 按非法迁移拒绝，当前会话不变。`Loading` 期间 `Busy.phase = Load`，四个阶段各占至少一个 tick（单阶段本身允许超预算，见「主菜单、进入游戏与退出」）。

### 槽位、设置与版本

- 存档槽位：`save.0` 起，最多 8 个手动槽 + `save.auto`；列表经 `Storage::list` 过滤 `save.` 前缀，按槽号排序。删除不存在的槽按成功处理（幂等），列表不变。
- 设置单独一个键 `settings`：主体是渲染的 UI blob（音量、缩放、键位、色盲模式等）；main 自己的少量项（上次流速、上次场景预设）由 main 写进同一个键的独立段，读入后刷新 `GameConfig`。默认仿真配置不进 settings：它由 `Config::default()` + 游戏覆盖在构造期确定。设置同步用 `SaveUi(blob)`（渲染每 2 s 一次、进入世界/存档/退出前各一次），读取用 `LoadSettings`。
- 版本迁移：首版不做；`version`、`proto`、`schema` 或 `content` 不符直接拒绝并提示（pre-alpha 策略）。
- 自动存档：只在 `Playing` 生效，按**墙钟**每 5 分钟触发一次，只在「没有待提交编辑、`solver != CoreInvalid`」的 tick 上写 `save.auto`；`to_bytes` 同步完成，允许这一次卡顿。失败（平台存储不可用或 `EditsPending`）只记日志、不打断游戏；自动存档不改变 `Playing.slot`。
- 手动存档：成功后把 `Playing.slot` 更新为该槽；失败保持原绑定。
- 退出存档：`BackToMenu` 时写 `Playing.slot`，没有绑定则写 `save.auto`。编码或提交失败只记日志/诊断，仍然销毁会话并回主菜单；写完成事件在主菜单到达，失败只记日志。
- `Quit` 只在主菜单与 `Loading` 接受（`Loading` 中放弃构造并退出），返回 `Exit`；已提交的写由存储层完成，未完成的读/列表丢弃。

## 消息协议（ccineud-common）

`ccineud-common` 的 `proto` 模块只放消息、线格式对象、稳定错误码 `ErrorCode` 与编解码，不含语义：main 与 render 各自把消息翻译成自己的类型。本文「世界模型」与「注册表与原型」写的是 main 的数据形状；`proto` 的公开类型是它的线格式镜像——字段一一对应，对象引用一律换成 `ObjId`。两份定义由同一份字段表生成（宏或代码生成），手写两份也可以。注册表的数据结构放在同一 crate 的 `registry` 模块（原型、地块类型、标签、度量、符号、规则、表达式、原语、地图规格与场景预设数据），`RegistryMeta` 等消息按需引用它们；`content` 模块放首版内容包。`content` 不参与编解码，render 只需要 `registry` 里的表现子集类型。

### 编码与分帧

- 小端、定长整数、无对齐填充；`Packet` = `u32 len | u16 kind | u16 flags | u32 seq | payload`，`len` 是 payload 字节数（不含头）。`proto` **不分片**：一条消息就是一个 `Packet`，由 lib 的 `Message` 整块搬运（lib 不设大小限制）；实现只在单条消息超过 16 MiB 时记一条警告（软阈值，不是协议上限），`WorldFull` 随世界规模线性增长。
- 字符串 = `u16 len + UTF-8`；列表 = `u32 count + 元素`；枚举 = `u8 tag + 负载`；可选值 = `u8 tag + 值`；`f32/f64` 按 IEEE-754 位模式。
- 浮点一律 finite；NaN 不编码（main 侧保证不产生，render 侧解码后按 0 处理并计一次协议警告）。
- `seq` 每方向独立单调递增，从 1 开始；渲染发现序号跳变就请求重同步。
- 编解码必须是纯函数、无分配池、可 fuzz：解码失败返回错误，不 panic，不部分应用。

### 对象编号

`proto` 模块里不出现 main 的槽位句柄，所有对象引用都是 `ObjId`；注册表下标（`Id<MapPreset>`、`Id<Proto>`、`Id<Metric>` 等）是内容下标，不是对象引用，直接沿用 `ccineud-util` 的 `Id<T>`：

```rust
struct ObjId(u64)                   // main 实例内自增、永不复用、不进存档
enum ObjKind { Element, Line, Prop, Pin, Bundle }
struct ObjRef { kind: ObjKind, obj: ObjId }
```

- 单值引用直接写 `ObjId`；需要自带类型的引用用 `ObjRef`（显示分组成员、剪贴板成员等）。
- `runtime` 只在边界上翻译：出站从槽位里取 `ObjId`，入站经 `WorldModel.objects` 反查句柄；查不到就返回 `UnknownObject`。
- 渲染侧为每类对象维护自己的竞技场与 `ObjId → 本地句柄` 的映射；镜像、绘制、命中测试与缓存都用本地句柄。
- 编号在删除后不复用，所以「渲染拿着已删除对象的编号发命令」是确定的失败。

### 会话状态机

```mermaid
stateDiagram-v2
    [*] --> Boot
    Boot --> Menu: Ready + Welcome + RegistryMeta
    Menu --> Loading: NewWorld / Load 受理
    Loading --> Playing: 构造完成（WorldFull + Table + Snapshot [+ RestoreUi]）
    Loading --> Menu: 构造失败
    Playing --> Menu: BackToMenu（保存并销毁 GameSession）
    Boot --> Fatal: 协议/schema 不符 / 内容校验失败
    Menu --> Fatal: 内容刷新校验失败 / 不可恢复错误
    Loading --> Fatal: 不可恢复错误
    Playing --> Fatal: 不可恢复错误
```

`Playing` 内部不是四个并列状态，而是「暂停位 × 求解状态」的组合，`SessionState` 按固定优先级投影：

| `paused` | `solver = Ok` | `solver = Failed` | `solver = CoreInvalid` |
|:--:|:--|:--|:--|
| `false` | `Running` | `Failed` | `CoreInvalid` |
| `true` | `Paused` | `Failed` | `CoreInvalid` |

- 两侧启动：web 上 TS 先起 Worker 的 main 实例、再起主线程 render 实例；原生上 main 在 `MainLoop::spawn` 起的后台线程。main 在第一次 `step` 发 `Welcome`；渲染第一帧发 `Ready`。
- 版本不符：main 回 `Fatal { code }`，渲染显示错误页并停止发命令。
- 主菜单没有世界：`Menu`/`Loading` 下不发 `WorldFull/Table/Snapshot`，渲染收到 `SessionState::Menu` 时清空世界镜像。进入游戏（`Loading → Playing`）才新建 `GameSession` 并发世界数据。
- 合法迁移只有 `Menu ↔ Loading → Playing → Menu` 与 `Playing` 内的运行状态变化：`SetPaused` 只切暂停位；推进失败是 `Ok → Failed`，成功编辑后重试成功是 `Failed → Ok`；`finish_edits` 被拒是 `Ok/Failed → CoreInvalid`，下一次成功提交是 `CoreInvalid → Ok`。其余（`Boot` 直接进游戏、`Menu` 进 `Paused/Failed/CoreInvalid`、`Loading`/`Playing` 中 `NewWorld`/`Load`、`BackToMenu` 之外的退出到主菜单）一律 `InvalidTransition`，状态不变。
- `Loading` 中只接受 `Quit`、`SaveUi` 与幂等的 `Ready`；`Cmd`/`Ops` 以 `NotInPlaying` 拒绝，其余按 `InvalidTransition` 拒绝（见「主菜单、进入游戏与退出」）。

### main → render

| 消息 | 时机 | 内容 |
|:--|:--|:--|
| `Welcome` | 首次 tick | 协议版本、会话号、构建号 |
| `RegistryMeta` | 启动一次；`Menu` 中内容刷新时重发；`Loading`/`Playing` 中不发 | `schema`/`content` 与注册表的**表现子集**：原型（键、角色、标签、预设、参数 schema、状态槽、端口与单线图端口布局、挂点的键/文本键/回路相号、地图模型、度量、符号、放置规则）、地块类型（外观、属性标签、放置闸门）、**地图规格（生成器、图层、高程层、地块规则）与场景预设列表（键、名称、`Id<MapSpec>`；不含 StartupScene）**、单位、标签、数据表、渲染需要的规则与文本键 |
| `SessionState` | 状态变化 | `Boot/Menu/Loading/Running/Paused/Failed/CoreInvalid/Fatal`；失败与 `CoreInvalid` 的细节在 `SimStatus`/`Diag` |
| `WorldFull` | 新建/读档/重同步 | 世界全量（线格式对象、引用为 `ObjId`，含地形种子、`MapSpec` 与地块覆盖版本）+ `world_version` |
| `WorldDelta` | 有对象/装配相关改动或状态槽写入时（含 `finish_edits` 失败的批；纯地图批不发） | `Vec<ModelOp>`（Add/Remove/Update，Update 带完整对象）+ `world_version` |
| `Table` | 结构变化且 `finish_edits` 成功后 | `SceneTable`（`table_version`、`world_version`、行集合） |
| `Snapshot` | ≥ 100 ms 墙钟 | `table_version`、`sim_time`、`Vec<f32>` 值 |
| `SimStatus` | 有变化时 | 流速、暂停、实际流速、游戏时间、求解状态（含 `CoreInvalid`）、延迟统计 |
| `Terrain` | 响应请求 / 地块覆盖变化后 | `req`（0 = 非请求触发的推送）、`ChunkKey`、LOD0 地块数组（`TileCell`：地块类型/高程/变体）；不含任何对象或装饰数组 |
| `Diag` | 装配/求解后 | 诊断列表（映射后的游戏对象 + code） |
| `Alarms` | 变化时 | 增量：新增/更新/删除的告警 |
| `Stats` | 每秒 | 汇总、沙盒计数 |
| `History` | 响应请求 | 环形缓冲的曲线数据 |
| `Log` | 有事件时 | 事件日志条目（操作、告警、编辑） |
| `Objectives` | 变化时 | 目标清单状态 |
| `Storage` | 响应请求 | `StorageResult`（`SaveList`/`Save`/`Load`/`Settings`） |
| `RestoreUi` | 读档后 | 渲染的 UI blob 原样返回 |
| `Busy` | `Loading` 中的每个 tick | 阶段（`GenerateWorld`/`Assemble`/`Load`）+ 进度（0..1，单调不减） |
| `Ack` | 每批命令与运行操作 | `req`；`created: Vec<ObjRef>`；失败时 `error = Some(AckError { cmd_index, code })` |
| `Fatal` | 协议/内容不可恢复错误 | `ErrorCode`；渲染显示错误页并停止发命令 |

```rust
struct ModelOp { kind: ObjKind, obj: ObjId, op: Op }
enum Op { Add, Remove, Update }                          // Add/Update 带完整对象；Remove 只带 obj
```

- 模型增量用完整对象而非字段补丁：对象小、增量少、应用简单，出错时整对象替换，不会出现「半更新」状态。
- `Welcome` 不携带注册表标识：`RegistryMeta` 可能在主菜单内容刷新时重发，schema/content 以最近一次 `RegistryMeta` 为准；`WorldFull/Table/Snapshot` 必须与它配对。
- `RegistryMeta` 只带表现子集：电气构建计划、表达式程序（含挂点位置与地图端口锚点表达式）、矩阵规格、媒体数据不进入消息；原型的线格式 `Visuals` 不带 `map_ports`（它是表达式，按引脚解析后随对象下发），只带单线图端口布局与地图模型。元件的线格式载荷带 `group`、解析好的挂点几何（`RoutePort.pos`/`height`，顺序即 `route_port` 下标）与引脚地图锚点（`Pin.map`），挂点的键、文本键与回路/相号随原型的静态描述下发，render 不必求值内容表达式。地块类型、标签、地图规格（生成器、图层、高程层、地块规则）与场景预设列表必须下发，render 的本地放置预览要用同一份 `mapgen`；`StartupScene` 不下发，起始场景的产物是世界对象，随 `WorldFull` 下发，不在 `Terrain` 里。
- 渲染收到新的 `RegistryMeta` 时整体替换注册表并清空所有注册表派生缓存；`Loading`/`Playing` 中收到 `RegistryMeta` 视为协议错误（main 不得发送）。
- `WorldFull` 与 `WorldDelta` 都带 `world_version`，渲染据此拒绝过期增量。模型增量可以先于新表到达（见「提交与重建」的失败语义）：渲染继续使用旧表，新增对象在表里没有行时取不到值、旧表中已删对象的行忽略，`Table` 迟到不触发重同步。
- 两侧用 `schema/content` 校验一致性；render 只校验 `schema` 与它的解码实现，`content` 由 main 在会话与读档时校验。

### render → main

| 消息 | 时机 | 内容 |
|:--|:--|:--|
| `Ready` | 首帧 | 协议版本 |
| `SessionCmd` | `Menu`、`Loading` 或 `Playing` | `NewWorld { map, load_level, start_of_day }`（仅 `Menu`）/ `BackToMenu`（仅 `Playing`）/ `Quit`（仅 `Menu`、`Loading`） |
| `Cmd` | 用户编辑 | `Cmd { req, ops }`（见「编辑」）；仅 `Playing` |
| `Ops` | 用户操作/时间控制 | `Ops { req, ops }`；仅 `Playing` |
| `TerrainRequest` | 视口变化 | `focus`（视口中心块坐标）+ 可见块列表（带请求号）；main 固定返回 LOD0，抽稀由 render 做 |
| `RequestHistory` | 打开统计面板 | 曲线范围 |
| `StorageCmd` | 主菜单或游戏内菜单 | `Save { slot, ui_blob }`（仅 `Playing`）/ `Load { slot }`（仅 `Menu`）/ `ListSaves` / `DeleteSave { slot }` / `LoadSettings` |
| `SaveUi` | 设置变化/定时 | UI blob（相机、面板、音量、键位）；main 存进 `settings` 键 |
| `RequestResync` | 序号跳变/版本不符 | 期望的 `world_version`；仅 `Playing` |

### 消息字段

两张消息表里的每条消息都有固定字段顺序；世界对象是模型结构的线格式镜像，其余消息的字段如下（顺序即编码顺序，计数宽度见「编码与分帧」）。

```rust
// —— main → render ——
struct Welcome { proto: u16, session: u32, build: u32 }
struct Fatal { code: ErrorCode }
struct RegistryMeta { schema: u16, content: u64, view: RegistryView }
enum SessionState { Boot, Menu, Loading, Running, Paused, Failed, CoreInvalid, Fatal }   // 消息负载就是枚举值
struct WorldFull {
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
struct WorldDelta { world_version: u64, ops: Vec<ModelOp> }
struct Table { table: SceneTable }
struct Snapshot { table_version: u64, sim_time: f64, values: Vec<f32> }
struct SimStatus { speed: u16, paused: bool, achieved_speed: f32, sim_time: f64,
                   solver: SolverView, latency: LatencyStats }
enum SolverView { Ok, Failed { diag: DiagItem }, CoreInvalid { diag: DiagItem } }
struct LatencyStats { ticks: u16, msg_in: u32, msg_out: u32, sim_ms: f32, tick_ms: f32 }
struct Terrain { req: u32, chunk: ChunkKey, cells: Vec<TileCell> }
struct Diag { items: Vec<DiagItem> }
struct Alarms { add: Vec<Alarm>, update: Vec<Alarm>, remove: Vec<u32> }
struct Stats { values: Vec<f32>, sandbox: SandboxCounts }
struct SandboxCounts { elements: u32, lines: u32, line_km: f32, loads: u32, dwellings: u32 }
struct History { range: HistoryRange, samples: Vec<HistorySample> }
struct HistorySample { sim_time: f64, values: Vec<f32> }
struct Log { entries: Vec<LogEntry> }
struct LogEntry { sim_time: f64, kind: LogKind, subjects: Vec<ObjId>, code: Option<u16> }
enum LogKind { Edit, Op, Storage, Alarm, Diagnostic, Session }
struct Objectives { changed: Vec<ObjectiveState> }
struct ObjectiveState { code: u16, done: bool, since: Option<f64> }
struct Storage { result: StorageResult }
enum StorageResult { SaveList { entries: Vec<EntryInfo> },
                    Save { slot: SaveSlot, result: Result<(), ErrorCode> },
                    Load { slot: SaveSlot, result: Result<(), ErrorCode> },
                    Settings { blob: Option<Vec<u8>> } }
struct RestoreUi { blob: Vec<u8> }
struct Busy { phase: BusyPhase, progress: f32 }
enum BusyPhase { GenerateWorld, Assemble, Load }
struct Ack { req: u32, created: Vec<ObjRef>, error: Option<AckError> }
struct AckError { cmd_index: u32, code: ErrorCode }

// —— render → main ——
struct Ready { proto: u16 }
enum SessionCmd { NewWorld { map: Id<MapPreset>, load_level: f64, start_of_day: f64 },
                  BackToMenu, Quit }
struct Cmd { req: u32, ops: Vec<CmdOp> }
struct Ops { req: u32, ops: Vec<RuntimeOp> }
struct TerrainRequest { req: u32, focus: ChunkKey, visible: Vec<ChunkKey> }
struct RequestHistory { range: HistoryRange }
enum StorageCmd { Save { slot: SaveSlot, ui_blob: Vec<u8> }, Load { slot: SaveSlot },
                  ListSaves, DeleteSave { slot: SaveSlot }, LoadSettings }
struct SaveUi { blob: Vec<u8> }
struct RequestResync { world_version: u64 }
```

- `SessionState` 只带七个状态值：求解失败与 `CoreInvalid` 的细节在 `SimStatus.solver` 与 `Diag` 里，`Fatal` 自带 `ErrorCode`。
- `RegistryView` 的字段是 `protos`/`tiles`/`map_specs`/`map_presets`/`units`/`tags`/`tables`/`metrics`/`port_metrics`/`system_metrics`/`symbols`/`rules`（渲染需要的阈值与文本键）；`ProtoView`/`TileView`/`MapPresetView`/`RuleView` 是注册表同名结构的线格式子集，去掉 `build`、`behaviors`、表达式与程序、矩阵规格；`ProtoView.visuals` 不带 `map_ports`（它按引脚解析后随对象下发），`MapPresetView` 不含 `StartupScene`。
- `ElementWire`/`LineWire`/`PropWire`/`PinWire`/`BundleWire` 是模型对象的线格式镜像，字段一一对应、引用换成 `ObjId`：元件带解析后的 `route_ports`（`pos`/`height`，顺序即 `route_port` 下标）与每个固定端口的 `Pin.map`；线路带 `length_km`；引脚带 `owner`/`at`/`frame`/`map`/`label`；显示分组带 `label`/`expanded`/`members: Vec<ObjRef>`。
- `Table` 的负载就是「显示表与快照」里的 `SceneTable`；`DiagItem` 就是「告警与诊断」里的 `Diag`（改名只为避免与消息同名）；`Alarm`、`ModelOp`、`TileCell`、`ChunkKey`、`MapSpec`、`ChunkEdit`、`ObjRef` 沿用前文；`SaveSlot` 是 `Manual(u8)`（`save.0`..`save.7`）或 `Auto`（`save.auto`），`HistoryRange` 是 `{ from_sim: f64, to_sim: f64 }`，`EntryInfo` 来自 `ccineud-lib` 的存储层。
- `Stats.values` 与 `HistorySample.values` 的顺序都等于 `RuleSet.stats` 的下标顺序，单位由统计规则引用的度量决定。
- `Terrain.req` 对应 `TerrainRequest.req`；非请求触发的推送（铺地、换图后的重发）用 `req = 0`。
- 存储结果按提交顺序回发（lib 保证完成事件按提交序交付），渲染侧用 FIFO 对账；`Save`/`Load`/`DeleteSave` 的结果自带 `slot`，`SaveList`/`Settings` 无歧义。
- 四个版本号各管一件事：`version` 是存档格式版本，`proto` 是消息线格式版本（`Ready`/`Welcome` 交换，不符即进 `Fatal`），`schema` 是注册表数据结构版本（决定解码实现是否相容），`content` 是内容哈希（决定存档与当前内容是否同一份）。四者独立演进：加字段升 `proto`，改注册表结构升 `schema`，只改内容数据只动 `content`，改存档布局升 `version`。

### 错误码

所有失败结果都带一个 `u16` 稳定码；闭集定义在 `ccineud-common` 的 `proto`，文本键由同一份表固定（形如 `err.unknown_object`），渲染按码直接索引本地化，不经注册表。

```rust
struct ErrorCode(u16)        // 0 = Ok
```

`u16` 分段互不重叠：

| 区间 | 归属 | 用途 |
|:--|:--|:--|
| `0x0000`–`0x0FFF` | 内容 | `AlarmRule.code`/`ObjectiveRule.code`，内容分配、稳定不变 |
| `0x1000`–`0x1FFF` | main | `Ack`、`Session`、`Storage` 的失败码（下表） |
| `0x2000`–`0x2FFF` | main | 启动与内容校验（`Fatal`） |
| `0x3000`–`0x3FFF` | core | core `Diagnostic` 码（`Diag.code`、`SimStatus.solver` 里的 `DiagItem.code`），main 只映射不重编号 |
| `0x7FFF` 以上 | 保留 | 不分配 |

命令与对象：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1000` | `UnknownObject` | 编号查不到：未分配、已删除未撤销、上一会话或读档前 | `NEG-01/03/04`、`IT-REMOVE-015` |
| `0x1001` | `ObjKindMismatch` | `ObjRef.kind` 与编号实际类型不符（拿元件编号当引脚等） | `NEG-02`、`IT-PROTO-015` |
| `0x1002` | `RoleMismatch` | 命令与对象角色不符（`MoveDiagram` 作用于结构元件/地图物、`SetParams` 作用于线路、`AddTap` 到无网络元件、`MakeBundle` 收线路或引脚、`SetState` 打到非电气对象） | `IT-MOVE-002/010`、`IT-ATTR-005`、`IT-WIRE-018`、`IT-BUNDLE-003`、`IT-OPS-007` |
| `0x1003` | `UnknownProto` | `Id<Proto>` 不在注册表 | `IT-PLACE-014`、`NEG-11` |
| `0x1004` | `UnknownPreset` | 预设下标在原型内越界 | `IT-PLACE-011/014`、`NEG-11` |
| `0x1005` | `UnknownConductor` | 导体型号行不存在 | `IT-LINE-007`、`NEG-11` |
| `0x1006` | `UnknownTile` | `Id<Tile>` 不存在 | `IT-MAP-005`、`NEG-11` |
| `0x1007` | `UnknownMetric` | `Id<Metric>` 在消息或表里解析失败 | `IT-PROTO-013`、`NEG-11` |
| `0x1008` | `UnknownMapPreset` | `NewWorld.map` 不存在 | `IT-SESS-005` |
| `0x1009` | `FieldNotSupported` | 命令不支持的字段（改 `dims`、设置只读参数） | `IT-ATTR-003/007` |
| `0x100A` | `ClipboardEmpty` | 未复制就 `Paste` | `IT-CLIP-004` |
| `0x100C` | `IdExhausted` | `next_obj` 到达 `u64::MAX`，无法再发号 | `IT-ROBUST-012` |

参数与状态：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1100` | `ParamCount` | 条数与 schema 不符 | `NEG-05`、`IT-PLACE-011` |
| `0x1101` | `ParamType` | 值类型与 `ParamType` 不符 | `NEG-05`、`IT-PLACE-011` |
| `0x1102` | `ParamRange` | 越出 `min`/`max` | `NEG-05`、`IT-ATTR-003` |
| `0x1103` | `ParamStep` | 不满足 `step` | `NEG-05`、`IT-PLACE-011` |
| `0x1104` | `ParamNotFinite` | NaN/Inf | `NEG-05`、`IT-ROBUST-002` |
| `0x1105` | `ParamValueInvalid` | 枚举 tag 越界、表行越界、文本超长 | `NEG-05`、`IT-PLACE-011` |
| `0x1106` | `DimsMismatch` | 维度条数不符或为 0 | `IT-PLACE-005` |
| `0x1107` | `StateSlotUnknown` | 状态槽下标不存在 | `IT-OPS-007` |
| `0x1108` | `StateTypeMismatch` | 状态值类型与槽位不符 | `IT-OPS-007`、`IT-PLACE-012` |
| `0x1109` | `StateOutOfRange` | 状态值越界 | `IT-OPS-007`、`IT-PLACE-012` |

放置与地图：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1180` | `TileDenied` | 地块闸门拒绝（`deny` 命中，或 `allow` 一个都不命中） | `IT-PLACE-002`、`IT-MAP-006` |
| `0x1181` | `PlacePredicateFailed` | 原型 `PlaceRules.predicate` 不成立（坡度/高程/邻接） | `IT-PLACE-002`、`IT-CLIP-005` |
| `0x1182` | `FootprintOverlap` | 占地与既有元件或地图物重叠 | `IT-PLACE-003` |
| `0x1183` | `FootprintInvalid` | 宽高为 0/负、矩形溢出 | `IT-PLACE-007`、`NEG-07` |
| `0x1184` | `RotationInvalid` | 旋转不是 0/90/180/270 | `NEG-06` |
| `0x1185` | `CoordinateOutOfRange` | 坐标越出地块坐标范围 | `NEG-07`、`IT-ROBUST-001` |
| `0x1186` | `MapPlacementRequired` | `Place` 缺地图矩形 | `IT-PLACE-006` |
| `0x1187` | `DiagramPlacementRequired` | 有电气端口却缺单线图位置 | `IT-PLACE-006` |
| `0x1188` | `DiagramNotAllowed` | 结构元件或地图物带了单线图位置 | `IT-PLACE-008/010` |
| `0x1189` | `MapEditIndexOutOfRange` | `SetMapEdit` 的 `set`/`clear` 下标越界 | `IT-MAP-005/007` |

线路与网络：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x11A0` | `LineSameElement` | 两端引脚属于同一元件 | `IT-WIRE-005/006`、`IT-LINE-004` |
| `0x11A1` | `LineSamePin` | 两端是同一个引脚 | `IT-WIRE-008`、`IT-LINE-022` |
| `0x11A2` | `LineProtoInvalid` | `DrawLine` 的 `proto` 不是线路原型 | `IT-LINE-008` |
| `0x11A3` | `BadRoutePort` | `route_port` 越界，或该元件没有挂点 | `IT-LINE-006`、`IT-REG-016` |
| `0x11A4` | `DuplicateTower` | 一条线路重复引用同一座塔 | `IT-LINE-006` |
| `0x11A5` | `NotStructureElement` | 路由节点引用的元件不是结构元件 | `IT-LINE-006`、`IT-WIRE-018` |
| `0x11A6` | `TapNetNotDeclared` | 抽头网络不在 `Proto.taps` 里 | `IT-WIRE-002` |
| `0x11A7` | `TapNetOutOfRange` | 抽头网络下标越界 | `IT-WIRE-002` |

会话与协议：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1200` | `NotReady` | `Ready` 之前收到 `Cmd`/`Ops` | `IT-SESS-002` |
| `0x1201` | `InvalidTransition` | 非法会话迁移（`Playing` 中 `NewWorld`/`Load`/`Quit`、`Menu` 中编辑） | `IT-SESS-006/012` |
| `0x1202` | `NotInPlaying` | 仅 `Playing` 可用的命令 | `NEG-10`、`IT-SESS-006` |
| `0x1203` | `NotInMenu` | 仅 `Menu` 可用的命令 | `IT-SESS-012` |
| `0x1204` | `BadRequest` | 请求号重复/乱序、帧头非法、空批、表-快照不匹配 | `IT-ROBUST-005/006`、`IT-PROTO-005`、`IT-SCENE-017` |
| `0x1205` | `InvalidSessionParam` | `NewWorld` 的 `load_level`/`start_of_day`/`default_sim` 非法 | `IT-SESS-005` |

存档与存储：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x1280` | `EditsPending` | core 仍处「编辑中」（`CoreInvalid` 未修复） | `IT-SAVE-006/007`、`IT-OPS-020` |
| `0x1281` | `SaveCorrupt` | magic/version/proto/digest 不符或截断 | `IT-SAVE-009/010` |
| `0x1282` | `SaveIncompatible` | `schema` 或 `content` 不符 | `IT-SAVE-011`、`IT-REG-014` |
| `0x1283` | `BindingInvalid` | 绑定表句柄、键、成员数或 `world_version` 不符 | `IT-SAVE-014/015`、`IT-BIND-006` |
| `0x1284` | `CoreRestoreFailed` | `World::restore` 返回诊断 | `IT-SAVE-018` |
| `0x1285` | `SaveSlotUnknown` | 读/删/覆盖不存在的槽 | `IT-SAVE-021/022` |
| `0x1286` | `StorageQuota` | 配额不足 | `IT-SAVE-029` |
| `0x1287` | `StorageUnavailable` | 存储不可用 | `IT-STOR-007`、`IT-SAVE-029` |
| `0x1288` | `StorageIo` | IO 失败 | `IT-SAVE-029` |
| `0x1289` | `StorageInvalidKey` | 键不合规（lib 的 `InvalidKey`） | `IT-STOR-004` |

仿真：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x12A0` | `SolverFailed` | 推进失败到重试上限 | `IT-OPS-018/019` |
| `0x12A1` | `CoreInvalid` | `finish_edits` 被拒 | `IT-OPS-020/021` |

启动与内容：

| 码 | 名称 | 触发条件 | 用例 |
|:--|:--|:--|:--|
| `0x2000` | `ContentInvalid` | 12 条启动校验任一失败 | `IT-REG-002` |
| `0x2001` | `ProtocolVersionMismatch` | 握手/`Ready` 协议版本不符 | `IT-SESS-009` |
| `0x2002` | `SchemaMismatch` | 注册表 `schema` 与解码实现不符 | `IT-SESS-010` |

- `GameSession::to_bytes` 的 `SaveError`、`Game::new`/`with_env` 的 `BootError`、`Ack` 的失败结果与 `Fatal` 都只带 `ErrorCode` 与数字参数；内容校验失败统一报 `ContentInvalid`，具体条目进 `Log`。
- 每个码在 `ccineud-common` 里都有固定文本键（`err.<snake_name>`）与一行说明，测试方案的门禁按这张表核对覆盖；新增失败路径必须先加码，再写用例。

### 渲染侧的重同步

- 重同步只在 `Playing` 有意义；`Menu` 中没有世界，收到 `WorldDelta/Table/Snapshot` 或发出 `RequestResync` 都按协议错误或忽略处理。
- 渲染维护 `world_version` 与 `table_version`。`WorldDelta` 的版本必须是当前 +1；否则丢弃全部增量并 `RequestResync`。
- `Table` 与 `Snapshot` 按版本配对：`Snapshot.table_version` 小于渲染手里的表版本就丢弃这一帧；大于说明表丢失，请求重同步；`Table` 的版本比手里的新就整体替换并重建索引（模型增量可以先于新表到达，此时旧表继续服务）。
- `Snapshot` 的行数必须等于表行数；否则按「表-快照不匹配」处理。
- 重同步 = `WorldFull` + `Table` + 立即一发 `Snapshot`，随后照常。

### 消息量预算

| 消息 | 典型大小 | 频率 |
|:--|:--|:--|
| `RegistryMeta` | 数十 KB–数百 KB（含符号与地块类型） | 启动一次；主菜单内容刷新时重发 |
| `WorldFull` | 数百 KB–数十 MB（随世界规模线性增长） | 新建/读档/重同步 |
| `WorldDelta` | 数百 B–数 KB | 每次提交 |
| `Table` | 数十–数百 KB | 结构变化且成功提交 |
| `Snapshot` | 行数 × 4 B（5 万行 ≈ 200 KB） | 10 Hz |
| `Terrain` | 4 KB（32×32，LOD0，`TileCell` 数组） | 视口移动 / 铺地 |

快照是主要带宽；若将来需要压缩，可在 `Snapshot` 上加「只发变化行」的增量变体（首版不做）。

## 游戏规则与模式

首版只实现沙盒（与 `features.md` 一致），但世界、元件与界面从第一天起按三种模式共用：

- **场景预设**：`NewWorld { map, load_level, start_of_day }`。`map` 是 `Id<MapPreset>`，每个预设已经包含地形（`MapSpec`）和开局设施（`StartupScene`）；空地、种子、示例是不同预设，没有单独的 `start` 维度。`start_of_day` 是秒（0..86400），渲染把对话框里的起始时刻换算成它。种子与示例世界由内容包里的场景构造器用同一套原型与 `SceneOp` 搭出来（普通对象与 `Line`，不走特殊路径），所以它们也能被玩家拆改。
- **目标清单**：注册表里一组声明式规则（如「给 1000 户居民供电」「建成一条 500 kV 线路」「连续 1 小时电压合格」），由统计值与模型事件求值，随 `Objectives` 下发；完成只记录，不强制。
- **教学**：教学脚本是渲染侧的一串卡片与高亮，判断条件用目标清单的同一套条件；main 不做教学状态机。
- **任务/生涯**（后续）：在 `GameWorld` 外增加预算、合同、工期等层，不改变世界与仿真；预留 `RunState.mode` 与 `GameSession` 的扩展段。

## 首版范围

与 `features.md` 的「首版包含」对齐，main 首版交付：

- 注册表与内容包：原型、地块类型、符号、度量、规则、数据表、预设、地图规格与场景预设；启动校验与内容哈希；内容形态待定（首版用 `ccineud-common` 的 `content` 模块构造器）。
- 沙盒模式：两张起始地形的确定性地形生成、地面覆盖编辑（铺地）、起始区域的既有设施/装饰/电网生成成普通对象、六种场景预设（两张地形 × 空地/种子/示例）；没有独立的开局选择维度。
- 全部元件彼此独立：没有站址/厂站/负荷区容器，元件库（母线、开关、变压器、发电机、无功设备、线路、负荷、接地网）、杆塔这类结构元件及其架空线挂点、引脚与线路、单线图分组框、显示分组、地图物；居民楼是普通元件。
- 元件的地图三维模型与地图端子锚点（注册表数据，所有固定端口都有锚点）、显式的两视图放置、地图上的端子显示与接线；抽头只在单线图创建与接线（地图上按元件中心汇聚）。
- 地形：无限地图的区块加载/卸载与地形生成，`PackedIntArray` + 调色板的区块缓存，稀疏 `ChunkEdit`，按标签的地块放置闸门。
- 装配与仿真：原型计划编译、线路组的多相 π 型装配与短线路纯电阻装配、元件级与线路组级增量装配、10 Hz 推进、流速与暂停、负荷注入、显示表与快照、告警规则、统计与历史。
- 编辑：通用命令批、注册表驱动的校验、撤销/重做、状态槽运行操作。
- 组合根与会话：启动进入主菜单（无世界）；主菜单新建/读档经 `Loading`（分 tick 构造、发 `Busy`）建立 `GameSession`；退出到主菜单先保存再销毁会话；注册表可在主菜单按内容 stamp 刷新，`Playing` 中不换。
- 存档：8 个手动槽 + 自动存档 + 退出存档；`GameSession::to_bytes` / 读档解码直接往返，core 世界用 `export_state` 整份保存（配置在 blob 内）、`World::restore` 整份还原，模型、运行状态、绑定表与 UI blob 一起编码；地形存 `MapSpec`、`seed` 与 `ChunkEdit`，区块缓存不存档。
- 消息协议：本文定义的全部消息、增量与重同步、地形块按需生成与加载/卸载、注册表表现子集下发。

不做（与 `features.md` 的首版排除项一致）：任务与生涯、经济与合同、保护与故障、AVR/AGC、HVDC/FACTS、新能源与储能、商业/工业负荷、T 接与跨回路互感（同塔两回之间的耦合）、时变负荷（负荷曲线数据表不接入运行时，`start_of_day` 只用于显示）、多人。

## 模块划分

```
ccineud-main/
  src/
    lib.rs
    id.rs            句柄、竞技场（`Slab<Slot<T>>`）、`ObjId` 分配与反查、墓碑
    registry/
      mod.rs         注册表、原型/地块索引、内容哈希、查询
      proto.rs       原型、参数/状态/维度 schema、预设
      tile.rs        地块类型、图层、放置闸门与谓词
      metric.rs      度量、单位、标签、数据表
      rule.rs        告警/统计/目标规则
      validate.rs    启动校验
    prim/
      mod.rs         原语分类、`BuildSpec`
      expr.rs        表达式 AST 与栈式程序
    plan/
      mod.rs         原型 × 维度 → `BuildPlan`、缓存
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
      tick.rs        tick 顺序与预算
      load.rs        注入刷新
      scene.rs       显示表与快照抽取
      metrics.rs     告警、统计、历史
    edit/
      mod.rs         命令、校验、提交
      undo.rs        撤销栈
    store/
      mod.rs         存档入口、槽位、设置
      codec.rs       GameSession / WorldModel / Binding 的二进制编解码（跳过 `TerrainCache`）
      load.rs        读档：GameSession 解码、core 世界还原、注册表/绑定校验
    game/
      mod.rs         GameWorld 状态根
      view.rs        GameWorld 只读 getter 与 ObjId 反查（mod API 面）
    session.rs       GameSession、GameMode、GameConfig、ContentSource
    runtime.rs       Game（MainHandler）、模式状态机、消息分发
    common.rs        `ccineud-common` 的再导出、注册表适配、`ObjId` ↔ 句柄转换
```

依赖方向：`id`、`registry`、`prim` 是底座；`plan` 依赖前两者；`model` 里的 `WorldModel` 依赖 `registry`，`model/map` 的 `TerrainCache` 只依赖 `mapgen` 与地图状态；`assemble` 依赖 `model`/`plan`/`core`（并产出绑定表）；`sim` 依赖 `assemble`/`registry`/`core`；`game` 组合 `model`（含区块缓存）/`assemble`/`sim` 并定义 `GameWorld`，其 `view` 子模块只读借用这些字段（不提供可变入口）；`session` 在 `game` 之上加 `Registry`、`GameConfig`、`GameMode` 与 `ContentSource`；`edit` 依赖 `game`/`model`/`assemble`/`registry`；`store` 依赖 `game`/`session`、`model`/`assemble`/`sim`（codec）、`core`、`common`、`lib`；`runtime` 依赖全部并实现 `MainHandler`。`main` 不依赖 `ccineud-render`，通过 `ccineud-common` 的线格式解耦；`ccineud-common` 的 `content` 模块只依赖同 crate 的 `proto`/`registry`，由产品侧的 `ContentSource` 在启动时调用 `content::build()` 取得注册表，`Game` 负责加载、校验与刷新；render 只用 `proto`/`registry`。

## 不变量与测试

架构层面必须守住的不变量（都可测试）：

- **领域边界**：main 不引用任何渲染/平台类型；不读写文件、线程、系统时钟；只经 `MainHandler::step` 被调用；所有出站数据经 `ccineud-common` 的 `proto` 类型。
- **组合根与会话**：`Game` 是唯一 `MainHandler`，构造不接收现成的 registry/config；`Menu` 没有 `GameSession`/世界，`Playing` 恰有一个会话；`NewWorld`/`Load` 只在 `Menu` 受理并进入 `Loading`，构造完成才进 `Playing`、失败回 `Menu`，`BackToMenu` 先保存再销毁会话；`ObjId` 高水位跨会话单调。
- **消息积压**：每 tick 把 `MainCtx.messages` 全量拷进 `link.inbox`；`Cmd`/`Ops` 批不跨 tick 拆分，`TerrainRequest` 只保留最新一条；除 `TerrainRequest` 外不丢消息、不改相对顺序，`Ack` 与被处理的批次同 tick。
- **加载**：`Loading` 的每个 tick 只推进一份构造工作并发 `Busy`；`progress` 单调不减、阶段只前进；失败回 `Menu` 时注册表与 `Game.ids` 不变。
- **只读视图**：`GameWorld` 的 getter 全部 `&self`、无分配、不排序、不 panic，失效句柄返回 `None`；不对外提供 `&mut GameWorld`；`line_groups()` 与装配、绑定校验是同一份识别结果；`obj(ObjId)` 与 `objects()` 互相一致；测试与 mod 只经这套 getter 读模型，`testkit` 的 `model()`/`core()` 只用于等价检查与 core 断言。公开的读 API 与公开的构造 API 一样受 `IT-BND-007` 静态门禁约束。
- **注册表-会话绑定**：一个 `GameSession` 内 `registry` 不变；`RegistryMeta` 只在 `Boot`/`Menu` 内容刷新时发，`Loading`/`Playing` 中不发；`WorldFull/Table/Snapshot` 的 schema/content 与最近一次 `RegistryMeta` 一致。
- **配置分层**：`GameConfig` 不进存档、只影响下一次 `NewWorld`；会话的 `core::Config` 在 `GameWorld.sim.core` 内随 `StateBlob` 存档，产品路径不改，只有 testkit 的显式注入会改运行时可调项。
- **内容刷新**：`Menu` 中 `ContentSource` stamp 变化时重载并重发 `RegistryMeta`；`Loading`/`Playing` 中不换，退出到主菜单后生效；刷新失败进入 `Fatal`。
- **内容边界**：引擎代码里没有元件/地块/建筑/符号的具体种类分支；元件的地图模型、单线图符号与两个视图的端子位置都由注册表数据给出。新增一种元件、结构元件、地块类型、地图物、符号或地图模型/端子锚点只改 `ccineud-common` 的 `content` 模块。验收测试：给内容包加一个「避雷器」原型、一个「杆塔」原型（含多个挂点）、一个新地块类型、一个新地图物、一个新符号，放置、接线、架线、仿真、告警、存档、渲染全部可用，main 与 render 的代码零改动。
- **注册表确定性**：同一份内容两次构造得到同一 `content` 哈希；原型与地块类型按稳定键排序，`Id<Proto>`/`Id<Tile>` 分配可复现；`schema`/`content` 不符的存档与注册表被拒绝。
- **原语边界**：装配只生成 core 内置变体；不生成 `Dynamic`；不生成 `R = 0`；任何内容都无法绕过注册表校验把任意表达式送进 core。
- **确定性**：同一存档 + 同一命令/操作序列 → 逐位相同的模型、网表、快照序列；装配顺序、计划展开顺序、槽位与 `ObjId` 分配、遍历顺序与刷新轮转全部可复现；哈希表不参与顺序决定。
- **句柄**：main 内部句柄不带代数、与 core 同形；删除后立即从模型里摘除，越界与空槽被拒绝。跨 crate 一律用 `ObjId`：一个编号只属于一个逻辑对象；撤销恢复同一对象时编号重现，删除后到恢复前解析失败，恢复后仍是同一对象而不会命中新对象；读档后按固定顺序重新发号。
- **端口与网络**：固定端口顺序与原型的声明一致；每个固定端口恰好一条 `PortBind`，抽头只挂在 `Proto.taps` 声明的网络上；端口引脚与其绑定的网络同类，所以母线端口与同一导体的抽头必然合并；每个 `Internal` 网络槽恰有一个 `ProtoNet` 节点，`WorldGround`/`Earth` 槽分别映射到唯一的接地网节点与地节点；元件之间不共享 core 节点，任何跨元件连接都是 `Line`；地节点唯一且是偏好参考点。
- **线路几何**：`line_geometry` 是 main 与 render 共用的纯函数；`length_km` 等于「两端引脚锚点 + 路由节点」折线的二维长度、非负；两端引脚必须属于不同元件（`SameElementLine` 拒绝规则可测试）。`route_port` 解析出的挂点位置随放置旋转变化（`route_point` 是同一份实现），`Waypoint` 与挂点混排时折线顺序不变。识别骨架（`Waypoint` 坐标 + 塔的 `Id<Element>`，不含塔位与挂点下标）与长度折线（两端元件占地中心 + `Waypoint` + 塔位中心）是两套结构：同一线路换挂点（`route_port`）或挪塔只改长度折线，不改变识别键。
- **地图生成与区块**：`mapgen` 是 main 与 render 共用的纯函数；同一 `(MapSpec, seed, chunk)` 得到逐位相同的 `ChunkTerrain`，同一 `(MapPreset, seed)` 得到同一组起始场景放置（含 `SceneOp` 的精确对象与连线）。区块只含地形（地块类型/高程/变体），不含任何 `Element`/`Prop`/`Line`；`ChunkEdit` 只含地块类型覆盖，不含对象；区块卸载再加载、或缓存全清后重算，结果逐位相同；`PackedIntArray` 的 `get`/`set`/`fill` 与调色板增长/转直接模式、`compact` 前后读出的 `TileCell` 完全一致；缓存状态不影响模型、装配、仿真与存档。
- **放置闸门**：`Tile.place` 按原型标签求值，`deny` 优先于 `allow`；足迹的每个地块都要通过；`allow = None` 不限、`Some(空)` 一律拒绝、`Some(非空)` 至少命中一个；放置与移动走同一套校验；`Line` 不做地块闸门，杆塔作为 `Element` 照常求值。
- **起始场景**：只在新世界创建时运行，产物是普通 `Element`/`Prop`/`Line`，进模型、进存档、可删除、始终加载；`SceneOp` 的顺序固定（精确对象 → 程序化对象 → 连线），读档不重跑；起始区域外没有既有设施。
- **地图模型与端子**：每个元件有地图模型（`Visuals.map`），每个固定端口都有地图锚点，由注册表锚点与元件放置解析，随 `MoveMap`/旋转更新；抽头没有地图锚点，线路在那一端取元件占地中心。地图接线与单线图接线是同一条 `DrawLine`，main 的校验不看视图。
- **分组与独立放置**：`group_id` 只是元件上的一个整数，分组框是纯派生几何，不进模型、不进存档、不影响装配与校验；每个元件的地图位置与单线图位置只由命令给出，元件之间没有自动排版或归属关系；同组元件不共享电气、放置或生命周期。
- **装配**：同一模型整体装配与增量维护结果逐项一致；计划编译与手写「黄金网表」逐项一致；变压器按满秩装配；结构元件（杆塔）不产生 core 节点或元件，挂点也不产生引脚或节点，移动/旋转/改参数/删除杆塔只重算线路几何与线路组的 $\ell$、矩阵（跨阈值时改变模式并重建组）；带额外未知量的原型（若将来引入）随 core 状态一起存档、不破坏绑定。
- **多相线路组**：识别是模型上的纯函数，方向规范化、相序（按 `Id<Line>` 升序）、组键都只由模型决定；两端锚点任一不同、识别骨架不同时必定拆开，全部相同时必定并组（线路两端必然接入元件，没有「端锚点为空」的情形）；$n=1$ 的组退化为单导线；`Mutual` 组只生成 3 只 core 元件（串联互感网络 + 两只电容网络），端口 $2n$、电容网络各 $n+1$ 端子且参考端都接同一个地节点，组的 $\mathbf L$、$\mathbf C$ 在 $k_x,k_c\in[0,1)$ 下对称正定；`Resistive` 组每个成员一只 `Resistor`、阻值有正下限；$\ell$ 跨过 `mutual_min_km` 时模式翻转、组按结构脏重建；改一条成员的 route 使识别骨架不同会拆组、撤销后重新并组，两条路径的网表都与「从模型整体重装」一致。
- **杆塔与多相**：杆塔是普通 `Element`（没有电气端口与原语），`Line` 只通过 `route` 的 `Tower` 节点引用它，并带挂点下标；同一杆塔可被多条线路引用，各条线路挂在不同的挂点上，挂点本身不产生引脚、节点或电气对象；三相线路是三条单导线的 `Line`，同塔同端时装配成一只 3 端口 π 型网络，不同塔或不同端元件时各自成组；两组三相挂在同一座塔上（六相）时按两组的端元件分别成组，组间互感不建模；越界或不存在的 `route_port` 被拒绝（`BadRoutePort`），一条线路里同一座塔至多出现一次；删除塔会从所有引用它的 `route` 里摘除，删除线路不删除共享塔。
- **开关**：状态变化只产生数值级失效（core 的 `EditReport.level == Numeric`），不推进 `topoEpoch`；任意分合组合都不触发结构检查错误；分合后请求隐式欧拉窗口。
- **时间**：仿真刻恒 0.1 s；`achieved_speed` 与实际一致；暂停不推进但编辑生效；高流速下快照仍 10 Hz；求解失败时时间停住、状态不被静默推进。
- **负荷注入**：刷新在预算内、轮转覆盖所有脏负荷；注入电流以 `Complex(Const(re), Const(im))` 写入，实部/虚部都与给定 S 一致（不是实值 `Const`）；注入功率符号正确（负荷取负）；低电压保护生效；`modify_element` 的失效等级恒为右端级。
- **显示表**：行与快照一一对齐；行数、单位、度量编号稳定；结构变化且 `finish_edits` 成功后 `table_version` 前进；`finish_edits` 失败时保留旧表、模型增量照发、表中失效行取 0；`Snapshot` 不出现 NaN/Inf。
- **告警**：规则求值不按类型分支；id 由 `(code, 主体集合)` 决定、条件持续时不抖动；聚合规则生效（不逐栋发未取电告警）；阈值与 `features.md` 一致。
- **编辑**：命令短路时已应用部分不回滚且模型增量如实反映；撤销/重做只覆盖建造类命令；状态操作不产生撤销项；同一元件的两个引脚之间、同一引脚两端的线路被拒绝。线路路由按 `RouteNode` 顺序应用，挂点下标越界即拒绝；删除元件会连带删除接在其引脚上的线路，撤销后一起恢复；移动、旋转、改参数或删除杆塔后引用它的线路长度与数值同步更新，组的成员不变；改一条成员的 route 让骨架或端锚点变化时，批末重识别会拆组/并组，旧的 `UnitBinding` 按键删除、新的按键写入，撤销后恢复原分组。
- **存档**：`GameSession::to_bytes` → 读档解码往返后模型、core 世界（含配置）、绑定表、运行状态与 UI blob 逐位一致；区块缓存不参与比较、读档后从空缓存重建，且重新生成的地形与存档前逐位相同；`ObjId` 不参与比较，读档后按固定顺序重新发号且撤销栈清空；两次「无编辑、无推进」的保存得到相同字节；损坏的 digest/版本/内容哈希被拒；`core 处编辑中` 时 `to_bytes` 以 `EditsPending` 失败；`World::restore` 失败或绑定表任一句柄不合法时读档整体失败、主菜单不动。线路组不进存档：读档后按模型重新识别，必须与 `Binding` 里的组键、成员数、模式与 `PartKey` 逐项一致，不一致即整档失败。
- **绑定表**：每个节点的归属唯一；每个单位只列自己拥有的节点与元件（允许空单位）；元件拥有自己的全部 `ProtoNet` 节点与计划部件，线路组不拥有节点；每个 `Internal` 网络槽对应的节点都在其所属元件的 `UnitBinding` 里，`WorldGround`/`Earth` 槽对到 `Binding.ground`/`Binding.earth`；每个部件的端子都指向存在的节点或 `None`；线路组单位的部件数等于其模式决定的数目（`Mutual` 为 3，`Resistive` 为成员数），键等于组内最小 `Id<Line>`；`compact`、元件/线路组增量重建与元件重建时的线路组端子重连之后句柄全部有效；绑定表与内存里的 `Assembly` 逐项相同。
- **消息**：编解码往返逐字节一致；非法帧不 panic；序号跳变触发重同步；增量版本不连续被拒绝；模型增量先于 `Table` 到达时旧表继续可用；重同步后状态一致；对象里的 `Id<Proto>`、表中的 `Id<Metric>` 必须在注册表里解析得到，失败时整条对象/消息被拒绝而不是猜测。
- **资源**：单 tick 消息处理与仿真在预算内（仿真刻子预算 6 ms）；竞技场无泄漏；`ObjId` 单调递增且一个编号只对应一个逻辑对象；撤销栈有上限。引擎不设容量常量，但计划编译、符号三角化、图层求值都必须是线性或近线性的，不能因为一个巨大维度预分配定长表。

测试手段：注册表用「构造 → 校验 → 哈希稳定」的纯单测；装配用「原型 + 手写黄金网表」对照与「整体 vs 增量」对照；内容边界用一条端到端用例（只改内容包加原型/地块类型/符号）；地形用「生成 → 打包 → 解包 → `compact` → 卸载重载」的逐位对照与放置闸门用例；仿真语义用「固定小世界 + 固定操作序列」的逐位重放；存档用往返与损坏注入；消息用编解码 fuzz 与「两端对接」的空实现；与 `features.md` 的验收场景对照做一条端到端脚本（放元件 → 接线 → 架线 → 送电 → 存档 → 读档）。

上述手段的 test harness 架构、测试夹具、不变量 oracle、全部游戏操作对应的用例编号与执行策略见 [integration-test.md](integration-test.md)；本文只规定必须守住的不变量，不重复展开用例。

## 与其它 crate 的接口要求

| 对象 | 要求 | 现状 |
|:--|:--|:--|
| `ccineud-core` | 提供内置电气原语与自动失效分级；显式请求「隐式欧拉窗口」（`set_scheme_window`） | 原语 ✅；窗口 ✅ |
| `ccineud-core` | `export_state` 已能整份导出配置、网表、事件与状态；需要 `World::restore(blob)` 在空 World 上整体还原（配置与网表都在 blob 内）与 `World::set_config` 受控改写运行时可调项 | `export_state` ✅；`restore(blob)` ✅；`set_config` ✅ |
| `ccineud-core` | 读显示值只用 `Snapshot` / `Layout` / `StateInfo`；不需要知道游戏对象、原型与状态；`Dynamic` 不可存档，main 不使用 | ✅ |
| `ccineud-core` | 不设容量上限；规模由上层内容与参数决定，非法声明以诊断返回 | ✅ |
| `ccineud-util` | `Id<T>` 类型化索引句柄（竞技场槽位与注册表/原型内的稠密下标共用同一个类型，`T` 只是标记）与带空闲链的 `Slab<T>`（含 `Entry` 与按指定空闲槽位写回的 `insert_at`）；只依赖 `std`，平台无关；句柄不带代数，生命周期由持有者维护 | ✅ 已有 |
| `ccineud-common` | 消息类型、编解码与线格式对象、稳定错误码 `ErrorCode`（含文本键与码段划分）；注册表数据结构（原型、地块类型、标签、度量、单线图符号、地图模型与地图端口锚点、规则与规则程序、表达式与 `Instr` 指令集、原语、地图规格与场景预设、起始场景与 `SceneOp`、结构元件的挂点定义）；纯函数 `mapgen`（图层求值、`generate_chunk`、`build_startup_scene`、放置谓词求值）与 `line_geometry`（挂点解析、识别骨架、长度折线与折线长度）；`content` 模块的 `build() -> Registry`：首版内容包（原型、地块类型、符号、度量、规则、预设、地图规格、场景预设与场景构造器）。只依赖 `std` 与 `ccineud-util`（注册表下标统一用 `Id<T>`），编解码确定性与可 fuzz；`content` 由 Cargo feature 门控、只由 main 启用 | 新建 |
| `ccineud-lib` | 只使用 main 部分：`MainLoop` / `MainConfig` / `MainCtx` / `Storage` / `Outbox`；不碰 window/gfx/text/audio | ✅ 已有 |
| `ccineud-render` | 只经 `ccineud-common` 的 `proto`/`registry` 类型；消费 `RegistryMeta` 的符号、地图模型、地块类型、地图规格、场景预设与挂点描述，以及对象载荷里的引脚地图锚点；把 `RegistryMeta` 当作可整体替换的注册表（启动一次，主菜单内容刷新时重发），在 `Menu` 中清空世界镜像；用同一份 `mapgen`/`line_geometry`（含 `route_point`）做预览；不假设 main 的 tick 与帧对齐 | — |

## 扩展点

- **内容扩展（无需改引擎）**：加元件/线路/地图物/地块类型/标签/符号/地图模型/地图端子锚点/度量/告警规则/统计/地图规格/场景预设/起始场景。验收标准见「不变量与测试」。
- **新原语或新行为**：需要新的电气变体时改 `ccineud-core`（并升存档版本）；需要新的状态驱动器时改 main 的闭集 `Behavior`（首版只有注入）。这是有意的边界，不做脚本化。
- **抽头的地图锚点**：抽头目前只在单线图上创建与接线，接在抽头上的线路在地图上以元件中心为端点；要让它在地图上也有位置，需要给内部网络声明一组可放置的锚点（内容结构）并扩展 `AddTap` 与线路几何，首版不做。
- **图元集合扩展**：渐变、贴图、3D 网格、粒子属于 render 扩展；内容只能用封闭的矢量与挤出图元组合。
- **内容形态**：首版是 Rust 构造器；将来可以换成内嵌数据文件或外部内容包（仍走同一份 schema 与哈希），该决定待定。
- **mod API**：首版先落地只读世界视图（`GameWorld` 的 getter 族）与命令流，二者合起来就是完整的 mod 接口：读走 getter，写走 `Cmd`/`Ops`（`CmdOp`/`RuntimeOp`），不开放可变借用；动态库或 wasm 插件那类外部打包方式在这层之上再加序列化边界，不改 getter 的语义。
- **更多元件**：新元件 = 新原型的原语组合；只有无法用内置原语表达时（真非线性、新界面元件）才需要 core 变体。
- **保护与故障**：在内容层加继电器原型与规则；故障用 `Source`/`Resistor` 的切换实现，事件表可用于定时投切。
- **同塔双回、T 接**：杆塔已是可共享元件且每座塔可声明多个挂点，多回共塔只需内容提供多回塔型（挂点按 `circuit` 分组），把各回线路的 `route` 指向同一批塔的不同挂点并加显示分组；两回两端接在同一对元件上时按「多相线路组」整体成组（双回塔上的六相），接在不同元件上时各自成组、组间互感不建模。T 接需要在线路上增加分支点（线路仍是两端元件），每组自己仍是两端网络。
- **存档压缩与分片**：`GameSession::to_bytes` 的输出里 `core_state` 是体积主体，可在不改变语义的前提下压缩或分片。
- **回放与录像**：命令与操作流本身就是确定性输入；`schema`/`content` 哈希保证重放时原型解析一致。
- **多人/云端**：main 是唯一权威，命令流是天然的同步单位。
