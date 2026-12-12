# 实现细节文档

游戏支持多平台，含wasm，采用Rust实现。

关键目录与文件：
- `modules/`：工作区内全部 crate 的父目录，子目录名为 crate 名去掉 `ccineud-` 前缀（`ccineud-core` 位于 `modules/core/`）
- `modules/core/`：仿真计算的核心实现的crate。必须支持编译成wasm
- `modules/util/`：各 crate 共用的底层容器：类型化句柄 `Id<T>`、带空闲链的槽位容器 `Slab<T>`（含 `Entry`）与保持有序的 `Set<T>`，以及共享的 `math`（`Scalar`/`Vec2`/`Rect`/`Rgba`）与 `input`（`InputEvent`/`Modifiers`/`PointerButton`/`Key`）词汇。只依赖标准库，平台无关，可编译成wasm
- `modules/main/`：游戏逻辑核心 crate，对于 web 端运行于 worker；组合根是 `Game`，它持有已加载的行为包列表、权威 `Workspace<ServerDocumentPart>`（打开的文档）与会话表。每个打开的文件对应一个 `Document<E>`：两端共享的 `SharedDocumentPart`（完整电路对象世界、`World` 自带的行为包、有限地形区域、镜像的仿真运行状态与标签页元数据）加上各自私有的额外数据 `E`——main 侧是 `ServerDocumentPart`（`modules/main/src/document.rs`，含编译后的 `Circuit`、bindings、main 私有的暂停步进剩余时间/诊断/帧暂存与会话级 `DocumentIds`），client 侧是会话级 `DocumentIds`。文档的核心 `Config` 由 `WorldCircuit` 持有，不再随文档保存一份 `Settings`；`Settings` 是 `Game` 级设置，`config` 只作为新建文档的初始值，`transient_window_s` 是投切后电路自动开启的隐式欧拉窗口长度，`max_dt_attempts` 是每次自适应推进允许的不收敛重试次数。工作区可以为空（起始页），可以同时打开多个文档
- `modules/client/`：平台无关客户端的代码框架，对于 web 端运行于主线程；组合根是 `Client`，`Client::main_loop` 是一次显示帧，负责协议收发、世界镜像、视图输入与控件 UI。平台能力由 `ClientHost`（含 `RenderApi`）提供
- `modules/ui/`：独立的静态控件树 crate，只依赖 `ccineud-util`；提供 `Painter`/`TextMetrics` 宿主缝、控件、容器与 `Widget` trait
- `modules/ui-macros/`：`#[derive(Widget)]` proc-macro crate，只在编译期生成 `ccineud-ui` trait impl 与事件分派，不进入运行时依赖图
- `modules/common/`：`ccineud-main` 与 `ccineud-client` 之间的消息定义与编解码，行为包（元件与线路定义、标签、地块类型与状态、地形预设）与客户端资源包（本地化、元素名称/描述、单线图符号、地图三维模型与端子/挂点锚点）的数据结构，表达式指令语言，`World` 内的有限地形区域（`Terrain`/`TerrainRegion`），以及首版行为包：构造元件/线路定义、地块与有限地形预设。只依赖标准库，平台无关、确定性；行为包由 Cargo feature `content` 门控，只有 main 启用，资源包不由 main 构造。
- `modules/lib/`：跨平台系统支持库，实现消息主循环，渲染，键盘/鼠标/触屏输入，声音，存档。以及平台库部分分两个部分，分别供`ccineud-main`和`ccineud-client`使用
- `modules/testkit/`：dev-only 的集成测试 harness 与测试套件（`publish = false`），依赖 main/`common`/`core`/`util`/`lib` 的测试入口，不被产品 crate 依赖；架构与用例见 `doc/integration-test.md`。在 testkit 加入仓库前，harness 与用例骨架暂时落在 `modules/main/tests/`，迁移时用例不变
- `web/`：web端主目录，包括html，js，css，静态资源
- `doc/`：文档
- `dist/`：构建输出目录
- `build.js`：构建脚本，支持运行本地服务器。

当前工作区包含 `modules/core`、`modules/util`、`modules/common`、`modules/main` 与客户端框架 `modules/client`、`modules/ui`、`modules/ui-macros`；`modules/lib`、`modules/testkit`、`web/`、`dist/` 与 `build.js` 是目标目录，尚未加入本仓库。客户端框架的函数体仍为 `todo!()`，验收以 server 侧和假 `Host` 为边界；假 `Host` 与脚本化会话测试已落在 `modules/main/tests/`（架构与用例见 `doc/integration-test.md`），用例已实现并全部通过（`cargo test -p ccineud-main`）；`ccineud-testkit` 加入后再把 harness 迁过去。

