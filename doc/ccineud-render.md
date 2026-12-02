# ccineud-render 架构文档

本文是渲染与交互 crate `ccineud-render` 的架构文档。游戏逻辑、世界模型、仿真与存档见 `doc/ccineud-main.md`（下称「main 文档」）；底层库（窗口、绘制、文字、输入、音频）见 `doc/ccineud-lib.md`；计算核心见 `doc/ccineud-core.md`；crate 级分工见 `doc/implementations.md`，冲突时以后者为准。

内容（元件、线路、站址、地图物、材质、符号、参数 schema、度量与告警文本）由 main 下发的注册表定义；render 不硬编码任何内容种类，只消费 `RegistryMeta` 并把它三角化、排版、填表。

本文是初稿：页面、绘制分层、交互状态机与对 main 的依赖按此确定，实现时补出的细节记到进度文档。字号、间距与 LOD 阈值的具体数值是首版标定值，调整它们不改变本文的结构。

类型与接口声明用 Rust 式语法书写：代码块里的 `struct` / `enum` / `trait` 只示意字段、变体与方法，可见性修饰省略，`&mut self` 就是接收者。`u32`、`f32`、`String`、`Vec`、`Option<T>`、`u64` 只是占位。按仓库约定，实现不使用 `Rc`、`Arc`、`Cell`、`RefCell` 与 `unsafe`；渲染侧的共享状态只有一处所有权，缓存与索引都是普通容器。

## 定位与约束

`ccineud-render` 是窗口线程上的「前端」：它把 main 发来的世界模型、显示表与快照值变成画面与可交互的界面，把玩家的输入解释成语义命令与运行操作发回 main。它不判断电气、不推进仿真、不写存档。

- **没有游戏规则。** 电压是否越限、负载率是否超标、负荷是否取电，都由 main 判定并给出（显示表里的量与告警）；render 只决定颜色、符号、动画与文字。唯一「本地判定」是纯几何与纯界面的事：命中测试、吸附、碰撞、布局、可点击性。
- **没有电气计算。** 不做潮流、不做连通性、不推断开关后果；渲染只画 main 给的数，画不出来就不画（值为 0 或无意义时显示占位）。
- **内容由数据定义。** 元件/线路/站址/地图物的种类、参数 schema、符号与地图外观、度量单位、告警文本键都来自 `RegistryMeta`；render 里没有元件类型枚举，也没有「按类型选图」的代码。新增内容只要注册表里有数据，render 自动能画、能填表、能命中。
- **不阻塞等待 main。** 所有命令异步：本地先给即时反馈（预览、悬停、临时的开关外观），等 main 的模型增量与快照回来再校正；不等待同步回执，也不假设回执在一帧内到达。
- **只经 `ccineud-common` 通信。** 只用它的 `proto` 消息与 `registry` 类型，不启用 `content` feature（内容由 main 构造并下发）；不共享内存、不读 main 的状态、不反向调用 main 的函数；消息在帧首成批取用（`FrameCtx.messages`），帧末由 `Outbox` 投递。
- **只使用 `ccineud-lib` 的 render 部分。** `Platform`、`FrameCtx`、`Window`、`Gfx`、`Text`、`Audio`、`Event`；存档只发命令给 main，不碰 `Storage`。
- **平台资源自带。** 字体字节经 `include_bytes!` 编译进去（或由 `assets` 模块提供子集），程序化纹理与图元模板在启动时生成；符号与地图外观本身是注册表数据，不是硬编码资源。没有运行时文件、网络与平台字体。
- **不 panic。** 协议错误、失效的对象编号、缺失资源都走占位与错误页；OOM 与上下文丢失按 lib 的错误路径处理。

### 规模与预算

| 指标 | 目标 | 说明 |
|:--|:--|:--|
| 分辨率与帧率 | 1920×1080、60 fps | 低端机允许降级（隐藏细节、降 LOD），不降交互 |
| 帧预算 | 16.6 ms | 输入 1、场景 5、UI 3、提交 2、GPU 5（ms） |
| 单帧 draw | 数百次 | lib 的 `Gfx` 不合批，合批是 render 的事 |
| 单帧顶点 | 十万级四边形以内 | 超出的部分靠静态缓存与 LOD |
| 快照 | 10 Hz、数万–数十万行 | 按表索引取值，不逐行遍历 |
| 世界规模 | 数百站址、数千元件、数千负荷 | 与首版验收场景一致 |

## 分层

```mermaid
flowchart TB
    app["app<br/>Platform、FrameHandler、页面栈、会话"] --> client["client<br/>消息泵、镜像、显示表、待确认命令"]
    app --> view["view<br/>地图视图 / 单线图视图"]
    app --> ui["ui<br/>控件树、面板、对话框、表单"]
    view --> scene2d["scene2d<br/>几何、批次、缓存、LOD"]
    view --> sym["symbols<br/>符号库"]
    ui --> text["text<br/>标签与文字排版"]
    ui --> sym
    scene2d --> gfx["ccineud-lib Gfx"]
    text --> gfx
    text --> libtext["ccineud-lib Text"]
    app --> input["input<br/>事件、命中、工具、手势"]
    app --> audio["audio<br/>合成与混音"]
    app --> theme["theme<br/>配色、字体、字号"]
    client --> common["ccineud-common"]
    input --> view
    input --> ui
```

依赖方向：`theme`、`symbols`、`scene2d`、`text` 是底座；`view` 依赖它们与 `client` 的镜像；`ui` 依赖控件与主题；`input` 依赖 `view`/`ui` 的命中接口；`app` 组装全部；`client` 只依赖 `ccineud-common` 的 `proto`/`registry`（不启用 `content` feature）。

### 模块清单

| 模块 | 内容 |
|:--|:--|
| `app` | `Platform` 装配、`FrameHandler::frame`、页面栈、全局状态、帧阶段 |
| `client` | 会话状态机、消息编解码、世界镜像与编号映射、显示表、快照值、待确认命令、重同步 |
| `view` | 两个主视图、视图切换、共享相机接口 |
| `view/map` | 地形块网格、站址外观、平面布置块、线路与杆塔、地图元件与地图物、叠层 |
| `view/diagram` | 站框、符号、母线、导线走线、线路走线、标签、叠层、折叠 |
| `scene2d` | 顶点批次、变换、裁剪、缓存（静态层、地形、符号）、LOD、动画 |
| `symbols` | 符号表与状态变体（开关分合、机组、变压器接法）、端口位置 |
| `ui` | 控件树、布局、焦点、模态、滚动、虚拟化列表、表单、曲线、提示 |
| `text` | 标签布局、字号、碰撞剔除、`Text::draw_batch` 的组织；数值与单位的格式化在 `theme` |
| `input` | 事件泵、指针捕获、命中测试与空间索引、工具状态机、手势、快捷键、文本输入 |
| `audio` | 合成器、混音、事件映射、音量与暂停 |
| `theme` | 配色（电压、负载率、告警、色盲）、字体与字号、线宽、间距、数值格式化 |
| `assets` | 字体字节、程序化纹理（噪声、虚线、图标） |
| `viewstate` | 相机、选择、面板几何、图层开关、设置（可存档的 UI blob） |
| `perf` | 帧计时、缓存统计、降级策略 |

## 术语映射

