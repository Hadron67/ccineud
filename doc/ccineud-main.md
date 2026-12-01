# ccineud-main 架构文档

本文是游戏逻辑 crate `ccineud-main` 的架构文档，同时也包含 `ccineud-proto` 需要定义的结构。渲染与交互见 `doc/ccineud-render.md`；计算核心见 `doc/ccineud-core.md`；底层库（主循环、消息、存档）见 `doc/ccineud-lib.md`；crate 级分工与依赖方向见 `doc/implementations.md`，冲突时以后者为准。

本文是初稿：接口形状、职责边界与消息结构按此确定，实现时补出的细节记到进度文档。目录里的具体数值（杆塔档距、布置风格参数、限额的细分）是首版标定值，调整它们不改变本文的结构。

类型与接口声明用 Rust 式语法书写：代码块里的 `struct` / `enum` / `trait` 只示意字段、变体与方法，可见性修饰一律省略，`&mut self` 就是接收者。`u32`、`f64`、`String`、`Vec`、`Option<T>`、`u64` 只是占位：整数、浮点、字符串、动态列表、可空值与 64 位标识，实现按自己的类型替换。`Id<T>` 是 main 内部的槽位句柄（`u32` 下标），`ObjId` 是跨 crate 的对象编号（`u64` 自增，只在运行时有效、不进存档），两者都不是泛型容器，`T` 只是类型标记；分工见「句柄与竞技场」与「对象编号（ObjId）」。本文里 core 的 `World` 一律写 `core::World`，游戏世界写 `GameWorld`。按仓库约定，本文的实现不使用 `Rc`、`Arc`、`Cell`、`RefCell` 与 `unsafe`；共享只经消息，所有权单向。

## 定位与约束

`ccineud-main` 是游戏规则的唯一权威：它持有世界（地图、站址、线路、元件、居民楼）、时钟、开关与分接头状态、统计、告警、撤销栈与存档内容，把玩家的编辑翻译成 `ccineud-core` 的网表编辑与推进，把结果整理成给渲染的显示数据。

- **平台无关。** 不引用窗口、绘制、输入、音频与 DOM，也不直接读写文件、线程与系统时钟；web 上整棵 Rust 依赖编译进 Worker 的 wasm 实例（`ccineud-lib` 的 main 部分 + `ccineud-core` + `ccineud-main`）。所有平台能力经 `ccineud-lib` 的 `MainLoop` / `MainCtx` / `Storage` 与 `ccineud-proto` 的消息取得。
- **只实现 `MainHandler::step`。** 没有其它生命周期回调；`step` 在 Worker 线程上被 `MainLoop` 调用（原生是 main 线程），一 tick 处理一批消息、若干仿真刻与一批出站消息。
- **不吃电气规则。** 电压、潮流、连通性、参考点、孤岛、求解与诊断全部由 `ccineud-core` 给出；main 不判断「这样接行不行」，也不在操作前做电气检查。main 只做「装配」：把游戏对象翻译成 core 的节点、元件与端子，并在编辑时维护这层映射。
- **确定性。** 同一份存档 + 同一串输入（命令、运行操作、流速）给出逐位相同的轨迹。为此装配顺序、槽位与 `ObjId` 的分配、遍历顺序与刷新顺序都只由模型决定，不依赖哈希表遍历、地址、墙钟或随机数；地图生成用种子上的纯哈希函数，不用系统随机。
- **暂停不冻结编辑。** 暂停只停止推进仿真，编辑、开关操作、参数查看照常生效；恢复后从当前状态继续。
- **不 panic。** 非法输入、失效的对象编号、无法求解的网表都以诊断或错误消息返回；OOM 与 lib 的致命错误除外。

### 规模与预算

| 指标 | 目标 | 说明 |
|:--|:--|:--|
| 仿真刻 | 10 Hz（0.1 s） | 与 `features.md` 的 tps 一致；core 内部可退到更小步长 |
| 主循环 tick | 60 Hz（`MainConfig.tick_hz`） | 回调节奏，不等于仿真步长 |
| 单 tick 预算 | ≤ 8 ms | 用户操作到可见反馈的延迟上限（含消息编解码） |
| 世界规模 | 数百站址、数千元件、数千居民楼 | 与首版验收场景一致 |
| 快照尺寸 | 数万–数十万行 × 4 B | 显示表行数 = 显示对象 × 量；10 Hz 出帧 |
| 存档 | 单文件数 MB 量级 | core 世界 + 模型 + 绑定表 + 渲染 UI blob |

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

## 分层

```mermaid
flowchart TB
    runtime["runtime<br/>MainHandler、会话状态机、消息分发"] --> edit["edit<br/>命令批、校验、撤销"]
    runtime --> sim["sim<br/>时钟、推进、负荷刷新、显示表、统计"]
    runtime --> store["store<br/>存档、设置、core 世界"]
    edit --> model["model<br/>世界模型：地图、站址、线路、元件、引脚"]
    sim --> assemble["assemble<br/>网表装配与映射"]
    edit --> assemble
    model --> catalog["catalog<br/>元件目录、预设、导线型号、限额"]
    assemble --> core["ccineud-core::World"]
    runtime --> proto["ccineud-proto<br/>消息类型与编解码"]
    store --> lib["ccineud-lib<br/>MainLoop / MainCtx / Storage"]
    proto --> lib
```

依赖单向向下：`model` 与 `catalog` 是纯数据；`assemble` 依赖 `model` 与 `core`；`sim` 依赖 `assemble`、`core` 与 `catalog`；`edit` 依赖 `model`、`assemble` 与 `core`；`store` 依赖 `model`、`assemble`（绑定表）、`sim`（导出 core 状态）、`core`（`export_state` / `restore`）、`proto` 与 `lib` 的 `Storage`；`runtime` 组装全部并实现 `MainHandler`。`proto` 不依赖 `model`（消息是扁平数据），由 `runtime` 做双向转换。

### 模块清单

| 模块 | 内容 |
|:--|:--|
| `id` | 句柄、竞技场（arena）、`ObjId` 分配与反查、墓碑 |
| `model/map` | 地块块、地形生成、可建设性、覆盖编辑 |
| `model/site` | 站址、负荷区、平面布置派生、站框 |
| `model/element` | 元件实例、母线抽头、接地网 |
| `model/line` | 线路、导体、路径、杆塔、架设点 |
| `model/building` | 居民楼 |
| `model/connect` | 引脚、导线、电气网络推导 |
| `model/params` | 参数表与参数值 |
| `model/state` | 开关、分接头、机组等运行状态 |
| `catalog` | 元件目录、预设、导线/电缆型号、负荷曲线、限额表 |
| `assemble` | 网表装配、站址级增量维护、绑定表 |
| `sim` | 时钟与流速、推进、负荷刷新、显示表、告警、统计、历史 |
| `edit` | 命令批、校验、提交、撤销栈 |
| `store` | 存档编码、槽位、设置、读档 |
| `runtime` | `MainHandler`、会话状态机、消息路由、出站队列 |
| `proto` | 消息语义（类型定义在 `ccineud-proto`） |

## 术语映射

| 概念 | 代码 |
|:--|:--|
| 游戏世界（内容） | `GameWorld`：地图、站址、线路、元件、引脚、导线、居民楼、显示分组 |
| 会话（时钟与运行状态） | `Session`：仿真时间、流速、暂停、统计、告警、撤销栈 |
| 仿真器 | `Simulator`：持有一份 `core::World`、装配映射与绑定表 |
| 装配 | `assemble(&GameWorld) -> Netlist` 与增量维护的 `Assembly` |
| 元件实例 | `Element`（目录类型 + 预设 + 参数 + 状态 + 引脚） |
| 引脚 | `Pin`：端子、母线抽头、线路端、楼栋端口的统一连接点 |
| 导线 | `Wire`：两根引脚之间的理想连接（无阻抗） |
| 电气网络（节点） | `Net`：引脚经导线与母线合并出的等价类；一个 `Net` 对应一个 core 节点 |
| 地 | 全局「地节点」（core 参考节点）与每站「站接地网」 |
| 站框 | `Frame`：站址在单线图里的矩形 |
| 台区子框 | `SubBox`：单线图里的布局分组框 |
| 显示分组 | `Bundle`：三相回路、单线/展开、成组/拆组的显示单位 |
| 显示表 | `SceneTable`：给渲染的量表（行 = 对象 × 量） |
| 快照值 | `SceneValues`：与显示表逐行对齐的一组 `f32` |
| 绑定表 | `Binding`：网络/部件 ↔ core 句柄的读数索引与所有权表，随存档保存 |
| 对象编号 | `ObjId`：跨 crate 的对象身份，运行时自增、永不复用、不进存档；main 内部仍用槽位句柄 |
| 命令 | `EditCmd`：建造/接线/参数/改名等进入撤销栈的编辑 |
| 运行操作 | `RuntimeOp`：开关、分接头、机组、流速等不进撤销栈的操作 |
| 诊断 | `Diag`（core 的 `Diagnostic` 映射）与 `Alarm`（main 判定） |
| 会话状态 | `SessionState`：引导、菜单、运行、错误 |

## 世界模型

### 基础类型与常量

```rust
struct DiagramPos { x: i32, y: i32 }        // 单线图坐标，1/4 图面单位
struct GeoPos { x: f64, y: f64 }            // 地图连续坐标，米；地块边长 16 m
struct TileRect { x: i32, y: i32, w: i32, h: i32 }
enum End { From, To }
struct Attach { side: u8, offset: f32 }     // 站框边缘的架设点：边号 + 沿边偏移（0..1）
struct Tower { pos: GeoPos, kind: u8 }      // 杆塔；kind 只影响外观
struct ConductorType(u16)                   // 导线/电缆型号索引，参数在 catalog
```

地块边长 16 m 是首版常量，写在 `catalog` 里以便调整；地图与单线图的单位换算只发生在装配与视图边界，模型内部不混用两种坐标。

### 句柄与竞技场

main 的句柄与 `ccineud-core` 同形：一个 `u32` 槽位下标，不带代数（generation）。无代数的代价是槽位复用后旧句柄会静默指向新对象，所以句柄只在 main 内部短距离使用，生命周期由 main 自己维护；跨 crate 的对象身份另用 `ObjId`（见下节）。

```rust
struct Id<T>(u32)                            // 槽位下标；T 只是类型标记
struct Slot<T> { obj: ObjId, value: Option<T> }   // 空槽的 obj 无意义
struct Arena<T> { slots: Vec<Slot<T>>, free: Vec<u32> }
```

