# ccineud-core 架构

本文记录计算核心 `ccineud-core` 的代码架构。数学模型与仿真方法见 `simulation.md`，前端、渲染与 wasm 边界见 `implementations.md`。本文不含具体语言的代码：伪代码只描述结构，类型名与模块名在实现时可以调整。类型与接口声明用 Rust 式语法书写：代码块里的 `struct` / `enum` / `trait` 只示意字段、变体与方法（可见性一类的修饰一律省略），`&self`、`&mut self` 就是接收者（其它语言里的 `this`），不依赖 Rust 特有的运行期机制，在多数系统级语言里都能照原样实现。其中 `f64`、`&'static str`、`Mat`、`SourceFn`、`Vec`、`Option<T>`、`Box<dyn Trait>` 只是占位：标量、静态字符串、小稠密矩阵、源函数、动态列表、可空值与虚表，实现按自己的类型替换。

## 定位与约束

- 纯计算库。不读文件、不取系统时间、不起线程、不用随机数、不碰 DOM 与平台 API。同一份代码编译为 wasm 和原生静态库，后者供关卡外的批处理测试、参数扫描与回归使用。
- 对外只有两个方向：进网表与编辑调用，出快照与诊断。仿真语义在 core 内闭合，上层只做编辑与显示。
- 对外的对象是 `World`：一份网表加它的仿真状态，提供装载、检查、编辑、推进与取值。`Netlist` 是纯数据，可以在库外构造、单独检查后再交给 `World`；也可以先开一个空白 `World`，再用编辑方法把图建出来。`World` 不是「库对象」而是那张电路图本身，持有它即持有整个仿真现场。
- 确定性。同一网表 + 同一编辑与推进序列给出逐位相同的轨迹；`t` 是仿真状态而不是墙壁时钟，所以重放、录像与回归测试都只需要编辑与推进日志。
- 不 panic。用户网表的任何错误都以诊断返回，诊断带元件/节点句柄，供上层高亮。
- 相数无关。core 没有「系统的相数」：网络层只有节点、支路与元件，$n$ 相理想导线就是 $n$ 条理想导线（有互感耦合时是一个 $n$ 端口元件），装配与求解不知道哪条支路属于哪一相。相数只作为器件（发电机、换流器）的参数 $n$ 出现；这些器件的端子、未知量、源槽与测量由器件自己的 `fill_device_spec` 按参数展开（见「器件的统一定义」），core 不规定展开规则。三相与单相器件可以共存于一张图，$n=3$ 不带任何特殊地位。
- 热路径零分配。所有工作缓冲按编译层算出的上界分配并逐步复用；一步之内不产生临时容器。
- 规模目标：$N\approx 2.5\times10^4$ 的稀疏系统可解，单步开销约两次三角回代、与 $\mathrm{nnz}$ 成正比；重分解只在失效时发生（见「失效与重建」）。

## 分层

五层，依赖单向向下；每层有自己的失效触发，重建时机与 `simulation.md` 的重分解表一一对应。

| 层 | 内容 | 何时变化 |
|:--|:--|:--|
| 模型层 `model` | 可编辑网表：节点、元件（含器件）、参数 | 用户每次编辑 |
| 编译层 `compile` | 岛与参考点、未知量编号、装配计划、符号分解 | 拓扑、声明或计划骨架变化（由改动分级自动判定，见「结构指纹与改动分级」） |
| 数值层 `solve` | $K$、$C$、$E$、$B$ 的系数，数值 LU，测量灵敏度 $H_y$ | 不跨结构边界的 R、L、C、$\Delta t$、$\omega$、积分格式变化 |
| 运行层 `run` | $\vec x$、$\vec u$、$\vec z$、$t$、$\varphi$、$\omega$、事件游标 | 每步 |
| 边界层 `api` | 编辑、布局、快照、诊断 | 每帧 |

界面（非线性耦合，见「界面」）贯穿运行层与数值层，但它只读写运行层状态和数值层的小矩阵，不向下修改编译产物。

`World` 是这五层的组合根：它持有网表、配置与三份产物，把各层的入口收成「对外 API」那一组函数。它不引入新语义——失效与重建仍由各层按「失效与重建」判定，`World` 只按自动判定的 `dirty` 等级调用。

```mermaid
flowchart TB
    input["网表 / 编辑"] --> model["model<br/>网表、元件（含器件）、参数"]
    model -- "结构级变化（自动分级）" --> compile["compile<br/>编号、装配计划、符号分解"]
    compile -- "数值级变化" --> solve["solve<br/>K / C / E / B、数值 LU、H_y"]
    solve -- "每步读取" --> run["run<br/>x、u、z、t、φ、ω"]
    run --> snapshot["快照 / 采集"]
```

这样分层的好处是失效可以细化到「只重做必要的那一层」：改独立源值只重算 $\vec b_0$；改 $\omega$ 只重做交流通道的数值分解；改一个岛的接线不重分解其他岛（见「求解块」「失效与重建」）。

## 术语映射

文档概念与代码对象一一对应，后文统一用右列的叫法。

| `simulation.md` | 代码 |
|:--|:--|
| 通道（直/交） | `Channel` = `Dc` \| `Ac`（直流 / 交流） |
| 岛 | `Island` |
| 线性系统 $\mathbf K$ | **求解块** `Block`，一块 = (岛, 通道)，见「求解块」 |
| 状态量、$\vec S$ | `State.x` 中的状态段 |
| 源值 $\vec z$ | 源槽 `SourceSlot` 的全局向量 |
| 界面未知量 $\vec u$ | 界面槽 `InterfaceSlot` 的全局向量 |
| 测量 | `Measurement`，在 $\vec x$ 中对应一行或一对行 |
| 元件 | `Element`（`data` 为 `ElementData`） |
| 线性元件 | `LinearElement`（tagged union，变体自带参数；进 $\mathbf K$） |
| 非线性元件 | 器件 `Device`（tagged union，变体自带参数；只进界面） |
| 元件数据 | `ElementData` = `Linear(LinearElement)` \| `Device(Device)` |
| 端子 | `ElementTerminal` = (元件, 端子序号) |
| 相数 $n$ | 器件变体（发电机、换流器）的参数 `n`；网络层没有相数概念，$n$ 相导线就是 $n$ 条导线 |
| 器件的声明（端子、未知量、源槽、测量） | `DeviceSpec`，由器件实例经 `fill_device_spec` 在编译层填写，见「器件的统一定义」 |
| 线性元件的声明（端子、未知量/状态、参数） | `ElementSpec`，由元件实例经 `fill_element_spec` 在编译层填写，见「线性元件的统一定义」 |
| 器件的行为 | `DeviceOp`，见「器件的统一定义」 |
| 线性元件的行为 | `LinearElementOp`，见「线性元件的统一定义」 |
| 器件在编译产物里的槽位 | `DeviceSlots`，按 `ElementId` 索引，见「器件的统一定义」 |
| 顶层对象（电路图 + 仿真现场） | `World`，见「World 的组成」 |
| 失效等级（结构 / 数值 / 右端 / 无） | `DirtyLevel`，由 `modify_element` 自动判定，见「结构指纹与改动分级」 |
| $H = \mathbf K^{-1}\mathbf B$ | `Sensitivity`，只保留测量行，即 $H_y$ |

## 数据模型

### 句柄与容器

所有对象都用整型句柄在扁平容器（arena）中索引，不使用指针或互相引用的对象图。句柄只有节点与元件两类，只包着一个 `u32` 槽位下标，不带代数（generation）：删除后的槽位可能被后来新建的对象复用，旧句柄于是可能静默命中新对象。带代数能拒绝过期句柄，但每个槽位要常驻一个计数器、句柄也要变宽，代数本身还会无界增长；这里选更简单的做法，把句柄生命周期的维护交给调用方（见「约定」）。节点与元件会被删除，所以放在带空闲链的 `Slab` 里；编译期产物每次重建都重新排紧，用稠密数组即可。器件是元件的一种，用 `ElementId` 指代，没有独立的器件句柄；端子不是对象而是 (元件, 端子序号) 索引对，源槽、测量、界面槽则是编译产物里的槽位编号。

理由：只含内置变体的网表可以整体序列化；增量编译时可以按键比较新旧结构；跨 wasm 边界没有生命周期问题；同一类的数据放在连续数组里，便于编译期一遍扫描。

`Node.terminals` 与 `Element.terminals` 是同一关系的正反两个索引（节点看挂了哪些端子、元件看每个端子接哪个节点），由编辑层成对维护，`check` 校验两边一致（见「结构检查」）。`Set` 在实现上是按 (元件, 端子序号) 排序的数组：遍历顺序固定，确定性不依赖哈希（见「约定」）。

### 网表

```rust
struct NodeId { index: u32 }
struct ElementId { index: u32 }

struct Netlist { nodes: Slab<Node>, elements: Slab<Element> }
struct Node { terminals: Set<ElementTerminal> }
struct Element { terminals: Vec<Option<NodeId>>, data: ElementData }

enum ElementData {
    Linear(LinearElement),      // 线性分支；Dynamic(Box<dyn LinearElementOp>) 在其中
    Device(Device),             // 器件分支；Dynamic(Box<dyn DeviceOp>) 在其中
}

struct ElementTerminal { element_id: ElementId, terminal_id: u32 }
struct TerminalSpec { name: &'static str, floating: bool }   // 声明里的端子；位置即端子序号

enum LinearElement {
    Resistor { R: f64 },
    Capacitor { C: f64 },
    ResistorNetwork { R: Mat },                 // n 端口：参考端 + n 个输入
    CapacitorNetwork { C: Mat },
    MutualNetwork { l0: f64, L0: Mat },         // 构造时完成 L0 消元
    VoltageSource { channel: Channel, e: SourceFn },
    CurrentSource { channel: Channel, j: SourceFn },
    Dynamic(Box<dyn LinearElementOp>),
}

enum Device {                      // tagged union，变体自带参数；这里只写相数，其余参数见「器件的统一定义」
    Generator { n: u32 },
    Vsc { n: u32 },
    Lcc { n: u32 },
    Dynamic(Box<dyn DeviceOp>),
}

struct Slab<T> {
    entries: Vec<Entry<T>>,      // 槽位；下标就是句柄里的 index
    free_head: Option<u32>,      // 空闲链头；每个空位的 next 指向下一个空位，链尾为 None
    len: u32,                    // 占用槽位数
}

enum Entry<T> {
    Vacant { next: Option<u32> },
    Occupied { value: T },
}
```

`ElementData` 只分「线性元件」与「器件」两类，编译层的顶层分支因此仍可穷举。`Box<dyn LinearElementOp>` 变体在 `LinearElement` 里、`Box<dyn DeviceOp>` 在 `Device` 里：顶层只做「线性 / 器件」二分，动态扩展在各自 union 内部，外层不感知具体扩展类型。

只含内置变体时，`Netlist` 是纯数据：`Netlist`、`Slab`、`Node`、`Element` 的成员全公有，库里库外都能直接构造、读写与序列化；`World` 内部那一份只经编辑方法修改（见「编辑」）。`Dynamic(Box<dyn ...>)` 是进程内扩展：trait object 不能直接序列化，含动态变体的网表要存档，必须由上层按「类型 id + 参数 blob + 工厂」重建；没有工厂时，导出接口应返回诊断，而不是写出坏档。接口上的 `clone_box` 保证网表仍可按值复制。

节点与元件放在 `Slab` 里而不是普通数组里，是因为编辑器会大量删除。空位用索引链串成空闲表（与 Rust 的 slab 容器同一套做法）：插入弹空闲链头（链空时追加），删除把槽位推回链头。分配不记代数，所以删除前发出的旧句柄与复用后的新对象无法区分：槽位还空时它被拒绝，槽位被复用后就静默指向新对象。遍历一律按索引升序，确定性不依赖哈希或分配顺序。`Slab` 与句柄一起放在 `ids/` 里；编译期产物每次重建都重新排紧，用稠密数组即可，不需要空闲链。