## 代码总架构
游戏的渲染和计算需要在不同线程。考虑到web端对线程的限制，将游戏主逻辑和渲染分为两个crate：`ccineud-main`和`ccineud-client`，两者之间通过`ccineud-common`中定义的消息交互。crate的依赖关系：
```mermaid
flowchart
    util[ccineud-util] --> core[ccineud-core]
    util --> main[ccineud-main]
    util --> client[ccineud-client]
    util --> ui[ccineud-ui]
    ui --> client
    macros[ccineud-ui-macros] -.->|编译期| client
    core --> main
    lib[ccineud-lib] --> client
    lib --> main
    common[ccineud-common] --> main
    common --> client
    common --> util
    main <-.->|通信| client
```
除了`ccineud-lib`以外的crate要做到平台无关。

`Workspace`（打开的文档与每个文档的 `World`）定义在 `ccineud-common`，main 与 client 各持有一份。一次 `WorkspaceCommand::DocumentRequest` 携带一组 `WorldUpdateRequest`，按顺序应用；第一条失败即停止，已应用的前缀保留并广播，不是事务化整组回滚；回复中的 `CreatedObject` 用请求下标回填新建对象身份，部分成功时回复 `PartiallyApplied`。不采用每次编辑克隆 `World`+`DocumentIds` 的预演方案（大文档 O(n)），也不采用逆操作回滚（net 合并、地形、身份与 core 装配都要可逆）；事务化留到持久化数据结构方案。`Workspace<E>` 的 `E` 是各端私有的文档额外数据，不参与同步；同步与比较的只有每个文档的 `SharedDocumentPart`。`docs` 是 `Vec<(DocId, Document<E>)>`，顺序即标签页/创建顺序。main 持有权威副本，client 持有镜像：连接后 main 用 `NewDocument` 逐个引入已打开的文档，随后用 `DocumentUpdate` 发送重放或增量，关闭用 `CloseDocument`；client 按序应用。`DocId` 与所有 `ObjId<T>` 都由 main 分配且不复用，客户端只发请求（`WorkspaceCommand`/`WorldUpdateRequest`），不携带新对象身份；每个请求带客户端分配的 `RequestId`，服务端只回一条 `Applied`/`PartiallyApplied`/`Rejected` 结果；编辑回复只额外携带新建对象的身份，不携带世界状态。对象工作区包含完整的电路对象（`Net`/`Element`/`Line`）与手动线路分组 `LineGroup`，对象在消息里用 `ObjId<T>` 寻址；`ObjIdMap`/`DocumentIds` 是每端文档运行时内的会话级翻译表，不放进 `World`、不进存档、不随消息发送，负责把 `ObjId` 解析成本地 `Id<T>` 槽位句柄；本地槽位只在单个副本内有效，旧身份在对象被删除后解析失败并被拒绝，而不会静默改到复用了槽位的新对象。地形与仿真运行状态（阶段、仿真时间、起始时刻、每 tick 步数）都是 `World` 的一部分：地图没有边界，但每个文档只保存有限个有限大小的矩形区域，区域外无地形；两者随文档全量镜像，tile/区域编辑与运行状态变化都走普通 `DocumentUpdate`。仿真的每帧结果不属于世界模型，仍作为独立的帧消息发送。

### 地形区域
地图仍然没有边界，但地形不再是无限生成或按相机窗口加载的：每个文档的 `World` 只含有限个有限大小的矩形区域，区域之外没有地形，渲染为空，元件/线路仍可放在任意位置。

