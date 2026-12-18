# 模型元数据直接嵌入模型文件的重构计划

## 目标

当前的文件化拆分已经落地：三维模型的名称、端口定义、外部端口与挂点映射保存在 `content/resource/models.yml`，单线图模型的名称、变体顺序、谓词、标签覆盖、端口锚点和端口合并组保存在 `content/resource/one-line.yml`；SVG 与 GLB 文件只承载绘制指令和展开后的几何，由资源包清单的 `@dir:` 字段建表。这一轮不再把 YAML 文本塞进文件，而是把模型数据编码成模型格式本身的结构：画在 SVG 里的路径就是端口，放在 GLB 场景里的节点和线段就是端口，模型文件里不再有任何 YAML 文档。

- 资源包加载只有一种模式，并且不依赖行为包：资源包加载时组装全部表。客户端为每个打开的文档创建一份 `ResourceBindings`（类型定义在 `ccineud-common`），按该文档行为包的元件定义检查模型的结构与参数兼容性，并生成“模型参数下标 → 行为元件参数下标”的映射表 `Vec<u32>`；映射保存在文档中，不是全局缓存。资源包与行为包之间不再存在“基础模式/完整模式”或按行为内容哈希重建整份资源包的区分。
- 单线图模型和三维模型都可以声明自己引用的行为数据参数：模型携带 `params` 列表，每项是参数名和静态类型。模型文件里的表达式在资源包加载时按该列表直接编译成 `Function`；`Function` 保留形参类型和请求的 `ParamSource`。模型参数顺序是模型自己的布局，不必与行为元件参数顺序一致；文档的 `ResourceBindings` 按名字匹配模型声明的全部参数与行为元件定义参数（名字和类型必须一致，行为元件可以有多余参数），生成映射表并用于求值；映射在创建或重建文档时总是重新建立。资源包加载本身不解析行为包，只在客户端为文档建立 `ResourceBindings` 时报告不兼容；不兼容是元件级的资源错误。
- 单线图模型由 SVG 文件表示，一个 SVG 是一个完整模型，模型键是文件去掉 `.svg` 扩展名的名字。文件里不写所属元件、元件名或模型名；参数由 `<ccineud:param name="..." type="..."/>` 元素声明，端口由带 `data-port` 的绘制元素表达，位置取该元素最后一个顶点，方向取最后一个线段；端口组和合并组也写在同一端口元素上；文字标签的组成部分由 `<text>` 内的字符数据和 `<tspan>` 子元素表达。一个模型可以被任意多个元件引用。
- 是否处于合并状态不再通过选择不同的 SVG 模型或整幅绘制来表达。带 `data-port` 的元素可用 `data-main-port="true"` 指定所在端口组的主端口；客户端解析合并状态时，已合并端口组的端口统一收敛到该组主端口的位置和方向，非主端口不再有独立的有效锚点。
- 删除整 SVG 模型变体机制：`OneLineModelDef` 不再有 `variants` 与 `SymbolVariant`，SVG 根元素不再有 `data-order`/`data-predicate`，`select_variant`、`variant_matches_merge` 及客户端的变体选择路径一并删除。`merged(group)` 是表达式语言的通用合法形式，`ParamSource::PortGroupMerged` 及其编译/求值/编码路径保留；本次只是不再用它选择整 SVG 变体，本次的标签表达式和未来用 `<g data-predicate="...">` 标记的绘制分组谓词都可以使用它（分组谓词的解析与显示本次不实现，也不在现有模型文件里写 `data-predicate`）。
- 三维模型由单个 GLB 表示，模型键是文件去掉 `.glb` 扩展名的名字。文件里不写所属元件或模型名；默认场景的 `extras` 可声明 `params`，每个端口是场景树里的一个标记节点，节点附带恰好三个顶点的 `LINE_STRIP` 图元，最后一个顶点是端口位置，最后一段方向是 `direction`，前一段方向是 `normal`，端口角色写在节点 `extras` 中。几何就是 GLB 自身的网格；模型文件不再写 `geometry` 引用，运行时 `Model3DDef.geometry` 仍指向同名的 `model_geometry` 槽位。一个模型可以被任意多个元件引用。
- 元件与模型的绑定从模型文件移到资源包的 `element_meta` 表：每个元件条目按稳定键写自己的显示名、描述以及所引用的单线图模型键和三维模型键；不同元件可以引用同一个模型键。模型表中不再有元件键，也不再检查模型与元件一一对应。
- 元件名属于元件而不是模型：继续使用元件实例的 `display_name`（玩家可覆盖，已有实现）与 `element_meta` 中的本地化名称作为回退；模型文件、模型类型和模型元数据不再携带名称。本次只保留现有元件名解析，不实现玩家修改元件名的 UI（服务端/客户端的世界更新与协议支持已存在，保持不动）。
- 资源包清单删除 `one_line_model` 与 `model` 两个 YAML 表字段，格式版本升为 3；`l10n` 与 `element_meta` 仍由 YAML 表承载，行为包、世界、存档和协议不变。
- 加载时把 SVG/GLB 里的标注组装成运行时 `OneLineModelDef` 与 `Model3DDef` 注册表，键为模型键；`PortGroupDef` 增加每个端口组的主端口映射，`ElementMeta` 增加模型引用。资源包编解码同步更新；客户端为每个文档创建一份 `ResourceBindings` 解析模型引用、检查兼容性并保存参数映射，再按合并状态收敛有效端口。
- 旧的 `one-line.yml`、`models.yml` 及其加载路径直接删除，不保留兼容读取；旧的格式 2 清单不再接受。
- 不引入新的外部 crate，不增加 `unsafe`，不引入额外的线程、文件系统或网络访问；文件解析仍是只读的内存解析。
- 资源文件格式的规格说明必须整合到代码的 doc 注释中，做到「注释即文档和 spec」：资源包 YAML（`pack.yml` 清单、`l10n.yml`、`element-meta.yml`）的字段、版本、引用与加载规则写在对应清单/表加载实现及资源层加载接口的模块、公开类型与函数 doc 注释中；SVG 的文件结构、命名空间、`data-*`、`<ccineud:param>`、`<tspan>`、端口/标签标注与解析规则写在 `svg.rs` 的模块与公开类型/函数 doc 注释中；GLB 的默认场景、节点 `extras`、`params`、`LINE_STRIP` 标记网格、角色映射与坐标转换规则写在 `glb.rs` 的模块与公开类型/函数 doc 注释中。跨资源层与 common 的语法语义边界也由对应公开类型和函数注释说明。`doc/implementations.md` 只保留架构级概述，格式 spec 不另写在独立文档中。

## 单线图模型：SVG

一个 SVG 文件表达一个完整的单线图模型，文件去掉 `.svg` 扩展名后的名字是该模型在 `one_line_model` 表中的稳定键，也是绘制在 `symbol_shape` 表中的稳定键。模型文件不与元件绑定，内容相同的元件共用一个模型文件即可。绘制几何、样式和文字的坐标解析规则不变，新增的是端口和文字标注：

```xml
<svg xmlns="http://www.w3.org/2000/svg">
  <path data-port="0" data-port-group="0" data-merge-group="0"
        d="M -0.25 0 L -1.0 -0.6" fill="none" stroke="#202020" stroke-width="0.06"/>
  <path data-port="1" data-port-group="0" data-merge-group="0" data-main-port="true"
        d="M -0.25 0 L -1.0 0.0" fill="none" stroke="#202020" stroke-width="0.06"/>
  <path data-port="2" data-port-group="0" data-merge-group="0"
        d="M -0.25 0 L -1.0 0.6" fill="none" stroke="#202020" stroke-width="0.06"/>
  <path data-port="3" data-port-group="1" data-merge-group="0"
        d="M 0.25 0 L 1.0 -0.6" fill="none" stroke="#202020" stroke-width="0.06"/>
  <path data-port="4" data-port-group="1" data-merge-group="0" data-main-port="true"
        d="M 0.25 0 L 1.0 0.0" fill="none" stroke="#202020" stroke-width="0.06"/>
  <path data-port="5" data-port-group="1" data-merge-group="0"
        d="M 0.25 0 L 1.0 0.6" fill="none" stroke="#202020" stroke-width="0.06"/>
  <path data-port="6" data-port-group="2" data-merge-group="1"
        d="M 0.25 0 L 1.0 1.2" fill="none" stroke="#202020" stroke-width="0.06"/>
</svg>
```

