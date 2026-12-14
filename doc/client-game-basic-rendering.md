# 客户端游戏基础渲染实施计划

> 状态：计划，尚未实施。
>
> 范围：新建文档、固定正交 3D 地图、单线图、视图拖动与缩放、元件/导线列表、放置元件、选线后导线放置模式。目标是让 `ccineud-client` 首次拥有一条可玩的「新建 → 看 → 放 → 选线 → 点端子/waypoint → 接」链路。
>
> 术语：「导线」对应当前数据模型的 `LineDef`（导线类型）与 `Line`（已放置的导线实例）。

## 现状与缺口

客户端目前只有欢迎页、标签宿主和游戏面板骨架，游戏视图、文档镜像和编辑动作都还是框架：

| 位置 | 现状 | 本轮要补的缺口 |
|:--|:--|:--|
| `Client::main_loop` | 一旦收到文档消息就调用 `on_failure` 并跳出消息循环（本帧仍会跑完） | 把文档消息交给 `Shell::on_server_message` |
| `workspace::apply_world_update` | `todo!()` | 实现 `WorldUpdate` 的对象镜像 |
| `shell::GameScreenData` | 每文档的 `World`、`DocumentIds`、帧/诊断、`ViewState`、palette 和元数据已收进纯数据类型；`Shell::on_server_message` 已能创建、更新和关闭页面，`DocumentUpdate::World` 仍落到 `apply_world_update` 的 `todo!()` | 实现 `apply_world_update`，由 `GameScreenData::apply_delta` 维护其余增量 |
| `view::ViewCamera` | `new`/`Default` 已返回原点、缩放 1；其余方法 `todo!()` | 相机矩阵构造、基于矩阵逆的反投影、平移、缩放、fit |
| `view::map` | 全部 `todo!()` | 地形、元件 3D 模型、导线、端口、标签的绘制 |
| `view::schematic` | 全部 `todo!()` | 单线图符号、导线、连接段、节点、标签的绘制 |
| `view::hit` | `todo!()` | 两个视图的屏幕空间命中 |
| `view::ViewState::input` | `todo!()` | 平移、缩放、选择、放置、选线后的导线放置模式点击状态机 |
| `shell` | 欢迎页、标签宿主、游戏面板、对话框枚举、工具栏/建造面板/状态栏/日志和元件 palette 已有控件形状；新建/打开/另存为表单的 handler 与 `Shell::frame` 的对话框应用仍是占位；`Dialog` 容器与 `TextInput`/`Select` 控件仍是 `todo!()` | `Dialog` 实现、新建表单改成两个 `Columns<Button>`、导线列表、视图输入路由、`ViewAction` 转换、`PresetList` 的 pack/error 处理与 `CommandResult` 的 pending 清理 |
| `Resources` | 只包装 `ResourcePack`，wasm 注入的是空包 | 提供内置资源包，至少覆盖当前四个元件和一种导线的显示 |
| `wasm`/`web` | 只有指针移动、按下、抬起和离开 | 增加滚轮，供视图以光标为中心缩放 |

当前行为包只有母线、断路器、负荷、同步发电机，导线类型只有 `line.overhead`。客户端不应硬编码这些种类：元件调色板从活动文档的 `BehaviorPack::element_def` 派生，导线列表从 `BehaviorPack::line_def` 派生；资源按定义的稳定键绑定，资源缺失时用占位图形和稳定键兜底。这样内容包扩充时不需要改渲染代码。

## 范围

### 本轮包含

- 欢迎页「新建文档」：选择内容包与地形预设，发送 `NewDocument`，成功后自动打开游戏标签。
- 文档镜像：应用 `NewDocument`、`DocumentUpdate`、`CloseDocument`、`Frame`、`Diagnostics`；标签、视图和调色板随镜像同步。
- 固定正交 3D 地图：地形、元件模型、导线路径、端口、标签、选中/悬停覆盖。
- 单线图：符号显示列表回放、导线路径、元件端口到导线端点的连接段、节点圆点、标签、选中/悬停覆盖。
- 两个视图的相机：平移、以光标为中心缩放、适应内容；地图固定 45° 方位/约 30° 俯角，单线图俯视。
- 视图裁剪：`ViewPane` 发布自己的矩形，相机与 `screen_transform` 都以该矩形为视口；超出视口的图元映射到裁剪空间之外，由 GL 的正常裁剪去掉。
- 元件与导线列表：按活动文档的行为包列出全部 `ElementDef` 与 `LineDef`，名称来自资源包，缺失时退回稳定键。
- 放置元件：在任一视图点击地面放置；同时生成地图 `Transform` 与单线图 `SchematicPlacement`。
- 接线：先选择一种导线类型进入导线放置模式，点第一个元件端口，再点零个或多个 waypoint，最后点第二个元件端口，通过 `NewLine` 新建一条 `Line`；放置模式是持久编辑模式，可以退出。两个视图都显示这条导线。

### 本轮不包含

- 站址、站框、线路端子、台区子框、地图/单线图双坐标容器（见 `doc/todo.md`）。
- 地图上的自由 waypoint。当前 `Line::waypoints` 只能引用元件 waypoint 槽位，而现有内容 `waypoint_count = 0`；本轮地图放置模式只支持「第一个端子 → 第二个端子」的零 waypoint 直连。单线图的自由折点走 `Line::schematic`，不受这个限制。
- 元件移动、旋转、删除、复制、框选、撤销/重做。
- 参数检查器、保存/另存为、打开文件、文件列表、标签订单、未保存确认。
- 仿真控制、电压着色、潮流箭头、负载率、告警规则、帧统计。
- 地形 LOD、对象裁剪、空间索引、悬链线、杆塔、阴影、光照、纹理。
- 地图上的元件模型可编辑布置；本轮只按 `Transform` 绘制。
- 已放置导线的折点编辑（`SetLineSchematic`）：本轮只在创建 `Line` 时一次性给出 `Line::schematic`。

### 计划假设

- 新建文档标题由 main 派生（`name: None`），本轮不做标题输入框。
- 新文档对话框用两个 `Columns<Button>` 选择内容包与预设，不引入其他表单控件；现有表单里的 `TextInput`/`Select` 是 `todo!()`，本轮把它们从表单字段里去掉。
- 本轮不补保存/另存为：`save` 与 `save_as` 按钮在 `sync` 中保持禁用，也不打开保存/另存为对话框。
- 地图模型由客户端内置资源包提供程序化占位美术；不引入外部资源格式或美术管线。
- 导线类型来自活动文档的 `BehaviorPack::line_def`；当前只有一个 `line.overhead`，但 UI 必须按列表呈现，不能硬编码为单一选项。
- 接线前必须先选中一种导线；未选中导线时点击端口不产生 `NewLine` 请求，只提示先选导线。
- 建造面板的「导线列表」是可选择的导线类型列表；已放置的 `Line` 在视图中选中。若后续需要「已放置导线」对象列表，放在检查器/侧栏，不与类型选择混在一起。
- 接线是一串单击：点击导线列表进入 `Tool::PlaceWire { wire }`，之后所有落点都是单击；指针移动只更新预览。完成一条导线后仍留在放置模式，可继续下一条。
- 退出放置模式用右键或建造栏的「选择」按钮；如果后续接入键盘通道，`Esc` 复用同一退出路径。本轮不为此新增键盘 ABI。
- waypoint 的承载：单线图的 waypoint 是 `Line::schematic` 的折点，客户端在 `NewLine.schematic` 中发送完整路线；地图的 waypoint 只能来自元件 `waypoint_count` 槽位，当前内容没有，所以地图先做零 waypoint 直连。

## 总体方案

### 模块边界

保持 `workspace`/`shell`/`view` 的分层，不新增 crate，也不把渲染逻辑塞进协议或世界模型：

