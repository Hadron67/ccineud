# ccineud-main 架构文档

本文是游戏逻辑 crate `ccineud-main` 的架构文档，同时也包含 `ccineud-common`（消息与注册表数据结构、内容包）需要定义的结构。渲染与交互见 `doc/ccineud-render.md`；计算核心见 `doc/ccineud-core.md`；底层库（主循环、消息、存档）见 `doc/ccineud-lib.md`；集成测试方案与 test harness 见 `doc/integration-test.md`；crate 级分工与依赖方向见 `doc/implementations.md`，冲突时以后者为准。

本文是初稿：接口形状、职责边界与消息结构按此确定，实现时补出的细节记到进度文档。文中的具体数值（杆塔档距、布置风格参数、限额的细分）是首版标定值，调整它们不改变本文的结构。

类型与接口声明用 Rust 式语法书写：代码块里的 `struct` / `enum` / `trait` 只示意字段、变体与方法，可见性修饰一律省略，`&mut self` 就是接收者。`u32`、`f64`、`String`、`Vec`、`Option<T>`、`u64` 只是占位：整数、浮点、字符串、动态列表、可空值与 64 位标识，实现按自己的类型替换。`Id<T>` 是 main 内部的槽位句柄（`u32` 下标，定义在 `ccineud-util`），`ObjId` 是跨 crate 的对象编号（`u64` 自增，只在运行时有效、不进存档），两者都不是泛型容器，`T` 只是类型标记；分工见「句柄与竞技场」与「对象编号（ObjId）」。`ProtoId`、`DimId`、`ParamId`、`StateId`、`MetricId`、`MaterialId` 都是注册表内的稠密下标（`u16`），由内容按稳定键排序后分配。本文里 core 的 `World` 一律写 `core::World`，游戏世界状态根写 `GameWorld`，其世界模型写 `WorldModel`。按仓库约定，本文的实现不使用 `Rc`、`Arc`、`Cell`、`RefCell` 与 `unsafe`；共享只经消息，所有权单向。

本文的核心约定是**内容与引擎分离**：main 的引擎只认识对象角色、原语、计划与规则求值器，不知道有哪些元件、哪种地块、哪个建筑；全部内容定义在注册表里：注册表的数据结构定义在 `ccineud-common`，同 crate 的 `content` 模块负责构造它，main 负责校验与解释。新增一种元件、建筑、装饰、材质、符号、地图模型或地图端子锚点属于**内容改动**，不修改 main 与 render 的代码；只有新增原语或新增状态行为才需要改引擎（见「注册表与原型」与「扩展点」）。

## 定位与约束

`ccineud-main` 是游戏规则的唯一权威：它持有世界（地图、站址、线路、元件、端口、导线、地图物）、时钟、开关与分接头状态、统计、告警、撤销栈与存档内容，把玩家的编辑翻译成 `ccineud-core` 的网表编辑与推进，把结果整理成给渲染的显示数据。

- **平台无关。** 不引用窗口、绘制、输入、音频与 DOM，也不直接读写文件、线程与系统时钟；web 上整棵 Rust 依赖编译进 Worker 的 wasm 实例（`ccineud-lib` 的 main 部分 + `ccineud-core` + `ccineud-main` + `ccineud-common` 及其 `content` feature）。所有平台能力经 `ccineud-lib` 的 `MainLoop` / `MainCtx` / `Storage` 与 `ccineud-common` 的消息取得。
- **只实现 `MainHandler::step`。** 没有其它生命周期回调；`step` 在 Worker 线程上被 `MainLoop` 调用（原生是 `MainLoop::spawn` 起的后台线程），一 tick 处理一批消息、若干仿真刻与一批出站消息。
- **不吃电气规则。** 电压、潮流、连通性、参考点、孤岛、求解与诊断全部由 `ccineud-core` 给出；main 不判断「这样接行不行」，也不在操作前做电气检查。main 只做「装配」：把游戏对象翻译成 core 的节点、元件与端子，并在编辑时维护这层映射。
- **内容与引擎分离。** 引擎里没有 `ElementKind`、`TileKind`、`Building`、`SiteType` 这类内容枚举。元件、线路、站址、地图物、材质、符号、参数 schema、度量与告警规则都是注册表里的数据；装配是「原型 → 原语子图」的通用解释，编辑与显示按 `ProtoId + 参数 + 状态` 处理。引擎保留的闭集只有四样：对象角色、电气/结构/空间/数值原语、状态行为、规则求值器。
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
| 世界规模 | 数百站址、数千元件、数千负荷 | 与首版验收场景一致 |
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
| 原型 | 母线、断路器、变压器、居民楼、站址样式、装饰 | main 装配/编辑；render 面板/表单 |
| 材质与地图预设 | 草地、水面、道路、江湾、海湾 | main 生成；render 绘制 |
| 符号与地图模型 | 断路器符号、变压器符号、冷却塔三维模型 | render 三角化 |
| 度量与规则 | 电压偏差、负载率、未取电、无接地 | main 求值；render 格式化 |
| 数据表 | 导线型号、负荷曲线、电压配色、限额 | 两侧只读 |
| 预设与开局 | 220 kV 户外站、Dyn11 配变、种子电网 | main 构造 |

### 分层

```mermaid
flowchart TB
    runtime["runtime<br/>Game、模式状态机、消息分发"] --> edit["edit<br/>命令批、校验、撤销"]
    runtime --> sim["sim<br/>时钟、推进、注入刷新、显示表、统计"]
    runtime --> session["session<br/>GameSession、GameMode、ContentSource、GameConfig"]
    runtime --> store["store<br/>存档、设置、GameSession 字节流"]
    session --> game["game<br/>GameWorld 状态根与只读视图"]
    edit --> model["model<br/>WorldModel：地图、站址、元件、线路、端口、导线"]
    edit --> assemble["assemble<br/>装配、增量维护、绑定表"]
    edit --> game
    sim --> assemble
    sim --> model
    game --> model
    game --> sim
    model --> registry["registry<br/>注册表、材质、度量、规则"]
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

依赖单向向下：`registry` 与 `prim` 是纯数据与纯函数；`plan` 依赖 `registry`/`prim`；`model` 里的 `WorldModel` 依赖 `registry`（只读）；`assemble` 依赖 `model`、`plan`、`core`；`sim` 依赖 `assemble`、`core`、`registry`；`game` 组合 `model`/`assemble`/`sim` 并定义状态根 `GameWorld`；`game/view` 只读借用 `model`/`assemble`/`sim` 的字段、不提供可变入口，也不被 `edit`/`store`/`runtime` 依赖；`session` 在 `game` 之上加 `Registry`、`GameConfig`、`GameMode` 与 `ContentSource`；`edit` 依赖 `game`、`model`、`assemble`、`registry`；`store` 依赖 `session`/`game`、`model`/`assemble`/`sim`（codec 读取字段）、`core`（`export_state` / `restore`）、`common` 的线格式与 `lib` 的 `Storage`；`runtime` 组装全部并实现 `MainHandler`。`common::proto` 不依赖 `model`（消息是扁平数据），由 `runtime` 做双向转换；`content` 只依赖同 crate 的 `proto`/`registry`，由产品侧的 `ContentSource` 在启动时调用 `content::build()`，`Game` 负责加载、校验与刷新；render 依赖 `ccineud-common` 但只用 `proto`/`registry`，不启用 `content` feature，仍从消息里拿注册表。`registry` 里另有两个纯函数子模块：`mapgen`（图层求值、材质规则、地图物生成与放置谓词求值）与 `line_geometry`（挂点解析、路由骨架、线路端点、折线与长度），main 与 render 都调用同一份实现，保证预览与权威校验不分叉。

### 模块清单

| 模块 | 内容 |
|:--|:--|
| `id` | 句柄、竞技场（`Slab<Slot<T>>`）、`ObjId` 分配与反查、墓碑 |
| `registry` | 注册表、原型索引、材质/度量/标签/数据表、规则、内容哈希、启动校验 |
| `prim` | 原语定义、表达式 AST 与栈式程序、维度展开辅助 |
| `plan` | 原型 × 维度 → `BuildPlan`、计划缓存、部件编号 |
| `model` | `WorldModel`、模型版本、对象注册与 `ObjId` 反查 |
| `model/map` | 地形块缓存、`ChunkEdit` 应用、材质查询；图层求值与放置谓词委托给 `common::registry::mapgen` |
| `model/site` | 站址、地块、设备块/外观块与通用打包 |
| `model/element` | 元件实例（含居民楼与杆塔等站外结构）、端口、抽头、架空线挂点、地图端口锚点、放置 |
| `model/line` | 线路、路由节点（含挂点引用）、导线型号、架设点、线路组识别（纯派生） |
| `model/prop` | 地图物（装饰、外观件） |
| `model/connect` | 端口、引脚（含地图锚点）、导线、电气网络推导 |
| `model/bundle` | 显示分组、台区子框 |
| `model/params` | 参数值、状态值 |
| `assemble` | 装配入口、增量维护、绑定表 |
| `assemble/line` | 线路组的多相 π 型装配（$n$ 端口互感网络 + 两端电容网络）与矩阵重算 |
| `assemble/net` | 引脚并查集与节点 |
| `assemble/binding` | 绑定表（网络/部件 ↔ core 句柄、所有权）、校验与重映射 |
| `sim` | 时钟与流速、推进、注入刷新、显示表、告警、统计、历史 |
| `sim/scene` | 显示表与快照抽取（度量访问器） |
| `edit` | 命令批、校验、提交、撤销栈 |
| `game` | `GameWorld` 状态根 |
| `game/view` | `GameWorld` 的只读 getter 族与 `ObjId` 反查（mod API 面） |
| `session` | `GameSession`、`GameMode`、`GameConfig`、`ContentSource` 与会话生命周期 |
| `store` | 存档入口、槽位、设置、`GameSession` 编解码与读档流程 |
| `runtime` | `Game`（`MainHandler`）、模式状态机、消息路由、出站队列 |
| `common` | `ccineud-common` 的再导出、注册表适配、`mapgen`/`line_geometry` 的再导出与 `ObjId` ↔ 句柄转换（消息与注册表类型定义在 `ccineud-common`） |

## 术语映射

| 概念 | 代码 |
|:--|:--|
| 游戏实例（组合根） | `Game`：实现 `MainHandler`；持有内容来源、`GameConfig`、编号高水位、协议状态与当前 `GameMode`；不直接持有世界 |
| 游戏模式 | `GameMode`：`Boot { registry }` / `Menu { registry }` / `Playing { session, slot }` / `Fatal` |
| 游戏会话 | `GameSession`：一次「开局/读档 → 退出到主菜单」的生命周期；持有世界与注册表 |
| 状态根 | `GameWorld`：`WorldModel` + `Simulator` + `RunState` + 渲染 UI blob；是存档的主体 |
| 只读世界视图 | `GameWorld` 的 getter 族（`game/view`）：世界元素、线路组、绑定表与运行状态的只读入口，测试与 mod API 共用 |
| 世界模型（内容） | `WorldModel`：地图、站址、元件、线路、地图物、引脚、导线、显示分组与模型版本 |
| 运行状态（时钟与运行） | `RunState`：仿真时间、流速、暂停、统计、告警、撤销栈；由 `GameWorld` 持有 |
| 会话仿真配置 | `core::Config`：由 `GameWorld.sim.core` 持有并随 core 存档 blob 保存；产品路径不改，testkit 只注入运行时可调项 |
| 游戏配置 | `GameConfig`：新会话的配置模板与上次流速/地图等；`last_speed`/`last_map` 从 `settings` 刷新，不进存档；由 `Game` 持有 |
| 仿真器 | `Simulator`：持有一份 `core::World`、装配映射与绑定表；由 `GameWorld` 持有 |
| 注册表 | `Registry`：原型、材质、度量、单位、标签、数据表、规则；不可变，带内容哈希；`Menu` 时由 `Game` 持有，`Playing` 时移入 `GameSession` |
| 原型 | `Proto`：一种元件/线路/站址/地图物的数据定义；`ProtoId` 是它的稠密下标 |
| 预设 | `Preset`：原型的参数默认值集合（如「220 kV 户外」「Dyn11」） |
| 维度 | `Dims`：原型声明的结构维度（导体数、相数……）的取值 |
| 参数 | `ParamSet`：按原型 schema 的定长值表（建造参数） |
| 状态 | `StateSet`：按原型状态槽的定长值表（开关、分接头、机组、投切） |
| 原语 | 电气原语（core 的 `ElementData` 变体）、结构原语、空间原语、数值原语 |
| 构建计划 | `BuildPlan`：原型 × 维度展开出的扁平原语序列与表达式程序 |
| 装配 | `assemble(&WorldModel, &Registry) -> Netlist` 与增量维护的 `Assembly` |
| 元件实例 | `Element`：原型 + 维度 + 参数 + 状态 + 端口 + 挂点 + 两个视图的放置；站内元件与站外结构（杆塔）同构 |
| 线路 | `Line`：跨站址的单导线两端元件，路由由拐点与「杆塔 + 挂点」给出 |
| 线路组 | `LineGroup`：装配期由模型自动识别的多相线路，成员是若干 `Line`，按 $n$ 端口 π 型装配；派生结构，不是对象、不进存档 |
| 杆塔 | `Element`：站外结构，没有电气端口与电气原语，但有架空线挂点；被线路的路由节点引用，可多回共用 |
| 路由节点 | `RouteNode`：线路路径上的一项，无杆塔的拐点，或对杆塔元件上某个挂点的引用 |
| 挂点 | `RoutePort`：站外结构上的架空线几何锚点（不是引脚、不导电）；一站外元件可有多个，`route_port` 是它在元件内的下标 |
| 地图物 | `Prop`：纯地图外观对象（树、围栏、车辆） |
| 端口 | `Port`：元件/线路的对外连接点；分固定端口、抽头、线路端 |
| 引脚 | `Pin`：端口的运行时连接点，导线接在引脚上 |
| 地图锚点 | `Pin.map`：引脚在地图上的三维位置，由注册表端口锚点与元件放置解析；为空表示该引脚不落图 |
| 子树/抽头 | 原型内部网络上的动态连接点（母线、接地网、电缆接头） |
| 导线 | `Wire`：两根引脚之间的理想连接（无阻抗） |
| 电气网络（节点） | `Net`：引脚经导线与同一内部网络抽头合并出的等价类；一个 `Net` 对应一个 core 节点 |
| 地 | 全局「地节点」（core 参考节点）与每站「站接地网」 |
| 站框 | `Frame`：站址在单线图里的矩形 |
| 台区子框 | `SubBox`：单线图里的布局分组框 |
| 显示分组 | `Bundle`：三相回路、单线/展开、成组/拆组的显示单位 |
| 材质 | `Material`：地块的表面类型与属性位（可建设、可立塔、水面、道路……） |
| 地图预设 | `MapPreset`：图层 + 材质规则 + 地图物规则 |
| 显示表 | `SceneTable`：给渲染的量表（行 = 对象 × 度量） |
| 度量 | `Metric`：一条可取值的量定义（单位、小数位、取值来源） |
| 快照值 | `SceneValues`：与显示表逐行对齐的一组 `f32` |
| 绑定表 | `Binding`：网络/部件 ↔ core 句柄的读数索引与所有权表，随 `GameWorld` 一起编码 |
| 对象编号 | `ObjId`：跨 crate 的对象身份，运行时自增、永不复用、不进存档；main 内部仍用槽位句柄 |
| 命令 | `EditCmd`：建造/接线/参数/改名等进入撤销栈的编辑 |
| 运行操作 | `RuntimeOp`：状态槽、流速等不进撤销栈的操作 |
| 诊断 | `Diag`（core 的 `Diagnostic` 映射）与 `Alarm`（main 按规则判定） |
| 会话状态（线协议） | `SessionState`：引导、菜单、运行、错误；由 `GameMode` 与 `RunState` 派生 |

## 世界模型

### 基础类型与常量

```rust
struct DiagramPos { x: i32, y: i32 }        // 单线图坐标，1/4 图面单位
struct GeoPos { x: f64, y: f64 }            // 地图平面坐标，米；地块边长 16 m
struct GeoPos3 { x: f64, y: f64, z: f64 }   // 地图三维坐标：平面 x/y + 离地高度 z（米）
struct TileRect { x: i32, y: i32, w: i32, h: i32 }
enum End { From, To }
struct Attach { side: u8, offset: f32 }     // 站框边缘的架设点：边号 + 沿边偏移（0..1）
struct RoutePort { pos: GeoPos, height: f32 }  // 架空线挂点：相对塔位（占地中心）的未旋转偏移 + 离地高度
struct ConductorType(u16)                   // 导线/电缆型号：注册表数据表的行号
struct ProtoId(u16)
struct MapPresetId(u16)                     // 地图预设下标
struct Dims(Vec<u32>)                       // 按原型的 dims 顺序；导体数、相数等
struct MaterialId(u16)
```

地块边长 16 m 是首版常量，写在内容里以便调整；地图与单线图的单位换算只发生在装配与视图边界，模型内部不混用两种坐标。

### 句柄与竞技场

main 的句柄与 `ccineud-core` 同形：一个 `u32` 槽位下标，不带代数（generation）；两侧的句柄与槽位容器都来自 `ccineud-util`。无代数的代价是槽位复用后旧句柄会静默指向新对象，所以句柄只在 main 内部短距离使用，生命周期由 main 自己维护；跨 crate 的对象身份另用 `ObjId`（见下节）。

```rust
struct Id<T> { index: u32 }                  // 槽位下标；T 只是类型标记（`ccineud-util`）
struct Slot<T> { obj: ObjId, value: T }      // `Slab` 槽位里的载荷：对象 + 它的编号
// 每个对象类一个竞技场：`sites: Slab<Slot<Site>>` 等（`Slab` 来自 `ccineud-util`）
```

- 分配优先复用空闲槽位（空闲链，后进先出），新对象带着 `WorldModel` 分配的 `ObjId` 一起作为 `Slot<T>` 写进 `Slab`；删除把整个槽位交还空闲链。`Slab` 自己不发号。
- 句柄不带代数：槽位空时解引用被拒绝（越界或空槽都算「不存在」），槽位一旦被复用就无从分辨旧句柄。main 自己的规则是**删除对象时同步清掉模型里对它的全部句柄与引用**，撤销持有对象快照、异步存档持有 `GameSession::to_bytes` 编出的字节，不靠句柄判活（见「撤销与重做」）。
- 各对象的句柄都是 `Id<T>` 的别名：`SiteId = Id<Site>`、`ElementId = Id<Element>`、`LineId`、`PropId`、`PinId`、`WireId`、`BundleId`、`SubBoxId` 同理。竞技场按类型分开（站址、元件、线路、地图物、引脚、导线、显示分组、子框），每个是独立的 `Slab`，句柄类型互不通用。
- 遍历一律按 `index` 升序（`Slab` 的迭代器天然如此）；需要「按内容排序」时用显式排序键（如 `(site, element)`），不用哈希。
- 不提供跨竞技场的对象图；引用一律是句柄，解引用时只判越界/空槽并转成诊断或忽略。

### 对象编号（ObjId）

渲染不能持有 main 的槽位句柄：槽位会被复用，渲染发出的旧下标在 main 侧无法分辨。因此 main 给每个对象另发一个自增编号，作用与 Minecraft 实体的 networkId 相同；它只是两侧同步用的编号，不写进存档：

```rust
struct ObjId(u64)                            // main 实例内自增、永不复用；不进存档
enum ObjSlot { Site(SiteId), Line(LineId), Element(ElementId), Prop(PropId),
               Pin(PinId), Wire(WireId), Bundle(BundleId), SubBox(SubBoxId) }
```

- **分配**：对象创建时从会话的 `WorldModel.next_obj` 取号并 +1；`Game.ids` 是跨会话的高水位，进程刚起时为 0，新建世界与读档都以它为 `id_base`，会话销毁也不回退。删除不退号，撤销不换号；读档按固定顺序给读入的对象重新发号，结束后 `next_obj = id_base + 读入对象数`，并把 `Game.ids` 推到该值。一个编号在本实例内只属于一个逻辑对象：撤销恢复同一对象是唯一的重现，其余情况下编号永不落到另一个对象上，跨过读档/跨会话的旧命令也只会解析失败。分配顺序只由模型决定（新建按创建顺序、读档按竞技场类型顺序 + 槽位升序）。
- **存址**：每个占用槽位记住自己对象的 `ObjId`（槽位载荷 `Slot.obj`），`WorldModel.objects` 是 `ObjId → ObjSlot` 的反查索引。两者都只服务消息边界、都是运行期状态：不存进存档，读档时随发号一起重建。
- **边界**：出站消息（`WorldFull` / `WorldDelta` / `Table` 的 `Subject` / `Ack` / `Diag` / `Alarms` / `Log`）与入站命令（`EditCmd` / `RuntimeOp`）一律用 `ObjId` 指代对象；`runtime` 做 `ObjId ↔ 句柄` 的翻译，其余模块只见句柄。渲染侧同理：对外只认 `ObjId`，内部用自己竞技场的普通句柄（见 `ccineud-render.md`）。
- **撤销保留编号**：撤销重建对象时沿用墓碑里的 `ObjId`，槽位空闲就写回原槽位、否则分配新槽位并重写模型内引用；渲染手里的编号与选择因此一直有效，不需要重同步。
- **解析失败即报错**：已删除对象的 `ObjId` 只有在撤销/重做把它恢复之前查不到；恢复后重新可见，并且仍是同一对象。同一编号不会命中新对象，所以渲染发来真正失效的编号时返回 `UnknownObject`。

骨架：

```rust
struct WorldModel {
    seed: u64,
    map: TileMap,
    sites: Slab<Slot<Site>>,             // 竞技场 = Slab<Slot<T>>；槽位载荷含 ObjId
    lines: Slab<Slot<Line>>,
    elements: Slab<Slot<Element>>,       // 站内元件与站外结构（杆塔）
    props: Slab<Slot<Prop>>,             // 纯地图外观
    pins: Slab<Slot<Pin>>,
    wires: Slab<Slot<Wire>>,
    bundles: Slab<Slot<Bundle>>,
    subboxes: Slab<Slot<SubBox>>,
    next_obj: u64,                       // 下一个 `ObjId`；运行期状态，不进存档
    objects: BTreeMap<ObjId, ObjSlot>,   // 派生反查索引，读档时重建
    version: u64,                        // 模型版本：任何一批模型改动提交后 +1（不论 core 的 `finish_edits` 是否接受）
}
```

`WorldModel.version` 是**模型版本**而不是 core 提交版本：只要模型有改动就递增，消息里带它用于重同步与「显示表是否过期」的判定（见「消息协议」）。`finish_edits` 被拒时版本仍前进、增量照发，但 `Table` 延迟到下一次成功提交；失败语义见「提交与重建」。`GameWorld` 是包住 `WorldModel`、`Simulator`、`RunState` 与 UI blob 的状态根，见「存档与设置」。

### 地块与地图

地图是无限的，按地块（tile）组织，渲染与生成都以「块」（chunk）为单位：

```rust
struct TileMap { preset: MapPresetId, edits: BTreeMap<ChunkKey, ChunkEdit> }   // 种子在 WorldModel.seed
struct ChunkKey { cx: i32, cy: i32 }
const CHUNK: i32 = 32;                                  // 32 × 32 地块

