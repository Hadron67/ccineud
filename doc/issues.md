# ccineud-core 未修复问题清单

本文件只记录仍然 `open` 的问题；已修复项及其复现、修复细节见 [issues-archived.md](issues-archived.md)。

- **来源**：2026-11-29 对 `ccineud-core` 的文档一致性审查（含临时测试复现；复现测试已删除）。
- **审查基线**：`32b6202`。
- **状态标记**：`open`（未动）、`partial`（已部分修复，剩余工作见正文）、`deferred`（已评估，暂缓）。
- **级别定义**：
  - **P0**：静默算错、合法输入被拒，或破坏核心物理/安全不变量。
  - **P1**：违反文档明确契约，会产生错误结果、掩盖错误或让扩展静默失效。
  - **P2**：契约/工程性偏差、测试放水与文档自身矛盾；暂不改变内置元件的正确结果，但应在后续版本收敛。

## 索引

| ID | 级别 | 摘要 | 状态 |
|:--|:--:|:--|:--|
| CORE-013 | P2 | 结构级重建仍整份丢弃 `Numeric`：数值 LU 与 `H_y` 无按块复用（符号分解已复用） | partial |
| CORE-016 | P2 | 组电流编号序与组电流表未按文档实现 | deferred |
| TEST-004 | P2 | 文档承诺的多项测试不存在（`H_y` 复量参考、相数/统一编号逐位一致等） | partial |

---

## P2

### CORE-013 结构级重建仍全量重做数值 LU 与 `H_y`（符号分解已复用）

**状态**：`partial`（2026-12-01）。符号分解复用已落地（见下「部分修复」）；剩余部分：`Numeric`（数值 LU 与 $H_y$）仍随结构级提交整份重做。

**证据**

