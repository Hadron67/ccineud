# World 与 BehaviorPack 解耦计划

## 目标

`Game::packs` 改为注册表 `Registry<BehaviorPack>`，作为加载内容和创建/重新打开文档时唯一的行为包来源。每个 `World` 保持现有的内存定义：私有 `pack: BehaviorPack` 加 `pub data: WorldData`，在创建或打开时从 `Game::packs` 复制一份独立的 `BehaviorPack`，作为该文档运行期的权威；这份副本不随 `Game::packs` 或内容重载改变。`BehaviorPack` 继续和以前一样随 `World` 发给客户端，客户端不需要额外的按需取包协议。

存档不保存 `BehaviorPack` 字节，只保存行为包稳定键以及按稳定标识编码的世界数据。打开时用稳定键在当前 `Game::packs` 中取包，复制进 `World`，再解析世界数据并校验兼容性。内容重载只替换 `Game::packs`，不影响已打开文档；要让打开文档使用新行为包，必须重启对应的 `Document`。

地形调色板始终存在，删除项数上限和直接值模式，支持任意多项地块稳定标识。

## 现状

* `modules/common/src/world/mod.rs` 的 `World` 有私有的 `pack: BehaviorPack` 字段和 `pub data: WorldData`，构造函数接收行为包，并提供 `behavior_pack()` 与 `behavior_pack_and_data_mut()`。
* `World` 的 `Encode`/`Decode` 先写入、读出行为包，解码时用行为包验证地块状态、对象定义和对象结构。`SharedDocumentPart` 因此把行为包一并带上协议和存档。
* 地形、元件、线路的新增、修改、参数设置、重叠判断、线路长度和整体不变量检查都从 `self.pack` 取定义。
* `modules/main` 的 `ServerDocumentPart`、文档请求处理、`WorldCircuit` 的装配与线路计算，以及 `modules/client` 的文档页、单线图、合并视图和视图计算，都通过 `world.behavior_pack()` 取得行为包。
* `modules/main/src/content.rs` 的内容包是带名字和默认预设的 `ContentPack` 列表，`Game` 保存 `Vec<ContentPack>`；`BehaviorPack` 自己不含默认预设。新建文档把选中的行为包复制进文档，`NewDocument` 也把行为包复制给客户端；每个文档各有一份副本。
* `modules/main/src/document.rs` 的存档格式把行为包编码在 `SharedDocumentPart` 里。打开存档时直接恢复存档内的行为包，`Game::reload_content()` 明确不改变已有文档，所以修改外部行为包只会影响新建文档，不会影响原存档。
* 世界里的定义引用还不是稳定标识：元件和线路用 `RegistryId` 槽位，参数按定义中的顺序保存值，地形调色板保存扁平的 tile 状态号。槽位随定义键的顺序和增删变化，重新加载另一份行为包时这些引用可能指向别的定义。
* `modules/util/src/palette.rs` 的 `PalettedContainer` 有 `MAX_PALETTE_SIZE = 256` 上限；超过上限会进入没有调色板的直接值模式，数据里直接保存原始状态号。

## 行为包的所有权与文档副本

`Game::packs` 是当前内容注册表 `Registry<BehaviorPack>`；包名是注册表的稳定键。删除 `ContentPack` 包装，原来放在其中的 `default_preset` 移入 `BehaviorPack`，由行为包自身携带并在加载时结合 `map_preset` 校验，且计入行为包内容哈希。`ContentProvider` 的加载结果经过校验后按名字装配成这个注册表，注册表的键承担包名与存档引用，不再另存一份包名列表；重复或空包名由注册表构建拒绝。

