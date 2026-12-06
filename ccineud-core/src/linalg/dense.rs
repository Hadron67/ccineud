//! Dense row-major matrices and small dense LU.
//!
//! `Mat` owns its data; [`MatView`] and [`ArrayView`] are borrowing windows
//! with an explicit stride and never own anything. The dense routines here are
//! used for small systems only: element parameter matrices, the static
//! analysis of mutual networks, interface Jacobians and `H_y`.

use crate::field::Scalar;

/// Owned dense matrix, row-major and compact.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Mat {
    /// Row count.
    pub rows: u32,
    /// Column count.
    pub cols: u32,
    /// Row-major data, `len() == rows * cols`.
    pub data: Vec<f64>,
}

impl Mat {
    /// Row-major length of a `rows x cols` matrix, if it fits in `usize`.
    pub fn len_of(rows: u32, cols: u32) -> Option<usize> {
        (rows as usize).checked_mul(cols as usize)
    }

    /// Zero matrix.
    pub fn zeros(rows: u32, cols: u32) -> Mat {
        let len = Mat::len_of(rows, cols).expect("matrix dimensions overflow usize");
        Mat {
            rows,
            cols,
            data: vec![0.0; len],
        }
    }

    /// Matrix with every entry set to `value`.
    pub fn filled(rows: u32, cols: u32, value: f64) -> Mat {
        let mut m = Mat::zeros(rows, cols);
        m.data.fill(value);
        m
    }

    /// Resizes to `rows x cols` and zeroes every entry, reusing the existing
    /// buffer. This is the in-place counterpart of [`Mat::zeros`] for scratch
    /// matrices: once the buffer has grown to the largest size seen, later
    /// calls do not allocate.
    pub fn resize_zeroed(&mut self, rows: u32, cols: u32) {
        let len = Mat::len_of(rows, cols).expect("matrix dimensions overflow usize");
        self.data.resize(len, 0.0);
        self.data.fill(0.0);
        self.rows = rows;
        self.cols = cols;
    }

    /// Identity matrix.
    pub fn identity(n: u32) -> Mat {
        let mut m = Mat::zeros(n, n);
        for i in 0..n as usize {
            m.data[i * n as usize + i] = 1.0;
        }
        m
    }

    /// Validates that `data.len() == rows * cols`.
    pub fn try_new(rows: u32, cols: u32, data: Vec<f64>) -> Option<Mat> {
        if data.len() == Mat::len_of(rows, cols)? {
            Some(Mat { rows, cols, data })
        } else {
            None
        }
    }

    /// Builds a matrix from row slices (all rows must have the same length).
    pub fn from_rows(rows: &[&[f64]]) -> Option<Mat> {
        let nrows = rows.len() as u32;
        let ncols = rows.first().map_or(0, |r| r.len()) as u32;
        let mut data = Vec::with_capacity(Mat::len_of(nrows, ncols)?);
        for row in rows {
            if row.len() as u32 != ncols {
                return None;
            }
            data.extend_from_slice(row);
        }
        Mat::try_new(nrows, ncols, data)
    }

    /// Row count as `usize`.
    #[inline]
    pub fn nrows(&self) -> usize {
        self.rows as usize
    }

    /// Column count as `usize`.
    #[inline]
    pub fn ncols(&self) -> usize {
        self.cols as usize
    }

    /// Whether the matrix has no entries.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Checked access.
    #[inline]
    pub fn get(&self, row: usize, col: usize) -> Option<&f64> {
        if row < self.nrows() && col < self.ncols() {
            Some(&self.data[row * self.ncols() + col])
        } else {
            None
        }
    }

    /// Checked mutable access.
    #[inline]
    pub fn get_mut(&mut self, row: usize, col: usize) -> Option<&mut f64> {
        let ncols = self.ncols();
        if row < self.nrows() && col < ncols {
            Some(&mut self.data[row * ncols + col])
        } else {
            None
        }
    }

