# 外部内容包

行为包与资源包的源数据全部放在 ZIP 中，游戏直接读取 ZIP 成员，不再由 Rust 代码构造内容。包内文件是 YAML；Registry 可以拆成多个文件，通过文件引用拼装；表达式以源文本书写，加载时编译成 `Function`。

`ccineud-resources` 只提供通用的包加载能力，不认识元件、行为包、表达式和内容校验。`Registry<T>` 属于这个 crate；具体类型怎样从 YAML 读出来由 `Load` trait 决定，行为包、资源包、它们的条目以及表达式字段都各自实现这个 trait。`ccineud-resources-macros` 把普通结构体和枚举的字段搬运生成 `Load` 实现。运行时数据模型基本不变，但 `Registry` 的来源和加载路径变了。

## 分层与依赖

工作区新增 `modules/resources`（包名 `ccineud-resources`）和 `modules/resources-macros`（包名 `ccineud-resources-macros`）两个 crate。`ccineud-resources` 负责 ZIP、YAML、文件引用、`Loader`、`Registry<T>`、注册表编号与构造器，以及通用的 `Load` trait 和值类型的实现。它不知道 `BehaviorPack`、`ResourcePack`、`ElementDef`、表达式、标签、内容哈希或任何校验规则。它也不做文件 I/O：入口接收压缩包字节和游戏提供的加载上下文，不读磁盘、不联网、不启动异步任务。

`Registry<T>` 连同 `RegistryId<T>`、`RegistryBuilder<T>`、`RegistryBuildError` 和它们的二进制编解码一起移入 `ccineud-resources`。`RegistryKey<T>` 是内容层用来引用资源条目的稳定键，仍留在 `ccineud-common`；`TileRegistry` 带有地块状态编号这类内容规则，也留在 `ccineud-common`。`ContentHash`、内容哈希的计算和 `BehaviorPack::validate` 同样留在内容层。

`ccineud-resources` 可以依赖 `ccineud-util`。这个底层 crate 提供与游戏内容无关的通用值和二进制读写 trait；`Registry` 的现有 `Encode`/`Decode` 随类型一起移动，因此协议和存档的编码不变。由于 `Load` 定义在 `ccineud-resources`，util 中的 `Str`、`Vec2`、`Rgba` 等值类型要读写 YAML 时，由 `ccineud-resources` 为它们提供 `Load` 实现；util 不能反过来依赖 pack。

`ccineud-resources-macros` 是只在编译期使用的过程宏 crate，定义 `#[derive(Load)]`。它只认识 Rust 的类型结构，生成引用 `ccineud-resources` 的代码，不认识任何游戏类型。包含待加载类型的 crate（主要是 `ccineud-common`）直接依赖这个宏 crate；运行时 crate `ccineud-resources` 不依赖它。

`ccineud-common` 持有行为包和资源包的数据类型，并为它们、它们的条目、表达式和语义引用实现 `Load`。具体的加载上下文类型和这些实现一起放在定义数据类型的 crate 中；主侧与客户端提供入口类型和宿主字节，并构造、填充上下文。入口类型负责读取包清单字段，再把容器的字段交给 `BehaviorPack::load` 或 `ResourcePack::load`。依赖方向始终是 `common/main/client -> pack -> util`，`pack` 不依赖任何上层 crate。

## 归档与清单

ZIP 根目录必须有 `pack.yml`。压缩包内路径区分大小写，统一用 `/` 分隔；不以 `/` 开头，也不允许 `..` 逃出压缩包根目录。ZIP 成员名不能重复，加密成员、不支持的压缩方法和 CRC 错误都按加载错误处理；压缩包里的目录成员只用于组织文件，不参与内容。文件只在被清单或引用用到时读取，未引用的成员不参与内容，但读取前会校验总大小和单个成员大小，避免按 ZIP 声明的大小无界分配。限制由平台层给定，不写在格式里。

YAML 文件必须是 UTF-8、单个文档，按 YAML 1.2 的核心模式解析。不支持锚点、别名、合并键和自定义标签；重复的映射键直接报错，不采用后一项覆盖前一项的行为。`pack.yml` 的根必须是映射；其他 YAML 文件的根节点类型由引用它的位置所期望的类型决定，因此表的根可以是映射或数组，表达式文件的根也可以是一个字符串。

行为包 `pack.yml` 的包字段和行为包的五个表放在同一层：

