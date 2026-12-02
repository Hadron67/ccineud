# ccineud-core 实现进度

本文是 `ccineud-core` 的实现进度、已做的决定与下一步计划。架构语义以
`doc/ccineud-core.md` 为准；本文只记录「文档没写死、实现时定下来」的细节，以及
偏离文档之处与原因。

## 当前状态

| 层 / 模块 | 状态 | 说明 |
|:--|:--:|:--|
| crate 骨架 / workspace | ✅ | 根 `Cargo.toml` + `ccineud-core/` + `ccineud-util/`；无第三方依赖 |
| `ccineud-util`（`Id`、`Slab`、`Entry`） | ✅ | 类型化槽位句柄、空闲链不变式、`compact` 重编号；core 的 `ids` 再导出 |
| `ids`（`NodeId`、`ElementId`、`Set`） | ✅ | 句柄与有序 `Set` |
| `field`（`Complex`、`Scalar`） | ✅ | Smith 除法、`hypot` 模、`f64`/`Complex64` 两个标量域 |
| `linalg::dense`（`Mat`、视图、稠密 LU） | ✅ | 行优先 `Mat`、`MatView`/`ArrayView`、部分主元 LU、多右端 |
| `linalg::sparse`（`Pattern`、`SparseMatrix`） | ✅ | CSC 模式 + 固定模式数值矩阵 |
| `linalg::symbolic`（结构主元、消元序、填充） | ✅ | MNA 消元序（元件局部块先消 → 节点嵌套分解 → 剩余源电流）+ 通用模式匹配回退 |
| `linalg::numeric`（数值 LU、三角回代） | ✅ | 无行交换的静态主元 LU |
| `model`：网表 / 句柄 / 通道 | ✅ | `Netlist`、`Node`、`Element`、双向索引、`compact`/`Remap` |
| `model`：声明与计划契约 | ✅ | `ElementSpec`、`ElementPlan`、`PlanCtx`/`StampCtx`、`Work` 与三个求值上下文 |
| `model`：无源与源元件 | ✅ | 电阻、电容、电阻/电容网络、互感网络（含静态分析）、独立源（两通道） |
| `model`：界面元件 | ✅ | 发电机、VSC、LCC 的声明/计划/系数/残差/快照列 |
| `compile` | ✅ | 私有节点、岛/参考点、簇/块、跳空、编号、K/C 模式、符号分解、结构检查 |
| `solve` | ✅ | K/C/E/B 组装、数值 LU、`H_y`/完整 `H`、b0 与两次回代（完整 `H` 模式省掉第二次） |
| `interface` | ✅ | `u`/`z`/`y` 槽位、两级链式法则、按耦合分量的 Newton、快照列求值 |
| `run` | ✅ | 状态/初值、步长档位与退避、单步 tick、参考频率上报 |
| `world` | ✅ | 生命周期、编辑与自动分级、事件、`advance`/`step`、`layout`/`snapshot`/`state` |
| `snapshot` | ✅ | SoA 快照与惰性重建 |
| 存档 `export_state`/`import_state` | ✅ | 确定性二进制 blob、摘要校验、事件/状态往返 |
| `api` 薄层 | ✅ | 再导出完成；跨平台接入见「跨平台边界」（新架构不再有独立 wasm 绑层） |
| 测试 | ✅ | 164 个单测 + 52 个集成测试（另 4 个 `#[ignore]`，其中热路径零分配需 release 跑）全绿；存档往返/拒绝（含 ω 调度与告警、`restore` 整体还原、`EditsPending` 门禁）、按块失效、结构级重建的符号分解复用、重放确定性、`R=0` 支路、互感网络与随机阻值大网已覆盖；VSC/LCC 的功率平衡用独立量核对；界面 Newton 与步进的零分配有回归测试 |

测试命令：

```bash
cargo test -p ccineud-core
cargo clippy -p ccineud-core --all-targets
```

**2026-11-30 修复轮**：`doc/issues.md` 里的 CORE-002~011、015、017、018 与 TEST/DOC 项已修（VSC 符号约定统一、LCC 无功符号、互感磁通列、编号版本校验、Newton 全局判据与条数校验、`check_with`、计划边越界、存档调度/告警、按端子搬运组电流、参数元数据驱动校验、快照标脏、`reset` 事务性）。CORE-012/013/014/016 复核为架构/性能项，连同 CORE-014 的分配断言留待后续；存档格式升到 v3，新增诊断码 `ElementContractViolation`。

**2026-11-30 后续轮**：CORE-012 已修——`dirty` 改为按 `(簇, 通道)` 的 `Dirty` 表（结构级为全局标记），编辑、事件与 ω 更新都累计，`finish_edits` 消费结构级、`ensure_numeric` 只重建表里的数值块；见 `doc/issues-archived.md` CORE-012。

**2026-12-01**：CORE-013 部分修复——结构级重建复用未变簇的符号分解（`Cluster.symbolic` 按所有权转移复用，`PendingCompiled` 在校验后搬移，不含智能指针；新增 `compile::compile_reusing`，`finish_edits` 与结构级事件接入）；数值 LU 与 `H_y` 仍随 `Numeric` 整份重做，见 `doc/issues.md` CORE-013。

**2026-12-01 后续**：CORE-014 已修——`InterfaceWorkspace` 预分配 Jacobian/RHS/`H_y` 块与中间矩阵、`DenseLu` 复用缓冲（`Mat::resize_zeroed`、`mul_add_into`、`DenseLu::refactor`/`solve_with`），`Controller` 不再每步收集/排序步长表，`advance`/`step` 内部改用 `state_ref()`；新增 `tests/alloc_hot_path.rs`（release）断言预热后连续推进零分配。符号/数值 LU 的嵌套 `Vec` 结构复制分配另记为 CORE-019，用 `tests/alloc_profile.rs` 量化。详见 `doc/issues-archived.md`。

**2026-12-02**：`Slab`/`Entry` 从 `ccineud-core/src/ids/` 抽到新 crate `ccineud-util`，并在那里新增类型化槽位句柄 `Id<T>`（`u32` 下标 + 类型标记，手工实现 `Copy`/`Ord`/`Hash` 等，不对 `T` 加约束）。core 的 `ids` 改为再导出 `ccineud_util::{Entry, Slab}`，其余调用点不变；`cargo test -p ccineud-core` 与 clippy 全绿。

**2026-12-02 后续（集成测试钩子）**：按 `doc/integration-test.md`「对其它 crate 的测试钩子要求」的 `ccineud-core` 小节补齐两项，都是新增入口，不改 `World` 的状态/产物结构与失效分级，因此不涉及架构调整：

- `World::restore(config, StateBlob) -> Result<World, Diagnostics>`（`world/archive.rs`）：读档用，blob 自带网表。先按传入配置与 blob 里的网表复核摘要，再 `load` + `import_state`，返回已编译、`layout()`/`snapshot()`/推进立即可用的 World；失败只丢弃局部 World，不产生半还原。`import_state` 仍是「目标 World 已装载同一网表」的入口，两者语义不重叠。（2026-12-03 起改为 `World::restore(blob)`，配置进入 blob，见下。）
- `World::set_scheme_window(Scheme, window) -> Result<(), Diagnostics>`（`world/advance.rs`）：显式请求隐式欧拉窗口，窗口从当前 `t` 起算（起点早于 `t + window` 的步都走隐式欧拉），`Scheme::Trapezoidal` 或零窗口清除；负值/非有限窗口返回 `ParamOutOfRange` 且保留现有窗口，待提交编辑返回 `EditsPending`；只改推进计划，不推进时间、不重编译、不改上一步的 `StateInfo.scheme`。
- 测试：`restore` 的往返、外来配置/坏版本/坏摘要/截断拒绝与还原后继续推进逐位一致；`export_state`/`import_state` 的 `EditsPending` 拒绝（`Dynamic` 拒绝此前已有）；`set_scheme_window` 覆盖 5 刻窗口、清除方式、非法值与编辑门禁；极端 `max_iter`/`atol` 稳定触发 `NewtonNotConverged` 且失败步不提交（`IT-OPS-018` 的注入手段）。
- 「可选计数」不新增钩子：`StateInfo.topo_epoch`/`refactorizations` 已可读，`numeric.rebuilds` 等由 main 侧镜像（`topo_epoch`/`binding` 版本）满足 `IT-OPS-001/008`、`IT-ASM-005`。

**2026-12-03（配置归属）**：按 `doc/ccineud-main.md` 的新约定，`core::Config` 只由 `World` 持有，随存档 blob 保存；main 不再有 `SimConfig`/`SessionConfig` 镜像。core 侧改动：

