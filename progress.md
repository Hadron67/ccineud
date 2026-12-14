# 进度记录

## 本轮范围

按 `doc/gamescreen-refactor.md` 把客户端文档状态收敛到 `GameScreen` 与 `TabHost`，并泛化渲染 trait：

- `ccineud-ui`：`Render` 改为 `Render<R: ?Sized>`（`render(&self, theme, renderer)`），删除 `RenderCtx`；`WidgetBase` 去掉 `Render`，新增 `Widget<R: Painter, C>`；删除 `SurfaceId` 与 `Painter::surface`；控件、容器、`Vec`/`Option`/`Box`/元组全部改为 `impl<R: Painter> Render<R>`；新增 `tab.rs`（`Tab<T>`/`TabHost<T>`：标签条布局、延迟选择、关闭请求、活动页回退）。
- `ccineud-ui-macros`：默认 `Render` 生成改为 `impl<R: Painter> Render<R>`（fresh 渲染器名）；新增类型属性 `render = manual`；新增字段属性 `ctx_map = Path`（映射上下文分派、`mem::take` 出入、映射字段不加 context bound）。
- `ccineud-client`：`Shell` 只保存 `TabHost<GamePage>` + 模态框，`ShellState` 只留会话级状态；`ScreenState` 改名 `GamePage`；新增 `GameScreen`（文档数据 + 控件树 + 手写 `Render<HostPainter>` + `ViewSurface` 内联绘制）；新增 `GameRenderContext` 与 `ctx_map` 使用点；`gfx::HostPainter` 同时是 `Painter` 与 `RenderApi` 并用 `ui_valid` 恢复 UI 状态；`view` 用 `ViewDocument<'a>` 借用包、`ViewPane` 只留 `rect`、删除 `ViewKind` 的 surface 映射；实现 `ViewCamera::new`/`ViewState::new`；删除 `document.rs`、`ClientWorkspace`、`SurfaceDrawer`、`TabEntry`/`TabBar`/`ShellBody`/`Activation`/`GameAction`。
- 文档：`doc/implementations.md` 与 `doc/client-game-basic-rendering.md` 中与新结构冲突的段落已更新（模块边界、每帧流水线、shell 状态同步、文件级改动、阶段 B、workspace 段落）。

## 与文档的偏移（及原因）