struct Tile { material: MaterialId, elevation: u8, variant: u8 }               // 4 B
struct ChunkEdit {
    material: BTreeMap<u32, MaterialId>,   // 地块下标（cy * CHUNK + cx）→ 覆盖材质
    removed: BTreeSet<u32>,                // 删除的生成装饰物下标；下标由 mapgen 的块内顺序决定
}
```

- 瓦片只存三个通道：**材质**（地表类型，`MaterialId`）、**高程**、**变体**（外观轮换）。没有 `TileKind`、没有固定的 `TileFlags` 位，也没有占用通道：占用由模型里站址/元件/地图物的占地图在查询时派生，不进地形数据。
- 材质表在注册表里：每种材质有外观（颜色/图案）与一组**属性位**（可建站、可建楼、可立塔、水面、道路、桥、保护区……）。属性位的 id 也由内容定义，引擎与规则都只按谓词引用，不认识具体名字。
- 可建设性是**谓词**而不是查表：站址、元件、地图物的原型各自在 `PlaceRules.predicate` 里声明谓词，求值输入是地块材质的属性位、高程/坡度、占用与距离场（谓词在足迹的每个地块上求值，语义由 `Predicate` 显式给出）。求值器与图层生成同在 `ccineud-common` 的 `mapgen` 里，main 在放置时求值并校验，render 用同一份实现做预览。
- 地形、水系、道路、土地利用与既有建筑都由 `(seed, cx, cy)` 经确定性哈希与图层求值生成：没有系统随机、没有外部资源文件，同一份种子在任何平台生成同一块地。两张起始地图是两份 `MapPreset` 数据，不是手绘数据。
- 生成物（树、围栏、既有建筑等装饰）属于地形管线，不是 `WorldModel` 对象：`MapPreset.props` 的规则由 `mapgen` 按块生成一张有序装饰表，随 `Terrain` 消息下发；装饰不可选中、不可编辑，也不进存档。玩家放置的装饰物走 `Place`，生成真正的 `Prop` 对象。
- 玩家对地图的改动（拆房、铺地）记为 `ChunkEdit`：材质覆盖 + 删除的装饰物下标，覆盖在生成结果上。存档只需要种子与覆盖，不需要整张地图，也不需要装饰表。
- 渲染按可见范围请求地形块（近景要完整地块，远景的抽稀由 render 自己做），main 生成并缓存 LOD0 数据；main 不保存渲染的网格，也不决定分块缓存策略。
- 地图生成管线（图层类型、材质规则、地图物规则）见「注册表与原型」；求值顺序与图层依赖由注册表在加载时定死，保证确定性。

### 站址与区域

```rust
struct Site {
    proto: ProtoId,                        // 站址样式（厂站/负荷区/外观/布局参数都在原型里）
    name: String,
    tiles: TileRect,                       // 地块位置、长宽
    rot: u8,                               // 0/90/180/270
    style: ParamSet,                       // 原型的布局参数：户外/户内、单列/双列等
    frame: Frame,                          // 单线图里的站框
    elements: Vec<ElementId>,              // 站内全部元件（含居民楼；不含站外结构）
    subboxes: Vec<SubBoxId>,
    plan: Vec<PlanBlock>,                  // 派生：地图上的设备块与外观块
}

struct Frame { pos: DiagramPos, size: DiagramPos }
struct PlanBlock {
    element: Option<ElementId>,            // Some = 该元件的设备块；None = 站址外观块
    rect: TileRect,                        // 地块矩形
    block: Option<u16>,                    // 外观块的样式下标；设备块为 None（外观取元件的 Visuals.map）
    height: u8,
    style: u8,
}
struct SubBox { site: SiteId, pos: DiagramPos, size: DiagramPos, label: String }
```

`SubBox` 是纯布局分组，不进装配、不影响电气；`pos`/`size` 用单线图坐标。

- 站址本身不导电，不参与电气计算；它只是站内元件的容器，也是地图与单线图的对应单位。「厂站」与「负荷区」不是引擎里的类型，而是站址原型的标签与外观：围墙、街道、房屋轮廓都由站址原型与外观块的地图外观决定。
- 站外结构（首版是杆塔）不属于任何站址：它们直接挂在 `WorldModel.elements` 里（`Element.site = None`），不进 `Site.elements`，不参与站址装配与平面布置，也不随站址删除。
- 接地网是站内的一种元件（某个带 `grounding` 标签的原型，每站至多一个，由校验保证），不是站址字段；站有没有接地由它是否存在决定。无论如何每站都有一个合成的**站接地网节点**（见「电气装配」），接地网元件只是把它连到地。
- `plan` 是**站内平面布置的派生结果**：每个站内元件在站点平面里有一个**设备块**（`element = Some`，尺寸取原型的 `PlaceRules.footprint`），另有站址与元件原型声明的**外观块**（开关场分区底色、主控楼、道路、冷却塔、烟囱、围墙等，`element = None`）。两类块的位置都由优先级与锚点决定，外观块另有出现条件（`when`）；main 只保留一个**通用打包器**（按优先级与锚点摆放、必要时扩建站址），不按元件类型分支。
- 元件的地图位置有两种来源：**显式放置**（`Element.placement.map = Some`，玩家在地图上移动、旋转或建造时给出；不生成设备块）与**自动打包**（`placement.map = None`，位置取 `Site.plan` 里该元件的设备块矩形）。显式放置的元件是打包时的固定障碍；`MoveMap` 把自动放置的元件改为显式放置，并从 `plan` 里移除它的设备块。自动设备块的旋转取站址的 `rot`，显式放置用命令里的 `rot`。站内全部元件都有地图占地与 `Visuals.map` 三维模型，地图视图逐台绘制设备，而不是只画一个平面块。
- 打包顺序只由模型决定：先放显式放置的元件，再按 `(priority 降序, 原型键, ElementId)` 放自动设备块，最后按外观块的优先级与锚点摆放。设备块之间不重叠；外观块是视觉层，分区底色允许落在设备块下方，实体外观（建筑、冷却塔等）的尺寸与锚点由内容保证不压住设备。容不下时扩建站址并记一条信息告警。
- 地块大小由玩家设定；不足以容纳打包后的 `plan` 时自动扩建并记一条信息告警。朝向与布置风格由玩家选，都是原型参数。
- 负荷区没有围墙，`plan` 由街道、房屋与居民楼的设备块组成；居民楼是元件（见下节），同样有设备块、地图模型与地图端子。

### 元件与线路

**元件实例。** 一个 `Element` 就是「原型 + 维度 + 参数 + 状态 + 端口 + 挂点 + 两个视图的位置」。居民楼、站用变、分布式电源与站外杆塔都走同一套结构：

```rust
struct Element {
    proto: ProtoId,
    preset: u16,                      // 原型里的预设索引：参数默认值 + 显示名
    dims: Dims,                       // 导体数/相数等结构维度
    site: Option<SiteId>,             // 电气归属：厂站/负荷区；None = 站外结构（杆塔）
    placement: Placement,             // 地图与单线图的位置互相独立
    params: ParamSet,                 // 建造参数，按原型 schema
    states: StateSet,                 // 运行状态，按原型状态槽
    ports: Vec<PinId>,                // 固定端口，按原型端口顺序
    taps: Vec<PinId>,                 // 抽头：挂在原型声明的内部网络上
    route_ports: Vec<RoutePort>,      // 架空线挂点（站外结构），按原型顺序即 `route_port` 下标
    bundle: Option<BundleId>,         // 显示分组
}

struct Placement {
    diagram: Option<(DiagramPos, u8)>,     // 单线图坐标 + 旋转
    map: Option<(TileRect, u8)>,           // 地图占地 + 旋转；None = 站内元件由打包器分配
}
```

- `dims` 决定结构（导体数/相数），与 `features.md` 的「端子而非相」一致：引擎只认维度值，不认「三相」这个语义；三相只是「维度 = 3 + 原型的接法展开」。线路不在此列：一条 `Line` 是单导线，三相线路是三条独立的 `Line`（装配时识别成一组多相 π 型，见「多相线路组」）。
- `params` 是建造参数（容量、电压比、阻抗、户数、曲线……），进撤销栈；`states` 是运行状态（开关位置、分接头、机组出力/励磁、投切组数），不进撤销栈。
- **每个元件都有地图模型与地图端子锚点。** 地图模型是 `Visuals.map` 的 `MapShape`（挤出体/圆柱/圆锥/广告牌组合），地图端子锚点是 `Visuals.map_ports` 的局部三维位置；两者都是注册表数据，引擎与 render 都不按类型选图。创建、`SetParams`、`MoveMap` 与旋转后，main 把每个固定端口解析成 `Pin.map`（地图绝对坐标，见「端口、引脚与电气网络」）。站内元件与站外结构走同一套字段，区别只在 `site` 与放置来源。
- 居民楼就是「带地图占地与 `load`/`dwelling` 标签的元件」：地图视图画建筑轮廓，单线图在 `Placement.diagram` 或自动布局位置画负荷符号；电气上就是每相一只电流注入。合并后不再有独立的 `Building` 类型，`Site.elements` 与消息、存档、显示表里都只有一种元件。
- **站外结构也是元件。** `site = None` 的元件（首版是杆塔）没有电气端口、抽头与电气原语，不参与任何站的装配，也不进单线图（`Placement.diagram = None`）；它只有地图占地、参数（塔型、高度、横担）、外观与**架空线挂点**（`route_ports`）。放置、移动、旋转、改参数、删除、撤销、存档与消息全部走元件与 `Place`/`MoveMap`/`SetParams`/`Remove` 的通用路径，引擎里没有「杆塔」分支，`tower` 只是内容里的标签。
- **挂点只属于站外结构。** `route_ports` 在元件创建时按原型 `route_ports` 的顺序解析成形（偏移与高度由参数表达式求值），顺序即 `route_port` 下标，`SetParams` 后重新求值；挂点的条数与顺序是原型结构，与端口一样是稳定契约，参数只能改位置与高度、不能增删挂点，不同塔型用不同原型或预设表达。挂点不是引脚：不参与网络合并、不产生 core 节点、不能接导线，也不进显示表与告警主体；它只是「架空线挂在塔上哪个点」的几何锚点。站内原型声明挂点是内容错误（见「校验、哈希与版本」）。
- 单线图表示完全由数据决定：原型的 `visuals` 给出符号 id、状态变体、端口布局与默认图面尺寸；`Placement.diagram` 为空时按原型尺寸在该站/子框内自动找空位。地图表示同样完全由数据决定：`visuals.map` 是三维模型，`visuals.map_ports` 是端子锚点，`Placement.map`（或站址设备块）给出放置。两个视图的图形互不推导，引擎不按类型选图形，也没有「居民楼画法」这类代码。
- 端口顺序由原型声明且稳定：装配、绑定表、显示表都按这个顺序编号，读档与增量重建依赖它不变。

**线路。** 线路是唯一跨站址的电气对象，仍是独立角色（几何与两端归属与站内元件不同）；一条 `Line` 是一根单导线，它的电气等效电路由装配期识别出的**线路组**给出（见下文「多相线路组」）：

```rust
struct Line {
    proto: ProtoId,                   // 线路原型：两个 `LineEnd` 端口的约定；不声明原语计划
    from: SiteId, to: SiteId,
    conductor: ConductorType,         // 导线/电缆型号（注册表数据表行号）
    route: Vec<RouteNode>,            // From → To 的路由：拐点与「杆塔 + 挂点」
    attach: [Attach; 2],              // 两端在站框边缘的架设点（边 + 沿边偏移）
    params: ParamSet,                 // 高级参数覆盖：单位电阻/电抗/电容/相间耦合系数/载流量
    ports: Vec<PinId>,                // [From, To]
    bundle: Option<BundleId>,         // 同一回路的显示分组
    length_km: f64,                   // 派生：`line_geometry` 给出的折线长度（成员自己的挂点折线）
}

enum RouteNode {
    Waypoint(GeoPos),                 // 无杆塔的路径拐点（电缆沟、架空线拐弯）
    Tower { tower: ElementId, route_port: u32 },   // 杆塔元件 + 该元件上的挂点下标（`Element.route_ports` 的下标）
}
```

- 一条 `Line` 是一根单导线；三相线路是三条独立的 `Line`，同一回路的三个 `Line` 默认放进同一个 `Bundle`，单线图按分组只画一条。线路没有 `dims`；装配不按导体展开，而是把同一回路的多条 `Line` 识别成一组，装成一只 $n$ 端口 π 型网络（见下文）。
- **路由节点的坐标由挂点给出。** 先把每个路由节点解析成地图坐标与高度（`Vec<(GeoPos, f32)>`）：`Waypoint` 就是自身坐标、离地高度记 0；`Tower { tower, route_port }` 是「塔位（该元件 `Placement.map` 占地的中心）+ 按放置旋转后的挂点偏移」，由共享的 `line_geometry::route_point` 求出，高度取挂点的 `height`。`route_port` 越界（或该元件没有挂点）即拒绝该批命令（`BadRoutePort`）。`line_geometry` 吃这份序列，返回带各点高度的折线与长度；render 用同一份折线与高度画悬链线。同一份实现另给出**路由骨架**（挂点下标不进骨架，见下文），供线路组识别与组的电气长度使用。
- 线路的地图几何由 `ccineud-common::registry::line_geometry` 纯函数给出，main 与 render 调用同一份实现；`length_km`、组骨架长度与电气参数都从它求出。两端线路端引脚的 `Pin.map` 取它给出的落点（端点 + 高度 0），`route`/`attach`/杆塔变化时随线路几何一起重算。规则：每端取「站址中心 → 第一个外部路由节点（没有 route 时取另一端站址中心）」的线段，与站址足迹矩形求交，多次相交取参数最小者作为端点；`from == to` 与「首节点落在足迹内」报诊断并拒绝建造；线段完全落在足迹内时按退化规则取最近的边界点。弧垂不计入电气长度，`length_km` 是两端点之间二维折线的长度（挂点高度不参与电气长度）。`attach` 只是单线图站框边缘的接线点，不参与长度。`RouteNode::Tower` 只保存对普通元件（杆塔）的引用与挂点下标，不复制塔位与挂点几何。
- 弧垂与档距的显示参数属于导线型号的数据表（`ConductorType` 行的 `sag_ratio` 等列），只用于 render 画悬链线，不改电气参数；具体列由内容定义。相邻两个挂点之间的档按两端高度悬垂，档内含 `Waypoint` 时首版按地面高度处理。
- 杆塔是站外元件（`site = None`），没有电气端口与原语，只有挂点；一个杆塔元件可以被多条线路的 `route` 引用，各条线路按 `route_port` 挂到不同的挂点上，所以多相塔（以及双回共塔）是「一个结构、多个挂点、多条线路」，不需要线路内部的杆塔数组。挂点不是引脚，不做占用校验（同一挂点被两条线路引用只在几何上重叠），由工具挑选未用的挂点。塔的放置/旋转/移动/改参数/删除走 `Place`/`MoveMap`/`SetParams`/`Remove`，引擎里没有杆塔类型分支。
- 自动立塔是编辑工具的行为：按内容里的档距与塔型沿临时路径调用 `Place` 放好杆塔元件，再把它们的编号与挑好的挂点下标写进 `DrawLine`/`SetLineRoute` 的 `route`；三相工具只放一次塔，三条线路共用，各自挂到塔型给出的三个相挂点上。main 只校验结构（站外元件、挂点下标存在、可立塔谓词、一条线路里同一座塔只出现一次），不生成杆塔、也不替工具挑挂点。
- 移动、旋转或改参数（塔型、高度、横担）会改变所有引用它的线路的挂点位置，从而改变它们的 `route` 几何与 `length_km`，这些线路随之重算数值（仍是数值级失效，不动拓扑）；删除塔时 main 把该节点从各线路的 `route` 里摘掉。
- 一条线路的 `route` 里同一座塔至多出现一次；同一座塔的不同挂点留给不同线路（三相、多回）。
- 电缆的 `route` 只含 `Waypoint`，没有杆塔；架空线一般只以 `Tower` 节点转折，`Waypoint` 留给没有杆塔的拐点。
- `bundle` 只影响显示；展开/收起由 `Bundle.expanded` 决定，`Line` 自己不再有 `expanded`。

**多相线路组。** 一条线路的电气等效电路按 `simulation.md` 的输电线模型给出：一段 $n$ 导体线路是 $n$ 端口 π 型网络——串联一只 `MutualNetwork`（$\mathbf R$ 逐端口对角、$\mathbf L$ 满阵），两端各一只对地 `CapacitorNetwork`（$\mathbf C/2$，参考端接地节点）。同一物理回路上的多条 `Line` 在装配时自动识别成同一组，装成**一只** $n$ 端口网络，而不是 $n$ 条互不相干的单导线：

```rust
struct LineGroup {
    lead: LineId,                    // 组内最小 `LineId`，也是组键（`UnitKey::LineGroup`）
    members: Vec<LineId>,            // 升序；下标即相序号
    anchors: [Vec<ElementId>; 2],    // 规范方向后的两端锚点
    skeleton: Vec<RouteShape>,       // 路由骨架
    length_km: f64,                  // 组骨架长度 $\ell$（电气参数用它）
}
enum RouteShape { Waypoint(GeoPos), Tower { tower: ElementId } }
```

- **规范化方向。** 线路端有 `from`/`to` 两个方向；识别前先把每条线路规范到「`SiteId` 较小的一端为 0 端」（`from != to` 由建造校验保证）。绘制方向相反的成员因此仍然并组：比较骨架时把它的路由反序，装配时对调组的端口两端；`Line.from`/`to` 与度量口径本身不变。
- **识别键。** 规范方向后取两项：两端的**端锚点**与**路由骨架**。端锚点 = 与该端线路端引脚同属一个电气网络的全部元件的 `ElementId` 升序去重集合（不看具体端口/抽头；由模型的引脚/网络推导给出，装配第 3 步与绑定校验用的是同一份并查集）。三条线接到同一个三相断路器的三个极时，三端的端锚点都是 `{断路器}`，因此成组；接到三个不同断路器时端锚点不同，各自成线。路由骨架只保留几何拓扑：`Waypoint` 取自身坐标，`Tower` 只取塔的 `ElementId`（`route_port` 挂点下标不进骨架，因为相与相本来就要挂在不同挂点上）。键完全相同的线路归入同一组；端锚点、骨架或成员数只要有一项不同，就拆成各自独立的组——这就是「两端接在同一个元件、中间挂点都在同一座塔上才算一组；挂点不是同一座塔或两端元件不同，就各自成线」。
- **两端必须接线。** 端锚点为空的线路（该端线路端引脚没有导线、没接到任何元件）不参与分组，自成一组：否则两段互不相关的悬空线路会仅因几何重合被误当成多相。
- **成员顺序就是相序号。** 组内成员按 `LineId` 升序编号为 $0..n-1$，对应 π 型网络的端口序号；$n=1$ 退化为单导线 π 型（每端是一只「1 个输入端子 + 参考端」的 `CapacitorNetwork`，与一只对地电容等价）。$n$ 不设上限（例如双回塔上两组三相共六条线接在同一对元件上时就是 6 端口）。
- **组长度不是成员长度。** 组的电气参数用**组骨架**的折线长度 $\ell$：骨架取「两端站址中心 + 全部 `Waypoint` + 全部塔位中心（不含挂点偏移）」，按 `line_geometry` 的同一条端点规则求折线。成员的 `length_km` 仍是各自挂点折线的长度，用于显示、载流量与告警率定，两者只差塔上挂点偏移（数米级）。组的矩阵统一用 $\ell$ 计算：同一物理段要有一个确定的长度基准，否则相间互感会随「用哪条成员的长度」而任意；统一 $\ell$ 也保证 $\mathbf L$、$\mathbf C$ 对称。
- **不是对象。** 组是派生结构：不进 `WorldModel`、不进存档、没有 `ObjId`、不产生消息与显示表行。识别是对 `WorldModel` 的纯函数（`line_groups(&WorldModel) -> Vec<LineGroup>`，按组内最小 `LineId` 升序返回；长度用 `line_geometry` 的纯函数算，不需要注册表），装配、绑定校验、增量维护与显示表共用同一份实现，不允许各自推断。

组的相间耦合系数与单位参数来自导线/电缆型号的数据表，高级参数可逐条覆盖；$\mathbf L$、$\mathbf C$ 的构造见「电气装配」。

**地图物。** 纯外观（树、围栏、车辆等）用 `Prop`，没有电气含义：

```rust
struct Prop { proto: ProtoId, placement: (TileRect, u8), params: ParamSet }
```

地图物与元件共用原型机制（参数 schema、外观、放置谓词），只是没有端口、挂点、不参与装配；存档与消息按对象角色分开，避免给电气路径增加分支。杆塔不是地图物：它被线路引用，是站外元件。

### 端口、引脚与电气网络

连接模型只有两种对象：**引脚**（端点）与**导线**（理想连接）。引脚归属于元件/线路的端口：

```rust
enum PortOwner { Element(ElementId), Line(LineId) }
enum PortRef { Port(u16), TapNet(u16) }   // 固定端口序号 / 原型内部网络上的抽头
struct Pin {
    owner: PortOwner,
    at: PortRef,
    frame: Option<DiagramPos>,            // 单线图位置；线路端为 None，由架设点推导
    map: Option<GeoPos3>,                  // 地图位置（三维锚点）；None = 该引脚不落图、不能在地图上接线
    label: String,
}
struct Wire { a: PinId, b: PinId, bundle: Option<BundleId> }
```

- **固定端口**：原型声明的对外连接点（开关的两端、变压器的各侧、母线的各导体引出、负荷的相/中性）。单线图位置存在 `Pin.frame` 里，创建时取原型的端口布局（`Visuals.ports`），之后可以拖动；线路端为 `None`。地图位置存在 `Pin.map` 里，创建时取原型的 `Visuals.map_ports[port]` 表达式，叠加元件的地图矩形、旋转与高度解析成绝对坐标；站内自动放置的元件在站点 `plan` 打包完成后解析，`plan` 重建时重算受影响引脚的 `Pin.map`；`MoveMap`、旋转、`SetParams` 以及站址移动/改布局导致元件位置变化后同样重算。原型没有给某个端口地图锚点时，该引脚的 `map` 为 `None`。
- **抽头**：原型把某个内部网络声明为可接线（母线导体、接地网、电缆接头），玩家在它上面加连接点；抽头的 `at = TapNet(net)`，同一 `(owner, net)` 上的全部抽头属于同一电气网络。母线的导体数改变时抽头随计划重建并给出告警。抽头没有地图锚点（`map = None`）：它只是单线图上的连接点，接在抽头上的导线只画在单线图。
- **线路端**：`PortClass::LineEnd` 的引脚没有站址字段，端 0 属于 `Line.from`、端 1 属于 `Line.to`（由 `Line.ports` 的顺序决定）。`AddWire` 只允许同一站址内的两个引脚，或一端为落在该站的线路端引脚；跨站、跨线路或接到别站线路端的导线由校验拒绝（`CrossSiteWire`），这是「站址内的一切只连本站网络」的前提。线路组的端锚点读的就是这条线路端引脚所在的等价类（见「多相线路组」）。线路端的地图锚点取 `line_geometry` 给出的该端落点（站址足迹与路径的交点，高度取 0），`route`/`attach`/杆塔变化时重算。
- **地图与单线图是同一组引脚的两个位置。** 地图上的接线与单线图是同一条 `AddWire`，校验规则完全不变；地图只显示 `Pin.map` 非空的引脚，两端都有地图锚点的导线才在地图上绘制。导线是视图无关的模型对象，两个视图各自按手里的锚点画线：单线图用折线走线，地图用两端锚点之间的三维直线段（理想连接，没有型号与弧垂）。
- 电气网络是引脚在「导线 + 同网络抽头 + 端口绑定」下的等价类；每个等价类对应一个 core 节点。固定端口的引脚通过它的 `PortBind` 与内部网络同类，所以母线的固定端口与同一导体的抽头必然合并。元件内部连接（变压器接法、星形中性点、发电机定子接法）只在计划里表达，不在这里。
- 网络是派生结构，不是存档内容；每次装配重建（或按站址增量更新）。
- 没有接线的固定端口仍与其内部网络同类，因此照常得到第 3 步建的 core 节点，只是没有电流，界面上给出「未接线端子」告警；空抽头不产生节点。
- **挂点不是引脚。** 站外结构的架空线挂点（`RoutePort`）只是线路路由的几何锚点：不产生 `Pin`、不参与导线与网络合并、不产生 core 节点，也不进显示表；`AddWire` 只认引脚，不能接到挂点上。挂点与引脚的唯一共同点是「都在元件上、编号稳定」。

### 显示分组

`Bundle` 把「同一回路的线路或导体」绑成一个显示单位：

```rust
struct Bundle { label: String, expanded: bool, members: Vec<BundleMember> }
enum BundleMember { Element(ElementId), Line(LineId), Wire(WireId), Pin(PinId) }
```

- 三相断路器 = 一个 `Element` 带三个导体，天然是同一对象；三相线路 = 三个独立的 `Line`（各自单导线），默认放进同一个 `Bundle` 并共享杆塔元件（各自挂在塔上不同的挂点）；跨对象的成组/拆组用 `Bundle`。`Bundle` 只是显示分组，与装配期自动识别的线路组无关：线路组看的是端锚点与路由骨架，不看成组。
- 单线/展开只是显示切换：`Bundle.expanded` 决定渲染画单线还是逐条线路/逐导体，不改变引脚、导线与装配。不属于任何 `Bundle` 的单体（母线、开关）与站框的展开是 render 本地的显示状态（按 `ObjId` 记，读档清空），不进模型、不进存档。
- 删除分组不删除成员：`Bundle` 是可随便删的显示对象。

### 参数、状态与表达式

```rust
enum ParamValue { Real(f64), Int(i32), Bool(bool), Enum(u16), Table(u16), Text(String) }
struct ParamSet { values: Vec<ParamValue> }        // 顺序 = 原型参数顺序