端子是元件与网络的接口，不是独立对象：`ElementTerminal` = (元件, 端子序号)，`terminal_id` 就是 `Element.terminals` 的下标。`Element.terminals[i]` 给出第 $i$ 个端子接的节点，`Node.terminals` 反向给出节点上挂了哪些端子；未连接的端子取 `None`，且只有 `TerminalSpec.floating` 为真的端子（如接地网络的参考端子）允许如此；器件端子恒不可悬空。端子个数与含义由 `ElementData` 的类型决定：线性元件由 `fill_element_spec` 填出的端子表给出（电阻与独立源 2 个；电阻网络、电容网络 $n+1$ 个，即参考端 + $n$ 个输入；互感网络 $2n$ 个，即 $n$ 对），器件由 `fill_device_spec` 填出的端子表给出；两种声明都以 `spec.terminals.len()` 为准（见「线性元件的统一定义」「器件的统一定义」）。多端口网络的端口电压与端口电流就是它的未知量与方程。

**参考方向。** 端子的参考电流方向一律向内：端子的电流定义为从所接节点流入元件。两端元件的电流未知量就是端子 0 上的向内电流（从端子 0 经元件流向端子 1），装配时它在端子 0 的节点行取 $+1$、在端子 1 的节点行取 $-1$；KCL 行即「从该节点流入各元件的电流之和为零」，每个元件的各端子电流之和自动为零、不另列方程。$n$ 端口网络的第 $k$ 个端口电流以流入第 $k$ 个输入端子、经参考端子返回为正，参考端子不另设未知量。快照 `branches` 的支路电流沿用同一方向。源值不属于端子电流：恒流源槽的 $z$ 按「注入网络」为正（见 `simulation.md` 的换流器一节），所以它在正端的向内电流是 $-z$。

**化简。** 删除留下的空洞使句柄稀疏，需要连续编号时调 `netlist.compact() → Remap` 做碎片整理：节点与元件各自按现有索引顺序把占用槽位重排为 `0…n-1`，同步改写 `Node.terminals` 与 `Element.terminals` 里的双向句柄，清空空闲链。改写后节点上的 `Set<ElementTerminal>` 按键重排，维持有序不变式。被移动的对象只是换了槽位，句柄随之改变，`Remap` 由旧 `index` 索引：该 index 当前占用则给出新句柄，是空位则为 `None`，调用方必须据此换掉手里全部句柄。因为句柄不带代数，没被 `Remap` 覆盖的旧句柄如果在新编号下正好落在某个占用槽位上，就会静默指向别的对象，而不是报错。化简只改编号，不改拓扑与参数。`World` 里的网表只暴露只读引用，对内部网表做化简要走 `world.compact()`（见「编辑」）。

元件按「进入哪一个矩阵」分类：

| 类别 | 成员 | 通道 | 引入的未知量 | 去哪 |
|:--|:--|:--|:--|:--|
| 无源 | `LinearElement` 中的电阻、电容、电阻网络、电容网络、电阻-互感网络 | 两个通道各装配一次 | 支路/端口电流，互感网络还可能有状态 | $\mathbf K$、$C$ |
| 独立源 | `LinearElement` 中的恒压源、恒流源 | 由参数指定一个 | 支路电流 | $\mathbf K$、$E$ |
| 器件 | 发电机、换流器（`ElementData::Device`） | 由器件自己的源槽决定 | 无 | 界面 |

- 无源元件的定律与通道无关，同一份参数在两个通道各进一次系统；源必须显式声明通道，因为同一源值在两个通道上的物理意义不同。
- 动态变体没有固定类别：`LinearElement::Dynamic` 由 `channels` 与 `compile_plan` 生成的 E 源槽决定落在上表的哪一类，`Device::Dynamic` 仍只进界面。
- 线性元件的清单、计划与系数都由 `LinearElementOp` 给出：内置变体与 `Dynamic` 变体走同一条编译路径，求解层不按变体分支。
### 开关

core 没有开关变体，也没有开关状态槽或开关表。开关是上层应用用已有原语和拓扑编辑组合出来的：

- **理想开关**由结构实现。合闸是一个零阻抗连接：可以用 `R = 0` 的 `Resistor` 支路，也可以把相关端子改接到同一个节点（节点合并）；分闸是断开这个连接，即移走/删除零阻抗支路，或把端子改接到一个只挂这条支路的私有节点。合、分都改网表连接，走 `connect` / `disconnect` / 增删元件，按结构级重建。`R = 0` 的支路仍受「零阻抗回路」检查约束；若并联的理想触点可能形成零欧环，上层应在触点支路里串一个小电阻。
- **非理想开关**由电阻实现。合闸用有限小电阻，分闸用有限大电阻（等价于小电导）；它就是一个普通的 `Resistor`，开合等价于改 $R$ 参数：不跨 0 时是数值级，跨到 0 时按 `Resistor.R == 0` 的零阻抗边界升为结构级。
- **断路器**是上层的组合：理想开关部分按上面的结构方式开合，串联小电阻与并联小电容是普通的 `Resistor` / `Capacitor` 常驻。多刀多掷、联动只是上层对一组端子/支路做批量编辑，最后调一次 `finish_edits` 原子提交。
- 开关位置属于网表拓扑，不在 `State` 里；core 的 `State`、`Compiled`、`Layout`、快照与事件表都不再有开关状态。上层自己维护开关模型、初始位置与显示；`reset` 不会恢复初始开关位置，需要上层重新施加。
- 开关事件（保护、联锁、定时操作）由上层在步界切分 `advance`，把一批连接编辑提交后再继续推进；core 不内置断路器事件。

### 通道

`Channel` 目前是直流与交流两个实例：

```rust
enum Channel { Dc, Ac }
```

直流通道就是取 $\omega = 0$、限制在实数域的同构系统；交流通道是复数系统。装配与求解代码对「实/复标量」各实例化一次（见「两个通道」）。

若将来要加谐波分量，把 `Channel` 从枚举扩展成「频率偏移 + 实数/复数 + 是否激活」的描述子即可，装配代码本来就是对通道实例化的。

### 线性元件契约

线性元件不进界面：它在编译层声明自己引入的未知量，在结构化规划时生成方程，在数值层把方程装进 $\mathbf K$、$\mathbf C$、$\mathbf E$。它向 core 提供三件事：

- **声明**：单通道的一份清单——完整展开的端子表（含哪些端子可悬空）、参与哪些通道、未知量与状态量的条数、参数元数据。
- **结构计划**：生成这个元件的线性方程，并把它们编译成装配计划——每条 K/C/E 系数的位置、支路电流在 KCL 行里的贡献、电压定义边（供结构检查）、E 的源槽。只依赖拓扑、填出的声明与参数里的**结构谓词**（如 $R=0$、$\mathbf L_0$ 的零模式与秩），与 $\Delta t$、格式、$\omega$ 及连续量的具体取值无关；结构不变时可以跨数值分解、跨步复用。声明与计划骨架一起构成该元件的结构指纹，用于自动分级。
- **数值系数**：按 R、L、C、$\Delta t$、积分格式、$\omega$ 与 $t$，把 K/C 数值和 E 列上的源值写进计划；含源槽的元件每步刷新一次源值。

清单只描述单通道的一份。无源元件的 `channels` 是两个通道，编译层按通道各复制一份槽位与计划；独立源只声明一个通道。每个通道上，元件新增的未知量数等于它新增的方程数。

### 线性元件的统一定义

与器件同构：一个 tagged union、一个对象安全的 `LinearElementOp`、一份由实例填写的 `ElementSpec`。`ElementData` 只做「线性 / 器件」的二分，动态变体在各自 union 内部。接口不照搬 `DeviceOp` 的 `sources`/`residual`：线性元件不参与界面 Newton，它的方程由 `compile_plan` 变成 K/C/E 的计划，再由 `fill_coefficients` 填数值。接口只有三类动作——声明条数、生成方程、填数值；`equations`/`excitations`/`checkEdges` 没有各自的声明方法，它们都是 `compile_plan` 生成方程时的副产物，源值也只是 E 列上的一个系数。`clone_box` 只是对象复制的样板。

```rust
enum LinearElement {
    Resistor { R: f64 },
    Capacitor { C: f64 },
    ResistorNetwork { R: Mat },
    CapacitorNetwork { C: Mat },
    MutualNetwork { l0: f64, L0: Mat },         // 构造时完成 L0 消元
    VoltageSource { channel: Channel, e: SourceFn },
    CurrentSource { channel: Channel, j: SourceFn },
    Dynamic(Box<dyn LinearElementOp>),
}

trait LinearElementOp {
    fn fill_element_spec(&self, spec: &mut ElementSpec);
    fn compile_plan(&self, spec: &ElementSpec, ctx: PlanCtx, plan: &mut ElementPlan);
    fn fill_coefficients(&self, ctx: StampCtx, plan: &ElementPlan, out: &mut Coefficients);
    fn clone_box(&self) -> Box<dyn LinearElementOp>;   // 让 Netlist 仍可复制
}
```

`clone_box` 是对象安全的克隆（`Clone` 本身不能用于 `dyn`）。动态变体的存档限制见「网表」。

`ElementSpec` 只描述「这个元件有几个端子、在哪些通道、多少条未知量/状态、参数是什么」：

```rust
struct ElementSpec {
    name: &'static str,
    terminals: Vec<TerminalSpec>,     // 完整展开；位置即端子序号
    channels: ChannelMask,            // 直流 | 交流 | 两者
    params: Vec<ParamMeta>,           // (name, Type, bounds)：校验与表单，不存值
    unknowns: u32,                    // 每通道支路/端口电流条数
    states: u32,                      // 每通道状态量条数（互感网络）
}
```

`unknowns + states` 就是每通道的方程条数：每个未知量/状态各生成一条方程，不在这里逐条列出。方程、E 源槽与检查边都由 `compile_plan` 生成：它写线性方程时顺带记下哪些行是零阻抗边或理想电压源边、哪些列是 E 的源槽。于是 `ElementSpec` 里没有 `equations`、`excitations`、`checkEdges` 三张表。

填写约定与 `fill_device_spec` 相同：进入时 `spec` 内容未定义，实现先 `spec.clear()`，再按固定顺序 push；`spec` 是跨元件复用的暂存，容量增长一次后不再分配。`fill` 是纯函数，只读 `self`，不读网表、不取时间；检查由 `check` 拿填好的清单统一做（参数范围、容量上限、端子能否悬空）。`fill` 只做容量防御：会决定条数的参数超限时不展开，置溢出标记，避免先把暂存撑大。

初始值统一取零，不在声明里带初值规则；互感网络的磁通状态也从零开始。电阻-互感网络在构造时完成静态分析（见「静态元件分析」），`fill_element_spec` 只读它算好的状态条数；`compile_plan` 直接消费分析结果生成方程，`fill` 里不做线性代数。

**计划与系数。**

编译层分两遍用同一份暂存：

1. 第一遍按 `ElementId` 对每个元件 `fill` 一次，只读端子数与各条数，给未知量、状态、方程行编号；
2. 第二遍再 `fill` 一次，随即对每个参与的通道调用 `compile_plan`。它在给定的行/列槽位上直接生成这个元件的线性方程，并把 K/C/E 的位置、电压定义边的标记与 E 的源槽写进 `ElementPlan`；声明用完即弃，只留下计划。

`PlanCtx` 给出该元件在块内的端子节点电压槽、电流/状态槽、方程行槽、通道，以及源槽的分配器；`StampCtx` 再给出 $\Delta t$、格式、$\omega$ 与当前 $t$。`compile_plan` 只依赖拓扑、填出的声明与参数里的结构谓词；换 $\Delta t$、格式、$\omega$ 与不跨结构谓词的参数时不重做。计划骨架是结构指纹的一部分，`modify_element` 用它判断是否需要重编译（见「结构指纹与改动分级」）。`fill_coefficients` 在数值分解时调用，按参数与当前积分格式把数值写进计划的 K/C 位置；E 的系数（0/$\pm1$）在计划阶段就定下，E 列的源值也由它按 $t$ 写入。含源槽的元件在每步再调用一次 `fill_coefficients` 刷新源值（只重写该元件的少量固定项），不含源槽的元件不在每步出现；计划把这些元件标出来，`Compiled` 收成一张小表，每步只遍历它。动态变体的虚调用因此只与元件数、源数成正比，不在逐未知量处。

