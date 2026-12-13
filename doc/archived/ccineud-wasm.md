# wasm 平台层与 WebGL2 欢迎页

本轮新增 `ccineud-wasm`（`modules/wasm/`）与 `web/`，把 `ccineud-client` 的欢迎页跑在浏览器里。范围是最小可运行链路：标签栏、居中的欢迎卡片、指针按下/抬起反馈；不实现协议、文档镜像、世界视图和表单。

## 双 bin 与文件布局

```text
modules/wasm/
├── Cargo.toml
└── src/
    ├── lib.rs               # crate 文档、wasm32-only frontend、server_boot
    ├── frontend/
    │   ├── mod.rs           # Front、全局状态、init/resize/frame/pointer
    │   ├── imports.rs       # env extern 声明与安全包装
    │   ├── render.rs        # Renderer: RenderApi + TextMetrics + ClientHost
    │   └── abi.rs           # 状态码、GL 常量、输入 tag、颜色转换
    └── bin/
        ├── front.rs         # #[no_mangle] 导出 + 空 main
        └── server.rs        # ccineud_server_boot + 空 main
```

`ccineud-front` 在主线程运行 `Client`，`ccineud-server` 是 worker 占位：只导出 `ccineud_server_boot() -> u32`（返回 `1`）。两个 `fn main()` 都是空占位，不会被自动执行；初始化只走显式导出函数。前端 ABI 的 `#[no_mangle]` 包装只放在 `front.rs`，所以 worker 二进制不会导出前端钩子。

全局状态是 `OnceLock<Mutex<Option<Front>>>`，`Front { client, renderer, pending_events }`。浏览器回调只把事件入队，真正运行客户端的是 `frame`；`JS → wasm` 的导入内不回调任何 wasm 导出，因此不存在锁重入。

## 前端导出 ABI

全部返回 `u32` 状态：`0` OK、`1` 尚未初始化、`2` 参数非法、`3` 渲染器初始化失败。

```text
ccineud_init(width: f32, height: f32, scale: f32) -> u32
ccineud_resize(width: f32, height: f32, scale: f32) -> u32
ccineud_frame(now_millis: f64) -> u32
ccineud_pointer_move(x: f32, y: f32) -> u32
ccineud_pointer_button(x: f32, y: f32, button: u32, pressed: u32, modifiers: u32) -> u32
ccineud_pointer_leave() -> u32
```

`ccineud_init` 用四个空 `Registry` 构造 `ResourcePack`，再构造 `Client` 与 `Renderer`，并把初始尺寸作为 `ClientEvent::Resized` 入队；`Client::new` 的 viewport 是零尺寸，不入队的话首帧不会绘制。`ccineud_resize` 同样入队。`ccineud_frame` 在入口只保留一个 `Clock`，drain 事件队列后调用 `Client::main_loop`。

输入 tag：按钮 `0` Primary、`1` Secondary、`2` Middle；modifiers 位 `1` shift、`2` ctrl、`4` alt、`8` meta；`CursorIcon` 的数值与 `ccineud-client` 枚举顺序一致。

## `env` 导入

所有平台调用集中在 `frontend/imports.rs`，模块名 `env`。JS 只做参数转接，不保存 wasm 指针；每次调用都从 `instance.exports.memory.buffer` 重建视图，因为 `memory.grow` 会让旧视图失效。

GL 状态与绘制：

```text
gl_create_shader(kind) -> u32
gl_shader_source(shader, ptr, len)
gl_compile_shader(shader)
gl_get_shader_parameter(shader, pname) -> i32
gl_create_program() -> u32
gl_attach_shader(program, shader)
gl_link_program(program)
gl_get_program_parameter(program, pname) -> i32
gl_use_program(program)
gl_get_uniform_location(program, ptr, len) -> u32
gl_uniform_matrix_4fv(location, transpose, ptr)
gl_create_buffer() -> u32
gl_bind_buffer(target, buffer)
gl_buffer_data(target, ptr, byte_len, usage)
gl_create_vertex_array() -> u32
gl_bind_vertex_array(vao)
gl_enable_vertex_attrib_array(index)
gl_vertex_attrib_pointer(index, size, type, normalized, stride, offset)
gl_draw_arrays(mode, first, count)
gl_enable(cap)
gl_disable(cap)
gl_depth_func(func)
gl_clear_color(r, g, b, a)
gl_clear(mask)
gl_viewport(x, y, w, h)
gl_blend_func(sf, df)
gl_create_texture() -> u32
gl_bind_texture(target, texture)
gl_tex_parameteri(target, pname, value)
gl_tex_image_2d(target, level, internalformat, width, height, border, format, type, ptr)
gl_delete_texture(texture)
set_cursor(icon)
```

