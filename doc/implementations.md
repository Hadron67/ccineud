# 实现细节文档

整个游戏在web前端实现。计算核心用Rust实现，编译成wasm。前端用typescript。

目录：
- `ccineud-core/`：仿真计算的核心实现的crate。必须支持编译成wasm
- `ccineud-wasm/`：实现所有需要从javascript端调用的绑定函数的crate
- `web/js/`：typescript前端代码
- `doc/`：文档

尚未确定：如何渲染游戏的ui？可选：
* 用html，优点：可读性强，支持广泛；缺点：电路图等不容易在html中实现，电路图大了之后可能卡顿
* 用webgl或webgpu