enum StateValue { Bool(bool), Int(i32), Enum(u16), Real(f64) }
struct StateSet { values: Vec<StateValue> }        // 顺序 = 原型状态槽顺序

enum Expr {                                       // 建造期表达式：参数/状态/维度/全局量/常数
    Lit(f64), Int(i32), Bool(bool),
    Param(ParamId), State(StateId), Dim(DimId), Global(GlobalId),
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
    Arg(u16), Stat(StatId),                          // 规则/派生度量：args 的第 n 项 / RuleSet.stats 的下标
    Limit(LimitKind),                                // 规则程序：按额定电压或全局常量读阈值
    ToReal, Neg, Add, Sub, Mul, Div, Min, Max,
    Cmp(CmpOp), And, Or, Not, Select,
    Table { table: u16, col: u8 },                   // 弹出整数行号，压入 f64
}
```

- `ParamSet` 只存值；单位、上下界、步长、枚举标签、文本键都在原型 schema 里。渲染按 schema 生成表单，并按 schema 做输入过滤；main 校验后再写入。
- `Table(u16)` 是数据表行号（导线型号、曲线、外观变体……）；它在表达式里以 `Table { row, col }` 出现，`row` 是整数表达式（通常是 `Param(Table)` 或整数参数），正好覆盖「型号 → 单位参数/载流量」「曲线 → 系数」这类查表。
- **类型只有三种**：`f64`、`i32`、`bool`。`Lit` 是 `f64`、`Int` 是 `i32`、`Bool` 是 `bool`；`Param` 的类型由 `ParamType` 决定（`Real → f64`、`Int/Enum/Table → i32`、`Bool → bool`、`Text` 不参与表达式），`State` 的类型由状态槽决定，`Dim` 与表行是 `i32`，`Global(LoadLevel)` 是 `f64`。数值运算允许把 `i32` 在另一侧为 `f64` 时提升为 `f64`（结果 `f64`；程序里由 `ToReal` 完成），两侧都是 `i32` 时结果为 `i32`（`Div` 向零截断）；`Cmp` 同样按提升规则比较，`Eq/Ne` 也允许 `bool`；`And/Or/Not` 只接受 `bool`；`Select` 的条件必须是 `bool`、两个分支按同一提升规则取同类型。`Table` 的行必须是整数结果（不做截断）。除数为 0 是内容/参数错误：编译期报内容错误，运行期以诊断返回并按 0 处理，不产生 NaN/Inf。
- **两套程序共用一个指令集**：`BuildPlan.program` 只允许计划子集（`Param/State/Dim/Global` 与算术/比较/逻辑/表，不含 `Arg`/`Stat`/`Limit`）；`Registry.programs` 里的派生度量程序只允许 `Arg`（按 `args: Vec<MetricId>` 取度量），规则程序允许 `Arg`/`Stat`/`Limit`，二者都可使用常数、算术、比较、逻辑与表。程序执行到末尾时栈上恰好一个值；固定栈、迭代、不分配。
- **没有 `ElementState` 枚举**：状态槽由原型声明（bool/int/enum/real），开关、分接头、机组、投切都只是「状态槽 + 表达式」；引擎只负责把状态值交给表达式，再按表达式结果调 `modify_element`。
- 参数分两类：**建造参数**（容量、电压比、户数……）进撤销栈；**运行设定**（机组出力、励磁、投切组数）与状态槽一起作为运行操作，不进撤销栈。分接头在 `features.md` 里明确不进撤销栈。
- 参数改动与状态改动都走同一条路径：重算该元件计划的数值，比较后调 `modify_element`；失效等级由 core 自动判定（见「电气装配」），main 不需要按类型分类。

### 撤销与重做

只有建造类命令进撤销栈，开关/分接头/机组/流速不进。

```rust
struct UndoStack { undo: Vec<UndoEntry>, redo: Vec<UndoEntry>, limit: usize }
struct UndoEntry { label: String, forward: Vec<Tombstone>, inverse: Vec<Tombstone> }
struct Tombstone { kind: ObjKind, slot: u32, obj: ObjId, value: Option<ObjBlob> }
```

- 每条命令在应用时把它触及的对象（含新分配的对象与整个子图：站址 + 元件（含杆塔） + 引脚 + 导线 + 线路 + 地图物）记成墓碑，墓碑同时记下槽位下标与 `ObjId`；撤销把墓碑按反向顺序写回，重做再写一次。
- `ObjBlob` 是对象的通用编码：原型键、预设、维度、参数、状态、放置、解析后的挂点几何与引脚地图锚点，以及它对其它对象与槽位的**全部**引用（`Site.elements`/`subboxes`、`Element.site`/`ports`/`taps`/`bundle`、`Line.from`/`to`/`ports`/`route` 里的塔与挂点下标、`Pin.owner`/`map`、`Wire.a`/`b`、`Bundle.members`、`SubBox.site`）。引擎不按对象的语义解释它，但字段级恢复必须覆盖所有字段；原型键与维度决定恢复后如何重新装配，全部引用按墓碑里的「旧槽位 → 新槽位」映射改写。挂点几何与地图锚点虽可由原型、放置与参数重算，墓碑仍按快照写回，避免撤销跨越参数改动时与重算结果不一致。
- 移动/旋转/改参数/删除杆塔时，引用它的线路也记进墓碑（`route`、`length_km` 与数值一起恢复），所以撤销杆塔操作会把受影响线路的状态一并写回。
- 撤销重建对象时沿用原 `ObjId`（渲染的选择与编号保持有效），槽位若仍空就用 `Slab::insert_at` 写回原下标，模型内引用不必重写；槽位若已被别的对象占用，则分配新槽位、写回同一 `ObjId`，并按墓碑里的「旧槽位 → 新槽位」映射改写指向它的引用（装配会整体重建那一片）。
- 栈深 100 条、总内存上限 16 MB；超出丢最旧的。撤销/重做各触发一次模型提交与增量；受影响的对象若没有拓扑变化，就只做数值更新（见「提交与重建」）。
- 撤销栈不存档：墓碑带 `ObjId`，而读档会按固定顺序重新发号，所以读档成功后撤销栈与重做栈都清空。

## 注册表与原型

注册表是全部游戏内容的唯一来源，也是 main 与 render 的「内容契约」。它是不可变数据：启动时由 `ccineud-common` 的 `content` 模块构造、main 校验并算内容哈希，之后只读；引擎不按名字分支，只按 `ProtoId`、标签、度量与规则工作。

```rust
struct Registry {
    schema: u16,                     // 注册表 schema 版本（数据结构版本）
    content: u64,                    // 规范化内容哈希（标识一整份内容）
    protos: Vec<Proto>,              // 按稳定键排序，下标即 ProtoId
    by_key: BTreeMap<ProtoKey, ProtoId>,
    materials: Vec<Material>,
    map_presets: Vec<MapPreset>,     // 地图预设、图层与地图物规则（供 main 生成与 render 预览）
    metrics: Vec<Metric>,            // 全部度量定义；下面三组是引擎套用到对象上的通用度量
    port_metrics: Vec<MetricId>,     // 每个端口/抽头都出一行（电压、电流）
    site_metrics: Vec<MetricId>,     // 每个站址一行（汇总）
    system_metrics: Vec<MetricId>,   // 系统一行（频率、总加）
    units: Vec<UnitDef>,
    tags: Vec<TagDef>,
    tables: Vec<DataTable>,          // 导线型号、负荷曲线、电压配色、限额……
    programs: Vec<ExprProgram>,      // 派生度量与规则共用的表达式程序
    rules: RuleSet,                  // 告警、目标、统计聚合
    symbols: Vec<SymbolDef>,         // 单线图符号；按 owner 原型分组（地图模型在 Proto.visuals.map）
}

struct Key(String);                  // 稳定字符串键："element.breaker" / "prop.tree"
type ProtoKey = Key;                 // 原型、材质、度量、预设、地图预设各有自己的命名空间

struct L10nKey(String);              // 本地化键，渲染负责翻译
struct TagSet(BitSet);               // 标签/属性位集合；位 id 由注册表分配
struct TagDef { key: Key, name_key: L10nKey }

struct UnitDef { key: Key, decimals: u8 }
struct DataTable { key: Key, columns: Vec<u8>, rows: Vec<Vec<f64>> }
struct ExprProgram { instrs: Vec<Instr> }   // 指令集与栈类型见「参数、状态与表达式」
```

**内容形态待定。** 首版用 `ccineud-common` 的 `content` 模块里的构造器（Rust 代码）生成注册表；注册表本身是纯数据，可以作为内嵌数据文件（JSON/RON 等）加载，具体形式留待实现时决定。无论哪种形式，schema 里都不出现闭包、函数指针或平台类型，内容哈希覆盖同一份数据。

### 原型

```rust
enum Role { Site, Element, Line, Prop }        // 角色是闭集，只决定存储与宿主语义

struct Proto {
    key: ProtoKey,
    role: Role,
    name_key: L10nKey,               // 文本不写死，由渲染本地化
    tags: TagSet,                    // "load"、"grounding"、"switch"、"dwelling"……
    presets: Vec<Preset>,            // 参数默认值 + 显示名
    dims: Vec<DimDef>,               // 维度名与默认值（不设上下限）
    params: Vec<ParamDef>,           // 用户参数 schema（类型/单位/范围/步长/是否进撤销栈）
    states: Vec<StateSlotDef>,       // 运行状态槽（bool/int/enum/real）
    build: BuildSpec,                // 原语图（纯数据）
    behaviors: Vec<Behavior>,        // 闭集行为（首版只有注入）
    ports: Vec<PortDef>,             // 对外端口：类别、名字键（顺序即下标）
    taps: Vec<u16>,                  // 可动态接线的内部网络下标
    route_ports: Vec<RoutePortDef>,  // 架空线挂点（站外结构；顺序即 `route_port` 下标，站内原型必须为空）
    ground_net: Option<u16>,         // 与该站合成站接地网同网的内部网络（带 grounding 标签时）
    metrics: Vec<MetricId>,          // 该原型声明的度量
    visuals: Visuals,                // 单线图符号与端口布局、地图模型与端口锚点、地图外观
    place: PlaceRules,               // 占地、放置谓词、吸附与站内布置提示
    plan_blocks: Vec<PlanBlockDef>,  // 站内外观块（可选；元件的设备块由 `PlaceRules` 打包）
    anim: Vec<AnimRule>,             // 通用动画（旋转、闪烁、潮流）
}
```

- **角色是闭集。** `Site`/`Element`/`Line`/`Prop` 决定对象存在哪个竞技场、是否进装配、是否参与显示表；内容不能新增角色（这是引擎结构，不是内容）。
- **站外结构用同一套原型。** 杆塔原型是 `Role::Element`：`build`/`ports`/`taps`/`ground_net` 为空，有 `visuals`、`place`、参数与 `route_ports`；放置时 `site = None`，不进任何站址的元件表，也不参与装配。引擎不按 `tower` 标签分支，只按「站外元件没有端口与原语、可以有挂点」这条结构规则校验。
- **线路原型的电气结构由引擎给出。** `Role::Line` 的原型不声明原语图：`build` 为空、`port_binds` 为空、`taps`/`ground_net` 为空，`ports` 恰为两个 `LineEnd`。$n$ 端口 π 型的拓扑（一只 $n$ 端口互感网络 + 两端各一只 $n+1$ 端子电容网络，$n$ 由线路组识别给出）由引擎的线路组装配规则生成，内容只提供型号数据（单位 $r_0$、$x_0$、$c_0$、相间耦合系数 $k_x$、$k_c$、载流量、弧垂比）与高级参数覆盖。这是唯一由引擎固定拓扑的原型类别：`simulation.md` 的输电线模型就是 π 型，不允许内容把它改成别的网络形状；架空线与电缆的差别仍完全由型号行与参数表达。
- **挂点是内容数据，不是连接点。** `RoutePortDef` 只描述几何（局部偏移与离地高度）；`circuit`/`phase` 供自动立塔与三相工具挑选挂点，引擎不解释它的电路与相别。挂点不进 `build`，不产生引脚、内部网络或 core 元件；站内原型（有 `ports`/`build` 的）声明挂点属于内容错误。
- **维度没有上下限。** `dims` 只声明名字与默认值；玩家/内容给多少就展开多少。这要求计划展开是线性的，不能按维度预分配巨大的定长表。
- **参数区间是内容，不是引擎限制。** `ParamDef` 的上下界决定玩家能输入什么，引擎不另设全局上限。
- **预设**是参数的具名默认值集合，例如「220 kV 户外站」「Dyn11 配变」「三相三线负荷」；预设不改变原型结构，只改参数与显示名。

原型里用到的辅助数据（字段只示意）：

```rust
struct Preset { key: Key, name_key: L10nKey, dims: Dims, params: ParamSet, states: StateSet }
struct DimDef { key: Key, default: u32 }
struct ParamDef { key: L10nKey, ty: ParamType, unit: Option<UnitId>,
                  min: Option<f64>, max: Option<f64>, step: Option<f64>, undoable: bool }
struct StateSlotDef { key: L10nKey, ty: StateType, default: StateValue }
struct PartMeta { prim: u16, sub: u8, kind: PartKind }
struct PlaceRules { footprint: (u8, u8), diagram: Option<(i16, i16)>,
                    predicate: Predicate, rotate: bool,
                    priority: u8, anchor: Anchor }   // 站内自动布置顺序与相对站址的锚点
struct RoutePortDef { key: Key, name_key: L10nKey, circuit: u16, phase: u8,
                      pos: (Expr, Expr, Expr) }   // x/y 局部偏移（米，未旋转）+ 离地高度
struct Visuals {
    symbol: SymbolId,                      // 单线图符号
    map: Option<MapShape>,                 // 地图三维模型（Role::Element/Prop/Site 必须有）
    ports: Vec<PortMark>,                  // 单线图端口布局（顺序 = Proto.ports）
    map_ports: Vec<Option<MapPortMark>>,   // 地图端口锚点（顺序 = Proto.ports；None = 该端口不落图）
    size: (i16, i16),
    audio: Option<AudioKey>,
}
struct MapPortMark { pos: (Expr, Expr, Expr) }   // 局部未旋转偏移 x/y（米）+ 离地高度 z
struct PlanBlockDef { block: u16, size: (u8, u8), priority: u8, anchor: Anchor, when: Option<Expr> }
struct AnimRule { kind: AnimKind, target: u16 }
enum ParamType { Real, Int, Bool, Enum, Table, Text }
enum StateType { Bool, Int, Enum, Real }
```

- **元件的地图模型与地图端子锚点也是内容数据。** `Visuals.map` 用封闭图元表达三维模型（见「符号与地图模型」），`Visuals.map_ports` 给出每个固定端口的局部三维锚点；两者与单线图的 `symbol`/`ports` 互相独立，引擎不从一个推导另一个。`Role::Element` 必须有 `Visuals.map`；`Role::Prop`/`Role::Site` 也必须有地图外观；线路原型的 `visuals` 不参与绘制。
- `MapPortMark.pos` 的三个表达式都是 f64、只引用本原型的参数（与 `RoutePortDef` 同规则）；锚点相对元件的占地中心、未旋转，main 在解析 `Pin.map` 时叠加元件的地图矩形、旋转与高度。`map_ports.len()` 必须等于 `ports.len()`。
- **站内布置提示也是内容数据。** `PlaceRules.priority`/`anchor` 参与站址打包（见「站址与区域」），`PlanBlockDef` 声明非元件的外观块；引擎只按数值与谓词摆放，不按元件类型分支。

### 原语与构建计划

内容用四类原语搭出元件：

| 原语类 | 内容 | 来源 |
|:--|:--|:--|
| 电气原语 | `Resistor`、`Capacitor`、`ResistorNetwork`、`CapacitorNetwork`、`MutualNetwork`、`Source`、`Generator`、`Vsc`、`Lcc` | `ccineud-core` 的 `ElementData` |
| 结构原语 | 内部网络、固定端口、抽头、导线、地节点、理想连接 | main |
| 空间原语 | 瓦片材质/高程/变体、占地矩形、放置谓词 | main |
| 数值原语 | 参数、状态、维度、表达式、数据表 | main |

```rust
struct BuildSpec {
    prims: Vec<PrimDef>,             // 原语实例；下标即稳定部件编号
    nets: Vec<NetDef>,               // 内部网络（连接原语端子；端口经 PortBind 绑到它）
    port_binds: Vec<PortBind>,       // 长度 = Proto.ports；对外端口 → 内部网络
}

struct NetDef { conns: Vec<PrimTerm> }               // 一个内部网络由若干原语端子并成
struct PrimTerm { prim: u16, terminal: u16 }         // 原语实例的端子序号
struct PortBind { port: u16, net: u16 }              // 对外端口 → 内部网络
enum PortClass { Fixed, LineEnd, Ground }            // 抽头不是固定端口，由 Proto.taps 声明
struct PortDef { class: PortClass, name_key: L10nKey }   // 顺序即端口 index
// Proto 里另有 taps: Vec<u16>（可抽头内部网络）与 ground_net: Option<u16>（并入站接地网的内部网络）

enum PrimDef {                                    // 变体里的 a/b/ports 都是 `nets` 下标
    Resistor   { r: Expr, a: u16, b: u16 },
    Capacitor  { c: Expr, a: u16, b: u16 },
    MutualNetwork { r: Vec<Expr>, l0: Expr, l0_mat: MatSpec, ports: Vec<u16> },
    Source     { form: SourceForm, dc: Option<Waveform>, ac: Option<Waveform>, a: u16, b: u16 },  // Waveform 是 core 的封闭枚举
    Generator  { n: DimId, phi: Expr, pm: Expr, p: Expr, j: Expr, d: Expr, kg: Expr, t_max: Expr, freq_w: Expr },
    Vsc        { /* 同名字段按 core 的变体给出 */ },
    Lcc        { /* 同上 */ },
}

enum MatSpec { Explicit(Vec<Expr>), Symmetric(Vec<Expr>) }   // 行优先 / 上三角

// 状态行为的闭集：首版只有注入；新增行为属于引擎改动。
enum Behavior {
    Injection { prim: u16, p: Expr, q: Expr },
}
```

**构建计划**把原型与维度展开成可执行结构，只在启动或首次用到 `(ProtoId, dims)` 时编译一次并缓存：

```rust
struct BuildPlan {
    key: (ProtoId, DimsKey),
    prims: Vec<PrimStep>,            // 原语类型 + 数值程序区间 + 端口 → 网络槽
    nets: Vec<NetSlot>,              // 内部网络槽（可能映射到 core 节点）
    ports: Vec<PortSlot>,            // 对外端口 → 网络槽
    taps: Vec<TapSlot>,
    program: Vec<Instr>,             // 全部表达式拼成一段栈式程序
    parts: Vec<PartMeta>,            // 部件编号（度量、绑定、存档共用）
}
```

- 表达式用**扁平栈式程序**求值（固定栈、迭代、不递归、不分配），符合仓库对非递归实现的偏好。
- 部件编号 `prim` 是原型内下标，`sub` 区分同一原语展开出的多个 core 元件（如互感网络的各相、电流源的分组）；绑定表、度量、存档都只依赖这个局部编号。
- 计划是 `(ProtoId, dims)` 的确定函数；内容哈希变化时缓存作废。计划编译失败（端口未绑定、表达式类型错、引用了不存在的表）是内容错误，启动校验阶段就应报出来。
- **线路不走 `BuildPlan`。** `Role::Line` 的原型没有原语图，$n$ 端口 π 型（$n$ 随组变化）由装配的线路组规则按成员数现场生成；它不属于 `(ProtoId, dims)` 缓存，所以组的矩阵只在组建立与数值刷新时重算。

### 端口与抽头

端口与抽头的类型见上节的 `PortDef`、`NetDef`、`PortBind`、`PrimTerm`。`Proto.taps` 是「哪些内部网络可抽头」的唯一来源，`BuildSpec.port_binds` 是「每个端口绑到哪个内部网络」的唯一来源；抽头数量不设上限。

- 固定端口按 `Proto.ports` 的顺序展开；线路端是 `LineEnd`，位置由架设点推导；抽头没有固定数量，由玩家在可接线的内部网络上创建。线路原型的两个 `LineEnd` 端口不绑内部网络（`port_binds` 为空），由线路组装配直接接到组的 $n$ 端口上（见「电气装配」）。
- 地端口（`Ground`）不需要玩家拉线：装配时同站全部地端口自动并入该站合成的站接地网节点。站接地网节点**与接地网元件是否存在无关**；带 `grounding` 标签的原型的 `ground_net` 只是声明「它的哪个内部网络与该站接地网同网」，再由它的 `Resistor` 把站接地网连到地。没有接地网元件时该节点不连地，main 给「无接地」告警（与 `features.md` 一致）。
- 每个原型的端口顺序是稳定契约：装配、绑定、度量、存档、消息都按它编号；`PortBind` 的条数必须等于 `Proto.ports.len()`（`Role::Line` 除外）。
- 抽头的动态创建/删除只影响所在站址的装配（网络合并变了），不改原型结构。
- **挂点不在端口与网络体系里。** `Proto.route_ports` 不参与 `port_binds`、不建 `NetDef`、不产生 `Pin`；装配、绑定表、显示表都不知道挂点的存在，只有模型（`Element.route_ports`）与 `line_geometry` 用它。

### 度量

```rust
struct Metric {
    key: Key,
    name_key: L10nKey,
    unit: UnitId,
    decimals: u8,
    source: MetricSource,
    display: bool,                       // 是否进显示表；Param/State 等规则专用量为 false
}

