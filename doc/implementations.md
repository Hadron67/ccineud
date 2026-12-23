# 实现细节文档

游戏支持多平台，含wasm，采用Rust实现。

关键目录与文件：
- `modules/`：工作区内全部 crate 的父目录，子目录名为 crate 名去掉 `ccineud-` 前缀（`ccineud-core` 位于 `modules/core/`）
- `modules/core/`：仿真计算的核心实现的crate。必须支持编译成wasm
- `modules/codec/`：不依赖任何内部 crate 的状态机编解码协议 crate `ccineud-codec`：定义 `Encoder`/`Decoder` 后端协议、类型侧的 `Encode<C>`/`Decode<C>`、区分后端来源/协议错误/不合法数据/不支持值的公共错误，以及小端二进制后端 `binary` 与字节源/目标/小端标量层 `bytes`。不定义值树，不解析任何格式
- `modules/codec-macros/`：`#[derive(Encode)]`/`#[derive(Decode)]`/`#[derive(Computed)]`/`#[derive(SemanticHash)]` proc-macro crate，只依赖过程宏库并生成指向 `ccineud_codec` 公开路径的代码：命名记录、序列元组记录、单字段透明、枚举单元/载荷分支，字段级 `encode_ctx`/`decode_ctx`/`ctx`/`default`/`skip`/`computed` 属性，以及按字段声明顺序跳过派生字段的语义哈希
- `modules/resources/`：资源层加载 crate `ccineud-resources`：拥有全部资源文件格式知识——自有 YAML 1.2 核心模式解析器（直接写入节点 arena）、只读 ZIP（当前只支持 STORED）与写入工具、节点树与带源文件位置和引用链的 `NodeCursor`、`@file:`/`@dir:` 展开和 `@@file:`/`@@dir:` 字面转义、按 map 编解码的 `Registry<T>`/`RegistryId<T>`/`RegistryBuilder<T>` 与上下文驱动的引用策略（`RegistryCodec`/`TileCodec`）、精确数值转换，以及只读 SVG/XML 与 GLB/JSON 子集解析、坐标/颜色转换和资源层通用 IR（`DrawInst`/`SymbolShape`/`ModelGeometry`）；不依赖 `ccineud-common`，不含游戏规则与表达式，不提供 YAML `Decoder`/`Loader`，也不做文件 I/O
- `modules/util/`：各 crate 共用的底层容器：类型化句柄 `Id<T>`、带空闲链的槽位容器 `Slab<T>`（含 `Entry`）与保持有序的 `Set<T>`，以及共享的 `math`（`Scalar`/`Vec2`/`Rect`/`Rgba`）与 `input`（`InputEvent`/`Modifiers`/`PointerButton`/`Key`）词汇。只依赖标准库，平台无关，可编译成wasm
- `modules/main/`：游戏逻辑核心 crate，对于 web 端运行于 worker；组合根是 `Game`，它持有已加载的行为包列表、权威 `Workspace<ServerDocumentPart>`（打开的文档）与会话表。每个打开的文件对应一个 `Document<E>`：两端共享的 `SharedDocumentPart`（完整电路对象世界、`World` 自带的行为包、有限地形区域、镜像的仿真运行状态与标签页元数据）加上各自私有的额外数据 `E`——main 侧是 `ServerDocumentPart`（`modules/main/src/document.rs`，含编译后的 `Circuit`、bindings、main 私有的暂停步进剩余时间/诊断/帧暂存与会话级 `DocumentIds`），client 侧是会话级 `DocumentIds`。文档的核心 `Config` 由 `WorldCircuit` 持有，不再随文档保存一份 `Settings`；`Settings` 是 `Game` 级设置，`config` 只作为新建文档的初始值，`transient_window_s` 是投切后电路自动开启的隐式欧拉窗口长度，`max_dt_attempts` 是每次自适应推进允许的不收敛重试次数。工作区可以为空（起始页），可以同时打开多个文档
- `modules/client/`：平台无关客户端，对于 web 端运行于主线程；组合根是 `Client`，`Client::main_loop` 是一次显示帧，负责协议收发、视图输入与控件 UI。平台能力由 `ClientHost`（含 `RenderApi`）提供。每个打开的文档对应 `TabHost<GamePage>` 里的一个 `GameScreen`：它的纯数据 `GameScreenData`（`World`、`DocumentIds`、帧/诊断、标题/path/dirty、`ViewState`、元件 palette、`DocId`）与控件树分开放置；欢迎标签是 `GamePage::Welcome`。`TabHost`（ui crate）负责标签条、活动页、点击延迟选择、关闭请求与关闭回退，页面从不搬进搬出；`Shell` 只在服务器消息到达时增删页面，并把整棵树交给一个 `HostPainter` 渲染。父子控件之间的上下文由字段级表达式映射：事件用 `#[ui(event_ctx = ctx => ...)]` 合成 `GameEventContext`（读写所属文档并排队请求），渲染用 `#[ui(render_ctx = ctx => ...)]` 让页面把自己的 `&self.data`（`GameScreenData`）直接作为渲染上下文。渲染 trait 是 `Render<R, C>`：ui 控件用 `R: Painter` 并忽略 `C`；`GameScreen` 通过类型属性 `render_bound = ViewRenderer` 要求渲染器能画视图，`ViewPane` 在渲染时从 `GameScreenData` 取页数据交给该渲染通道内联绘制。不需要全局 `SurfaceId`/`SurfaceDrawer`，也不需要在树里收集页表，因此多个 `TabHost` 同帧渲染互不干扰。控件树的矩形全部由 ui 的 measure/layout 计算（flex 权重与交叉轴对齐由父容器决定，子控件只声明沿哪个轴可拉伸），`Shell::frame` 只把 viewport 变成根矩形。字段的 `#[ui(visible = expr)]` 以 `self` 求值，为假时该字段不参与测量、布局、渲染、命中、输入与点击，焦点也会被清掉，表现得如同不在控件树中。`GameMiddle` 是用双轴 `Stack` 让视图铺满中间区域、左侧建造 `Panel` 贴左上角的浮层，右侧对象面板只在选中对象时存在；栈按声明顺序渲染、逆序命中，位置型指针输入只交给最上层命中项，其余项先收到 `PointerLeft`，释放仍广播。每个输入事件只经 `Self::route` 进入控件树，弹窗打开时只进入弹窗树；`GameMiddle` 的字段转发把视图事件交给 `ViewState`，视图按事件记录指针是否在视图上，放置预览和光标不再自行比较矩形。文档镜像、世界/单线图视图、对话框表单、放置/接线、单线图元件拖动、欢迎页存档列表、新文档自动保存、手动保存与运行/暂停均已实现；`Shell` 只通过服务端给出的协议路径打开存档，不在客户端生成路径。单线图元件拖动在视图草稿中保存候选放置位置，松开时产生 `ViewAction::MoveElement`，由 `Shell` 换成线身份后发出 `SetElementSchematic`；拖动期间符号与标签按候选位置绘制、走线由 `SchematicRoutes` 的拖动叠加层提供，不修改权威世界。放置元件时，`Shell` 每帧把窗口指针交给视图预览逻辑，视图只在控件树事件表明指针位于视图上且文档可编辑时取得预览指针，按当前投影求地面落点并绘制 40% 透明度的跟随预览；预览复用真实元件的模型和符号解析与绘制路径（符号使用定义默认参数），不进入世界、不参与命中或布线，点击与预览共用同一放置换算。客户端在 `modules/client/src/schematic/` 下派生单线图布局：`geometry.rs` 统一单线图模型绑定、合并状态下的有效端口（主端口收敛）、放置变换、端口锚点与占位边界，`merge.rs` 的 `MergeView` 按世界、线路锚点和资源包派生端口组图、合并闭包、激活/可折叠状态、有效合并端口组与显示线段；`route.rs` 负责压缩正交网格寻路与显示线段不退化回退，`mod.rs` 的 `SchematicRoutes` 按文档保存显示线段/`Net` 折线与元件障碍记录、分登记与刷新两阶段维护失效并只对受影响对象重算；协议更新在 `GameScreenData::apply_delta` 中按本地句柄登记失效，`Shell` 每帧在服务端更新应用完后统一刷新所有文档的合并视图，并只在激活文档显示单线图时刷新布线缓存，`ViewDocument` 只读借用这两份缓存供渲染、命中、标签、视图适应与对象面板查询，资源包的 `Resources::generation` 递增供合并视图和缓存整表重建。模型表达式可查询端口组合并状态；合并视图中同一对端口组的多条线路折叠为一个显示线段，代表线路取最小本地槽位，命中返回代表物理线路，选择仍保存物理线路身份。右侧对象面板在选中对象时出现，显示对象名称；选中元件时另有两个按钮分别显示/隐藏端口读数区与参数列表，端口读数区按外部端口列出最近帧的电压、电流（直流分量、交流幅值与相对参考相位的相角），底部状态栏显示最近帧的参考频率 `f_ref = ω/2π`（Hz）；选中线路时还显示合并状态与「合并线路」「解合并」按钮。按钮由 `Shell` 把选中物理线路换成 `ObjId<Line>` 并发出一个携带全部目标锚点的 `SetLineMergeAnchors` 请求，不先改本地世界。没有选中对象时对象面板不在控件树中，不绘制也不接受指针输入。剩余 `todo!()` 只在 `ccineud-ui` 尚未接线的 `TextInput`/`Select` 等控件中，open/save 表单不打开，因此运行时不可达
- `modules/ui/`：独立的静态控件树 crate，只依赖 `ccineud-util`；提供 `Painter`/`TextMetrics` 宿主缝、按渲染器与只读渲染上下文泛型的 `Render<R, C>`、flex/对齐布局、控件、容器、`TabHost<T>` 标签宿主与 `Widget<R, RC, EC>` trait
- `modules/ui-macros/`：`#[derive(Widget)]` proc-macro crate，只在编译期生成 `ccineud-ui` trait impl 与事件分派，不进入运行时依赖图
- `modules/wasm/`：web 平台层 crate，用互斥的 `front`（默认）与 `server` 两个 Cargo feature 产出两个 wasm bin，各自的依赖图不共享：`ccineud-front` 链接 `ccineud-client`/`ccineud-ui`，`ccineud-server` 才链接 `ccineud-main`。`frontend/` 里的 `Front`、`FrontHost`、`Renderer`、`imports`、`abi` 实现 WebGL2 后端、输入缓冲与 `post_stream` ABI；`server/` 里的 `Server`、`WasmHost`、`imports` 运行 `Game<PackProvider>`，从 worker 暂存的 ZIP 字节加载行为包，实现 `Host + FsApi`，并把 OPFS 请求和 tick 桥接到 worker。细节见 `doc/ccineud-wasm.md`
- `modules/xtask/`：dev-only 的任务运行器（`publish = false`，只作为 workspace 成员，不被产品 crate 依赖）。`cargo xtask build` 分两次以 release 把两个 feature 各自的 wasm bin 编译到 `wasm32-unknown-unknown` 并拷进 `web/pkg/`；`cargo xtask serve` 构建后在本机 `127.0.0.1:8099`（`--port` 可改）提供 `web/`，只支持 `GET`/`HEAD`，按扩展名给出 `application/wasm` 等类型并拒绝逃出 `web/` 的路径
- `modules/common/`：`ccineud-main` 与 `ccineud-client` 之间的消息定义与编解码，行为包（元件与线路定义、标签、地块类型与状态、地形预设）与客户端资源包（本地化、元素名称/描述、单线图模型及其端口组/合并组、地图三维模型与端子/挂点锚点）的数据结构，表达式指令语言与源码编译器，各类型用于二进制线格式的 `Decode`/`Encode` 与以包值自身为稳定键上下文的 `RegistryCodec`/`TileCodec` 实现，清单过滤入口（`BehaviorManifest`/`ResourceManifest`）和各类型接收显式参数的手写 YAML 加载方法，独立于编码后端的语义哈希 `SemanticHash`（行为包 `content_hash` 由它重算且不写入任何格式），与平台无关的文件系统请求/完成契约 `FsApi`/`FsEvent`/`FsError`/`FileRequestId`，`World` 内的有限地形区域（`Terrain`/`TerrainRegion`）。只依赖标准库、`ccineud-util`、`ccineud-codec`、`ccineud-resources` 与编译期宏 crate，平台无关、确定性；内置内容源文件放在 `content/behavior` 与 `content/resource`，由构建步骤压成 ZIP。
- `modules/lib/`：跨平台系统支持库，实现消息主循环，渲染，键盘/鼠标/触屏输入，声音，存档。以及平台库部分分两个部分，分别供`ccineud-main`和`ccineud-client`使用
- `modules/testkit/`：dev-only 的集成测试 harness 与测试套件（`publish = false`），依赖 main/`common`/`core`/`util`/`lib` 的测试入口，不被产品 crate 依赖；架构与用例见 `doc/integration-test.md`。在 testkit 加入仓库前，harness 与用例骨架暂时落在 `modules/main/tests/`，迁移时用例不变
- `web/`：web 端主目录。`index.html`/`style.css` 是页面外壳，`main.js` 负责 WebGL2 context、resize、指针与 rAF、worker 生命周期、错误浮层与字节桥；`webgl.js` 提供 GL 与 Canvas2D 字体光栅导入；`worker.js` 加载 server wasm、驱动 tick 并把协议路径映射到 OPFS 的 `ccineud/saves/`；`smoke.mjs` 是 Node mock WebGL/文件导入的双实例冒烟测试。构建与本地服务器由 `cargo xtask build` / `cargo xtask serve` 提供，产物目录 `web/pkg/` 已在 `.gitignore`
- `doc/`：文档
- `dist/`：构建输出目录

