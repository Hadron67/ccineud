# ccineud-core 问题清单

本文件记录 `ccineud-core` 与 `doc/ccineud-core.md` 不一致、以及实现本身存在缺陷的待办项。

- **来源**：2026-11-29 对 `ccineud-core` 的文档一致性审查（含临时测试复现；复现测试已删除，工作区只新增本文件）。
- **审查基线**：`32b6202`（另有一份未跟踪的 `ccineud-core/tests/alloc_profile.rs`）。
- **测试现状**：`cargo test -p ccineud-core` 通过（117 个单测 + 43 个集成测试，另有 3 个 `#[ignore]`），但这不能说明本清单中的问题不存在，原因见「测试与文档」一节。
- **状态**：除特别注明外均为 `open`。
- **级别定义**：
  - **P0**：静默算错、合法输入被拒，或破坏核心物理/安全不变量。
  - **P1**：违反文档明确契约，会产生错误结果、掩盖错误或让扩展静默失效。
  - **P2**：契约/工程性偏差、测试放水与文档自身矛盾；暂不改变内置元件的正确结果，但应在后续版本收敛。

## 索引

| ID | 级别 | 摘要 | 状态 |
|:--|:--:|:--|:--:|
| CORE-001 | P0 | 跨岛元件只归入一个簇：VSC 隔离直流侧静默错算，发电机悬空相被拒 | fixed |
| CORE-002 | P0 | VSC 功率平衡符号错误（`P_ac + P_dc + P_loss ≠ 0`） | fixed |
| CORE-003 | P1 | 互感网络磁通快照列在交流通道读到电流 | fixed |
| CORE-004 | P1 | LCC 逆变侧 `Q_ac` 符号与文档相反 | fixed |
| CORE-005 | P1 | `State`/`Compiled` 编号版本一致性检查未实现 | fixed |
| CORE-006 | P1 | Newton 收敛判据逐分量；残差/源值条数用 `min` 静默截断 | fixed |
| CORE-007 | P1 | `ElementOp` 未逐变体实现，通配符返回空残差 | fixed |
| CORE-008 | P1 | `World::check` 用固定 `[false,false]` 初值通道，与 `load` 不同口径 | fixed |
| CORE-009 | P1 | 计划项/电压定义边越界被静默 `Dropped` | fixed |
| CORE-010 | P1 | `import_state` 丢失 ω 更新/隐式欧拉调度与 `warnings` | fixed |
| CORE-011 | P1 | 组电流状态搬运按偏移且未取 `min`，非语义键 | fixed |
| CORE-012 | P2 | `Dirty` 是标量，不是文档要求的按块等级；事件/ω 不累计 | fixed |
| CORE-013 | P2 | 结构级重建全量丢弃 `Numeric`，无按块细化与符号分解复用 | partial |
| CORE-014 | P2 | 界面 Newton 组装每轮分配内存，违反热路径零分配 | fixed |
| CORE-015 | P2 | 参数元数据不驱动校验，与 `param_codes` 两套真值 | fixed |
| CORE-016 | P2 | 组电流编号序与组电流表未按文档实现 | deferred |
| CORE-017 | P2 | 非结构级 `finish_edits` 不标脏快照 | fixed |
| CORE-018 | P2 | `reset()` 吞诊断/不受编辑门禁；`World::new` 用 `expect` | fixed |
| CORE-019 | P2 | 符号/数值 LU 的列结构是嵌套 `Vec`，每次分解复制 O(n) 次分配 | fixed |
| TEST-001 | P1 | VSC/LCC「功率平衡」「gamma」「q」为空转断言，掩盖 CORE-002/004 | fixed |
| TEST-002 | P2 | 部分测试名不副实或只断言有限性 | fixed |
| TEST-003 | P2 | 链路容差 `5e-2`，文档承诺 2% | fixed |
| TEST-004 | P2 | 文档承诺的多项测试不存在 | partial |
| TEST-005 | P2 | KCL debug 检查被从文档删除而非实现 | fixed |
| DOC-001 | P1 | VSC 符号约定与 `simulation.md`、文档表格互相矛盾 | fixed |
| DOC-002 | P2 | `Dirty`、`reset` 门禁、跨岛元件归属等文档自身不一致/未定 | fixed |
| DOC-003 | P2 | 测试章节的覆盖率/精度声明与测试实际不符 | fixed |

---

## P0

### CORE-001 跨岛元件只归入一个簇

**状态**：已修复（2026-11-30）。

**现象**（机制描述已按修复时的复核更正）

`VSC` 的交流侧与直流侧、发电机的不同相各自持有不同的 `coupling_id`，因此分属不同的簇；编译层又按「第一个非 `None` 端子」把整只元件塞进一个簇。结果是跨簇的计划项按全局 `node_local` 解析：落在别簇非参考节点上的项被映射到本块里无关的列（下标恰好越界时才被丢弃），落在别岛参考节点上的项被当成系数为零丢弃；组电流的 KCL 打点同理，而且结果还依赖簇的编号顺序。原记录写成「在计划解析时被当成参考节点」并不准确——那只是其中一条路径，多数情况是拿到了别簇的局部下标。

**复现**（临时测试，已删除）

1. VSC：交流侧接 `g_ac`，直流侧经电容/电阻接独立的 `g_dc`。修复前 `World::check` 返回空诊断，`blocks=2 skipped=2`（直流岛所在簇的两块被跳空），直流侧整体被忽略，`Udc=0`，`Id` 被 `1/Udc` 钳位到约 `-5.86e10` A。
2. 3 相发电机第 1 相两端都留 `None`：修复前 `World::check` / `load` 报 `SymbolicSingular`；这个合法输入被拒（空相那一行拿到私有岛的局部下标，与另一相的行落在同一列）。

**修复**

采用「一只元件的全部端子同属一个簇」的模型，并删除 `coupling_id`：

- `TerminalSpec` 只剩 `(name, connection_id)`；`coupling_id`、`ElementSpec::coupling_groups()` 与 `Code::RowSpansIslands` 删除（pre-alpha，不保留兼容，诊断码顺延）。
- 岛仍由 `connection_id` 求；簇改为按元件求：一只元件全部端子（含 `None` 实例化的私有节点）所在的岛并进同一簇，再取连通分量（`compile/topology.rs`）。
- 元件归属簇直接取任一端子所在簇（`compile/mod.rs`），全部端子都未连接的元件也参与编号；`plan.rs` / `block.rs` 加「计划项与组电流不离开元件所在簇」的 debug 断言。
- 交流/直流侧、相与相仍各自成岛、各有参考节点，只是共用一个块；`K` 块对角成为分簇的定义，不再需要声明与检查。

**验收测试**

- `tests/elements.rs::vsc_with_an_isolated_dc_side_holds_the_dc_bus`：独立直流地，`check` 无诊断，直流母线被控到参考附近，负载电流与母线电压一致。
- `tests/elements.rs::lcc_with_an_isolated_dc_side_regulates_the_dc_current`：隔离直流侧仍能调节直流电流。
- `tests/elements.rs::generator_with_an_unconnected_phase_runs`：空相两端 `None`，正常装载推进，空相电流为零、其余相带载。
- `compile/mod.rs` 单测：隔离两侧 = 2 岛 / 1 簇 / 2 块 / 0 跳空，直流端子电流有 KCL 行；空相发电机合法；每只元件只落在一个簇。
- `world/invariants.rs::an_unwired_terminal_group_stays_in_its_element_cluster`：空端子组的私有岛并入元件所在的簇。