struct ProtoNetRef { net: u16 }                       // 原型内部网络
struct ProtoPartRef { prim: u16, sub: u8 }            // 原型原语部件
struct ExprId(u32)                                    // 表达式程序下标
struct StatId(u16)                                    // 统计规则下标（RuleSet.stats 的稠密下标）

enum MetricSource {
    NodeVoltage   { net: ProtoNetRef, qty: VoltageQty },       // RMS / 偏差 / 相角
    PinVoltage    { qty: VoltageQty },                          // 端口/抽头自身的电压
    PinCurrent,                                                // 端口/抽头的流入电流
    PinConnected,                                              // 1 = 引脚至少接一条导线，0 = 未接线
    LineVoltage   { end: End, qty: VoltageQty },               // 线路端所在网络的节点电压
    LineCurrent   { end: End },                                // 该线路导体的串联端口组电流
    BranchCurrent { part: ProtoPartRef, terminal: u16 },
    CoreColumn    { part: ProtoPartRef, column: u16 },         // core 快照列
    Param         { param: ParamId },
    State         { slot: StateId },                           // 状态槽：Bool→0/1，Int/Enum→数值，Real→值
    ObjectCount   { role: Role, filter: TagFilter },           // 声明范围内匹配的对象数
    System        { qty: SystemQty },                          // 频率、总发电/总负荷/损耗
    Derived       { program: ExprId, args: Vec<MetricId> },     // 负载率、损耗、比例；程序用 Arg(k) 取 args[k]
    Aggregate     { filter: TagFilter, metric: MetricId, op: Sum | Max | Min | Avg | Count },
}

struct TagFilter { all: TagSet, any: TagSet, none: TagSet }
```

- **度量分三层**：原型声明的量（`Proto.metrics`，引用原型内的网络/部件/参数/状态）、端口/抽头的通用量（`port_metrics`，引擎对每个端口各出一行）、站址与系统汇总（`site_metrics`/`system_metrics`，用 `Aggregate`/`ObjectCount`/`System` 求值）。同一份定义对所有实例生效。
- **规则只读度量与统计量。** 告警与目标程序通过 `Arg(k)` 读 `args[k]` 的度量、通过 `Stat(s)` 读统计量；`arg` 的度量为 `Proto.metrics` 声明的量或该主体的通用/汇总量（见「规则」）。`PinConnected` 与 `ObjectCount` 是首版「未接线端子」「无接地」「总户数」这类规则的输入；状态类告警（如机组停机）用 `State` 把状态槽暴露成度量。`display = false` 的度量（如 `State`）只服务规则程序，不生成显示表行；参数与状态仍只随模型增量同步。
- **线路的量按成员解析。** 线路的电气部件属于线路组，端口序号随组成员排序变化，所以线路原型不用 `ProtoPartRef`：`LineVoltage { end }` 取该端所在网络的节点电压，`LineCurrent { end }` 在解析时查出该线路在所属组里的相序号 $k$ 与规范方向，取组串联网络端口 $k$ 的组电流；有功/无功/负载率由 `Derived` 组合这两条与型号载流量；线路端引脚上的通用端口量（`PinVoltage`/`PinCurrent`）也按同一解析走该引脚所属线路的那一端，不按等价类汇总。$n$ 相组里每条线路仍是独立的 `Subject::Line` 行。
- 聚合的求值范围由声明位置决定：站址原型上的聚合只统计本站对象，系统级聚合统计全网；`TagFilter` 再按标签筛选。`ObjectCount` 数匹配的对象个数，`Aggregate` 的 `Count` 数该度量在该范围内的行数；「总户数」用前者，「未取电 N 户」用带 `load`/`dwelling` 标签的 `ObjectCount` 或聚合计数。
- 建显示表时把来源解析成**访问器**（带具体 core 句柄/列下标），快照抽取只走访问器，不做字符串或表查找。
- 派生量用同一套表达式程序；10 Hz 路径上只跑定长小程序，不分配。
- 系统级量（频率、总发电/总负荷、损耗）由规则集里的聚合定义给出，不写死在代码里。

### 符号与地图模型

美术也是注册表数据，新增外观不需要改 render：

```rust
struct SymbolDef {
    id: SymbolId,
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

enum Paint { Solid(Rgba), Theme(ThemeSlot), ByVoltage, ByState(u16), Hatch(HatchId) }   // ByState 的槽号按符号 owner 解析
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
    Billboard { symbol: SymbolId, size: (f32, f32) },
}
```

- 文本不进符号：设备名、电压、功率由标签系统按参数/度量生成，符号只画图形。
- **地图模型与单线图符号是两个独立字段。** `Visuals.symbol` 引用单线图符号，`Visuals.map` 是地图三维模型；同一元件在两个视图的图形、尺寸与端子位置各自配置，内容可以只改一个视图的外观，引擎不从一个推导另一个。`MapShape` 的局部坐标以占地中心为原点、未旋转，单位米；`PlaceRules.footprint` 是占地格数（16 m/格），内容应让模型轮廓与占地一致，main 不从模型尺寸推导占地。
- **地图端子锚点是单独的注册表字段。** `Visuals.map_ports` 按端口顺序给出局部三维锚点，main 在创建、改参数、移动、旋转时解析成 `Pin.map`（见「端口、引脚与电气网络」）；`MapShape` 本身不含端口，也不引用 `SymbolDef`。
- `Visuals` 把单线图符号、地图模型、两个视图的端口布局、默认图面尺寸、状态→变体映射绑在一起；单线图的表示由 `Visuals.symbol`/`ports` 与 `Placement.diagram` 决定，地图的表示由 `Visuals.map`/`map_ports` 与 `Placement.map`（或站址设备块）决定，引擎不按类型选图。
- `Visuals.symbol` 只能引用 `owner` 等于该原型的符号；`VariantCond::State`、`Paint::ByState` 与 `AnimRule.target` 里的槽号一律按 owner 原型的状态槽解析。一个 `SymbolDef` 不能被两个原型共享。
- 符号校验：多边形闭合、坐标在范围内、形状/点数不做容量限制但要结构合法、颜色引用存在、`owner` 存在、变体条件引用 owner 存在的状态槽。
- 图元集合是封闭的：新外观只能用这些图元组合；需要渐变、贴图、外部 3D 网格、粒子时属于 render 扩展（见「扩展点」）。元件的地图模型只由 `MapShape` 的封闭图元拼出，不读外部资源文件。

### 材质与地图预设

```rust
struct Material {
    key: Key,
    appearance: SurfaceAppearance,        // 颜色 + 图案（Paint/Hatch 子集）
    props: TagSet,                        // 属性位，供放置谓词引用
}

struct MapPreset {
    key: Key,
    layers: Vec<LayerDef>,                // 具名图层，按依赖顺序求值
    materials: Vec<MaterialRule>,         // 有序谓词 → 材质，首个命中
    props: Vec<PropRule>,                 // 生成的装饰/建筑（不是世界对象）
}

struct PropRule { when: Predicate, proto: ProtoId, spacing: u16, density: f32 }
// `spacing` 是同类装饰的最小间距（地块），`density` 是 0..1 的命中概率（由块哈希决定）

enum LayerDef {
    Constant(f32),
    Hash { salt: u16, scale: f32 },
    ValueNoise { salt: u16, scale: f32, octaves: u8, gain: f32, lacunarity: f32 },
    Ridge { source: LayerId, /* ... */ },
    Combine { op: Add | Mul | Min | Max | Blend | Select, a: LayerId, b: LayerId, k: f32 },
    Slope { height: LayerId },
    Distance { material: MaterialId, radius: u16 },
}

struct MaterialRule { when: Predicate, material: MaterialId }

enum Predicate {
    LayerCmp { layer: LayerId, op: Lt | Le | Gt | Ge, value: f32 },
    TileHasTag(TagId),                                      // 当前地块材质的属性位
    Elevation { op: Lt | Le | Gt | Ge, value: f32 },
    Slope { op: Lt | Le | Gt | Ge, value: f32 },
    Free,                                                   // 当前地块没有被站址/元件/地图物占用
    NearMaterial { material: MaterialId, within: u16 },
    MaterialHasTag { material: MaterialId, tag: TagId },    // 常量检查
    All(Vec<Predicate>), Any(Vec<Predicate>), Not(Box<Predicate>),
}
```

- 图层按依赖求值，只计算被材质/放置规则引用到的层；结果按 `(preset, chunk)` 缓存。生成器（图层、材质规则、装饰规则）与谓词求值器都在 `ccineud-common` 的 `mapgen` 里，是纯函数，main 与 render 调用同一份实现；main 是权威，render 只做预览。
- `PlaceRules.predicate` 在占地图形的**每个地块**上求值，全部地块通过才算通过；`All`/`Any` 只表达单个地块内的逻辑组合。输入是地块的材质属性位、高程、坡度、是否空闲与到指定材质的距离。
- 地图物的放置规则同样用谓词表达（可放在什么材质上、与其他物的最小间距、是否需要道路邻接……），引擎不认具体类型；生成的地图物不是 `WorldModel` 对象，去掉的装饰物记在 `ChunkEdit.removed`。

### 规则

```rust
struct RuleSet {
    alarms: Vec<AlarmRule>,
    stats: Vec<StatRule>,              // 下标即 StatId，规则程序用 Stat(s) 读取
    objectives: Vec<ObjectiveRule>,
    thresholds: Thresholds,            // 电压/频率/负载率的阈值表（纯数据）
}

struct AlarmRule {
    code: u16, level: AlarmLevel,
    subject: AlarmSubject,
    filter: TagFilter,                 // 例如「标签含 load」
    program: ExprId,                   // 返回 bool；Arg(k) 绑定 args[k]
    args: Vec<MetricId>,               // 按主体解析的度量；Arg 下标不得越界
    group: Option<GroupBy>,            // 按站址等聚合
    text_key: L10nKey,
}
enum AlarmSubject { Site, Element, Line, Pin, System }   // Pin 用于「未接线端子」，System 用于频率等系统级规则

struct StatRule { key: Key, filter: TagFilter, metric: MetricId, op: AggOp }
struct ObjectiveRule {
    code: u16,
    program: ExprId,                   // 返回 bool；Arg(k) 绑定 args[k]
    args: Vec<MetricId>,
    duration: Option<f64>,             // 条件连续为真的秒数；None = 即时
    text_key: L10nKey,
}
enum GroupBy { Site, Proto, None }
enum AggOp { Sum, Max, Min, Avg, Count }

struct Thresholds {
    voltage: Vec<VoltageLimit>,        // 按额定电压区间匹配
    frequency: (f64, f64),
    loading_warn: f64, loading_error: f64,
}
struct VoltageLimit { nominal: (f64, f64), plus: f64, minus: f64 }