当前工作区包含 `modules/core`、`modules/util`、`modules/common`、`modules/main`、客户端 `modules/client`、`modules/ui`、`modules/ui-macros`、web 平台层 `modules/wasm`、dev 任务运行器 `modules/xtask`，以及已落地的 `web/`；`modules/lib`、`modules/testkit` 与 `dist/` 仍是目标目录，尚未加入本仓库。客户端把每个打开文档的状态收进 `GameScreen`、标签交给 `TabHost<GamePage>`，欢迎页列出应用存储中的存档并可直接打开；剩余 `todo!()` 只在 `ccineud-ui` 尚未接线的控件中。server 侧的假 `Host`/`FsApi` 与脚本化会话测试已落在 `modules/main/tests/`（架构与用例见 `doc/integration-test.md`），用例已实现并全部通过；`ccineud-testkit` 加入后再把 harness 迁过去。

## 代码总架构
游戏的渲染和计算需要在不同线程。考虑到web端对线程的限制，将游戏主逻辑和渲染分为两个crate：`ccineud-main`和`ccineud-client`，两者之间通过`ccineud-common`中定义的消息交互。crate的依赖关系：
```mermaid
flowchart
    util[ccineud-util] --> core[ccineud-core]
    util --> main[ccineud-main]
    util --> client[ccineud-client]
    util --> ui[ccineud-ui]
    codec[ccineud-codec] --> util
    codec --> resources
    codec --> core
    ui --> client
    macros[ccineud-ui-macros] -.->|编译期| client
    codec_macros[ccineud-codec-macros] -.->|编译期| common
    core --> main
    lib[ccineud-lib] --> client
    lib --> main
    resources[ccineud-resources] --> common
    util --> resources
    common[ccineud-common] --> main
    common --> client
    common --> util
    main <-.->|通信| client
```
除了`ccineud-lib`以外的crate要做到平台无关。

