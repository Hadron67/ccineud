# 实现进度

对应任务：按 `doc/ccineud-main.md`、`doc/ccineud-lib.md`、`doc/integration-test.md` 实现 `ccineud-main`、`ccineud-common`、`ccineud-lib`。

本文件记录每轮的完成项、实现时补出的取舍与下一步。文档冲突时仍以 `doc/implementations.md` 的 crate 分工为准。

## 本轮完成（第 29 轮）：`IT-ALARM-004/005/007` 未接线端子、无接地与告警生命周期

### 显示级别：信息级告警不再显示成「无」

- 缺陷：`AlarmTable.level_of` 返回线格式的级别编号（信息 0 / 警告 1 / 错误 2），而 `metric.alarm.level` 行的文档编号是 0 无 / 1 信息 / 2 警告 / 3 错误。`RowAccess::AlarmLevel` 以前用 `level_of`，于是**只有信息级告警的对象显示 0（无）**，与「没有告警」无法区分。
- 修正：新增 `AlarmTable::display_level_of`（`levels` 里有该对象就返回 `level + 1`，否则 0），`RowAccess::AlarmLevel` 改用它；`level_of` 保留线格式语义（线格式的 `Alarm.level` 不变）。
- `it_scene_009` 的警告 → 2、无告警 → 0 断言不受影响；本轮用例覆盖信息 → 1、警告 → 2。

### `IT-ALARM-004`：未接线端子

- 夹具 `unconnected_pin_fixture` 在默认内容上加两条 `AlarmSubject::Pin` 规则，条件都是 `PinConnected == 0`：
  - code 20：信息级，覆盖所有元件引脚（未接线端子）；
  - code 21：警告级，只覆盖 tag `load` 的引脚（进线悬空）。
- 用例在 `preset.example` 上断言：
  - 居民楼的三相进线六个端口里，3、5 两个回线端口没有接线 → 同时命中 20 与 21；`level_of = 1`（警告）、`display_level_of = 2`、显示行值 2.0（每对象只有一条最高级行）；
  - 0/1/2/4 四个已接线端口没有任何告警；
  - 在母线上新增一个抽头：抽头引脚未接线 → 只有 20（显示行 1.0）；
  - 抽头 → 负荷端口 5 拉一条线：两个引脚的告警都消失，显示行回到 0；
  - 删除这条线：两脚恢复 20 / 20+21。

### `IT-ALARM-007`：去重与生命周期

- 同一未接线负荷引脚跨 5 tick 持续告警：id 与 `since` 都不变。
- 接线后该行从主侧表和渲染镜像里删除（删未知 id 会被协议检查拒绝，因此这条路径也覆盖了 `Alarms` 的删除消息）。
- 再次断开：同一 id（id 只由 `(code, 主体集合)` 决定）重新出现，`since` 严格更晚。

### `IT-ALARM-005`：无接地

- 夹具 `grounding_fixture` 新增度量 `metric.fixture.grounding_count`（`MetricSource::ObjectCount { role: Element, filter: tag grounding }`，display = false，加入 `system_metrics`），并加一条 `System` 规则 code 22（警告级）：计数 `== 0` 时告警。
- 用例在 `preset.example` 上：
  - 预置自带一个接地网 → 无 22 号告警；
  - 删除接地网 → 出现一条 `System` 主体的警告，`params = [0.0]`（规则参数就是计数）；
  - 再跑 5 tick：`doc_state` 仍是 `Running`、`sim_time` 继续前进（无接地不阻止运行）；
  - 用同一个占地与单线图位置放回接地网 → 告警消失（规则只看对象计数）。
- 断言按 code 22 过滤：`System` 主体上还有频率规则，且示例世界在失去接地网后频率会漂出 50.2 Hz，不能断言「System 上没有任何告警」。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：**454 passed、0 failed、17 ignored**（新增 3 条）。
- `cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过；`cargo build -p ccineud-main --target wasm32-unknown-unknown` 通过。

### 本轮补出的语义（与文档的差异）

1. **显示级别新增一个访问器**：文档只写「0 无 / 1 信息 / 2 警告 / 3 错误」，没有规定内部编号；实现里线格式仍是 0/1/2，显示侧用 `display_level_of` 编号，避免信息级被当成「无」。这也修掉了第 27 轮记录的第 1 条差异中「两套编号」留下的空洞。
2. **不能用「只有母线 + 负荷」的空世界做引脚用例**：没有接地网或长线路提供参考点时，core 的 `finish_edits` 以 `PotentialNotConnected` 拒绝整批，文档进入 `CoreInvalid` 且 `edits_pending` 卡住（快照返回 `None`）。用例因此建立在 `preset.example` 上，用其未接线的负荷回线端口，并新增母线抽头作为另一端。
3. **抽头引脚也参与 `PinConnected` 规则**：规则主体是 `Pin`，编译时遍历 `element.ports.chain(element.taps)`，所以新建的抽头在接线前会先报一次信息级告警。文档的「未接线端子」包含抽头，这一行为符合主体定义。
4. **无接地是纯计数规则**：`ObjectCount` 只看对象数与标签，所以不与任何网络相连的接地网元件也会清除告警；这与文档「判定全网接地网元件数为 0」一致，不额外检查它是否真的接到地接端口。
5. **`IT-ALARM-009` 的求解失败告警仍走诊断合成路径**：本轮没有改动；`it_ops_018_019` 已覆盖求解失败/恢复。

### 下一步（建议顺序）

1. **`IT-ALARM-010`**：`finish_edits` 结构失败诊断（`Diag` 结构错误、`Ack` 同码、主体高亮、`CoreInvalid`）；`PotentialNotConnected` 的引脚/元件主体映射需要核对。
2. **`IT-ALARM-018` 与 `IT-ALARM-013` 的「未取电户数」**：两者都需要「负荷实际功率/取电比例」度量（现有 `metric.element.load` 读的是 `param.p_kw`，不是实际取电），需要先补 `MetricSource` 或派生度量。
3. **`IT-PERF-012`**：1 h 长跑的有界性与确定性漂移（历史/告警/日志/统计）。
4. **`IT-ALARM-003`**：仍缺线路载流量度量来源，见第 28 轮记录。
5. **既有待办**：存档补强、维度驱动计划展开、地图/场景编辑器。

## 本轮完成（第 28 轮）：`IT-ALARM-001/002/016` 阈值表驱动的电压与频率告警

### 频率规则改读阈值表（内容）

- 首版内容的频率规则以前把 `49.8` 写死在程序里（`Instr::Push(49.8)`），与 main 文档「阈值只经 `Limit(kind)` 读取」冲突。现在两条频率规则都是 `Arg(0) + Limit(FrequencyLow/High) + Cmp`：
  - 低频（code 1，警告级，`alarm.frequency_low`）保持原有行为：`< 49.8`；
  - 新增高频（code 2，警告级，`alarm.frequency_high`）：`> 50.2`。
- 50 Hz 的世界在默认表下不产生任何频率告警，既有用例不受影响；`alternate_thresholds` 改表后告警结果随之变化（`IT-ALARM-016`）。

### `IT-ALARM-001`：按额定电压查表与边界

- 新增夹具 `voltage_alarm_fixture`：给每个 bus 定义加三个规则用的度量——`metric.fixture.rated_kv`（bus 的 `param.nominal_kv`）、`metric.fixture.reading`（bus 的 `param.ampacity`，当作「偏差百分数」）与 `metric.fixture.rated_v`（派生度量：kV × 1000，即 `Thresholds.voltage` 的单位伏特）；两条 Element 规则作用在 tag `bus` 上：
  - code 10：`reading/100 > Limit(VoltagePlus)`，警告级；
  - code 11：`-(reading/100) < -Limit(VoltageMinus)`，错误级。
- 用例逐个断言（0.4 kV / 10 kV / 35 kV 三档，共 10 个边界点）：
  - 0.4 kV 档 `+7%/−10%`：7.0 → 无告警；7.0001 → 只告警 10；10.0 → 只告警 10（−10% 恰好等于下界，严格 `<` 不触发）；10.0001 → 10 与 11；
  - 10 kV 档 `±7%`：7.0 → 无；7.0001 → 10 与 11；
  - 35 kV 档 `±10%`：8.0 / 10.0 → 无（同样 8% 在 10 kV 档就会告警，证明按额定电压查表；10.0 恰等于上界仍不告警）；10.0001 → 10 与 11；
  - 每条告警的级别与主体核对到规则本身。
- 完整表的档位在 main 侧单元测试里另外钉住：`limit_value` 在 400 V → (0.07, 0.10)、10 000 V → (0.07, 0.07)（区间端点归中间档）、35/110/220/500 kV → (0.10, 0.10)，越界额定电压读 0；`compare` 在相等时 `Gt`/`Lt` 均为 false。

### `IT-ALARM-002`：频率 49.8/50.2 边界

- 夹具 `frequency_harness(band)` 用默认内容但替换 `thresholds.frequency`，并通过 `SolverConfigPatch.omega_update_interval = 3600` 让 `state.omega` 保持构造值：系统频率恰好是 50.0 Hz（`(TAU*50)/TAU` 逐位等于 50.0）。
- 用例：
  - `(50.0, 50.0)`：等于边界，两侧都不告警（严格比较）；
  - `(49.9, 50.1)`：带内不告警；
  - `(49.9, 49.999)`：高于上界 → 只出现 code 2（警告级、主体 `System`、`params = [50.0]`）；
  - 持续 5 tick：id 与 `since` 不变；
  - `(50.001, 51.0)`：低于下界 → 只出现 code 1。
- 频率告警读的是真实的 `metric.system.frequency`（`StateInfo.omega`），只是把参考频率钉住以获得可断言的绝对值。

### `IT-ALARM-016`：同一世界随表变化

- 同一夹具、同一参数（10 kV 额定、5% 偏差）：`baseline`（±7%）无告警，`alternate_thresholds`（±2%）产生 10 与 11。两条规则的指令里都含 `Limit`，且不含 49.8/50.2 这类硬编码常量（内容数据测试）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：**451 passed、0 failed、17 ignored**（新增 6 条：`it_alarm_001`、`it_alarm_002`、`it_alarm_016`、内容阈值数据用例、两条 `program.rs` 单元测试）。
- `cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过；`cargo build -p ccineud-main --target wasm32-unknown-unknown` 通过。

### 本轮补出的语义（与文档的差异）

1. **内容新增高频告警**：文档写了「频率 49.8–50.2」，首版内容只有低频规则；本轮补 code 2，级别取警告（与低频一致）。频率规则改成读表后，默认表下行为不变。
2. **`IT-ALARM-001` 的夹具用参数驱动规则，而不是实时电压**：示例电网没有稳定的工作点落在档位边界上（0.1 s 步长下发电机摇摆方程会发散，实测 40 kW 负荷时频率冲到 1 266 Hz），无法对「等于边界」做逐位断言。用例因此把 bus 的额定电压与「偏差百分数」都通过参数喂给规则：`Limit` 的查表、严格比较、级别与主体仍走完整的告警管线，值是精确可控的。`metric.pin.deviation` 仍是内容里电压规则的天然入参，其计算路径由 `it_scene` 的显示表用例覆盖。
3. **`alternate_thresholds` 增加了档位**：原来只有 `(100, 300)` 一档，baseline 内容里任何合法额定电压都会落在表外（`band()` 返回 `None`、限值为 0）。为了让「同一世界换表」的用例有可比的档位，新增 `(1 000, 10 000)` 与 `(10 000, 1e9)` 两档，限值都取 ±2%；频率 `(49.0, 51.0)` 与负载率数值不变，`it_reg_024` 的断言不受影响。
4. **边界相等用 `reading / 100` 对上表里的分数**：`7.0/100` 与字面量 `0.07` 是同一个 f64，`0.10` 同理，所以「偏差恰好 7%/10%」是真正的相等比较，`>`/`<` 都不触发。若规则改写成「百分数与 `plus*100` 比较」，`0.07*100 = 7.000000000000001` 就不再是等值，边界语义会变。
5. **频率用例钉住参考频率**：`omega_update_interval = 3600 s` 使 `state.omega` 在用例期间保持 `TAU*50`；这是运行期可调字段，不是伪造 core 状态。真实频率的闭环（负荷突变引起频率漂移）在示例内容里不可断言，暂不做。
6. **`IT-ALARM-003` 仍未实现**：负载率需要「线路电流 / 型号载流量」这类度量，而现有 `MetricSource` 没有读取「线路的导体表行」的来源（线路没有参数，载流量在 `conductor_table` 的 `conductor` 行里）。要么给内容补一种表行度量来源，要么给线路加载流量参数；这属于新的内容设施，不在本轮改动。

### 下一步（建议顺序）

1. **`IT-ALARM-004/005`**：`PinConnected`（未接线端子）与 `ObjectCount`（无接地，`grounding` 标签计数为 0）的夹具与用例；两者都已有度量来源，只缺规则夹具。
2. **`IT-ALARM-003` 的内容设施**：为线路/变压器提供「额定载流量」度量来源（例如 `MetricSource::TableRow` 或线路参数），再补 80%/100% 的边界用例。
3. **`IT-ALARM-010/018` 与 `IT-PERF-012`**：`finish_edits` 失败诊断、1000 负荷同时失电的告警风暴有界性、1 h 长跑的资源有界与确定性。
4. **既有待办**：存档补强、维度驱动计划展开、地图/场景编辑器。

## 本轮完成（第 27 轮）：`IT-ALARM-008/017` 告警主体/参数与级别聚合

### `IT-ALARM-008`：主体、参数与文本键

- 新增 `severity_alarm_fixture`（`tests/it_alarm.rs`）：在首版内容上叠三条居民负荷功率规则（`44` 警告 > 5 kW、`42` 警告 > 10 kW、`43` 错误 > 20 kW），阈值刻意分层以便同一对象上同时出现多条不同级别的告警。
- 用例在 `preset.example`（单台 30 kW 居民负荷）上等三条规定全部触发，逐条断言：
  - `subjects` 是真实 `ObjId`（`Subject::Element(load)`），能在模型里解析，不是表下标；
  - `params` 是有限的数字（该规则读 `p_kw`，值为 30.0）；
  - `code` 能查回注册表里的 `AlarmRule`，其 `text_key` 非空且以 `alarm.` 开头，并逐码核对到具体键名（`alarm.load_base/load_warn/load_error`）；
  - 消息经协议解码后检查（`harness.alarms` 读的是对端镜像），因此同时覆盖 `Subject`/`Alarm` 的线格式。
- 说明：`Alarm` 线格式只带 `code` 与数字参数，不带文本；文本键的解析路径是「`code` → 规则 → `text_key`」，用例按这条路径断言。

### `IT-ALARM-017`：级别聚合与列表顺序

- 新增 `AlarmTable::ordered()`（`ccineud-main/src/sim/alarm.rs`）：完整列表按「级别降序 → `since` 升序 → id 升序」返回。线格式的增量顺序不变（`take_delta` 仍按 id 遍历），渲染侧按自己的文档对镜像排序；该访问器给 main 侧调试面板/工具与用例一个确定的规范顺序。
- 用例按时间推进制造「同级别、不同起始时刻」的告警：
  - p = 6 kW → 只有 `44`，对象级别为 1（警告）、列表 `[44]`；
  - 推进 12 tick 后 p = 15 kW → `44`、`42` 同级别，列表 `[44, 42]`（旧的在前），且 `44` 的 `since` 保持不变、`42` 的 `since` 严格更晚；
  - p = 30 kW → `43`（错误）加入，对象级别升为 2，列表 `[43, 44, 42]`（级别优先，同级按时间）；
  - p = 5 kW → 三行全部删除，`level_of == 0`、`ordered()` 为空，对端镜像也清空（删除未知 id 会被对端检查报错，因此这条断言覆盖「徽标清除」的消息路径）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：**445 passed、0 failed、17 ignored**（新增 2 条）。
- `cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过。
- 产品代码只新增 `AlarmTable::ordered()`（约 15 行，无既有调用点改动）；其余为测试夹具与用例。

### 本轮补出的语义（与文档的差异）

1. **级别有两套编号**：`Alarm.level`（线格式与 `AlarmTable::level_of`）是 `AlarmLevel::index()`（信息 0 / 警告 1 / 错误 2），而显示表里的 `metric.alarm.level` 会 `+1`（0 无 / 1 信息 / 2 警告 / 3 错误，见 `it_scene_009`）。用例分别按两套语义断言，避免把「对象徽标级别」与「显示行级别」混用。
2. **列表顺序放在 main 的 `AlarmTable::ordered()`**：文档要求「完整列表按级别与时间排序」，但 `Alarms` 是增量消息，渲染侧本来就要按级别排序自己的镜像（`ccineud-render.md` 的告警列表一节）。因此实现保留线上增量顺序，另给 main 侧一个规范顺序，不改变协议行为。
3. **「每个对象最多一条最高级别告警行」用 `level_of` 表达**：完整表仍保留每个对象的多条告警行（不同 code/主体组合），对象上显示的行由单一 `level_of` 值（及显示表的单行）决定。用例同时检查多行共存与单一最高级别。
4. **`text_key` 的解析是间接的**：`Alarm` 不携带文本键；用例通过 `code` 反查规则。若将来同一 `code` 允许出现在多条规则里，这条解析路径需要按「规则 id」而不是 `code` 落定。
5. **新夹具与 `load_alarm_fixture` 分开**：原用例断言「只有一个聚合告警」，本轮三条规则会改变该断言，因此另建夹具而不改旧用例。
6. **`ordered()` 的排序键是 `(level desc, since asc, id asc)`**：文档只写「按级别与时间」，同级同时刻的次序由 id 决定（稳定且确定）。

### 下一步（建议顺序）

1. **`IT-ALARM-001/002/003`**：电压上下限按额定电压查表、频率 49.8/50.2、负载率 80%/100% 的边界（首版内容只带频率规则，其余需要在夹具里补规则）。
2. **`IT-ALARM-004/005/016`**：未接线端子/无接地（`PinConnected`、`ObjectCount`）与 `alternate_thresholds` 的数据驱动。
3. **`IT-ALARM-010/018` 与 `IT-PERF-012`**：`finish_edits` 失败诊断、1000 负荷同时失电的告警风暴有界性、1 h 长跑的资源有界与确定性。
4. **既有待办**：存档补强、维度驱动计划展开、地图/场景编辑器。

## 本轮完成（第 26 轮）：`IT-REG-016/020/022` 与内容刷新的缓存生命周期

### `IT-REG-016`：线路几何黄金值

- 用 `Fixture::minimal` 的 `element.minimal`（地图锚点 `±2 m`、高 3 m）、`element.tower.minimal`（两挂点 ±5 m、高 30 m）与 `element.grounding.minimal`（带可接线的抽头网络）构造手算世界。
- 断言端点取自两端 `Pin.map`：四个元件分别旋转 0/1/2/3，锚点随占地中心与四分之一圈旋转解析（例：`rect(20,0,2,1)`、180° 的端口 0 在 `(338, 8, 3)`）。
- `Waypoint`/`Tower` 混排：`(18,8) → (80,0) → 塔挂点 (168,3) → (280,40) → (338,8)`，与手算折线长比较（容差 1e-9）。塔的挂点按文档存**未旋转**局部偏移，旋转在解析路由时应用。
- 抽头端退化到元件占地中心（高度 0）：`tap (8,72) → 端口 (14,8)` 的长度等于两点平面距离。
- 拒绝路径：`route_port` 越界 → `BadRoutePort`；同一条线重复引用同一座塔 → `DuplicateTower`；把电气元件当塔 → `RoleMismatch`；被拒的批不留下线路。
- `Scenario` 新增 `element_rotated`/`structure_rotated`/`place_rotated`，并把 `pins` 公开，供需要地图旋转与原始命令的用例复用。

### `IT-REG-020`：表达式、程序与 AST 参考求值

- 1000 个随机表达式（深度 1–4，目标类型 Real/Int/Bool 轮换），覆盖 `Lit/Int/Bool/Param/State/Dim/Global/Table`、四则、`Min/Max/Neg`、`Cmp/And/Or/Not/Select`；每个表达式先用 `compile_expr` 编译并断言**计划程序不含** `Arg/Stat/Limit`，再用 `eval` 与测试内的迭代式 AST 参考求值比较（相对容差 1e-12）。
- 参考求值独立实现文档的类型提升规则（目标类型向下传递、`i32` 在需要 `f64` 时提升、整数除法向零截断、除零为 0、表行取整数并钳到 0），与栈程序的运算顺序一致。
- 启动校验负例（规则 4）：越界 `Arg`/`Stat`、栈下溢、末尾多于一个值、规则返回非 bool、规则程序含计划指令、派生度量读 `Stat`/`Limit`/计划指令、派生度量参数下标越界、派生度量返回非 real、`Metric` 引用成环；计划表达式缺引用（`Param(99)`）与类型错（`Bool` 当实数）报规则 2。

### `IT-REG-022`：内容刷新与计划缓存

- 测试侧新增 `AlternatingContent`（按加载次序发出不同注册表，用 `AtomicUsize` 计数，不用 `Cell`/`RefCell`）与 `Harness::with_content_source`（只替换内容源，协议路径不变）。
- 注册表 B 把 `element.grounding` 的接地电阻表达式从 `Param(0)` 改为 `Lit(7.5)` 并重算内容哈希。打开文档、放置接地网后，会话缓存里的计划是 `[Param(0)]`；关闭文档（工作区为空）后 `ReloadContent` 换成注册表 B；新会话的计划缓存从空开始，同一 `(ElementDefId, dims)` 重新编译为 `[Push(7.5)]`，长度 1。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：**443 passed、0 failed、17 ignored**（新增 4 条：`it_reg_016`、`it_reg_020` 两条、`it_reg_022`）。
- `cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过。
- 改动只在 `ccineud-testkit`（`scenario.rs`、`harness.rs`、新增 `content.rs`、`tests/it_registry.rs`），产品 crate 未改。

### 本轮补出的语义（与文档的差异）

1. **计划缓存仍只按 `(ElementDefId, Dims)` 键控**：文档要求「内容哈希变化后旧缓存作废、不跨注册表复用」，实现靠生命周期保证——`ReloadContent` 只允许空工作区，旧 `GameSession`（连同 `Assembly.plans`）先被销毁，新会话新建缓存。缓存键因此不需要内容哈希，也不会出现同一缓存跨注册表命中的路径。
2. **IT-REG-022 用测试专用的交替内容源**：`ContentSource::load` 是 `&self`，交替源用 `AtomicUsize` 记录加载次数；这是测试设施，不是产品行为。`Harness::with_content_source` 的 `FixtureView` 仍只用于调试输出。
3. **旋转元件的占地必须同时交换宽高**：`rect` 的宽高要与定义占地旋转后一致，90°/270° 用 `(1,2)` 而不是 `(2,1)`，否则按既有规则报 `FootprintInvalid`；这是模型校验的现有语义，本轮用例按此构造。
4. **塔挂点存未旋转偏移**：模型里的 `Element.route_ports` 是局部位移，`line_length`/渲染解析时再叠加塔的旋转。用例断言的是模型值，折线用旋转后的位置。
5. **抽头线用「占地中心高度 0」**：`Pin.map = None` 的引脚按文档退化到元件占地中心、高度 0；用例用长度断言验证该退化，而不是直接读折线。
6. **随机表达式比较的是编译后程序与独立 AST 求值**：参考求值不经过 `Instr`，但遵循同一套文档化提升规则；两者运算顺序一致，实测逐位相同，仍按相对 1e-12 断言以防实现顺序未来变化。
7. **派生度量「只经 `Arg`」的负例用 `Stat`/`Limit`/计划指令**：文档的「派生度量只经 `Arg`」在实现里由 `program_types_ok` 按 `ProgramKind` 检查；用例把三类越权指令各造一例，确认规则 4 报出。
8. **`IT-REG-020` 的 `Stat` 越界负例把 `Stat` 放在首条指令**：`program_types_ok` 遇到第一条错误就返回，若前面有越界 `Arg` 会掩盖 `Stat` 的错误；用例按「先测哪一项」构造，断言各自的诊断。