```

- 告警、统计、目标都是规则求值，不写「居民楼专用」分支；「无接地」「未取电 N 户」「总户数」「线路总长」都只是对标签 + 度量 + 参数的不同组合。规则程序只能通过 `Arg(k)` 读度量、通过 `Stat(s)` 读统计量、通过 `Limit(kind)` 读阈值，比较与逻辑在程序里表达；`AlarmRule`/`ObjectiveRule` 不再携带 `when: Expr` 这样的 AST。
- 规则程序返回 `bool`；`args` 的来源由主体决定：`Site` 用 `site_metrics`，`Element`/`Line` 用匹配原型的 `Proto.metrics`，`Pin` 用端口通用量（`filter` 作用于引脚所属元件/线路的原型），`System` 用 `system_metrics`；`ObjectiveRule` 的 `args` 可用系统/站址汇总量，统计量另经 `Stat`。`ObjectCount` 按声明范围（站址或系统）计数，`Aggregate` 的 `Count` 统计度量行数，二者分工见「度量」。
- 阈值只经 `Limit(kind)` 读取：`VoltagePlus`/`VoltageMinus` 先从栈上取额定电压，其余四项直接返回全局阈值；额定电压不落在任何 `VoltageLimit` 区间时是内容/参数错误。目标用 `duration` 表达「连续 N 秒」；`None` 表示瞬时条件。`StatRule` 在 `RuleSet.stats` 里的下标就是 `StatId`，规则程序用 `Stat(s)` 读取。
- `code` 由内容分配并保持稳定；渲染按 code + 文本键本地化。core 的诊断码是另一段保留空间，两者不混用。
- 去重、聚合、`since` 与 id 规则与现在的设计一致（`hash(code, 主体集合)`），实现不变。

### 校验、哈希与版本

启动时对注册表做一次校验，失败就 `Fatal`（不 panic，不进入菜单）：

1. 端口/网络：`port_binds.len() == Proto.ports.len()`（`Role::Line` 例外：`port_binds` 为空，两个 `LineEnd` 端口由线路组装配直接使用）；每个固定端口恰好绑到一个存在的内部网络；每个内部网络至少有一个原语端子或一个端口绑定；每个原语端子恰好出现在一个 `NetDef.conns` 里（或有明确的悬空标记）；`Proto.taps` 指向存在的网络；`PortBind` 只指向网络，不存在别名环。
2. 表达式与程序：`Expr` 类型正确（f64/i32/bool）、引用存在、无环；编译成 `Instr` 后逐指令检查栈类型、栈深与最终栈顶唯一；计划程序只能使用 `Param/State/Dim/Global` 与算术/比较/逻辑/表（不含 `Arg`/`Stat`/`Limit`），派生度量程序只能使用 `Arg`；规则程序只能使用 `Arg/Stat/Limit`；二者都可使用常数/算术/比较/逻辑/表，`Arg`/`Stat` 下标在界内；使用同一套确定性算子。
3. 状态：每个槽位有默认值；被表达式引用的槽位存在；状态默认值在 schema 范围内。
4. 度量/规则：引用的原型、网络、部件、参数、表、标签、单位存在；聚合不跨角色；度量引用（`Derived.args`、`Aggregate.metric`、`ObjectCount` 的过滤）无环；`ObjectCount`/`System` 只能出现在站址/系统汇总或规则 `args`，不进入 `Proto.metrics`；`Param`/`State` 来源的度量必须 `display = false`；规则的 `args` 必须按 `subject` 在对应来源里可解析（`Element`/`Line` 还要在所有可能匹配 `filter` 的原型上都有该度量，`Pin` 只引用端口通用量），不能靠默认 0 兜底；规则程序返回 bool，`ObjectiveRule.duration` 非负有限。
5. 放置与布置：占地非空、谓词只引用定义的叶子（材质属性位/高程/坡度/占用/距离/图层）、图层引用无环；`Role::Element` 有 `Visuals.map`，`map_ports` 与 `ports` 等长、三个表达式类型为 f64 且只引用本原型参数；`PlaceRules.priority`/`anchor` 与 `PlanBlockDef` 的引用合法。
6. 符号与地图模型：图元结构合法、颜色与状态引用存在、`owner` 存在且被引用的原型与之一致、地图外观可挤出、地图端口锚点是有限值；`Role::Prop`/`Role::Site` 有地图外观。
7. 不存在跨实例引用（元件只能引用自己的原语与网络）。
8. 地图预设：图层依赖有序无环、材质与装饰原型存在、`PropRule.proto` 的角色为 `Prop`（生成物不是世界对象）。
9. 挂点：只有站外结构原型（`build`/`ports`/`taps`/`ground_net` 皆空）可以声明 `route_ports`，站内原型声明即内容错误；挂点键在原型内唯一，`pos` 的三个表达式类型为 f64、只引用本原型的参数、不引用状态与维度；站外结构原型至少要有一个挂点（没有挂点的站外结构无法被线路引用）。
10. `ground_net` 指向存在的网络；内容层不允许多个原型同时给同一个站址提供接地网语义（运行期「每站至多一个 grounding 实例」由编辑校验保证）。
11. 线路：`Role::Line` 的 `build`/`port_binds`/`taps`/`ground_net` 为空，`ports` 恰为两个 `LineEnd`，不声明 `dims`/`route_ports`；导线/电缆型号数据表的列齐备（$r_0$、$x_0$、$c_0$、$k_x$、$k_c$、载流量、弧垂比），$0 \le k_x < 1$、$0 \le k_c < 1$（耦合系数越界会让组的 $\mathbf L$、$\mathbf C$ 失去正定性），$r_0,x_0,c_0 \ge 0$ 且 $r_0$、$x_0$ 不同时为 0（否则该导体端口是零阻抗支路，core 会按结构错误拒绝）；高级参数的覆盖范围由同一 schema 校验。
12. 规范编码稳定：按稳定键排序、参数按 schema 顺序、浮点按位模式，FNV-1a 得到 `content` 哈希；同一份内容两次构造得到同一哈希。

**版本策略**：`schema` 是注册表数据结构版本，`content` 是内容哈希。存档同时记录两者；读档时 schema 或 content 不符就拒绝（pre-alpha 策略），并指出不符项。`RegistryMeta` 也带两者：render 只校验 `schema` 与它的解码实现相容（不相容进入错误页），`content` 由 main 在会话与读档时校验。

**不设容量限制**：校验只查结构合法性，不查端子数、原语数、维度大小、符号点数、计划行数；这些由内容作者与玩家参数决定。计划展开与符号三角化都必须是线性的，不能按一个巨大的维度预分配定长表。

## 电气装配

装配是 main 与 core 之间唯一的口子：把 `WorldModel` 通过注册表解释成 `core::Netlist`，并在编辑后维护这层映射。

### 原则

- **纯函数优先。** `assemble(&WorldModel, &Registry) -> (Netlist, Assembly)` 用于新建世界；读档不重新装配（见「存档」）。运行时编辑走增量维护（按站址/线路组为单位删除重建），结果必须与「重新整体装配」逐项一致（可测试）。
- **确定性。** 节点与元件按固定顺序创建：先地节点，再按 `SiteId` 升序逐站、站内按「网络 → 元件 → 原语顺序」，线路组在全部站之后按组键（组内最小 `LineId`）升序。原语顺序是原型里的声明顺序（内容决定、固定不变），组成员按 `LineId` 升序定相序，所以同一份注册表与模型永远得到逐字节相同的网表。
- **网络层无相。** 每根导体一条独立链路；元件里的多相只是「同样的计划做 n 遍 + 内部按接法连线」。引擎里没有「相」的判断，只有维度值、原型内部的网络表与线路组的成员数 $n$。线路组是网络层唯一的多导体聚合：$n$ 个成员接成一只 $n$ 端口 π 型网络，端口与成员一一对应，相间耦合来自 $\mathbf L$、$\mathbf C$ 的满阵，而不是 core 的相概念。
- **站外结构不参与装配。** 站外元件（`site = None`，首版是杆塔）不在任何站址的元件表里，装配按站址遍历时天然跳过；它们的原型没有电气端口与电气原语，也不会产生 core 节点或元件。挂点同样不是引脚，不进并查集、不产生节点。移动/旋转/改参数/删除杆塔只改模型的挂点几何与线路长度，不触发结构重建（但会改线路组的 $\ell$ 与矩阵，见「提交与重建」）。
- **地唯一。** 全局一个地节点（core 参考节点，`is_prefered_reference = true`）；每站一个**合成的**站接地网节点，与是否有接地网元件无关。带 `grounding` 标签的原型用 `ground_net` 把它的一个内部网络与该站接地网同网，并由一条从站接地网到地节点的 `Resistor` 表示。设备接地端子、变压器/发电机中性点、接地开关都接到站接地网。
- **理想连接不进 core。** 导线与抽头只决定节点合并，不产生 core 元件。
- **只用内置变体。** 装配只生成 core 的固定变体；不使用 `Dynamic`（不可存档），不生成 `R = 0` 的支路（core 会按零阻抗处理并做回路检查，且升到结构级）。

### 装配顺序

1. 预扫描：按 `SiteId` 升序登记每站的站接地网种子 `StationGround(site)`（每站都有，与是否有 grounding 元件无关），并记下该站 grounding 实例的 `(element, ground_net)`（每站至多一个，由编辑校验保证）。
2. 建地节点。
3. 按 `SiteId` 升序跑并查集。每站的成员是本站全部元件的**全部内部网络** `(owner, net)`（无论有没有引脚）、本站全部固定端口/抽头引脚、本站的站接地网，以及 `from`/`to` 落在本站的线路端引脚。边是：导线连接两个引脚；固定端口引脚 ↔ 它的 `PortBind` 指向的内部网络；抽头引脚 ↔ `(owner, net)`；`Ground` 类端口 ↔ `StationGround(site)`；grounding 实例的 `ground_net` ↔ `StationGround(site)`。跑完后每个含站接地网、内部网络或至少两个引脚的等价类建一个 core 节点；只有「单个未接线引脚、不含内部网络、也不含站接地网」的类不建节点。每个内部网络因此都确定地得到一个节点，记入 `(owner, net) -> NodeId` 与 `NetKey -> NodeId`。
4. 按 `SiteId` 升序、站内按 `ElementId` 升序：对每个元件取 `(proto, dims)` 的计划，求值参数/状态/维度，按计划创建原语；每个原语端子按 `(prim, terminal)` 找到它所属的 `NetDef`，再取该网络的节点 `connect`（每个 `NetDef` 都在第 3 步入集并已建节点，这里不新建节点）。固定端口与抽头都只用第 3 步建好的节点。
5. 先按第 3 步的网络识别线路组（规则见「元件与线路」的「多相线路组」），再按组键（组内最小 `LineId`）升序装配。设组有 $n$ 个成员（按 `LineId` 升序编号 $0..n-1$；规范方向下 0 端取 `SiteId` 较小的一端）：
   - 串联部分是一只 `MutualNetwork`：$2n$ 个端子，端口 $k$ 的端子 $2k$（输入）接成员 $k$ 的 0 端网络节点、端子 $2k+1$（回流端）接 1 端网络节点；
   - 两端各一只 `CapacitorNetwork`：$n+1$ 个端子，前 $n$ 个接该端各成员的网络节点、最后一个（参考端、回流端）接地节点；$\mathbf C$ 取 $\mathbf C_{\rm mat}/2$。

   线路端网络不单独建节点：每个端子 `connect` 到该端线路端引脚所在的节点（$n=1$ 且引脚没有导线时端子为 `None`，由 core 实例化私有节点；$n\ge2$ 时两端必定都已接线）。组内部没有非端口网络，所以线路组只拥有上面的 3 只 core 元件、不拥有任何节点。
6. 记录 `Assembly`：`NetKey -> NodeId`（含每个内部网络的 `(owner, net)` 键）、`(ElementId, prim, sub) -> core 句柄`、`(组键, prim) -> core 句柄`（`prim` 0 = 串联互感网络、1 = 0 端电容网络、2 = 1 端电容网络）、`PinId -> NetKey`、线路组成员与组长度（度量与数值重算用）、反查表（core 句柄 → 模型对象，用于把 core 诊断映射回游戏对象），以及**所有权表**——按「站址拥有本站全部 `StationGround`、`ProtoNet` 与 `Net` 节点，线路组只拥有自己的 3 个部件、不拥有节点」的规则，记录每个站址/线路组拥有哪些 core 节点与元件（增量重建要按它删除与重写，存档时它就是绑定表）。
7. `world.finish_edits()`（新建世界时用 `world.load(netlist)`；读档不走这里，见「存档」），把诊断映射成 `Diag`。

```rust
enum NetKey {
    Earth,
    StationGround(SiteId),
    ProtoNet { owner: PortOwner, net: u16 },
    Pins(PinId),
}
```

`NetKey` 是网络的稳定键，只由模型决定，按以下优先级取：`Earth`；`StationGround(SiteId)`；类内唯一的内部网络 `ProtoNet { owner, net }`（没有引脚的内部网络必然只含它自己，因此也取 `ProtoNet`）；否则 `Pins(PinId)`（取该类里 id 最小的引脚；引脚 id 全局唯一）。它进绑定表：`Earth` 单独存为 `Binding.earth`，`Pins` 写作 `NodeKey::Net`，其余与 `NodeKey` 同名。读档后用它把电学量对回 core 节点。

### 原型的原语组合（首版内容包示例）

下表是首版内容包里各原型的组合方式；除线路行外它是**内容数据**，不是引擎代码——线路的 π 型拓扑由引擎固定（见上节「线路原型的电气结构由引擎给出」），只有型号数据与参数来自内容。$n$ 为元件的导体数/相数（线路的 $n$ 不是原型维度，而是线路组的成员数，见下表的线路行与补充），$U_N$ 为该侧额定电压（RMS），常数是首版默认值，写在原型的表达式与数据表里。

| 原型 | 原语组合 | 端口 | 关键参数与换算 |
|:--|:--|:--|:--|
| 母线 | 无电气原语（纯结构） | 每导体一个网络，可加抽头 | 每根导体一个网络；额定电压/电流只用于显示与告警 |
| 断路器 | `Resistor` + `Capacitor`（并联），每极一套 | 二端 × $n$ | 合闸 `R = 2e-4 Ω`、分闸 `R = 1e9 Ω`；并联杂散电容按电压等级取 0.1–2 nF；$n$ 极同分同合（同一状态槽） |
| 隔离开关 | 同断路器 | 二端 × $n$ | 闭合阻值取 5e-4 Ω，并联杂散电容取更小值（0.05–0.5 nF） |
| 接地开关 | `Resistor`，导体网络 ↔ 站接地网，每极一套 | 二端 × $n$ | 合闸 2e-4 Ω，分闸 1e9 Ω |
| 双绕组变压器 | $n$ × `MutualNetwork`（每相一个 2 端口）+ 内部节点 | 2 侧 × $n$（+ 中性点） | $\mathbf R = \mathrm{diag}(R_1, R_2)$；$\mathbf L = \begin{bmatrix} L_{k1}+L_m & aL_m \\ aL_m & L_{k2}+a^2L_m\end{bmatrix}$，$a = U_1/U_2$；Y 侧三个绕组尾端接中性点节点，Δ 侧首尾相连；中性点经 `Resistor` 接地（直接接地取 1e-3 Ω，不接地取 1e12 Ω） |
| 三绕组变压器 | $n$ × `MutualNetwork`（3 端口）+ 内部节点 | 3 侧 × $n$ | 3×3 电感矩阵由三侧容量与三对短路阻抗给出，对角加励磁项；接法与中性点处理同上 |
| 配电变压器 | 同双绕组变压器（Dyn11 预设） | 高压 3 相、低压 3 相 + 中性点 | 低压侧 4 线，中性点接地方式作为参数 |
| 同步发电机 | `Generator`（相数取维度 0） | 机端 $n$ 相 + 中性点 | `Generator` 的 `n`（`PrimDef` 里绑定到维度 0）、`Φ`、`p`、`J`、`D`、`k_g`、`P_m`、`T_max`、`freq_weight` 都由参数/状态表达式给出；内电势 $\Phi = \sqrt2\,U_{\text{机端}}/(p\,\omega_{\rm ref})$，元件参数 `omega_ref = 2π·50/p`；`P_m`、`Φ`（励磁）随状态槽改。注意这与 `core::Config.omega_ref` 不是同一项：后者是 `State.omega` 的全局初值，属于会话配置 |
| 架空线路/电缆（线路组） | 每组 1 × `MutualNetwork`（$n$ 端口，串联 $\mathbf R$、$\mathbf L$）+ 2 × `CapacitorNetwork`（$n+1$ 端子，$\mathbf C/2$ 对地） | 每成员 2（`LineEnd`）；组的互感网络 $2n$ 个端子（$n$ 个端口） | $\mathbf R = \mathrm{diag}(r_k\ell)$；$L_{kk} = x_k\ell/\omega$、$L_{jk} = k_x\sqrt{L_{jj}L_{kk}}$；$C^{(e)}_{kk} = c_k\ell/2$、$C^{(e)}_{jk} = -k_c\sqrt{C_{jj}C_{kk}}$；$\ell$ 为组骨架长度，$r,x,c$ 与 $k_x,k_c$ 来自型号行，高级参数可覆盖；$n=1$ 即单导线 π 型 |
| 串联电抗器 | `MutualNetwork`（1 端口），串在两网络之间 | 2 | $L = X/\omega$、$R$ 取损耗；三相三台 |
| 并联电容器 | `Capacitor`（每相一支，相 ↔ 地或中性） | 2 × $n$ | $C = Q_g/(\omega U_N^2)$；分组投切用「每组一支 `Capacitor`，退出组把 $C$ 置 0」 |
| 并联电抗器 | `MutualNetwork`（1 端口，相 ↔ 地） | 2 × $n$ | $L = U_N^2/(\omega Q)$ |
| 接地网 | `Resistor`（站接地网 ↔ 地） | 2 | $R_g$ 由土壤电阻率、面积与网格数按简化公式算，可在参数里覆盖；`ground_net` 把它自己的一个内部网络并进站接地网；抽头是站接地网上的连接点 |
| 居民楼/辅助负荷 | 每相一只 `Source`（`form = Current`，直流通道为空） | 相 ↔ 中性（2 × $n$） | 恒功率电流注入，见「负荷注入」；居民楼的参数与 `load`/`dwelling` 标签由原型给出 |
| 杆塔 | 无（站外结构） | 无电气端口 | 只有地图占地、`MapShape`、塔型/高度参数与架空线挂点（`route_ports`）；`site = None`，没有电气端口与原语、只有挂点；线路的 `route` 用「塔 + 挂点」引用它，三相/多回线路共用一座塔的不同挂点 |
| 站址、站框、台区子框、显示分组、地图物 | 无 | — | 纯容器/布局/外观 |

补充：

- **线路组按 $n$ 端口 π 型装配。** $n$ 由识别给出、不设上限；$\mathbf L$、$\mathbf C$ 的满阵来自导线/电缆型号行的相间耦合系数 $k_x$、$k_c\in[0,1)$（$k=0$ 即解耦），组取成员中的较小者（保守：任一成员声明解耦，整组都按解耦算；组内不同成员用不同型号时也不会因取值不同而挑不出一个数）。记 $D_L = \mathrm{diag}(L_{kk})$、$D_C = \mathrm{diag}(C_{kk})$，则 $\mathbf L = (1-k_x)D_L + k_x\sqrt{D_L}\,\mathbf 1\mathbf 1^\top\sqrt{D_L}$、$\mathbf C^{(e)} = (1-k_c)D_C - k_c\sqrt{D_C}\,\mathbf 1\mathbf 1^\top\sqrt{D_C}$；$(1-k)D$ 正定、$k\sqrt{D}\,\mathbf 1\mathbf 1^\top\sqrt{D}$ 半正定，所以 $k<1$ 时两者都正定（不依赖 $n$ 的大小）。`MutualNetwork` 取 $l_0 = 1$、$\mathbf L_0 = \mathbf L$（H），$\omega$ 取线路额定角频率（首版 $2\pi\cdot50$）；两只 `CapacitorNetwork` 的参考端都接全局地节点，与 `simulation.md` 的「参考端口接地」一致。串联 $\mathbf R$、$\mathbf L$ 与并联 $\mathbf C$ 都随 $\ell$ 缩放，所以 $n=1$ 时的电气模型就是旧的「串联 RL + 两端各一只对地电容」。
- **分裂导线不展开到子导体。** 分裂数只进型号行的等效单位参数（$r_0$、$x_0$、$c_0$ 与耦合系数），不产生子导体节点；多相耦合只看组成员，不由分裂数生成。
- **变压器默认满秩。** 装配给每侧留漏抗与励磁支路，`MutualNetwork` 的端口电流本身就是状态量；core 世界整份存档，将来若引入带额外未知量的元件，读档同样能原样复原。
- **不生成 `R = 0` 的支路。** 开关与接地开关都用「小电阻 / 大电阻」两档，避免结构级重建与零欧环。
- **不使用 `Dynamic` 变体。** 游戏元件全部由 core 的内置变体拼出。这条是硬约束：core 的 `export_state` 不能序列化含 `Dynamic` 的网表，而首版存档直接用 `export_state`。
- **不使用 `Source` 的直流通道。** 首版网络是纯交流的；直流通道块按 core 的跳空判据整块跳过。

### 计划编译与缓存

- 编译单元是 `(ProtoId, dims)`：把原型的原语表按维度展开（每个维度位置生成一份原语/网络槽），再把全部表达式拼成一段栈式程序。展开是线性的，不能按维度预分配定长大表。
- 计划缓存放在 `Assembly` 里（`BTreeMap<(ProtoId, DimsKey), BuildPlan>`），只随注册表哈希或读取模型时重建；编辑路径只查表与求值。
- 计划里的部件编号 `(prim, sub)` 是存档与绑定表的一部分：只要原型内容不变，编号就稳定；内容哈希变了，旧档被拒绝，不存在「编号漂移」。
- 计划编译失败是内容错误：启动校验应发现绝大多数（端口未绑定、表达式引用不存在），运行期再遇到则报 `ContentError` 并拒绝该批编辑，不 panic。

### 地节点与参考点

- 地节点是 core 网表里的一个普通节点，标为偏好参考节点；它只挂各站接地网电阻与各线路组两端电容网络的参考端。
- 一个岛若含地节点，参考节点就是地节点，节点电压即对地电压。首版里接地网与线路组两端电容都接到地节点，所以凡有接地网或有线路的站，其电压都有物理参考；既没有接地网、也没有任何线路的站自成浮空岛，core 任选参考点，main 给「无接地」告警，检查器把该站电压标注为相对值。
- `features.md` 的「接地网缺失只是提示、不阻止运行」落在这里：没有接地网的站，其设备接地端子接到站接地网节点但该节点不连地；main 只给告警。

### 装配的增量维护

整体重装 = 全量重编译，代价高，不能用在每次连线上。增量维护按「站址」与「线路组」两种单位：

- 站址内的一切（元件、抽头、站内导线、站接地网）只连到本站网络，或经线路端引脚连到线路组的 π 型网络；跨站导线由编辑校验拒绝（见「命令批」），所以站与站之间不会共享 core 节点。重建一个站 = 删掉本站拥有的 core 节点/元件 → 对每个在本站落点的线路组成员端，把组在该端的两个端子（串联网络的该端口 + 该端电容网络的输入）`disconnect` → 重跑本站引脚合并 → 重新执行站内每个元件的计划并 `connect` → 把这些端子重新 `connect` 到新节点；其它站的对象与 core 句柄不变。
- 一个线路组的两端引脚分属两个站，组的 core 元件是全局的。线路组单位只拥有自己的 3 个 π 型部件、不拥有节点。改线路 = 重识别受影响的组：删旧组 → 按新组键建 π 型网络 → 把各成员两端的端子接到两站已有的节点上（$n=1$ 且引脚没有导线时保持 `None`）；**不重建站**。识别结果变化（组成员、组键或 $n$ 变了）走同一条路径：按旧 `UnitBinding` 的键删除、按新键写入，所以「拆组/并组」与「改一条线路」是同一种操作。
- 归属规则只有一条：站址拥有本站全部 core 节点（`StationGround`、未被合并的 `ProtoNet`、合并出来的 `Net(PinId)`），线路组不拥有节点；组内部没有非端口网络，只有 $n=1$ 且某端没有导线时 core 自己实例化的私有节点（没有 `NodeId`，不进绑定表）。`UnitBinding.nodes` 只列该单位拥有的节点，线路组单位恒为空。
- 站址/线路的新增与删除、跨站搬移都按上面两条组合；`finish_edits` 只在批末调一次；重写范围同时落在该单位的 `UnitBinding` 上。
- 原型的原语不能跨实例共享（注册表校验的第 7 条），所以「删掉这个单位拥有的 core 对象」就是完整的回收；被重新 `connect` 的线路组端子不改组的 `PartKey`，因此不用重写它的 `UnitBinding`。
- 目标是把「一次连线/一次放元件」的重编译范围限制在一个站或一个线路组内，而不是全网。

core 句柄可能被复用的风险由「重建后整片重写映射」消除：重建的站/线路组对应的映射项全部替换，其它映射项不动；core 诊断里的句柄先经反查表转成游戏对象与 `ObjId`，找不到时只保留文本。

### 绑定表

装配在内存里维护四样东西：网络到 `NodeId` 的索引、部件到 `core::ElementId` 的读数索引、线路组（成员、组长度与部件，可由模型重算的派生缓存），以及按站址/线路组归属的**所有权表**（增量重建按它删除旧对象）。读档不重新装配，所以网络、部件与所有权表都要从存档里恢复，统一放在绑定表里；线路组不进存档，读档时由模型重新识别并与绑定表对照：

```rust
struct Binding {
    world_version: u64,                     // 与该批提交后的模型版本一致（失败批也更新）
    earth: NodeId,                          // 地节点
    units: Vec<UnitBinding>,                // 按装配单位分组，顺序即装配顺序
}
struct UnitBinding {
    unit: UnitKey,                          // 站址或线路组
    nodes: Vec<(NodeKey, NodeId)>,          // 该单位**拥有**的全部 core 节点
    parts: Vec<(PartKey, core::ElementId)>, // 该单位创建的全部 core 元件
}
enum UnitKey { Site(SiteId), LineGroup(LineId) }   // 线路组的键 = 组内最小 LineId
enum NodeKey {
    StationGround(SiteId),                  // 每站合成的接地网节点
    Net(PinId),                             // 以最小引脚为种子的混合等价类
    ProtoNet { owner: PortOwner, net: u16 },
}
enum PartKey {
    Prim { element: ElementId, prim: u16, sub: u8 },
    LineGroupPrim { group: LineId, prim: u8 },   // 0 = 串联互感网络，1 = 0 端电容网络，2 = 1 端电容网络
}
```

- 键只由模型与原型局部编号决定，与 core 槽位无关；`NodeId`/`ElementId` 才是槽位下标，读档后原样使用。
- `UnitKey::LineGroup` 的键是组内最小的 `LineId`：组成员由模型重新识别得到，键随成员集合变化（删掉最小的成员就会换键），所以拆分/合并/改成员都表现为「删旧键、写新键」。
- 线路组单位的 `nodes` 恒为空：组的端子都接在站侧节点上（只有 $n=1$ 且某端没有导线时才退化为 core 私有节点，私有节点没有 `NodeId`、不进绑定表）；`parts` 恒为 3 条。
- `NodeKey::ProtoNet` 是元件内部网络（母线网络、变压器内部节点、中性点等）的键；**每个 `NetDef` 都必有一个节点**：没有被导线合并时键是 `ProtoNet`，与引脚合并但仍是类内唯一内部网络时也取 `ProtoNet`，多个网络合并时归入 `Net(PinId)`。读档不需要解释它的语义，只要所有权表完整，增量重建就能按原样删掉再建。
- **校验**：逐条检查句柄在界内且槽位占用、节点确实是节点、元件确实是元件；每个单位的节点/部件都按原型与模型可重算（端口顺序、原语数、内部网络数；每个 `NetDef` 恰有一个 `ProtoNet` 节点或归入该站的 `Net`/`StationGround`；只算模型侧集合，不创建 core 对象），且每个 `PartKey` 的每个端子都指向存在的节点或 `None`；每个站址/线路组都有一条 `UnitBinding`（允许空），但**不要求**它覆盖别的单位拥有的节点。线路组另按模型重识别一次，组键（= 组内最小 `LineId`）、成员集合、$n$ 与端子表都必须逐项对上。任何一条不符都视为「模型与 core 世界不一致」，整次读档失败（事务性）。
- **维护**：站址/线路组的增量重建只重写该单位的 `UnitBinding`，其它单位不动；站重建时被重新 `connect` 的线路组端子只改 core 网表，不改 `Binding`。`world.compact()` 返回 `Remap`，按它重写全部 `NodeId`/`ElementId`。
- 绑定表只存句柄与局部编号，不存参数：电气参数以 core 网表为准；main 的 `WorldModel` 存玩家可见的参数与状态，每次编辑同时写两边。

### 开关为什么不是拓扑编辑

`ccineud-core` 的「理想开关」用拓扑编辑实现（`connect` / `disconnect` / 增删元件），代价是结构级重建：符号分解、数值分解、`Hy` 全部重做，大网一次代价很高。分合闸在游戏里是高频操作，不能每次都全量重算。所以：

- 开关、隔离开关、接地开关都是「小电阻/大电阻」两档的普通电阻，分合只改 `R`，失效等级是**数值级**：只重做所在块的数值分解，符号分解与编号不动。
- 代价是合闸有微小的接触电阻压降与损耗（2e-4 Ω 在 1000 A 下压降 0.2 V、损耗 200 W），分闸有极小泄漏（1e9 Ω 在 220 kV 下约 0.2 mA）。首版接受这两个代价。
- 好处是没有零阻抗回路的新触发面：任意合闸组合都不会让 core 报结构错误；接地开关合在带电导线上会得到巨大的电流与告警，而不是编译失败。
- 这条规则不是引擎对「开关」的识别，而是内容写出来的：原型的 `R` 表达式使用状态槽，`Select(closed, 2e-4, 1e9)`；引擎只做「状态变化 → 重算 → `modify_element`」。

### 维护与整理

- 删除留下的空洞不主动整理：core 的槽位空洞不影响正确性，只影响快照数组的稀疏度，而 main 通过自己的映射读取，不依赖稠密下标。空洞比例超过 1/4 时，在暂停状态下、没有待提交编辑时调 `world.compact()`（它会整体重编译，不要放在运行中的 tick 里），按返回的 `Remap` 重写 `Assembly` 与 `Binding` 里的 core 句柄；模型 id 不变，渲染无感。
- `world.load` 只在新建世界时调用；读档走 `World::restore`，运行期一律用编辑方法 + `finish_edits`。

## 仿真与时序

### 时钟与流速

```rust
struct RunState {               // 原 Session
    mode: RunMode,              // Sandbox（首版唯一）；后续加 Mission/Career
    start_of_day: f64,          // 秒，0..86400；默认 06:00
    sim_time: f64,              // 自开局起的仿真秒数（core 的 t 之外的另一份记账）
    speed: u16,                 // 0/1/10/60/600
    paused: bool,
    load_level: f32,            // 负荷水平 0.5–2.0
    objectives: Vec<u16>,       // 已完成的目标清单条目；随存档保存
    wall_acc: f64,              // 墙钟余量，满 0.1 s 跑一个仿真刻
    achieved_speed: f32,        // 最近一秒实际完成的仿真秒数 / 墙钟秒
    solver: SolverState,        // Ok | Failed(Diag) | CoreInvalid(Diag)
}
```

- 会话内没有主侧的 core 配置镜像：唯一的 `core::Config` 由 `GameWorld.sim.core` 持有（`World::config()`），main 不另存副本，只在 `NewWorld` 时把模板交给 `World::new`。产品路径不在运行期改它；testkit 的受控注入也只改运行时求解参数（见「与 testkit 的分工」）。
- 新会话的初始配置来自 `GameConfig.default_sim`（一个 `core::Config`）：main 以 `core::Config::default()` 为底，在一处覆盖游戏默认值（`step_levels = [0.1, 0.05, 0.025, 0.0125]`、`omega_ref = 2π·50` 等）；`NewWorld` 把 `init` 归一化为空方案并校验，失败则不建会话。
- `omega_ref` 是 `Config` 的字段（`State.omega` 的初值），不是 `init` 的一部分；`init` 首版恒为空。`event_capacity` 用 core 默认值，main 不使用 core 事件表。
- 配置随 `core::World::export_state()` 的 blob 保存，读档由 `World::restore(blob)` 整份还原；main 既不单独编码配置，也不在 `GameSession` 里保留第二份。
- **仿真刻恒为 0.1 s。** 一个仿真刻 = `core::World::advance_for(0.1)`；core 内部可以退到更小的步长档位，但游戏时间与显示节拍以 0.1 s 为单位。
- **流速是「每个墙钟秒跑多少个仿真刻」**：1× → 10，10× → 100，60× → 600，600× → 6000。main 每 tick 用 `MainCtx.dt` 累加墙钟，按流速算出应跑的刻数，受预算限制（见下）。
- **预算与降速。** 每个 `step` 最多用 6 ms 跑仿真刻（tick 总预算 8 ms，剩余留给消息与渲染节拍），单次上限 512 刻（只防病态情况长时间占用）。跑不完就少跑：`achieved_speed` 下降并随 `SimStatus` 上报，渲染显示「实际流速」。
- **暂停**只停止推进：编辑、开关、分接头、参数查看、存档照常；`sim_time` 不动。
- 时间只影响运行，不影响建造：建造即时完成，不消耗时间。

### 一个 tick 的顺序

```
step(ctx):
  1. 收消息：渲染命令、运行操作、存储命令、地形请求、UI blob
  2. 处理存储完成事件（读档完成 → 装世界；写档完成 → 回执）
  3. 应用命令批与运行操作：
       - 命令：校验 → 写模型 → 记墓碑 → 标脏（结构/数值/布局）→ 装配增量 → finish_edits；布局脏站址重算 plan 与 Pin.map
       - 运行操作：写状态槽 → 重算该元件的数值表达式 → modify_element
       - 批末：只要模型有改动就发模型增量（`version` 已 +1）；`finish_edits` 成功且结构变化时再重建显示表与统计口径并随增量发 `Table`；失败时保留旧表、只发 `Ack` + `Diag`
  4. 若上一刻求解失败或 core 结构待修复，且本批编辑成功：清失败、重试一次推进
  5. 时间控制：按 dt 与流速决定本 tick 跑几个仿真刻（core 处于编辑中时本批跑 0 刻）
  6. 每个仿真刻：
       a. 刷新到期的注入（按需，见「负荷注入」）
       b. advance_for(0.1)；失败则暂停并把诊断转成告警
       c. 每 10 刻取一次统计样本（历史曲线）
  7. 采样显示值：距上次快照 ≥ 100 ms 墙钟（或刚提交过结构编辑）→ 抽取 SceneValues、判定告警、发 Snapshot
  8. 发 SimStatus（有变化时）、Alarms（有变化时）、Stats（每秒）、Log、Objectives