* 每个 `World` 拥有从注册表复制的一份 `BehaviorPack` 副本。新建文档按请求中的包键在 `Game::packs` 中定位包，复制 `BehaviorPack` 后调用现有 `World::new(pack)`；打开存档按存档中的稳定键从当前 `Game::packs` 取包并复制，再构造 `World`。
* `World` 的定义、字段和公开接口保持现状：`pack` 仍是私有字段，`data: WorldData` 不平铺，保留 `behavior_pack()` 和 `behavior_pack_and_data_mut()`；`World::new` 仍接收 `BehaviorPack`。`WorldCircuit` 和所有世界方法继续通过 `world.behavior_pack()` 使用这份文档自己的包，不新增显式的行为包参数。
* 文档运行期（`ServerDocumentPart`）另存该文档的 `RegistryKey<BehaviorPack>`，只用于写存档和重启时定位候选包；不保存 `RegistryId<BehaviorPack>`，也不在内容重载时重新解析。运行期的编辑、校验、仿真和电路都使用 `World.pack`，不查询 `Game::packs`。
* 已打开文档的 `World.pack` 一旦建立就不可替换；`Game::packs` 的替换只影响之后新建的文档和重新打开的存档。多个文档各自持有自己的行为包副本。
* 客户端继续从文档消息中收到完整 `BehaviorPack`，并在自己的文档 `World` 中持有这份副本；客户端没有全局行为包注册表、按需取包请求或包缓存。

## World 的结构与接口

`World`、`WorldData`、`Element`、`Line` 和 `Terrain` 的内存定义保持现状，不做平铺、不删除外层类型、不把行为包字段改为键引用：

* `World` 保留私有 `pack: BehaviorPack`、`pub data: WorldData`、`World::new(pack)`、`behavior_pack()` 与 `behavior_pack_and_data_mut()`；`SharedDocumentPart.world` 仍是这个 `World`。
* `WorldData` 的 `terrain`、`sim`、`nets`、`elements`、`lines` 字段保持现状。元件和线路在内存中仍保存对应文档行为包内的 `RegistryId` 槽位与按定义顺序排列的 `params: Vec<Value>`，地形仍使用 `TileStateId`；这些句柄只在文档自带的不可变行为包作用域内有意义。
* 所有依赖定义的世界方法继续从 `self.pack` 取定义；`WorldCircuit` 的装配、线路计算、输出和校验继续使用 `world.behavior_pack()`。
* 只有存档使用稳定标识，见下文；内存模型和临时协议消息都继续使用文档行为包作用域内的槽位、参数下标和状态号，不需要为外部行为包让出槽位。

## 校验层次

把原来的整体不变量检查拆成两层，并区分“存档格式损坏”和“与当前行为包不兼容”：

* 世界自身的结构校验只检查不依赖行为包的条件：arena 槽位、对象之间的引用、线路端点存在、网与端口的反向引用、线路与挂点位、地形几何、仿真状态等。它不读取行为包。
* 内容校验显式接收 `&BehaviorPack`（文档运行时传 `world.behavior_pack()`，打开流程传从 `Game::packs` 复制的包）。它检查定义稳定键是否存在、参数名是否完整且类型匹配、端口数量、`ElementInternalNet` 的完整布局与 `node_count`、挂点数量、地形调色板项的稳定键/变体号是否属于当前地块表，以及由定义决定的其他结构。内部网布局必须按当前定义重新比较，不能只比较数量；端口组或节点分配变化等无法保持电气状态的改变必须拒绝打开，不能静默按新定义重连。
* 新建文档和每次世界修改仍按 `World.pack` 校验；只处理网、槽位、仿真状态等不依赖定义的操作保持无需行为包参数。
* 打开存档时，字节或结构损坏是格式错误；包键不存在是缺少行为包错误；包存在但稳定引用、参数、地块或实例结构不兼容是内容不兼容错误。后者不应被误报成格式损坏或通过默认值猜测修复。

## 存档中定义引用的稳定标识

内存中的句柄以文档自己的行为包为作用域；协议消息是临时的，且客户端的 `BehaviorPack` 随文档到达后在整个文档生命周期内保持不变，所以协议可以直接沿用同一作用域内的 `RegistryId`、参数下标和 `TileStateId`，不需要稳定键。只有需要跨文档包版本保存和重新打开的存档使用稳定标识，接收方用当前文档的 `BehaviorPack` 转换为内存句柄。