`Workspace`（打开的文档与每个文档的 `World`）定义在 `ccineud-common`，main 持有权威副本；client 不再有 workspace 类型，每个打开的文档是 `TabHost<GamePage>` 中的一个 `GameScreen`，它的 `World` 与 `DocumentIds` 就是该文档的镜像。一次 `WorkspaceCommand::DocumentRequest` 携带一组 `WorldUpdateRequest`，按顺序应用；第一条失败即停止，已应用的前缀保留并广播，不是事务化整组回滚；回复中的 `CreatedObject` 用请求下标回填新建对象身份，部分成功时回复 `PartiallyApplied`。不采用每次编辑克隆 `World`+`DocumentIds` 的预演方案（大文档 O(n)），也不采用逆操作回滚（net 合并、地形、身份与 core 装配都要可逆）；事务化留到持久化数据结构方案。`Workspace<E>` 的 `E` 是各端私有的文档额外数据，不参与同步；同步与比较的只有每个文档的 `SharedDocumentPart`。`docs` 是 `Vec<(DocId, Document<E>)>`，顺序即标签页/创建顺序。main 持有权威副本，client 持有镜像：连接后 main 用 `NewDocument` 逐个引入已打开的文档，随后用 `DocumentUpdate` 发送重放或增量，关闭用 `CloseDocument`；client 按序应用。`DocId` 与所有 `ObjId<T>` 都由 main 分配且不复用，客户端只发请求（`WorkspaceCommand`/`WorldUpdateRequest`），不携带新对象身份；每个请求带客户端分配的 `RequestId`，服务端只回一条 `Applied`/`PartiallyApplied`/`Rejected` 结果；编辑回复只额外携带新建对象的身份，不携带世界状态。对象工作区包含完整的电路对象（`Net`/`Element`/`Line`），线路只额外保存显示意图 `merge_anchor`，对象在消息里用 `ObjId<T>` 寻址；`ObjIdMap`/`DocumentIds` 是每端文档运行时内的会话级翻译表，不放进 `World`、不进存档、不随消息发送，负责把 `ObjId` 解析成本地 `Id<T>` 槽位句柄；本地槽位只在单个副本内有效，旧身份在对象被删除后解析失败并被拒绝，而不会静默改到复用了槽位的新对象。地形与仿真运行状态（阶段、仿真时间、起始时刻、每 tick 步数）都是 `World` 的一部分：地图没有边界，但每个文档只保存有限个有限大小的矩形区域，区域外无地形；两者随文档全量镜像，tile/区域编辑与运行状态变化都走普通 `DocumentUpdate`。仿真的每帧结果不属于世界模型，仍作为独立的帧消息发送。