- 分配优先复用空闲槽位（空闲链，后进先出），新对象带着 `GameWorld` 分配的 `ObjId` 写进该槽；删除只清 `value`、把槽位推回空闲链。竞技场自己不发号。
- 句柄不带代数：槽位空时解引用被拒绝（越界或空槽都算「不存在」），槽位一旦被复用就无从分辨旧句柄。main 自己的规则是**删除对象时同步清掉模型里对它的全部句柄与引用**，撤销与异步存档各自持有完整快照，不靠句柄判活（见「撤销与重做」）。
- 各对象的句柄都是 `Id<T>` 的别名：`SiteId = Id<Site>`、`ElementId = Id<Element>`、`PinId`、`WireId`、`LineId`、`BuildingId`、`BundleId`、`SubBoxId` 同理。竞技场按类型分开（站址、元件、线路、居民楼、引脚、导线、显示分组、子框），句柄类型互不通用。
- 遍历一律按 `index` 升序；需要「按内容排序」时用显式排序键（如 `(site, element)`），不用哈希。
- 不提供跨竞技场的对象图；引用一律是句柄，解引用时只判越界/空槽并转成诊断或忽略。

### 对象编号（ObjId）

渲染不能持有 main 的槽位句柄：槽位会被复用，渲染发出的旧下标在 main 侧无法分辨。因此 main 给每个对象另发一个自增编号，作用与 Minecraft 实体的 networkId 相同；它只是两侧同步用的编号，不写进存档：

```rust
struct ObjId(u64)                            // main 实例内自增、永不复用；不进存档
enum ObjSlot { Site(SiteId), Line(LineId), Building(BuildingId), Element(ElementId),
               Pin(PinId), Wire(WireId), Bundle(BundleId), SubBox(SubBoxId) }
```

- **分配**：对象创建时从 `GameWorld.next_obj` 取号并 +1；计数器在 main 实例存续期间只增不减，新建世界与读档都不重置（进程刚起时从 0 开始）。删除不退号，撤销不换号；读档按固定顺序给读入的对象重新发号。这样实例存续期间用过的编号永远不会落到另一个对象上，跨过读档的旧命令也只会解析失败。分配顺序只由模型决定（新建按创建顺序、读档按竞技场类型顺序 + 槽位升序）。
- **存址**：每个槽位记住自己对象的 `ObjId`（`Slot.obj`），`GameWorld.objects` 是 `ObjId → ObjSlot` 的反查索引。两者都只服务消息边界、都是运行期状态：不存进存档，读档时随发号一起重建。
- **边界**：出站消息（`WorldFull` / `WorldDelta` / `Table` 的 `Subject` / `Ack` / `Diag` / `Alarms` / `Log`）与入站命令（`EditCmd` / `RuntimeOp`）一律用 `ObjId` 指代对象；`runtime` 做 `ObjId ↔ 句柄` 的翻译，其余模块只见句柄。渲染侧同理：对外只认 `ObjId`，内部用自己竞技场的普通句柄（见 `ccineud-render.md`）。
- **撤销保留编号**：撤销重建对象时沿用墓碑里的 `ObjId`，槽位空闲就写回原槽位、否则分配新槽位并重写模型内引用；渲染手里的编号与选择因此一直有效，不需要重同步。
- **解析失败即报错**：编号在本次运行内不复用（跨读档也不复用），所以渲染发来的已删除对象的 `ObjId` 一定查不到，返回 `UnknownObject` 而不会命中新对象。

骨架：

```rust
struct GameWorld {
    seed: u64,
    map: TileMap,
    sites: Arena<Site>,
    lines: Arena<Line>,
    buildings: Arena<Building>,
    elements: Arena<Element>,
    pins: Arena<Pin>,
    wires: Arena<Wire>,
    bundles: Arena<Bundle>,
    subboxes: Arena<SubBox>,
    next_obj: u64,                       // 下一个 `ObjId`；运行期状态，不进存档
    objects: BTreeMap<ObjId, ObjSlot>,   // 派生反查索引，读档时重建
    version: u64,                        // 内容版本：任何一次成功提交 +1
}
```

`version` 每提交一批改动递增；消息里带它用于重同步与「显示表是否过期」的判定（见「消息协议」）。

### 地块与地图

地图是无限的，按地块（tile）组织，渲染与生成都以「块」（chunk）为单位：

```rust
struct TileMap { preset: MapPreset, edits: BTreeMap<ChunkKey, ChunkEdit> }   // 种子在 GameWorld.seed
struct ChunkKey { cx: i32, cy: i32 }
const CHUNK: i32 = 32;                                  // 32 × 32 地块

struct Tile { kind: TileKind, height: u8, flags: TileFlags }   // 4 B
struct TileFlags { buildable_site: bool, buildable_building: bool, tower_ok: bool, road: bool, water: bool, ... }
```

- 地形、水系、道路、土地利用与既有建筑都由 `(seed, cx, cy)` 经确定性哈希与几层值噪声生成：没有系统随机、没有外部资源文件，同一份种子在任何平台生成同一块地。两张起始地图是两份 `MapPreset` 参数，不是手绘数据。
- 玩家对地图的改动（拆房、铺地、放置装饰物）记为 `ChunkEdit`：删除集 + 新增道具列表，覆盖在生成结果上。存档只需要种子与覆盖，不需要整张地图。
- 可建设性是纯函数：地形类别、坡度、水面/道路/保护区、既有物与玩家占地，结果写进 `TileFlags` 与站址占地图。main 在放置时校验；渲染侧不做重复判定，直接读 `TileFlags`（见「消息协议」的地形块消息）。
- 渲染按可见范围请求地形块（近景要完整地块，远景要抽稀版本），main 生成并缓存；main 不保存渲染的网格，也不决定分块缓存策略。

### 站址与负荷区

```rust
enum SiteKind { Station, LoadArea }        // 厂站（有围墙）/ 负荷区（街区）
enum SiteType { Power, Substation, Switching, LoadArea }   // 只影响默认外观与命名

struct Site {
    kind: SiteKind,
    ty: SiteType,
    name: String,
    tiles: TileRect,                       // 地块位置、长宽
    rot: u8,                               // 0/90/180/270
    style: PlanStyle,                      // 户外/户内、单列/双列等
    frame: Frame,                          // 单线图里的站框
    elements: Vec<ElementId>,
    subboxes: Vec<SubBoxId>,
    plan: Vec<PlanBlock>,                  // 派生：地图上的平面布置块
}

struct Frame { pos: DiagramPos, size: DiagramPos }          // 单线图坐标，1/4 单位网格
struct PlanBlock { kind: PlanBlockKind, rect: TileRect, height: u8, style: u8 }
```

- 站址本身不导电，不参与电气计算；它只是站内元件的容器，也是地图与单线图的对应单位。
- 接地网是站内的一种元件（`ElementKind::GroundGrid`，每站至多一个），不是站址字段；站有没有接地由它是否存在决定。
- `plan` 由站内单线派生：按电压等级排出的开关场区块、主变区、主控楼、道路、冷却塔、烟囱等，形状与数量由 `elements`（含接地网）、`style` 决定。派生在装配提交后重算，随站址对象一起进模型增量；玩家不逐块摆放（与 `features.md` 的「首版不开放逐台设备平面摆放」一致）。
- 地块大小由玩家设定，但 main 保证不小于 `plan` 需要的最小面积：不足时自动扩建并记一条信息告警。朝向与布置风格由玩家选。
- 负荷区没有围墙，`plan` 是街道与房屋轮廓；居民楼是独立对象，不放进 `plan`。

### 元件实例

```rust
enum ElementKind {
    Busbar, Breaker, Disconnector, EarthingSwitch,
    Transformer2W, Transformer3W, DistributionTransformer,
    Generator, ShuntCapacitor, ShuntReactor, SeriesReactor,
    OverheadLine, Cable, GroundGrid,          // 线路是独立对象，这里保留枚举值给目录与消息
    ResidentialLoad, AuxLoad,
}

struct Element {
    kind: ElementKind,
    preset: u16,                    // 目录里的预设：端子拓扑与默认参数
    site: SiteId,
    params: ParamSet,               // 按目录 schema 的定长值表
    state: ElementState,            // 开关位置、分接头位置、机组运行状态
    poles: u8,                      // 极数/导体数（母线是导体数，负荷是相数）
    frame: DiagramPos, rot: u8,     // 单线图位置
    bundle: Option<BundleId>,       // 显示分组（三相回路等）
    pins: Vec<PinId>,               // 固定端子，按目录的端子顺序
    taps: Vec<PinId>,               // 母线/接地网的抽头（其余元件为空）
}
```

- `preset` 决定端子拓扑（例如双绕组变压器三相 Yd11 的 6 个绕组端子 + 中性点）；端子数由 `preset` 与 `poles` 决定，装配时按目录展开。`params` 存值不存标签，标签与校验规则在 `catalog`（消息里以 `ParamSchema` 下发，供渲染生成表单与做本地提示，权威校验仍在 main）。
- `state` 与 `params` 分开：`state` 是运行操作（开关分合、分接头、机组启停与出力/励磁），不进撤销栈；`params` 是建造参数（容量、电压比、阻抗、负荷曲线），进撤销栈（见「编辑」）。
- 引脚位置存在 `Pin.frame` 里：元件端子由目录的端口布局在创建时给出，之后可以拖动；线路端为 `None`，位置由架设点推导。渲染只负责把引脚画在该位置，不按符号几何反推。

母线与接地网的抽头是动态端子：抽头本身是 `Pin`，随「在母线上放一个接线点」创建/删除；母线的导体数改变时抽头一并重建并给出告警。

### 引脚与电气网络

连接模型只有两种对象：**引脚**（端点）与**导线**（理想连接）。

```rust
enum PinOwner {
    Element(ElementId, u16),        // 固定端子，序号即目录端子序
    Tap(ElementId, u16),            // 母线/接地网上的抽头
    LineEnd(LineId, u8, End),       // 线路某导体的一端（End = From | To）
    Building(BuildingId, u8),       // 居民楼/辅助负荷的端口
}
struct Pin {
    owner: PinOwner,
    frame: Option<DiagramPos>,      // 元件端子的显式位置；线路端为 None，由架设点推导
    label: String,
}
struct Wire { a: PinId, b: PinId, bundle: Option<BundleId> }
```

电气网络是引脚在导线与「同一条母线的抽头」下的等价类：

- 同一根导线把两个引脚并进同一网络；同一条母线导体的全部抽头也并进同一网络；站接地网的抽头同理。
- 元件内部连接（变压器绕组接法、星形中性点、发电机定子接法等）不在这里表达，属于装配（见「电气装配」）。
- 网络是派生结构，不是存档内容；每次装配重建（或按站址增量更新）。
- 没有接线的元件端子仍然连到一个 core 节点（等价于 core 在编译时为未连接端子实例化的私有节点），只是没有电流，界面上给出「未接线端子」告警；母线/接地网的空抽头不产生节点。
- 导体/相序号不单独存：元件端子由目录的端口布局给出，线路端与楼栋端口则由 `PinOwner` 自带的下标给出，显示分组据此建立。