- 存档格式升到 `FORMAT_VERSION = 2`（此前 `638d3f7` 已重置为 1；本次从 1 升到 2）：`version | digest | config | netlist | events | state`，配置进入 blob，摘要覆盖「规范化配置 + 规范化网表」；配置编码对步长档位与初值表做稳定排序，表顺序不同的同义配置得到相同字节。
- `World::restore(blob)` 不再接收外部配置；`import_state` 先比较 blob 里的配置与当前 World 的配置，再复核摘要。
- 新增 `World::set_config(config)`：只允许运行时可调项（容差、迭代/尝试上限、欧拉窗口、ω 更新间隔、`h_mode`、不缩小的 `event_capacity`）；`step_levels`/`omega_ref`/`init` 返回新增诊断码 `ConfigImmutable`，世界不变；`h_mode` 改变标全部块数值级失效，`omega_update_interval` 改变重排下一次 ω 更新。
- 测试：配置随 blob 往返、外来配置/坏摘要/坏版本/截断拒绝、`set_config` 的可调项与不可调项、规范化编码、编辑门禁；`cargo test -p ccineud-core` 全绿。
- 文档：`doc/ccineud-main.md`、`doc/ccineud-core.md`、`doc/integration-test.md` 同步改为「配置由 `World` 持有、随 `StateBlob` 存档、`set_solver_config` 只改运行时可调项」，并删除 `SessionConfig` 段与设置里的「默认仿真配置」。

**2026-12-03（存档 io 泛型化）**：存档编解码不再自带 `Reader`/`Writer` 结构体，改为对 `ccineud_util::io` 的 `Read`/`Write` trait 泛型，字节布局与 `FORMAT_VERSION = 2` 不变：

- `ccineud-util` 新增 `io` 模块：`Read`/`Write`（各带关联错误类型 `Err`，`std::io` 类型由 blanket impl 覆盖，`read` 重试 `Interrupted`）与 `read_u8`…`read_f64`、`read_bool`、`read_bytes`、`read_vec`、`at_end`、`read_to_end`、`write_*` 等小端 helper，全部是普通函数、按 `&mut R`/`&mut W` 借用。
- `archive.rs` 的 `encode_*`/`decode_*` 改为 `fn …<W: Write + ?Sized>(…, w: &mut W)` / `<R: Read + ?Sized>(…, r: &mut R)`，函数体直接 `write_x()?` / `read_x()?`；新增私有 `CodeOrIoError<E> { Code(Code), IoError(E) }` 与 `From` 实现把 io 失败统一映射到新增诊断码 `MalformedState`（追加在 `Code` 末尾，discriminant 48），语义解码错误仍是 `StateEncodingUnsupported`（截断按 io 失败处理）。
- 新增对外入口 `World::export_state_to(&mut W)`、`World::import_state_from(&mut R)`、`World::restore_from(&mut R)`；`export_state`/`import_state`/`restore` 内部走它们，行为不变。`restore_from` 先把整段读入内存（blob 要解码两遍）。
- 顺带把输入长度驱动的 `Vec::with_capacity` 改为按实际读到的数据增长（`read_vec`/`Vec::new`），坏 blob 的 `u32::MAX` 计数不再直接触发大块分配。
- 测试：`export_state_to` 与 `export_state().as_bytes()` 逐字节一致、`restore_from(Cursor)` 续跑一致、读写中途失败与截断都返回 `MalformedState`；`cargo test -p ccineud-core -p ccineud-util` 全绿，`wasm32-unknown-unknown` 可编译。

## 停止点摘要（2026-11-29，第二轮）

**主链路已完成且大网可用**：`ccineud-core` 从网表/编辑到编译、数值求解、界面 Newton、
单步推进、`World` 生命周期/事件/快照、确定性存档与 API 再导出，全部可运行；
`wasm32-unknown-unknown` 目标可编译（本机已安装该 target）。

- **游戏架构调整（2026-11-29）**：不再规划 `ccineud-wasm` 独立 crate。新架构为
  `ccineud-core`（纯计算，必须能编译到 wasm）+ `ccineud-main`（平台无关的游戏逻辑）
  + `ccineud-ui`（跨平台 UI：渲染、键盘/鼠标/触屏输入、声音、存档）+ `web/`。
  web 端把 Rust 的 core/main/ui 整体编译到 wasm，TypeScript 只做启动与
  `ccineud-ui` 的平台绑定（见 `doc/implementations.md`）。`api` 保持薄再导出层不变。
- 测试：`cargo test -p ccineud-core` → 当轮 **109 个单测 + 5 个集成测试全绿**（2026-11-30 修复后为 143 + 49）；
  `cargo clippy -p ccineud-core --all-targets` 无警告；`cargo build -p ccineud-core
  --target wasm32-unknown-unknown` 通过。
- **原 blocker（大网静态主元 LU 不稳定）已解决**：见下节「稀疏 LU 的 MNA 消元序」。
  均匀电阻网格不再命中零主元：60x60=3600 结点、80x80=6400 结点、
  129x129=16641 结点（约 4.97 万未知量）都可编译并推进。
- 性能（release，本机）：6400 结点（1.9 万未知量）编译+装载约 70–96ms、首次数值
  分解约 38–40ms、稳定步长约 0.5–0.75ms（两次三角回代合计）；16641 结点
  （4.97 万未知量）编译约 244ms、数值分解约 209ms、稳定步长约 2.1ms。
  文档的 6400 母线 / 2.5 万未知量、单步约 1ms 目标已达到。
- `HMode::Full` 已实现：`Numeric::build_with(..., HMode::Full)` 额外保存完整
  `H = K^{-1}B`（行 = `x_dc` 实槽 + `x_ac` 相邻 re/im 槽，列 = 实 `z` 槽），
  步进里用 `x = x0 + H z` 代替第二次回代；`H_y` 仍然是测量行，接口层两种模式
  完全相同。见「完整 H 模式」。
- 回归：`tests/regression.rs` 的 5x5 电阻网格与独立的稠密节点法逐点一致（`<1e-9`）；
  新增 `R=0` 支路、中度均匀网格（24x24）、随机阻值网格（16x16，1mΩ–1kΩ）、
  互感网络带电压源驱动的集成测试；`#[ignore]` 的网格冒烟/剖面测试默认 `nb=80`，
  可用 `CCINEUD_GRID=<nb>` 调整。

### 已知未完成项（按优先级）

1. **退化参数下的元件局部块仍会报数值奇异**：MNA 消元序要求每个元件局部块
   （元件自己的方程行 × 它的组电流/额外未知量列）有可用的主元。`Resistor` 的
   `R=0` 已由「`R==0` 时计划省略支路电流项」解决（`R==0` 本来就是结构谓词，
   该支路按理想电压源处理，零阻抗边检查不变）。其余变体若因参数恰为零而让整个
   局部块奇异（例如秩亏互感网络且 `r` 全为 0、`ResistorNetwork` 的 `R` 矩阵
   对角为零），数值分解会返回 `NumericSingular` 而不是 NaN。这类输入物理上本就
   退化；若以后要支持，需要给局部块加数值部分主元（小稠密 LU + 行置换）或在
   检测到零主元时把该元件降级到 Phase 2 重新选主元（要能重建 symbolics）。
2. 尚未按 `doc/experiments/` 做 Python 参考轨迹对照；目前只有解析解/稠密节点法与
   自测界面 Jacobian 的回归。
3. 新架构的 `ccineud-main` / `ccineud-ui` / `web/` 尚未创建；`ccineud-core` 的
   `api` 已经是 `ccineud-main` 直接可用的入口（不再需要 wasm 绑定层）。

### 常用命令

```bash
cargo test -p ccineud-core
cargo clippy -p ccineud-core --all-targets
cargo build -p ccineud-core --target wasm32-unknown-unknown
cargo test -p ccineud-core --release --test regression -- --ignored --nocapture
CCINEUD_GRID=129 cargo test -p ccineud-core --release --test regression grid_ -- --ignored --nocapture
```

## 已完成的决定

### 工程结构

- 仓库根是 workspace，成员目前只有 `ccineud-core`。按调整后的架构，后续成员是
  `ccineud-main`（平台无关游戏逻辑）与 `ccineud-ui`（跨平台 UI），**不再有
  `ccineud-wasm`**：web 端把整棵 Rust 依赖树编译到 wasm，TypeScript 只启动并给
  `ccineud-ui` 提供浏览器绑定（见 `doc/implementations.md`）。
- crate 类型 `rlib` + `cdylib` + `staticlib`：`rlib` 给原生测试与批处理，`cdylib`
  给 wasm，`staticlib` 给原生静态库（参数扫描/回归）。
- 零运行时依赖。复数、矩阵、稀疏 LU 全部自己实现，不引入 `num-complex`、
  `nalgebra`、`serde` 等；存档格式后面自己写确定性二进制编码。
- edition 2021，`rust-version = "1.75"`；`#![forbid(unsafe_code)]`，复杂量按
  `rust.md` 的要求在快照/接口上拆成相邻 `f64`，不做切片重解释。
- `release` 开 `lto = "thin"`、`codegen-units = 1`（wasm 体积与跨模块内联）。

### 命名与容器

- 文档里的数学式字段名在 Rust 里改成 snake_case：`R → r`、`C → c`、`Φ → phi`、
  `J → j`、`D → d`、`P_m → p_m`、`T_max → t_max`、`β → beta`、`τ_i → tau_i`
  等。类型名、变体名、模块名按文档。
- `Mat` 只存 `f64`（`rust.md` 的 `Mat` 就是 `Vec<f64>`）。复数量只用
  `Complex64` 存在于通道泛型的装配/求解路径里，界面层与快照层只看见实标量。
- `Mat`/`MatView`/`ArrayView` 的字段按 `rust.md` 保持公有；`MatView::as_slice`
  只在紧凑行优先时返回 `Some`。
