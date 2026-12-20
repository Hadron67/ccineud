# 实施进度

## 本轮：World 与 BehaviorPack 解耦

### 状态

按 `doc/no-bp-in-world.md` 实现完毕：

- 内容注册表：`Game::packs` 改为 `Registry<BehaviorPack>`，删除 `ContentPack`；`default_preset` 移入 `BehaviorPack`，由 `BehaviorPack::validate` 校验并计入 `recompute_hash`；`ContentProvider` 返回 `Vec<BehaviorPackFile>`，`validate_packs` 校验后按包名装配注册表并返回；`ContentCatalog` 按注册表键顺序生成；新增 `ContentLoadError::EmptyPackName` 和 `ContentIssueCode::DuplicateParameter`，`BehaviorPack::validate` 校验元件/线路定义内参数名唯一。
- 行为包副本：`ServerDocumentPart` 保存 `RegistryKey<BehaviorPack>`（仅用于存档与重开定位）；新建文档按请求键从注册表复制行为包构造 `World`，打开存档按存档头包键从当前注册表复制行为包，重新计算稳定世界数据并校验；内容重载只替换注册表并广播目录，失败保留旧注册表，不触碰已打开文档。
- 编解码上下文：`RegistryContext` 增加编码侧 `encode_registry_id`，`RegistryId<T>` 改为手写 context-aware `Encode`/`Decode` 并委托上下文；common 增加 `WorldCodecContext`、非稳定 `RawContext<'a>` 与稳定 `StableContext<'a>`，`()` 作为协议非稳定上下文；`StableContext` 按 `TypeId` 在元件/线路/标签/预设表间做槽位与稳定键互换，参数按名字读写并补齐新增参数默认值，地块状态按 `(地块键, 变体号)` 读写。
- 单份结构编解码：`Element`/`Line`/`WorldData`/`SharedDocumentPart`/`World` 仍使用 derive，只增加 `C: WorldCodecContext` 约束及参数、地块字段的字段级钩子；`World.pack` 在稳定上下文中不写出且解码由上下文提供副本，在非稳定上下文中沿用包字段行为；`Terrain`/`TerrainRegion` 保留为单份 `C: WorldCodecContext` 泛型手写实现，调色板项经上下文 helper 写出。
- 派生宏：在现有字段 `ctx` 基础上增加字段级 `encode_with`/`decode_with`（自定义值编解码）和 `encode_when`/`decode_when`（按上下文条件省略字段并取默认值），用于参数列表钩子与 `World.pack` 的条件省略。
- 校验分层：`World::check_invariants` 只检查不依赖行为包的结构、地形几何与仿真状态；新增 `World::check_content(&BehaviorPack)` 检查定义键、参数、端口/内部网/节点布局、挂点数与地块状态；文档运行时同时执行两层校验，存档解码将 `Unsupported` 与内容校验失败归为内容不兼容。
- 调色板：删除 `MAX_PALETTE_SIZE` 和直接值模式，`Palette::insert` 始终扩展，`PalettedContainer` 始终有调色板，索引位宽可超过 8 位直到 32 位；`compact` 始终排序保留全部使用项。
- 存档：`storage::VERSION` 升到 5；格式为 magic、版本、行为包稳定键、写入时行为包内容哈希、稳定世界数据、核心配置与状态，不再写入 `BehaviorPack` 字节；`storage::encode` 从文档运行时取包键并用文档自身行为包构造稳定上下文，`storage::decode` 接收当前 `Registry<BehaviorPack>`；新增 `StorageError::MissingPack`，`ContentMismatch` 表示内容不兼容；`Core(_)` 错误在存档哈希与当前包哈希不同时归为内容不兼容，否则为 `StateMismatch`。
- 测试：common 增加稳定上下文下超过 256 个地块状态往返、协议地形往返、未知地块键/越界变体/调色板下标拒绝、参数按名映射/补齐默认值/删除/改名/改类型/未知定义拒绝；main 增加存档错误分类、无关包变化可打开、缺少定义/参数/实例结构拒绝、核心状态不匹配分类和内容重载保留已打开文档的用例；client 增加内容目录更新保留已打开文档行为包的用例。

### 已验证

- `cargo test --workspace`：通过。
- `cargo fmt --all --check`：通过。
- `cargo check --workspace --all-targets`：通过（仅保留既有未使用代码告警）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown`、`cargo check -p ccineud-wasm --no-default-features --features server --target wasm32-unknown-unknown`：通过。

### 与文档的偏移/实现细节

1. 为参数列表自定义编解码和字段条件省略，派生宏新增 `encode_with`/`decode_with`/`encode_when`/`decode_when` 四个字段选项；参数列表仍以 `params: Vec<Value>` 内存类型通过字段钩子委托 `WorldCodecContext`。
2. `Terrain`/`TerrainRegion` 仍是一份对 `C: WorldCodecContext` 泛型的手写实现（未改成 derive），以保留原有 `Terrain` 的 region 值序列布局和 compact/长度校验逻辑；地形调色板项经 `encode_tile_state`/`decode_tile_state`。
3. 稳定地块编码使用普通键文本加 `u32` 变体，与 `RegistryKey<TileDef>` 文本编码字节等价，但未额外构造 `RegistryKey<TileDef>` 值。
4. `StorageError` 错误码重排为：`Malformed = 1`、`VersionMismatch = 2`、`MissingPack = 3`、`ContentMismatch = 4`、`InvalidConfig = 5`、`StateMismatch = 6`、`Encode = 7`；保存失败中的 `Encode` 与打开失败中的文件错误码仍分属不同回复类型。
5. `validate_packs` 返回已装配的 `Registry<BehaviorPack>`；`BehaviorPackFile` 保留包名与行为包两部分，注册表键最终承担包名，`validate_packs` 在构建前也先拒绝空/重复包名并返回相应 `ContentLoadError`。
6. `StorageError::ContentMismatch` 改为字段 `(Box<str>)` 携带兼容性说明；未新增 `WorkspaceError` 变体，打开失败经 `OpenFailed` 的 `storage_error_code` 与消息返回，客户端继续直接显示服务端消息。
7. 按用户要求未修改或提交 `doc/` 下的计划文档；未重新运行 `cargo xtask build`。

## 本轮：手写 Encode/Decode 清理

### 状态

按 `doc/manual-codec-cleanup.md` 实现完毕：

- `ccineud-codec-macros`：派生宏只注册 `#[codec(...)]` 辅助属性，每个属性一个选项；支持字段 `encode_ctx`/`decode_ctx`/`ctx` 的 `binding => expression`、`default`、`skip`，容器 `encode_ctx`/`decode_ctx`、`encode_where`/`decode_where`、`check`、`transparent`；重复/冲突选项编译期拒绝；容器上下文泛型按需命名为 `C`；`check` 在令牌层把 `self` 替换为刚构造的值并用 `Error::invalid(error.to_string())` 转换错误。
- 公共容器实现：`ccineud-codec` 增加 `HashSet<T>`（按 `T: Ord` 排序编码）与通用 `Box<T>` 的 `Encode`/`Decode`，删除 `Box<str>`/`Box<[T]>`/`Box<Frame>` 单独转发；`ccineud-util` 增加 `Slab<T>` 编解码并移入原 `common/src/world/mod.rs` 的槽位序列逻辑；`Id<T>` 改用 `transparent` + 跳过 `PhantomData`。
- `Scope`：`expression::compile::Scope` 改名并提升为 `expression::ScopeView`，`Variable`/`Expected` 一并提升；删除 `FunctionContext`、`decode_function_source`；新增 `pub trait Scope`，为 `()`、`(&mut C, Expected)`、`BehaviorContext`、`ResourceContext` 实现；`Function` 自实现 `Decode<C: Scope>`；`ContentContext` 以 `Scope` 为超 trait，继续负责 `ElementDef`/`LineDef` 的参数作用域替换。
- 迁移类型：core 的 `Complex<T>`、`Scheme`/`Channel`/`HMode`/`Segment`/`SourceForm`、`ElementTerminal`/`InitialValue`/`InitialPlan`/`Config`/`InitTarget`、`Generator`/`Vsc`/`Lcc`、`Node`/`Element`/`Netlist`、`State`、`Mat`（`check` 形状）；common 的 `RequestId`/`ObjId`、`RegistryKey` Encode、`RegistryId` Encode、`PortDef`、`TagSet`、`WorldData`、`World`（`check_invariants`）、`Value`（矩阵形状 `check`）、`GeneratorArgs`/`VscArgs`/`LccArgs`/`ElementPrimitive`/`Characteristics`/`TextPart`/`OutputDef`（字段级 `decode_ctx` 与期望类型）、`ParamDef`/`Model3DDef`/`OneLineModelDef`/`TileRegistry`/`BehaviorPack`/`ResourcePack`（`check` 保留原错误文案）；resources 的 `SymbolShape`（分支边界 `check`）；main 的 `Settings`（`check` 调用 `config.validate()`）；proto 的 `FrameColumn`（`check`）。
- 保留手写：`Str`、`Set::Decode`、`Registry`/`RegistryId::Decode`/`RegistryKey::Decode`、`ContentHash`、`TileSource`、`MutualNetwork`、`ElementData`、`Terrain`/`TerrainRegion`、`ElementDef`/`LineDef`；`core`/`main` 均增加 `ccineud-codec-macros` 依赖。
- 测试：迁移旧属性语法测试与编译失败夹具；新增透明新类型/跳过字段/`check`/已解字段 `decode_ctx` 的宏测试，以及 `Id`/`ObjId`/`RequestId`/`PortDef`/`TagSet` 的字节布局测试；补充 `check_not_result`、`transparent_multiple`、`skip_without_default`、`duplicate_check` 编译失败用例。