| 模块 | 职责 |
|:--|:--|
| `workspace.rs` | 只做镜像：把权威 `WorldUpdate` 变成某个 `GameScreenData` 的 `world`/`ids` 的结构更新；不画图、不处理输入、不分配身份 |
| `shell.rs` 的 `GameScreenData` | 每文档的纯数据：`World`、身份表、最后一帧、诊断、视图状态、标题/路径/脏标记、元件 palette、`DocId`；不包含任何控件 |
| `shell.rs` 的 `GameScreen` | 每文档的控件树；字段级 `event_ctx` 把事件映射成 `GameEventContext`（`ShellState` + `GameScreenData`），`render_ctx` 把 `&self.data` 作为页渲染上下文，`render_bound` 要求渲染器实现 `ViewRenderer` |
| `view/mod.rs` | 相机、视图状态、手势输入、`ViewDocument`、`ViewPane`、`ViewRenderer`、`ViewApi`、`ViewAction`；几何走 `RenderApi`，文本只走 `Painter::text` |
| `view/map.rs` | 地图的固定基、地形/模型/导线/端口绘制 |
| `view/schematic.rs` | 单线图的固定基、符号回放、导线/连接段/节点绘制 |
| `view/hit.rs` | 两个视图的屏幕空间拾取和包围盒 |
| `gfx.rs` | `Vec4`/`Mat4`、`RenderApi`、`screen_transform`、`HostPainter`、`ViewApi`（`RenderApi + Painter` 的组合 trait）与宿主专用文本图元 `TextApi`；`RenderApi` 只保留形状、矩阵与深度，删除 `draw_text`；视图通过 `HostPainter::view_target` 取得 `ViewApi` 与资源 |
| `resources.rs` | 资源包查询与内置资源包；视图只通过这里取名称、符号、模型（几何解析还要只读的 `ResourcePack` 访问） |
| `modules/ui/src/container.rs` | `Dialog<T>`：标题条、内容矩形、背景、命中与点击/输入转发；本轮唯一的对话框容器 |
| `shell.rs` | 标签宿主 `TabHost<GamePage>`、面板、对话框、请求队列、`event_ctx`/`render_ctx` 映射、输入路由、`ViewAction` 到协议请求的转换 |

视图不直接发协议请求，也不改文档；它通过 `ViewDocument` 只读借用 `world`/`ids`/`frame`/`diagnostics`，只产生 `ViewAction`。shell 负责把本地 `Id<T>` 翻译成 `ObjId<T>`，再构造 `WorldUpdateRequest`。这样文档镜像、视图和协议三者仍然可以分别测试。

### 每帧流水线

1. `Client::main_loop` 处理 `ClientEvent` 中的连接、尺寸和时钟。
2. `Session::on_events` 解码消息。
3. 每条消息交给 `Shell::on_server_message`：文档消息增删或更新对应 `GameScreen` 页面，其余消息更新会话级状态。
4. `host.begin_frame`。
5. `Shell::frame` 把本帧输入累积进 `InputState`，应用上一帧排队的对话框请求，再调用 `TabHost::begin_frame` 应用上一帧排队的标签点击。
6. `sync_pages` 把每个 `GameScreenData` 推到控件（palette 文案、工具栏/建造面板 enabled、状态栏 path、日志行），只在变化时改写标签标题与关闭态。
7. measure/layout 计算窗口、标签条、活动页、左右面板、视图矩形；非活动页不参与布局。
8. 发送 `on_server_message` 期间排队的请求。
9. 先走控件输入（`TabHost` 把标签条以外的点击转发给活动页，页内控件各自做命中），再把视图矩形内的输入交给活动文档的 `ViewState::input`；后者返回 `ViewAction`。
10. 处理标签关闭请求，再把控件和视图排队的请求转换成协议请求并发送；失败进入只读。
11. 渲染控件树；每个 `GameScreen` 用 `render_ctx = ctx => &self.data` 把纯数据 `GameScreenData` 直接作为页的渲染上下文，`ViewPane` 在该上下文下通过 `ViewRenderer` 把页内视图内联绘制。
12. `host.end_frame`，刷新 session outbox。

输入路由要显式区分控件和视图。shell 在控件输入之后，用 `TabHost::active()` 取活动页的 `DocId`，再 `game_mut(doc)` 取对应 `GameScreen`，把 `middle.view.rect` 内的输入批量交给 `data.view.input(...)`；弹窗打开或文档只读时只允许相机操作，不产生编辑动作。

视图裁剪由 pane 视口变换完成：`ViewPane` 把自己经 layout 得到的矩形交给 `ViewRenderer::draw_view`，视图用这个矩形构造 `view_projection(rect, basis, near, far)`。矩形内的世界点落在裁剪空间 `[-1, 1]`，矩形外的点自然落到裁剪空间外，由 GL 的裁剪阶段去掉，因此不会盖住侧栏、工具栏和标签栏。视图内部所有投影和命中都使用同一个 pane 矩形。标签锚点投影成屏幕坐标后统一用 `Painter::text` 画：它在内部切到屏幕矩阵、关闭深度测试，字号按逻辑像素解释，所以文本必须在几何之后画，画完不要再画几何。`HostPainter` 在视图改变矩阵/深度状态后，下一次控件绘制时恢复屏幕矩阵并关闭深度测试，因此多个页面、多个 `TabHost` 同帧渲染互不影响。

## 文档镜像与新建文档

### `workspace::apply_world_update` 与文档消息

`apply_world_update` 实现为逐 `WorldUpdate` 的结构更新，作用于一个 `GameScreenData` 的 `world`/`ids`，失败就返回 `ApplyError`，由 `Client` 进入只读并停止本帧。文档级消息由 `Shell::on_server_message` 路由到对应页面，`DocumentUpdate` 先进入 `GameScreenData::apply_delta`：

| 消息 | 处理 |
|:--|:--|
| `NewDocument` | 拒绝重复 `DocId`；用消息里的 `BehaviorPack` 建 `World::new`，安装 `terrain` 与 `sim`，用 `GameScreenData::new` 建数据、`GameScreen::new` 建页面并 `TabHost::push` + `activate` |
| `DocumentUpdate::World` | 调用 `workspace::apply_world_update(&mut data.world, &mut data.ids, update)` |
| `DocumentUpdate::Meta` | 更新 `data.title`、`data.path`、`data.dirty` |
| `DocumentUpdate::Sim` | 替换 `data.world.data.sim` |
| `CloseDocument` | `TabHost::remove` 对应页面；活动页回退由 `TabHost` 负责 |
| `Frame` | `data.frame = Some(*frame)` |
| `Diagnostics` | `data.diagnostics = list` |

会话级消息在同一处处理：`ContentCatalog` 替换 `state.catalog`（非空时新建按钮才可用）；`PresetList` 只接受 `pack` 与当前选择一致的列表，`error` 非空时打开消息对话框；`CommandResult` 按 `RequestId` 查出 `PendingKind` 并清除，`Rejected`/`PartiallyApplied` 打开消息对话框。其余消息保持现有兜底。

`WorldUpdate` 的镜像不能复用 main 的 `apply_step`（它同时更新 core、绑定和广播，且是私有实现），但必须调用同一组 `World` 方法，按相同顺序做「解析身份 → 改世界 → 绑定/解绑身份」。`GameScreenData` 把 `world` 和 `ids` 放在同一结构里，解析本地句柄时先取出 `Id<T>`，再把两个字段分别借用，不要构造同时持有 `&mut ids` 与 `&world` 的临时结构。

`ApplyError` 已有的 `DuplicateDocument`、`UnknownDocument`、`UnknownObject`、`StaleIdentity`、`World`、`Terrain`、`Invariant` 足够覆盖本轮；不新增错误类型。对象身份一律通过 `DocumentIds` 解析，禁止把本地槽位写进消息。

### 新建文档流程