    /// Unchecked access for hot loops; out-of-bounds is a programming error.
    #[inline]
    pub fn at(&self, row: usize, col: usize) -> f64 {
        debug_assert!(row < self.nrows() && col < self.ncols());
        self.data[row * self.ncols() + col]
    }

    /// Writes one entry; out-of-bounds is a programming error.
    #[inline]
    pub fn set(&mut self, row: usize, col: usize, value: f64) {
        debug_assert!(row < self.nrows() && col < self.ncols());
        let ncols = self.ncols();
        self.data[row * ncols + col] = value;
    }

    /// Adds to one entry.
    #[inline]
    pub fn add_at(&mut self, row: usize, col: usize, value: f64) {
        debug_assert!(row < self.nrows() && col < self.ncols());
        let ncols = self.ncols();
        self.data[row * ncols + col] += value;
    }

    /// Borrows row `row` as a strided array view.
    pub fn row(&self, row: usize) -> ArrayView<'_, f64> {
        let ncols = self.ncols();
        ArrayView {
            arr: &self.data[row * ncols..][..ncols],
            size: ncols,
            stride: 1,
        }
    }

    /// Borrows column `col` as a strided array view.
    pub fn col(&self, col: usize) -> ArrayView<'_, f64> {
        ArrayView {
            arr: &self.data[col..],
            size: self.nrows(),
            stride: self.ncols(),
        }
    }

    /// Mutably borrows row `row`.
    pub fn row_mut(&mut self, row: usize) -> ArrayViewMut<'_, f64> {
        let ncols = self.ncols();
        ArrayViewMut {
            arr: &mut self.data[row * ncols..][..ncols],
            size: ncols,
            stride: 1,
        }
    }

    /// Compact view of the whole matrix.
    pub fn view(&self) -> MatView<'_, f64> {
        MatView {
            arr: &self.data,
            size: [self.nrows(), self.ncols()],
            stride: [self.ncols(), 1],
        }
    }

    /// Compact mutable view of the whole matrix.
    pub fn view_mut(&mut self) -> MatViewMut<'_, f64> {
        let rows = self.rows as usize;
        let cols = self.cols as usize;
        MatViewMut {
            arr: &mut self.data,
            size: [rows, cols],
            stride: [cols, 1],
        }
    }

    /// Contiguous slice.
    #[inline]
    pub fn as_slice(&self) -> &[f64] {
        &self.data
    }

    /// Transpose.
    pub fn transpose(&self) -> Mat {
        let mut out = Mat::zeros(self.cols, self.rows);
        for i in 0..self.nrows() {
            for j in 0..self.ncols() {
                out.set(j, i, self.at(i, j));
            }
        }
        out
    }

    /// Matrix product, `None` on dimension mismatch.
    pub fn mul(&self, rhs: &Mat) -> Option<Mat> {
        if self.cols != rhs.rows {
            return None;
        }
        let mut out = Mat::zeros(self.rows, rhs.cols);
        self.mul_add_into(rhs, &mut out);
        Some(out)
    }

    /// `out = self * rhs`, dimensions mutable.
    pub fn mul_add_into(&self, rhs: &Mat, out: &mut Mat) {
        debug_assert_eq!(self.cols, rhs.rows);
        debug_assert_eq!(out.rows, self.rows);
        debug_assert_eq!(out.cols, rhs.cols);
        let m = self.nrows();
        let k = self.ncols();
        let n = rhs.ncols();
        out.data.fill(0.0);
        for i in 0..m {
            for p in 0..k {
                let a = self.at(i, p);
                if a == 0.0 {
                    continue;
                }
                for j in 0..n {
                    let b = rhs.at(p, j);
                    if b != 0.0 {
                        out.add_at(i, j, a * b);
                    }
                }
            }
        }
    }

    /// Entrywise sum, `None` on dimension mismatch.
    pub fn add(&self, rhs: &Mat) -> Option<Mat> {
        if self.rows != rhs.rows || self.cols != rhs.cols {
            return None;
        }
        let mut out = self.clone();
        for (o, r) in out.data.iter_mut().zip(&rhs.data) {
            *o += *r;
        }
        Some(out)
    }

    /// Entrywise difference, `None` on dimension mismatch.
    pub fn sub(&self, rhs: &Mat) -> Option<Mat> {
        if self.rows != rhs.rows || self.cols != rhs.cols {
            return None;
        }
        let mut out = self.clone();
        for (o, r) in out.data.iter_mut().zip(&rhs.data) {
            *o -= *r;
        }
        Some(out)
    }

    /// Swaps two rows in place.
    pub fn swap_rows(&mut self, a: usize, b: usize) {
        debug_assert!(a < self.nrows() && b < self.nrows());
        if a == b {
            return;
        }
        let ncols = self.ncols();
        for j in 0..ncols {
            self.data.swap(a * ncols + j, b * ncols + j);
        }
    }

    /// Scales every entry by `factor` in place.
    pub fn scale(&mut self, factor: f64) {
        for v in &mut self.data {
            *v *= factor;
        }
    }

    /// Copies the contents of `other`, requiring the same dimensions.
    pub fn copy_from(&mut self, other: &Mat) {
        debug_assert_eq!(self.rows, other.rows);
        debug_assert_eq!(self.cols, other.cols);
        self.data.copy_from_slice(&other.data);
    }

    /// Fills every entry with `value`.
    pub fn fill(&mut self, value: f64) {
        self.data.fill(value);
    }
}

