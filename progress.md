# 客户端游戏基础渲染实施进度

## 状态

按 `doc/client-game-basic-rendering.md` 实现完毕：文档镜像、固定正交 3D 地图、单线图、相机、命中、新建文档表单、元件/导线列表、放置、接线，以及 wasm/网页的滚轮输入与内置资源包。所有本轮可达路径不再有 `todo!()`（仅 `ccineud-ui` 中未接线的 `TextInput`/`Select` 等控件保留占位，open/save-as 表单本轮不打开，因此不可达）。

## 已验证

- `cargo test --workspace`：通过。
- `cargo check --workspace --all-targets`：通过（仅既有框架期 warning）。
- `cargo check -p ccineud-wasm --target wasm32-unknown-unknown`：通过。
- `node web/build.mjs && node web/smoke.mjs`：通过（`smoke ok`）。
- `cargo fmt --all`：已格式化。
- `cargo clippy -p ccineud-client --all-targets`：客户端仅剩框架期的 `Mat4::mul` 命名、`InputState` 缺 `Default`、`GamePage` 枚举尺寸三条 warning。

新增测试：相机/投影/平移/缩放/fit/深度/视口裁剪/透视矩阵兼容、视图输入状态机、`apply_world_update` 全变体镜像、内置资源绑定、`Dialog`、新建/预设/命令结果流程、放置/接线请求转换、视图点击路由、`Client::main_loop` 端到端（编码后的 `Welcome`/`ContentCatalog`/`NewDocument`/`DocumentUpdate`/`CloseDocument`）。

## 与文档的偏移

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

## 未做/未验证

- 文档中的浏览器手动验收（新建、拖动、缩放、放置、接线）未在本环境执行；自动化测试、wasm 构建和 Node smoke 已覆盖对应代码路径。
- 未接入键盘通道，`Esc` 退出放置模式按文档留待后续；右键与建造栏「选择」已实现退出。
- 地图自由 waypoint、元件移动/旋转/删除、撤销/重做、保存/打开、检查器参数、帧值着色、告警配色等按文档范围排除。