* 元件和线路在存档中保存定义稳定键 `RegistryKey<ElementDef>`/`RegistryKey<LineDef>`，不保存 `RegistryId` 槽位。存档编码通过当前包的 `key_of` 得到键，解码通过 `find` 解析为当前包的 `RegistryId`；找不到就是内容不兼容。内存和协议中的 `WorldUpdate`/`WorldUpdateRequest` 继续使用 `RegistryId` 槽位。
* 参数在存档中按参数名关联，不按定义参数列表的下标关联。`BehaviorPack::validate` 增加约束：同一个元件或线路定义内参数名必须唯一（`ParamDef::check_decode` 目前只校验标识符和类型，不保证不重名）。存档中的参数值以参数名加值的形式保存；内存和协议中仍按当前定义顺序保存/传递参数下标和值。打开时按名字映射：同名且类型不变的值保留；当前定义新增但旧数据没有的参数按当前定义默认值补齐；旧数据里有但当前定义没有的参数、改名或改变类型都视为不兼容。补齐只发生在新建、打开或重启文档时，不发生在内容重载的已打开文档上。
* 端点、内部网、挂点等由定义决定的结构仍按实例保存；打开时由上述内容校验与当前定义比较。实例的 `internal_nets`、`node_count`、`nets`、`waypoints_lines` 与当前定义生成的布局不一致时属于内容不兼容。
* 地形区域的调色板项在存档中保存 `(RegistryKey<TileDef>, variant)`，不保存扁平 `TileStateId`。`PackedIntArray` 的单元数据始终是调色板下标，从不直接写状态号。存档解码时用当前文档的包把每一项解析成内存 `TileStateId`；未知地块键、变体号超出 `tile_states` 或调色板下标越界都算内容不兼容。
* 内存和协议中的地形继续使用 `PalettedContainer<TileStateId>`：`NewDocument.terrain`、`NewTerrainRegion` 和 `SetTiles`/`TileEdit` 都按文档自带 `BehaviorPack` 使用扁平的 `TileStateId`，不需要自定义解码或稳定地块引用。

## 编解码实现：单份 Encode/Decode + Context

稳定模式与非稳定模式不写两套 `Encode`/`Decode` 实现，也不建立两套平行的世界结构或 DTO。每个类型只保留一份按上下文泛型的编解码实现；差异由 context 提供。

* 在 common 中定义世界编解码上下文 trait（复用并扩展资源层的 `RegistryContext`），例如 `WorldCodecContext`，提供按上下文选择的叶子操作：`encode_registry_id`/`decode_registry_id`、元素/线路参数列表的 `encode_params`/`decode_params`（需要能访问 `proto` 对应的当前定义），以及地形调色板项的 `encode_tile_state`/`decode_tile_state`。
* 提供两个上下文实现：
  * 非稳定上下文（协议继续使用 `()`；世界级的非稳定编解码使用携带所需包引用的 raw context）：`RegistryId` 写/读 `u32` 下标，参数按当前定义顺序写/读值，地块项写/读 `TileStateId`，得到的就是现有非稳定表示。
  * 稳定上下文 `StableContext<'a>` 持有从 `Game::packs` 复制出的 `&BehaviorPack`：`RegistryId` 按行为包注册表的 `key_of`/`find` 写/读稳定定义键，参数按参数名写/读，`TileStateId` 按 `(RegistryKey<TileDef>, variant)` 写/读并校验。打开存档时这个上下文使用刚复制的当前包；保存时使用文档自己的包。