| 概念 | 代码 |
|:--|:--|
| 页面 | `Page`：Boot、Menu、Game、Error |
| 主视图 | `View`：Map、Diagram |
| 相机 | `Camera`：中心、缩放、视口；两个视图各一份 |
| 世界镜像 | `Mirror`：main 世界模型（`WorldModel`）的只读副本（字段一致；本地句柄存对象，`ObjId` 只做同步与索引） |
| 对象编号 | `ObjId`：main 分配的同步编号，运行时唯一、不复用、不进存档 |
| 注册表 | `Registry`：main 下发的原型、材质、符号、度量、单位、标签与规则（表现子集），只读 |
| 原型 | `Proto`：一种元件/线路/站址/地图物的数据定义；`ProtoId` 是它的下标 |
| 度量 | `Metric`：一条可取值的量定义（单位、小数位、取值来源）；`MetricId` 是它的下标 |
| 显示表 | `Table`：行集合（对象 × 度量），由 main 下发 |
| 快照值 | `Values`：与表行对齐的 `f32` 数组，10 Hz 更新 |
| 待确认命令 | `Pending`：已发给 main 但尚未见到模型增量的编辑与操作 |
| 图形批次 | `Batch`：一次 `Gfx::draw` 的顶点与状态 |
| 静态层 | `Layer`：按对象/块缓存的顶点数组，结构或状态变化时重建 |
| 符号 | `Symbol`：由注册表的 `SymbolDef` 三角化出的矢量图元；按状态槽、详细度选变体 |
| 标签 | `Label`：世界坐标锚点 + 文本 + 优先级 + 避让结果 |
| 工具 | `Tool`：选择、移动、拉线、放置、删除等状态机 |
| 吸附 | `Snap`：网格、引脚、对齐线的候选点 |
| 主题 | `Theme`：颜色、字号、线宽 |
| UI blob | `UiBlob`：可存档的界面状态（相机、面板、设置） |

## 客户端与状态

### 会话生命周期

```rust
enum Session { Boot, WaitWelcome, Menu, Loading, Running, Failed, Error(ErrorKind) }
enum ErrorKind { ProtocolMismatch, MainExited, SaveFailed, GfxLost }
```

- 首帧：`Platform::run` 进入 `frame`，render 发 `Ready`，载入字体与程序化纹理，画加载页；收到 `Welcome` 与 `RegistryMeta` 后进入 `Menu`。主菜单没有世界：镜像为空，`WorldFull/Table/Snapshot` 不应出现，菜单交互（存档列表、新建世界、设置）立即可用。
- 开始游戏：主菜单的「新建世界」发 `SessionCmd::NewWorld`，读档发 `StorageCmd::Load`；两者都进入 `Loading`，等 `WorldFull + Table + Snapshot` 到齐（读档还有 `RestoreUi`）才进入 `Running`。加载进度由 `Busy` 驱动。
- `RegistryMeta` 可以在 `Menu` 中重发（main 内容刷新）：整体替换 `Mirror.registry` 并重建菜单的注册表派生数据；`Running` 中收到视为协议错误。`schema` 与 render 自身的解码实现不相容时进入错误页（`content` 只透传：内容由 main 构造并校验，render 不独立持有内容）。
- 退出到主菜单：游戏中菜单发 `SessionCmd::BackToMenu`；main 先写退出存档、销毁会话，再发 `SessionState::Menu`。render 收到后清空镜像、表、快照与地形缓存，回到 `Menu`；退出存档失败只提示，不阻止回主菜单。
- `Quit`/`Exit` 只在主菜单提供；游戏中不直接退出程序。
- `SessionState::CoreInvalid` 不切换 `Session`：它只置一个状态标志并显示「结构未提交」横幅，编辑与退出照常；下一次 `SessionState::Running` 清除它。
- main 退出或消息通道断开：显示错误页并提供「返回主菜单」（会重启会话，首版只能刷新页面/重开进程，视平台而定）。
- 协议错误：`Fatal` 消息或解码失败达到阈值时进入 `Error(ProtocolMismatch)`，不再发命令，只显示版本信息。

### 世界镜像

main 是唯一权威，render 保存一份只读镜像用于绘制与命中测试：

```rust
struct Mirror {
    world_version: u64,
    registry: Registry,             // 表现子集：原型（含挂点键/回路相号）、材质、地图预设与图层、符号（按 owner）、度量、规则
    map: MapMirror,                 // 种子、预设、已收到的地形块
    sites: Slab<Slot<Site>>,        // 本地竞技场；句柄是 render 自己的槽位下标
    lines: Slab<Slot<Line>>,
    elements: Slab<Slot<Element>>,  // 含居民楼、杆塔等带地图占地的元件
    props: Slab<Slot<Prop>>,        // 纯地图外观
    pins: Slab<Slot<Pin>>,
    wires: Slab<Slot<Wire>>,
    bundles: Slab<Slot<Bundle>>,
    subboxes: Slab<Slot<SubBox>>,
    objects: BTreeMap<ObjId, ObjSlot>,  // main 的同步编号 → 本地句柄
}
enum ObjSlot { Site(SiteId), Line(LineId), Element(ElementId), Prop(PropId),
               Pin(PinId), Wire(WireId), Bundle(BundleId), SubBox(SubBoxId) }
```

- 镜像只应用 `world_version == 当前 + 1` 的增量；版本不连续就丢弃增量并 `RequestResync`。
- 镜像内部用 render 自己的竞技场（`ccineud-util` 的 `Slab<Slot<T>>` 与 `Id<T>` 槽位句柄，形状与 main 文档「句柄与竞技场」相同，不带代数）；`ObjId` 只出现在消息与 `objects` 索引里。每个槽位载荷记下它对应的编号（`Slot.obj`），出站命令再把句柄换回编号。
- 入站增量分两遍应用：先按 `Add`/`Remove` 一次性分配或释放本地槽位、登记编号，再把线格式对象里的 `ObjId` 引用逐字段换成本地句柄，所以同一增量内对象互相引用时与到达顺序无关。`WorldFull` 走同一段转换，范围是整个世界。
- 选择、待确认、派生缓存的键与跨帧保存的引用一律用 `ObjId`：撤销后对象重新出现时编号不变，本地换了槽位也不影响；读档后 main 重新发号，旧编号自然失效，不需要逐个清理。单体/站框的本地展开集合也按 `ObjId` 记，读档清空。
- 镜像变化驱动派生缓存失效：站址外观、平面布置块、符号几何、导线走线、标签集合、命中索引。缓存以编号为键、按 **render 自己维护的 `rev`** 失效（每次 `Add`/`Update` 自增；main 的线格式对象没有 `rev` 字段），没变的对象不重建。
- 元件没有独立的「建筑」类型：居民楼、配电房等带地图占地的对象就是 `Element`，镜像只按 `Placement.map` 过滤出地图层要画的集合；单线图按 `Placement.diagram` 过滤。符号、图面尺寸与端口布局都由原型的 `visuals` 给出。
- 跨模块常量（地块边长 16 m、单线图 0.25 单位网格、符号基准尺寸）由 `theme`/`symbols` 提供，不散落在视图代码里。

### 显示表与快照

```rust
struct Table {
    version: u64,
    world_version: u64,
    rows: Vec<Row>,                 // 来自 main，顺序即快照顺序
    by_subject: SubjectIndex,       // 由 rows 派生的只读索引
}
struct Row { subject: Subject, metric: MetricId, idx: u16 }
struct Values { table_version: u64, sim_time: f64, data: Vec<f32> }
```