### 已验证

- `cargo test --workspace`：通过。
- `cargo check --workspace --all-targets`：通过（仅保留既有未使用代码告警）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown`、`cargo check -p ccineud-wasm --no-default-features --features server`：通过。
- `cargo fmt --all --check`：通过。
- `cargo xtask build`：通过；`node web/smoke.mjs` 输出 `smoke ok`。

### 与文档的偏移/实现细节

1. 派生宏的容器上下文泛型优先使用 `C`（若输入标识符已占用则加下划线前缀），因此文档示例中的 `#[codec(decode_where = C: Scope)]` 可直接使用。
2. 字段缺失/跳过且带 `decode_ctx` 时，`default` 表达式在包装后的当前上下文绑定下求值；不额外执行 `decode_ctx` 的右侧上下文表达式（目标上下文没有默认求值副作用）。解码到字段时仍照常求值该表达式。
3. `Settings` 的 `check` 私有方法把 `Config::validate()` 的错误统一映射为原解码文案 `invalid simulation configuration`，保持迁移前错误语义。
4. `Value`、`ParamDef`、`Model3DDef`、`OneLineModelDef`、`TileRegistry`、`BehaviorPack`、`ResourcePack`、`SymbolShape`、`FrameColumn`、`Mat` 的校验逻辑保留为同模块私有 `check_decode`/`check_*` 方法，由 `#[codec(check = self....())]` 调用；`ParamDef::check_decode` 返回 `Box<str>` 以保留 `validate_identifier` 的动态错误文案。
5. `TileRegistry` 与 `Model3DDef`/`ParamDef`/`OneLineModelDef`/`TagSet` 等保留 `C: RegistryContext`（及需要时的 `Scope`/`ContentContext`）约束；`BehaviorPack` 使用 `RegistryContext + ContentContext`，`ResourcePack` 使用 `Scope + RegistryContext`。
6. 表达式派生字段直接通过 `Decoder::decode` 入口解码，以保留 YAML 后端的节点定位；透明容器（含单字段元组与 `#[codec(transparent)]`）直接调用字段类型的 `Decode` 实现，避免与 YAML 的顶层值栈帧冲突。

## 本轮：基于状态机的统一 codec

### 状态

按 `doc/codec-refactor.md` 实现完毕：

- 新增 `ccineud-codec`：
  - 定义 `Encoder`/`Decoder` 状态机协议与类型侧 `Encode<C>`/`Decode<C>`，不定义值树、访问器或字段描述 trait；后端维护打开的记录、序列和枚举栈，拒绝不平衡/乱序调用。
  - 公共 `Error<E>` + `ErrorKind::{Backend, Protocol, Invalid, Unsupported}`，可携带消息与后端来源/节点错误；协议调用错误不再依赖 panic。
  - `bytes` 层接收 util 的 `Read`/`Write` 与小端标量/长度辅助；`binary` 非结构化后端按调用顺序写读，记录/字段/枚举名不占字节，序列长度 `u32`、枚举下标 `u8`、串/字节串长度 `u32`；严格校验布尔字节、非法枚举下标、截断、超长与尾随数据；标量按请求宽度直接读取不做转换。
  - 提供 `BinaryEncoder`/`BinaryDecoder`、`finish()` 尾随检查以及 `BinaryEncode`/`BinaryDecode` 扩展。
- 新增 `ccineud-codec-macros`：
  - `#[derive(Encode)]`/`#[derive(Decode)]`：命名记录、单字段透明元组、元组记录序列、枚举单元/单键载荷分支；拒绝单元结构体、空元组结构体、union 与空枚举（编译失败用例覆盖）。
  - 字段属性 `encode_ctx`/`decode_ctx`/`ctx`/`default`，支持重复/冲突编译期拒绝、`ctx` 同时作用于两方向且可为两方向写不同目标类型、默认表达式仅在缺失时求值、上下文字段级覆盖与修改延续；泛型/生命周期不遮蔽（含 `r#` 字段名与 snake_case 变体名）。
  - `ctx`/属性解析兼容 `Type = expr`、`Type, expr`、仅 `Type`（默认 `&mut *ctx`）以及 `ctx(Enc = e; Dec = d)` 等写法。
- 资源层：
  - `Loader` 内实现基于节点与位置的结构化 YAML `Decoder`：按字段名乱序/回访访问、缺失/重复/未知/形状校验、结束结构时处理未消费字段、`@file:` 透明跟随并保留引用链、取得子值经解码器入口给语义错误补节点位置；标量精确数值转换（宽度/符号边界、精确浮点缩窄、整数-浮点精确互转、字符串/布尔与数字不互转），不支持 null 作为普通标量。
  - `RegistryContext` 负责 `RegistryId`/`RegistryKey` 的二进制索引与 YAML `@key:` 解析；`Registry`、清单与目录约束仍由资源层预收集/检查，值通过 codec 解码。
  - `BehaviorPack`/`ResourcePack` 仍实现二进制 `Decode<C>` 并保留跨表校验；清单入口改为显式 `load_behavior_pack_file`/`load_resource_pack_file` + `decode_behavior_pack`/`decode_resource_pack`。
  - 删除 `ccineud-resources-macros`、旧 `Load` trait 及实现。
- 迁移所有 crate 与内置内容：
  - `util`、`core`、`common`、`main`、`client`、`xtask` 全部改用新 trait/二进制扩展；删除 `ccineud_util::io` 与旧 `util`/`core` codec 草稿。
  - 网络消息与共享/内容类型改用派生或手写新协议，二进制布局按声明字段/枚举顺序更新；协议世界/文档/存档/资源校验测试更新到新表示。
  - 内置 YAML 内容调整为新表示：`Vec2`/`Vec3`/`Rgba`/`BoundingBox`/`Rect` 用命名映射、`Option` 用 `none`/`some: ...`、参数默认与界值用带标签的 `Value` 映射、矩阵用 `matrix: {rows, cols, data}`。
  - 文档：更新 `doc/implementations.md` 与模块注释。

### 已验证

- `cargo test --workspace`：全部通过（含新增 codec 二进制协议/错误用例、YAML 结构化/数值/引用链/语义错误定位用例、宏派生与编译失败用例）。
- `cargo fmt --all --check`、`cargo check --workspace --all-targets` 通过。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown`、`cargo check -p ccineud-wasm --no-default-features --features server` 通过。
- `cargo xtask build` 通过并打包行为/资源内容；`node web/smoke.mjs` 输出 `smoke ok`。
- 确认仓库内已无旧 `ccineud_util::io`、`Load` trait/派生与 `ccineud-resources-macros` 残留。

### 与文档的偏移/实现细节

1. 字段上下文表达式若直接访问具体外层上下文（如 `ctx.inner`），派生实现需要知道外层上下文类型，因此额外支持容器属性 `#[encode_context(Type)]` / `#[decode_context(Type)]`（无该属性时实现对所有 `C` 泛型成立，表达式须能泛型通过）。
2. 结构化 YAML 后端的错误在 codec 内部保留 `ErrorKind` 分类，经 `Loader::decode` 资源入口转换为现有 `PackError`；`PackError` 继续携带位置/引用链。`ccineud_resources::load` 仅适用于普通 YAML 值，清单与注册表组装通过显式资源层入口完成。
3. 内置 `element.generator.workshop` 的 f32 包围盒从 `±1.4/±0.9` 调整为 `±1.5/±1.0`，因为新规则要求浮点缩窄必须精确，十进制 `1.4`/`0.9` 无法被 f32 无舍入保留。
4. `core` 所有编解码仍为手写 impl（保持既有校验与布局控制），字段协议顺序已与声明顺序对齐（含 `State`/`Node`），`InitialPlan.channels` 按 `[bool; 2]` 序列编码。
5. 序列中的 `Registry` 每条目以二元序列包裹键和值（序列协议每项只能是一个值）；相关内容哈希与二进制布局随表示更新，不兼容旧字节。