### 根元素与标注属性

- 根元素不再有 `data-element`、`data-name`、`data-order`、`data-predicate`：模型没有所属元件，也没有模型名，单线图模型没有多个整 SVG 变体。
- `svg.rs` 接受任何合法的 `data-*` 属性，不在资源层判断哪些 `data-*` 是已知的；未知的 `data-*`、把已知 `data-*` 写在错误元素上以及取值非法，都由 `ccineud-common` 在读取模型标注时拒绝。现有标准 SVG 属性的支持与拒绝规则不变，非 `data-*` 的未知属性仍由 `svg.rs` 报错。根元素额外接受并记录 `xmlns:ccineud` 命名空间声明（URI 不参与语义，只要求前缀在根上已声明）；`xmlns` 按现状接受。元素名按原始限定名识别，其他带前缀的元素名或属性按未支持内容报错，不再因为带 `:` 就被忽略。

### 模型参数声明

- 根 `<svg>` 下可以用零个或多个空的 `<ccineud:param name="<名字>" type="<类型>"/>` 元素声明参数；元素名固定为前缀 `ccineud` 的 `param`，根 `<svg>` 必须用 `xmlns:ccineud` 声明该前缀，不带前缀或其它前缀的 `param` 不是参数声明并在资源层报错。它们是模型元数据，不参与绘制，也不进入 `SymbolShape`/`DrawInst`。元素的文档顺序是模型自己的参数布局，下标从 0 开始依次对应运行时 `ModelParam` 列表和表达式编译作用域的下标；该顺序不要求与行为元件参数顺序一致，绑定时的映射规则见元件-模型绑定小节。
- `<ccineud:param>` 只能出现在根 `<svg>` 的直接子元素位置，不能有子元素或非空白字符数据；只接受 `name` 和 `type` 两个属性，缺失、重复或带有其它属性（包括样式属性和 `data-*`）都报错。
- `name` 必须是非空且唯一的 ASCII 标识符，并遵循现有表达式参数的名字规则；`type` 是表达式类型字符串 `f64`、`i32`、`u32`、`bool`、`text` 或 `matrix(<rows>,<cols>)`。没有参数声明即参数列表为空。错位或嵌套元素、非法属性结构、非法类型、非法名字和重复参数名都由 `ccineud-common` 在加载时报错并带文件与元素/属性位置。
- 标签表达式（`<tspan data-number>`/`<tspan data-text>`）可以使用该模型声明的参数名、内置函数和 `merged(group)`；`merged(group)` 的 `group` 是该模型端口组的下标，按模型构造出的 `port_group_def` 校验，越界或模型没有对应端口组是加载错误，求值时该组取所属元件实例当前的合并状态（Bool）。表达式在资源包加载时按该声明直接编译成 `Function`，找不到名字、类型不匹配等是加载错误。没有使用元件的模型也照常完整校验这里的表达式语法和类型。未来 `<g data-predicate>` 谓词同样可以使用模型声明的参数、内置函数和 `merged(group)`，不按字段特判；本次不解析该属性、不编译谓词。

```xml
<svg xmlns="http://www.w3.org/2000/svg" xmlns:ccineud="urn:ccineud">
  <ccineud:param name="closed" type="bool"/>
  <ccineud:param name="ratio" type="f64"/>
  <!-- 绘制元素与端口标注 -->
</svg>
```

### 端口：带 `data-port` 的绘制元素

- `data-port="<i>"` 表示该元素是第 `i` 个端口，必填非负整数。同一 SVG 内的端口编号从 0 开始连续且不重复，按编号（而不是文档顺序）构造 `ports` 数组；引用该模型的元件按自身外部端口顺序与之对齐。
- 只有产生折线的绘制元素可以带 `data-port`：`<path>`、`<line>`、`<polyline>`。`<rect>`、`<circle>`、`<polygon>`、`<text>`、`<g>` 和根元素上出现 `data-port` 是错误。带 `data-port` 的元素仍照常参与绘制，不是一个隐藏的元数据元素；需要不可见端口时把它本身画成无填充、无描边的路径。
- 端口位置与方向的取值规则：
  - `<path>`：按命令顺序展开全部子路径后，最后一个顶点是 `pos`；最后一个线段的方向是 `direction`。`M` 只开启子路径、不构成线段；`L`/`H`/`V` 及相对命令形成线段；`Z` 形成回到当前子路径起点的闭合线段；多条子路径时只看最后一条子路径的最后一段。完全退化（没有线段）时 `direction` 为零向量，表示不约束方向；零长度线段不参与“最后一个线段”的判定。
  - `<line>`：`(x2, y2)` 是 `pos`，`(x1, y1) → (x2, y2)` 是 `direction`。
  - `<polyline>`：最后一个点是 `pos`，最后一段是 `direction`。
  - `pos` 与 `direction` 都按现有 SVG 坐标约定对 y 取反后得到游戏模型坐标；`direction` 归一化为单位向量，全零表示不约束方向。结果必须有限。
- 端口组与合并组：
  - 带 `data-port` 的元素必须同时带 `data-port-group="<g>"` 和 `data-merge-group="<m>"`，都是非负整数。
  - `port_group[i]` 取端口 `i` 的 `data-port-group`；`port_group_def[g].merge_group` 取端口组 `g` 的 `data-merge-group`。端口组编号必须从 0 开始连续，且同一端口组的端口必须声明相同的合并组。
- 主端口：
  - 带 `data-port` 的元素可带 `data-main-port="true"`，表示它是所在端口组的主端口；该属性只接受 `true`，省略表示非主端口，写在非端口元素上或其它取值报错。
  - 每个端口组至多有一个显式主端口；若没有显式标注，取该组中 `data-port` 编号最小的端口作为默认主端口。单端口端口组的主端口就是它自己。
  - 同一端口组的所有端口仍各自声明自己的位置与方向；主端口不改变未合并状态下的端口锚点。
  - 运行时 `PortGroupDef` 增加 `main_port`（外部端口编号）。加载时校验主端口属于对应端口组。
  - 合并状态下的有效端口：客户端对每个端口组查询当前是否合并（沿用 `MergeView::port_group_merged`）；已合并的端口组只保留主端口，组内所有端口索引解析为同一个主端口锚点（位置和方向取主端口），端口标记与命中只显示/命中主端口。未合并的端口组仍按各端口自己的位置与方向工作。已合并时，非主端口元素（带 `data-port` 的 `path`/`line`/`polyline`）的整段绘制由 `BrIfMerged` 指令跳过，主端口元素与其他绘制保持不变；加载时对每个非主端口元素的指令区间生成该条件跳转，渲染只按指令流执行，不另行判断哪些路径属于端口。旧内容中合并后整幅绘图不同的外观由主端口机制取代。
- 迁移后的内置 SVG 需要让每个端口各有一个终点位于端口锚点、末段方向与端口方向一致的路径元素；多个端口位置重合时拆成多个重叠的 `<path>`，各自带不同 `data-port`。路径的拆分或重画是内容迁移的一部分。

### 文字标签：`<text>` 与 `<tspan>`

- 没有子元素的 `<text>` 保持现状：字符数据是字面量文字，`id` 可选；它仍是该绘制文字的默认内容。字符数据在实体解码后按原样保留，不裁剪、不折叠空白；多行缩进属于字符数据，带标注的 `<text>` 应紧凑书写。
- `<text>` 内可以出现没有定位和样式属性的 `<tspan>` 子元素来表达文字组成部分；带标注的 `<text>` 必须有唯一非空的 `id`：
  - 字符数据（`<text>` 的直接子节点）是 `Literal` 部分。
  - `<tspan data-l10n="<l10n键>">` 是 `L10n` 部分。
  - `<tspan data-number="<表达式>" data-decimals="<n>">` 是 `Number` 部分，`data-decimals` 为 `u8`。
  - `<tspan data-text="<表达式>">` 是 `Text` 部分。
  - 每个 `<tspan>` 恰好带上述三组属性之一；不接受其它属性、嵌套元素或定位/样式属性。`<tspan>` 内的字符数据是字面量回退文字，参与该 `<text>` 的默认显示内容，但不作为被替换部分的字面量拼进求值后的标签，也不生成 `Literal` 部分。