```yml
format: 1
name: builtin
default_preset: "@key:preset.flat"

tag: '@file:tags.yml'
tiles: '@file:tiles.yml'
map_preset: '@file:presets.yml'
element_def:
- '@file:elements/generator'
- '@file:elements/switch'
- '@file:elements/transformer'
line_def: '@file:lines.yml'
```

* `format` 是 YAML 清单结构的版本，入口类型只接受自己实现的版本。它不等同于 `BehaviorPack::schema`，后者随运行时的表结构变化，并由内容层的加载实现写入。
* `name` 是稳定的包名，进入 `ContentPack` 和 `ContentCatalog`；它不依赖 ZIP 文件名。
* `default_preset` 可省略，存在时用 `@key:` 引用 `map_preset` 中的一个稳定键；省略时新建文档必须显式给出预设，加载器不会替玩家挑第一个。包自己的默认预设不能由代码写死。
* 五个表都必须出现，空表写 `{}` 或 `[]`。`schema` 和 `content_hash` 是派生值，不在文件里写：`BehaviorPack` 的 `Load` 在表全部构造完后设置 `schema` 并计算哈希。包名、默认预设和文件路径不参与内容哈希，清单里也不会出现与内容不一致的哈希。

这些包字段不属于 `BehaviorPack`。主侧的行为包入口类型读取它们，然后把只含五个表字段的映射交给 `BehaviorPack::load`；`BehaviorPack` 的实现因此仍可把自己的字段检查得足够严格。文件引用和映射视图由通用的加载层提供，入口类型不需要自己解析 YAML。资源包入口读 `format` 后，把六项交给 `ResourcePack::load`。

资源包清单没有包名和默认预设，只有版本、四张元数据表与两个资产目录：

```yml
format: 2
l10n: '@file:l10n.yml'
element_meta: '@file:element-meta.yml'
one_line_model: '@file:one-line.yml'
model: '@file:models.yml'
symbol_shape: '@dir:symbols'
model_geometry: '@dir:meshes'
```

六项都必须出现；资产目录字段只能直接写 `@dir:`，不能写成文件引用。资源包元数据用 `@key:<键>` 引用同容器目标表的条目并被解析成 `RegistryId`，跨容器的 `RegistryKey` 引用保留键文本。资源包入口读 `format` 后把六项交给 `ResourcePack::load`。资源包没有跨存档的身份，客户端不需要把资源包名字放进协议；加载诊断用文件路径说明位置。清单的 `format`，以及行为包的 `name`、`default_preset` 必须直接写值，不能写成文件引用。

一个 ZIP 只装一个包。服务器可以加载多个行为包 ZIP；客户端仍只有一份当前资源包文件，由这一个 ZIP 整份替换，多个资源包文件如何叠加不在本方案范围内。行为包与资源包分属不同的加载入口：同一份 `pack.yml` 不会被自动识别成两者之一，服务器只用行为包入口，客户端只用资源包入口。这样包文件里不需要再放一个种类字段。

## 文件引用与 Registry

值引用写成字符串 `'@file:path'`。它表示「用该文件根节点的值替换这个节点」：引用目标是一个节点，不是一段文本，不做字符串插值。路径相对于写引用的 YAML 文件所在目录；指向压缩包内任意现有 YAML 文件。路径可以省略末尾的 `.yml`，加载器补上；文件必须是 YAML。路径里不能有通配符、片段或指向目录。需要写出以 `@file:` 开头的普通字符串时，把前缀写成 `@@file:`，加载器去掉一个 `@`；转义只作用于整个 YAML 字符串标量。表数据中凡是需要一个值的位置都可以写引用；表达式字段本身也是一个值，因此既可以写字符串表达式，也可以引用一个根为字符串表达式的 YAML 文件。

引用不是 YAML 别名。加载器按路径把每个文件解析一次并缓存根节点下标，引用节点保存目标下标；每次按类型读取时仍调用目标类型的 `Load` 构造拥有数据的新值，所以同一个文件可以出现在两个不同的 Registry 位置。引用链成环时报错并给出完整路径链；目标不存在或解析失败时也保留引用链。引用只能指向压缩包内，包与包之间没有引用。