* `RegistryId<T>` 改为一份手写的 context-aware `Encode<C>`/`Decode<C>`（不再用忽略 context 的透明编码）：写读都委托给 `C` 的 `encode_registry_id`/`decode_registry_id`；`RegistryContext` 补上编码对应方法，稳定上下文用按 `TypeId` 分表的 `key_of`/`find` 实现 id 与键的互换。`RegistryKey<T>` 本身始终是键文本，继续使用现有文本编码；二进制稳定上下文读取普通键文本，YAML 的 `BehaviorContext` 保持 `@key:` 解析规则，互不混淆。
* `Element`、`Line`、`WorldData`、`SharedDocumentPart`、`Net` 等结构继续使用 `#[derive(Encode, Decode)]`，只增加一次容器级的 `#[codec(encode_where = C: WorldCodecContext)]`/`#[codec(decode_where = C: WorldCodecContext)]`，并仅在表示随模式变化的字段上使用字段级 `ctx`：
  * `Element`/`Line` 的 `params: Vec<Value>` 保持内存类型不变，编码字段上下文带上 `self.proto`，解码字段上下文带上此前已解出的 `proto`，由上下文决定写值序列还是 `(参数名, 值)` 序列；参数补齐、改名/删除/类型不兼容的判定放在共享 helper 中一次实现。
  * 地形字段的调色板项经 `ctx` 的 `encode_tile_state`/`decode_tile_state` 写出；`Terrain`/`TerrainRegion` 现有的手写编解码合并为一份对 `C: WorldCodecContext` 泛型的实现（保留的 compact 和长度/校验逻辑可收进 `check` 后改用 derive），不按模式拆分。调色板始终存在的容器逻辑在两种上下文共享。
  * `World.pack` 仍由同一份 derive 处理：稳定上下文下不向字节写出 `BehaviorPack`（存档头另记稳定包键，解码时由上下文提供复制包）；非稳定上下文维持现有的包字段行为。若现有 derive 的字段 `ctx` 表达不了该字段的条件省略，只给 derive 宏补一个字段级 context 钩子/默认值，仍不手写第二份 `World` 编解码实现。
* 保存和打开各只构造一次相应的上下文，然后对 `World`/`SharedDocumentPart` 调用同一份泛型编码或解码；协议消息继续用 `()` 上下文走非稳定实现，字段和字节布局不因稳定模式改动。稳定与非稳定的差异只存在于 context 实现和 `RegistryId`、参数列表、地块项这几个叶子 helper 中。

## 地形调色板与 PalettedContainer

* 删除 `MAX_PALETTE_SIZE` 限制和 `PalettedContainer` 的直接值模式：非空调色板容器始终有调色板，不会因为第 257 个不同值而清空调色板并改存原始值。新增不同值时只扩展调色板并增大 `PackedIntArray` 的索引位宽。
* `PackedIntArray` 的位宽、字序、低位优先和跨 word 规则不变；调色板下标宽度按调色板项数计算，允许超过 8 位直至 32 位。`compact` 仍把所有使用中的值排序规范化为调色板并保留全部项；零长度容器仍为空，单项容器仍是单项调色板加 0 位索引，调色板始终存在。
* 地形的内存和协议表示 `TerrainRegion.tiles: PalettedContainer<TileStateId>` 保持现状。存档编码时将调色板项转换为稳定的 `(TileDef 键, variant)`，解码时用文档行为包解析回 `TileStateId` 并构造调色板；删除编码器中的无调色板/直接值分支，调色板项数只受区域格子数和解码资源限制，不再受 256 项限制。协议中的地形调色板仍使用扁平 `TileStateId`。
* 增加超过 256 种不同 `(地块, 变体)` 的区域往返、紧凑编码一致性、调色板始终存在以及未知地块键/变体号拒绝的测试。

## 存档与打开

存档布局改为：magic、`storage::VERSION`、文档行为包稳定键（并记录写入时的行为包内容哈希，仅用于错误归因，不作为当前包必须相等的匹配条件）、按稳定标识编码的共享文档/世界数据（定义键、参数名值、稳定地形调色板、对象 arena、地形、仿真状态）以及核心配置与状态。不再写入 `BehaviorPack` 字节。递增 `storage::VERSION`，旧版本按 `VersionMismatch` 拒绝，不迁移旧格式。

`storage::encode` 从文档运行时取得行为包键，并使用世界自己的包把内存世界转换为稳定表示；`storage::decode` 需要访问当前 `Game::packs`，因为稳定世界数据必须用当前包解析并复制进 `World`：