- `Slab` 的字段**私有**，通过 `insert`/`remove`/`get`/`iter`/`compact` 等方法
  访问（文档说「成员全公有」，这里刻意收紧：公有 `entries`/`free_head` 会让空闲
  链不变式随时可被破坏）。`Node`、`Element` 等纯数据结构的字段仍按文档公有。
- `Set<T>` 实现成通用的有序 `Vec`，端子集合用 `Set<ElementTerminal>`。
- `Scheme` 放在 crate 根的 `scheme` 模块（文档放在 `run`）：`model` 填 K/C 系数
  需要它，而 `run` 依赖 `model`。后面 `run::scheme` 只做 re-export。

### 稀疏 LU（底座）

文档允许「静态主元或固定消元顺序」。实现对 K 的非零模式做列→行配对得到每个列的
结构主元行（KCL 行和恒压源行的对角线本来是零，没有配对无法无交换消元），再用
确定性排序减少填充，最后做**精确符号消元**得到 L/U 的 slot 表。配对与排序有两套：

- **MNA 消元序**（编译层实际使用，`SymbolicLu::analyze_mna`）：见下节
  「稀疏 LU 的 MNA 消元序」。它按电路 tableau 的分块结构选主元，数值上稳定。
- **通用回退**（`SymbolicLu::analyze`）：列→行完美匹配 + 整个对称化结构的嵌套
  分解排序。只给非 tableau 形式的方阵/单测使用；大网上会把节点电压与支路电流
  交错消元，可能遇到精确消去导致的零主元。

共同点：填充模式只由模式与消元序决定，所以两个通道共用一份符号分解，
`R`/`L`/`C`/`Δt`/`ω`/格式变化只重做数值分解；数值分解不做行交换，主元为零/非
有限返回 `FactorError { step }`，上层转诊断（不产生 NaN）。

### 模型层：声明、计划与系数

- **`ElementData` 是单一 tagged union**，无源/源元件先实现；界面元件
  （`Generator`/`Vsc`/`Lcc`）下一轮加。`Dynamic(Box<dyn ElementOp>)` 的
  `Clone` 走 `clone_box`，`Debug` 手写（不要求 `ElementOp: Debug`）。
- **计划只写位置**：`PlanTerm { row, var }`，`var` 是
  `TerminalVoltage`/`GroupCurrent`/`Extra`/`Constant`；系数在
  `Coefficients { k, c, e }` 里按 slot 对齐。`VarRef::Constant` 的系数在组装时
  加到右端（偏置项），不出现在 K/C 稀疏模式里。
- `PlanCtx`/`StampCtx` 按值传递（都是 Copy 的小结构）。`sources`/`residual`
  的签名按 `rust.md` 绑定到上下文生命周期，返回预分配 `Work` 的借用；
  无界面侧时返回 `&[]` 与静态 `EMPTY_MAT`（不 panic）。
- `ElementSpec`、`ElementPlan`、`Coefficients` 都是可复用缓冲：`fill`/`compile`/
  `fill_coefficients` 入口先 `clear()`/`prepare()`，编译层按元件复用一份。
- **无容量上限**：`spec.rs` 里曾经的一组 `MAX_*` 常量（端子、额外未知量、界面
  未知量、测量、快照列、参数、计划行/项、互感端口、PWL 点数）已全部取消，
  `fill_element_spec` 按参数展开实际维数；它仍只在参数无法构成合法声明时
  （维数不合法、相数为 0 等）置 `spec.overflow`，由 `check` 报 `ElementOverflow`。
- **名称**：`ElementSpec.name` 与端子名是稳定的英文标识符（`"resistor"`、
  `"p"`、`"in"`/`"out"`、`"+"`/`"-"`），不做逐端口动态字符串，保证 `fill`
  不分配；UI 按 `ElementData` 变体/`ColumnCode` 本地化。
- **测量只能引用本元件自己的端子**：`MeasureSpec { channel, target, complex }`，
  `target` 是 `Voltage { a, b }` 或 `GroupCurrent { terminal }`。原因：
  `fill_element_spec` 是纯函数，不知道自己的 `ElementId`，也无法引用别的元件；
  界面元件测的都是自己的端子（母线电压 / 组电流）。动态元件若要测别的量，后续
  可加显式句柄形式并让 `check` 校验。
- **快照列**：`ColumnSpec { code: ColumnCode, kind, unit }`；`ColumnCode`/`Unit`
  是带固定判别式的稳定枚举，顺序即声明顺序，复列占两槽。
- **两个通道**：`compile_plan` 每通道调用一次；系数只由 `StampCtx.channel/dt/
  scheme/omega/phi/t` 决定。电容与网络用 theta 格式统一写成
  `g = C/(αΔt)`、`-(1-α)/α` 作上一步电流系数；`α=1/2` 即梯形法、`α=1` 即隐式
  欧拉。隐式欧拉下「上一步电流」的槽仍在（系数取 0），所以换格式不改计划骨架。
- **网络元件的计划只依赖维数**：`ResistorNetwork`/`CapacitorNetwork` 把全部
  `n²` 个端口项都写进计划（值为零也写），改矩阵数值不会改计划；有单测断言
  不同数值矩阵的 plan 相等。
- **互感网络**：
  - `MutualNetwork` 是结构体，构造函数里做 `[L0 | I]` 的 Gauss–Jordan 消元，
    主元取「该列第一个结构非零项」而不是模最大项，以保住 `L0` 的整数关系；
    结果 `W`、`A` 与 `rank` 私有，`fill_element_spec` 只读条数，`compile_plan`
    只读 `ports`/`rank`。参数变化若 `rank` 不变，计划逐项相同（有单测）。
  - `rank == ports`：端口电流即状态量，不占额外未知量槽；
    `rank < ports`：每个满秩行一个额外状态 `s_k = A_k·i`，一条状态电压方程 +
    一条状态电流约束，秩亏行给电压约束；行数 = 端口数 + `rank`。
  - `l0 == 0` 视为 `rank = 0`（无电感，退化为对角电阻网络）。这是「`L0` 零模式
    或秩」谓词的一部分。
  - 每对绕组的两个端子同 `connection_id`（自成岛），全部端子同 `coupling_id`
    （并回一个块）；额外未知量的快照列是 `ColumnCode::Flux`（韦伯）。
  - 尺寸/容量非法时构造函数只置 overflow，不做消元，由 `check` 报
    `ParamDimension`/`ElementOverflow`。
- **参数校验**：内置变体的范围/维数/有限性检查收在
  `ElementData::param_codes() -> Vec<Code>`（`check` 调它再补句柄）；动态变体
  不在此检查，靠它自己的契约与单测。
- `Waveform`：`Const`/`Sine`/`Step`/`Pwl`/`Complex` 封闭枚举；
  `Complex` 的两个分量按实数语义求值（`Sine` 分量取 `amp·sin`），嵌套
  `Complex` 与直流通道上的 `Complex` 由 `check` 报错。求值是 `t` 与 `φ` 的纯
  函数，不分配、不读时钟。
- 独立源两个通道各自决定是否分配源列：`Some` 才分配 `Data` 源列，`None` 就是
  该通道右端为零（恒压源短路、恒流源开路）。电压源写电压定义边并标 `ideal`，
  恒流源不写边。
- 编辑方法只查局部前提，返回 `ModelError`（映射到 `Code`）；结构检查延后到
  `World::finish_edits`。`Netlist::replace_element_data` 拒绝端子数变化。
- `compact` 同时重排两个 arena、改写双向索引、重建每个节点的有序端子集，返回
  `Remap { nodes, elements }`（`Vec<Option<Handle>>`，下标是旧 index）。

## 待确认 / 后续决定项

这些不是阻塞项，遇到时按文档语义自行决定并记到本文：

- 存档编码：`export_state`/`import_state` 的 blob 编码格式（自写二进制，带格式
  版本与确定性摘要）。
- `ElementSpec.overflow` 之外的「声明与计划一致性」检查细节，在 `check` 里落。
- 符号/数值分解的进一步性能优化（数值 LU 的 slot 预计算/超节点、符号消元的数据结构）
  在需要时再做；MNA 消元序已经把大网稳定解掉，接口不再改。
- 界面元件（发电机/换流器）的参数与残差离散细节，下一轮按 `simulation.md`
  逐式实现并补单元测试。
- 动态变体的测量引用外部节点的扩展形式（首版只支持本元件端子）。

## 下一步

`ccineud-core` 的主链路与规模目标已完成，剩下的按新架构排：

1. **`ccineud-main`**：平台无关的游戏逻辑 crate（关卡、沙盒、开关/保护等上层模型、
   存档读取、把编辑与推进指令翻译成 `ccineud-core` 的 `World` 调用）。core 的
   `api` 再导出直接可用，不需要 wasm 绑定层。
2. **`ccineud-ui`**：跨平台 UI crate（渲染、键鼠/触屏输入、声音、存档界面），
   按 `doc/implementations.md` 的「相机 + 场景数据 + 快照」接口；先做 Canvas2D
   后端，WebGL2 由基准触发。
3. **`web/`**：HTML/TS 外壳与 `build.js`；TypeScript 只做启动与浏览器能力绑定。
4. core 侧余项：`doc/experiments/` 的 Python 参考轨迹对照、退化局部块的数值部分
   主元（见「已知未完成项」）。

