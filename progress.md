# 实现进度与决策记录

本文件记录 `ccineud-common` 与 `ccineud-main` 从「代码框架」到「实现完成」的推进过程、每个阶段的范围、
自行做出的决定以及遗留问题。每个阶段完成后在文末追加一节。

## 目标与约束

- 目标：补全两个 crate 中所有 `todo!()`（含 `ccineud-main` 集成测试用例体），最终 `cargo test -p ccineud-main` 全绿。
- 不改动任何已定义的函数/类型签名、字段、枚举变体及其 doc 注释；只填函数体与 `todo!()`。
  允许新增私有辅助项（`fn`/`const`/`use`），新增 `pub` 接口需克制且不得与既有 doc 冲突。
- `ccineud-core`、`ccineud-util` 已完成，默认不改动；若怀疑其有 bug，先记录并报告。
- 全局编码规则（`AGENTS.md`）：禁止 `unsafe`；避免 `Rc`/`Arc`/`Cell`/`RefCell`/`UnsafeCell`；
  `use` 不用通配符；尽量用非递归算法；无指令时不要读 `doc/archived/`。
- 确定性：进入存档/哈希/线上的遍历顺序一律按稳定键（槽位序、键序），不得依赖 `HashMap` 迭代顺序。
- 注释与代码不得互相重复；不新增与代码同义的注释。

## 全局决定

### D-1 错误码分配（客户端按 code 本地化）

`WorkspaceError::code()`：

| code | 错误 |
|:--:|:--|
| 1 | `Vacant` |
| 2 | `Occupied` |
| 3 | `RuntimeMismatch` |
| 4 | `Terrain(NoTerrain)` |
| 5 | `Terrain(UnknownTile)` |
| 6 | `Terrain(Invariant)` |
| 7 | `World(_)` |
| 8 | `UnknownIdentity` |
| 9 | `IdentityNotFresh` |
| 10 | `BadParameter` |
| 11 | `Unsupported` |
| 12 | `Core` |
| 13 | `Invariant` |

`message()` 返回 `self.to_string()`（`Display` 的英文兜底）。

`ConnectionError` → `Fatal { code }`：`BadPacket` = 1、`UnknownMessage` = 2、`OutOfPhase` = 3、
`VersionMismatch` = 4、`PacketTooLarge` = 5、`OutboxTooLarge` = 6、`OutboxOverflow` = 7。

`StorageError` / 打开失败 → `OpenFailed { code }`：`Malformed` = 1、`VersionMismatch` = 2、
`ContentMismatch` = 3、`InvalidConfig` = 4、`StateMismatch` = 5、`Encode` = 6、
宿主 `HostError::NotFound` = 7、`HostError::Io` = 8、`HostError::TooLarge` = 9、`HostError::Cancelled` = 10。

`DiagnosticWire::code` 用 `IssueCode` 的声明顺序编号：`InvalidParameter` = 1 …
`UndeclaredChannel` = 6；severity 一律 `Critical`。

### D-2 文档标题与身份

- `DocId` 由 `ServerWorkspace::next_doc` 从 `0` 递增分配，永不复用；`DocId::index()` 即该计数。
- 新建文档标题 `untitled {DocId::index() + 1}`（第一个是 `untitled 1`）；打开文档标题取文件名主干
  （最后一个 `.` 之前的部分，没有 `.` 则整串），路径取请求路径。
- 新文档 `dirty = false`；被接受的世界编辑把 `dirty` 从 `false` 置为 `true`，只排一条 `Meta`。

### D-3 保存

- `Save { path: Some(p) }`：编码当前文档并写 `p`，成功后把 `path = Some(p)`。
- `Save { path: None }`：用文档现有 `path`；没有则直接回 `Saved { ok: false }`，不接触宿主。
- 编码在 workspace tick 内完成（写入该 tick 的快照字节），完成事件到达的 tick 才回 `Saved`。

### D-4 编辑请求列表的回复变体

- 一次 `DocumentRequest` 列表**无论在第几项失败**（包括第 0 项、即完全没有已应用的前缀）都回
  `CommandResult::PartiallyApplied`，`failed_request` 为失败项下标、`created` 为已应用前缀创建的对象，
  失败原因按 D-1 给出 `code`/`message`。理由：`doc/integration-test.md` 的 tick 模型写明「failed edit
  list → PartiallyApplied」，且 `CommandOutcome::partial` 就是为此设计。
- `CommandResult::Rejected` 只用于命令级失败：未知/已关闭的 `DocId`、空请求列表、未知内容包/预设、
  非法 `Settings::config`、非法仿真命令等。

### D-5 阶段收尾

- 阶段结束必须 `cargo check --workspace --tests` 通过，`cargo test -p ccineud-core` 保持全绿；
  涉及 `ccineud-common` 时 `cargo test -p ccineud-common` 也须全绿；涉及 `ccineud-main` 时
  `cargo test -p ccineud-main --no-run` 须通过。
- 每阶段在文末「阶段记录」追加一节：范围、决定、验证、遗留。

## 阶段计划

| 阶段 | 范围 | 状态 |
|:--|:--|:--|
| 1 | `common`: `math.rs`、`expression.rs` | done |
| 2 | `common`: `registry/{param,output,tag,line,model,symbol}.rs` 编解码 | done |
| 3 | `common`: `registry/{element,tile,mod}.rs` | done |
| 4 | `common`: `proto/*`（buffer、mod、c2s、element、s2c） | done |
| 5 | `common`: `world/{terrain,geometry}.rs` | done |
| 6 | `common`: `world/mod.rs` 结构编辑与地形入口 | done |
| 7 | `common`: `world/mod.rs` 不变量检查与世界编解码 | done |
| 8a | `main`: `world.rs` 元素、节点与端子装配（`new/update/delete_element`、`new_net/delete_net`、`attach/detach_terminal`） | done |
| 8b | `main`: `world.rs` 整体构建、线路装配、状态存取、输出与诊断（`new`、`load`、`save`、`new_line`、`update_line`、`delete_line`、`move_element`、`outputs`、`diagnostics_to_wire`、`check_invariants`） | done |
| 9 | `main`: `clock.rs`、`host.rs`、`content.rs`、`game.rs`、`connection.rs` | done |
| 10 | `main`: `document.rs` 文档运行时（`ServerDocumentPart`） | done |
| 11 | `main`: `document.rs` 工作区与存档（`ServerWorkspace`、`storage`） | done |
| 12 | `main` 测试：`tests/smoke.rs` | done |
| 13 | `main` 测试：`tests/terrain.rs` | done |
| 14 | `main` 测试：`tests/edit.rs` | done |
| 15 | `main` 测试：`tests/simulation.rs` | done |
| 16 | 收尾：全量测试、clippy 自查、文档同步 | done |

## 阶段设计约定（先行约定，可被阶段记录修正）

以下是开工前对实现方式的约定，供各阶段遵循；若实现中发现约定不可行，改动需记录在对应阶段小节。

### 阶段 1（`math`、`expression`）

- `Vec2/Vec3::normalize` 对零长度（含非有限分量）返回零向量，不做 `1/0`。
- `Aabb` 空盒的 `grow` 直接以 `min/max` 包含点，不另设分支。
- `InstList::validate` 用显式栈做栈深/类型检查（非递归）：形式参数索引越界、输出数量不符、
  操作数类型不符都拒绝；未知类型/指令标签一律 `Malformed`。
- 表达式求值用显式值栈，IEEE 语义（`NaN`/`inf` 传播），校验只查结构。

### 阶段 2（资源包编解码）

- 严格按字段声明顺序编解码；枚举按变体声明顺序编号（`0, 1, 2 …`），未知标签 `Malformed`。
- 集合字段按句柄升序写；`SymbolVariant` 的选择取声明顺序第一个匹配项。

### 阶段 3（行为包注册表）

- `internal_net_count` = 所有原语与端口组引用的最大 `InternalNet` 索引 + 1；
  `electrical_primitive_count` 只数非 `Ground` 的结构性原语。
- 内容哈希用确定性 64 位 FNV-1a 折叠，只覆盖行为表与 schema；表按槽位序编码，浮点按位模式。
- `TileRegistry` 的 `first_state` 按 `states` 数量累加分配，`resolve` 二分查区间。
- 跨表校验按 tag → tile → map preset → element → line 的固定顺序，收集全部 `ContentIssue`。

### 阶段 4（协议编解码）

- `ChannelBuffer` 复用 `ccineud_util::packet::Splitter`；入站超限 `PacketTooLarge`、
  出站超限 `TooLarge`、缓冲超限 `Overflow`。
- 线上枚举按变体声明顺序编号 + 字段声明顺序；未知标签 `Malformed`。
- `DocumentIds` 双向表删除时双向清理；`ObjId` 递增分配、永不复用。

### 阶段 5（地形与几何）

- 区域 cell 索引 `local_x * size.y + local_y`；`region_at` 用 `BTreeMap::range(..=pos)` 反向
  取第一个包含 `pos` 的区域。
- 重叠判定用轴对齐矩形相交，边界相接不算重叠。
- 几何端点取元素 `Transform.pos` 的地面投影折线（`y` 取 0），长度按欧氏距离累加，退化路线为 `0.0`。
- 瓦片↔世界坐标用格心约定：`world = tile * tile_size + tile_size / 2`，反向 `floor(pos / tile_size)`。

### 阶段 6（世界结构编辑）

- `connect`：都未连接 → 新建网；一个已连接 → 扩展该网；都连接且不同 → 槽位更小（更老）的网存活，
  另一个并入并记入 `ConnectChange::removed`，结果与参数顺序无关（doc 的「更小的网并入更老的网」
  按「存活者恒为更老的网」实现：新建的网既更小也更年轻）；同网幂等且 `moved` 为空。
- `attach_terminal` 幂等：先 detach 再 append；`disconnect` 后空网立即删除。
- `add_element` 的节点合并：把「内部网」按端口组做并查集合并（同一端口组内的内部网共用一个
  `ElementNodeId`，被多个端口组共享的内部网让这些组共用同一节点），每个连通分量得到一个节点号
  （按分量中最小的内部网索引升序编号）；未被任何端口组暴露的内部网各占一个私有节点；
  `node_count` 为分量总数。
- 元素参数默认值取定义参数的 default；`set_*_param_at` 校验索引与 `ValueType`。
- `add_line` 规范化 `from <= to`，若传入顺序相反则同时反转 waypoint 列表。
- `derive_line_schematic` 用元素 `schematic.pos` 连折线，至少两点。

### 阶段 7（世界不变量与编解码）

- `check_invariants` 非递归：先地形与 `sim`，再依次遍历网、元素、线路；元素校验内部网槽位、
  节点号上界与端口组到节点的映射，网校验终端回指。
- `World::decode` 先解行为包并按 `SCHEMA_VERSION` 校验，再解地形/仿真/arena，最后整体
  `check_invariants`；不一致一律 `CodecError::Malformed`。
- `Slab` 编解码保留空槽（`entry`/`from_entries`），句柄不移动。

### 阶段 8（`WorldCircuit` 与 core 装配）

- 元素装配：每个电气原语一个 core 元件；每个内部网一个 core 节点（按 `Element::internal_nets`
  的 `node` 合并）；每个端口组一个 core 节点（未接线独立、接线后并入网节点）；每个接地原语一只
  接地电阻连到唯一 earth 节点。earth 由第一只接地电阻创建并设为 preferred reference，
  最后一只有效接地分支消失时删除。
- 线路装配：串联支路 + 两端各半个并联电容网络 + 每端一只接地电阻（对私有参考节点）；
  特性表达式通过 `ParamSource::LineLength` 绑定 `World::line_length_m`。
- `attach_terminal`/`detach_terminal` 用零阻抗连通分量重算：分量内终端迁移到一个代表节点，
  并重写 `CircuitBindings::nets` 与 `ElementBinds::{port_node,net_node}`。
- `outputs` 按定义顺序遍历电气原语与接地原语：端口电压取节点电压，端口电流取组电流区间
  （回流端 = 同组其余端子之和的相反数）；线路端点列 = 串联支路与并联电容非参考端电流之和。
- `diagnostics_to_wire` 用一次绑定扫描做反向查找，接地电阻归到其所属元素/线路。

### 阶段 9（循环成员）

- `Clock::tick` 只取批次最后一个 `Clock` 事件；首个事件只建立基准（delta 0），之后差值 clamp。
- `TickRateManager::set_target_tps` 拒绝非正、非有限值。
- `FileIoManager` 用自增 `u64` 分配 id，`publish` 按入队顺序交给宿主并清空队列。
- `ConnectionManager::tick` 顺序：`Disconnected` → `Connected` → `Message`（到达序）；
  握手成功同 tick 末尾 flush；`Closing` 会话 flush 一次后移除。
- 握手快照顺序：`Welcome` → `ContentCatalog` → 每个文档 `NewDocument` + replay。
- `validate_packs` 顺序：schema → 跨表 → 默认预设解析 → 内容哈希 → 包名唯一。
- `Game::shutdown` 标记全部会话关闭、flush 一次、清空在途文件请求。

### 阶段 10（文档运行时）

- `apply_steps` 先累积 core 编辑，整批结束提交一次；提交失败不回收世界改动，只 fault 文档。
- core 装配失败（`Diagnostics`）映射为 `WorkspaceError::Core` 并 fault 文档，
  已应用的世界更新照常广播。
- 请求列表按序应用、首错停止，已应用前缀照常提交与广播；新对象身份在创建时分配，
  同批内不可再引用（`UnknownIdentity`）。
- `replay` 顺序：先 `NewLineGroup`，再元素（`NewElement` + 名称/参数/示意坐标），
  再每个网的 `NewNet` 与 `Connect`，最后线路（`NewLine` + 名称/参数/示意路线/分组）。
- `tick` 按 doc 注释的五步顺序；`Faulted` 清空 pending 步进时间。

### 阶段 11（工作区与存档）

- `apply_command` 的相位与参数校验在进入文档前完成；`NewDocument` 校验 `settings.config`。
- workspace tick 按 doc 注释的七步顺序；关闭的文档当 tick 退休，在途保存回失败 `Saved`。
- `storage::encode` 布局：16 字节 magic → `u16` `VERSION` → `SharedDocumentPart` →
  `WorldCircuit::save`。
- 打开文档归一化：`status = Paused`、`sim.time` 取存档值、`frame_requested = true`。

### 阶段 12–15（集成测试）

- 用例体按 doc 注释的断言写，只通过 `Harness`/`FakeHost`/协议观察，不新增产品 accessor。
- 需要整体比较 `ServerToClient` 的地方用 `Inbox` 的借用视图逐字段断言。
- 每个用例自建 `BuiltinProvider` 与 `Harness`，不共享状态。

## 阶段记录

### 阶段 1：common 数学与表达式

- **范围**：`ccineud-common/src/math.rs`（3 个 `todo!()`）与 `expression.rs`（13 个 `todo!()`）；未改动其它源文件。
- **决定**：
  - `normalize_or_zero` 对零长度及含非有限分量的输入返回零向量；`Scalar` 没有 `is_finite`，用
    `length * 0 == 0` 判定长度有限，再逐分量除以长度，避免 `inf / inf` 产生 `NaN`。
  - `Aabb::union_point` 对 `min`/`max` 逐分量取极小/极大，`EMPTY` 直接参与运算，无需特判。
  - `validate` 用显式类型栈：栈不足为 `StackUnderflow`，`Min`/`Max` 的 `argc == 0` 为 `Arity`，
    矩阵维度为 0 为 `BadMatrixShape`；F64 位置按 `Type::accepts` 接受 I32/U32，算术四则仍要求两
    操作数静态类型相同，输出按加宽规则逐个检查，矩阵要求形状一致。
  - `eval` 的 `Param` 校验 scope 取值是否被形参类型接受；F64 形参收到 I32/U32 时先加宽为 F64，
    使运行时类型与静态类型一致（doc 未规定，按类型加宽规则决定）。
  - F64 求值遵循 IEEE（`NaN`/`inf` 传播，因此不产生 `NotFinite`）；整数溢出一律 `Overflow`
    （含 `I32::MIN / -1`），整数除零 `DivisionByZero`，`Sqrt` 负输入 `Domain`；`Clamp` 按
    `max`、`min`、`x` 顺序出栈且 `min > max` 为 `Domain`；`Sign` 对 NaN 与 ±0 返回 0；
    `BuildMatrix` 按栈自底向上的行主序取值；`Convert` 先向零截断再检查目标范围（转 F64 时拒绝
    非有限值），转 `Bool` 为非零即真。
  - `eval_into` 校验输出槽数量、结束栈大小与每个结果的 `Type::accepts`；`OutputArity` 的
    `expected` 取声明数、`found` 取调用方提供的数量。`eval` 要求恰好一个输出。
  - 编解码按变体/字段声明顺序：`Type` 0–5、`ParamSource` 0–2、`Value` 0–5、`Inst` 0–35；
    `Value::Matrix` 解码校验 `data.len() == rows * cols`；`Function::decode` 解码后调用
    `validate`，失败统一为 `Malformed`；`Inst::decode` 只做结构解码，语义约束留给 `validate`。
- **验证**：`cargo check --workspace --tests` 通过；`cargo test -p ccineud-core` 通过；
  `cargo test -p ccineud-common` 为 3 通过、1 失败，失败项是 `world/mod.rs` 中测试体的
  `todo!()`（本阶段范围外，HEAD 已存在）。
- **遗留**：`cargo test -p ccineud-common` 需等 `world/mod.rs` 实现后才能全绿；`EvalError::NotFinite`
  目前没有指令会产生（按 IEEE 契约保留）。

### 阶段 2：common 资源包与注册表编解码

- **范围**：`ccineud-common/src/registry/{param,output,tag,line,model,symbol}.rs` 的 35 个
  `todo!()`（param 2、output 2、tag 4、line 4、model 8、symbol 15）；未改动 `registry/mod.rs`、
  `element.rs`、`tile.rs`。