1. 解码并校验 magic/version，读出行为包稳定键；在 `Game::packs` 中按键查找。键不存在时返回明确的缺少行为包错误，不回退到默认包。找到后复制一份 `BehaviorPack`。
2. 用复制出的包解码稳定世界数据，生成持有该副本的 `World { pack, data }`：定义键、参数名、地形调色板项和实例结构不兼容时返回内容不兼容错误；字节和结构损坏返回格式错误。随后按上面的校验层次执行世界结构校验与内容校验。
3. 用这个 `World`（其 `pack` 即复制包）装载 `WorldCircuit`。配置无效属于 `InvalidConfig`；由当前行为包变化导致的网表重建或保存状态不匹配属于内容不兼容，可结合存档记录的内容哈希与当前包哈希区分；纯核心状态字节损坏保持格式/状态损坏类错误。
4. 规范化仿真状态（暂停、首帧请求），分配会话身份并插入文档。任一步失败都不产生半成品文档，也不占用 `DocId`。

`StorageError::ContentMismatch` 不再表示“存档内行为包哈希不符”，改为区分的缺少行为包和内容不兼容错误；`storage_error_code`、`WorkspaceError` 与客户端错误文案、测试同步更新。

## 内容重载与文档重启

`Game::reload_content` 从 `ContentProvider` 读取完整包列表，按 `validate_packs` 完成 schema、内容哈希、`default_preset`、重复键和行为包校验，先装配候选 `Registry<BehaviorPack>`；全部通过后才整体替换 `Game::packs`，并像现在一样向 ready session 广播 `ContentCatalog`。失败时旧注册表全部保留，不触碰任何文档。

内容重载不检查、校验、重建或重新解析已打开文档的 `World`、`ServerDocumentPart`、`WorldCircuit` 或会话 id：已打开文档继续使用自己的 `World.pack` 副本和当前电路，即使当前 `Game::packs` 中同名键内容已经变化或该键被删除也不受影响。新建文档和之后打开的存档使用新注册表；`NewDocument` 继续把文档自己复制的 `BehaviorPack` 发给客户端。

已打开文档如需使用内容重载后的行为包，必须重启对应的 `Document`：先按需保存，再关闭并重新打开存档。重新打开会按存档中的包键从当前 `Game::packs` 复制行为包，按稳定标识重新解析并做完整兼容性校验；不兼容时明确失败，不做热替换，未保存的编辑随关闭丢失。客户端已打开文档继续持有并使用随原文档收到的行为包；新文档随 `NewDocument` 收到新包。

## 客户端

`ServerToClient::NewDocument` 保持现有结构，仍携带 `behavior: BehaviorPack`、地形、仿真状态和文档元数据；客户端用收到的行为包构造持有该包的 `World`。不引入客户端全局 `Registry<BehaviorPack>`，不增加按需取包请求/返回消息，不在客户端维护按内容哈希失效的包缓存。客户端的视图、命中、单线图、合并视图和资源绑定继续从文档 `World` 的 `behavior_pack()` 取得行为包，内容重载不会使已打开客户端文档失效。

协议字段和结构不需要修改：`BehaviorPack` 随 `NewDocument` 到达后构成该文档的作用域，后续 `WorldUpdate`/`WorldUpdateRequest` 继续使用 `RegistryId` 槽位、参数下标和 `TileStateId`，两端都按同一份文档行为包解析；协议数据是临时的，不需要存档所用的稳定标识转换。

## 修改范围

预计涉及的文件：