## 编译层（compile）的决定

- **入口**：`compile::compile(netlist, init_channels, topo_epoch) -> Result<Compiled, Diagnostics>`；
  `compile::check(netlist)` 用默认 `init_channels = [false,false]` 走同一段流水线再把产物
  丢掉（文档要求 check 与 finish_edits 共用检查流水线）。有错误时返回 `Err`，警告放在
  `Compiled.warnings`；**检查失败时同时产生的警告会被丢掉**（错误优先，后续需要的话
  可以把 `(warnings, errors)` 一起返回）。
- **保留声明**：`Builder` 为每个元件保留一份 `ElementSpec`（文档是「一份暂存、用完即弃」）。
  编译是冷路径，保留声明让 pass 2 与检查不必反复 `fill`，内存是 O(元件数 × 声明)；
  `Compiled` 只留后续层需要的东西：槽位、`columns`、`unknowns`（含初值规则）、`freq`。
- **结点致密化**：参与结点 = 被元件端子引用的真实结点，按 `NodeId` 升序编号；随后按
  (元件, 端子) 升序为每个 `None` 端子实例化私有结点。没有端子接入的真实结点不参与岛、
  不进入 `Layout` 与快照。
- **编号顺序**（块内）：结点电压（按簇内岛序、岛内结点升序、跳过参考结点）→ 组电流
  （元件按 `ElementId` 升序；元件内按 `connection_id` 升序；组内端子升序，最后一个为
  回流端）→ 额外未知量（元件升序、段内序号）。行顺序：KCL 行与结点电压一一对应，然后
  是元件方程行（元件升序）。KCL 打点由这份组电流表生成，元件不声明打点。
- **跳空**：按文档判据实现（无源列 && 无测量引用 && `init_channels[ch] == false`）。
  两个通道都跳空的簇没有模式与符号分解，也不做电位连通/回路检查。
- **装配计划解析**：每个元件的每个通道生成 `CompiledElementPlan`：
  - `k_positions` / `c_positions` 与原始 `plan.k_terms` / `c_terms` 一一对应，取值
    `Position::Slot(slot)` / `Position::Bias(index)` / `Position::Dropped`；
  - 落在参考结点电压上的项直接 `Dropped`（系数乘 0），这样 K 的未知量/行与编号一致；
  - `VarRef::Constant` 变成块内偏置槽（`Block.bias_count`）；
  - `Data` 列记 `(element, rhs_slot, row)`，`Interface` 列记 `(element, rhs_slot, row,
    coeff, complex, z_slot)`；`n_z` **只数 `Interface` 列**，独立源的 `Data` 列不进 `z`
    （它们的值在每一步写进 `E`）。
  - `z` 槽位按元件、先直流计划后交流计划、计划内分配顺序编号；复源列占两个实槽。
- **K/C 模式**：`K` 模式 = KCL 打点 + 计划 `K` 位置；`C` 单独一份模式（位置可以不同）。
  模式是簇级、两个通道共用；`SymbolicLu::analyze` 每簇一份。只在至少一个通道的块存在时
  才建模式/符号分解。
- **测量**：声明阶段分配 `y` 槽位；编号后解析成块内局部 `x` 项的带符号线性组合
  （电压 = `V(a) - V(b)`，参考结点项省略；组电流 = 单列）。有测量的块不会被跳空。
- **`Layout` 暂放在 `compile`**：文档把 `u/z/y` 槽位放在 `interface/layout`，但快照
  `Layout` 完全由编译产物派生，先放在 `compile` 里，`world.layout()` 直接借用；后续如果
  `interface` 需要另一套视图再拆。
- **结构检查已实现**：句柄/双向索引、声明容量与参数码、测量与频率上报声明、计划行数
  （`组电流 + 额外未知量`）、计划项范围、每行至多一条源列、双通道计划同形、额外未知量
  覆盖、跨岛方程行的 `coupling_id`、按岛的电位连通、理想电压源回路、零阻抗回路、测量
  目标有效性。尚未做（属于数值层/运行期）：`Data` 源值按通道覆盖的数值核对、界面侧
  `sources` 条数与 `z` 槽数的运行期断言、每步 KCL 残差检查。
- **回路检查顺序**：先把 `ideal` 边并入并查集（闭合即 `IdealVoltageSourceLoop`），再把
  `zero_impedance` 边并入同一并查集（闭合即 `ZeroImpedanceLoop`）。两个通道的边图相同，
  每簇只查一次。
- **跨岛行检查**按文档保守实现：一行引用的端子若跨岛，要求它们的 `coupling_id` 全部相同；
  即使这些岛已经因别的元件并进同一簇也报错（多检查一次，不会漏）。
- **`|G| = 1` 的组**没有单独的检查：它不产生组电流、也不产生电压边，最后由电位连通性
  报 `PotentialNotConnected`（与文档的口径一致）。
- **符号分解失败**报 `SymbolicSingular`（带簇内元件）；在数值分解之前就返回，不做无用功。
- **`Compiled` 的便捷访问**：`block(cluster, ch)`、`element(id)`、`x_len(ch)`、`row_len(ch)`。

## 求解层（solve）的决定

- **`Numeric` 的组成**：每簇一组 `K`/`C` 矩阵与数值 LU、每通道的偏置向量，加上每元件每
  通道的 `Coefficients`，以及全局 `H_y`（`n_y x n_z` 实矩阵，只存测量行）。`K`/`C`
  的符号模式来自 `Compiled.clusters`，两个通道共用一份；跳过通道的矩阵/分解为 `None`。
- **块内局部坐标**：`K`/`C`/LU 都是块内局部编号（行、列都从块起点算 0）。全局 `b0`/`x`
  由各块切片拼装：`b0` 的块段拷进局部向量、用 `C` 乘上一步解、加偏置与 `Data` 值、
  回填全局；回代同样按块取出右端、解完写回全局。这样求解层不需要全局稀疏矩阵。
- **E 不物化成矩阵**：`Data` 源列的值在 `fill_coefficients` 里已经把结构系数折进
  `Coefficients::e[rhs_slot]`，`b0` 时直接加在对应行；`B` 也不物化，接口源列是一张
  `(row, coeff, z_slot, complex)` 的表，`b += B z` 由 `add_interface_rhs_dc/ac` 完成。
  `z` 一律是实槽向量（复源占相邻两槽）；`H_y` 的列与 `z` 槽一一对应。
- **`H_y`**：对每条 `Interface` 源列解一次 `K h = B_j`（直流实、交流复），把
  `h` 的测量行按 2x2 实块展开：复源 + 复测量是
  `[[Re, -Im], [Im, Re]]`，实源/实测量只填对应的一行一列。只存测量行（文档默认模式）。
- **`j*omega` 项（本轮补的关键遗漏）**：交流通道的电容、电容网络、互感网络的系数都带
  `j*omega`；直流通道强制 `omega = 0`（`dc_value` 在 debug 下断言系数虚部为 0）。
  电容/网络用 `g = C/(alpha*dt)` 的 theta 格式，交流下 K 电压系数为 `-(g + j*w*C)`、
  C 电压系数为 `-(g - j*w*C*beta/alpha)`；互感网络的状态方程与“电流即状态”方程按
  `ds/dt + j*w*s = W(u - R i)/l0` 离散，状态项系数变成 `1 +- j*w*alpha*dt`，约束行
  不带 `omega`（`j*w*L0*i` 只落在满秩行）。模型层单测覆盖了这两处。
- **偏移约定（重要）**：`ElementCompiled.group_current_local_start` 与
  `extra_local_start` 是**块内绝对**偏移（已经包含结点电压段），而
  `terminal_current_local` 仍是元件内局部序号。之前少加结点段导致直流分压器解错，已由
  求解层测试暴露并修正；`KCL` 打点、测量项、槽位范围现在都按同一约定。
- **逐源刷新**：`Numeric::build` 里的 `Data` 值用 `t = 0, phi = 0` 先填一份占位；
  每步开头 `refresh_sources` 只对含 `Data` 列的元件重调 `fill_coefficients`。契约上
  `K`/`C` 不依赖 `t`，所以不重新打点；若某元件违反契约，由分级探针与单测兜住。
- **错误**：`Numeric::build` 是原子的；数值主元为零报 `NumericSingular`（带簇内元件）。
- **数值匹配**：`Numeric::matches(dt, scheme, omega)` 供 `World` 判断能否复用；`H_y`
  与 LU 同生命周期。
- **已测**：直流分压器、交流恒压源、RC 梯形衰减（含 `C x_n` 与两步递推）、界面源列
  `z -> b -> x` 的平移、`H_y = 1`（自测的界面电压源）、`Data` 源值按时刻刷新、
  `matches` 判定。
- **待优化**：`build_hy` 每条接口列分配一个局部 `Vec`；不在每步热路径，但可以在
  `Numeric` 里复用一个缓冲。

## 界面层（interface）与界面元件的决定

### 界面元件的形态

- `ElementData` 新增 `Generator(Generator)`、`Vsc(Vsc)`、`Lcc(Lcc)`，参数放在公开的
  参数结构体里（不是内联字段）。与 `MutualNetwork` 同样的理由：参数校验、clone 与分派
  更清晰；文档说「参数内联在变体里」，这是有意的偏差。