- `ccineud-common` 的 `World` 含完整电路对象（`Net`/`Element`/`Line`）、手动线路分组 `LineGroup`、它唯一拥有的 `BehaviorPack`、`terrain: Terrain` 与 `sim: SimState`，两侧全量镜像。`Terrain` 由 `tile_size_m` 与 `BTreeMap<TilePos, TerrainRegion>` 组成；key 是区域 `origin`，每个区域保存 `origin`、`size` 与调色板压缩的 tile 容器，cell 采用 x-major 顺序。
- 区域可运行时增删，但不能重叠；改尺寸等于 remove + add。`Terrain` 只负责几何和 cell 存储，tile 状态是否属于 `TileRegistry` 由 `World` 用它不可变的 `BehaviorPack` 校验。
- `MapPreset` 用紧凑的 `MapRegion`（`origin`/`size`/`TileSource`）描述新文档的有限区域；`World::apply_preset` 在创建文档时一次性生成 `Terrain`，运行期和存档只保存 cell。
- `Document::shared` 携带 `World`（含地形与仿真状态）与标签页元数据，不携带独立的地形/仿真元数据。`NewDocument` 携带完整的当前 `Terrain` 与 `SimState`；之后 tile 编辑走 `WorldUpdate::SetTiles`，区域增删走 `WorldUpdate::NewTerrainRegion` / `TerrainRegionRemoved`，运行状态变化走 `DocumentDelta::Sim`，与对象编辑走同一条 `DocumentUpdate` 流。
- 区域外 tile 编辑被拒绝；元件放置不受地形限制。身份不复用，过期更新解析失败即被拒绝；副本分叉视为 bug，不再用哈希检测。
- main 不再有服务端区块地图、区块加载票、区块存储或按相机窗口的地形流；host 也不再有区块读写请求。地形随 `World` 存档，没有服务端完整地形/换页问题。

### 首版框架边界
首版明确不实现的功能集中记录在 `doc/todo.md`：站址/站框/线路端子/台区子框、撤销/重做、地形高程与逐格地图、场景预设/开局设施、帧统计与历史曲线、游戏级告警、表达式输出列、文件列表/打开进度、负荷水平与日曲线求值。代码框架中不保留这些功能的空壳协议；单线图只使用 `Element::schematic` 与 `Line::schematic`，线路直接连接元件端口。首版帧不做表达式输出列，只报告仿真时间与每个元件与线路端子的电压、电流：每个端子固定 6 个值 `[u_dc, u_ac_re, u_ac_im, i_dc, i_ac_re, i_ac_im]`，`FrameColumn.terminal_count` 给出端子数。帧不携带步长、积分格式与逐对象严重度；逐对象着色与告警走独立的 `Diagnostics` 消息（它带 `target` 与 `severity`）。

### 时钟与仿真
`ccineud-main` 的 `Game::main_loop` 是唯一的循环入口：它把宿主事件按到达顺序暂存，只有当批次里的 `HostEvent::Clock` 使下一个 tick 到期时才推进一个逻辑 tick，并把暂存的全部事件交给该 tick、随后清空；没有时钟通知、或通知早于 `1000 / target_tps` 毫秒的循环迭代不做任何事。`TickRateManager` 同时保存目标 tps、已完成的 tick 数、上一个 tick 的墙钟时刻、本次 tick 的墙钟 delta 与下一次 tick 的调度时刻：首个通知立即 tick，之后按周期到期，余数顺延，一次通知最多推进一个 tick（挂起恢复不追帧），所以宿主通知频率应不低于目标 tps。运行中的文档每个逻辑 tick 固定推进 `SimState::steps_per_tick` 个标称步，标称步长 `dt = 1 / (target_tps * steps_per_tick)`；目标仿真时间是 `1 / target_tps` 秒。核心不持有绝对时间：每个标称步调用一次 `WorldCircuit::advance(dt)`，由 circuit 自己完成两件事——不收敛时按 `dt/2, dt/3 …` 细分（重试总次数上限为 `Settings::max_dt_attempts`），以及数值/结构级提交后的隐式欧拉窗口（长度 `Settings::transient_window_s`，窗口内用 `Scheme::ImplicitEuler`，按已接受的仿真时间递减，到期回梯形）。成功才把 `dt` 累加进 `SimState.time`；失败时 `AdvanceError` 带回已接受的 `advanced` 时间，文档先把这段时间记入 `SimState.time` 再 fault。暂停时的 `Step { seconds }` 把剩余时间留在 main 私有的 `pending_sim_time`，可跨 tick，`CancelStep` 清空。核心 `Config`（容差、`h_mode`、频率更新间隔、初值方案等）、步进策略与窗口都由文档的 `WorldCircuit` 持有；`Settings` 在新建文档时提供初始 `Config` 与 `StepControl`，打开文档时只提供 `StepControl`（`transient_window_s`、`max_dt_attempts`），都不随文档保存。core 的错误按入口分级：装配/提交是 `CompileError`，推进是 `RunError`（在 main 侧包装为 `AdvanceError`），还原是 `RestoreError`；非法配置、编辑门禁与 `dt` 由 main 先行保证，违反即 panic。新建 `WorldCircuit` 时 `Config::init` 为空、行为包尚不能声明初始值，所以新文档一律从默认状态开始。