引脚与导线都不进 core；它们只决定 core 的节点划分与端子连接。

### 线路

```rust
struct Line {
    from: SiteId, to: SiteId,
    conductors: u8,                 // 1..n
    conductor_type: ConductorType,  // 导线/电缆型号索引
    path: Vec<GeoPos>,              // 地图上的几何路径（连续坐标）
    towers: Vec<Tower>,             // 自动或手动杆塔，含偏移与拐点
    attach: [Attach; 2],            // 两端在站框边缘的架设点（边 + 沿边偏移）
    params: ParamSet,               // 高级参数覆盖：单位电阻/电抗/电容/载流量
    pins: Vec<Vec<PinId>>,          // [端][导体]
    bundle: Option<BundleId>, expanded: bool,
    length_km: f64,                 // 派生：按 path 分段求和
}
```

- 线路是唯一跨站址的电气元件；长度、单位参数与载流量是同一份数据，地图路径与单线图走线互为独立视图（与 `features.md` 的「两张图」一致）。
- 三相线路在电气上是三条单导线；`conductors` 只是把对应导体放在同一个 `Line` 对象里共享路径与型号，装配时按导体各生成一份电气元件。
- 杆塔只影响外观与长度：自动立塔按档距阈值（按电压等级）沿路径布点，玩家可增删/拖动；电缆不立塔。
- 只影响显示的字段（`bundle`、`expanded`）不进装配。

### 居民楼

```rust
struct Building {
    site: SiteId,                 // 所属负荷区
    tiles: TileRect,              // 地图上的占地
    params: ParamSet,             // 户数、单户峰值、同时率、功率因数、日曲线、接法
    pins: Vec<PinId>,             // 按接法的端口（单相 2 / 三相 3 或 4）
    bundle: Option<BundleId>,     // 显示分组
}
```

居民楼是最小负荷单元（与 `features.md` 一致：一栋楼一个负荷元件，不逐户建模），电气上每相一只电流注入（见「负荷注入」）。辅助负荷用同一套结构，`params` 的语义不同。

### 显示分组

`Bundle` 把「同一回路的导体」绑成一个显示单位：

```rust
struct Bundle { label: String, expanded: bool, members: Vec<BundleMember> }
enum BundleMember { Element(ElementId), Line(LineId), Wire(WireId), Pin(PinId), Building(BuildingId) }
```

- 三相断路器 = 一个 `Element` 带三极，天然是同一对象；三相线路在 `Line` 内共享路径；跨对象的成组/拆组（例如把三条单导线线路合成一个回路显示，或把一条三芯线路拆成三条）用 `Bundle`。
- 单线/展开只是显示切换：`expanded` 决定渲染画单线还是逐导体，不改变引脚、导线与装配。
- 删除分组不删除导体：`Bundle` 是可随便删的显示对象。

### 参数与状态

```rust
enum ParamValue { Real(f64), Int(i32), Enum(u16), Bool(bool), Text(String) }
struct ParamSet { values: Vec<ParamValue> }        // 顺序 = 目录 schema 顺序

enum ElementState {
    Switch { closed: bool },
    Tap { position: i32 },                         // 分接头档位
    Machine { running: bool, p_m: f64, excitation: f64 },   // 机械功率 / 内电势设定
    Bank { groups_in: u32 },                       // 电容器/电抗器投切组数
}
```

- 参数值只存值；单位、上下界、步长、枚举标签、是否影响电气结构都在 `catalog` 的 `ParamSchema` 里。渲染按 schema 生成表单，并按 schema 做输入过滤；main 校验后再写入。
- 参数分两类：**建造参数**（额定容量、电压比、短路阻抗、导线型号、户数……）进撤销栈；**运行设定**（机组出力、励磁、电容器投切组数）与 `ElementState` 一起作为运行操作，不进撤销栈。分接头在 `features.md` 里明确不进撤销栈。
- 参数改动一律走 `modify_element`（开关位置也是改 `Resistor` 的阻值），失效等级由 core 自动判定（见「装配」）。

### 撤销与重做

只有建造类命令进撤销栈，开关/分接头/机组/流速不进。

```rust
struct UndoStack { undo: Vec<UndoEntry>, redo: Vec<UndoEntry>, limit: usize }
struct UndoEntry { label: String, forward: Vec<Tombstone>, inverse: Vec<Tombstone> }
struct Tombstone { kind: ObjKind, slot: u32, obj: ObjId, value: Option<ObjBlob> }   // None = 当时不存在
```

- 每条命令在应用时把它触及的对象（含新分配的对象与整个子图：站址 + 元件 + 引脚 + 导线 + 线路）记成墓碑，墓碑同时记下槽位下标与 `ObjId`；撤销把墓碑按反向顺序写回，重做再写一次。
- 撤销重建对象时沿用原 `ObjId`（渲染的选择与编号保持有效），槽位若仍空就直接写回原下标，模型内引用不必重写；槽位若已被别的对象占用（撤销栈跨过删除后又被分配），则分配新槽位、写回同一 `ObjId`，并按墓碑里的「旧槽位 → 新槽位」映射改写指向它的引用（装配会整体重建那一片，引用只在模型内）。
- 栈深 100 条、总内存上限 16 MB；超出丢最旧的。撤销/重做各触发一次装配提交与一次模型增量。

## 电气装配

装配是 main 与 core 之间唯一的口子：把 `GameWorld` 翻译成 `core::Netlist`，并在编辑后维护这层映射。

### 原则

- **纯函数优先。** `assemble(&GameWorld) -> (Netlist, Assembly)` 用于新建与读档；运行时编辑走增量维护（按站址/线路为单位删除重建），结果必须与「重新整体装配」逐项一致（可测试）。
- **确定性。** 节点与元件按固定顺序创建：先地节点，再按 `SiteId` 升序逐站、站内按「网络 → 元件」，线路在全部站之后按 `LineId` 升序。同一份模型永远得到逐字节相同的网表；读档不重新装配（见「存档」），但重放、回归与增量维护的等价性测试仍依赖它。
- **网络层无相。** 每根导体一条独立链路；三相元件只是「同样的装配做三遍 + 内部按接法连线」。装配代码里没有「相」的判断，只有导体下标与接法表。
- **地唯一。** 全局一个地节点（core 参考节点，`is_prefered_reference = true`）；每站一个站接地网节点；接地网元件是一条从站接地网到地节点的 `Resistor`。设备接地端子、变压器/发电机中性点、接地开关都接到站接地网。
- **理想连接不进 core。** 导线与母线的抽头只决定节点合并，不产生 core 元件。

### 装配顺序

1. 建地节点。
2. 按 `SiteId` 升序：建站接地网节点（如果该站有接地网或任何设备接地端子）。
3. 按 `SiteId` 升序：跑引脚并查集（导线 + 母线/接地网抽头），只保留至少挂了**一个设备端子**的等价类，每个等价类建一个 core 节点；每站记录 `NetKey -> NodeId`。
4. 按 `SiteId` 升序、站内按 `ElementId` 升序：按「元件映射表」生成 core 元件（含内部节点、内部连线），把各端子连到所属网络的节点上；未接线的端子不 `connect`（core 在编译时实例化为私有节点）。
5. 按 `LineId` 升序：每根导体生成 π 型（串联 `MutualNetwork` + 两端各一只对地 `Capacitor`），两端接到线路引脚所在网络。
6. 记录 `Assembly`：`NetKey -> NodeId`、`(ElementId, Part) -> core 句柄`、`PinId -> NetKey`、反查表（core 句柄 → 模型对象，用于把 core 诊断映射回游戏对象），以及**所有权表**——每个站址/线路创建了哪些 core 节点与元件（增量重建要按它删除与重写，存档时它就是绑定表）。`Part` 是部件编号（绕组、极、导体、电容器组、定子支路、接地电阻……），由映射表规定，装配、显示表与绑定表共用同一个编号。
7. `world.finish_edits()`（新建世界时用 `world.load(netlist)`；读档不走这里，见「存档」），把诊断映射成 `Diag`。

`NetKey` 是网络的稳定键，只由模型决定：`NetKey::Earth` 或 `NetKey::Pins(PinId)`，后者取该网络里 id 最小的引脚作为种子（引脚 id 全局唯一，所以不需要再带站址）。它进绑定表，读档后用它把电学量对回 core 节点。

### 元件映射表

$n$ 为导体数/相数，$U_N$ 为该侧额定电压（RMS），下表里的常数是首版默认值，写入 `catalog` 可调。

| 游戏元件 | core 原语 | 端子 | 关键参数与换算 |
|:--|:--|:--|:--|
| 母线 | 无（节点） | 抽头即端子 | 每根导体一个网络；额定电压/电流只用于显示与告警 |
| 断路器 | `Resistor` + `Capacitor`（并联），每极一套 | 二端 × $n$ | 合闸 `R = 2e-4 Ω`、分闸 `R = 1e9 Ω`；并联杂散电容按电压等级取 0.1–2 nF；$n$ 极同分同合 |
| 隔离开关 | 同断路器 | 二端 × $n$ | 闭合阻值取 5e-4 Ω，并联杂散电容取更小值（0.05–0.5 nF） |
| 接地开关 | `Resistor`，导体网络 ↔ 站接地网，每极一套 | 二端 × $n$ | 合闸 2e-4 Ω，分闸 1e9 Ω |
| 双绕组变压器 | $n$ × `MutualNetwork`（每相一个 2 端口）+ 内部节点 | 2 侧 × $n$（+ 中性点） | $\mathbf R = \mathrm{diag}(R_1, R_2)$；$\mathbf L = \begin{bmatrix} L_{k1}+L_m & aL_m \\ aL_m & L_{k2}+a^2L_m\end{bmatrix}$，$a = U_1/U_2$；Y 侧三个绕组尾端接中性点节点，Δ 侧首尾相连；中性点经 `Resistor` 接地（直接接地取 1e-3 Ω，不接地取 1e12 Ω） |
| 三绕组变压器 | $n$ × `MutualNetwork`（3 端口）+ 内部节点 | 3 侧 × $n$ | 3×3 电感矩阵由三侧容量与三对短路阻抗给出，对角加励磁项；接法与中性点处理同上 |
| 配电变压器 | 同双绕组变压器（Dyn11 预设） | 高压 3 相、低压 3 相 + 中性点 | 低压侧 4 线，中性点接地方式作为参数 |
| 同步发电机 | `Generator` + $n$ × `MutualNetwork`（定子 $R_a$、$X_d'$） | 机端 $n$ 相 + 中性点 | `Generator { n, Φ, p, J, D, k_g, P_m, T_max, omega_ref, freq_weight }`；内核每相的一端（内电势节点）经定子支路接机端网络，另一端接中性点；内电势 $\Phi = \sqrt2\,U_{\text{机端}}/(p\,\omega_{\rm ref})$，`omega_ref = 2π·50/p`；`P_m`、`Φ`（励磁）随运行设定改 |
| 架空线路/电缆 | 每导体：`MutualNetwork`（串联 $R$、$L$）+ 2 × `Capacitor`（$C/2$ 到地） | 2 × $n$ | $R = r_0 l$、$L = x_0 l/\omega$、$C = c_0 l$；$l$ 由路径长度给出；型号给单位参数，高级参数可覆盖；**不做相间互感** |
| 串联电抗器 | `MutualNetwork`（1 端口），串在两网络之间 | 2 | $L = X/\omega$、$R$ 取损耗；三相三台 |
| 并联电容器 | `Capacitor`（每相一支，相 ↔ 地或中性） | 2 × $n$ | $C = Q_g/(\omega U_N^2)$；分组投切用「每组一支 `Capacitor`，退出组把 $C$ 置 0」 |
| 并联电抗器 | `MutualNetwork`（1 端口，相 ↔ 地） | 2 × $n$ | $L = U_N^2/(\omega Q)$ |
| 接地网 | `Resistor`（站接地网 ↔ 地） | 2 | $R_g$ 由土壤电阻率、面积与网格数按简化公式算，可在参数里覆盖；抽头是站接地网上的连接点 |
| 居民楼/辅助负荷 | 每相一只 `Source`（`form = Current`，直流通道为空） | 相 ↔ 中性（2 × $n$） | 恒功率电流注入，见「负荷注入」 |
| 站址、站框、台区子框、显示分组 | 无 | — | 纯容器/布局 |