- 三个变体的公共约定：端子按相优先排列（第 `k` 相交流端子在 `2k`、`2k+1`，LCC/VSC
  的直流端子在 `2n`、`2n+1`）；每对端子自成一个 `connection_id`（自成岛）和一个
  `coupling_id`（不因共用元件把相间/交直流并岛）。`phase grain` 只出现在元件内部：
  `θ_k = -2πk/n`。
- 发电机参数补了文档「其余参数略」里的 `omega_ref`（调速器参考机械角速度）；VSC 补了
  `q_ref`（首版无功给定，不做交流电压外环）与 `k_aw`（抗饱和增益）；LCC 补了
  `i_d_ref`、`k_r`、`beta_r`、`k_aw` 与 `inverter`（整流/逆变）。
- 参数码检查（`param_codes`）覆盖：相数必须非零（相数上限 `MAX_PHASES` 已取消）、
  惯性/时间常数必须为正、限幅非负、LCC `alpha_min < alpha_max < π/2`（避免 `tan`
  发散）、`n_bridges > 0` 等；极对数 `p` 与桥数 `n_bridges` 只保留下界。

### 发电机

- K 侧每相一条 `v_even - v_odd = z_k`，交流通道带 `Interface` 源列、直流通道不分配
  （零值电压源 → 短路）；电压定义边标 `ideal`。
- `sources`：`z_k = ω_e Φ e^{j(δ+θ_k)}`，`ω_e = pΩ`；`∂g/∂u` 解析给出
  （对 `δ` 是 `j z_k`，对 `Ω` 是 `pΦ e^{j(δ+θ_k)}`）。
- `residual`：两阶摆动方程的 theta 离散（`α=1/2` 梯形、`α=1` 隐式欧拉）；
  `T_e = ½pΦ Re Σ conj(I_k)e^{j(δ+θ_k)}` 按 `simulation.md` 略去倍频项（`n≥3` 对称
  时精确，`n=1,2` 是模型近似）；`T_m = min(P_m/Ω, T_max) - k_g(Ω-ω_ref)`，`Ω≤0` 时
  取 `T_max` 且导数为 0（避免 `P_m/Ω` 发散）。`∂T_e/∂Ω = 0`（近似式的 Ω 已抵消）。
- 快照列：δ、Ω、ω_e、P_e、Q_e；P/Q 由 `U_k = ω_eΦe^{j(δ+θ_k)}` 与测量电流算
  `½ΣRe/Im(U_k I_k^*)`。

### VSC

- 未知量 `u = [x_I, P, i_ac (每相复), i_dc]`（`2n+3`）；源值 `z` 就是这些电流未知量
  本身（`sources` 直接拷贝，`∂g/∂u` 是选择矩阵）；K 侧每相 `i_k = -z_k`、直流
  `i_dc = -z_dc`，全为 `Interface` 源列；无电压定义边（电流源）。
- 残差（`2n+3` 条）：
  - `x_I` 的 PI 环：`ẋ_I = K_I(U_dc^ref-U_dc) + k_aw(sat(u)-u)`，
    `u = β(U_dc^ref-U_dc)+x_I`，`sat` 是文档的光滑限幅；
  - `τ_i Ṗ = P* - P`，`P* = sat_{[-Pmax,Pmax]}(u)`；
  - 每相：`z_k + sat_{Imax}(2 conj(S_k)/conj(U_k)) = 0`，`S_k=(P+jQ_ref)/n`；
  - 直流：`z_dc - (P - P_loss)/U_dc = 0`。
- `sat_magnitude(x,L) = L·tanh(|x|/L)·x/|x|`，其 2x2 实 Jacobian 解析给出
  （`φI + r φ' u u^T`，`φ'=(sech²r - L tanh(r/L))/r²`）；`|U|` 用
  `max(1e-12)` 保护，`U_dc` 同理。
- 解析 Jacobian 覆盖：抗饱和、`U_dc` 测量、逐相 `U_k`、`P` 与 `z`；有有限差分测试。
- 快照列：P、Q、U_dc、I_d、x_I。

### LCC

- 未知量 `u = [x_r, i_ac (每相复), U_dc]`（`2n+2`）；`z` 是每相交流电流与直流电压
  （`2n+1`）；K 侧交流每相 `i_k=-z_k`（`Interface`，交流通道），直流
  `V_dc = z_dc`（`Interface`，直流通道）并写 `ideal` 电压边。
- `U_d0 = (2n/π)√2 N U_LL sin(π/2n)`，`U_LL = 2 sin(π/n)·mean|U_k|`
  （`n=1` 时 `U_LL=|U_0|`）；整流 `U_d=U_d0 cos α`，逆变 `U_d=-U_d0 cos γ`。
- 整流控制：`α_raw = x_r + β_r(i_d_ref - I_d)`，`α = sat_{[αmin,αmax]}(α_raw)`，
  `ẋ_r = K_r(i_d_ref - I_d) + k_aw(α-α_raw)`；逆变恒熄弧角：`γ=γ_ref`、
  `α=π-γ`，`x_r` 没有物理含义，残差取 `x_r - x_r_prev` 把它钉住（文档说逆变侧
  不需要积分器，但计数要求 1 个控制状态；这是有意的取舍）。
- 功率：`P_ac = -(U_d I_d + P_loss)`，`Q_ac = -|U_d I_d| tan φ`（按注入交流网络为
  正）；逐相 `S_ac,k=S_ac/n`，电流源值 `z_ac,k = sat_{Imax}(2 conj(S_ac,k)/conj(U_k))`。
- **直流电流方向**：测量到的组电流是「流入元件」的，而 LCC 方程里的 `I_d` 是「流出
  换流器送进直流网络」的电流，所以残差与快照里取 `I_d = -y[Id]`；对应的
  `dfdy[.., Id]` 符号在解析 Jacobian 里一并翻转（有限差分测试抓到了这个）。
- 解析 Jacobian 覆盖：`U_d0` 对**所有**相电压幅值的依赖（交叉项）、`α`/`γ` 控制、
  `P/Q`、直流电压行；`U_d` 对 `x_r`/`I_d`（经控制）的依赖都在。`U_k→0` 用
  `max(1e-12)` 保护。
- 快照列：α、γ、U_d、I_d、P_ac、Q_ac。

### 界面求解

- `Compiled.interface_components`：按「共享求解块」把界面元件并成 Newton 分量
  （测量读块、`Interface` 源列写块）；分量按最小元件号排序，`u` 槽位保持全局编号，
  同时记一份分量内局部 → 全局映射。
- `InterfaceWorkspace`：每个元件一份 `Work`（按声明上界预分配），外加 `f`、分量
  Jacobian、右端与 `x` 缓冲；`InterfaceWorkspace::new(compiled)` 一次建好，步内不分配。
- 一次 Newton 迭代：算全部 `z = g(u)` → `y = y0 + H_y z` → 算全部 `F`、`∂F/∂u`、
  `∂F/∂y` → 按分量判收敛（`||F||∞ ≤ atol + rtol||u||∞`）→ 未收敛则逐分量组
  `J = ∂F/∂u + ∂F/∂y · H_y · ∂g/∂u`、稠密 LU、回代、更新 `u`。
  Jacobian 的块间耦合 `J[e,f] = (∂F/∂y)_e · H_y[y_e, z_f] · (∂g/∂u)_f` 在
  `interface/residual.rs` 组装；分量内是稠密小矩阵，规模只随该分量元件数增长。
- 失败（迭代超限、Jacobian 奇异、出现非有限值）返回 `NewtonFailure { iterations }`，
  由 `run` 的失败阶梯处理；失败时调用方不提交状态。
- 测量装配 `gather_measurements`：测量是局部 `x` 项的带符号线性组合，复量写相邻两槽；
  线性解 `x0` 与上一步 `x` 各装配一次（`y0`、`y_prev`）。
- 快照列求值 `evaluate_outputs`：按元件升序调用 `outputs`；给 `outputs` 的 `x` 切片
  取「有交流块就用交流、否则直流」的元件自身 `x`（复量展开成相邻实槽）。界面元件只从
  `y`/`u` 取值，所以这个选择只影响线性元件的列（互感磁通）；两个通道都有块时快照显示
  交流通道的磁通，这是文档没规定处的实现取舍。
- `H_y` 由 `solve` 提供，界面层不重算；`u`/`z`/`y` 都是实槽向量。

### 测试与修正

- 三个界面元件（发电机、VSC、LCC 整流/逆变）的 `∂F/∂u`、`∂F/∂y`、`∂g/∂u` 都用
  中心差分逐项核对（`h=1e-6`，容差 `1e-5`）；这抓到了几处真实错误：
  - `sat_magnitude` 的 Jacobian 少了径向因子 `r`；
  - 发电机 `∂F_Ω/∂Ω` 误把上一步的 `T_m` 也算进当前 `Ω` 的导数；
  - LCC 的测量索引把 `U_dc` 当成 `I_d`（y 布局是 `U_k…, U_dc, I_d`）；
  - LCC 的 `U_d0` 依赖所有相电压幅值，原先漏了交叉项；
  - LCC 的 `I_d` 方向与组电流方向相反。