### 接地、参考节点与输出
接地与参考节点是两回事：`ElementPrimitive::Ground` 表示一个接地点，main 为它生成一只两端口接地电阻，一端接被接地 internal net 的节点，另一端接全电路共享的 earth 节点；earth 节点是唯一的 preferred reference，但接地点本身的电压和电流是真实的电气量。earth 只存在于 main 的 `WorldCircuit`，不进入共享世界、不落盘、不走协议；没有接地支路时 `earth = None`，由 core 自行选择每个岛的参考。`ElementBinds::ground` / `LineBinds::ground` 保存这些接地电阻，线路的 `LineBinds::branches` 还包含两端的并联电容网络。

帧的逐端子值由 `WorldCircuit::outputs(&World, &mut Vec<OutputColumn>)` 现算，不保存反查表：遍历世界元件，按定义顺序同时走电气 primitive 与 `Ground` primitive；从 `Layout` 取节点电压和组电流区间，回流端电流取同组其余端子之和的相反数；端子按其节点归到外部端口。Ground 不跳过，接地电阻不单独成列，但它的端子电流计入同节点的外部端口。线路端点列 = 串联支路与并联电容非参考端的电流之和；参考节点上的接地电阻只参与读取与诊断。

### 单线图坐标、线路路线与线路参数
`Element::schematic` 与 `Line::schematic` 都是必填：元件必有单线图坐标；线路路线至少两个点。创建请求可以传 `NewLine.schematic = None`，此时服务端只按元件的单线图坐标推导一次线路自身形状；元件端子锚点在客户端资源包中，服务端没有这些数据，因此推导结果不包含元件到线路的连接段，连接段由客户端按资源包锚点绘制。`SetLineSchematic { bends: None }` 同样只重新推导一次，之后以手工路线为准。

线路定义的所有电气特性都是总量：`resistance`（ohm）、`l`（henry）、`shunt_capacitance`（farad）、`grounding_resistance`（ohm）。表达式可通过 `ParamSource::LineLength` 读取线路长度（米），自行返回 `length * l0` 或常数；main 不再乘长度，也不存在每公里量。

### 存档与传输
文档文件布局：16 字节 magic、版本 2、`SharedDocumentPart`（行为包、地形、仿真状态与对象 arena）、`WorldCircuit::save`（核心 `Config` 与 `State`）。没有 `StoredDocument`，也没有 `Settings`；`WorldCircuit::new` 复用 `new_net`/`new_element`/`new_line`/`commit` 建 circuit，`load` 复用同一路径后用 `Circuit::from_netlist_and_state` 安装状态。打开文档时 `status = Paused`、`sim.time` 取存档中 main 侧记录的值（core 不持绝对时间）、`frame_requested = true`（首帧）。`Settings` 是 `Game` 级设置，未来单独保存全局设置；`WorldCircuit` 的步进策略（`transient_window_s`、`max_dt_attempts`）也从这里取，不随文档保存。

文档文件 I/O 不是独立成员：需要读写的成员在自己的 tick 里把请求排到共享的 `FileIoManager`，由它分配 `FileRequestId` 并暂存请求；全部成员 tick 完成后，组合根统一 `publish` 给 `Host`。成员各自保存自己在途请求表，完成事件随 `&[HostEvent]` 转发到各成员 tick，由发起方按 id 直接处理。连接层只把 `OpenDocument`/`Save` 翻译成 `FileIntent`，不接触存档编解码。当前打开与保存都由 `ServerWorkspace` 发起和处理。

会话大小上限由 `PacketLimits { max_packet_bytes, max_outbox_bytes }` 配置，`0` 表示无限制；`Splitter`/`ChannelBuffer`/`ConnectionManager` 都读它，平台层（`ccineud-lib`）负责按内存预算设置，代码里没有硬编码上限。

### 内容、行为包与资源包