```

要点：

- **编辑先于推进。** 同一 tick 里先提交编辑再推进，玩家看到的是「改完就生效」；core 的 `finish_edits` 是唯一提交点。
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
struct SceneRow { subject: Subject, metric: MetricId, idx: u16 }
enum Subject { System, Site(ObjId), Element(ObjId), Pin(ObjId), Line(ObjId) }   // proto 类型
```

- 行集合由「原型声明的 `display = true` 度量 × 实例」「端口通用度量 × 端口/抽头」「站址与系统汇总」生成；规则专用的度量（`display = false`）不产生行。表是 `proto` 类型：`Subject` 里的对象一律是 `ObjId`，`metric` 是注册表下标。
- main 另外保存一份与行对齐的内部取值索引（每行的句柄、部件/网络局部编号与取值入口），建表时一次算出；快照抽取只走这份索引，不逐行查编号。
- 行集合只在结构变化且 `finish_edits` 成功后重建；失败时保留旧表（见「提交与重建」）。渲染拿到表后建立 `subject -> 行区间` 的索引，快照只是一段与行对齐的 `f32`。
- 取值为 `Vec<f32>`，顺序 = 行顺序；单位由注册表的 `UnitDef` 固定，数值一律非 NaN（无意义时写 0 并在告警里说明）。交流量由 core 的峰值复相量换算成 RMS：$U_{\rm rms} = |U|/\sqrt2$、$I_{\rm rms} = |I|/\sqrt2$，功率 $P = \tfrac12\mathrm{Re}(UI^\ast)$。
- 首版内容包声明的量：

| 量 | 对象 | 来源 |
|:--|:--|:--|
| 电压（RMS kV、偏差 %、相角 deg） | 引脚、母线抽头 | 节点交流包络 |
| 电流（RMS A） | 引脚、端子、线路 | 组电流（线路取所属组串联网络的端口电流） |
| 有功/无功（MW/Mvar）与负载率（%） | 元件、线路、站址 | 组电流 × 电压，或快照列 |
| 机组功角、转速、出力/无功 | 发电机原型 | 快照列 $\delta,\Omega,P_e,Q_e$ |
| 负荷实际功率与取电比例 | 负荷原型 | 注入电流 × 电压 |
| 站址总负荷/总出力/最高最低电压/告警级别 | 站址 | 站内对象聚合（度量聚合） |
| 系统频率、总发电/总负荷/总损耗、极值、计数 | `System` | `StateInfo.omega` 与聚合 |
| 告警级别（0 无 / 1 信息 / 2 警告 / 3 错误） | 站址、元件、线路、引脚 | 规则求值结果聚合 |

- 状态与参数不进显示表：它们随模型增量同步，渲染从镜像读。
- 快照采样：按墙钟 ≥ 100 ms 一次，成功提交结构后立即补一发；`finish_edits` 失败期间继续用旧表（失效行取 0）。渲染按最新值显示，首版不做插值。

### 告警与诊断

```rust
struct Diag { severity: Severity, code: u16, subjects: Vec<Subject>, params: Vec<f64> }
struct Alarm { id: u32, level: AlarmLevel, code: u16, subjects: Vec<Subject>, since: f64, params: Vec<f64> }
```

- **来源**：core 的 `Diagnostic`（装配/结构/求解）经反查表映射到游戏对象；main 自己的判定完全由注册表规则给出（电压越限、过载、频率、未取电、无接地、悬空端子、机组停机……都是 `AlarmRule`，主体是 `AlarmSubject`，条件由规则程序表达）。
- **阈值**（`features.md`）：0.4 kV 侧 +7%/−10%，10 kV ±7%，35/110/220/500 kV ±10%；频率 49.8–50.2 Hz；负载率 80% 黄、100% 红。这些是注册表 `thresholds` 数据表，规则按额定电压查表。
- **去重与稳定 id**：告警 id = 哈希 `(code, 主体集合)`，条件持续时沿用同一 id 只更新 `since`；条件消失即删除。渲染按 id 做增删，不重排列表。
- **聚合**：每个对象最多一条「最高级别」告警行显示在对象上；完整列表按级别与时间排序。数千负荷同时失电时不逐栋发告警——按站址聚合成一条「未取电 N 户」。
- **本地化**：`code` 是稳定编号，`params` 是数字参数；文本由渲染按注册表的 `text_key` 本地化。
- 规则可以引用标签（`load`、`dwelling`、`grounding`……），所以「居民楼」「接地网」这类概念只存在于内容，不进入引擎分支。

### 统计与历史

- 每 10 个仿真刻（1 s 仿真时间）采一个样本进环形缓冲：总负荷、总出力、频率、最高/最低电压偏差、过载元件数、未取电户数；具体量由注册表的统计规则给出。
- 汇总值每墙钟秒随 `Stats` 下发一次；曲线数据在渲染打开统计面板时按需请求（`RequestHistory`）。
- 沙盒附加统计（元件数、站址数、线路长度、负荷数/户数）在结构变化后重算一次，随 `Stats` 下发；它们同样是标签 + 聚合的结果。

## 编辑

### 命令批

渲染把一次用户动作（或一串合并的动作）编成一批命令，带请求号；main 按顺序应用，整批共享一次 `finish_edits`：

```rust
struct EditCmd { req: u32, op: CmdOp }      // proto 类型：对象引用一律是 ObjId
enum CmdOp {
    Place { proto: ProtoId, preset: u16, site: Option<ObjId>,
            diagram: Option<(DiagramPos, u8)>, map: Option<(TileRect, u8)>,
            dims: Dims, params: ParamSet, states: StateSet },
    Remove { obj: ObjId },
    MoveDiagram { obj: ObjId, pos: DiagramPos, rot: u8 },
    MoveMap { obj: ObjId, tiles: TileRect, rot: u8 },   // 站内元件因此改为显式地图放置
    MoveSite { site: ObjId, tiles: TileRect, rot: u8 },
    SetSiteFrame { site: ObjId, pos: DiagramPos, size: DiagramPos },
    SetMapEdit { chunk: ChunkKey, edit: ChunkEdit },   // 铺地/拆房：材质覆盖 + 删除生成装饰
    Rename { obj: ObjId, name: String },
    SetSiteLayout { site: ObjId, proto: ProtoId, style: ParamSet },
    SetParams { obj: ObjId, params: ParamSet },
    AddTap { element: ObjId, net: u16, pos: DiagramPos },
    RemoveTap { tap: ObjId },
    DrawLine { from: ObjId, to: ObjId, proto: ProtoId, conductor: ConductorType,
               route: Vec<RouteNodeRef>, attach: [Attach; 2], params: ParamSet },
    RemoveLine { line: ObjId },
    SetLineParams { line: ObjId, params: ParamSet },
    SetLineRoute { line: ObjId, route: Vec<RouteNodeRef> },
    SetLineAttach { line: ObjId, attach: [Attach; 2] },
    AddWire { a: ObjId, b: ObjId },
    RemoveWire { wire: ObjId },
    CopySelection { members: Vec<ObjRef> },       // 写入 main 的剪贴板
    Paste { at: DiagramPos },                       // 粘贴剪贴板，整体平移到 at
    MakeBundle { members: Vec<ObjRef>, expanded: bool },   // 新建或替换成组
    SetBundleExpanded { bundle: ObjId, expanded: bool },   // 改展开/收起
    DissolveBundle { bundle: ObjId },                      // 拆组
    SetSubBox { site: ObjId, pos: DiagramPos, size: DiagramPos, label: String },
    RemoveSubBox { subbox: ObjId },
    Undo { count: u32 }, Redo { count: u32 },
}

enum RouteNodeRef { Waypoint(GeoPos), Tower { tower: ObjId, route_port: u32 } }   // 命令里的路由节点；main 换成 RouteNode
```

- **没有「放置某种元件」的命令**：`Place` 只带原型、预设、维度、参数与两个视图的位置；角色与合法性由原型决定。放置站址、元件、地图物走同一条命令，线路走 `DrawLine`；站外结构（杆塔）也是 `Place`，只是 `site = None`、没有单线图位置。
- **杆塔没有专用命令**：放置、移动、旋转、改参数、删除分别走 `Place`/`MoveMap`/`SetParams`/`Remove`；把塔挂到线路上是 `SetLineRoute`，每条线路要指明挂在哪个挂点。`Remove` 一座被线路引用的塔会同时改写这些线路的 `route`（模型引用清理），撤销时塔与线路一起恢复。
- **线路路由**：`DrawLine` 与 `SetLineRoute` 里的 `RouteNodeRef` 按 From → To 排列；`Tower` 引用已经存在的站外元件并带挂点下标，`Waypoint` 是无杆塔的拐点。删除线路不删除杆塔（塔是普通结构）；自动立塔的塔由工具在不再被引用时另行删除。
- **编号先换成句柄**：main 收到一批命令后先逐条把 `ObjId` 经 `WorldModel.objects` 换成内部句柄，再做校验与应用；编号查不到或类型不符（例如拿元件编号当站址用）就是该条命令失败。
- **地图接线与单线图接线是同一条命令。** `AddWire` 不携带视图信息；main 只按站址规则校验，不看两端是否有地图锚点。`Pin.map` 为空只影响显示与地图交互，不影响电气合法性；渲染在本地按当前视图的锚点做吸附与预览。
- **校验只在 main，且由注册表驱动**：对象存在、角色匹配、站址归属（站内元件必须有站址，站外结构必须没有）、地块不重叠、放置谓词（材质属性/坡度/占用）、维度与参数在 schema 范围内、端口存在、抽头网络存在、导线两端不重复、**导线两端属于同一站址或一端是落在该站的线路端引脚（否则 `CrossSiteWire`）**、抽头只能建在所属元件所在站址内、站外元件没有电气端口与原语且只有地图放置、每站至多一个 grounding 元件、`route` 里的塔存在且是站外结构（`site = None`）、`route_port` 是它的挂点下标（否则 `BadRoutePort`）、同一条线路里同一座塔不重复、站框尺寸不小于 plan 打包的最小值、`SetMapEdit` 的材质存在且装饰下标在该块的生成数组范围内。电气合理性一律不查；挂点是否已被别的线路占用也不查。站内元件的 `Place` 可以不带地图矩形（`map = None`，由打包器分配）；`MoveMap` 写显式放置并重算该元件全部引脚的 `Pin.map`。
- **失败语义**：批内命令按顺序应用，遇到第一条失败即停止，返回 `Ack { req, result: Err { cmd_index, code } }`；已应用的命令**不回滚**（与 `features.md` 的「自由与后果」一致），但会提交并回一个模型增量，渲染刷新到实际状态。渲染对可预判的错误在本地先拦，减少往返回合。
- **一次用户动作 = 一批命令**：例如「删除站址」展开成删元件 → 删线路 → 删导线 → 删抽头 → 删站址，共享一次装配提交。

### 提交与重建

1. 命令应用后，按触及的站址/线路标脏，批末重算受影响的线路组：组成员、任一端锚点、路由骨架或 $n$ 变了都让组**结构脏**（删旧组、建新组）；杆塔的移动/旋转/改参数（挂点几何变了）与 `SetLineParams` 只改 $\ell$、$\mathbf R$、$\mathbf L$、$\mathbf C$，标为**数值脏**，不重建组。
2. 装配增量：删旧 core 对象 → 重建这些站与结构脏的线路组 → `finish_edits()`；数值脏的组按新长度/参数重算矩阵并 `modify_element`，不动拓扑（失效等级由 core 判定：耦合系数从 0 变为非 0 会改变 $\mathbf L_0$ 的零模式，core 可能判为结构级，main 仍只调 `modify_element`）。
3. 只要批内有模型改动，`WorldModel.version + 1` 并累计本批的 `ModelOp`；`Binding.world_version` 同步更新。
4. **布局脏独立于结构脏。** `Place`/`MoveMap`/`Remove`/`MoveSite`/`SetSiteLayout`，以及影响锚点表达式的 `SetParams`，都标脏相关站址；批末重算 `plan` 与受影响引脚的 `Pin.map`，作为 `Site`/`Pin` 的普通模型更新随 `WorldDelta` 下发。这一步是显示与地图交互的数据，不依赖 `finish_edits` 是否成功；显式放置的元件是固定障碍，自动元件按打包顺序重排。
5. 出站：先发 `WorldDelta`（模型增量，含新对象的 `ObjId` 与更新对象）。`finish_edits` 成功且结构变化时，再重建 `SceneTable`、重算统计口径并发 `Table`；之后下一发 `Snapshot` 带新 `table_version`。
6. `finish_edits` 失败：模型与 core 都保留编辑后的样子（core 仍在编辑中），`solver = CoreInvalid(diag)`；`Ack` 带诊断，渲染显示错误并允许继续修改。此时**保留旧 `SceneTable`**：表中引用已删对象/新增对象的行由 main 的取值索引写 0，`Snapshot` 继续用旧 `table_version`；下一次 `finish_edits` 成功才重建表。因为 core 处于编辑中，`export_state` 返回 `EditsPending`，存档在修复前不可用。

### 运行操作

```rust
enum RuntimeOp {                    // proto 类型：对象引用一律是 ObjId
    SetState { obj: ObjId, slot: u16, value: StateValue },
    SetSpeed { speed: u16 },
    SetPaused { paused: bool },
    SetLoadLevel { scale: f64 },          // 0.5–2.0
}
```

- 开关、分接头、机组、投切都只是「写状态槽」：main 重算该元件计划的数值，调 `modify_element`，失效等级由 core 自动判定；随后按「隐式欧拉窗口」请求格式切换（只对数值突变的状态变化）。
- 参数与状态分离不变：`SetParams` 是建造参数（进撤销栈），`SetState` 是运行设定（不进撤销栈）。
- 流速与暂停只改 `RunState`，不动网表；`SetLoadLevel` 写 `RunState.load_level`，改的是全部负荷请求功率的全局缩放，下一批刷新时生效。
- 运行操作不进撤销栈。

### 撤销栈的边界

- 进栈：放置/删除/移动/旋转/改名/改参数（建造参数）、接线、抽头、线路路由（含杆塔与挂点）、杆塔的放置、移动与旋转、显示分组、子框、地图物、地图铺地/拆房（`SetMapEdit`）。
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
    wire: WireState,                  // 序号、待 Ack、出站队列等协议状态
    pending: PendingStorage,          // 已提交、尚未完成的存储请求
}

enum GameMode {
    Boot { registry: Registry },                       // 已完成加载与校验，等握手
    Menu { registry: Registry },                       // 主菜单：有注册表，没有世界
    Playing { session: GameSession, slot: Option<SaveSlot> },
    Fatal { error: BootError },
}

struct GameConfig {
    default_sim: core::Config,        // 新会话的配置模板；不进 settings，可由 GameEnv 注入
    last_speed: u16,                  // 上次流速，来自 settings
    last_map: MapPresetId,            // 上次地图预设，来自 settings
}
```

- `Game::new()` 使用内置内容与默认配置；`Game::with_env(GameEnv)` 供工具、测试与将来的外部内容包使用。两者都先 `ContentSource::load`、再调用 main 的启动校验；失败进入 `Fatal`，不 panic，也不进入菜单。
- `GameMode` 的不变量：`Boot`/`Menu` 恰有注册表、没有会话；`Playing` 恰有一个会话、没有独立注册表；`Fatal` 两者都没有。退出到主菜单时注册表从会话移回 `Menu`，`ObjId` 高水位留在 `Game`，所以下一局不会复用上一局的编号。
- `SessionState` 是线协议上的七值枚举，由 `GameMode` 与 `RunState` 派生：`Boot → Boot`、`Menu → Menu`、`Playing` 按 `RunState.solver` 与暂停状态给出 `Running/Paused/Failed/CoreInvalid`、`Fatal → Fatal`。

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
| `Playing` | 不检查、不换注册表。内容在游戏中被外部改动时，退出到主菜单后按 `Menu` 规则刷新 |

- `RegistryMeta` 不是「连接后只发一次」：启动发一次，之后只在 `Menu` 中注册表变化时重发；`Playing` 中永远不发。渲染把它当作整体替换，清空旧的注册表派生缓存；此时没有世界，所以不需要重建镜像。
- `Welcome` 只带协议版本、会话号与构建号；schema/content 由 `RegistryMeta` 携带，避免内容刷新后 `Welcome` 里的标识过期。
- 同一份 `RegistryMeta` 之后建立的世界，其 `WorldFull/Table/Snapshot` 必须来自同一注册表；每个 `GameSession` 建立时都检查这一点。

### `GameSession` 与配置归属

```rust
struct GameSession {
    world: GameWorld,
    registry: Registry,               // 本会话恒定；存档头的 schema/content 来源
}
struct GameWorld {
    model: WorldModel,
    sim: Simulator,
    run: RunState,                    // 原 Session
    ui_blob: Vec<u8>,
}
struct Simulator {
    core: core::World,                // 持有本会话唯一的 core::Config
    assembly: Assembly,
    binding: Binding,
}
```

- 一个 `GameSession` 对应一次「主菜单开局/读档 → 退出回到主菜单」。`GameSession` 只在 `GameMode::Playing` 中存在；主菜单不保留世界，也不保留上一局会话。
- 会话内 `registry` 不可变；仿真配置由 `world.sim.core` 持有，产品路径不在运行期改它。只有 testkit 的显式注入会通过 `World::set_config` 改运行时可调项（`atol`/`rtol`/`max_iter`/`max_attempts`/`implicit_euler_window`/`omega_update_interval`/`h_mode`/`event_capacity`）；`step_levels`、`omega_ref` 与 `init` 是构造期字段，注入时不能改。运行期只通过命令与运行操作修改 `WorldModel`、`Simulator` 与 `RunState`。
- `Playing { slot }` 记录会话绑定的存档槽：读档时为读入的槽，手动保存成功后更新为该槽，新游戏为 `None`。`slot` 不进存档；退出时写 `slot`，没有绑定则写 `save.auto`。
- 世界与注册表同生共死（配置在 world 的 core 里），从类型上保证「一个世界只被一份注册表与一份配置解释」；建会话失败（新世界参数非法、配置非法、读档失败）时注册表留在主菜单，当前状态完全不动。
- 读档解码产物就是 `GameWorld`：core 的 `StateBlob` 自带配置，成功后才把注册表移入新的 `GameSession`，不再有单独的 `SessionParts`。

### 主菜单、进入游戏与退出

- 启动：首个 tick 发 `Welcome`；收到 `Ready` 后发 `RegistryMeta`，随后进入 `Menu` 并发 `SessionState::Menu`。主菜单没有 `WorldFull/Table/Snapshot`；渲染收到 `SessionState::Menu` 时清空世界镜像。
- 主菜单接受 `NewWorld` 与 `Load`，两者都会新建 `GameSession`：
  - `NewWorld`：clone `GameConfig.default_sim`，把 `init` 归一化为空方案并校验，然后建 `core::World`；`slot = None`，`id_base = Game.ids`。配置非法时拒绝并保持 `Menu`；
  - `Load`：先读档字节，用菜单里的注册表校验并解码出 `GameWorld`（core 的 `StateBlob` 自带配置）；成功后才把注册表移入新会话，`slot = Some(slot)`；
  - 进入 `Playing` 后发 `WorldFull + Table + Snapshot`（读档再发 `RestoreUi`）。
- `NewWorld` 与 `Load` 只在 `Menu` 接受；`Playing` 中发送按非法迁移拒绝，当前会话不变。要换游戏必须先 `BackToMenu`。
- `BackToMenu` 只在 `Playing` 接受：先按当前会话编码并提交到绑定槽或 `save.auto`，然后销毁 `GameSession`、把注册表移回 `Menu`、发 `SessionState::Menu`。保存失败（`EditsPending`、存储错误）只记日志/诊断，仍然回主菜单，会话不保留。
- `Quit` 只在 `Menu` 接受；`Playing` 中拒绝。游戏内只有「退出到主菜单」，程序退出是主菜单的动作。退出时已提交的写由存储层完成，未完成的读/列表丢弃。
- 退出写档的完成事件在主菜单到达；`Game` 用 `PendingStorage` 继续对账，失败只记日志，不会把已经销毁的会话重新建出来。

## 只读世界视图（mod API）

`GameWorld` 是状态根，也是引擎对外的**唯一产品只读访问面**（`testkit` 的 `model()`/`core()` 原始借用是测试专用例外）：集成测试的 oracle 与将来的 mod API 都只经这套 getter 读世界，**不再有 `ModelView` 这类归一化投影**。投影会引入第二份字段布局，模型每改一处就要同步两处，mod 拿到的也不是活数据；getter 直接借用 `GameWorld` 里的活结构。

### 原则

- **只读。** 全部 `&self`、返回借用；不提供 `&mut GameWorld`，也不返回可写句柄。改世界的唯一入口仍是命令批与运行操作，确定性、撤销栈与模型增量因此不会被绕开；mod 将来的写入路径也只能是「发命令」，不是直接改模型。
- **不分配、不排序、不 panic。** 迭代按槽位下标升序（`Slab` 天然如此）或按 `ObjId`/`ChunkKey` 升序；不建临时 `Vec`、不按内容排序、不做哈希遍历；越界与空槽返回 `None` 或空迭代器。需要内容序的调用方自己排。
- **借用期限。** 返回值与 `&GameWorld` 同寿，下一次 `&mut GameWorld`（下一条命令批、下一 tick）后失效；与 `core::World::netlist()` 的约定一致，跨 tick 使用要自己拷贝。
- **稳定契约。** 这些类型与 getter 是公开 API：只加字段与方法，不删、不改已有语义。新增元件、地块、建筑或装饰种类不需要新 getter——种类是注册表数据，getter 只回 `ProtoId`、`MaterialId`、`MetricId` 这类下标。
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
    fn map_preset(&self) -> MapPresetId;
    fn chunk_edit(&self, key: ChunkKey) -> Option<&ChunkEdit>;
    fn chunk_edits(&self) -> impl Iterator<Item = (ChunkKey, &ChunkEdit)>;  // 按 (cx, cy) 升序

    // 站址、元件、线路、地图物
    fn sites(&self) -> impl Iterator<Item = (SiteId, &Site)>;
    fn site(&self, id: SiteId) -> Option<&Site>;
    fn elements(&self) -> impl Iterator<Item = (ElementId, &Element)>;
    fn element(&self, id: ElementId) -> Option<&Element>;
    fn lines(&self) -> impl Iterator<Item = (LineId, &Line)>;
    fn line(&self, id: LineId) -> Option<&Line>;
    fn props(&self) -> impl Iterator<Item = (PropId, &Prop)>;
    fn prop(&self, id: PropId) -> Option<&Prop>;

    // 连接：引脚与导线
    fn pins(&self) -> impl Iterator<Item = (PinId, &Pin)>;
    fn pin(&self, id: PinId) -> Option<&Pin>;
    fn wires(&self) -> impl Iterator<Item = (WireId, &Wire)>;
    fn wire(&self, id: WireId) -> Option<&Wire>;

    // 显示分组与子框
    fn bundles(&self) -> impl Iterator<Item = (BundleId, &Bundle)>;
    fn bundle(&self, id: BundleId) -> Option<&Bundle>;
    fn subboxes(&self) -> impl Iterator<Item = (SubBoxId, &SubBox)>;
    fn subbox(&self, id: SubBoxId) -> Option<&SubBox>;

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
- 地形、显示表与快照不进这套 getter：地形由 `mapgen` 纯函数按 `(preset, seed, chunk)` 重算，显示表与快照是消息契约，测试分别经 `TerrainRequest` 与 `Table`/`Snapshot` 断言，同一语义不在两处各留一份。
- `core::World` 不进产品读 API：它带第二套句柄命名空间，读电气结果的产品路径是显示表与快照；测试要直接看 core 时走 `testkit` 的 `core()`（见 [integration-test.md](integration-test.md)）。
- 会话配置也不进产品读 API：`core::Config` 的 `init` 带 `NodeId`/`ElementId`，暴露它等于把 core 句柄命名空间带进 mod 契约。需要断言配置时走 testkit 的 `core().config()`；产品侧唯一需要知道的是「配置由 world 持有、随存档走」。
- 只读视图不随数据复制：`Site.elements`、`Element.ports`、`Line.route`、`Pin.owner` 这些引用字段以句柄形式直接暴露，调用方按需二次查表；越界引用由模型不变量保证不会出现，getter 不做额外校验。

### 与 testkit 的分工

`testkit` feature 只加三样东西，不重复只读视图：

1. **原始借用**：`model()`（`&WorldModel`）与 `core()`（`&core::World`），只用于整体/增量等价检查与 core 状态断言；字段布局不是产品契约。
2. **派生报告**：`debug_summary`（计数与版本号）、`binding_report`（单位、节点、部件与端子、地、所有权与校验结果）、`assembly_summary`（网络/部件/组键）与 `rebuild_and_compare`（整体 vs 增量）。报告是拥有所有权的诊断结构，放在数据所属模块（`runtime`、`assemble`、`sim` 等），feature 关闭时不编译。
3. **注入**：内容源替换、故障注入（`TestOverrides`）、编号起点、运行时配置注入（`GameSession::set_solver_config(SolverConfigPatch)` → `World::set_config`，patch 只含运行时可调项），以及 `Sim` 的直连入口（`apply_cmd_batch`/`advance_sim`）。
   `force_solver_failure` 内部对 `World::set_config` 做「改极端 `max_iter`/`atol` → 推进 → 无论成败恢复原配置」，保证失败诊断来自 core 的真实求解路径；配置不是 `TestOverrides` 的持久字段，恢复后 `to_bytes` 与未注入时逐位相同。

派生报告与注入点都不进存档：`TestOverrides`、计数器与报告结构都用 `#[cfg(feature = "testkit")]`，关闭时不存在；`to_bytes` 的字节序列在两种 feature 设置下必须逐位相同（`INV-SAVE-01`）。直连入口必须复用 `step` 的同一条命令应用与推进函数，不得出现第二套编辑或推进语义。