`Registry<T>` 有两种写法，和构造器的规则一致。键值的映射把键直接写在清单或文件里，值可以是完整条目，也可以是一个文件引用；此时键来自映射，文件名不影响键。映射的成员顺序不决定最终顺序，Registry 最终按稳定键排序。

数组只允许放文件引用，不能放内联条目。此时条目的稳定键是数组里写出的引用路径所指文件的文件名去掉 `.yml`，目录名不进入键；目标文件内部再引用别的文件不会改变这个键。因此下面两项分别产生键 `generator`、`switch`：

```yml
element_def:
- '@file:elements/generator'
- '@file:elements/switch'
```

要得到键 `element.generator`，文件就叫 `elements/element.generator.yml` 或写 `'@file:elements/element.generator.yml'`。引用路径的目录只用于组织文件，文件名中的点完整保留。数组引用的文件名去后缀后若为空，或出现两个同键条目，都按 Registry 构造失败处理。直接写 `tag: '@file:tags.yml'` 时，`tags.yml` 的根节点是整张表，它本身可以再是映射或引用数组，文件名的键规则不适用于这张表。重复键始终报错，数组中混入内联条目也报错。

`Registry<T>` 的 YAML 读取完全由 `Registry<T>` 的 `Load` 实现完成：它只要求 `T: Load<C>`，不要求知道 `T` 的任何字段。数组和映射的解析、文件名取键、引用解压和重复键检查都在这里。调用 `T::load` 之前，Registry 把当前条目的键放入加载器的作用域，调用结束后恢复；像单线图符号这种需要知道「自己是哪个元件的资源」的类型可以从加载器读到键，不需要把键复制进每个条目的文件。使用不到键的条目照常实现自己的 `Load`。

读取一个值位置的节点时，加载器会先跟随 `@file:` 得到实际节点的 `NodeId`；类型自己的 `Load` 在解引用后的下标上工作，不必处理文件引用。Registry 的数组是例外：它要在读取条目值之前看到原始引用节点的路径来取得键，这一步由 Registry 自己完成。

语义引用和文件引用是两回事。`@file:` 只拼装 YAML 节点；`TagSet` 引用标签、`TileSource::Fixed` 引用地块状态，这些引用要在某个具体表已经构造之后，由内容层在自己的 `Load` 里按上下文中已有的表解析。`ccineud-resources` 不知道哪些字段是这种引用。

## 加载 trait 与 derive

YAML 解析结果不是嵌套的 `Node` 树。所有文件的节点都追加进 `Loader` 拥有的同一个 arena，节点之间只保存 `NodeId(u32)` 下标：

```rust
struct Node { span: Span, kind: Kind }

enum Kind {
    Scalar(Scalar),
    Sequence { items: Range<u32> },
    Mapping { entries: Range<u32> },
    FileRef { path: Span, target: Option<NodeId> },
}
```

`Sequence` 和 `Mapping` 的范围指向 arena 旁的孩子数组，数组元素是 `NodeId`；标量只保存文件缓冲区中的片段。文件根节点也有 `NodeId`。解析一个被引用的文件只是把它的节点追加进同一个 arena 并得到根下标；`@file` 节点第一次被解析时把 `target` 填成最终目标的下标，同时保留原来的路径片段给 Registry 取键和错误诊断。以后访问从引用节点直接跳到目标，不复制节点、不建立新的树，也不把节点包进 `Rc<RefCell>` 之类的共享所有权容器。arena 只增长，已经得到的 `NodeId` 不失效；相对路径、循环检测和失败时的引用链仍在 `Loader` 内处理。

加载协议是：

```rust
pub trait Load<C: ?Sized>: Sized {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError>;
    fn load_missing(loader: &mut Loader, ctx: &mut C, field: &str) -> Result<Self, PackError> {
        Err(PackError::missing(field))
    }
}
```

`NodeId` 是节点 arena 的下标，复制它不涉及引用计数；`Loader` 持有节点 arena、压缩包、已解析文件的根节点和引用目标缓存；内容上下文 `C` 是 `Load` 的显式 `&mut C` 参数。未实现 `load_missing` 的类型不能省略，`Option<T>` 覆盖它并在字段缺失时返回 `None`；`null` 的读取仍由 `Option<T>` 的 `load` 处理。类型通过 `loader` 用 `NodeId` 读取嵌套字段、序列和映射，也可以通过 `loader` 取得游戏上下文，但通用层不解释上下文的含义。加载结果拥有自己的数据，不借用 arena 或 YAML 文档的生命周期。