/// Strided read-only view of a one-dimensional array.
#[derive(Copy, Clone, Debug)]
pub struct ArrayView<'a, T> {
    /// Backing slice, starting at the first element of the window.
    pub arr: &'a [T],
    /// Number of logical elements.
    pub size: usize,
    /// Distance between consecutive elements.
    pub stride: usize,
}

impl<'a, T> ArrayView<'a, T> {
    /// Builds a view, checking that it lies inside `arr`.
    pub fn new(arr: &'a [T], size: usize, stride: usize) -> Option<Self> {
        if size == 0 {
            return Some(ArrayView { arr, size, stride });
        }
        if stride == 0 {
            return None;
        }
        let reach = size.checked_sub(1)?.checked_mul(stride)?;
        if reach < arr.len() {
            Some(ArrayView { arr, size, stride })
        } else {
            None
        }
    }

    /// Number of elements.
    #[inline]
    pub fn len(&self) -> usize {
        self.size
    }

    /// Whether the view is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Checked access.
    #[inline]
    pub fn get(&self, index: usize) -> Option<&T> {
        if index < self.size {
            Some(&self.arr[index * self.stride])
        } else {
            None
        }
    }
}

impl<'a, T: Copy> ArrayView<'a, T> {
    /// Copies the viewed elements out in order.
    pub fn to_vec(&self) -> Vec<T> {
        (0..self.size).map(|i| self.arr[i * self.stride]).collect()
    }
}

impl<'a, T> IntoIterator for ArrayView<'a, T> {
    type Item = &'a T;
    type IntoIter = ArrayViewIter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        ArrayViewIter { view: self, pos: 0 }
    }
}

/// Iterator over an [`ArrayView`].
#[derive(Clone, Debug)]
pub struct ArrayViewIter<'a, T> {
    view: ArrayView<'a, T>,
    pos: usize,
}

impl<'a, T> Iterator for ArrayViewIter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos < self.view.size {
            let item = &self.view.arr[self.pos * self.view.stride];
            self.pos += 1;
            Some(item)
        } else {
            None
        }
    }
}

/// Strided mutable view of a one-dimensional array.
#[derive(Debug)]
pub struct ArrayViewMut<'a, T> {
    /// Backing slice, starting at the first element of the window.
    pub arr: &'a mut [T],
    /// Number of logical elements.
    pub size: usize,
    /// Distance between consecutive elements.
    pub stride: usize,
}