## 存档与设置

### 存档内容

存档由 `GameSession` 编码：`GameSession::to_bytes(&self) -> Result<Vec<u8>, SaveError>` 把世界与运行状态一起写成字节；core 的配置在 `Simulator.core` 的 `StateBlob` 内，main 不单独编码。读档先按借用校验并解码出 `GameWorld`，成功后才把注册表移入新的 `GameSession`，失败时注册表仍留在主菜单手里。没有为存档另设镜像结构；注册表只写标识（schema/content），不写内容本身。

```rust
struct GameSession {
    world: GameWorld,
    registry: Registry,              // Menu 中由 Game 持有；进入 Playing 后移到这里
}
struct GameWorld {                   // 状态根：世界状态的主体
    model: WorldModel,               // 地图、站址、元件、线路、地图物、引脚、导线、显示分组与模型版本
    sim: Simulator,                  // core::World（含配置）、装配映射、绑定表
    run: RunState,                   // 时钟、流速、暂停、负荷水平、目标状态
    ui_blob: Vec<u8>,                // 渲染的 UI 状态，main 只存放与回发
}
struct Simulator {
    core: core::World,
    assembly: Assembly,              // 网络/部件读数索引、线路组与反查表；读档时从 Binding 重建
    binding: Binding,
}
```

字节流按固定顺序写成（无外层结构）：

```
magic | version | proto | schema | content
| WorldModel | RunState | Binding | core_len + core_state
| ui_len + ui_blob | digest
```

- **字段顺序固定。** 每段按声明顺序写，容器按槽位/索引升序写，不依赖哈希遍历；同一状态重复保存得到相同字节。`digest` 覆盖它之前的全部字节，用于防损坏。
- **`WorldModel` 直接编码。** 每个竞技场按槽位顺序写占用标记与对象载荷（含元件解析后的挂点几何与引脚地图锚点——读档不重新求值内容表达式）；`Slot.obj` 不写，`WorldModel.next_obj` 与 `WorldModel.objects` 也不写。读档时按「竞技场类型顺序 + 槽位升序」从 `id_base` 起重新发号，重建反查索引，结束后 `next_obj = id_base + 读入对象数`；`id_base` 由 `Game.ids` 传入当前实例的高水位，保证读档后不会重新使用本实例已经用过的编号。
- **`Simulator` 只编码世界侧。** `Binding` 按 `UnitKey`、`NodeKey`、`PartKey` 的稳定顺序写；core 世界调 `sim.core.export_state()` 得到 `StateBlob`，整份写进 `core_state`，main 不翻译、不裁剪。配置在 `StateBlob` 内部（`version | digest | config | netlist | events | state`），main 既不读它的字段，也不另写一段；`World::restore(blob)` 从同一份 blob 还原配置、网表与状态。
- **`RunState` 只写持久字段。** `mode`、`start_of_day`、`sim_time`、`speed`、`paused`、`load_level`、已完成的目标等写入；`wall_acc`、`achieved_speed`、`solver`、统计、告警、历史、撤销/重做栈都是运行期状态，不写，读档后按默认值重建。
- **`ui_blob` 直接写。** 渲染编码、main 不解释；读档后原样回发。
- **注册表标识在头部。** `schema` 与 `content` 由 `session.registry` 写入；读档时逐项与主菜单当前注册表比较，不符整体拒绝。原型以 `ProtoId` 直接编码：内容哈希不符时整档拒绝，所以同一份可接受的存档里 `ProtoId` 与原对象一一对应，不再另存原型键表。
- **编号不进存档。** `ObjId` 只服务 main 与渲染之间的同步，读档后按「对象编号」一节的规则重新发号，再发 `WorldFull`。
- **存档不含显示表、告警、历史与装配缓存。** 绑定表只保存推导结果对到 core 的句柄；网络、线路组（由模型重新识别）、显示表与反查表在读档时由模型与绑定表重建。

### 保存与还原

- **保存**：先把本 tick 的编辑批提交完（`to_bytes` 要求没有待提交编辑，否则以 `EditsPending` 失败），再把渲染随 `StorageCmd::Save` 发来的 `ui_blob` 放进 `GameWorld.ui_blob`，调用 `session.to_bytes()`。它内部调 `sim.core.export_state()`；网表含 `Dynamic` 时 core 返回诊断（首版装配不产生 `Dynamic`），`to_bytes` 把这条诊断当成存档失败上报，不写坏档。编码是同步的，大网下要几十毫秒：手动存档与退出存档允许这一次卡顿；自动存档在墙钟节流下触发，见「槽位、设置与版本」。若 `solver = CoreInvalid`（上一次 `finish_edits` 被拒），`export_state` 返回 `EditsPending`，本次存档直接失败并提示先修复结构。
- **还原**：先按菜单里的注册表校验头部，再调 `core::World::restore(core_state)`；blob 自带配置与网表，core 先用「规范化配置 + 规范化网表」复核摘要，再在空 World 上装入配置、网表、事件表与状态；失败时整体不生效，返回诊断。它内部要对这份网表做一次编译，所以 `layout()`、`snapshot()` 与后续推进立即可用；编译产物只是缓存，状态仍以 blob 为准。这是 main 对 core 唯一新增的存档侧接口（见「与其它 crate 的接口要求」）。
- 事件表：main 不使用 core 的事件表（编辑与运行操作都在 tick 边界直接提交），所以 blob 里的事件表为空；还原后仍为空。
- `sim_time` 与 core 的 `t`：一次仿真刻恰好推进 0.1 s、失败不提交，所以两者在存档时同源；读档后以 `sim_time` 作为游戏时钟显示，core 用 blob 里的 `t` 继续推进。
- 读档是事务性的：先解码出 `GameWorld`，任何一步失败（头部校验、模型解码、core 还原、绑定校验、注册表不符）都返回错误，主菜单与其注册表不动，也不会产生半个会话。

### 读档流程

```
1. 主菜单收到 StorageCmd::Load { slot } → Storage::read("save.<slot>") → 记 OpId
2. Read 完成事件：确认仍处于 Menu；用当前注册表校验 magic/version/proto/schema/content/digest
3. 失败 → LoadResult::Err，主菜单与注册表不动
4. 解码 WorldModel（按固定顺序重新发号）、RunState、Binding、core_state、ui_blob
5. World::restore(core_state) → 失败则 LoadResult::Err（配置在 blob 内，不再单独解码）
6. 用 Binding 校验句柄并重建内存里的 Assembly（网络、线路组、部件、反查表）；
   校验 Binding.world_version 与 WorldModel.version 一致，按模型重算一次网络等价类与线路组，
   确认每个 NodeKey、组键与 PartKey 都对得上
7. 成功：把菜单里的注册表移入新 GameSession，进入 Playing { slot: Some(slot) }
8. 发 WorldFull → Table → Snapshot；再发 RestoreUi(game.ui_blob)；SessionState 按 RunState 给出
```

- 读档不重建 core 网表、不重放编辑与运行操作：core 世界与 main 模型都是存档时的样子，绑定表把它们接起来。校验绑定表时会按模型重算一次网络等价类与线路组（只算模型侧的引脚/网络与成员集合，不创建 core 对象），用来确认每个 `NodeKey`、`UnitKey::LineGroup` 的键/成员数与 `PartKey` 都还对得上。线路组不存档，读档后重新识别，所以「存档时的分组」与「读档后的分组」必须逐项相同；不同即视为模型与绑定表不一致，整次读档失败。
- 还原后比较 core 的 `state().t` 与存档的 `sim_time`：不一致以 core 的 `t` 为准、把 `sim_time` 对齐，并记一条诊断。
- core 的 `World::restore(blob)` 在空 World 上整体还原配置、网表与状态；不再使用「按绑定表重建网表→`load`→`import_state`」的退路。
- 读档只在主菜单接受；`Playing` 中发 `Load` 按非法迁移拒绝，当前会话不变。

### 槽位、设置与版本

- 存档槽位：`save.0` 起，最多 8 个手动槽 + `save.auto`；列表经 `Storage::list` 过滤 `save.` 前缀，按槽号排序。
- 设置单独一个键 `settings`：主体是渲染的 UI blob（音量、缩放、键位、色盲模式等）；main 自己的少量项（上次流速、上次地图预设）由 main 写进同一个键的独立段，读入后刷新 `GameConfig`。默认仿真配置不进 settings：它由 `Config::default()` + 游戏覆盖在构造期确定。设置同步用 `SaveUi(blob)`（渲染每 2 s 一次、进入世界/存档/退出前各一次），读取用 `LoadSettings`。
- 版本迁移：首版不做；`version`、`proto`、`schema` 或 `content` 不符直接拒绝并提示（pre-alpha 策略）。
- 自动存档：只在 `Playing` 生效，按**墙钟**每 5 分钟触发一次，只在「没有待提交编辑、`solver != CoreInvalid`」的 tick 上写 `save.auto`；`to_bytes` 同步完成，允许这一次卡顿。失败（平台存储不可用或 `EditsPending`）只记日志、不打断游戏；自动存档不改变 `Playing.slot`。
- 手动存档：成功后把 `Playing.slot` 更新为该槽；失败保持原绑定。
- 退出存档：`BackToMenu` 时写 `Playing.slot`，没有绑定则写 `save.auto`。编码或提交失败只记日志/诊断，仍然销毁会话并回主菜单；写完成事件在主菜单到达，失败只记日志。
- `Quit` 只在主菜单接受，返回 `Exit`；已提交的写由存储层完成，未完成的读/列表丢弃。

## 消息协议（ccineud-common）

`ccineud-common` 的 `proto` 模块只放消息、线格式对象与编解码，不含语义：main 与 render 各自把消息翻译成自己的类型。本文「世界模型」与「注册表与原型」写的是 main 的数据形状；`proto` 的公开类型是它的线格式镜像——字段一一对应，对象引用一律换成 `ObjId`。两份定义由同一份字段表生成（宏或代码生成），手写两份也可以。注册表的数据结构放在同一 crate 的 `registry` 模块（原型、材质、度量、符号、规则、表达式、原语与地图预设数据），`RegistryMeta` 等消息按需引用它们；`content` 模块放首版内容包。`content` 不参与编解码，render 只需要 `registry` 里的表现子集类型。

### 编码与分帧

- 小端、定长整数、无对齐填充；`Packet` = `u32 len | u16 kind | u16 flags | u32 seq | payload`，`len` 是 payload 字节数（不含头）。`proto` **不分片**：一条消息就是一个 `Packet`，由 lib 的 `Message` 整块搬运（lib 不设大小限制）；实现只在单条消息超过 16 MiB 时记一条警告（软阈值，不是协议上限），`WorldFull` 随世界规模线性增长。
- 字符串 = `u16 len + UTF-8`；列表 = `u32 count + 元素`；枚举 = `u8 tag + 负载`；可选值 = `u8 tag + 值`；`f32/f64` 按 IEEE-754 位模式。
- 浮点一律 finite；NaN 不编码（main 侧保证不产生，render 侧解码后按 0 处理并计一次协议警告）。
- `seq` 每方向独立单调递增，从 1 开始；渲染发现序号跳变就请求重同步。
- 编解码必须是纯函数、无分配池、可 fuzz：解码失败返回错误，不 panic，不部分应用。

### 对象编号

`proto` 模块里不出现 main 的槽位句柄，所有对象引用都是 `ObjId`：

```rust
struct ObjId(u64)                   // main 实例内自增、永不复用、不进存档
enum ObjKind { Site, Line, Element, Prop, Pin, Wire, Bundle, SubBox }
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
    Menu --> Running: NewWorld / LoadSlot 成功（新建 GameSession）
    Running --> Menu: BackToMenu（保存并销毁 GameSession）
    Running --> Paused: SetPaused(true)
    Paused --> Running: SetPaused(false)
    Running --> Failed: 求解失败
    Failed --> Running: 编辑后重试成功
    Running --> CoreInvalid: finish_edits 被拒
    CoreInvalid --> Running: 下一次 finish_edits 成功
    Boot --> Fatal: 协议/schema 不符 / 内容校验失败
    Menu --> Fatal: 内容刷新校验失败 / 不可恢复错误
    Running --> Fatal: 不可恢复错误
```

- 两侧启动：web 上 TS 先起 Worker 的 main 实例、再起主线程 render 实例；原生上 main 在 `MainLoop::spawn` 起的后台线程。main 在第一次 `step` 发 `Welcome`；渲染第一帧发 `Ready`。
- 版本不符：main 回 `Fatal { code }`，渲染显示错误页并停止发命令。
- 主菜单没有世界：`Menu` 下不发 `WorldFull/Table/Snapshot`，渲染收到 `SessionState::Menu` 时清空世界镜像。进入游戏（`NewWorld` 或 `Load` 成功）才新建 `GameSession` 并发世界数据。
- `Running → Menu` 只由 `BackToMenu` 触发，且先保存再销毁会话；`Menu → Paused/Failed/CoreInvalid` 与 `Running → Menu` 之外的非法迁移全部拒绝，状态不变。

### main → render

| 消息 | 时机 | 内容 |
|:--|:--|:--|
| `Welcome` | 首次 tick | 协议版本、会话号、构建号 |
| `RegistryMeta` | 启动一次；`Menu` 中内容刷新时重发；`Playing` 中不发 | `schema`/`content` 与注册表的**表现子集**：原型（键、角色、标签、预设、参数 schema、状态槽、端口与单线图端口布局、挂点的键/文本键/回路相号、地图模型、度量、符号、放置规则与站内布置提示）、材质、**地图预设（图层、材质规则、装饰规则）**、单位、标签、数据表、渲染需要的规则与文本键 |
| `SessionState` | 状态变化 | `Boot/Menu/Running/Paused/Failed/CoreInvalid/Fatal` + 原因 |
| `WorldFull` | 新建/读档/重同步 | 世界全量（线格式对象、引用为 `ObjId`，含地形种子与预设）+ `world_version` |
| `WorldDelta` | 模型有改动时（含 `finish_edits` 失败的批） | `Vec<ModelOp>`（Add/Remove/Update，Update 带完整对象）+ `world_version` |
| `Table` | 结构变化且 `finish_edits` 成功后 | `SceneTable`（`table_version`、`world_version`、行集合） |
| `Snapshot` | ≥ 100 ms 墙钟 | `table_version`、`sim_time`、`Vec<f32>` 值 |
| `SimStatus` | 有变化时 | 流速、暂停、实际流速、游戏时间、求解状态（含 `CoreInvalid`）、延迟统计 |
| `Terrain` | 响应请求 | 请求号、`ChunkKey`、LOD0 地块数组（材质/高程/变体）+ 该块的生成装饰数组（`ProtoId`/地块/变体） |
| `Diag` | 装配/求解后 | 诊断列表（映射后的游戏对象 + code） |
| `Alarms` | 变化时 | 增量：新增/更新/删除的告警 |
| `Stats` | 每秒 | 汇总、站址摘要、沙盒计数 |
| `History` | 响应请求 | 环形缓冲的曲线数据 |
| `Log` | 有事件时 | 事件日志条目（操作、告警、编辑） |
| `Objectives` | 变化时 | 目标清单状态 |
| `Storage` | 响应请求 | `SaveList` / `SaveResult` / `LoadResult` / `SettingsResult` |
| `RestoreUi` | 读档后 | 渲染的 UI blob 原样返回 |
| `Busy` | 长操作 | 阶段（生成世界、装配、读档）+ 进度 |
| `Ack` | 每批命令与运行操作 | 请求号、成功/失败（失败带 `cmd_index` 与错误码）、新建对象（`Vec<ObjRef>`） |

```rust
struct ModelOp { kind: ObjKind, obj: ObjId, op: Op }
enum Op { Add, Remove, Update }                          // Add/Update 带完整对象；Remove 只带 obj
```

- 模型增量用完整对象而非字段补丁：对象小、增量少、应用简单，出错时整对象替换，不会出现「半更新」状态。
- `Welcome` 不携带注册表标识：`RegistryMeta` 可能在主菜单内容刷新时重发，schema/content 以最近一次 `RegistryMeta` 为准；`WorldFull/Table/Snapshot` 必须与它配对。
- `RegistryMeta` 只带表现子集：电气构建计划、表达式程序（含挂点位置与地图端口锚点表达式）、矩阵规格、媒体数据不进入消息；原型的线格式 `Visuals` 不带 `map_ports`（它是表达式，按引脚解析后随对象下发），只带单线图端口布局与地图模型。元件的线格式载荷带解析好的挂点几何（`RoutePort.pos`/`height`，顺序即 `route_port` 下标）与引脚地图锚点（`Pin.map`），挂点的键、文本键与回路/相号随原型的静态描述下发，render 不必求值内容表达式。地图预设与图层必须下发，render 的本地放置预览要用同一份 `mapgen`。
- 渲染收到新的 `RegistryMeta` 时整体替换注册表并清空所有注册表派生缓存；`Playing` 中收到 `RegistryMeta` 视为协议错误（main 不得发送）。
- `WorldFull` 与 `WorldDelta` 都带 `world_version`，渲染据此拒绝过期增量。模型增量可以先于新表到达（见「提交与重建」的失败语义）：渲染继续使用旧表，新增对象在表里没有行时取不到值、旧表中已删对象的行忽略，`Table` 迟到不触发重同步。
- 两侧用 `schema/content` 校验一致性；render 只校验 `schema` 与它的解码实现，`content` 由 main 在会话与读档时校验。

### render → main

| 消息 | 时机 | 内容 |
|:--|:--|:--|
| `Ready` | 首帧 | 协议版本 |
| `SessionCmd` | `Menu` 或 `Playing` | `NewWorld { map, start, load_level, start_of_day }`（仅 `Menu`）/ `BackToMenu`（仅 `Playing`）/ `Quit`（仅 `Menu`） |
| `Cmd` | 用户编辑 | `Vec<EditCmd>`（见「编辑」）；仅 `Playing` |
| `Ops` | 用户操作/时间控制 | `Vec<RuntimeOp>`；仅 `Playing` |
| `TerrainRequest` | 视口变化 | 可见块列表（带请求号）；main 固定返回 LOD0，抽稀由 render 做 |
| `RequestHistory` | 打开统计面板 | 曲线范围 |
| `StorageCmd` | 主菜单或游戏内菜单 | `Save { slot, ui_blob }`（仅 `Playing`）/ `Load`（仅 `Menu`）/ `ListSaves` / `DeleteSave` / `LoadSettings` |
| `SaveUi` | 设置变化/定时 | UI blob（相机、面板、音量、键位）；main 存进 `settings` 键 |
| `RequestResync` | 序号跳变/版本不符 | 期望的 `world_version`；仅 `Playing` |
| `Exit` | 用户退出 | 无；仅 `Menu` |

### 渲染侧的重同步

- 重同步只在 `Playing` 有意义；`Menu` 中没有世界，收到 `WorldDelta/Table/Snapshot` 或发出 `RequestResync` 都按协议错误或忽略处理。
- 渲染维护 `world_version` 与 `table_version`。`WorldDelta` 的版本必须是当前 +1；否则丢弃全部增量并 `RequestResync`。
- `Table` 与 `Snapshot` 按版本配对：`Snapshot.table_version` 小于渲染手里的表版本就丢弃这一帧；大于说明表丢失，请求重同步；`Table` 的版本比手里的新就整体替换并重建索引（模型增量可以先于新表到达，此时旧表继续服务）。
- `Snapshot` 的行数必须等于表行数；否则按「表-快照不匹配」处理。
- 重同步 = `WorldFull` + `Table` + 立即一发 `Snapshot`，随后照常。

### 消息量预算

