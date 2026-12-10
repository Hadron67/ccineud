# 暂不实现的问题

本文件记录已经从首版框架中明确移出的功能、原因、前置条件与验收方式。条目没有实现顺序含义；状态为 `open` 表示尚未开始。

## 站址与单线图布局容器

**状态**：`open`

- 内容：站址/负荷区、地图地块、站框、线路端子、台区子框；地图位置与单线图位置的双坐标。
- 原因：首版先验证电气对象（`Net`/`Element`/`Line`）与单线图示意坐标，不引入非电气容器的生命周期、归属与布局协议。
- 当前替代：`Element`/`Line` 已有 `schematic` 字段；线路直接连接元件端口，没有站框与线路端子。
- 前置条件：需要确定站址是否就是无端口元件、线路端子是否独立对象，以及站框/子框的协议身份。
- 影响：`ccineud-common/src/world/mod.rs`、`ccineud-common/src/proto/element.rs`、`doc/features.md` 的世界与两个主界面章节。
- 验收：能在一个文档中放置站址、在站框内放元件、从站框边沿建线路，地图/单线图位置独立且存档往返。

## 撤销与重做

**状态**：`open`

- 内容：建造编辑的历史栈、撤销/重做、运行参数与建造参数的分类、撤销后的重发协议。
- 原因：首版先固定权威编辑与增量流；历史方案涉及整文档重发/身份重分配，暂不引入。
- 当前替代：`WorkspaceCommand` 不包含 `Undo`/`Redo`；所有请求直接生效。
- 前置条件：确定快照还是逆操作、撤销后是否重发整个文档、历史深度与内存上限。
- 影响：`ccineud-common/src/proto/c2s.rs`、`ccineud-main/src/world.rs`、`doc/features.md` 的编辑章节。
- 验收：建造操作可撤销/重做，开关/分接头等运行操作不进入历史，撤销后各端副本一致。

## 地形高程与逐格地形源

**状态**：`open`

- 内容：地块高程、陡坡判定、手绘/显式逐格地图、悬链线端点高度。
- 原因：首版重点是电网；地形只保留类型/外观状态与有限矩形区域，避免把环境系统做成另一套地图编辑器。
- 当前替代：`TileDef` 只有颜色/状态数/标签；`TileSource` 只有 `Fixed` 与未定规则的 `Procedural`。
- 前置条件：确定高度是每格标量还是按地块类型派生，以及内容包如何携带逐格数据。
- 影响：`ccineud-common/src/registry/tile.rs`、`ccineud-common/src/world/terrain.rs`、`doc/features.md` 的地形章节。
- 验收：一张带河流/海岸/城镇的成品地图可在存档中往返，元件/杆塔高度由地形给出。

## 场景预设与开局设施

**状态**：`open`

- 内容：空地/种子/示例三种开局，预设自带起始设施。
- 原因：与站址、内容包模板、存档/新建流程一起设计更稳；首版预设只生成地形。
- 当前替代：`MapPreset` 只有地形区域；新建文档得到空世界。
- 前置条件：确定开局对象模板的索引方式、与 `BehaviorPack` 的关系、模板到 `ObjId` 的分配顺序。
- 影响：`ccineud-common/src/registry/tile.rs`、`ccineud-common/src/content/maps.rs`、`ccineud-main/src/world.rs`、`doc/features.md` 的沙盒场景预设。
- 验收：新建文档可选六种预设，地形与起始设施一次生成，保存重开后一致。

## 帧统计与历史曲线

**状态**：`open`

- 内容：系统频率、总发电/总负荷/总损耗、电压极值、过载/未取电计数、负荷/频率/电压短期曲线。
- 原因：统计口径尚未完全确定（相量/有效值、正方向、多通道功率），先不把未定口径写进协议。
- 当前替代：`Frame` 只有逐对象的逐端子电压/电流列；渲染端不应自行猜测系统统计。
- 前置条件：确定核心输出列与统计定义，明确统计是每帧瞬时值还是按仿真时间采样。
- 影响：`ccineud-common/src/proto/s2c.rs`、`ccineud-main/src/world.rs`、`doc/features.md` 的统计章节。
- 验收：统计与核心测量逐项对得上，暂停/空文档/无解有明确空值语义。

## 游戏级告警

**状态**：`open`

- 内容：未接线端子、线路末端悬空、电压越限、过载、频率偏差、负荷未取电、接地网缺失，以及告警级别/定位/合并。
- 原因：依赖度量/输出列与统计口径；先保留核心诊断的显示路径。
- 当前替代：`Diagnostics` 只承载 `ccineud-core` 的诊断。
- 前置条件：完成输出列/统计口径，确定内容包如何声明阈值与规则。
- 影响：`ccineud-main/src/world.rs`、`ccineud-common/src/proto/s2c.rs`、`doc/features.md` 的告警章节。
- 验收：首版告警类型都能产生、定位与合并，且不阻止操作。