补充：

- **变压器默认满秩。** 装配给每侧留漏抗与励磁支路，`MutualNetwork` 的端口电流本身就是状态量，不产生额外未知量；物理上也更接近真实变压器。core 世界整份存档，所以将来若引入带额外未知量的元件，读档同样能原样复原。
- **不生成 `R = 0` 的支路。** core 把 `R = 0` 当零阻抗连接并做零阻抗回路检查，也会把失效等级升到结构级；main 的开关与接地开关都用「小电阻 / 大电阻」两档，避免结构级重建与零欧环。
- **不使用 `Dynamic` 变体。** 游戏元件全部由 core 的内置变体拼出。这条是硬约束：core 的 `export_state` 不能序列化含 `Dynamic` 的网表（需要上层工厂），而首版存档直接用 `export_state`，所以装配不引入动态变体。
- **不使用 `Source` 的直流通道。** 首版网络是纯交流的；直流通道块按 core 的跳空判据整块跳过（没有直流源列与直流测量，初值方案不声明直流通道）。

### 地节点与参考点

- 地节点是 core 网表里的一个普通节点，标为偏好参考节点；它只挂各站接地网电阻与线路并联电容的另一端。
- 一个岛若含地节点，参考节点就是地节点，节点电压即对地电压。首版里接地网与线路并联电容都把设备连到地节点，所以凡有接地网或有线路的站，其电压都有物理参考；既没有接地网、也没有任何线路的站自成浮空岛，core 任选参考点，main 给「无接地」告警，检查器把该站电压标注为相对值。
- `features.md` 的「接地网缺失只是提示、不阻止运行」落在这里：没有接地网的站，其设备接地端子接到站接地网节点但该节点不连地，于是这些设备与地之间只剩线路电容这类弱连接；main 只给告警。

### 装配的增量维护

整体重装 = 全量重编译，几百毫秒量级，不能用在每次连线上。增量维护按「站址」与「线路」两种单位：

- 站址内的一切（元件、母线抽头、站内导线、站接地网）只连到本站网络，或经线路端子的引脚连到线路元件；因此改一个站只影响它的核心对象。重建一个站 = 删掉该站的 core 节点/元件、重跑该站的引脚合并、重新创建并 `connect`，其它站的对象与 core 句柄不变。
- 一条线路的两端引脚属于两个站；线缆元件本身是全局的。改线路 = 删/建该线路的 core 元件，并重建两端站（因为网络可能因该引脚变化而改变）。
- 站址/线路的新增与删除、跨站搬移都按上面两条组合；`finish_edits` 只在批末调一次；重写范围同时落在该单位的 `UnitBinding` 上。
- 目标是把「一次连线/一次放元件」的重编译范围限制在一个站内（首版验收规模下通常 < 50 个节点），而不是全网。

core 句柄可能被复用的风险由「重建后整片重写映射」消除：重建的站/线路对应的映射项全部替换，其它映射项不动；core 诊断里的句柄先经反查表转成游戏对象与 `ObjId`，找不到时只保留文本。

### 开关为什么不是拓扑编辑

`ccineud-core` 的「理想开关」用拓扑编辑实现（`connect` / `disconnect` / 增删元件），代价是结构级重建：符号分解、数值分解、`Hy` 全部重做，大网一次要几百毫秒。分合闸在游戏里是高频操作（10 Hz 仿真刻之间玩家随时点），不能每次都全量重算。所以：

- 开关、隔离开关、接地开关都是「小电阻/大电阻」两档的普通电阻，分合只改 `R`，失效等级是**数值级**：只重做所在块的数值分解，符号分解与编号不动。
- 代价是合闸有微小的接触电阻压降与损耗（2e-4 Ω 在 1000 A 下压降 0.2 V、损耗 200 W），分闸有极小泄漏（1e9 Ω 在 220 kV 下约 0.2 mA）。首版接受这两个代价；它们远小于游戏关心的电压/负载率精度。两档阻值比值约 1e13；core 的静态主元按支路自对角选取，不因行缩放失稳，若实际出现数值精度问题，把分闸档降到 1e7 Ω（漏电流 mA 级，仍可接受）即可。
- 好处是没有零阻抗回路与理想电压源回路的新触发面：任意合闸组合都不会让 core 报结构错误；接地开关合在带电导线上会得到巨大的电流与告警，而不是编译失败——这正是 `features.md` 要的「后果由仿真给出」。
- 分接头改的是变压器电感矩阵的数值（`l0` 缩放或矩阵项），也是数值级；机组出力/励磁只改界面参数，core 判为「无」，不重分解；电容器投切改 `C`，是数值级。

### 维护与整理

- 删除留下的空洞不主动整理：core 的槽位空洞不影响正确性，只影响快照数组的稀疏度，而 main 通过自己的映射读取，不依赖稠密下标。空洞比例超过 1/4 时，在暂停状态下、没有待提交编辑时调 `world.compact()`（它会整体重编译，不要放在运行中的 tick 里），按返回的 `Remap` 重写 `Assembly` 与 `Binding` 里的 core 句柄；模型 id 不变，渲染无感。
- `world.load` 只在读档与新建世界时调用；运行期一律用编辑方法 + `finish_edits`。

## 仿真与时序

### 时钟与流速

```rust
struct Session {
    mode: Mode,                 // Sandbox（首版唯一）；后续加 Mission/Career
    start_of_day: f64,          // 秒，0..86400；默认 06:00
    sim_time: f64,              // 自开局起的仿真秒数（core 的 t 之外的另一份记账）
    speed: u16,                 // 0/1/10/60/600
    paused: bool,
    load_level: f32,            // 负荷水平 0.5–2.0
    wall_acc: f64,              // 墙钟余量，满 0.1 s 跑一个仿真刻
    achieved_speed: f32,        // 最近一秒实际完成的仿真秒数 / 墙钟秒
    solver: SolverState,        // Ok | Failed(Diag)
}

struct SimConfig {              // core::Config 在 main 侧的镜像，一一对应
    step_levels: Vec<f64>,      // [0.1, 0.05, 0.025, 0.0125]
    atol: f64, rtol: f64,
    max_iter: u32, max_attempts: u32,
    implicit_euler_window: f64,
    omega_update_interval: f64,
    omega_ref: f64,
    h_mode: HMode,
    event_capacity: u32,
}
```

- `SimConfig` 是纯数据，与 core 的 `Config` 一一对应（初值方案固定为空，不单列；首版 main 不使用 core 事件表，`event_capacity` 只为与 `Config` 对齐而保留）；它在会话开始时确定，随存档保存，读档时据此还原 core 的 `Config`（摘要覆盖配置，所以改了仿真参数就等于换了一份配置，旧存档会被拒绝而不是静默迁移）。
- **仿真刻恒为 0.1 s。** 一个仿真刻 = `core::World::advance_for(0.1)`；core 内部可以退到更小的步长档位（`Config.step_levels = [0.1, 0.05, 0.025, 0.0125]`），但游戏时间与显示节拍以 0.1 s 为单位。
- **流速是「每个墙钟秒跑多少个仿真刻」**：1× → 10，10× → 100，60× → 600，600× → 6000。main 每 tick 用 `MainCtx.dt` 累加墙钟，按流速算出应跑的刻数，受预算限制（见下）。
- **预算与降速。** 每个 `step` 最多用 8 ms 跑仿真刻（其余留给消息与渲染节拍），单次上限 512 刻（只防病态情况长时间占用，不是正常约束；600× 时每个回调约需 100 刻）。跑不完就少跑：`achieved_speed` 下降并随 `SimStatus` 上报，渲染显示「实际流速」。约 1500 个未知量以下 600× 可维持；大网跑不满是预期行为，不是错误。
- **暂停**只停止推进：编辑、开关、分接头、参数查看、存档照常；`sim_time` 不动。
- 时间只影响运行，不影响建造：建造即时完成，不消耗时间。

### 一个 tick 的顺序

```
step(ctx):
  1. 收消息：渲染命令、运行操作、存储命令、地形请求、UI blob
  2. 处理存储完成事件（读档完成 → 装世界；写档完成 → 回执）
  3. 应用命令批与运行操作：
       - 命令：校验 → 写模型 → 记墓碑 → 标脏（站/线路）→ 装配增量 → finish_edits
       - 运行操作：写状态 → modify_element（开关/分接头/电容器）或只改界面参数
       - 批末：若结构变了，重算平面布置、显示表、统计口径；发模型增量与显示表
  4. 若上一刻求解失败且本批编辑成功：清失败、重试一次推进
  5. 时间控制：按 dt 与流速决定本 tick 跑几个仿真刻
  6. 每个仿真刻：
       a. 刷新到期的负荷注入（按需，见「负荷注入」）
       b. advance_for(0.1)；失败则暂停并把诊断转成告警
       c. 每 10 刻取一次统计样本（历史曲线）
  7. 采样显示值：距上次快照 ≥ 100 ms 墙钟（或刚提交过结构编辑）→ 抽取 SceneValues、判定告警、发 Snapshot
  8. 发 SimStatus（有变化时）、Alarms（有变化时）、Stats（每秒）、Log、Objectives
```

要点：

