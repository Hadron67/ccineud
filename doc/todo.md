# 暂不实现的问题

本文件记录已经从首版框架中明确移出的功能、原因、前置条件与验收方式。条目没有实现顺序含义；状态为 `open` 表示尚未开始。

## 站址与单线图布局容器

**状态**：`open`

- 内容：站址/负荷区、地图地块、站框、线路端子、台区子框；地图位置与单线图位置的双坐标。
- 原因：首版先验证电气对象（`Net`/`Element`/`Line`）与单线图示意坐标，不引入非电气容器的生命周期、归属与布局协议。
- 当前替代：`Element`/`Line` 已有 `schematic` 字段；线路直接连接元件端口，没有站框与线路端子。
- 前置条件：需要确定站址是否就是无端口元件、线路端子是否独立对象，以及站框/子框的协议身份。
- 影响：`modules/common/src/world/mod.rs`、`modules/common/src/proto/element.rs`、`doc/features.md` 的世界与两个主界面章节。
- 验收：能在一个文档中放置站址、在站框内放元件、从站框边沿建线路，地图/单线图位置独立且存档往返。

## 撤销与重做

**状态**：`open`

- 内容：建造编辑的历史栈、撤销/重做、运行参数与建造参数的分类、撤销后的重发协议。
- 原因：首版先固定权威编辑与增量流；历史方案涉及整文档重发/身份重分配，暂不引入。
- 当前替代：`WorkspaceCommand` 不包含 `Undo`/`Redo`；所有请求直接生效。
- 前置条件：确定快照还是逆操作、撤销后是否重发整个文档、历史深度与内存上限。
- 影响：`modules/common/src/proto/c2s.rs`、`modules/main/src/world.rs`、`doc/features.md` 的编辑章节。
- 验收：建造操作可撤销/重做，开关/分接头等运行操作不进入历史，撤销后各端副本一致。

## 地形高程与逐格地形源

**状态**：`open`

- 内容：地块高程、陡坡判定、手绘/显式逐格地图、悬链线端点高度。
- 原因：首版重点是电网；地形只保留类型/外观状态与有限矩形区域，避免把环境系统做成另一套地图编辑器。
- 当前替代：`TileDef` 只有颜色/状态数/标签；`TileSource` 只有 `Fixed` 与未定规则的 `Procedural`。
- 前置条件：确定高度是每格标量还是按地块类型派生，以及内容包如何携带逐格数据。
- 影响：`modules/common/src/registry/tile.rs`、`modules/common/src/world/terrain.rs`、`doc/features.md` 的地形章节。
- 验收：一张带河流/海岸/城镇的成品地图可在存档中往返，元件/杆塔高度由地形给出。

## 场景预设与开局设施

**状态**：`open`

- 内容：空地/种子/示例三种开局，预设自带起始设施。
- 原因：与站址、内容包模板、存档/新建流程一起设计更稳；首版预设只生成地形。
- 当前替代：`MapPreset` 只有地形区域；新建文档得到空世界。
- 前置条件：确定开局对象模板的索引方式、与 `BehaviorPack` 的关系、模板到 `ObjId` 的分配顺序。
- 影响：`modules/common/src/registry/tile.rs`、`modules/common/src/content/maps.rs`、`modules/main/src/world.rs`、`doc/features.md` 的沙盒场景预设。
- 验收：新建文档可选六种预设，地形与起始设施一次生成，保存重开后一致。

## 帧统计与历史曲线

**状态**：`open`

- 内容：系统频率、总发电/总负荷/总损耗、电压极值、过载/未取电计数、负荷/频率/电压短期曲线。
- 原因：统计口径尚未完全确定（相量/有效值、正方向、多通道功率），先不把未定口径写进协议。
- 当前替代：`Frame` 只有逐对象的逐端子电压/电流列和参考角频率；渲染端不应自行猜测系统统计。
- 前置条件：确定核心输出列与统计定义，明确统计是每帧瞬时值还是按仿真时间采样。
- 影响：`modules/common/src/proto/s2c.rs`、`modules/main/src/world.rs`、`doc/features.md` 的统计章节。
- 验收：统计与核心测量逐项对得上，暂停/空文档/无解有明确空值语义。

## 游戏级告警