- 表到达时重建 `by_subject`：按 `Subject` 分组、组内按 `(metric, idx)` 排序，查询用二分。`Value(subject, metric, idx)` 是唯一的取数入口，越界返回 `None` 而不是 0，调用方决定占位。
- 快照与表严格对齐：`data.len() == rows.len()`；`table_version` 不匹配的帧丢弃（见 main 文档「渲染侧的重同步」）。
- 模型增量可以先于新 `Table` 到达（`finish_edits` 失败或旧表保留时）：旧表继续使用，新增对象在表里没有行时 `Value` 返回 `None`、由调用方占位；旧表中已删对象的行忽略。`Table` 迟到不触发重同步。
- 值由注册表的 `Metric` 定义决定单位与格式：`theme::format(metric, value)` 按 `unit` 与 `decimals` 负责 kV、A、MW、Mvar、%、Hz、deg、pu、Ω 的显示与小数位；单位表与小数位来自 `RegistryMeta`，不在 render 里写死。
- 旧的快照值保留一份（上一发）只用于动画的平滑（如颜色渐变）；不做仿真插值（main 已按 10 Hz 采样，见 main 文档）。

### 待确认命令

render 发出的编辑与运行操作在 main 回增量之前处于「待确认」：

```rust
struct Pending { commands: Vec<PendingCmd>, ops: Vec<PendingOp>, since: f64 }
```

- 待确认里存命令原文（对象编号与参数），不存本地句柄：增量或 `Ack` 到达时按编号对账，撤销换了槽位也仍能对上。
- **不做乐观拓扑编辑。** 新增/删除/接线只在 main 的增量到达后才出现；本地只画预览（幽灵站址、预览导线、吸附点）。这样镜像与真实世界不会分叉。
- **开关操作做乐观外观。** 点击断路器立即翻转本地 `closed` 显示并标 `pending`；增量到达后用 main 的状态覆盖；若 2 s 内没有增量或状态不符，回退并提示「同步中」。
- 待确认超时（2 s）或 `Ack` 缺失时，显示同步提示并 `RequestResync`；不做重发（命令不幂等，重发会重复建对象）。

### 错误与重同步

| 情况 | 处理 |
|:--|:--|
| 增量版本跳号 | 丢弃增量、`RequestResync`、冻结编辑直到 `WorldFull` |
| `Snapshot.table_version` 与手里的表版本不一致 | 小于手里的表版本就丢弃这一帧；大于则请求重同步（表丢失） |
| `WorldFull` 后缺 `Table` | 画世界但不画量（电压/颜色用灰），等表 |
| main 报 `Fatal` | 错误页，停止发消息 |
| main 报 `CoreInvalid`（`finish_edits` 被拒） | 顶栏橙色横幅「结构未提交：<code>」，禁用存档入口，编辑照常；下一次成功提交后自动清除 |
| 存档失败 | 对话框内显示错误码，不退出（`EditsPending` 时提示「先修复结构」） |
| 编号在镜像里找不到（对象已删，或撤销的重建增量未到） | 待确认里剔除该条；选择与缓存只记编号，编号随增量回来即恢复；超过 2 s 仍缺则 `RequestResync` |

## 坐标与相机

### 地图

地图用固定视角的正交投影（`features.md`：45° 方位、约 30° 俯角、不透视、不旋转）：

- 世界坐标：地块坐标 $(x, y)$ 连续到米，地面为 $z = 0$；地形块按 32×32 地块切分。
- 固定基向量（正交）：屏幕右 $= (\cos45^\circ, -\sin45^\circ, 0)$，屏幕下 $= (\sin45^\circ\sin30^\circ, \sin45^\circ\sin30^\circ, -\cos30^\circ)$；即

$$\begin{aligned} s_x &= \frac{\sqrt2}{2}(x - y),\\ s_y &= \frac{\sqrt2}{2}\sin30^\circ (x + y) - \cos30^\circ z .\end{aligned}$$

于是 $+x$ 朝右下、$+y$ 朝左下、$+z$ 朝上，符合「工程鸟瞰」的读图习惯。
- 相机只有平移与缩放：`Camera { center: (f64, f64), zoom: f32 }`，`zoom` 是「每地块多少物理像素」。滚轮以光标为中心缩放：先求光标下的世界点，改 `zoom` 后再把该点移回光标。缩放范围按 LOD 表钳制。
- 投影矩阵 = `Mat4x4f::pixel_projection(w, h) × T(屏幕中心) × S(zoom) × Iso`；`Iso` 是上面的固定基。因为不旋转也不俯仰，`Iso` 是常量，缩放只进矩阵，几何不重建。
- 顶点以相机相对坐标提交（`f32` 精度），见 lib 文档的「相机是 render 的」。

### 单线图

单线图是纯正交 2D：

- 世界单位：1 单位 ≈ 1 m 的图面长度，坐标按 0.25 单位网格存储为 `i32`（`DiagramPos`，main 文档「世界模型」）。
- 相机 `{ center, zoom: 每单位多少物理像素 }`，只平移缩放，不旋转。
- 站框、符号、引脚都由 `DiagramPos` 换算成单位坐标；线宽按屏幕像素给（不随缩放变粗），符号尺寸按 LOD 微调（端子级展开时放大）。

### 相机与视图状态

- 两个视图各一份相机，切换视图保留各自位置；`F` 适应选中对象/全图，`Shift+F` 回上一个视图（每视图一个栈，深度 16）。
- 相机与视图状态进 `UiBlob`（见「设置与存档」），读档后恢复；不进入 main 的模型。
- 相机移动是纯界面操作，不触发 main 的任何消息（除非需要新的地形块）。

### LOD

| 视图 | 级别 | 触发（物理像素/单位） | 内容 |
|:--|:--|:--|:--|
| 地图 | 远景 | zoom < 2 px/地块 | 地形色块、城镇轮廓、站址色块、主干线路、电压标签 |
| 地图 | 区域 | 2–8 | 站址轮廓、站名、容量/负荷、线路路径、杆塔点、主要建筑 |
| 地图 | 站内 | 8–32 | 平面布置块、开关场行列、主变、道路、间隔 |
| 地图 | 间隔 | > 32 | 断路器状态、设备标签、接地符号、端子电压 |
| 单线图 | 全网 | < 6 px/单位 | 站框摘要卡片、站间线路、电压、告警 |
| 单线图 | 站级 | 6–24 | 站框标题、母线、主变、进出线间隔、主要设备 |
| 单线图 | 间隔级 | 24–64 | 开关、端子、线路端子、标签 |
| 单线图 | 端子级 | > 64 | 端子名、导体编号、测量值、逐导体接线 |

LOD 只影响显示与命中精度，不改变模型；切换阈值带 10% 迟滞，避免在边界抖动。低于「全网」阈值时站框折叠成摘要卡片，卡片内容来自镜像与显示表。

## 两个主视图

### 地图视图

内容自上而下：

1. **地形层**：地块网格。每个地形块由 main 的 `Terrain` 消息解码成 `TerrainChunk`（材质、高程、变体）与该块的生成装饰数组（`ProtoId`/地块/变体）。main 固定下发 LOD0，LOD1 由 render 抽稀成 4×4 合并。颜色与图案来自注册表的材质外观；没有「地形类型」枚举。生成装饰只是地形装饰，不是 `Prop` 对象，不可选中。
2. **土地利用与道路**：同一批顶点里用材质颜色与图案表达；路面、水面、桥、保护区都是带不同属性位的材质，不是单独图层。
3. **站址层**：占地轮廓（围墙/街区）、平面布置块（开关场分区、主变、主控楼、冷却塔、烟囱、道路）、电压标签、告警徽标。平面布置块来自镜像的 `Site.plan`，render 只按原型的地图外观做拉伸与配色。
4. **线路层**：按 `ccineud-common::registry::line_geometry` 给出的折线与各点高度画悬链线：架空线在相邻挂点之间按弧垂弯曲、端点抬到挂点高度（高度来自元件载荷的 `RoutePort.height`），弧垂比例取自导线型号数据表；电缆画暗色折线。按电压配色；三相线路按显示分组只画一条并标「3×型号」，展开后画三条。杆塔本身不属于线路层，由下一层按原型地图外观绘制。
5. **地图元件层**：所有 `Placement.map` 有值的元件（居民楼、杆塔、户外设备等）按原型的 `MapShape` 画轮廓/挤出体/广告牌；玩家放置的纯装饰走 `Prop`，画法相同但没有端口与电气状态。`ServedPct` 低时负荷元件变暗并画「未取电」图标。缩放足够近时，站内的开关类元件可点击分合（近景命中，直接发 `SetState`）。
6. **叠加层**：端口电压着色、潮流方向箭头、负载率条、告警轮廓。
7. **标签层**：站名、电压、容量/负荷、线路名与回路相数（`Bundle` 成员数）；按缩放分级与碰撞剔除。
8. **交互层**：悬停高亮、选择框、放置预览、编辑手柄（旋转、扩地）、框选矩形。