### CORE-002 VSC 功率平衡符号错误

**现象**

文档规定 VSC 的直流行是 `i_dc = -z_dc`，且 `z_dc = (P - P_loss)/U_dc` 是「注入直流网络的电流」（[ccineud-core.md:414](ccineud-core.md#L414)、[simulation.md:158-161](simulation.md#L158-L161)）。实现里直流行写成 `i_dc = +z_dc`，交流行则按「`P` 为交流侧吸收功率」实现；两侧合起来导致 `P_ac + P_dc + P_loss ≠ 0`。

**证据**

- 直流源列：`plan.rhs.push(SourceColumn::interface(n));`（系数 `+1`），[interface.rs:595-599](../ccineud-core/src/model/interface.rs#L595-L599)。
- 直流残差：`u[dc] - (P - p_loss)/U_dc = 0`，[interface.rs:714-716](../ccineud-core/src/model/interface.rs#L714-L716)。
- 交流残差：`z + h`，其中 `h = 2*conj(S)/conj(U)`，[interface.rs:697-698](../ccineud-core/src/model/interface.rs#L697-L698)、[interface.rs:767-781](../ccineud-core/src/model/interface.rs#L767-L781)。
- 文档要求平衡：[ccineud-core.md:1020](ccineud-core.md#L1020)。

**复现（VSC 单站，p_loss=0）**

```
P_ac_absorbed = -555.898  W
P_dc_absorbed = -555.898  W
sum           = -1111.797 W      // 文档要求 0
```

- 临时把交流行改成 `z - h` 后，`P_ac_abs + P_dc_abs ≈ 0`，而 21 个 element 测试仍全部通过。
- 临时把直流行按文档改成 `i_dc = -z_dc` 后，现有 VSC 测试直接 `NewtonNotConverged`（40 次迭代）。这说明控制律（`U_dc` 低于参考时把 `P` 推向负值）与当前错误符号是绑死的，修符号必须同时改控制方向。

**影响**

- 换流器在界面上同时从两侧吸收功率，凭空产生能量；所有依赖 VSC 功率平衡的真实电路都会偏。
- 文档新增的「符号约定」（[ccineud-core.md:423](ccineud-core.md#L423)）与 `simulation.md` 的 `P` 定义相反，说明文档本身也被这次实现带偏了（见 DOC-001）。

**修复方向**

1. 先在文档里统一约定：推荐采用 `simulation.md` 的「`P` = 从交流侧吸收；`z_dc` = 注入直流网络；`i_dc = -z_dc`」。
2. 按该约定改 `vsc_plan` 的直流源列系数、必要时同步翻直流电压环的误差方向。
3. 同时核对 `p_loss` 项：代码 `(P - P_loss)/U_dc` 在该约定下正确；若改用「`P` 送出」约定，则应为 `(P + P_loss)/U_dc`。当前两种约定下损耗符号都不能自洽。

**验收测试**

- 用**独立量**核对：直流侧负载功率 `Udc²/R`（或直流源功率）、交流侧逐相功率之和、`P_loss`，断言 `P_ac + P_dc + P_loss ≈ 0`；不要再用 `P` 与 `Id` 的关系式（那是残差恒等式）。
- 至少覆盖整流（`P>0` 吸收交流）与逆变（`P<0` 送出交流）两个方向。

---

## P1

### CORE-003 互感磁通快照列在交流通道读到电流

**证据**

- `mutual_outputs` 用 `out[k] = x[ports + k]`，[mutual.rs:424-430](../ccineud-core/src/model/mutual.rs#L424-L430)。
- 输出上下文的 `x` 在交流通道按「实部、虚部」展开相邻两槽，[interface/mod.rs:198-209](../ccineud-core/src/interface/mod.rs#L198-L209)。
- 因此 `ports + k` 落在组电流区，而不是额外未知量区。

**复现（理想变压器，`L0` 秩 1，1 个额外未知量）**

```
i1      = -9.900010
flux 列 = -9.900010      // 等于 i1.re，不是磁通
```

**影响**

- 交流电路中互感元件的磁通列全部错误；文档 [#L919](ccineud-core.md#L919) 承诺的「互感网络的磁通」列不可用。
- 没有任何测试读取 `ColumnCode::Flux`。

**修复方向**

- 让 `OutputCtx` 携带通道信息，或把 `x` 的排布约定写成「按通道展开」；`mutual_outputs` 按该约定取额外未知量。
- 交流磁通是复量，需要决定快照列是复列（占两槽）还是只报实部；与文档「复列占两槽」对齐。

**验收测试**

- 理想变压器（秩 1）在交流稳态下，磁通列应等于状态量 `s`，且与 `s = A·i` 的解析值一致；直流通道也应覆盖。

---

### CORE-004 LCC 逆变侧 `Q_ac` 符号错误

**证据**

- `reactive = -product * tan_phi`，其中 `product = ud*id`，[interface.rs:1054-1055](../ccineud-core/src/model/interface.rs#L1054-L1055)；快照列同样计算，[interface.rs:1216-1218](../ccineud-core/src/model/interface.rs#L1216-L1218)。
- 文档：`Q_ac = -|U_d I_d| tanφ`，[simulation.md:167](simulation.md#L167)。
- 逆变运行时必有 `ud*id < 0`，代码给出正无功，物理与文档均为负。

**影响**

- 仅影响逆变侧；整流侧恰好一致。
- 现有逆变测试把 `q_ac` 丢掉（[circuits.rs:196](../ccineud-core/tests/circuits.rs#L196)），`elements.rs` 只测整流，完全覆盖不到。

**修复方向**

- `reactive = -(ud*id).abs() * phi.tan()`（或在逆变分支单独取绝对值）。

**验收测试**

- LCC 逆变侧：断言 `q_ac < 0`，并与 `-|Ud Id| tanγ` 对照；整流侧保持现有断言。

---

### CORE-005 `State`/`Compiled` 编号版本一致性检查未实现

**证据**

- `State.numbering_version` 只写不读，[run/state.rs:52](../ccineud-core/src/run/state.rs#L52)。
- `Compiled` 只有 `topo_epoch`，没有编号版本字段，[compile/mod.rs:200-202](../ccineud-core/src/compile/mod.rs#L200-L202)。
- `advance` 开头只检查 `EditsPending` 与配置，[world/advance.rs:112-120](../ccineud-core/src/world/advance.rs#L112-L120)。
- 文档要求两者不一致时拒绝推进：[ccineud-core.md:881](ccineud-core.md#L881)、[#L1026](ccineud-core.md#L1026)。

**影响**

- 状态搬运/存档/导入之后若编号错位，没有兜底检查，可能拿旧 `x` 对 new 编号继续算；目前靠调用路径保证，但没有可验证的不变量。

**修复方向**

- `Compiled` 增加 `numbering_version`；`advance`/`step`/`ensure_numeric` 前比较 `State` 与 `Compiled` 的版本，不一致返回诊断（复用现有 `diag::Code` 或新增稳定码）。

**验收测试**

- 构造/注入版本不一致的 `World`（crate 内测试），断言推进被拒且状态不变。

---

### CORE-006 Newton 收敛判据与残差长度处理

**证据**

- 文档判据是全局 `‖F‖∞ ≤ atol + rtol‖u‖∞`（[ccineud-core.md:687](ccineud-core.md#L687)）；实现逐分量算 `norm_u`，[newton.rs:61-76](../ccineud-core/src/interface/newton.rs#L61-L76)。
- `n_u == 0` 或没有界面分量时直接返回成功、不执行 `z = g(u)`，[newton.rs:44-49](../ccineud-core/src/interface/newton.rs#L44-L49)。
- `sources` 返回条数用 `values.len().min(z_range.len())`，[newton.rs:151-153](../ccineud-core/src/interface/newton.rs#L151-L153)；残差同样 `min`，[newton.rs:196-198](../ccineud-core/src/interface/newton.rs#L196-L198)。
- 文档要求「残差条数 = 界面未知量维数，由调试断言与单测核对」：[ccineud-core.md:401](ccineud-core.md#L401)、[#L508](ccineud-core.md#L508)。

**影响**

- 一个界面变体若少写一条残差，缺的槽保持 0，Newton 可能「收敛」；这正好绕过契约检查。
- 逐分量判据与文档不一致；某些分量 `u` 很大时会比全局判据宽松。

**修复方向**

- 用全局范数，或把文档改成逐分量并说明理由。
- 在 `sources`/`residual` 中加 `debug_assert_eq!(values.len(), 期望长度)`；release 下长度不符应产生诊断/失败，而不是截断。
- `n_u == 0` 但仍存在 `Interface` 源列时，至少执行源值求值与 `H_y z`。

**验收测试**

- 一个故意少返回一条残差的 `Dynamic` 元件：debug 下断言失败，release 下该步被拒并给诊断。
- 构造 `u` 各分量量级差异很大的界面，比较全局与逐分量判据的行为。

---

### CORE-007 `ElementOp` 未逐变体实现，通配符返回空残差

**证据**

- 全库只有 `impl ElementOp for ElementData`，[element.rs:389](../ccineud-core/src/model/element.rs#L389)；没有为 `Generator`/`Vsc`/`Lcc` 等分别实现。
- `sources`/`residual`/`outputs` 都有通配分支直接返回空切片，[element.rs:457-469](../ccineud-core/src/model/element.rs#L457-L469)、[480-484](../ccineud-core/src/model/element.rs#L480-L484)、[501-505](../ccineud-core/src/model/element.rs#L501-L505)。
- 文档明确「不设空默认实现：漏写一个界面变体的残差就编译不过」，[ccineud-core.md:282](ccineud-core.md#L282)。

**影响**

- 新增一个界面变体时，漏接 `sources`/`residual` 仍能编译，运行期静默返回空残差，与 CORE-006 的截断叠加后极难发现。
- 与「单一 tagged union + 穷举分派」的扩展安全承诺相悖。

**修复方向**

- 每个变体实现 `ElementOp`；`ElementData` 只做穷举转发，对界面变体不设通配 `_ => empty`（至少 `residual`/`sources` 不设）。
- 或在 `check` 中对「声明了界面未知量但残差为空」报错，作为运行期兜底。

**验收测试**

- 加一个只有 `fill_element_spec` 的假界面变体：应编译失败（如果采用逐变体实现），或至少 `check` 报错。

---

### CORE-008 `World::check` 的初值通道硬编码

**证据**

- `compile::check` 固定传 `[false, false]`，[compile/mod.rs:309-314](../ccineud-core/src/compile/mod.rs#L309-L314)。
- 跳空判定依赖 `init_channels`，[block.rs:143](../ccineud-core/src/compile/block.rs#L143)。
- `load` 传 `self.config.init.channels`，[world/mod.rs:185-189](../ccineud-core/src/world/mod.rs#L185-L189)。
- 注释声称 `World::check` 与 `load` 走同一流水线，[check.rs:4-6](../ccineud-core/src/compile/check.rs#L4-L6)。

**影响**

- 配置声明某通道可能有非零初值时，`check` 会把 `load` 实际要建、要检查的块整块跳过；编辑器「检查」按钮与真实装载可能给出不同结论。

**修复方向**

- 给 `World::check` 增加一个接受 `InitChannels` 的变体（或在文档里明确 `check` 只按空初值方案检查，并承担漏查的后果）。

**验收测试**

- 同一网表：`check` 与 `load` 的跳空块数/诊断一致（带初值方案时）。

---

### CORE-009 计划项与电压定义边越界被静默丢弃

**证据**

- `resolve_term` 对越界行/列返回 `Dropped`，[plan.rs:343-345](../ccineud-core/src/compile/plan.rs#L343-L345)、[349-355](../ccineud-core/src/compile/plan.rs#L349-L355)。
- `check_plan_terms` 对边只校验 `var` 种类，不校验 `TerminalVoltage(t)` 下标，[check.rs:343-354](../ccineud-core/src/compile/check.rs#L343-L354)。
- `edge_node` 越界返回 `None`，该边从电位连通/回路检查消失，[check.rs:721-726](../ccineud-core/src/compile/check.rs#L721-L726)。

**影响**

- `Dynamic` 元件的错误计划被静默降级为「少一项/少一条边」，编译通过、结果错误。
- 与「结构级必须保守」相悖。

**修复方向**

- 越界计划项与非法边一律在 `check_plans` 报错；`Dropped` 只保留给「参考节点系数为零」这一种合法情形。

**验收测试**

- 一个故意返回越界行/端子下标的 `Dynamic` 元件：`check` 必须报诊断。

---

### CORE-010 `import_state` 丢失派生调度与 `warnings`

**证据**

- `import_state` 只安装 `state`/`events`、标脏快照、把 `dirty` 置 None，[archive.rs:144-151](../ccineud-core/src/world/archive.rs#L144-L151)；没有恢复 `next_omega_update`、`implicit_until`（这两个字段在 new/load/reset 中设置，[world/mod.rs:154-155](../ccineud-core/src/world/mod.rs#L154-L155)、[220-221](../ccineud-core/src/world/mod.rs#L220-L221)、[252-253](../ccineud-core/src/world/mod.rs#L252-L253)）。
- `encode_state` 不写 `State.warnings`，[archive.rs:168-192](../ccineud-core/src/world/archive.rs#L168-L192)；导入时清空，[archive.rs:236](../ccineud-core/src/world/archive.rs#L236)。
- 文档：存档 = 网表 + 事件 + `State`（含「上一步的告警」），[ccineud-core.md:475](ccineud-core.md#L475)、[#L833](ccineud-core.md#L833)；事件后的隐式欧拉窗口，[#L757](ccineud-core.md#L757)。

**影响**

- 导入后可能在错误的时刻多发一次 ω 更新，或在本应隐式欧拉的事件窗口内用梯形法，导致「存档续跑」与不中断运行轨迹不同——与确定性/回归承诺冲突。
- 导入后的快照缺少上一步告警。

**修复方向**

- 把 `next_omega_update`、`implicit_until` 及 `warnings` 纳入 blob（或声明为派生量并在导入时按 `t`/配置重算）。
- 明确 `next_omega_update` 的语义（按 `t mod interval` 还是 `t + interval`），并写入文档。

**验收测试**

- 「推进 → 导出 → 新建相同 `World` → 导入 → 继续推进」与「不中断推进」逐位一致（含 ω 更新时刻与告警）。
- `import_state` 后 `snapshot().warnings` 与导出时一致。

---

### CORE-011 组电流状态搬运未按语义键

**证据**

- 搬运时 `count = new_slots.group_current.len()`，直接按偏移读旧段，没有与旧长度取 `min`，[run/state.rs:237-241](../ccineud-core/src/run/state.rs#L237-L241)。
- 文档要求按键 `(通道, 元件, 段, 序号)`，且组电流序号就是端子序号，[ccineud-core.md:881](ccineud-core.md#L881)。

**影响**

- 同一元件在端子数不变但连接分组改变（结构级重建）时，旧电流可能搬到错误端子；若新段比旧段长，还可能越界读 `x`（Rust 下 panic），违反「不 panic」。
- 内置元件恰好满足「分组序 = 端子序」，所以测试覆盖不到；`Dynamic` 元件会出现。

**修复方向**

- 按 `terminal_current_local` 映射（端子 → 本簇列）搬运，并对缺失/多余项做默认值处理；或至少 `count.min(old_len)`。

**验收测试**

- 一个 `Dynamic` 元件，重建前后端子数相同但两个连接组的声明顺序交换：旧电流必须仍落在相同端子上。

---

## P2

### CORE-012 `Dirty` 未按块记录

**证据**

- `World.dirty: DirtyLevel` 是标量，[world/mod.rs:115](../ccineud-core/src/world/mod.rs#L115)；只有 `numeric_dirty` 是 `(cluster, channel)` 集合，[world/mod.rs:124](../ccineud-core/src/world/mod.rs#L124)。
- `mark_dirty` 只由编辑方法调用，[world/mod.rs:339-341](../ccineud-core/src/world/mod.rs#L339-L341)；事件与 ω 更新不累计。
- 文档要求每块一个 `DirtyLevel`，并给出 `Dirty { blocks: Vec<DirtyLevel> }`，[ccineud-core.md:472](ccineud-core.md#L472)、[#L583](ccineud-core.md#L583)、[#L843](ccineud-core.md#L843)。

**影响**

- `StateInfo.dirty` 不能反映事件/ω 引起的失效；块级重建只能靠 `Numeric` 内部比较 `dt/scheme/omega` 兜底。
- 与文档的失效/重建模型不一致，后续做真正的按块重建时缺少信息。

**修复方向**

- 把 `dirty` 改成按 `(cluster, channel)` 的等级表，`join` 取最大值；`apply_event`/`update_omega` 也累加；`EditReport.level` 仍取最大值。

**状态**：已修复（2026-11-30）。

**修复**

- `World.dirty` 改为 `world::dirty::Dirty`：结构级是一个全局标记（整份 `Compiled` 失效，块级明细没有意义），其余等级按 `(簇, 通道)` 存 `DirtyLevel`，同一块 `join` 取最大值；`DirtyLevel` 的偏序与 `Display` 不变。
- 编辑方法经 `mark_edit` 记账：结构级置全局标记，数值/右端级按元件所在的簇落到两个通道上；跳空块也记（`EditReport` 仍反映编辑判定），`ensure_numeric` 只重建实际存在的块。`modify_element` 在编辑当下就记账，删除了 `numeric_dirty`/`numeric_edits` 两套重复记账。
- 事件在 `apply_event` 里按同一分级落块，不再只处理数值级；`update_omega` 按 `Dirty` 表标所有交流块。两者都不触碰编辑门禁（`edits_pending`）。
- 消费点：`finish_edits` 消费结构级（重编译后清空），数值级留在表里由 `ensure_numeric` 在下一步开头按 `rebuild_blocks` 重建并清掉；右端级在提交时或下一次数值构建时直接丢弃。`EditReport.level` 仍是表内最大值；`StateInfo.dirty` 也是最大值，但现在能反映事件/ω 引起的失效。

**验收测试**

- `world/dirty.rs` 单测：同一块 `join` 取最大值、结构级覆盖所有块、`clear_rhs`/`take_numeric` 的取舍。
- `world/mod.rs::edits_are_recorded_on_the_affected_blocks`：数值级编辑只落在元件的簇上；提交后仍标待重分解，下一步消费后归零。
- `world/mod.rs::events_are_recorded_on_the_element_blocks`：事件按同一规则落块且不置 `edits_pending`，下一步消费。
- `world/mod.rs::numeric_edit_only_rebuilds_the_affected_cluster`：两个独立簇，只有被编辑的块被记录/重建，另一个簇的 `K` 与重建计数逐位不变。
- `world/invariants.rs::the_frequency_update_records_the_ac_blocks`：频率更新只标交流块，下一次数值构建清空记录。

---

### CORE-013 结构级重建全量丢弃数值产物

**证据**

- `finish_edits` 结构级重建整个 `Compiled`，随后 `resize_products()` 把 `numeric` 清空，[world/edit.rs:188-227](../ccineud-core/src/world/edit.rs#L188-L227)、[world/mod.rs:494-502](../ccineud-core/src/world/mod.rs#L494-L502)。
- 文档要求结构级内部按块细化，模式不变时复用已有符号分解，[ccineud-core.md:583](ccineud-core.md#L583)。

**影响**

- 性能契约未达成：一次局部结构编辑会触发全网络重新符号分解与数值分解；与文档的「只重做受影响的块」不符。

**修复方向**

- 保持现有「全量编译」作为正确性后备，但至少复用未变簇的 `symbolic` 与数值 LU；或在文档里明确首版不做该优化并下调承诺。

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

### CORE-014 界面 Newton 组装每轮分配

**证据**

- `assemble_component` 每个分量每轮用 `Mat::zeros` 重建 Jacobian、按分量新建 `offsets` 向量，[interface/residual.rs:29-37](../ccineud-core/src/interface/residual.rs#L29-L37)；每一对 (测量元件, 源元件) 都走 `submatrix` + 两次 `mul`，各分配一个矩阵，[residual.rs:81-87](../ccineud-core/src/interface/residual.rs#L81-L87)；`DenseLu::factor` 克隆 Jacobian 并分配置换向量，[newton.rs:89](../ccineud-core/src/interface/newton.rs#L89)、[dense.rs:679-686](../ccineud-core/src/linalg/dense.rs#L679-L686)；`DenseLu::solve` 再分配一个右端副本，[dense.rs:741](../ccineud-core/src/linalg/dense.rs#L741)。
- 每个分量每轮的分配数约为 `5 + 3P`（`P` 为该分量内「有测量 × 有源」的元件对数）；单个 VSC 分量约 8 次/迭代。`InterfaceWorkspace` 本来就持有 `jacobian`/`rhs` 字段，却被整体覆盖，等于没有复用。
- 文档：热路径零分配、暂存按上界预分配，[ccineud-core.md:13](ccineud-core.md#L13)、[ccineud-core.md:1018](ccineud-core.md#L1018)。

**与 `tests/alloc_profile.rs` 无关**

本项原先引用 [alloc_profile.rs:97](../ccineud-core/tests/alloc_profile.rs#L97) 的「只打印分配次数、不断言为 0、被 `#[ignore]`」，属于误读。该文件剖析的是 `compile`、`Numeric::build`、`SymbolicLu::factor` 与 `SparseLu::clone` 的分配（`factor` 约 4 次/未知量，clone 与之同数同字节），是为「把 `SymbolicLu` 的嵌套 `Vec` 拍平」做的前后对比实验，代码路径不经过 `World`、界面层或 Newton；它的 `#[ignore]` 与「只打印」是剖析工具的合理形态。热路径的零分配断言应新增在世界推进层，而不是改造这个工具——它测的 `compile`/`factor` 是重建期产物，本来就会分配。

**修复方向**

- `InterfaceWorkspace` 增加按分量上界的 Jacobian/RHS、`hy_block`/`intermediate`/`product` 暂存与 `DenseLu` 的复用缓冲；`assemble_component` 改用 `Mat::resize_zeroed` + `mul_add_into` 就地累加。`apply_hy` 保持稠密乘：它不是分配点，`Mat` 里 `H_y` 本来就是稠密的。
- 新增 release 下的热路径零分配回归测试（计数 allocator，预热后连续 `World::step` 断言 0 次分配）；`tests/alloc_profile.rs` 保持剖析工具身份。

**评估（2026-11-30，本轮未做）**

需要重做 `assemble_component`/`submatrix` 的暂存布局（按分量上界预分配、就地乘加），并把 `DenseLu` 的分解/回代缓冲提到工作区；这是热路径工程项，牵动界面层的内部布局，但不改变任何接口。叠加在步进层：`Controller::new` 每步重建排序后的步长表，也需要一并消除才能让「一步零分配」成立。

**修复（2026-12-01）**

- `InterfaceWorkspace` 增加 `offsets`、`hy_block`/`intermediate`/`product` 暂存与 `DenseLu` 的复用缓冲；新增 `Mat::resize_zeroed`（复用容量并清零），`assemble_component` 改为就地写 Jacobian/RHS、用 `mul_add_into` 做两级链式乘加，`DenseLu::refactor`/`solve_with` 在既有缓冲上分解与回代。每轮 Newton 的分配从 `5 + 3P` 降到 0，只在首次装配时按分量上界增长一次缓冲。
- 步进层随之消除两处热路径分配：`Controller` 改为借用配置、按需求极值，不再每步收集/排序步长表；`World::advance`/`step` 内部改用 `state_ref()`，不再为读 `t`/`dt` 构造带 `frequencies` 向量的 `StateInfo`。
- 新增 `tests/alloc_hot_path.rs`：release 下预热后连续 `World::advance` 覆盖 32 步，断言 0 次分配、0 次数值重建；步长取 `1/4096`（精确二进制分数）使 `t` 保持步长整数倍，否则浮点舍入会改变 `dt` 并触发合法的重分解。debug 下该测试标 `ignored`，因为 debug 的逐块 KCL 检查自身分配。
- `tests/alloc_profile.rs` 保持剖析工具身份（原「断言 0」方向作废）；符号/数值 LU 结构复制造成的重建期分配另记为 CORE-019。

---

### CORE-015 参数元数据不驱动校验

**证据**

- `param_in_bounds` 只被自己的单测调用，[spec.rs:745-760](../ccineud-core/src/model/spec.rs#L745-L760)。
- `check` 实际使用变体里硬编码的 `element.data.param_codes()`，[check.rs:80](../ccineud-core/src/compile/check.rs#L80)、[element.rs:177](../ccineud-core/src/model/element.rs#L177)。
- VSC 声明完全不 `push` `spec.params`，[interface.rs:521-541](../ccineud-core/src/model/interface.rs#L521-L541)；Generator 的 `p` 元数据范围 `[1,512]`，实际只查 `p == 0`。

**影响**

- 文档承诺的「声明承担参数上下界校验与表单字段清单」没有落地；两套真值会漂移，上层表单也拿不到完整参数清单。

**修复方向**

- 以 `ParamMeta` 为准做校验（或从 `param_codes` 生成元数据），删除重复的硬编码表；给 VSC/LCC 补齐声明。

---

### CORE-016 组电流编号序与组电流表未按文档

**证据**

- 组电流按 `BTreeMap<connection_id, Vec<terminal>>` 编号，[block.rs:227-234](../ccineud-core/src/compile/block.rs#L227-L234)，文档要求按 `(元件, 端子)`，[ccineud-core.md:530](ccineud-core.md#L530)。
- 组电流表只存 `(element, terminal, return_terminal)`，[block.rs:25-32](../ccineud-core/src/compile/block.rs#L25-L32)；文档要求同时记两端所接节点，并作为 KCL/Layout/测量的唯一读取源，[#L531](ccineud-core.md#L531)；实际测量解析读 `terminal_current_local`，[compile/mod.rs:556-564](../ccineud-core/src/compile/mod.rs#L556-L564)，Layout 读 slots。

**影响**

- 内置变体的 `connection_id` 递增，恰好与端子序一致；自定义元件可能不同，导致 Layout 下标与文档口径不符，测量/搬运都依赖隐式假设。

**修复方向**

- 按端子序生成组电流；组电流表补节点字段，并让 KCL、Layout、测量解析统一读它。

**评估（2026-11-30，本轮未做）**

会改变编号顺序与 `Layout`/快照下标的对外口径，并要把 KCL 打点、测量解析、状态搬运统一到组电流表上；属于编译编号层的重排。内置变体的 `connection_id` 恰好递增，行为不变，所以风险主要在外来 `Dynamic` 元件。本轮补上了按端子键的状态搬运（CORE-011），次序问题与组电流表字段仍按本项保留。

---

### CORE-017 非结构级 `finish_edits` 不标脏快照

**证据**

- 非结构分支只清记账并 `set_dirty(None)`、`set_edits_pending(false)`，[world/edit.rs:229-237](../ccineud-core/src/world/edit.rs#L229-L237)。
- 只有结构分支经 `resize_products` 标脏，[world/mod.rs:494-499](../ccineud-core/src/world/mod.rs#L494-L499)。
- 文档把 `finish_edits` 列入「步以外的状态改变，只把缓冲标脏」，[ccineud-core.md:924](ccineud-core.md#L924)。

**影响**

- 右端级/数值级编辑提交后，`snapshot()` 仍返回旧的 `columns`（直到下一步），与文档不一致。

**修复方向**

- `finish_edits`（以及 `set_events`/`clear_events` 等改状态入口）统一 `set_snapshot_dirty()`。

---

### CORE-018 `reset` 与构造路径的健壮性

**证据**

- `reset` 直接 `self.state.reset(...).ok()`，吞掉非法初值方案的诊断，[world/mod.rs:237-255](../ccineud-core/src/world/mod.rs#L237-L255)；且不像 `advance` 那样做 `ensure_not_editing`。
- `World::new` 对空网表编译使用 `.expect("the empty netlist always compiles")`，[world/mod.rs:139-140](../ccineud-core/src/world/mod.rs#L139-L140)。
- 文档 API 表写 `reset() → ()`，但「待提交状态」一节又说 `reset` 应返回 `EditsPending`，[ccineud-core.md:885](ccineud-core.md#L885)。

**影响**

- 非法初值（含非有限值）在 `reset` 时可能被部分应用或静默忽略，之后的第一步才出现 NaN/被拒；空网表编译一旦回归就 panic。

**修复方向**

- 先修文档签名（`reset` 是否可失败）；若保持 `()`，至少把 `reset` 分成「校验 + 应用」并在失败时保持旧状态；`World::new` 改 `expect` 为显式不变量或返回空 `Compiled` 的确定路径。

### CORE-019 符号/数值 LU 的列结构是嵌套 `Vec`，每次分解复制 O(n) 次分配

**证据**

- `SymbolicLu` 用六个 `Vec<Vec<u32>>` 存列结构（`l_rows`/`l_slots`/`l_pos`/`u_cols`/`u_slots`/`u_pos`），[symbolic.rs:66-78](../ccineud-core/src/linalg/symbolic.rs#L66-L78)；`SparseLu` 的 `l_slots`/`l_pos`/`u_slots`/`u_pos` 同样是嵌套结构，[numeric.rs:22-34](../ccineud-core/src/linalg/numeric.rs#L22-L34)。
- `factor` 把这些列结构逐列克隆进 `SparseLu`，[symbolic.rs:562-573](../ccineud-core/src/linalg/symbolic.rs#L562-L573)；符号分析阶段也逐消元步新建 `lk`/`lpk`/`uk`/`upk`，[symbolic.rs:477-500](../ccineud-core/src/linalg/symbolic.rs#L477-L500)。
- 实测（release，`CCINEUD_GRID=40`，`n = 4720`）：`factor` 共 18882 次分配，恰为 4.00 次/未知量；`SparseLu::clone` 的分配次数与字节数都与 `factor` 完全相同，说明这部分分配就是结构复制，数值消元本身几乎不分配。

**影响**

- 每次数值重建付 O(n) 次小分配，而不是常数次大分配；CORE-013 复用符号分解之后，`factor` 的这一段成本仍在。它是重建期成本，不属于「热路径零分配」契约（见 CORE-014）。

**修复方向**

- 把 `SymbolicLu` 与 `SparseLu` 的列结构改成「扁平 `Vec<u32>` + 每列偏移」，分析阶段直接向扁平缓冲追加；`factor`/`solve` 按偏移切片访问，克隆变成少量大块 `memcpy`。
- 可选：给 `tests/alloc_profile.rs` 增加 `factor` 的分配上界断言（如 ≤ 1 次/未知量）作为性能回归门槛；它不是热路径，不要求 0。

**评估**：pre-alpha 的纯性能项，不改变结果。验收前提是拍平前后 `factor`/`solve` 的结果逐位一致（现有单测与 `tests/elements.rs`/`tests/circuits.rs` 已覆盖），并用 `tests/alloc_profile.rs` 记录前后分配数。

**修复（2026-12-01）**

- 新增 `linalg/columns.rs` 的 `Columns`：一份扁平 `Vec<u32>` 加每列起始偏移（`offsets[n] == values.len()`），`begin_column`/`push` 直接向同一缓冲追加，`column(k)` 按偏移取切片。`SymbolicLu` 的 `l_rows`/`l_slots`/`l_pos`/`u_cols`/`u_slots`/`u_pos` 与 `SparseLu` 的 `l_slots`/`l_pos`/`u_slots`/`u_pos` 全部改用它；`SparseLu` 不再复制 `l_rows`/`u_cols`（`solve` 用不到，`factor` 从符号结构读）。
- 分析阶段不再逐消元步新建 `lk`/`lpk`/`uk`/`upk`；`row[r].clone()` 改成 `mem::take`（这一行本来随后就被 `clear`）。`factor`/`solve` 按 `column(k)` 切片访问，前代/回代改用 `zip` 迭代。
- 新增单测 `linalg::symbolic::tests::flat_factor_columns_agree_with_the_filled_pattern`：对 2/5/9 阶五点网格核对「填充模式 = 主元 ∪ L ∪ U」，并核对每个 L/U 槽按偏移切片读出的 `(行, 列)` 与 `filled.find` 一致；`factor` 里加了同一条不变量的 debug 断言（debug 全量测试通过，说明 MNA 与通用分析两条路径都满足）。
- 分配（release，与 CORE-014 同一台机器）。`CCINEUD_GRID=40`（`n = 4720`，三次重复相同）：`factor` 18882 → 14 次（4.00 → 0.00 次/未知量，1695 → 1326 KiB），`SparseLu::clone` 18882 → 14 次，`numeric build` 22010 → 3142，`compile` 164338 → 133439。`CCINEUD_GRID=80`（`n = 19040`，单次）：`factor` 与 `clone` 都是 76162 → 14 次，`numeric build` 88810 → 12662，`compile` 665556 → 539530。分配数与未知量数无关，只剩缓冲区。
- 耗时（同机、同 release）：`CCINEUD_GRID=40` 三次稳态 `factor` 4.02–4.08 → 3.65–3.73 ms、`clone` 366–390 → 129–146 µs、一次 `solve` 278–279 → 98–100 µs；`CCINEUD_GRID=80` 单次 `factor` 44.9 → 35.6 ms、`clone` 1.50 → 0.59 ms、`solve` 1.35 → 0.60 ms。回代变快主要是切片访问替代了逐层 `Vec` 指针追踪与下标越界检查。
- 逐位一致：用临时测试在混合交直流电路（7×7 电阻网格 + 每节点对地电容 + 正弦电压源 + 一台发电机，256 步、`omega_update_interval = 0.05` 触发交流重建与频率更新）上哈希全部快照列的 `f64::to_bits`，改动前后 8 个采样点与最终指纹完全相同；临时测试已删除。
- `tests/alloc_profile.rs` 保留剖析工具身份，并加了两条断言：`factor` 与 `clone` 的分配数都 ≤ 24（当前 14）。它比「≤ 1 次/未知量」更严：结构复制是常数次大块 `memcpy`，若逐列容器再回来就会立刻失败。

---

## 测试与文档

### TEST-001 空转断言掩盖 P0/P1

| 位置 | 断言 | 问题 |
|:--|:--|:--|
| [elements.rs:779](../ccineud-core/tests/elements.rs#L779) | `p - u_dc*i_dc ≈ 0` | 是 VSC 直流残差的恒等变形；CORE-002 的符号错误在两种符号下都成立 |
| [elements.rs:775](../ccineud-core/tests/elements.rs#L775) | `q ≈ 0` | `q` 列直接回显 `q_ref`（[interface.rs:756](../ccineud-core/src/model/interface.rs#L756)），`q_ref=0` |
| [circuits.rs:197](../ccineud-core/tests/circuits.rs#L197) | `gamma ≈ 0.98` | `gamma` 列回显 `gamma_ref`（[interface.rs:1200](../ccineud-core/src/model/interface.rs#L1200)） |
| [circuits.rs:207](../ccineud-core/tests/circuits.rs#L207) | `-u_d*i_d ≈ p_ac` | `p_ac` 就是 `-(ud*id+p_loss)`（[interface.rs:1216](../ccineud-core/src/model/interface.rs#L1216)） |
| [elements.rs:818-821](../ccineud-core/tests/elements.rs#L818-L821) | `alpha ∈ [min,max]` | `alpha` 由 `sat_real` 夹出，恒真 |

**最有力证据**：临时把 VSC 交流行改成 `z-h` 后，CORE-002 的功率平衡变为 0，而 21 个 element 测试仍全绿；把直流行按文档改成 `i_dc=-z_dc` 后，测试因 Newton 不收敛而失败。说明这组测试没有验证它声称验证的物理关系，而是与实现内部符号绑定。

**修复方向**：用独立量（直流负载功率、逐相交流功率、`Udc²/R`、独立 `InitialPlan` 初值）核对；见 CORE-002 的验收测试。

### TEST-002 名不副实或过弱的测试

- [compile/mod.rs:1153-1166](../ccineud-core/src/compile/mod.rs#L1153-L1166)：测试名与注释声称「两理想源并联先报结构错」，实际只建一个源并断言 `symbolic.is_some()`；删掉报错逻辑也通过。
- [regression.rs:215-271](../ccineud-core/tests/regression.rs#L215-L271)：随机网格唯一断言是 `is_finite`，全零解也能过。
- [invariants.rs:478-489](../ccineud-core/src/world/invariants.rs#L478-L489)：「编译确定性」只比长度/计数，不比行、K/C、模式内容。
- [invariants.rs:446-448](../ccineud-core/src/world/invariants.rs#L446-L448)：`let _ = World::check(...)` 无断言，把 CORE-001 的「合法输入被拒」记成可接受。
- [frequency.rs:173-184](../ccineud-core/tests/frequency.rs#L173-L184)：两机平均是把 `state.frequencies` 自己相加再比 150，未逐项核对 200/100。

### TEST-003 容差与文档不符

- 输配电链逐节点 `5e-2`（[circuits.rs:119-124](../ccineud-core/tests/circuits.rs#L119-L124)），文档承诺「2% 级」（[ccineud-core.md:1081](ccineud-core.md#L1081)）。
- VSC 有功只断言 `abs()>1`（[elements.rs:776](../ccineud-core/tests/elements.rs#L776)），未核对约 `Udc²/R`。
- 变压器变比断言允许 ±1.0（[elements.rs:346-349](../ccineud-core/tests/elements.rs#L346-L349)），虽然同一测试另有相量比对，但该断言本身过松。

### TEST-004 文档承诺但缺失的测试

- 分级用例：`l0` 缩放（数值级）、`L0` 秩变（结构级）完全没有；源幅值用例未断言 `topo_epoch`（[world/mod.rs:640-740](../ccineud-core/src/world/mod.rs#L640-L740)）。
- `H_y` 的复源+复测量与复数域参考比对。
- `n=1` 与 `n=3` 轨迹逐位一致、统一前后逐位一致、两通道共享一份符号分解。
- 事务性（失败 `load`/`finish_edits` 不推进 `topo_epoch`、失败 `load` 不改网表）。
- `load` 清空事件、`compact` 重映射事件、删除元件后事件丢弃并告警。
- 存档往返的「事件表与状态逐位一致」、改初值方案后导入被拒。
- 零分配断言（见 CORE-014；已由 `tests/alloc_hot_path.rs` 覆盖）。
- KCL debug 断言（见 TEST-005）。

### TEST-005 KCL debug 检查被文档删除

- 提交 `5af7771` 把「每步之后 KCL 残差为零（debug 构建中检查）」改为「KCL 行由编号阶段按组电流表打点，构造上成立；集成测试抽查」，[ccineud-core.md:1018](ccineud-core.md#L1018)。
- 代码里没有 KCL 残差检查；CORE-001 的静默错算正是「构造上成立」被跨簇假设打破后的结果。
- CORE-001 已修复，「跨簇打点」这个根因不再可能（编号阶段与计划解析都有同簇 debug 断言），但逐块 KCL 残差检查仍然缺失。建议：恢复 debug 下的逐块 KCL 残差检查（每步或每 N 步），或在文档里明确「不做该检查」。

### DOC-001 VSC 符号约定自相矛盾

- [ccineud-core.md:423](ccineud-core.md#L423) 说「`P>0` 表示向交流网送出有功，同时从直流侧吸收 `P-P_loss`」；但 [simulation.md:153-161](simulation.md#L153-L161) 说 `P` 是「从交流侧吸收的有功」，`z_dc` 是「注入直流网络的电流」。
- 同一文档 [ccineud-core.md:414](ccineud-core.md#L414) 又写 `i_dc = -z_dc`，与实现 `i_dc = +z_dc` 及当前测试都不一致。
- 「吸收 `P-P_loss`」本身在损耗为正时也不闭合（应为「吸收 `P+P_loss`」或按吸收约定写）。
- 建议先定一份唯一约定，再改代码与测试；见 CORE-002。

### DOC-002 文档自身不一致/未定

- 按块 `Dirty`（[#L472](ccineud-core.md#L472)、[#L583](ccineud-core.md#L583)、[#L843](ccineud-core.md#L843)）与实现的标量、以及 `StateInfo.dirty` 的「等级」措辞不一致。
- `reset` 是否应返回 `EditsPending`：API 表写 `reset() → ()`，[#L885](ccineud-core.md#L885) 又把它列入门禁清单。
- 「一块 = (簇, 通道)」与「界面元件交流/直流不并岛」之间缺少「一只元件跨多个块」的规则；CORE-001 的根因就在这条空白上。已在 CORE-001 的修复中定案：一只元件只落在一个簇里，交流/直流侧与相与相是不同的岛、同一个块。
- 「检查流水线与 load 相同」的注释/文档与 `World::check` 固定 `[false,false]` 不一致（CORE-008）。

### DOC-003 测试章节声明与测试实际不符

- 文档声称的 2% 链路精度、`H_y` 复量参考、`n=1↔n=3` 逐位一致、事务性、事件重映射、存档逐位续跑等均无对应测试（TEST-003/004）。
- `progress.md` 仍写「109 个单测 + 5 个集成测试」，实际为 117 + 43（另 3 ignored），已过时。
- `tests/alloc_profile.rs` 曾未跟踪但已被文档列为测试文件；现随 `e7e83f5` 纳入仓库，文档也改为按「符号/数值 LU 分配剖析」描述（CORE-019），不再当作热路径零分配断言。

---

## 建议修复顺序

1. **CORE-001（已修复）+ CORE-002**：这两项会静默算错或拒绝合法输入，且互相独立，优先修一个再修另一个。
2. **CORE-003 + CORE-004**：小范围、可独立验证的物理错误，补充独立参考测试。
3. **CORE-005/006/007/008/009/010/011**：契约与安全网，按「先加检查、再加测试」的方式逐项落地。
4. **CORE-012~018**：架构/性能/健壮性，在功能稳定后统一处理。
5. **TEST-001~005 / DOC-001~003**：与上述修复同步进行；特别是 TEST-001 必须与 CORE-002 一起改，否则修完仍无法证明修对了。

## 备注

- 本清单只记录问题，不包含修复；所有复现均在临时测试中完成并已删除。
- 工作区当前另有与本清单无关的改动：`doc/ccineud-ui.md` 的未提交修改，以及未跟踪的 `ccineud-core/tests/alloc_profile.rs`。

## 修复记录（2026-11-30）

本轮按「先修不影响架构的项」处理：CORE-002~011、015、017、018 与其测试/文档项已修；CORE-012/013/014/016 经复核确实属于失效模型、按块重建、热路径分配与编译编号的重排，单列「评估」保留。存档格式因此升到 `FORMAT_VERSION = 3`（pre-alpha，不保留旧 blob 兼容），诊断码新增 `Code::ElementContractViolation = 46`。

**2026-11-30 后续轮**：CORE-012 按「修复方向」落地（按 `(簇, 通道)` 的 `Dirty` 表，编辑/事件/ω 累计），详见该节的「修复」与 `ccineud-core.md` 的「失效与重建」「编辑」。

- **CORE-002**：统一采用 `simulation.md` 的约定（`P` = 从交流侧吸收，`z_dc` = 注入直流网络）。`vsc_plan` 的直流行改成 `i_dc = -z_dc`（源列系数 `-1`），电压环误差改成 `u_ref - u_dc` 并同步 `dfdy` 符号。测试：整流站用 `Udc²/R` 与电网支路电流核对 `P` 并覆盖无功；新增逆变方向（直流源高于参考）与含 `P_loss` 的两个用例，断言 `P + Udc·Id + P_loss = 0`。
- **CORE-003**：`OutputCtx` 增加 `channel`；互感网络的 `Flux` 列改为复列（两槽），`mutual_outputs` 在交流通道按 `2·ports + 2k` 取复状态、直流通道补零。测试：内部单测核对两通道取槽，集成测试核对 `flux = A·i` 且不等于组电流。
- **CORE-004**：`Q_ac = -|U_d I_d| tanφ`（含导数按 `sign(U_d I_d)` 处理），快照列同步。测试：逆变侧断言 `Q_ac < 0`、等于 `-|Ud Id| tanγ`，并用电网支路电流独立核对 `P_ac/Q_ac`；整流侧同样核对。
- **CORE-005**：`Compiled` 增加 `numbering_version` 与 `with_numbering_version`；`advance`/`step`/`ensure_numeric` 前置比较 `State` 与 `Compiled` 的版本，不一致返回 `StateVersionMismatch`；`reset` 同时给产物打版本。测试：注入错位版本后两种推进都被拒且状态不变。
- **CORE-006**：收敛判据改为全局 `‖F‖∞ ≤ atol + rtol‖u‖∞`（抽出 `converged` 并加单测）；`sources`/`residual` 的条数与 Jacobian 维数改为精确校验，不符即 `ElementContractViolation`（不再用 `min` 截断）；`n_u == 0` 时仍求值源值并合成 `y = y0 + H_y z`。测试：缺残差/缺源值的 `Dynamic` 元件被拒并给出该码；无未知量的界面源仍然生效。
- **CORE-007**：`ElementData` 的 `sources`/`residual`/`outputs` 不再有通配分支，逐变体穷举；运行期兜底即 CORE-006 的长度校验。加一个只有声明、残差为空的假界面变体测试（release/debug 都拒绝）。
- **CORE-008**：新增 `compile::check_with`/`World::check_with(&netlist, channels)`，`check` 仍按空方案。测试：同一网表下 `check_with` 与 `load` 的跳空块数一致，空方案多跳一块。
- **CORE-009**：电压定义边的端点下标越界在 `check_plan_terms` 报 `PlanSlotOutOfRange`；`resolve_term` 对越界行/列加 `debug_assert!`，`Dropped` 只剩「参考节点系数为零」。测试：故意返回越界端子与越界边的 `Dynamic` 元件必须报诊断。
- **CORE-010**：存档（v3）纳入 `next_omega_update`、`implicit_until` 与 `State.warnings`；`Code` 增加 `as_u16`/`from_u16` 与全枚举往返测试。测试：导出后导入的调度、告警与快照逐项一致；事件后位于隐式欧拉窗口内时，续跑与不中断推进逐位一致。
- **CORE-011**：结构级状态搬运按 `terminal_current_local` 把组电流映射到相同端子（不再按偏移），额外未知量仍按段内序号取 `min`。测试：交换两个连接组的声明顺序并强制重编译后，端子 0 与端子 2 的电流不变。
- **CORE-012**：`World.dirty` 改成按 `(簇, 通道)` 的 `Dirty` 表（结构级为全局标记）；编辑、事件与 ω 更新都累计，`finish_edits` 消费结构级、`ensure_numeric` 按表只重建数值块并清掉记录；删除 `numeric_dirty`/`numeric_edits` 的重复记账。测试见该节的验收测试。
- **CORE-015**：`ElementOp` 增加默认空实现的 `parameter_values`；`ParamValue` 与声明里的 `ParamMeta` 成为唯一真值，`check` 按声明校验有限性与上下界；VSC/LCC 补齐参数声明，`param_codes` 只保留矩阵维数、容量与跨参数关系。测试：每个内置变体的真实参数都有值；`tau_i = 0`、`p = 513` 报 `ParamOutOfRange`，`NaN` 报 `ParamNonFinite`。
- **CORE-017**：`finish_edits` 与非结构提交改为 `mark_snapshot_stale`（同时标脏列缓冲），`set_events`/`clear_events` 也标脏快照。测试：提交 `q_ref` 修改后不推进也能在 `snapshot()` 看到新的 `Q` 列。
- **CORE-018**：`reset` 改为 `Result<(), Diagnostics>`，先在副本上按 `finish_edits` 的口径校验初值方案再整体替换（失败时状态不动），并补上编辑门禁；`World::new` 用 `Compiled::empty` 作为显式兜底，删除 `expect`。测试：非法方案下 `reset` 返回诊断且 `t`/版本/节点值不变；编辑中 `reset` 返回 `EditsPending`。
- **TEST-001/002/003**：VSC 的无功改为非零给定并对照电网支路电流；LCC 两侧都加交流功率的独立核对，逆变侧核对 `α = π − γ`；随机电阻网补上独立稠密节点参考；编译确定性改为逐字段比较；`two_generators` 逐台核对上报频率；`symbolic_failure` 真的建两个并联理想源并断言结构错误先于分解；变压器变比断言收紧到 7%，输配电链逐节点容差收紧到 2%。
- **TEST-004**：补上 `l0` 缩放（数值）/`L0` 秩变（结构）、右端编辑不推进 `topo_epoch`、失败的 `load`/`finish_edits` 事务性、`load` 清空事件、删除元件丢弃事件并告警、`compact` 重映射事件等用例。仍缺：$n=1$↔$n=3$ 逐位一致、统一前后逐位一致、`H_y` 复量参考、按块重建的性能断言（见 DOC-003 的更新）。
- **TEST-005**：debug 构建在每次接受步后逐块重算 `K x − b` 的 KCL 行并与编号阶段的打点表比对（打点错位立即断言）；物理残差留给 LU 精度，文档已改成这个口径。
- **DOC-001/002/003**：`ccineud-core.md` 的 VSC 符号约定改成与 `simulation.md` 一致，`check`/`check_with`、`reset` 签名、`Dirty` 现状、KCL 检查与测试章节同步；`progress.md` 的测试计数与缺口更新。

## 修复记录（2026-12-01）

- **CORE-013（部分）**：结构级重建复用未变簇的符号分解——`Cluster.symbolic` 按所有权转移复用（`PendingCompiled`，不含智能指针），新增 `symbolic_key` 与 `compile_reusing`，`finish_edits` 与结构级事件接入；数值 LU 与 $H_y$ 仍全量重做，本项保持 `partial`（详见该节）。
- **CORE-014**：界面 Newton 的组装与稠密 LU 全部改到 `InterfaceWorkspace` 的复用缓冲上（`Mat::resize_zeroed`、`mul_add_into`、`DenseLu::refactor`/`solve_with`）；`Controller` 不再每步分配，`advance`/`step` 内部改用 `state_ref()`；新增 release 下的 `tests/alloc_hot_path.rs` 断言预热后连续 32 步零分配、零数值重建（debug 下因 debug KCL 检查分配而标 `ignored`）。原先「把 `tests/alloc_profile.rs` 改成零分配断言」的方向作废：该文件是符号/数值 LU 的剖析工具，结构复制分配另记 CORE-019（open）。