根加载入口只做一件事：从 ZIP 读 `pack.yml`，把这个根节点的 `NodeId` 交给调用者选择的类型：

```rust
pub fn load<C, T: Load<C>>(bytes: &[u8], context: C) -> Result<T, PackError>
```

`ccineud-resources` 不知道 `T` 是行为包、资源包还是别的结构；具体入口类型由主侧或客户端定义，并在自己的 `Load` 中读取清单和委托容器。`Option`、`Vec`、数值、`String`/`Box<str>`、序列和映射这些通用形态由 resources crate 提供实现；`ccineud-common` 的类型实现内容相关的部分。

具体类型的加载关系由 trait 串联起来：

* `Registry<T>` 实现 `Load<C>`（要求 `T: Load<C>`），所以任何表只要条目类型实现 trait，就能由通用代码拆分文件和取键。
* `BehaviorPack` 实现 `Load`。它按标签、地块、地形预设、元件、线路的顺序加载五个表，把已构造的标签表和地块表放进上下文，让后续条目的语义引用能解析；最后填入派生的 `schema`，重算 `content_hash`，再交给现有的 `BehaviorPack::validate` 检查跨表约束。这里涉及表和表的依赖，因此它的实现写在内容层，不由宏猜测。
* `ResourcePack` 也实现 `Load`。加载上下文提供同名元件定义作为接口，符号表达式在这个上下文中编译；资源包在不同的行为包接口下加载会得到各自的 `ResourcePack`，客户端按接口缓存。资源包中不依赖行为的表可以在接口出现之前先读取，用于启动界面；需要行为接口的部分等到有接口时再执行 `ResourcePack::load`。
* `ElementDef`、`LineDef` 这类拥有局部表达式作用域的定义自己写 `Load`：先读到参数声明，把参数名和类型放进上下文，再读其余字段和表达式。嵌套的 `ElementPrimitive` 等普通结构可以用 derive；`Function` 自己的 `Load` 从当前上下文取作用域并调用表达式编译器。表达式规则不进入通用加载层。
* 清单入口类型也实现 `Load`：读包字段，取出只含容器字段的映射视图，调用 `BehaviorPack::load` 或 `ResourcePack::load`。

这些实现可以访问和修改上下文，所以加载过程不是把 YAML 机械地变成扁平结构：表之间的依赖、当前的元件作用域、资源绑定的接口都由内容层在 `Load` 中维护顺序。`ccineud-resources` 只负责在正确的节点、路径和引用状态下调用它们。

普通结构由 `ccineud-resources-macros` 的 `#[derive(Load)]` 生成实现。宏为结构体生成一个对上下文 `C` 泛型的实现，要求每个字段类型实现 `Load<C>`；结构体的字段写成同名映射字段，未知字段报错，缺失字段走该字段类型的 `load_missing`，因此只有实现为可缺失的类型（通常是 `Option<T>`）才能省略。元组结构按序列读，只有一个字段的元组结构直接读内部值；枚举没有载荷的变体写名称字符串，有载荷的变体写成以变体名为键的单键映射，载荷再按字段规则读取。名称使用 Rust 字段名和蛇形的枚举变体名，不提供改名、跳过或默认值属性；这些情况下直接手写 `Load`。宏只生成字段转发，不生成字段之间的逻辑，也不为任何具体类型写特例。

`BehaviorPack`、`ResourcePack` 和拥有局部作用域的定义不靠字段顺序碰运气。行为包要按依赖顺序使用上下文，资源包要访问元件接口，元件定义要先建立参数作用域；这些类型的 `Load` 实现是手写的，或者只把其中最普通的结构交给 derive。derive 不是另一个加载器，只是实现同一个 trait 的简写。它的泛型实现也让同一个条目类型能用于不同的上下文，只要字段都支持那个上下文。

## YAML 中的数据形状

普通类型的数据形状遵循 derive：结构写成字段映射，枚举写成单键映射，字段名与 Rust 字段名一致，枚举键是变体名的蛇形形式；没有载荷的枚举写字符串。`Option<T>` 字段可以省略或写 `null`，其余字段必须出现，`Vec` 写序列。未知字段、缺失的必填字段和类型不符都报错。特殊类型由自己的 `Load` 定义形状，但同样拒绝未知字段、明确缺少字段时的规则，不能悄悄填入一个默认值。