```xml
<text id="text0" x="0.0" y="0.0" font-size="0.42" text-anchor="middle" fill="#202020"><tspan data-l10n="l10n.symbol.generator.glyph">G</tspan></text>
```

- 资源层只提取文字元素的 `id`、样式、默认文字以及由字符数据和 `<tspan>` 组成的原始部分序列；`data-l10n` 的键查找和表达式编译在 `ccineud-common` 完成。
- 该模型的标签覆盖由这些 `<text>` 子元素生成，键是文字元素 `id`；未带 `<tspan>` 的文字不生成覆盖，沿用默认字面量。资源包加载时按模型参数声明的作用域直接编译标签表达式；编译失败是资源包加载错误。
- 标签表达式只能引用该模型声明的参数，不能引用某个元件的参数。同一模型被多个元件引用时，每个引用的元件定义都必须定义模型声明的全部参数（名字和类型一致，顺序可不同），标签表达式只编译一次并被这些元件共享；每个文档的 `ResourceBindings` 在创建或重建时为引用该模型的元件定义生成自己的参数映射，缺少参数或类型不匹配的元件定义报告资源错误，不参与标签求值。

每个 SVG 文件是一个完整模型。`ccineud-common` 在加载时统一拒绝未知/错位的 `data-*`、非法取值、缺少或非法的参数声明、缺少必需的端口标注、端口数或编号不合法、同组多个主端口、主端口不属于该组、端点/方向无法计算、非法标签结构、表达式编译失败和本地化键缺失；没有基础/完整模式的区别。模型加载阶段不读取行为包，也不检查某个行为元件是否与模型参数兼容。

坐标约定不变：SVG 仍按标准 y 向下坐标书写，绘制和端口解析时统一对 y 取反；端口坐标和方向因此直接来自图形，不再在别处另写一份。

## 三维模型：GLB

一个 GLB 文件仍只对应一个模型，文件去掉 `.glb` 扩展名后的名字是该模型的稳定键（`model` 表与 `model_geometry` 表共用这个键）。文件不再写元件键或名称；默认场景的 `extras` 不再写模型标识，只用于可选的 `params` 参数声明；元数据还包含场景树里的端口标记节点。网格与节点的几何解析（场景展开、坐标系转换、材质颜色、线段与三角形、错误定位）保持不变；标记网格额外支持单图元三点 `LINE_STRIP`，见下文。

### 模型参数声明

- 默认场景对象的 `extras` 可以带 `params` 数组声明模型引用的行为参数，元素按顺序包含 `name`（字符串）和 `typ`（类型字符串：`f64`、`i32`、`u32`、`bool`、`text`、`matrix(<rows>,<cols>)`），例如：

```json
"scenes": [
  {
    "nodes": [0],
    "extras": {
      "params": [
        {"name": "closed", "typ": "bool"}
      ]
    }
  }
]
```

- 参数名必须非空、唯一并遵循现有表达式参数命名规则；`params` 的数组顺序是模型自己的参数布局，下标对应运行时 `ModelParam` 列表和表达式编译作用域，不要求与行为元件参数顺序一致。省略 `params` 表示没有参数；未知 `typ`、重复参数名、错误字段或非数组 `params` 报错并带 GLB 路径与 JSON 位置。
- 默认场景 `extras` 中除 `params` 外的其它键、节点和其它对象的 `extras` 仍按现有规则忽略；端口标记节点 `extras` 中的角色键（`port`、`waypoint_in`、`waypoint_out`）仍按端口规则读取，与默认场景的 `params` 分别位于场景对象和节点对象。只有从默认场景根可达的节点参与标记识别；其他节点、其他场景上的角色键不参与端口定义，按普通 `extras` 忽略。未来三维模型选择/显示表达式使用这里声明的参数，按与单线图模型相同的规则在资源包加载时编译成 `Function` 并保存形参的 `ParamSource` 与类型；本次 GLB 格式只加入参数声明，不新增三维模型表达式字段。
- 运行时 `Model3DDef` 增加 `params` 字段并同步编解码；参数声明描述模型会引用哪些行为参数，创建或重建文档的 `ResourceBindings` 时按名字和类型检查元件定义是否提供这些参数，并生成模型参数到元件参数的映射。

### 端口：带角色 `extras` 的标记节点

端口不是写在 JSON 数组里的坐标，而是场景树中的一个标记节点：

```json
"nodes": [
  {"mesh": 0},
  {
    "mesh": 1,
    "translation": [-0.44, 1.55, 0.0],
    "extras": {"port": 0}
  },
  {
    "mesh": 1,
    "translation": [0.44, 1.55, 0.0],
    "extras": {"port": 1}
  }
]
```

- 默认场景节点树中从场景根可达的节点，其 `extras` 含 `port`、`waypoint_in`、`waypoint_out` 之一即为端口标记节点；这些键的值是非负整数端口/挂点编号。一个标记节点可同时声明多个角色键。不含任何角色键的节点保持原有几何/节点语义，其 `extras` 仍忽略；不在默认场景可达范围内的节点即使带角色键也不作为标记节点，按普通 `extras` 忽略。
- 标记节点引用同文件内的一个网格；该网格必须只有一个图元，模式为 `LINE_STRIP`，顶点按顺序恰好三个（索引可选，但展开后必须是三个顶点）。三点的含义固定：
  - 最后一个顶点是端口 `position`；
  - 最后一个线段（倒数第二个顶点 → 最后一个顶点）的方向是 `direction`；
  - 前一个线段（第一个顶点 → 第二个顶点）的方向是 `normal`。
  - 例如 `v0 = pos - direction - normal`、`v1 = pos - direction`、`v2 = pos`。两个方向向量各自归一化；`direction` 线段长度为零表示不约束方向（零向量），`normal` 线段长度为零是错误。任何坐标或方向不是有限值是错误。
- 标记顶点的坐标像普通网格顶点一样经过节点层次中的平移/旋转/缩放与矩阵，再经过 `(x, y, z) → (x, -z, y)` 的 glTF 到游戏模型坐标转换；方向向量只经过线性部分和同一轴向转换后归一化。因此端口位置、法线和方向可以用 Blender 等工具在模型空间里摆好，不再需要和几何分别维护一套坐标。
- 标记节点引用的网格只用于端口定义，不进入渲染用的 `ModelGeometry`；同一份标记网格可以被多个标记节点引用以复用局部形状。普通网格节点不得引用只被标记节点使用的网格，标记节点也不得引用普通网格；违反时加载报错，避免同一网格一半渲染、一半当端口。标记节点不能有子节点。
- 角色映射：
  - `port: i` 表示该标记对应第 `i` 个外部端口；编号从 0 开始连续且每个恰好出现一次。
  - `waypoint_in: k` 与 `waypoint_out: k` 分别给挂点 `k` 的输入和输出模型端口；挂点编号按现有 `waypoint_ports` 契约从 0 开始连续，每个输入、输出恰好出现一次。
  - 带角色键的节点若没有引用网格、重复角色编号、编号空洞、引用不存在的网格或图元、图元不满足单图元三点 `LINE_STRIP` 结构都使加载失败。`port_defs` 的模型端口编号按默认场景节点树的确定遍历顺序（遇到标记节点时）分配，`external_ports` 与 `waypoint_ports` 由角色映射回填。
- 普通网格仍只支持 `TRIANGLES` 与 `LINES`，`LINE_STRIP` 图元只允许出现在被标记节点引用的网格中；标记网格额外支持单图元三点 `LINE_STRIP`。动画、蒙皮、相机、灯光、附件、默认场景 `extras` 中除 `params` 外的键和其它 `extras` 仍按现有规则忽略或拒绝。