- **决定**：
  - 所有结构体严格按字段声明顺序写读，直接复用 `ccineud_util::io` 已有的
    `Encode`/`Decode`；`Option<T>` 沿用基础实现的 `u8` 标签（`0` = `None`，`1` = `Some`），
    `Vec`/`Str`/`String`/`RegistryKey`/`L10nKey`/`RegistryId`/`ModelPortId` 同样复用基础实现。
  - 枚举按变体声明顺序写 `u8` 标签，未知标签返回 `CodecError::Malformed`：
    `ModelShape` Extrude 0 / Box 1 / Cylinder 2 / Line 3；`TextAlign` Left 0 / Center 1 /
    Right 2；`TextPart` Literal 0 / L10n 1 / Number 2 / Text 3；`DrawInst` BeginPath 0 /
    EndPath 1 / MoveTo 2 / LineTo 3 / Circle 4 / Text 5。
  - 字段内的结构体（`StrokeStyle`、`TextLabel`、`Function`、`Vec2`/`Vec3`/`Rgba`/`Aabb`/`Rect`）
    一律走各自的既有编解码，不再包一层长度或标签。
  - `TagSet` 编码为与 `Vec` 相同的布局（`u32` 数量 + 按 `RegistryId` 索引升序的句柄），解码时
    逐个插入 `HashSet` 去重；不要求输入升序，重复项静默合并（与 `ccineud_util::set::Set` 的
    既有做法一致）。
  - `Model3DDef::waypoint_ports` 是 `Vec<(ModelPortId, ModelPortId)>`，而 `ccineud_util::io`
    没有元组的 `Encode`/`Decode` 实现，因此在结构体内手工编码：`u32` 数量 + 每对的 `input`、
    `output` 两个 `u16`；解码按数量循环读对，`with_capacity` 与 `Vec` 实现一样取
    `len.min(4096)`，超出 `u32` 数量上限时编码返回 `Unsupported`。
  - `Model3DDef` 解码做越界检查：`external_ports` 与 `waypoint_ports` 里的每个 `ModelPortId`
    必须小于 `port_defs.len()`，否则 `Malformed`（对应模块文档的锚点契约；查询接口
    `external_port`/`waypoint_ports` 仍保留 `Option` 返回）。
  - 语义校验不在解码里做，留给 `BehaviorPack::validate`：参数默认值/上下界的类型与大小关系
    （`BadDefault`）、表达式的形参解析（`BadExpression`）、以及符号“最后一个变体是
    `None`”这类内容契约（`select_variant` 的 doc 明确说不需要额外校验）。
  - `select_variant` 用迭代器 `find` 按声明顺序检查：`predicate == Some` 时调用传入的闭包，
    `None` 无条件命中，因此结果总是声明顺序上的第一个成立项。
  - 未新增 `pub` 项；只在 `model.rs`、`symbol.rs` 新增 `use ccineud_util::io::Error as CodecError`。
- **验证**：
  - `cargo check --workspace --tests` 通过（仅既有 warning，新代码无 warning）。
  - `cargo test -p ccineud-common`：3 通过、1 失败，失败项仍是已知的
    `world::tests::a_new_world_is_paused_at_zero_and_owns_its_behavior_pack`（`world/mod.rs`
    测试体 `todo!()`，本阶段范围外）；除此之外全绿。
  - `cargo test -p ccineud-core` 全绿（6 通过、2 ignored）。
  - 另写了临时集成测试做往返验证：6 个文件的所有类型（含全部枚举变体、`Option` 的
    `None`/`Some`、乱序输入的 `TagSet`、模型端口越界拒绝、`select_variant` 顺序与 fallback），
    全部通过后删除，未进入提交。
- **遗留**：
  - `Str` 解码只产生 `Str::Dynamic`，所以用 `Str::Static` 构造的值经往返后与原文 `!=`
    （字节形式一致）；这是 `ccineud-util` 既有行为。
  - `registry/{mod,element,tile}.rs` 的编解码与 `BehaviorPack` 的 `validate`/`recompute_hash`
    仍未实现，留待阶段 3。


### 阶段 3：common 行为包注册表

- **范围**：`ccineud-common/src/registry/element.rs`（18 个 `todo!()`）、`tile.rs`（15 个）与
  `mod.rs`（9 个）全部实现；未改动其它源文件、未改动既有签名与 doc 注释。另在
  `registry/mod.rs` 末尾新增 `#[cfg(test)] mod tests`（含 `content` feature 门控的内置包用例），
  不改动既有测试。
- **决定**：
  - `ElementDef::internal_net_count` 扫描端口组与全部原语（含 `Source` 与 `Vsc`/`Lcc` 的
    `dc_port`），取最大 `InternalNet` 索引 + 1，无引用为 0；`electrical_primitive_count` 只排除
    `Ground`。
  - 编解码沿用阶段 2 约定：字段声明顺序、`u8` 变体标签（`SourceForm` 0/1、`ElementPrimitive`
    0–8、`TileSource` 0/1），未知标签 `Malformed`；`Vec<(InternalNet, InternalNet)>` 在
    `ccineud_util` 没有元组实现，按 `Model3DDef::waypoint_ports` 的既有做法手工写成
    `u32` 数量 + 成对 `u16`。`PortDef` 用 `sorted_nets()` 写升序索引，解码去重装回 `HashSet`。
  - `ContentHash` 用 4 条并行的 FNV-1a lane（64 位素数 `0x100000001b3`，每条 lane 与固定域常量
    异或后再折叠字节）。相对阶段设计约定的「64 位 FNV-1a」是多 lane 变体：`ContentHasher`
    的累加器固定为 `[u64; 4]` 且 `new()` 的四条 lane 初值相同，单 lane 无法产生 256 位差异，
    故用域常量区分 lane。`write` 逐字节更新，因此与调用方如何分块无关。
  - `recompute_hash`：先写 `schema`，再对 `tag`、`tiles`、`map_preset`、`element_def`、`line_def`
    依次写表号（`u32`，即分隔标记）并用私有 `HashSink` 把每张表的 `Encode` 字节直接折进
    `ContentHasher`（不物化中间 `Vec`）；编码失败（长度超出线上布局）只写固定错误标记，保持确定性。
  - `Registry<T>` 编解码按槽位序写 `u32` 数量 + 每项的键与值；解码要求键严格升序（自然排除重复），
    否则 `Malformed`。`TileRegistry` 为 `RegisteredTile` 的 `Vec` 布局，解码额外校验键非空且升序、
    `id` 等于槽位、`first_state` 从 0 连续累加、`tile_states > 0`、总状态数不溢出 `u32`。
  - `TileRegistryBuilder::finish`：先按键排序，再依次拒绝空键、重复键、`tile_states == 0`
    （`RegistryBuildError::Invalid("a tile type declares no visual states")`），然后按顺序用
    `checked_add` 分配 `first_state`；溢出与瓦片类型数超出 `u32` 都用 `Invalid` 报错。
  - `TileRegistry::resolve` 用 `partition_point` 在 `first_state` 上二分，取最后一个
    `first_state <= state` 的条目，再检查 `variant < tile_states`；越界返回 `None`。
  - `TileSource::state_at`：`Fixed` 直接返回；`Procedural` 尚无内容侧规则，占位实现为
    `mix64(seed ^ x*constant ^ y*constant) % state_count`（SplitMix64 finalizer，`i32`
    坐标按补码转 `u32` 再扩 `u64`，平台无关），空注册表返回 `TileStateId(0)`。该规则是占位，
    等内容侧噪声规则落地时替换。
  - `BehaviorPack` 编解码按字段声明顺序：`schema`、`content_hash`、`tag`、`tiles`、
    `map_preset`、`element_def`、`line_def`；解码先比对 `SCHEMA_VERSION`，不一致 `Malformed`。
    `ResourcePack` 按 `l10n`、`element_meta`、`symbol`、`model` 四张表顺序编解码。
  - `validate` 按 tag 引用 → tile → map preset → element → line 的固定顺序收集**全部**
    `ContentIssue`；元素/行定义与瓦片按槽位序遍历，定义内部按端口、原语、输出的声明顺序检查。
    - tag：瓦片、元素、行的 `TagSet` 中句柄索引必须小于 `tag.len()`（`MissingReference`）。
    - tile：`tile_states == 0`、`id` 与槽位不符、`first_state` 不连续、总状态数溢出
      都报 `BadTile`（后三者是注册表不变量，正常构建不会出现）。
    - preset：`tile_size_m` 必须有限且为正；区域 `size` 两个分量都为正；`Fixed` 源状态必须
      `TileRegistry::contains_state`；区域两两不重叠。重叠判定用半开矩形（`origin .. origin + size`，
      `i64` 计算防溢出），边界相接不算重叠。均报 `BadPreset`。
    - port：端口组为空报 `PortMismatch`（`ContentIssueCode` 没有专门的端口结构变体，这是最接近
      的一类）；端口引用的内部网索引必须小于 `internal_net_count`（`MissingReference`）。
    - 原语：引用的内部网同样检查；`Generator`/`Vsc`/`Lcc` 展平后的端子列表长度必须等于
      `def.ports.len()`，且第 `i` 个端子必须被第 `i` 个端口组包含（`PortMismatch`）。
      `Source` 变体一律拒绝（`ContentIssueCode` 无「不支持」变体，取 `MissingReference`，
      消息说明这是保留变体）。
    - 表达式：先 `Function::validate()`，再逐个解析 `FormalArg::source`（`Param(i)` 需
      `i < params.len()`；`Output(i)` 需 `i < outputs.len()` 且该表达式本身不是输出表达式；
      `LineLength` 只允许行定义），最后检查结果类型：字段按 `Type::accepts` 的加宽规则
      （`F64` 字段接受 `I32`/`U32` 结果），`l0_mat`/`r` 只要求是矩阵，输出列要求匹配声明的
      `OutputDef::typ`，`Generator::p`/`Lcc::n_bridges` 要求 `U32`、`Lcc::inverter` 要求 `Bool`。
      失败统一报 `BadExpression`。
    - 行定义的四条特性表达式都要求 `F64`；`grounding_resistance` 也在此列。
    - 资源引用（本地化、元素元数据、符号、模型）不校验；`content_hash` 也不在此处比对，
      由 `ccineud-main` 的 `validate_packs` 负责（`HashMismatch`）。
- **验证**：
  - `cargo check --workspace --tests` 通过（仅既有 warning）。
  - `cargo test -p ccineud-common --features content`：13 通过、1 失败；唯一失败是已知的
    `world::tests::a_new_world_is_paused_at_zero_and_owns_its_behavior_pack`（`world/mod.rs`
    测试体仍是 `todo!()`，后续阶段）。
  - 新增用例覆盖：内置包 `BuiltinContent::new().build()` 成功且
    `pack.content_hash == pack.recompute_hash()`、`pack.validate() == Ok(())`；内置包
    `Encode`/`Decode` 往返后再次编码字节相同、哈希与校验仍一致；两次构建哈希相同且非零；
    行为包解码拒绝其它 `schema`；篡改内置包（越界 preset 状态、空端口组、无法解析的形参、
    保留的 `Source` 变体）时 `validate` 报出 `BadPreset`/`PortMismatch`/`BadExpression`/
    `MissingReference`；`TileRegistry` 状态区间解析与越界、零状态瓦片拒绝、
    `Procedural` 占位规则稳定性与范围内、`Registry` 解码拒绝乱序键、`MapPreset` 往返、
    `ElementPrimitive::MutualNetwork` 的端口对往返。
  - `cargo test -p ccineud-core` 全绿（165 + 3 + 23 + 10 + 6 通过，2 ignored）。
- **遗留**：
  - `TileSource::Procedural` 的坐标→状态规则是占位混合，不是内容侧设计的地形规则；等噪声规则
    确定后替换（只影响新文档的初始地形，不影响已存地形）。
  - 保留变体 `Source`、空端口组与内部的 `ContentIssueCode` 映射（`MissingReference` /
    `PortMismatch`）是自行选择的近似类目；若后续给 `ContentIssueCode` 增加专用变体，可迁移。
  - `Str` 往返仍是 `Static` → `Dynamic`（阶段 2 已记录），行为包往返因此按「再编码字节一致」
    断言而不是结构相等。

### 阶段 4：common 协议编解码

- **范围**：`ccineud-common/src/proto/` 下全部 33 个 `todo!()`
  （`buffer.rs` 3、`mod.rs` 4、`c2s.rs` 6、`element.rs` 4、`s2c.rs` 16）；未改动函数签名、字段、
  枚举变体与既有 doc 注释，未触碰 `world/*`。新增 `proto/mod.rs` 内的 `wire_tests` 测试模块与
  两个 `pub(crate)` 私有辅助函数。
- **决定**：
  - 线上布局一律「枚举 `u8` 标签（变体声明顺序，从 0 起）+ 字段声明顺序」；未知标签
    `CodecError::Malformed`。`ObjRef`：`Net = 0`、`Element = 1`、`Line = 2`、`LineGroup = 3`；
    `ClientToServer` 0–5（Hello/ListPresets/OpenDocument/Command/Save/Ping）；
    `WorkspaceCommand` 0–4，`SimCommand` 0–4；`WorldUpdate` 0–25、`WorldUpdateRequest` 0–23
    （均按声明顺序，`NewElement` 为 0）；`ServerToClient` 0–12
    （Welcome/ContentCatalog/PresetList/NewDocument/CommandResult/DocumentUpdate/CloseDocument/
    Diagnostics/Saved/Fatal/Pong/Frame/OpenFailed）；`DocumentDelta` 0–2、`CommandResult` 0–2、
    `FrameTarget` Element 0 / Net 1 / Line 2（`Severity` 沿用既有 0–3）。
  - `Box<str>` 与 `Option<Box<str>>` 在 `ccineud_util::io` 没有现成实现：非可选字段按
    `&str` 布局写（`u32` 长度 + UTF-8），可选字段用 `pub(crate) encode_opt_str` /
    `decode_opt_str` 手写 `u8` 标签（`0 = None`、`1 = Some`），与 `Option<T>` 的既有约定一致；
    这两个辅助项是 crate 内部项，不是新增 `pub` API。
  - `ObjIdMap::bind`：`id_to_objid` 增长到 `id.index() + 1`（不足补 `None`），写入两个方向，
    若该槽原有一个（复用槽位）先删掉它的反向项；`bound = max(bound, obj.index() + 1)`
    （`saturating_add`，`u64::MAX` 不 panic）。`next` 只由 `allocate_id` 推进，`bind` 不动它
    ——解码侧没有分配权。`remove` 清空该槽并删反向项，`bound` 不变（身份继续退休），
    越界或空槽返回 `None`。
  - `ChannelBuffer::on_data` 复用 `Splitter`，对每个完整包调用 `P::from_bytes`（因此包内尾部
    多余字节也算 `Malformed`，与「一个包恰好一条消息」一致）；`SplitterError::PacketTooLarge`
    → `PacketTooLarge`。`SplitterError` 目前只有一个变体，映射写成穷尽 `match`，将来新增变体
    需要在 `match` 里补 `Malformed` 分支。首个解码失败后不再解码后续包，但 `Splitter` 已按流
    消费掉对应字节；调用方直接关会话。
  - `ChannelBuffer::write`：先把消息编码成载荷（`to_bytes` 失败只能映射为 `Malformed`，
    `ChannelError` 没有编码错误变体），载荷超过 `max_packet_bytes` → `PacketTooLarge`；
    再按「`u32` 前缀 + 载荷」计帧长，累计 outbox 超过 `max_outbox_bytes` → `OutboxFull`；
    两种拒绝都在追加前返回，缓冲保持原样。`0` 一律表示不限。`take_outbox` 用
    `core::mem::take` 返回并清空。
  - `FrameColumn::decode` 用 `u64` 计算 `terminal_count * 6` 与 `values.len()` 比较，不等即
    `Malformed`（避免 `u32` 乘法溢出）。`Frame` 的列按给定顺序写/读，不重排。
  - `NewDocument` 按 `doc`、`behavior`、`terrain`、`sim`、`title`、`path`、`dirty` 编码，
    其中 `terrain` 直接走 `Terrain` 的既有 `Encode`/`Decode`。
- **验证**：
  - `cargo check --workspace --tests` 通过（仅既有 warning）。
  - `cargo test -p ccineud-common --features content`：24 通过、1 失败、2 ignored；唯一失败仍是
    已知的 `world::tests::a_new_world_is_paused_at_zero_and_owns_its_behavior_pack`
    （`world/mod.rs` 测试体 `todo!()`）。无 content 时 20 通过、1 失败、1 ignored。
  - `cargo test -p ccineud-core` 全绿（165 + 3 + 23 + 10 + 6 通过、2 ignored）。
  - `proto/mod.rs` 的 `wire_tests`：所有可编码变体逐条「编码 → 解码 → 再编码，字节相同」，
    覆盖 `ClientToServer` 全部 6 个变体、`WorkspaceCommand` 全部 5 个、`SimCommand` 全部 5 个、
    `ServerToClient` 除 `NewDocument` 外全部 12 个、`WorldUpdate` 除 `NewTerrainRegion` 外 25 个、
    `WorldUpdateRequest` 除 `NewTerrainRegion` 外 23 个；另测未知标签拒绝、`FrameColumn` 值数量
    不符拒绝、`ChannelBuffer` 整帧往返（含按 1 字节到整帧的每种分片喂入）、
    `max_packet_bytes` / `max_outbox_bytes` 拒绝且缓冲不变、恰好压线通过、
    `ObjIdMap` 的绑定/槽位复用/身份退休。
  - 已对 `proto/` 跑 `rustfmt`；`cargo fmt --check` 剩余差异只在阶段 3 的
    `registry/{mod,tile}.rs`（非本阶段改动，未处理）。
- **遗留**：
  - `ServerToClient::NewDocument` 与 `WorldUpdate`/`WorldUpdateRequest::NewTerrainRegion` 的往返
    用例已写好但标 `#[ignore = "pending the world terrain codec"]`：它们要经过
    `Terrain::{save, load}` 与 `TerrainRegion::{encode, decode}`，这些仍是 `todo!()`
    （阶段 5/7）。阶段 7 完成后去掉 `#[ignore]` 即生效，届时需一并验证
    `NewDocument` 的行为包 + 地形组合。
  - `ChannelBuffer::write` 把「编码失败」映射成 `Malformed` 是权宜：`ChannelError` 没有对应的
    出站错误变体，实际只有 `to_bytes` 的 `Unsupported` 能触发（比如长度超出 `u32`）。
  - `Str` 仍只解码成 `Dynamic`（阶段 2 已记录），因此往返断言用字节而不是结构相等；
    `ServerToClient`、`ClientToServer` 没有 `PartialEq`，同样按字节断言。

### 阶段 5：common 地形与几何