```yml
params:
- name: closed
  display_name: l10n.param.breaker.closed
  typ: bool
  default: true
ports:
- nets: [0]
- nets: [1]
primitives:
- resistor:
    r: 'closed ? 1e-6 : 1e12'
    in_port: 0
    out_port: 1
```

这个片段省略了 `bounding_box` 等必填字段，只展示枚举、参数和表达式字段的形状。`ElementPrimitive::Resistor` 写成 `resistor`，字段仍是 `r`、`in_port`、`out_port`；`Typ` 写成 `f64`、`i32`、`u32`、`bool`、`text` 或 `matrix(rows, cols)`。几何值、颜色、向量、边界等按各自类型的 `Load` 写，向量用元素序列。参数默认值和上下界按参数声明类型解释为 `Value`；整数字面量只作为整数类型，`f64` 的默认值要写出小数点或指数。

内容层中需要特别说明的形状有：

* `Function` 字段写成字符串表达式，不写指令数组；它的 `Load` 从上下文取得作用域，所以这个字段只能出现在已经建立了相应作用域的类型中。
* `TagSet` 写标签的稳定键序列（`@key:` 引用），加载时按父容器上下文解析成 `RegistryId<TagDef>`；未知标签是错误。标签集合的顺序和重复不参与内容。
* `TileSource::Fixed` 用 `@key:` 写地块类型的稳定键和该类型内的变体号，加载时在上下文中的地块表里换成扁平的 `TileStateId`；`Procedural` 写随机种子。`TileRegistry` 及地块条目中的 `TileId`、`first_state`、总状态编号都是构造时算出的值，不在文件里出现。`TileRegistry` 因此有自己的 `Load`。
* 块内部的结构编号仍是数字，例如 `InternalNet` 的编号和 `PortDef.nets`；它们是单条定义内的局部编号，不是跨表的稳定引用。
* 本地化键、资源表键在同容器引用字段中写成 `@key:<键>`，跨容器引用保留 `RegistryKey` 文本；表自身的条目键仍是映射键或文件名。

Registry 条目的键总是在条目外，条目正文不包含键；条目文件的根就是值类型本身。条目文件的文件名只在数组写法中成为键。运行时产生的 `RegistryId`、`TileId`、`TileStateId` 都不写进文件。所有表的键都使用稳定键；只要键和值不变，文件被拆分、移动到别的目录或与其他条目合并都不改变运行时句柄的排序结果。

## 表达式

`Function` 字段写成 YAML 字符串，内容是表达式源代码：

```yml
primitives:
- resistor:
    r: 'closed ? 1e-6 : 1e12'
    in_port: 0
    out_port: 1
```

不再写指令数组，不在 Rust 代码里拼 `Inst`，也没有 `Param(0)` 这样的编号。`ccineud-common` 为表达式新增解析器和编译器，得到原来的 `Function`；`ccineud-resources` 不认识这门语言。表达式保存在文件里的形态是源代码，按所在文件的实际字符串加载，编译发生在拥有者的 `Load` 中。不会在求值时解释 YAML 或语法树。

表达式沿用现有指令集的能力，不引入新运算。语法是：

* 字面量：`true`、`false`、字符串（双引号，支持常规转义）和数字；十进制或带指数的数字是 `F64`，不带小数点和指数的整数字面量按所在的整数类型取 `I32` 或 `U32`，无法表示时报编译错误；需要 `F64` 时写 `2.0` 这样的形式。
* 变量是已声明参数的名字；`length` 在线路定义中表示长度；`merged(group)` 在单线图谓词中查询端口组是否处于合并状态，`group` 是模型内端口组编号的字面量，不是运行期表达式。
* 运算符：`-`（一元和二元）、`!`、`+`、`*`、`/`、`<`、`<=`、`>`、`>=`、`==`、`!=`、`&&`、`||`，以及 `cond ? a : b`。优先级和结合性是通常的数学与逻辑运算顺序，括号可以改变顺序。比较和相等沿用现有指令，只接受 `F64`；逻辑运算只接受 `Bool`。同一种算术运算的两个操作数必须是同一数值类型，不做隐式拓宽。
* 函数：`abs`、`sqrt`、`min`、`max`、`pow`、`sin`、`cos`、`atan2`、`floor`、`ceil`、`clamp`、`sign`，参数个数和含义与对应指令相同；`f64(x)`、`i32(x)`、`u32(x)`、`bool(x)` 是显式转换，对应 `Convert`。`min`、`max` 接受两个或更多参数。
* 矩阵：嵌套序列字面量 `[[...], ...]` 生成 `BuildMatrix`，形状由行列数确定且各行等长，元素是 `F64`；矩阵与 `F64` 用 `*` 相乘时矩阵在左，对应 `MatScale`。不提供矩阵加法或矩阵乘矩阵，因为指令集没有这些运算。