impl<'a, T> ArrayViewMut<'a, T> {
    /// Builds a view, checking that it lies inside `arr`.
    pub fn new(arr: &'a mut [T], size: usize, stride: usize) -> Option<Self> {
        if size == 0 {
            return Some(ArrayViewMut { arr, size, stride });
        }
        if stride == 0 {
            return None;
        }
        let reach = size.checked_sub(1)?.checked_mul(stride)?;
        if reach < arr.len() {
            Some(ArrayViewMut { arr, size, stride })
        } else {
            None
        }
    }

    /// Number of elements.
    #[inline]
    pub fn len(&self) -> usize {
        self.size
    }

    /// Whether the view is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Checked access.
    #[inline]
    pub fn get(&self, index: usize) -> Option<&T> {
        if index < self.size {
            Some(&self.arr[index * self.stride])
        } else {
            None
        }
    }

    /// Checked mutable access.
    #[inline]
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index < self.size {
            Some(&mut self.arr[index * self.stride])
        } else {
            None
        }
    }

    /// Mutable sub-view starting at element `offset`.
    pub fn subview_mut(self, offset: usize, size: usize) -> Option<Self> {
        if offset > self.size || offset.checked_add(size)? > self.size {
            return None;
        }
        let arr = &mut self.arr[offset * self.stride..];
        ArrayViewMut::new(arr, size, self.stride)
    }
}

/// Strided read-only view of a two-dimensional matrix.
#[derive(Copy, Clone, Debug)]
pub struct MatView<'a, T> {
    /// Backing slice, starting at entry `(0, 0)` of the window.
    pub arr: &'a [T],
    /// `[rows, cols]`.
    pub size: [usize; 2],
    /// `[row stride, column stride]`; compact row-major is `[cols, 1]`.
    pub stride: [usize; 2],
}

impl<'a, T> MatView<'a, T> {
    /// Builds a view, checking that all reached entries lie inside `arr`.
    pub fn new(arr: &'a [T], size: [usize; 2], stride: [usize; 2]) -> Option<Self> {
        if size[0] == 0 || size[1] == 0 {
            return Some(MatView { arr, size, stride });
        }
        if stride[0] == 0 && size[0] > 1 {
            return None;
        }
        if stride[1] == 0 && size[1] > 1 {
            return None;
        }
        let reach = size[0]
            .checked_sub(1)?
            .checked_mul(stride[0])?
            .checked_add(size[1].checked_sub(1)?.checked_mul(stride[1])?)?;
        if reach < arr.len() {
            Some(MatView { arr, size, stride })
        } else {
            None
        }
    }

    /// Rows.
    #[inline]
    pub fn nrows(&self) -> usize {
        self.size[0]
    }

    /// Columns.
    #[inline]
    pub fn ncols(&self) -> usize {
        self.size[1]
    }

    /// Whether the view has no entries.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.size[0] == 0 || self.size[1] == 0
    }

    /// Checked access.
    #[inline]
    pub fn get(&self, row: usize, col: usize) -> Option<&T> {
        if row < self.size[0] && col < self.size[1] {
            Some(&self.arr[row * self.stride[0] + col * self.stride[1]])
        } else {
            None
        }
    }

    /// Unchecked access; out of bounds is a programming error.
    #[inline]
    pub fn at(&self, row: usize, col: usize) -> &T {
        debug_assert!(row < self.size[0] && col < self.size[1]);
        &self.arr[row * self.stride[0] + col * self.stride[1]]
    }

    /// Row `row` as an array view.
    pub fn row(&self, row: usize) -> ArrayView<'a, T> {
        ArrayView {
            arr: &self.arr[row * self.stride[0]..],
            size: self.size[1],
            stride: self.stride[1],
        }
    }

    /// Column `col` as an array view.
    pub fn col(&self, col: usize) -> ArrayView<'a, T> {
        ArrayView {
            arr: &self.arr[col * self.stride[1]..],
            size: self.size[0],
            stride: self.stride[0],
        }
    }

    /// Sub-window starting at `(row0, col0)`.
    pub fn subview(
        &self,
        row0: usize,
        col0: usize,
        rows: usize,
        cols: usize,
    ) -> Option<MatView<'a, T>> {
        if row0.checked_add(rows)? > self.size[0] || col0.checked_add(cols)? > self.size[1] {
            return None;
        }
        let offset = row0 * self.stride[0] + col0 * self.stride[1];
        MatView::new(&self.arr[offset..], [rows, cols], self.stride)
    }

    /// Contiguous slice, only for compact row-major views.
    pub fn as_slice(&self) -> Option<&'a [T]> {
        if self.stride != [self.size[1].max(1), 1] {
            return None;
        }
        let len = self.size[0].checked_mul(self.size[1])?;
        self.arr.get(..len)
    }
}

