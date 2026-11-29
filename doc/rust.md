# Rust语言相关实现细节

本文只记录无法从其他文档的伪代码直接落成 Rust 的类型与接口；其余类型、模块与语义按架构文档直译。重点是 `Mat`、`&Mat`、视图与借用这些在 Rust 里必须明确写出来的部分。

## 复数类型

自己实现，不引入 `num-complex`：

```rust
#[repr(C)]
#[derive(Copy, Clone, Default, Debug, PartialEq)]
pub struct Complex<T> {
    pub re: T,
    pub im: T,
}

impl<T: Copy + Add<Output = T>> Add for Complex<T> { ... }
impl<T: Copy + Sub<Output = T>> Sub for Complex<T> { ... }
impl<T: Copy + Mul<Output = T> + Add<Output = T> + Sub<Output = T>> Mul for Complex<T> { ... }
impl<T: Copy + Neg<Output = T>> Neg for Complex<T> { ... }
// AddAssign / SubAssign / MulAssign 同样逐字段实现
```

- 实际只实例化 `Complex<f64>`。`Div`、`conj`、`abs`、`exp`、`from_polar`、`arg` 直接对 `Complex<f64>` 实现，不写泛型版。
- 除法用 Smith 算法（按模较大的分量归一），`abs` 用 `hypot`，避免 `|re|`、`|im|` 同时很大或很小时上溢/下溢。
- 不实现 `Eq`/`Ord`/`Hash`；需要排序时用 `f64::total_cmp`。
- 复量在快照与接口上一律拆成相邻两个 `f64`（先实部后虚部），不把 `&[Complex<f64>]` 重解释成 `&[f64]`，因此不需要 `unsafe`。

## 实/复标量

两个通道的装配与求解代码按标量域各生成一份：`f64` 与 `Complex<f64>` 各单态化一次，运行期不用 `dyn Scalar`。用一个小 trait 收住运算与 `conj`/`abs`/`from_f64` 即可；`Div` 与超越函数只对 `Complex<f64>` 特化。`Complex` 的额外实现不泄漏到界面层与快照层。

## 数组与矩阵

矩阵统一行优先、紧凑存储；需要借用子块时用带 stride 的视图。`Mat` 是拥有数据的稠密矩阵，`MatView` 是借用视图，二者不能混用。

```rust
pub struct Mat {
    pub rows: u32,
    pub cols: u32,
    pub data: Vec<f64>,          // 行优先，len == rows * cols
}

pub struct ArrayView<'a, T> {
    pub arr: &'a [T],            // 从窗口起点开始；偏移由调用方先切好
    pub size: usize,
    pub stride: usize,
}

pub struct ArrayViewMut<'a, T> { ... }

pub struct MatView<'a, T> {
    pub arr: &'a [T],
    pub size: [usize; 2],        // [rows, cols]
    pub stride: [usize; 2],      // [行步长, 列步长]；紧凑行优先即 [cols, 1]
}

pub struct MatViewMut<'a, T> { ... }
```

- `ArrayView`：第 `i` 个元素在 `arr[i * stride]`，要求 `size == 0` 或 `(size - 1) * stride < arr.len()`。只支持正向步长；`arr` 从窗口起点开始，所以不需要单独的 `offset` 字段。
- `MatView`：`(i, j)` 在 `arr[i * stride[0] + j * stride[1]]`，`arr` 从 `(0, 0)` 开始；紧凑行优先的 stride 是 `[cols, 1]`。`size` 任一维为 0 时是空视图，不访问 `arr`。
- 构造时做长度检查（`checked_mul`/`checked_add`）；内部视图用 `debug_assert!`，对外构造返回 `Option`。`get(i, j)` 先查边界；热循环里可以只 `debug_assert!` 后直接下标，越界属于程序错误，不由用户输入触发。
- `MatViewMut` 不允许重叠：`subview`/`row_mut`/`col_mut`/`split_rows_mut` 用 `split_at_mut` 或 `chunks_exact_mut` 切分，不从同一 `&mut [T]` 造两个可能相交的视图；只读视图可以重叠。
- `Mat::view()` 给出紧凑视图；`MatView::as_slice()` 只在 `stride == [cols, 1]` 时返回 `Some(&[T])`，非紧凑视图不提供“好像连续”的切片。
- `Mat` 的维度用 `u32`，索引用 `usize`；`rows as usize * cols as usize` 先 `checked_mul`。`Mat::try_new` 校验 `data.len() == rows * cols`。
- 小稠密矩阵的乘法、转置、加减与逐位 `PartialEq`（供测试与分级探针）都在 `linalg::dense` 里；不引入 BLAS，`Mat` 规模由元件端口数与界面分量数决定。

## `&Mat` 与返回值借用

架构文档里的 `&Mat`、`&[f64]` 在 Rust 里分别对应“拥有数据的 `Mat` 的共享借用”与“`Work` 中预分配缓冲的借用”，签名里的生命周期必须写出来：

```rust
fn sources<'a>(&self, ctx: SourceCtx<'a>) -> (&'a [f64], &'a Mat)
```

- `Mat` 有明确的所有者：`Work`/`Numeric`/`Compiled` 里的缓冲。返回 `&Mat` 时，生命周期只能绑定到上下文，不能绑定到 `self`。
- 若返回的是矩阵的一部分（界面 Jacobian 的块、`H_y` 的子块），类型用 `MatView<'a, T>` 而不是 `&Mat`；`MatView` 能表示非连续 stride，`&Mat` 不能。选 `&Mat` 还是 `MatView` 由接口决定，不要在同一层混用。
- 一次求值要同时返回多个矩阵时，在实现里先把 `ctx.work` 解构成互不重叠的字段，再分别返回：

```rust
fn residual<'a>(&self, ctx: ResidualCtx<'a>) -> (&'a [f64], &'a Mat, &'a Mat) {
    let ResidualCtx { source, .. } = ctx;
    let Work { f, dfdu, dfdy, .. } = source.work;
    // 写 f、dfdu、dfdy，然后返回
    (&f[..], &*dfdu, &*dfdy)
}
```

- 先算全部 `z`、再统一算 `y`、再算残差：接口层把 `sources` 返回的 `z` 先拷进全局 `z` 缓冲，再调 `residual`，所以不会同时持有同一个 `Work` 的两份可变借用。若想省这次拷贝，可把 `sources` 改成直接写 `ctx.z_out: &'a mut [f64]`，不返回切片；语义相同，选一种在 `ElementOp` 上定死。
- 这些返回借用都指向预分配缓冲，求值路径不分配；`MatView` 不拥有数据，不能返回临时构造的视图，`Mat` 可以拥有数据但也不要把临时 `Mat` 借出后丢掉。

## 静态字符串

`ElementSpec` 里的 `name`/`unit` 若要保持 `&'static str`，内置变体没问题；`Dynamic` 变体需要运行时名字时改用 `Cow<'static, str>`（静态字面量不分配），否则声明无法由动态元件填写。`ColumnCode` 用稳定枚举，不用字符串。

## 其余

`Slab`、`Set`、`ElementData`、`Box<dyn ElementOp>`、`Vec`/`Option`/`Range` 等都能按架构文档直接写成 Rust；`clone_box` 与“含 `Dynamic` 的网表不能直接序列化”也已在架构文档中限定，不需要另立类型。本文件不再展开这些。
