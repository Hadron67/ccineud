# 进度记录

## 本轮范围

在渲染上下文方案落地后，按用户要求收敛命名与页上下文：

- `ccineud-ui-macros`：字段属性 `ctx_map` 重命名为 `event_ctx`，`render_ctx_map` 重命名为 `render_ctx`；类型属性 `ctx` 重命名为 `event_ctx`（它只声明事件 handler 的上下文类型，渲染上下文由 `Render<R, C>` 的独立参数承担）。字段映射语法仍是 `name => Expr`；类型解析、错误信息、生成的事件 impl 参数名（`event_ctx`/`_event_ctx`）、映射生命周期（`'event_ctx0`）与单测、模块文档一并改名。
- `ccineud-client`：删除 `GameRenderContext<'a>`，`GameScreen` 用 `render_ctx = ctx => &self.data` 直接把纯数据 `GameScreenData` 作为页渲染上下文；`ViewPane` 的桥接实现改为 `Render<R, GameScreenData>`；`GameEventContext` 不变。
- `ccineud-ui`：`Click`/`Input`/`Widget` 的文档措辞由 "application context" 改为 "event context"。
- 文档：`doc/implementations.md`、`doc/client-game-basic-rendering.md` 同步属性名与上下文类型。

## 关键决策

1. **带 `render_ctx` 的类型不生成任何 `Render` 字段 where 约束。** 映射上下文是字段自己的类型；若 impl 上保留其它字段的 `Field: Render<R, C>` 环境约束，编译器会在解析 `render_with` 调用时把映射上下文的 `C` 提前统一成外层的 `C`，导致 `ViewPane: Render<R, C>` 不可满足（已用最小例子复现）。因此这类类型的字段类型必须在 derive 时具体（与事件 `event_ctx` 的既有约束一致），由函数体直接证明各字段的 Render 实现。
2. **`render_bound` 是类型属性。** derive 生成的 impl 为 `impl<R: Painter + render_bound, C: ?Sized> Render<R, C>`。`GameScreen` 声明 `render_bound = crate::view::ViewRenderer`，因为 `ViewPane` 画视图需要宿主的 `RenderApi`，而 derive 体内无法对泛型 `R` 假定额外 bound。
3. **`event_ctx`/`render_ctx` 表达式绑定父上下文为 `name`，事件侧生成 `let name = &mut *ctx;`，渲染侧生成 `let name = ctx;`。** 表达式可引用 `self`；事件侧映射字段的 where 约束只保留 `HitTest`，`mem::take` 流程不变。
4. **`__private::render_with` 用于映射字段的渲染调用。** 直接调用 `Render::render` 同样会受外层 where 约束的推断影响；经过一个泛型自由函数后由映射上下文决定 `C`。
5. **`render_ctx` 表达式可以返回引用，映射上下文类型由字段的实现推断。** `GameScreen` 写 `render_ctx = ctx => &self.data`；展开后 `render_with` 收到 `&__mapped`（`&&GameScreenData`），在 `ViewPane: Render<R, GameScreenData>` 的约束下 `C` 推断为 `GameScreenData`，实参自动解引用，因此不需要包装类型或额外标注。
6. **`Resources` 由 `HostPainter` 持有，页渲染上下文只携带页数据。** 视图绘制通过 `HostPainter::view_target()` 取得宿主绘制接口与资源；`view_target` 的资源引用不借用 `self`，可以与返回的 `&mut dyn RenderApi` 同时使用；`rect` 仍由 `ViewPane` 交给视图通道。
7. **`ViewRenderer` 定义在 `view`，`ViewPane` 的 `Render` 桥接实现放在 `shell.rs`。** 这样 `view` 不依赖 `shell`，避免模块环；`ViewRenderer` 为 `pub(crate)`，页面属性里写 `crate::view::ViewRenderer`。
8. **根渲染上下文是 `()`。** 页面自己映射出数据上下文；欢迎页/模态框/工具栏渲染不需要数据。多标签宿主各自映射，Shell 不需要任何页表或 `DocId`。
9. **`GameScreenData` 与控件树分离**：`doc/world/ids/frame/diagnostics/title/path/dirty/view/palette` 在数据上，`tab_title`/`apply_delta` 也在数据上，`GameScreen` 只保留 `new`/`sync` 和控件树。
10. **多 `TabHost` 由单元测试验证**：两个 `TabHost<GamePage>` 同帧布局并渲染，假渲染器实现 `Painter` + `RenderApi` + `ViewRenderer`，记录到的视图分别是各自页面的 `sim.time`，证明每页上下文就是自己的 `GameScreenData`，互不干扰。
11. **类型属性与字段属性共用 `event_ctx` 名字，但形式不同。** 类型上 `#[ui(event_ctx = T)]` 声明生成的 `Click<T>`/`Input<T>` impl 的事件上下文类型；字段上 `event_ctx = name => Expr` 映射子控件的事件上下文。渲染侧只有字段级 `render_ctx`，类型不需要声明渲染上下文。

## 验证结果

已实际运行并通过：

```text
cargo test -p ccineud-ui          # 14 + 25
cargo test -p ccineud-ui-macros   # 33
cargo test -p ccineud-client      # 31 + 5 + 20
cargo check --workspace --all-targets
cargo clippy -p ccineud-ui -p ccineud-ui-macros -p ccineud-client --all-targets
cargo fmt --check
cargo check -p ccineud-wasm --target wasm32-unknown-unknown
```

剩余 warning 均为既有：视图 stub 的未使用参数、未构造的枚举变体、`InputState::new_without_default` 与 `GamePage` 的 `large_enum_variant`（文档要求去掉 `Box`）。

## 遗留

- `workspace::apply_world_update` 与视图模块（`map::render`、`schematic::render`、`hit::pick`、`ViewState::input` 及相机其余方法）仍是 `todo!()`；`Client::main_loop` 继续拦截文档消息，运行时不可达。
- 事件 `event_ctx`/`render_ctx` 要求使用它们的类型在 derive 时字段类型具体；若未来需要泛型页面，需引入显式的子上下文类型参数。
- `GameScreen` 的 `render_bound` 目前只用于 `ViewPane` 的视图通道；若以后有其它需要宿主 API 的页面控件，复用同一 bound 即可。