- **编辑先于推进。** 同一 tick 里先提交编辑再推进，玩家看到的是「改完就生效」；core 的 `finish_edits` 是唯一提交点。
- **采样与推进解耦。** 快照按墙钟 10 Hz 取，不随流速变化（600× 时也是 10 Hz），否则快照量会随流速线性膨胀。
- **一 tick 内不做全量扫描。** 显示值抽取与告警判定都按显示表做线性扫描（与显示对象数成正比，不做网络遍历）。

### 推进与失败

- core 的 `advance_for` 返回 `StepReport` 或诊断。被拒步由 core 内部重试；main 只关心最终结果与警告。
- 失败（重试到底仍不收敛、出现非有限值、结构检查不通过）时：会话 `solver = Failed`，时间停住，诊断转成错误告警高亮问题对象，`SimStatus` 带失败标志。玩家可以继续编辑/操作；每次成功的编辑批之后 main 自动重试一次 `advance_for(0.1)`，成功则恢复运行。
- 求解失败不影响存档与撤销：状态停在最后一个被接受的刻，编辑与撤销都照常。

### 隐式欧拉窗口

core 只在「事件替换」之后自动切一段隐式欧拉，用来压掉拓扑突变后的梯形法振铃；main 的开关操作是数值级编辑、不是 core 事件，所以需要 main 主动请求：

- **首选接口**：core 增加一个显式入口（如 `World::set_scheme_window(Scheme::ImplicitEuler, 0.5)`），main 在每次开关/接地开关/投切/拓扑突变后调用。
- **过渡手段**（core 提供该入口之前）：在操作时刻往 core 事件表里塞一条「把该开关的 `Resistor` 换成同参数数据」的事件。core 应用它时会按 `modify_element` 分级判为「无」，但会切隐式欧拉窗口；事件只用于触发格式切换，不改变网表。这条过渡手段写在代码注释里，core 接口就绪后删除。
- 窗口时长取 0.5 s（5 个仿真刻），可按电压等级配置。

### 负荷注入

负荷按 `features.md` 的「恒功率」处理，但**不做界面元件**：

```rust
// 每个负荷元件、每相一只 Source：端子 0 接相网络，端子 1 接中性线网络
// S_k = (P + jQ)/n；U_k 取上一次接受步的节点交流包络（峰值复相量）
// I_k = 2·conj(S_k)/conj(U_k)；注入网络为正，负荷取负
z_k = -I_k
```

- 刷新时机：负荷请求功率变化超过 0.5%、上次电压变化超过 5%、开关/拓扑提交之后、或每 50 个仿真刻（5 s）无条件刷一次。
- 刷新预算：每 tick 最多 256 次 `modify_element`，其余按 `ElementId` 轮转，跨 tick 分摊；大网与高流速下注入会滞后几刻，表现为负荷功率慢几拍跟随电压，不产生错误解。
- 电压保护：$|U_k| < 0.05 U_N$ 时冻结为上一次电流（避免 $1/U$ 发散），并由告警标记「负荷失电」。
- 直流通道不注入（`dc = None`）。
- **为什么不用界面元件**：core 的 Newton 分量按「共享求解块」合并，一个配电网的所有负荷与发电机会落进同一个分量，Jacobian 是全部界面未知量的稠密矩阵——数千负荷时规模与 $O(n^2)$ 内存都不可接受；而电流注入的刷新只改 `Data` 源值（右端级），不重分解。代价是这一步用「上一刻电压」，是显式耦合，收敛性依赖步长与网络刚度；首版接受，并在 `issues.md` 里作为精度项跟踪。
- 为什么不用 `Dynamic` 变体：core 的 `Dynamic` 网表不能直接序列化（需要上层工厂），而首版存档要保持简单；另外 `Dynamic` 的界面未知量同样会进稠密分量。

### 显示表与快照

main 不把 core 的 `Snapshot` 原样发给渲染：渲染关心的是「这个游戏对象在那个量上是多少」，而不是 core 的槽位布局。于是 main 维护一张**显示表**：

```rust
struct SceneTable {                 // proto 形状；main 另存一份按行对齐的内部取值索引
    version: u64,                      // 结构版本：行集合变化时 +1
    world_version: u64,                // 对应 GameWorld.version
    rows: Vec<SceneRow>,
}
struct SceneRow { subject: Subject, quant: Quant, idx: u8 }
enum Subject { System, Site(ObjId), Element(ObjId), Pin(ObjId), Line(ObjId), Building(ObjId) }   // proto 类型
enum Quant {                    // 首版量代码；单位固定，渲染按代码格式化
    VoltageKv, VoltageDevPct, VoltageAngleDeg, CurrentA,
    ActivePowerMw, ReactivePowerMvar, LoadingPct, LossMw,
    ServedPct, FrequencyHz, RotorAngleDeg, SpeedPu,
    GroundResistanceOhm, GroundPotentialKv, LineLengthKm,
    SiteLoadMw, SiteGenMw, SiteAlarmLevel, AlarmLevel,
}
```

- 表是 proto 类型：`Subject` 里的对象一律是 `ObjId`。main 另外保存一份与行对齐的内部取值索引（每行的句柄与取值入口），建表时一次算出；快照抽取只走这份索引，不逐行查编号。渲染的 `subject -> 行区间` 索引按 `ObjId` 建，撤销换槽位不影响它。
- 行集合只在结构变化（模型增量、线路/元件增减、显示分组变化）时重建。渲染拿到表后建立 `subject -> 行区间` 的索引，快照只是一段与行对齐的 `f32`。
- 取值为 `Vec<f32>`，顺序 = 行顺序；单位由 `Quant` 固定（kV、A、MW、Mvar、%、Hz、deg、pu、Ω），数值一律非 NaN（无意义时写 0 并在告警里说明）。交流量由 core 的峰值复相量换算成 RMS：$U_{\rm rms} = |U|/\sqrt2$、$I_{\rm rms} = |I|/\sqrt2$，功率 $P = \tfrac12\mathrm{Re}(UI^\ast)$。
- 表里出现的量（首版）：

| 量 | 对象 | 来源 |
|:--|:--|:--|
| 电压（RMS kV、偏差 %、相角 deg） | 引脚、母线抽头 | 节点交流包络 |
| 电流（RMS A） | 引脚、端子 | 组电流 |
| 有功/无功（MW/Mvar）与负载率（%） | 元件、线路、站址 | 组电流 × 电压，或快照列 |
| 机组功角、转速、出力/无功 | 发电机 | 快照列 $\delta,\Omega,P_e,Q_e$ |
| 负荷实际功率与取电比例 | 居民楼、辅助负荷 | 电流注入 × 电压 |
| 站址总负荷/总出力/最高最低电压/告警级别 | 站址 | 站内对象汇总 |
| 系统频率、总发电/总负荷/总损耗、极值、计数 | `System` | `StateInfo.omega` 与汇总 |
| 告警级别（0 无 / 1 信息 / 2 警告 / 3 错误） | 站址、元件、线路、引脚 | main 的告警聚合；明细走 `Alarms` |

- 开关状态与分接头位置是元件的 `state`，随模型增量同步，不进显示表；渲染从镜像读它们。
- 快照采样：按墙钟 ≥ 100 ms 一次，结构提交后立即补一发。渲染按最新值显示，首版不做插值（10 Hz 对颜色与数字足够，潮流动画按墙钟独立推进）。

### 告警与诊断

```rust
struct Diag { severity: Severity, code: u16, subjects: Vec<Subject>, params: Vec<f64> }
struct Alarm { id: u32, level: AlarmLevel, code: u16, subjects: Vec<Subject>, since: f64, params: Vec<f64> }
```

- **来源**：core 的 `Diagnostic`（装配/结构/求解，`severity = Error/Warning`）经反查表映射到游戏对象；main 自己的判定（电压越限、过载、频率、未取电、无接地、悬空端子、机组停机）按显示值算。
- **阈值**（`features.md`）：0.4 kV 侧 +7%/−10%，10 kV ±7%，35/110/220/500 kV ±10%；频率 49.8–50.2 Hz；负载率 80% 黄、100% 红。
- **去重与稳定 id**：告警 id = 哈希 `(code, 主体集合)`，条件持续时沿用同一 id 只更新 `since`；条件消失即删除。渲染按 id 做增删，不重排列表。
- **聚合**：每个对象最多一条「最高级别」告警行显示在对象上；完整列表按级别与时间排序。数千栋楼同时失电时不逐栋发告警——按站址聚合成一条「未取电 N 户」。
- **本地化**：`code` 是稳定枚举，`params` 是数字参数；文本由渲染按 code 本地化。`features.md` 的错误/警告/信息三级对应 `AlarmLevel`。

### 统计与历史

- 每 10 个仿真刻（1 s 仿真时间）采一个样本进环形缓冲：总负荷、总出力、频率、最高/最低电压偏差、过载元件数、未取电户数。容量：600 个样本（10 分钟仿真时间）。
- 汇总值每墙钟秒随 `Stats` 下发一次；曲线数据在渲染打开统计面板时按需请求（`RequestHistory`，见消息表）。
- 沙盒附加统计（元件数、站址数、线路长度、楼栋数、总户数）在结构变化后重算一次，随 `Stats` 下发。

## 编辑

### 命令批

渲染把一次用户动作（或一串合并的动作）编成一批命令，带请求号；main 按顺序应用，整批共享一次 `finish_edits`：

```rust
struct EditCmd { req: u32, op: CmdOp }      // proto 类型：对象引用一律是 ObjId
enum CmdOp {
    PlaceSite { kind: SiteKind, ty: SiteType, tiles: TileRect, rot: u8 },
    RemoveSite { site: ObjId },
    MoveSite { site: ObjId, tiles: TileRect, rot: u8 },
    RenameSite { site: ObjId, name: String },
    SetSiteStyle { site: ObjId, style: PlanStyle },
    PlaceElement { site: ObjId, kind: ElementKind, preset: u16, params: ParamSet,
                   frame: DiagramPos, rot: u8 },
    RemoveElement { element: ObjId },
    MoveElement { element: ObjId, frame: DiagramPos, rot: u8 },
    SetElementParams { element: ObjId, params: ParamSet },
    CreateTap { element: ObjId, frame: DiagramPos },
    RemoveTap { tap: ObjId },
    PlaceBuilding { site: ObjId, tiles: TileRect, params: ParamSet },
    RemoveBuilding { building: ObjId },
    MoveBuilding { building: ObjId, tiles: TileRect },
    SetBuildingParams { building: ObjId, params: ParamSet },
    DrawLine { from: ObjId, to: ObjId, conductors: u8, conductor_type: ConductorType,
               path: Vec<GeoPos>, attach: [Attach; 2], params: ParamSet },
    RemoveLine { line: ObjId },
    SetLineParams { line: ObjId, params: ParamSet },
    SetLinePath { line: ObjId, path: Vec<GeoPos>, towers: Vec<Tower> },
    SetLineAttach { line: ObjId, attach: [Attach; 2] },
    AddWire { a: ObjId, b: ObjId },
    RemoveWire { wire: ObjId },
    CopySelection { members: Vec<Subject> },       // 写入 main 的剪贴板
    Paste { at: DiagramPos },                       // 粘贴剪贴板，整体平移到 at
    SetBundle { members: Vec<ObjRef>, expanded: bool },   // 成组
    DissolveBundle { bundle: ObjId },                     // 拆组
    SetSubBox { site: ObjId, rect: DiagramPos, label: String },
    RemoveSubBox { subbox: ObjId },
    Undo { count: u32 }, Redo { count: u32 },
}
```

