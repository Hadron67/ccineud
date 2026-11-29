# ccineud-core 实现进度

本文是 `ccineud-core` 的实现进度、已做的决定与下一步计划。架构语义以
`doc/ccineud-core.md` 为准；本文只记录「文档没写死、实现时定下来」的细节，以及
偏离文档之处与原因。

## 当前状态

| 层 / 模块 | 状态 | 说明 |
|:--|:--:|:--|
| crate 骨架 / workspace | ✅ | 根 `Cargo.toml` + `ccineud-core/`；零外部依赖 |
| `ids`（`NodeId`、`ElementId`、`Slab`、`Set`） | ✅ | 空闲链不变式、`compact` 重编号、有序 `Set` |
| `field`（`Complex`、`Scalar`） | ✅ | Smith 除法、`hypot` 模、`f64`/`Complex64` 两个标量域 |
| `linalg::dense`（`Mat`、视图、稠密 LU） | ✅ | 行优先 `Mat`、`MatView`/`ArrayView`、部分主元 LU、多右端 |
| `linalg::sparse`（`Pattern`、`SparseMatrix`） | ✅ | CSC 模式 + 固定模式数值矩阵 |
| `linalg::symbolic`（结构主元、消元序、填充） | ✅ | 完美匹配 + 最小度 + 精确符号消元 |
| `linalg::numeric`（数值 LU、三角回代） | ✅ | 无行交换的静态主元 LU |
| `model` | ⬜ | 下一阶段：网表、元件、声明、波形、内置变体 |
| `compile` | ⬜ | 岛/参考点、块划分、编号、装配计划、结构检查 |
| `solve` | ⬜ | K/C/E/B、数值分解、`H_y`、回代 |
| `interface` | ⬜ | `u`/`z`/`y` 槽位、两级链式法则、Newton |
| `run` | ⬜ | 状态、格式、步长控制、事件、参考频率 |
| `world` / `api` / `snapshot` | ⬜ | `World`、编辑与分级、快照、诊断 |
| 测试 | 🚧 | 底座 23 个单测全绿；各层补齐后加集成测试 |

测试命令：

```bash
cargo test -p ccineud-core
cargo clippy -p ccineud-core --all-targets
```

## 本轮完成的决定

### 工程结构

- 仓库根是 workspace，成员目前只有 `ccineud-core`（`doc/implementations.md` 还
  规划了 `ccineud-wasm`，留到后面加成员）。
- crate 类型 `rlib` + `cdylib` + `staticlib`：`rlib` 给原生测试与批处理，`cdylib`
  给 wasm，`staticlib` 给原生静态库（参数扫描/回归）。
- 零运行时依赖。复数、矩阵、稀疏 LU 全部自己实现，不引入 `num-complex`、
  `nalgebra`、`serde` 等；存档格式后面自己写确定性二进制编码（见「后续决定项」）。
- edition 2021，`rust-version = "1.75"`；`#![forbid(unsafe_code)]`，复杂量按
  `rust.md` 的要求在快照/接口上拆成相邻 `f64`，不做切片重解释。
- `release` 开 `lto = "thin"`、`codegen-units = 1`（wasm 体积与跨模块内联）。

### 命名与类型

- 文档里的数学式字段名在 Rust 里改成 snake_case：`R → r`、`C → c`、`L0 → l0m`
  （矩阵）、`Φ → phi`、`J → j`、`D → d`、`P_m → p_m`、`T_max → t_max`、
  `β → beta`、`τ_i → tau_i` 等。类型名、变体名、模块名按文档。
- `Mat` 只存 `f64`（`rust.md` 的 `Mat` 就是 `Vec<f64>`）。复数量只用
  `Complex64` 存在于通道泛型的装配/求解路径里，界面层与快照层只看见实标量。
- `Mat`/`MatView`/`ArrayView` 的字段按 `rust.md` 保持公有；`MatView::as_slice`
  只在紧凑行优先时返回 `Some`。
- `Slab` 的字段**私有**，通过 `insert`/`remove`/`get`/`iter`/`compact` 等方法
  访问（文档说「成员全公有」，这里刻意收紧：公有 `entries`/`free_head` 会让空闲
  链不变式随时可被破坏）。`Node`、`Element` 等纯数据结构的字段仍按文档公有。