1. **`ctx` 里的 `'_` 由宏改写为命名生命周期。** 文档称 `impl Click<GameRenderContext<'_, '_>>` 合法、`'_` 可原样保留。实际 rustc 接受 impl 头部的 `'_`，但生成的 where 谓词（`Field: Click<GameRenderContext<'_, '_>>`）会触发 E0637（where 子句里不允许 `'_`）。因此宏把 `ctx` 类型中的每个 `'_` 换成 `'ctx0`、`'ctx1`…，并在 `Click`/`Input` impl 上声明这些生命周期，impl 头、方法签名、分派调用和 where 谓词统一使用命名版本。属性里仍写 `GameRenderContext<'_, '_>`。
2. **`ViewSurface` 的 `Render` 用泛型 `R: RenderApi`，而不是固定 `dyn RenderApi`。** `dyn RenderApi` 作为 `Render` 参数默认是 `dyn RenderApi + 'static`，而 `HostPainter<'a, H>` 不满足 `'static`，`&mut HostPainter` 无法 coerce 成 `&mut (dyn RenderApi + 'static)`（文档设想的 `&'a Resources` 解决的是借用冲突，不是 trait object 的 `'static` 约束）。`impl<R: RenderApi> Render<R> for ViewSurface` 仍满足类型级验收：`dyn RenderApi: RenderApi`，所以 `ViewSurface: Render<dyn RenderApi>` 成立；`GameScreen::render` 用 `Render::render(&surface, theme, renderer)` 内联调用。
3. **客户端页面渲染 impl 的 bound 是 `H: RenderApi + TextMetrics`。** 渲染控件要求 `HostPainter<'a, H>: Painter`，而 `Painter` 继承 `TextMetrics`、其 impl 需要 `H: TextMetrics`；文档写的只有 `H: RenderApi` 无法编译。
4. **关闭请求在 `drain_close_request` 里直接 `session.issue` 并登记 `PendingKind::Close`。** `ShellState::commands` 只存 `Request`，只有 `issue` 才拿得到 `RequestId`；先入队再在 `send_commands` 里登记无法区分 `PendingKind`。行为与文档一致（只读时忽略、标签等权威 `CloseDocument` 到达才移除），`NewDocument`/`Open`/`Save`/`ListPresets`/`Edit` 这些 `PendingKind` 变体仍未被构造（与重构前一致）。
5. **`workspace::apply_world_update` 的参数名写成 `_world`/`_ids`/`_update`。** 函数体仍是 `todo!()`，保留文档给的签名类型与顺序，用下划线前缀避免未使用变量告警。
6. **`TabHost::render` 先填充整条标签条的 `theme.panel` 背景，活动标签用底部 `theme.accent` 细线标识。** 这样 `minimal_frame.rs` 里「标签条矩形 (0,0,w,26)」的既有断言继续成立；标签条高度仍是常量 26 px。
7. **`sync_pages` 只对游戏标签设置 `Tab.closeable = !read_only`，欢迎标签保持不可关闭。** 文档说「sync_pages 同时把游戏标签的 closeable 设为 false」，实现据此把欢迎标签排除在外。
8. **`TabHost` 新增 `Default`，`Shell`/`ViewCamera`/`ViewState` 新增 `Default`，`ViewPane` 派生 `Default`。** 前三个是为满足 clippy 的 `new_without_default`；`ViewPane` 的 `Default` 供 `GameMiddle::default` 占位使用（`ctx_map` 需要字段 `Default`）。
9. **`GameScreen::sync` 每次重建 `bottom.rows.children` 与 palette 按钮文案而不是增量比较。** 页面不再搬进搬出，行数通常为 0/1，成本可忽略；文档只要求「同步日志行」，未要求增量。
10. **单元测试放在 `shell.rs`/`gfx.rs`/`view/mod.rs`/`tab.rs` 的 `#[cfg(test)]` 里，而不是新建 `modules/client/tests` 文件。** 这些测试需要直接读写 `Shell` 的私有字段（`state.pending`、`app.tabs`），放在模块内最直接；`minimal_frame.rs`/`widget_ui.rs` 保持独立集成测试并已更新到新 `Render` 签名。
11. **`cargo fmt` 顺带格式化了 `modules/common` 里三个此前未格式化的文件**（`registry/mod.rs`、`registry/tile.rs`、`world/mod.rs`）。验收要求 `cargo fmt --check` 通过，且这些是纯格式改动。
12. **`GameScreen`/`GamePage`/`AppUi` 手写 `Render` 时直接按文档顺序渲染字段。** 其中 `GamePage::Game(GameScreen)` 未加 `Box`（文档明确要求删除 `Box`），clippy 的 `large_enum_variant` 告警因此保留。

## 验证结果

已实际运行并通过：

```text
cargo test -p ccineud-ui
cargo test -p ccineud-ui-macros
cargo test -p ccineud-client
cargo check --workspace --all-targets
cargo clippy -p ccineud-ui -p ccineud-ui-macros -p ccineud-client --all-targets
cargo fmt --check
cargo check -p ccineud-wasm --target wasm32-unknown-unknown
```

测试明细：`ccineud-ui` 14 + 25（含 13 个 `TabHost` 测试），`ccineud-ui-macros` 30（新增 `render = manual`、默认 `Render<R>`、`ctx_map`、生命周期改写等 8 个），`ccineud-client` 31（含 10 个 shell 测试）+ `minimal_frame` 5 + `widget_ui` 20。`minimal_frame.rs` 的欢迎页几何（标签条 26 px、卡片 360×200 居中于内容区）未改即通过。clippy 无 error；其余 warning 为视图 stub 的未使用参数、未构造的枚举变体、`InputState` 的 `new_without_default`，以及 `GamePage` 的 `large_enum_variant`（文档明确要求去掉 `Box`）。

样式检查：`cargo fmt --check` 通过；为让它通过，`modules/common` 的三个文件有纯格式改动。

## 遗留 / 下一轮

- `workspace::apply_world_update` 与视图模块（`map::render`、`schematic::render`、`hit::pick`、`ViewState::input`、`ViewCamera` 的其余方法）仍是 `todo!()`；`Client::main_loop` 继续拦截文档消息，因此运行时不可达。
- `GameScreen::bottom` 只按诊断列表生成文本行，诊断定位/着色等展示细节留给诊断轮。
- `Toolbar::on_save_as` 仍只把 `DialogRequest::SaveAs` 排入 `ShellState.dialog`，表单控件未实现，帧首只处理 `DialogRequest::Close`。
- 视图指针输入路由（`ViewState::input` 的调用点、`ViewAction` 转换）未实现，本轮按文档把 `ViewPane` 保持为纯占位控件。