## 本轮：合并时跳过非主端口绘制

### 状态

- `ccineud-resources`：
  - `DrawInst` 新增唯一的条件跳转指令 `BrIfMerged { cond, target }`：`cond` 是按模型端口组下标判定的合并状态，`target` 为绝对指令下标，`draw_insts.len()` 表示回放结束。没有增加无条件跳转指令，当前只用于“条件成立就跳过完整元素”的绘制。
  - 指令只在端口组合并未闭合时生效语义；解码后校验分支与目标均为向前目标、位于未打开路径的指令边界、允许目标等于指令表末尾，非法流按 `Malformed` 拒绝。标签编码在 `Text` 之后新增 6。
  - SVG 解析在标注的绘制元素上记录其生成的指令区间（`SvgElement.drawing`），不读取 `data-*` 语义、不改变生成的指令。
- `ccineud-common`：
  - 单线图模型组装在确定主端口后，为每个非主端口元素的完整指令区间插入一条 `BrIfMerged`，目标指向区间之后；主端口、无端口元素与单端口组不插入分支。守卫后的绘制表替换 `symbol_shape` 中的同名条目，`OneLineModelDef::drawing` 槽位和键顺序不变。
  - 模型组装与 `ResourcePack` 解码校验 `BrIfMerged.cond` 小于模型端口组数量；包围盒计算把条件跳转当作空指令，不随合并状态变化。
- `ccineud-client`：绘制回放改为带程序计数器的顺序执行，条件跳转与端口标记共用当前合并状态查询，预览保持全未合并，跳转不重置路径、笔画与填充累积。
- 文档：更新 `shape.rs`、`resource_models.rs`、客户端回放注释、`doc/models-refactor2.md`、`doc/implementations.md` 中“绘制内容不随合并切换”的旧表述；内置 4 个多端口 SVG（`breaker.3p`、`transformer.dyn11`、`generator.delta`、`generator.workshop`）把原先画在共享底图路径里的非主端口可见引线拆到各自的 `data-port` 路径，合并时随该路径跳过；主端口与单端口的可见引线不变，`dyn11` 端口 6 的引线仍独立常绘以保持端口方向。

### 已验证

- 新增测试覆盖：条件跳转的编解码与目标等于末尾；解码拒绝越界、回退或落在未闭合路径内的分支/目标；非主端口绘制区间前的分支及默认主端口不分支、单端口组不分支；客户端合并时跳过守卫区间并继续绘制目标指令；内置多端口符号的可见端口引线都位于被守卫的 `data-port` 绘制中。
- `cargo test --workspace`、`cargo fmt --all --check`、wasm 目标与 `--no-default-features --features server` 检查、`cargo xtask build`、`node web/smoke.mjs` 均通过。

### 未做/未验证

- 未在浏览器中重新执行交互验收。
- `BrIfMerged.cond` 本轮只表示端口组合并状态；不实现 `<g data-predicate>`、表达式条件或向后跳转循环，也未加入无条件跳转指令。

## 本轮：模型元数据直接嵌入模型文件

### 状态

按 `doc/models-refactor2.md` 实现完毕：

- `ccineud-resources`：
  - 新增 `annotation` 模块，仅承载语法层原始标注：元素种类、嵌套与内容顺序、完整属性列表及位置、SVG 路径类元素的末顶点/末线段摘要、GLB 标记节点派生出的位置/法线/方向与角色映射、默认场景 `extras.params` 的原始 JSON 及位置。
  - `svg.rs` 接受任意合法 `data-*` 并原样保留，接受根上的 `xmlns`/`xmlns:ccineud`，按原始限定名识别 `<ccineud:param>`（仅在根声明 `ccineud` 前缀时）与 `<tspan>`，拒绝其它带前缀元素/属性与未知元素；支持 `<tspan>` 原始结构、`text` 默认字面量按全文字数据拼装，并计算 `<path>`/`<line>`/`<polyline>` 的端口几何摘要（`Z`、相对命令、多子路径、零长度线段、y 轴翻转与归一化）。
  - `glb.rs` 支持标记节点的三点 `LINE_STRIP` 网格，按节点世界变换（平移/旋转/缩放/矩阵）与轴向转换派生端口位置、法线、方向，校验标记节点无子节点/无网格/结构错误、角色编号重复与空洞、普通节点引用 `LINE_STRIP` 网格、标记网格与普通渲染网格混用，并把标记网格排除出 `ModelGeometry`；原样提取默认场景 `extras.params`。
  - `asset.rs` 的目录装载新增 `load_directory_assets`，同时返回 `Registry<T>` 与同键的原始标注表，原 `load_directory_registry` 保留为丢弃标注的包装；`ResourceAsset` 新增关联类型 `Annotation` 与成对解析。
- `ccineud-common`：
  - 新增 `registry::bindings::ResourceBindings`（`ElementBinding` 保存单线图/三维模型槽位、模型参数到元件参数的 `Vec<u32>` 映射和绑定错误），由 `BehaviorPack` 与 `ResourcePack` 构造，检查端口/挂点数量与模型参数名称/类型匹配，不读取文件、不进入全局资源或世界。
  - 新增 `ModelParam` 并给 `OneLineModelDef`/`Model3DDef` 增加 `params`；`OneLineModelDef` 去掉 `name`/`variants` 直接保存 `drawing`/`labels`/`ports`/`bounds`/`params`/`port_group`/`port_group_def`，删除 `SymbolVariant`/`Selector`/`select_variant`；`PortGroupDef` 增加 `main_port`；`Model3DDef` 去掉 `name`；`ElementMeta` 增加 `one_line_model`/`model` 可选 `RegistryKey` 引用；编解码同步并补充解码校验。
  - `ResourcePack::load` 删除行为包接口依赖，按 `l10n`/`element_meta` 预收集 + 两个 `@dir:` 目录标注装载 + 组装 `model`/`one_line_model` + 校验 `element_meta` 引用的顺序一次性组装四张 YAML/资产表和两张模型表；`ResourceContext` 去掉行为接口。
  - 新增 `resource_models` 模块：按模型自身参数声明编译 SVG 标签表达式（`merged(group)` 对模型端口组校验）、从 `<ccineud:param>`/GLB `extras.params` 构造参数列表、从端口元素构造端口/端口组/主端口、从 GLB 标记节点构造 `port_defs`/`external_ports`/`waypoint_ports`，并从完整属性列表校验 `data-*`、`<ccineud:param>`、`<tspan>` 结构及本地化键。
  - `world::geometry` 的 `element_port_anchor`/`element_waypoint_anchor`/`line_route` 改为接收并使用文档 `ResourceBindings` 的模型引用与兼容性结果。
- `ccineud-client`：
  - 资源清单常量与格式升为 3，删除 `one_line_model`/`model` 字段，资源加载只保留单入口 `load_resource_pack(bytes)`；删除 `ResourcePackFile` 的基础/完整模式、行为接口和按行为哈希缓存逻辑；`Resources` 只保存全局资源包与代次，提供按模型键和表槽位访问模型/绘制/几何的方法。
  - 每个文档 `GameScreenData` 持有自己的 `ResourceBindings`，在文档首次进入帧时或资源包替换（`Client::replace_resource_archive`/`set_resource_pack`）时重新构造，不共享缓存。
  - 删除客户端整 SVG 变体选择、`variant_matches_merge` 和变体对齐错误路径；单线图几何、命中、端口标记与布线统一通过 `ResourceBindings` 解析模型，并按当前端口组合并状态把组内端口收敛到 `main_port`（合并后非主端口不显示/不命中）。
  - 单线图标签求值使用文档绑定中的参数下标映射和实例当前端口组合并状态（预览按全部未合并）；共享模型的 `Function` 只编译一次。
  - 客户端资源替换时重建所有打开文档的绑定；`doc/implementations.md` 同步为架构级描述。