1. 欢迎页「新建文档」按钮只在 `read_only == false` 且 `ContentCatalog` 非空时可用。
2. 点击后 shell 把 `DialogRequest::NewDocument` 应用到 `AppUi.modal` 打开新建对话框：表单由两个 `Columns<Button>`（内容包、预设）和确认/取消组成，打开时按 `catalog` 生成包按钮，默认选中第一个包，若它有 `default_preset` 就预选对应预设，并发送该包的 `ListPresets`；标题条、背景与命中由 `modules/ui` 的 `Dialog<T>` 提供。
3. `PresetList` 到达后，只有 `pack` 名称与当前选择一致才更新预设列表；`error` 非空时显示消息对话框，不关闭新建对话框。
4. `sync` 把 `catalog`/`presets` 的文案与当前选择推进两个按钮列（预设文案按本地化键解析，缺失时退回稳定键），当前项用标题前缀或 highlighted 状态区分；确认按钮在包、预设都选定后可用。对话框不包含名称输入框（`name: None`），表单字段里不再有 `TextInput`/`Select`。
5. 确认时发送 `WorkspaceCommand::NewDocument { name: None, pack, preset: Some(选中的预设键) }`，并登记 `PendingKind::NewDocument`。
6. 收到权威 `NewDocument` 后，`Shell::on_server_message` 用 `GameScreenData::new` 建数据（`World`、`ViewState`、元件 palette、`DocId`），再用 `GameScreen::new` 建控件树并 `TabHost::push` 入标签、`activate`；导线列表也在数据就位后按行为包生成。`CommandResult::Applied` 只用于清除 pending 和错误提示，不作为文档已经存在的依据。
7. 关闭控件只写 `TabHost` 的关闭请求；shell 取走后发送 `CloseDocument`。权威 `CloseDocument` 到达后 `TabHost::remove` 移除页面，活动页回退到同位置的下一个、否则前一个；欢迎标签始终存在，所以最坏回到欢迎页。

复用 `PendingKind::ListPresets`，并在 shell 状态里额外记住当前选择的 `pack`，以便丢弃过期的 `PresetList`；`ShellState.commands` 的元素是 `(PendingKind, Request)`，`send_commands` 在 `session.issue` 成功拿到 `RequestId` 后登记 `(RequestId, PendingKind)`。`CommandResult` 的 `Applied`/`PartiallyApplied`/`Rejected` 统一清 pending，失败时打开 `MessageDialog`。`Shell::frame` 本轮只应用 `DialogRequest::NewDocument` 与 `Close`，`Open`/`SaveAs` 不打开。`Saved`、`OpenFailed` 在本轮只保证不 panic。

### shell 状态同步

shell 每帧从 `TabHost<GamePage>` 里的 `GameScreen` 派生 UI；`ShellState` 只保留会话级状态（请求、pending、catalog、presets、对话框、`now_millis`、`read_only`），没有活动文档、每文档视图或 palette 表：

- 文档标签：欢迎标签固定第一且不可关闭，每个文档恰好一个 `GamePage::Game(GameScreen)`。标题由 `GameScreenData::tab_title()` 派生（标题 + 脏标记），`sync_pages` 比较 `GamePage::tab_title()` 与 `Tab.title`，只在变化时改写，避免每帧覆盖按钮按压状态。
- 活动页：由 `TabHost` 拥有。页面从不搬进搬出；删除活动标签时 `TabHost::remove` 回退到同位置的下一个、否则前一个。
- 每文档视图：`ViewState` 是 `GameScreenData` 的字段，随页面一起创建和丢弃；相机与选择状态按文档保留。
- 页面：标签内容是 `GamePage`（欢迎页或某个文档的 `GameScreen`）。`GameScreen` 用 `render_ctx = ctx => &self.data` 把 `GameScreenData` 作为 `middle` 的渲染上下文，`ViewPane` 的 `Render<R, GameScreenData>` 桥接再调用 `ViewRenderer::draw_view`。
- 元件/导线列表：`GameScreenData.palette` 在 `GameScreenData::new` 时从 `world.behavior_pack().element_def` 生成，`GameScreen::new` 用它在 `BuildPanel` 里建按钮；导线列表后续按同样方式加入。`sync` 只更新按钮文案与 enabled，不重建页面。若 `Tool::PlaceWire { wire }` 的 wire 不在当前文档列表里，切回 `Tool::Select` 并清空 draft，避免把其他文档的索引带进来。
- 检查器/状态栏/日志：由 `GameScreen::sync` 推送，只在内容变化时更新文本；本轮分别显示选中对象名称、仿真时间/状态、最后几条诊断和状态栏 path。

### 首次 fit 与默认视角

文档刚引入时视图矩形可能还是零。shell 在文档激活后的第一个非零 `ViewPane.rect` 帧执行一次 fit：

- 地图：有地形区域时 fit 到所有区域的世界包围盒；否则 fit 到所有元件位置；再否则用默认相机。
- 单线图：fit 到所有元件示意坐标与导线路径的包围盒；空文档用默认相机。

fit 只做一次，之后由用户平移/缩放；切换标签不重置相机。用一个每文档布尔量记录是否已 fit，避免引入额外的全局状态。

## 相机与坐标

### 坐标约定

- 世界：右手系、Z 向上、单位米；`x` 东、`y` 北、`z` 高。
- 地图：固定 45° 方位、约 30° 俯角的轴测正交投影，不透视、不旋转。
- 单线图：世界 `z = 0` 平面，俯视正交投影；`Vec2` 示意坐标直接作为平面米。
- 屏幕：逻辑像素，左上原点、`y` 向下；`gfx::screen_transform` 把给定矩形映射到裁剪空间，视图传入 `ViewPane` 矩形。

### 固定基

地图基（按行写出，代码按列存）：

```text
r = (cos45°, -sin45°, 0)
u = (sin45°·sin30°, cos45°·sin30°, cos30°)
f = normalize(u × r)
```

`r`、`u` 是屏幕右、屏幕上方向，`f` 是相机朝向场景的方向；三者构成正交基。相机目标点 `c = (center.x, center.y, 0)`，`center` 是地面平面上的视图中心。

单线图基：

```text
r = (1, 0, 0)
u = (0, 1, 0)
f = (0, 0, -1)
```

### 投影矩阵

相机到像素平面的变换用同一个 world→clip 矩阵完成。下面的像素公式只说明矩阵如何构造；实际绘制、标签、命中都用矩阵的正变换，反投影用同一个矩阵的逆。

```text
x_px = viewport.center.x + dot(p - c, r) * zoom
y_px = viewport.center.y - dot(p - c, u) * zoom
z     = 2 * (dot(p - c, f) - near) / (far - near) - 1
```

`near`/`far` 每帧按场景计算：把当前文档的地形区域、元件模型包围盒和导线路径投影到 `f` 轴，取最小/最大深度并加余量，得到这一帧的深度范围；空文档用一个小范围的兜底，范围非有限或 `far - near` 过小时也回退到兜底。`far` 随场景增长，深度测试使用 GL 的常规裁剪空间 `z`。单线图关闭深度测试，`z` 不参与排序。这段范围由 `view/mod.rs` 的 `depth_range(document)` 算一次，`render` 与 `hit::pick` 共用。

完整的 world→clip 矩阵是下面这个乘积（从右往左作用），`ViewCamera::view_projection(rect, basis, near, far)` 返回它：

```text
P = screen_transform(pane)                 // 像素 → 裁剪空间
  · T(pane.center.x, pane.center.y)        // 平移到 pane 中心，单位像素
  · S(zoom, -zoom, 1)                      // 米 → 像素，y 翻转
  · D(near, far)                           // z: [near, far] → [-1, 1]
  · B                                      // 世界 → 相机基
B = [r; u; f] · T(-c)                      // 仿射矩阵，含相机中心的平移
```

投影和反投影都只认这个矩阵：

严格说，当前管线是 `w = 1` 的仿射正交投影；如果让 `far` 字面取无穷大，线性深度映射会把所有深度压到同一个值，深度测试失效。要让正交投影支持真正的无限 `far`，需要非线性深度或片段深度（`gl_FragDepth`），这会改变渲染管线，不在本轮。这里的做法是「不设全局上限、按场景动态取 far」，在正常场景范围内等价于 far 足够远。

正向投影：

```text
clip   = projection * (p, 1)
ndc    = clip.xyz / clip.w
screen = pane.min + ((ndc.x + 1) / 2 * pane.width,
                     (1 - ndc.y) / 2 * pane.height)
```