表达式是纯的，没有赋值、局部变量、循环或用户函数。`&&`、`||` 和条件表达式不会短路：现有 `Select` 先求条件再求两类分支，两个分支的错误即使没被选中也会留下运行期错误。重复写同一个子表达式就重复计算。没有字符串拼接；需要由多个本地化字面量、表达式值和数值组成的文本继续用符号文本的分段结构。

名字在编译时解析为形式参数，编译结果仍是 `Function`。每个字段的表达式只生成一个输出，结果类型由拥有它的字段决定，例如电阻和输出表达式是字段声明的类型、符号谓词是 `Bool`、数值标签是 `F64`；编译时按这个类型检查表达式。同一个名字在一条表达式中多次出现只生成一个形式参数；按首次出现顺序编号，源文本的空白不影响结果。形式参数的来源按拥有者决定：

* 元件定义内的原语和输出表达式只可读该元件的参数；参数名就是表达式里的变量名。
* 线路定义的表达式可以读参数，还可读 `length`，对应 `ParamSource::LineLength`。
* 资源包单线图符号的谓词可以读同名元件的参数和 `merged(group)`；文本表达式可以读参数。当前客户端给符号求值提供的来源只有参数和合并状态，因此输出列和线路长度还不可作为符号表达式的名字。

参数名必须是唯一的 ASCII 标识符，不能与在该位置有特殊含义的关键字或函数名相同；同一元件或线路定义里参数名重复会报错，否则名字解析没有唯一结果。输出列的显示名是本地化键，不是这种标识符；目前不在表达式中按名字引用输出列。

表达式编译器在内容层自己的 `Load` 中使用。行为包的 `ElementDef::load` 先读参数声明、建立参数作用域，再加载原语和输出表达式；`Function` 的 `Load` 随后把源文交给编译器。资源包的符号表达式引用另一个包中的元件参数，所以 `ResourcePack` 的 `Load` 必须携带元件定义上下文；它执行时按当前 registry 条目的键找到同名元件，用其参数接口编译。这样同一份资源文件可按不同接口加载成不同的资源包，`ccineud-resources` 不需要知道表达式，也不需要把行为包类型放进资源加载器。客户端保存已解析的文件和每个接口的加载结果，接口或资源包失效时丢弃对应结果。

## 加载、校验与确定性

一次加载失败不产生半个包。行为包列表只有在所有包都成功时才替换当前列表，失败时继续使用旧列表；资源包同样整体替换，失败时保留上一份。加载错误至少包含 ZIP 内文件、YAML 中的位置、引用链（如果有）和表达式内的位置；`ccineud-resources` 报告引用、语法和形状错误，内容层报告的语义错误会把这些位置一起带出。未知字段、类型错误和表达式错误都应指出可以修正的位置，而不是只有一句「内容无效」。

成功与否和结果只由包的内容决定。Registry 在构造时按稳定键排序，所以清单、映射中的字段顺序和 ZIP 成员的排列都不影响结果；把一张表从内联对象拆成数组引用同样的文件，或把条目在文件之间移动，只要键和值不变，构造出的 `BehaviorPack` 和内容哈希就相同。表达式编译按首次出现顺序生成形式参数，同样的表达式文本得到同样的 `Function`，文件路径和表达式在 YAML 中的位置不进入内容哈希。资源包不参与行为包的内容哈希。浮点数从 YAML 解析到 `f64`/`f32` 后按位模式进入现有哈希；加载器不额外做字符串格式化再解析。

加载行为包时先读清单和引用，构造标签表，再构造地块表，然后构造地形预设、元件定义和线路定义。这个顺序由 `BehaviorPack` 的 `Load` 维护，因为它决定哪些表已经可供语义引用使用；通用的 Registry 和文件引用层不参与这个决策。构造完成后写入 `schema`，从表重算 `content_hash`，再调用现有的 `BehaviorPack::validate` 检查跨表约束和表达式形式参数来源。主侧的 `validate_packs` 保留包名唯一性、默认预设是否存在于本包以及哈希是否一致的检查。