各变体的条数如下（$n$ 为端口数；每个未知量/状态各生成一条方程，无源元件的清单在两个通道各复制一份）：

| 变体 | 端子 | 每通道未知量 | 每通道状态 | 通道 |
|:--|:--|:--|:--|:--|
| `Resistor` | 2 | 1 电流 | 0 | 两通道 |
| `Capacitor` | 2 | 1 电流 | 0 | 两通道 |
| `ResistorNetwork` | $n+1$ | $n$ 电流 | 0 | 两通道 |
| `CapacitorNetwork` | $n+1$ | $n$ 电流 | 0 | 两通道 |
| `MutualNetwork` | $2n$ | $n$ 电流 | 额外状态量（构造分析给出；$\mathbf L$ 可逆时为 0） | 两通道 |
| `VoltageSource` | 2 | 1 电流 | 0 | 参数指定一个 |
| `CurrentSource` | 2 | 1 电流 | 0 | 参数指定一个 |

`MutualNetwork` 的状态数与方程模板由构造函数里的消元得到（见「静态元件分析」）。core 不含开关：理想开关由上层的拓扑编辑实现，非理想开关用普通 `Resistor` 表示，见「开关」。

**扩展。**

内置变体各实现一份 `LinearElementOp`；`LinearElement` 自身也实现它，方法体按变体穷举分派，`Dynamic` 变体把各方法直接转发给内层对象。`ElementData` 不实现这个接口，它只决定「进 $\mathbf K$」还是「进界面」；新增一个线性元件时，`LinearElement` 的 match 漏接一个变体编译不过，而外部类型不需要改 match。

`Dynamic` 变体让宿主可以在 core 之外定义新线性元件，代价是失去穷举检查、每次遍历多一次虚调用，以及存档需要工厂（见「网表」）。实现必须与内置变体一样确定性、无 I/O、无时间/随机、不 panic；声明与求值不一致时由 `check`、调试断言与单测兜住。

**新增一个线性元件。**

1. 内置变体加一个 `LinearElement` 变体（参数内联），外部类型直接实现 `LinearElementOp`；
2. 实现 `fill_element_spec`：端子、通道、未知量/状态条数、参数元数据，顺序固定且只依赖参数；
3. 实现 `compile_plan`：生成线性方程，标出电压定义边与 E 源槽；参数跨结构边界时（如出现零阻抗）要把对应标记写进计划骨架，自动分级才认得出来（「结构指纹与改动分级」）。再实现 `fill_coefficients`，同时填 K/C 与源值；
4. 内置变体在 `LinearElement` 的 match 里接上——漏接一个变体编译不过；外部类型用 `Dynamic` 包起来；
5. 补单测：计划行数 = `unknowns + states`、端子数、计划位置与数值、检查边/源槽、源值、`clone_box`；对每个结构谓词取边界两侧各测一次，确认 `modify_element` 判为结构级，而不跨边界的参数改动判为数值级。

求解层、界面层、步进层都不用改：它们只认计划、系数向量与 `ElementData` 的顶层分类。

### 器件契约

器件不进 $\mathbf K$，只通过界面参与。它向编译器声明，并在每步向界面提供：

- **声明**：完整展开的端子表；界面未知量（每维是实还是复，含初值规则）；源槽（通道、恒压/恒流、跨接的端子对、独立还是未知量）；测量（要读的节点电压/支路电流，含通道与端子对/源槽）；快照列。声明由器件实例用 `fill_device_spec` 填出，展开规则属于器件自己；相数是变体自己的参数，core 没有全局相数。
- **逐步**：在给定输入下算出源值 $\vec z$、残差 $\vec F$、局部 Jacobian。输入只有：本器件上一步与本步的界面未知量、上一步与本步的测量值、$\Delta t$、积分格式。

两条不变式：

1. 器件贡献的残差条数等于它的界面未知量维数。未知量是实还是复就看它落在实域里的维数（复数量算两维），维数按器件填出的声明求和。
2. 源值本身是未知量时才进 $\vec u$，否则只是 $\vec u$ 的函数。发电机属于后者（电动势由 $\delta,\Omega$ 按相显式给出，2 个未知量、2 条残差，与相数无关）；换流器属于前者（源值要由方程定出，$n$ 相 VSC $2n+3$ 个未知量、$2n+3$ 条残差，$n$ 相 LCC $2n+2$ 个、$2n+2$ 条）。这条规矩使得「源值 = 表达式」可以直接成为 Newton 的方程，不需要在界面内部再套一层不动点。

器件之间没有直接耦合：所有耦合都走「测量 → 源值」这条路径，所以界面的稀疏结构可以由「谁读写哪个求解块」静态导出（见「耦合分量」）。

以上是器件对 core 的义务。这些义务在代码里的统一形态——`Device` tagged union（变体自带参数）、`DeviceOp` 接口（声明、两个求值函数与克隆）——见「器件的统一定义」，新增器件只需要动那一处。

### 器件的统一定义

「器件契约」说的是义务，这里说的是形态。器件在物理上千差万别，但对 core 只有一种用法：编译期声明槽位，运行期回答两个问题——源值是多少、残差与局部导数是多少。所以不给每个器件写特例，而是所有器件共用一个 tagged union、一个 `DeviceOp` 接口，声明也由器件自己填写。

**类型与接口。**

```rust
enum Device {                        // tagged union，变体自带参数
    Generator {
        n: u32,
        Φ: f64,
        p: u32,
        J: f64,
        D: f64,
        k_g: f64,
        P_m: f64,
        T_max: f64,
        // 其余参数略
    },
    Vsc {
        n: u32,
        β: f64,
        K_I: f64,
        τ_i: f64,
        P_max: f64,
        I_max: f64,
        P_loss: f64,
        U_dc_ref: f64,
        // 其余参数略
    },
    Lcc {
        n: u32,
        N: u32,
        α_min: f64,
        α_max: f64,
        I_max: f64,
        P_loss: f64,
        γ_ref: f64,
        // 其余参数略
    },
    Dynamic(Box<dyn DeviceOp>),
}

trait DeviceOp {
    fn fill_device_spec(&self, spec: &mut DeviceSpec);
    fn sources<'a>(&self, ctx: SourceCtx<'a>) -> (&'a [f64], &'a Mat);              // z、∂g/∂u
    fn residual<'a>(&self, ctx: ResidualCtx<'a>) -> (&'a [f64], &'a Mat, &'a Mat);  // F、∂F/∂u、∂F/∂y
    fn clone_box(&self) -> Box<dyn DeviceOp>;      // 让 Netlist 仍可复制
}
```

`DeviceOp` 是对象安全的 trait，下文按代码名写。`SourceCtx`、`ResidualCtx` 见「求值接口」。

每个变体各实现一份 `DeviceOp`；`Device` 自身也实现它，方法体就是按变体穷举分派，`Dynamic` 变体直接转发给内层对象。于是编译层与界面层只认 `DeviceOp` 的方法，不问具体变体。

`Device` 是 tagged union，参数内联在变体里，标签与参数由类型本身绑死：不另设 `kind` 与 `params` 两个字段，就不存在「标签与参数对不上」或序列化时两份数据各自校验的问题。变体里只放参数值；字段含义、上下界与表单标签由声明逐项给出，声明不参与存数据。相数 $n$ 是每个变体的第一个参数，但 core 不规定端子数怎样依赖 $n$：由 `fill_device_spec` 按参数给出完整清单。所以相数不是全局配置，改一个器件不牵动其他器件，一个器件也可以同时有多组比例不同的端子（如 $2n$ 相转 $n$ 相）。参数分两类，失效等级不同（与「失效与重建」一致），但等级不需要调用方声明：**结构类**（端子、相数、端口通道，以及任何改变填出清单的参数）改变 `DeviceSpec`，`modify_element` 对比新旧声明后自动判为结构级，其中改变端子数的不能原地替换，需删掉重加；**数值类**（增益、限幅、惯量、给定值）不改变填出的清单，只改界面残差，不触发任何分解、不动槽位——「编辑」里用 `modify_element` 换一份 `Device` 数据时，库比较两份 `fill_device_spec` 的结果，得到的就是这一条。

**声明：由器件填写，不是静态模板。**

```rust
struct DeviceSpec {
    name: &'static str,
    terminals: Vec<TerminalSpec>,      // 完整展开；位置即端子序号
    params: Vec<ParamMeta>,            // (name, Type, bounds)：校验与表单，不存值
    unknowns: Vec<Unknown>,            // 每维：(name, 实|复, 初值规则)
    sources: Vec<SourceSlotSpec>,      // 每槽：(name, 通道, 恒压|恒流, 正端, 参考端, 独立|未知量)
    measures: Vec<MeasureSpec>,        // 每项：(节点电压|支路电流, 通道, 端子对/源槽)
    snapshot: Vec<ColumnSpec>,         // 每列：(code, 实|复, 单位)
}
```

`terminals` 是完整展开的端子表，`sources` 用其中两个下标指出跨接的端子对；位置关系就是序号，没有隐含的成对规则。`unknowns` 的维数按「实 1、复 2」求和，`sources` 与 `measures` 的维数同理，快照则按列数；于是 $n_u$、$n_z$、$n_y$ 与快照列数都直接从填好的清单读出。

约定：`fill_device_spec` 负责把 `spec` 写成完整的一份清单——进入时内容未定义，实现先 `spec.clear()` 清空各 `Vec`，再按固定顺序 push。`spec` 是一份可复用的暂存，编译层按 `ElementId` 升序对每个器件「清空 + 填写」，填完读出槽位就把内容丢掉，下一个器件接着用；容量增长一次之后不再分配。`fill` 必须是纯函数：只读 `self`、不读网表、不取时间、不依赖全局状态，结果只由参数决定。检查不放在 `fill` 里：`check` 拿到填好的清单后统一做参数范围、容量上限与一致性校验。`fill` 自己只做一个防御：展开前按容量常量检查会决定清单长度的参数（相数、桥数等），超限时不展开、置一个溢出标记，避免非法参数先把暂存撑大；诊断仍由 `check` 统一给出。

不用「固定组 + 每相一组」的模板，是因为模板把展开规则钉死成「一份固定项 + 每相一份」，所有维数只能是「固定项 + 某个每相项的 $n$ 倍」。$2n$ 相转 $n$ 相的机器一组端子有 $2n$ 相、另一组有 $n$ 相，比例不是 $1:n$，模板表达不出来，只能给每个器件加特例；在 `fill_device_spec` 里写一个循环就行。core 只数填好的条数，不关心器件按什么规则展开。

也没有采用「每个字段一个 fill getter」：那样每个字段都要重算一遍展开逻辑，端子序号与源槽引用的端子对容易对不上；一次填完整份清单，所有字段来自同一遍展开，序号天然一致。代价是每次编译对每个器件走一遍完整清单，而编译只在结构变化时发生，不在仿真热路径上。

编译层对每个器件：填写声明 → 读端子数与各维 → 检查不超过容量上限 → 按 `ElementId` 顺序编号得到 `DeviceSlots`；同时把 `sources` 解析成 $\mathbf B$ 的列（写哪块、跨哪两个端子），把 `measures` 解析成 $H_y$ 的行（复量占相邻两行），把快照列的 code 与单位按顺序拷进 `Compiled`。声明本身是编译期暂存，不进快照、不随步进保留。槽位长度由填出的清单决定，所以不同相数、不同端子结构的器件天然有不同的 $n_u$、$n_z$、$n_y$：

```rust
struct DeviceSlots { u: Range<u32>, z: Range<u32>, y: Range<u32>, snapshot: Range<u32> }
```