- 内置内容：
  - 9 个 SVG 由旧 14 个变体收敛而来，删除旧合并变体与旧模型 YAML；每个端口写入带 `data-port`/`data-port-group`/`data-merge-group`（及必要 `data-main-port`）的不可见路径，标签覆盖改为 `<tspan data-l10n>`。
  - 9 个 GLB 在默认场景追加端口标记节点与单图元三点 `LINE_STRIP` 网格，保持原几何缓冲区、节点层次、材质与包围盒语义；`pack.yml` 升为格式 3，`element-meta.yml` 为 9 个元件补上模型引用，`l10n.yml` 清理模型/符号名称条目；`blender/build_workshop.py` 导出后追加端口标记节点与三点线段网格。

### 已验证

- `cargo test --workspace`：通过（client 187 单元 + 34 集成、common 64、resources 64、main 等全部通过）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown` 与 `--no-default-features --features server`：通过。
- `cargo xtask build`：通过并生成 wasm 与资源/行为 ZIP。
- `node web/smoke.mjs`：`smoke ok`。
- `cargo fmt --all --check`：通过。
- 新增测试覆盖 SVG 原始标注/参数/端口组/主端口/`merged(group)` 标签编译校验、GLB 标记节点派生与法线/参数声明提取、`ResourceBindings` 参数顺序映射与不兼容隔离；内置资源包迁移测试验证了 9 个 SVG/GLB、标签本地化、端口位置/颜色/几何与编解码往返。

### 与文档的偏移/实现细节

1. `ResourceBindings` 放在 `ccineud_common::registry::bindings`，公开字段为 `one_line_model`/`one_line_params`/`one_line_error`/`model`/`model_params`/`model_error`，`element(RegistryId<ElementDef>)` 按行为元件槽位查询。
2. 客户端文档在 `Shell::on_server_message` 处理 `NewDocument` 时还没有资源引用，因此 `GameScreenData` 先放空绑定，首次 `frame` 开始前统一 `ensure_bindings` 新建，并在 `Client` 替换资源包时立即重建全部文档绑定；对外行为等价于“创建/替换时新建”。
3. 原始 SVG/GLB 标注类型命名为 `SvgAnnotation`/`GlbAnnotation`（位于 `ccineud_resources::annotation`），解析入口为 `parse_svg_annotation`/`parse_glb_annotation`；原有 `parse_symbol_shape`/`parse_model_geometry` 保留为丢弃标注的包装。
4. 内置 SVG 的端口路径使用 `fill="none" stroke="none"` 的不可见 `<path>`，其端点位于旧变体的端口锚点、末段方向等于旧端口方向；主端口选择按文档指定（`breaker.3p` 1/4、`dyn11` 1/4/6、`delta`/`workshop` 1），单端口组省略标记。
5. GLB 迁移与 Blender 导出脚本都在导出结果上追加标记网格/节点（而非让 Blender 的普通网格导出器直接生成 `LINE_STRIP`），以保证标记网格恰好一个三点 `LINE_STRIP` 图元。
6. 删除的过时客户端测试包括整 SVG 变体选择/谓词/未对齐错误路径测试，以及新 `ResourceBindings` 不再校验“未使用 port_group_def”的旧恢复测试；其余测试按新签名与显式 `element_meta` 绑定更新。

### 未做/未验证

- 未在浏览器中重新执行交互验收；本轮通过 workspace 测试、两个 wasm 目标检查、`cargo xtask build` 与 `node web/smoke.mjs` 验证。
- 未实际运行 Blender 脚本重新导出车间模型（Python 侧仅更新脚本逻辑，现有 GLB 由独立迁移脚本写入标记）。

## 本轮：单线图与三维模型文件化

### 状态

按 `doc/models-refactor.md` 实现完毕：

- `ccineud-pack` 重命名为 `ccineud-resources`（目录 `modules/resources`），派生宏 crate 同步为 `ccineud-resources-macros`（`modules/resources-macros`）；workspace、依赖、import、派生宏展开路径和现有文档名称已更新，两个 crate 的 crate 级注释明确了 shared game logic 与资源文件格式解析的边界。
- `Load<C: ?Sized>` 改为显式 `&mut C` 上下文参数，`Loader` 不再携带上下文泛型；`load_missing`、派生宏生成代码与全部调用点已更新。`BehaviorContext` 与 `ResourceContext` 提供统一的 `RegistryResolver`/`RegistryIdMap` 查询，并保留表达式作用域和临时表。
- `@key:<键>` 引用语法覆盖 `RegistryId<T>` 与 `RegistryKey<T>` 引用字段：同容器引用在父容器预收集全部子表键并按稳定键预分配槽位后解析为 `RegistryId`，缺键、类型错误或普通字符串均报错；跨容器 `RegistryKey` 只保留键文本。`BehaviorPack`/`ResourcePack` 在装值前预收集全部表键；`RegistryId` 编解码在 `BehaviorPack`/`ResourcePack` 解码后校验槽位范围。现有资源包本地化引用、行为包标签/地块引用、`default_preset` 及行为包显示名字段已迁移为 `@key:`。
- `ccineud-resources` 新增只读目录读取、SVG/XML 子集解析与 `SymbolShape`/资源层绘制类型、GLB/glTF 与 JSON 子集解析与 `ModelGeometry` 类型；全部解析迭代实现，URL/外部引用、未知必需扩展、纹理、蒙皮、形变、曲线、变换、`viewBox`、`evenodd` 等不支持特性报错并带路径与行列/偏移。
- 资源包清单升为格式 2，声明 `symbol_shape: "@dir:symbols"` 与 `model_geometry: "@dir:meshes"`；目录只接受直接 `.svg`/`.glb` 文件，去扩展名建键，按稳定键排序，处理重名、未知扩展名、子目录与缺失目录。`ResourcePack` 增加两张表与 `RegistryId` 引用；模型元数据 YAML 删除 `shapes`/`bounds`/`primitives`，加载时按引用资源、绘制与端口计算有限包围盒。基础模式加载不含 `one_line_model` 的其余表，完整模式加载全部表。
- 单线图渲染/命中/标签改为通过变体的 `drawing` 槽位从资源包取 `SymbolShape`，按文本元素 `id` 应用变体 `labels` 覆盖；地图渲染改为通过 `geometry` 槽位取 `ModelGeometry`，删除旧 YAML 内联几何加载与程序化模型绘制辅助。
- 内置内容已离线迁移：`one-line.yml` 拆出 15 个 SVG 文件到 `content/resource/symbols/`，`models.yml` 拆出 9 个 GLB 文件到 `content/resource/meshes/`；保留原有端口、挂点、合并组、文字标签（迁移为变体 `labels`）和颜色语义，包围盒由新加载器计算。转换脚本未进入仓库。
- 同步 `doc/implementations.md`、`doc/external-packs.md`、`doc/todo.md`。

### 已验证

- `cargo test --workspace`：通过（新增 `@key` 引用语法、资源包格式与目录错误、缺键诊断、迁移后包围盒/标签/几何/颜色及资源包编解码往返测试；资源 crate 含 14 个 SVG 与 18 个 GLB 解析测试）。
- `cargo check --workspace --all-targets`：通过（仅既有 `ids` 未用与测试枚举告警）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown` 与 `--no-default-features --features server`：通过。
- `cargo xtask build`：通过并产出 `web/pkg/ccineud-behavior.zip`、`ccineud-resource.zip` 与两个 wasm。
- `node web/smoke.mjs`：`smoke ok`。
- `cargo fmt --all --check`：通过。

### 与文档的偏移/实现细节

1. 派生宏 crate 也随 `pack → resources` 同步改名为 `ccineud-resources-macros`，以满足派生宏展开路径不再引用旧 `ccineud_pack` 的要求。
2. `default_preset` 与 `TileSource::Fixed.key` 也按“引用注册表条目的字段”处理为 `@key:`；内置行为清单与地块来源已同步迁移。
3. 资源层 `SymbolShape` 的 `DrawInst::Text` 保留可选的文本元素 `id` 作为与变体 `labels` 关联的结构标识；`labels` 在运行时保存为按 `id` 排序的键值列表，渲染时按 `id` 覆盖默认字面量。其余 SVG 编辑器 `id` 不保留。
4. 包围盒按绘制点/圆半径/文字位置与字号（沿用旧模型的实际范围口径，不含描边宽度）及端口位置计算；迁移后的内置单线图与三维模型包围盒与原 YAML 数值一致（按 f32 运算）。
5. 迁移 GLB 时把旧渲染器对盒/圆柱侧面与底面施加的 `0.75` 明暗系数烘焙为材质基础色，并按连续同色图元分组建材质，保证几何颜色与顺序语义与旧模型一致；GLB 加载器本身不再做灯光或着色。
6. 基础资源包模式除 `model`/`model_geometry` 外也加载不需行为接口的 `symbol_shape`，仍跳过需要元件接口的 `one_line_model`；与文档“基础模式仍不加载需要行为接口的单线图元数据”一致。
7. 目录资产解析错误与加载错误带包内路径；SVG/XML 与 JSON 错误使用文件行列位置，GLB 二进制错误在消息中带偏移且位置文件为包内路径。