### wasm 平台层与 WebGL2-first

web 端不再等待 `modules/lib`：`modules/wasm` 直接以 `ccineud-client` 的 `ClientHost`/`RenderApi` 为宿主缝，`ccineud-front` 在主线程运行 `Client`，`ccineud-server` 作为第二个 wasm 实例在 worker 中运行 `Game`，两者只交换协议字节流。本仓库不引入 wasm-bindgen 或 npm 依赖，Rust 用 `#[link(wasm_import_module = "env")] extern "C"` 声明导入，JS 用 `WebAssembly.instantiate` 的 `env` 对象提供；所有 WebGL 状态、图元装配、文本 quad 与矩阵上传都在 Rust/wasm 内完成，JS 只做参数转接和同步读取内存；矩阵乘法、齐次除法与裁剪由顶点着色器和 GL 完成。

`ElementOp` 带 `Send` 约束，使 `Game`/`Server` 可放进 worker 的静态槽；其他 main 类型保持平台无关。

平台层选择 WebGL2-first，而不是“Canvas2D 先跑通”：`RenderApi` 以 `Mat4`、齐次坐标和 clip 空间为中心，WebGL2 顶点着色器能直接消费这些顶点；Canvas2D 没有顶点着色器，后端反而要在 JS 或 Rust 里重做透视除法、深度、三角形装配和状态缓存，而三维地图最终仍需要 WebGL2。Canvas2D 只保留为字形光栅器：WebGL 没有字体光栅器，JS 把单行文字画成白色 RGBA 位图，wasm 创建纹理、构造 quad、着色并只采样 alpha；UI 的矩形、线条和文字四边形仍全部由 wasm 的 WebGL 渲染器绘制。这与“Canvas2D 先跑通”不矛盾：没有把 UI 绘制交给 Canvas2D，只是把字体度量与光栅留在平台层。