`clip.w <= 0`、`clip.w` 非有限或结果非有限时视为不可见，标签/命中直接跳过；正交相机的 `w` 恒为 1，这层判断是为将来的透视投影预留的。

反投影只接收矩阵和 NDC：

```text
inv = projection.inverse()?                     // 奇异矩阵返回 None
ndc = ((screen.x - pane.min.x) / pane.width * 2 - 1,
       1 - (screen.y - pane.min.y) / pane.height * 2)
pa  = inv * (ndc.x, ndc.y, -1, 1)               // 近平面点
pb  = inv * (ndc.x, ndc.y,  1, 1)               // 远平面点
pa  = pa.xyz / pa.w
pb  = pb.xyz / pb.w
dir = pb - pa
t   = -pa.z / dir.z
p   = pa + dir * t                              // 与 z = 0 地面的交点
```

`inv` 是齐次矩阵的逆，`pa`/`pb` 在除法前是齐次坐标；正交投影的 `w` 恒为 1，透视投影的 `w` 随深度变化，这段代码都不需要改。射线与地面平行、`dir.z` 接近 0、`w` 接近 0 或结果非有限时返回 `None`，调用方不放置、不接线。屏幕像素到 NDC 的换算仍由调用方用 pane 矩形做一次，反投影函数本身只看到矩阵和 NDC。

以后把相机换成透视投影时，只需替换 `view_projection` 的构造；`project` 和 `unproject_ground` 仍然使用同一个矩阵及其逆，反投影实现不变。当前正交相机仍保持 `w = 1`，这段逆矩阵代码对两种投影都成立。

这两个是 `view/mod.rs` 的模块级函数，替换现有的 `ViewCamera::project`/`unproject_ground`（它们现在接 `&self` 与 `basis`）：

```text
project(projection: &Mat4, pane: Rect, point: Vec3<f32>) -> Option<Vec2<f32>>
unproject_ground(projection: &Mat4, ndc: Vec2<f32>) -> Option<Vec3<f32>>
```

调用方先用 `view_projection` 构造矩阵（渲染与 `hit::pick` 都用同一个 `depth_range(document)`）；`project` 用 pane 把 NDC 换成窗口坐标，`unproject_ground` 的输入只有矩阵和 NDC，`basis`、`zoom`、`center`、`pane` 全部由 `projection` 吸收，因此换投影类型时参数和实现都不变。

### 相机操作

- `new`：`center = 0`、`zoom = 1 px/m`（`Default` 同），作为空文档兜底；有内容时由首次 fit 覆盖。
- `pan(delta)`：`center -= delta`，`delta` 是地面平面上的世界位移。屏幕位移不能直接投到 `r`/`u` 上：`u` 有 z 分量而 `center` 是 `Vec2`，直接丢弃 z 会让垂直拖动只剩正确位移的 1/4。输入层解 `A · delta = (-dx/zoom, dy/zoom)`，其中 `A = [[r.x, r.y], [u.x, u.y]]`（45°/30° 基下 `det = 0.5`）；或者对拖动前后的屏幕点各做一次 `unproject_ground` 再相减。
- `zoom_at(anchor, factor)`：`anchor` 是地面点。先算 `next = clamp(zoom * factor, MIN_ZOOM, MAX_ZOOM)`，再取 `ratio = zoom / next`，令 `center = anchor + (center - anchor) * ratio`、`zoom = next`；用实际生效的比例移动中心，clamp 到边界时锚点也不漂移。`unproject_ground` 返回 `None` 时不缩放。
- `fit(viewport, bounds)`：先把 `center` 设为包围盒中心、`zoom = 1`，用 `project` 投影四个角（只看 x/y，`near`/`far` 取任意合法值）得到屏幕范围，再取 `min(width/extent.x, height/extent.y) * 0.9`；结果再 clamp 到缩放范围。空包围盒或退化视口不做修改。
- 地图和单线图各有一份相机；切换视图不共用缩放。

本节所有 `viewport` 参数都是 `ViewPane` 的矩形；窗口矩形不参与视图投影。相机中心、缩放、命中阈值和标签投影都以 pane 为基准，改变侧栏宽度或窗口大小时视图内容跟着 pane 走。

视图矩形的宽或高为 0、负数或非有限值时直接跳过绘制与命中，不构造退化矩阵；这与 `screen_transform` 对退化矩形返回单位矩阵的兜底分开处理，避免把内容画到裁剪空间的默认位置。

### 命中与绘制共用矩阵

`hit::pick` 必须使用与 render 相同的 `view_projection`：元件/端口命中用矩阵正变换得到屏幕点，地形/空白命中用同一个矩阵的逆反投影到地面。命中顺序固定为「端口 → 元件/导线 → 地形/空白」，端口优先于本体；所有距离阈值按屏幕像素算（首版 6–8 px），因此任何缩放下都可点中。

## 地图渲染

### 绘制顺序

1. `set_depth_test(true)`，先按 `world` 计算本帧的 `near`/`far`，再 `set_transform(view.view_projection(rect, map::basis(), near, far))`。
2. 地形地块：按区域遍历 cell，用 `TileRegistry::resolve(state)` 找到 `TileDef.color`，在 `z = 0` 画顶面四边形。
3. 导线：遍历 `World::data.lines`，用 `geometry::line_route(world, resources.pack(), line)` 取三维折线，画线段；路线缺失时跳过。导线抬高极小量（如 0.05 m）避免与地面 z-fighting。
4. 导线端点/节点：在每个 `Line` 的 `from_port`、`to_port` 锚点画小圆点；同一端口有多条导线时仍画一个节点，不合并电气对象。
5. 元件模型：按 `Element::transform` 变换模型局部顶点，画 `Box`、`Cylinder`、`Extrude`、`Line` 四类图元。
6. 端口：对每个元件的每个外部端口调用 `geometry::element_port_anchor`；「已接线」指任一 `Line` 端点引用该端口，画实心小方块，否则画空心方框；端口的 `normal/direction` 首版不用于自动走线。
7. 选中/悬停覆盖：投影包围盒或端口，用 `Painter::line` 画屏幕空间描边（定宽像素）。
8. 标签：几何与覆盖画完后，把锚点投影成屏幕坐标，用 `Painter::text` 画元件名、导线名；缩放过小时隐藏细节标签。

模型图元的处理：

- `Box`：8 个角变换后组成 12 个三角形。
- `Cylinder`：首版固定 16 边形，画侧面四边形和上下盖；不做中心线。
- `Extrude`：轮廓按逆时针简单多边形处理，顶/底用扇形三角化，侧面每个边一个四边形；当前内容约定轮廓为凸或近似凸，复杂凹多边形留到后续。
- `Line`：用 `Primitive::Lines` 直接提交；WebGL 线宽固定为 1，线宽参数首版忽略。若需要稳定粗线，后续改成面向相机的四边形。

模型颜色是平坦色；侧面可乘一个固定暗化系数，制造基本体块感，但不做真实光照。

### 资源与兜底

- 元件的稳定键来自 `world.behavior_pack().element_def.key_of(element.proto)`。
- 模型来自 `Resources::model(key)`；缺失时在 `transform.pos` 画一个小立方体并用稳定键作标签。
- 端口锚点来自资源包 `Model3DDef::external_port(i)`；缺失时用元件原点加一个小偏移兜底，保证仍能看出端口存在。
- 导线没有独立模型；路径由 `Line` 的两端端口和中间 waypoint 的资源包锚点决定。地图上导线端点也必须落在端口锚点上，和端口绘制共用同一函数。
- 导线端点/拐点锚点缺失时退化为元件原点的地面投影，避免整条导线消失；退化只影响视觉，不改变世界数据。

## 单线图渲染

### 符号选择

`OneLineSymbolDef` 的最后一个变体是无条件兜底。首版按声明顺序取第一个谓词为真者，谓词用元件实例参数求值；输出列尚未进入首版帧，因此谓词只读取参数。求值失败时退回最后一个变体，再失败时画占位矩形。