## 元件名与元件-模型绑定

### 元件名

现有代码已经按“元件名属于元件实例/元件条目，不属于模型”实现，本次保持不变：

- 世界里的 [`Element::display_name`] 是元件实例自身的名字；`World::set_element_name`、`WorldUpdateRequest::RenameElement`、`WorldUpdate::ElementName` 及客户端应用路径已经存在，名字随世界编码/存档/协议同步。
- 单线图、地图视图、欢迎/对象面板显示元件名时优先用实例 `display_name`，为空再取 `element_meta` 中该元件条目的本地化 `name`，再退回元件稳定键。玩家修改元件名的 UI 目前没有接入，本次不实现；模型文件与模型类型不再参与元件名的来源。
- 模型自身的 `Model3DDef.name` 与 `OneLineModelDef.name` 字段没有任何显示用途，随模型去绑定一起删除；`l10n.model.*.name`、`l10n.symbol.*.name` 等不再被引用。

### 绑定表：`element_meta`

元件通过资源包的 `element_meta` 表显式引用模型；模型文件只按文件键存在，不包含元件信息：

```yaml
element.breaker:
  name: "@key:l10n.element.breaker.name"
  desc: "@key:l10n.element.breaker.desc"
  one_line_model: "@key:element.breaker"
  model: "@key:element.breaker"
element.breaker.3p:
  name: "@key:l10n.element.breaker.3p.name"
  desc: "@key:l10n.element.breaker.3p.desc"
  one_line_model: "@key:element.breaker.3p"
  model: "@key:element.breaker.3p"
```

- `element_meta` 仍以元件稳定键为键；新增 `one_line_model` 与 `model` 两个可选字段，值是模型表（`one_line_model`/`model`）的稳定键，YAML 写 `@key:<模型键>`。省略或 `null` 表示该元件没有对应模型，保留客户端现有的缺模型占位/错误行为。
- 两个引用在 `ElementMeta` 中读取为 `Option<RegistryKey<OneLineModelDef>>` 与 `Option<RegistryKey<Model3DDef>>`；资源包加载完成模型表后校验：非空引用必须在对应模型表中存在，否则加载报错。资源包加载不检查模型参数、端口数或挂点数与行为元件的兼容性；这些检查在客户端为文档创建或重建 `ResourceBindings` 时进行。
- 不同元件条目可以写相同的模型键，指向同一个模型；模型表不按元件键建表，模型文件之间没有元件绑定关系或重复元件检查。多个元件共享模型时，绘制、端口、端口组、几何与包围盒只存一份；模型的 `params` 声明和标签表达式编译结果是模型自身的数据，标签表达式在资源包加载时按模型声明编译一次，由所有定义了这些参数的元件共享；每个文档的 `ResourceBindings` 为引用该模型的每个元件定义生成参数下标映射表。缺少声明参数、类型不匹配、端口数或挂点数不匹配的元件定义在创建或重建 `ResourceBindings` 时报告元件级资源错误（见 common 与 client 小节）。
- 模型表的键是 SVG/GLB 文件去掉扩展名后的名字；内置文件可继续用现有文件名作为模型键，`element_meta` 显式写出引用关系。

`ElementMeta` 增加上述引用字段并同步 `Encode`/`Decode`；YAML 字段加载继续使用现有 `RegistryKey` 的 `@key:` 解析。`ElementDef` 行为包结构不变，行为包仍不引用资源模型。

### 文档级绑定：`ResourceBindings`

- `ResourceBindings` 定义在 `ccineud-common`，由客户端为每个打开的文档保存一份。它属于客户端文档的派生数据，不放进全局 `Resources`，也不进入 `World`、存档或协议。
- 创建每个文档时总是用该文档的 `BehaviorPack` 与当前 `ResourcePack` 新建一份 `ResourceBindings`，不复用其他文档的结果或按内容哈希缓存。资源包整体替换时重建所有打开文档的 `ResourceBindings`。
- 构造时对每个元件定义按稳定键查找 `element_meta` 的 `one_line_model`/`model` 引用，解析到模型表，并完成结构兼容性和参数兼容性检查；保存解析到的模型引用、不兼容原因以及映射表。绑定失败不阻止资源包含其他元件定义绑定成功。
- 结构兼容性：单线图模型的 `ports.len()` 与 `port_group.len()` 必须等于元件定义的外部端口数；三维模型的 `external_ports.len()` 必须等于外部端口数，`waypoint_ports.len()` 必须等于元件定义的 `waypoint_count`。端口组索引、主端口归属由模型加载校验保证。
- 参数兼容性：模型 `params` 中的每一项都必须能在引用元件定义的参数列表中找到同名且同类型的一项，顺序不限，元件定义可以有多余参数；为每个模型参数记录“模型参数下标 → 元件参数下标”的 `Vec<u32>` 映射。缺少同名参数、类型不一致或端口/挂点数量不符都是该元件定义的绑定错误。
- 求值时模型 `Function` 的 `ParamSource::Param(model_index)` 按该映射解析为实例 `params[映射值]`；同一模型被多个元件定义引用时共享模型的绘制、几何、端口、`params` 声明与编译后的 `Function`，每个文档的 `ResourceBindings` 中各自保存对应元件定义的映射。

## 资源包清单

清单格式升为 3，删除两张模型元数据 YAML 表字段，只保留本地化、元素元数据和两个资产目录：

```yaml
format: 3
l10n: "@file:l10n.yml"
element_meta: "@file:element-meta.yml"
symbol_shape: "@dir:symbols"
model_geometry: "@dir:meshes"
```

- 清单仍拒绝未知字段和缺失字段；`format` 不是 3 的清单（包括现有格式 2）直接报错，不尝试兼容。
- `symbol_shape` 与 `model_geometry` 仍是直接写在清单里的 `@dir:` 字段，不接受 `@file:` 引用；目录规则不变：只读直接文件、只接受 `.svg`/`.glb`、去扩展名建键、空键与重复键报错、按稳定键排序、缺失目录和子目录报错。
- `one_line_model`、`model` 字段从清单与加载代码中删除。

## 加载接口与数据流

模型文件里不再有 YAML 文档。资源层负责解析文件格式、保留每个元素的完整原始属性列表（名字、值、位置）与元素结构并提取几何信息；游戏层负责 `data-*` 的名字/位置/取值是否合法、`<ccineud:param>` 与 `<tspan>` 的属性集合是否合法、文字表达式编译、本地化键查找和包围盒计算。普通 SVG 元素的标准属性仍按现有规则由 `svg.rs` 接受或拒绝，`<ccineud:param>` 与 `<tspan>` 的完整属性集合交由 `ccineud-common` 判定。

资源文件格式的规格说明按归属写入代码的 doc 注释，不单独维护格式文档：资源包 YAML 的清单字段/版本、表结构与 `@key:` 引用规则写在清单与表的加载入口、`ElementMeta` 等公开类型及对应 `Load` 实现的 doc 注释中，`@file:`/`@key:`/`@dir:` 与目录装载规则写在 `Loader`/目录装载接口的 doc 注释中；SVG 模型格式写在 `svg.rs` 的模块与公开函数 doc 注释中；GLB 模型格式写在 `glb.rs` 的模块与公开函数 doc 注释中。资源层与 common 的分工（资源层解析语法和提取原始字段/几何摘要，common 判定 `data-*`、参数/标签属性、表达式与本地化语义）也必须在这些入口的 doc 注释中说明，使代码本身就是资源文件格式的文档和 spec。

### `ccineud-resources`

