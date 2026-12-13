# 进度记录

## 本轮范围

把游戏视图做成控件，并给 ui 补上 flex 与交叉轴对齐；`Shell::frame` 不再手算控件尺寸。

- `ccineud-ui`：`Measure::stretchable(axis)`、`Align`、`container::flex_sizes`/`align_cross`；`Row`/`Columns` 增加 `align`/`flex` 字段；`Region` 改为流式 `Panel`；新增 `Center`；`Painter::surface(rect, id)` 自绘表面缝与 `SurfaceId`；`Label`/`Button` 按轴声明可拉伸，`Option`/`Box`/`Vec`/tuple/容器按规则聚合。
- `ccineud-ui-macros`：类型级 `#[ui(align = start|center|end|stretch)]`（缺省 `Stretch`）、字段级 `#[ui(flex = N)]`；生成的 `Measure` 增加 `stretchable`，布局按父给的权重分主轴剩余空间并按对齐放交叉轴；`stack` 上使用 align/flex、variant 字段使用 flex、非 widget 字段使用 flex 均在编译期报错。
- `ccineud-client`：`gfx::SurfaceDrawer::draw(api, rect, id)` 与新的 `HostPainter::new(api, viewport, surfaces)`，每个 surface 返回后恢复屏幕矩阵并关闭深度；`view::ViewPane { rect, kind }` 控件（measure 0、双向可拉伸、渲染发布 `(rect, kind)`）；`ViewKind::surface_id`/`from_surface_id` 负责 id 映射，`ViewState::render(kind, ...)` 按 kind 分派，map/schematic 改用 `&mut dyn RenderApi`；`Shell` 的树改为 flex 结构（`AppUi` stack / `ShellBody` column / `ScreenState` / `GameScreen` column / `GameMiddle` row / `DialogState` 的 `Center`），`frame` 只由 viewport 得根矩形，`ActiveView` 按 surface id 绘制对应视图。
- 测试：ui 的 flex/对齐/Center/Panel/按轴可拉伸、derive 的 align/flex、gfx 的 surface id 转发与状态恢复、`ViewKind` 的 id 往返与一次 render 发布两个 pane、minimal_frame 的欢迎卡片几何断言。

## 架构决策

- 权重与对齐是父容器的决定：`Row`/`Columns` 用容器字段统一给出，derive 容器用字段级 `flex` 与类型级 `align` 给出；子控件只回答 `stretchable(axis)`。
- `Align::Stretch` 只拉伸该轴上可拉伸的子项，其余按测量尺寸贴交叉轴起点；主轴剩余空间在无弹性子项时留在尾部。flex 只放大、不收缩、不裁剪。
- 只实现交叉轴对齐；居中盒子由 `Center` 负责（欢迎卡片 360×200 的偏好尺寸留在 `shell` 的 `WELCOME_CARD_SIZE`）。
- 视图渲染不经 ui 引入 `RenderApi`：控件通过 `Painter::surface(rect, id)` 发布身份与矩形，`gfx::SurfaceDrawer` 用 `RenderApi` 绘制；`HostPainter` 在每次 drawer 返回后恢复屏幕变换与深度测试，因此一帧可以发布任意多个 surface（3D 视图与单线图各一个控件时互不混淆）。
- `ScreenState::Game` 持有 `Box<GameScreen>`，避免 `large_enum_variant`（clippy）并保持枚举小尺寸。

## 验证结果

已实际运行并通过：

```text
cargo test --workspace
cargo check --workspace --all-targets
cargo check -p ccineud-client -p ccineud-wasm --target wasm32-unknown-unknown
cargo build -p ccineud-wasm --target wasm32-unknown-unknown --release --bins
cargo clippy -p ccineud-ui -p ccineud-ui-macros -p ccineud-client --all-targets
rustfmt --edition 2021 --check <本轮改动的 .rs 文件>
node web/build.mjs && node web/smoke.mjs
```

测试明细：`ccineud-ui` 1 + 25；`ccineud-ui-macros` 22；`ccineud-client` 库 19 + `minimal_frame` 5 + `widget_ui` 20；其余 crate 既有测试继续通过。

浏览器验证：`node web/serve.mjs` 后 Edge headless（`--headless=new --no-sandbox --user-data-dir=/tmp/ccineud-edge --use-angle=swiftshader --enable-unsafe-swiftshader --disable-gpu --window-size=1280,720 --virtual-time-budget=5000`）截图显示标签栏“欢迎”和居中的 360×200 欢迎卡片，内容与按钮位置与之前一致。

## 与文档的偏移 / 遗留

- 标签栏高度现在由按钮量出（约 26 px），旧实现固定为 `font_size + 16 = 30`。
- `Row`/`Columns` 的可拉伸子项共享同一权重，不能逐项不同；逐项权重用 derive 容器的字段级 `flex`。
- `Vec`/tuple 保持固定横向、不参与主轴剩余空间分配，只在垂直方向聚合可拉伸性。
- surface 身份本轮只区分视图种类；`ActiveView` 仍解析活动文档，同一帧显示多个文档时需要在 id 中再编码文档。
- 视图输入仍由 shell 驱动（`ViewState::input` 与视图内容仍是 `todo!()`）；`Dialog` 与对话框表单仍未实现。
- clippy 仍报告 `ccineud-common` 的 `ServerToClient` large_enum_variant，这是既有警告，不属于本轮改动。