字体缝是唯一非 WebGL 的调用：

```text
measure_text(ptr, len, size) -> f32
text_raster(ptr, len, size, scale) -> u32
text_raster_width(handle) -> f32
text_raster_height(handle) -> f32
text_raster_baseline(handle) -> f32
text_raster_pixel_width(handle) -> u32
text_raster_pixel_height(handle) -> u32
text_raster_pixels_len(handle) -> u32
text_raster_pixels(handle, out_ptr, out_len)
text_raster_release(handle)
```

`gl_create_*` 返回 JS 句柄表下标，`0` 表示失败。`webgl.js` 维护六张表（shader/program/buffer/VAO/texture/uniform location）和一张文本光栅表；`gl_delete_texture` 清槽。

## WebGL2 渲染器

`Renderer` 实现 `RenderApi + TextMetrics + ClientHost`，由 `Front` 长期持有。两个 GLSL 300 es 程序，各带一个 `uniform mat4 u_transform`：

- shape 顶点 `[x, y, z, w, r, g, b, a]`，每顶点 8 个 f32；
- text 顶点 `[x, y, u, v, r, g, b, a]`，每顶点 8 个 f32。

属性位置用 `layout(location = N)` 固定，不查 location。顶点给在当前空间：屏幕矩阵下就是逻辑像素（y 向下、z 进深度）。顶点着色器做 `gl_Position = u_transform * a_pos`（shape 直接乘四维坐标，text 补 `z = 0, w = 1`），矩阵乘法、齐次除法、`w <= 0` 与越界裁剪都由顶点着色器与 GL 完成，Rust 不再变换、过滤或整组丢弃顶点；尾组不足一个三角形/线段时仍不提交。片元输出 `vec4(v_color.rgb, v_color.a * texture(u_texture, v_uv).a)`，文字纹理只提供 alpha。混合为 `SRC_ALPHA / ONE_MINUS_SRC_ALPHA`，深度函数 `LEQUAL`，初始深度关闭。

`u_transform` 在链接后各查一次位置（任一取不到即渲染器初始化失败），每次 `draw`/`draw_text` 在 `use_program` 后用 `gl_uniform_matrix_4fv` 按列主序上传（`transpose = 0`，与 GLSL `mat4` 内存布局一致），因此当前变换变化不需要在 Rust 侧做矩阵乘法。

文本缓存按 `(text, size, viewport.scale)` 命中，最多 64 条；满时删除最旧纹理。锚点与 quad 都留在当前空间：按 `TextAlign` 在逻辑像素下求左边界，quad 顶边为 `anchor_y - baseline`，六个角点写 `w = 1` 后直接上传，由同一矩阵变换；`TextRun.pos.w` 不参与。像素首行是文字顶部，因此顶边 `v = 0`、底边 `v = 1`。`TextMetrics::measure` 的宽来自 `measure_text`、高取 `size`。

`begin_frame` 保存 viewport 并用 `width * scale` 调 `gl_viewport`；`end_frame`/`send` 是 no-op（本轮没有连接）；`set_cursor` 转发导入。`HostPainter` 只负责把 UI 的 rect/line/text 变成当前空间的 `RenderApi` 顶点与文本调用；矩阵乘法、齐次除法与文本随矩阵的变换都在顶点着色器完成。

## 文本光栅缝

WebGL2 没有字形光栅器，文字是唯一由 Canvas2D 产生像素的图元。JS 用 `${size * scale}px sans-serif` 把白色文字画到透明画布，返回逻辑宽高、百分比基线、像素宽高和 RGBA 像素；wasm 取像素后创建纹理、上传并画 quad。这里 Canvas2D 只做字体光栅，不承担任何 UI 绘制。

`measure_text` 与 `text_raster` 使用同一个字体字符串：`measure_text` 以 `${size * scale}px` 测量后除以 `scale`，`text_raster` 用同一字符串绘制并把尺寸换算回逻辑像素。由于 `measure_text` 的 ABI 只有 `size`（没有 `scale` 参数），JS 侧通过闭包读取当前 DPR，而不是靠 wasm 传第二个尺寸。这个选择保证测量与光栅使用同一字体族和同一 DPR。

## 构建与运行

```bash
cargo test --workspace
cargo build -p ccineud-wasm --target wasm32-unknown-unknown --release --bins
node web/build.mjs
node web/smoke.mjs
node web/serve.mjs   # 127.0.0.1:8099
```

`web/build.mjs` 运行同一条 cargo 命令，并把 `ccineud-front.wasm`、`ccineud-server.wasm` 拷到 `web/pkg/`；`web/pkg/` 已加入 `.gitignore`。页面必须经 HTTP 提供，`web/serve.mjs` 为零依赖静态服务器：`.wasm` 返回 `application/wasm`，`cache-control: no-store`，并阻止目录穿越。