谓词求值在客户端用一个小型 `EvalScope`：

```text
param(index) -> 函数形式参数 index 对应的 ParamSource::Param(n) -> element.params[n]
ParamSource::LineLength / Output -> None
```

这只是读取实例参数，不复制 main 的电气装配逻辑。

### 符号回放

`SymbolVariant` 的 `shapes: Vec<SymbolShape>` 按顺序回放，每个 shape 的 `draw_insts`：

- `BeginPath { stroke, fill }`：开始一个路径；`MoveTo`/`LineTo` 累积点；`EndPath` 时如果 `fill` 存在，用简单多边形扇形填充，如果 `stroke` 存在，逐段画带宽度的四边形。
- `Circle`：填充用三角扇，描边用首尾相接的线段；半径和颜色直接来自指令。
- `Text`：标签由 `TextPart` 组成；`Literal` 原样、`L10n` 查资源包、`Number`/`Text` 用同一 `EvalScope` 求值并格式化。回放时只把结果收进一个文本列表（符号局部锚点、字号米数、对齐、颜色），等几何和覆盖全部画完后，再投影锚点并用 `Painter::text` 在屏幕空间绘制：字号 = 局部米数 × zoom 并设最小像素；`Painter::text` 只画左对齐，`TextAlign::Center`/`Right` 由视图用 `Painter::measure` 换算横向偏移。不要在回放中途切到屏幕矩阵，否则后续几何会沿用屏幕矩阵。
- 符号局部坐标先按 `SchematicPlacement { pos, yaw }` 旋转/平移；首版没有符号局部缩放。

符号的 `bounds` 用作命中框和 fit 输入；`ports` 的下标与 `ElementDef::ports` 一一对应。端口锚点用于画空心/实心端子，也用于生成到导线的连接段。

### 绘制顺序

1. `set_depth_test(false)`，`set_transform(view.view_projection(rect, schematic::basis(), -1.0, 1.0))`；深度值不使用，传入的 near/far 只是满足同一投影入口。
2. 导线：遍历 `World::data.lines`，先画 `Line::schematic` 折线，再画「元件端口锚点 → 导线首/尾点」的连接段；这样服务端推导的不含锚点的路线在客户端仍然接到端子。
3. 导线端点：在每个导线的首/尾端口锚点画小圆点；多条导线共用端口时只画一个节点。
4. 元件符号：按 `Element::schematic` 回放；符号在导线之上，避免线穿过符号。
5. 端口：已接线（任一 `Line` 端点）实心、未接线空心，端口位置来自符号变体。
6. 选中/悬停：投影符号 `bounds` 后用 `Painter::line` 画屏幕空间描边；悬停端口高亮。
7. 标签：几何与覆盖画完后，投影锚点用 `Painter::text` 画元件名、导线名；缩放低于阈值时只画选中对象的标签。符号内的 `Text` 也在这一步统一画，见「符号回放」。

导线颜色和元件颜色首版用中性色/固定符号色；电压配色、告警着色和帧值显示不在本轮。

### 坐标系细节

单线图的 `Line::schematic` 是示意平面米，不是屏幕像素。相机缩放时符号、线宽和间距一起缩放；文本单独经 `Painter::text` 在屏幕空间保持可读字号。`Vec2<f32>` 的 `y` 向上与屏幕 `y` 向下相反，投影公式里的负号只出现一次，避免在命中与绘制各写一套。

## 元件与导线列表、放置与接线

### 调色板与导线列表

活动文档的行为包是唯一来源。元件和导线各有一个列表：

```text
for (id, _) in world.behavior_pack().element_def.iter():
    key = world.behavior_pack().element_def.key_of(id).unwrap_or("?")
    palette.push(id)
    caption = resources.element_meta(key)
        .and_then(|meta| resources.text(&meta.name))
        .unwrap_or(key)

for (id, def) in world.behavior_pack().line_def.iter():
    key = world.behavior_pack().line_def.key_of(id).unwrap_or("?")
    wires.push(id)
    caption = resources.text(&def.name).unwrap_or(key)
```

元件列表存放在 `GameScreenData.palette`，`BuildPanel` 在 `GameScreen::new` 时按它建按钮；导线列表是同一栏里新增的按钮列表，同样只从活动文档的 `line_def` 派生。

- 元件按钮点击设置 `ViewState.tool = Tool::PlaceElement(id)`，不立即发请求。
- 导线按钮点击把活动文档的 `ViewState.tool` 设为 `Tool::PlaceWire { wire: id }`，并清空未完成的 draft；列表高亮来自当前工具。用户必须先选导线，之后在视图里点端子/waypoint 才会创建 `Line`。
- 没有选中导线时不会进入接线工具：点击端口只是选择/无动作，不创建导线；状态栏提示「请先选择导线」。
- 即使行为包只有一个 `LineDef`，也不自动选中；必须显式点击导线列表项，保证「接线前先选择导线」的流程一致。
- 切换标签时每个文档的 `Tool` 与 `Draft` 都按 `ViewState` 保留，导线列表高亮跟随该文档的接线工具；列表是页面自己的控件，切换标签不重建，只在 `sync` 时更新文案与 enabled。
- 导线列表项的「当前导线类型」用列表项标题前缀（如 `●`）或按钮旁的选中标记表示，不新增控件类型；这与「已放置导线对象」的选中（在视图里）是两件事。
- 已放置的导线由视图绘制和选中，不在建造面板中重复列出；如果后续需要「已放置导线」对象列表，放到检查器而不是建造面板。

导线名称来自 `LineDef::name` 的本地化键；当前行为包只有 `line.overhead`，但列表必须按定义遍历，后续新增电缆或其他导线时自动出现。

### 放置

- 地图：点击视图内地面，用当前 `view_projection` 的逆和 pane 换算出的 NDC 调用 `unproject_ground` 得到世界点，`Transform::at(pos)`；单线图坐标暂用 `(pos.x, pos.y)`，保证两个视图都能看到。
- 单线图：点击平面得到 `SchematicPlacement { pos, yaw: 0 }`；地图 `Transform::at(Vec3::new(pos.x, pos.y, 0))`。
- 构造 `WorldUpdateRequest::NewElement { proto, transform, schematic, name: None, params: Vec::new() }`，经 `WorkspaceCommand::DocumentRequest` 发送。
- 请求里的 `RegistryId<ElementDef>` 只在一份 `BehaviorPack` 内有效；客户端的 `World` 是从 `NewDocument` 携带的同一份 `BehaviorPack` 解码的，索引顺序与 main 一致，因此可以直接使用。若以后支持同会话多版本内容，必须改为携带稳定键，不能继续发送本地索引。
- 放置工具保持激活，允许连续放置；每次按下只发一个请求。请求被拒绝时由 `CommandResult` 打开消息对话框，不回滚本地预览（本地本来就没有乐观对象）。
- 预览：首版只画端口/元件位置的十字或轮廓，不生成临时 `Element`；正式对象等权威 `DocumentUpdate` 到达后再画。

### 导线放置模式

导线放置是一串单击。进入模式后保持激活，完成一条导线后可以继续下一条；右键或点击建造栏的「选择」按钮退出。

本轮接线工具是 `Tool::PlaceWire { wire }`，草稿是 `Draft::Wire`，完成时产生 `ViewAction::PlaceWire`；`ViewAction` 只产生 `PlaceElement` 和 `PlaceWire`。