/// Strided mutable view of a two-dimensional matrix.
#[derive(Debug)]
pub struct MatViewMut<'a, T> {
    /// Backing slice, starting at entry `(0, 0)` of the window.
    pub arr: &'a mut [T],
    /// `[rows, cols]`.
    pub size: [usize; 2],
    /// `[row stride, column stride]`; compact row-major is `[cols, 1]`.
    pub stride: [usize; 2],
}

impl<'a, T> MatViewMut<'a, T> {
    /// Builds a view, checking that all reached entries lie inside `arr`.
    pub fn new(arr: &'a mut [T], size: [usize; 2], stride: [usize; 2]) -> Option<Self> {
        if size[0] == 0 || size[1] == 0 {
            return Some(MatViewMut { arr, size, stride });
        }
        if stride[0] == 0 && size[0] > 1 {
            return None;
        }
        if stride[1] == 0 && size[1] > 1 {
            return None;
        }
        let reach = size[0]
            .checked_sub(1)?
            .checked_mul(stride[0])?
            .checked_add(size[1].checked_sub(1)?.checked_mul(stride[1])?)?;
        if reach < arr.len() {
            Some(MatViewMut { arr, size, stride })
        } else {
            None
        }
    }

    /// Rows.
    #[inline]
    pub fn nrows(&self) -> usize {
        self.size[0]
    }

    /// Columns.
    #[inline]
    pub fn ncols(&self) -> usize {
        self.size[1]
    }

    /// Checked access.
    #[inline]
    pub fn get(&self, row: usize, col: usize) -> Option<&T> {
        if row < self.size[0] && col < self.size[1] {
            Some(&self.arr[row * self.stride[0] + col * self.stride[1]])
        } else {
            None
        }
    }

    /// Checked mutable access.
    #[inline]
    pub fn get_mut(&mut self, row: usize, col: usize) -> Option<&mut T> {
        if row < self.size[0] && col < self.size[1] {
            let offset = row * self.stride[0] + col * self.stride[1];
            Some(&mut self.arr[offset])
        } else {
            None
        }
    }

    /// Mutable row `row` as an array view.
    pub fn row_mut(&mut self, row: usize) -> ArrayViewMut<'_, T> {
        let offset = row * self.stride[0];
        ArrayViewMut {
            arr: &mut self.arr[offset..],
            size: self.size[1],
            stride: self.stride[1],
        }
    }

    /// Mutable sub-window starting at `(row0, col0)`.
    pub fn subview_mut(
        &mut self,
        row0: usize,
        col0: usize,
        rows: usize,
        cols: usize,
    ) -> Option<MatViewMut<'_, T>> {
        if row0.checked_add(rows)? > self.size[0] || col0.checked_add(cols)? > self.size[1] {
            return None;
        }
        let offset = row0 * self.stride[0] + col0 * self.stride[1];
        let arr = &mut self.arr[offset..];
        MatViewMut::new(arr, [rows, cols], self.stride)
    }
}

/// Failure of a dense factorisation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DenseError {
    /// The matrix is not square.
    NotSquare,
    /// A pivot vanished.
    Singular,
    /// Right-hand side dimensions do not match.
    DimensionMismatch,
}