界面的耦合图因此完全由声明导出：两个器件是否耦合，看它们的槽位落在哪些块上，不问器件代码。声明还顺带承担三件原本散在代码里的事：参数上下界校验、快照列的顺序、上层表单的字段清单（表单用一份默认参数的实例填一份声明即可）。

**求值接口。**

两个函数共享同一份只读上下文，但上下文类型分两级——第一遍拿不到本步的 $\vec y$，所以「源值不许依赖本步测量值」在类型层面就成立：

```rust
struct SourceCtx<'a> {              // 无本步 y
    t: f64,
    dt: f64,
    scheme: Scheme,
    u: &'a [f64],
    u_prev: &'a [f64],
    work: &'a mut Work,             // 求值暂存
}

struct ResidualCtx<'a> {            // SourceCtx 再加上本步的 y
    source: SourceCtx<'a>,
    y: &'a [f64],
    y_prev: &'a [f64],
}
```

两个求值函数把结果写进上下文的 `work`，返回的是指向其中源值/残差与局部导数的借用视图，所以这两遍求值不分配。

`self` 已经带上了器件参数，上下文里不再放 `device`。求值由 `DeviceOp` 的方法给出：同一份上下文交给具体变体的实现，只有一层分派，函数体里没有标签判断。

- 源值只许依赖 $\vec u$ 与本器件上一步的量。所以「一次残差求值」里的一遍「先算全部 $\vec z$、再统一算 $\vec y = \vec y_0 + H_y\vec z$」是合法的，界面里没有内层不动点。VSC/LCC 的源值本身就是未知量（投影，$\partial g/\partial u$ 是单位块），发电机源值是 $(\delta,\Omega)$ 的显式函数，都满足。若将来某个器件的源值必须依赖本步测量值，那它就不符合契约——正确的做法是把源值提升为未知量并补一条残差，而不是在界面里套迭代。
- 残差只读本器件自己的 $\vec y$ 切片，条数必须等于声明里 `unknowns` 算出的维数。`residual` 需要 $\vec y$ 才能调用，所以这项一致性由调试断言与单测保证。器件代码里没有网络索引，也不知道自己落在哪一块；$\vec y$ 与 $H_y$ 的复合由 `interface` 做（见「两级链式法则」）。
- 三个局部导数都是小稠密的矩阵（$n_u\times n_u$、$n_u\times n_y$、$n_z\times n_u$），维数由声明给出，按编译层算出的上界在所有器件之间分配一份暂存，必须解析给出。中心差分在限幅、饱和与 $|U|\to0$ 附近失真，而界面收敛判据恰恰要在那些地方可靠。

`work` 是按「器件数 × 声明维数上界」一次性分配的暂存，两遍求值都不产生堆对象；上界由填出的声明算出，并受容量常量的上限约束，某器件的相数或端子数超限时在检查阶段报诊断。两遍都按 `ElementId` 升序遍历同一组器件，保证逐位可重放。

**现有三个变体。**

$n$ 为器件的相数，$\theta_k = -2\pi k/n$ 为第 $k$ 相的相位偏移（见 `simulation.md` 的「n 相」）。三个变体的 `fill_device_spec` 都把各自的端子、未知量、源槽与测量按 $k$ 升序展开——这是变体内部的约定，不是 core 的规则。VSC/LCC 的端子相优先排列：第 $k$ 相交流端子在 $2k$、$2k+1$，直流端子在 $2n$、$2n+1$；发电机每相一对：

| 变体 | 端子 | 未知量 $n_u$ | 源槽 $\vec z$ | 测量 $\vec y$ | 残差 |
|:--|:--|:--|:--|:--|:--:|
| `Generator` | 每相一对（内电势节点、参考） | 2：$\delta,\Omega$ | 每相一个交流恒压源，值 $\omega_e\Phi e^{j(\delta+\theta_k)}$，显式给出 | 每相定子电流（复） | 2：$\delta$、$\Omega$ 的离散摆动方程 |
| `Vsc` | 交流每相一对 + 直流一对 | $2n+3$：$x_I$、$P$、交流电流（每相复）、直流电流 | 交流每相一个恒流源、直流一个恒流源，全为未知量 | 交流母线电压（每相复）、$U_{\rm dc}$、$I_d$ | $2n+3$ |
| `Lcc` | 同上 | $2n+2$：$x_r$、交流电流（每相复）、直流电压 | 交流每相一个恒流源、直流一个恒压源，全为未知量 | 阀侧电压（每相复）、$U_{\rm dc}$、$I_d$ | $2n+2$ |

$n=1$ 时 VSC 为 5、LCC 为 4。发电机只有 2 个未知量却有 $n$ 个源槽，正是「器件契约」第 2 条不变式要区分的情形：源值可以是未知量，也可以是未知量的显式函数。相数只属于这个器件，与其余网络无关——六相换流器与三相机、单相线路可以共存于一张图，只要端子连对了。

快照列同样由声明给出（「快照与布局」的 `devices` 段）：发电机 $\delta,\Omega,\omega_e,P_e,Q_e$，VSC $P,Q,U_{\rm dc},I_d,x_I$，LCC $\alpha,\gamma,U_d,I_d,P_{\rm ac},Q_{\rm ac}$。顺序即声明顺序，上层按 code 本地化，不解析字符串。

**新增一个器件。**

1. 新建一个类型承载参数：内置器件加一个 `Device` 变体（参数内联），外部器件直接有自己的类型；
2. 实现 `fill_device_spec`：完整展开的端子表、参数元数据与上下界、未知量、源槽、测量、快照列，顺序固定且只依赖参数；
3. 实现 `sources` 与 `residual`，含解析的 $\partial F/\partial u$、$\partial F/\partial y$、$\partial g/\partial u$，按填出的槽位下标循环；
4. 内置器件在 `Device` 的穷举 match 里接上 `DeviceOp`——漏接一个变体编译不过；外部类型用 `Dynamic` 包起来；
5. 补单测：Jacobian 对中心差分、残差条数 = 声明维数、快照列不越界、`clone_box`；相数类器件取 $n=1$ 与 $n=3$ 各跑一遍，再取一个端子比例不是 $1:n$ 的参数（如 $2n$ 相转 $n$ 相）验证展开不依赖模板。

`compile`、`solve`、`interface`、`run` 都不用改：槽位从填出的声明算，装配计划只认「源槽落在哪块、跨哪两个端子」，Newton 只认实向量维数。内置变体走 `enum` 分派而不是 trait object：对 `Device` 的 match 必须穷举（漏接变体编译不过）、遍历顺序确定、没有运行时间接调用，表单与本地化也只需用一份默认参数的实例填一份声明。`Device` 已含 `Dynamic(Box<dyn DeviceOp>)` 变体，其方法直接转发给内层对象，编译层与界面层完全不用改；动态器件因此没有穷举检查、每个器件每遍求值多一次虚调用（不在逐未知量处），并且存档需要类型 id、参数 blob 与重建用的工厂注册表（见「网表」）。内置变体仍走静态路径，不付这些代价。

### World 的组成

`World` 就是「一张电路图 + 它的仿真现场」。网表是它的内容，其余全是派生缓存：

```rust
struct World {
    netlist: Netlist,          // 内容：用户编辑的对象；只含内置变体时可序列化
    config: Config,            // 步长档位、容差、迭代上限等
    topoEpoch: u32,            // 网表结构版本，Layout 的有效性靠它；上层据此重取句柄与 Layout
    compiled: Compiled,        // 以下三份是缓存，可从网表重建
    numeric: Numeric,
    state: State,              // 仿真进度：时间、解、界面量、事件游标
}
```

| 成员 | 内容 | 生命周期 |
|:--|:--|:--|
| `netlist` | 节点与元件（含器件）、参数 | 每次编辑立即写入；结构检查与产物更新在 `finish_edits`（见「编辑」） |
| `Compiled` | 岛与参考点、求解块划分、未知量编号、行编号、装配计划、含源槽元件表、源槽/测量/界面槽的全局槽位、每块的符号分解、跳空判定 | `finish_edits` 判定为结构级时重做（按受影响的岛细化）；判为数值/右端/无时不动 |
| `Numeric` | 每块的 $K$、$C$、$E$、$B$ 系数、数值 LU、$H_y$ | 结构不变时的 RLC、$\Delta t$、$\omega$、格式变化（可按块、按通道细化） |
| `State` | $\vec x$、$\vec u$、$\vec z$、$t$、$\varphi$、$\omega$、$\Delta t$、格式、事件游标 | 每步更新 |

这个划分决定存档与重建的边界：`Compiled` 与 `Numeric` 随时可以由网表与配置重建，`State` 是仿真进度、只能保存或从初值重来，所以存档 = `netlist` + `State`（网表含动态变体时还需要上层的重建工厂，见「网表」）。三份产物分开存放，步进代码只读 `Compiled` 的编号与 `Numeric` 的系数，不回看网表拓扑；含源槽元件的源值刷新只按 `Compiled` 的源表读取少量参数，不遍历网络。

## 编译与线性部分

### 求解块

一块 = (岛, 通道)。岛之间没有线性耦合，通道之间也没有线性耦合，所以 $\mathbf K$ 天然是块对角的。按块保存、按块分解、按块失效：

- 改一个岛的接线只重做那个岛的符号与数值分解；
- 更新 $\omega$ 只重做交流块的数值分解，直流块不动；
- 某块因跳空不存在时，它既没有未知量也没有分解（见「编号、装配计划与跳空」）。

这是对「每个通道一个 $\mathbf K$」的实现细化，不改变模型：全局的 $\mathbf K$ 就是各块矩阵的直和，$\vec b$、$\vec x$ 按块的槽位拼接。

### 拓扑与参考点

并查集求岛。所有接地点接到同一个接地网络，因此含接地点的岛合并为一个岛；接地网络本身是一个「参考端子悬空」的电阻网络，其悬空端就是这些岛的电压参考点。不含接地点的岛任选一个节点作为参考点——这是代数上的规范选择，与物理接地无关。

参考节点不设电压未知量、不列 KCL 行；岛内其余每个节点各一个电压未知量、一条 KCL 行。

### 结构检查

- 方阵性：每个元件「新增未知量 = 新增方程」按声明与计划核对。线性元件在 `check` 生成的临时计划里比较行数与 `unknowns + states`；器件由声明保证，残差条数的一致性由调试断言与单测核对。内置变体由构造保证，动态变体在运行期核对。
- 理想电压源回路与零阻抗回路：边来自各元件 `compile_plan` 写进计划的电压定义边，以及器件源槽里的恒压源槽；$R=0$ 的元件把这些边标成零阻抗。理想开关合闸后表现为零阻抗连接（通常是一条 `R=0` 支路），因此走同一条检查；它没有独立的开关状态，不存在按状态切换的边。`check` 为拿这些边会生成一份临时计划（编号用临时槽位），用完丢弃，`finish_edits` 正式重建时再生成一次。在「零阻抗边 + 电压源边」构成的图上找环，报错并给出环上的元件。两台不带定子电阻/电抗的发电机并接同一母线就属于这种情况。
- 端子与索引：端子个数与声明一致（线性元件取 `fill_element_spec`、器件取 `fill_device_spec` 填出的端子表，并检查各维在容量上限以内）、端子引用的节点存在、`Node.terminals` 与 `Element.terminals` 双向一致、可悬空端子之外不得取 `None`；句柄下标在界内且槽位占用、参数在各自的 `params` 声明范围内。这类基本检查一律汇总成诊断列表而不是遇错即停，便于上层一次性高亮所有问题。

### 静态元件分析