* `modules/common/src/world/mod.rs`、`modules/common/src/world/terrain.rs`：保持 `World`/`WorldData`/`Element`/`Line`/`Terrain` 的内存结构与包访问接口；新增/扩展 `WorldCodecContext` 及其非稳定、稳定两个上下文实现；同步调整 `World`/`Element`/`Line`/地形类型的单份泛型 `Encode`/`Decode`（优先 derive，字段通过 `ctx` 调用上下文 helper）；拆分结构校验与内容校验；稳定定义/参数/地形表示与内存表示的双向转换；地形调色板编解码改为始终有调色板。
* `modules/resources/src/registry.rs`：为 `RegistryContext` 补编码侧、让 `RegistryId` 的 `Encode`/`Decode` 都委托给上下文（稳定上下文按 `TypeId` 映射 id 与键），保留现有 `RegistryKey` 文本和 YAML `@key:` 规则。
* `modules/codec-macros/src/lib.rs`（仅在必要时）：为字段级 context 增加条件省略/默认值钩子，以支持 `World.pack` 在稳定上下文的处理；不新增第二套 derive 或并行编解码实现。
* `modules/util/src/palette.rs`：删除 `MAX_PALETTE_SIZE` 与直接值模式，调色板始终存在，调色板下标位宽可超过 8 位，保持 `PackedIntArray` 位序；更新 `compact` 与相关测试。
* `modules/common/src/registry/mod.rs`、`modules/common/src/registry/param.rs`、`modules/common/src/registry/tile.rs`：`default_preset` 移入 `BehaviorPack` 并校验/计入哈希；参数名唯一性校验；定义键和地块键的解析辅助查询；内容校验所需的稳定键查找。
* `modules/common/src/proto/*`：不修改协议字段和结构；`NewDocument` 继续携带 `BehaviorPack`，更新关于文档作用域和临时引用的注释即可。
* `modules/main/src/content.rs`、`modules/main/src/game.rs`、`modules/main/src/document.rs`、`modules/main/src/connection.rs`、`modules/main/src/world.rs`：`Game::packs` 改为 `Registry<BehaviorPack>`，删除 `ContentPack`，调整 `ContentProvider`/`validate_packs`/目录/`ListPresets`；`ServerDocumentPart` 保存包键而非包 id；存档编解码写稳定键与稳定世界数据；新建/打开时从 `Game::packs` 复制行为包；内容校验、错误分类和 `WorldCircuit::load` 的结果归类；内容重载只替换注册表。
* `modules/client` 的业务代码不需要协议字段转换：`NewDocument` 继续使用随消息下发的 `BehaviorPack` 构造 `World`，视图、命中、单线图、合并视图和资源绑定继续从文档 `World` 的 `behavior_pack()` 取包；只需同步测试中构造 `BehaviorPack` 的辅助代码和协议注释。
* 测试支持、`modules/main/tests/*`、`modules/common`/`modules/main`/`modules/client` 的往返与协议测试，以及 `doc/implementations.md` 和涉及世界、存档、内容包的模块说明。

不修改 `World`、`WorldData`、`Element`、`Line`、`Terrain` 的字段布局，不提供显式行为包参数的 World 方法，不增加客户端按需取包协议；`World::behavior_pack()` 和 `World::behavior_pack_and_data_mut()` 继续保留。

## 实施顺序

1. 把 `Game::packs` 改为 `Registry<BehaviorPack>`，删除 `ContentPack`，把 `default_preset` 移入 `BehaviorPack` 并纳入加载校验与内容哈希；调整 `ContentProvider`、内容目录、`connection.rs` 的包查找。
2. 在行为包校验中加入参数名唯一性约束，并完成 `BehaviorPack` 稳定键查找辅助；保留 `World`/`WorldData` 现有结构和构造/访问接口。
3. 删除 `PalettedContainer` 的 `MAX_PALETTE_SIZE` 限制和直接值模式，改造 `PackedIntArray` 索引位宽与紧凑化；让调色板项编解码经过上下文 helper，协议继续使用 `TileStateId`。
4. 定义 `WorldCodecContext` 及非稳定/稳定两个上下文实现，扩展 `RegistryContext` 并让 `RegistryId` 的编解码委托给上下文；把 `Element`/`Line`/`WorldData`/`SharedDocumentPart` 等改为单份按上下文泛型的 derive 编解码，参数列表和地形字段通过字段 `ctx` 接入共享 helper；不建立两套结构或第二份 `Encode`/`Decode` 实现。
5. 用稳定上下文实现世界数据的稳定存档编码（元件/线路定义键、参数名+值、地形稳定调色板项）；拆出结构校验与内容校验；文档运行时保存包键；新建/打开流程从 `Game::packs` 复制 `BehaviorPack`，加入缺少包与内容不兼容错误及 `storage::VERSION` 升级；调整 `WorldCircuit::load` 的错误归类。
6. 把内容重载实现为只替换 `Game::packs` 注册表并广播目录；已打开文档不改包、不重建电路、不重解析 id；明确并通过测试验证“重启 Document 才加载新行为包”。
7. 补齐验收测试并更新实现文档注释。