- 进入：点击导线列表项，设置 `Tool::PlaceWire { wire: RegistryId<LineDef> }`，清空 draft，光标变为十字。
- 退出：右键、点击「选择」按钮或切换到其他工具时清空 draft 并回到 `Tool::Select`；退出不发任何请求。切换标签和切换地图/单线图视图都不清空 draft，`Tool`/`Draft` 随各自的 `ViewState` 保留：draft 里只有本文档的本地 `Id`，不会串到别的文档，文档关闭时随页面一起丢弃。
- 第一段：没有 draft 时，左键只能点元件端口。命中端口后进入 `Draft::Wire { from, points: Vec::new() }`；点空白不产生动作。
- 中间段：有 draft 时，左键点单线图空白追加一个 waypoint；点另一个元件的端口完成导线；点同一个端口、与第一个端口同属一个元件的端口、或空白以外的东西忽略。
- 结束段：命中第二个端口时产生 `ViewAction::PlaceWire { wire, from, to, schematic }`，清空 draft，但仍停留在 `Tool::PlaceWire`，可以立刻开始下一条。
- 预览：指针移动只更新「最后一个已提交点 → 光标」的预览线和目标端口高亮；不依赖按住鼠标，也不在按住期间提交点。两个视图的 render 在已放置导线之后画 draft 折线、已提交 waypoint 点和第一端子高亮；draft 是视图矩阵下的几何，必须在屏幕空间的选中/悬停覆盖与标签之前画。draft 只存在于 `ViewState`，不写入世界。
- waypoint 只允许在单线图视图点击空白产生：把屏幕点反投影到示意平面，追加 `Vec2<f32>`，相邻重复点去重。地图视图本轮只支持零 waypoint（第一个端口 → 第二个端口），点空白不追加 waypoint；当前 `Line::waypoints` 只能引用元件 waypoint 槽位，而现有内容 `waypoint_count = 0`。
- `Draft::Wire` 含 `Vec`，`Draft` 派发 `Clone`/`Debug`/`PartialEq`；`ViewState.draft` 为 `Option<Draft>`。

完成时 shell 把两个 `ElementPortRef` 通过活动文档的 `GameScreenData.ids.identity_element` 翻译成 `ObjId<Element>`，构造：

```text
WorldUpdateRequest::NewLine {
    proto: wire,
    from_element, from_port,
    to_element, to_port,
    waypoints: Vec::new(),
    params: Vec::new(),
    name: None,
    schematic,
    group: None,
}
```

- `schematic` 的来源：没有 waypoint 时传 `None`，让 main 按两端元件的示意坐标推导一次路线；有 waypoint 时由视图生成 `Some(route)`，route 是「第一个端口符号锚点 → 点击的 waypoints → 第二个端口符号锚点」的示意平面折线。客户端再按符号端口锚点画元件到导线端点的连接段。
- 地图本轮 `waypoints` 永远是空，`schematic` 传 `None`；两端直连。以后支持地图元件 waypoint 时，用 `WaypointRef` 填 `waypoints`，仍不把自由折点塞进 `Line::schematic`。
- 权威 `DocumentUpdate` 的 `WorldUpdate::NewLine` 到达后，`World::data.lines` 增加一条导线，两个视图自动绘制。客户端不做乐观 `Line`。
- 已接线端口的判断：任一 `Line::from_port`/`to_port` 指向该端口。
- 当前 `LineDef` 只有一种导线类型，视觉样式可以相同；但请求里的 `wire` 必须使用列表选中的那个 `RegistryId`，不能写死 `line.overhead` 的索引。
- `wire` 的 `RegistryId<LineDef>` 也只在同一份 `BehaviorPack` 内有效，规则与 `NewElement.proto` 相同；客户端和 main 使用同一份内容索引，不能跨内容包复用。

### 平移与缩放

- 中键拖动或 `Alt + 左键` 拖动：开始 `Draft::Pan { last }`，指针移动时把屏幕位移换算成世界位移，调用当前视图相机的 `pan`；释放结束。
- 滚轮：指针在视图内时，`zoom_at(ground_under_pointer, 1.1^(-delta.y / 40))`；DOM 的 `deltaY` 向下为正，所以向上滚得到大于 1 的放大系数。`unproject_ground` 返回 `None` 时这一次滚轮不缩放。地图和单线图共用该规则。
- 工具栏「视图」按钮在两个 `ViewKind` 间切换；每个文档保留自己的 `kind`、相机和选择。
- 只读或弹窗打开时，只允许平移/缩放，不产生 `PlaceElement`/`PlaceWire`，也不追加 waypoint。
- 光标：元件放置和导线放置模式用 `CursorIcon::Crosshair`，平移拖动中 `Grabbing`，可平移时 `Grab`，其余 `Default`；由 shell 在输入处理后调用 `host.set_cursor`。

为了让 `CommandResult` 能匹配请求，`ShellState.commands` 的元素是 `(PendingKind, Request)`；`send_commands` 在 `session.issue` 成功拿到 `RequestId` 后把 `(RequestId, PendingKind)` 登记到 `ShellState.pending`。

## 内置资源包

客户端需要提供内置资源包，至少覆盖当前行为包的全部键；wasm 初始化时使用它。内容扩充时按稳定键追加，不修改视图。

视图绘制时 `HostPainter` 持有本次帧的 `&Resources`，`ViewRenderer::draw_view` 通过 `view_target` 同时取得 `ViewApi`（几何用 `RenderApi`、文本用 `Painter::text`）和资源，视图不跨帧保存资源引用。`Resources` 还要提供只读的 `pack()`，供 `geometry::line_route`/`element_port_anchor` 等几何解析使用。

### 内容

| 表 | 条目 |
|:--|:--|
| `l10n` | 元件名/描述、导线类型名/描述、预设名、地块名、断路器 `closed` 参数名、常用 UI 文案 |
| `element_meta` | `element.bus`、`element.breaker`、`element.load`、`element.generator` 的名称与描述 |
| `symbol` | 每个元件一个兜底变体；母线粗线、断路器方块、负荷箭头、发电机圆内 G；端口锚点数量与 `ports` 一致 |
| `model` | 每个元件一个简单体块模型；`external_ports` 与端口数量一致，`waypoint_ports` 按定义（当前为 0） |

资源包放在客户端：它是客户端全局资源，和 `modules/wasm` 的平台职责无关；wasm 只需要在 `init` 时调用客户端提供的构造函数。测试也直接使用同一份资源。

### 绑定与校验

- 元件显示名：`Element::display_name` 非空时优先；否则 `element_meta[key].name` 经 `l10n` 解析；仍失败则显示稳定键。
- 导线名：`Line::display_name` 非空时优先；否则 `LineDef::name` 的本地化键；再失败显示导线类型的稳定键。
- 测试断言：每个 `ElementDef` 都有 `element_meta`、`symbol`、`model`；符号端口数、模型外部端口数与定义端口数一致；符号最后一个变体无谓词；模型 `bounds` 包含图元。这条测试需要一份真实行为包，而 `ccineud-common` 的 `content` 只在 `ccineud-main` 的依赖里打开；client 的 `[dev-dependencies]` 为测试打开 `content`（只影响测试构建，不影响 wasm 产物），测试用 `ContentSource` 构造首版行为包。
- 运行时缺失资源不 panic：地图画小方块，单线图画矩形和稳定键，端口用原点偏移兜底。

## 文件级改动