**状态**：`open`

- 内容：未接线端子、线路末端悬空、电压越限、过载、频率偏差、负荷未取电、接地网缺失，以及告警级别/定位/合并。
- 原因：依赖度量/输出列与统计口径；先保留核心诊断的显示路径。
- 当前替代：`Diagnostics` 只承载 `ccineud-core` 的诊断。
- 前置条件：完成输出列/统计口径，确定内容包如何声明阈值与规则。
- 影响：`modules/main/src/world.rs`、`modules/common/src/proto/s2c.rs`、`doc/features.md` 的告警章节。
- 验收：首版告警类型都能产生、定位与合并，且不阻止操作。

## 表达式系统与输出列

**状态**：`open`

- 内容：表达式静态校验 schema、输出列声明、时间/负荷等求值输入、派生参数不可写。
- 原因：表达式系统仍有设计问题（名称空间、类型、状态/输出符号、内容校验），先冻结现有 `InstList` 形状。
- 当前替代：`InstList` 已改为形式参数加类型化输出，支持参数读取、矩阵、转换与选择指令；内容定义已有 `OutputDef`，但输出列求值、状态/时间输入和内容校验的具体实现仍未完成。首版 `FrameColumn.values` 不来自 `OutputDef`，而是每个端子的 6 个电压/电流值；表达式输出列只保留为内容元数据。
- 前置条件：确定表达式符号表、输出/状态的关系、编译期校验与内容哈希规则。
- 影响：`modules/common/src/expression.rs`、`modules/common/src/registry/element.rs`、`modules/common/src/registry/line.rs`、`doc/implementations.md`。
- 验收：内容校验能拒绝未绑定符号/输出数量不符；帧值按定义可解释；线长等派生参数不可直接写。

## 最近文件与打开进度

**状态**：`open`

- 内容：最近文件、打开进度。
- 原因：存档列表已由 `ListSaves`/`SaveList` 与欢迎页 `SavesList` 实现；最近文件与打开进度仍未实现。
- 当前替代：欢迎页列出应用存储 `saves/` 下的全部存档并直接打开；`OpenProgress` 已从协议删除。
- 前置条件：确定最近文件的记录语义与跨平台进度模型。
- 影响：`modules/main/src/host.rs`、`modules/main/src/document.rs`、`modules/common/src/proto`、`doc/features.md` 的文件章节。
- 验收：起始页能列出存档，打开大文件有进度，失败有明确错误。

## 负荷水平与日曲线求值

**状态**：`open`

- 内容：沙盒 0.5–2.0× 全局负荷缩放、居民日曲线按游戏内时刻求值。
- 原因：日曲线求值依赖表达式的时间输入（见“表达式系统与输出列”）；首版只保留起始时刻与不随时间变化的 RLC 负荷。
- 当前替代：`SimState.start_time_of_day` 已存在；首版没有专用恒功率负荷原语，内建负荷由 RLC 原语组合，且不随时间变化。
- 前置条件：表达式时间输入与内容参数求值路径确定。
- 影响：`modules/common/src/world/mod.rs`、`modules/common/src/registry/element.rs`、`modules/main/src/world.rs`、`doc/features.md` 的沙盒设置。
- 验收：改负荷水平只缩放居民负荷；时刻跨零点时日曲线连续；存档重开后一致。

## 内容包完整数据

**状态**：`open`

- 内容：首版全部元件/线路/地块的真实参数与几何，以及资源包的元素元数据、符号、模型与本地化文本。
- 原因：框架先固定类型与校验形状；参数取值需要仿真与美术共同确定。
- 当前替代：行为包构建器只有少量占位定义（母线/断路器/负荷/电源/架空线/两种地块/一个预设）；资源包由客户端持有，服务端不构造。
- 前置条件：设备参数表、模型锚点、符号变体、地图方案定稿。
- 影响：`modules/common/src/content/*` 与客户端资源模块。
- 验收：`BuiltinContent::build()` 非空、`BehaviorPack::validate()` 通过、首版元件清单可放置并进入核心。

## 行为包剩余的显式本地化引用

**状态**：`open`