## 验收

* `Game::packs` 是 `Registry<BehaviorPack>`，`ContentPack` 已删除，`default_preset` 由 `BehaviorPack` 持有并随加载校验和内容哈希；注册表键是稳定包名，包加载失败或重复键不留下半成品注册表。
* `World` 的内存定义保持不变：仍有独立 `BehaviorPack` 副本、`pub data: WorldData`、`behavior_pack()` 与 `behavior_pack_and_data_mut()`，没有把 `WorldData` 平铺或把行为包替换成键字段；新建和打开文档各自持有从 `Game::packs` 复制的独立副本。
* 每个涉及稳定/非稳定表示的类型的 `Encode`/`Decode` 只有一份实现，不按模式复制类型或手写两份 impl；结构类型通过 derive 加 `C: WorldCodecContext` 约束和字段 `ctx` 复用，差异只在上下文实现和 `RegistryId`/参数列表/地块项的叶子 helper 中。稳定上下文产出稳定键/参数名/稳定地块项，非稳定上下文产出原有槽位/下标/状态号，协议继续用 `()` 走非稳定实现且字段不改变。
* 内容重载加载并校验候选注册表，全部成功后替换 `Game::packs` 并广播目录；失败时注册表不变；已打开文档的行为包副本、电路、编辑和仿真状态完全不受重载影响，包括同名键内容变化或键被删除；新建文档与重启后重新打开的文档使用新注册表，重启时若内容不兼容明确失败。
* 存档不包含 `BehaviorPack` 字节，保存行为包稳定键和按稳定键/参数名/稳定地块项编码的世界数据；`storage::encode`/`decode` 使用文档包键和当前 `Game::packs`；打开时包键不存在、内容不兼容、格式损坏、配置无效和核心状态损坏分别返回可区分的错误，且不插入半成品文档；旧版本文件按版本错误拒绝。
* 存档中的定义引用是定义稳定键，参数按参数名关联并校验同一定义内参数名唯一，地形调色板项是 `(地块键, 变体号)`；打开时新增参数按当前默认值补齐，删除、改名或改类型参数视为不兼容；协议和内存继续使用文档自带不可变行为包作用域内的 `RegistryId`、参数下标和 `TileStateId`。
* 地形的所有调色板项始终保留，超过 256 种不同地块/变体仍能保存、往返并与紧凑编码一致；删除直接值模式后 `PackedIntArray` 中始终是调色板下标；未知地块键、越界变体号和越界调色板下标都被拒绝。
* 内容校验按当前定义比较端口组、完整的内部网/节点布局、`node_count`、挂点数量和参数；结构不兼容拒绝打开。保存的电路状态与当前行为包重建结果不匹配时归类为内容不兼容，而不是误报为格式损坏；配置和字节损坏仍分别归类。
* 客户端在 `NewDocument` 中收到完整 `BehaviorPack` 并构造自己的 `World`，不存在客户端全局行为包注册表、按需取包请求或包缓存；协议继续使用文档行为包作用域内的槽位和下标，无需稳定标识转换，视图、命中、单线图、合并视图和资源绑定继续使用文档自己的行为包；已打开客户端文档在内容重载后继续工作。
* 新建、打开、重启、存档、编辑、地形和协议往返测试覆盖上述行为，错误类型/错误码与模块文档同步更新。