- Newton 集成测试：单机 + 电阻网络收敛并满足网络关系 `y = -z`；VSC 跨交流/直流两个块
  收敛（理想源钳位电压）；LCC 整流带直流电阻收敛；两个发电机经支路耦合时并成一个
  分量、两个独立岛则分成两个分量。

## run 层的决定（本轮）

- **`Config` 放在 crate 根**（`src/config.rs`），不放在 `world`：`run` 与 `world` 都要读它，
  而且它必须是纯数据（`Compiled` 只是「网表 + 配置」的函数、整份配置能进存档摘要）。
  文档把它写成 `World` 的成员，这里只是换了模块位置，`World` 仍持有 `Config`。
- `Config` 字段：`step_levels`（秒，内部排序）、`atol/rtol`、`max_iter`、
  `max_attempts`、`implicit_euler_window`、`omega_update_interval`、`omega_ref`、
  `HMode`、`init: InitialPlan`、`event_capacity`。`Config::validate()` 汇总参数错误。
- **`InitialPlan`**：`channels: [bool;2]` + `values`。`InitialValue` 的 `index` 按「实槽」
  解释：节点电压必须为 0；组电流是端子序号；额外未知量是元件段内序号；界面未知量是
  元件 `u` 段内实槽序号。**复量用相邻两条 `InitialValue`**（相同 channel/target/
  segment/index，先实部后虚部）表示——文档说「复量占相邻两项」，这是实现上的落地方式；
  校验里同一键最多两条。`values` 为空即全默认（`u` 取 `ElementSpec` 初值规则、其余为零）。
- **状态初始化**：`State::new/reset` 先清零、按声明写 `u` 默认值、校验初值方案、再写方案；
  校验不过整体失败（`load` 事务性由 `World` 保证）。非零 `x` 初值出现在
  `channels` 未声明的通道上报 `InitialValueChannelUndeclared`；`u` 不参与通道声明。
- **`State` 的成员**：两通道 `x`（交流是 `Vec<Complex64>`）、`u/u_prev`、`z`、
  `y/y_prev`、`columns`、`t/phi/omega/dt/scheme`、步数/被拒步数/重分解数、
  `numbering_version`、`columns_dirty`、上一步告警。`columns_dirty` 供快照在步外状态变化后
  重建列值（`World` 用）。
- **步长控制**：`Controller` 按升序档位选「不超过剩余跨度的最大档」；事件/推进终点截断
  步长（剩余跨度小于最小档时直接用剩余跨度）。失败阶梯：`dt` 连续减半到最小档；再失败
  切隐式欧拉；再失败则整步拒绝。被拒步数只在整步最终失败时 +1。
- **单步 `tick`**（`run/stepper.rs`）：每次尝试都先按 `(dt, scheme, omega)` 判断
  `Numeric` 是否要重建（重建计数 +1），然后刷新 `Data` 源值、算 `b0`、回代 `x0`、
  装配 `y0/y_prev`、跑界面 Newton、算 `b = b0 + B z`、第二次回代。任何一步失败都只是
  重试，**提交前状态不动**；提交时交换 `x_new`、写 `u/z/y`、推进 `t` 与 `phi`
  （`phi += omega*dt`，用本步开始时的 `omega`），再调 `evaluate_outputs` 刷新快照列。
- **非有限值**：`x/u/z/y` 任何一个出现 NaN/Inf 都按失败尝试处理（回退档位），整步失败
  时返回 `NonFiniteValue` 诊断，不静默接受。
- **时变源求值时刻**：`b0/E` 与界面上下文用 `t_end = t+dt`、`phi_end = phi + omega*dt`
  （文档的 `s(t+dt)` 与「与 t 同一时刻的参考相角」）。
- **参考频率**：`run::reported_frequency` 按 `ElementSpec.freq` 的加权平均给出
  `omega + Im((A_now-A_prev)/(dt*A_now))`；没有上报项返回 `None`（ω 不变）。
  为拿到测量槽，`Compiled` 的 `ElementCompiled` 增加了 `measure_y_offsets`。
  何时调用、如何标脏交流块由 `World::advance` 负责（下一轮）。
- **`advance`/`step` 暂未实现**：它们要处理事件表、结构级事件的结构检查与状态搬运、
  `dirty` 消费与 `finish_edits` 共用的提交点；这些都需要 `World`，所以放到下一轮
  `world`/`advance`。`tick` 已经是「一个仿真刻」的全部数值内容。
- **测试**：RC 梯形衰减两步（含 `C x_prev` 与 `20/21`、`19/21` 递推）、多步确定性
  （两次运行逐位相同）、发电机单步摆动方程（`Ω=1/0.9975`、`δ=1.253e-5`）、
  事件式步长截断（剩余跨度 0.03 < 最小档 0.1）。

## World 层（world / snapshot）的决定

- **组合根**：`World` 持有 `netlist`、`config`、`events`、`topo_epoch`、
  `numbering_version`、`dirty`、`edits_pending`、`Compiled`、`Option<Numeric>`、
  `State`、`RunWorkspace`、`Snapshot`、事件游标、下一个 ω 更新时刻、
  `implicit_until` 与待上报警告。`Compiled` 始终有效（空网表也编译一份），`Numeric`
  惰性构建。
- **按块失效**：`World` 持有 `world::dirty::Dirty`——结构级是一个全局标记（整份
  `Compiled` 失效），其余等级按 `(簇, 通道)` 存 `DirtyLevel`，同一块 `join` 取最大值。
  编辑、事件与 ω 更新都累计到这张表；`finish_edits` 消费结构级，数值级留给
  `ensure_numeric` 在下一步开头按 `rebuild_blocks` 重建并清掉，右端级不需要动作。
  `StateInfo.dirty` 与 `EditReport.level` 都取表内最大值（提交后仍可能显示待重分解）。
  结构级重建仍整份重编译，但未被改动的簇直接继承上一份符号分解（所有权转移，见下）；
  数值 LU 与 `H_y` 仍随 `Numeric` 整份重做（CORE-013 的剩余部分）。
- **`World::new`**：空网表、`State::blank`（不重放用户初值方案——空网表里的句柄没法
  对应），`Numeric` 为空，`topo_epoch = 0`。`load`/编辑后才有内容。
- **`load`**：先校验 `Config` 与 `InitialPlan`（严格：句柄必须在占用槽位、段/序号对得
  上），再编译，全部成功才一次性替换；失败时网表/状态/事件都不动。成功后
  `topo_epoch += 1`、清空事件、重建 `State`（应用初值方案）、`Numeric` 置空、
  `RunWorkspace`/`Snapshot` 重建。
- **`check`**：`World::check(netlist)` 直接走 `compile::check`（`init_channels` 取
  `[false,false]`，因为 check 没有 config）；与 `finish_edits` 共用同一段检查流水线。
- **编辑**：方法立即写网表并累计 `dirty`；局部前提失败映射成带句柄的 `Diagnostic`；
  结构检查与重编译推迟到 `finish_edits`。编辑中 `advance/step/reset/snapshot/layout/
  set_events/import` 返回 `EditsPending`；`load` 允许（整体替换）。
- **自动分级**（`modify_element`，`world/edit.rs::grade`）：
  1. 两份 `ElementData` 各 `fill_element_spec`；溢出即结构级；
  2. 声明比较：端子数、`connection_id`/`coupling_id` 的分区签名（按等价关系，不看原始
     编号）、`extra_unknowns`、界面未知量的 kind/初值规则、测量的 channel/target/
     complex、频率上报、快照列的 code/kind/unit；
  3. 计划比较：两个通道各 `compile_plan`，逐项比较 `ElementPlan`（行、K/C 位置与变量、
     源列、电压边标记）——**含源列**，所以 `Data`↔`Interface`、换通道都是结构级；
  4. 系数比较：同一 `StampCtx`（当前 `dt/scheme/omega/phi/t`）下各 `fill_coefficients`，
     K/C 按位比较，不同即数值级；
  5. `Data` 源值（`e`）按位比较，不同即右端级；否则无。
  端子数变化不走分级：`modify_element` 直接拒绝（`TerminalCountChanged`）。
- **`finish_edits`**：结构级时用**当前网表**编译新产物（失败则整体不提交、`topo_epoch`
  不动），做宽松初值方案检查（被删对象的条目允许丢弃，不报错），保留仍存在的元件事件，
  按语义键把 `State` 搬到新编号（不重放初值方案），递增 `topo_epoch`/编号版本并重建
  `Numeric`/`RunWorkspace`/`Snapshot`；数值级只丢 `Numeric`；右端/无不动产物。
  未调用 `finish_edits` 时直接返回空报告。
- **状态搬运**（`State::carry_over`）：键是 `(channel, node, voltage)`、
  `(channel, element, group current terminal)`、`(channel, element, extra index)` 与
  `(element, u index)`；不按键槽位，所以岛/块/编号变化不影响存活量。新增槽取默认值
  （`u` 用声明初值规则、其它为零），不重放方案。`compact` 时传入 `Remap` 做新旧句柄
  反查。