### 下一步（建议顺序）

1. **`IT-ALARM-008/017`**：主体参数与排序断言、`Diag.params` 的细化（`IT-ALARM` 剩余项）。
2. **完整 tick 的开销拆分（第 25 轮的后续）**：p50 的 3.4 倍主要来自 10 Hz 快照/告警在全模型上的线性求值。文档明确要求「一 tick 内按显示表与规则表线性扫描」，因此不做跨 tick 分摊；若要优化，先按阶段计时（快照抽取、规则求值、消息编码）给出数据，再决定是否改文档语义。
3. **`IT-PERF-012`**：1 h 长跑的有界性与确定性漂移（历史/告警/日志/统计）。
4. **既有待办**：存档补强、维度驱动计划展开、地图/场景编辑器、`IT-REG-014` 的独立用例（014 已由 `it_save` 覆盖）。

## 本轮完成（第 25 轮）：完整 tick 计时（`IT-PERF-001` 的第二个观测项）

### 测量

- `Harness::tick_dt_cost(dt)`：只计时 `headless.tick(&mut game)` 这一段（入站帧解码 + `MainHandler::step` + 出站帧编码），不含检查用 `Peer` 的镜像更新与 `Trace` 记录，因此是文档「单 tick ≤ 8 ms」所指的主侧成本。
- `IT-PERF-001` 在直连 600 步之后加第二阶段：`resync` 重建对端镜像，再以 **speed 1 + `dt = 0.1`** 跑 `tick_steps` 个完整 tick（release 600、debug 60），记录 p50/p99 并写入基线（`tick_steps`、`tick_p50_ms`、`tick_p99_ms`）。
- release 实测（本机）：直连步 p50 19.0 ms、p99 80.4 ms；**完整 tick p50 65–68 ms、p99 89–95 ms**。完整 tick 比单步多出的部分主要来自每 tick 的告警/目标刷新（当前世界 3002 个元件、6000 个注入源）与 10 Hz 的快照/表消息；`Table` 只在版本变化时发送，`Snapshot` 每 10 tick 一次。
- 基线重录：`tests/perf/it_perf_001_release.txt` 增加 3 个字段。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿（439 passed、0 failed、17 ignored）。
- `sh scripts/ci.sh test-release`：12 条探针全部通过（release，63.5 s，`IT-PERF-001` 因多测 600 个 tick 而变长）。
- clippy `-D warnings` 通过。

### 本轮补出的语义（与文档的差异）

1. **完整 tick 只计时主侧**：检查用 Peer 的解码与 Trace 记录不计入；真实渲染端的成本与 Peer 同量级，需要时另行测量。
2. **`dt = 0.1` + speed 1 = 每 tick 恰好一个仿真步**：这样 tick 耗时与直连步的 `advance(0.1)` 可直接对照；高流速下每 tick 会跑多步，不在本观测项里。
3. **`IT-PERF-001` 现在有两个观测项**（直连步、完整 tick），都只打印差值、不失败；文档把单 tick 目标定为观测项，因此 65 ms 的数字只作为基线记录。
4. **完整 tick 的耗时远高于单步**：单步只含核心求解与注入刷新，完整 tick 还含告警/目标规则在全模型上的求值与消息编码；这是目前规模世界的主要开销来源，后续优化应从这里入手（例如按 tick 分摊告警刷新）。
5. **debug 下的 tick 阶段只跑 60 个 tick**：与直连阶段相同，避免 debug 探针时间翻倍。

### 下一步（建议顺序）

1. **告警/目标刷新的分摊**：完整 tick 的 p50 是单步的 3.4 倍，主要花在全模型规则求值；可把 10 Hz 的全量刷新改为按 tick 轮转（类似注入刷新的预算/窗口）。
2. **`IT-REG-016/020/022`**：几何与表达式的参考实现、跨注册表的计划缓存刷新入口。
3. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器。

## 本轮完成（第 24 轮）：规模夹具的低功率负荷

### 夹具

- `scale_world` 的居民楼参数不再用内容预设（30 kW / 6 kvar / 12 户），而是覆盖为 `SCALE_LOAD_KW = 0.5` kW、`SCALE_LOAD_KVAR = 0.1` kvar、1 户：元素与线路数量不变（3000 元件、11 002 条线），但 2000 户从 60 MW 降到 1 MW，1000 母线径向链不再电压崩溃。
- 拓扑保持第 23 轮之前的单行排布：线路短（192 m/条），构建快。

### 测量（release）

- `IT-PERF-001`：p50 **50.4 → 17.6 ms**（−65%）、p99 110 → 73–89 ms、总耗时 29 → 19.5 s；600 步全部成功。低功率夹具下，轮转刷新按各自电压更新电流不再引起额外的 Newton 迭代，p50 回到第 19 轮之前的量级（18.6 ms）。
- `scripts/ci.sh test-release` 全部 12 条通过（release，22.7 s）：`IT-PERF-004` 1 369 828 B 存档往返字节相同、`IT-PERF-007` 8 个 256 窗口覆盖 2001 个源、`IT-PERF-003` 55 232 行显示表。
- 基线重录：`tests/perf/it_perf_001_release.txt`（p50 17.6 ms、p99 89.3 ms、total 19.7 s）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿（439 passed、0 failed、17 ignored）。
- `sh scripts/ci.sh test-release` 通过；`IT-OPS-016`（100 栋楼）不受低功率影响。

### 本轮补出的语义（与文档的差异）

1. **规模夹具的负荷功率低于内容预设**：`scale_world` 是测试夹具，不是内容；文档只规定「3000 元件、2000 负荷」，没有规定单户功率。夹具现在用 0.5 kW 让 1000 母线链上的电压正常。
2. **`IT-PERF-001` 回到轮转之前的量级**：印证第 21 轮的判断——p50 50 ms 来自电压崩溃下的注入更新；低功率夹具比改拓扑省事，也不牺牲轮转。
3. **`IT-PERF-004` 仍保存未推进的世界**：推进后 core 会重新分解，`core_state` 字节不同（第 8 轮的限制），用例保持原样。
4. **`IT-PERF-007` 不受影响**：单母线世界本来就没有电压崩溃。
5. **基线数字随夹具改变**：旧基线的 p50 50.4 ms 记录的是崩溃工况，本轮已重录；diff 时以新文件为准。

### 下一步（建议顺序）

1. **`IT-PERF-001` 的完整 tick 计时**：在协议路径上计时包含编解码与消息处理的单 tick 耗时，作为第二个观测项与基线。
2. **`IT-REG-016/020/022`**：几何与表达式的参考实现、跨注册表的计划缓存刷新入口（014 已由 `it_save` 覆盖）。
3. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器。

## 第 23 轮（进行中）：规模夹具拓扑尝试与结论

本轮试图把 `scale_world` 的 1000 母线径向链换成带分支的馈线（10 叉树），以消除电压崩溃、改善 `IT-PERF-001` 的收敛耗时。**实验失败，代码已回退**，结论如下。

### 尝试与测量

- 10 叉树（`parent(i) = (i-1)/10`，母线按 40 列网格排布，负荷移到母线网格下方）：debug 下 `scale(1200, 800)` 的构建耗时 **31.7 s**。分段计时显示：母线放置 0.74 s、负荷放置 3.8 s、线路列表 0.04 s，但 `DrawLine` 的**第二个批次（最后 306 条线）单独就要 27 s**（第一个 4096 条批次仅 0.13 s）。
- 星形（所有母线直接接根节点）：同样的第二批爆炸（>60 s 未完成），说明与树的形状无关。
- 把负荷放回母线那一带（`y = 40`）：因为新的多行母线网格与负荷占地重叠，放置被拒（`ErrorCode(4161)`），整批失败。
- 对照：旧径向链把母线全部排在**一行**（`x = index*12`），每条线固定 192 m；`scale(3000, 2000)` 在 debug 下约 35 s 可建完。也就是说，**构建耗时对「单条线的长度」极其敏感**，而新的排布让大量线路变成数公里长。

### 结论与后续选项

1. **长线路的提交代价是真正的坑**：同一批 `DrawLine` 在模型规模相近时，线越长越慢（疑似增量装配/线路组识别按长度分级后变贵）；拓扑改造前应先 profile `sim.apply` 的单条 `DrawLine` 成本。
2. **「缩短单条线」与「降低链深」在 16 m 地块网格上互相冲突**：1000 个母线要排得紧凑就只能重叠占地，而放置谓词不允许重叠。
3. 更省事的替代方案（下一轮候选）：保留单行径向链的排布，只把规模夹具的**单户负荷功率**调小（例如每户 1 kW），让 20 MW 的链变成 2 MW，电压不再崩溃；这属于夹具数据，不改拓扑，也不影响 `IT-PERF-007` 的注入刷新语义。
4. 另一个候选：在长线路布局上先给 `DrawLine` 的增量路径做基准，确认瓶颈后再决定是否值得改造拓扑。

本轮没有改动代码，只记录实验与结论。

## 本轮完成（第 22 轮）：启动校验收尾与 clippy 门禁

### 第 6 条（符号与地图模型）

- `validate_visuals` 取代原来的 `validate_symbols`：每个定义的 `visuals.symbol` 必须在表内且 `symbol.owner == def.key`；每个符号的 `owner` 必须是定义且不重复；`Role::Prop` 必须带 `Visuals.map`。
- 图元结构：`Polyline` ≥ 2 点、`Polygon` ≥ 3 点、`Circle`/`Arc` 半径 > 0、`Rect` 宽高 > 0 且圆角 ≥ 0、线宽与虚线长度 ≥ 0，全部坐标/变换/角度有限；`Group` 递归检查。
- 颜色与状态引用：`Paint::Hatch` 必须在 `registry.hatches` 内；`Paint::ByState(slot)` 必须指向 owner 的状态槽；`VariantCond::State` 的槽存在且值类型与 `StateType` 匹配。
- 地图模型：轮廓 ≥ 3 点且有限、高度有限且 ≥ 0、wall/roof 颜色合法；`MapPrim::Extrude` ≥ 3 点；`Cylinder`/`Cone` 半径 > 0、高度 ≥ 0；`Billboard` 的符号在表内、尺寸有限且 > 0。

### 第 8 条（脚手架与场景预设）

- `validate_fixture`：局部 id 唯一；`Place` 的定义存在且角色为 `Element`/`Prop`、`preset` 在界内、`dims` 条数与每项、`params`/`states` 条数匹配 schema、电气元件必须有 `diagram`、无电气侧不得有 `diagram`。
- `Connect`：两端引用**前面已出现**的局部对象、端口下标在界内；线路角色；导体型号在数据表行内；高级 `params` 条数匹配 schema；路径上的 `Waypoint` 有限、`Tower` 引用的局部对象存在且是结构元件、`route_port` 在塔型范围内、同一条线不重复引用同一塔。
- `SceneRule`：新增 `spacing == 0 && density > 0` 的拒绝、`diagram.columns > 0` 与「无电气侧却给 grid」的检查；`startup.region` 宽高必须非负。

### 非有限字面量

- `expr_is_finite` 递归检查 `Expr::Lit`，用于构建参数/行为表达式（第 2 条）、地图锚点（第 5 条）、挂点锚点（第 9 条）。
- 程序指令 `Instr::Push(NaN/Inf)` 在规则与派生度量程序里报第 4 条。

### clippy 与门禁

- `cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过；`scripts/ci.sh check` 改为拒绝警告。
- 清理方式：机械项用 `clippy --fix`（16 个文件，含 `clipboard.rs` 的冗余拷贝、`store.rs`、`inject.rs`）；测试里的 `drop(scenario)`/`drop(sim)` 只是借用终止符，直接删除（NLL 已足够）；`Expr` 的 `add/sub/mul/div/neg` 是表达式构造器，加 `#[allow(clippy::should_implement_trait)]`；场景/告警/目标的嵌套映射加模块级 `#[allow(clippy::type_complexity)]`；`draw_line` 的 8 个参数加 `#[allow(clippy::too_many_arguments)]`；其余全部手写修正（`needless_range_loop`、`collapsible_match`、`from_ref`、`let_and_return`、`neg_cmp_op_on_partial_ord`、`unusual_byte_groupings`、`div_ceil`、`question_mark` 等）。
- `it_bind` 的正定性判定从 `!(sum > 1e-18)` 改为 `!sum.is_finite() || sum <= 1e-18`：现在同时拒绝 `+inf` 的对角元（旧写法会让它通过）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless`：439 passed、0 failed、17 ignored（新增 3 个用例）。
- `sh scripts/ci.sh check` 通过（全 workspace 构建 + clippy `-D warnings` + wasm 构建）。
- 新增用例：`it_reg_009_symbol_shapes_paints_and_variants_are_checked`、`it_reg_009_fixture_locals_are_resolved_in_order`、`it_reg_025_non_finite_literals_are_rejected`。

### 本轮补出的语义（与文档的差异）

1. **符号端口数不与 `Visuals.ports` 强校验**：文档没有要求两者等长，画法由 render 解释；本轮只查图元结构。
2. **多边形不检查闭合**：`Polygon` 只查 ≥ 3 点与有限性；渲染按闭合路径处理，内容不必重复首点。
3. **`Role::Prop` 的「有地图外观」同时被第 5 条与第 6 条覆盖**（`validate_placement` 的通用「缺地图模型」与第 6 条新增的 Prop 检查）；`invalid(5)` 夹具仍然只违反一条，`IT-REG-002` 不受影响。
4. **地图锚点的有限性只查字面量**：锚点表达式可以读参数，参数值在预设里；静态只能拒绝非有限字面量，运行期仍由参数校验兜底。
5. **`SceneRule.spacing == 0` 只在 `density > 0` 时拒绝**：density 为 0 的规则不会放置任何实例。
6. **`Connect` 的端点只看「前面出现过的局部对象」**；把线路接到后出现的对象会报第 8 条。
7. **`#[allow]` 只用于结构性 lint**（复杂类型、表达式构造器、参数过多），其余警告全部实际改写。
8. **`it_bind` 的正定性判定收紧**：拒绝 `+inf` 属于测试代码的语义变化，不影响产品。

### 下一步（建议顺序）

1. **规模夹具拓扑**（第 21 轮结论）：1000 母线径向链会电压崩溃，换带分支的馈线可把 `IT-PERF-001` 的 p50 从 50 ms 拉回正常量级，同时让探针数值更接近真实配电网。
2. **`IT-PERF-001` 的完整 tick 计时**：在协议路径上计时包含编解码与消息处理的单 tick 耗时，作为第二个观测项与基线。
3. **`IT-REG-014/016/020/022`**：014 的保存头分层校验已由 `it_save` 覆盖；016/020 需要几何与表达式的参考实现；022 需要跨注册表的计划缓存刷新入口。
4. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器。

## 本轮完成（第 21 轮）：规模基线与门禁、刷新窗口化

### 基线文件（`ccineud-testkit/src/perf.rs`）

- `Baseline`：命名测量值；`to_text` 写成 `# IT-PERF baseline, profile <p>` + 每行 `key value`，`parse` 忽略注释与坏行；`set` 对重复键取最后一个值。
- `baseline_path(name)` → `ccineud-testkit/tests/perf/<name>_<profile>.txt`：debug 与 release 分开记录，debug 跑不会拿 release 的数字比较。
- `save`/`load`/`report`/`update_requested`：`UPDATE_GOLDEN=1` 时写文件（与 golden 同一套显式更新约定）；`report` 打印每个键的 `基线 -> 当前 (+x%)`，超过 `warn_ratio`（1.5×）只多打一行 WARN，**从不失败**；缺基线时打印 「none for profile …」。
- `IT-PERF-001` 记录 `build_s`/`elements`/`loads`/`lines`/`steps`/`step_p50_ms`/`step_p99_ms`/`total_s`，基线文件 `tests/perf/it_perf_001_release.txt`（本机 release：build 3.08 s、600 步、p50 50.4 ms、p99 110.1 ms、total 29.1 s）。
- `scripts/ci.sh`：`test-release` 增加说明「基线差值只作参考」；新增 `perf-baseline` 阶段（`UPDATE_GOLDEN=1` release 重录 001 并提示 review 后再提交）。

### 刷新扫描窗口化（补第 19 轮）

- 第 19 轮的轮转每步从窗口起点一直扫到预算用完，在 6000 个源的规模世界里大部分步会把整表扫一遍（O(源数)）。现在每步只访问**一个预算宽的窗口**：`window = min(REFRESH_BUDGET, 源数)`，起点仍是 `offset = 步数 × 256 mod 源数`，每步成本 O(预算)。
- `scanned_all` 的含义随之变为「窗口覆盖了整张表」（只有源数 ≤ 预算时成立）；受迫趟按 `ceil(源数 / REFRESH_BUDGET)` 步计。
- 冷启动第一个窗口只访问前 256 个源（全部因零电压冻结），所以 `IT-OPS-016`/`IT-PERF-007` 的首窗断言从「全部冻结」改为「窗口内 256 个冻结、无写入」。

### 公平性的性能代价（本轮重要发现）

- release 下 `IT-PERF-001` 的 p50 从轮转之前的 **18.6 ms 升到 50.4 ms**（p99 110 ms，与之前 137 ms 同量级）。逐段计时表明刷新本身只占约 5 ms（建表 4.3 ms、快照 0.3 ms、扫描+回写 0.2 ms），其余都在 core 的 Newton 步：轮转让 1000 母线径向链尾部的负荷按各自（已跌落的）电压刷新电流，注入更真实也更陡，迭代次数上升。
- 把 `offset` 临时固定为 0 复测可回到 16.3 ms，证明是轮转（更新集合的分布）带来的收敛代价，不是扫描或分配开销；窗口化本身只贡献约 8 ms（58.6 → 50.4 ms）。
- 结论：这是「无饥饿刷新」与「规模夹具收敛」之间的取舍。文档把单 tick 定为观测项；基线记录的是公平实现（当前实现）的数字，后续回归以它为准。若将来要压规模夹具耗时，方向是换更合理的规模拓扑或降低潮流发散，而不是放弃轮转。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：436 passed、0 failed、17 ignored（新增 3 个 `perf` 单元测试）。
- `UPDATE_GOLDEN=1 cargo test --release -p ccineud-testkit --test it_perf -- --ignored it_perf_001` 重录基线；再跑一次同命令可看到 8 个键的差值（p50 +0.1%、p99 +6.0%）。
- 改动文件无新增 clippy 警告。

### 本轮补出的语义（与文档的差异）

1. **基线按构建 profile 分文件**：文档只要求「记录 p50/p99 并与基线比较」；debug 的 60 步与 release 的 600 步不可比，所以文件名带 `debug`/`release`，debug 跑只会打印「没有 debug 基线」。
2. **比较从不失败**：`warn_ratio = 1.5` 只是一行 WARN；文档明确「超目标只告警、不失败」。
3. **基线记录的是公平刷新下的数字**：轮转把规模夹具的 p50 推到 50 ms，量级变化如实记录（见上一节），没有为了好看而回退轮转。
4. **窗口化让小世界 `scanned_all` 恒为真**：源数 ≤ 256 时一个窗口就是整表，受迫刷新与周期刷新的语义与之前一致。
5. **`perf-baseline` 是独立阶段**：没有放进 `test-release`，避免 CI 意外改写被跟踪的基线文件。
6. **`IT-PERF-001` 仍只测 `Sim::advance` 的耗时**：不含消息编解码与主循环开销；文档要求的「单 tick 耗时」需要协议路径的计时，留作后续观测项。

### 下一步（建议顺序）

1. **校验收尾**：符号图元/颜色、`SceneOp` 局部引用、非有限字面量；随后把 clippy 收紧为 `-D warnings`。
2. **规模夹具的合理拓扑**：现在的 1000 母线径向链会电压崩溃，既是「公平刷新变慢」的根因，也让 `IT-PERF-001/007` 的数值远离正常配电网；可考虑加一条带分支的馈线或降低单链长度。
3. **`IT-PERF-001` 的完整 tick 计时**：在协议路径上计时包含编解码与消息处理的单 tick 耗时，作为第二个观测项。
4. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器、`IT-REG-014/016/020/022`。

## 本轮完成（第 20 轮）：录制/回放（`ReplayFile`）与 `IT-DET-011`

### `ReplayFile`（`ccineud-testkit/src/replay.rs`）

- **录制两样东西**：每个 tick 的入站帧原始字节（渲染 → main 的确切线格式），以及每个 tick 的墙钟 `dt`。`dt` 序列是主循环的输入，只回放消息会推进不同刻数——第一版缺少 `dt` 时 `IT-DET-011` 的告警时间线立刻不同，据此补上 `t <tick> <dt>` 记录。
- **`Expect`**：录制时解码帧并标出每步要核对的应答：`Cmd`/`Ops` → `Ack { doc, req }`，`FileCmd` → `FileResult { req }`，成功的 `Quit` 没有回执按 `None` 处理，其余（`Ready`、`DocUi`、`TerrainRequest`、`RequestHistory`、`RequestResync`、`LoadSettings`）都是 `None`。
- **`replay()`**：按录制的 tick 与 `dt` 逐 tick 重发（`push_raw` + `tick_dt`），最后逐个核对每个带请求的帧都收到了应答。错误 `ReplayError::{Malformed, Ahead, Exited, MissingAnswer}`：`Ahead` 表示重放实例的启动比录制时多跑了 tick（启动不确定）。
- **文本格式**（可检视、可 diff）：`CCRP 1` 头 + `t <tick> <dt bits hex>` + `m <tick> <expect> <frame hex>`；`to_text`/`from_text` 往返逐字段相等，`dt` 用位模式保存以免十进制往返丢精度。
- **`Harness`**：`start_recording`/`stop_recording`/`recording`/`tick_count`；所有入站帧统一经 `queue_inbound`（录制时顺手记录），`tick_dt` 记录本 tick 的 `dt`。

### `IT-DET-011`

`tests/it_det.rs` 录制「空工作区 → 新建 → 改名 + 运行操作 → 跑 1.2 s → 另存 → 新建第二个文档 → 切换标签 → 关闭 → 打开 → 再保存 → 强制退出」，然后：

- 文本形式往返后再回放；
- 新实例回放后 tick 数与录制一致、`exited` 一致；
- 归一化轨迹 dump 逐行相同（`Ack`/`FileResult`、`Workspace`、`WorldFull`/`WorldDelta`、`Table`、`Alarm`、`Log` 全部消息，`DocId`/`FileId`/`ObjId`/请求号已归一化）；
- `files`、`settings`、`file.0` 三段存储字节相同；
- 每个请求都在回放中收到应答（`replay()` 内置检查）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：433 passed、0 failed、17 ignored（新增 `IT-DET-011`）。
- 改动文件无新增 clippy 警告（`harness.rs` 的两条 `collapsible_match` 是之前就有的）。

### 本轮补出的语义（与文档的差异）