绘制顺序即覆盖顺序（lib 无 z 序，只有提交顺序）；不透明几何在前，文字与徽标在后。

### 单线图视图

1. **画布层**：背景网格（可关）、台区子框、站框底与标题栏。
2. **站内层**：所有 `Placement.diagram` 有值的元件，按原型 `visuals` 里的符号、端口布局与图面尺寸绘制；符号变体由状态槽（开关分合、机组运行、接法展开）与 LOD 选出。`Placement.diagram` 为空的元件按原型尺寸自动放进站框/子框的空位。母线在对象身份上仍是 `Element`（无电气原语、每导体一个网络），只是绘制上归入结构层；导线、抽头才是连接对象。
3. **站间层**：站框之间的线路（细线 + 名称/电压/长度/相数）、线路端子在站框边缘的符号。
4. **连线层**：站内的理想导线（折线，水平/垂直优先，必要时 45° 斜段）；连接处画实心节点；交叉不连接。引脚按接线状态画实心/空心（未接线是空心 + 告警徽标），线路端子在站框边缘用箭头/端子符号表示「这条线路进入本站」。
5. **叠加层**：电压着色、潮流箭头、负载率、告警徽标、测量标签、选中高亮、端子热点。
6. **标签层**：站框标题、元件标签、端子名、测量值；按 LOD 显示。

站框折叠：低于阈值时只画摘要卡片（站名、电压、装机/负荷、进出线数、告警），展开后画内部。台区子框是布局分组，画法是一圈浅色边框与标题，不影响电气。

站框与元件都可在画布上拖动，站框还能改尺寸并互相吸附对齐（阈值 4 像素）：拖动站框发 `MoveDiagram`（只改 `frame.pos`），改尺寸发 `SetSiteFrame`（`frame.pos + frame.size`，进撤销栈）。双击线路、母线、开关或站框切换单线/逐条线路显示：属于 `Bundle` 的发 `SetBundleExpanded`，不属于任何 bundle 的单体与站框是 render 本地显示状态（按 `ObjId` 记，读档清空），展开只影响画面。

### 视图切换与联动

- `Tab` 在地图与单线图之间切换；切换时把当前选择带过去：地图上选中的站址在单线图里聚焦对应站框并高亮；反之亦然（选择状态是 render 本地的，两个视图共享）。
- 告警定位、事件日志条目、目标清单条目都可以要求「聚焦某个对象」：根据对象类型选视图并移动相机（`view::focus(subject)`）。
- 双击站址进入单线图并聚焦该站框；双击线路在单线图里选中该回路的两个站框。

## 绘制系统

### 批次与状态

`Gfx` 每次 `draw` 是一次状态切换 + 一次顶点上传，所以 render 用「批次」组织：

```rust
struct Batch {
    transform: Mat4x4f,
    clip: Option<Rect>,
    texture: Option<TextureId>,
    blend: Blend,
    depth: DepthMode,
    vertices: Vec<Vertex>,      // 预分配、复用
}
struct BatchList { batches: Vec<Batch>, scratch: Vec<Vertex> }
```

- 合批键 = `(texture, blend, depth, clip, transform)`；同键的几何合并。地形、站址、线路、符号、导线各有一到数个批次；一帧的 draw 数控制在数百。
- 顶点以相机相对坐标 + 视图投影矩阵提交，避免 $f32$ 大坐标精度问题。
- 静态层（地形块、站址外观、站框符号、导线走线）缓存在 CPU 顶点数组里，按 render 自维护的 `rev` 重建；每帧只做可见性剔除与拷贝，不重新三角化。
- 可选离屏缓存：相机静止（> 200 ms 无移动）时把当前地图静态层渲染到一张 `target` 纹理，平移时直接贴图，缩放或结构变化时失效。是否启用由 `perf` 按帧时间决定。
- 深度：地图的 3D 拉伸块用 `DepthMode::TestWrite` 排序无关遮挡；符号、文字、叠加层用 `Off`（画家顺序）。半透明一律按提交顺序，不依赖深度排序。

### 符号库

符号是注册表里的数据，render 只负责三角化与选变体：

```rust
struct Symbol {
    id: SymbolId,
    owner: ProtoId,                 // 符号属于哪个原型；状态槽按它解析
    anchor: (i16, i16),
    variants: Vec<SymbolTemplate>,  // 注册表的变体，已三角化
    ports: Vec<PortGeom>,           // 单位坐标，转成引脚屏幕位置与拉线起点
    bounds: Rect,
}
struct SymbolTemplate { key: SymbolVariantKey, geometry: Vec<Path>, bounds: Rect }
struct PortGeom { pos: (f32, f32), dir: Dir }
enum SymbolVariantKey { Always, State { slot: u16, value: StateValue }, Detail(DetailLevel) }
```

- `RegistryMeta.symbols` 给出 `SymbolDef`（带 `owner` 原型键）：`Polyline` / `Polygon` / `Circle` / `Arc` / `Rect` / `Group` 六种矢量图元，颜色用 `Solid` / `Theme(槽位)` / `ByVoltage` / `ByState` / `Hatch`。render 在注册表到达时把每个变体展开成三角形模板并缓存；形状本身不参与每帧构建。
- **变体由数据选择**：`when` 可以引用 owner 原型的状态槽（开关分合、机组运行、接法展开）或 `Detail(Full|Compact|Glyph)`；匹配顺序按注册表声明顺序，首个命中生效。render 没有 `SymbolState` 枚举，也不按元件类型分支。
- 符号 id 来自原型的 `visuals`；`symbols` 维护 `(ProtoId, SymbolId) -> Symbol`（同一 `SymbolId` 在不同 owner 下含义不同，不能混用），未知组合画占位方块并记一次日志（便于发现注册表与渲染实现不同步）。
- **图面尺寸也来自数据**：原型的 `visuals` 给出默认占位矩形与端口布局，自动布局与命中框都用它；引脚位置仍以镜像的 `Pin.frame` 为准（创建时取自端口布局，之后可拖动），端口相对位置只用于绘制调试标记。
- **地图外观**：同一份注册表里的 `MapShape` 用轮廓 + 挤出高度 + 屋顶/墙面颜色 + `Extrude`/`Cylinder`/`Cone`/`Billboard` 组合表达；没有「建筑类型」分支，居民楼与烟囱都是数据。
- 符号尺寸按 LOD：间隔级放宽以便点选，端子级再放大并显示导体编号；具体倍率是 `theme` 的首版标定值，不进入内容契约。

### 文字与标签

- 文字统一用 lib 的 `Text`：字体字节内置（中文主字体子集 + 数字符号集），字号按 `scale_factor` 取整到物理像素，颜色进顶点色。
- 标签是「世界锚点 + 文本 + 优先级 + 样式」：