资源包在读取 ZIP 时只为不依赖行为的表构造运行时值；符号表的加载由携带元件接口的 `ResourcePack::load` 完成，编译失败作为该元件的资源绑定错误报告，不会 panic，也不会使用替换表达式。对某个元件定义的绑定沿用现有的端口数和锚点完整性检查。资源包在不同接口下的结果互不影响，一个接口下的失败不会改变另一个接口已经得到的资源包。

## 接入游戏与内置内容

主侧的组合根在启动前从宿主取得行为包 ZIP 的字节。把现有 `BuiltinProvider` 换成一个持有 ZIP 字节的来源，`ContentProvider::load` 每次调用都让通用入口读取这些字节，接收入口类型和内容层定义的加载上下文，再从入口构造内容包列表；`Game::reload_content` 的「成功才替换、失败保留旧列表」语义不变。客户端从宿主取得资源包 ZIP 字节，先加载不依赖行为的表和源文件，再在元件接口可用时为实际使用的行为包执行 `ResourcePack::load` 并缓存。资源包的替换使客户端资源版本递增，所有依赖它的符号缓存和几何缓存一起失效。

仓库中的内置内容改为 YAML 源文件，每个包一个目录，目录根有 `pack.yml`，构建步骤把目录压成 ZIP，游戏加载这份 ZIP。行为包 ZIP 只进入服务器侧，资源包 ZIP 只进入客户端侧，保持现在渲染构建不携带行为内容的边界。原先生成内置行为包的 `BuiltinContent`、`content` feature 中的装配代码，以及客户端构造 `builtin_pack()` 的代码都要删掉；测试可以继续用 Rust 直接构造小包做边界用例，但游戏运行时不应保留这些生产构造器，否则同一份内容会有两个来源。构建脚本或 `xtask` 在打包前用同一个入口类型和加载上下文校验目录，避免只把错误留到启动时。

`Registry` 移到 `ccineud-resources` 后，`ccineud-common` 中引用 `Registry`、`RegistryId`、`RegistryBuilder` 的路径改为从 resources crate 引入；`ContentHasher`、`BehaviorPack` 的哈希和编解码保持原有行为。加载 trait、宏和内容类型不在同一个 crate 中：pack 提供机制与 `Registry`，macros 提供字段转发，common 决定行为内容的数据形状和语义。三者之间不需要互相知道对方的具体类型定义，只需要在具体类型的 crate 里实现 trait。

## 实施顺序与验收

先把 `Registry`、编号、构造器和它们的编解码移到 `ccineud-resources`，补上 `Load`/`Loader`、通用值类型的实现和包归档/引用层。同时建立 `ccineud-resources-macros`，用普通结构、枚举、可选字段和嵌套字段验证 derive 只生成字段转发。用依赖检查确认 resources crate 不依赖 common、main、client 或表达式模块。

然后在 `ccineud-common` 中实现具体类型的 `Load`：`Function` 通过内容层的表达式编译器加载；`TagSet`、`TileSource`、`TileRegistry` 用上下文解析语义引用；`ElementDef`、`LineDef` 自己建立局部作用域；`BehaviorPack` 自己实现表的依赖顺序、派生字段和哈希；`ResourcePack` 在元件接口上下文中加载。能用 derive 的普通结构直接派生，不能由字段顺序表达的规则留在手写实现里。主侧和客户端的入口类型再负责清单字段与容器委托。

之后把内置内容移到 YAML，按同一个入口构造 ZIP，删除生产构造器，接入宿主提供的 ZIP 和资源包替换。最后覆盖下列行为：`Registry<T>` 只靠 `T: Load` 就能拆分文件并按映射或数组构造，`BehaviorPack`/`ResourcePack` 自己实现 `Load`，derive 生成的类型满足未知字段、缺失字段和枚举规则，内容层用上下文完成标签、地块和表达式语义，引用环和路径越界报错，坏包不替换旧包，等价拆分不改变内容哈希，启动后新建文档能使用从 ZIP 读取的内置包。完成这些后，生产路径中不再有生成行为包或资源包内容的 Rust 代码。