- 内容：`LineDef.name/desc`、`TagDef.desc`、`TileDef.display_name`、`MapPreset.name`、`ParamDef.display_name`、`OutputDef.name` 以 `@key:` 稳定本地化键引用资源包。
- 现状：这些字段属于跨容器引用，继续保留 `RegistryKey`；服务端不解析，客户端绑定资源包时负责报告缺失。同容器引用已迁移为 `RegistryId`，缺失在加载时报错。
- 当前替代：保留 `RegistryKey<L10nKey>` 字段。
- 前置条件：确定各类条目的同名元数据约定与参数/输出列的稳定键。
- 影响：`modules/common/src/registry/{line,tag,tile,output,param}.rs`、`modules/common/src/proto/mod.rs`、客户端资源绑定。
- 验收：`BehaviorPack` 中不再出现 `RegistryKey`；预设名称、参数名与输出名仍能本地化。

## 客户端显式合并闭包

**状态**：`partial`

- 内容：单线图按资源包单线图模型的端口组/合并组和线路上的 `merge_anchor` 派生合并闭包，把同一对端口组之间的线路折叠为显示线段；合并/解合并通过对象面板上的按钮只修改线路锚点。
- 现状：显式合并闭包、合并视图、显示线段路由、资源包端口组校验、符号谓词合并状态查询和对象面板上的合并操作已实现；手工 `LineGroup` 已删除。
- 未做：按同塔/同端等拓扑线索自动推测合并意图、自动展开/折叠完整 n 线显示、杆塔几何与“同一批挂点”的判定规则。自动推测分组不在当前方案范围内。
- 影响：`modules/client/src/schematic/merge.rs`、`geometry.rs`、`route.rs`、`mod.rs`、`shell.rs`、`resources.rs`，以及 `modules/common/src/registry/symbol.rs` 和 `proto`。
- 验收：显式合并不改变电路；不可折叠闭包拒绝设置锚点；资源包替换后合并关系按新模型重新派生。

## 开关设备状态与投切语义

**状态**：`partial`

- 内容：把断路器/隔离开关/接地开关建模为带“合/分”状态的设备；当前只用断路器定义里的 `closed: bool` 参数（`r = select(closed, 1e-6, 1e12)`）近似，接地开关、隔离开关和电弧/机械过程都未建模。
- 原因：先用参数编辑走通“投切 → 数值级重建 → 隐式欧拉窗口”，避免在首版引入独立的设备状态机与协议操作类型。
- 当前替代：`SetElementParam` 改 `closed`；`WorldCircuit` 在 `commit` 为数值/结构级时按 `Settings::transient_window_s` 自己开隐式欧拉窗口，并在 `advance` 内按窗口选择 `Scheme::ImplicitEuler` 或梯形。
- 前置条件：确定开关状态是内容参数还是 `Element` 字段；是否需要独立的 `Switch` 操作与状态镜像。
- 影响：`modules/common/src/content/elements.rs`、`modules/common/src/proto/c2s.rs`、`modules/main/src/document.rs`。
- 验收：分/合不丢失两侧接线；投切后无梯形法振铃；接地开关可随时合闸。

## 时间流速与用户积分格式选择

**状态**：`open`

- 内容：玩家可调的时间流速（1×/10×/60×/600×）与用户可选的积分格式。
- 原因：首版只保留固定 tps 与投切后的临时隐式欧拉窗口，删除 `SimState` 的 speed/scheme 与相关命令，避免同时维护用户偏好和临时窗口。
- 当前替代：运行中每个循环 tick 固定推进 `SimState::steps_per_tick` 步；投切后由 `WorldCircuit` 按 `Settings::transient_window_s` 自动开隐式欧拉窗口，`advance` 在窗口内不收敛时还会按 `dt/2, dt/3 …` 细分（上限 `Settings::max_dt_attempts`）。
- 前置条件：确定固定步数与目标 tps 的关系、用户格式偏好如何与投切窗口叠加，以及加速时是否允许追帧。
- 影响：`modules/common/src/world/mod.rs`、`modules/common/src/proto/c2s.rs`、`modules/main/src/{clock,document,settings}.rs`、`doc/features.md` 的时间章节。
- 验收：流速与格式可保存/恢复，投切窗口仍然生效，帧不暴露内部步长。

## 大文档快照分片

**状态**：`open`