- `finish_edits` 结构级重建整个 `Compiled`，随后 `resize_products()` 把 `numeric` 清空，[world/edit.rs:188-227](../modules/core/src/world/edit.rs#L188-L227)、[world/mod.rs:494-502](../modules/core/src/world/mod.rs#L494-L502)。
- 文档要求结构级内部按块细化，模式不变时复用已有符号分解，[ccineud-core.md:583](ccineud-core.md#L583)。

**影响**

- 性能契约未达成：一次局部结构编辑仍会整份重做数值 LU 与 $H_y$（未变簇的符号分解已复用）；与文档的「只重做受影响的块」不符。

**修复方向**

- 保持现有「全量编译」作为正确性后备，但至少复用未变簇的 `symbolic` 与数值 LU（`symbolic` 已于 2026-12-01 完成，剩余数值 LU 与 $H_y$）；或在文档里明确首版不做该优化并下调承诺。

**评估（2026-11-30，本轮未做）**

典型性能架构项：要在 `finish_edits` 的结构级路径上按块比较新旧簇/模式并挑选可复用的 `symbolic`/`Numeric`，还要处理槽位整体平移；正确性风险与工作量都远超局部修补。文档已把「首版全量重建」写成现状（`ccineud-core.md` 的「结构级重建」与测试章节的覆盖缺口），该优化作为后续性能工作保留。

**部分修复（2026-12-01）**：符号分解复用已落地；数值 LU、$H_y$ 的按块重建仍未做，本项保持 `partial`。

- `Cluster.symbolic` 保持 `Option<SymbolicLu>`（不引入 `Arc`/`Rc`）；新增 `Cluster.symbolic_key`（节点电压列数 + 元件局部块的行/列区间），与 `Cluster.k_pattern` 一起构成符号分析的**精确输入**。`analyze_mna` 只依赖这三项，所以键相等即结果逐字段相同，编号平移（别的簇的 `x_start`/`row_start` 变化）不影响判定。
- 新增 `compile::compile_reusing(netlist, init_channels, epoch, previous)`：`build_patterns` 先在 `previous` 的簇里找「`K` 模式与 `symbolic_key` 都相等、且本次编译尚未占用」的簇（同构簇必须一对一配对，因为转移是破坏性的），命中就只记下 `(新簇, 旧簇)` 转移并把该簇留空，否则照旧 `analyze_mna`。`compile` 保留为无复用入口。
- 返回值是 `PendingCompiled`：转移在 `into_compiled(&mut previous)` 里用 `mem::take` 完成，调用方**必须**在全部可能失败的操作之后调用它（`finish_edits` 与结构级事件都要先过 `validate_initial_plan_lenient`）。类型上拿不到未转移的 `Compiled`，「忘记转移」被排除；失败的编译或失败的初值方案校验都不会掏空旧产物。
- 接线：`finish_edits` 的结构级提交与 `advance` 的结构级事件改走 `compile_reusing`（后者此前也在重编译）；`load` / `compact` 仍走 `compile`，行为不变。
- 因为继承的因子化与重新分析逐字段相同，`Compiled` 仍是「网表 + 配置」的确定函数，确定性/重放测试不受影响；`Compiled.symbolic_reuses` 记录本次继承了几个簇（诊断/测试用）。
- 验收测试：`compile/mod.rs::a_structural_rebuild_reuses_the_unchanged_cluster_symbolic`（变化簇重新分析、未变簇只记一条转移并在 `into_compiled` 后搬空旧产物，且整个产物与无复用编译的符号分解逐字段一致）、`compile/mod.rs::a_structural_change_that_keeps_the_pattern_reuses_every_symbolic`（只加无端子节点这类结构级但模式不变的编辑全部复用并搬空旧产物）；`world/mod.rs::a_structural_edit_reuses_the_untouched_cluster_symbolic` 与 `world/mod.rs::a_structural_event_reuses_the_untouched_cluster_symbolic` 覆盖两条提交路径，用 `symbolic_reuses` 断言只继承了未变簇。
- 仍缺：结构级提交后 `Numeric` 整份丢弃，下一步对所有块重做数值 LU 与 $H_y$；按块复用数值产物、以及让未变簇跳过数值分解，是后续工作。
- 实测（release，3600 节点网格 + 一个独立小分压器，改动小分压器后提交）：整份重编译约 30 ms，`finish_edits` 的结构级提交约 9 ms（含状态搬运与快照/工作区重建，`symbolic_reuses = 1`，即只继承了未变的大簇）；剩余时间主要是装配计划/模式重建、状态搬运与被改动小簇的分析。改动落在最大的簇上时复用不生效，这也是「按块细化」后续要解决的部分。

---

### CORE-016 组电流编号序与组电流表未按文档

**状态**：`deferred`（2026-11-30 评估，尚未动）。

**证据**

- 组电流按 `BTreeMap<connection_id, Vec<terminal>>` 编号，[block.rs:227-234](../modules/core/src/compile/block.rs#L227-L234)，文档要求按 `(元件, 端子)`，[ccineud-core.md:530](ccineud-core.md#L530)。
- 组电流表只存 `(element, terminal, return_terminal)`，[block.rs:25-32](../modules/core/src/compile/block.rs#L25-L32)；文档要求同时记两端所接节点，并作为 KCL/Layout/测量的唯一读取源，[#L531](ccineud-core.md#L531)；实际测量解析读 `terminal_current_local`，[compile/mod.rs:556-564](../modules/core/src/compile/mod.rs#L556-L564)，Layout 读 slots。

**影响**

- 内置变体的 `connection_id` 递增，恰好与端子序一致；自定义元件可能不同，导致 Layout 下标与文档口径不符，测量/搬运都依赖隐式假设。

**修复方向**

- 按端子序生成组电流；组电流表补节点字段，并让 KCL、Layout、测量解析统一读它。

**评估（2026-11-30，本轮未做）**

会改变编号顺序与 `Layout`/快照下标的对外口径，并要把 KCL 打点、测量解析、状态搬运统一到组电流表上；属于编译编号层的重排。内置变体的 `connection_id` 恰好递增，行为不变，所以风险主要在外来 `Dynamic` 元件。本轮补上了按端子键的状态搬运（CORE-011），次序问题与组电流表字段仍按本项保留。

---

### TEST-004 文档承诺但缺失的测试

**状态**：`partial`（2026-11-30 补了一批；下列仍缺）。

已补（细节见 [issues-archived.md](issues-archived.md) 的 TEST-004）：`l0` 缩放（数值级）与 `L0` 秩变（结构级）的分级用例、右端编辑不推进 `topo_epoch`、失败 `load`/`finish_edits` 的事务性、`load` 清空事件、删除元件后事件丢弃并告警、`compact` 重映射事件、热路径零分配断言（`tests/alloc_hot_path.rs`，见 CORE-014）、逐块 KCL 的 debug 检查（见 TEST-005）。

仍缺（与 [ccineud-core.md:1104](ccineud-core.md#L1104) 的「覆盖缺口」一致）：

- `H_y` 的复源 + 复测量与复数域参考比对；现在只由元件级中心差分 Jacobian 与 VSC/LCC 的 Newton 收敛用例间接覆盖。
- `n=1` 与 `n=3` 的轨迹逐位一致：同一元件按两种相数各跑一遍，轨迹逐位相同（`n=3` 与写死三相的参考实现对照）。
- 「统一」编号规则前后逐位一致：同一网表按统一组电流规则编号与按逐变体条数编号，`x` 槽位与 `K` 的位置、系数逐位相同（[ccineud-core.md:1007](ccineud-core.md#L1007)）。
- 两通道共享一份符号分解的显式用例：`Cluster.symbolic` 按簇只存一份，属构造性成立；现有单测 `world/invariants.rs::both_channels_generate_isomorphic_plans` 只比两份计划同构。
- 存档往返的「事件表逐位一致」：现有用例只比 `next_event_time`、`t`/`step_count`/`scheme` 与续跑后的节点值。
- 「改初值方案后导入被拒」的用例：摘要已覆盖 `Config.init`，但现有拒绝用例改的是 `atol`/`omega_update_interval` 与网表。

**影响**：测试章节承诺的这些验证（[ccineud-core.md:1007](ccineud-core.md#L1007)、[#L1104](ccineud-core.md#L1104)）目前只有构造性论证或间接覆盖；其中 `H_y` 复量路径与「统一」编号是界面/编号层的关键契约。

**修复方向**：按上列逐条补集成或单测；逐位比较只用于同一编辑/推进序列，与解析参考比较一律用相对容差（见 [ccineud-core.md:1096](ccineud-core.md#L1096) 的「确定性与逐位比较」）。

---

## 建议修复顺序

1. **TEST-004**：先补 `H_y` 复量参考与「相数/统一编号」逐位一致用例。它们是 CORE-013 后续按块复用数值产物的回归防线——复用后结果必须与全量重做逐位相同。
2. **CORE-013**：先做「未变簇跳过数值分解」，再考虑 `Numeric` 的按块重建与 $H_y$ 增量化；两者都不应改变任何对外接口。
3. **CORE-016**：编号序与组电流表的重排会改变 `Layout`/快照下标的对外口径，宜与下一次编号层改动一起做，并同步 `ccineud-core.md`。

## ccineud-common / ccineud-main 契约缺口

**来源**：2026-12-11 对主框架“进入游戏 + 仿真”最小链路的审查。`todo!()` 空实现不计入缺口；下面是框架契约、内容缺陷与文档偏差。

| ID | 级别 | 摘要 |
|:--|:--:|:--|
| MAIN-001 | P1 | 存档拿不到 core `State`；`StoredDocument`/`encode_state` 已删除，改为 `WorldCircuit::save/load`，文档文件只含 shared + circuit |
| MAIN-002 | P1 | 帧的逐端子电流需要遍历元件/线路现算（含 Ground 接地电阻、线路并联支路），不能只读 core 声明列；`outputs` 改为接收 `&World` |
| MAIN-003 | P1 | 内建 `element.bus` 两端口不共享 internal net，电气上开路 |
| MAIN-004 | P2 | `WorldCircuit::advance` 已随 core 改为单步调用并加自适应细分：`advance(dt)` 内部按 `dt/2, dt/3 …` 重试，预算 `Settings::max_dt_attempts`；不再有 `max_steps`/步数预算参数 |
| MAIN-005 | P2 | 开关只有 `closed` 参数近似；无独立设备状态/接地开关/电弧；投切窗口靠数值级提交触发 |
| MAIN-006 | P2 | `PacketLimits` 取代硬编码上限，`0` = 无限制；平台负责设实际值 |
| MAIN-007 | P2 | 打开文档状态未定义（已定：Paused、`sim.time` 来自存档、首帧）；`Faulted` 恢复与无路径保存规则已写入文档 |
| MAIN-008 | P2 | `PresetList` 无失败语义、目录无默认预设（已加 `error`/`default_preset`） |
| MAIN-009 | P2 | 线长锚点：行为包无锚点，服务端用元件原点折线近似 |
| MAIN-010 | P2 | 本地化：协议 `message` 改为英文兜底 + 稳定 `code` |
| MAIN-011 | P2 | 死面清理：`NetOutput`、`ObjIdMap::reset`、`WorldCircuit::set_config` 删除；`Source` 由 validate 拒绝；`Element::decode` 不再声称按定义校验 |
| MAIN-012 | P2 | 批量请求不能互引；已在 `WorldUpdateRequest` 文档中写明限制 |
| MAIN-013 | P2 | 假 `Host` 与端到端用例骨架已加入 `modules/main/tests/`；验收待补 |

## ccineud-common / ccineud-main 基本链路框架缺口（第二轮）

**来源**：2026-12-11 对“进入游戏 + 编辑 + 仿真”最小链路的第二轮审查。`todo!()` 空实现仍不计入缺口；本轮处理框架契约、字段形状与文档偏差。

| ID | 级别 | 摘要 | 状态 |
|:--|:--:|:--|:--|
| MAIN-014 | P1 | 打开文档的 `sim.time` 由存档中 main 侧记录的值恢复（core 不持绝对时间）；`WorldCircuit` 另暴露 `state_info`/`diagnostics` | fixed |
| MAIN-015 | P1 | 线路 waypoint wire 引用缺索引；已加 `WaypointRef` 并统一插入/删除/创建 | fixed |
| MAIN-016 | P2 | 创建请求缺示意坐标/线路名称/分组；已补字段，元件与线路示意坐标必填 | fixed |
| MAIN-017 | P1 | `WorldError` 缺参数、空/过短路线、同元件端点错误；已补齐并把 wire 身份错误移到 `WorkspaceError` | fixed |
| MAIN-018 | P1 | `attach_line_start/end` 端点交换与 waypoint 回引未定义；已在契约中写明 | fixed |
| MAIN-019 | P1 | 线路特性按公里，长度按米；已改为米+总量，`l_per_km` 改为 `l`，支持 `ParamSource::LineLength` | fixed |
| MAIN-020 | P1 | 仿真缺固定步数/按时间步进/取消规则；已改为 `SimState::steps_per_tick`、`Step { seconds }`、`CancelStep` | fixed |
| MAIN-021 | P2 | `Frame` 携带无用的 `dt`/`scheme`；已删除，只保留时间与列 | fixed |
| MAIN-022 | P2 | 用户 scheme/speed 与投切窗口叠加过于复杂；已删除 `SimState::speed`/`scheme` 与对应命令 | fixed |
| MAIN-023 | P2 | `TRANSIENT_WINDOW_S` 是硬编码常量；已移到 `Settings::transient_window_s` | fixed |
| MAIN-024 | P2 | 多编辑整组事务化需要克隆大 world；已放弃事务化，改为顺序应用、失败停止、前缀保留与 `PartiallyApplied` | fixed（按设计取舍） |
| MAIN-025 | P2 | `FileIo` 未处理断线与关闭文档；已加 `cancel_document`，`tick` 处理 `Disconnected`；后续重构删除 `FileIo`，文件请求改由 `FileIoManager` 暂存、发起成员自行匹配完成事件 | fixed |
| MAIN-026 | P2 | `dirty`/`Meta` 规则未定义；已写明编辑标脏、仿真步进不标脏 | fixed |
| MAIN-013 | P2 | 假 `Host` 与端到端用例骨架已加入 `modules/main/tests/`（见 `doc/integration-test.md`）；用例体为 `todo!()`，验收待补 | partial |

## 备注

- 本文件只记录问题，不包含修复；已修复项的复现与修复记录见 [issues-archived.md](issues-archived.md)。
- 各项正文里的行号链接指向审查时的基线；修复轮次已推动部分行号漂移，正文描述的机制不受影响。