`web/smoke.mjs` 用 Node mock 全部 42 个 `env` 导入实例化 front：断言导入/导出集合、`init(800,600,1)` 与 `frame` 成功、首帧发生 shape 与 text 绘制、shader 源码为 GLSL 300 es 且两个顶点 shader 都含 `u_transform`、GL 句柄非零且稳定、每次绘制前上传 800×600 的屏幕矩阵、文本顶点是逻辑像素（quad 宽高等于 mock 的度量结果）、纹理上传发生；随后实例化 server 并断言 boot 返回 `1`、两个实例的 memory 不同。

## Headless 验证

本机用 Edge headless（SwiftShader）验证：

```bash
"/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge" \
  --headless=new --no-sandbox --use-angle=swiftshader \
  --enable-unsafe-swiftshader --disable-gpu \
  --window-size=1280,720 --virtual-time-budget=5000 \
  --screenshot=/tmp/ccineud-webgl.png http://127.0.0.1:8099/
```

`--dump-dom` 应看到 `body[data-status="ready"]` 且 `#error` 带 `hidden`。截图应显示顶部标签栏“欢迎”、居中的 360×200 欢迎卡片，以及 `ccineud`、`新建文档`、`打开文档`。按住按钮时整行填充 `theme.accent` 蓝色，抬起后恢复；本轮按钮 handler 为空，不产生请求。

## 限制与本轮边界

- 只支持单行文本；`fillText` 不处理换行，`TextRun` 没有 baseline 字段，固定 alphabetic 基线。
- `Primitive::Lines` 使用 WebGL 固定 1 像素线宽；粗线必须由调用方拆三角形，UI 的 `Painter::line` 已经这样做。
- WebGL2 是硬要求，不提供 WebGL1/Canvas2D 回退；context 创建失败或 shader 失败时显示错误覆盖层并停帧。
- 顶点裁剪与齐次除法交给 GL：Rust 不再按 `w <= 0` 或非有限坐标过滤整组；文本锚点按点处理（`TextRun.pos.w` 不参与），对齐在矩阵之前施加，文本随矩阵旋转/缩放。
- 只接 resize、指针移动/按下/抬起/离开与时钟；没有键盘、文本输入、滚轮和 IME。
- 没有 WebSocket/消息协议、`Connected`/`Message` 事件、worker 与前端通信、资源包加载；`Client::main_loop` 收到文档类消息时显示最小 failure 状态，不调用 `workspace::apply`。
- 没有文档镜像、世界/单线图视图、游戏标签与游戏面板；欢迎页两个按钮的 handler 为空，对话框与请求留待服务端/表单轮次。
- `Dialog<T>`、`workspace::apply`、游戏面板 handler 和未实现控件仍保留 `todo!()`；本轮由空 workspace、`DialogState::None` 和文档消息拦截保证不可达。

## 设计取舍

- 不用 wasm-bindgen、不引入 npm 依赖：Rust 用 `#[link(wasm_import_module = "env")] extern "C"` 声明导入，JS 用 `WebAssembly.instantiate` 的 `env` 对象提供。所有 WebGL 状态与绘制都从 wasm 发起。
- `unsafe` 只出现在 `frontend/imports.rs` 的 extern 声明/调用（文件级 `allow`）和两个 bin 的 `#[no_mangle]` 导出函数（逐函数 `allow`）；`lib.rs`、`frontend/mod.rs`、`render.rs`、`abi.rs` 不含 `unsafe`。没有 `Rc`、`Arc`、`Cell`、`RefCell`。
- WebGL2-first：`RenderApi` 以投影矩阵、齐次坐标和 clip 空间为中心，WebGL2 顶点着色器能直接消费；Canvas2D 没有顶点着色器，先做 Canvas2D 后端反而要在 JS 或 Rust 里重做透视除法、深度与三角形装配，而且未来三维地图仍要 WebGL2。Canvas2D 仅保留为字形光栅器，UI 绘制始终由 wasm 的 WebGL 渲染器完成。
- 矩阵乘法、齐次除法与裁剪在顶点着色器/GL 完成：Rust 只按当前空间（屏幕矩阵下即逻辑像素）打包顶点与文本 quad 并上传 `u_transform`，文本与几何共用同一矩阵，因此文本也会随视图矩阵旋转、缩放。
- GL 对象释放：文档没有 `gl_delete_shader`/`gl_delete_program` 导入，编译/链接失败时由 JS 删除对象并打印 info log；wasm 通过 `get_*_parameter` 判定失败并返回状态 `3`。