- `Set<T>` 实现成通用的有序 `Vec`，端子集合用 `Set<ElementTerminal>`。

### 稀疏 LU 的策略（关键决定）

文档允许「静态主元或固定消元顺序」（`simulation.md` 的 LU 一节）。实现取静态
主元，理由与做法：

1. 对 K 的**非零模式**做一次列→行完美匹配（迭代式 Kuhn 增广路），得到每个列
   一个结构上非零的主元行。K 的对角线很多位置本来就是零（KCL 行的对节点电压
   列全零、恒压源的方程行对自己的电流列全零），没有匹配就无法无交换地消元。
2. 在对称化结构上做确定性贪心最小度排序（度相同按节点下标），只用于减少填充；
   正确性不依赖它。
3. 用排序结果做**精确符号消元**（有序行集合，遇填充即记录 L/U 位置），得到
   完整填充模式与 L/U 的 slot 表。填充模式是模式的函数，所以：
   - 两个通道（直流/交流）共用一份符号分解；
   - `R`、`L`、`C`、`Δt`、`ω`、格式变化只重做数值分解，直接复用符号结构；
   - 稀疏模式一变（增删、改接线、参考点变化）才重做符号。
4. 数值分解不做行交换，主元为零/非有限即返回 `FactorError { step }`，由上层
   转成诊断，不产生 NaN。debug 断言覆盖「主元 slot 必须存在」。

已知代价：符号消元的行结构用排好序的 `Vec<u32>`，最坏复杂度是填充量乘列长；
最小度用邻接集的团更新。对 2.5 万节点目标规模可能偏慢（大约要到后面的性能阶段
才测）。**先保证正确性与复用语义，性能优化留到有基准之后**；优化不会改接口
（匹配 + 消元序 + 填充模式这三件事的产物不变）。

### 其他实现细节

- `Pattern` 的 slot 编号就是数值数组下标；`SparseMatrix::set/add` 在模式外写入
  返回 `false`（调试断言与单测用；热路径用 `set_slot`/`add_slot`）。
- 稠密 LU 用部分主元；行交换只换右端，**不解**未知量顺序（只有稀疏 LU 同时有
  行、列置换，解出后要按 `col_order` 还原）。
- 测试里的随机数用自写 LCG，保证确定性且不引依赖。
- `run/loop` 是 Rust 关键字，模块名改为 `run/stepper.rs`（语义不变）。
- 诊断、`Code` 枚举、`Diagnostics` 等对外类型还没定义，放到 `compile` 阶段一起
  定，避免先定一套再返工。

## 待确认 / 后续决定项

这些不是阻塞项，遇到时按文档语义自行决定并记到本文：

- 存档编码：`export_state`/`import_state` 的 blob 编码格式（自写二进制，带格式
  版本与确定性摘要）。
- `MeasureSpec` 如何表达「本元件自己的端子」：`fill_element_spec` 是纯函数、
  不知道自己的 `ElementId`，所以测量大概率要写成「本元件端子号」
  （见下一阶段）。
- `ElementSpec.overflow` 溢出标记的具体形态与检查路径。
- 符号/数值分解的性能优化（最小度实现、填充结构、slot 预计算）在基准之后再定。

## 下一步

1. `model`：`Netlist`/`Node`/`Element`/`ElementData`、`Channel`、`Waveform`、
   `ElementSpec`/`ElementPlan`/各上下文类型、`ElementOp` 接口。
2. 内置变体：`Resistor`、`Capacitor`、`ResistorNetwork`、`CapacitorNetwork`、
   `MutualNetwork`（含构造期 `L0` 静态分析）、`Source`；随后是 `Generator`、
   `Vsc`、`Lcc`。
3. `compile`：私有节点实例化、岛/参考点、耦合族/块、跳空、编号与组电流表、
   装配计划、结构检查与诊断。
4. `solve` → `interface` → `run` → `world`/`api`/`snapshot`，最后补集成测试与
   wasm 目标检查。

> 环境备注：本机只装了 `aarch64-apple-darwin` 目标，`wasm32-unknown-unknown`
> 未安装，wasm 编译验证等装了目标再做（`rustup target add
> wasm32-unknown-unknown`）。当前代码没有平台相关分支，风险很低。