- **`compact`**：在网表副本上化简并编译，成功才提交；同时重映射初值方案里的句柄、
  事件表里的 `element` 与事件游标（丢掉的事件不计入游标），按语义键搬 `State`，
  `topo_epoch += 1`。旧句柄全部失效，返回 `Remap`。
- **事件**（`Event { time, element, data }`）：`set_events` 校验容量、时间严格递增、
  元件存在、端子数不变；`advance` 把步长截在事件时刻，事件在步界应用。应用时先按
  `modify_element` 同一套分级：结构级先在**网表副本**上编译并做检查，通过才写网表、
  递增 `topo_epoch`、搬运状态；失败不写网表、不消耗事件、返回诊断。非结构级只替换数据，
  数值级丢 `Numeric`。事件之后设置 `implicit_until = t + implicit_euler_window`，
  下一步起切隐式欧拉。
- **参考频率**：`advance` 把步长截在下一次 ω 更新时刻；到点用
  `run::reported_frequency`（加权平均）更新 `state.omega`，变化时丢 `Numeric`
  （保守，文档要求只动交流块）；没有上报项记 `FrequencyUpdateSkipped` 警告。
  `phi` 只在接受步里按 `omega*dt` 推进，不参与 Newton。
- **推进**：`advance(until)` 循环「到期事件 → ω 更新 → 截断到事件/ω 边界的 tick」；
  `advance_for(dt)` 是相对版本；`step()` 是一次同样的迭代（遇事件只应用事件并返回）。
  每个接受步后把快照标脏；`snapshot()` 惰性重建节点/支路/列段（列值标脏时先按当前
  `x` 装配 `y` 再调一次 `outputs`）。`StepReport` 给出 `t/dt/steps/rejected/scheme/
  events_applied/warnings`。
- **`snapshot`**：SoA，含 `meta`（t、步号、`topo_epoch`、格式）、`nodes_dc`、
  `nodes_ac_re/im`、`branches_dc`、`branches_ac_re/im`、`columns`、`warnings`。
  节点段按 `Layout` 的稠密下标（参考结点与跳空通道填 0）；支路段按元件顺序、组电流
  顺序。`Layout` 仍是 `Compiled` 的一部分，`world.layout()` 直接借用。
- **`reset`**：状态归零并按宽松方案重放初值、清空事件表与待上报警告、`Numeric` 置空；
  文档说 reset 不因方案本身报诊断，这里对 `State::reset` 的错误静默忽略（零状态仍成立）。
- **测试**：空/装载/推进与快照、编辑门禁与四级分级（数值、结构、右端、无）、界面参数
  改动判为「无」、结构编辑后节点电压逐位保留、事件在步界应用并钳位电压、事件表校验、
  compact 后句柄重映射且状态逐位保留、reset 恢复初值、两套 World 逐位重放一致、
  频率上报/ω 更新警告。

#
## 按块失效与性能（本轮）

### 按块数值失效

- `World` 记一张按 `(簇, 通道)` 的 `Dirty` 表：
  - 结构级用一个全局标记表示（整份 `Compiled` 失效，编号/槽位可能整体变化，仍全量重建；
    未被改动的簇复用上一份符号分解，见下）；
  - `modify_element` 在编辑当下按判定等级落块（数值/右端；跳空块也记，报告仍反映编辑）；
  - 事件按同一分级落块；`omega` 更新只给所有 AC 块打脏（DC 块不动）；
  - `finish_edits` 消费结构级，数值级留在表里；`ensure_numeric` 的规则：`Numeric` 不在 →
    全量构建；`dt`/格式变化 → 全量重建；`omega` 变化 → 再补 AC 块；最后只重建表里
    实际存在的块（跳空块只消费条目），右端级直接丢弃。
  - `Numeric::rebuild_blocks(compiled, netlist, ctx, blocks)`：只对指定块重填该簇元件的
    该通道系数、重新组装 K/C/bias、复用符号分解做数值 LU，并只重算这些块的 `H_y` 行。
    `Numeric` 里保留每通道 `rebuilds` 计数（诊断/测试用）。
  - `Numeric::build` 也改成块级组装（`assemble_block`），`fill_all_coefficients` 仍是全量；
    `refresh_sources` 不变。
- 测试：两个独立电压分压器，改 A 的电阻后 `advance`；断言 B 的 `K` 值逐位不变、
  `rebuilds` 计数不增，而 A 的计数增加。另有一个更低层的测试：只重建 AC 块时 DC 的 K
  逐位不变、AC 的 K 改变。

### 结构级重建复用符号分解（CORE-013 部分）

- `Cluster.symbolic` 保持 `Option<SymbolicLu>`（所有权），`Cluster.symbolic_key` 记下符号分析
  的其余输入（节点电压列数、元件局部块的行/列区间）；`K` 模式仍在 `Cluster.k_pattern`。
- `compile::compile_reusing(netlist, init_channels, epoch, previous)` 在 `build_patterns` 里先按
  「`K` 模式与 `symbolic_key` 都相等、且未被占用」在 `previous` 中找同构簇（同构簇一对一配对，
  因为转移是破坏性的），命中只记 `(新簇, 旧簇)` 转移并留空，否则照旧 `analyze_mna`。全局槽位
  （`x_start`/`row_start`）不进判定，别的簇平移不影响复用；继承结果与重新分析逐字段相同，
  产物因此与 `compile` 位相同。
- 返回 `PendingCompiled`：`into_compiled(&mut previous)` 在校验之后用 `mem::take` 把旧簇的分解搬
  过来，类型上拿不到未转移的 `Compiled`，失败路径不会掏空旧产物；`Compiled.symbolic_reuses`
  记录本次继承了几个簇（诊断/测试用）。
- `finish_edits` 的结构级提交与 `advance` 的结构级事件改走 `compile_reusing`；
  `load`/`compact` 仍用无复用的 `compile`。`Numeric` 照旧整份丢弃，下一步全量数值分解。
- 测试：`compile` 两个用例核对「变化簇重新分析、未变簇只记一条转移并搬空旧产物、结果与重新
  分析逐字段一致」与「模式不变的纯结构编辑全部复用」；`world` 的两个用例覆盖编辑提交与结构级
  事件，用 `symbolic_reuses` 断言只继承了未变簇。

### 排序与性能（上一轮的发现，本轮已解决）

- 原先的精确最小度排序在 900 结点时就要 20.5s（填充图的团更新是瓶颈），1600 结点
  121s。改成 **嵌套分解**（按 BFS 中层做顶点分隔，左右递归、分隔符最后；全程显式栈，
  非递归）后：1600 结点编译+装载从 121s 降到 **72ms**，第一步（数值分解）**147ms**。
- **上一轮的 blocker**：静态主元 + 整张 tableau 的完美匹配会把节点电压与支路电流
  交错消元，60x60=3600 结点的均匀电阻网格在消元后段遇到主元恰好为 0
  （`NumericSingular`；40x40 正常）。这不是结构奇异，而是配对/消元序导致的精确消去；
  返回诊断而不是 NaN 是正确的，但 6400/25000 结点目标达不到。
- **本轮解决**：换成 MNA 消元序（见下节）。同一张网表不再命中零主元，
  6400 结点稳定步长约 0.5ms、1.9 万未知量；16641 结点（4.97 万未知量）也可解、
  稳定步长约 2.1ms。
- 匹配策略保留：`SymbolicLu::analyze`（通用）在结构对称的模式上优先对角主元，
  电路 tableau 走结构匹配；`analyze_weighted` 留给将来的数值加权实验。
- 回归：`tests/regression.rs` 的 5x5 电阻网格与独立的稠密节点法参考解逐点一致
  （`<1e-9`）；`#[ignore]` 的网格规模冒烟测试默认 `nb=80`，`CCINEUD_GRID` 可调；
  另有 `grid_profile` 打印 `k_nnz`/`fill_nnz`/分解与回代耗时。

## 稀疏 LU 的 MNA 消元序（本轮）

`SymbolicLu::analyze_mna(pattern, node_count, &blocks)` 接收编译层给出的
「元件局部块」：每个块是某元件自己的方程行区间，加上它的组电流列与额外未知量列。
于是它知道 tableau 的分块布局：

```
        node cols        local cols
node  [      0       |      A        ]   KCL 行
elem  [     A^T      |      D        ]   元件方程行
```

消元序与配对：

1. **Phase 1（元件局部块先消）**：对每个元件，在它自己的行×列子块里做配对，优先
   「对角线」（`row = first_row + col - first_col`，即支路定律的自身电流落在自身行），
   再用块内增广路补全。局部列按列号升序消元，主元是
   `-R`、`1`、`g = C/(αΔt)`、互感网络的 `(l0/Δt)A + ...` 这类支路系数。
   消元把 KCL 行填成凝聚后的节点导纳矩阵（`KCL 行 × 节点列` 的填充由精确符号
   消元产生，是**填充主元**，不在原始模式里）。
2. **Phase 2（剩余列的配对）**：剩下的列是节点电压，以及没有局部主元的组电流
   （恒压源、`R=0` 支路、发电机/LCC 的电压定义行）。候选行 = 原始模式行；
   节点电压另有「自己 KCL 行」这个填充候选——仅当 Phase 1 的某个消元会在该行
   产生对角线时（结构判断：KCL 行含该电流列，且该电流的主元行含该节点列）。
   先给节点电压配对（优先自己的 KCL 行），再给剩余电流配对，靠增广路重排。