1. **录制包含 `dt` 序列**：文档把输入定义为「消息 + 每 tick 的 `dt`」，而 `ReplayFile` 的接口只列了 `(tick, req, msg)`。实现额外记录 `dt`，否则回放算出的推进刻数不同；仍属于测试/工具格式，不进产品协议。
2. **录制单位是「已编码帧」**：等价于文档的 `(tick, req, msg)`（`req` 在帧内），好处是可以原样注入 `push_raw`，也能复用畸形帧用例的路径。
3. **`Quit` 不产生回执**：成功的退出只清空工作区并结束主循环；`Expect` 把 `FileCmd::Quit` 记为 `None`。被拒的退出（`DocBusy`/`DirtyDocuments`）仍有 `FileResult`，其内容通过轨迹 dump 比较。
4. **`Ack` 在回放里只查「有应答」**：回执内容（错误码、`created`）由归一化轨迹逐行比较，不在每步单独比较；`ObjId` 跨实例本来就不同。
5. **回放要求启动一致**：录制从 `boot()` 之后开始，回放实例必须也完成同一个 boot；tick 数落后会追上，超前报 `Ahead`。
6. **文本格式不落 golden**：帧字节随协议版本变化，`to_text` 只用于往返与人工检视，避免把协议细节固化进仓库。
7. **回放的 `dt` 记录从 `start_recording` 起**：boot 阶段的 tick 不在录制内，靠「同一 boot 路径产生同一 tick 数」保证对齐（`IT-DET-002` 已覆盖跨实例启动确定性）。

### 下一步（建议顺序）

1. **规模基线与门禁**：把 `IT-PERF-001` 的 p50/p99 记录成基线文件（只打印差值、不失败），并纳入 `scripts/ci.sh test-release` 的输出。
2. **校验收尾**：符号图元/颜色、`SceneOp` 局部引用、非有限字面量；随后把 clippy 收紧为 `-D warnings`。
3. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器、`IT-REG-014/016/020/022`。

## 本轮完成（第 19 轮）：注入刷新的预算、轮转与 `IT-PERF-007`

### 注入刷新（`sim/inject.rs`）

- **顺序**：所有注入源先按 `(Id<Element>, prim, sub)` 升序排成 `SourceKey` 列表；每个仿真刻从轮转窗口 `offset = (步数 × REFRESH_BUDGET) mod 源数` 开始，循环扫描最多一圈，按预算写回。
- **不保存游标**：轮转起点由 `sim_time` 推导（`step_index`），符合 main 文档「轮转顺序由 `(sim_time, Id<Element>, prim, sub)` 升序决定，不保存游标」。
- **修复饥饿**：以前每次从 0 开始扫描，前 256 个源若持续随电压变化就会一直吃掉预算，长列尾部永不刷新；现在窗口每步前移 256。
- **周期刷新容差**：`floor(sim_time / 0.1)` 改为 `floor(sim_time / 0.1 + 1e-9)`。`sim_time` 是 0.1 的累加和，5.0 常落在 `4.999…`，旧实现把「每 5 s」的刷新推到 5.1 s（`rotation_offset` 用同一个步索引）。
- **报告**：`InjectReport` 增加 `offset`、`visited`、`forced`、`periodic`，以及 testkit 构建才有的 `refreshed: Vec<SourceKey>`（本刻写回顺序）；`Injector` 保存最近一次报告。
- **受迫趟**：拓扑提交/状态写后的无条件刷新按预算分摊，`Injector` 记录「一趟」要走的步数（`ceil(源数/预算)`），走完才清 `forced`；趟进行中再次 `force()` 不重启，避免连续提交让尾部永远轮不到。旧规则（一次调用扫完整表才清 `forced`）在源数大于预算的大世界里永远不成立。
- `refresh_injections` 改为持有 `&mut Injector`，`advance_one_step` 不再自己 `clear_forced`。

### 用例

- `IT-OPS-016`（`tests/it_ops.rs`，约 1.7 s）：单母线 100 栋居民楼 = 300 个源。断言冷启动首刷新全部冻结（`frozen = 300`、`updated = 0`）、随后两个窗口的 `offset`/预算（≤ 256，首个窗口恰 256）/窗口内轮转升序（允许跳过已干净的源、最多回绕一次）/首触覆盖 300、受迫趟结束后 `forced = false`、60 步内只有一次周期刷新且发生在 5.0 s。
- `IT-PERF-007`（`tests/it_perf.rs`，`#[ignore]`，debug 约 2.6 s）：单母线 667 栋居民楼 = 2001 个源。冷启动冻结一轮后，8 个 256 写窗口覆盖全部 2001 个源；每窗口 `offset = (step × 256) mod 2001`、`updated = 256`、`frozen = 0`；首触顺序与预测的轮转序列逐项相同（顺序只由模型与 `dt` 序列决定）。
- testkit 新增 `injection_sources`（按刷新顺序列出源）与 `is_cyclic_ascending`（轮转升序判定），`Sim::inject_report()` 读最近报告。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：432 passed、0 failed、17 ignored（新增 `IT-OPS-016`，`IT-PERF-007` 进 ignored）。
- `cargo test -p ccineud-testkit --test it_perf -- --ignored`：12 条全部通过（debug 约 98 s）。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 与 `cargo build -p ccineud-main --target wasm32-unknown-unknown` 无警告；改动文件无新增 clippy 警告（`inject.rs` 的两条 `question_mark` 与 `scenario.rs` 的 `unneeded return` 都是本轮之前就有的）。

### 本轮补出的语义（与文档的差异）

1. **「2000 个脏负荷 8 tick」按源计数**：一栋居民楼每相一只 `Source`，即 3 个源；2000 栋 = 6000 次 `modify_element`，需要 24 个窗口。探针用 667 栋（2001 个源）让「8 个 256 窗口」与文档的 8 tick 对上。
2. **轮转是「步数 × 常量预算」的纯函数**：窗口步进用 `REFRESH_BUDGET` 而不是本步子预算；一个 tick 内跑多步、后续步子预算不足时，窗口仍前进 256，高流速下会跳过一些源留给下一轮（文档已承认「注入会滞后几刻」）。
3. **受迫趟跨 tick 且不进存档**：`forced` 是运行期簿记，所以「受迫趟进行中存档 → 重开」不再继续该趟，阈值刷新与 5 s 周期仍然生效；源数小于预算时一趟即完，通常观察不到。
4. **冷启动首刷新冻结**：第一次刷新发生在第一步之前，电压还是零，全部负荷被判低电压、不写电流；第一步之后才写入。文档的低电压保护只写「冻结为上次电流」，没有上次电流时按 0 处理。
5. **周期刷新带容差**：`floor(sim_time/0.1 + 1e-9)`；裸 `floor` 会把 5.0 s 的窗口推到 5.1 s。步索引同时用于轮转起点，两者一致。
6. **`refreshed` 只在 testkit 构建存在**：生产构建不分配该 `Vec`；其余字段都是廉价计数，可直接供将来的调试面板使用。
7. **`advance_one_step` 的失败分支**：注入刷新失败仍把文档置 `CoreInvalid`（与之前一致）；受迫趟进度可能已前进半步，但该文档已不可推进，等修复提交后重新开始。

### 下一步（建议顺序）

1. **`IT-DET-011`**：录制/回放（`ReplayFile`）与「重放后轨迹、最终文件字节相同」。
2. **规模基线与门禁**：把 `IT-PERF-001` 的 p50/p99 记录成基线文件（只打印差值、不失败），并纳入 `scripts/ci.sh test-release` 的输出。
3. **校验收尾**：符号图元/颜色、`SceneOp` 局部引用、非有限字面量；随后把 clippy 收紧为 `-D warnings`。
4. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器、`IT-REG-014/016/020/022`。

## 本轮完成（第 18 轮）：失败步的时钟对齐与失败态存档

### 模型时钟跟随 core（`IT-OPS-027`）

- 缺陷（第 17 轮记录）：一次 `advance_for(0.1)` 内部可在接受若干前置子步（事件或频率更新边界截断步长）后失败。core 按契约停在最后一个被接受的刻，而 main 只在整次调用成功时 `sim_time += 0.1`，于是失败后 `sim_time` 落后 core `t`（`scale(900,600)` 上看到 `sim_time = 0.5`、core `t = 0.5625`），保存会写入两个不一致的时间。
- 修正：`GameSession::advance_one_step` 的失败分支把 `sim_time` 抬到 core `t`（只前进、不回退，非有限值不动）。失败步不回放；注入刷新、历史取样与 `SimStatus` 用的模型时间此后始终与 core 同源。
- 不改 core：core 文档明确「失败的 `advance` 让状态停在最后一个被接受的刻」，本轮确认这是正确行为，问题只在 main 的记账。
- `it_ops_027_the_model_clock_tracks_the_core_clock`：用「直接推进 core 0.05 s」构造部分接受的失败前态，断言失败后两钟一致、连续 3 tick 时间冻结、周期诊断→错误级告警、`SimStatus` 报 `Failed`；失败期间 `Rename`/`Undo` 照常（`IT-OPS-028` 的撤销部分），自动重试仍失败；恢复求解器配置后一次成功编辑触发重试、`doc_state` 回 `Running`、时间按 0.1 s 步继续且两钟一致。

### 失败态存档（`IT-SAVE-005` / `IT-SAVE-017`）

- `IT-SAVE-005`：求解失败中保存成功。文件里的 `sim_time` 与 core `t` 相同；打开后 `solver` 回到 `Ok`（运行期状态）、从 blob 的 `t` 续跑。失败步不重放：失败前的健康存档与失败后的存档各自打开后续跑 0.5 s，显示值逐位相同。
- `IT-SAVE-017`：`sim_time` 与 core `t` 不一致的文件仍可打开，以 core `t` 对齐 `sim_time` 并下发 `StateVersionMismatch` 警告诊断（该对齐在 `GameWorld::restore` 第 8 轮就已存在，本轮补上用例），打开后可继续推进。
- `it_save_005_pending_edits_block_saving` 更名为 `it_save_007_...`：它的场景是「有未提交编辑时 `to_bytes` 失败」，对应 `IT-SAVE-007`，之前编号错位。

### 测试钩子与不变量

- `GameSession::set_sim_time`（`testkit` feature）与 `Sim::set_sim_time`：只改模型时钟，用于构造「部分接受」的残留与「两钟不一致」的文件。
- `oracle::assert_session_invariants` 新增 `INV-SIM-01`：`sim_time` 有限且与 core `t` 相差 ≤ 1e-9。所有调用 `Harness::assert_invariants` 的用例因此覆盖该条件。
- 顺带删除 `apply_cmd_batch` 里 `outcome.state_changed = state_changed` 的自赋值（clippy 的 `almost_swapped` 错误级 lint，行为不变，`mut` 随之去掉）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：431 passed、0 failed、16 ignored。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告；`cargo build -p ccineud-main --target wasm32-unknown-unknown` 通过且无警告。
- clippy：改动文件无新增警告；`almost_swapped` 错误级 lint 已清除（`ccineud-main` 仍有第 14 轮之前就存在的 31 条警告）。
- `ccineud-testkit`：it_ops 4、it_save 11，其余不变。

### 本轮补出的语义（与文档的差异）

1. **对齐全在 main 侧**：doc 的 core 部分要求失败停「最后一个被接受的刻」，因此不让 core 回退 `t`；`sim_time` 追随 core，而不是让 core 迁就 main 的 0.1 计数。
2. **`sim_time` 只升不降**：失败分支只在 core `t` 更大时写入。core 的 `t` 从不回退，所以理论上不会出现反向；若将来 core 改变该契约，这里需要重新评估。
3. **`Document.state` 只由 tick 循环写出**：`Sim` 直连路径的失败只改 `RunState.solver`，不会更新 `Document.state`，因此 `IT-OPS-027` 的失败经 `tick` 触发；直连路径的状态迁移留待需要时统一。
4. **`force_solver_failure` 会污染存档里的 core 配置**：它通过 `Config` 注入失败，而配置属于 core blob，随存档保存。`IT-SAVE-005` 在保存前恢复默认牛顿参数；真实硬步导致的失败不需要这一步。
5. **`INV-SIM-01` 用 1e-9 容差**：core 的 `t` 由步长累加，`sim_time` 由 0.1 s 步计数累加，长时间运行后可能出现极小差值。
6. **`IT-SAVE-017` 用钩子构造不一致**：不篡改字节（那需要 `SaveCorruptor::reseal`，且 `IT-SAVE-010/011` 已覆盖字节层），只验证打开时的对齐语义。
7. **失败测试仍用配置注入**：真实的非收敛失败只在 `IT-PERF-004` 的规模世界里偶发出现，不适合作断言来源。

### 下一步（建议顺序）

1. **`IT-PERF-007`**：`InjectReport` 观测钩子（`GameSession::last_inject_report` 或 `DebugSummary` 字段）与 2000 脏负荷的刷新顺序（`(sim_time, Id<Element>, prim, sub)` 升序、跨 tick 不重不漏、预算 256）。
2. **`IT-DET-011`**：录制/回放（`ReplayFile`）与「重放后轨迹、最终文件字节相同」。
3. **规模基线与门禁**：把 `IT-PERF-001` 的 p50/p99 记录成基线文件（只打印差值、不失败），并纳入 `scripts/ci.sh test-release` 的输出。
4. **校验收尾**：符号图元/颜色、`SceneOp` 局部引用、非有限字面量；随后把 clippy 收紧为 `-D warnings`。
5. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器、`IT-REG-014/016/020/022`。

## 本轮完成（第 17 轮）：`scale` 世界与 IT-PERF 剩余探针

### 规模夹具

- `ccineud-testkit/src/scenario.rs` 新增 `scale_world(harness, doc, elements, loads) -> ScaleWorld`：`elements` 个元件里的 `elements - loads` 个是三相母线，按径向链相连，`loads` 个居民楼分别挂在母线上（每相一条线、中性点一线接地）；另加 1 台励磁发电机与 1 个接地网在链首。
- 构造走直连 `Sim` 批处理（512 个 `Place` 一批、4096 条 `DrawLine` 一批），语义仍是普通的 `Place`/`DrawLine`；返回母线/负荷的 `ObjId` 与架线数。
- `Harness::resync(doc)`：发 `RequestResync` 并等到该文档的 `WorldFull + Table + Snapshot`，用于直连路径构建后重建 `Peer` 镜像（否则周期性 `Snapshot` 会与旧表不符，触发协议错误）。
- `scale(3000, 2000)` 得到 1000 母线 + 2000 负荷 + 11002 条线；debug 构建约 35 s，release 约 3 s。

### 规模探针（`IT-PERF`，全部 `#[ignore]`）

- `IT-PERF-001`：`scale(3000, 2000)` 建世界 + 60 s 仿真。逐 `advance(0.1)` 计时并打印 p50/p99，断言每步 1 刻、`solver = Ok`、快照值有限、`sim_time` 对齐、不变式通过。debug 缩短到 60 步；release 结果：build 3.0 s、600 步、p50 17.4 ms、p99 120.8 ms（按 1× 每 6 tick 一步折算约 2.9 ms/tick）。
- `IT-PERF-003`：`scale(1800, 1200)` 得 55 232 行显示表；断言行数 ≥ 50 000、快照长度与行数一致且全 finite、`Table` 编码 828 496 B、解码后行数一致（编码 5.2 ms）。
- `IT-PERF-004`：`scale(900, 600)` 的 1 369 828 B 存档 `SaveAs → Close → Open → SaveAs` 逐字节相同；打开耗时 debug 约 0.6 s。另按分节比较 model/binding/持久运行状态与 core 电学状态。
- `IT-PERF-008`：`scale(1000, 500)` 删掉 300 个负荷（保留馈线连通），暂停后由 tick 循环触发 `compact`：`nodes/elements` 的 `capacity == len`、绑定有效、整体重装等价、第二次 `maybe_compact` 为空操作。
- 7 条既有探针 + 4 条新探针在 debug 下合计约 100 s 全部通过。

### 发现的问题（未在本轮修复）

- **core 的 `advance` 不是原子的**：一次 `advance_for(0.1)` 若在后续子步失败，之前已接受的子步已经推进了 core `t`，而 main 的 `sim_time` 只在整次调用成功时才 +0.1。于是求解失败后二者不一致（例：`sim_time = 0.5`、core `t = 0.5625`）；此时保存，重开会按既有规则把 `sim_time` 对齐到 core `t`。
- 该问题由 `scale(900, 600)` 在 `t = 0.5` 触发 `NewtonNotConverged` 暴露；`IT-PERF-004` 因此保存未推进过的世界（逐字节往返），`IT-PERF-001` 的 release 运行仍保持在 60 s 内稳定。
- 修复方向：core `advance` 在失败时回退到最后一个接受刻（或 main 在失败后把 `sim_time` 对齐 core `t` 并记诊断），属于 core 的改动，已记入下一步。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：428 passed、0 failed、16 ignored。
- `cargo test -p ccineud-testkit --test it_perf -- --ignored`：11 passed（debug 约 100 s）。
- `cargo test --release -p ccineud-testkit --test it_perf -- --ignored it_perf_001`：通过（600 步、24 s）。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告；`ccineud-testkit` clippy 无新增警告。

### 本轮补出的语义（与文档的差异）

1. **`scale` 的 `elements` 不含发电机与接地网**：文档写「3000 元件 / 2000 负荷」，实现是 3000 个母线+负荷再加 1 台发电机与 1 个接地网（共 3002 个元件）。
2. **规模世界经直连路径构造**：不逐条走协议，因此对端镜像需要显式 `Harness::resync`；`Sim` 与协议路径共用同一套命令应用函数。
3. **`IT-PERF-001` 在 debug 下只跑 60 步**：600 步 debug 约 8 min，release 才是文档要求的 60 s；两个构建下断言相同。
4. **`IT-PERF-004` 用未推进的世界**：只有这种状态才能逐字节往返；推进/编辑过的世界恢复后 `core_state` 会因重新分解而不同（第 8 轮已记录的限制，本轮再次确认）。
5. **`IT-PERF-003` 无分配计数**：只断言行数、编码字节与数值有限性；「每帧无堆增长」需要独立进程 + 全局分配器，未实现。
6. **空洞由删负荷制造**：删母线会让负荷成为无参考孤岛，`finish_edits` 以 `PotentialNotConnected` 拒绝整批（`CoreInvalid`），所以 `IT-PERF-008` 删的是负荷。
7. **`IT-PERF-007` 仍未做**：需要可观测的注入报告（`InjectReport` 目前只在内部使用）与 2000 个带非零电压的负荷；规模世界的长链在 debug 下电压分布也不适合做「全部 8 tick 内刷新」的断言。

### 下一步（建议顺序）

1. **core `advance` 原子性**：失败步回退 `t`（或 main 侧对齐 + 诊断），补 `IT-SAVE-005/017` 的失败中保存与时间一致性用例。
2. **`IT-PERF-007`**：加 `InjectReport` 观测钩子（`GameSession::last_inject_report` 或 `DebugSummary` 字段），用短链 + 每母线一台发电机的世界构造 2000 个非零电压负荷。
3. **`IT-DET-011`**：录制/回放（`ReplayFile`）与「重放后轨迹、最终文件字节相同」。
4. **规模基线与门禁**：把 `IT-PERF-001` 的 p50/p99 记录成基线文件（只打印差值、不失败），并纳入 `scripts/ci.sh test-release` 的输出。
5. **校验收尾**：符号图元/颜色、`SceneOp` 局部引用、非有限字面量；随后把 clippy 收紧为 `-D warnings`。

## 本轮完成（第 16 轮）：请求号校验、跨文档编号与规模探针

### 请求号校验（`IT-ROBUST-005`）

- `Game` 新增 `last_req`：`FileCmd`/`Cmd`/`Ops` 三类带回执的消息共用一个高水位（与 testkit 的 `Harness.req` 一致）。重复、乱序、`req = 0` 一律以 `BadRequest` 拒绝：`Cmd`/`Ops` 回 `Ack{cmd_index: 0}`，`FileCmd` 回 `FileResult{Err(BadRequest)}`；被拒的批不进入模型，也不串到别的请求。
- 回绕用 32 位序号差判断（`diff = req.wrapping_sub(last)`，`0 < diff < 2^31` 才算更新）：`u32::MAX` 之后接受 1、拒绝 0，回绕前的编号再次出现会被判为旧号。允许前向跳号，因为 `TerrainRequest`/`RequestHistory` 也消耗渲染侧的同一个计数器而且没有回执。
- `Boot` 阶段不做请求号校验（保持原有的 `NotReady`），`Fatal` 之后整体忽略；校验只覆盖带回执的三类消息。
- 新增测试钩子：`Game::set_last_request`（`testkit` feature）与 `Harness::peek_request`/`last_request`/`set_last_request`。
- 新用例：`it_robust_005_duplicate_requests_are_rejected`、`it_robust_005_out_of_order_requests_are_rejected`、`it_robust_005_request_numbers_wrap_to_one`；`ccineud-main/tests/runtime.rs` 另有一条协议层负例。

### 跨文档 `ObjId` 修正（`IT-FILE-017`）

- 缺陷：`Game.ids` 以前只在加载完成与 `LoadingJob` 各阶段同步，编辑产生的编号不回写；「在 A 文档编辑 → 新建 B」会让 B 从旧高水位发号，与 A 的新对象重号；切回旧文档继续编辑也会复用别的高水位。
- 修正：每个命令批之前把会话 `model.next_obj` 抬到 `Game.ids`，批之后把 `Game.ids` 抬到 `model.next_obj`；`Harness::sim` 在交出直连路径前做同样的抬升，`Sim` 与协议路径语义一致。
- 语义变化：打开文件后的重新发号总是从当前全局高水位开始，旧 `ObjId` 必然失效（符合 `IT-SAVE-013`）。`it_reg_004_minimal_fixture_survives_save_and_reopen` 原先依赖「编号恰好复用」，已改为断言重新发号在旧编号之后。
- 新用例 `it_file_017_object_ids_are_process_wide_across_documents`：A 放置、B 放置、切回 A 再放置，编号严格递增且各自文档可解析。

### 确定性（`IT-DET-003`）

- `it_det_003_resuming_a_saved_world_matches_the_live_run`：`SetSpeed{0}` 冻结墙钟推进后，先 `Sim::advance(1.0)` 再另存；一条路径原地再推进 300 步，另一条路径关闭 → 重新打开 → 推进 300 步；两侧 `SceneSample.values` 逐位（`f32::to_bits`）相同。未比较 `table_version`：打开后表版本从头开始，不是同一量。

### 规模探针（`IT-PERF`，全部 `#[ignore]`）

- `IT-PERF-005`：`Sim` 直连路径 10 000 次「放置 → 删除」，占用槽位回到基线、模型 `next_obj` 前进；竞技场空洞不回收（debug 下约 1.4 s）。
- `IT-PERF-009`：`stress` 夹具 8 个 128 端口元件，逐个断言端口数未被容量常量截断，给 30 s 的宽松上限只防二次方。
- `IT-PERF-010`：单 tick 灌 10 000 条 `DocUi` + 末尾一条 `Cmd`，末尾批仍被应答、最后一条 blob 生效；再跑 12 tick 断言仿真未被阻塞。
- `IT-PERF-011`：一次 `TerrainRequest` 请求 1000 块，每 tick 恰好 2 块的预算、600 tick 内全部送达、缓存保留，且仿真按墙钟继续（≥ 0.9 倍）。
- 7 条 `it_perf` 探针（含既有 3 条）在 debug 下合计约 1.3 s，全部通过。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：428 passed、0 failed、12 ignored。
- `ccineud-testkit`：it_alarm 6、it_asm 10、it_bind 6、it_boundary 4、it_det 4、it_file 9、it_map 4、it_ops 3、it_perf 7（ignored）、it_random 6（另 1 ignored）、it_registry 21、it_robust 10、it_save 9、it_scenario 3、it_scene 8。
- `ccineud-main`：14 + 16 + 13。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告；`cargo build -p ccineud-main --target wasm32-unknown-unknown` 通过；clippy 只剩本轮之前就存在的警告。