- **编号先换成句柄**：main 收到一批命令后先逐条把 `ObjId` 经 `GameWorld.objects` 换成内部句柄，再做校验与应用；编号查不到或类型不符（例如拿元件编号当站址用）就是该条命令失败。渲染侧发的编号只会来自它镜像里的对象，正常情况下不会出现这种错误。
- **校验只在 main**：对象存在、站址/元件归属、地块不重叠、可建设性、端子存在、导线两端不重复、母线与抽头的导体数匹配、参数在 schema 范围内。电气合理性一律不查。
- **失败语义**：批内命令按顺序应用，遇到第一条失败即停止，返回 `Ack { req, result: Err { cmd_index, code } }`；已应用的命令**不回滚**（与 `features.md` 的「自由与后果」一致），但会提交并回一个模型增量，渲染刷新到实际状态。渲染对可预判的错误（地块占用、端子不存在）在本地先拦，减少往返回合。
- **一次用户动作 = 一批命令**：例如「删除站址」展开成删楼栋 → 删线路 → 删导线 → 删元件 → 删抽头 → 删站址，共享一次装配提交。

### 提交与重建

1. 命令应用后，按触及的站址/线路标脏。
2. 装配增量：删旧 core 对象 → 重建这些站/线路的网络与元件 → `finish_edits()`。
3. `finish_edits` 成功后：重算脏站址的 `plan`、重建 `SceneTable`（结构变化）、重算统计口径、`GameWorld.version + 1`。
4. 出站：`WorldDelta`（模型增量，含新对象的 `ObjId` 与更新对象）→ `Table`（若结构变化）→ 下一发 `Snapshot` 带新 `table_version`。
5. `finish_edits` 失败：模型保留编辑后的样子（与 core 的语义一致），`Ack` 带诊断；渲染显示错误并允许继续修改。

### 运行操作

```rust
enum RuntimeOp {                    // proto 类型：对象引用一律是 ObjId
    SetSwitch { element: ObjId, closed: bool },
    SetTap { element: ObjId, position: i32 },
    SetMachine { element: ObjId, running: bool, p_m: f64, excitation: f64 },
    SetBank { element: ObjId, groups_in: u32 },
    SetSpeed { speed: u16 },
    SetPaused { paused: bool },
    SetLoadLevel { scale: f64 },          // 0.5–2.0
}
```

- 开关/分接头/投切改 `modify_element`（数值级，core 自动判），一次操作一批、一次 `finish_edits`；然后按「隐式欧拉窗口」请求格式切换。
- 机组出力/励磁只改 `ElementData` 的界面参数（core 判「无」），不重分解，但会改变下一步的 Newton 热启动。
- 流速与暂停只改 `Session`，不动网表；`SetLoadLevel` 写 `Session.load_level`，改的是全部负荷请求功率的全局缩放，下一批刷新时生效。
- 运行操作不进撤销栈。

### 撤销栈的边界

- 进栈：放置/删除/移动/改名/改参数（建造参数）、接线、线路路径、显示分组、子框。
- 不进栈：开关、分接头、机组出力/励磁、投切、流速、暂停、选择、相机、面板。
- 撤销不会倒回游戏时间，也不会恢复开关位置（它们本来就不在栈里）。

## 存档与设置

### 存档内容

存档是 main 一侧的二进制文件，经 `Storage` 存成键 `save/<slot>`。核心是两部分：**一份完整的 `core::World`**（core 的 `StateBlob`，含网表、事件表与运行状态），以及 **main 自己的世界模型与绑定表**；另加仿真配置与渲染 UI blob：

```rust
struct SaveFile {
    magic: u32,              // "CCSV"
    version: u16,            // 存档格式版本（首版 1）
    proto: u16,              // 协议版本
    mode: u8,                // Sandbox（首版唯一）
    start_of_day: f64,       // 秒
    sim_time: f64,           // 仿真的游戏秒数；与 core 的 t 同源
    speed: u16, paused: bool,
    load_level: f32,         // 负荷水平 0.5–2.0
    objectives: Vec<u16>,    // 已完成的目标清单条目
    config: SimConfig,       // 与 core 的 Config 一一对应，纯数据
    world: GameWorld,        // 地图覆盖、站址、线路、元件、引脚、导线、楼栋、分组、子框（不含 ObjId）
    binding: Binding,        // 游戏对象 ↔ core 句柄（见下）
    core_len: u32, core_state: Vec<u8>,   // core::World::export_state() 的 StateBlob
    ui_blob_len: u32, ui_blob: Vec<u8>,   // 渲染的 UI 状态，main 不解释
    digest: u64,             // 整份载荷的确定性摘要（FNV-1a），防损坏
}
```

- **core 世界整份存。** 存档时调 `world.export_state()`，得到 `StateBlob`：网表（含槽位布局）、事件表与 `State`（`t`、`φ`、`ω`、`x`、`u`、`z` 等运行量）。main 不翻译、不裁剪它，读档时整份装回，因此电压、电流、功角、磁通、参考相角与频率节奏都原样接上——不需要另做「物理检查点」，也不需要把状态翻译成另一套形式。
- **main 的世界另存。** 站址、元件、线路、引脚、导线、楼栋与显示分组按 main 的模型存；运行状态（开关位置、分接头、机组、投切）既在 `world` 的 `state` 里，也体现在 core 网表的元件参数里（开关改的是 `Resistor.R`），两边由绑定表对应，读档后不重放。
- **绑定表把两边对上。** 见下。
- **`SimConfig` 一起存。** `export_state` 的摘要覆盖「规范化网表 + 整份 `Config`」，读档时用存档里的配置还原，摘要才可能一致。配置是纯数据（步长档位、容差、迭代上限、`H` 模式、初值方案、事件容量），没有墙钟、随机种子、线程数与回调；首版初值方案为空。
- 编码顺序固定：字段按结构声明顺序写，容器按 id/索引升序写，不依赖哈希遍历；同一状态重复保存得到相同字节（与 core 的确定性摘要一起保证存档可回归）。
- **编号不进存档。** `ObjId` 只服务 main 与渲染之间的同步，读档后按「对象编号」一节的规则重新发号，再发 `WorldFull`；渲染整份换镜像，旧编号不需要恢复。
- 渲染的 UI blob（相机、视图、面板、设置快照）由渲染编码，main 只存放；读档后原样发回。
- 存档不含显示表、告警、历史与装配缓存：引脚到网络的对应关系由导线重新推导，绑定表只保存这个推导结果对到 core 的句柄，见下。

### core 世界的保存与还原

- **保存**：先把本 tick 的编辑批提交完（`export_state` 要求没有待提交编辑，否则返回 `EditsPending`），再调 `export_state`；它在网表含 `Dynamic` 变体时返回诊断（首版装配不产生 `Dynamic`，见「元件映射表」），main 把这条诊断当成存档失败上报，不写坏档。编码是同步的，大网下要几十毫秒：手动存档允许这一次卡顿，自动存档只在暂停或 1× 流速时触发。
- **还原**：core 提供按 `StateBlob` 整体还原的入口 `World::restore(config, blob)`：在空 World 上装入 blob 里的网表、事件表与状态，并用传入配置做摘要校验；失败时整体不生效，返回诊断。它内部要对这份网表做一次编译（与 `load` 同一段流水线），所以 `layout()`、`snapshot()` 与后续推进立即可用；编译产物只是缓存，状态仍以 blob 为准。这是 main 对 core 唯一新增的存档侧接口（见「与其它 crate 的接口要求」）。有了它，读档不重建网表、不重放编辑，core 句柄与存档时逐位相同，绑定表可以直接使用。
- 事件表：main 不使用 core 的事件表（编辑与运行操作都在 tick 边界直接提交），所以 blob 里的事件表为空；还原后仍为空。若将来用事件表做定时投切，它随 blob 往返，main 无需另存。
- `sim_time` 与 core 的 `t`：一次仿真刻恰好推进 0.1 s、失败不提交，所以两者在存档时同源；读档后以 `sim_time` 作为游戏时钟显示，core 用 blob 里的 `t` 继续推进，二者由 main 的 tick 记账保持同步。

### 绑定表

装配在内存里维护三样东西：网络到 `NodeId`、部件到 `ElementId` 的读数索引，以及按站址/线路归属的**所有权表**（增量重建按它删除旧对象）。读档不重新装配，所以这三样都要从存档里恢复，统一放在绑定表里：

```rust
struct Binding {
    world_version: u64,                     // 与 world 的版本一致，用作健全性检查
    earth: NodeId,                          // 地节点
    units: Vec<UnitBinding>,                // 按装配单位分组，顺序即装配顺序
}
struct UnitBinding {
    unit: UnitKey,                          // 站址或线路
    nodes: Vec<(NodeRole, NodeId)>,         // 该单位创建的全部 core 节点
    parts: Vec<(PartKey, ElementId)>,       // 该单位创建的全部 core 元件
}
enum UnitKey { Site(SiteId), Line(LineId) }
enum NodeRole { Net(PinId), Neutral, Internal(u16) }   // 网络（种子引脚）、中性点、元件内部节点
enum PartKey {                              // 部件键：站点单位带元件，线路单位带线路
    Element { element: ElementId, part: u8, conductor: u8 },
    Line { conductor: u8, part: u8 },
}
```