/// Dense LU factorisation with partial pivoting.
#[derive(Clone, Debug)]
pub struct DenseLu {
    lu: Mat,
    perm: Vec<u32>,
}

impl DenseLu {
    /// Empty factorisation; [`DenseLu::refactor`] fills it.
    pub fn empty() -> DenseLu {
        DenseLu {
            lu: Mat::zeros(0, 0),
            perm: Vec::new(),
        }
    }

    /// Factorises a square matrix.
    pub fn factor(matrix: &Mat) -> Result<DenseLu, DenseError> {
        let mut lu = DenseLu::empty();
        lu.refactor(matrix)?;
        Ok(lu)
    }

    /// Factorises `matrix` into the existing buffers.
    ///
    /// The counterpart of [`DenseLu::factor`] for scratch storage: once the
    /// buffers have grown to the matrix size, repeated calls do not allocate.
    pub fn refactor(&mut self, matrix: &Mat) -> Result<(), DenseError> {
        if matrix.rows != matrix.cols {
            return Err(DenseError::NotSquare);
        }
        let n = matrix.nrows();
        self.lu.resize_zeroed(matrix.rows, matrix.cols);
        self.lu.data.copy_from_slice(&matrix.data);
        self.perm.clear();
        self.perm.extend(0..n as u32);
        for k in 0..n {
            let mut pivot = k;
            let mut best = self.lu.at(k, k).abs();
            for i in (k + 1)..n {
                let v = self.lu.at(i, k).abs();
                if v > best {
                    best = v;
                    pivot = i;
                }
            }
            if !(best > 0.0) || !best.is_finite() {
                return Err(DenseError::Singular);
            }
            if pivot != k {
                self.perm.swap(pivot, k);
                for j in 0..n {
                    let a = k * n + j;
                    let b = pivot * n + j;
                    self.lu.data.swap(a, b);
                }
            }
            let pivot_value = self.lu.at(k, k);
            for i in (k + 1)..n {
                let factor = self.lu.at(i, k) / pivot_value;
                self.lu.set(i, k, factor);
                if factor == 0.0 {
                    continue;
                }
                for j in (k + 1)..n {
                    let updated = self.lu.at(i, j) - factor * self.lu.at(k, j);
                    self.lu.set(i, j, updated);
                }
            }
        }
        Ok(())
    }

    /// Dimension of the factored system.
    #[inline]
    pub fn n(&self) -> usize {
        self.lu.nrows()
    }

    /// The packed LU factors.
    #[inline]
    pub fn lu(&self) -> &Mat {
        &self.lu
    }

    /// Solves `A x = b` in place.
    pub fn solve(&self, b: &mut [f64]) -> Result<(), DenseError> {
        let mut scratch = Vec::new();
        self.solve_with(b, &mut scratch)
    }

    /// Solves `A x = b` in place, using `scratch` as the permutation buffer.
    ///
    /// The counterpart of [`DenseLu::solve`] for scratch storage: the caller
    /// keeps `scratch` across calls and repeated solves do not allocate.
    pub fn solve_with(&self, b: &mut [f64], scratch: &mut Vec<f64>) -> Result<(), DenseError> {
        let n = self.n();
        if b.len() != n {
            return Err(DenseError::DimensionMismatch);
        }
        scratch.clear();
        scratch.resize(n, 0.0);
        for i in 0..n {
            scratch[i] = b[self.perm[i] as usize];
        }
        // Forward substitution, L unit lower triangular.
        for i in 0..n {
            let mut acc = scratch[i];
            for j in 0..i {
                acc -= self.lu.at(i, j) * scratch[j];
            }
            scratch[i] = acc;
        }
        // Back substitution, U upper triangular.
        for i in (0..n).rev() {
            let mut acc = scratch[i];
            for j in (i + 1)..n {
                acc -= self.lu.at(i, j) * scratch[j];
            }
            scratch[i] = acc / self.lu.at(i, i);
        }
        for i in 0..n {
            b[i] = scratch[i];
        }
        Ok(())
    }