### 本轮补出的语义（与文档的差异）

1. **请求号高水位是三个消息类共用的**：main 文档只写「`Cmd` 与 `Ops` 共用一个计数器」，实现把 `FileCmd` 也算进同一序列（testkit 本来就这样发）。若渲染侧实际用独立计数器，需要改为按消息类各存一个高水位。
2. **允许前向跳号**：`TerrainRequest` 可被丢弃、`RequestHistory` 没有请求号，严格的 `last + 1` 会把普通用例误判成乱序。校验只保证「不重复、不倒退、回绕正确」。
3. **回绕判定用序号差而非 `req > last`**：这样 `u32::MAX → 1` 与回绕前的旧号都判定正确，代价是「一次跳超过 2^31」会被当成旧号（现实中不可能出现）。
4. **`Boot` 与 `Fatal` 不校验请求号**：保持 `Ready` 之前一律 `NotReady` 的既有契约；`Fatal` 之后本来就丢弃全部输入。
5. **`Game.ids` 与 `model.next_obj` 双向同步**：批前抬会话、批后抬全局。这会让存档里的 `next_obj` 在恢复后继续上升，`to_bytes` 字节因此可能与非 testkit 构建的旧档不同；跨档比较仍按 `INV-SAVE-01` 的同状态往返。
6. **`IT-PERF-009` 不做时间门禁**：只给防二次方的宽上限，且用 8 个而不是 28 个实例控制 debug 耗时。
7. **`IT-PERF-010` 观察不到「按预算顺延」**：main 现在是每 tick 从 `ctx.messages` 全量取消息、没有自己的积压队列，所以用例只能断言「无丢失/无乱序/不阻塞」。
8. **`IT-PERF-005` 的空洞不回收**：只断言占用槽位回基线；槽位复用靠竞技场空闲表，不靠 `compact`（`compact` 只重写 core 句柄）。
9. **`IT-DET-003` 比较的是显示表值而不是 `Snapshot` 消息**：`Snapshot` 只在激活文档按墙钟 10 Hz 发送，`Sim` 直连路径更可控；两者的数值来源是同一条 `sample_scene`。

### 下一步（建议顺序）

1. **`IT-PERF` 剩余**：`IT-PERF-001`（`scale(3000, 2000)` 建世界 + 60 s）、`IT-PERF-003`（50 000 行表与快照分配）、`IT-PERF-004`（数 MB 存档往返）、`IT-PERF-007`（2000 脏负荷 × 256 次/tick 刷新顺序）、`IT-PERF-008`（`compact` 触发条件单独用例）。
2. **`IT-DET-011`**：录制/回放（`ReplayFile`）与「重放后轨迹与文件字节相同」。
3. **校验收尾**：符号图元/颜色、`SceneOp` 局部引用、非有限字面量；随后把 clippy 收紧为 `-D warnings`。
4. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器、`IT-REG-014/016/020/022`。

## 本轮完成（第 15 轮）：IT-RAND 补强与协议健壮性

### 随机序列

- `IT-RAND-003`：新增迭代式「前缀/分块减半 + 单步移除」收缩器（`shrink`）。用「世界中存在名为 `target` 的元件」作为可复现失败谓词，16 条 `Place` 序列被收缩为一条 `Place`，并打印成可编译的 `Scenario` 片段。
- `IT-RAND-004`：同一文档执行 6 条编辑后撤销 6 次、再重做 6 次，分别与「初始模型」和「编辑后模型」比较。比较用逻辑快照（按 `ObjId` 排序的元件/线路/地图物/显示分组字段），不比较竞技场空洞；撤销后模型与初始模型一致，重做后与编辑后一致。
- `IT-RAND-005`：`SetState`/`SetSpeed`/`SetPaused`/`SetLoadLevel` 一批运行操作后撤销深度不变；暂停时 `sim_time` 冻结，恢复后继续推进，流速与负载系数按写入值生效。
- `IT-RAND-008`：`minimal`/`extended`/`stress` 三种夹具各跑 4 个 seed 的放置 + 改名 + 单线图移动；每步不变式与绑定有效性通过，不依赖固定的元件定义键名。

### 协议健壮性

- `IT-ROBUST-006`：直接注入未知消息 kind（999）与已知 `Cmd` 帧中的未知 `CmdOp` tag（200），main 丢弃该帧、不回消息、文档模型不变、不 panic。
- `IT-ROBUST-009`：代表性 `ErrorCode` 的 `text_key()` 均以 `err.` 开头且非空；真实失败路径（删除不存在对象）返回的码同样有文本键。
- `Harness::push_raw`：把已编码的原始帧直接放进下一 tick 的入站队列，供畸形帧用例使用。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：422 passed、0 failed、8 ignored。
- `ccineud-testkit`：it_random 6（另 1 ignored）、it_robust 7，其余不变。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

### 本轮补出的语义（与文档的差异）

1. **撤销只产生空洞、不自动整理模型竞技场**：撤销 6 条编辑后，`WorldModel` 的元素/引脚槽位变为 `Vacant`，与「从未编辑」的模型结构上不同但逻辑相同；`GameSession::compact()` 只整理 core 竞技场，不整理模型竞技场。因此 `IT-RAND-004` 用逻辑快照比较，而不是逐字段比较 `WorldModel`。若文档要求撤销后竞技场逐位恢复，需要额外的模型整理步骤。
2. **收缩器是确定性的分块策略**：先按长度减半的分块尝试删除，再做单步删除；不保证全局最小（对单目标谓词已能得到单条命令）。失败信息仍打印 seed/命令与收缩后的 `Scenario` 片段。
3. **IT-RAND-008 只做 4 个 seed 的形状冒烟**：完整随机命令生成器仍绑定 `baseline` 的定义键；跨夹具用例先用夹具自有键做放置/改名/移动，未把随机 `DrawLine`/撤销混入 `extended`/`stress`。
4. **IT-ROBUST-005（请求号回绕/重复/乱序）未实现**：运行时目前只把 `req` 原样回显，没有按文档维护「最近请求号」的表；需要产品侧新增请求号校验后才能写该用例。
5. **畸形帧覆盖 kind 与枚举 tag**：截断、超长、错误长度与未知 `DocId` 已由 lib/协议层处理，本轮只补了 kind 与 `CmdOp` tag 两类。

### 下一步（建议顺序）

1. **请求号校验**：在 main 的文件/命令/操作入口维护「u32 回绕 + 重复/乱序拒绝」，补 `IT-ROBUST-005`；需要同时确定 `TerrainRequest`/`RequestHistory` 是否纳入同一序列。
2. **IT-PERF 剩余**：规模夹具 `scale(3000, 2000)`、50 000 行表、放置/删除循环、地形预算、10k 消息、1 h 长跑分配趋势。
3. **确定性补强**：`IT-DET-003`（保存后续跑 vs 原地续跑）、`IT-DET-011`（录制/回放）、更多 golden。
4. **校验收尾**：符号图元/颜色、`SceneOp` 局部引用、非有限字面量；随后把 clippy 收紧为 `-D warnings` 并加入 fmt。
5. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器。

## 本轮完成（第 14 轮）：CI 阶段与 IT-REG 负例

### CI 分阶段

- 新增 `scripts/ci.sh`，把集成测试文档里的五个阶段固化成可执行入口：
  - `check`：全 workspace 构建、clippy、`wasm32-unknown-unknown` 构建；
  - `test-fast`：全部 workspace 测试（`#[ignore]` 的性能/长跑不跑）；
  - `test-random`：固定 seed 集的随机编辑；
  - `test-nightly`：`CCINEUD_FUZZ_SEEDS`（默认 `0..4096`）长跑 + `it_perf` 探针；
  - `test-release`：release 下的 `it_perf` 探针。
- `it_rand_007` 现在读取 `CCINEUD_FUZZ_SEEDS=start..end`，未设置时使用文档默认的 4096 seed。
- 已实际跑过 `test-fast`、`test-random` 与 `IT-PERF` 三条探针；`check` 的 wasm 构建也已单独验证。

### 启动校验补强

- 第 5 条（放置/地图模型）新增地图端口锚点表达式检查：`Visuals.map_ports` 的 `x/y/z` 必须是「常数/参数/算术/比较/表」表达式，不能读状态槽、维度或全局量，且必须能按 `f64` 编译。
- 第 9 条（挂点）新增挂点位置表达式检查：`pos_x/pos_y/height` 同样只能依赖参数，不能读状态/维度/全局，且必须能按 `f64` 编译。
- 这两项让 `IT-REG-005/023` 的「锚点表达式引用状态/维度」负例真正可测；此前只检查锚点数量。

### IT-REG 负例

`tests/it_registry.rs` 扩到 21 个用例，新增覆盖：

- `IT-REG-004`：线路定义缺导体表、导体行负阻抗/无损耗/耦合越界/列不足、线路声明挂点；
- `IT-REG-005`：电气元件声明挂点、重复挂点键、结构元件零挂点、挂点位置引用状态/维度；
- `IT-REG-006`：导体表列缺失；
- `IT-REG-007`：非接地定义含 `Earth`、接地定义去掉 `grounding` 标签、同一计划两个 `Earth`/两个 `WorldGround`；
- `IT-REG-008`：预设指向不存在地图、`Seed` 规格缺高程层/高程层越界/回退地块不存在、`Uniform` 规格带图层、起始规则角色/单线图网格不匹配；
- `IT-REG-009`：符号 owner 重复/不存在、定义符号下标越界；
- `IT-REG-010`：全部元件定义 × 预设的 `(def, dims)` 都能编译计划；
- `IT-REG-011`：同一 `(def, dims)` 编译两次的计划 Debug 形式逐项相同；
- `IT-REG-013`：`RegistryMeta` 编解码往返、重发字节相同；
- `IT-REG-015`：同一 `(MapSpec, seed, chunk)`（含负坐标块）生成两次逐位相同；
- `IT-REG-017`：计划缓存按 `(def, dims)` 复用、不同 dims 各一条、`clear` 清空；
- `IT-REG-019`：全部度量单位存在、度量/告警/统计/目标的文本键非空；
- `IT-REG-021`：空工作区 `ReloadContent` 成功、有文档时返回 `DocumentsOpen`；
- `IT-REG-023`：缺地图模型、锚点数不匹配、锚点表达式引用状态槽。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：416 passed、0 failed、8 ignored。
- `ccineud-testkit`：it_registry 21、it_random 2（1 ignored）、it_robust 5、it_perf 0（3 ignored），其余不变。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。
- `scripts/ci.sh test-fast` 与 `scripts/ci.sh test-random` 均通过；`cargo build -p ccineud-main --target wasm32-unknown-unknown` 通过。

### 本轮补出的语义（与文档的差异）

1. **`check` 阶段不拒绝 clippy 警告**：workspace 仍有本轮之前就存在的 clippy 警告（`should_implement_trait`、`manual_flatten` 等），脚本先执行 clippy 但不加 `-D warnings`；清理后再收紧门禁。
2. **`check` 未包含 fmt**：现有源码没有整体通过当前 rustfmt，直接加检查会产生大量无关 diff；脚本暂不执行 `cargo fmt --check`。
3. **锚点表达式校验只覆盖「来源与可编译」**：非有限字面量目前仍可编译通过（线协议 codec 会拒绝非有限浮点，但注册表数据可直接构造）；符号形状/颜色/闭合性校验也仍未实现。
4. **`IT-REG-008` 只覆盖已实现的检查**：`SceneOp` 局部 id 唯一、端口越界、杆塔引用等仍未在启动校验中实现，因此没有对应用例。
5. **`IT-REG-009` 不覆盖图元结构**：多边形闭合、颜色引用、变体状态槽等符号规则尚未实现，仍只检查 owner 与下标。
6. **`IT-REG-014/016/020/022` 未单独加入**：014 的保存头分层校验已由 `it_save.rs` 覆盖；016/020 需要几何与表达式的黄金/参考实现，022 需要跨注册表的计划缓存刷新入口。
7. **`IT-RAND-007` 的 seed 范围由环境变量给出**：默认 `0..4096`；`scripts/ci.sh test-nightly` 原样传递该变量。

### 下一步（建议顺序）

1. **`IT-RAND` 补强**：003 失败序列前缀减半/单步收缩、004 撤销/重做净效果、005 运行操作混入、008 跨 `baseline/extended/stress` 夹具。
2. **`IT-ROBUST` 剩余**：005 请求号回绕/重复、006 未知枚举 tag、009 错误码文本键与失败路径。
3. **`IT-PERF` 剩余**：规模夹具 `scale(3000, 2000)`、50 000 行表、放置/删除循环、地形预算、10k 消息、1 h 长跑分配趋势。
4. **确定性补强**：`IT-DET-003`（保存后续跑 vs 原地续跑）、`IT-DET-011`（录制/回放）、更多 golden。
5. **校验收尾**：符号图元/颜色、`SceneOp` 局部引用、非有限字面量；随后把 clippy 收紧为 `-D warnings` 并加入 fmt。
6. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器。

## 本轮完成（第 13 轮）：M6 第二部分（扩展夹具、随机/健壮/性能门禁）

### 扩展夹具

- `Fixture::extended()`：在 `baseline` 之上追加内容——避雷器元件定义、64 挂点塔、新地块/`Seed` 地图规格/场景预设、新地图物、三个新符号、新 `Param` 度量与一条统计规则。引擎代码零改动，全部走注册表数据。
- `Fixture::stress()`：在 `baseline` 之上追加高维元件 `element.stress`（128 个固定端口、16 个内部网络、`dim.phases = 64`）与 64 挂点塔 `element.tower.stress`，用于计划编译与装配规模检查。
- `Fixture::alternate_thresholds()`：`baseline` 的电压/频率/负载阈值整体替换，内容哈希重算，用于告警规则数据驱动用例。
- 三个夹具都通过产品同一条启动校验；`extended` 可放置/连线新内容，`stress` 可放置 128 端口元件且绑定有效。

### 产品行为修正：空批命令

- `apply_cmd_batch(&[])` 与 `apply_ops(&[])` 以前被当作空操作并回成功 `Ack`。现在两条路径都在入口返回 `BadRequest`（`cmd_index = 0`），与 main 文档「空 `Cmd`/`Ops` 批 → `BadRequest`」一致；`Sim` 直连路径与协议路径语义相同。

### 新测试

- `tests/it_random.rs`：
  - `IT-RAND-001`：固定 seed 0..63 × 200 步合法形状操作，每步检查绑定有效、每 8 步整体重装对照；debug 下约 6.4 s。
  - `IT-RAND-002`：8 个 seed × 100 步，混入约 10% 越界操作；越界命令必须被拒，后续操作继续保持一致。
  - `IT-RAND-007`：`#[ignore]` 的 4096 seed × 1000 步长跑骨架。
- `tests/it_robust.rs` 5 个：
  - 极端坐标/1 MB 名字/u64::MAX 编号被拒；空批与空 `MakeBundle` 返回 `BadRequest`，空 `SetGroup` 是成功空操作；
  - NaN/Inf 参数在共享编辑路径被 `ParamNotFinite` 拒绝（见差异 4）；
  - 单 tick 灌入 10 000 条 `DocUi` 后跨 tick 消费，不 panic、文档仍正常；
  - `dt = {0, 1e-9, 10, -1, NaN, 0.25, 0, 1}` 交替，`sim_time` 单调不减且有限；
  - `ObjId` 起点设为 `u64::MAX - 2` 后加载示例场景，`New` 以 `IdExhausted` 失败、不留下标签页、不回绕。
- `tests/it_perf.rs` 3 个 `#[ignore]` 探针（本轮均已手动跑通）：
  - `IT-PERF-002`：600× 高流速跑 10 s 墙钟，仿真时间约 6000 s，不按 tick 截断；
  - `IT-PERF-006`：同一 `(ElementDef, dims)` 的 5 个实例只占 1 条计划缓存；
  - `IT-PERF-012`：1 h 仿真后 `sim_time` 对齐、历史 ≤ 600、日志 ≤ 256、不变式通过。
- `Harness::push_render`：编码并排队一条渲染消息、不立即 tick，供消息洪泛类用例使用。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿（402 passed；忽略 8 项：core 4 + perf 3 + random 1）。
- `ccineud-testkit` 现有：it_alarm 6、it_asm 10、it_bind 6、it_boundary 4、it_det 3、it_file 8、it_map 4、it_ops 3、it_perf 0（3 ignored）、it_random 2（1 ignored）、it_registry 7、it_robust 5、it_save 9、it_scenario 3、it_scene 8。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。
- `cargo test -p ccineud-testkit --test it_perf -- --ignored` 三条探针均通过。

### 本轮补出的语义（与文档的差异）

1. **扩展/压力夹具是「baseline 后追加」而不是重新走构造器**：`content::build()` 返回已排序并重映射的 `Registry`，本轮直接在结果上追加符号/定义/地块/地图/预设/规则并重算内容哈希。启动校验与运行时全部通过，但追加的 `ElementDefId` 位于排序后的尾部，不是稳定键顺序；若后续用例依赖 `ElementDefId` 的字典序需要改为在构造器阶段扩展。
2. **stress 的 64 相没有真正展开计划**：`DimDef.default = 64` 与预设 `Dims[64]` 只进入表达式上下文；当前 `plan` 仍只编译显式原语列表，不做按维度的线性展开（第 1 轮已记录的待实现项）。高维夹具因此验证的是 128 端口/16 网络的装配与计划编译，不是维度展开。
3. **64 挂点拆成独立塔定义**：同一元件定义不能同时有电气端口和 `route_ports`（校验第 9 条），所以 stress 用 `element.stress`（电气）＋`element.tower.stress`（结构）两个定义表达文档的「64 相 + 64 挂点」。
4. **NaN/Inf 的线协议路径在 codec 就被拒绝**：`IT-ROBUST-002` 通过 `Sim::apply` 走共享编辑路径断言 `ParamNotFinite`；经 `RenderMsg` 发送非有限浮点时帧解码失败、main 不会回 `Ack`。这是既有 codec 契约（非有限浮点被拒绝），不是本轮新行为。
5. **空批命令改为 `BadRequest`**：以前是成功空操作；`Sim::apply(&[])` 也会返回错误。需要「空操作成功」的调用方应改为不发送消息或发送有内容的批。
6. **IT-RAND-001 的固定 seed 集是 64 个**：debug 下 6.4 s；长跑用例保留 `#[ignore]`，由 nightly 的 `CCINEUD_FUZZ_SEEDS` 驱动（脚本尚未落地）。
7. **IT-PERF 只覆盖 3/12 条**：`scale` 世界、50 000 行表、10 000 次放置/删除、地形预算、10k 消息等需要规模夹具或分配计数，留到后续。
8. **CI 分阶段仍未脚本化**：文档的 `check`/`test-fast`/`test-random`/`test-nightly`/`test-release` 目前只是命令约定，没有仓库内的配置或脚本。

### 下一步（建议顺序）

1. **CI 分阶段**：新增仓库内脚本（`check`、`test-fast`、`test-random`、`test-nightly`、`test-release`），明确 `UPDATE_GOLDEN=1` 的单独提交流程与 `CCINEUD_FUZZ_SEEDS` 的用法。
2. **`IT-REG` 其余负例**：004–011、013–017、019–023（线路/挂点/地接/地图/符号/场景/计划缓存/`RegistryMeta` 子集）。
3. **`IT-RAND` 补强**：003 收缩、004 撤销/重做净效果、005 运行操作、008 跨夹具；`IT-ROBUST` 的 005（请求号回绕）、006（未知枚举）、009（错误码文本键）。
4. **`IT-PERF` 剩余**：规模夹具 `scale(3000, 2000)`、大表、放置/删除循环、地形预算、10k 消息与 1 h 长跑分配趋势。
5. **确定性补强**：`IT-DET-003`（保存后续跑 vs 原地续跑）、`IT-DET-011`（录制/回放）、更多 golden。
6. **既有待办**：存档补强、告警细化、维度驱动计划展开、地图/场景编辑器。

## 本轮完成（第 12 轮）：M6 第一部分（夹具、Trace/golden、确定性门禁）

### 内容夹具

- `Fixture::minimal()`：手算规模的最小注册表，包含两个端口的 `element.minimal`（单电阻、1 个参数、1 个状态槽、1 个端口通用度量）、`element.grounding.minimal`（`WorldGround ↔ Earth` 接地电阻）、`element.tower.minimal`（2 挂点结构元件）、`line.minimal`（8 列导体表）、`prop.minimal`、1 种地块、1 个 `Uniform` 地图规格、1 个场景预设 `preset.minimal`、1 条统计规则。世界可直接装配、推进、保存与重开。
- `Fixture::invalid(rule)`：用同一套构造器逐条违反启动校验 1..=6、8..=11，并且只违反一条：
  - 1 端口绑定到不存在的网络；2 原语表达式引用不存在的参数；3 状态默认值类型不符；4 定义声明不存在的度量；5 占地为空；6 符号下标越界；8 预设指向不存在的地图规格；9 电气元件声明挂点；10 无 `grounding` 标签却含 `Earth` 网络；11 线路定义缺导体表。
  - 7（无跨实例引用）在类型化局部下标下没有可表达的违规，`invalid(7)` 返回合法的 minimal 注册表，测试只覆盖可构造的十条。
- 启动校验补上第 3 条的可行部分（`registry::validate_states`）：`StateType` 与 `StateValue` 变体必须一致，`Real` 默认值必须有限。`Param`/表达式引用越界仍由第 2 条编译检查报告。

### `Trace` 与 golden

- 新增 `ccineud-testkit/src/trace.rs`：
  - 事件：`Msg`（方向、种类、序号、文档）、`File`、`Workspace`、`Ack`、`Delta`、`Table`、`Snapshot`、`DocStatus`、`Alarm`；`Peer` 收到的每条出站消息都会转成事件。
  - 归一化：`tick` 以本次 trace 的第一条事件为 0（同实例重放不依赖绝对 tick）；`DocId`/`FileId`/`ObjId`/请求号按首次出现顺序映射成 `#n`/`f#n`/`o#n`/`r#n`；消息序号按「确定性消息」重新编号，不保留墙上时钟消息造成的空洞。
  - 规范 dump 去除墙上时钟周期驱动的 `Snapshot`/`SimStatus`/`DocStatus`/`Stats`，因为它们在一个固定 tick 脚本里的条数取决于脚本开始时的墙上时间；`events()` 仍保留全部原始事件供调试。
  - `digest()` 是 dump 的 FNV-1a；`assert_same()` 打印首个差异及其上下文。
- golden 助手：`assert_golden(name, dump)` / `golden_path`，文件放在 `ccineud-testkit/tests/golden/<case>.txt`，`UPDATE_GOLDEN=1` 显式重写。首个 golden `det_minimal.txt`（754 行）覆盖 minimal 夹具的加载、放置、连线、状态写入、100 条编辑与关闭。
- `Harness` 新增 `trace()`/`trace_mut()`/`clear_trace()`/`trace_dump()`，每个 tick 把新收到的出站消息写入 trace；新增 `new_with_id_base(fixture, base)`，在 boot 前设置 `Game` 的 `ObjId` 起点。

### 诊断消息修复

- `sync_diagnostics` 以前在诊断列表为空时每次都发一条空 `Diag`（`sent_diag` 中不存在空列表，比较永远不相等）。现在空列表只在加载后与「由非空清空」时各广播一次；关闭/打开失败/取消加载时同步清理 `sent_diag`，避免同一 `DocId` 复用后把上一次的缓存带进新文档。这是本轮确定性测试暴露出的产品缺陷。