3. **消元序**：Phase 1 列（升序）→ 节点电压（电压差图上的嵌套分解，边 = 同一
   元件方程行里共同出现的节点列）→ 剩余电流（升序）。
   数值上：被动支路的主元是支路阻抗、节点的主元是凝聚电导（SPD 型，无精确消去）、
   源电流的主元是凝聚后的源方程——与经典 MNA 消元一致。
4. **符号消元**改造为允许「主元来自填充」：`analyze_with_order` 在每一步要求
   主元项出现在当前行结构里，否则返回 `StructurallySingular`（不会 panic）。
   配对是一次性、与数值无关的，所以符号分解仍由模式决定、两个通道共用、
   数值变化只重做数值 LU。

配套改动：

- `compile/plan.rs` 从编号结果构造 `LocalBlock`（`group_current_local_start`、
  `extra_local_start`、`row_local_start` 与 `spec.extra_unknowns`），
  再调用 `analyze_mna`；`SymbolicLu::analyze_with_order` 复用原来的符号消元与
  slot 表构造。
- **`Resistor` 的 `R == 0`**：`R==0` 是结构谓词（零阻抗边），现在计划在
  `R==0` 时省略支路电流项，方程退化为 `v0 - v1 = 0`，电流像恒压源一样由 KCL
  决定。这避免了「模式里有结构项、数值上恰为零」的对角主元。
  计划的其它项与 `fill_coefficients` 都按 `k_terms` 逐项填写，所以省略一项不会
  让系数错位。
- 已知边界：若某个元件的局部块因参数整体奇异（秩亏互感网络且 `r` 全 0、
  `ResistorNetwork` 的 `R` 矩阵对角为零等），仍会在数值分解时报
  `NumericSingular`（不产生 NaN）。见「已知未完成项」第 1 条。

### 规模与耗时（release，本机 aarch64）

| 网格 | 结点 | 未知量 | `k_nnz` | `fill_nnz` | 编译+装载 | 数值分解 | 稳定步长 |
|:--|--:|--:|--:|--:|--:|--:|--:|
| 40x40 | 1600 | 4720 | 15598 | 62k | 约 17–30ms | 约 6.8ms | 约 0.13ms |
| 80x80 | 6400 | 19040 | 63198 | 304k | 约 68–96ms | 约 38–40ms | 约 0.5–0.75ms |
| 100x100 | 10000 | 29800 | 98998 | 500k | 约 120–149ms | 约 80–83ms | 约 1.0–1.1ms |
| 129x129 | 16641 | 49665 | 165118 | 890k | 约 244–274ms | 约 209ms | 约 2.1–2.3ms |

「稳定步长」是一次 `advance_for` 里一个 tick 的总耗时（两次三角回代 + 组装右端 +
界面层空转），`omega_update_interval` 设得足够大以避免步长被频率更新边界切碎。
步长目标（每步约 1ms）在文档的 6400 母线规模上已达到；再大一个数量级时仍与填充
非零元成正比。

## 完整 H 模式（本轮）

- `HMode::Full` 在默认的 `MeasurementRows` 之上额外保存 `H = K^{-1}B` 的全部行：
  行 = `x_dc` 的实槽，后接 `x_ac` 每个复槽的相邻 re/im 两行；列 = 实 `z` 槽
  （复源列占相邻两列，按 2×2 实块展开）。
- `Numeric::build_with(compiled, netlist, ctx, h_mode)` 是带模式的构建入口；
  `Numeric::build` 仍是 `MeasurementRows` 的便捷版本。`Numeric` 存 `h_mode` 与
  `Option<Mat> full_h`；`rebuild_blocks` 在完整模式下同时清空/重填被重建块的
  全部行，其它块的行保持不动。
- 步进：完整模式下 `numeric.apply_full_h(...)` 用 `x = x0 + H z` 直接得到提交解，
  跳过 `b0 + B z` 的第二次回代；`MeasurementRows` 仍走原路径。两种模式的 `H_y`
  与接口层完全相同。
- 测试：`solve` 里的 `full_sensitivity_reproduces_the_second_solve`（完整 H 的
  `x0 + Hz` 与解 `K^{-1}(b0+Bz)` 逐行一致），以及回归里的
  `full_h_mode_matches_the_second_solve`（发电机 + 负荷跑 5 步，两种模式的节点
  电压与快照列一致到 `1e-9`）。

## 存档与 API（本轮）

### 存档

- `StateBlob` 是透明字节包装（`from_bytes` / `as_bytes`），`World::export_state` /
  `import_state` 在「有未提交编辑」时返回 `EditsPending`。
- blob 布局固定（小端）：`version:u8 | digest:16 | netlist | events | state`。
  **配置不进 blob，但进摘要**：摘要 = 两次独立 FNV-1a（正序/逆序）对
  「规范化网表字节 + 整份配置字节」；`import_state` 要求摘要与当前
  (网表, 配置) 一致，否则 `StateDigestMismatch`，不做静默迁移。摘要不是密码学哈希，
  只用于存档/回归绑定；需要抗碰撞时替换实现不影响布局。
- **规范化网表**：按 slab 槽位顺序编码所有槽（占用/空位），保留句柄的槽位布局（不先
  compact），节点记录参考偏好与反向端子表，元件记录每个端子的 `Option<NodeId>` 与
  `ElementData`。空位用 `Entry::Vacant` 编码、导入时 `Slab::from_entries` 重建空闲链。
- **`ElementData`**：内置变体全部可编码（含 `Waveform` 递归、`Mat` 行优先、发电机/
  VSC/LCC 参数、互感网络的 `r/l0/l0m`，导入时重新构造 `MutualNetwork` 以重跑静态分析）；
  `Dynamic` 返回 `StateEncodingUnsupported`（需要宿主工厂，文档要求）。
- **events**：时间 + `ElementId` + 数据；导入时重新校验时间严格递增、元件存在、端子数
  不变、条数不超过容量。
- **State**：`t/phi/omega/dt/scheme`、步数/被拒/重分解计数、`event_cursor`、
  `x_dc/x_ac/u/u_prev/z/y/y_prev/columns`。导入时逐项核对向量长度与当前编译产物一致，
  不一致返回 `StateVersionMismatch`；`numbering_version` 用当前 World 的版本，不存进
  blob；`columns` 存了但导入后标脏（会按当前 `x` 重建），告警不存。
- **事件游标**：按文档放进 `State.event_cursor`（World 通过方法委托），`carry_over`/
  `reset`/`compact` 都维护它；导入时随之恢复。
- **测试**：导出→导入后继续推进逐位一致（含未到期事件）；改配置或改网表后导入被
  `StateDigestMismatch` 拒绝；截断/版本号损坏返回错误不 panic；含 `Dynamic` 的网表
  导出返回 `StateEncodingUnsupported`。
- 上一轮 `State` 没有 `event_cursor` 字段、World 自己存游标，这轮按文档收回 `State`。

### API 薄层

- `api` 只做再导出：`World`、`Config`、`StateBlob`、`EditReport`/`StepReport`/
  `ModelInfo`/`StateInfo`、`Code`/`Diagnostic`/`Diagnostics`/`Severity`、句柄、
  网表构造类型（`Netlist`/`Node`/`Element`/`ElementData`/`ElementOp`/`Waveform` 等）、
  `Layout`/`Snapshot`/`SnapshotMeta`、`Scheme`、`DirtyLevel`。另加 `api::version()`。
  绑定层不得在其中加业务逻辑（文档要求），所以这里不写包装函数。
- 架构调整后不再需要 `ccineud-wasm` crate：`ccineud-main` 直接依赖 core 的 Rust
  API 并保持平台无关；web 端把 core + main + ui 整棵 Rust 编译到 wasm。
  快照跨渲染边界时的 typed array 拷贝由 `ccineud-main`/`ccineud-ui` 负责。

## 分簇改为按元件（本轮）

- **定案**：一只元件的全部端子（含 `None` 实例化的私有节点）所在的岛并进同一个
  簇，簇再取传递连通分量；块 = (簇, 通道)。`coupling_id` 因此不再承载信息，已从
  `TerminalSpec` 删除（同时删除 `ElementSpec::coupling_groups()` 与
  `Code::RowSpansIslands`，诊断码顺延；pre-alpha 不保留兼容）。
- **后果**：$\mathbf K$ 按块对角由分簇定义保证，不再是「声明 + 检查」的结果；元件
  不可能跨簇，计划项与 KCL 打点不会再落进别的块。换流器的交流/直流侧、发电机的
  相与相、互感网络的绕组、空端子组的私有岛仍各自是岛、各有参考节点，只是共用一个
  块（`compile/topology.rs` 的岛并查集仍只看 `connection_id`）。
- **块粒度**：只经变压器/换流器相连的区域会并进同一个块，这是「一只元件一个块」的
  固有代价；要更细的块只能把元件拆开（或以后实现「一只元件编译成多个实例」，届时
  再引入块分组）。
- **测试**：VSC/LCC 的隔离直流侧、发电机空相、每只元件只落在一个簇、空端子组并入
  元件簇；这些输入在修复前要么静默算错、要么被 `SymbolicSingular` 拒绝。