    /// Solves `A X = B` in place; `rhs` is `n x m`.
    pub fn solve_matrix(&self, rhs: &mut Mat) -> Result<(), DenseError> {
        if rhs.nrows() != self.n() {
            return Err(DenseError::DimensionMismatch);
        }
        let m = rhs.ncols();
        let mut column = vec![0.0; self.n()];
        for j in 0..m {
            for (i, slot) in column.iter_mut().enumerate() {
                *slot = rhs.at(i, j);
            }
            self.solve(&mut column)?;
            for (i, value) in column.iter().enumerate() {
                rhs.set(i, j, *value);
            }
        }
        Ok(())
    }

    /// Solves `A x = b` for a scalar type, for use with channel-generic code.
    pub fn solve_scalar<S: Scalar>(&self, b: &mut [S]) -> Result<(), DenseError> {
        let n = self.n();
        if b.len() != n {
            return Err(DenseError::DimensionMismatch);
        }
        let mut x = vec![S::zero(); n];
        for i in 0..n {
            x[i] = b[self.perm[i] as usize];
        }
        for i in 0..n {
            let mut acc = x[i];
            for j in 0..i {
                acc -= S::from_f64(self.lu.at(i, j)) * x[j];
            }
            x[i] = acc;
        }
        for i in (0..n).rev() {
            let mut acc = x[i];
            for j in (i + 1)..n {
                acc -= S::from_f64(self.lu.at(i, j)) * x[j];
            }
            x[i] = acc / S::from_f64(self.lu.at(i, i));
        }
        for i in 0..n {
            b[i] = x[i];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{ArrayView, DenseError, DenseLu, Mat, MatView, MatViewMut};

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs()))
    }

    #[test]
    fn mat_basics() {
        let m = Mat::from_rows(&[&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]]).unwrap();
        assert_eq!((m.rows, m.cols), (2, 3));
        assert_eq!(m.at(1, 2), 6.0);
        assert_eq!(m.get(2, 0), None);
        assert_eq!(m.row(0).to_vec(), vec![1.0, 2.0, 3.0]);
        assert_eq!(m.col(1).to_vec(), vec![2.0, 5.0]);
        let t = m.transpose();
        assert_eq!((t.rows, t.cols), (3, 2));
        assert_eq!(t.at(2, 1), 6.0);
        assert_eq!(m.view().get(0, 1), Some(&2.0));
        assert_eq!(m.view().as_slice(), Some(m.as_slice()));
        assert!(Mat::try_new(2, 3, vec![0.0; 5]).is_none());
    }

    #[test]
    fn mat_product() {
        let a = Mat::from_rows(&[&[1.0, 2.0], &[3.0, 4.0]]).unwrap();
        let b = Mat::from_rows(&[&[5.0, 6.0], &[7.0, 8.0]]).unwrap();
        let c = a.mul(&b).unwrap();
        assert_eq!(c.as_slice(), &[19.0, 22.0, 43.0, 50.0]);
        assert!(a.mul(&Mat::zeros(3, 3)).is_none());
    }

    #[test]
    fn dense_lu_solves() {
        let a =
            Mat::from_rows(&[&[2.0, 1.0, -1.0], &[-3.0, -1.0, 2.0], &[-2.0, 1.0, 2.0]]).unwrap();
        let lu = DenseLu::factor(&a).unwrap();
        let mut b = vec![8.0, -11.0, -3.0];
        lu.solve(&mut b).unwrap();
        // Known solution: x = (2, 3, -1).
        for (got, want) in b.iter().zip([2.0, 3.0, -1.0]) {
            assert!(approx(*got, want), "got {got}, want {want}");
        }
    }

    #[test]
    fn dense_lu_singular() {
        let a = Mat::from_rows(&[&[1.0, 2.0], &[2.0, 4.0]]).unwrap();
        assert!(matches!(DenseLu::factor(&a), Err(DenseError::Singular)));
    }

    #[test]
    fn resize_zeroed_reuses_the_buffer() {
        let mut m = Mat::zeros(2, 3);
        let capacity = m.data.capacity();
        m.data[0] = 7.0;
        m.resize_zeroed(3, 2);
        assert_eq!((m.rows, m.cols), (3, 2));
        assert_eq!(m.data.len(), 6);
        assert!(m.data.iter().all(|value| *value == 0.0));
        assert_eq!(m.data.capacity(), capacity, "the buffer must be reused");
        m.resize_zeroed(1, 1);
        assert_eq!((m.rows, m.cols), (1, 1));
        assert_eq!(m.data, vec![0.0]);
        assert_eq!(m.data.capacity(), capacity);
    }

    #[test]
    fn refactor_into_existing_buffers_matches_factor() {
        let a = Mat::from_rows(&[&[4.0, 3.0], &[6.0, 3.0]]).unwrap();
        let b = Mat::from_rows(&[&[2.0, -1.0], &[-1.0, 2.0]]).unwrap();
        let reference = DenseLu::factor(&a).unwrap();
        let mut lu = DenseLu::empty();
        lu.refactor(&a).unwrap();
        assert_eq!(lu.n(), reference.n());
        assert_eq!(lu.lu(), reference.lu());
        let mut scratch = Vec::new();
        for matrix in [&a, &a, &b] {
            lu.refactor(matrix).unwrap();
            let mut rhs = vec![8.0, -11.0];
            let mut expected = rhs.clone();
            DenseLu::factor(matrix)
                .unwrap()
                .solve(&mut expected)
                .unwrap();
            lu.solve_with(&mut rhs, &mut scratch).unwrap();
            for (got, want) in rhs.iter().zip(&expected) {
                assert!(approx(*got, *want), "got {got}, want {want}");
            }
        }
    }

    #[test]
    fn dense_lu_singular_after_refactor() {
        let mut lu = DenseLu::empty();
        lu.refactor(&Mat::identity(2)).unwrap();
        let singular = Mat::from_rows(&[&[1.0, 2.0], &[2.0, 4.0]]).unwrap();
        assert!(matches!(lu.refactor(&singular), Err(DenseError::Singular)));
    }

    #[test]
    fn dense_lu_multi_rhs() {
        let a = Mat::from_rows(&[&[4.0, 3.0], &[6.0, 3.0]]).unwrap();
        let lu = DenseLu::factor(&a).unwrap();
        let mut rhs = Mat::from_rows(&[&[10.0, 1.0], &[12.0, 0.0]]).unwrap();
        lu.solve_matrix(&mut rhs).unwrap();
        assert!(approx(rhs.at(0, 0), 1.0));
        assert!(approx(rhs.at(1, 0), 2.0));
        assert!(approx(rhs.at(0, 1), -0.5));
        assert!(approx(rhs.at(1, 1), 1.0));
    }

    #[test]
    fn views_check_bounds() {
        let data = vec![0.0; 6];
        assert!(ArrayView::new(&data, 3, 2).is_some());
        assert!(ArrayView::new(&data, 4, 2).is_none());
        assert!(ArrayView::new(&data, 2, 3).is_some());
        assert!(ArrayView::new(&data, 2, 3).is_some());
        assert!(ArrayView::new(&data, 3, 3).is_none());
        let view = MatView::new(&data, [2, 2], [2, 1]).unwrap();
        assert_eq!(view.get(1, 1), Some(&0.0));
        assert!(MatView::new(&data, [2, 3], [3, 1]).is_some());
        assert!(MatView::new(&data, [3, 3], [3, 1]).is_none());
        let mut data = vec![1.0; 6];
        let mut mv = MatViewMut::new(&mut data, [2, 3], [3, 1]).unwrap();
        *mv.get_mut(1, 2).unwrap() = 7.0;
        assert_eq!(mv.get(1, 2), Some(&7.0));
    }
}