- **范围**：`ccineud-common/src/world/terrain.rs` 的全部 10 处 `todo!()`、`geometry.rs` 的全部
  6 处 `todo!()`；同时去掉 `proto/mod.rs` 的 `wire_tests` 中 3 个 `#[ignore = "pending the world
  terrain codec"]`（`new_document_round_trips`、`terrain_region_updates_round_trip` 的两条
  往返断言）。未改动既有签名、字段、枚举变体与 doc 注释；新增项都是文件内私有辅助
  （重叠判定、紧凑容器编解码、packed word 读取、元素模型解析与变换）。
  期间用临时单测验证索引、区域插入/查找、非相邻重叠、编解码往返与损坏拒绝，验证后删除，
  未留在提交中。
- **决定**：
  - `index_of` 用局部坐标 `(pos - origin)` 判越界（含负），索引 `local_x * size.y + local_y`；
    中间量用 `i64`/`u64`，避免 `i32` 差值溢出与乘积溢出，超出 `u32` 的索引按越界返回 `None`。
  - `add_region` 依次拒绝非正尺寸、`size.x * size.y` 与容器长度不符、重复 origin、与既有
    区域重叠；重叠用轴对齐矩形严格相交判定，边界相接合法。几何错误一律
    `TerrainError::Invariant(&'static str)`。
  - `region_at` 用 `regions.range(..=pos).rev()` 从 `pos` 往回扫，返回第一个包含 `pos` 的区域
    （区域不重叠，所以至多一个）；`state_at`/`set_state` 复用同一语义，`set_state` 先取区域
    origin 再 `get_mut`，找不到返回 `NoTerrain`。
  - `check_invariants` 校验 `tile_size_m` 正且有限、键等于 `origin`、尺寸正、容器长度匹配；
    重叠检查没有只比相邻键（`Vec2` 的字典序下相邻不相交不能推出全局不相交），改为按 key
    顺序的 x 扫描线：只保留 `max_x` 仍越过当前 `origin.x` 的区域，再与当前区域比 y 区间，
    非相邻重叠同样会被拒绝。
  - 地形编解码布局：`tile_size_m` 的 `f32` 位模式 → `u32` 区域数 → 每个区域按 key 序写
    `i32` origin、`u32` size，再写紧凑容器：`u32` 调色板长度 + 调色板 `u32` 值 +
    `u8` 每格位宽 + `u32` word 数 + `u64` word。编码前克隆容器并 `compact()`，保证相同
    单元格产生相同字节；解码校验调色板不超过 256 项、位宽不超过 32（局部调色板不超过 8）、
    word 数恰好由格数/位宽推出、局部调色板索引都在范围内，重建容器后再 `compact()`。
    `TerrainRegion::decode` 用 `u64` 算 `size.x * size.y`，超出 `u32` 或容器长度不符即
    `Malformed`；`Terrain::load` 还要求 `tile_size_m` 正且有限，并把每个区域走 `add_region`
    以拒绝重复/重叠/非法几何（失败映射为 `Malformed`）。
  - 几何锚点：元素定义 → `behavior_pack().element_def.key_of(proto)` → `resources.model` 的
    稳定键。模型点按「缩放 → 绕 `+z` yaw 旋转 → 平移」变换；法线与方向只旋转、不缩放，并
    `normalize_or_zero()` 以维持 `PortAnchor` 的单位向量约定（零向量保持零）。外部端口索引用
    `model.external_port`，waypoint 用 `model.waypoint_ports` 并按 `WaypointSide` 取输入/输出；
    端口/waypoint 索引先对照元素定义范围，越界或模型缺失返回 `None`，不 panic。
  - `line_route`：首端点 → 每个 waypoint 的 In/Out 锚点 → 末端点，无 waypoint 时即两段点；
    任一端点/waypoint 解析失败返回 `None`。
  - `line_length_m`：只读 `world.data` 与传入的 `BehaviorPack`。先校验两端元素存在、端口索引在
    定义范围内、两端属于不同元素、每个 waypoint 索引小于 `waypoint_count`；折线取每个元素
    `Transform::pos` 的地面投影（`z = 0`），按 3D 欧氏距离累加；退化路线自然得 `0.0`，解析
    失败返回 `None`。按 doc 的「ground projection」实现，因此首版长度不含高程差；
    阶段设计约定里的「`y` 取 0」按笔误处理（地面投影置 `z`）。
  - 瓦片↔世界：格心 `world = tile * tile_size + tile_size / 2`；反向 `floor(pos / tile_size)`，
    负数由 `f32::floor` 向负无穷取整。
- **验证**：
  - `cargo check --workspace --tests` 通过（仅既有 warning）。
  - `cargo test -p ccineud-common --features content`：26 通过、1 失败、0 ignored；唯一失败仍是
    已知的 `world::tests::a_new_world_is_paused_at_zero_and_owns_its_behavior_pack`
    （`world/mod.rs` 测试体 `todo!()`，属阶段 6/7）。
  - 阶段 4 遗留的 3 个 ignored 用例全部解除并生效：`new_document_round_trips` 现在真的走
    `BehaviorPack` + `Terrain` 组合，两个 `TerrainRegion` 往返用例走新容器编解码，均通过。
  - `cargo test -p ccineud-core` 全绿（165 + 3 + 23 + 10 + 6 通过，其余为既有 ignored）。
  - 两个改动文件已按 `rustfmt`（edition 2021）格式化，`--check` 无差异。
- **遗留**：
  - `element_port_anchor` / `element_waypoint_anchor` / `line_route` 依赖客户端
    `ResourcePack` 且 `World` 结构编辑尚未实现，本阶段没有测试覆盖；实现只做 `Option`
    解析、不 panic，等阶段 6/7 与 render 绑定测试再覆盖。
  - 地形解码按 `size` 一次性建容器，非可信输入若声明极大区域会按声明规模分配；当前存档与
    协议都按内容哈希/同源约束使用，暂未额外加尺寸上限（doc 未定义上限）。
  - `line_length_m` 的高程处理按 doc 取地面投影；若后续行为包加入锚点偏移或要求含高程，
    需要与文档一起改。

### 阶段 6：common 世界结构编辑

- **范围**：`ccineud-common/src/world/mod.rs` 中 31 处编辑/构造类 `todo!()`（`World::new`、
  `derive_line_schematic`、地形入口 4 个、net 与 terminal 5 个、元素 8 个、线路与 waypoint 8 个、
  分组 4 个，以及 `apply_preset`/`set_tiles`）；未改动任何既有签名、字段、枚举变体与 doc 注释。
  新增文件内私有辅助（`check_terminal`、`check_waypoint_ref`、`check_waypoint_free`、
  `element_schematic_pos`、`terminal_net`、`link_terminal`、`unlink_terminal`、`normalize_line`、
  `set_waypoint_backref`、`rewrite_waypoint_backrefs`、`plan_internal_nets`、`find_root`、
  `union_sets`）与 `#[cfg(all(test, feature = "content"))] mod edit_tests`。
  `check_invariants`、`check_port`、`World`/`Element`/`Line`/`SharedDocumentPart` 的编解码以及既有
  测试体的 `todo!()` 保持原样，留给阶段 7。
- **决定**：
  - `World::new` 建立空 net/element/line/line-group arena、`SimState::new()`、`Terrain::default()`
    并接管 `pack`；`derive_line_schematic` 校验两端端点、不同元素与各 waypoint 后返回
    `[from 元素 schematic.pos, waypoint 元素 schematic.pos…, to 元素 schematic.pos]`。
  - `connect` 的合并策略：同网 → 幂等（`created = false`、`moved` 为空）；一端未接 → 扩展该网
    （`moved` 只含该端）；两端都未接 → 新建网（`created = true`，`moved` 含两端，供 main 发
    `Connect`）；两端不同网 → 槽位更小（更老）的网存活，被并入网的 terminals 按句柄序排序后
    逐个 `unlink`/`link` 迁入并写回 `element.nets`，`removed` 记被删网，结果与参数顺序无关。
    `moved` 一律按 `ElementPortRef` 排序，保证确定性。
  - `add_element` 的节点规划：只在端口组内部做并查集（路径压缩 + 任意并），共享内部网自然把
    多个端口组连成一个分量；分量按“最小内部网索引”升序编号（迭代索引升序、首次见到 root 时
    分配即可），未被任何端口组暴露的内部网各成一个单点分量（私有节点）；`node_count` 为分量
    总数，`internal_nets` 每个索引一槽，`nets`/`waypoints_lines` 按定义数量填 `None`，参数取
    定义默认值，`display_name` 为空。
  - 失败不改动世界：`add_line` 先完成 proto、端点（存在/端口范围/不同元素）、waypoint
    （范围/空闲/不重复）、参数（数量与 `Type::accepts`）、示意图长度（≥2）的全部校验，再统一
    插入并写回指；`apply_preset` 在本地 `Terrain` 上生成全部区域，全部成功后才替换
    `data.terrain`；`set_tiles` 先整批校验（区域内 + 状态在瓦片表）再统一写入；
    `add_terrain_region` 先逐 cell 校验状态再交给 `Terrain::add_region`。
  - 终态与删除：`attach_terminal` 幂等（同网空操作），先摘旧网再 append；`detach_terminal` 只
    摘终端并把 `nets[port]` 置 `None`，不删网，未连接返回 `TerminalNotConnected`；
    `disconnect` 在网变空时删网；`remove_element` 先查线路引用（端口优先 `ElementInUse`，
    waypoint 次之 `WaypointOccupied`），再摘掉所有终端并释放槽位，不删空网；`remove_line` 先清
    `waypoints_lines` 回指再释放槽位。
  - 线路规范化：`from_port <= to_port`；`add_line` 若入参逆序则同时反转 waypoint 列表；
    `attach_line_start`/`attach_line_end` 校验新端点后替换，若失去规范序则交换端点、反转
    waypoint 并重写全部回指。waypoint 插入由 `prev`/`next` 定位（`None` 表示头/尾），二者必须
    属于该线路且同时给出时必须相邻，否则 `Invariant`；插入/删除后从该位置起重写后续索引。
    waypoint 重复或已被占用报 `WaypointOccupied`。
  - 参数与简单字段：`set_element_param_at`/`set_line_param_at` 用 `Type::accepts`（`F64` 位置
    接受 `I32`/`U32`），返回旧值；索引越界 `ParamOutOfRange`、类型不符
    `ParamTypeMismatch`。`move_element`/`set_*_schematic`/`set_*_name` 直接改字段，槽位不存在
    `Vacant`；`set_line_schematic` 的路由长度在确认线路存在后检查。
  - 地形入口：`apply_preset` 校验 `tile_size_m` 正且有限、区域坐标不越过 `i32` 可寻址范围、
    `Fixed` 状态属于瓦片表（空瓦片表下的 `Procedural` 也拒绝，避免生成非法状态），按
    `MapRegion` 顺序以 x-major 索引（`local_x * size.y + local_y`）用 `TileSource::state_at`
    生成并 `add_region`；`remove_terrain_region` 缺 origin → `Terrain(NoTerrain)`。
- **验证**：
  - `cargo check --workspace --tests` 通过（仅既有 warning，新代码无 warning）。
  - `cargo test -p ccineud-common --features content`：30 通过、1 失败；唯一失败仍是已知的
    `world::tests::a_new_world_is_paused_at_zero_and_owns_its_behavior_pack`（测试体 `todo!()`，
    阶段 7）。新增 `world::edit_tests` 的 4 个用例：connect 新建/幂等/合并/断开；元素增删、
    线路增删与 `ElementInUse` 拒绝；`preset.flat` → `set_tiles`（含整批原子拒绝）→
    `add_terrain_region`/`remove_terrain_region`；自定义包上的 waypoint 插入/删除/端点替换反转
    回指与端口组并查集节点合并。
  - `cargo test -p ccineud-core` 全绿。
  - 改动文件已按 `rustfmt --edition 2021` 格式化，`--check` 无差异。
- **遗留**：
  - `remove_element` 与 `detach_terminal` 一样只摘终端、不删除因此变空的网；main 需要按
    `disconnect`/`remove_net` 的语义镜像 `DeleteNet`（阶段 8 接线时确认）。
  - `check_port` 仍为 `todo!()`（阶段 7），本阶段新增的 `check_terminal` 与其逻辑重复；阶段 7
    可让 `check_port` 委托 `check_terminal`，或删除后者。
  - 未知 proto 与非法端点同时出现时的错误优先级 doc 未规定；`add_line`/`add_element` 取
    proto 优先，其余方法按参数顺序。
  - `apply_preset` 的 `i32` 区域坐标上限检查是新增保护（doc 未规定），用于避免生成不可寻址的
    cell 坐标。

### 阶段 7：common 世界不变量与世界编解码

- **范围**：`ccineud-common/src/world/mod.rs` 剩余的 11 处 `todo!()`：`World::check_invariants`、
  私有 `World::check_port`、`impl Encode/Decode for World`、`Element`、`Line`、`SharedDocumentPart`，
  以及 `tests` 模块中 `a_new_world_is_paused_at_zero_and_owns_its_behavior_pack` 的测试体。未改动
  任何既有签名、字段、枚举变体与 doc 注释，也未改动本文件其它已实现代码与其它源文件；新增项均为
  文件内私有辅助（`encode_slab`/`decode_slab`、`encode_waypoint_slots`/`decode_waypoint_slots`）。
- **决定**：
  - `Slab<T>` 布局：先写 `u32` 槽数（即 `Slab::capacity`），再按槽位序写 `u8` 标签
    （`0` 空槽、`1` 占用）与占用值；解码用 `Slab::from_entries`，空槽写
    `Entry::Vacant { next: None }`，空闲链由 `from_entries` 重算。解码不按数量预分配，
    损坏的长度前缀最多在读到输入末尾时报错。
  - `World` 布局：`BehaviorPack` → `Terrain` → `SimState` → nets → elements → lines →
    line_groups（固定顺序）。`World::decode` 先解行为包（`BehaviorPack::decode` 已校验
    `SCHEMA_VERSION`），再解其余部分并直接构造（`pack` 字段私有），最后调用
    `check_invariants`，任何失败都映射为 `CodecError::Malformed`。不额外比对 `content_hash`，
    因为它由 `ccineud-main` 的 `validate_packs` 负责，测试中的手工包也来不及维护该字段。
  - `Element`/`Line` 严格按字段声明顺序编解码：`Box<str>` 走 `&str` 布局、`Option` 走
    `u8` 标签（含 `Element::nets`、`Line::group`）。`WaypointNodeRef` 没有独立编解码实现，
    但只出现在 `Element::waypoints_lines`，故由私有 `encode_waypoint_slots`/
    `decode_waypoint_slots` 手写「`u32` 数量 + 每槽 `u8` 标签 + `line`/`waypoint`」，避免新增
    对公开类型的 trait impl。定义相关校验（参数数量/类型、端口与节点范围）不在 `Element`/
    `Line` 的 `Decode` 里做，统一留给 `World::decode` 的 `check_invariants`。
  - `SharedDocumentPart` 布局：`world` → `title` → `path`（`Option<Str>`，`u8` 标签）→ `dirty`。
  - `check_invariants` 非递归，顺序为地形 → sim → 元素 → 网 → 线路：
    - 地形先走 `Terrain::check_invariants`（失败返回 `WorldError::Terrain`），再逐 cell
      对照 `pack.tiles.contains_state`（失败 `Invariant`）。
    - sim：`steps_per_tick > 0`、`time` 有限且 ≥ 0、`start_time_of_day` 有限；`status` 由枚举
      保证合法。
    - 元素：proto 存在、参数数量与逐项 `Type::accepts`、`internal_nets` 与 `node_count` 精确等于
      `plan_internal_nets` 重算结果（同时校验槽位索引）、节点号小于 `node_count`、`nets.len()`
      等于端口数、`waypoints_lines.len()` 等于 waypoint 数；每个已接端口对应一个活网，且该网恰好
      有一条指向该端口的终端。
    - 网：终端无重复、逐条解析元素存在/端口在范围（复用 `check_port`）、元素 `nets[port]` 回指
      本网。
    - 线路：proto 存在、参数数量与类型、两端解析、不同元素、`from_port <= to_port`、waypoint
      存在/索引在范围/无重复/回指本线路且位置一致、`group` 是活组、`schematic.len() >= 2`。
    - 失败信息统一为简短的英文 `&'static str`，指出违反的条目。
  - `check_port`：元素存在（否则 `Vacant`）、proto 存在（`UnknownProto`）、端口索引小于
    `def.ports.len()`（否则 `PortOutOfRange`）；供 `check_invariants` 复用。按约束未改动已有的
    `check_terminal`，两者逻辑重复但都属于既有/规定实现。
  - 单测：新世界用例断言持有同一行为包、`sim` 为暂停且时间 0、四个 arena 与地形为空、
    `check_invariants` 通过。另补 4 个精简用例：空世界编码→解码→再编码字节相同；损坏的 arena
    槽数（截断）与非法槽标签被 `decode` 拒绝；地形 cell 状态不在空瓦片表中时
    `check_invariants` 与 `decode` 都拒绝；`content` feature 下用内置包做
    add_net/add_element/connect/add_line/add_line_group 后的往返（再编码字节相同、不变量通过）。
- **验证**：
  - `cargo check --workspace --tests` 通过（仅既有 warning）。
  - `cargo test -p ccineud-common --features content`：35 通过、0 失败；`ccineud-common` 至此全绿。
  - `cargo test -p ccineud-core` 全绿（6 通过、2 ignored；其余测试二进制同样通过）。
  - 未运行全局 `cargo fmt`：仓库既有代码（如 `registry/mod.rs`）本身不是 rustfmt-clean，格式化会
    改动本阶段范围外的文件；新增代码手工保持与周围风格一致。
- **遗留**：
  - `Str` 仍是解码成 `Dynamic`，因此内置包世界往返不能断言结构相等（参数名会从 `Static` 变
    `Dynamic`），用例改为断言「再编码字节相同 + 不变量通过 + arena 规模一致」；这是
    `ccineud-util` 的既有行为。
  - 解码不做尺寸上限（与阶段 5 的地形解码一致）：极大的 arena 槽数/地形区域会按声明的规模尝试
    读取/分配，输入耗尽即 `Malformed`；当前存档来源受内容哈希约束，暂未加额外上限。
  - `check_invariants` 对地形几何错误返回 `WorldError::Terrain`（保留 `TerrainError` 的细节），
    其余不变量返回 `WorldError::Invariant`；`World::decode` 不区分二者，统一 `Malformed`。
  - `check_port` 与 `check_terminal` 逻辑重复（前者是本阶段规定的实现，后者是阶段 6 已实现且
    被大量调用）；如后续允许改动既有函数，可让其中一个委托另一个。