### 测试

- `tests/it_registry.rs` 4 个：baseline 构造确定性；十条可构造的违规都进入 `Fatal { ContentInvalid }` 且 `items[].rule` 指向目标规则；minimal 夹具可启动、放置三个对象、接线、绑定有效并推进 30 tick；minimal 世界可另存、关闭、重开。
- `tests/it_det.rs` 3 个：`IT-DET-001` 同实例关闭后重放 100 条命令，`Trace::assert_same` 与 digest 相同；`IT-DET-002` 两个实例（`ObjId` 基数 0 / 10000）归一化轨迹相同；`IT-DET-004` 同一模型两次整体重装对照一致。
- `tests/it_boundary.rs` 4 个静态门禁：testkit 是 dev-only workspace 成员且产品 crate 不依赖它；main/testkit 源码不含 `Rc`/`Arc`/`Cell`/`RefCell`/`UnsafeCell`/`unsafe`；common 不依赖 main/render，lib 不依赖 main/common/render；测试文件名前缀与 `#[test]` 存在性。
- 新增 `tests/golden/det_minimal.txt`。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-core` 172 单元 + 49 集成（另 4 忽略）、`ccineud-lib` 9、`ccineud-main` 27 + 16 + 13、`ccineud-testkit` 6（it_alarm）+ 10（it_asm）+ 6（it_bind）+ 4（it_boundary）+ 3（it_det）+ 8（it_file）+ 4（it_map）+ 3（it_ops）+ 4（it_registry）+ 9（it_save）+ 3（it_scenario）+ 8（it_scene）+ 1 doctest、`ccineud-util` 12。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

### 本轮补出的语义（与文档的差异）

1. **启动校验第 3 条只覆盖默认值**：第 3 条还要求「每个槽位有默认值、被表达式引用的槽位存在」；前者由 `StateSlotDef` 的结构保证，后者的越界引用在表达式编译时按第 2 条报告。当前第 3 条只检查默认值的类型与有限性，`invalid(3)` 用类型不符触发。
2. **第 7 条没有可构造的违规**：`BuildSpec` 只使用本定义内的 `u16` 原语/网络下标，无法表达跨实例引用；`invalid(7)` 因而退化为合法注册表，`IT-REG-002` 只断言 1..=6、8..=11。
3. **minimal 夹具多一个接地元件定义**：文档的 minimal 清单只列 1 个元件定义；为了让两个元件与一条线路组成可求解、可推进的世界，夹具额外提供 `element.grounding.minimal` 作为电位参考，其余内容按清单收缩到 1 份。
4. **minimal 的统计规则读取端口电压**：文档要求 1 个度量、1 条规则；实现用 `PinVoltage` 作为唯一度量并让统计规则聚合它，但 `sim::stats` 只对 `Param`/`State` 来源求值，所以统计值恒为 0。规则的存在性与校验链路已覆盖，数值语义留待需要统计断言时再调整（或加第二个度量）。
5. **Trace 的规范 dump 会丢弃墙上时钟周期消息**：`Snapshot`/`SimStatus`/`DocStatus`/`Stats` 的条数与墙上相位相关，若不丢弃，`IT-DET-001` 的「关闭后重放」无法得到相同 digest。`events()` 仍保留全部事件；只影响 dump/digest/golden。
6. **Trace 的消息序号是重新编号的**：dump 中的 `seq` 是「确定性消息」的连续序号，不是线格式里的原始 `seq`；这样被丢弃的周期消息不会留下空洞，也不依赖进程内的发送计数。
7. **tick 以 trace 首事件为 0**：同一脚本在不同绝对 tick 开始时有相同 dump；跨实例（不同 `ObjId` 基数）也一致。真机上若需要绝对 tick，可直接读 `events()`，但那是调试信息，不参与摘要。
8. **空 `Diag` 的广播点改变**：以前每个批次都发空 `Diag`；现在只在加载后和由非空清空时发一次。渲染端如果依赖「每批都收到空 Diag」需要改为按内容变化处理。
9. **golden 只覆盖一个小世界**：`det_minimal` 是唯一的 golden；文档要求的更多协议形状黄金文件随 `extended`/`stress` 夹具一起留到下一轮。

### 下一步（建议顺序）

1. **夹具补齐**：`Fixture::extended`（避雷器、64 挂点塔、新地块/地图物/符号/度量/规则/预设）与 `Fixture::stress`（64 相、128 端口、16 内部网络），以及 `alternate_thresholds`；补 `IT-REG-012/018/010/011/017`。
2. **M6 用例主体**：`tests/it_random.rs`（固定 64 seed × 200 步、失败收缩）、`tests/it_robust.rs`（极端输入、10k 消息、dt 序列、编号回绕）、`tests/it_perf.rs`（`#[ignore]` 的 12 条规模/长跑用例）。
3. **CI 分阶段**：把 `check`/`test-fast`/`test-random`/`test-nightly`/`test-release` 落成脚本或配置，并让 `UPDATE_GOLDEN=1` 的更新在 review 中单独可见。
4. **确定性补强**：`IT-DET-003`（保存后续跑 vs 原地续跑的 Snapshot 摘要）、`IT-DET-011`（录制/回放）、更多 golden。
5. **既有待办**：`IT-REG` 其余负例与 `IT-PERF/ROBUST` 用例、存档补强、告警细化、地图/场景编辑器。

## 本轮完成（第 11 轮）：启动校验第 4 条（度量与规则）

### 校验内容（`registry::validate_metrics_and_rules`）

- **度量来源**：每个度量引用的单位、程序、聚合内层度量、`ObjectCount`/`Aggregate` 过滤标签都存在；`Derived` 的 `args` 在界内。
- **无环**：`Derived.args` 与 `Aggregate.metric` 组成引用图，用显式栈做三色遍历；回边报 `rule 4`。`ObjectCount` 无引用，不参与。
- **展示规则**：`Param`/`State` 来源的度量一律 `display = false`（对全部注册度量生效，包括未被任何定义引用的孤儿度量）。
- **定义内引用**：`ElementDef.metrics` 里的 `NodeVoltage`/`BranchCurrent`/`CoreColumn`/`Param`/`State` 分别对网络数、原语数、参数数、状态槽数做上界检查；`ObjectCount`/`System`/`Aggregate` 出现在定义度量里直接报错。
- **来源限制**：端口通用度量只能是 `PinVoltage`/`PinCurrent`/`PinConnected`/`AlarmLevel`/`Derived`；系统度量只能是 `System`/`ObjectCount`/`Aggregate`/`Derived`。
- **聚合角色**：`Aggregate` 的内层度量若同时被 `Element` 与 `Line` 定义声明，报「聚合跨角色」；未被任何定义声明时只做存在性检查。
- **规则参数**：`AlarmSubject::System` 的 `args` 必须是系统度量；`Element`/`Line` 对**每个**匹配 `filter` 的定义都必须在 `def.metrics` 里声明；`Pin` 必须是端口通用度量；`ObjectiveRule.args` 必须是系统度量。
- **规则程序**：程序下标在界内；逐指令做栈类型检查（`Push`/`PushInt`/`PushBool`/`Arg`/`Stat`/`Limit`/`ToReal`/`Neg`/算术/`Cmp`/`And`/`Or`/`Not`/`Select`/`Table`/`Agg`）：
  - 规则程序禁止 `Param`/`State`/`Dim`/`Global`（计划指令）并禁止读取越界的 `Arg`/`Stat`/表列；
  - `Limit(VoltagePlus/Minus)` 要求栈上有一个额定电压；
  - 规则程序最终必须恰好留下一个 `bool`，派生度量程序必须恰好留下一个实数；
  - 派生度量程序只允许 `Arg` 作为叶子（`Stat`/`Limit` 也拒绝）。
- **统计规则**：`metric` 存在、`filter` 的标签存在。
- **目标**：程序存在且返回 `bool`，`args` ⊆ 系统度量，`duration` 为有限非负数。

### 夹具修正

- `it_alarm`/`it_scene` 里自建的元素告警规则现在把被 `args` 引用的负荷度量补进所有匹配定义的 `metrics`，并重算 content 哈希；否则新校验会在启动期拒绝这两个夹具。

### 测试

- `ccineud-main` 新增 6 个校验单测：`Param` 度量不可展示、匹配定义必须声明规则参数、规则程序必须返回 bool、派生度量环、`ObjectCount` 只能进系统度量、目标 `duration` 非法。
- 既有测试全部通过；首版内容在更严格的第 4 条下仍然合法。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-core` 172 单元 + 49 集成（另 4 忽略）、`ccineud-lib` 9、`ccineud-main` 27 + 16 + 13、`ccineud-testkit` 6 + 10 + 6 + 8 + 4 + 3 + 9 + 3 + 8 + 1 doctest、`ccineud-util` 12。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

### 本轮补出的语义（与文档的差异）

1. **规则程序允许 `Agg`**：文档只列「Arg/Stat/Limit + 常数/算术/比较/逻辑/表」；`Instr::Agg` 在规则程序里按「压入实数」放行，因为当前编译器不产生它，严格拒绝也不改变任何内容。
2. **派生度量允许 `Agg` 与比较**：文档写「派生度量程序只能使用 `Arg`」；实现把 `Arg` 限定为叶子来源，同时放行常数、算术、比较、逻辑、表与 `Agg`，以匹配现有 `SceneCache` 的求值能力。
3. **栈形状要求唯一终值**：多留值或空栈都报错，取文档「最终栈顶唯一」的字面含义；求值器本身对多余值宽容。
4. **环检测每个回边报一次**：不尝试枚举简单环；一个环通常报一条，多个环各报各的。
5. **聚合跨角色只在「同时被两类定义声明」时报错**：未被任何定义声明时无法判断角色，只做存在性检查。
6. **规则参数求值不检查 filter 是否匹配到任何定义**：空匹配是合法的（规则只是永不触发），校验只覆盖「匹配到的定义必须声明该度量」。
7. **端口/系统度量的来源白名单是首版实现**：`Derived` 两边都放行；`AlarmLevel` 只允许端口（元件/线路定义本身可声明它，系统度量不放）。

### 下一步（建议顺序）

1. **M6 规模与长跑**：`Fixture::minimal/extended/invalid`、`Trace`/golden、`IT-PERF/ROBUST/RAND`、CI 分阶段。
2. **存档补强**：`Trace`/golden、绑定表更多损坏语料、`SaveCorruptor` 完整分层用例。
3. **告警细化**：`IT-ALARM-008/017` 的主体参数与排序断言、`Diag` 的 `params`。
4. **地图/场景编辑器**：`FileKind::Map` 与 `CCMV`（首版明确不做，留作后续）。

## 本轮完成（第 10 轮）：诊断主体映射、隐式欧拉窗口与告警级别度量

### 诊断 → 模型对象映射

- 新增 `sim/subject.rs`：`diagnostic_subjects(model, assembly, diagnostic)` 把 core 的 `ElementId`/`NodeId` 经绑定表反查成 `proto::Subject`：
  - `PartKey::Prim` → 所属元件；`PartKey::LineGroupPart` → 线路组的首成员（组键）；
  - `NodeKey::ElementDefNet` → 所属元件；两个全局节点（`earth`/`ground`）不映射；
  - 未知/越界句柄不猜测，返回空；结果按 `(rank, ObjId)` 排序去重。
- `GameSession::diagnostic_items()` 统一产出 `DiagItem`（severity/code/subjects），`runtime::sync_diagnostics` 改为调用它；`SolverView` 的失败诊断也带主体。
- 求解/结构失败合成的错误级 `Alarm` 现在带同一组主体（`diagnostic_alarm(code, subjects)`，id 由 `(code, subjects)` 计算），因此 `Alarms` 增量能高亮问题对象；`IT-ALARM-009` 的对象映射已接通（core 句柄 → 元件/线路）。

### 隐式欧拉窗口

- core 已提供 `World::set_scheme_window(Scheme::ImplicitEuler, 0.5)`；`apply_ops` 在状态写批成功 `finish_edits` 后请求 0.5 s 窗口（`sim::IMPLICIT_EULER_WINDOW`）。
- 失败被忽略（提交本身成功；窗口只影响数值路径）；暂停时也请求，因为窗口按 core 的 `t` 计时，恢复推进时仍有效。
- 回归：`it_sim_008` 断言状态写后的第一步是 `ImplicitEuler`，0.5 s 后回到 `Trapezoidal`。

### 告警级别度量

- `MetricSource::AlarmLevel`（编码 tag 14）：取主体上的聚合告警级别。
- `sim/scene.rs` 新增 `RowAccess::AlarmLevel { subject }`：抽样时读 `RunState.alarms.level_of(obj)`，有告警时值为 `level + 1`（0 无 / 1 信息 / 2 警告 / 3 错误），无告警为 0；系统主体恒 0。
- 首版内容新增 `metric.alarm.level`（`unit.count`、`display = true`），并在 `content::build()` 末尾给所有电气元件/线路定义与端口通用度量挂上：结构元件与地图物没有告警，不产生行。`content` 哈希随之改变。
- 回归：`it_scene_009` 断言负荷告警时元件行为 2、引脚/线路行为 0，告警清除后回到 0。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-core` 172 单元 + 49 集成（另 4 忽略）、`ccineud-lib` 9、`ccineud-main` 21 + 16 + 13、`ccineud-testkit` 6（it_alarm）+ 10（it_asm）+ 6（it_bind）+ 8（it_file）+ 4（it_map）+ 3（it_ops）+ 9（it_save）+ 3（it_scenario）+ 8（it_scene）+ 1 doctest、`ccineud-util` 12。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

### 本轮补出的语义（与文档的差异）

1. **线路组部件映射到首成员线路**：`PartKey::LineGroupPart` 只有一个组键（成员最小 `Id<Line>`），实现把它映射为该线路的 `ObjId`，不展开到全部成员；诊断高亮因此只落在组的代表线路上。
2. **节点诊断映射到元件而非引脚**：`NodeKey` 只有「元件 + 网络槽」粒度，没有引脚信息，所以节点主体一律映射成元件。
3. **共享同一网络的多个主体会去重**：同一诊断的元素与节点可能映射到同一个 `ObjId`，`subject` 列表按排序去重。
4. **隐式欧拉窗口对每次成功状态写请求**：引擎没有「开关/分接头/投切」的语义分类（`Behavior` 目前只有 `Injection`），实现无法只挑数值突变，于是每次成功提交的状态写批次都请求 0.5 s 窗口。窗口只改变数值路径，不改变结构、时间或确定性；内容与测试的既有断言不受影响。
5. **暂停时也请求窗口**：窗口以 core 的 `t` 计时，暂停期间 `t` 不动；恢复后的前 0.5 s 仍走隐式欧拉，避免「暂停中操作开关、恢复即振铃」。
6. **告警级别度量挂在内容后处理**：`content::build()` 在 `RegistryBuilder::build()` 之后按 metric key 找到该度量，追加到所有电气定义与端口度量并重算 content 哈希。这样不必给每个定义构造器加参数，也不影响结构元件/地图物。
7. **`MetricSource` 新变体改变注册表编码**：tag 14 追加在末尾，旧内容/存档的 content 哈希会不匹配而被拒绝（pre-alpha 策略）；`SCHEMA` 与存档 `version` 未升。
8. **告警级别只聚合对象主体**：`System` 主体的度量恒 0；系统级告警仍通过 `Alarms` 消息进入列表，不进显示表。

### 下一步（建议顺序）

1. **启动校验第 4 条**：度量/规则引用、`Derived`/`Aggregate`/`ObjectCount` 无环、`Param`/`State` 度量必须 `display = false`、规则 `args` 按主体可在对应来源解析、规则程序返回 bool、`ObjectiveRule.duration` 合法。需要同时给测试夹具补上「被规则引用的度量必须出现在匹配定义的 `metrics` 里」。
2. **M6 规模与长跑**：`Fixture::minimal/extended/invalid`、`Trace`/golden、`IT-PERF/ROBUST/RAND`、CI 分阶段。
3. **存档补强**：`Trace`/golden、绑定表更多损坏语料、`SaveCorruptor` 完整分层用例。
4. **告警去重/参数的细化**：`IT-ALARM-008/017` 的排序与徽标断言、告警主体在 `Diag` 的 `params`。

## 本轮完成（第 9 轮）：M5 文件语义收尾与目标清单

### 自动保存（`runtime`）

- `Game` 新增 `autosave_check: BTreeMap<DocId, f64>`：文档加载完成时记一个墙钟时间，之后每 `AUTOSAVE_PERIOD = 300 s` 到期一次。
- `run_autosave` 在 tick 的入站处理之后、存储队列提交之前运行，保证本 tick 到期的那份写入当 tick 提交；顺序是「激活文档优先，其余按 `DocId` 升序」，编码成功即返回，因此**每 tick 最多编码一份**。
- 触发条件：已加载、已绑定文件、`dirty`、`state != CoreInvalid`、无进行中写入、索引里仍有该文件。未命名文档直接跳过。
- `WriteKind::AutoSave`：成功后更新索引 `size`、`saved_epoch`（只覆盖编码时的 `dirty_epoch`）、追加一条 `LogKind::Storage` 日志并发 `Workspace`（脏标记变化），**不发 `FileResult`、不动最近文件**；失败只追加带错误码的 `Storage` 日志，不改变绑定与脏标记，也不打断仿真。
- 编码失败（例如 `EditsPending`）视作本次检查已消耗：记日志，等下一个 5 分钟窗口。成功编码后同样重置检查时间。

### 关闭、退出与索引

- `Close` 在文档有进行中写入时返回 `DocBusy`（保存与丢弃两条路径都拦），避免写完成事件落在已关闭的 `DocId` 上。
- `Quit`（非 `force`）在「任文档仍在 `Loading`、或仍有未完成的读/写/索引写入」时返回 `DocBusy`；有脏文档返回 `DirtyDocuments`；`force` 丢弃修改、清空工作区与自动保存计时并退出，已提交的写由 lib 冲刷。
- `Open` 读到 `Ok(None)`（索引指向缺失数据）时移除该索引条目与最近文件引用（`IT-FILE-013`），再回 `FileNotFound`；若有已加载文档仍绑定该文件则只报错、不删索引。
- `ListFiles` 按内存索引回答，并顺带清掉最近文件里已不在索引中的 id（置 `settings_dirty`）；不从 `Storage::list` 重扫（与文档一致）。

### 目标清单（`Objectives`）

- 新增 `sim/objective.rs`：`ObjectiveCache` 在结构提交时编译全部 `ObjectiveRule`（规则程序 + `args` 的系统度量访问器）；求值时只走编译好的访问器，`Stat(k)` 用现采的统计值，`Limit` 用阈值表。
- `GameSession::refresh_objectives`：
  - 条件为真时按 `sim_time` 记 `RunState.objective_since`；`duration = None` 立即完成，`Some(d)` 需要连续真 `d` 秒；
  - 完成写入 `RunState.objectives`（升序、去重、**只记录不撤销**），`since` 保留用于上报；
  - 只发与上次不同的 `ObjectiveState`（`GameSession.sent_objectives`）；首次调用（加载完成）因此会一次发全部规则；
  - 条件变假时清掉 `since`。
- `RunState.objective_since` 是运行期状态，不进存档；`RunState.objectives` 随存档往返（`store` 原有字段），打开后已完成的目标仍为完成，`since = None`。
- 求值节奏与告警一致：激活文档 10 Hz、其它文档每墙钟秒、编辑/操作/激活/加载完成后立即补一次；`Objectives` 与 `Alarms` 同批下发。
- 首版内容新增两条目标（`stat.load > 0` 的「已接负荷」即时目标，以及连续 1 s 的同条件目标），用于打通 `IT-ALARM-015`；内容哈希随之变化。

### `testkit`