```rust
struct Label {
    anchor: Anchor,          // 世界/图面坐标 + 偏移
    text: String,            // 每帧生成（数值会变）
    style: LabelStyle,       // 字号、颜色、背景胶囊
    priority: u8,            // 站名 > 电压 > 测量值 > 提示
    collision: Collision,    // 参与屏幕网格避让
}
```

- 每帧收集可见对象的标签，按优先级排序后放进屏幕网格做避让；放不下的跳过（远景时只留站名与电压）。避让在文字排版之前做，避免 `Text` 反复测量；测过的文本宽度缓存 `(文本, 字号)`。
- 标签文本每帧重新格式化（数值在变），宽度缓存因此命中率有限；测量值与单位用固定宽度格式减少抖动。数字用等宽样式。
- 文字批次按 `(图集页, clip)` 由 `Text::draw_batch` 合并；滚动列表与日志用 `TextRun.clip` 裁剪。

### 颜色与主题

- 标称电压配色（`features.md`）：500 kV 紫、220 kV 红、110 kV 橙、35 kV 黄、10 kV 绿、0.4 kV 蓝；这张表来自注册表，未列出的电压用中性色或按色相自动分配。颜色不是唯一信息：线宽、标签、图例同时表达。
- 负载率：绿 < 80%，黄 80–100%，红 > 100%；端口电压接近零：灰；未取电负荷：暗色 + 图标。
- 告警：错误红、警告黄、信息蓝灰；徽标用图形（三角/圆）而不只靠颜色；色盲模式换成图案与线型（虚线密度、点线）。
- 主题是数据：`Theme` 里是颜色表、字号表、线宽与间距；深浅两套「图纸」风格（单线图默认浅色）。主题切换不重建几何（颜色在顶点色里，切主题时重建缓存一次）。

### 动画

动画全部由 render 自己按 `FrameCtx.time` 驱动，不进入 main：

- **潮流**：沿线路与导线布置移动虚线段，速度 ∝ $|P|$，方向 ∝ 符号；虚线相位 = `(time · speed) mod 周期`，每帧重建这部分顶点（数量有限）。
- **开关动作**：刀闸 0.15 s 的旋转过渡；断路器方块 0.1 s 的颜色闪变。
- **告警脉冲**：徽标外圈呼吸（正弦缩放），周期 1.2 s；错误级别常亮。
- **机组转子**：地图上发电站的转子指示按 `SpeedPu` 旋转。
- **负载率条**：数值缓动到目标（0.2 s），避免快照跳变。

暂停、失焦时不推进动画（或推进到最慢），避免「游戏暂停但画面在动」的错觉：暂停时潮流停止、转子停转、告警仍呼吸。

### 帧阶段

```
frame(ctx):
  1. 输入：ctx.events → input 队列；指针捕获与窗口焦点
  2. 消息：ctx.messages 解码、应用增量/表/快照/告警/状态；更新会话状态机
  3. 本地状态：待确认超时、动画时钟、悬停与选择校验
  4. 布局：ui 重新布局（脏时）、视图相机更新（平滑/惯性）
  5. 场景构建：按 LOD 与视口剔除，填充批次与标签
  6. 绘制：背景 → 视图 → 叠层 → 面板 → 文字批次 → 模态
  7. 音频：按事件与状态推 PCM
  8. 出站：编码命令与请求，push 到 ctx.outbox（帧末由 lib 投递）
  9. perf：统计帧时间与 draw/顶点数，必要时降级
```

## 交互

### 事件与指针

- `FrameCtx.events` 已在帧首取定；render 在 `input` 里把平台事件规范成内部事件（`UiEvent`），再分派给模态、面板、视图、工具。
- 指针：按下即捕获（lib 的 `Pointer` 语义），拖动出窗口仍收到移动；`PointerPhase::Cancel` 取消当前手势。触摸与鼠标走同一套逻辑，`PointerSource` 只影响提示与手势（触摸默认平移、双指缩放）。
- 键盘：物理位置键（`KeyW` 等）走快捷键表；文本输入走 `Event::Text`/`Event::Ime`，仅在文本框激活时。
- 窗口失焦：暂停音频、取消悬停、保持手势（若指针已捕获）。

### 命中测试

每个视图维护一份空间索引，结构增量或对象移动时局部更新：

```rust
struct HitIndex { cell: f32, cells: BTreeMap<(i32, i32), Vec<HitEntry>> }
enum HitEntry { Site(SiteId), Element(ElementId), Line(LineId), Pin(PinId),
                Wire(WireId), Prop(PropId), SubBox(SubBoxId) }
```

- 地图：单元 8 地块；查询给世界矩形；结果按图层优先级与屏幕距离排序（站点轮廓先于线路，杆塔点先于线）。
- 单线图：单元 8 单位；引脚与端子有最小命中半径（8 屏幕像素），缩放越小命中半径按屏幕像素算，保证任何缩放都能点中。
- 命中顺序：模态/面板（屏幕坐标）→ 工具手柄 → 引脚/端子 → 符号/元件 → 导线/线路 → 空。每层都有明确的「命中即停」规则，避免点穿。
- 命中结果每帧最多算一次（悬停用上一帧的指针位置；拖拽时用捕获的指针）。

### 工具与手势

```rust
enum Tool {
    Select,
    Pan,
    Place { proto: ProtoId, preset: u16 },
    DrawLine { proto: ProtoId, conductor: ConductorType, tower: Option<ProtoId> },
    DrawWire,
    PaintTiles { material: MaterialId },     // 铺地，发 SetMapEdit
    EraseDecor,                              // 拆房，发 SetMapEdit
    MoveSelection, RotateSelection, Delete, FrameSubBox,
}
```

工具只带原型与预设，不带「站址/元件/建筑」的类型分支：放置站址、杆塔等站外结构、元件、地图物都走 `Place`，线路走 `DrawLine`；角色与默认放置位置由原型决定。

- **选择**：单击选中，`Shift` 加选，空白拖拽框选；`Esc` 清空/取消工具；双击聚焦。
- **移动**：拖拽对象，吸附见下；多选整体移动；站址移动时其元件与线路端点跟随（main 侧一并提交）。地图占地与单线图位置是两条命令（`MoveMap` / `MoveDiagram`）；单线图里改站框尺寸发 `SetSiteFrame`。
- **拉线**：从引脚/端子按下拖动，预览一条导线（吸附到最近的引脚，显示连接点），松开提交 `AddWire`；本地只放行同站引脚，或一端为落在本站的线路端引脚，跨站预览直接变红（main 仍会返回 `CrossSiteWire`）。`Esc` 取消。从站框边缘拖出则按 `DrawLine` 处理（先选原型、导线型号与自动立塔的塔型；三相工具一次画三条并成组）。架空线工具按档距沿路径先用 `Place` 放置杆塔元件，再把「塔的编号 + 挂点下标」写进 `DrawLine`/`SetLineRoute` 的 `route`；挂点取自塔型声明（`RegistryMeta` 给出键/文本键/回路相号，元件载荷给出解析后的几何），工具挑选本线路尚未使用的挂点并高亮预览；三相工具只放一次塔，三条线路共用，各自挂到三个相挂点上。电缆的 `tower = None`、`route` 只有 `Waypoint`。
- **放置**：从建造面板选原型与预设后进入放置工具，幽灵预览跟随光标，按住 `R` 旋转；幽灵尺寸来自原型的图面/占地数据。放置合法性用 `ccineud-common` 的 `mapgen::eval_predicate` 在本地求值（与 main 是同一份实现，不是复制），不合法时幽灵变红并禁止提交；main 仍是权威校验。线路悬链线的弧垂比例也来自导线型号数据表，与 main 同源。
- **地形编辑**：`PaintTiles` 拖拽刷材质、`EraseDecor` 点选删除生成装饰，松手编码成一条 `SetMapEdit { chunk, edit }`；本地只显示笔刷预览，覆盖结果以 main 的 `Terrain` 重发为准。
- **删除**：`Delete` 删除选择；删除站址会连带其内容，二次确认（模态）。
- **相机**：中键/`Alt` 拖动平移；滚轮缩放；触摸单指平移、双指缩放；`F` 适应。
- **右键**：上下文菜单（删除、复制、旋转、查看参数、查看诊断）；菜单项按对象类型过滤，不可用的项置灰。
- **文本输入**：改名与参数表单进入编辑模式，调 `Window::set_ime_active(true, caret)`；候选窗定位用 `Text::caret_rect` 算出的矩形。