只对电阻-互感网络做。参数以 $l_0$ 与 $\mathbf L_0$ 的形式输入（$\mathbf L = l_0\mathbf L_0$），消元只对 $\mathbf L_0$ 做，避免浮点误差混进变比这类整数关系。该分析在 `MutualNetwork` 的构造函数里完成（用稠密消元），结果（状态条数、方程模板）保存在元件里；`fill_element_spec` 只读条数，`compile_plan` 直接消费模板，构造与检查都不再重做消元。反序列化或直接替换数据时也走同一构造函数（或把分析结果一并存下），保证声明与计划一致。消元结果同时决定结构指纹：$\mathbf L_0$ 的零模式或秩一变，状态条数与方程模板就变，`modify_element` 自动判为结构级；只缩放 $l_0$ 不改这些，仍是数值级。消元结果给出该网络的「未知量与方程清单」：

- 秩亏部分每行给一条电压约束；
- 满秩部分每行给一个状态量与一条状态-电压方程、一条状态-电流约束；
- 若 $\mathbf L$ 可逆，直接以端口电流为状态量，不另引入状态。

电容网络、电阻网络没有状态，只有端口电流；电容的电压可以从上一步的 $\vec x$ 直接取出，所以电容也不需要额外状态量。

### 编号、装配计划与跳空

- 每块内按「节点电压、支路电流、状态」编号未知量，按「KCL 行、元件方程行、源约束行」编号方程。符号排序只做块内重排，不改变这种逻辑分段。
- 线性元件的计划由 `compile_plan` 生成：把每个元件的每条方程编译成「往 K 的哪些位置、C 的哪些位置写哪些系数，往 E 的哪一列写 0/$\pm1$」，同时分配 E 的源槽并标记电压定义边。计划只依赖拓扑、填出的声明与参数里的结构谓词，与 $\Delta t$、格式、$\omega$ 及连续量的取值无关；计划骨架也是 `modify_element` 判断要不要重编译的依据（见「结构指纹与改动分级」）。数值由 `fill_coefficients` 按 $\Delta t$、$\omega$、格式与 $t$ 填入（含 E 列的源值），所以换格式、换步长只重跑系数填充，不重新生成计划。
- 源槽来自两处：线性元件在 `compile_plan` 里分配的 E 槽，与器件 `DeviceSpec` 的源槽；测量只来自 `DeviceSpec`。两者都在编译层解析成具体列/行（复数量解析成相邻两行）。
- **跳空判据是结构性的**：某块上不存在任何源槽（独立源或器件源）、也没有任何测量引用它，且该通道初值为零，则该块恒为零，不装配、不分解、不占槽位。纯交流岛没有直流源槽（发电机的内电势只有交流通道的源槽），直流块被跳过；纯直流线路的交流块同理。按「有没有源槽、有没有测量」而不是「源值是否为零」判断，是为了不在源值穿过零时改变语义；代价只是少数恒零块仍被装配。跳空只在结构层决定，不随步进变化；编辑使某块的源槽或测量出现/消失时，结构指纹变化，跳空随之重判。

### 结构指纹与改动分级

不同编辑的代价差别很大：改一个电阻值只需重填系数并重做数值分解，把同一个电阻改成 0 却会改变零阻抗边图与结构检查的结果；改互感网络的 $l_0$ 是数值级，改 $\mathbf L_0$ 的秩会改变状态条数、编号与计划。调用方不该知道这些区分。`modify_element` 在替换 `ElementData` 之前，用旧数据与新数据各生成一份**局部试探产物**，从结构到数值逐层比较并取最高失效等级（结构 > 数值 > 右端 > 无）。所谓**结构指纹**，就是该元件的声明加上计划骨架（对器件则只是声明）；它与具体句柄、全局槽位和数值系数无关。

1. **声明层**。用 `fill_element_spec`（线性元件）或 `fill_device_spec`（器件）各填一份声明，比较端子数与悬空标志、通道、每通道未知量/状态条数；器件再比未知量维数（实/复与初值规则）、源槽、测量与快照列（条数、顺序、code 与单位）。任一项不同即结构级。任一边的声明带溢出标记时不做细化，直接留结构级并让 `check` 报诊断。端子数不同不由分级处理：`modify_element` 直接拒绝，要求删掉重加。
2. **计划层**。对线性元件，在同样的声明结构上用**零基址的局部槽位**调用 `compile_plan`，比较两份 `ElementPlan` 的骨架：每条方程在 K/C/E 上的相对位置、KCL 贡献、电压定义边与零阻抗标记、E 源槽（通道、恒压/恒流、端子对）与 E 上的 0/$\pm1$ 系数。位置按本元件内部编号，源槽按本元件申请顺序重编号，所以比较与全局槽位、句柄无关。骨架逐项比较，不依赖哈希或指针；不同即结构级；`Linear` 与 `Device` 顶层分支互换一律是结构级。
3. **系数层**。骨架相同，再用同一个 `StampCtx`（当前 $\Delta t$、格式、$\omega$、$t$）对新旧数据在每个参与通道上各调一次 `fill_coefficients`，逐位比较本元件那份 K/C 系数。有不同即数值级——这是「重新 `solve`」的情形。
4. **源值层**。K/C 相同、只有 E 列的源值不同（例如改独立源的幅值/波形），是右端级；没有 E 源槽、K/C 也相同，是「无」。器件没有 K/C，声明相同即「无」；器件数值参数由界面每步直接读取，也不需要重建。

比较的次序就是等级的次序。比较的对象是两份数据能产生的声明、计划与系数，不要求 `ElementData: PartialEq`，也不逐字段看参数：源函数这类不可直接比较的值，由 `fill_coefficients` 在采样点上体现；两个函数在当前 $t$ 恰好同值时判为「无」也没关系，含源槽的元件每步刷新会读新数据。**结构级必须保守**：声明或计划只要有一点不同就不得判低。等级偏保守只是多重建一次，偏乐观才会算错；系数层与源值层因此可以用当前上下文比较，不必追求对所有未来上下文成立——若某个参数的影响只在另一种格式或另一种 $\Delta t$ 下显现，那些格式/步长变化本身已经要求重做数值分解（见「失效与重建」），届时会读到新参数。上下文取 `World` 当前的配置与状态；尚未编译过的 `World` 取配置默认值与初值，两侧用同一上下文，比较的只是新旧数据的差。

局部试探产物每次编辑只算一个元件，不碰全局槽位，也不依赖 `Compiled` 是否最新，所以 `modify_element` 在编辑当下就能累计 `dirty`；`finish_edits` 仍按这个累计等级走原来的提交流程。增删元件、改接线、化简与装载是显式结构操作，不走探针，直接置结构级。探针只读新旧 `ElementData` 与临时缓冲，不写网表、`Compiled`、`Numeric` 或 `State`。试探用的声明、计划与系数缓冲各一份，挂在 `World` 上复用，逐次编辑不重新分配。分级不新增逐变体的方法：它只复用 `fill_element_spec` / `fill_device_spec`、`compile_plan`、`fill_coefficients` 这三条已有的纯函数接口，内置变体与 `Dynamic` 变体走同一套规则。动态变体的声明与计划骨架就是它的指纹；若它在参数变化时改变了实际的 K/C、却让骨架与当前上下文下的系数都完全相同，那是它违反了「参数影响必须能在某个通道/状态下被 stamp 出来」的约定，由单元测试与调试断言兜住。

**结构谓词。** 指计划骨架允许依赖的、参数中的离散结构特征，例如 `Resistor.R == 0`、`MutualNetwork` 的 $\mathbf L_0$ 零模式与秩、源声明了哪个通道、是否申请源槽。它们只改变计划里的标记与槽位，不改变数值；连续量（$R$ 的大小、$l_0$ 的缩放）不进骨架。`fill_element_spec` 已经把 $\mathbf L_0$ 的秩算成状态条数，`compile_plan` 再把其余谓词落成边标记与槽位。这也是 `compile_plan` 唯一允许读参数的地方：读结构谓词，不读 $\Delta t$、格式、$\omega$，也不读参数的连续取值。

**分级表**（只列常见情形；实际按上述比较得出，不按变体名查表）：

| 改动 | 结果 |
|:--|:--|
| 电阻 $1\,\Omega \to 2\,\Omega$、电容 $C$ 在非零范围、$l_0$ 缩放 | 数值级 |
| 电阻 $0 \leftrightarrow$ 非 $0$ | 结构级（零阻抗标记） |
| 互感网络 $\mathbf L_0$ 的零模式或秩变化 | 结构级（状态/约束条数） |
| 电阻 $\to$ 恒压源（同端子数） | 结构级（E 源槽与边标记） |
| 恒压源的幅值/波形 | 右端级 |
| 器件相数、源槽、测量、快照列变 | 结构级（端子数变则删掉重加） |
| 器件增益、限幅、惯量、给定值 | 无 |

开关不在这张表里：理想开关的合/分是上层对网表的拓扑编辑，`connect` / `disconnect` / 增删元件一律走结构级，不走 `modify_element` 的逐步比较。非理想开关就是普通 `Resistor`，改阻值按上表的 R 规则分级。见「开关」。

### 失效与重建

下表是自动分级的结果，不是调用方声明的：

| 变化 | 结构 | 符号分解 | 数值分解 | $H_y$ |
|:--|:--:|:--:|:--:|:--:|
| 增删元件、改接线、开关合分、声明/计划骨架变化 | ✓ | ✓（模式变时） | ✓ | ✓ |
| $R=0$ 边界、$\mathbf L_0$ 零模式或秩 | ✓ | ✓（模式变时） | ✓ | ✓ |
| R、L、C（不跨结构边界） | | | ✓ | ✓ |
| $\Delta t$、积分格式 | | | ✓ | ✓ |
| $\omega$ | | | 只交流块 | 只交流块 |
| 独立源值 | | | | |
| 器件数值参数 | | | | |

与 `simulation.md` 的重分解表一致，区别只在分级方式：哪些变化落到哪一行由「结构指纹与改动分级」自动判定，不靠调用方或硬编码的编辑类别。结构级一行涵盖任何声明/计划骨架变化：端子与通道、未知量/状态条数、方程位置、源槽、测量、快照列、零阻抗边图。互感网络的 $\mathbf L$ 改动若改变 $\mathbf L_0$ 的零模式或秩，状态选择与方程条数随之改变，属结构级；只缩放 $l_0$ 仍是数值级。电阻在 0 与非 0 之间改变零阻抗边图，也归结构级；其余 RLC 变化只重做数值分解。开关合分是上层的拓扑编辑，直接落在第一行；非理想开关就是普通电阻，只有阻值变化时按 R 的分级处理。端子数变了 `modify_element` 直接拒绝，只能删掉重加。

结构级重建内部仍按块细化：若编号与装配计划给 K 分配的稀疏模式都没变（例如只改了零阻抗标记），只重生成计划与检查边，复用已有的符号分解；只有分布到块上的未知量编号或 K 的稀疏模式变了才重排符号。core 没有开关表，开关位置由网表拓扑表示。动态变体也按同一规则判定，core 不查具体类型。所有失效都由运行层记成 `dirty` 等级（结构 / 数值 / 右端 / 无），在下一步开始前统一重建，步进代码里没有零散的重建调用。分级在 `modify_element` 里累计，`finish_edits` 提交（见「编辑」）。

### 右端的仿射分解

离散格式把所有落在右端的项都写成上一步解的线性组合，于是

$$\vec b = \vec b_0 + \mathbf B\vec z, \qquad \vec b_0 = \mathbf C\vec x_n + \mathbf E\vec s(t).$$

- $K$：左端系数，含 $R$、$2L/\Delta t$、$2C/\Delta t$、$j\omega C$、$j\omega L$。
- $C$：上一步解 → 本步右端。梯形法要同时用上一步的电压和电流，两者都在 $\vec x_n$ 里，所以 $C$ 是一个稀疏映射而不是一组特例。
- $E$：外部激励 → 右端；E 列的源值由 `fill_coefficients` 每步刷新。
- $B$：器件源值 $\vec z$ → 右端，每行至多一个非零元。

把右端编译成矩阵，每步就只剩一次稀疏乘法 $\mathbf C\vec x_n$ 与一次小幅源值刷新（只碰含源槽的元件）；不需要重新做装配，也不需要在装配时做类型分派。这是「只分解一次、每步只回代」在代码上的落点。