### 阶段 8a：main 元素装配

- **范围**：`ccineud-main/src/world.rs` 的 7 处 `todo!()`：`new_element`、`update_element`、
  `delete_element`、`new_net`、`delete_net`、`attach_terminal`、`detach_terminal`；其余 12 处
  （`new`、`state_info`、`diagnostics`、`save`、`load`、`new_line`、`update_line`、`delete_line`、
  `move_element`、`outputs`、`diagnostics_to_wire`、`check_invariants`）保持 `todo!()`。未改动任何既有签名、字段、枚举变体与 doc 注释；新增项均为文件内私有
  （`PrimitivePlan`、`ElementAssembly`、`CoreTerminalPlan`、`ElementTerminalPlans`、`UnionFind`、
  `ElementScope`、`plan_element`/`build_primitive`/`primitive_terminals`/
  `electrical_terminal_nets`/`plan_core_terminals`/`plan_all_core_terminals`/`group_node_id`/
  `eval_element_*`/`element_diagnostic`、`install_element`/`rehome_core_node`/
  `apply_terminal_moves`/`merge_core_node`/`node_referenced`/`remove_node_if_orphaned`）。未改动
  `ccineud-common` 与 `ccineud-core`。
- **决定**：
  - **先算后写**：`plan_element` 求值全部表达式、检查定义/实例形状并算出每个原语的端子到内部网
    映射；`install_element` 只做不会失败的节点规划与提交。`new_element = plan + install`；
    `update_element = plan → delete_element → install_element`，因此参数非法时旧绑定与 core 元件
    原样保留（实测绑定未写入）。诊断码：表达式/参数问题 `InvalidParameter`，结构/定义不符
    `InvalidElement`；`Source` 保留变体一律 `InvalidElement`。失败发生在任何 core 元件创建之前，
    所以 `with_element` 目前不会带句柄（没有对应 core 元件可指）。
  - **core 端子顺序**：`Resistor`/`Capacitor` 为 `[in_port, out_port]`；`MutualNetwork` 与
    `Generator` 按 `ports` 顺序展平为「非回流端、回流端」；`Vsc`/`Lcc` 先展平 `ac_ports` 再追加
    `dc_port`。`ResistorNetwork`/`CapacitorNetwork` 的 core 展开是 **n 个输入端 + 1 个共享参考端**
    （矩阵 n×n），与任务提示里的「每个内部网对 2 个端子」不同：内容侧的 n 个 pair 视为
    `(输入, 参考)`，要求所有 pair 的第二个网相同，否则报 `InvalidElement`（core 侧没有逐端口回流端）。
    `Generator` 的相数取 `ports.len()`、`Vsc`/`Lcc` 取 `ac_ports.len()`。
  - `ElementPrimitive::MutualNetwork` 没有逐端口串联电阻字段，按 0 Ω 构造（`vec![0.0; ports]`），
    即理想绕组；`Generator::p`、`Lcc::n_bridges` 用 `eval_u32`（只接受 `U32`），`Lcc::inverter` 用
    `eval_bool`，其余 `F64`。`Function` 的形参解析遇到 `ParamSource::LineLength`/`Output` 直接报诊断
    （元素不可用）。
  - **元素节点计划**：每个不同的 `ElementNodeId` 一个 unit，每个已接线的网一个 unit，经端口
    union；每个分量的代表优先取「最小已装配网」现有的 core 节点（没有则新建节点）。若元素把两个
    已经落在不同 core 节点上的网短接，还要合并这些既有节点；`install_element` 用第二层
    union-find 先求出既有节点的合并闭包，再应用，避免「一个分量吸收的节点仍被另一分量引用」
    时把绑定写成已删除节点（有专门用例覆盖链式合并）。合并由 `merge_core_node` 完成：全 netlist
    扫描把被吸收节点上的**所有**端子改接（因此接地电阻、线路支路都自动跟随），再重写绑定、
    删除节点。
  - **`attach_terminal`**：只做合并。代表节点取目标网的节点（网没有绑定时把该端口组节点登记为
    网节点），全 netlist 端子迁移 + 绑定改写，最后 `remove_node`。
  - **`detach_terminal`**：从**编辑后的世界**重算受影响节点的零阻抗分量——成员是绑定到该节点的
    网与端口组，边是「网 ↔ 世界仍挂在该网上的端口组」；含最小网的分量保留原节点，其余分量各
    `add_node()`。端子迁移用节点创建前算好的 `CoreTerminalPlan`（按定义重算每个电气/接地原语的
    端子归属），因此失败不会留下半成品。端口组共享内部网的多端口元件（如 bus 两个抽头接不同网）
    也按世界连通性正确拆分/保留。
  - **`delete_element`**：先 `plan_all_core_terminals`（跳过被删元素）把剩余元素的端子结构算好，
    再删除绑定与 core 元件；对元素用过的每个节点做同样的分量重算（这正是删除「内部短接元件」时
    把原来被它短接的网重新拆开的地方）；最后只删除「无任何绑定引用且无端子」的节点（网引用自身
    节点，因此不会出现悬空网，也就无需单独搬网）；接地支路全消失时清 preferred reference 并删除
    earth。对未建模的元素是幂等空操作。
  - **`new_net`** 幂等；`delete_net` 只删绑定，且仅当没有别的绑定引用该节点、节点上也没有端子时
    才 `remove_node`。
- **验证**：
  - `cargo check --workspace --tests` 通过；`cargo test -p ccineud-main --lib` 7 通过；
    `cargo test -p ccineud-common --features content` 35 通过；`rustfmt --check`（该文件）无差异；
    `cargo clippy -p ccineud-main --lib --tests` 对本文件无警告。
  - 新增 `world.rs` 的 `#[cfg(test)] mod tests`：内置包 bus/breaker/load 的装配与接线（节点合并、
    `port_node`/`net_node` 形状、`commit`、`update_element` 后形状不变、`delete_element` 后网仍在）；
    bus 双抽头接两网时的零阻抗合并、detach 拆分、再 attach 合并；删除内部短接元件后两网重新拆开；
    「一个分量吸收的共享节点被另一分量引用」的链式合并（自定义行为包）；参数类型错误的
    `new_element` 返回非空诊断且绑定/core 均未写入；自定义接地元件下两只接地电阻共享 earth、
    earth 为唯一 preferred reference、删到最后一支时 earth 被删除。
- **遗留**：
  - 线路：`attach_terminal` 的合并与 `install_element` 的合并都按全 netlist 端子迁移，线路支路会
    跟随；但 **split** 路径（`detach_terminal`、`delete_element` 的重算）只迁移元素所有（电气/接地
    原语）的端子，线路支路端子不会搬到拆分出的新节点。8b 实现线路后需让受影响的线路重建
    （例如在端口节点变化后调用 `update_line`）或扩展 `apply_terminal_moves`；`LineBinds` 不存节点，
    当前无线路时不受影响。
  - 节点回收是保守的：若节点上仍有未归属的端子（将来只有线路会出现），不删除节点，可能留下
    临时孤立节点；8b 的 `check_invariants` 需把它按「绑定覆盖」而非「无孤立节点」来检查。
  - `ResistorNetwork` 的「所有 pair 共享同一回流网」约定、`MutualNetwork` 的 0 Ω 串联电阻都是
    内容侧当前形状决定的；若以后内容要逐端口回流端或绕组电阻，需要 core 侧或内容侧新增字段。
  - `new`/`load`（8b）应继续复用本轮方法：先 `new_net` 全部网，再 `new_element` 全部元素，再
    `new_line`，最后一次 `commit`；earth 由第一个接地支路创建并设为 preferred reference。

### 阶段 8b：main 线路装配、整世界构建与输出

- **范围**：`ccineud-main/src/world.rs` 剩余的 12 处 `todo!()`：`new`、`move_element`、`new_line`、
  `update_line`、`delete_line`、`state_info`、`diagnostics`、`save`、`load`、`outputs`、
  `diagnostics_to_wire`、`check_invariants`。未改动任何既有签名、字段、枚举变体与 doc 注释；
  新增项均为文件内私有（`LineAssembly`、`LineScope`、`assemble`、`plan_line`、`install_line`、
  `line_endpoint_nodes`、`port_node_of`、`earth_node`、`remove_earth_if_unused`、
  `sync_line_terminals`、`diagnostic_target`、`carrier_slots`、`terminal_currents`、
  `terminal_current_at`、`node_voltage`、`output_slot`、`issue_code_number`、
  `bound_core_element_is_live`、`ground_branch_returns_to_earth`、`line_scope`、`eval_line_f64`、
  `build_error_to_restore`）。`ccineud-common` 与 `ccineud-core` 未改动。
- **决定**：
  - **线路端子约定**：`LineBinds::branches = [串联支路, from 端并联电容, to 端并联电容]`，
    `LineBinds::ground = [from, to]`；每个端点节点是 `from_port`/`to_port` 所属元素的
    `ElementBinds::port_node[port]`，由 `line_endpoint_nodes` 统一解析（`new_line`/`update_line`
    用它接线，`outputs` 用它取端点电压，拆分路径用它搬线路端子，`check_invariants` 用它校验）。
    串联支路 `MutualNetwork::new(vec![r], l, I1)` 两端子接两端点；并联电容
    `CapacitorNetwork` 1×1 的输入端子接端点节点、参考端子接新建私有节点；
    每端一只接地电阻把该私有节点接到共享 earth（由第一只接地电阻创建并设为 preferred reference，
    最后一支消失时删除，复用 8a 的 earth 生命周期）。
  - **特性求值**：`resistance`/`l`/`shunt_capacitance`/`grounding_resistance` 视为总量，直接对实例
    参数与 `World::line_length_m`（米）求值，不再乘/除长度或 1000；`ParamSource::Output` 报
    `InvalidParameter`，参数个数不符报 `InvalidParameter`，长度不可导出报 `InvalidConnection`，
    非有限结果报 `InvalidParameter`。`new_line = plan + install`、`update_line = plan → delete →
    install`，失败不留下半装配。
  - **退化参数**：零电容、零接地电阻**不特判跳过**，按 doc 装配。内置 `line.overhead` 的
    `shunt_capacitance = 0`、`grounding_resistance = 0` 装配成功且一次 `commit` 通过；零长度线路
    （`r = 0`、`l = 0`，`MutualNetwork` 退化为纯代数约束）也装配成功。core 未拒绝这些组合，
    因此没有静默跳过，也没有偏离 doc 的处理。
  - **拆分路径的线路端子**：8a 的 `detach_terminal`/`delete_element` 的节点重算只搬元素端子；
    新增 `sync_line_terminals`，在两个拆分路径末尾按当前绑定把每条线路的串联支路端子与该端
    并联电容输入端子重新接到端点节点（参考节点与接地电阻不动）。合并路径
    （`merge_core_node`）本来就搬全部端子，无需处理。`check_invariants` 额外校验这四个端子确实
    落在端点节点上，因此漏接线会立即报错。
  - **`new`/`load`**：共用私有 `assemble`：先 `config.validate()`，再 `Circuit::new`，按
    nets → elements → lines 调用本轮方法（它们填 `bindings`），最后 `commit()` 一次；装配失败
    → `Content(diagnostics)`，commit 失败 → `Compile`。`load` 先解 `Config` 并校验、再解 `State`，
    用同一 `assemble` 重建 netlist/bindings，把 `RestoreError` 映射为
    `Core(InvalidNetlist/InvalidInitialPlan)`，然后 `netlist.clone()` +
    `Circuit::from_netlist_and_state` 安装存档状态；恢复后 `primed = true`、
    `scheme = Trapezoidal`、`scheme_window_left = 0.0`。`save` 依次编码 `config()` 与 `state_ref()`。
  - **`outputs`**：元素按槽位升序、线路按槽位升序写入；`out` 覆盖写并复用每个槽的 `values`
    容量。元素每端口 6 值，电压取端口节点电压，电流按「每个 owned core 元件（含接地电阻）的每个
    端子按其节点归到 `port_node` 相同的所有端口」求和；线路每端一列，只取该端串联支路端子与
    该端并联电容输入端子，反射端不参与。组结构由 `ElementData` 变体推导（两端口元件一组两端子、
    网络类全部端子同组且参考端最后、互感/接口元件相邻两两成组）；返回端子电流取同组载流端子
    之和的相反数。
  - **`diagnostics_to_wire`**：severity 全 `Critical`；code 按 `IssueCode` 声明顺序 1–6；message 用
    核心英文消息；time 用入参；target 用一次绑定扫描反查（先 `elements`：元素 `prim_element`/`ground`
    → 元素、线路 `branches`/`ground` → 线路；再 `nodes`：`bindings.nets` 的值 → 网，元素的
    `net_node`/`port_node` → 元素），世界句柄再经 `ids` 翻译，取第一个可解析者。
  - **`check_invariants`**：按「每个活世界对象都有绑定、每个绑定都指向活对象」检查，不要求没有
    孤立节点（8a 的节点回收是保守的）；另查元素/线路的绑定向量长度与定义一致、核心句柄存活且
    端子全连接、线路支路类型与端点端子位置、接地电阻确为电阻且第二端子接 earth、earth 存在当且
    仅当存在接地支路且是唯一 preferred reference。
  - `move_element`：按世界槽位升序找出端点或 waypoint 引用该元素的线路并逐条 `update_line`。
- **验证**：
  - `cargo check --workspace --tests` 通过（仅既有 warning）；`cargo test -p ccineud-main --lib`
    12 通过；`cargo test -p ccineud-common --features content` 35 通过；`cargo test -p ccineud-core`
    6 通过、2 ignored；`rustfmt --check`（该文件）无差异；`cargo clippy -p ccineud-main --lib
    --tests` 对本文件无警告。
  - 新增 `world.rs` 用例：内置 bus×2 + `line.overhead` 的整世界 `new`（零电容/零接地电阻装配、
    earth、`commit`、`outputs` 列数与有限性、`diagnostics`、`state_info`、`save`→`load` 往返与
    `check_invariants`、`diagnostics_to_wire` 的 code/target 反查）；`move_element` 后线路重建
    （电感随长度增大）；零长度线路装配；删除线路后支路与 earth 清理；拆分（`detach_terminal`）
    后线路端子跟随新端点节点。
- **遗留**：
  - `line.overhead` 的并联电容为 0，core 仍为每个端点保留一个电容网络/参考节点/接地电阻：
    结构上多出 3 个节点与 2 个零电流支路。这是 doc 规定的按定义装配，不是冗余可以随意省略。
  - 线路端点若所在元素尚未装配（例如元素装配失败后线路仍存在），`new_line`/`outputs` 报
    `InvalidConnection`；文档路径会先 fault，不会走到这里。
  - `check_invariants` 不校验核心元件是否逐一被绑定覆盖（`CircuitBindings` 的 doc 允许存在无世界
    对应物的内部辅助元件），只检查绑定侧与活对象覆盖。

### 阶段 9：main 循环成员

- **范围**：`clock.rs`（`TickRateManager::set_target_tps`、`Clock::tick`）、`host.rs`
  （`FileIoManager::{read,write,publish}`）、`content.rs`（`validate_packs`、`preset_infos`）、
  `game.rs`（`Game::reload_content`、`Game::shutdown`）、`connection.rs`
  （`ClientConnection::{on_data,send}`、`ConnectionManager::tick`）。`document.rs` 不在本轮范围，
  因此只做编译检查与局部单测，不做端到端（握手快照会调用仍是 `todo!()` 的 `ServerWorkspace::snapshot`）。
- **时钟基准**：每次循环先把 `ticks` 加一（与是否有时钟事件无关），再在批次里取最后一个
  `HostEvent::Clock`：无事件 → `wall_dt_ms = 0`；首个事件只记 `last_millis`（delta 0）；之后用
  `saturating_sub` 求差（时间倒退自然得 0）并 clamp 到 `MAX_WALL_DT_MS`，同时把基准更新为当前值。
  `set_target_tps` 拒绝 `<= 0`、`NaN`、`±inf`，失败不改旧值。
- **flush 策略**：连接层 tick 末尾按 `ConnectionId` 升序逐个 `take_outbox`。`Closing` 会话
  **无条件** `host.send` 一次（空 outbox 也发，满足 SMK-10 的「outbox 多刷一次」）；非关闭会话只在
  outbox 非空时发。`Closing` 会话 flush 后 `remove` 并向宿主 `close_connection`：`Host::close_connection`
  的 doc 要求 main 自己决定关闭的会话通知宿主，SMK-3 也断言一次关闭。`shutdown` 同理：全部会话先
  `close()`，各 flush 一次、各 `close_connection` 一次，最后清空表；队列里未发布的文件请求不发布、
  不等待完成，随 `Game` 丢弃（不重置 `FileIoManager`，否则请求 id 会被复用）。
- **Fatal 映射与发送策略**（D-1）：`BadPacket=1`、`UnknownMessage=2`、`OutOfPhase=3`、
  `VersionMismatch=4`、`PacketTooLarge=5`、`OutboxTooLarge=6`、`OutboxOverflow=7`；
  `message` 一律取 `ConnectionError` 的 `Display`。协议错误一律「先 `send(Fatal)` 再 `close()`」。
  业务消息 `send` 返回 `TooLarge`/`Full` 时不再重试该消息：尽量补一条 `Fatal{6}`/`Fatal{7}`
  （`Full` 时若 outbox 余量还放得下这个小帧就会成功，否则静默丢弃），然后 `close()`。
  已关闭会话在本 tick 内到达的 `Message` 直接丢弃，避免同一 tick 内重复 `close_connection`。