## 表达式系统与输出列

**状态**：`open`

- 内容：表达式静态校验 schema、输出列声明、时间/负荷等求值输入、派生参数不可写。
- 原因：表达式系统仍有设计问题（名称空间、类型、状态/输出符号、内容校验），先冻结现有 `InstList` 形状。
- 当前替代：`InstList` 已改为形式参数加类型化输出，支持参数读取、矩阵、转换与选择指令；内容定义已有 `OutputDef`，但输出列求值、状态/时间输入和内容校验的具体实现仍未完成。首版 `FrameColumn.values` 不来自 `OutputDef`，而是每个端子的 6 个电压/电流值；表达式输出列只保留为内容元数据。
- 前置条件：确定表达式符号表、输出/状态的关系、编译期校验与内容哈希规则。
- 影响：`ccineud-common/src/expression.rs`、`ccineud-common/src/registry/element.rs`、`ccineud-common/src/registry/line.rs`、`doc/implementations.md`。
- 验收：内容校验能拒绝未绑定符号/输出数量不符；帧值按定义可解释；线长等派生参数不可直接写。

## 文件列表与打开进度

**状态**：`open`

- 内容：应用存储中的存档列表、最近文件、打开进度。
- 原因：首版文件接口只做单文件读写；文件列表涉及宿主存储枚举与 UI 语义。
- 当前替代：只支持按路径 `OpenDocument`/`Save`；`OpenProgress` 已从协议删除。
- 前置条件：确定宿主存储的目录模型、文件元数据与跨平台实现。
- 影响：`ccineud-main/src/host.rs`、`ccineud-main/src/file_io.rs`、`ccineud-common/src/proto`、`doc/features.md` 的文件章节。
- 验收：起始页能列出存档，打开大文件有进度，失败有明确错误。

## 负荷水平与日曲线求值

**状态**：`open`

- 内容：沙盒 0.5–2.0× 全局负荷缩放、居民日曲线按游戏内时刻求值。
- 原因：日曲线求值依赖表达式的时间输入（见“表达式系统与输出列”）；首版只保留起始时刻与不随时间变化的 RLC 负荷。
- 当前替代：`SimState.start_time_of_day` 已存在；首版没有专用恒功率负荷原语，内建负荷由 RLC 原语组合，且不随时间变化。
- 前置条件：表达式时间输入与内容参数求值路径确定。
- 影响：`ccineud-common/src/world/mod.rs`、`ccineud-common/src/registry/element.rs`、`ccineud-main/src/world.rs`、`doc/features.md` 的沙盒设置。
- 验收：改负荷水平只缩放居民负荷；时刻跨零点时日曲线连续；存档重开后一致。

## 内容包完整数据

**状态**：`open`

- 内容：首版全部元件/线路/地块的真实参数与几何，以及资源包的元素元数据、符号、模型与本地化文本。
- 原因：框架先固定类型与校验形状；参数取值需要仿真与美术共同确定。
- 当前替代：行为包构建器只有少量占位定义（母线/断路器/负荷/电源/架空线/两种地块/一个预设）；资源包由客户端持有，服务端不构造。
- 前置条件：设备参数表、模型锚点、符号变体、地图方案定稿。
- 影响：`ccineud-common/src/content/*` 与客户端资源模块。
- 验收：`BuiltinContent::build()` 非空、`BehaviorPack::validate()` 通过、首版元件清单可放置并进入核心。

## 行为包剩余的显式本地化引用

**状态**：`open`

- 内容：把 `LineDef.name/desc`、`TagDef.desc`、`TileDef.display_name`、`MapPreset.name`、`ParamDef.display_name`、`OutputDef.name` 迁移到资源包或改为客户端按稳定键自动解析。
- 原因：本轮只解耦了 `ElementDef`；这些字段仍让 `BehaviorPack` 显式引用资源包，服务端不解析它们，客户端绑定资源包时负责报告缺失。
- 当前替代：保留 `RegistryKey<L10nKey>` 字段。
- 前置条件：确定各类条目的同名元数据约定与参数/输出列的稳定键。
- 影响：`ccineud-common/src/registry/{line,tag,tile,output,param}.rs`、`ccineud-common/src/proto/mod.rs`、客户端资源绑定。
- 验收：`BehaviorPack` 中不再出现 `RegistryKey`；预设名称、参数名与输出名仍能本地化。

## 自动回路分组

**状态**：`open`

- 内容：按同塔/同端自动把多条单导线合并为回路显示。
- 原因：手动 `LineGroup` 已足够表达玩家分组；自动分组依赖杆塔/路径几何与显示规则。
- 当前替代：`LineGroup` 只存手动分组。
- 前置条件：杆塔几何与“同一组元件/同一批挂点”的判定规则。
- 影响：`ccineud-common/src/world/mod.rs`、显示层。
- 验收：三相线路能自动合并显示，手动组优先，删除组不删导线。