- `svg.rs`：接受任意合法名字的 `data-*` 属性（包括未知属性），不判断属性是否已知或是否出现在允许的元素上，只把它们按元素收集为原始属性（名字、值、位置）；根上的 `xmlns` 与 `xmlns:ccineud` 作为命名空间声明接受并记录，元素名按原始限定名识别——只有根声明了 `ccineud` 前缀时 `<ccineud:param>` 才作为参数声明元素，不带前缀或其它前缀的 `param` 按未支持元素报错，其他带前缀元素名或属性按未支持内容报错。识别根 `<svg>` 下空的 `<ccineud:param name="..." type="..."/>` 自定义元素，按文档顺序收集其原始 `name`/`type` 属性与位置，不把它作为绘制元素生成 `DrawInst`。在生成 `SymbolShape` 的同时产生原始标注数据和几何信息：每个元素的完整原始属性列表（名字、值、位置，不仅 `data-*`；`<ccineud:param>` 与 `<tspan>` 的全部属性也包含在内）、元素种类与子元素结构、参数声明、路径类元素的最后顶点与最后线段方向等几何摘要、文字元素的内容/子元素结构与默认字面量。资源层不解析 `data-port`/`data-main-port`/`data-l10n` 等属性语义，也不判断参数声明的名字/类型是否合法；对 `<ccineud:param>` 与 `<tspan>` 不套用普通绘制元素的样式/位置属性接受或拒绝规则，只完整保留原始属性和结构交给 common。非 `ccineud:param` 的未支持元素、非 `data-*` 的未知属性仍按现有 SVG 规则在资源层报错。`SymbolShape` 与 `DrawInst` 的运行时字段保持现状，不保存标注原文或表达式字符串。
- `glb.rs`：识别默认场景可达的端口标记节点，读取单图元三点 `LINE_STRIP` 顶点，按节点变换和轴向转换派生位置、法线与方向，同时记录角色映射；另外原样提取默认场景 `extras` 中的 `params` 声明，交给 common 校验。`LINE_STRIP` 只允许出现在被标记节点引用的网格中；标记图元从展开的 `ModelGeometry` 中排除；其它几何解析与颜色/坐标转换不变。场景 `extras` 除 `params` 外的键、节点和其它 `extras` 仍按现有规则忽略或拒绝。
- `asset.rs`：目录装载结果在纯 `Registry<SymbolShape>`/`Registry<ModelGeometry>` 之外，为每个文件键附带其原始标注数据表（含模型参数声明）。标注只在本次装载中存在，不进入 `SymbolShape`、`ModelGeometry` 或最终 `ResourcePack`。扩展名、键规则、排序和目录错误规则保持资源层现有实现。
- 格式规格写在代码里：`svg.rs` 与 `glb.rs` 的模块、公开类型和公开函数 doc 注释同时是各自文件格式的 spec，列出接受的元素/场景数据结构、属性与 `extras` 字段、命名空间与合法取值、端口标记/标记网格规则、几何摘要和错误定位规则；`Loader`/`load_directory_registry` 与 `asset.rs` 的 doc 注释说明 YAML 的 `@file:`/`@key:`/`@dir:` 引用语法、目录字段和目录装载规则。这些注释必须与实现同步更新，不依赖单独的格式文档。
- 不需要为模型元数据新增 YAML 解析入口或内存文本源；现有 `Loader`/`Load` 只继续用于 `l10n`、`element_meta` YAML 表、清单和目录字段。资源层可以定义承载上述原始标注的最小数据类型（键、文本、数字、向量、完整属性列表与位置），但不包含表达式、`RegistryId`、模型或文本标签的游戏类型。

### `ccineud-common`

- `ResourcePack::load` 的组装顺序调整为：收集 `l10n`、`element_meta` 的 YAML 条目并预收集键；装载 `symbol_shape`、`model_geometry` 及其标注表；装载 `l10n`、`element_meta` 表；由 GLB 标注按 GLB 文件键组装 `model` 表；由 SVG 标注按 SVG 文件键组装 `one_line_model` 表；校验 `element_meta` 的模型引用；最后丢弃全部标注。`model` 与 `one_line_model` 都无条件组装，没有基础/完整模式之分。
- `model` 表：逐 GLB 取标记节点派生出的端口列表，按角色映射构造 `port_defs`、`external_ports`、`waypoint_ports`；从默认场景 `extras.params` 读取参数声明写入 `Model3DDef.params`；`geometry` 填该 GLB 的 `model_geometry` 槽位；`bounds` 继续由现有 `model_bounds` 计算；模型键为 GLB 文件键，不检查元件绑定。`Model3DDef` 删除 `name` 字段并增加 `params` 字段，同步编解码。三维模型本次没有表达式字段；未来出现选择/显示表达式时，使用同一套模型参数声明、`Function` 编译和文档 `ResourceBindings` 的兼容性检查。
- 模型标注校验：common 从原始标注中识别已知的 `data-*` 属性，按元素类型校验允许的属性集合；使用资源层保留的完整原始属性列表校验 `<ccineud:param>` 的位置（只允许根直接子元素、空元素、仅 `name`/`type`）、名字合法性/唯一性、类型字符串和文档顺序，校验 `<tspan>` 恰好带一组标注属性且没有其它属性、嵌套元素或定位/样式属性，以及 GLB 默认场景 `extras.params` 的字段/类型/顺序。未知 `data-*`、已知属性出现在错误元素上、取值格式错误、`<ccineud:param>`/`<tspan>` 上的多余属性都在 common 报错并带文件与元素/属性位置。端口的位置、方向由资源层提供的路径几何摘要和 common 校验通过的 `data-port` 属性共同得到。
- `one_line_model` 表：逐 SVG 取参数声明、端口、端口组和文字部分，模型键为 SVG 文件键；`drawing` 填该 SVG 的 `symbol_shape` 槽位，`ports` 取端口标注推导的位置与方向，`port_group` 与 `port_group_def`（含 `main_port`）由端口标注构造并校验各组恰有一个有效主端口，`bounds` 继续由现有 `symbol_bounds` 计算，SVG 的 `<ccineud:param>` 参数声明按文档顺序写入 `OneLineModelDef.params`。`OneLineModelDef` 删除 `name` 与 `variants`，原 `SymbolVariant` 的 `drawing`、`ports`、`bounds` 直接作为模型字段，`SymbolVariant` 类型删除。
- 文字标签：`<tspan data-l10n>` 在 `l10n` 表中按稳定键查找并转成 `RegistryId<L10nKey>`；`Number`/`Text` 表达式在资源包加载时按模型自己的 `params` 声明直接编译成 `Function`，`Function` 保留形参类型和 `ParamSource`（参数为 `ParamSource::Param(index)`，`merged(group)` 为 `ParamSource::PortGroupMerged(group)`），编译失败（未声明名字、类型不匹配、语法错误、`merged` 的端口组下标越界）是资源包加载错误。同一模型被多个元件引用时表达式只编译一次，标签表保存在模型自身，不由元件分别生成；每个元件与模型参数的匹配关系和下标映射在客户端为文档创建或重建 `ResourceBindings` 时建立。
- 表达式语言能力保留：`merged(group)`、`ParamSource::PortGroupMerged`、合并查询、编译/求值/编码路径继续留在 common 中；模型表达式不再按字段决定 `merged` 是否合法，标签和未来 `<g data-predicate>` 分组谓词都可以使用模型声明的参数、内置函数和 `merged(group)`。本次没有模型谓词字段，资源包加载不解析 `data-predicate`、不编译谓词，客户端也没有整 SVG 变体选择调用方；但加载器编译标签等已有模型表达式时会正常解析 `merged(group)`，并按模型的 `port_group_def` 校验组下标。
- 资源包加载不读取、查找或校验行为包：模型可以与任意行为包独立构建、编码和共存。`Model3DDef` 与 `OneLineModelDef` 保存的 `Function` 形参只请求 `ParamSource` 与类型；具体行为元件是否提供这些参数由客户端为文档创建或重建 `ResourceBindings` 时按名字检查并生成 `Vec<u32>` 映射。资源包整体替换与代次逻辑不变。
- `ResourceBindings` 定义在本 crate：由 `BehaviorPack` 的元件定义与 `ResourcePack` 构造，按元件定义稳定键保存解析出的模型引用、端口/挂点结构与参数兼容性结果、错误和模型参数到元件参数下标的 `Vec<u32>` 映射。它不读取文件，也不在资源包加载或全局 `Resources` 中构造；客户端每个文档持有一份并在创建文档或资源包替换时构造（规则见元件-模型绑定小节）。
- `world::geometry` 的资源解析改为经 `ResourceBindings`：`element_port_anchor`、`element_waypoint_anchor`、`line_route` 不再用元件定义稳定键直接查 `model` 表，改为接受或使用对应文档的 `ResourceBindings` 提供的模型引用与兼容性结果；所有调用点和测试同步更新。`ResourcePack` 只保留按模型键访问模型表的方法，不再承担按元件键解析模型的职责。
- `l10n.yml`/`element-meta.yml` 的表结构、`@key:` 引用语义和模型标注的语义校验规则写进 `ElementMeta` 等公开类型及对应 `Load` 实现的 doc 注释，并与 `ResourcePack::load` 的组装顺序保持一致；这些注释是资源包 YAML 与模型标注语义的规格来源。