### 解与灵敏度

- $\vec x_0 = \mathbf K^{-1}\vec b_0$：每块一次三角回代。
- $H_y$：只保留测量行的 $\mathbf K^{-1}\mathbf B$，是 $r \times m$ 的小稠密矩阵，每个数值分解算一次（$m$ 次回代，或转置后 $r$ 次）。默认只存测量行；若想省掉每步的第二次回代，可改为存完整 $H$，代价是 $O(Nm)$ 内存。两种模式是同一个接口的两种实现。
- 步末 $\vec x_{n+1} = \mathbf K^{-1}(\vec b_0 + \mathbf B\vec z)$：紧凑模式下用第二次回代得到完整解。

### 两个通道

直流通道是交流通道取 $\omega = 0$、限制在实数域的同构系统，系数是实数（$2L/\Delta t$、$2C/\Delta t$、$R$）。装配、分解、回代都按同一个「标量域」抽象各实例化一次；界面层不看通道，只用实向量（见「三个实向量」）。

### 初值与清零

`load` 之后与 `reset` 之后，运行层按同一套规则初始化：

- $\vec x = 0$、$\vec u = 0$、$\vec z = 0$、$t = 0$、$\varphi = 0$；$\omega$ 取配置里的额定参考频率。core 不含开关，开关位置由网表拓扑决定，不参与清零。
- 元件与器件都没有「上一步」，所以残差里引用上一步的项按零处理，第一步的 $\vec b_0$ 就是零，$\vec x_0 = 0$。
- 「物理初值 → 直/交两通道初值」的分配规则还没有在仿真文档里定下来（它决定衰减直流分量是否真的出现）。架构上把这件事留成一个可替换的初始化策略：输入是物理初值与选定的工作点，输出是两通道的 $\vec x$ 与 $\vec u$；默认实现是全零，不动其他层。$\vec u$ 各槽的初值规则由器件的 `DeviceSpec` 声明，线性元件的状态初值默认为零（「线性元件的统一定义」「器件的统一定义」），策略只决定通道分配。
- 初始化必须在编译完成之后、第一步之前执行：跳空判据（「编号、装配计划与跳空」）要读通道初值，初值非零的通道不能被跳过。


## 界面

### 三个实向量

界面只在实域上工作，三个向量都是扁平实数组：

- $\vec u$：界面未知量，器件各占连续一段。复数量占相邻两槽（实部、虚部），例如 VSC 的 $\vec u$ 是 2 个控制状态 + 每相交流电流的 2 个实部 + 直流电流，共 $2n+3$ 槽（$n=1$ 时即 5 槽）。
- $\vec z$：源值，复数量同样占两槽。
- $\vec y$：测量值，由选择矩阵 $M$ 从 $\vec x$ 取出，复数量占两槽。

器件内部用复数写方程，在契约边界展开成实部/虚部。好处是 Newton 的线性代数全是实数，器件不需要知道网络，网络也不需要知道复数以外的任何器件语义。

### 两级链式法则

$$\vec x = \vec x_0 + H\vec z, \qquad \vec y = \vec y_0 + H_y\vec z.$$

把器件方程写成 $\vec F(\vec u, \vec y) = 0$ 与 $\vec z = \vec g(\vec u, \vec y)$（省略了上一步的值、$\Delta t$ 与格式这些参数；源值取未知量的形式时，$\vec g$ 就是投影，$\partial\vec g/\partial\vec u$ 是单位块），于是

$$\frac{\mathrm d\vec F}{\mathrm d\vec u} = \left.\frac{\partial\vec F}{\partial\vec u}\right|_{\vec y} + \frac{\partial\vec F}{\partial\vec y}\,H_y\,\frac{\partial\vec g}{\partial\vec u}.$$

器件只提供三个局部块：$\partial F/\partial u$、$\partial F/\partial y$、$\partial g/\partial u$；$H_y$ 由线性层提供。链式法则的复合由界面层做，器件代码里没有任何网络索引。

### 一次残差求值

一次求值分三小步，器件被调用两次：

1. 让所有器件算源值 $\vec z$（源值本身是未知量的，直接从 $\vec u$ 的槽位拷贝）；
2. 拼出全局 $\vec z$，算 $\vec y = \vec y_0 + H_y\vec z$；
3. 让所有器件在新 $\vec y$ 下算残差与三个局部导数。

先 $\vec z$ 后残差这两遍是必要的：$\vec y$ 依赖全部 $\vec z$，而每个器件只依赖自己的那一段 $\vec y$，所以不存在内层不动点，Newton 可以在同一层同时解 $\vec u$ 与源值。

### 耦合分量

两个器件可能耦合，当且仅当它们读写同一个求解块（一个的测量与另一个的源槽落在同一块）。这是保守的判据：同一块内的 $H_y$ 是稠密的，所以只要共享一块就按耦合处理，宁可多连不可漏连。按此关系求连通分量，界面 Jacobian 就是按分量块对角的；每个分量单独做稠密 LU 和 Newton 迭代。

分量的规模只随该岛/该换流站上的器件数增长，与节点数无关：一台发电机、一个换流站（它的交流块与直流块由它自己连起来）、同母线并列的几台机，各自是一个小分量。这样「界面是小规模问题」在器件很多的沙盘里也成立，而不是靠 $\vec u$ 整体稠密。

### Newton 与失败阶梯

- 初值取上一步的 $\vec u$（热启动）。
- 收敛判据 $\|\vec F\|_\infty \le \mathrm{atol} + \mathrm{rtol}\|\vec u\|_\infty$，最多迭代 `MAX_ITER` 次。
- 迭代内逐分量组装 Jacobian、稠密 LU、回代；Jacobian 在实域上组装，复数量已展开。
- 失败阶梯：该步 $\Delta t$ 减半重试（受步长下限约束）→ 连续失败则本步改用隐式欧拉 → 仍失败则拒绝该步并返回诊断。任何 NaN/Inf 一律当失败处理，不做「宽容」接受。
- 一步的所有写入落在暂存缓冲，只有界面收敛且第二次回代成功后才整体提交。失败重试因此不需要回滚逻辑，变步长、换格式、事件重放都走同一条路径。

## 一个仿真刻

下面是一个仿真刻的骨架。`tick` 返回接受/拒绝，时间推进与事件处理在 `advance` 里。

```
function tick():
    dt ← controller.propose(t, next_event_time)     # 离散档位，被事件时刻截断
    for attempt ← 1 … MAX_ATTEMPTS:
        dirty ← join(dirty, invalidation(dt, scheme))   # 事件、ω 更新、上次失败留下的失效
        rebuild(dirty)                                  # 按等级重建；结构级含结构检查，失败则本步被拒
        refresh_sources(t + dt)                         # 对含源槽的元件重填 s
        b0 ← C·x + E·s                                  # 每块一次稀疏乘
        x0 ← solveLU(b0)                                # 每块一次三角回代
        y0 ← gather(M, x0); y_prev ← gather(M, x)
        (u', z', ok) ← newton(u, y_prev, y0, u_prev, dt, scheme)
        if ok: break
        (dt, scheme) ← controller.backoff(dt, attempt)   # 减半 / 切隐式欧拉
    if not ok: return Rejected(diagnostics)              # 状态未提交

    b ← b0 + B·z'
    x' ← solveLU(b)                                      # 第二次回代（紧凑模式）
    commit(x', u', z', t + dt, dt, scheme)
    φ ← φ + ω·dt
    recorder.maybe_record(...)                            # 曲线采集，可选
    return Accepted
```

界面内部：

```
function newton(u_guess, y_prev, u_prev, y0, dt, scheme):
    u ← u_guess                                         # 热启动
    repeat MAX_ITER:
        z ← eval_sources(u)                             # 未知型的源值直接从 u 拷贝
        y ← y0 + Hy·z
        (F, J) ← eval_residual(u, y, u_prev, y_prev, dt, scheme)
        if ‖F‖∞ ≤ atol + rtol·‖u‖∞: return (u, z, true)
        for each 耦合分量 c:
            u[c] ← u[c] − solveDense(J[c], F[c])
    return (u, z, false)
```

外层：

```
function advance(until):
    while t < until:
        if 有事件到期:      handle_event()     # core 事件只改状态与失效等级；拓扑编辑由上层切分
        elif 到 ω 更新时刻: update_omega()      # 只失效交流块
        else:
            r ← tick()
            if r 被拒绝: return r.诊断
        if 上层请求:        emit_snapshot()
```

几点说明：

- 每步的线性代数只有一次稀疏乘法、两次三角回代、界面上的小 Newton，以及只对含源槽元件的少量源值刷新；没有整网络的元件遍历，也没有系统内外的交错迭代。
- 所有重建集中在 `rebuild`，步进代码只问「现在是否最新」。事件、$\omega$ 更新与失败留下的失效都在下一次 `tick` 开头被吸收。结构级重建（来自编辑提交，包括上层在步界提交的拓扑编辑）与 `finish_edits` 共用同一段结构检查；检查不通过则本步被拒，状态停在上一刻。
- 提交点唯一。「先算 $x_0$、再解界面、最后补第二次回代」的结构使得界面未知量只影响源值，而源值对网络是仿射的，所以网络部分不需要在 Newton 里重解。

## 时间、步长与事件

- `t` 用 f64 秒加一个步计数器；$\varphi \leftarrow \varphi + \omega\Delta t$ 用本步开始时的 $\omega$，不参与 Newton。
- 步长取离散档位（如 10 / 5 / 2.5 / 1.25 ms）。每改一次 $\Delta t$ 就要重做数值分解，所以自适应只在必要时降档，不逐步连续调。
- 事件表统一处理：源值阶跃（右端）、控制方式切换（界面）、参考频率更新（仅交流数值）、快照点（无失效）。拓扑类事件（故障投切、开关合分）由上层在步界切分 `advance`，先提交一批编辑再继续推进（见「开关」）；core 事件表不直接改拓扑。事件时刻会截断当前步长，使事件落在步界上；不在步内做插值。
- 事件之后的一段时间切隐式欧拉（梯形法在突变与刚性问题上的非物理振荡），期满切回梯形法；切换点重做一次数值分解。界面状态方程的离散格式跟 $\mathbf K$ 用同一个枚举，所以换格式只改残差与系数，不涉及编号。
- 参考频率每固定仿真时长（或步数）更新一次，取各器件上报频率的平均；只改 $\omega$，$\varphi$ 与其他量都不动，交流块重做数值分解。$\Delta t$ 与 $\omega$ 的更新节奏分开，避免两者互相触发重分解。

## 对外 API

对外接口围绕一个 `World`：它持有网表与仿真状态，提供装载、编辑、推进与取值。所有入口都是同步函数，形状是「构造 → 装载或编辑 → 推进 → 取快照」；没有回调、没有异步句柄、不抛异常。上层只碰 `World`、`Netlist` 与句柄，不接触内部类型。

建一个 `World` 有两条路，结果等价：

- **外部构造网表**：自己把 `Netlist` 建好（编辑器、关卡加载器、测试夹具），需要时先 `World::check(&netlist)` 单独检查，再把所有权交给 `world.load(netlist)`。
- **空白 World + 编辑**：`World::new(config)` 得到一张空网表，用 `add_node` / `add_element` / `connect` 逐步搭出电路，最后 `finish_edits()` 提交。编辑与装载走同一条编译流水线，所以两条路得到的 `World` 没有区别。

### 约定