- 内容：`NewDocument`/`DocumentUpdate`/`Frame` 的单条消息分片与重组；当前单条消息受 `PacketLimits.max_packet_bytes` 限制，超过即关闭会话。
- 原因：先由平台按内存预算设上限，分片涉及序号、重组缓冲与失败语义，首版不做。
- 当前替代：`PacketLimits`（`0` = 无限制）；超过上限以 `Fatal` 关闭会话。
- 前置条件：确定分片序号、重组超时与半包清理。
- 影响：`modules/common/src/proto/{buffer,s2c,element}.rs`、`modules/main/src/connection.rs`。
- 验收：超大文档能完整传给客户端，失败可诊断。

## 批量请求互引

**状态**：`open`

- 内容：允许一个 `WorldUpdateRequest` 列表里的请求引用同批新建对象（例如一次创建两个元件和它们之间的线路）。
- 原因：客户端不分配身份，当前只能引用已收到的 `ObjId`；新建对象需要先拿回复。
- 当前替代：`WorldUpdateRequest` 的目标只接受已有 `ObjId`；`CreatedObject.request_index` 只用于回填结果。
- 前置条件：确定临时引用（如 `ObjRef::Pending(request_index)`）的解析顺序与失败语义。
- 影响：`modules/common/src/proto/element.rs`、`modules/main/src/document.rs`。
- 验收：一批请求可原子创建元件并接线，失败整组回滚。

## 行为包端子锚点

**状态**：`open`

- 内容：把端子和拐点的局部锚点偏移放进行为包，使服务端线长与客户端视觉路线一致。
- 原因：锚点目前只在客户端 `ResourcePack::Model3DDef`，服务端 `line_length_m` 只能用元件原点折线近似。
- 当前替代：端点/拐点元素 `Transform.pos` 的地面投影折线；资源包锚点只用于渲染。
- 前置条件：确定锚点是否与模型共用数据、如何进入内容哈希。
- 影响：`modules/common/src/registry/{element,line,model}.rs`、`modules/common/src/world/geometry.rs`。
- 验收：同一线路的服务端长度与客户端路线一致。

## main 本地化策略

**状态**：`open`

- 内容：`Fatal`/`OpenFailed`/`SaveOutcome`/`CommandResult::Rejected` 的 `message` 目前是英文兜底，客户端按 `code` 本地化；需要确定 main 是否维护一份最小错误码表。
- 原因：资源包归客户端，main 不应持有本地化文本；但错误码到文案的映射需要约定。
- 当前替代：稳定 `code` + 英文 fallback。
- 前置条件：确定错误码分配与客户端资源包的键规则。
- 影响：`modules/common/src/proto/s2c.rs`、`modules/main/src/document.rs`、客户端资源绑定。
- 验收：切换语言后所有错误提示可翻译，未知 code 回退到 fallback。

## 内容声明初始值

**状态**：`open`

- 内容：行为包/预设声明新文档的初始状态（节点电压、元件内部量等），替代当前为空的 `Config::init`。
- 原因：`Config.init` 引用 core 句柄，内容层还没有稳定的声明方式；首版新文档一律默认值。
- 当前替代：`Config::init` 为空，`WorldCircuit::new` 用 `Circuit::new` 的默认状态。
- 前置条件：确定按世界对象/端口而不是 core 句柄声明初值的映射。
- 影响：`modules/common/src/registry/*`、`modules/main/src/world.rs`、`modules/core/src/config.rs`。
- 验收：新建文档按内容初值初始化，保存/重开后保持。

## 接地点独立帧列

**状态**：`open`

- 内容：如果 UI 需要单独显示接地点的电压/电流，给 `FrameTarget` 增加接地点变体（元素 + primitive 序号），而不是只把接地电流并入外部端口。
- 原因：帧当前按外部端口/线路端点寻址；接地点通常不是外部端口，接地电阻不单独成列。
- 当前替代：接地点参与 `WorldCircuit::outputs` 的 u/i 读取，电流计入同节点端口；无独立列。
- 前置条件：确定接地点的显示与身份规则。
- 影响：`modules/common/src/proto/s2c.rs`、`modules/main/src/world.rs`。
- 验收：单线图/地图可显示接地点电压与电流。