### 未做/未验证

- 未在浏览器中重新做完整交互验收；本轮通过 workspace 测试、两个 wasm 目标检查、`cargo xtask build` 与 `node web/smoke.mjs` 验证。
- 未保留离线迁移脚本或旧 YAML 内联几何兼容加载。

## 本轮：外部内容包

### 状态

按 `doc/external-packs.md` 实现完毕，按用户补充要求未引入任何外部依赖，ZIP 只支持 STORED（不压缩）成员。

- 新增工作区 crate `modules/pack`（`ccineud-pack`）：自有 YAML 1.2 核心模式解析器（拒绝重复键、锚点/别名/标签/合并键/多文档）、自有只读 ZIP 读取器（仅 STORED、CRC/路径/大小限制校验、成员懒读取）与 STORED ZIP 写入工具（供构建和测试）、节点 arena 与 `NodeId`、`@file:` 引用解析（相对路径、`.yml` 补全、`@@file:` 转义、循环/越界报错并携带完整引用链）、通用 `Load`/`Loader`、内容位置化 `PackError`，以及从 `ccineud-common` 移入的 `Registry`/`RegistryId`/`RegistryBuilder`/`RegistryBuildError` 与编解码。为 util 的 `Str`、`Vec2`、`Rgba`、`Rect` 等底层类型以及 common 的 `Vec3` 等值类型提供 `Load` 实现；`RegistryKey`、`TileRegistry` 仍留在 common。
- 新增 `modules/pack-macros`（`ccineud-pack-macros`）：`#[derive(Load)]` 生成命名结构体映射读取、元组结构体序列读取、枚举单元/单键载荷规则、`Option` 缺失走 `load_missing`、未知字段与缺失字段报错；支持泛型。
- `ccineud-common` 新增 `load` 模块与上下文：`BehaviorContext` 按标签、地块、预设、元件、线路顺序提供表上下文；`ResourceContext` 提供元件参数接口；`BehaviorPack`、`ElementDef`、`LineDef`、`ElementPrimitive`、`ParamDef`、`OutputDef`、`TagSet`、`TileSource`、`TileRegistry`、`OneLineModelDef`、`SymbolVariant`、`TextPart` 等手写/派生 `Load`。表达式源码编译器加入 `expression::compile`，支持字面量、变量、运算符、条件、函数、转换、矩阵/矩阵缩放、`length` 与 `merged(group)`，按首次出现顺序生成形式参数并检查字段结果类型。
- 主侧新增 `BehaviorPackFile` 入口类型（读取 `format/name/default_preset` 与五个表，拒绝文件引用充当清单字段）和持有 ZIP 字节的 `PackProvider`（每次 `load` 重新从字节加载，支持多包）；`ContentLoadError` 增加 `Pack`。`Game::reload_content` 仍保持成功才替换旧列表。客户端新增 `ResourcePackFile` 入口、`load_resource_pack_base`（无行为接口时只读 l10n/element_meta/model）、`load_resource_pack`（携带行为元件接口）；`Client` 保存资源 ZIP 字节、按行为内容哈希缓存接口资源包，并在活动文档行为接口变化时加载/切换，资源替换先加载新包成功后才整体替换并递增资源代次。
- 内置内容改建为 `content/behavior` 与 `content/resource` 两个 YAML 源目录（各自有 `pack.yml`），`cargo xtask build` 先用同一入口类型和上下文校验目录，再压缩成 `web/pkg/ccineud-behavior.zip` 与 `web/pkg/ccineud-resource.zip`；主机 `web/main.js`/`web/worker.js` 通过新的 wasm 暂存导出把 ZIP 字节交给前端/服务端。已删除 `BuiltinContent`、`ContentSource`、common 的 `content` feature/装配代码和客户端 `builtin_pack()` 生产构造器。测试改为从仓库内容目录临时打包加载。

### 已验证

