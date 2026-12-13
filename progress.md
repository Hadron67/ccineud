# 进度记录

## 本轮范围

把 wasm 渲染器的坐标变换移到 WebGL 顶点着色器：Rust 只打包当前空间的顶点与文本 quad，矩阵乘法、齐次除法与裁剪交给 shader/GL；同步修正 `doc/ccineud-wasm.md` 与 `doc/implementations.md`。

- `ccineud-wasm`：新增 `gl_get_uniform_location`/`gl_uniform_matrix_4fv` 导入；两个顶点着色器各加 `uniform mat4 u_transform`；shape 顶点改为 `[x, y, z, w, r, g, b, a]`（8 个 f32，`a_pos` 为 `vec4`），text 仍 8 个 f32 但坐标是当前空间的逻辑像素；`Renderer` 保存展平矩阵与两个 uniform location，每次绘制前上传；删除 Rust 侧的 `Mat4::transform`、按 `w` 除法与 `valid` 过滤。
- `web`：`webgl.js` 增加 uniform location 句柄表与两个导入；`smoke.mjs` mock 42 个导入，断言矩阵上传（列主序、不转置、屏幕矩阵数值）、两个顶点 shader 含 `u_transform`、文本 quad 为逻辑像素宽高。
- `ccineud-client`：仅注释调整 `TextAlign`/`TextRun.pos` 的语义（对齐发生在当前空间、矩阵之前；文本锚点是点）。
- 文档：`ccineud-wasm.md` 的导入表、渲染器、smoke、限制与设计取舍，以及 `implementations.md` 的 wasm 段，都改为 shader 侧变换。

## 架构决策

- 顶点是当前空间的四维射影坐标，屏幕矩阵下即逻辑像素；`gl_Position = u_transform * a_pos`，shape 保留 `w`，text 用 `w = 1` 的 quad 参与同一矩阵。
- 文本对齐与 baseline 偏移在矩阵之前按逻辑像素施加，因此文本随矩阵旋转/缩放；`TextRun.pos.w` 不参与。
- 裁剪、`w <= 0` 与透视除法交给 GL，Rust 不再逐顶点过滤；尾组不足一个三角形/线段时仍不提交。
- `u_transform` 在链接后各查一次位置，绘制前按列主序上传（`transpose = 0`）；本轮不做 uniform 去重缓存。

## 验证结果

已实际运行并通过：

```text
cargo test --workspace
cargo check --workspace --all-targets
cargo check -p ccineud-wasm --target wasm32-unknown-unknown
cargo build -p ccineud-wasm --target wasm32-unknown-unknown --release --bins
cargo clippy -p ccineud-client -p ccineud-wasm --all-targets
rustfmt --edition 2021 --check modules/wasm/src/frontend/imports.rs modules/wasm/src/frontend/render.rs modules/client/src/gfx.rs
node web/build.mjs && node web/smoke.mjs
```

测试明细：workspace 全绿（`ccineud-client` 库 19 + `minimal_frame` 5 + `widget_ui` 20 等既有用例继续通过），`smoke ok`。clippy 只报既有的框架期 warning（`ccineud-client` 未使用桩、`ccineud-common` 的 large_enum_variant、`tex_image_2d` 参数过多），无新增 error。

浏览器验证：`node web/serve.mjs` 后 Edge headless（`--headless=new --no-sandbox --user-data-dir=/tmp/ccineud-edge --use-angle=swiftshader --enable-unsafe-swiftshader --disable-gpu --window-size=1280,720 --virtual-time-budget=5000`）截图仍显示标签栏“欢迎”和居中的 360×200 欢迎卡片，`body[data-status="ready"]`；屏幕矩阵下输出与改动前一致。Edge 仍打印同步/SSL 网络错误，不影响页面加载与截图。

## 与文档的偏移 / 遗留

- 文本对齐现在是“当前空间、矩阵之前”的语义（`RenderApi` 注释已同步）；只有旋转/缩放矩阵才会与旧的屏幕空间对齐不同，本轮 UI 只用屏幕矩阵，视觉不变。
- `TextRun.pos.w` 不再参与文本 quad；当前调用方都传 `Vec4::point`。
- 不再在 Rust 侧过滤 `w <= 0`/非有限顶点：异常顶点由 GL 裁剪，NaN 输入会使对应图元不可见。
- 每次 `draw`/`draw_text` 都上传一次矩阵，未做“变换未变则跳过”的缓存；后续 draw 数变大再加。