游戏引擎不硬编码元件、地块、建筑与符号的种类：`ccineud-main` 只认识对象角色、原语与行为包，`ccineud-client` 只消费行为包与自己的资源包。行为包（`BehaviorPack`）由 `ccineud-common` 的 `content` 模块经 `ContentSource` 构造，包含元件/线路定义、标签、地块与地形预设，带 schema 版本与内容哈希；其中仍未迁移的显示信息用稳定的 `RegistryKey` 字符串引用资源包，服务端只保存这些字符串、不解析它们。`Game` 在启动时通过 `ContentProvider::load()` 取得**行为包列表**（每个包有稳定名字与一份 `BehaviorPack`），逐包校验 schema、跨表与内容哈希；新建文档按包名选包并克隆该行为包，每个 `World` 仍是它那份行为包的唯一权威。打开存档的世界从 `World` 自身的编解码恢复行为包，不再询问提供者。调用 provider 即（重）加载列表：成功才替换，已打开文档保留自己的行为包，并向就绪会话重发 `ContentCatalog`；客户端先选包，再用 `ListPresets` 查询该包的地形预设（名称是资源包稳定键），最后以稳定 key 请求 `NewDocument`。

资源包（`ResourcePack`）是客户端全局持有的渲染资源集合（本地化字符串、元素元数据、单线图符号、三维模型），可以随时重载；它不属于任何 `World`，不进入存档或服务端协议，服务端既不构造也不校验它。元素定义不再直接保存名称、描述、符号或模型：客户端按元件定义的稳定键，在资源包中自动绑定同名的 `ElementMeta`、符号与模型。行为包中 `LineDef`、`TagDef`、`TileDef`、`MapPreset`、`ParamDef`、`OutputDef` 仍保留显式本地化键，这部分尚未完全解耦，由客户端在绑定时解析。

行为包的构造与校验是确定性的：元件定义按稳定键排序、参数按 schema 顺序、浮点按位模式，同一份内容两次构造得到同一哈希；`World` 的编解码以 `BehaviorPack`（schema/content hash + 行为表）开头，随后是地形、仿真状态与对象 arena，schema 不符时在解码阶段拒绝。资源包不参与该哈希，也不参与存档。

`ccineud-main`不直接调用`ccineud-lib`中的渲染、用户输入、声音控制，这部分通过通信实现，只调用存档和主消息循环。`ccineud-client`类似于 B/S 架构中的前端，`ccineud-main` 类似于后端。client 决定标签页、起始页、对话框与主视图的具体呈现，main 决定文档/文件生命周期、世界与仿真行为。

对于wasm，typescript只实现基本的游戏启动，和为`ccineud-lib`提供绑定函数（如canvas渲染/webgl/webgpu）。

计算核心`ccineud-core`的架构见该 crate 的 rustdoc（`cargo doc -p ccineud-core`，入口 `modules/core/src/lib.rs`）：core不含I/O、渲染与平台依赖，只接受网表与编辑、推进时间，产出布局、运行状态与诊断；线性网络与非线性器件分属两层，靠界面方程精确联立。

## 界面渲染

### 需求
- 主视图是单线图：母线、支路、变压器、换流器、断路器、接地点，可放置、连线、拖动、缩放、框选。
- 电气状态每步全量变化（电压、潮流方向与大小、开关状态、越限），主视图几乎所有图元都要跟着重新着色或改标签。刷新率由显示帧率决定，与仿真步长无关；仿真加速时用「合并快照」而不是逐帧重画全部历史。
- 规模：仿真侧到 6400 母线（$N\approx 25\,000$）仍可求解，沙盒模式应能承受数千元件；关卡内通常只有数百。
- 标签多（设备名、电压、功率），且是中文。
- 其余界面是普通 UI：参数表单、设备列表（数千行）、时域曲线、菜单/教程/存档。

### 结论
主视图和外壳用两套技术，接口是「相机 + 场景数据 + 快照」：

| 层 | 技术 | 内容 |
|:--|:--|:--|
| 外壳 | HTML + CSS + 前端框架 | 布局、表单、表格、对话框、日志、国际化、输入法 |
| 主视图 | 单个 canvas，自研 immediate-mode 三维绘制（正交相机） | 三维图元、相机、选中、连线预览、潮流动画 |
| 仪表 | canvas（曲线用 uPlot 一类） | 时域曲线、相量图 |
| 数据 | wasm 在 worker 中跑，每帧投递一帧快照（SoA typed array） | 仿真与渲染解耦 |

主视图内部按三维图元批量提交（线段/三角形/四边形/文字），经正交相机投影；后端可替换，Canvas2D 只是把投影后的三角形交给 2D 光栅器，WebGL2 作为后备，由实测门槛触发（见下）。覆盖层（重命名输入框、右键菜单、tooltip）用 HTML，同屏至多一两个，用 DOM 最省事。