### 吸附与预览

- 网格吸附（`G` 开关）：单线图 0.25 单位；地图地块。
- 引脚吸附：拖拽导线/元件时，10 屏幕像素内的引脚优先吸附，并画出连接高亮。
- 对齐辅助：移动时显示与其他站框/元件的边、中线对齐线（阈值 4 像素），松开后不保留。
- 预览只画不提交：站址幽灵显示占地与可建设性；导线预览显示路径与将生成的引脚；放置元件显示符号与端口。

### 快捷键

| 键 | 行为 |
|:--|:--|
| `Tab` | 切换地图/单线图 |
| `空格` | 暂停/继续 |
| `1/2/3/4` | 流速 1×/10×/60×/600×（与 `features.md` 一致） |
| `Esc` | 取消工具/选择/模态 |
| `Delete` | 删除选择 |
| `Ctrl+Z` / `Ctrl+Y` | 撤销/重做 |
| `G` | 网格吸附 |
| `F` | 适应选中/全图 |
| `Ctrl+S` | 游戏中存档对话框 |
| `Ctrl+O` | 主菜单读档对话框 |
| `Ctrl+Shift+S` | 另存 |
| `Shift+Tab` | 反向遍历焦点（焦点在面板内时优先面板） |
| `?` | 快捷键表 |

快捷键可在设置里改，映射存 `UiBlob`。

## 界面

### 页面与覆盖层

- `Page::{Boot, Menu, Game, Error}` 是整页；主菜单提供新世界、打开存档、删除存档、设置与退出；`Game` 内叠加层只有设置、存档、统计、术语表、教学卡、确认框与「退出到主菜单」，不提供新建/读档。
- 叠加层是模态或非模态：模态置灰背景并独占输入；非模态（统计、术语表）可移动、不挡住主要操作。
- 页面栈：`Vec<Layer>`，每层有 `id`、`opaque`、`dismiss_on_esc`；焦点在栈顶模态。

### 常驻布局

```
┌──────────────────────────────────────────────────────────────┐
│ 顶栏：模式 · 时间 · 流速 · 频率 · 总发/总荷 · 告警数 · 视图 · 菜单 │
├──────────┬────────────────────────────────────┬──────────────┤
│ 建造面板 │                                    │   检查器      │
│          │              主视图                 │              │
│          │                                    │              │
├──────────┴────────────────────────────────────┴──────────────┤
│ 事件日志与告警列表（可折叠）                                    │
└──────────────────────────────────────────────────────────────┘
```

- 顶栏数据来自 `SimStatus` 与 `Stats`；流速按钮直接发 `SetSpeed`/`SetPaused`。游戏内菜单有沙盒设置（负荷水平、目标清单、术语表、快捷键表）、存档入口与「退出到主菜单」；新建世界与打开存档属于主菜单。新建世界对话框收集地图、开局、负荷水平与起始时刻，把起始时刻换算成 0..86400 秒后编码成 `SessionCmd::NewWorld { map, start, load_level, start_of_day }`；主菜单打开存档发 `StorageCmd::Load`。
- 左侧建造面板按视图切换内容：地图列出来自注册表的站址、线路与带地图占地的原型，单线图列出站内元件原型；分组与顺序由 `RegistryMeta` 里的角色、标签与 `panel_group` 决定，图标来自 `symbols`。没有硬编码的「母线/开关/变压器」清单。
- 右侧检查器按选择显示：单对象显示原型参数、状态槽、度量与可执行操作；多选显示批量操作（改参数、删除、成组）。表单由原型的 `params` 与 `states` 生成（见「表单」）。
- 底部日志与告警：告警按级别与时间，点击定位；日志是 main 推来的事件条目（操作、编辑、诊断）。界面事件也由 main 记录，保证存档与回放一致，render 不维护自己的日志。
- 地图视图右下角：区域导航与图层开关；单线图右下角：缩放条、适应视图/选中对象、站框列表。

### 控件树

render 自带一套最小控件（lib 不提供）：

```rust
enum Widget {
    Panel { layout: Layout, children: Vec<WidgetId> },
    Label { text: String },
    Button { label: String, action: ActionId, enabled: bool },
    Toggle { on: bool, action: ActionId },
    Slider { value: f32, range: (f32, f32), step: f32, action: ActionId },
    TextField { text: String, caret: usize, selection: Range<usize> },
    Dropdown { options: Vec<String>, selected: u16 },
    List { items: Vec<ListItem>, scroll: f32, virtualized: bool },
    Table { columns: Vec<Column>, rows: Vec<RowData>, scroll: f32 },
    Tabs { tabs: Vec<Tab>, active: u16 },
    Chart { series: Vec<Series>, range: (f64, f64) },
    Modal { title: String, body: Vec<WidgetId>, buttons: Vec<ButtonId> },
    Tooltip { text: String, anchor: ScreenPos },
}
```

- 布局：每帧只对脏的子树做「测量 + 排布」；尺寸、间距、内边距来自 `Theme`。面板可以拖拽改宽、折叠。
- 焦点与键盘导航：控件树维护焦点链，`Tab` 在可聚焦控件间移动；模态独占焦点；`Esc` 关闭最上层可关闭的层。
- 滚动：列表与表格虚拟化（只画可见行），滚动惯性 0.2 s；滚动条可拖。
- 输入框：单行/多行、选择、复制粘贴；lib 没有系统剪贴板，首版用 render 自己的内部剪贴板，跨进程剪贴板列为扩展点。
- 所有控件绘制都走三角形与纹理（`Theme` 的圆角用九宫格切片或程序化生成），不依赖系统控件。

### 表单

检查器与「新建元件」对话框共用一套 schema 驱动的表单：

- 字段顺序、标签、单位、范围、步长、枚举项来自原型的 `params` schema；render 按类型选控件（实数 → 滑块 + 数字输入；整数 → 数字输入；枚举/数据表 → 下拉；布尔 → 开关；文本 → 输入框）。
- 状态槽同样由 schema 生成控件：布尔 → 开关（分/合、投/退），整数 → 档位选择（分接头），实数 → 数值输入（出力、励磁）。状态操作发 `SetState`，不进撤销栈；参数操作发 `SetParams`，进撤销栈，两者在界面上分区显示。
- 本地校验只做「明显输入错误」（空、越界、非法数字），并显示 schema 的提示；**权威校验在 main**，被拒时在字段旁显示错误码对应的文本。
- 参数表单提交是 `SetParams`（整份 ParamSet），不做字段级命令，保证批量与撤销一致。
- 表单里的单位换算（kV、MW、Mvar、kA、Ω、km）在 render 做，提交前换回内部单位（main 的 `ParamValue` 是内部单位）。