- `Harness`：`tick_many`、`send_file_cmd`、`wait_file_result`、`quit_result`、`objectives`、`fail_storage`/`clear_storage_faults`。
- `Peer`：镜像 `Objectives`（按 code 合并），未知文档仍记错。
- 新用例：
  - `tests/it_file.rs` 8 个：5 分钟窗口自动保存并写回、未命名/`CoreInvalid` 跳过、同文档第二个保存与关闭返回 `DocBusy`、悬空索引被清理、`Loading` 文档阻止非强制退出、每 tick 一份且激活优先、两文档同时保存互不阻塞、自动保存失败只记日志并在下个窗口重试。
  - `tests/it_alarm.rs` 新增 `it_alarm_015`：加载即报全部目标、1 s 目标按时完成、删除负荷不撤销完成、存档往返后仍为完成。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-core` 172 单元 + 49 集成（另 4 忽略）、`ccineud-lib` 9、`ccineud-main` 21 + 16 + 13、`ccineud-testkit` 5（it_alarm）+ 10（it_asm）+ 6（it_bind）+ 8（it_file）+ 4（it_map）+ 3（it_ops）+ 9（it_save）+ 3（it_scenario）+ 6（it_scene）+ 1 doctest、`ccineud-util` 12。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

### 本轮补出的语义（与文档的差异）

1. **自动保存到期后按 tick 复查条件**：文档写「每 5 分钟检查一次」，实现只在「到期且条件满足」时重置计时；条件不满足（未绑定、`CoreInvalid`、有进行中写入等）时保持到期，之后每个 tick 做一次廉价条件检查，条件一满足就写。这样不会在「保存刚完成、文档又变脏」时白等 5 分钟；编码仍受「每 tick 最多一份」限制。
2. **自动保存不动最近文件**：文档的「保存成功后把 `FileId` 移到最近文件队首」按用户发起的保存/另存解释；自动保存不改变用户的最近文件顺序。
3. **自动保存失败写日志的错误码**：`LogEntry.code = Some(ErrorCode)`；成功条目 `code = None`、`subjects` 为空（`Storage` 日志对对象没有主体）。
4. **非强制 `Quit` 的拒绝码**：文档没有为「有 `Loading` 文档 / 有进行中读写」规定错误码，实现统一返回 `DocBusy`（`0x1208`）。
5. **关闭与写入互斥**：文档只规定「同一文档重复保存返回 `DocBusy`」，实现把 `Close`（含 `save = false`）也纳入互斥，避免关闭后还有该 `DocId` 的 `FileResult`。
6. **悬空索引只在 `Open` 时清理**：首版不额外提交 `Storage::list`；`ListFiles` 仅按内存索引回答并清理最近文件。索引里指向缺失数据的条目在第一次 `Open` 时被移除（`IT-FILE-013`）。
7. **目标只支持系统量参数**：文档说 `ObjectiveRule.args` 可用系统汇总量；实现把全部 `args` 按 `Subject::System` 解析（与告警的 `System` 主体一致），没有元素/线路级目标。
8. **目标的 `since` 不随存档**：`RunState.objectives` 只存已完成 code；打开后已完成目标上报 `since = None`，未完成的 `duration` 窗口从打开时刻重新计时。
9. **目标完成不撤销**：条件消失只清运行期的 `since`，`RunState.objectives` 不回退；这是「完成只记录，不强制」的实现。
10. **统计采样重复一次**：目标求值与告警求值各自现采一次统计（`sim::stats::sample`）；规则数量少，先按可读性实现，后续可在同一批里共享。
11. **首版目标规则的数值**：两条目标都判断 `Stat(0) > 0`（负荷参数汇总为正），换个没有负荷的场景时永不完成；内容作者可自行调整。

### 下一步（建议顺序）

1. **M3 剩余**：core 句柄 → 模型对象反查（`Diag`/`Alarms` 主体映射，`IT-ALARM-009`）、告警级别显示度量（`SceneTable` 行）、隐式欧拉窗口（等 core 提供 `set_scheme_window`）。
2. **规则校验**：启动校验第 4 条（度量/规则引用、`Arg/Stat/Limit` 类型与下标）目前尚未实现，目标与告警的非法内容还不会在启动期被拒。
3. **M6 规模与长跑**：`Fixture::minimal/extended/invalid`、`Trace`/golden、`IT-PERF/ROBUST/RAND`、CI 分阶段。
4. **存档补强**：`Trace`/golden、绑定表更多损坏语料、`SaveCorruptor` 完整分层用例。

## 本轮完成（第 8 轮）：M4 存档与文件读写

### 存档编解码（`store`）

- 新增 `ccineud-main/src/store.rs`：
  - 字节流：`CCSV` magic | `version` | `proto` | `schema` | `content` | `WorldModel` | `RunState`（持久段）| `Binding` | `core_len + StateBlob` | `ui_len + ui_blob` | `u64` FNV-1a digest。
  - 分层校验：`check_header` 先验 digest（覆盖它之前的全部字节），再验 magic（`CCMV` → `SaveKindMismatch`、未知 → `SaveCorrupt`）、格式版本（`SaveIncompatible`）、协议版本（`SaveCorrupt`）、schema/content（`SaveIncompatible`）。
  - `WorldModel` 按固定顺序编码：种子、`MapSpec`、`ChunkEdit` 稀疏覆盖（块 → 格 → 地块）、`edit_epoch`、模型版本，再按竞技场类型顺序（元件、线路、地图物、引脚、显示分组）写 `(槽位下标, 载荷)`。打开时用 `Slab::reserve_slots + insert_at` 写回原槽位，模型内句柄无需重映射；`ObjId` 不写，按竞技场顺序 + 槽位升序从 `Game.ids` 重新发号。
  - `RunState` 只写 `start_of_day`/`sim_time`/`speed`/`paused`/`load_level`/`objectives`；`Binding` 写 `world_version`、`earth`/`ground` 与按 `UnitKey` 稳定顺序排列的 `NodeKey`/`PartKey` → core 句柄；core 世界整份 `export_state()` 进 `core_state`，`ui_blob` 原样写。
  - `GameSession::to_bytes`：有待提交编辑时返回 `SaveError::EditsPending`，core 导出失败映射为 `EditsPending`/`CoreInvalid`；`encode_parsed` 与 `reseal` 供打开路径与损坏注入使用。
- `ccineud-util` 的 `Slab` 新增 `reserve_slots`（稀疏竞技场恢复），带单元测试。

### 打开与重建

- `assemble::restore_assembly`：从绑定表重建内存装配。
  - 校验 `Binding.world_version == WorldModel.version`、`earth`/`ground` 存在且不同；
  - 每个元件恰一条单位、单位按 `UnitKey` 升序且不重复；节点集合必须与计划的 `Internal` 网络槽集合一一对应；部件键必须存在于计划 `PartMeta` 或线路组的模式（`Mutual` 三部件 / `Resistive` 每成员一只）且句柄在界内、不重复；
  - 线路组按模型重新识别，绑定表里的组必须与识别结果一致；
  - `pin_nets` 从计划重新推导（端口 + 抽头），不依赖 core 句柄。
- `GameWorld::restore`：`World::restore(core_blob)` 后重建装配、显示表、告警规则与地形缓存；`core.state().t` 与文件 `sim_time` 不一致时以 core 为准并记一条 `StateVersionMismatch` 警告；清除注入器的「无条件刷新」位（见差异）。
- `LoadingJob::open_file` + `provide_bytes`：打开文件按阶段推进（解码 → 恢复/绑定校验 → 完成），每 tick 一份工作并发 `Busy`；失败只关该文档。
- 打开完成发 `WorldFull + Table + RestoreUi + SessionState + SimStatus + Snapshot + Stats`，文档 `dirty_epoch = saved_epoch = 0`。

### 文件命令（运行时）

- `FileCmd::Open`：查内存索引 → 建 `Loading` 标签 → 提交 `Storage::read("file.<id>")`；读完成后先做分层头部校验，失败移除标签并回 `FileResult{Err}`（`FileNotFound`/`SaveCorrupt`/`SaveKindMismatch`/`SaveIncompatible`/存储错误码）。
- `Save`/`SaveAs`/`Close{save:true}`：同步编码 → 提交异步 `file.<id>` 写；完成后更新 `saved_epoch`（只覆盖提交时的 `dirty_epoch`）、更新/插入索引、更新最近文件、回 `FileResult`。`SaveAs` 分配新 `FileId`、成功后改绑定与标题；`Close{save:true}` 写成功后移除标签页。同一文档有进行中写入时返回 `DocBusy`；未命名文档 `UntitledDocument`。
- 写失败保留标签页与脏标记并回存储错误码；`SaveAs` 失败不改变原绑定（新 `FileId` 不回退、不入索引）。
- `DeleteFile`：先改内存索引，再提交 `file.<id>` 删除；`Quit` 语义沿用（脏文档需 `force`）。
- `TerrainRequest`/编辑/仿真等路径不变；打开文件的 `LoadingJob` 与新建共用同一条 `finish_loading`。

### `testkit`

- `Harness`：`save`/`save_as`/`close_doc`/`open_file`/`list_files`/`delete_file`/`rename_file`/`quit`/`active_doc`，以及存储注入 `inject_storage`/`set_file_index`/`seed_file`/`file_bytes`/`storage_bytes`。
- 新用例 `tests/it_save.rs` 9 个：
  - 保存 → 关闭 → 打开 → 再保存逐字节相同；
  - 恢复后继续推进与原地续跑的电学状态一致（时间、相角、频率、步长、步数、节点/支路快照）；
  - 篡改任意字节 → `SaveCorrupt`；
  - magic/version/proto/schema/content 五层各自报对应错误；
  - 损坏绑定表（重新 seal 后）→ `BindingInvalid`；
  - 未命名保存/关闭报 `UntitledDocument`；另存绑定与索引、改名、删除数据字节；
  - `Close{save}` 写盘并关闭，重开能看到编辑；
  - 脏文档阻止 `Quit`、`force` 丢弃退出；
  - 待提交编辑（`CoreInvalid`）阻止保存，修复后可保存。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-core` 172 + 4 忽略、`ccineud-lib` 9、`ccineud-main` 21 + 16 + 13、`ccineud-testkit` 4（it_alarm）+ 10（it_asm）+ 6（it_bind）+ 4（it_map）+ 3（it_ops）+ 3（it_scenario）+ 9（it_save）+ 6（it_scene）+ 1 doctest、`ccineud-util` 12。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

### 本轮补出的语义（与文档的差异）

1. **打开的 `Busy` 只有三档**：`BusyPhase` 只有 `GenerateWorld/Assemble/Load`，文档的打开流程写了 Header/WorldModel/Restore/BindCheck 四段；实现把四段合成三档（解码含头部校验 0.5 → core 恢复与绑定校验 0.9 → 完成 1.0），`progress` 单调不减、阶段只前进。
2. **digest 用 64 位 FNV-1a**：文档只写「digest 覆盖它之前的全部字节」，未规定宽度；与内容哈希用同一算法便于实现与测试。
3. **写请求在 tick 内排队**：文件命令处理时编码并放进写队列，step 里统一提交给 `Storage`；`FileResult` 在该写的完成事件到达时发出（不早于提交的下一 tick）。索引回写沿用 `files_dirty` 的下一 tick 提交。
4. **`Save` 也更新索引 size**：索引条目的 `size` 在保存成功后按实际字节更新；内容不变时不改索引。
5. **`SaveAs` 先分配 `FileId` 再写**：写失败时该 id 已被消耗（单调、不复用）但不进索引，重启后索引 `next` 从已写入的索引恢复，因此失败不会留下悬空条目。
6. **`DeleteFile` 先改索引再删数据**：与文档的崩溃顺序一致；删除完成事件不产生 `FileResult`（`FileResult` 在改索引后立即回）。
7. **打开失败在读到字节之前关闭**：读完成时文档已被关闭则直接丢弃该完成事件（关闭 `Loading` 文档时已回 `FileResult`）。
8. **注入器的「无条件刷新」位不进文件**：恢复时清零；这样恢复后的刷新判定只依赖 core 状态、模型与 `sim_time`。代价是「编辑后立刻保存、再打开」与「原地继续」在注入刷新时机上可能差一拍（尚未有回归用例覆盖该角落）。
9. **core 的 `refactorizations` 计数器会让恢复后的 `StateBlob` 字节不同**：恢复世界第一次推进时要重新分解一次，计数器 +1，而电学状态（`t`/`phi`/`omega`/`dt`/步数/节点与支路快照）逐位相同。文档要求「续跑逐位相同」，当前 core 存档不覆盖数值缓存，main 侧先按「分节 + 电学状态」断言；把缓存也纳入 core 存档是后续 core 架构项。
10. **文件索引不做孤儿清理**：`ListFiles` 只回内存索引；索引里指向缺失数据的条目在 `Open` 时返回 `FileNotFound`（自动清理留到修复索引扩展）。
11. **自动保存、`DocBusy` 的写完成顺序展示、退出时冲刷尚未接入**：属于 M5；当前 `Quit` 只检查脏文档。
12. **地图文件（`CCMV`）与场景编辑器仍未实现**：`ListFiles` 可列出，`Open` 对 `FileKind::Map` 返回 `EditorUnavailable`。

### 下一步（建议顺序）

1. **M5 文件与多文档**：自动保存（每文档 5 分钟检查、每 tick 最多一份、激活优先）、`DocBusy` 与写完成顺序的完整语义、退出时的待写冲刷、`ListFiles` 清理失效条目、日志的存储事件。
2. **M3 剩余**：目标规则与 `Objectives`、`RunState.stats` 缓存、core 句柄 → 模型对象反查（诊断主体映射）、告警级别显示度量、隐式欧拉窗口。
3. **存档补强**：绑定表与布局的更多损坏语料、`IT-BIND-012` 的对账断言、`SaveCorruptor` 的完整分层用例、`Trace`/golden。
4. **M6 规模与长跑**：`Fixture::minimal/extended/invalid`、`IT-PERF/ROBUST/RAND` 长跑、CI 分阶段。

## 本轮完成（第 7 轮）：M3 收尾（告警、历史、日志、地形缓存）

### 告警与诊断

- 新增 `sim/alarm.rs`：
  - `AlarmCache` 在结构提交（`rebuild_scene`）与建世界时编译全部 `AlarmRule`：解析每个规则的主体集合（`System`／`Element`／`Line`／`Pin`）与每个 `Arg(k)` 的取值访问器；采样时只走编译好的访问器。
  - `AccessContext`（`sim/scene.rs`）统一「主体 + 度量 → 访问器」的解析，支持 `NodeVoltage`、`PinVoltage/Current/Connected`、`LineVoltage/Current`、`BranchCurrent`、`CoreColumn`、`Param`、`State`、`ObjectCount`、`System`，以及本轮补上的 `Derived` 与 `Aggregate`（`RowAccess` 新增两个变体，聚合在元素上按标签过滤）。
  - 规则程序用现有 `prim::program::eval`；`Arg/Stat/Limit` 全部接通。`Stat(k)` 在每次求值时现算统计规则值。
  - 稳定 id = FNV-1a(`code`, 排序后的主体集合)；`AlarmTable` 保留持续告警的 `since`，条件消失即删；`GroupBy::ElementDef` 聚合成一条告警，`params = [计数]`。
  - 求解失败 / 结构失败额外合成一条错误级告警（code 取第一条错误诊断的 core 码），诊断清空后消失。
- `RunState.alarms` 保存当前告警、按主体的最高级别与已下发集合；`Alarms { add, update, remove }` 按文档下发。
- 诊断：`EditCtx` 现在把 `finish_edits`/装配失败的 `Diagnostics` 写进 `Simulator.diagnostics`；`Game` 在 `Diag` 内容变化时发 `Diag`（恢复时发空表）。`DocStatus.alarms` 取当前告警数。
- 求值节奏：激活文档随 10 Hz 快照求值；全部已加载文档每墙钟秒随 `DocStatus` 求值一次；激活、编辑批、操作批之后立即求值并补发增量。

### 历史与日志

- 新增 `sim/history.rs`（`HistoryRing`，容量 600 个样本 = 10 分钟）：每 10 个仿真刻（1 s 仿真）在成功推进后采一个 `StatRule` 样本；`RequestHistory` 按 `(from_sim, to_sim)` 过滤后回 `History`（已排序）。
- 新增 `sim/log.rs`（`LogRing`，容量 256）：成功编辑批（`Edit`）、操作批（`Op`）、告警增删（`Alarm`）追加条目；`Game` 每 tick 把待发条目合并成一条 `Log`。打开/新建文档从空日志开始。

### 地形缓存

- 新增 `model/map.rs`：`TerrainCache`（`LoadedChunk { terrain, edit_epoch, last_used, last_requested }`、`pending` 队列、`focus`、最近请求的加载集、tick 计数）。
  - `TerrainRequest` 记录请求并把「可见块 + 焦点 1 块余量」按 `(Chebyshev(focus), cy, cx)` 入队；已加载且 `edit_epoch` 相符的块立即按本次 `req` 重发。
  - 每 tick 在仿真之后为**激活文档**生成至多 `LOAD_BUDGET = 2` 块并回 `Terrain`（`req` 回显请求号）；焦点余量的非请求块用同一次 `req` 推送。
  - 卸载：不在最近加载集且连续 `UNLOAD_DELAY = 300` tick 未请求的块移除；超过 `CACHE_BUDGET = 4096` 时按 `last_used` 淘汰。缓存按 `(seed, map_hash)` 失效（`map_hash` 是 `MapSpec` 编码后的 FNV-1a）。
  - `SetMapEdit` 走 `terrain_edited`：按新覆盖立即重生成受影响块、写入缓存并以 `req = 0` 推送。
  - `TerrainCache::generate` 统一「生成 + 覆盖」；重载同一块与卸载前逐位相同（有回归用例）。
- `GameWorld.terrain` 持有缓存；`WorldFull` 重同步不要求重建（`set_world` 对同一 `(seed, map_hash)` 是空操作）。

### 场景表

- 元件/线路/端口/系统行统一经 `AccessContext` 解析；`Derived`（程序 + 参数）与 `Aggregate`（标签过滤 + 聚合）不再写 0。
- 旧的行内解析函数（`element_metric_access`/`line_metric_access`）删除，避免两套解析分叉。

### `testkit`

- `Sim`：`alarms()`、`history(range)`、`terrain()`、`force_solver_failure()`、`set_solver_config(SolverConfigPatch)`。
- `Harness`：`history(doc, range)`、`alarms(doc)`、`diag(doc)`、`logs(doc)`、`terrain_request(doc, focus, visible) -> (req, [(req, chunk)])`、`terrain_events()`。
- `Peer`：`Alarms` 增量对账（add 不得重复、update/remove 必须存在）、`Diag`/`Log`/`History`/`Terrain` 落镜像；`Terrain` 校验 1024 格；`DocStatus.alarms` 必须等于已知告警数。
- 新用例：`tests/it_alarm.rs` 4 个（分组告警与 id 稳定、编辑日志、强制求解失败与编辑后恢复、历史节奏）、`tests/it_map.rs` 4 个（请求去重与 `req` 回显、缓存重发、卸载后逐位重载、铺地重生成）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-core` 172 + 4 个忽略项、`ccineud-lib` 9、`ccineud-main` 21 + 16 + 13、`ccineud-testkit` 4（it_alarm）+ 10（it_asm）+ 6（it_bind）+ 4（it_map）+ 3（it_ops）+ 3（it_scenario）+ 6（it_scene）+ 1 doctest、`ccineud-util` 11。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

### 本轮补出的语义（与文档的差异）

1. **`GroupBy::ElementDef` 告警的 `params` 是 `[计数]`**：文档只说 `params` 是数字参数；按 `INV-SCENE-07` 的「未取电 N 户」把触发主体数写进 `params[0]`。
2. **诊断告警主体暂为空**：core 诊断的句柄还没有 core → 模型的反查表，`Alarms` 里合成的错误告警 `subjects` 为空（`IT-ALARM-009` 的对象映射留待反查表）。`Diag` 消息同样只带 code/severity。
3. **告警求值频率**：除激活文档的 10 Hz 外，其它已加载文档每墙钟秒求值一次（随 `DocStatus`），并额外在编辑/操作/激活后求值；这比文档「按文档、有变化时」更保守，但保证告警计数与 `DocStatus.alarms` 一致。
4. **历史容量固定 600**：文档写「容量来自内容/配置」，当前内容没有该字段，先在 main 用常量；`RunState.stats` 缓存（最近一次汇总）仍未建，`Stats` 由 `sample_stats` 现算。
5. **目标（`ObjectiveRule`）未接入**：首版内容 `objectives` 为空；`Objectives` 消息仍未发。
6. **`SceneCache` 的 `Aggregate` 只聚合元素**：首版内容没有线路/系统聚合度量；帧内 `Aggregate` 在构建期按标签过滤元素并逐个解析。
7. **地形缓存的 `map_hash` 由 `MapSpec` 的 `Encode` 字节做 FNV-1a**：文档只要求「规范化哈希」，没有规定算法；同一 `(seed, map_hash)` 保留缓存，换图清空。
8. **`SetMapEdit` 的 `Terrain` 即时重生成不受每 tick 2 块预算限制**：文档说「块已加载时直接改受影响格子并回发」，实现按新覆盖整块重生成并写回缓存（单块成本与一次请求相同）。
9. **`Terrain` 的请求去重**：同一请求里重复的块只处理一次；焦点余量块用同一 `req` 额外推送（文档允许）。
10. **日志条目还没有存档/存储事件**：`LogKind::Storage`/`Session` 的写入点留到文件里程碑；打开文件时日志为空已满足「运行期日志清空」。

### 下一步（建议顺序）

1. **M4 存档**：`store` 二进制（magic/version/proto/schema/content + `WorldModel` + `RunState` 持久段 + `Binding` + core `StateBlob` + UI blob + digest）、打开分阶段校验、绑定表对账；`Open`/`Save`/`SaveAs` 替换临时 `BadRequest`。
2. **M5 文件与多文档**：`file.<id>` 写入/删除、自动保存、关闭/退出语义、`DocStatus` 每秒汇总、日志的存储事件。
3. **M3 剩余**：目标规则与 `Objectives`、`RunState.stats` 缓存、core 句柄 → 模型对象反查（诊断告警主体、`IT-ALARM-009`）、告警级别显示度量、隐式欧拉窗口。
4. **M6 规模与长跑**：`Fixture::minimal/extended/invalid`、`Trace`/golden、`IT-PERF/ROBUST/RAND` 长跑、CI 分阶段。

## 本轮完成（第 6 轮）：M3 仿真、显示表与统计

### 仿真时钟与推进

- 新增 `sim` 模块：`timing`（并入 `sim/mod.rs`）、`inject`、`scene`、`stats`。
- `GameSession::advance_wall(dt)`：`dt` 先规范化（负值/`NaN` → 0，超过 `MAX_TICK_DT = 0.25` 截断），累加进 `RunState.wall_acc`（秒）；应跑刻数 `n = floor(wall_acc × steps_per_second)`，余数 `wall_acc -= n / steps_per_second`；`n` 整份跑完、不按耗时截断。
- `steps_per_second`：0 → 0、1 → 10、10 → 100、60 → 600、600 → 6000。
- `advance_sim(sim_secs)` 是 testkit 直连入口：不读墙钟、不改流速与暂停，按 `floor(sim_secs / 0.1)` 跑；与主循环共用 `advance_one_step`。
- `SolverState::Failed` 与 `CoreInvalid` 都停止推进（时间冻结）；成功的编辑/操作批之后自动 `retry_advance()` 一次。`speed = 0` 与 `paused` 同样不推进、不累计墙钟。
- `achieved_speed` 用 1 秒墙钟窗口统计（窗口内完成的仿真秒 / 墙钟秒）。
- 每刻先刷新注入再 `core.advance_for(0.1)`；`sim_time` 只在成功刻后 +0.1。失败时保存 core 诊断到 `Simulator.diagnostics`，`SimStatus` 的诊断码取第一条错误诊断。

### 负荷注入

- `GameSession::advance_one_step` 每步调用 `refresh_injections`：
  - 遍历带 `Behavior::Injection` 的元件，评估 `p`/`q` 表达式（读 `load_level`）；
  - `S_k = (P + jQ)/n`（`n` = 该元件的注入原语数，因此内容里的 p/q 按元件总量解释）；
  - 由最近接受步的节点峰值复相量算 `I_k = −2·conj(S_k)/conj(U_k)`，写成 `current_source(None, Some(Complex(Const(re), Const(im))))`，不写单值 `Const`；
  - 复发条件：每 5 s（`floor(sim_time/0.1) % 50 == 0`）、编辑/操作提交后强制、或与现存源值差超过 0.5%；判定只读 core 状态、模型与 `sim_time`；
  - 预算每 tick 256 次 `modify_element`，按元件的槽位升序与计划中的原语顺序轮转；预算耗尽的本 tick 其余源顺延到下一 tick。
  - 电压保护需要在元件参数里找到 `param.nominal_kv`；首版负荷定义没有这个参数，因此负荷的 `|U| < 0.05 U_N` 保护目前不生效（接地/开关等有该参数，但没有注入行为）。
- 注入写完后调用一次 `finish_edits`；失败按 `CoreInvalid` 处理。

### 显示表与快照

- `SceneCache`（`Simulator.scene`）持有 `proto::SceneTable` + 与行对齐的 `RowAccess`：
  - 元件定义 `display = true` 的度量 × 实例；端口/抽头通用度量 × 端口；线路定义度量；系统度量；
  - 行按 `(主体类别, 主体编号, MetricId, idx)` 升序，`System` 排在对象之前；同一模型两次建表逐项相同。
- 已实现访问器：`NodeVoltage`/`PinVoltage`（RMS/偏差/相角）、`PinCurrent`、`PinConnected`、`LineVoltage`、`LineCurrent`、`BranchCurrent`、`CoreColumn`、`Param`、`State`、`ObjectCount`、`System`。
- 交流量按峰值复相量换算：`U_rms = |U|/√2`、`I_rms = |I|/√2`；相角为 `atan2(im, re)` 的度；非有限值写 0。
- 线路电流按线路组解析：`Mutual` 组取串联网络端口 `k` 的组电流，`Resistive` 组取成员电阻支路电流；方向按规范端与成员 `a`/`b` 的关系取符号。
- `PinCurrent` 是流入引脚的电流：规范 `from` 端取 `−I`、`to` 端取 `+I`，同一引脚上多条线路求和。
- 系统量：频率 = `core.state().omega / TAU`；总负荷 = 带 `load` 标签的元件 `param.p_kw × load_level × 1000`（W）；总发电 = 带 `generator` 标签元件固定端口的有功之和（`½Re(U·conj(I))`，取负）；总损耗 = 总发电 − 总负荷。
- `Derived`/`Aggregate` 行保留但值暂为 0（规则求值轮补齐）。
- 表在结构提交、`compact()` 后重建；状态写入若跨过结构谓词（`topo_epoch` 变化）也重建。版本号从 1 起单调递增。
- 快照由激活文档按墙钟 ≥ 100 ms 采样；结构提交、激活、打开完成与重同步立即补发。`Snapshot.table_version` 取当前表版本，值缓冲与行数一一对齐。

### 统计与消息

- `sim::stats::sample`：按 `RuleSet.stats` 对匹配元件求度量聚合（首版内容只有负荷 `Param(0)` 汇总），同时输出 `SandboxCounts`（元件数、线路数、总长、负荷数、户数）。
- `Game::step` 每 tick：先加载、编辑、再按 `DocId` 升序推进所有已加载文档；之后给激活文档采样，并每墙钟秒发 `DocStatus`（每个已加载文档）、`SimStatus`/`Stats`（激活文档）。
- 打开完成：`WorldFull + Table + SessionState + SimStatus + Snapshot + Stats + FileResult`；激活文档：立即补 `SimStatus`/`Stats`/`Snapshot`；`RequestResync` 回 `WorldFull + Table + Snapshot`。

### `testkit`

- `Sim::advance(sim_secs)`、`table()`、`sample()`、`stats()`、`core()`。
- `Peer` 增加表与快照校验：表版本必须单调、表行主体必须在当前镜像、快照必须先有表、`values.len()` 必须等于表行数、`table_version` 必须匹配；另记录 `Stats`/`DocStatus`/快照计数。
- 新测试：`tests/it_ops.rs` 3 个（示例电网推进/采样、流速与暂停、`dt` 截断）；`tests/it_scene.rs` 6 个（行集合、表确定性、状态写入不改表、结构提交发新表与新快照、注入源为复波形、退化 `dt` 不推进）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-core` 172、`ccineud-lib` 9、`ccineud-main` 21 + 16 + 13、`ccineud-testkit` 10 + 6 + 6 + 3 + 3 + 1 doctest、`ccineud-util` 11。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