- `cargo test --workspace`：通过（包括新增的 pack YAML/ZIP 测试、common 的 derive/Registry/文件引用/表达式测试、主侧内容入口与等价拆分测试、客户端资源加载测试）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown` 与 `--no-default-features --features server`：通过。
- `cargo xtask build`：打包校验成功后产出行为包/资源包 ZIP 和两个 wasm。
- `node web/smoke.mjs`：`smoke ok`。
- `cargo fmt --all --check`：通过。

### 与文档的偏移/实现细节

1. 用户补充要求 ZIP 先不支持解压缩，只支持 STORED；本实现直接拒绝其他压缩方法，无新增第三方依赖。
2. `RegistryKey<T>` 留在 common，为保留 `Registry::resolve(&RegistryKey)` 调用，pack 的 `Registry::resolve` 改为泛型 `K: AsRef<str>`，common 为 `RegistryKey<T>` 实现 `AsRef<str>`。
3. `TileSource` 的 YAML 形状取 `fixed: { key, variant }` 与 `procedural: { seed }`；`Rgba` 写成四通道数组，`Rect`/`BoundingBox` 写成 `min/max`、`lower/upper` 映射，`Vec2/Vec3` 写成元素序列，参数 `F64` 默认值严格使用浮点字面量。
4. 资源包无接口加载由客户端入口类型自行读取 l10n/element_meta/model 三表并留空 `one_line_model`；完整加载才走 `ResourcePack` 的 `Load` 与 `ResourceContext`。客户端按活动文档行为内容哈希缓存完整资源包；符号表达式编译失败保留旧资源包/旧缓存，并给错误消息加上元件稳定键前缀，但未把这类错误接入既有 MergeView/日志面板的绑定错误列表。
5. 内置资源包的 YAML 由临时导出程序从原构造器生成后删除，生产路径不再保留内容构造器；`content/behavior` 使用每表一个映射文件（不是数组引用），数组引用与等价拆分通过单独测试覆盖。
6. wasm 前端新增 `ccineud_resource_reserve`/`ccineud_resource_replace`，服务端新增 `ccineud_server_content_reserve`；页面/worker 启动时从 `web/pkg/*.zip` 取字节，未做浏览器端整局交互回归。
7. `BehaviorPackFile`/`ResourcePackFile` 直接读取清单字段并委托容器表；行为表加载按依赖顺序进行，资源完整加载沿用 `ResourcePack` 字段派生实现（符号表条目自身的手写 `Load` 建立参数作用域）。

### 未做/未验证

- 未在浏览器中重新做完整交互验收；本轮通过 workspace 测试、两个 wasm 目标检查、`cargo xtask build` 与 `node web/smoke.mjs` 验证。
- 资源包符号编译失败尚未转成客户端绑定错误列表条目，只表现为资源包加载错误/保留旧包；旧 MergeView 的端口数/锚点检查仍沿用。

## 本轮：线路合并

### 状态

按 `doc/line_merge.md` 实现完毕：

- `ccineud-common`：`Line` 增加 `merge_anchor`、删除 `LineGroup`/`group`/`WorldData.line_groups` 与相关方法和编解码；新增唯一写入口 `World::set_line_merge_anchor`。协议删除线路组对象/请求/更新，新增 `LineMergeAnchor` 与一次提交多个目标的 `SetLineMergeAnchors`；`NewLine` 不带分组和锚点入口。`OneLineModelDef` 取代 `OneLineSymbolDef`，持有 `port_group` 与 `port_group_def`；`SymbolPort` 删除相位字段；`ParamSource` 新增只供符号谓词使用的 `PortGroupMerged`；资源包编解码跟随结构变化。行为包新增 `element.generator.star`、`element.generator.delta`、`element.breaker.3p`、`element.grounding`、`element.transformer.dyn11` 五个元件，均使用现有电气原语；放宽 `check_phase_terminals` 以允许共享/重复内部网（星形中性点、三角形绕组、变压器绕组），行为包 schema 不变。
- `ccineud-main`：请求规划对 `SetLineMergeAnchors` 先解析整批线路身份，任一失效则整项拒绝，只有目标值与当前值不同的线路规划 `LineMergeAnchor`；`apply_step` 只调用世界锚点写入口，`apply_steps` 只对电路编辑提交电路/投切窗口/故障状态，锚点与名称/示意位置/地形不进入电路路径。重放为带锚点线路在 `NewLine` 后补发 `LineMergeAnchor`；存档版本由 3 升到 4，不迁移旧线路组。
- `ccineud-client`：
  - `resources.rs` 用 `Resources::one_line_model` 替代符号查询，内置资源包为全部元件提供单线图模型、端口组/合并组、符号与三维模型；新元件具备未合并/合并符号变体（星形发电机和 Dyn11 分别用不同端口组谓词区分相线与中性点）。
  - 新增 `schematic/merge.rs` 的 `MergeView`：绑定并校验模型、构造端口组图、派生每条线路闭包/激活/可折叠/有效合并状态、端口组合并状态及显示线段（同组对多线路折叠，代表取最小本地槽位）；刷新时与旧状态比较并产出 `MergeChanges`，资源包代次变化触发重建；记录模型/谓词/锚点对齐资源错误，并由日志面板显示。
  - `schematic/geometry.rs` 的符号变体、端口锚点与几何解析改为经过 `MergeView` 查询端口组合并状态并检查合并组锚点对齐；放置预览无世界锚点时查询为假。
  - `schematic/route.rs` 与 `mod.rs` 把布线约束键从物理 `Line` 改为显示线段与 `Net`：合并闭包内同一对端口组一个显示线段、无独立物理线路约束；路由缓存按 `MergeChanges`、世界编辑、拖拽候选和资源代次失效，支持代表删除后重选代表。
  - `view` 的渲染、命中、标签和覆盖层改为遍历显示线段；命中显示线段返回代表物理线路，选择仍保存物理线路身份；被折叠线路的选区按其显示线段绘制。`ViewDocument` 持有合并视图只读引用。
  - `workspace` 镜像应用 `LineMergeAnchor` 而不应用线路组。`shell` 每帧在应用服务端消息后刷新所有文档的合并视图；状态栏在选中线路时显示「合并线路」「解合并」按钮，按闭包激活/可折叠状态启用，只读或编辑请求在途时禁用；点击用本地句柄换 `ObjId<Line>` 发出单个 `SetLineMergeAnchors` 请求，不先改本地世界。`ui::Button` 增加通用 `visible` 字段以隐藏未选中线路时的状态栏按钮。
  - 测试：新增 client `merge_tests`（22 个）覆盖闭包/闭包联动/多端口折叠/空端口/拓扑变化/模型缺失/资源替换/谓词与符号对齐；新增 `route_merge_tests` 覆盖合并显示线段约束与代表删除；新增 resources 端口组/合并变体对齐测试；shell 合并按钮测试；main 锚点重放/存档/整批语义测试；common content 新元件测试。
- 文档：同步 `doc/implementations.md`（工作区对象、资源包、单线图路线、存档版本 4、客户端合并视图描述）、`doc/features.md`（线路合并显示能力）、`doc/todo.md`（手工分组与自动分组整合为「客户端显式合并闭包」现状）、`doc/line-schematic-refactor.md`（每条线路走线不变量改为按显示线段成立）。

### 已验证

- `cargo test --workspace`：通过（client 单元测试 178、集成测试 33、common content 新测试、main 单元/集成测试等全部通过）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown` 与 `--no-default-features --features server` 均通过。
- `cargo fmt --all --check`：通过。

### 与文档的偏移/实现细节

1. 端口组/合并组类型放在 `registry::symbol` 模块的 `OneLineModelDef`/`PortGroupDef`，资源包字段命名为 `one_line_model`。
2. 资源包错误除了在 `MergeView::errors()` 中保留，还追加显示在客户端日志面板；符号谓词选中未对齐变体、模型缺失/映射不完整均记入该列表。
3. `MergeView` 在任一相关世界编辑或资源代次变化时重建整张小型派生图，然后与旧闭包/线段比较产出增量失效；没有做图结构的局部增量修补。失效按受影响闭包的全部线路登记，较文档的精确集合保守。
4. 状态栏在点击后到响应到达前以 `PendingKind::Edit` 判定「请求在途」并禁用两个按钮；客户端任何文档的编辑请求在途时都会禁用当前文档的合并按钮，比文档的「对应请求在途」更保守。
5. 为使新元件的共享内部网可通过既有行为包校验，放宽了 `check_phase_terminals`：只要求每个原始端子内部网被至少一个外部端口暴露，不再要求原始端子数/顺序与端口列表严格一一对应；main 的 core 端子映射不变。
6. `ui::Button` 增加 `visible` 字段：隐藏时不占测量空间、不绘制、不接受命中/点击；这是状态栏按钮「只在选中线路时出现」的通用支持改动。
7. 新元件的客户端符号与三维模型仍是程序化占位美术（沿用内置资源包风格）；未引入外部美术资源。

### 未做/未验证

- 未在浏览器中执行线路合并的交互验收（新增服务端布局/协议已由 Rust 测试覆盖）；已通过 workspace 测试、wasm 目标检查和格式检查。
- 未实现 `doc/features.md` 中早于本轮就存在的双击展开完整 n 线显示功能；本轮范围是合并/解合并闭包与显示线段。

## 本轮：放置元件预览

### 状态

- `ViewState` 增加仅由 `Shell` 每帧同步的窗口指针；只有活动视图内、可编辑且不在平移草稿时，才按当前投影求地面落点并产生放置预览。预览不保存世界落点，不修改输入、命中、布线或文档状态。
- 地图和单线图复用真实元件的模型/符号解析与绘制路径；符号变体及符号内文字使用定义默认参数，缺少模型或符号时退回占位图形。预览通过视图内部的 `RenderApi` 适配器把顶点和文字透明度降到 40%，不带标签或端口标记。
- 点击放置与两个视图的预览共用同一个“地面点到 `Transform`/`SchematicPlacement`”换算。
- 同步 `doc/implementations.md` 的客户端视图说明。

### 已验证

- `cargo test --workspace` 通过；新增用例覆盖默认参数选符号、透明顶点与文字、占位回退、无标签/端口标记、相机变化后落点更新、平移抑制、指针不可用和只读时清除。
- `cargo fmt --all --check` 通过。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown` 通过。
- `cargo clippy -p ccineud-client --all-targets` 没有新增告警。

## 本轮：单线图自动布线重构

### 状态

按 `doc/line-schematic-refactor.md` 实现完毕：

- `ccineud-common` 删除 `Line::schematic`、`World::derive_line_schematic`/`set_line_schematic`、`WorldError::LineSchematicTooShort`、`WorldUpdate::LineSchematic`、`WorldUpdateRequest::SetLineSchematic` 及两个 `NewLine` 结构上的走线字段；更新枚举编码顺序与测试，`PROTOCOL_VERSION` 保持 1。
- `ccineud-main` 的请求规划、应用、重放与快照描述不再读写走线；存档版本从 2 升到 3，并补旧版本拒绝与往返测试。
- `ccineud-client` 新增 `modules/client/src/schematic/`：
  - `geometry.rs` 统一符号变体选择、放置变换、端口锚点/方向、符号包围盒、占位矩形与障碍外扩；
  - `route.rs` 实现压缩正交网格 A*（方向状态、拐弯/交叉/重合/过近代价、端口引出段、挂点穿越、Net 增量斯坦纳树）以及 `Line` 不退化回退（重合端点矩形环路、小于 `MIN_LINE_EXTENT` 的绕行/环路、缺失几何回退锚点）；
  - `mod.rs` 的 `SchematicRoutes` 按 `Line`/`Net` 分表保存折线与包围盒、保存元件几何/障碍记录；失效登记与刷新分离，刷新按资源代次、失效集合与拖动候选增量处理，维护只含受影响条目的拖动叠加层。
- `GameScreenData` 持有每个文档的 `SchematicRoutes`，`apply_delta` 按本地句柄登记失效；`Shell::frame` 仅在激活文档显示单线图时于布局后、`fit_active_view`/输入前以及 `route_view` 后刷新；`ViewPane`、`fit_active_view`、`route_view` 的 `ViewDocument` 都携带缓存引用。
- `view` 改为自动布局的只读消费者：先画 Net 折线再画 Line 折线，选择/悬停/命中/标签/视图适应/端口连接状态都查询缓存；删除旧 `line_ink`、路线裁剪与 `wire_schematic_route`；删除 `Draft::Wire::points`、`ViewAction::PlaceWire::schematic` 与接线提示中的自由折点文案。
- `Resources` 增加 `generation` 代次并在 `replace` 时递增。
- 同步 `doc/implementations.md` 的单线图坐标与线路路线、客户端架构描述，以及 `doc/features.md` 中线路走线不可保存/不可手工编辑的说明。

### 已验证

- `cargo test --workspace`：全部通过（common 35、main 单元 49/集成 18+11+11+9、client 单元 139、client 集成 4+5+4+20 等）。
- 新增 schematic 模块单元测试覆盖：正交与避障、旋转/零方向端口、确定性、三端口 Net 树、挂点穿越与其它线路避让、重合端点环路、近距绕行、缺失符号回退、非有限坐标、缓存无变更不寻路、移动元件只重算相关线路、Net 端口变化只重算该 Net、线路增删/端点变化只重算该线路、参数几何不变不重算、名称/仿真变化不重算、删除后立即查不到旧路由与槽位复用、资源包替换全量重建、拖动叠加层增量与丢弃恢复、退化仍保留两条非退化线路、Net 跳过被其它符号包住的端口。
- `ViewDocument` 构造路径、命中测试线路、接线请求不含路线、Shell 仅激活单线图刷新与后台脏状态延迟补齐均有测试。
- `cargo fmt --all --check` 通过；`cargo clippy -p ccineud-client --all-targets` 只剩既有框架告警。
- Edge headless + CDP（`http://127.0.0.1:8099/`）实测：新建文档 → 单线图 → 放置两个发电机和中间母线 → 选择架空线路工具连接两个发电机端口，线路自动正交绕过母线符号并折线，标签位于线路中点；拖动发电机后符号、选择框、标签和走线按新位置更新，走线重新绕过母线，无错误浮层。

### 与文档的偏移/实现细节

1. `SchematicRoutes` 除文档要求的障碍矩形外，还保存每个元件的完整派生几何（包围盒、端口锚点/方向、挂点通过点），用于判断参数变化是否改变符号几何；布局仍只保存线路/节点折线与拖动叠加层。
2. 端口/挂点落在其它元件障碍矩形内部时，回退端点截到该障碍的最近边界；`Line` 引出段按自身障碍外沿生成。`Net` 跳过被其它符号障碍包住的端口；两个重合符号的端口因此都会被视为不可解析。
3. 布线网格采用固定一次轨道偏移（±0.35 m）加 2 m 外边界，代价常量为长度 1/m、拐弯 0.8、交叉 4、同源端口重合 4/m、贴近 1；均集中在 `route.rs`。
4. `MIN_LINE_EXTENT` 取 0.25 m；重合端点环路锚在端口引出后的边界点（路径仍以同一端口锚点为起终点），近距折返同样加在合法路线顶点上；障碍空间不足时按 0.5 递减尝试，最后仍保留正长度小环路。
5. `SchematicRoutes` 与 `geometry`/`route` 为 crate 内部模块；`ViewDocument.routes` 为 `pub(crate)` 字段，外部集成测试只通过 `Client` 公共入口验证。
6. 地图视图的端口连接标记也同步按“已加入 Net 或为线路端点”判断（与单线图状态一致）。

### 未做/未验证

- 浏览器验收只覆盖 headless Edge/SwiftShader、单个文档、两个发电机加母线的放置、接线和拖动；未逐项注入所有异常几何、多文档切换与资源包重载场景（由单元测试覆盖）。
- 没有修改 `doc/archived/client-game-basic-rendering.md` 相关的既有工作区移动；该文件变更在本轮开始前已存在，未纳入本次提交。

## 本轮：客户端连接与基础游玩

### 状态

按 `doc/basic-playing.md` 实现完毕：

- `ccineud-common` 新增 `fs` 模块（`FsApi`/`FsEvent`/`FsError`/`FileRequestId`），协议新增 `ClientToServer::ListSaves`/`ServerToClient::SaveList`。
- `ccineud-main` 的 `Game` 改为拥有 `ContentProvider`，`main_loop` 同时接收宿主事件与 `FsEvent`；`Host` 只保留发送与关闭连接；`FileIoManager` 统一发布读、写、列举与存在性查询；`ServerWorkspace` 负责按标题分配唯一存档名、在途保留、`SaveList` 应答与打开失败处理。
- `ccineud-client` 完成新文档自动保存、无路径手动保存与失败重试、保存按钮在途禁用、运行/暂停按钮、状态栏仿真时间、欢迎页 `SavesList` 按精确协议路径打开、列表刷新合并与断线清理。
- `ccineud-wasm` 用 `front`/`server` 两个互斥 feature 拆分依赖图；前端实现 `FrontHost`、受控输入缓冲与 `worker_connected`/`worker_disconnected`/`input_*` ABI；server 运行 `Game<BuiltinProvider>`，实现 `Host + FsApi` 与全部文件完成、tick、连接 ABI。
- `web/main.js` 与 `web/worker.js` 完成协议字节桥、10 ms tick、OPFS 映射（`ccineud/saves/*.ce`）、错误浮层与断线通知；`cargo xtask build` 分两次构建两个 wasm。
- `doc/implementations.md` 与 `doc/todo.md` 已同步本轮变化。

### 已验证

- `cargo test --workspace`：通过（含新增的 main 命名/避让/并发命名/`SaveList` 用例与 client 自动保存/列表/打开失败/重试用例）。
- `cargo check --workspace --all-targets`：通过，仅有既有框架期 warning（`document.rs::ids`、`widget_ui.rs::ComposedDialog::None`）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown`：通过。
- `cargo check -p ccineud-wasm --no-default-features --features server --target wasm32-unknown-unknown`：通过。
- `cargo xtask build`：两个 wasm 产物写入 `web/pkg/`。
- `node web/smoke.mjs`：`smoke ok`；断言了 front/server 导入导出表、独立内存、`start/connect/tick`、空目录与文件名列表的完成、`SaveList` 编解码与协议路径排序、服务端在假文件系统上请求命名并写入 `saves/untitled 1-2.ce`、Front 产生的 Hello 经服务端 `post_stream` 得到非空响应，以及 Front 收到 Welcome 后发出 `ListSaves`。
- `cargo fmt --all --check`：通过；`cargo clippy -p ccineud-wasm --all-targets` 无新增 wasm 告警（client 既有 3 条框架期 lint 仍在）。
- Edge（headless + CDP，`http://127.0.0.1:8099/`）实测通过：打开存档后视图只绘制在 `ViewPane` 内，左侧面板、工具栏、底部状态栏正常可见；放置模式下按住左键拖动可平移且不误放置，单击可放置元件；模拟运行/暂停、仿真时间更新、保存清除脏标记正常；单线图浅色底纸、文字方向与标签位置正常；关闭标签回欢迎页后存档列表正常显示；全程无错误浮层。为此补了视图裁剪与 UI 变换恢复、左键拖动平移、单线图底纸/文字翻正与状态栏间距的修正。

### 与文档/既有实现的偏移

1. 协议 `SaveList.paths` 使用 `Vec<String>`（common 没有 `Vec<Box<str>>` 的 `Decode` 实现，线上编码等价）；客户端欢迎页列表仍保存 `Vec<Box<str>>` 的精确路径。
2. 文档要求把 `Server` 放进 `OnceLock<Mutex<Option<Server>>>`，因此 `Server` 必须 `Send`。为使 `Game<BuiltinProvider>` 满足该约束，给 `ccineud-core` 的 `ElementOp` 增加了 `Send` 约束（所有现有实现者自动满足）；该改动不在文档改动清单中。
3. 网络层/页面不解析协议；`web/smoke.mjs` 仅在测试辅助函数里手工编码了少量 `NewDocument`/`Save` 报文以驱动服务端命名与列表流程，Hello 与 `ListSaves` 仍由 front 产生，正式页面与 worker 不包含协议编号。
4. 客户端运行/暂停命令复用 `PendingKind::Edit`；`SavesList` 在按钮列之外增加一个 `empty: Label` 字段显示“暂无存档”；切回欢迎页后的列表刷新在下一帧检查并发出（文档只要求时机正确，未规定具体帧）。
5. `web/worker.js` 收到服务端 `close_connection` 后停止 tick 定时器并通知页面 `closed`；页面进入只读，不自动重连。

### 未做/未验证

- 文档浏览器验收中与 OPFS 文件内容检查、页面刷新后重开、同名避让以及失败注入相关的步骤仍以单元测试和 Node 冒烟为主，未在 Edge 中逐项执行；Edge 验证覆盖了视图裁剪、拖动/放置、运行/保存/关闭标签/欢迎页列表与单线图显示。
- 失败路径中的真实 OPFS 配额/权限/非安全上下文错误未在浏览器中注入验证；对应 worker 状态码与 main 失败应答由代码路径和单元/冒烟测试覆盖。
- 单线图首次适应视图仍按元件位置包围盒而非符号 `bounds` 计算（既有偏移，未改动）；`另存为` 按钮保持禁用，按钮禁用态暂无独立外观。

## 上一轮：xtask 与浏览器验收

### 状态

`cargo xtask build` 把 `ccineud-front`/`ccineud-server` 以 release 编到 `wasm32-unknown-unknown` 并拷进 `web/pkg/`；`cargo xtask serve` 构建后在 `127.0.0.1:8099` 提供 `web/`。`web/build.mjs` 与 `web/serve.mjs` 已删除，`.cargo/config.toml` 增加 `xtask` alias，`doc/implementations.md` 同步。

在本地服务器上用 edge MCP（headless Edge + CDP）做了浏览器验收：欢迎页在真实 WebGL2（ANGLE Metal、Apple M2）下正常渲染，窗口缩放、指针与滚轮输入、worker 启动都正常，全新标签页控制台无错误。文档级功能（新建、视图切换、放置、接线）在浏览器中仍不可达：`ccineud-server` 只是 boot 占位、前端没有会话/协议入口，`ContentCatalog` 永不送达，欢迎页的「新建文档」因此按设计保持禁用。

### 已验证

- `cargo xtask build`：两个 wasm 落到 `web/pkg/`（front 600413 字节）。
- `cargo xtask serve`：`/` 与 `/pkg/*.wasm` 返回 200 与正确 MIME；缺失 404、`POST` 405、`..` 与 `%2e%2e` 403。
- edge MCP 工具链路：`browser_status`、`open_tab`、`list_tabs`、`evaluate`、`screenshot`、`cdp_command` 可用；页面 `dataset.status == "ready"`、`frameCount` 持续增长、`__ccineudWorkerReady == true`、错误浮层隐藏。
- WebGL2：`ANGLE (Apple, ANGLE Metal Renderer: Apple M2, Unspecified Version)`；drawing buffer 与窗口同步。
- 窗口 1440×900 → 992×616：canvas 尺寸同步，欢迎卡片重新居中。
- 指针移动/按下/松开/滚轮：帧循环不中断、无错误浮层（按钮禁用时不接受命中，按下不变色符合现状）。
- 新标签页从 `about:blank` 加载：`Runtime`/`Log` 无 console/log 条目（此前两条 404 是旧标签页的 favicon；Canvas2D 的 `willReadFrequently` 提示已修）。
- `cargo test --workspace`、`cargo check --workspace --all-targets`、`cargo check -p ccineud-wasm --target wasm32-unknown-unknown`、`node web/smoke.mjs`：通过；`cargo fmt --all --check` 通过；`cargo clippy -p xtask --all-targets` 无告警。

### 与文档/旧实现的偏移

1. `doc/implementations.md` 原先计划的 `build.js`（构建并运行本地服务器）由 `cargo xtask` 取代；`web/build.mjs`、`web/serve.mjs` 删除，构建与服务只保留一条路径。
2. `web/index.html` 加 `data:` favicon，`web/webgl.js` 的字体 2D 上下文加 `willReadFrequently: true`，消除浏览器控制台噪声。
3. 浏览器验收只覆盖 headless Edge、DPR=1、Metal 后端；有头窗口、高 DPI、Firefox/Safari 与其他 GPU 后端未测。

### 未做/未验证

- 浏览器中的新建、视图切换、相机拖动/缩放、放置、接线：需要让 `ccineud-server` 运行 `ccineud-main` 并通过 postMessage 与前端交换协议字节；当前 worker 只导出 boot 占位，前端也没有消息入口，无法进入游戏页。
- 地图/单线图渲染、放置与接线请求目前只在 Rust 集成测试与 Node smoke 中覆盖，未在真实浏览器中看到画面。

## 客户端基础渲染（上一轮）

### 状态

按 `doc/client-game-basic-rendering.md` 实现完毕：文档镜像、固定正交 3D 地图、单线图、相机、命中、新建文档表单、元件/导线列表、放置、接线，以及 wasm/网页的滚轮输入与内置资源包。所有本轮可达路径不再有 `todo!()`（仅 `ccineud-ui` 中未接线的 `TextInput`/`Select` 等控件保留占位，open/save-as 表单本轮不打开，因此不可达）。

### 已验证

- `cargo test --workspace`：通过。
- `cargo check --workspace --all-targets`：通过（仅既有框架期 warning）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown`：通过。
- `cargo xtask build && node web/smoke.mjs`：通过（`smoke ok`）。
- `cargo fmt --all`：已格式化。
- `cargo clippy -p ccineud-client --all-targets`：客户端仅剩框架期的 `Mat4::mul` 命名、`InputState` 缺 `Default`、`GamePage` 枚举尺寸三条 warning。

新增测试：相机/投影/平移/缩放/fit/深度/视口裁剪/透视矩阵兼容、视图输入状态机、`apply_world_update` 全变体镜像、内置资源绑定、`Dialog`、新建/预设/命令结果流程、放置/接线请求转换、视图点击路由、`Client::main_loop` 端到端（编码后的 `Welcome`/`ContentCatalog`/`NewDocument`/`DocumentUpdate`/`CloseDocument`）。

### 与文档的偏移

1. `ViewCamera::fit(viewport, bounds)` 没有 `basis` 参数，因此按轴对齐地面基投影四个角来计算屏幕范围。地图基是地面平面的旋转，结果偏保守（内容必定落在视口内，但略小），单线图基即轴对齐。
2. 首次 fit 用两个每文档布尔量（地图/单线图各一次），而不是文档说的一个布尔量；这样切换视图时各自首次显示都会 fit，切换标签不重置相机。
3. `ViewState::input` 增加 `editable: bool` 参数；更接近文档“弹窗/只读只允许相机操作”的职责划分，shell 传 `!read_only && !modal`。
4. `view_projection` 是新增的 `pub(crate)` 统一入口（含 `depth_range`），`depth_range` 因而带 `resources`/`basis`/`center` 参数，以便把模型 `bounds`、地形区域和导线路径投影到 `f` 轴；文档只写了 `depth_range(document)` 的名字。
5. `Tool`/`Draft`/`ViewAction` 按文档收敛为 `Select`/`PlaceElement`/`PlaceWire`、`Pan`/`Wire`、`PlaceElement`/`PlaceWire`；删除框架期的 `Connect`、`MoveElement`、`BoxSelect`、`SetLineSchematic` 等占位变体。
6. 新建对话框在预设列表到达后只按 `default_preset` 预选；包没有默认预设时确认按钮保持禁用，必须显式点选预设（文档只要求“包、预设都选定后可用”，未规定缺省行为）。
7. 内置资源包 `builtin_pack()` 用 `expect` 构造静态表：重复/空键属于内容编码错误而非运行时资源缺失；资源缺失的运行时兜底仍在各视图内生效。
8. `draw_text` 的字形纹理固定按 16 逻辑像素光栅化，quad 再按 `TextRun.size` 缩放；`web/smoke.mjs` 的文本 quad 断言相应改为检查正尺寸与上限，不再假定固定宽度。新增 `ccineud_wheel` 导出与 `wheel` 输入入口，不新增 GL 导入。
9. 内置资源包的美术是程序化占位（母线粗线、断路器方块、负荷箭头、发电机圆内 G；模型为简单体块），未引入外部美术管线。
10. 地图标签/单线图标签的隐藏阈值、端口/节点标记尺寸、覆盖描边宽度等首版取值属于实现细节，文档只给了量级（6–8 px 命中、像素描边）。
11. `Dialog` 的标题条高度 28 px、内边距 12 px 为新增常量；公开字段未变。
12. “保存/另存为”按钮保持禁用，不打开对应对话框；`PendingKind::Open/Save` 与 `DialogState::Open/SaveAs` 作为框架词汇保留并标注不可达。
13. 放置元件的落点十字/轮廓预览未画（`ViewState` 只保留悬停对象，未保留悬停地面点）；放置请求与权威更新流程不受影响。
14. 单线图的首次 fit 只使用元件示意坐标与导线路径的包围盒，没有把符号 `bounds` 并入；文档在“符号选择”一节提到 bounds 可作为 fit 输入，与前面“fit 到示意坐标与导线路径”的表述略有出入。
15. 多条导线共用端口时，地图/单线图按线各画一次端点标记；标记完全重叠，视觉上等价于只画一个节点，但未做显式去重。

### 未做/未验证

- 文档中的浏览器手动验收：本轮完成了欢迎页部分；新建、拖动、缩放、放置、接线的浏览器验收仍被 worker 占位阻塞（见上一节）。
- 未接入键盘通道，`Esc` 退出放置模式按文档留待后续；右键与建造栏「选择」已实现退出。
- 地图自由 waypoint、元件移动/旋转/删除、撤销/重做、保存/打开、检查器参数、帧值着色、告警配色等按文档范围排除。