### 表格、曲线与提示

- 告警列表与日志用虚拟化表格：时间、级别、主体、消息；点击定位，`Shift` 多选可「全部静音/只看错误」。
- 统计曲线用 `Chart` 控件：打开面板时发 `RequestHistory`，main 的 `History` 回数据，render 画折线与坐标；时间轴是仿真时间，范围 10 分钟起，可缩放。
- 悬停提示：对象摘要（名称、电压、关键量、告警）、控件说明、快捷键；延迟 400 ms 出现，跟随指针并避开屏幕边缘。

### 教学与目标

- 教学目标清单来自 main 的 `Objectives`；render 只负责显示（顶栏徽章、清单面板）。
- 教学卡是叠加层：标题、正文、图示（用符号与截图式的示意图）、「下一步/跳过」；触发条件来自 main 的目标状态与 render 的操作事件（例如「第一次连线」由 render 记录，作为本地触发条件，不进存档）。
- 高亮：在对应对象周围画脉冲光圈或箭头；对象可能不可见（在其他站址），点「定位」跳转。

## 声音

lib 只提供 PCM 输出，render 自带合成器：

- 合成：正弦/锯齿振荡器、白噪声、包络（ADSR）与单极低通；不用采样文件。
- 事件映射：状态槽变化按原型 `visuals.audio` 引用的声音键发声（首版内容包给开关类、分接头、机组、投切各配一种），加上告警（三级不同音高）、放置/拆除（短促点击）、错误（下行两音）。合成器是封闭集合，内容只引用声音键，不写合成代码。
- 环境音：按视图给一层极低音量的底噪（地图风声、单线图静默），可关。
- 混音：按事件同时发声数限幅（最多 8 个并发），总音量与分类音量在设置里；暂停/失焦 `Audio::set_paused(true)`。
- 声音只做辅助：所有信息在界面上有对应（`features.md`）。

## 与 main 的同步

### 消息处理

- 帧首把 `FrameCtx.messages` 按顺序解码：`Welcome/RegistryMeta/SessionState/WorldFull/WorldDelta/Table/Snapshot/SimStatus/Terrain/Diag/Alarms/Stats/History/Log/Objectives/Storage/RestoreUi/Busy/Ack/Fatal`。新 `Table` 必须先于使用它的 `Snapshot` 到达；旧表期间快照照常（见「显示表与快照」）。`Diag` 直接并入事件日志（渲染不重复判定），可见的告警由 `Alarms` 维护。
- `RegistryMeta` 只带表现子集（原型、材质、**地图预设与图层**、符号、度量、单位、标签、规则文本键）；电气构建计划与表达式不进入消息。注册表到达后三角化全部符号与材质外观，之后的镜像、放置预览与表都按 `ProtoId`/`MetricId`/`MapPresetId` 解释。`Menu` 中收到新的 `RegistryMeta` 时整体替换并重建菜单内容；`Running` 中收到按协议错误处理。
- 启动顺序：`Ready` 之后立刻发 `LoadSettings`，拿到 `SettingsResult` 再应用 UI 缩放、音量与键位。主菜单没有世界消息；`NewWorld`/`Load` 后的世界消息在 `Loading` 中缓存，等 `WorldFull + Table + Snapshot`（读档还有 `RestoreUi`）到齐再切到 `Running`。
- 解码失败：计一次协议错误；连续 3 次或单帧超阈值 → 错误页。
- `WorldFull` 触发镜像整体替换、编号索引重建、派生缓存全清、地形缓存保留（种子不变时复用）、选择按编号重新校验（读档后编号全部换新，等于清空）。
- `Snapshot` 只写 `Values` 缓冲，不做布局工作；视图在构建时读值。
- `Alarms` 是增量：新增/更新/删除；render 维护告警 id → 条目的表，列表按级别排序。

### 编辑闭环

1. 用户动作 → 本地校验（几何、地块、端子存在、导线同站、站框尺寸）→ 组 `Cmd` 批 → 入 `outbox`、记 `Pending`；画预览/乐观外观。
2. main 回 `Ack`（失败带 `cmd_index` 与错误码）+ `WorldDelta`。
3. 失败：把对应预览撤掉、在检查器或浮层显示错误、保留其他已成功部分（main 不回滚）。
4. 成功：增量应用，新对象若被命令「选中」则由 `Ack` 里的新对象编号选中（例如刚放置的元件）。
5. 撤销/重做同样走 `Cmd`（`Undo`/`Redo`），结果以增量回来；render 不做本地撤销栈。

### 时间与仿真状态

- 顶栏时间 = main 的 `game_time`，本地只按 `SimStatus` 显示，不用墙钟推算，避免漂移。
- 流速与暂停显示 `SimStatus` 的 `speed`/`paused`；`achieved_speed` 与设定不符时在流速旁标「（实际 x×）」，超过 1 s 才提示一次。
- 求解失败：顶栏红色横幅「求解失败：<code>」，提供「查看诊断」「定位元件」；失败期间编辑照常，成功提交后 main 自动重试。
- 结构未提交（`CoreInvalid`）：顶栏橙色横幅「结构未提交：<code>」，禁用存档入口并提示「先修复结构」；编辑照常，下一次成功提交后自动清除。它与「求解失败」是两种状态，文案与颜色区分开。

## 设置与存档

- render 的 `UiBlob` 是可序列化的字节块，由 `viewstate` 编码：

```rust
struct ViewCam { camera: Camera, stack: Vec<Camera> }   // 16 深的视图栈

struct UiBlob {
    version: u16,
    view: View,                       // 当前主视图
    views: [ViewCam; 2],              // 两个视图各自的相机 + 视图栈（深度 16）
    panels: PanelLayout,              // 宽度、折叠、分栏
    layers: LayerToggles,             // 地图/单线图图层开关
    ui_scale: f32, font_scale: f32,
    colorblind: bool, theme: ThemeKind,
    audio: AudioSettings,             // 总音量、分类音量、静音
    keymap: KeyMap,
    tutorial: TutorialUiState,
}
```

- `UiBlob` 不存选择：`ObjId` 只在运行时有效，读档后重新发号，恢复旧编号没有意义；`RestoreUi` 之后选择为空。单体与站框的本地展开集合也不进 `UiBlob`，读档清空。
- 设置同步发 `SaveUi(blob)`：进入世界、存档、退出到主菜单前各发一次，平时节流到最多每 2 s 一次；main 把它写进 `settings` 键。main 自己的设置项（上次流速、上次地图预设、默认仿真配置）由 main 写进同一个键，不在 `UiBlob` 里。
- 存档发 `StorageCmd::Save { slot, ui_blob }`（仅 `Running`），把 UI 状态与 main 的内容一起存；主菜单读档成功后 main 回 `RestoreUi(blob)`，render 恢复相机与面板。
- 退出到主菜单：先发一次 `SaveUi`，再发 `SessionCmd::BackToMenu`；main 负责写退出存档并销毁会话，render 收到 `SessionState::Menu` 后清空镜像。
- 没有独立的渲染侧文件；所有持久化都经 main 的 `Storage`。

## 性能