- **其他决定**：
  - `validate_packs` 按本轮指令的固定顺序：包名唯一 → schema → 跨表 `validate()` → 内容哈希 →
    默认预设可解析。这与文首「阶段 9」预设的「schema → 跨表 → 默认预设 → 哈希 → 包名唯一」不同，
    以本轮任务说明为准（先报重复包名，便于定位装配脚本错误）。schema 不符没有专用
    `ContentIssueCode`，取最贴近的 `HashMismatch`（schema 本身参与内容哈希）。
  - `on_data` 成功后把解出的消息推进 `incoming`，tick 内排空逐条分发；遇到首个错误即发 `Fatal`、
    关闭会话并丢弃该会话剩余消息。
  - 握手的三连发（`Welcome`、`ContentCatalog`、`snapshot()`）与所有回包共用 `send_or_close`：
    任一条队列失败即关闭会话，且不把 `Ready` 写回已关闭的会话。
  - `reload_content` 在 `load` + `validate_packs` 都成功后才替换 `self.packs`，然后向所有 `Ready`
    会话按连接 id 升序补发 `ContentCatalog`（目录只构造一次，按会话克隆 `packs`）。
  - 新增的辅助项都是 `pub(crate)`/私有：`ClientConnection::send_or_close`、
    `ConnectionManager::shutdown`，以及模块内的 `dispatch`/`fail`/`fatal_code`/`fatal_message`/
    `map_channel_error`；没有新增 `pub` API，也没有改动既有签名与 doc 注释。
- **验证**：`cargo check --workspace --tests` 通过（仅 `document.rs` 既有的 dead_code warning）；
  `cargo test -p ccineud-main --lib` 30 通过（本轮新增 clock 5、host 2、content 6、connection 5）；
  `cargo test -p ccineud-common --features content` 35 通过；`cargo test -p ccineud-core` 全绿；
  本轮五个文件的 `rustfmt --check` 无差异；`cargo clippy -p ccineud-main --lib --tests` 对本轮文件
  无警告。
- **自测覆盖**：时钟首事件 delta 0 / 后续取差值 / 批次内最后事件生效 / 超限 clamp / 倒退取 0 /
  无事件 delta 0 且 `ticks` 自增 / 非法速率；`FileIoManager` id 从 0 自增且发布后不复用、
  `publish` 按入队顺序分流读写并清空；内建包 `validate_packs` 通过且目录里 `builtin` 的默认预设为
  `preset.flat`、`preset_infos` 含 `preset.flat` 与 10 m；重复包名 / 坏 schema / 坏哈希 / 悬空
  默认预设各报对应错误；`send` 的 `Closing`/`TooLarge`/`Full` 映射，`on_data` 的解码 /
  `BadPacket` / `PacketTooLarge` 映射，握手前 `Ping` → `Fatal{3}` 且关闭一次，版本不符 →
  `Fatal{4}` 且无目录，同一批次重复 `Connected` 关闭旧连接一次。
- **遗留**：握手成功路径（`Welcome` → 目录 → `workspace.snapshot()`）、`ListPresets` 与 intent
  发布依赖 `document.rs`，本轮无端到端测试，由阶段 10–15 覆盖；`Game::tick` 的意图「慢一 tick」
  语义未在本轮验证。


### 阶段 10：main 文档运行时

- **范围**：`ccineud-main/src/document.rs` 的 `ServerDocumentPart` 全部 10 个 `todo!()`：`new`、
  `apply_sim_command`、`build_frame`、`check_invariants`、`apply_update`、`apply_requests`、
  `apply_steps`、`assign_identities`、`replay`、`tick`。`ServerWorkspace`、`storage`、
  `WorkspaceError::{code,message}` 保持 `todo!()`。未改动任何既有签名、字段、枚举变体与 doc 注释。
- **决定**：
  - **请求 → 原语更新的只读转换**：`apply_requests` 先对每条请求只读当前 `world` + `ids`
    规划出 `WorldUpdate` 序列与新对象身份，再整条交给 `apply_steps`；世界与 circuit 的变更只由
    `apply_steps` 完成，避免同一改动应用两遍。`FreshIds` 记录本次请求列表刚分配的身份，后续请求
    解析到它们即 `UnknownIdentity`，从而天然拒绝同批互引（不克隆 `World`/`DocumentIds`）。
  - **`Create` 的身份分配**：`NewElement`/`NewLine`/`NewLineGroup` 在规划阶段分配 `ObjId`，
    `NewNet` 由 `ConnectElement` 的两端都未连接时分配；`NewLine`/`SetLineSchematic` 的
    `schematic: None` 用 `World::derive_line_schematic` 只读推导一次。新身份在 `apply_steps`
    里先检查 `is_fresh`，对象创建成功后才 `bind`，删除时 `remove`。
  - **原语序列顺序**：元素 = `NewElement` + 可选 `ElementName` + 每个参数一条 `ElementParam`；
    线路 = `NewLine`（含参数/名称/分组/路线）+ 可选 `LineName` + 每条参数一条 `LineParam` +
    可选 `LineGroupSet`；`ConnectElement` 按 `World::connect` 策略映射成 `NewNet`+`Connect`、
    单条 `Connect`、空序列（同网幂等）或「被并网全部终端逐条 `Connect` + `DeleteNet`」；
    `Disconnect` 在网只剩一个终端时补 `DeleteNet`；`RemoveElement` 先只读检查线路占用，再发
    每个已接端口的 `Disconnect`、变空网的 `DeleteNet`，最后 `ElementRemoved`。`RemoveElement`
    的「变空」按「该网所有终端都属于这个元素」判断（覆盖同一元素的多个端口接在同一网的情况）。
  - **世界先、circuit 后**：`apply_step` 先改 `shared.world`（世界方法需要看到已改后的状态），
    再镜像 `WorldCircuit`；名称/示意坐标/分组/地形只改世界，参数、移动、端点/waypoint、增删对象、
    网与端子的变更同时更新 circuit。地形与仿真状态不碰 circuit。
  - **非事务前缀**：任何一步被世界拒绝时，之前已应用的前缀仍有效；`apply_steps` 对前缀
    `commit()` 一次并把前缀的 `DocumentDelta::World` 排进 `pending_updates`，然后返回错误。
    已应用到世界但 circuit 装配失败（`Diagnostics`）或 commit 失败（`CompileError`）的更新也照常
    广播（该条 `WorldUpdate` 仍入队），文档置 `Faulted`、清空 pending 步进时间并排一条
    `Sim` delta；不回收世界改动。commit 失败后下一次成功 commit 是恢复路径（置回 `Paused`）。
  - **dirty / Meta**：任一被接受的世界更新在 `dirty` 从 `false` 变 `true` 时排恰好一条
    `Meta { title, path, dirty: true }`；之后同一前缀不再重复。仿真命令与时间推进不标脏。
  - **仿真命令**：`Run` 仅 `Paused`（清 pending）、`Pause` 仅 `Running`（清 pending）、
    `Step { seconds }` 仅 `Paused` 且正有限（累加 pending）、`CancelStep` 直接清空、
    `SetStartTime` 校验 `[0, 86400)`；`Faulted` 的 `Run`/`Step` 与错误相位一律
    `BadParameter`，非法参数不改状态。每条被接受命令排一条 `DocumentDelta::Sim`。
  - **`build_frame`**：`WorldCircuit::outputs` 写入局部 `Vec<OutputColumn>`（`ServerDocumentPart`
    字段不可改，暂时不复用每文档缓冲），经 `ids` 翻译成 `FrameColumn`（`terminal_count =
    values.len() / 6`），解析不到目标身份的列跳过；列按 `FrameTarget` 排序，`time` 取镜像
    `sim.time`。
  - **`check_invariants`**：先 `World::check_invariants`（地形/仿真），再
    `WorldCircuit::check_invariants`（映射 `Invariant`），最后双向检查 `ids`：每个活对象都有身份、
    每个身份都指向活对象；失败映射 `WorkspaceError::Invariant`（世界自身错误经 `From` 保留
    `World`/`Terrain` 变体）。
  - **`assign_identities`**：清空 `DocumentIds` 后按 `nets → elements → lines → line_groups`
    的槽位升序为每个活对象 `allocate_id` + `bind`，确定性且不写回世界。
  - **`replay`**：先全部 `NewLineGroup`，再元素（`NewElement` + `ElementName` + 每个参数
    `ElementParam` + `ElementSchematic`），再每个网 `NewNet` + 其全部终端 `Connect`，最后线路
    （`NewLine` + `LineName` + 每条参数 `LineParam` + `LineSchematic` + 可选 `LineGroupSet`），
    对象均按槽位升序；解析不到身份的终端/线路跳过，正常不变量下不会发生。
  - **`tick`**：按五步顺序。`Faulted` 清 pending 后直接返回；`Running` 做
    `steps_per_tick` 个 `dt = 1/(target_tps·steps_per_tick)` 的标称步；`Paused` 在
    `pending_sim_time` 内做同样的标称步并递减（每 tick 至多 `steps_per_tick` 步，余量跨 tick
    保留；用 `dt·1e-9` 容差吸收浮点残差，最后不足一步的余量整步执行后清 0）。推进失败时把
    `advanced` 计入 `sim.time`、fault、排一条 `Sim`，若有推进则出帧后停止；成功时合并一条
    `Sim`，有推进或 `frame_requested` 时出帧并把 `last_frame` 记为最近一帧、清 `frame_requested`；
    最后刷新 diagnostics（core 列表经 `diagnostics_to_wire` 与上次比较，变化才广播）。帧与
    diagnostics 按连接 id 升序发给 `Ready` 会话。
- **验证**：
  - `cargo check --workspace --tests` 通过（仅 `document.rs` 既有的 dead_code 警告）。
  - `cargo test -p ccineud-main --lib` 36 通过（本轮新增 6 个 `document.rs` 用例）；保留原错误
    `Display` 用例。
  - `cargo test -p ccineud-common --features content` 35 通过；`rustfmt --check`（`document.rs`）
    无差异；`cargo clippy -p ccineud-main --lib --tests` 对本文件只剩阶段 11 才使用的
    `ids`/`PendingFileRequest`/`ServerWorkspace` 字段的 dead_code 警告。
  - 新增自测覆盖：元素/网/线路创建与 `created` 下标、`check_invariants`、`replay` 的
    `NewElement`/`NewNet`/`Connect`/`NewLine` 计数；中途失败的前缀与 `partial.request_index`；
    同批互引 `UnknownIdentity`；仿真命令相位与参数校验；paused 首帧、`Run` 后 `1/target_tps`
    推进、`Step{0.5}` 跨 tick 消耗；`assign_identities` 覆盖全部活对象。
- **遗留**：
  - 集成用例 SIM-3「无 Clock 事件的 tick 不推进」未在本轮实现：`ServerDocumentPart::tick`
    只接收 `TickInfo`，而 `Clock` 的首个事件 `wall_dt_ms` 为 0，无法与「无事件」区分；
    建议由下一轮 `ServerWorkspace::tick` 按批次是否含 `HostEvent::Clock` 决定是否调用文档
    tick（或另行约定首事件基准），否则仅在文档内按 `wall_dt_ms > 0` 门控会让首个时钟 tick
    不推进。
  - `build_frame` 每帧新建局部 `Vec<OutputColumn>`；`ServerDocumentPart` 字段冻结，按文档复用
    缓冲留作性能遗留。
  - core 装配失败的更新会让世界比 circuit 多一个对象，文档已 fault；恢复依赖后续成功 commit。
  - `RemoveElement` 的 `DeleteNet` 采用「摘除该元素全部终端后网为空」，比任务文字「只挂一个
    端子」略宽（覆盖同一元素多端口同网），不改变副本一致性。

### 阶段 11：main 工作区与存档

- **范围**：`ccineud-main/src/document.rs` 剩余的 8 处 `todo!()`：`ServerWorkspace::{apply_command,
  insert_document, snapshot, tick}`、`storage::{encode, decode}`、
  `WorkspaceError::{code, message}`。`ServerDocumentPart` 及其私有辅助保持不变；未改动任何既有
  签名、字段、枚举变体与 doc 注释，只新增私有函数。