### `ccineud-client`

- 清单字段常量删除 `one_line_model`、`model`，`format` 只接受 3；错误信息同步更新。资源加载只有单入口，加载完成即得到完整资源包；删除按行为内容哈希缓存或重载整份资源包的逻辑。`Resources` 只保留全局资源包、代次以及按模型键或表槽位访问模型、绘制、几何的方法，不保存元件级绑定、参数映射或按行为内容哈希的结果。
- 删除整 SVG 变体选择逻辑：`element_symbol`、`preview_symbol` 通过所属文档的 `ResourceBindings` 取得元件定义的 `one_line_model` 模型引用并查模型，不再调用 `select_variant`；删除 `symbol::OneLineModelDef::select_variant`、客户端 `merge::select_variant`、`variant_matches_merge` 及相关的合并端口重合校验和“没有匹配变体/变体未对齐”错误路径。客户端按模型字段读取 `drawing`、`labels`、`ports`、`bounds`，缺模型或绑定不合法时沿用现有占位与错误报告方式。
- 三维模型的使用同样经文档 `ResourceBindings` 解析的 `element_meta.model` 引用：原先按元件稳定键直接查 `model`/`model_geometry` 的映射、命中、网格显示与边界预取改为使用该文档 `ResourceBindings` 中解析出的模型引用；多个元件引用同一模型时复用同一几何与端口定义；模型 `params` 的名字/类型匹配和下标映射与单线图模型共用同一套规则。
- 元件名的显示逻辑不变：单线图/地图/面板仍优先实例 `display_name`，再取 `element_meta.name` 的本地化文本，不读取模型字段；本次不接入玩家修改元件名的 UI。
- 有效端口解析按当前合并状态收敛：`element_geometry`、`schematic_port_anchor_at`、端口标记绘制与命中在端口组已合并时用 `port_group_def[group].main_port` 的锚点和方向代替该组各端口自己的锚点；未合并时仍按各自端口。命中、布线和合并视图共用这一份有效端口结果。
- 合并视图不再因为端口未重合而拒绝模型；端口数与 `ports` 长度等结构绑定由文档 `ResourceBindings` 统一校验，合并视图直接使用其有效性结果并把合并状态传给有效端口解析。
- 模型表达式求值：客户端绘制单线图标签（以及未来加入的三维选择/显示表达式）时，从所属文档的 `ResourceBindings` 取得对应元件定义的参数映射，把模型 `Function` 的 `ParamSource::Param(model_index)` 解析为实例 `params[mapping[model_index]]`；`ParamSource::PortGroupMerged(group)` 解析为所属元件实例当前的端口组合并状态（`MergeView::port_group_merged`），预览等没有合并实例的场景按全部未合并（false）取值。映射不匹配的元件定义不参与模型表达式求值，按绑定错误显示或报告；共享模型的 `Function` 只编译一次，不按元件或文档重新编译。
- 每个打开的文档持有一份自己的 `ResourceBindings`，存放在客户端文档的私有数据中（不放进 `World`、存档或协议，也不放进全局 `Resources`）。创建文档时总用该文档的行为包和当前资源包新建一份；资源包整体替换时重建所有打开文档的绑定。`Resources` 不提供按元件参数重新编译标签或缓存参数映射的接口，绘制几何、端口与 `Function` 字段仍按模型键缓存。
- `pack.yml` 清单的字段、格式版本、`@file:`/`@dir:` 限制及其加载规则写在 `ResourcePackFile` 加载实现及其 doc 注释中，作为清单格式的权威 spec；资源文件格式的其余部分由 resources/common 的代码 doc 注释说明。

## 内置内容迁移

- 删除 `content/resource/one-line.yml` 与 `content/resource/models.yml`，`content/resource/pack.yml` 改为格式 3 并删除这两个字段。
- 单线图模型收敛为 9 个 SVG（每个元件一个模型文件，保留原无条件回退变体的绘制、端口和标签；旧 `merged(...)` 谓词变体和合并专用位置不再保留，未来若需要按谓词显示不同绘制再以 `<g data-predicate>` 分组内容）。每个 SVG 的模型键为文件名去扩展名后的名字，根元素不再写 `data-element`/`data-name`；9 个 SVG 的每个端口补上一个终点位于端口锚点、末段方向等于端口方向的路径元素，带 `data-port`、`data-port-group`、`data-merge-group`；按端口顺序给每个端口组标一个 `data-main-port="true"`：单端口端口组可省略；`element.breaker.3p` 的组 0 主端口取端口 1、组 1 主端口取端口 4；`element.transformer.dyn11` 的组 0 取端口 1、组 1 取端口 4、组 2 取端口 6；`element.generator.delta` 与 `element.generator.workshop` 的主端口取端口 1。未合并状态下的端口位置/方向与旧回退变体一致，合并状态下的有效锚点与旧 `merged(...)` 变体的对应端口一致。
- 9 个 SVG 中带本地化标签覆盖的文字改为 `<tspan>`；未覆盖的文字保持字面量。`content/resource/element-meta.yml` 保留各元件的 `name`/`desc`，并为每个元件条目加上 `one_line_model: "@key:<对应模型键>"` 与 `model: "@key:<对应模型键>"`；不再有 `data-name` 或模型名。
- 9 个 GLB 去掉任何场景级模型标识（目前没有，也不需要添加）；为端口表中的每个端口添加一个端口标记节点和对应的单图元三点 `LINE_STRIP` 网格，按现有模型坐标反推出 glTF 坐标系下的顶点并写入 `port`（或对应的挂点）角色；现有模型中所有端口都是外部端口且 `external_ports` 为恒等映射，迁移后仍按该结构写出并校验。几何缓冲区、节点层次、材质颜色、包围盒与原模型一致；GLB 的 JSON 长度、二进制块和文件头长度按改写结果同步。
- 内置模型当前没有引用行为参数的表达式，因此 9 个 SVG 和 9 个 GLB 的模型参数声明可以省略（空列表）；未来隔离开关的三维模型等需要按行为数据选择/显示时，在对应 GLB 默认场景 `extras.params` 声明参数，并按相同规则与引用元件检查兼容性。
- `content/resource/l10n.yml` 中元件名称、描述和标签字形等仍被引用的条目保留；不再被引用的 `l10n.model.*.name`、`l10n.symbol.*.name` 清理。行为和协议中的元件名/元件实例 `display_name` 逻辑不变，不新增玩家重命名 UI。
- `blender/build_workshop.py` 目前以 `export_extras=False` 导出 GLB，且不导出端口标记；更新为导出端口标记节点 `extras` 并把端口标记节点/单图元三点 `LINE_STRIP` 网格纳入导出（不参与普通几何渲染），保证重新导出的车间模型仍带端口。转换脚本本身不进入运行时；转换后的 SVG、GLB 与资源包清单是唯一真源，旧 YAML 的模型数据都不再保留。
- 更新 `doc/implementations.md` 中资源包表与清单的架构级描述，删除模型元数据来自 YAML、按元件键绑定模型的说明，不重复字段级格式 spec；资源包 YAML（`pack.yml`、`l10n.yml`、`element-meta.yml`）的字段、版本与引用规则，SVG 的标注与解析规则，GLB 的 `extras`/标记网格/`params` 规则都写入对应加载实现、`svg.rs`、`glb.rs` 等代码的模块、公开类型与函数 doc 注释中，确保「注释即文档和 spec」。已归档的旧计划不再修改。

## 校验与错误