| 文件 | 改动 |
|:--|:--|
| `modules/client/src/lib.rs` | 逐条调用 `Shell::on_server_message`；失败进入只读；更新帧顺序注释 |
| `modules/client/src/workspace.rs` | 实现 `apply_world_update`；保持纯结构更新 |
| `modules/client/src/shell.rs` | `NewDocumentForm` 改成两个 `Columns<Button>`（去掉 `TextInput`/`Select`）、默认 `default_preset`、`DialogRequest` 应用、导线列表、`PresetList` 的 pack/error 与 `CommandResult` 的 pending 清理、`ShellState.commands` 改为 `Vec<(PendingKind, Request)>` 并由 `send_commands` 登记 `(RequestId, PendingKind)`、视图输入路由（`TabHost::active` + `game_mut` + `ViewState::input`）、`ViewAction` 转换 |
| `modules/client/src/resources.rs` | 内置 `ResourcePack` 构造函数；供几何解析使用的 `pack()` 只读访问；名称/符号/模型查询的兜底 |
| `modules/client/src/gfx.rs` | 补 `Mat4` 的平移/缩放/列构造辅助与通用 `inverse`（奇异矩阵返回 `None`）；`RenderApi` 删除 `draw_text`，`TextRun` 的消费方法移到宿主专用 `TextApi`（只由 `HostPainter::text` 调用）；新增 `ViewApi = RenderApi + Painter`，`view_target` 返回 `(&mut dyn ViewApi, &Resources)`；裁剪由视图的 pane 变换完成 |
| `modules/client/src/host.rs` | `ClientHost` 的 supertrait 增加 `TextApi`，即 `RenderApi + TextApi + TextMetrics` |
| `modules/ui/src/container.rs` | 实现 `Dialog<T>` 的 `Measure`/`Layout`/`Render`/`HitTest`/`Focus`/`Click`/`Input`/`IndexedEvents`：标题条、内容矩形、背景、命中与点击转发 |
| `modules/client/src/view/mod.rs` | 实现 `ViewCamera` 的矩阵投影、基于矩阵逆的 `unproject_ground`、平移、缩放、fit，以及 `ViewState::input`；`project`/`unproject_ground` 改成接收 `&Mat4` 的模块级函数，`depth_range(document)` 由 render 与 hit 共用；`render` 接 `&mut dyn ViewApi`，文本只走 `Painter::text`；接线状态用 `Tool::PlaceWire { wire }`、`Draft::Wire`、`ViewAction::PlaceWire`；`view_projection` 增加 near/far，平移手势进入 `Draft` |
| `modules/client/src/view/map.rs` | 固定基、地形/模型/导线/端口/标签/覆盖绘制；按可见几何计算本帧深度范围 |
| `modules/client/src/view/schematic.rs` | 固定基、符号选择/回放、导线/连接段/节点/标签/覆盖绘制 |
| `modules/client/src/view/hit.rs` | 两个视图的端口/元件/导线/地形拾取与屏幕距离；用与 render 相同的 `depth_range` + `view_projection` 构造矩阵 |
| `modules/wasm/src/frontend/mod.rs` | 使用客户端内置资源包；新增滚轮事件入口 |
| `modules/wasm/src/frontend/abi.rs` | 如需要，补滚轮相关的边界常量；不改变 ABI 状态码 |
| `modules/wasm/src/bin/front.rs` | 导出 `ccineud_wheel` |
| `modules/wasm/src/frontend/render.rs` | 现有的 `RenderApi::draw_text` 实现改为 `TextApi`；字形 quad 仍在这里拼装并上传纹理 |
| `web/main.js` | canvas 上监听 `wheel`，`preventDefault` 后把逻辑像素位置和 `deltaX/Y` 传给 wasm |
| `web/smoke.mjs` | 更新滚轮导出的预期列表；不新增 GL 导入 |
| `modules/client/Cargo.toml` | `[dev-dependencies]` 为测试打开 `ccineud-common` 的 `content` feature（不影响 wasm 构建） |
| `modules/client/tests/*` | 相机往返、垂直平移、镜像、资源绑定、`HostPainter`/`Dialog`/文本路径、新建/放置/接线流程测试；测试宿主补 `TextApi` 实现；`minimal_frame.rs`/`widget_ui.rs` 保持通过 |

不修改 `ccineud-common` 的世界/协议结构；如果实现中发现必须补公共字段，先停下来单独评审，避免把客户端显示需求写进服务端模型。

## 阶段与验收

### 阶段 A：资源与相机

- 内置资源包可构造，四个元件都有名称/符号/模型，全部 `LineDef` 都能解析出导线名。
- `ViewCamera` 的矩阵投影、基于逆矩阵的反投影、平移、以光标为中心缩放、fit 有单元测试。
- 两个固定基正交，地图 45°/30°、单线图俯视。
- `modules/ui` 的 `Dialog<T>` 可测量、可布局、可命中；`NewDocumentForm` 只由 `Columns<Button>` 组成，没有 `TextInput`/`Select` 字段。

验收：在测试里给定视口和相机，投影一个世界点再反投影回地面，误差小于 1e-3；相机缩放后光标下的地面点保持不动；垂直拖动一个像素后，拖动前光标下的地面点仍在光标下。

### 阶段 B：文档镜像与新建

- `workspace::apply_world_update` 覆盖全部 `WorldUpdate`；`Shell::on_server_message` 创建、更新、关闭 `GameScreen` 页面，`GameScreenData::apply_delta` 处理 `Meta`/`Sim`。
- 欢迎页可打开新建对话框（`Center<Dialog<NewDocumentForm>>`），选择包/预设，成功创建标签并进入游戏界面。
- 关闭标签、切换标签、活动文档失效都正确回退。

验收：用编码后的 `ContentCatalog`、`NewDocument`、`NewElement`、`NewLine` 消息驱动 `Client::main_loop`，对应 `GameScreenData` 中出现预期对象，标签与活动页正确。

### 阶段 C：地图渲染

- 地形、元件模型、导线、端口、标签、选中/悬停可见。
- 空文档、缺资源、缺端口锚点都不 panic。
- 相机平移/缩放时几何和命中一致。

验收：新建文档后地图至少画出地形和放置的四个元件；端口位置与模型锚点一致；没有资源时仍能看到占位体块。

### 阶段 D：单线图渲染

- 符号变体选择、路径填充/描边、圆、文本回放正确；符号内 `Text` 与标签都经 `Painter::text` 画在屏幕空间，像素字号 = 局部米数 × zoom。
- 导线路径、端口到导线的连接段、节点圆点、标签可见。
- 与地图共享同一文档、同一相机操作习惯。

验收：切换视图后能看到同一批元件和接线；符号端口位置与 `SymbolVariant::ports` 一致；导线端点接到端口锚点。

### 阶段 E：列表、放置、接线

- 调色板列出活动文档的全部元件，点击进入放置工具。
- 导线列表列出活动文档的全部 `LineDef`；未选择导线时不能进入接线，选中后列表高亮。
- 在任一视图放置元件，权威更新到达后两个视图同时出现。
- 选中导线后进入放置模式：点第一个端子 → 零个或多个单线图 waypoint → 点第二个端子建立 `Line`；两个视图同时出现该导线，非法目标不发请求。
- 右键或点击「选择」退出放置模式；退出时未完成的 draft 被清空，不发请求；完成一条后仍留在放置模式。
- 中键/Alt 拖动平移、滚轮缩放可用。

验收：新建空文档后，用鼠标完成「放母线 → 放断路器 → 放负荷 → 选择 `line.overhead` → 点母线端子 → 点断路器一端 → 点断路器另一端（开始第二条导线）→ 点负荷端子」，两条导线都零 waypoint；再切到单线图（工具与 draft 都保留），重复「点母线端子 → 点空白处加一个 waypoint → 点负荷端子」创建一条带折点的导线。保存前不要求参数和仿真；重新切标签后对象、导线类型、相机状态和未完成的 draft 都保留。

### 阶段 F：收尾

- 所有本轮可达路径没有 `todo!()`；`save` 与 `save_as` 按钮保持禁用。
- 运行 `cargo test --workspace`、`cargo check --workspace --all-targets`、`cargo check -p ccineud-wasm --target wasm32-unknown-unknown`、wasm release 构建、`node web/build.mjs && node web/smoke.mjs`。
- `rustfmt`/`clippy` 通过；只保留既有框架期 warning。
- 手动浏览器验证：新建、视图切换、拖动、缩放、放置、接线。

## 验证清单

### 单元测试