web 平台层已接通 resize、指针移动/按下/抬起/离开、滚轮、时钟与 worker 连接；页面加载后自动握手并收到内容目录，新建、保存、打开与运行/暂停走同一条字节流。worker 以 10 ms 定时器调用 `Game::main_loop`，文件 I/O 经 `FsApi`/`FsEvent` 映射到 OPFS，单个连接固定使用 id `0`。键盘/IME 仍未接通；完整的 ABI、导入表、构建/验证方式与限制见 `doc/ccineud-wasm.md`。

### 地形区域
地图仍然没有边界，但地形不再是无限生成或按相机窗口加载的：每个文档的 `World` 只含有限个有限大小的矩形区域，区域之外没有地形，渲染为空，元件/线路仍可放在任意位置。

- `ccineud-common` 的 `World` 含完整电路对象（`Net`/`Element`/`Line`，其中 `Line::merge_anchor` 只是单线图显示意图）、它唯一拥有的 `BehaviorPack`、`terrain: Terrain` 与 `sim: SimState`，两侧全量镜像。`Terrain` 由 `tile_size_m` 与 `BTreeMap<TilePos, TerrainRegion>` 组成；key 是区域 `origin`，每个区域保存 `origin`、`size` 与调色板压缩的 tile 容器，cell 采用 x-major 顺序。
- 区域可运行时增删，但不能重叠；改尺寸等于 remove + add。`Terrain` 只负责几何和 cell 存储，tile 状态是否属于 `TileRegistry` 由 `World` 用它不可变的 `BehaviorPack` 校验。
- `MapPreset` 用紧凑的 `MapRegion`（`origin`/`size`/`TileSource`）描述新文档的有限区域；`World::apply_preset` 在创建文档时一次性生成 `Terrain`，运行期和存档只保存 cell。
- `Document::shared` 携带 `World`（含地形与仿真状态）与标签页元数据，不携带独立的地形/仿真元数据。`NewDocument` 携带完整的当前 `Terrain` 与 `SimState`；之后 tile 编辑走 `WorldUpdate::SetTiles`，区域增删走 `WorldUpdate::NewTerrainRegion` / `TerrainRegionRemoved`，运行状态变化走 `DocumentDelta::Sim`，与对象编辑走同一条 `DocumentUpdate` 流。
- 区域外 tile 编辑被拒绝；元件放置不受地形限制。身份不复用，过期更新解析失败即被拒绝；副本分叉视为 bug，不再用哈希检测。
- main 不再有服务端区块地图、区块加载票、区块存储或按相机窗口的地形流；host 也不再有区块读写请求。地形随 `World` 存档，没有服务端完整地形/换页问题。

### 首版框架边界
首版明确不实现的功能集中记录在 `doc/todo.md`：站址/站框/线路端子/台区子框、撤销/重做、地形高程与逐格地图、场景预设/开局设施、帧统计与历史曲线、游戏级告警、表达式输出列、最近文件/打开进度、负荷水平与日曲线求值。代码框架中不保留这些功能的空壳协议；单线图坐标只保存在 `Element::schematic`，线路走线不再是权威数据而由客户端按世界与资源包派生，线路直接连接元件端口。首版帧不做表达式输出列，只报告仿真时间、参考角频率与每个元件与线路端子的电压、电流（`Frame.omega` 是核心 `StateInfo::omega`，rad/s）：每个端子固定 6 个值 `[u_dc, u_ac_re, u_ac_im, i_dc, i_ac_re, i_ac_im]`，`FrameColumn.terminal_count` 给出端子数。帧不携带步长、积分格式与逐对象严重度；逐对象着色与告警走独立的 `Diagnostics` 消息（它带 `target` 与 `severity`）。