| 消息 | 典型大小 | 频率 |
|:--|:--|:--|
| `RegistryMeta` | 数十 KB–数百 KB（含符号与材质） | 启动一次；主菜单内容刷新时重发 |
| `WorldFull` | 数百 KB–数十 MB（随世界规模线性增长） | 新建/读档/重同步 |
| `WorldDelta` | 数百 B–数 KB | 每次提交 |
| `Table` | 数十–数百 KB | 结构变化且成功提交 |
| `Snapshot` | 行数 × 4 B（5 万行 ≈ 200 KB） | 10 Hz |
| `Terrain` | 4 KB（32×32，LOD0）+ 装饰 | 视口移动 |

快照是主要带宽；若将来需要压缩，可在 `Snapshot` 上加「只发变化行」的增量变体（首版不做）。

## 游戏规则与模式

首版只实现沙盒（与 `features.md` 一致），但世界、元件与界面从第一天起按三种模式共用：

- **开局**：`NewWorld { map, start, load_level, start_of_day }`。`start` 为空地起家、种子电网、示例电网三种；`start_of_day` 是秒（0..86400），渲染把对话框里的起始时刻换算成它。种子与示例世界由内容包里的场景构造器搭出来（同一套原型与命令，不走特殊路径），所以它们也能被玩家拆改。
- **目标清单**：注册表里一组声明式规则（如「给 1000 户居民供电」「建成一条 500 kV 线路」「连续 1 小时电压合格」），由统计值与模型事件求值，随 `Objectives` 下发；完成只记录，不强制。
- **教学**：教学脚本是渲染侧的一串卡片与高亮，判断条件用目标清单的同一套条件；main 不做教学状态机。
- **任务/生涯**（后续）：在 `GameWorld` 外增加预算、合同、工期等层，不改变世界与仿真；预留 `RunState.mode` 与 `GameSession` 的扩展段。

## 首版范围

与 `features.md` 的「首版包含」对齐，main 首版交付：

- 注册表与内容包：原型、材质、符号、度量、规则、数据表、预设；启动校验与内容哈希；内容形态待定（首版用 `ccineud-common` 的 `content` 模块构造器）。
- 沙盒模式：两张起始地图的确定性生成、地面覆盖编辑（拆房/铺地）、生成装饰物、三种开局（空地/种子电网/示例电网）。
- 站址与负荷区、元件库（母线、开关、变压器、发电机、无功设备、线路、负荷、接地网）、杆塔这类站外结构及其架空线挂点、端口与导线、显示分组、台区子框、地图物；居民楼合并为元件。
- 元件的地图三维模型与地图端子锚点（注册表数据）、站内元件的自动打包与显式地图放置、地图上的端子显示与接线；抽头仍只在单线图创建与接线。
- 装配与仿真：原型计划编译、线路组的多相 π 型装配、站址级与线路组级增量装配、10 Hz 推进、流速与暂停、负荷注入、显示表与快照、告警规则、统计与历史。
- 编辑：通用命令批、注册表驱动的校验、撤销/重做、状态槽运行操作。
- 组合根与会话：启动进入主菜单（无世界）；主菜单新建/读档建立 `GameSession`；退出到主菜单先保存再销毁会话；注册表可在主菜单按内容 stamp 刷新，`Playing` 中不换。
- 存档：8 个手动槽 + 自动存档 + 退出存档；`GameSession::to_bytes` / 读档解码直接往返，core 世界用 `export_state` 整份保存（配置在 blob 内）、`World::restore` 整份还原，模型、运行状态、绑定表与 UI blob 一起编码。
- 消息协议：本文定义的全部消息、增量与重同步、地形块按需生成、注册表表现子集下发。

不做（与 `features.md` 的首版排除项一致）：任务与生涯、经济与合同、保护与故障、AVR/AGC、HVDC/FACTS、新能源与储能、商业/工业负荷、T 接与跨回路互感（同塔两回之间的耦合）、多人。

## 模块划分

```
ccineud-main/
  src/
    lib.rs
    id.rs            句柄、竞技场（`Slab<Slot<T>>`）、`ObjId` 分配与反查、墓碑
    registry/
      mod.rs         注册表、原型索引、内容哈希、查询
      proto.rs       原型、参数/状态/维度 schema、预设
      material.rs    材质、图层、放置谓词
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
      map.rs         地块块、图层求值、材质查询、覆盖编辑
      site.rs        站址、地块、设备块/外观块与打包
      element.rs     元件实例（含居民楼与站外结构）、端口、抽头、架空线挂点、地图端口锚点、放置
      line.rs        线路、路由节点（含挂点引用）、导线型号、架设点、线路组识别
      prop.rs        地图物
      connect.rs     引脚（含地图锚点）、导线、网络推导
      bundle.rs      显示分组、子框
      params.rs      参数值、状态值
    assemble/
      mod.rs         装配入口、增量维护
      line.rs        线路组的多相 π 型装配与矩阵重算
      net.rs         引脚并查集与节点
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
      codec.rs       GameSession / WorldModel / Binding 的二进制编解码
      load.rs        读档：GameSession 解码、core 世界还原、注册表/绑定校验
    game/
      mod.rs         GameWorld 状态根
      view.rs        GameWorld 只读 getter 与 ObjId 反查（mod API 面）
    session.rs       GameSession、GameMode、GameConfig、ContentSource
    runtime.rs       Game（MainHandler）、模式状态机、消息分发
    common.rs        `ccineud-common` 的再导出、注册表适配、`ObjId` ↔ 句柄转换
```

依赖方向：`id`、`registry`、`prim` 是底座；`plan` 依赖前两者；`model` 里的 `WorldModel` 依赖 `registry`；`assemble` 依赖 `model`/`plan`/`core`（并产出绑定表）；`sim` 依赖 `assemble`/`registry`/`core`；`game` 组合 `model`/`assemble`/`sim` 并定义 `GameWorld`，其 `view` 子模块只读借用这些字段（不提供可变入口）；`session` 在 `game` 之上加 `Registry`、`GameConfig`、`GameMode` 与 `ContentSource`；`edit` 依赖 `game`/`model`/`assemble`/`registry`；`store` 依赖 `game`/`session`、`model`/`assemble`/`sim`（codec）、`core`、`common`、`lib`；`runtime` 依赖全部并实现 `MainHandler`。`main` 不依赖 `ccineud-render`，通过 `ccineud-common` 的线格式解耦；`ccineud-common` 的 `content` 模块只依赖同 crate 的 `proto`/`registry`，由产品侧的 `ContentSource` 在启动时调用 `content::build()` 取得注册表，`Game` 负责加载、校验与刷新；render 只用 `proto`/`registry`。

## 不变量与测试

架构层面必须守住的不变量（都可测试）：

- **领域边界**：main 不引用任何渲染/平台类型；不读写文件、线程、系统时钟；只经 `MainHandler::step` 被调用；所有出站数据经 `ccineud-common` 的 `proto` 类型。
- **组合根与会话**：`Game` 是唯一 `MainHandler`，构造不接收现成的 registry/config；`Menu` 没有 `GameSession`/世界，`Playing` 恰有一个会话；`NewWorld`/`Load` 只在 `Menu` 接受，`BackToMenu` 先保存再销毁会话；`ObjId` 高水位跨会话单调。
- **只读视图**：`GameWorld` 的 getter 全部 `&self`、无分配、不排序、不 panic，失效句柄返回 `None`；不对外提供 `&mut GameWorld`；`line_groups()` 与装配、绑定校验是同一份识别结果；`obj(ObjId)` 与 `objects()` 互相一致；测试与 mod 只经这套 getter 读模型，`testkit` 的 `model()`/`core()` 只用于等价检查与 core 断言。公开的读 API 与公开的构造 API 一样受 `IT-BND-007` 静态门禁约束。
- **注册表-会话绑定**：一个 `GameSession` 内 `registry` 不变；`RegistryMeta` 只在 `Boot`/`Menu` 内容刷新时发，`Playing` 中不发；`WorldFull/Table/Snapshot` 的 schema/content 与最近一次 `RegistryMeta` 一致。
- **配置分层**：`GameConfig` 不进存档、只影响下一次 `NewWorld`；会话的 `core::Config` 在 `GameWorld.sim.core` 内随 `StateBlob` 存档，产品路径不改，只有 testkit 的显式注入会改运行时可调项。
- **内容刷新**：`Menu` 中 `ContentSource` stamp 变化时重载并重发 `RegistryMeta`；`Playing` 中不换，退出到主菜单后生效；刷新失败进入 `Fatal`。
- **内容边界**：引擎代码里没有元件/地块/建筑/符号的具体种类分支；元件的地图模型、单线图符号与两个视图的端子位置都由注册表数据给出。新增一种元件、站外结构、建筑、装饰、材质、符号或地图模型/端子锚点只改 `ccineud-common` 的 `content` 模块。验收测试：给内容包加一个「避雷器」原型、一个「杆塔」原型（含多个挂点）、一个新装饰、一个新材质，放置、接线、架线、仿真、告警、存档、渲染全部可用，main 与 render 的代码零改动。
- **注册表确定性**：同一份内容两次构造得到同一 `content` 哈希；原型按稳定键排序，`ProtoId` 分配可复现；`schema`/`content` 不符的存档与注册表被拒绝。
- **原语边界**：装配只生成 core 内置变体；不生成 `Dynamic`；不生成 `R = 0`；任何内容都无法绕过注册表校验把任意表达式送进 core。
- **确定性**：同一存档 + 同一命令/操作序列 → 逐位相同的模型、网表、快照序列；装配顺序、计划展开顺序、槽位与 `ObjId` 分配、遍历顺序与刷新轮转全部可复现；哈希表不参与顺序决定。
- **句柄**：main 内部句柄不带代数、与 core 同形；删除后立即从模型里摘除，越界与空槽被拒绝。跨 crate 一律用 `ObjId`：一个编号只属于一个逻辑对象；撤销恢复同一对象时编号重现，删除后到恢复前解析失败，恢复后仍是同一对象而不会命中新对象；读档后按固定顺序重新发号。
- **端口与网络**：固定端口顺序与原型的声明一致；每个固定端口恰好一条 `PortBind`，抽头只挂在 `Proto.taps` 声明的内部网络上；端口引脚与其绑定的内部网络同类，所以母线端口与同一导体的抽头必然合并；每个 `NetDef` 都入并查集并得到一个节点（无引脚的网络取 `ProtoNet`，多个网络合并时取 `Net`），含内部网络或站接地网的等价类总建节点，只有「单引脚且无内部网络、也不含站接地网」的类不建；每站一个合成的站接地网节点，与 grounding 元件无关；地节点唯一且是偏好参考点。
- **线路几何**：`line_geometry` 是 main 与 render 共用的纯函数；`length_km` 等于两端点折线长度、非负；端点、退化情形与 `from == to` 的拒绝规则可测试。`route_port` 解析出的挂点位置随放置旋转变化（`route_point` 是同一份实现），`Waypoint` 与挂点混排时折线顺序不变。路由骨架与组骨架长度用同一套端点规则，骨架里不含挂点下标，同一条线路换挂点（`route_port`）不改变骨架。
- **地图生成**：`mapgen` 是 main 与 render 共用的纯函数；同一 `(preset, seed, chunk)` 得到同一地块与装饰数组；`ChunkEdit` 只含材质覆盖与装饰下标，不含世界对象。
- **地图模型与端子**：每个元件有地图模型（`Visuals.map`），固定端口的地图锚点由注册表锚点与元件放置解析，随 `MoveMap`/旋转/`SetParams`/站址移动/`plan` 重建更新；线路端锚点来自 `line_geometry` 的落点；抽头没有地图锚点。地图接线与单线图接线是同一条 `AddWire`，main 的校验只看站址归属，不看视图。
- **站内布置**：每个站内元件恰有一个地图位置（显式 `Placement.map` 或 `Site.plan` 的设备块）；显式放置优先且是打包的固定障碍，自动块按 `(priority, 原型键, ElementId)` 的确定顺序打包，设备块之间不重叠；外观块不参与设备避让（分区底色可覆盖设备块，实体外观由内容保证不压住设备）；`plan` 重建不改变显式放置。
- **装配**：同一模型整体装配与增量维护结果逐项一致；计划编译与手写「黄金网表」逐项一致；变压器按满秩装配；站外元件（杆塔）不产生 core 节点或元件，挂点也不产生引脚或节点，移动/旋转/改参数/删除杆塔不改变拓扑（只重算线路组的 $\ell$ 与矩阵）；带额外未知量的原型（若将来引入）随 core 状态一起存档、不破坏绑定。
- **多相线路组**：识别是模型上的纯函数，方向规范化、相序（按 `LineId` 升序）、组键都只由模型决定；两端锚点任一不同、路由骨架不同或端锚点为空时必定拆开，全部相同时必定并组；$n=1$ 的组与旧的单导线 π 型等值（每端是 1 输入的电容网络）；同一组只生成 3 只 core 元件（串联互感网络 + 两只电容网络），端口 $2n$、电容网络各 $n+1$ 端子且参考端都接同一个地节点；组的 $\mathbf L$、$\mathbf C$ 在 $k_x,k_c\in[0,1)$ 下对称正定；改一条成员的 route 使骨架不同会拆组、撤销后重新并组，两条路径的网表都与「从模型整体重装」一致。
- **杆塔与多相**：杆塔是独立 `Element`（`site = None`），`Line` 只通过 `route` 的 `Tower` 节点引用它，并带挂点下标；同一杆塔可被多条线路引用，各条线路挂在不同的挂点上，挂点本身不产生引脚、节点或电气对象；三相线路是三条单导线的 `Line`，同塔同端时装配成一只 3 端口 π 型网络，不同塔或不同端元件时各自成组；两组三相挂在同一座塔上（六相）时按两组的端元件分别成组，组间互感不建模；越界或不存在的 `route_port` 被拒绝（`BadRoutePort`），一条线路里同一座塔至多出现一次；删除塔会从所有引用它的 `route` 里摘除，删除线路不删除共享塔。
- **开关**：状态变化只产生数值级失效（core 的 `EditReport.level == Numeric`），不推进 `topoEpoch`；任意分合组合都不触发结构检查错误；分合后请求隐式欧拉窗口。
- **时间**：仿真刻恒 0.1 s；`achieved_speed` 与实际一致；暂停不推进但编辑生效；高流速下快照仍 10 Hz；求解失败时时间停住、状态不被静默推进。
- **负荷注入**：刷新在预算内、轮转覆盖所有脏负荷；注入电流以 `Complex(Const(re), Const(im))` 写入，实部/虚部都与给定 S 一致（不是实值 `Const`）；注入功率符号正确（负荷取负）；低电压保护生效；`modify_element` 的失效等级恒为右端级。
- **显示表**：行与快照一一对齐；行数、单位、度量编号稳定；结构变化且 `finish_edits` 成功后 `table_version` 前进；`finish_edits` 失败时保留旧表、模型增量照发、表中失效行取 0；`Snapshot` 不出现 NaN/Inf。
- **告警**：规则求值不按类型分支；id 由 `(code, 主体集合)` 决定、条件持续时不抖动；聚合规则生效（不逐栋发未取电告警）；阈值与 `features.md` 一致。
- **编辑**：命令短路时已应用部分不回滚且模型增量如实反映；撤销/重做只覆盖建造类命令；状态操作不产生撤销项；跨站导线、跨站抽头与第二个 grounding 元件被拒绝。线路路由按 `RouteNode` 顺序应用，挂点下标越界即拒绝；移动、旋转、改参数或删除杆塔后引用它的线路长度与数值同步更新，组的成员不变；改一条成员的 route 让骨架或端锚点变化时，批末重识别会拆组/并组，旧的 `UnitBinding` 按键删除、新的按键写入，撤销后恢复原分组。
- **存档**：`GameSession::to_bytes` → 读档解码往返后模型、core 世界（含配置）、绑定表、运行状态与 UI blob 逐位一致；`ObjId` 不参与比较，读档后按固定顺序重新发号且撤销栈清空；两次「无编辑、无推进」的保存得到相同字节；损坏的 digest/版本/内容哈希被拒；`core 处编辑中` 时 `to_bytes` 以 `EditsPending` 失败；`World::restore` 失败或绑定表任一句柄不合法时读档整体失败、主菜单不动。线路组不进存档：读档后按模型重新识别，必须与 `Binding` 里的组键、成员数与 3 个 `PartKey` 逐项一致，不一致即整档失败。
- **绑定表**：每个节点的归属唯一；每个单位只列自己拥有的节点与元件（允许空单位）；站址拥有本站全部 `StationGround`/`ProtoNet`/`Net` 节点，线路组不拥有节点；每个 `NetDef` 对应的节点都在其所属站址的 `UnitBinding` 里；每个部件的端子都指向存在的节点或 `None`；线路组单位恰有 3 个部件，键等于组内最小 `LineId`；`compact`、站址/线路组增量重建与站重建时的线路组端子重连之后句柄全部有效；绑定表与内存里的 `Assembly` 逐项相同。
- **消息**：编解码往返逐字节一致；非法帧不 panic；序号跳变触发重同步；增量版本不连续被拒绝；模型增量先于 `Table` 到达时旧表继续可用；重同步后状态一致；对象里的 `ProtoId`、表中的 `MetricId` 必须在注册表里解析得到，失败时整条对象/消息被拒绝而不是猜测。
- **资源**：单 tick 消息处理与仿真在预算内（仿真刻子预算 6 ms）；竞技场无泄漏；`ObjId` 单调递增且一个编号只对应一个逻辑对象；撤销栈有上限。引擎不设容量常量，但计划编译、符号三角化、图层求值都必须是线性或近线性的，不能因为一个巨大维度预分配定长表。

测试手段：注册表用「构造 → 校验 → 哈希稳定」的纯单测；装配用「原型 + 手写黄金网表」对照与「整体 vs 增量」对照；内容边界用一条端到端用例（只改内容包加原型/材质/符号）；仿真语义用「固定小世界 + 固定操作序列」的逐位重放；存档用往返与损坏注入；消息用编解码 fuzz 与「两端对接」的空实现；与 `features.md` 的验收场景对照做一条端到端脚本（建站 → 架线 → 送电 → 存档 → 读档）。

上述手段的 test harness 架构、测试夹具、不变量 oracle、全部游戏操作对应的用例编号与执行策略见 [integration-test.md](integration-test.md)；本文只规定必须守住的不变量，不重复展开用例。

## 与其它 crate 的接口要求

| 对象 | 要求 | 现状 |
|:--|:--|:--|
| `ccineud-core` | 提供内置电气原语与自动失效分级；显式请求「隐式欧拉窗口」（`set_scheme_window`） | 原语 ✅；窗口 ✅ |
| `ccineud-core` | `export_state` 已能整份导出配置、网表、事件与状态；需要 `World::restore(blob)` 在空 World 上整体还原（配置与网表都在 blob 内）与 `World::set_config` 受控改写运行时可调项 | `export_state` ✅；`restore(blob)` ✅；`set_config` ✅ |
| `ccineud-core` | 读显示值只用 `Snapshot` / `Layout` / `StateInfo`；不需要知道游戏对象、原型与状态；`Dynamic` 不可存档，main 不使用 | ✅ |
| `ccineud-core` | 不设容量上限；规模由上层内容与参数决定，非法声明以诊断返回 | ✅ |
| `ccineud-util` | `Id<T>` 槽位句柄与带空闲链的 `Slab<T>`（含 `Entry` 与按指定空闲槽位写回的 `insert_at`）；只依赖 `std`，平台无关；句柄不带代数，生命周期由持有者维护 | ✅ 已有 |
| `ccineud-common` | 消息类型、编解码与线格式对象；注册表数据结构（原型、材质、度量、单线图符号、地图模型与地图端口锚点、规则与规则程序、表达式与 `Instr` 指令集、原语、地图预设与图层、站外结构的挂点定义）；纯函数 `mapgen`（图层/材质/装饰生成与放置谓词求值）与 `line_geometry`（挂点解析、路由骨架、线路端点与长度）；`content` 模块的 `build() -> Registry`：首版内容包（原型、材质、符号、度量、规则、预设、场景构造器）。只依赖 `std`，编解码确定性与可 fuzz；`content` 由 Cargo feature 门控、只由 main 启用 | 新建 |
| `ccineud-lib` | 只使用 main 部分：`MainLoop` / `MainConfig` / `MainCtx` / `Storage` / `Outbox`；不碰 window/gfx/text/audio | ✅ 已有 |
| `ccineud-render` | 只经 `ccineud-common` 的 `proto`/`registry` 类型；消费 `RegistryMeta` 的符号、地图模型、材质、度量、地图预设与挂点描述，以及对象载荷里的引脚地图锚点；把 `RegistryMeta` 当作可整体替换的注册表（启动一次，主菜单内容刷新时重发），在 `Menu` 中清空世界镜像；用同一份 `mapgen`/`line_geometry`（含 `route_point`）做预览；不假设 main 的 tick 与帧对齐 | — |

## 扩展点

- **内容扩展（无需改引擎）**：加元件/线路/站址样式/地图物/材质/装饰/符号/地图模型/地图端子锚点/度量/告警规则/统计/地图预设/开局。验收标准见「不变量与测试」。
- **新原语或新行为**：需要新的电气变体时改 `ccineud-core`（并升存档版本）；需要新的状态驱动器时改 main 的闭集 `Behavior`（首版只有注入）。这是有意的边界，不做脚本化。
- **抽头的地图锚点**：抽头目前只在单线图上创建与接线；要让它在地图上也有位置，需要给内部网络声明一组可放置的锚点（内容结构）并扩展 `AddTap`，首版不做。
- **图元集合扩展**：渐变、贴图、3D 网格、粒子属于 render 扩展；内容只能用封闭的矢量与挤出图元组合。
- **内容形态**：首版是 Rust 构造器；将来可以换成内嵌数据文件或外部内容包（仍走同一份 schema 与哈希），该决定待定。
- **mod API**：首版先落地只读世界视图（`GameWorld` 的 getter 族）与命令流，二者合起来就是完整的 mod 接口：读走 getter，写走 `EditCmd`/`RuntimeOp`，不开放可变借用；动态库或 wasm 插件那类外部打包方式在这层之上再加序列化边界，不改 getter 的语义。
- **更多元件**：新元件 = 新原型的原语组合；只有无法用内置原语表达时（真非线性、新界面元件）才需要 core 变体。
- **保护与故障**：在内容层加继电器原型与规则；故障用 `Source`/`Resistor` 的切换实现，事件表可用于定时投切。
- **同塔双回、T 接**：杆塔已是可共享元件且每座塔可声明多个挂点，多回共塔只需内容提供多回塔型（挂点按 `circuit` 分组），把各回线路的 `route` 指向同一批塔的不同挂点并加显示分组；两回两端接在同一对元件上时按「多相线路组」整体成组（双回塔上的六相），接在不同元件上时各自成组、组间互感不建模。T 接需要在线路上增加分支点（线路仍是两端元件），每组自己仍是两端 π 型。
- **存档压缩与分片**：`GameSession::to_bytes` 的输出里 `core_state` 是体积主体，可在不改变语义的前提下压缩或分片。
- **回放与录像**：命令与操作流本身就是确定性输入；`schema`/`content` 哈希保证重放时原型解析一致。
- **多人/云端**：main 是唯一权威，命令流是天然的同步单位。