- **决定**：
  - **`NewDocument` 的校验顺序**：稳定包名（`find_pack`）→ 预设（`preset: Some(key)` 在该包
    `map_preset` 里 `find`；`None` 取 `default_preset`，缺失或句柄不解析都算 `BadParameter
    ("preset")`）→ `settings.config.validate()`（在任何文档存在之前）→ `World::new` +
    `apply_preset`（地形错误 → `Terrain`）→ `WorldCircuit::new`（`Config` →
    `BadParameter("settings.config")`，`Content`/`Compile` → `Core(Display)`）→
    `ServerDocumentPart::new`。失败路径不插入、不消耗 `DocId`；标题 `name` 或
    `untitled {next_doc + 1}`。错误码按 D-1：包/预设/配置分别落在 `BadParameter` 的具体
    参数名上（code 10），地形 4–6，装配 12。
  - **文档身份**：`insert_document` 用 `DocId::new(next_doc)` 追加到 `ws`，成功后才自增；冲突
    → `Occupied`，身份永不复用。`CloseDocument` 在 `apply_command` 内立即 `ws.remove` 并返回
    `CommandOutcome{doc: Some(doc)}`，因此同批后续命令、后续 tick 的 `Save` 都看到 `Vacant`/
    已退休；tick 负责广播 `CloseDocument`、把该文档在途 `Save` 逐个回失败 `Saved{code: 1}` 并从
    `pending_files` 删除，步骤 6 的移除成为幂等兜底（文档已不在 `ws` 中）。
  - **Clock 门控（SIM-3）**：`ServerWorkspace::tick` 先判断本批 `events` 是否含
    `HostEvent::Clock{..}`，不含则整段跳过步骤 4（不推进、不出帧、不刷新 diagnostics）；
    `ServerDocumentPart::tick` 本身不接收事件批次，无法自行区分「无事件」与「首个时钟事件」，
    所以门控放在工作区。代价是 `RequestFrame` 的即时帧也等到下一个带 Clock 的 tick。
  - **存档布局**：`MAGIC`（16 字节）→ `u16` `VERSION`（小端）→ `SharedDocumentPart`（内部即
    `World`：行为包、地形、`SimState`、各 arena）→ `WorldCircuit::save`（core 配置 + 运行状态）。
    `decode` 先查 magic（`Malformed`）再查版本（`VersionMismatch{found, expected}`），然后
    `SharedDocumentPart::decode`（失败 `Malformed`）→ 内容哈希校验（`content_hash !=
    recompute_hash()` → `ContentMismatch`，落实模块 doc 的「checks schema and content hash」，
    也让 D-1 的 code 3 可达）→ `WorldCircuit::load`（`Codec → Malformed`、`Config →
    InvalidConfig`、`Core → StateMismatch`）→ `ServerDocumentPart::new`（失败 `Malformed`）→
    归一化 `sim.status = Paused`（`sim.time` 保留存档值）、`frame_requested = true`、
    `assign_identities`。`Settings` 不进存档，`StepControl` 由调用方传入。
  - **Open 应答时机**：`FileIntent::Open` 慢一 tick；工作区在步骤 3 只对仍 `Ready` 且本批未断开
    的连接排 `FileIoManager::read`；读完成在到达它的 tick 的步骤 1 内解码并插入，随后按连接 id
    升序向全部 `Ready` 会话发 `NewDocument` + `replay`，并给发起会话回一条
    `CommandResult::Applied{doc: Some(id), created: vec![]}`。失败回 `OpenFailed`：宿主
    `NotFound/Io/TooLarge/Cancelled` = 7–10，`StorageError` 1–6；发起会话已不在则由发送辅助静默
    丢弃。打开文档的标题取请求路径 basename 的「最后一个 `.` 之前」部分（`/`、`\` 都当分隔符），
    `path = Some(请求路径)`、`dirty = false`。
  - **Save 应答时机**：`FileIntent::Save` 在步骤 5（编辑都应用之后）解析目标：文档不存在/已退休
    → `Saved{ok:false, code:1}`（不碰宿主）；路径取意图的 `Some(path)`，否则文档现有 `path`
    （都没有 → `Saved{ok:false, code:1}`，不碰宿主）；随后 `storage::encode`（失败
    `Saved{ok:false, code:6}`）并 `FileIoManager::write`，记
    `PendingFileRequest::Save{connection, request, doc, path}`。写完成在到达它的 tick 内处理：
    成功 → 文档存在则 `path = Some(记录的路径)`、`dirty = false` 并排一条
    `DocumentDelta::Meta`（由步骤 7 广播），回 `Saved{ok:true, code:0, path:Some(path)}`；失败
    → 只回 `Saved{ok:false, code:宿主码, path:None, message:Some(Display)}`，不改元数据。同一请求
    只回一条（完成时先从 `pending_files` 移除）。
  - **编码快照语义**：字节在 workspace tick 内生成，因此**第一次**保存写出的文件里 `path` 仍是
    `None`（路径元数据要等写成功才更新）；重开时由请求路径覆盖 `path`、由文件名主干覆盖标题，
    所以不影响往返结果。这一行为与 D-3「编码在该 tick 完成、完成事件到达的 tick 才回 `Saved`」
    一致。
  - **广播与发送**：新增私有辅助 `send_message`（存在会话才发，outbox 拒绝时走
    `ClientConnection::send_or_close`，与连接层的关闭策略一致）、`broadcast_document`（
    `NewDocument` + 完整 `replay`）、`new_document_message`、`saved_failure`、
    `host_error_code`、`storage_error_code`、`file_stem`；`snapshot` 复用
    `new_document_message`。步骤 7 按 workspace 顺序逐文档 `take_updates`，每条 delta 按连接 id
    升序广播 `DocumentUpdate`；无 `Ready` 会话时同样清空队列（迟到会话靠快照补齐）。未新增
    `pub` API。
- **验证**：
  - `cargo check --workspace --tests` 通过（仍只有 `document.rs` 既有 `ids()` 的 dead_code
    warning）。
  - `cargo test -p ccineud-main --lib` 42 通过（`document.rs` 13 个用例：保留上一轮 7 个，新增
    6 个）。
  - `cargo test -p ccineud-common --features content` 35 通过；`cargo test -p ccineud-core`
    165 + 42 通过（5 个测试目标全绿）；`cargo test -p ccineud-main --no-run` 四个集成目标
    均可构建；`rustfmt --edition 2021 ccineud-main/src/document.rs` 无差异。
  - 新增自测覆盖：13 个错误的 `code()` 与 `message() == to_string()`；用 `BuiltinProvider` +
    `ConnectionManager` + `FileIoManager` + 内存假 `Host` 跑通「建文档 → 编辑（两轮，先元素后
    线路）→ tick 收到 `Applied` 与 `DocumentUpdate` → 迟到会话快照含 `NewDocument` + replay →
    Run 后 5 个时钟 tick 推进 0.5 s → 保存字节入假宿主 → `storage::decode` 回来断言地形 /
    仿真时间 / status=Paused / 对象数量与身份不变量」；非法包名 / 预设 / 缺省预设 / 非法配置
    各自报错且不留下文档、不消耗身份；关闭后旧 `DocId` 的编辑与求帧命令被拒（`Vacant`）、新
    文档得到新身份；`OpenDocument` 成功路径（标题取主干、path、Paused、Applied + 广播）；缺失
    文件（code 7）与坏 magic（code 1）的 `OpenFailed` 且不插入半解码文档。
- **遗留**：
  - `ServerDocumentPart::ids()` 仍无调用者（dead_code warning 不变）；按本轮约束不改动该类型
    的访问器，留待后续确实需要按文档读身份表的模块使用或在下一次允许改动时删除。
  - 步骤 6「移除已关闭文档」在 `apply_command` 即时退休后实际为 no-op，保留为与 tick doc 的
    阶段顺序一致的幂等兜底。
  - 无 Clock 的批次整段跳过文档 tick，因此 diagnostics 也不会刷新；SIM-3 只要求「不推进、不
    出帧」，若将来要求空批次仍刷新诊断，需要拆分 `ServerDocumentPart::tick`（本轮不允许改）。
  - `OpenFailed` 的 `ContentMismatch`（code 3）与 `StateMismatch`（code 5）没有专门构造的
    坏存档用例（需要精确篡改行为表/运行状态字节），仅由映射代码覆盖；集成套件 EDT-14 会补齐。
  - `ccineud-main/tests/*` 的 45 个用例仍是 `todo!()`；本轮只补库内单测，端到端集成验收在
    阶段 12–15。

### 阶段 12：main 冒烟集成测试

- **范围**：`ccineud-main/tests/smoke.rs` 的 11 个 `todo!()` 用例体（SMK-1 … SMK-11）。未改动
  用例签名、名字、编号与 doc 注释，未改动 `tests/harness/{mod,host}.rs`、其它三个套件与两个
  crate 的产品代码。新增项仅为文件内私有辅助：`sent_messages`（用 `FakeHost::sent_total` +
  `Splitter` + `ServerToClient::decode` 解出带顺序的完整出站流）、`packet`（给裸载荷加长度前缀）
  与 `create_element`（走 `h.edit` + `idle_tick` 建一个母线元素并返回其 `ObjRef`）。
- **覆盖**：
  - SMK-1 读 `packs()` 断言唯一 `builtin` 包与 `preset.flat` 默认预设，空迭代无帧/无读写/无关闭。
  - SMK-2 用带序解码断言 `Welcome` → `ContentCatalog`（`builtin` + `preset.flat`）、空 workspace
    无 `NewDocument`，随后 `Ping` 得到回显。
  - SMK-3 版本 `PROTOCOL_VERSION + 1` 只得到一条 `Fatal{code:4}` 与一次 `close_connection`；
    另一会话仍握手且快照为空。
  - SMK-4 未握手发 `Command` 得到 `Fatal{code:3}`、无任何 `CommandResult`，另一会话握手后快照
    仍为空（世界未变）。
  - SMK-5 非法载荷使违规会话 `Fatal{code:1}` 并关闭，另一 ready 会话仍能建元素。
  - SMK-6 `max_packet_bytes = 64` 下 128 字节载荷走 splitter 的 `PacketTooLarge`（`Fatal{code:5}`），
    `set_limits` 之前建立的会话仍能 ping。
  - SMK-7 `Pong` 原样回显 nonce、该批次只有一条消息、不产生 `Meta`，且 ping 之前分配的
    `RequestId` 仍能对应下一条回复。
  - SMK-8 首个时钟迭代出首帧后，连续时钟/空迭代不再出帧、无 `Fatal`、无文件请求。
  - SMK-9 迟到会话按序收到 `Welcome`、catalog、`NewDocument`（`untitled 1`、无 path、
    `dirty=true`、`preset.flat` 地形、初始 `SimState`）与 replay；replay 只含当前状态
    （一个 `NewElement` 带移动后的 transform），无 `CommandResult`、无 `ElementMoved` 历史。
  - SMK-10 两会话 + 一在途保存（`pending_writes.len() == 1`）后 `shutdown`：两连接各关闭一次、
    `sent_total` 不变、不 panic；shutdown 后再完成该写请求也没有会话收到 `Saved`。
  - SMK-11 同一脚本在两个独立 `BuiltinProvider`/`Harness` 上运行，逐连接比较 `sent_total`
    字节完全相同（脚本含两会话、握手、建文档、建元素、时钟 tick、保存与文件完成）。
- **发现的产品问题与修复**：无。11 条语义与已实现行为一致，未改动产品代码。
- **偏离 doc/提示的地方**：
  - SMK-10 的「outbox 多 flush 一次」不可观察：`ConnectionManager::tick` 每次迭代末都会清空
    outbox，tick 之间 outbox 必为空，`shutdown` 的额外 flush 送出的是空字节串；`FakeHost` 只
    记录字节、不记录 `send` 调用次数（按约束不能改 harness）。因此按提示用 `sent_total` 判断时
    只能断言「shutdown 前后长度不变、没有重发旧帧」，另补「每连接恰好关闭一次」与「在途写请求
    确实存在、shutdown 后完成它也不产生回复」。这是观察点缺失，不是产品缺陷；若将来需要断言
    flush 次数，需给 `FakeHost` 增加调用计数。
  - SMK-5 的编排：建文档会向所有 ready 会话广播 `NewDocument` + replay，所以违规会话改为在文档
    建好之后再 `connect_ready`，否则其 inbox 会含快照、无法用「恰好一条消息」判断 `Fatal`。
  - SMK-6 的具体上限：`max_packet_bytes` 取 64 以保证握手回复（`ContentCatalog` 约 32 字节载荷）
    仍能发出，超大帧用 128 字节载荷；doc 未规定数值。
  - SMK-2/SMK-9 的顺序断言走 `sent_total` 自行解码：`Inbox` 的高层查询不保留消息顺序，提示也
    允许此路径。
- **验证**：
  - `cargo test -p ccineud-main --test smoke`：11 passed、0 failed。
  - `cargo test -p ccineud-main --lib`：42 passed、0 failed。
  - `cargo test -p ccineud-main --no-run`：四个集成目标（smoke/terrain/edit/simulation）均可构建；
    改动只涉及 `tests/smoke.rs`。
- **遗留**：
  - `tests/{terrain,edit,simulation}.rs` 的 34 个用例体仍是 `todo!()`，留待阶段 13–15。
  - `smoke.rs` 文件头与 `doc/integration-test.md` 的「状态」小节仍描述「用例体为 `todo!()`」，
    属全局文档同步，留到阶段 16 处理（本轮按约束只替换用例体）。
  - `ServerDocumentPart::ids()` 的 dead_code warning 保持原状（阶段 11 已记录）。

### 阶段 13：main 地形集成测试

- **范围**：`ccineud-main/tests/terrain.rs` 的 9 个 `todo!()` 用例体（TER-1 … TER-9）。未改动
  用例签名、名字、编号与 doc 注释，未改动 `tests/harness/{mod,host}.rs`、`smoke.rs`、`edit.rs`、
  `simulation.rs` 与两个 crate 的产品代码。新增项仅为文件内私有辅助：`sent_messages`（同
  `smoke.rs`：`FakeHost::sent_total` + `Splitter` + `ServerToClient::decode` 解出带顺序的出站流）、
  `region`（用 `PalettedContainer::new` 造一个全同状态区域）、`late_terrain`（连一个迟到会话并从
  其 `NewDocument` 取回 `Terrain`）与 `SAVE_PATH` 常量。
- **覆盖**：
  - TER-1 自建 `NewDocument` 命令以观察快照：`tile_size_m = 10`、唯一 `(0,0)` `16×16` 区域、
    256 个 cell 全为 state 0、`(16,0)` 无地形；随后时钟迭代出首帧，断言 `NewDocument` 在
    `sent_total` 中先于该文档的任何帧。
  - TER-2 区域内 `(3,4)` 改 water（state 1）→ `Applied` + 恰好一条 `SetTiles` 回声（内容一致）；
    `request_frame` + 时钟迭代得到一条该文档的 `Frame`。
  - TER-3 `(100,100)` 越界编辑 → code 4、无 `WorldUpdate` 与任何 `DocumentDelta`；迟到会话的地形
    与编辑前逐值相等（`Terrain: PartialEq`），该位置仍无地形。
  - TER-4 先断言内建包 `state_count() == 2`，用 state id 2 编辑区域内 cell → code 5；迟到会话的
    地形与编辑前相等，该 cell 仍为 state 0。
  - TER-5 一批 `[合法 (4,4)→water, 区域外 (100,0)]` → code 4，合法 cell 也未写入（迟到会话地形
    与编辑前相等且 `(4,4)` 仍为 grassland）。
  - TER-6 `NewTerrainRegion`（`(16,0)` `8×8` 全 0）→ `Applied` + `NewTerrainRegion` 回声；迟到
    会话可见两个区域且新区域 `(23,7)` 为 0；`RemoveTerrainRegion{(16,0)}` → `Applied` +
    `TerrainRegionRemoved` 回声，迟到会话只剩预设区域、该 origin 无地形；再删一次 → code 4、无
    更新、地形不变。
  - TER-7 重叠区域（`(8,8)` `16×16`）→ code 6（Invariant）；含 state 9 的区域（`(32,0)` `4×4`）→
    code 5（UnknownTile，状态校验先于几何校验）；两次都无更新，迟到会话地形与之前逐值相等。
  - TER-8 会话 A 改水、加区域、建一个母线元素后，迟到会话 B 的 `NewDocument.terrain` 为改后地形
    （两个区域、水中 cell、其余 0）；B 的 replay 含 `NewElement` 但不含
    `SetTiles`/`NewTerrainRegion`/`TerrainRegionRemoved`。
  - TER-9 会话 A 改一个 cell、加一个区域、`Run` 后跑 3 个时钟迭代（仿真时间前进 0.3 s，从最后
    一条 `Sim` 镜像取存档时间），保存到 `save.ccineud`（`Saved{ok, path}`）；用
    `FakeHost::file` 取字节，在全新的 `BuiltinProvider`/`Harness` 上 `insert_file` 后 `open`：
    重开文档的 `tile_size_m`、两个区域（含新增区域的几何与全 0 cell）、被改 cell 与未改 cell 全部
    一致，`sim.time` 等于存档值、`status == Paused`。
- **发现的产品问题与修复**：无。地形生成、`SetTiles`/增删区域的校验与回声、迟到快照与存档往返
  都与 doc 一致，未改动产品代码。
- **偏离 doc/提示的地方**：
  - 提示把「区域外编辑 / 未知 state / 含非法项的整批」描述为 `Rejected` 回复，实际（且按产品
    设计）一次编辑请求列表的任何失败都走 `CommandResult::PartiallyApplied`，
    `failed_request` 为失败请求下标（这些用例恒为 0）：`apply_requests` 对「计划失败」与「应用
    失败」都记 `partial`，`ServerWorkspace::tick` 只在命令级错误（`Vacant`/`BadParameter` 等）
    才回 `Rejected`；`document.rs` 的 tick 文档也明确「failed edit list → `PartiallyApplied`」。
    `Rejected` 语义（「未改变 workspace」）与 doc 注释一致，故不改产品，用例改用
    `partially_applied(..)` 断言 code 与 `failed_request`，并额外断言无任何 `DocumentDelta`。
  - TER-1 不能用 `Harness::new_document`：该辅助会把 `NewDocument` 随其 `take` 丢掉，无法观察
    快照与顺序，故按 SMK-4/SMK-7 的写法自行 `deliver` 一次 `WorkspaceCommand::NewDocument` 再
    `idle_tick` + `take`。
  - 「区域内 cell 未变」用迟到会话的 `NewDocument.terrain` 验证（提示允许的两种方式之一）；TER-3/
    TER-4/TER-5/TER-7 对编辑前后各取一次快照并整体比较 `Terrain`，比逐 cell 断言更强。
  - TER-8 额外建了一个母线元素，使 replay 非空，从而「replay 只有对象更新、不重复地形编辑」的
    断言不落空。
- **验证**：
  - `cargo test -p ccineud-main --test terrain`：9 passed、0 failed。
  - `cargo test -p ccineud-main --test smoke`：11 passed、0 failed（无回归）。
  - `cargo fmt -p ccineud-main -- --check`：通过（本轮只格式化了 `tests/terrain.rs`）。
- **遗留**：
  - `tests/{edit,simulation}.rs` 的 25 个用例体仍是 `todo!()`，留待阶段 14–15。
  - `terrain.rs` 文件头与 `doc/integration-test.md` 的「状态」小节仍描述「用例体为 `todo!()`」，
    属全局文档同步，留到阶段 16。

### 阶段 14：main 编辑集成测试

- **范围**：`ccineud-main/tests/edit.rs` 的 14 个 `todo!()` 用例体（EDT-1 … EDT-14）。未改动用例
  签名、名字、编号与 doc 注释，未改动 `tests/harness/{mod,host}.rs`、`smoke.rs`、`terrain.rs`、
  `simulation.rs` 与两个 crate 的产品代码。新增项仅为文件内私有辅助：`sent_messages`（同
  `smoke.rs`/`terrain.rs`：`FakeHost::sent_total` + `Splitter` + `ServerToClient::from_bytes`，保留
  到达顺序）、`new_document`（封装 `Harness::new_document` 的 `builtin` + `preset.flat`）、
  `create_bus` 与 `create_line`（各发一次创建请求、`idle_tick`、取回复并解出分配到的 `ObjId`）。
- **覆盖**：
  - EDT-1 自建 `NewDocument` 命令以观察 `NewDocument`：`applied.doc` 有值、`created` 为空；标题
    `untitled 1`、`path = None`、`dirty = false`、`SimState` 为 `Paused`/`time = 0`。`CloseDocument`
    `Applied` 且广播，随后再建文档得到不同 `DocId` 与标题 `untitled 2`。
  - EDT-2 建母线 → `Applied` + 一个 `CreatedObject{request_index: 0, ObjRef::Element}`；仅一条
    `NewElement` 回声，proto/transform/schematic/身份逐一相等；随后用该 `ObjId` 改名成功并得
    `ElementName` 回声。
  - EDT-3 建断路器后改名 → `ElementName`；`SetElementParam(0, Bool(false))` → `ElementParam`
    回声（index/value 一致）；index 99 与 `Value::F64(1.0)` 各回 `partially_applied`、code 7、
    `failed_request = 0`，且两批都无任何 `DocumentDelta`（含 `Meta`）。
  - EDT-4 第一次被接受的编辑只排一条 `Meta{dirty: true}`，第二次编辑无 `Meta`；保存后
    `Saved{ok, path}` + 恰好一条 `Meta{dirty: false, path = "x.ccineud"}`。
  - EDT-5 `[合法改名, index 99 参数]` → `partially_applied{failed_request: 1}`、`created` 为空、
    code 7；`ElementName` 仍被广播，且本批无 `ElementParam`。
  - EDT-6 同一列表两个 `NewElement` → `partially_applied{failed_request: 2}`、code 8
    （`UnknownIdentity`），`created` 为两个 `request_index` 0/1 的元素；下一轮用返回的 `ObjId`
    接线成功并得 `ObjRef::Net`。
  - EDT-7 两个不同母线端口接线 → `Applied`，本批恰好 `NewNet` + 两条 `Connect`（端口顺序与 net
    一致）；同对端口再连 → `Applied` 且本批零 `WorldUpdate`（幂等）。
  - EDT-8 `NewLine`（`schematic: None`，空 waypoints/params/name/group）→ `Applied` + 一个
    `ObjRef::Line`；恰好一条 `NewLine` 回声，两端/端口/空字段一致、派生 `schematic.len() >= 2`，
    无额外半成品更新。
  - EDT-9 端口另接一条 net 后：挂着线路时 `RemoveElement` → `partially_applied` code 7、无更新；
    `RemoveLine` → `Applied` + `LineRemoved`；再删元素 → `Applied`，回声含 `Disconnect{element,
    port}` 与 `ElementRemoved`，且 `Disconnect` 先于 `ElementRemoved`（该 net 仍有第二个端子，
    故无 `DeleteNet`）。
  - EDT-10 从未分配的 `ObjId::new(9999)` 改名 → `partially_applied` code 8、无 `DocumentDelta`；
    建元素后删除，再用原 `ObjId` 改名 → 同样 code 8、无 `DocumentDelta`。
  - EDT-11 `NewLineGroup` → `NewLineGroup` 回声；`RenameLineGroup` → `LineGroupName`；
    `SetLineGroup` → `LineGroupSet`；`RemoveLineGroup` → `LineGroupRemoved`，随后用线路 `ObjId`
    改示意图成功并得 `LineSchematic`，证明删组不删线。
  - EDT-12 两个 ready 会话：`CloseDocument` 被应用且双方都收到该文档的 `CloseDocument`（第二会话
    先收到过其快照）；旧 `DocId` 的编辑命令与 `RequestFrame` 均 `rejected` code 1（`Vacant`）、无
    `DocumentDelta`；再建文档得到不同 `DocId`。
  - EDT-13 `save(Some("p.ccineud"))` 在 `complete_files` 后恰一条 `Saved{ok: true, path}`，`Meta`
    带 path 且 `dirty = false`；`save(None)` 就地写成功（又恰一条 `Saved{ok: true}`）；新建但从未
    保存的文档 `save(None)` → `Saved{ok: false}`、`path = None` 且不接触宿主。
  - EDT-14 宿主 `NotFound`（code 7）、坏 magic（code 1）、`MAGIC` + `VERSION + 1`（code 2）各回
    `OpenFailed{path}`；三次失败期间全程无 `NewDocument`，随后第一个成功文档的 `DocId` 仍是 0。
- **发现并修复的产品问题**：无。编辑请求的规划/应用、非事务前缀、身份分配与失效、幂等接线、线
  路/线路组、dirty 跃迁、保存回包与打开失败路径都与 doc 一致，未改动产品代码。
- **偏离 doc/提示的地方**：
  - 全局约定 D-4 已把编辑列表的任何失败定为 `PartiallyApplied`，EDT-3/5/9/10 均按
    `partially_applied(..).code/failed_request` + 「无任何 `DocumentDelta`」断言。
  - EDT-6 需要在同一列表里「引用刚创建的身份」：文档为空，main 会从 0 开始按序分配，故该轮用
    `ObjId::new(0)`/`new(1)` 构造第三项；回复里的 `created` 证实实际分配正是这两个身份，第二轮再
    用回复中的 `ObjId`。这是测试侧对「新文档身份从 0 起」的推导，不是产品假设。
  - EDT-9 为了让「拆端子」可观察，额外把两个母线的另一对端口接到同一个 net；因第二个元素仍是
    net 的端子，删除第一个元素只出现 `Disconnect`、没有 `DeleteNet`（doc 允许「as appropriate」）。
  - EDT-13 用 `sent_messages` 统计与请求 id 匹配的 `Saved` 条数以断言「恰好一次」：`FakeHost`
    只记录字节、不记录 `send` 调用次数（阶段 12 已记录该观察点限制）。
  - EDT-14 额外断言三种失败的稳定 code（7/1/2）与「随后新文档 `DocId` 仍为 0」；doc 只要求
    `OpenFailed` 与「不插入文档」。
  - EDT-1 不用 `Harness::new_document`（会丢掉快照），自行 `deliver` 一次 `NewDocument` 命令。
- **验证**：
  - `cargo test -p ccineud-main --test edit`：14 passed、0 failed。
  - `cargo test -p ccineud-main --test smoke`：11 passed、0 failed（无回归）。
  - `cargo test -p ccineud-main --test terrain`：9 passed、0 failed（无回归）。
  - `cargo test -p ccineud-main --lib`：42 passed、0 failed；`cargo fmt -p ccineud-main -- --check`
    通过（本轮只格式化了 `tests/edit.rs`）。
- **遗留**：
  - `tests/simulation.rs` 的 10 个用例体仍是 `todo!()`，留待阶段 15。
  - `edit.rs` 文件头与 `doc/integration-test.md` 的「状态」小节仍描述「用例体为 `todo!()`」，
    属全局文档同步，留到阶段 16。

### 阶段 15：main 仿真集成测试

- **范围**：`ccineud-main/tests/simulation.rs` 的 10 个用例体（SIM-1…SIM-10）。另修复
  `ServerDocumentPart::tick` 的暂停步进溢出（见下）。未改动 `tests/harness/*`、其它套件与既有
  产品接口。
- **发现并修复的产品问题**：暂停态 `Step` 在最后一个标称步会把「不足一个 `dt` 的余量」当成完整
  `dt` 推进，导致非整步数的请求超调。复现：默认 10 tps × 10 步下 `dt = 0.01 s`，
  `Step { seconds: 0.055 }` 推进到 `0.06`（SIM-5 先以失败复现，0.56 vs 期望 0.555）。
  补丁（`ccineud-main/src/document.rs` 的 `tick` 暂停分支）：每一步取
  `dt.min(pending_sim_time)` 作为实际步长，用该步长累加 `advanced_total` 并扣减 pending，于是最后
  一步被夹到剩余 pending；同时更新 `tick` 文档注释第 3 条（「clamping the last step to the
  remainder」）。理由：`SimCommand::Step` 的 doc 是「按请求的仿真时间推进」，
  `doc/integration-test.md` 的 SIM-5 要求「余量留在 pending」「时间到 0.5 / 到达请求值」，按完整
  标称步推进会在最后一个不完整的步上越过请求值。运行态 `Run` 与整步数请求（0.5、1.0）的行为不变。
- **实现**：
  - 文件内新增私有辅助项：`sent_messages`（照 smoke/terrain/edit 的写法）、`frames_of`/`sims_of`
    （按文档过滤既有消息并保留跨 tick 顺序）、`new_document`/`create_element`/`create_line`/
    `accepted_sim`/`rejected_sim`；未新增产品 accessor。
  - SIM-1 自行 `deliver` 一次 `NewDocument` 以保留快照视图（`Harness::new_document` 会丢弃），文档放
    4 个元素（母线/断路器/负荷/发电机）+ 1 条架空线；断言初始 `SimState`（`Paused`、`time = 0`、
    `start_time_of_day = 21600`、`steps_per_tick = 10`）、首帧 `time == 0.0`、列序（元素按槽位、
    线路在后）、每列 `terminal_count = 2`、`values.len() = 12` 且全部有限，且首帧 tick 不排 `Sim`。
  - SIM-2 跑 6 个 clock 迭代：每迭代恰一帧、恰一条 `Sim`，`time = n/10`（容差 1e-9），
    `frame.time` 与镜像时间一致且单调不减。
  - SIM-3 在运行态用一次 `Ping` 迭代与一次空迭代证明「无 `Clock` 不推进/不出帧/不排 `Sim`」，再以
    一次 `clock_tick` 的 0.1 s 反证此前未推进。
  - SIM-4 跑 3 tick 后 `Pause` → `Paused` 且时间保留 0.3；3 次 clock 静默；再 `Run` 后一次 clock
    到 0.4，证明续跑而非重算。
  - SIM-5 `Step 0.5` 用 5 个 tick 各出 1 帧，余额耗尽后再 3 个 tick 静默；`Step 0.055` 用一次迭代
    消费（6 个标称步，最后一步被夹到 0.005），`sim.time == 0.555`（容差 1e-12）且不超调。
  - SIM-6 `Step 1.0` 跑一次 tick（0.1）后 `CancelStep`，历史帧序列仍只有一条 0.1 的帧，后续 5 次
    clock 全程静默。
  - SIM-7 按实际实现断言：运行中 `Step`/`Run`、暂停中 `Pause`、`Step` 的 `0`/`-1`/`NaN`/`inf` 都是
    命令级失败 `Rejected{code: 10}`（`BadParameter`），不是 `PartiallyApplied`；每批都无
    `DocumentDelta`，并逐值比较整条帧序列与 `SimState` 序列未变。
  - SIM-8 `SetStartTime 23.5h` 被接受并镜像（`time_of_day()` 等于该值）；`-1.0`/`86400.0`/`NaN`
    全部 `Rejected{code: 10}` 且不排 `Sim`；再用 `SetStartTime 86_399.9` + `Step 0.2` 跑 2 个 tick
    断言 `time_of_day() ≈ 0.1`，以同一 `(start + time) mod 86400` 公式的等价小步长验证跨零点回绕。
  - SIM-9 先保存清脏，再依次 `Run`/`Pause`/`Step`/`CancelStep`/`SetStartTime`：恰好 5 条 `Sim`
    delta，`Meta` 序列恰为 `[dirty: true(编辑), dirty: false(保存)]`；随后一次改名才再产生
    `dirty: true`。
  - SIM-10 两个 ready 会话（连接 id 0 < 1）看同一运行文档：逐 tick 比较两连接的 `frames(doc)` 相等，
    并比较整条 `frames_of` 序列（5 帧、单调不减）。
- **偏离 doc/提示的地方**：
  - SIM-8 的「23:30 + 2 小时 = 01:30」在默认 10 tps 下需要 72000 次循环迭代（`steps_per_tick`
    不可由命令修改，`Harness` 也不暴露 `set_target_tps`），按任务提示改为等价验证：先断言
    `23.5h` 被接受并镜像，再用 `86_399.9 + 0.2 s` 验证回绕；原因写在用例注释里。
  - SIM-7 断言 `Rejected` 而不是 `PartiallyApplied`：D-4 明确 `Rejected` 用于命令级失败（含非法仿真
    命令），产品实现也如此；提示允许「按实际实现断言」。
  - SIM-10 的「广播顺序按连接 id 升序」在 `Host::send` 层不可观察（`FakeHost` 只按连接记账，阶段
    12 已记录该限制），因此以「连接 id 升序 + 同 tick 两连接帧值逐帧相同」表达该契约。
- **验证**：
  - `cargo test -p ccineud-main --test simulation`：10 passed、0 failed。
  - `cargo test -p ccineud-main --test smoke`：11 passed、0 failed；`--test terrain`：9 passed、
    0 failed；`--test edit`：14 passed、0 failed；`--lib`：42 passed、0 failed（均无回归）。
  - `cargo fmt -p ccineud-main -- --check` 通过（只格式化了 `tests/simulation.rs`；工作区级的
    `cargo fmt --check` 在 `ccineud-common` 仍有本阶段之前的既存格式差异，未一并改动）。
- **遗留**：
  - 各测试文件头与 `doc/integration-test.md` 的「状态」小节仍描述「用例体为 `todo!()`」，属阶段 16
    的文档同步。

### 阶段 16：收尾验证与文档同步

- **范围**：全量测试、clippy 自查、文档状态同步、`progress.md` 收尾。无产品代码改动。
- **全量测试**（`cargo test --workspace`，全绿，共 390 个用例 / 0 失败 / 4 ignored）：

  | 目标 | 通过 |
  |:--|:--:|
  | `ccineud-util` lib | 62 |
  | `ccineud-core` lib + `circuits` + `elements` + `frequency` + `regression` | 165 + 3 + 23 + 10 + 6 |
  | `ccineud-common` lib（含 `content` feature 用例） | 35 |
  | `ccineud-main` lib | 42 |
  | `ccineud-main` `tests/smoke.rs` | 11 |
  | `ccineud-main` `tests/terrain.rs` | 9 |
  | `ccineud-main` `tests/edit.rs` | 14 |
  | `ccineud-main` `tests/simulation.rs` | 10 |

  `ccineud-core` 的 `alloc_hot_path`/`alloc_profile` 与 `regression` 里 2 个用例是按设计 `#[ignore]`
  的性能/回归夹具，未动。
- **产品代码卫生**：
  - `grep` 确认两个 crate 的产品代码中 `todo!()`/`unimplemented!()` 为 0（仅 `tests/smoke.rs` 的
    模块注释原本提到 `todo!()`，已同步改写）；
  - 两个 crate 的**非测试代码**中没有 `unwrap()`/`expect()`/`panic!()`，符合「用户输入不得 panic」的
    契约；
  - 44 个集成用例逐个都有 4–20 条断言，没有空用例。
- **clippy**：`cargo clippy --workspace --all-targets` 无 error，仅剩风格类 warning（`len` 无
  `is_empty`、可省略的生命周期、`items after a test module`、测试里的 `Default::default()` 后赋字段
  等）。这些是低风险风格项，为避免在收尾阶段改动已验证的行为，保留现状。
- **约束复核**：用脚本逐个文件比较「框架基線 `9d97518` 的 `///`/`//!` 行」与当前内容，确认**没有**
  任何既有函数/类型/字段的 doc 注释被改写或删除。阶段 15 曾同步改写 `ServerDocumentPart::tick` 的
  doc 注释第 3 条，收尾时已**逐字还原**（暂停步进夹到剩余 pending 的行为保留，因为它才是
  SIM-5 要求的「到达请求值」）；现在唯一被改写的文档行是 `tests/smoke.rs` 的**模块级**注释
  （描述「用例体是 `todo!()`」的状态已过期，不属于函数/类型 doc）。
- **文档同步**：
  - `ccineud-main/tests/smoke.rs` 的模块注释从「用例体是 `todo!()`」改为「用例断言各自 doc 注释的
    验收语句」；
  - `doc/integration-test.md` 的「状态」与「运行方式」小节改为「用例已实现、44 个全绿」；
  - `doc/implementations.md` 关于测试形态的一句话同步为「用例已实现并全部通过」。
- **遗留（不阻塞验收，均已记录在 `doc/todo.md` 或各阶段小节）**：
  - `Frame` 每帧新建输出缓冲（字段冻结，未做缓冲复用），属性能遗留；
  - `TileSource::Procedural` 只是占位规则，等内容侧噪声规则；
  - `ResistorNetwork`/`CapacitorNetwork` 的内容侧「内部网对」按「输入 + 共享参考端」解释
    （core 的端子表是 $n+1$ 而非 $2n$），内置内容未使用这两个原语；
  - 地形/存档解码没有尺寸上限，超长声明会按声明规模分配（doc 未规定上限）；
  - `DocId`/`ObjId` 的分配从 0 起、按文档独立编号，是集成用例依赖的实现细节（协议只承诺「不复用」）。

## 最终结论

`ccineud-common` 与 `ccineud-main` 的代码框架已全部实现：两个 crate 无 `todo!()`，产品代码不 panic，
`cargo test --workspace` 全绿（含 `ccineud-main` 的四个集成套件 44 个用例）。框架期约定的「不改签名、
字段、枚举变体与 doc 注释」得到遵守：全部改动只填函数体、增私有辅助与测试，既有函数/类型/字段的
doc 注释一字未改（已脚本复核）；唯一被改写的文档行是 `tests/smoke.rs` 的模块级状态说明。

实现过程中、被集成用例或自测抓到并修掉的真实缺陷只有一个：暂停态 `Step` 的最后一步按整标称步长
推进，导致非整步数请求超调（0.055 s 走到 0.06）；改为把最后一步夹到剩余 pending 后，请求时间被精确
到达（阶段 15）。其余阶段没有返工，说明「先补基础层（common）→ 再装配 main → 最后写验收」的顺序
是有效的。

## 阶段 17：循环调度修正（Clock 合并与按 tps 推进）

- **背景（用户设计修正）**：`Game::main_loop` 直接调用 `tick` 不符合设计——`tick` 应按 tps 频率推进，
  而 `main_loop` 只要有事件就会被宿主调用。同时 `TickRateManager` 名不副实，只是 `target_tps` 的
  保存者。本轮把 `Clock` 合并进 `TickRateManager`，并让 `main_loop` 只负责暂存事件、由时钟决定
  何时推进。
- **类型合并**：删除 `Clock`；`TickRateManager` 同时持有 `target_tps`、`ticks`、上一个 tick 的
  `last_millis`、`wall_dt_ms` 与下一次 tick 的 `next_millis`。`tick` / `info` / `target_tps` /
  `set_target_tps` 的行为与签名不变（`info` 的 `ticks` 语义改为「已完成的逻辑 tick 数」）；
  `document::ServerWorkspace::tick` 与各测试的 `TestServer` 只换了类型名。
- **调度规则（新增 `TickRateManager::due`）**：首个 Clock 通知立即 tick；此后 `now >=
  next_millis` 才 tick，到期后 `next += 周期` 以保留余数（16 ms 通知在 1 s 内仍是 10 次 tick）；
  长间隔只 tick 一次、`next` 重挂到 `now + 周期`（不追帧）；比较留 `1e-6 ms` 的浮点余量；
  时钟倒退不 tick；`set_target_tps` 从下一个调度点生效。`wall_dt_ms` 仍是「距上一个 tick 的墙钟
  增量」，仍按 `MAX_WALL_DT_MS` 截断。
- **`Game` 缓冲**：新增 `pending: Vec<HostEvent>`；`main_loop` 改为按值接收 `Vec<HostEvent>`（避免
  克隆消息帧），先取本批最后一个 Clock，事件全部追加进 `pending`，`clock.due(now)` 为真才用
  `mem::take(&mut pending)` 作为批次调用 `tick`（调用后即清空）；本批没有 Clock 或未到期则直接返回。
  `Game::tick` 的函数体不变；`shutdown` 一并清空 `pending`。消息时延因此为「等到下一个 tick」，
  命令再等一个 tick 被工作区应用；运行中的文档在被应用命令的那个 tick 里就推进。
- **删除冗余门控**：`ServerWorkspace::tick` 里原先按批次是否含 `HostEvent::Clock` 决定是否跑文档
  tick；现在只有 `Game::main_loop` 在 tick 到期时才会调用它、批次必然含该 Clock，检查已无意义，
  已删除，改为在 `ServerWorkspace::tick` 的 doc 里写明「每个逻辑 tick 调用一次、批次含调度它的
  Clock 通知」的契约。文档单测的 `TestServer` 手工派发成员 tick，删除后它的结算迭代也会推进运行中
  的文档，`a_document_round_trips_through_the_workspace_and_storage` 的时间期望与保存字节时间
  随之调整（保存字节取编码所在 tick 的仿真时间）。
- **测试 harness**：`tick` 保持「一次迭代、恰好这些事件」的原始语义；新增私有 `tick_with_clock`
  （推进脚本时钟并发一个 Clock）与 `clock_tick_after(ms)`；`connect` / `disconnect` / `deliver` /
  `complete_files` / `clock_tick` 改为带 Clock 的迭代，`idle_tick` 保持无事件、无 tick；命令辅助
  函数内部的结算从 `idle_tick` 改为 `clock_tick`。
- **集成用例**：`edit` / `terrain` 把结算调用换成 `clock_tick`；SMK-5/SMK-6 的原始帧迭代补一次
  `clock_tick`；SMK-8、SIM-1、TER-1 的首帧改到「应用创建命令的那个 tick」断言；SIM-2/4/5/6/7/8/9/10
  按新时序重算帧、Sim 与时间（`accepted_sim` 改为丢弃消息迭代的 tick 输出并返回命令自身的 `Sim`
  镜像）；SIM-3 改为原始消息迭代 + 下一次 clock 迭代；新增 SIM-11「半个周期不 tick」。TER-9 的保存
  时间改为取「解析保存的那个 tick」的 Sim（保存的字节在该 tick 的文档 tick 之后编码）。
- **验证**：`cargo test -p ccineud-main` 全绿（lib 48 + smoke 11 + edit 14 + terrain 9 + simulation
  11 = 93）；`cargo clippy -p ccineud-main --all-targets` 无 error（仅既有风格 warning）；
  改动文件通过 `rustfmt --check`（`modules/common` 既有未格式化内容未动）。

## 阶段 18：ccineud-client、ccineud-ui 与 ccineud-ui-macros 代码框架

- **范围**：按 `doc/ccineud-client-framework.md` 建立三个 crate 的框架，并把
  `Cargo.toml` 的 `members` 扩展为 core/util/common/main/client/ui/ui-macros。所有函数与方法体
  保持 `todo!()`；只固定模块边界、类型、trait、字段与依赖方向。
- **util**：新增 `ccineud_util::input`，定义 `InputEvent`（PointerMoved/PointerButton/PointerLeft/
  Wheel/Key/Text）、`Modifiers`、`PointerButton`、`Key`；不改动既有 `math` 类型。
- **client**：按文档拆出 `host`（`ClientHost`/`ClientEvent`/`CursorIcon`）、`gfx`
  （`Vec4`/`Mat4`/`RenderApi`/`screen_transform`/`Viewport`/`Vertex`/`TextRun`/`HostPainter`）、
  `input`、`session`、`document`、`workspace`、`resources`、`view`（含 map/schematic/hit）与
  `shell`。`Client` 只持有成员并暴露 `new`/`set_limits`/`set_resource_pack`/`main_loop`；
  `Shell` 的 `AppUi` 是具体类型树，`ShellState` 与控件树并列，供 handler 直接修改。
- **ui**：只依赖 `ccineud-util`；`paint`/`input`/`widget`/`controls`/`container`/`seq` 六个模块。
  `Label`/`Button`/`TextInput`/`Checkbox`/`Select`/`RadioGroup`/`Slider` 全部实现基础 trait 与
  任意 `C` 的事件 trait；`Row`/`Columns`/`Dialog`/`Region`/`Stack` 承载静态组合；`Vec`/`Box`/
  `Option`/tuple 的 impl 由 crate 内宏生成。
- **ui-macros**：`#[derive(Widget)]` 解析 struct/enum 的 `#[ui(...)]`，按 `#[ui(ctx = T)]` 生成
  `Measure`/`Layout`/`Render`/`HitTest`/`Focus` 与 `Click<T>`/`Input<T>` 的 impl。字段标记为
  widget 时会生成对应的 where 约束，字段类型不满足能力集时在编译期报错。生成代码只引用
  `::ccineud_ui::...`（矩形/向量经 `ccineud_ui::__private` 重导出），宏 crate 自身不依赖任何
  ccineud crate。
- **明确偏差（受编译器限制）**：derive helper 属性只能是单段路径，文档中的
  `#[ui::widget]`/`#[ui::on_click(...)]` 无法被 Rust 解析，统一改为单段 helper 内的
  `#[ui(widget)]`/`#[ui(on_click = Self::handler)]` 等；字段上的 `#[ui(layout)]` 语义保留。
  `LayoutCtx<'a>` 的生命周期没有字段使用、会触发 `E0425/E0392`，框架中去掉该生命周期，改为
  `LayoutCtx`。
- **依赖方向核验**：`cargo tree -p ccineud-ui` 只有 `ccineud-util`；`ccineud-ui-macros` 只有
  `proc-macro2`/`quote`/`syn`（及其传递依赖）；`ccineud-client` 无 `ccineud-core`，`content`
  feature 未启用。
- **卫生检查**：`modules/client`、`modules/ui`、`modules/ui-macros` 无 `unsafe`/`Rc`/`Arc`/
  `Cell`/`RefCell`；`modules/client` 无 `set_camera` 等相机词汇，`ViewCamera` 只作为 view 的
  导航状态；顶点/文本锚点使用 `Vec4<f32>`。
- **验证**：`cargo check --workspace` 通过；`cargo test --workspace` 全绿（400 passed，0 failed，
  既有测试不受影响）；`cargo clippy -p ccineud-client -p ccineud-ui -p ccineud-ui-macros
  --all-targets` 无 error，只有框架期未使用字段/参数与 `Default` 建议等 warning；新文件通过
  `rustfmt`。
- **遗留**：所有函数体仍为 `todo!()`，derive 目前只生成 trait 面与字段约束，尚未生成
  `clear_focus`/命中顺序/父级 handler 的真实分派；控件集是首版最小集；文档要求的
  `modules/client/tests/widget_ui` 展开测试待在实现 derive 分派后补上。

## 阶段 19：Widget derive 的 on_click 路径分派

- **范围**：给 `#[ui(on_click = ...)]` 增加 `path` 修饰项，解决 `TabBar { tabs: Row<Vec<Button>> }`
  这类动态列表只能把事件交给整个字段、handler 拿不到被点中下标的问题。改动
  `modules/ui-macros`、`modules/client/src/shell.rs`、框架文档、`progress.md`，并新增宏单测与
  `modules/client/tests/widget_ui.rs`。
- **语法**：`#[ui(on_click = Self::handler, path = children[..])]`。`path` 与 `no_child` 一样是
  `on_click` 的修饰项，可以分散在多个 `#[ui(...)]` 里；`path` 只能出现一个 `[..]` 且必须在末尾，
  `path`/`no_child` 缺少 `on_click` 时报错。handler 签名为
  `fn(&mut self, ctx: &mut C, index: usize, event: &ClickEvent)`。
- **为什么不用 `#[ui::on_click(...)]`**：derive helper 属性名只能是单段标识符，`attributes(ui)`
  只注册 `ui`；`#[ui::on_click(...)]` 会被当成普通属性路径而无法解析。也没有采用
  `on_click = { method = ..., path = ... }`：多一层花括号且 `method =` 冗余。
- **生成策略**：路径是相对被标注字段的真实字段访问，宏直接生成
  `self.<field>.<path>.iter().rposition(...)` 和下标访问；`[..]` 目标必须是切片类集合。命中时只调用
  被点中元素的 `on_click`（`no_child` 时跳过），再调用父级 handler；集合按反向顺序扫描。没有新增
  `ccineud-ui` trait/类型（避免为所有容器实现路径分派），也没有改字段布局。
- **同时补上的分派**：生成的 `Click::on_click` 现在包含 `clear_focus`、反向字段命中、父级
  handler、`no_child`、`on_click_background` 与 enum 转发；`Focus::clear_focus` 生成字段转发。
  Measure/Layout/Render/HitTest/Input/is_focused 仍为 `todo!()`（框架期）。
- **限制**：enum variant 字段上的 `on_click`/`on_input`/`path`/`no_child` 与 enum 的
  `on_click_background` 在展开期报错；`on_input` 暂不支持 `path`；泛型路径字段需要自己补元素类型的
  `HitTest`/`Click<C>` 约束；路径中的 `Option`/tuple 等非切片集合不支持。元素 `on_click` 不应在点击时
  增删集合元素，否则父级 handler 拿到的 `index` 可能失效。
- **验证**：`cargo test -p ccineud-ui-macros` 14 passed；`cargo test -p ccineud-client --test widget_ui`
  9 passed；`cargo test --workspace` 423 passed、0 failed、4 ignored；`cargo clippy -p ccineud-client
  -p ccineud-ui -p ccineud-ui-macros --all-targets` 无 error；改动文件通过 `rustfmt --check`。
- **遗留**：控件与布局的 `todo!()` 仍未实现，真实 UI 还不可运行；`widget_ui` 用本地 stub 控件验证
  宏分派；后续若要支持多层通配路径或 `on_input` 下标，需要重新设计路径返回值/参数形式。

## 阶段 20：客户端 shell 的 tab host

- **范围**：按新 UI 设计把 `modules/client/src/shell.rs` 从「固定面板 + 起始页/模态」改为 tab host：
  欢迎标签常驻且不可关闭，每个打开的文档一个可关闭的游戏标签；同步框架文档、`features.md` 的
  界面布局段与 `progress.md`。不改 `ccineud-ui`/`ccineud-ui-macros`，不新增依赖。
- **控件树**：`AppUi` 收敛为 `tabs: Region<TabBar>` + `screen: ScreenState` + `modal: DialogState`；
  `TabBar` 只有一个 `Row<Vec<TabEntry>>`，欢迎标签与游戏标签同构（`doc: Option<DocId>`、
  `close: Option<Button>`），欢迎标签固定为首项且 `close = None`；`Toolbar`/`BuildPanel`/
  `Inspector`/`LogPanel`/`StatusBar` 移入 `GameScreen`。`ScreenState` 在
  `Welcome(Region<WelcomePage>)` 与 `Game(GameScreen)` 之间切换；欢迎页放「新建」「打开」两个入口，
  工具栏只剩本文档的「保存」。
- **标签生命周期**：`ShellState::active: Option<DocId>` 表示活动标签，`None` 为欢迎标签；标签栏每帧
  与 `workspace.docs` 同序同步（欢迎标签恒在首位、游戏标签增删/改标题与脏标记），活动文档消失时按
  标签顺序选下一个游戏标签、再上一个、最后回到欢迎标签。关闭按钮只排队
  `WorkspaceCommand::CloseDocument` 并记 `PendingKind::Close`，等权威 `CloseDocument` 应用到镜像后
  才移除标签；新建成功的 `CommandResult::Applied.doc` 用于选中新文档并关闭对话框。
- **对话框通道**：handler 只能拿到 `&mut self` 与 `&mut ShellState`，看不到 `AppUi`；新增
  `ShellState::dialog: Option<DialogRequest>` 单槽队列（`NewDocument`/`Open`/`SaveAs`/`Close`），
  由 `frame` 在下一帧开头切换 `AppUi::modal`，因此打开对话框有一帧延迟，与 `layout_dirty` 的下一帧
  布局一致。欢迎页入口与未来的对话框确认/取消都不直接改控件树。
- **渲染与输入**：只有活动标签是游戏标签时，才在标签栏与面板之间的中央视图矩形里画该文档的
  3D/单线图；欢迎标签下欢迎页 Region 占满内容区。有 modal 时事件只给 `app.modal`；否则中央视图
  矩形内的指针事件给活动文档 `ViewState::input`，其余给控件树；键盘/文本给 `app.on_input`。游戏标签
  之间切换复用同一个 `GameScreen`，每文档相机/选择/工具仍在 `ShellState::views`。
- **明确不做**：不改 ui crate，不扩 `Button` 选中态（激活标签只由 `ShellState.active` 表示）；不做
  标签拖拽排序、最近文件列表、未保存关闭确认、溢出滚动；`features.md` 的拖拽排序标记为后续。
- **验证**：`cargo check -p ccineud-client` 通过；`cargo test --workspace` 423 passed、0 failed、
  4 ignored；`cargo test -p ccineud-client --test widget_ui` 9 passed；
  `cargo clippy -p ccineud-client -p ccineud-ui -p ccineud-ui-macros --all-targets` 无 error；
  `rustfmt --check modules/client/src/shell.rs` 通过；client/ui/ui-macros 无
  `unsafe`/`Rc`/`Arc`/`Cell`/`RefCell`；`cargo tree` 依赖方向不变。
- **遗留**：控件与布局仍是 `todo!()`，真实 UI 还不可运行；标签顺序完全跟随 `workspace.docs`，本地
  重排与拖拽未实现；`DialogRequest` 的单槽语义与一帧延迟在实现对话框时需遵守；`Button` 无选中态，
  标签高亮留给后续控件扩展。

## 阶段 21：三个 crate 框架的阻塞级问题修复

- **范围**：审查 `modules/client`、`modules/ui`、`modules/ui-macros` 的代码框架后，修掉 9 个按现有签名/字段
  无法实现框架自身承诺的问题。改动三个 crate、框架文档与 `progress.md`；函数体仍全部是 `todo!()`。
- **基线**：`cargo check -p ccineud-ui -p ccineud-ui-macros -p ccineud-client --all-targets` 通过、
  `cargo test -p ccineud-ui-macros -p ccineud-client` 全绿，所以没有编译级阻塞，以下都是契约/结构级问题。
- **UI-1 文字度量**：`LayoutCtx` 改为 `LayoutCtx<'a> { scale, text: &'a dyn TextMetrics }`（阶段 18 去掉的
  生命周期因此回来），容器在 `layout` 里重新 `measure` 子控件；`Painter: TextMetrics`，渲染期用
  `cx.painter.measure(..)`。`RenderCtx` 不另带 `text`，否则 `HostPainter` 持有 `&mut H` 时无法再借 `&H`。
- **UI-2 事件模型**：`Click<C>` 是按下（shell 在 `PointerButton { pressed: true }` 时合成 `ClickEvent`），
  `Input<C>` 收到完整事件流；派生的 `on_input` 按声明顺序转发给所有 widget 字段，由叶子自己过滤，
  `Button`/`Slider`/`Select` 不再需要可聚焦。契约补一句：每个节点的 `on_click` 都先自检命中。
- **UI-3 交互状态字段**：`Select` 加 `open: bool` 与 `popup: Rect`（`layout` 算好），`Slider` 加
  `dragging: bool`。
- **MAC-1 下标分派**：`seq.rs` 新增 `IndexedEvents<C>`（`hit_index`/`on_click_at`），为 `Vec<T>` 实现，
  `Box` 与 `Row`/`Columns`/`Stack`/`Dialog`/`Region` 转发；`path` 字段只对**字段类型**加
  `IndexedEvents<C>` 上界并用全限定调用，不再直接索引元素，泛型元素类型因此能展开（旧的
  `rposition` + 下标访问在 `Vec<T>` 上推不出 `T: HitTest`）。`IndexPath` 退化为纯形状校验。
- **生成代码的稳健性**：所有转发改为全限定调用（`Click::<C>::on_click`、`HitTest::hit_test`、
  `Focus::clear_focus`、`Input::<C>::on_input`），`Click` 的 impl 另加 `Self: Focus` 上界；不再依赖
  `use Trait as _`，泛型字段不会在方法解析上歧义。
- **CL-1 宿主缝**：`ClientHost: RenderApi + ccineud_ui::TextMetrics`；`HostPainter` 转发 `measure`。
- **CL-2 错误入口**：新增 `Shell::on_failure(message)`，`main_loop` 的 `SessionError`/`ApplyError` 与
  `on_server_message` 的 `Fatal` 共用。
- **CL-3 对话框闭环**：三个表单各加 `confirm`/`cancel` 按钮与 handler，`NewDocumentForm.pack` 加
  `on_pack`（排队 `ListPresets`），`MessageDialog` 加 `close: Option<Button>`，工具栏加 `save_as`
  （`DialogRequest::SaveAs` 的来源）。
- **CL-4 建造与视图**：`BuildPanel` 给 `select`/`place` 加 handler，新增 `palette: Vec<Button>`
  （`path = [..]`）与 `ShellState::palette: Vec<RegistryId<ElementDef>>`；工具栏加 `view` 切换
  `ViewState.kind`；键盘/文本事件同时交给活动文档的 `ViewState::input`。
- **CL-5 草稿**：`ViewState` 加 `draft: Option<Draft>`，新增 `Draft`（移动元件/连线/框选）。
- **CL-6 死变体**：删除 `DialogState::Custom(Box<dyn Widget<ShellState>>)`——`ShellState` 私有且无设置
  入口，crate 外无法构造。
- **测试**：`modules/client/tests/widget_ui.rs` 新增泛型 `path` 展开与 `on_input` 转发用例（11 passed）；
  `modules/ui-macros` 单测 14 passed（`rposition` 断言改为 `hit_index`）；`cargo clippy` 无 error；
  `rustfmt --check` 通过；三个 crate 仍无 `unsafe`/`Rc`/`Arc`/`Cell`/`RefCell`，`cargo tree` 依赖方向不变。
- **遗留**：`IndexedEvents for Vec<T>` 等新 trait 的函数体仍是 `todo!()`；`path` 前缀只做形状校验，索引
  由字段的 `IndexedEvents` 转发决定（自定义容器有多个子集合时无法按前缀区分）；`ShellState::palette`
  的刷新与 `ViewState::draft` 的具体状态机留给实现阶段。

## 阶段 22：框架阻塞项与两项设计变更

- **范围**：按用户决定完成两项设计变更（删除 `WidgetSequence`、被动帧驱动），并修掉审查发现的 7 个契约级
  阻塞项。改动 `modules/ui`、`modules/ui-macros`、`modules/client` 与 `doc/ccineud-client-framework.md`；
  函数体仍全部是 `todo!()`，未改 `modules/common`/`modules/util`/`modules/core`/`modules/main`。
- **决定 1：序列不再是独立抽象**。tuple/`Vec`/`Option`/`Box` 本身就是控件，删除 `WidgetSequence` 与
  `WidgetSequenceEvents`；`Row<T>`/`Columns<T>`/`Stack<T>` 直接实现 Measure/Layout/Render/HitTest/
  Focus/Click/Input，并在 measure/layout 里把「排布方式 + gap」写进上下文后委托给 `T`。新增
  `Arrangement { Row, Column, Stack }`；`MeasureCtx`/`LayoutCtx` 增加 `font_size`/`arrangement`/`gap`，
  `LayoutCtx` 另加 `now_millis`；tuple/`Vec` 的 `Layout` 上界补 `Measure`；`Row`/`Columns` 去掉不再使用
  的 `rect` 字段。宏的 `WidgetSpec` 保存 `layout`/`gap` 并校验取值（`row`/`column`/`stack`）。
- **决定 2：客户端被动运行**。删除 `ClientHost::request_redraw` 与 `main_loop` 第 8 步；宿主决定何时调用
  `main_loop`。动画状态属于控件自身，在每帧的 `Layout` 里用 `LayoutCtx::now_millis` 推进（`Layout` 是
  每帧唯一的 `&mut` 遍历），`Shell::frame` 因此每帧都 measure/layout；删除 `ShellState::layout_dirty`。
- **阻塞项修复**：`Theme` 增加 `Default`，`Shell` 持有 `theme: Theme` 并用于三趟上下文（此前
  `RenderCtx.theme` 没有来源）；`ViewState::input` 与 `hit::pick` 增加 `&ClientDocumentPart`，单线图
  命中/端子锚点与绘制使用同一 `Frame`/身份表；`Select` 打开时弹层在 measure/layout 里占布局空间，不再
  被后续兄弟遮挡或抢点击；`ShellState::commands` 改为两段式 drain（`on_server_message` 排队的请求先发，
  再发事件 pass 新增的），`PendingKind` 补 `Frame`/`Simulation`；新增 `ShellState::pending_active`，新建
  文档等镜像引入后再激活；`AppUi.modal` 改为 `Region<DialogState>`，四个 variant 包 `Dialog<表单>`，
  `MessageDialog` 去掉自带 `title`；键盘/文本事件按 modal 与控件焦点分流，避免对话框里打空格触发视图
  快捷键；`Region::layout` 明确忽略父级矩形、只用自己的 rect。
- **验证**：`cargo check -p ccineud-ui -p ccineud-ui-macros -p ccineud-client --all-targets` 通过；
  `cargo test --workspace` 全绿（`ccineud-ui-macros` 16 passed、`widget_ui` 11 passed）；
  `cargo clippy -p ccineud-client -p ccineud-ui -p ccineud-ui-macros --all-targets` 无 error；
  `rg "WidgetSequence|request_redraw|layout_dirty" modules doc/ccineud-client-framework.md` 为空；
  三个 crate 仍无 `unsafe`/`Rc`/`Arc`/`Cell`/`RefCell`，依赖方向不变。
- **遗留**：所有函数体仍是 `todo!()`；宏生成的 Measure/Layout 仍是空体（arrangement/gap 已保存，待实现
  阶段使用）；`Select` 采用「占布局空间」而不是浮层/z-order；`path` 前缀仍只做形状校验；`Mat4` 仍无逆
  矩阵，`unproject_ground` 需按 camera+basis 直接反解。