### 时钟与仿真
`ccineud-main` 的 `Game::main_loop` 是唯一的循环入口：它把宿主事件与 `FsEvent` 按各自队列暂存，只有当批次里的 `HostEvent::Clock` 使下一个 tick 到期时才推进一个逻辑 tick，并把暂存的两类事件一起交给该 tick、随后清空；没有时钟通知、或通知早于 `1000 / target_tps` 毫秒的循环迭代不做任何事，文件完成事件本身也不会触发 tick。tick 内 workspace 先处理断线，再处理文件完成；连接层只读宿主事件，文件请求通过 `FsApi` 发布。`TickRateManager` 同时保存目标 tps、已完成的 tick 数、上一个 tick 的墙钟时刻、本次 tick 的墙钟 delta 与下一次 tick 的调度时刻：首个通知立即 tick，之后按周期到期，余数顺延，一次通知最多推进一个 tick（挂起恢复不追帧），所以宿主通知频率应不低于目标 tps。运行中的文档每个逻辑 tick 固定推进 `SimState::steps_per_tick` 个标称步，标称步长 `dt = 1 / (target_tps * steps_per_tick)`；目标仿真时间是 `1 / target_tps` 秒。核心不持有绝对时间：每个标称步调用一次 `WorldCircuit::advance(dt)`，由 circuit 自己完成两件事——不收敛时按 `dt/2, dt/3 …` 细分（重试总次数上限为 `Settings::max_dt_attempts`），以及数值/结构级提交后的隐式欧拉窗口（长度 `Settings::transient_window_s`，窗口内用 `Scheme::ImplicitEuler`，按已接受的仿真时间递减，到期回梯形）。成功才把 `dt` 累加进 `SimState.time`；失败时 `AdvanceError` 带回已接受的 `advanced` 时间，文档先把这段时间记入 `SimState.time` 再 fault。暂停时的 `Step { seconds }` 把剩余时间留在 main 私有的 `pending_sim_time`，可跨 tick，`CancelStep` 清空。核心 `Config`（容差、`h_mode`、频率更新间隔、初值方案等）、步进策略与窗口都由文档的 `WorldCircuit` 持有；`Settings` 在新建文档时提供初始 `Config` 与 `StepControl`，打开文档时只提供 `StepControl`（`transient_window_s`、`max_dt_attempts`），都不随文档保存。core 的错误按入口分级：装配/提交是 `CompileError`，推进是 `RunError`（在 main 侧包装为 `AdvanceError`），还原是 `RestoreError`；非法配置、编辑门禁与 `dt` 由 main 先行保证，违反即 panic。新建 `WorldCircuit` 时 `Config::init` 为空、行为包尚不能声明初始值，所以新文档一律从默认状态开始。

### 接地、参考节点与输出
接地与参考节点是两回事：`ElementPrimitive::Ground` 表示一个接地点，main 为它生成一只两端口接地电阻，一端接被接地 internal net 的节点，另一端接全电路共享的 earth 节点；earth 节点是唯一的 preferred reference，但接地点本身的电压和电流是真实的电气量。earth 只存在于 main 的 `WorldCircuit`，不进入共享世界、不落盘、不走协议；没有接地支路时 `earth = None`，由 core 自行选择每个岛的参考。`ElementBinds::ground` / `LineBinds::ground` 保存这些接地电阻，线路的 `LineBinds::branches` 还包含两端的并联电容网络。

帧的逐端子值由 `WorldCircuit::outputs(&World, &mut Vec<OutputColumn>)` 现算，不保存反查表：遍历世界元件，按定义顺序同时走电气 primitive 与 `Ground` primitive；从 `Layout` 取节点电压和组电流区间，回流端电流取同组其余端子之和的相反数；端子按其节点归到外部端口。Ground 不跳过，接地电阻不单独成列，但它的端子电流计入同节点的外部端口。线路端点列 = 串联支路与并联电容非参考端的电流之和；参考节点上的接地电阻只参与读取与诊断。帧同时携带核心的参考角频率 `StateInfo::omega`。

### 单线图坐标、线路路线与线路参数
`Element::schematic` 必填：元件必有单线图坐标。`Line` 不再保存单线图走线，`Line::schematic`、`NewLine.schematic`、`LineSchematic` 与 `SetLineSchematic` 已从世界模型和协议中删除；`Line::merge_anchor` 保存用户对单线图合并的显示意图，不包含合并成员。走线完全由客户端布局按权威世界、`Element::schematic`、`Line::waypoints`、资源包单线图模型及派生的合并视图生成，合并后的显示线段（同一对端口组的多条线路折叠为一个约束）和未合并线路各对应一条非退化正交折线，端口锚点与元件到线路的连接段也由同一份派生布局给出，不进存档、不随协议传输，也不可手工编辑。`Line::waypoints` 仍是世界模型的一部分，继续约束走线必须先经过哪些元件挂点。合并闭包、可折叠性、端口组的有效合并状态和显示线段全部由客户端 `MergeView` 根据世界、`merge_anchor` 与资源包派生；服务端不解释合并，只保存、校验身份并同步一次请求给出的全部锚点修改。