- **单线程独占**：`World` 不是线程安全的，也不需要——它在 wasm worker 里独占一个实例，所有调用顺序发生。
- **同步、无回调**：调用返回即完成，没有 observer 与异步句柄。
- **事务性**：`load` 要么整体生效、要么整体不生效；失败时网表、仿真状态与 `topoEpoch` 都不动。编辑不是逐条事务：单条编辑只做局部前提检查，结构性错误在 `finish_edits` 一次性报告，未通过时 `topoEpoch` 与产物都不提交（见「编辑」）。
- **确定性**：相同 (配置, 网表, 编辑与推进序列) 得到逐位相同的结果。实现内部不得依赖哈希遍历顺序或分配地址，编译产物按句柄排序。
- **时间由调用者驱动**：`t` 只被 `advance` / `step` 推进，`World` 不读墙壁时钟；加速仿真就是一次 `advance` 走很长一段。
- **句柄是槽位下标，不带代数**：删除对象、`compact` 或 `load` 之后旧句柄即失效。实现能查的只有「下标在界内且槽位占用」，所以旧句柄在槽位还空时返回诊断，一旦槽位被复用就会静默指向新对象。调用方必须自己维护句柄生命周期：删除后丢弃对应句柄，`compact` 后用 `Remap` 重映射，`load` 后用 `ModelInfo` 重建句柄清单；不要把句柄当成长期稳定的 id。这样每个句柄只占一个 `u32`，也没有代数溢出的问题。

一次典型调用：

```
World::check(&netlist)                    # 先检查外部构造的网表，不产生 World
world ← World::new(config)
world.load(netlist)                       # 装载：编译 + 首次分解
world.advance_for(10ms); world.snapshot()
world.disconnect(contact, 1, bus_a)       # 上层开关：零欧触点从 bus_a 改接到 bus_b
world.connect(contact, 1, bus_b)
world.finish_edits()                      # 结构级：检查 + 重编译
world.advance_for(20ms)                   # 数值分解留到下一步开头
```

空白 World 只是把 `load` 换成一组编辑方法，最后 `finish_edits`：

```
world ← World::new(config)               # 空网表，Compiled/Numeric 为空
g ← world.add_node()                     # 参考节点
n ← world.add_node()                     # 建节点
e ← world.add_element(Linear(Resistor { r }))    # 建元件
world.connect(e, 0, n); world.connect(e, 1, g)
world.finish_edits()                     # 检查并编译，第一次推进前必须调用
world.advance_for(10ms)
```

### 生命周期

```
World::new(config)          → World                        # 空白 World，可直接编辑
World::check(&netlist)      → Diagnostics                  # 关联函数，不是方法
world.load(netlist)         → Result<ModelInfo, Diagnostics>
world.netlist()             → &Netlist                     # 只读借用；内置变体可存档/序列化
world.finish_edits()        → Result<EditReport, Diagnostics>
world.compact()             → Result<Remap, Diagnostics>
world.reset()               → ()
world.state()               → StateInfo
world.export_state()        → StateBlob
world.import_state(blob)    → Result<(), Diagnostics>
```

- `config` 只含仿真参数：步长档位表、`atol`/`rtol`、最大 Newton 迭代次数、隐式欧拉窗口、$\omega$ 更新间隔、`H` 的存储模式、事件表容量。不含墙钟、随机种子或线程数。
- `World::new` 得到空网表（无节点、无元件）的 World：`Compiled`、`Numeric` 为空，`State` 归零，`topoEpoch` 从 0 开始。空网表没有未知量，推进只走时间与事件，所以「先建空 World、编辑完再推进」与「装载后推进」不会出现两套初始化路径。
- `World::check` 是关联函数而不是方法：它只读一份 `&Netlist`，不碰任何 World，编辑器拿它做「检查」按钮；`check` 与 `finish_edits` 走同一段检查流水线（见「编译与线性部分」），只是前者把编译结果丢掉、也不合法化任何状态。
- `load` 全量替换网表（语义上相当于一次原子的整体替换），成功后旧句柄全部失效，`ModelInfo` 带回新句柄清单与 `topoEpoch`。句柄不带代数，实现只能拒绝越界与空槽位，旧下标若恰好落在新网表的占用槽位上会被当成新对象；上层必须用 `ModelInfo` 里的清单整体换掉自己保存的句柄。
- `netlist()` 返回当前网表的只读借用而不是拷贝：外层拿到的引用在任意编辑方法之后即失效（借用检查器会挡住「拿着旧视图继续编辑」）；存档 = `netlist()` + `export_state()`（见「World 的组成」）。确实需要一份可独立修改的副本时由调用方显式 clone；动态变体经 `clone_box` 复制，但含动态变体的网表不能直接序列化（见「网表」）。
- `finish_edits` 是编辑的提交点：跑结构检查，按编辑累计、自动判定的失效等级决定是否重编译，见「编辑」。
- `compact` 把网表里的空洞消掉并重编号，见「网表」的「化简」与「编辑」。
- `reset` 把仿真状态归零（$t$、$\vec x$、$\vec u$、事件表），`Compiled` 与 `Numeric` 保留。
- `StateInfo` 是只读摘要：$t$、$\Delta t$、格式、$\omega$、$\varphi$、`topoEpoch`、dirty 等级、是否有待提交编辑、步数/被拒步数/重分解次数。
- `export_state` / `import_state` 供存档与回归：blob 带格式版本与 `topoEpoch`，不匹配就拒绝，不做静默迁移。它们只搬仿真状态；含动态变体的网表还需要上层的工厂才能重建（见「网表」）。

### 编辑

编辑不走指令队列，而是 `World` 上的一组方法。每次调用立即写网表，只保证方法自身的前提；结构检查、重编译与状态对齐推迟到 `finish_edits`。一次搭图或一次批量改图因此只付一次检查与重建的成本。

返回值与失效等级：

```rust
enum DirtyLevel { Structure, Numeric, Rhs, None }   // 结构 > 数值 > 右端 > 无
struct EditReport { topoEpoch: u32, structureChanged: bool, level: DirtyLevel }
struct Remap { nodes: Vec<Option<NodeId>>, elements: Vec<Option<ElementId>> }   // 下标 = 旧 index
```

方法清单：

```
world.add_node()                                     → NodeId
world.remove_node(node)                              → Result<(), Diagnostics>
world.add_element(data: ElementData)                 → Result<ElementId, Diagnostics>
world.remove_element(element)                        → Result<(), Diagnostics>
world.modify_element(element, data: ElementData)     → Result<(), Diagnostics>
world.connect(element, terminal: u32, node)          → Result<(), Diagnostics>
world.disconnect(element, terminal: u32, node)       → Result<(), Diagnostics>

world.finish_edits()                                 → Result<EditReport, Diagnostics>
world.compact()                                      → Result<Remap, Diagnostics>
```

- `add_node` 追加一个端子集为空的节点，返回新句柄。
- `add_element` 按 `data` 的声明建元件：`Linear` 用 `fill_element_spec`、`Device` 用 `fill_device_spec` 填出的端子表决定端子数，端子初值全为 `None`，返回新句柄。参数范围、端子能否悬空等此时都不查。
- `remove_node` 只允许删没有端子的节点（先 `disconnect`），否则返回诊断；`remove_element` 同时清掉各节点上的反向索引，它自己的状态与槽位在 `finish_edits` 丢弃。
- `modify_element` 原地替换 `ElementData`，要求新数据的端子数与被替换的一致；端子数变了就走「删掉 + 重加」（改器件的相数就属于这一类）。它不要求调用方说明改动等级：库按「结构指纹与改动分级」比较新旧数据，自动累计结构/数值/右端/无。改 RLC、改器件数值参数、换变体都走它；开关合分不在这里，它是上层的拓扑编辑（`connect` / `disconnect` / 增删元件，见「开关」）。换变体（如电阻→恒压源）若声明与计划骨架相同就仍是数值级，骨架不同才是结构级，`Linear` 与 `Device` 顶层分支互换一律结构级。动态变体如果换了一份声明维数不同的实现，按「删掉 + 重加」处理；声明与计划骨架不变时与内置变体同规则。
- `connect` 要求该端子当前未连接，把 `Element.terminals[t]` 指向 `node`，并往 `Node.terminals` 插入反向项。两个元件直连就是「建一个节点，两个端子都连上去」——节点即网络，不为直连另设捷径。
- `disconnect` 要求该端子当前正连着给定节点，清掉两侧索引，端子变回 `None`。
- 局部前提不成立时（句柄越界或指向空槽位、节点/元件不存在、端子越界、端子已连接或未连接、给定节点与当前连接不符、删节点时上面还挂着端子），方法立即返回诊断且不做任何修改。这些是方法语义的前提，不是结构检查。注意句柄只是下标，已被复用槽位上的旧句柄无从识别，这类错误不在检查范围内。

`EditReport.level` 是这一批编辑累计判定的最高等级，`structureChanged` 等价于 `level == DirtyLevel::Structure`。上层据此决定是否需要重新取 `Layout`（只有结构级会推进 `topoEpoch`）或只等下一步重分解。

**延迟检查与提交。** 编辑期间网表允许暂时不合法：必接端子可以悬空、参数可以越界、岛可以暂时没有参考点。`finish_edits` 做三件事，全部成功才提交：

1. 跑完整结构检查（「结构检查」），汇总成诊断列表；
2. 按累计的失效等级增量重建：结构级重做岛与参考点、未知量编号、装配计划（含线性元件的计划与源表）、器件槽位与 `Layout`；数值级、右端级只记录，交给下一步统一重算。等级由编辑方法自动累计（「结构指纹与改动分级」）：增删、改接线（含开关合分）是结构级，`modify_element` 逐层比较新旧数据的声明、计划骨架与系数，$R=0$ 边界、$\mathbf L_0$ 秩等会自动升级；
3. 对齐状态：被删对象的记录丢弃，存活对象按槽位保留状态，新增对象从零初值开始（见「初值与清零」）。只有结构级才递增 `topoEpoch`，`EditReport.level` 与 `structureChanged` 给出判定的等级。

数值分解不在 `finish_edits` 里做，留到下一次 `advance` / `step` 开头，所以一次批量编辑无论多大都只分解一次。没有待提交编辑时调 `finish_edits` 是空操作。

**待提交状态。** 只要还有编辑没有收尾，`World` 就处于「编辑中」：`Compiled`、`Numeric`、`State`、`Layout` 都可能与网表对不上。这期间只允许继续编辑、读网表（`netlist()`）与读摘要（`state()`）；`advance` / `step` / `reset` / `snapshot` / `layout` / `export_state` / `import_state` / `set_recording` 一律返回 `EditsPending` 诊断，不做隐式提交。一次 `finish_edits` 只结算它之前累积的编辑，之后再调编辑方法又回到编辑中。忘记收尾会立刻暴露，而不是拿错位的状态继续算。

`finish_edits` 失败时网表保持编辑后的样子，`topoEpoch` 与产物不动，`World` 仍在编辑中；调用方可以继续编辑修正后再调一次，或者 `load` 一份完整网表覆盖。不做逐条回滚——这是批量编辑换取低成本检查的代价。

**化简。** `netlist.compact()` 直接作用于 `Netlist`（见「网表」）。对 `World` 内部的网表只能走 `world.compact()`：它要求没有待提交编辑（否则返回 `EditsPending`），化简后按 `Remap` 重排 `Compiled` 的槽位、`State` 与采集选择，递增 `topoEpoch`，化简前的旧句柄全部失效。句柄不带代数，所以调用方必须用 `Remap` 换掉全部句柄：未被 `Remap` 覆盖的旧下标可能已落在别的对象上，不会报错。化简不是热路径，实现上可以整体重编译。

### 推进

```
world.advance(until)   → Result<StepReport, Diagnostics>   # 推进到绝对时刻
world.advance_for(dt)  → Result<StepReport, Diagnostics>   # 相对推进
world.step()           → Result<StepReport, Diagnostics>   # 只走一步
```

`StepReport` 给出 $t$、$\Delta t$、步数、被拒步数、当前格式与警告。`advance` 内部就是「一个仿真刻」的循环，不产生快照、不拷贝历史（除非登记了采集器）。被拒步只计数不报错；只有「重试到底仍不收敛」或「出现非有限值」才返回诊断，此时状态停在最后一个被接受的刻。`step` 给单步调试、事件前精确定位与测试用，语义与 `advance` 内部的一刻完全相同。

### 快照与布局

```
world.layout()   → Layout     # 句柄 → SoA 下标，topoEpoch 不变时不变
world.snapshot() → Snapshot   # 只读视图，无副作用
```