- 读档时由 `units` 一次性建出内存里的「网络 → `NodeId`」「部件 → `ElementId`」映射与所有权表：`UnitBinding.unit` 与 `NodeRole::Net(seed)` 一起还原出网络（种子引脚即内存里的 `NetKey`），`PartKey::Element` / `PartKey::Line` 还原出部件（站点单位里同一台变压器、断路器各占不同的元件；线路单位由 `unit` 指定线路）；这些键只由模型 id 决定，与 core 槽位无关，`NodeId`/`ElementId` 才是槽位下标，读档后原样使用。
- `NodeRole::Internal(u16)` 是元件内部节点（Δ 接法、中性点之外的内部连线等）的装配序号；读档不需要解释它，只要所有权表完整，增量重建就能按原样删掉再建。空站址（没有电气内容）允许 `UnitBinding` 的两张表都为空。
- **校验**：逐条检查句柄在界内且槽位占用、节点确实是节点、元件确实是元件，且元件的端子数与连接分组符合该 `Part` 的期望；每个站址/线路都有一条 `UnitBinding`，覆盖该单位应当创建的全部节点与元件。任何一条不符都视为「模型与 core 世界不一致」，整次读档失败（事务性），不做「尽量恢复」。
- **维护**：站址/线路的增量重建只重写该单位的 `UnitBinding`，其它单位不动（`Assembly` 与 `Binding` 同一次写入）；`world.compact()` 返回 `Remap`，按它重写全部 `NodeId`/`ElementId`；两者都保证绑定表与 core 网表一致。
- 绑定表只存句柄与少量角色信息，不存参数：电气参数以 core 网表（blob）为准；main 的 `GameWorld` 存玩家可见的建造参数与运行状态，每次编辑同时写两边，保存时两边一致。

### 读档流程

```
1. 收到渲染的 LoadSlot 请求 → Storage::read("save/<slot>") → 记 OpId
2. Read 完成事件：校验 magic/version/proto/digest → 失败则 LoadResult::Err
3. 解码 SimConfig、GameWorld、Binding、core_state、ui_blob
4. World::restore(config, core_state) → 失败则 LoadResult::Err，旧世界不动（事务性）
5. 用 Binding 校验句柄并重建内存里的 Assembly（网络、部件、反查表）；按固定顺序给读入的对象重新发号并重建 `GameWorld.objects`；读 world.layout()
6. 重建 Session（时钟、流速、暂停、负荷水平）、统计、告警、显示表
7. 发 WorldFull → Table → Snapshot；再发 RestoreUi(ui_blob)
```

- 读档不装配、不重编译、不重放编辑与运行操作：core 世界与 main 模型都是存档时的样子，绑定表把它们接起来。之后的结构性编辑走「装配的增量维护」，从当前 core 世界继续。
- 还原后比较 core 的 `state().t` 与存档的 `sim_time`（两者在存档时同源，正常应相等或差在一个步长内）：不一致以 core 的 `t` 为准、把 `sim_time` 对齐，并记一条诊断；这说明存档写入过程被打断过。
- 若 core 暂不提供 `World::restore`，退路是：按绑定表把网表按原槽位重建后 `load` 再 `import_state`；这条退路要保证槽位布局逐字节一致，代价高，首版不采用。

### 槽位、设置与版本

- 存档槽位：`save/0` 起，最多 8 个手动槽 + `save/auto`；列表经 `Storage::list` 过滤前缀，按槽号排序（`Storage` 的 `list` 已是字节序，槽号补零后即自然序）。
- 设置单独一个键 `settings`：主体是渲染的 UI blob（音量、缩放、键位、色盲模式等），main 自己的少量项（上次流速、上次地图预设）作为 `SaveSettings` / `LoadSettings` 消息的独立字段，不混进渲染编码的 blob。
- 版本迁移：首版不做；`version` 或 `proto` 不符直接拒绝并提示（pre-alpha 策略）。
- 自动存档：每 5 分钟游戏时间写一次 `save/auto`；`export_state` 的编码在 tick 内完成，`Storage` 的写本身异步，所以只有编码占用预算。大网时把自动存档放在暂停或 1× 流速的 tick 上，并且失败（平台存储不可用）只记日志、不打断游戏。

## 消息协议（ccineud-proto）

`ccineud-proto` 只放消息与模型的**数据结构与编解码**，不含语义：main 与 render 各自把消息翻译成自己的类型。本文「世界模型」一节写的是 main 的内存形状；proto 的公开类型是它的线格式镜像——字段一一对应，对象引用一律换成 `ObjId`（见下）。两份定义由同一份字段表生成（宏或代码生成），手写两份也可以。

### 编码与分帧

- 小端、定长整数、无对齐填充；`Packet` = `u32 len | u16 kind | u16 flags | u32 seq | payload`，`len` 是 payload 字节数（不含头）。单包上限 8 MiB，超过由发送方分片（首版只有 `WorldFull` 可能接近上限，见下）。
- 字符串 = `u16 len + UTF-8`；列表 = `u32 count + 元素`；枚举 = `u8 tag + 负载`；可选值 = `u8 tag + 值`；`f32/f64` 按 IEEE-754 位模式。
- 浮点一律 finite；NaN 不编码（main 侧保证不产生，render 侧解码后按 0 处理并计一次协议警告）。
- `seq` 每方向独立单调递增，从 1 开始；渲染发现序号跳变就请求重同步（见下）。
- 编解码必须是纯函数、无分配池、可 fuzz：解码失败返回错误，不 panic，不部分应用。

### 对象编号

proto 里不出现 main 的槽位句柄，所有对象引用都是 `ObjId`：

```rust
struct ObjId(u64)                   // main 实例内自增、永不复用、不进存档
struct ObjRef { kind: ObjKind, obj: ObjId }
```

- 单值引用直接写 `ObjId`（命令里的站址、元件、导线两端……）；需要自带类型的引用用 `ObjRef`（显示分组成员、剪贴板成员等）。
- `runtime` 只在边界上翻译：出站从槽位里取 `ObjId`，入站经 `GameWorld.objects` 反查句柄；查不到就返回 `UnknownObject`。
- 渲染侧为每类对象维护自己的竞技场（普通句柄）与 `ObjId → 本地句柄` 的映射；镜像、绘制、命中测试与缓存都用本地句柄，`ObjId` 只出现在消息与索引里。
- 编号在删除后不复用，所以「渲染拿着已删除对象的编号发命令」是确定的失败，而「旧编号命中新对象」不可能发生——这正是 main 的槽位句柄不必带代计数的原因。

### 会话状态机

```mermaid
stateDiagram-v2
    [*] --> Boot
    Boot --> Menu: Welcome + Catalog
    Menu --> Running: NewWorld / LoadSlot 成功
    Running --> Menu: 返回主菜单
    Running --> Paused: SetPaused(true)
    Paused --> Running: SetPaused(false)
    Running --> Failed: 求解失败
    Failed --> Running: 编辑后重试成功
    Boot --> Fatal: 版本不符 / 致命错误
    Running --> Fatal: 不可恢复错误
```

- 两侧启动：web 上 TS 先起 Worker 的 main 实例、再起主线程 render 实例；原生上 main 在 `MainLoop::spawn` 起的后台线程。main 在第一次 `step` 发 `Welcome`；渲染第一帧发 `Ready`。
- 版本不符：main 回 `Fatal { code: ProtocolMismatch }`，渲染显示错误页并停止发命令。
- 进入 `Menu` 前 main 会先造一个默认世界（沙盒「江湾、空地起家、暂停」），这样渲染拿到的是完整世界而不是空场景；`NewWorld` 覆盖它。

### main → render

| 消息 | 时机 | 内容 |
|:--|:--|:--|
| `Welcome` | 首次 tick | 协议版本、会话号、构建号 |
| `Catalog` | 连接后一次；目录版本变化 | 元件目录、预设、端子拓扑、参数 schema、导线型号、负荷曲线、限额表、符号 id、地形图例 |
| `SessionState` | 状态变化 | `Boot/Menu/Running/Paused/Failed/Fatal` + 原因 |
| `WorldFull` | 新建/读档/重同步 | 世界全量（线格式对象、引用为 `ObjId`，含地形种子与预设）+ `world_version` |
| `WorldDelta` | 提交后 | `Vec<ModelOp>`（Add/Remove/Update，Update 带完整对象）+ `world_version` |
| `Table` | 结构变化后 | `SceneTable`（`table_version`、`world_version`、行集合） |
| `Snapshot` | ≥ 100 ms 墙钟 | `table_version`、`sim_time`、`Vec<f32>` 值 |
| `SimStatus` | 有变化时 | 流速、暂停、实际流速、游戏时间、求解状态、延迟统计 |
| `Terrain` | 响应请求 | 请求号、`ChunkKey`、LOD、地块数组 |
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
struct ModelOp { kind: ObjKind, obj: ObjId, op: Op }     // ObjKind = Site/Line/Element/Pin/Wire/Building/Bundle/SubBox
enum Op { Add, Remove, Update }                          // Add/Update 带完整对象；Remove 只带 obj
```

模型增量用完整对象而非字段补丁：对象小、增量少、应用简单，出错时整对象替换，不会出现「半更新」状态。`WorldFull` 与 `WorldDelta` 都带 `world_version`，渲染据此拒绝过期增量。

### render → main

| 消息 | 时机 | 内容 |
|:--|:--|:--|
| `Ready` | 首帧 | 协议版本 |
| `SessionCmd` | 菜单 | `NewWorld { map, start, load_level, start_hour }` / `BackToMenu` / `Quit` |
| `Cmd` | 用户编辑 | `Vec<EditCmd>`（见「编辑」） |
| `Ops` | 用户操作/时间控制 | `Vec<RuntimeOp>` |
| `TerrainRequest` | 视口变化 | 可见块与 LOD 列表（带请求号） |
| `RequestHistory` | 打开统计面板 | 曲线范围 |
| `StorageCmd` | 菜单操作 | `Save/ Load/ ListSaves/ DeleteSave/ SaveSettings/ LoadSettings` |
| `SaveUi` | 设置变化/定时 | UI blob（相机、面板、音量、键位） |
| `RequestResync` | 序号跳变/版本不符 | 期望的 `world_version` |
| `Exit` | 用户退出 | 无 |

### 渲染侧的重同步

- 渲染维护 `world_version` 与 `table_version`。`WorldDelta` 的版本必须是当前 +1；否则丢弃全部增量并 `RequestResync`。
- `Table` 版本必须与新 `Snapshot` 匹配：`Snapshot.table_version` 小于渲染手里的表版本时丢弃；大于时（先到了快照没收到表）请求重同步。
- `Snapshot` 的行数必须等于表行数；否则按「表-快照不匹配」处理。
- 重同步 = `WorldFull` + `Table` + 立即一发 `Snapshot`，随后照常。

### 消息量预算

| 消息 | 典型大小 | 频率 |
|:--|:--|:--|
| `WorldFull` | 数百 KB–3 MB | 新建/读档/重同步 |
| `WorldDelta` | 数百 B–数 KB | 每次提交 |
| `Table` | 数十–数百 KB | 结构变化 |
| `Snapshot` | 行数 × 4 B（5 万行 ≈ 200 KB） | 10 Hz |
| `Terrain` | 4 KB（32×32，LOD0） | 视口移动 |

快照是主要带宽；若将来需要压缩，可在 `Snapshot` 上加「只发变化行」的增量变体（首版不做，先保证简单）。

## 游戏规则与模式

首版只实现沙盒（与 `features.md` 一致），但世界、元件与界面从第一天起按三种模式共用：

- **开局**：`NewWorld { map, start, load_level, start_hour }`。`start` 为空地起家、种子电网、示例电网三种；种子与示例世界由 `catalog/scenario` 里的生成器搭出来（同一套命令与装配，不走特殊路径），所以它们也能被玩家拆改。
- **目标清单**：main 里一组声明式条件（如「给 1000 户居民供电」「建成一条 500 kV 线路」「连续 1 小时电压合格」），由统计值与模型事件求值，随 `Objectives` 下发；完成只记录，不强制。
- **教学**：教学脚本是渲染侧的一串卡片与高亮，判断条件用目标清单的同一套条件（main 提供状态，渲染决定何时弹下一步）。main 不做教学状态机。
- **任务/生涯**（后续）：在 `GameWorld` 外增加预算、合同、工期等层，不改变世界与仿真；预留 `Session.mode` 与存档的扩展段。

## 首版范围

与 `features.md` 的「首版包含」对齐，main 首版交付：

- 沙盒模式：两张起始地图（江湾、海湾）的确定性生成、地面覆盖编辑、三种开局（空地/种子电网/示例电网）。
- 站址与负荷区、元件库（母线、开关、变压器、发电机、无功设备、线路、负荷、接地网）、引脚与导线、显示分组、台区子框。
- 装配与仿真：站址级增量装配、10 Hz 推进、流速与暂停、负荷注入、显示表与快照、告警、统计与历史。
- 编辑：命令批、校验、撤销/重做、开关/分接头/机组/投切等运行操作。
- 存档：8 个手动槽 + 自动存档；core 世界用 `export_state` 整份保存、`World::restore` 整份还原，main 的模型与绑定表一起存；设置与渲染 UI blob 透传。
- 消息协议：本文定义的全部消息、增量与重同步、地形块按需生成。

不做（与 `features.md` 的首版排除项一致）：任务与生涯、经济与合同、保护与故障、AVR/AGC、HVDC/FACTS、新能源与储能、商业/工业负荷、站内逐台平面布置、同塔双回与 T 接、多人。

## 模块划分

```
ccineud-main/
  src/
    lib.rs
    id.rs            句柄、竞技场、`ObjId` 分配与反查、墓碑
    catalog/
      mod.rs         目录、预设索引、符号 id
      elements.rs    各元件类型的参数 schema 与端子拓扑
      conductors.rs  导线/电缆型号、单位参数、载流量
      curves.rs      居民负荷日曲线
      limits.rs      电压/频率/负载率限额、保护性常数
    model/
      mod.rs         GameWorld、版本、对象注册
      map.rs         地块块、地形生成、可建设性、覆盖编辑
      site.rs        站址、负荷区、平面布置派生、站框
      element.rs     元件实例、母线抽头、接地网
      line.rs        线路、导体、路径、杆塔
      building.rs    居民楼
      connect.rs     引脚、导线、网络推导
      bundle.rs      显示分组、子框
      params.rs      参数值
      state.rs       运行状态
    assemble/
      mod.rs         装配入口、增量维护、映射表
      device.rs      元件映射表
      net.rs         引脚并查集与节点
      binding.rs     绑定表（网络/部件 ↔ core 句柄、所有权）、校验与重映射
    sim/
      mod.rs         Simulator、会话时钟
      tick.rs        tick 顺序与预算
      load.rs        负荷注入刷新
      scene.rs       显示表与快照抽取
      metrics.rs     告警、统计、历史
    edit/
      mod.rs         命令、校验、提交
      undo.rs        撤销栈
    store/
      mod.rs         存档、槽位、设置
      codec.rs       二进制编解码
      load.rs        读档：core 世界还原、绑定校验、会话重建
    runtime.rs       MainHandler、会话状态机、消息分发