线路定义的所有电气特性都是总量：`resistance`（ohm）、`l`（henry）、`shunt_capacitance`（farad）、`grounding_resistance`（ohm）。表达式可通过 `ParamSource::LineLength` 读取线路长度（米），自行返回 `length * l0` 或常数；main 不再乘长度，也不存在每公里量。

### 存档与传输
文档文件布局：16 字节 magic、版本 7、行为包稳定键、以当前行为包作为稳定键上下文编码的 `WorldData`（地形、仿真状态与对象 arena）、标签页元数据（title/path/dirty）与 `WorldCircuit::save`（核心 `Config` 与 `State`）。存档不写行为包字节、行为包 `content_hash` 或 `Settings`；打开时按包键取当前行为包，先解码 `WorldData` 并做内容检查，缺包与内容不兼容在这里分类，核心 `Config`/`State` 由 `WorldCircuit::load` 读取，配置非法或核心状态不匹配分别报错。`WorldCircuit::new` 复用 `new_net`/`new_element`/`new_line`/`commit` 建 circuit，`load` 复用同一路径后用 `Circuit::from_netlist_and_state` 安装状态。打开文档时 `status = Paused`、`sim.time` 取存档中 main 侧记录的值（core 不持绝对时间）、`frame_requested = true`（首帧）。`Settings` 是 `Game` 级设置，未来单独保存全局设置；`WorldCircuit` 的步进策略（`transient_window_s`、`max_dt_attempts`）也从这里取，不随文档保存。

文档文件 I/O 不是独立成员：common 的 `fs` 模块只声明 `FsApi`/`FsEvent`/`FsError`/`FileRequestId` 的异步请求与完成契约，不含实现；需要文件系统的成员在自己的 tick 里把请求排到共享的 `FileIoManager`，由它分配请求号并暂存请求，全部成员 tick 完成后组合根统一 `publish` 给 `FsApi`。成员各自保存自己在途请求表，`FsEvent` 随下一批事件转发到成员 tick，由发起方按 id 直接处理；`FsEvent` 不会单独触发 tick。`Host` 只保留 `send` 与 `close_connection`，`HostEvent` 只保留连接与时钟事件。连接层把 `OpenDocument`/`Save`/`ListSaves` 翻译成 `FileIntent`，不接触存档编解码。打开、保存、列表和存档命名都由 `ServerWorkspace` 发起和处理。

无路径文档的 `Save { path: None }` 由 main 命名：`ServerWorkspace` 先 `list_files("saves")`，以清洗后的标题生成 `saves/<标题>.ce`、`saves/<标题>-2.ce`… 候选，跳过已列出与被在途命名保留的路径，再用 `file_exists` 确认；同一文档的并发保存共用一次命名，不同文档的候选路径通过保留集合避让。路径只在写入成功后随 `Meta` 提交到文档，写入失败时文档仍无路径并可重试。`ListSaves` 由服务端列举 `saves/` 下直接 `.ce` 文件，补上 `saves/` 前缀、按路径排序后以 `SaveList` 回复；打开失败不影响工作区并可通过重新列举刷新欢迎页。

会话大小上限由 `PacketLimits { max_packet_bytes, max_outbox_bytes }` 配置，`0` 表示无限制；`Splitter`/`ChannelBuffer`/`ConnectionManager` 都读它，平台层（`ccineud-lib`）负责按内存预算设置，代码里没有硬编码上限。

### 内容、行为包与资源包