### 文档不一致与实现取舍（本轮）

1. **表版本在改名/移动等非结构模型改动后也前进**：文档说「结构变化且 `finish_edits` 成功后」重建；实现只要 `apply_cmd_batch` 有模型改动就重建，避免漏掉会改变布局的编辑。状态写入仍保持表版本不变；若状态写入跨过结构谓词（`topo_epoch` 变化）则重建。
2. **元件级 `PinVoltage`/`PinCurrent` 取第一个固定端口**：`ElementDef.metrics` 里的 `PinVoltage`/`PinCurrent` 没有「元件主体如何归约多端口」的规则；首版内容（母线、断路器）用它表示单线图代表相，所以取 `ports[0]`。端口/抽头另有逐引脚的通用度量行。
3. **`System::TotalLoad` 用模型参数而不是规则聚合**：内容给系统度量声明 `System` 源，但没有对应的 `Aggregate` 度量；实现按 `load` 标签 + `param.p_kw × load_level × 1000` 计算。`TotalGeneration` 用发电机固定端口的电气有功（不是机械功率 `p_m`，后者在内容里是占位量级）。
4. **注入预算按 tick 累计但按 step 执行**：文档写「每 tick 最多 256 次」；实现把 256 的预算跨该 tick 内的所有仿真刻累计，因此 10 Hz 下单刻仍可能用满 256、整 tick 不会超。
5. **注入的 P/Q 按元件总量解释**：文档公式 `S_k = (P + jQ)/n`；实现把 `Behavior::Injection` 的表达式结果当元件总量并除以注入原语数。这样内容里 `p_kw` 参数与统计口径一致。
6. **发电机初速为 0**：core 的 `Generator` 接口未知量 `Ω` 默认零，而 main 的 `Config.init` 首版为空；示例电网推进后频率从 0 缓慢爬升（`SimStatus`/频率行因此是低值）。这需要 core 侧提供发电机初速的构建期入口或 main 在装配后写初值，本轮未改 core。
7. **`Failed` 期间不推进**：失败后时间冻结，只有成功编辑/操作批触发的 `retry_advance` 会再试；`Sim::advance` 在 `Failed` 时也返回 0 刻。
8. **`force_solver_failure`/`set_solver_config` 未实现**：`TestOverrides` 仍只有 `skip_commit`/`reject_commit`；`IT-OPS-018/019` 的注入路径留到下一轮。
9. **告警、历史与地形缓存未接**：`DocStatus.alarms` 恒为 0，`RequestHistory` 回空样本，`Alarms`/`History` 消息未发；`TerrainRequest` 仍即时同步生成，没有 `TerrainCache` 的队列/预算/卸载。

### 下一步（建议顺序）

1. **M3 收尾**：告警表与规则求值（`Arg`/`Stat`/`Limit`）、`Alarms`/`Diag`/`Log` 消息、历史环与 `RequestHistory`、`TerrainCache`（焦点队列、每 tick 2 块预算、卸载迟滞）、`force_solver_failure`/`set_solver_config` 与 `IT-OPS-018/019`。
2. **M4 存档**：`store` 二进制、打开分阶段校验、绑定表对账；`Open`/`Save` 替换临时 `BadRequest`。
3. **M5 文件与多文档**：`file.<id>` 写入/删除、自动保存、关闭/退出语义、`DocStatus` 汇总。
4. **M6 规模与长跑**：夹具扩展、`Trace`/golden、随机长跑、CI 分阶段。

## 本轮完成（第 5 轮）：M2 收尾

### 提交注入与 `CoreInvalid` / 待提交路径

- `GameSession` 增加 `testkit` 门控的 `TestOverrides { skip_commit, reject_commit }`；`EditCtx` 在批末读取并清除（一次性）：
  - `force_core_invalid(true)`：本批跳过 `finish_edits` 并把求解器置 `CoreInvalid`；模型与 core 网表都保留编辑，`export_state` 处于 `EditsPending`；`SessionState` 随之下发 `CoreInvalid`。
  - `set_pending_edit(true)`：本批只写模型与网表、跳过 `finish_edits`；求解器保持 `Ok`，core `state().edits_pending == true`；下一次正常提交一并完成。
  - 两者都在下一批自动清除；`compact()` 在有待提交编辑时返回 `EditsPending`。
- 协议测试 `it_ops_020`：拒绝批的 `Ack` 仍成功（编辑本身合法），文档状态 `CoreInvalid`、core 编辑待提交；下一次成功编辑清状态、`Binding` 有效、增量等价。
- `it_ops_021`：待提交批后 `edits_pending` 为真、`Ok`；下一次提交完成全部编辑。

### 空洞整理（`compact` / `Remap`）

- `assemble::remap(&mut Assembly, &Remap)`：按 `Remap` 重写 `Binding.earth/ground`、每个单位的节点与部件句柄，以及 `Assembly.nodes` 索引。
- `GameSession::compact()`：有待提交编辑时拒绝；否则 `World::compact()` 后重写装配映射。模型 id 与消息不受影响。
- `GameSession::maybe_compact()`：暂停、无待提交编辑、节点或元件空洞比例 > 1/4 时整理；`Game::step` 每 tick 对暂停文档调用一次。
- `it_bind_007`：放 8 删 4 → 暂停 → tick 后节点/元件槽位无空洞、绑定有效、增量等价；第二次整理是空操作；有待提交编辑时 `compact()` 返回 `EditsPending`。

### 绑定负例与重建语义

- `it_bind_006`：逐项篡改并断言报告类别——部件句柄越界（`asm.part`）、重复单位（`bind.unit`）、缺少元件单位（`bind.unit`）、无对应识别结果的线路组单位（`bind.group`）、地球与接地网共用节点（`asm.global`）；节点句柄越界与 `world_version` 不一致由 `it_bind_002` 覆盖。
- `it_bind_009`：移动端点元件重建元件单位与线路组、重连端子后，线路组的 `PartKey` 不变（`Series`/`CapFrom`/`CapTo` 或 `Resistor(k)`），绑定有效且增量与整体重装等价；移动幅度控制在 `mutual_min_km` 以下以避免模式翻转（翻转时按结构脏重建，`PartKey` 会变，这是预期）。
- `it_line_032`：1000 组随机参数（`n = 1..=8`、`kx ∈ [0,1)`、`kc` 在正定范围内、随机单位阻抗与长度）验证：
  - `r_k = max(r0·ℓ, 1e-6)`；
  - `L = (1-k_x) D_L + k_x√D_L 11ᵀ√D_L`、`C = (1-k_c) D_C − k_c√D_C 11ᵀ√D_C` 逐元素一致（组的 `k` 取成员最小值）；
  - `L` 对称正定；`C` 对称正定（见下方差异 3 的取值范围）。

### 文档不一致（记录，不改文档）

1. **文档的 `C` 正定性结论只在 `k_c < 1/(n+1)` 时成立**：按文档公式 `C = (1-k_c)D_C − k_c√D_C 11ᵀ√D_C`，特征值为 `(1-k_c)`（正交补）与 `1-k_c-k_c·n`（全 1 方向），所以 `n ≥ 2` 且 `k_c ≥ 1/(n+1)` 时不再是正定矩阵；实现严格按文档公式（内容里 `k_c = 0`，示例与首版内容不受影响），性质测试把 `k_c` 限制在 `[0, 1/(n+1))` 并单独记录。
2. **`Sim` 的 `advance`/`force_solver_failure`/`set_solver_config` 仍未实现**：属于 M3 仿真轮；本轮只补了提交注入与整理。
3. **绑定校验的 `world_version` 同步**：拒绝批与状态写入批都同步 `Binding.world_version`（`IT-BIND-005`），待提交批也同步。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-core` 221（另 3 忽略）、`ccineud-lib` 9、`ccineud-main` 21 + 16 + 13、`ccineud-testkit` 10（it_asm）+ 3（it_scenario）+ 6（it_bind）+ 1 doctest、`ccineud-util` 11。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

## 本轮完成（第 4 轮）

### 协议修正：`WorldFull` 携带对象编号（`PROTO` 1 → 2）

- 首版 `proto` 的 `ElementWire`/`LineWire`/`PropWire`/`PinWire`/`BundleWire` 没有对象编号字段，渲染端拿到 `WorldFull` 后无法把线格式对象对回 `ObjId`，与「出站消息一律用 `ObjId` 指代对象」相矛盾。
- 五个线格式结构都加了首个字段 `obj: ObjId`，编解码同步；`wire` 模块的转换函数改为显式接收对象编号；`WorldFull`、`WorldDelta` 的 payload 与 `Ack.created` 因此都能被对端按编号索引。
- 按文档「加字段升 proto」，`PROTO` 从 1 升到 2；仓库里唯一的使用方（main、lib、testkit）同时更新。

### 内容修正：同步发电机的 − 端子

- 新加的装配端子不变式发现：核心 `Generator` 有每相两个端子（`2k` 相、`2k+1` 回流），而内容只声明了「三相 + 中性点」四个网络，导致回流端子悬空（core 允许未连接端子，但电气上错误）。
- 内容改为 `[phase, neutral]` 成对展开（每相回流都接共用中性点网络），示例场景的装配端子检查随之为绿。

### `ccineud-main`：`testkit` feature

- 只读派生报告（`src/testkit.rs`，`cfg(feature = "testkit")`）：
  - `GameSession::model()`/`core()`：原始借用，只用于整体对照。
  - `assembly_summary()`：`UnitRef`（元件/线路组）、`NodeRef`（地球/接地网/元件网络）、`PartRef`（原语/线路组部件）、引脚 → 网络键、组（键/成员/长度/模式），全部按 `ObjId` 与局部编号输出，不把 core 句柄带进产品 API。
  - `binding_report()`：版本同步、两个全局节点、`earth` 偏好参考、单位唯一与完整（每个元件一条，每个识别组一条）、节点唯一/有效/归属/与计划 `Internal` 槽一致、部件唯一/有效/归属/与计划原语一致、每个部件端子已连接、元件端子按计划网络槽、线路组端子按模型端引脚重算；返回 `valid` 与逐条 `BindingProblem`。
  - `rebuild_and_compare()`：在全新 `core::World` 里整体重装，与当前增量装配做规范形比较（节点键、部件归属、部件数值 Debug、端子列表、组键/成员/模式/长度位模式、偏好参考），返回 `AssemblyEquivalence { equal, differences }`，不修改任何一方。
  - `Game::debug_summary()`：全局模式、content/schema、编号高水位、活动文档与每文档状态、模型版本、竞技场计数、`topo_epoch`、`edits_pending`、求解器、仿真时间/流速、绑定版本、计划缓存条数、撤销深度与内存。
  - `Game::set_next_obj(base)`：只在 `Boot`/空工作区合法，其余返回 `InvalidTransition`。
  - `Game::registry_validation()`：对当前注册表重跑启动校验（内容扩展用例用）。

### 新 crate：`ccineud-testkit`（dev-only，`publish = false`）

- workspace 新成员，依赖 `ccineud-main`（`testkit`）、`ccineud-common`（`content`）、`ccineud-core`、`ccineud-util`、`ccineud-lib`（`headless`）；产品 crate 不依赖它。
- `Fixture`：`baseline()`（首版内容包），给出 `FixtureView`（名称 + `RegistryMeta` 的 schema/content/view）；夹具不做语义校验，校验仍由 `Game` 启动时统一执行。
- `Peer`：检查型假渲染端——编码入站、解码出站、序号连续性、空工作区不发世界消息、`WorldFull` 重建镜像、`WorldDelta` 只接受「当前 + 1」并逐条应用 Add/Update/Remove、`Busy` 进度单调、未知文档/未知对象立即记错、`Ack`/`FileResult` 按请求号对账；保存消息日志与增量日志。
- `Harness`：`boot`/`new_file`/`activate`/`cmd`/`ops`/`tick`/`tick_dt`/`session`/`session_mut`/`sim`/`registry`/`peer`/`debug`/`objects`/`doc_state`/`loading_phase`/`assert_invariants`；虚拟时钟只经 `Headless::set_clock` 注入；每个 tick 取定入站、投递出站，测试看不到本 tick 发出的消息。
- `Sim`：`apply`（与 step 共用同一条命令应用函数）、`assembly`、`binding`、`rebuild_and_compare`、`world`。
- `Oracle`：`INV-MODEL-01/03/04/05/06` 的主体与绑定报告；`assert_session_invariants` 对每个已加载文档运行。
- `Rng`：splitmix64（`next_u64`/`below`/`range`/`pick`），不引入第三方随机库。
- `Scenario`：每条构造方法 = 一条命令/运行操作，走协议路径并断言 `Ack` 成功；`element`/`structure`/`prop`/`line`（按元件 + 端口定位引脚）/`tap`/`state`/`group`/`undo`/`redo`。
- 测试：`tests/it_asm.rs` 10 个（示例场景两全局节点与绑定、短线路组 `Resistive` 与其电阻阻值公式、长线路组 `Mutual` 与其 `L`/`C` 矩阵逐元素公式（`L = diag(x0·ℓ/ω)`、`C = diag(c0·ℓ/2)`、对称）、结构元件空单位、单元件重建不动其它单位句柄、拆组与撤销合并、脚本化增量等价（放置/连线/移动/改路由/改参数/删线/撤销/立塔/移塔/删塔）、绑定版本同步、篡改绑定被报告）；`tests/it_scenario.rs` 3 个（Scenario 协议路径冒烟、4 个种子 × 24 步随机编辑序列每步等价与不变式、拒绝的编辑不破坏装配）。
- 本轮覆盖的用例：`IT-ASM-001..011/014..017` 的主要断言（含 `Mutual`/`Resistive` 矩阵与阻值的逐元素黄金值）、`IT-BIND-001..005/011` 的主要断言、`IT-RAND` 的种子式骨架；`IT-ASM-008` 的随机化版本已接入（固定种子可复现）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-core` 221（另 3 忽略）、`ccineud-lib` 9、`ccineud-main` 21 + 16 + 13、`ccineud-testkit` 10 + 3 + 1 doctest、`ccineud-util` 11。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

### 本轮补出的语义（与文档的差异）

1. **`WorldFull` 的线格式对象带 `obj`**：文档字段表只写「字段一一对应、引用换成 `ObjId`」，没有显式列对象自身的编号；实现把它补成每个线格式结构的第一个字段，并升 `PROTO`。
2. **`GameSession::apply_cmd_batch` 是产品公开方法**：主循环 `Game::step` 与 `Sim` 共用它，所以没有像文档那样用 `testkit` 门控；`testkit` 只增加报告、原始借用与编号起点。
3. **`Fixture` 的 `meta` 是 testkit 自己的 `RegistryMetaView`**：`proto` 里没有独立的 `RegistryMeta` 结构（只有消息变体），testkit 侧用 `schema/content/view` 三元组表达，不影响协议。
4. **`Sim` 目前只实现 `apply`/`assembly`/`binding`/`rebuild_and_compare`/`world`**：`advance`、`force_solver_failure`、`set_solver_config` 属于仿真轮（M3），`Harness` 的文件操作、`Trace`/golden、`Fixture::minimal/extended/invalid` 属于文件与规模轮。
5. **`Peer` 对 `Table`/`Snapshot` 只接受不校验**：显示表在 M3 接入，本轮测试不依赖它们。
6. **绑定校验对「元件端子 → 计划网络槽」逐端子对照**，并把「每个部件端子已连接」作为硬断言；这也让内容里未连接的端子（发电机回流端）在测试中立即暴露。
7. **随机编辑测试在同一文档上先用协议放置、之后只用 `Sim`**：混用两条路径会让 `Peer` 的镜像落后于真实版本（文档也要求同一语义只在一个层次断言）；`Sim` 侧不再发协议消息。
8. **`Game::set_next_obj` 只在 `Boot`/空工作区生效**；`debug_summary` 的仿真/表/告警字段目前填默认值（0），随 M3 补齐。

## 本轮完成（第 3 轮）

### M1：编辑、撤销与增量装配

- `edit`（模块清单里的 `edit`、`edit/undo`、`edit/place`、`edit/clipboard`）：`GameSession::apply_cmd_batch` 走同一条应用函数，全部 `CmdOp` 已实现：
  - `Place`（元件/结构元件/地图物；角色、预设、维度/参数/状态、旋转、占地、地块闸门与 `PlaceRules.predicate`）、`Remove`（元件级联删线路/抽头/引脚并从显示分组摘除；杆塔从引用线路的路由摘除并重算长度；线路；地图物；显示分组）、`MoveDiagram`、`MoveMap`、`SetMapEdit`、`Rename`、`SetParams`、`SetGroup`、`AddTap`、`RemoveTap`、`DrawLine`、`RemoveLine`、`SetLineParams`、`SetLineRoute`、`SetLineEnds`、`CopySelection`、`Paste`、`MakeBundle`、`SetBundleExpanded`、`DissolveBundle`、`Undo`、`Redo`。
  - 批内按顺序应用，第一条失败即停止（已应用的保留），批末统一提交一次 `finish_edits`；失败仍发实际增量（`Ack.created` 与 `WorldDelta` 对齐）。
  - `edit/place.rs`：地块闸门（`tile_place_allows`，含 `ChunkEdit` 覆盖）+ 元件定义谓词（`eval_predicate`，`Free` 用模型占用计算）+ 占地重叠 + 矩形溢出检查；`SetMapEdit` 的下标范围与地块类型校验。
  - 对象引用一律先经 `WorldModel.objects` 换成句柄；类不符返回 `ObjKindMismatch`，角色不符返回 `RoleMismatch`。
- 撤销栈（`RunState.undo`，不进存档）：
  - `UndoEntry { forward, inverse }`；每条成功命令一个条目（`Undo`/`Redo` 不产生新条目），深度上限 100、内存上限 16 MB，超出丢最旧。
  - 对象墓碑记录 `kind/slot/obj/value`，覆盖元件（含挂点几何）、线路（含路由与长度）、引脚（含地图锚点）、地图物、显示分组；铺地记 `TilePatch`（块内下标 → 覆盖/无覆盖）。
  - 撤销按 `forward` 反向写 `inverse`，重做按 `forward` 正序；对象仍在时原地改写，缺失时优先写回原槽位、否则取新槽位并按「旧槽位 → 新槽位」重写全部引用（`Element.ports/taps/bundle`、`Line.a/b/route` 的塔、`Pin.owner`、`Bundle.members`）；`ObjId` 不变。
  - 删除/移动塔、改参数、拆并组等连带对象都在「cmd 前扫描」里纳入墓碑，所以撤销会恢复引用线路的路由与 `length_km`。
- 增量装配（`assemble`）：
  - `Assembly` 增加 `nodes: BTreeMap<NodeKey, NodeId>` 索引；`BindingDraft` 增加 `world_version`。
  - `rebuild_dirty`（批末调用一次）：只重建脏元件的单位；线路组按「组键 + 成员 + 模式 + 端点引脚」比较，结构不变只重算数值（`modify_element`），结构变化或任一端挂在重建元件上才删旧建新；元件重建前清掉旧 `pin_nets`。
  - `update_element`：状态写入/参数变化的数值级更新（按计划逐原语 `modify_element`）。
  - 绑定表单位在每次增量后按 `UnitKey` 排序，保持「元件按 `Id<Element>` → 线路组按组键」的装配顺序。