- 清单：格式不是 3、出现已删除字段或其它未知字段、缺少必需字段、目录字段写成 `@file:`，均在清单位置报错。
- `element_meta`：`name`/`desc` 本地化引用缺失、`one_line_model`/`model` 引用字段写错类型、非空引用在对应模型表中不存在，均在资源包加载时报错。省略引用按无模型处理。模型参数、端口数、挂点数与元件的兼容性不在资源包加载时报错，而在客户端为文档创建或重建 `ResourceBindings` 时报告元件级资源错误。
- SVG：`svg.rs` 只拒绝非法 XML/不支持的 SVG 元素、路径、样式和非 `data-*` 属性，并接受根上的 `xmlns`/`xmlns:ccineud` 命名空间声明；`<ccineud:param>` 只有在根声明 `ccineud` 前缀且使用原始限定名时才被识别为参数声明，其他前缀的 `param` 按未支持元素报错，其他带前缀的元素名或属性按未知内容报错。它把参数声明和完整原始属性列表交给 common。`ccineud-common` 在加载时拒绝未知 `data-*`、`data-element`/`data-name`/`data-order`/`data-predicate` 等已删除属性、把已知 `data-*` 写在错误元素上、非法 `<ccineud:param>` 声明（错位/嵌套、非空内容、缺失/多余/重复属性、名字或类型非法、重复名字）、`<tspan>` 上的多余属性、重复或空洞的端口编号、带 `data-port` 的不支持元素、缺失或非整数的端口组/合并组、同组合并组不一致、同组多个主端口、主端口不属于该组、`data-main-port` 取值不是 `true`、非法 `<tspan>` 结构、带标注文字缺少或重复 `id`、非有限坐标、按模型参数声明编译标签表达式失败和本地化键缺失。错误带文件路径和文件内位置（属性或元素位置）。
- GLB：非法标记节点（带角色键但未引用网格、角色编号重复/空洞、普通节点与标记节点混用网格、标记节点有子节点）、标记图元不是单图元三点 `LINE_STRIP`、零长度法线线段、非有限顶点或方向、几何或节点变换错误、非法默认场景 `extras.params` 声明（非数组、未知字段、非法名字/类型、重复名字）；错误带文件路径及 GLB 字节偏移或 JSON 行列。默认场景 `extras` 中除 `params` 外的键、默认场景不可达节点、其它场景和其它对象上的 `extras` 仍忽略，不因其中有内容报错；只有默认场景可达节点参与端口角色识别。
- 元件模型绑定：为每个文档创建或重建 `ResourceBindings` 时，对每个元件定义按稳定键解析 `element_meta` 的 `one_line_model`/`model` 引用，检查端口/挂点结构与参数：单线图模型的 `ports.len()` 与 `port_group.len()` 必须等于元件定义的外部端口数；三维模型的 `external_ports.len()` 必须等于外部端口数，`waypoint_ports.len()` 必须等于元件定义的 `waypoint_count`；模型 `params` 的每个声明参数都能在元件参数中找到同名且同类型的一项，顺序不限、允许元件有多余参数，并生成模型参数下标到元件参数下标的 `Vec<u32>` 映射。缺少参数、类型不一致或端口/挂点数不符时报告该元件定义的绑定错误；模型仍留在资源包中，其他元件不受影响。
- 装载失败必须指出是哪个文件的哪个属性、节点或字段；成功加载后 `ResourcePack`、`SymbolShape`、`ModelGeometry` 中不保留标注数据、文件内容或解析器结构（模型保存 `ModelParam` 声明和编译后的 `Function`，不保存表达式源码）。

## 测试与验收

- SVG 标注：验证 `svg.rs` 接受任意合法 `data-*` 并原样保留给 common，资源层不因未知 `data-*` 报错；验证根上的 `xmlns:ccineud` 被接受并记录、只有 `ccineud:param` 被识别（`<param>`、`<x:param>` 被拒），其他带前缀的元素名或属性不被静默忽略；验证 `svg.rs` 收集 `<ccineud:param>`/`<tspan>` 的完整原始属性列表（含 `fill`/`class`/`id`/`data-*` 等多余属性供 common 拒绝）且不生成绘制指令；验证 common 在单一加载路径中拒绝未知 `data-*`、已删除的 `data-element`/`data-name`/`data-order`/`data-predicate` 等属性和把已知 `data-*` 写在错误元素上；覆盖 `<path>` 相对/绝对命令、闭合 `Z`、多子路径下的最后顶点与最后线段，`<line>`/`<polyline>` 的端口推导，y 轴取反与方向归一化、零方向，重复/空洞端口编号，不支持元素带 `data-port`，端口组与合并组校验；`data-main-port` 的默认主端口（组内最小端口号）、显式唯一主端口、同组多个主端口、非法取值、非端口元素上的主端口错误；`<ccineud:param>` 参数声明（文档顺序、合法名字与类型、重复名、缺失/多余属性、错位/嵌套、非空内容）与标签表达式按声明参数和 `merged(group)` 编译，未声明名字、类型错误、`merged` 组下标越界在资源加载报错；`<tspan>` 的 Literal/L10n/Number/Text 四种文字部分、字符数据字面量、空白原样保留、缺省字面量与回退文字、带标注文字缺少/重复 `id`、非法嵌套与属性；未覆盖文字的旧行为不变。
- 元件绑定与命名：验证 `element_meta` 的 `one_line_model`/`model` 引用解析、缺键报错、省略引用的无模型回退；验证每个文档在创建时总是新建 `ResourceBindings`、资源包替换时重建，且不同文档或不同行为包之间不共享绑定结果；两个不同元件条目引用同一个模型键时共享同一绘制/几何/端口与编译后的 `Function`，每个文档的 `ResourceBindings` 中分别保存各自的参数映射，且参数定义齐全的元件都能正常显示；模型参数顺序与元件参数顺序不同但名字/类型齐全时成功绑定，并验证生成的 `Vec<u32>` 映射在标签求值时取到正确的实例参数；缺少声明参数、类型不一致、单线图端口数不匹配或三维端口/挂点数不匹配时只对对应元件定义报告绑定错误；验证模型文件没有元件键或名称字段也能加载。确认元件显示名优先级仍为实例 `display_name` > `element_meta` 本地化 `name` > 元件稳定键，`RenameElement`/`set_element_name` 的存档与协议路径保持通过。
- 合并与表达式：验证 `merged(group)` 在标签等模型表达式中同样能编译、编码和求值（标签求值传入所属元件实例的端口组合并状态，预览为 false，组下标按模型 `port_group_def` 校验），模型文件与资源包加载不解析 `data-predicate`、不编译谓词，客户端不再有变体选择；验证已合并端口组解析到主端口锚点与方向、未合并端口组按各自端口，端口标记与命中跟随主端口；合并视图不再有端口重合校验失败路径；验证简化后的 `OneLineModelDef`、`Model3DDef`（无 `name`、含 `params`）与 `PortGroupDef`（`main_port`）的编解码与解码校验，以及 `ElementMeta` 新引用字段编解码。
- 共享模型的标签：模型 `<tspan data-number/data-text>` 表达式按模型自己的 `params` 声明在资源加载时编译一次；定义了模型全部参数（名字/类型一致、顺序可不同）的多个元件共享同一 `Function`/标签结果，但每个文档的 `ResourceBindings` 为不同元件定义保存不同的参数下标映射；缺少参数或类型不匹配的元件定义在文档绑定阶段报错，不按元件重新编译标签；纯 l10n/字面量标签可直接共享。
- GLB 标注：覆盖标记节点的单图元三点 `LINE_STRIP` 顶点与节点平移/旋转/缩放/矩阵组合、轴向转换、法线与方向归一化、零长度方向、角色映射与外部/挂点编号校验，标记图元被排除出渲染几何，普通网格不得引用标记网格，默认场景 `extras.params` 的参数声明解析与非法声明报错，默认场景不可达节点和其它场景的角色键不被当作端口标记，以及所有坏结构报错带路径与位置。
- 加载接口：验证目录装载返回原始 `data-*` 标注、完整属性列表、参数声明与几何摘要且不进入 `SymbolShape`/`ModelGeometry`；资源包在不提供任何行为包的情况下一次性完成六张表的组装和全部语义校验（含模型 `params` 声明与标签表达式编译为 `Function`）；模型参数/端口/挂点兼容性、映射表生成和绑定错误只在客户端为文档创建或重建 `ResourceBindings` 时进行，资源包加载不构造 `ResourceBindings`；创建每个文档时总是新建绑定且不同文档不共享结果；确认不再有从 YAML 整表加载模型元数据的路径，`ResourcePack` 编解码往返携带模型 `params` 与 `Function`、不含原始标注或表达式源码。
- 清单与加载：格式 3 通过；格式 2、删除的 `one_line_model`/`model` 字段与未知字段被拒绝；目录扩展名、重复键、子目录规则保持原测试通过。
- 内置内容等价性：转换后 9 个 SVG 与 9 个 GLB 的模型集合、标签覆盖与文字内容、端口位置/方向与旧回退变体一致、已合并端口组的有效锚点与旧 `merged(...)` 变体的对应端口一致、端口合并组与主端口、三维端口位置/法线/方向、外部端口与挂点映射、几何颜色与包围盒符合新规则；`element_meta` 为 9 个元件写出正确模型引用，旧合并变体的整幅绘图不再保留，不把它列为等价要求。沿用现有内置资源包加载测试并更新期望值。
- 渲染与客户端：三维几何绘制、单线图符号回放、命中、合并、布线相关测试按无变体模型、元件到模型的显式引用与主端口规则更新后通过；单一资源加载、模型声明参数后的 `Function` 编译、文档 `ResourceBindings` 创建/重建与元素绑定兼容性检查测试通过。
- 约束：不新增外部依赖、不使用 `unsafe`、无新的文件系统或网络访问；资源文件格式（YAML 清单与表、SVG、GLB）的规格说明必须落在对应加载实现及 `svg.rs`/`glb.rs` 的模块、公开类型与函数 doc 注释中，做到「注释即文档和 spec」；`ccineud-resources` 仍不依赖 `ccineud-common`，文件语法与几何派生在 resources，游戏语义只在 common；`cargo test --workspace`、两个 wasm 目标构建和 `cargo xtask build` 通过。