游戏引擎不硬编码元件、地块、建筑与符号的种类：`ccineud-main` 只认识对象角色、原语与行为包，`ccineud-client` 只消费行为包与自己的资源包。行为包（`BehaviorPack`）包含 tag、tiles（`defs` 为唯一存储字段，`tiles` 派生）、map_preset、default_preset、element_def、line_def，不再有包内 `schema`；它由各类型的手写加载方法从 `ccineud-common` 的节点游标构造，加载方法接收真正用到的注册表与表达式参数，并与二进制 `Decode` 共用类型的共享收尾。清单层只读取 `format`/`name` 等元数据（行为清单 `format` 为 1，可由 `@file:` 提供），把排除元数据后的记录交给 `BehaviorPack::load`。YAML 中的普通字符串由目标字段决定是普通字符串、`RegistryKey<T>` 还是 `RegistryId<T>`：跨包与显示信息引用保留稳定的 `RegistryKey` 文本，同一包内的引用解析成 `RegistryId`；不存在 `@key:` 前缀。`content_hash` 是派生字段，由 `SemanticHash` 从值重算且不写入任何格式。`Game` 在启动时通过持有宿主 ZIP 字节的 `PackProvider` 的 `ContentProvider::load()` 取得**行为包列表**（每个包有稳定名字与一份 `BehaviorPack`），逐包做跨表校验与语义哈希校验；新建文档按包名选包并克隆该行为包，每个 `World` 仍是它那份行为包的唯一权威。打开存档按存档中的稳定包键从当前内容注册表取当前行为包、复制进 `World`，再用该包作为稳定键上下文解码 `WorldData`，存档不携带行为包字节或哈希。调用 provider 即（重）加载列表：成功才替换，已打开文档保留自己的行为包，并向就绪会话重发 `ContentCatalog`；客户端先选包，再用 `ListPresets` 查询该包的地形预设（名称是资源包稳定键），最后以稳定 key 请求 `NewDocument`。

资源包（`ResourcePack`）是客户端全局持有的渲染资源集合，不依赖任何行为包，清单 `format` 为 4，只保留 `l10n`、`element_meta`、`one_line_model`、`model` 四张表。单线图模型和三维模型分别直接持有 `SymbolShape`/`ModelGeometry`（以及端口、标签、参数或端子/挂点锚点）；模型表条目可以是匹配的 `Svg`/`Glb` 文件节点，也可以是同样字段布局的 YAML 记录，两者经类型共享收尾得到相同值，模型键是文件名去掉最后一个扩展名后的 stem。资源层只把 `.svg`/`.glb` 解析为携带完整语法的节点，模型参数、端口、标签、marker 等游戏元数据由 `ccineud-common` 的转换函数解析；模型转换结果不缓存，同一文件的语法解析结果随节点共享。`element_meta` 通过可省略的 `one_line_model`/`model` 稳定键把元件绑定到模型，l10n 槽位与模型引用、模型结构在资源包共享收尾中检查，错误带条目键、字段位置和引用链；参数/端口/挂点兼容性不在加载时检查。模型表达式在加载时按模型自己的参数声明编译一次，模型文件不写元件键或名称。

客户端为每个打开的文档持有一份从该文档行为包与当前资源包构造的 `ResourceBindings`（不进全局 `Resources`、`World`、存档或协议）：它按元件稳定键解析 `element_meta` 的模型引用，检查端口/挂点结构和模型参数的名称/类型匹配，并保存“模型参数下标 → 元件参数下标”的 `Vec<u32>` 映射以及元件级资源错误。资源包整体替换、文档创建都会重新建立绑定。单线图模型不再有整 SVG 变体：SVG 中的端口组/合并组和主端口决定显示，端口组已合并时组内端口统一解析到主端口锚点，非主端口元素的绘制由模型绘制流中的 `BrIf { condition, target }` 条件跳转跳过，资源层只检查前向跳转和路径边界，common 检查 `condition` 落在端口组范围内；标签等模型表达式仍可使用 `merged(group)`，求值时读取所属元件实例当前屏幕合并状态（预览为未合并）。模型标签表达式不再按元件重新编译。客户端渲染和命中通过 `ResourceBindings` 保存的模型槽位取绘制、几何与端口定义，缺失模型或绑定不合法时沿用占位与错误报告。资源包仍不属于任何 `World`，不进入存档或服务端协议。

行为包的构造与校验是确定性的：元件定义按稳定键排序、派生字段不进入编码、浮点按语义哈希的规范表示，同一份内容两次构造得到同一哈希；`content_hash` 是值的纯函数，不写入任何格式。存档直接编码 `WorldData`，以当前行为包作为稳定键上下文，不携带行为包字节或哈希；行为包二进制值为协议临时数据与存档共用同一套 `Decode`/`Encode`，并使用包私有的局部包装上下文转发外层引用表示、不复制表。资源包不参与该哈希，也不参与存档。

`ccineud-main`不直接调用`ccineud-lib`中的渲染、用户输入、声音控制，这部分通过通信实现，只调用存档和主消息循环。`ccineud-client`类似于 B/S 架构中的前端，`ccineud-main` 类似于后端。client 决定标签页、起始页、对话框与主视图的具体呈现，main 决定文档/文件生命周期、世界与仿真行为。

对于wasm，typescript只实现基本的游戏启动，和为`ccineud-lib`提供绑定函数（如canvas渲染/webgl/webgpu）。

计算核心`ccineud-core`的架构见该 crate 的 rustdoc（`cargo doc -p ccineud-core`，入口 `modules/core/src/lib.rs`）：core不含I/O、渲染与平台依赖，只接受网表与编辑、推进时间，产出布局、运行状态与诊断；线性网络与非线性器件分属两层，靠界面方程精确联立。