- 相机：四个角投影到预期屏幕位置；`Mat4::inverse` 对正交矩阵往返；`project` 后用同一矩阵的逆 `unproject_ground` 回原地面点；`zoom_at` 锚点不动（包括 clamp 到缩放上下限的边界）；`fit` 后包围盒落在视口内。
- 平移：水平与垂直各拖动一个像素，拖动前光标下的地面点仍落在光标下；`A · delta = (-dx/zoom, dy/zoom)` 与两次 `unproject_ground` 相减的结果一致。
- 透视兼容：用一个合成的透视矩阵走同一段 `project`/`unproject_ground`，验证反投影代码只依赖矩阵和 NDC，不依赖正交基或 zoom/center。
- 深度范围：空文档有有限兜底；`near < far`；所有可见几何的深度落在 `[near, far]` 并映射到 `[-1, 1]`；场景变大时 `far` 增长。
- 视口裁剪：视图用 pane 矩形构造 `view_projection`；pane 外的世界点投影到裁剪空间之外（`|ndc.x| > 1` 或 `|ndc.y| > 1`）；标签锚点投影后经 `Painter::text` 画出，位置以同一 pane 为基准。
- 文本：`RenderApi` 没有文本方法；视图与控件都只经 `Painter::text` 画文字，且文本总是在几何之后，屏幕矩阵由 `Painter` 自己恢复。
- 基：`r·u = 0`、`|r| = |u| = |f| = 1`；地图基与单线图基方向符合约定。
- 镜像：每个 `WorldUpdate` 变体各一条；`New*` 重复身份被拒；删除后已删除对象的身份解析失败；`Meta`/`Sim`/`Frame`/`Diagnostics` 正确替换。
- 资源：每个元件定义都有三张资源表条目；端口数匹配；兜底变体存在。
- 导线列表：每个 `LineDef` 都能解析出名称，选中状态能进入 `Tool::PlaceWire { wire }`。
- 符号回放：一个包含路径、圆、文本的合成符号产生预期数量的图元；谓词选择第一个真变体，失败回退最后一个。
- 命中：端口优先于元件；屏幕阈值内命中，阈值外不命中；两个视图的缩放不改变命中优先级。

### 集成测试

- `Client::main_loop` 接收编码后的 `NewDocument` 后进入游戏界面并开始绘制。
- 新建流程：模拟 catalog/preset 消息，点击新建按钮，检查发出的 `WorkspaceCommand::NewDocument`。
- 新建流程的过期响应：`PresetList` 的 `pack` 与当前选择不一致时丢弃，`error` 非空时打开消息对话框；`CommandResult` 的 `Rejected` 清 pending 并打开 `MessageDialog`。
- 放置流程：模拟点击视图，检查发出的 `NewElement` 请求；注入权威 `NewElement` 后世界和标签更新。
- 接线流程：未选导线时点击端口不发请求；选导线后依次点击两个端口，检查发出的 `NewLine`（零 waypoint）；再测点击「端口 A → 空白点 → 端口 B」产生带 `schematic` 的 `NewLine`；注入权威 `NewLine` 后 `World::data.lines` 增加。
- 放置模式：完成一条后仍可开始下一条；右键/「选择」清空 draft、退出模式且不发请求；切标签和切视图都不清空 draft。
- 断言接线流程只发送 `NewLine`，且权威更新后 `World::data.lines` 增加。
- 视图输入：`ViewPane` 内的点击/滚轮产生 `PlaceElement`/`PlaceWire` 请求；弹窗打开或只读时不产生编辑请求，只允许相机操作。
- 空 viewport、空标签宿主、断线只读仍有定义行为。

### 手动验收

使用本地静态服务器打开页面，确认：

- 新建文档后标签出现，地图和单线图都能切换。
- 地形和四个元件可见；放置位置与鼠标位置一致。
- 视图几何不会越过中央视图矩形盖住左右面板、工具栏或标签栏。
- 中键/Alt 拖动平移，滚轮以光标为中心缩放。
- 先在导线列表选择 `line.overhead`；未选时点击端口不产生导线。选中后点第一个端子，再直接点第二个端子（零 waypoint），两个视图都出现该导线；重复一次，在点第二个端子前先点一个空白 waypoint，单线图应显示折线。
- 在点第一个端子后按右键或点击「选择」，未完成的导线消失且不产生请求；完成一条导线后仍可继续点下一条。
- 关闭标签回到欢迎页，没有 panic。

## 风险与取舍

- **镜像与 main 漂移**：客户端镜像必须逐变体跟 main 的 `WorldUpdate` 语义一致，但不更新 core。用「同一组 `World` 方法 + 全变体测试」降低风险；不复制 main 的私有装配代码。
- **矩阵符号错误**：投影、反投影、命中、渲染必须共用同一基和同一公式；用往返测试和四个角的测试锁定。单线图的 `y` 方向是易错点，只允许在一个 helper 里翻转。
- **矩阵求逆**：`Mat4::inverse` 用通用 4×4 求逆（伴随矩阵/行列式），行列式为 0 返回 `None`；透视投影下 `w` 可能接近 0，`project`/`unproject_ground` 都要检查 `w` 和结果有限性。不要用正交特化的近似逆，否则以后换透视投影还要重写反投影。
- **资源包工作量**：四个元件的美术数据是纯数据，先做可辨认的占位体块和符号；不追求最终美术。缺失资源必须可兜底，不能让渲染依赖内容完整。
- **文本图元的归属**：`RenderApi` 只有形状、矩阵与深度，文本统一走 `Painter::text`；宿主文本图元 `TextApi` 只由 `HostPainter::text` 使用。视图不得在几何之前画文字，因为 `Painter::text` 会把当前矩阵切到屏幕矩阵。
- **UI 控件范围**：新建表单只用按钮列表；`save` 与 `save_as` 保持禁用，本轮不打开打开/另存为对话框。不要为了本轮顺手实现整套控件，避免范围失控。
- **字段级上下文映射**：带 `render_ctx` 的类型在 derive 时字段类型必须具体，`render_bound` 只能收紧渲染器；`GameScreen` 因此固定持有具体控件类型，不要把页面控件泛型化，否则 `ViewPane: Render<R, GameScreenData>` 的推断会失败。`ViewPane` 的 `Render<R, GameScreenData>` 桥接放在 `shell.rs`，避免 `view` 依赖 `shell`。
- **导线对象语义**：本轮把「导线」映射到现有 `LineDef`/`Line`。如果后续要区分「站内导线」和「跨站线路」，或者需要独立的导线型号/长度/载流量对象，必须先改公共世界模型与协议，再把客户端接到新对象上。
- **多导线共用端口**：`World::add_line` 允许同一端口挂多条导线，客户端只画一个节点并分别画线；不自动合并为多相回路。自动分组见 `doc/todo.md`。
- **性能**：本轮按文档全量绘制，不做空间索引/LOD；当前内容规模很小。地形按区域批量提交，模型/符号逐对象提交，先保证正确性和可读性。
- **深度与线宽**：正交深度按场景包围盒动态取 near/far，若漏算某类几何（例如很高的模型或远处的导线拐点），该几何可能被深度裁剪；计算深度范围时必须把模型 `bounds`、地形和导线路径都纳入。`Primitive::Lines` 的线宽在 WebGL 中固定为 1，首版接受这个限制，后续再换屏幕空间粗线。
- **无限 far 的边界**：当前 `w = 1` 的线性深度不能真的把 far 设为无穷大，这是投影公式的限制。若产品要求字面无限 far，需要改顶点/片段着色器做非线性深度，届时单独评审，不用 `f32::MAX` 这类常数假装无限。
- **视口变换一致性**：视图内容、标签、命中和相机都必须使用同一个 `ViewPane` 矩形；任何一处误用整个窗口，都会让内容偏移或越过 pane。用「同一矩形构造 `view_projection`，反投影只用该矩阵的逆 + 由同一矩形换算出的 NDC」的测试锁定。

## 完成定义

本计划完成时，`ccineud-client` 具备以下最小可玩闭环：

1. 从欢迎页新建一个文档，选择内容包和地形预设，得到可关闭的游戏标签。
2. 地图以固定正交 3D 视角显示地形、元件和导线；单线图显示同一批元件、符号和导线。
3. 两个视图都能平移、缩放、切换，且相机状态按文档保留。
4. 左侧分别列出活动文档的全部元件和全部导线类型；元件点击后在任一视图放置，权威更新到达后两个视图同步显示。
5. 从导线列表选择类型后，依次点击第一个端子、零个或多个 waypoint、第二个端子完成接线；放置模式可继续或退出，两个视图都显示该导线和节点。
6. 本轮可达路径不触发 `todo!()`，测试与 wasm 构建通过。