### 为什么主视图不用 HTML/SVG
- 主视图的代价是「节点数 × 每 tick 更新次数」。每步改几千个图元的颜色/文字，DOM 的开销在样式重算与 diff 而不在绘制，乘积项直接吃掉帧预算。
- 电路图要自绘的东西多：正交布线、三相线、变压器/换流器符号、潮流箭头、能量流动画、越限光晕、线宽随缩放、按电流着色。用 DOM 拼只能得到大量绝对定位节点；用 SVG 则要 path + filter，而 filter 恰是 SVG 最慢的部分。
- 命中测试、框选、吸附、正交布线本来就要自己算，DOM 的现成能力（事件委托、无障碍、文本选择）在主视图里收益有限；这些收益放到外壳上才成立。

### 为什么不一上来就 WebGL/WebGPU
- 图元的瓶颈是文本与状态切换，不是填充率。数千图元 + 数百标签在桌面端 Canvas2D 能到 60fps，瓶颈出现在万级；三维场景只是多一步正交投影与深度测试，不改变这个量级。
- 中文文本在 GPU 上要自建字形图集：CJK 字形太多，MSDF 图集不现实，只能做动态位图图集，还要处理缩放清晰度；Canvas2D 直接吃系统字体与 hinting，缩放天然清晰。
- WebGPU 仍需 WebGL2 兜底（旧设备、部分浏览器），等于多写一套后端；合批的收益在万级图元以下体现不出来。
- 所以顺序是：先把场景模型、相机、命中测试、批处理接口定下来，Canvas2D 后端跑通；换不换 WebGL2 由基准测试决定。

### 门槛
以「可见图元数（线段/三角形/四边形/文字合计）」和「每 tick 更新方式」判定：

| 可见图元 | 更新方式 | 选择 |
|:--:|:--|:--|
| $<10^3$ | 10 Hz 级 | HTML/SVG 也够用；仍建议统一用 canvas，省得换 |
| $10^3$–$10^4$ | 每帧只重画动态层，静态层缓存 | Canvas2D |
| $>10^4$ | 每帧全量 | WebGL2 实例化四边形 + 动态字形图集（PixiJS v8 或自研） |

判定前先做一次基准：合成 5000 母线的图（约 2 万线段 + 数千符号 + 数百标签），测目标低端机的帧预算。过不了就上 WebGL2，不自作乐观。

### 实现要点
- 场景与绘制分离：场景用 SoA typed array（位置、旋转、精灵号、颜色），每帧只写动态字段；不产生每帧对象，避免 GC 抖动。
- 分层缓存：静态层（网格、母线、线段、符号几何）画到 OffscreenCanvas，只在拓扑/相机/缩放的整数级别变化时重画；动态层（潮流颜色、开关状态、动画、标签）每帧重画；叠加层（选中框、悬停、连线预览）。
- 相机是矩阵不是 CSS transform；坐标一律三维世界坐标，屏幕坐标 = 正交投影 $(R_{\text{view}}(p - c))\cdot \text{zoom} + \text{视口中心}$。
- 命中测试用场景模型 + 均匀网格空间索引，不依赖绘制 API；框选、吸附、布线都在这里做，必要时下沉到 Rust。
- LOD：缩小到阈值以下只画点/短线并隐藏标签与数值，否则「几千个标签」就是唯一的瓶颈。
- 与仿真的提交时机对齐：拖动元件不改变拓扑和 RLC 参数，可以只重画；增删元件、改参数、开合断路器要重做数值分解（6400 母线在 wasm 下约 40 ms 量级），所以编辑要「拖动期间只画几何，松手后一次性提交」，不要跟着 mousemove 重分解。
- 仿真放 worker：6400 母线每步回代约 1 ms 量级，同步跑会吃掉帧预算；worker 里同时做加速仿真，主线程只消费最新快照。
- 测试：渲染器把一帧的绘制命令列表暴露出来，可以对命令列表做快照测试，不必截图比对像素。

### 演进
若将来真的需要 WebGL2/WebGPU，只替换绘制后端：命令列表、相机、命中测试、场景数据都不动。需要新写的只有批处理、图集与文字光栅化。反过来，若因为图方便直接把场景做成 DOM 节点树（React Flow、rete 一类），规模上限就被锁死，且符号自绘、三相线、正交布线处处受限——原型可以，主视图不行。