- 运行操作（`GameSession::apply_ops`）：`SetState`（槽/类型校验、布局重算、`update_element` + 一次 `finish_edits`、`model.version + 1`、只发该元件的 `Update`、不进撤销栈、同值写入是空操作）、`SetSpeed`（仅 `0/1/10/60/600`）、`SetPaused`、`SetLoadLevel`（`0.5..=2.0`）。
- 剪贴板（`GameSession.clipboard`，不进存档）：`CopySelection` 存无句柄快照（元件定义/预设/维度/参数/状态/两个视图位置/`group`/抽头、线路两端的「元件局部下标 + 端口或抽头序号」与路由的塔局部下标、地图物、显示分组的成员局部引用）；`Paste` 以包围盒最小角平移到 `at`/`at_map`，按 `Place`/`DrawLine` 同一条校验路径创建，端点或塔不在选择内的线路跳过，成员映射后为空的显示分组不创建；失败时已创建部分保留并进入撤销。
- `runtime`：`Cmd`/`Ops` 路由按文档状态机受理（未知文档 `UnknownDoc`、加载中文档 `NotLoaded`）；成功/失败都回一条 `Ack`，失败带 `cmd_index`；先发 `WorldDelta`；求解器或文档状态变化时补 `SessionState`/`SimStatus`；有模型或地块改动时把文档标脏；`SetMapEdit` 后按块回 `Terrain { req: 0 }`；`WorldFull` 现在带 `chunk_edits`；`RequestResync` 复用同一份线格式转换。
- `wire`：模型对象 → `proto` 的线格式转换集中到一处（`WorldFull` 与 `WorldDelta` 共用），对象引用一律换 `ObjId`。
- 测试：`ccineud-main` 21 个单元测试 + `tests/edit.rs` 16 个 + `tests/runtime.rs` 13 个。编辑测试覆盖放置/删除级联/移动塔/状态写入/改名与分组/铺地/显示分组/失败中断/非法放置/槽位复用/增量 vs 整体重装/复制粘贴/空剪贴板/同位置移动/粘贴部分失败。撤销单测覆盖深度上限、redo 清空、引用重写（包括目标槽位被占用时改槽）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-core` 221（另有 3 个忽略项）、`ccineud-lib` 9、`ccineud-main` 21 单元 + 16 编辑 + 13 协议、`ccineud-util` 11。
- `cargo build --workspace --all-targets --features ccineud-lib/headless` 无警告。

### 本轮补出的语义（与文档的差异）

1. **`Place` 的矩形必须与元件定义旋转后的占地一致**：宽高不符返回 `FootprintInvalid`（文档只写了宽高为 0/负的情况）。
2. **同位置移动/旋转、同名改名、同参数写入仍算一次编辑**：按 `IT-MOVE-008` 的「版本 +1、撤销 +1」，这些命令即使逐字段不变也推进 `WorldModel.version` 并压一个撤销项；`WorldDelta` 仍只列真正变化的字段（此时为空），文档因此被标脏。运行操作的同值写入仍是空操作。
3. **让步「原地改写」优先**：撤销条目里的对象若仍存在就原地改写（`Update`），只有缺失对象才选槽位；这样同一次撤销里的修改不会凭空复制对象。引用重写仍按「旧槽位 → 新槽位」走，测试覆盖了目标槽位被占用的情况。
4. **一批内同一对象只发一条 `ModelOp`**：批摘要按「首次触碰前 → 最后一次触碰后」比较，因此一批里的两条改名/分组只产生一个 `Update`（`Ack.created` 仍按 `Add` 顺序）。
5. **`Remove` 不接受引脚**：引脚用 `RemoveTap`；`Remove` 直接给引脚编号返回 `RoleMismatch`。
6. **剪贴板不含直接选中的引脚**：`CopySelection` 的成员是元件/线路/地图物/显示分组；直接选引脚返回 `RoleMismatch`。粘贴时线路的另一端或路由塔不在选择内就跳过该线路（不整批失败）。
7. **`CopySelection` 空选择清空剪贴板并成功**；剪贴板不存档、关文档即销毁。
8. **线路组在增量装配里分「结构 / 数值」两类**：组键、成员、模式、端点引脚任一变化或端点元件被重建 → 结构重建；只有长度/型号行变化 → `modify_element` 原地更新，保留该组 core 状态。`SetLineParams` 目前没有电气效果，因为首版内容的线路定义没有参数覆盖 schema（见第 1 轮的差异 6）。
9. **塔移动/旋转/改参数的增量路径**：结构元件自身单位为空；识别键只含塔的 `Id<Element>`，所以组不拆不并，只重算组长度、矩阵与各成员 `length_km`。
10. **装配失败的处理**：批内模型改动保留，`solver = CoreInvalid`；`finish_edits` 的失败细节仍只以固定码进 `SimStatus`（core 诊断 → `DiagItem` 的映射留给仿真/告警轮）。
11. **`Terrain` 推送**：`SetMapEdit` 合并补丁后按受影响块立即回 `Terrain { req: 0 }`；区块缓存仍按请求同步生成（`TerrainCache` 未实现）。
12. **文档脏标记**：`Cmd`/`Ops` 只要提交了模型改动（含状态写入、铺地）就把文档标脏；`CopySelection` 不标脏。

## 本轮完成（第 2 轮）

### 内容：变压器的 Y/Δ 接法与中性点内部连线（按文档补齐）

- `element.transformer2w` 由「每相一只 2 端口 `MutualNetwork`、没有内部连线」改为真正的 Dyn11 接线，接法完全写在构建计划里（引擎仍不认识变压器）：
  - 每相一只 **2 端口** `MutualNetwork`：端口 0 是低压绕组（`lv_k` ↔ 中性点），端口 1 是高压绕组（`hv_k` ↔ `hv_(k+1)`），因而高压侧是三角形（三只绕组首尾相接）、低压侧是星形（三只绕组尾端汇到中性点网络）。
  - 中性点网络经一只 `Resistor` 接到全局接地网节点（`NetDef::WorldGround`），参数 `param.neutral_ground_ohm` 给出接地电阻：直接接地 1e-3 Ω、不接地 1e12 Ω。
  - 电感矩阵按文档 `L = [[Lk + Lm, a·Lm], [a·Lm, a²(Lk + Lm)]]`，`a = u1/u2` 为高压/低压电压比；`Z_base = u2²/S`、`L_base = Z_base/(2π·50)`，`Lk = uk/2·L_base`、`Lm = 200·L_base`；`R = diag(r_lv, a²·r_lv)`，`r_lv = 0.05·uk·Z_base`。该矩阵对任意合法参数对称正定（`det = a²·Lk(Lk+2Lm) > 0`）。
  - 端口共 7 个：高压 3 相、低压 3 相、低压中性点（`port.transformer.0..6`）；参数扩为 5 个（`u1_kv`、`u2_kv`、`uk`、`s_mva`、`neutral_ground_ohm`），`preset.transformer.dyn11` 默认 10/0.4 kV、0.4 MVA、uk 6%、中性点直接接地。
- 同步修正首版内容里两处与文档不符的数据：
  - **居民负荷的中性点网络**：原来三相 Source 各自建了独立的中性点网络、却把所有中性点端口绑到 1 号网络，导致另两个中性点网络成为悬空节点（core 报 `PotentialNotConnected`）。改为 4 个网络（3 相 + 共用中性点），三相电流源都回到同一中性点网络。
  - **场景规则旋转**：`mapgen` 的规则旋转原来写 `90`（度），与模型/几何的「四分之一圈计数 0..=3」不一致；改为 `1`（90°），占地交换按 `rotation % 2` 判断。
- `example_fixture` 改为三相接线：发电机→母线→断路器→变压器高压侧各 3 条线、变压器低压侧→负荷各 3 条线，外加中性点（端口 6 → 负荷中性点）、母线接地、发电机中性点接地。
- 启动校验（第 2 条）加严：`MutualNetwork` 的端口数必须为偶数且矩阵维数 = 端口数/2；`ResistorNetwork`/`CapacitorNetwork` 的矩阵维数 = 端子数-1；原语端子指向不存在的网络报错。新增回归：**每个元件定义的每个预设都能编译出构建计划**（原来变压器的 3 项对称矩阵在 2 端口下会编译失败）。
- 装配：线路端接在 `Earth`/`WorldGround` 网络上的引脚现在解析为两个全局节点（原来报 `FieldNotSupported`，导致「母线—接地网」这类连线无法装配）。
- 测试：`ccineud-common` 增加「变压器表达 Δ/Y 与中性点」结构断言；`ccineud-main` 增加「变压器展开为 3 只绕组 + 1 只接地电阻」与「示例场景整体装配通过 core 校验」测试。

### `ccineud-main`：M0 组合根、工作区与新建文件

- `runtime`：`Game`（实现 `MainHandler::step`）、`AppMode::{Boot, Workspace, Fatal}`、`ContentSource` + `BuiltinContent`/`FixedContent`、`GameEnv`/`GameConfig`/`BuildInfo`、出站序号与队列、存储完成事件处理。
  - 首 tick 发 `Welcome`；收到 `Ready`（协议号校验）后发 `RegistryMeta` + `Workspace { docs: [], active: None }`；内容校验失败/协议不符发 `Fatal` 并停止处理文档命令。
  - `FileCmd` 路由：`New`（参数校验 → 建 `Loading` 标签 → 分阶段构造 → 世界消息）、`Activate`、`Close { save: false }`（含取消 `Loading` 构造）、`ListFiles`、`DeleteFile`、`RenameFile`、`ReloadContent`（仅空工作区，成功重发 `RegistryMeta`，失败 `Fatal`）、`Quit`（脏文档 `DirtyDocuments`，`force` 丢弃并 `Flow::Exit`）。
  - `DocUi` 缓存进文档（加载完成后转入会话世界）；`TerrainRequest` 按需生成并回 `Terrain`（地块覆盖生效）；`RequestResync` 重发 `WorldFull`；`RequestHistory` 回空样本；`Cmd`/`Ops` 先回 `Ack { field_not_supported }`（编辑下一轮实现）。
  - `settings`/`files` 两个键在首 tick 提交读取；`files` 读完后才进入工作区（起始页可用时索引已就绪）。`SaveSettings` 写回 `settings` 并在写完成后回 `Settings`。
- `workspace`：`Workspace`（`Slab<Document>` + `DocId` 反查 + 激活项 + `DocId` 发号）、`Document`（`kind`/`editor`/`title`/`file`/`state`/脏 epoch/UI blob）、`DocBody::{Loading, Loaded}`、关闭激活文档后的顺延规则（更大最小者 → 更小最大者 → 无）、`Workspace` 消息快照。
- `game`：`GameWorld`（模型 + `Simulator` + `RunState` + UI blob）、`Simulator`（`core::World` + `Assembly`）、`RunState`（`start_of_day`/`sim_time`/`speed`/`paused`/`load_level`/`objectives`/`wall_acc`/`achieved_speed`/`solver`）、`SolverState` 与 `DocState` 投影（`CoreInvalid > Failed > Paused > Running`）、`default_core_config()`（`step_levels = [0.1, 0.05, 0.025, 0.0125]`、`omega_ref = 2π·50`、空初始方案）。
- `session`：`GameSession`（`GameWorld` + 注册表克隆）。
- `file`：`FileIndex`（`next` + 按 `FileId` 升序条目、编码/解码、名字唯一性检查）、`AppSettings`（UI blob、上次场景预设、最近文件去重/截断到 16）与 `files`/`settings`/`file.<id>` 键、文件名规则（1–64 字符、无控制字符与路径分隔符）。
- `loading`：`LoadingJob` 三阶段 `GenerateWorld → Assemble → Load`，每 tick 一份工作并发 `Busy`（0 → 0.5 → 0.9 → 1.0）；新建文件从场景预设解析 `MapSpec`、跑 `mapgen::build_startup_scene` 并按固定顺序落成普通对象（fixture 放置 → 规则放置 → fixture 连线）、`assemble_all` + `finish_edits`；完成时发 `WorldFull` + `SessionState` + `SimStatus` + `FileResult(Ok)` + `Workspace`。
- `model::create`：`place_element`/`place_prop`/`draw_line`（角色、预设、维度/参数/状态 schema、名字、旋转、占地重叠、线路两端、导体型号、路由杆塔与重复塔校验；创建引脚并解析布局/长度）。启动场景与将来的编辑共用。
- `ObjId` 全进程高水位：加载阶段开始时把新模型的 `next_obj` 置为 `Game.ids`，每阶段结束回写；两个文档同时加载也不会重号（有回归测试）。
- 测试：`ccineud-main` 17 个单元测试 + 10 个协议级集成测试（`tests/runtime.rs`：启动握手、`Boot` 阶段 `NotReady`、新建空世界/示例世界、非法参数、未知预设、关闭顺延、跨文档 `ObjId`、设置往返、干净工作区退出）。

### 测试基线

- `cargo test --workspace --features ccineud-lib/headless` 全绿：`ccineud-common` 25、`ccineud-lib` 9、`ccineud-main` 17 单元 + 10 集成（`ccineud-core` 不受影响）。
- `cargo build --workspace --all-targets` 无警告。

## 本轮完成（第 1 轮）

### 基线

- 工作区新增成员：`ccineud-common`、`ccineud-lib`、`ccineud-main`（`Cargo.toml`）。
- 全部 crate 保持：`#![forbid(unsafe_code)]`、不使用 `Rc`/`Arc`/`Cell`/`RefCell`；公开类型不泄漏平台类型。
- `cargo test --workspace --features ccineud-lib/headless` 全绿；`cargo build --workspace` 无警告。
- 测试数量：`ccineud-common` 24、`ccineud-lib` 9、`ccineud-main` 10（原有 `ccineud-core` 的测试不受影响）。

### `ccineud-common`（已完成首版）

- `codec`：小端、定长、无填充的 `Encode`/`Decode`；字符串 `u16` 长度 + UTF-8、列表 `u32` 计数、可选值与枚举 tag；非有限浮点被拒绝；截断输入返回 `DecodeError`，不 panic、不部分应用。`wire_struct!` 宏按字段顺序生成编解码。
- `proto`：`DocId`/`FileId`/`ObjId`/`ObjKind`/`ObjRef`、`FileKind`/`EditorKind`/`DocState`/`RuleId`、完整 `ErrorCode` 表（含 `err.<snake_name>` 文本键）与全部 main→render / render→main 消息、线格式世界对象（`ElementWire` 等）、`SceneTable`、告警/诊断/状态/文件条目、`CmdOp`/`RuntimeOp`/`FileOp`、帧编解码（`u32 len | u16 kind | u16 flags | u32 seq`）。
- `registry`：`Registry`（schema、content 哈希、按稳定键排序的元件定义/地块/度量/单位/标签/符号/地图规格/场景预设、程序与规则、数据表、hatch）、`ElementDef`/`BuildSpec`/`PrimDef`（覆盖 Resistor、Capacitor、ResistorNetwork、CapacitorNetwork、MutualNetwork、Source、Generator、Vsc、Lcc）、参数/状态/维度 schema、`Expr`/`Instr` 指令集、度量来源、规则与阈值、符号与地图模型、地块/地块闸门/图层/谓词/地图规格/场景预设/起始场景。
- `RegistryBuilder`：插入顺序分配下标，`build()` 按稳定键排序并**重映射全部引用**（元件定义、地块、度量、单位、符号、地图规格、场景预设与起始场景、规则 args、度量来源）；标签必须在构造器初始化时声明（位集在构建期即最终）。
- 内容哈希：覆盖表达式与矩阵的规范编码（迭代、非递归），FNV-1a。
- `mapgen`：确定性 splitmix64 哈希、图层求值（Constant/Hash/ValueNoise/Ridge/Combine/Slope/Distance）、地块规则、`generate_chunk`、起始场景 `build_startup_scene`（fixture 先放 → 规则按 `(cy,cx)` 升序扫描 → fixture 连线）、放置谓词迭代求值、地块闸门。
- `chunk`：`PackedIntArray` + `PalettedArray` + `ChunkTerrain`，`compact` 规范化，单元测试覆盖跨字读写与逐位一致。
- `line_geometry`：旋转偏移、挂点解析、地图锚点解析、折线长度/公里、pin 端点。
- `content`（feature，main 启用）：首版内容包——母线、断路器、隔离开关、接地开关、接地网、双绕组变压器、居民负荷、同步发电机、杆塔（3 挂点）、架空线、树；4 种地块、2 个地图规格、3 个场景预设（空地、种子、示例电网）；符号、地图模型、单位、数据表、度量、规则（频率告警 + 统计 + 阈值表）。
- 测试：编解码往返/截断/非有限/荒谬长度、注册表构造确定性、内容包确定性、地图生成确定性、地块打包、线路几何。

### `ccineud-lib`（main 侧完成首版）

- `runtime::main`：`MainLoop`（校验 namespace，起 worker 线程，60 Hz 可配）、`MainCtx`（messages / storage_events / time / dt / storage / outbox）、`MainHandler::step` + `Flow`、`MainHandle`（send/try_recv/join）。
- `storage`：异步键值协议（`read/write/remove/list` → `OpId`；完成事件在**下一 tick** 开始按提交序交付）、键规则 `[a-z0-9._-]{1,63}`、全局 FIFO、内存后端与原生文件后端（每键一文件，临时文件 + rename）、故障注入与完成顺序钩子、`Exit` 时执行写/删除并丢弃完成事件。
- `message`：`Message` 不透明字节与 `Outbox`。
- `headless`（feature）：虚拟时钟（原样传入，不钳制）、`tick` 驱动、内存存档 `storage()/storage_mut()/inject`、`fail_next_storage`/`fail_storage`/`clear_storage_faults`、`CompletionOrder::{Fifo,Reverse}`、提交/完成/交付/丢弃 trace。
- 未实现（明确留给 render 侧/后续）：`Platform`、`Window`、`Gfx`、`Text`、`Audio`、输入事件与 web 后端。它们只被 `ccineud-render` 使用，不在本轮范围内；`Headless::new` 仍接受 `RenderConfig` 以保持接口形状。

### `ccineud-main`（基础层完成，文档生命周期未开始）

- `id`：`ObjSlot`、`Slot<T>`、按对象类的 `Arena`（`Slab<Slot<T>>`）、`ObjId` 分配（`u64::MAX` → `IdExhausted`）、反查表维护。
- `model`：`WorldModel`（seed、`TileMap`、五个竞技场、`next_obj`、`objects`、`version`）、`Element`/`Placement`/`RoutePort`、`Line`/`RouteNode`、`Prop`、`Pin`/`PortRef`、`Bundle`、`ChunkEdit`；引脚/线路查询、占地重叠、总长、计数。
- `model::params`：维度/参数/状态/名字/旋转校验（类型、有限性、范围、步长、枚举/表取值、名称 0–64 无控制字符）。
- `model::layout`：按元件定义 + 参数/状态/维度解析挂点、`Pin.frame`、`Pin.map`（锚点表达式求值 + 旋转 + 占地中心），并重算受影响线路长度。
- `model::line_groups`：线路组识别（规范方向、端锚点、识别骨架只含 `Waypoint` 坐标与塔的 `Id<Element>`、成员按 `Id<Line>` 升序、组长度折线、`Resistive`/`Mutual` 模式、导体行读取）。
- `prim::program`：表达式 → 栈式程序（迭代、类型导向、必要时插 `ToReal`）与求值（`Arg`/`Stat`/`Limit`/表/布尔/整数/实数），除零按 0。
- `plan`：`(Id<ElementDef>, Dims)` → `BuildPlan`（网络槽、端口绑定、抽头槽、每个原语编译后的数值程序、矩阵元数据、部件编号），带 `PlanCache`。
- `registry`：启动校验（11 条规则的可行部分）：端口/网络、表达式编译、维度/预设、放置/符号、挂点、地接（需要 `grounding` 标签）、线路导体表、地块与地图规格、场景预设。
- `assemble`：`NetKey`/`UnitKey`/`NodeKey`/`PartKey`/`LinePart`、`Binding` 草案、整体装配（地球 → 接地网 → 元件按 `Id<Element>` → 线路组按组键）、元件单位增删、线路组重建（`Mutual` 三只部件 / `Resistive` 每成员一只电阻）、`finish_edits` 调用点；测试用「基线内容包通过启动校验」。
- 尚未实现（下一轮）：`sim`（`Simulator`/`RunState`/注入/显示表/告警/历史）、`edit`（命令批/撤销/剪贴板）、`game`（`GameWorld` 与只读视图）、`session`（`GameSession`/编解码）、`workspace`/`loading`/`file`/`store`/`runtime`（`Game` 实现 `MainHandler`、消息路由、文件索引、打开/保存）、`testkit` feature。装配器已写好但尚无「构造模型 → 整体装配 → 推进」的端到端测试，因为构造入口在文档生命周期里。

## 实现中确定/补出的语义（与文档的差异）

以下只保留已经落地的取舍；尚未实现的条目已移入文末「下一步」的第 1 项。

1. **旋转编码**：文档写 `rot: u8` 且取值 `0/90/180/270`，但 `u8` 容不下 180/270。实现把 `u8` 解释为四分之一圈计数 `0..=3`；`line_geometry::rotate_offset` 与 `model::params::validate_rotation` 都按此实现，越界返回 `RotationInvalid`。消息字段仍是 `u8`。
2. **`generate_chunk` 不接收 `ChunkEdit`**：`ChunkEdit` 属于模型，模型在生成结果上叠加覆盖；`mapgen::generate_chunk(spec, seed, key, registry)` 仍是纯函数。`registry` 参数是文档签名之外新增的（地块规则要读地块定义），已由 main 与将来的 render 共用。
3. **`CmdOp::Place` 多带一个 `name` 字段**（文档表格只列 `Rename` 的名字）。放置时允许直接命名，`Rename` 仍是改名入口；两者共用 `NameInvalid` 规则。
4. **`RegistryBuilder` 的标签**必须在 `new(&[...])` 时声明：注册表按稳定键排序分配 `Id<TagDef>`，位集在构造期就是最终形态。内容包与将来的夹具都用这个入口。
5. **`HistoryRange` 定义在 `proto`**（文档把它列为消息字段），`registry` 不重复定义。
6. **变压器矩阵的端口顺序**：端口 0 = 低压绕组、端口 1 = 高压绕组，`a = u1/u2`（高压/低压电压比），于是端口 1 的电压在理想极限下是端口 0 的 `a` 倍，与文档给出的 `L` 形式一致。高压侧为 Δ、低压侧为 Y（Dyn11），中性点网络与接地电阻都是内容数据。
7. **新建世界的种子**：文档没有规定种子的来源。实现用 `splitmix64(DocId)` 作为新世界的种子——确定、无系统随机、与打开文件无关；同一 `DocId` 序列得到同一组世界。
8. **`files`/`settings` 在首 tick 读取**：lib 只把 `Storage` 交给 `step`，构造期拿不到存储，所以 `Game::with_env` 只做内容加载与校验，两个键在第一个 tick 提交读取，`files` 读完后才进入 `Workspace`（`Ready` 早到也会等索引就绪再发 `RegistryMeta`/`Workspace`）。寄存 `Game.ids` 的高水位在加载阶段内逐阶段回写，保证并发加载不重号。

## 下一步（建议顺序）

1. **差异清单移入的待实现语义**（从「实现中确定/补出的语义」迁入，按依赖与成本排序）：
   - **调色板直接模式**：`PalettedArray` 目前只有单值与局部调色板两种形态；按 `doc/ccineud-main.md` 补第三种（`palette` 为空、索引即值；超过 256 项或索引位宽 > 8 时整体转直接模式），并补 `IT-MAP-013` 的「转直接模式」与 `compact` 往返断言。
   - **`Distance` 图层的真实距离**：`LayerDef::Distance { tile, radius }` 现在忽略 `tile`、按半径归一的哈希场近似；改为块内到最近指定地块的距离（按半径归一，纯函数、确定性），`NearTile` 谓词复用同一距离场。
   - **维度驱动计划展开**：文档要求 `BuildPlan` 按 `(Id<ElementDef>, Dims)` 把原语表按维度位置线性展开；当前只编译 `ElementDef.prims` 的显式列表，`Dims` 只进表达式与 `Generator.n`，首版内容因此手写每相原语。给 `PrimDef` 增加「展开维度 + 因子」字段、`plan` 按维度生成 `prim/sub` 编号、内容改为每相一份，并升 `SCHEMA`（旧内容/存档按 pre-alpha 策略失效）。
   - **`RunState.stats` 缓存**：文档要求最近一次汇总存进 `RunState.stats`（`StatsCache`）、每墙钟秒刷新并随 `Stats` 下发；当前每次现算 `sim::stats::sample`，行为一致、只缺缓存结构。
   - **`LatencyStats` 采样**：`SimStatus.latency` 目前恒为 0；按 `doc/integration-test.md` 的「只记录不门禁」实现每 tick 的 `ticks`/`msg_in`/`msg_out` 与 release 下 `Instant` 采的 `sim_ms`/`tick_ms`（`DebugSummary` 同源）。
   - **VSC/LCC 换流器原语**：`PrimDef::Vsc`/`Lcc` 在 schema 与编码里存在，但启动校验第 2 条报「converter primitives are not supported by this build」、`plan::compile` 返回 `FieldNotSupported`；按 `doc/ccineud-core.md` 的端子/未知量/源列约定在 `plan`/`assemble` 实现，或明确降为内容扩展并移出 schema。
   - **存储后端**：原生存档目前是同步 I/O（文档要求 main 侧 I/O 线程），web 端 IndexedDB 后端随 `ccineud-lib` 的 web 绑定一起留到 render/web 里程碑；接口、FIFO 与「完成不早于提交的下一 tick」已按文档实现，缺的只是后端。
2. **M6 规模与长跑**：`Fixture::minimal/extended/invalid`、`Trace`/golden、`IT-PERF/ROBUST/RAND`、CI 分阶段。
3. **存档补强**：`Trace`/golden、绑定表更多损坏语料、`SaveCorruptor` 完整分层用例、core 数值缓存纳入存档（`StateBlob` 不含数值缓存，恢复后首次推进 `refactorizations` 会 +1，续跑字节尚不相同）。
4. **告警细化**：`IT-ALARM-008/017` 的主体参数与排序断言、`Diag` 的 `params`。
5. **地图/场景编辑器**：`FileKind::Map` 与 `CCMV`（首版明确不做，留作后续）。

每轮完成后更新本文件的「本轮完成」与差异清单，并保持 `cargo test --workspace` 全绿。