两者都以「没有待提交编辑」为前提，编辑中调用返回 `EditsPending`。

`Layout` 给出所有槽位：节点 → 电压下标、线性元件 → 支路/端口电流的下标区间、器件 → 快照各量的下标（器件以 `ElementId` 索引）。它随编译产物更新，界面只在 `topoEpoch` 变化时重取一次。句柄是稀疏的（编辑器删过东西），所以必须经 `Layout` 才能读写快照数组。

`Snapshot` 是 SoA 结构，数组按 `Layout` 的下标稠密排列，跳过的通道填零：

| 段 | 内容 |
|:--|:--|
| `meta` | $t$、步号、`topoEpoch`、当前格式 |
| `nodes` | $U_{\rm dc}$、$U_{\rm ac}$ 的实部/虚部 |
| `branches` | $I_{\rm dc}$、$I_{\rm ac}$ 的实部/虚部 |
| `devices` | 器件电气量：$P$、$Q$、$U_d$、$I_d$、$\alpha$、$\Omega$、$\delta$ 等，列由器件的 `DeviceSpec` 声明（「器件的统一定义」，已按器件自己的规则展开），行按承载器件的 `ElementId` 排列 |
| `warnings` | 本刻产生的告警（限幅到底、近奇异等） |

core 不包含开关，所以快照没有开关状态段；上层按自己的开关模型（触点接在哪个节点、是否在私有节点、多掷的选中位置）生成开关显示。

快照只给原始电气量与句柄，不给派生视觉量（模值、潮流方向、越限颜色）——那些由上层用 `Layout` 与快照算，`World` 不关心相机与配色。缓冲复用：`snapshot()` 的视图在下一次会改状态的调用（`advance`、`step`、任一编辑方法、`finish_edits`、`compact`、`load`、`reset`）之前有效；跨过这条线要自己拷贝，wasm 边界就是在这里做一次 typed array 拷贝。

### 采集

```
world.set_recording(selection)   → Result<(), Diagnostics>
world.take_records()             → Records
```

`selection` 是一组 (量, 句柄) 或 (器件量, 承载器件的 `ElementId`)。登记后每刻把值写进环形缓冲；`take_records` 拷出后继续采集。曲线面板、录像与回归比对都用它，`World` 自身不保存历史。

### 诊断

```rust
struct Diagnostic {
    severity: Severity,          // 错误 / 警告 / 提示
    code: Code,                  // 稳定枚举，不是字符串拼出来的
    nodes: Vec<NodeId>,
    elements: Vec<ElementId>,
    message: String,             // 只作兜底，界面按 code 本地化
}
```

- `severity` 为错误 / 警告 / 提示。错误阻止装载或提交编辑（`finish_edits` 不通过时不提交产物）；警告不阻止（例如限幅持续到底、某刻被拒后重试成功）。
- 器件与线性元件的问题都报在它所在的元件上：`elements` 里就是那个 `ElementId`，界面按 `ElementData` 的 `Linear`/`Device` 分支区分两者。
- 相关句柄供界面高亮；`message` 只作兜底，界面按 `code` 本地化，所以 code 是稳定的枚举而不是字符串拼出来的。
- 编译期错误（「结构检查」）、编辑错误与运行期告警共用这一个结构，上层只需要一套展示逻辑。

### wasm 边界

`ccineud-wasm` 是这组入口的扁平化封装：网表与编辑调用走 JSON（或等价的紧凑二进制），快照、布局与记录走 typed array，句柄是一个 `u32` 槽位下标。编辑方法逐个映射为导出函数，`finish_edits` 一次返回批量结构性诊断。动态变体无法用 JSON 描述，wasm 边界只接受内置变体；需要动态器件的宿主在原生侧构建网表。core 内部不出现 `JsValue`、`wasm_bindgen` 或任何平台类型；绑定层只做「参数解码、`Result` 拆成返回值与诊断侧信道、借用换成拷贝」，不加业务逻辑（见 `implementations.md`）。

## 模块划分

```
core/
  ids/          句柄与 Slab（含空闲链）
  field/        实/复标量抽象（只在编译与求解层使用）
  linalg/
    sparse      稀疏存储与稀疏乘法
    symbolic    符号分解、消元顺序、非零模式
    numeric     数值 LU 与三角回代
    dense       小稠密 LU（界面 Jacobian、互感网络消元）
  model/        网表、参数、通道
    element      Element / ElementData（Linear | Device）与端子
    linear/      线性元件：LinearElement、LinearElementOp、声明与计划
      spec        ElementSpec、fill_element_spec、compile_plan、系数填充
      passive     电阻、电容、电阻/电容网络
      mutual      电阻-互感网络与构造时的 L 静态分析
      source      独立源
    device/     器件：Device 变体、DeviceOp 接口与求值
      spec        DeviceSpec、fill_device_spec、槽位推导与按变体分派
      generator   发电机内核：fill / sources / residual
      vsc         VSC 平均值模型
      lcc         LCC 准稳态模型
  compile/
    topology    岛、参考点、接地网络
    check       结构性检查与诊断
    plan        编号、装配计划、测量解析
    block       求解块划分、跳空判定、符号分解
  solve/
    coeff       调用 fill_coefficients 填 K / C / E，并组装 B 的器件源列
    factor      数值分解与 Hy
    rhs         b0 计算与回代
  interface/
    layout      u / z / y 槽位与实域展开
    residual    残差与 Jacobian 组装、两级链式法则
    newton      Newton 迭代与收敛判据
  run/
    state       运行状态、暂存与提交
    scheme      积分格式
    controller  步长档位、退避、事件表
    loop        主循环、参考频率更新
  world/        World：组合根，持有网表与三份产物，生命周期、编辑与推进入口
    edit        编辑方法、局部试探计划与改动分级（「结构指纹与改动分级」）
  snapshot/     快照与采集器
  api/          对外入口：编辑收参、布局与快照导出（薄层）
```

依赖方向：`ids`、`field`、`linalg` 是底座；`model` 依赖 `ids` 与 `linalg`（互感网络的构造函数要用稠密消元）；`compile` 依赖 `model` 与 `linalg`；`solve`、`interface`、`run` 依次向上；`world` 依赖 `model`、`compile`、`solve`、`interface`、`run`，把它们拼成一个对象；`api` 依赖 `world`，只做收参与导出。`field` 不向上泄漏，界面层与快照层只看见实标量。

## 不变量与测试

架构层面必须守住的不变量（都可测试）：

- 每块的未知量数 = 方程数；线性元件每个通道的 `unknowns + states` 条数 = 计划生成的行数（`check`/调试断言）；每器件残差条数 = 其填出的声明算出的未知量维数（「器件的统一定义」，调试断言与单测检查）。
- `ElementData` 顶层只有 `Linear` 与 `Device` 两支。`LinearElement` 与 `Device` 的每个内置变体都接到各自 trait 的分派上（穷举匹配），`Dynamic` 变体转发；声明与求值一致：器件的源槽维数 = $\vec z$ 维数、测量项数 = $\vec y$ 项数、残差条数 = $\vec u$ 维数，线性元件的计划位置/系数与声明一致。动态变体的这些一致性只能在运行期与单测检查。
- 动态变体（`Dynamic(Box<dyn ...>)`）对象安全、可 `clone_box`、确定性；含动态变体的网表不能按纯数据序列化/存档，除非上层提供「类型 id + 参数 + 工厂」的重建路径（「网表」）。
- 相数无关：core 内没有全局相数常量，网络层没有按相分支；端子数与 $n_u$、$n_z$、$n_y$ 只从各元件填出的声明推出。取同一器件的 $n=1$ 与 $n=3$ 各跑一遍，$n=3$ 的轨迹与把三相写死的参考器件实现逐位一致；改相数通常改变端子数，会被 `modify_element` 拒绝，只能删掉重加。
- 双向索引一致：`Node.terminals` 与 `Element.terminals` 互为反向，增删元件后仍成立（`check` 中校验）。
- 线性元件的 `fill`/`plan`/`stamp` 与器件求值不分配内存、不越界：暂存按编译层算出的声明上界预分配，debug 构建中检查槽位边界。
- 每步之后 KCL 残差为零（debug 构建中检查）。
- 界面收敛后换流器的 $P_{\rm ac} + P_{\rm dc} + P_{\rm loss} = 0$（由构造保证，作为回归检查）。
- 器件 Jacobian 与中心差分一致（器件级单元测试）。
- 失效计数与自动分级：只改源值不触发分解；$R$ 在 0 之外变化、$l_0$ 缩放、器件数值参数不触发结构级；$R=0$ 边界、$\mathbf L_0$ 零模式或秩变化必须判为结构级；$\omega$ 更新不碰直流块；改一个岛不分解其他岛。
- 开关全是上层拓扑：理想开关的合/分必须表现为网表连接变化并走结构级；非理想开关用普通电阻，只有阻值变化，按 R 分级。core 的类型、`Compiled`、`State`、`Layout`、快照与事件表都不含开关状态。
- 结构指纹一致：一次只改系数的编辑之后，`Compiled`、`Layout`、`topoEpoch` 逐项不变；声明中的结构字段或计划骨架有任何变化时不得判为数值级；反之，两边的这些字段都不变时不得判为结构级。分级按每次替换累计，不做批量往返的降级优化：把结构谓词改过去再改回来仍会重建一次，但结果与原来等价。
- 分级用例至少覆盖：$R$ 从 $1\,\Omega$ 改到 $2\,\Omega$（数值）、从 $1\,\Omega$ 改到 $0$（结构）、$l_0$ 缩放（数值）、$\mathbf L_0$ 秩变（结构）、独立源幅值（右端）、器件给定值（无）；开关合分另按拓扑编辑测结构级。每条用例同时断言 `EditReport.level` 与 `topoEpoch` 是否前进。
- 编辑门禁：有待提交编辑时 `advance` / `snapshot` / `layout` 返回 `EditsPending`；`finish_edits` 是唯一提交点，成功后 `topoEpoch` 才前进。
- `Slab` 一致：`len` 等于占用槽位数，空闲链无环且覆盖全部空位；分配只从空闲链取槽位，复用的槽位与删除前不可区分（句柄不带代数）。
- 化简：`compact` 后网表无空位，`Remap` 覆盖所有存活对象，化简前的旧句柄一律不得再用（句柄不带代数，旧下标可能已落在别的对象上）；化简前后拓扑与参数逐项相同。
- 事务性：失败的 `load` 不改网表也不推进 `topoEpoch`；失败的 `finish_edits` 不提交产物、不推进 `topoEpoch`；失败的 `advance` 让状态停在最后一个被接受的刻。
- 确定性重放：同一份编辑序列 + 推进序列给出逐位相同的快照序列。

对照测试用 `doc/experiments/` 下的 Python 参考实现（线性规模、耦合方式与交错迭代的对比），必要时同一电路在两处各跑一遍比对轨迹。

## 扩展点

- **新线性元件**：加一个 `LinearElement` 变体（参数内联）并实现 `LinearElementOp`（`fill_element_spec` + `compile_plan` + `fill_coefficients`）；`compile_plan` 要把参数跨结构边界的情形（如出现零阻抗）写进计划骨架，自动分级才认得出来（「结构指纹与改动分级」）；外部类型实现后放进 `Dynamic`。求解层、界面层、步进层都不动。
- **新器件**：加一个 `Device` 变体（参数内联）并实现 `DeviceOp`（`fill_device_spec` + `sources` + `residual`）；外部类型实现后放进 `Dynamic`。线性层、编译层、步进层都不动。
- **TR-BDF2 等新格式**：同时改 $K$、$C$ 的系数与器件残差的离散，接口已有 `scheme` 参数，编号不变。
- **界面规模变大**：Jacobian 从每分量稠密改为分量的块稀疏，契约不变。
- **多频通道**：`Channel` 从枚举扩展为频率描述子列表，装配与求解按通道实例化，语义不变。