```

依赖方向：`id`、`model`、`catalog` 是底座；`assemble` 依赖 `model`/`catalog`/`core`（并产出绑定表）；`sim` 依赖 `assemble`/`catalog`/`core`；`edit` 依赖 `model`/`assemble`；`store` 依赖 `model`/`assemble`/`sim`/`core`/`proto`/`lib`；`runtime` 依赖全部。`main` 不依赖 `ccineud-render`，通过 `ccineud-proto` 解耦。

## 不变量与测试

架构层面必须守住的不变量（都可测试）：

- **领域边界**：main 不引用任何渲染/平台类型；不读写文件、线程、系统时钟；只经 `MainHandler::step` 被调用；所有出站数据经 `ccineud-proto`。
- **确定性**：同一存档 + 同一命令/操作序列 → 逐位相同的模型、网表、快照序列；装配顺序、槽位与 `ObjId` 分配、遍历顺序与刷新轮转全部可复现；哈希表不参与顺序决定。
- **句柄**：main 内部句柄不带代数、与 core 同形；删除后立即从模型里摘除，越界与空槽被拒绝。跨 crate 一律用 `ObjId`：单调递增、删除与撤销都不复用，渲染发来的已删编号解析失败而不会命中新对象；撤销后对象沿用原 `ObjId`，渲染的选择不失效。
- **引脚与网络**：网络等价关系与「按站址重建」结果一致；悬空引脚不产生 core 节点；每站网络的 `seed_pin` 稳定；地节点唯一且是偏好参考点。
- **装配**：同一模型整体装配与增量维护结果逐项一致；变压器按满秩装配，带额外未知量的元件（若将来引入）随 core 状态一起存档、不破坏绑定；不生成 `R = 0` 支路；不使用 `Dynamic`；不使用直流源列。
- **开关**：分合只产生数值级失效（core 的 `EditReport.level == Numeric`），不推进 `topoEpoch`；任意分合组合都不触发结构检查错误；分合后请求隐式欧拉窗口。
- **时间**：仿真刻恒 0.1 s；`achieved_speed` 与实际一致；暂停不推进但编辑生效；高流速下快照仍 10 Hz；求解失败时时间停住、状态不被静默推进。
- **负荷注入**：刷新在预算内、轮转覆盖所有脏负荷；注入功率符号正确（负荷取负）；低电压保护生效；`modify_element` 的失效等级恒为右端级。
- **显示表**：行与快照一一对齐；行数、单位、量代码稳定；结构变化后 `table_version` 前进；`Snapshot` 不出现 NaN/Inf。
- **告警**：id 由 `(code, 主体集合)` 决定、条件持续时不抖动；聚合规则生效（不逐栋发未取电告警）；阈值与 `features.md` 一致。
- **编辑**：命令短路时已应用部分不回滚且模型增量如实反映；撤销/重做只覆盖建造类命令；运行操作不产生撤销项。
- **存档**：往返后 core 世界、模型、绑定表、时钟与开关状态逐位一致（同一份 `core_state` 应还原出同一网表与状态）；`ObjId` 不参与存档比较，读档后重新发号且不与本次运行用过的编号重复；两次「无编辑、无推进」的保存得到相同字节；损坏的 digest/版本被拒；`World::restore` 失败或绑定表任一句柄不合法时整次读档失败、当前世界不变；配置变化（`SimConfig` 或 core 的 `Config`）导致摘要不符时被拒而不是静默迁移；读档后继续推进与存档前的同一推进序列逐位一致。
- **绑定表**：每条网络绑定与部件绑定唯一、覆盖该单位应当创建的全部节点与元件（允许空单位）；`compact` 与站址/线路增量重建之后句柄全部有效；任何已删除对象的 `ObjId` 都不会被当成新对象使用；绑定表与内存里的 `Assembly` 逐项相同。
- **消息**：编解码往返逐字节一致；非法帧不 panic；序号跳变触发重同步；增量版本不连续被拒绝；重同步后状态一致。
- **资源**：单 tick 消息处理与仿真在预算内；竞技场无泄漏（删除后槽位回到空闲链、空闲链无环且覆盖全部空槽）；`ObjId` 单调递增且不复用（跨读档也不复用）；撤销栈有上限。

测试手段：模型与装配用纯单测（构造小世界、比对网表与映射）；仿真语义用「固定小世界 + 固定操作序列」的逐位重放；存档用往返与损坏注入；消息用编解码 fuzz 与「两端对接」的空实现（无渲染时用一份桩 render 回放命令）；与 `features.md` 的验收场景对照做一条端到端脚本（建站 → 架线 → 送电 → 存档 → 读档）。

## 与其它 crate 的接口要求

| 对象 | 要求 | 现状 |
|:--|:--|:--|
| `ccineud-core` | 显式请求「隐式欧拉窗口」（`set_scheme_window`）；过渡方案用事件表触发 | 待加；过渡方案可用 |
| `ccineud-core` | `export_state` 已能整份导出网表、事件与状态；需要 `World::restore(config, blob)` 在空 World 上整体还原（含网表） | `export_state` ✅；`restore` 待加 |
| `ccineud-core` | 读显示值只用 `Snapshot` / `Layout` / `StateInfo`；不需要知道游戏对象与开关状态；`Dynamic` 变体不可存档，main 不使用 | ✅ |
| `ccineud-lib` | 只使用 main 部分：`MainLoop` / `MainConfig` / `MainCtx`（messages、storage_events、time、dt）/ `Storage` / `Outbox`；不碰 window/gfx/text/audio | ✅ 已有 |
| `ccineud-proto` | 本文「消息协议」里的消息类型与线格式对象（对象引用一律 `ObjId`）；只依赖 `std`；编解码确定性、可 fuzz | 新建 |
| `ccineud-render` | 只经 proto；不共享内存、不互相依赖；渲染侧不得假设 main 的 tick 与帧对齐 | — |

## 扩展点

- **新模式**：`Session.mode` 与存档扩展段（预算、合同、工期）；世界与仿真不变。
- **保护与故障**：在 main 侧维护继电器模型，开关动作改为命令（结构级不变）；故障用 `Source`/`Resistor` 的切换实现，事件表可用于定时投切。
- **更多元件**：目录加类型 + 映射表加一行；若需要非线性元件，先评估界面分量的规模，再决定是否引入 `Dynamic` 与对应的存档工厂。
- **同塔双回、T 接**：模型上增加「线路分支点」与共享路径，装配不变（仍是单导体链路）。
- **地图生成**：换成更复杂的地形算法时只改 `model/map`，种子与覆盖格式不变。
- **存档压缩与分片**：`core_state` 是体积主体，可在不改变语义的前提下压缩或分片；若将来启用 core 事件表，它随 blob 往返，main 不需要另存。
- **回放与录像**：命令与操作流本身就是确定性输入，按 `(存档, 输入序列)` 重放即可；命令流里的对象编号由读档时的固定发号复现，所以重放要从与录制相同的起点（同一存档、同样的会话起点）开始，不需要额外格式。
- **多人/云端**：main 是唯一权威，命令流是天然的同步单位。