- 帧时间分配（1080p、验收规模，目标是总量而非逐项相加）：输入与镜像 ≤ 1 ms，场景构建 ≤ 5 ms，UI 布局与绘制 ≤ 3 ms，提交 ≤ 2 ms，GPU ≤ 5 ms。
- 剔除：视图矩形与对象包围盒；地图按块、单线图按站框与站内对象；屏幕外对象不参与构建。
- 静态缓存：地形块、站址外观、站框符号、导线走线按 render 自维护的 `rev` 缓存顶点；相机平移不重建，缩放跨 LOD 阈值时才重建。
- 合批：同状态几何合并；文字按 `(图集页, clip)` 合并；潮流动画的顶点每帧重建但只覆盖可见线路。
- 标签控量：远景每屏最多约 200 个标签，站内级最多约 800 个；超出按优先级丢弃。
- 降级：帧时间连续 30 帧超过 14 ms 时依次降级（关离屏缓存 → 降标签数 → 降低 LOD 偏移 → 关环境音），并在设置里显示当前档位；不自动降低快照频率（那是 main 的）。
- 内存：顶点缓存上限 64 MB、纹理上限 32 MB；超限按 LRU 释放（重新构建即可）。

## 不变量与测试

架构层面必须守住的不变量（都可测试）：

- **领域边界**：render 不做电气判定、不推进时间、不写存档；只经 `ccineud-common` 与 main 通信；不引用 `ccineud-core`；不使用 `ccineud-lib` 的 `Storage`；底层容器用平台无关的 `ccineud-util`（`Slab`、`Id`）。
- **镜像一致性**：增量只在版本连续时应用；`WorldFull` 后镜像与表、快照严格对齐；**模型增量可以先于新表到达**，旧表继续服务；编号在本次运行内不指向第二个对象（撤销恢复同一对象除外），旧编号不会命中新对象；读档后镜像与编号索引整体重建。
- **表与快照**：行数对齐、版本匹配；越界取值返回 `None`；单位与格式由 `RegistryMeta` 的度量定义决定；新增对象没有表行时调用方用占位。
- **内容边界**：render 里没有元件/地块/建筑的种类枚举，符号、地图外观、参数表单、面板条目、度量格式都由注册表驱动；未知 `ProtoId`/`(ProtoId, SymbolId)`/`MetricId` 用占位并记一次日志，不 panic。
- **注册表一致性**：`RegistryMeta` 的 schema 与 render 的解码实现相容才进入世界；镜像里的 `ProtoId`、表中的 `MetricId`、符号的 `(owner, SymbolId)`、地图预设/图层都必须能在注册表里解析；解析失败用占位并记一次日志，不 panic。
- **缓存**：`rev` 由 render 自己维护（`Add`/`Update` 自增），不假设 main 下发版本号。
- **坐标**：地图投影是固定正交基，缩放不改变基向量；单线图坐标是 0.25 单位网格；屏幕坐标与物理像素、`scale_factor` 的换算只在一处（`theme::to_screen`）。
- **绘制顺序**：不透明几何先于文字与徽标；半透明按提交顺序；深度只用于地图立体块；`Text` 只在 `begin_frame` 之后调用。
- **命中**：命中顺序固定（模态 → 手柄 → 引脚 → 符号 → 导线 → 空）；命中半径按屏幕像素算，任何缩放下可点中；引脚优先级高于符号本体。
- **交互**：无乐观拓扑编辑；开关有乐观外观但有超时回退；待确认超时触发重同步；`Esc` 总能回到选择工具。
- **表单**：schema 驱动、提交整份 ParamSet；本地校验只挡明显错误，main 的拒绝如实显示。
- **存档 UI**：`UiBlob` 往返一致；读档后相机/面板/设置恢复；没有渲染侧文件。
- **性能**：帧预算与 draw/顶点上限；降级只影响细节不影响交互；缓存有上限与 LRU。
- **资源**：没有平台字体、没有网络、没有运行时文件；程序化纹理只生成一次。
- **错误**：协议错误、主进程退出、GL 上下文丢失都有可恢复的错误页；不 panic。

测试手段：

- **空后端帧测试**（lib 的 `Headless`）：注入事件与消息，跑 `frame`，比较 `Draw` 列表（顶点与状态）与文字批次；对两个视图各做一组场景。
- **共享纯函数**：`mapgen` 的同一 `(preset, seed, chunk)` 在 main 与 render 两侧得到逐字节相同的地块/装饰/谓词结果；`line_geometry` 在两侧得到同一条折线、同一组挂点高度与同一个 `length_km`（用固定夹具对照），`route_point` 的旋转合成也一致。
- **表延迟**：构造「`WorldDelta` 先于 `Table`」「`Table` 迟到」的序列，断言旧表继续服务、`Value` 返回 `None`、不触发重同步。
- **符号作用域**：同一 `SymbolId` 在两个 owner 下的状态槽变体各自匹配；未知 `(ProtoId, SymbolId)` 画占位且只记一次日志。
- **命中与布局单测**：给定世界与相机，断言点选结果、吸附候选、标签避让与折叠阈值。
- **协议**：用 main 的编码器生成消息样本，render 解码后应用；对损坏帧、版本不匹配、乱序做用例。
- **UI 快照**：固定尺寸、固定输入下的界面截图（原生与 web 各一次），颜色误差允许 ≤1 LSB。
- **交互回放**：录制一串事件与 main 消息（脚本化），回放后断言最终选择、相机、发出的消息序列。
- **性能冒烟**：验收规模的合成世界，量帧时间与 draw 数，超预算时测试失败（release）。

## 扩展点

- **内容扩展（无需改 render）**：加元件/线路/站址/地图物/材质/装饰，只要注册表里有原型、符号与地图外观；render 自动画、自动出表单、自动命中。
- **更多语言**：`theme` 与文案表分离；目前文案是中文常量，替换成资源表即可。
- **主题与皮肤**：`Theme` 数据化后可以加夜间/高对比/纸质风格；内容通过 `ThemeSlot` 引用颜色，切主题不重建内容数据。
- **图元集合扩展**：渐变、贴图、3D 网格、粒子需要改 render；内容只能用封闭的矢量与挤出图元组合。
- **控件扩展**：树、表格列排序与过滤、富文本、多行输入、颜色选择器；都加在 `ui/widget`，lib 不动。
- **剪贴板与文件导出**：需要平台能力时由 lib 增加（render 侧服务），不影响本层结构。
- **标签算法**：换成更好的避让/引导线策略；接口不变。
- **3D 化**：lib 的 4×4 变换与深度已经够用；把地图的基向量换成可俯仰相机即可，先不做。
- **离屏缓存增强**：分块烘焙、渐显、跨帧复用；`perf` 的策略模块内实现。
- **无障碍**：键盘全导航、屏幕阅读器导出（需要 lib 加剪贴板/辅助功能接口）、色盲图案扩展。

## 首版范围

与 `features.md` 的「首版包含」对齐，render 首版交付：

- 两个主视图（地图、单线图）与视图切换、相机、LOD、折叠。
- 注册表消费：原型/材质/符号/度量/规则的表现子集解码、符号与地图外观三角化、表单与面板按 schema 生成。
- 建造面板、检查器（schema 表单）、告警列表与事件日志、顶栏、统计面板（基础曲线）、设置、主菜单的读档对话框、游戏内的存档对话框、术语表、教学卡。
- 地图的放置/移动/删除/旋转站址、画线、放置带地图占地的元件与地图物；生成装饰物只读地形数据，拆房与铺地发 `SetMapEdit`；单线图的放置/移动/删除/旋转元件、拉导线、画站间线路、分合开关、调分接头、机组操作、切换电压/潮流/负载率叠加。所有放置都按原型与预设进行，没有按类型的工具。
- 选择同步、告警定位、撤销/重做的界面入口、快捷键、网格吸附、框选与复制粘贴（经 main 的命令）。
- 声音（基础事件音与环境底噪）、深浅两套主题、色盲配色、UI 缩放。

首版不包含：3D 自由相机、天气与昼夜的物理效果（只做整体色调）、多人协作、截图导出、跨进程剪贴板、可换肤资源包。