验收标准是：修改一个元件的三维模型或单线图符号只需要编辑对应的 GLB 或 SVG 文件，模型自己通过参数声明引用行为数据，端口就是模型里的路径或标记几何，模型文件里没有元件绑定或名称；每个模型按文件键独立存在，可被多个元件通过 `element_meta` 引用，元件名仍来自元件实例与 `element_meta`；每个元件一个 SVG 模型，整 SVG 变体选择已被删除，是否合并只由运行时的端口组状态和 SVG 中的主端口标记决定；表达式语言保留 `merged(group)` 作为通用合法形式，不再只用于选择变体，本次不实现未来 `<g data-predicate>` 分组谓词，但标签表达式可以包含 `merged(group)`，求值时读取所属元件实例的当前端口组合并状态；模型标签表达式在资源包加载时按模型 `params` 编译为 `Function`；客户端每个文档的 `ResourceBindings` 在创建或重建时按名字匹配模型声明的全部参数、检查端口/挂点结构，并保存 `Vec<u32>` 下标映射，不放进全局缓存；删除两个模型 YAML 与清单字段后资源包按新格式完整加载；资源包 YAML（`pack.yml`、`l10n.yml`、`element-meta.yml`）、SVG 与 GLB 的格式规则已整合到对应加载实现和解析器的代码 doc 注释中（「注释即文档和 spec」），独立文档只保留架构级概述；除合并时有效端口收敛到主端口、无整 SVG 变体切换外，运行时资源包数据、渲染与布线行为与当前一致，文件内标注错误能在加载时定位到具体文件与位置。

## 实施顺序

- 资源 crate：`svg.rs` 接受任意合法 `data-*` 属性并原样收集（不判断已知/未知），接受并记录根上的 `xmlns:ccineud`、按原始限定名识别 `<ccineud:param>`，为每个元素（尤其是 `<ccineud:param>` 与 `<tspan>`）保留完整原始属性列表、结构与位置，连同路径几何摘要和 `<tspan>` 文字结构一起作为原始标注返回；`glb.rs` 提取默认场景可达的端口标记节点、单图元三点 `LINE_STRIP` 顶点和默认场景 `extras.params`，`LINE_STRIP` 仅用于标记网格，目录装载同时返回标注；概括性标注类型只含原始属性/文本/几何摘要/向量/位置；模型文件不再读取元件键或名称。
- common crate：校验 `data-*` 属性名、元素位置、取值结构并拒绝未知属性，使用完整原始属性列表校验 `<ccineud:param>`/`<tspan>` 的允许属性集合，校验模型 `params` 声明（SVG `<ccineud:param>` 与 GLB 默认场景 `extras.params`）；增加共享的 `ModelParam` 类型并同步 `OneLineModelDef`、`Model3DDef` 的 `params` 字段与编解码；资源包加载时按模型自己的 `params` 编译单线图标签表达式为 `Function`，标签中的 `merged(group)` 照常解析并按模型端口组校验组下标（本次不解析 `data-predicate`、不编译谓词），单一加载路径无条件组装 `one_line_model` 与 `model`；完善端口/端口组/主端口/标签/包围盒语义；`ElementMeta` 增加 `one_line_model`/`model` 引用字段与编解码；简化 `OneLineModelDef`（去掉 `name`、`variants`/`SymbolVariant`，直接持有绘制、端口、包围盒、参数声明）与 `Model3DDef`（去掉 `name`，增加 `params`）；`PortGroupDef` 增加 `main_port` 并更新编解码；定义 `ResourceBindings`（由 `BehaviorPack` 与 `ResourcePack` 构造，按元件定义保存模型引用、端口/挂点结构与参数兼容性结果、错误和完整的 `Vec<u32>` 映射），绑定检查不在资源包加载时读取行为包；改造 `ResourcePack::load` 由文件键组装模型并校验 `element_meta` 模型引用；更新 `world::geometry` 的端口/挂点/线路解析为使用 `ResourceBindings` 提供的模型引用。
- client：清单升为格式 3 并删除两个字段；资源加载只有单入口，删除基础/完整加载与按行为内容哈希缓存整份资源包的逻辑，`Resources` 只保留全局资源包与按模型键/表槽位访问模型、绘制、几何的方法；删除整 SVG 变体选择（`select_variant`、`variant_matches_merge`、预览变体选择等），按文档 `ResourceBindings` 中解析的模型引用解析单线图与三维模型；每个文档在创建时总是新建并保存一份 `ResourceBindings`（放在客户端文档私有数据中），资源包整体替换时重建所有打开文档的绑定，不作为全局缓存；标签及未来三维选择表达式求值时按该文档映射取实例参数，并按 `merged(group)` 读取当前端口组合并状态，不按元件重新编译共享模型的表达式；按 `ResourceBindings` 解析的模型引用更新单线图、三维绘制、命中、路线、边界与公共 `world::geometry`；有效端口按合并状态收敛到主端口并更新端口标记、命中、路由与合并视图；元件名显示逻辑保持现状。
- 内置内容：把 14 个变体 SVG 收敛为 9 个模型 SVG，写端口路径、主端口和标签（不写元件键/名称，旧合并专用变体文件删除，谓词表达方式留待未来 `<g data-predicate>`），给 9 个 GLB 写入单图元三点 `LINE_STRIP` 端口标注，删除两个模型 YAML，`element-meta.yml` 写入 9 个元件的模型引用，清理不用的模型/符号名称本地化条目，更新清单与 Blender 导出脚本，完成迁移等价性测试。
- 文档与收尾：更新 `doc/implementations.md` 的资源包描述为架构级概述，并检查资源包 YAML、SVG、GLB 格式规格已整合到对应代码的 doc 注释中（清单与表加载入口、`ElementMeta` 等公开类型、`svg.rs`、`glb.rs`），做到「注释即文档和 spec」；运行全 workspace 测试、wasm 构建与 `cargo xtask build` 验收。
