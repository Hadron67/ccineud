//! Assembling one Newton component's dense Jacobian.
//!
//! Two-level chain rule:
//!
//! $\frac{\mathrm{d}F}{\mathrm{d}u} = \left.\frac{\partial F}{\partial u}\right|_y + \frac{\partial F}{\partial y} H_y \frac{\partial g}{\partial u}$.
//!
//! `dF/du` and `dF/dy` are block diagonal per element; the coupling between
//! elements of one component comes from the `H_y` block between the measured
//! slots of one element and the source slots of another.
//!
//! The assembly walks the elements of the component in compiled order. For each
//! element it copies the local $\partial F/\partial u$ into the diagonal block and the residual
//! into the component right-hand side, then, for every element that declares
//! sources, multiplies the compressed `H_y` block (this element's measurement
//! rows x the other element's source columns) by $\partial g/\partial u$ of the other element
//! and adds the product to this row block. Elements with neither measurements
//! nor sources contribute only their diagonal block.
//!
//! The component layout is derived in `compile`: its `u_ranges`, `u_global` and
//! element order are fixed there, so the assembly never searches for an
//! element's slot and never depends on hash order.
//!
//! Every intermediate matrix lives in the [`InterfaceWorkspace`] and is grown
//! to the largest component seen; one assembly does not allocate. The workspace
//! is sized from the compiled product, so a component can never exceed it.

use std::ops::Range;

use crate::compile::Compiled;
use crate::linalg::Mat;

use super::InterfaceWorkspace;

impl InterfaceWorkspace {
    /// Assembles the dense Jacobian and residual of one component into the
    /// workspace scratch (`jacobian`, `rhs`).
    pub(super) fn assemble_component(
        &mut self,
        compiled: &Compiled,
        hy: &Mat,
        component_index: usize,
    ) {
        let component = &compiled.interface_components[component_index];
        let length = component.u_len as usize;
        self.jacobian.resize_zeroed(length as u32, length as u32);
        self.rhs.clear();
        self.rhs.resize(length, 0.0);

        self.offsets.clear();
        self.offsets.push(0);
        for range in &component.u_ranges {
            let next = self.offsets.last().copied().unwrap_or(0) + range.len();
            self.offsets.push(next);
        }

        for (element_position, element_id) in component.elements.iter().enumerate() {
            let row_start = self.offsets[element_position];
            let Some(element) = compiled.element(*element_id) else {
                continue;
            };
            let rows = element.slots.u.len();
            for (local, &slot) in component.u_global[row_start..row_start + rows]
                .iter()
                .enumerate()
            {
                self.rhs[row_start + local] = self.f.get(slot as usize).copied().unwrap_or(0.0);
            }
            let Some(work) = self.works[element_id.index() as usize].as_ref() else {
                continue;
            };
            for i in 0..rows {
                for j in 0..rows {
                    self.jacobian
                        .set(row_start + i, row_start + j, work.dfdu.at(i, j));
                }
            }

            let measured = element.slots.y.len();
            if measured == 0 {
                continue;
            }
            for (other_position, other_id) in component.elements.iter().enumerate() {
                let column_start = self.offsets[other_position];
                let Some(other) = compiled.element(*other_id) else {
                    continue;
                };
                let sources = other.slots.z.len();
                let columns = other.slots.u.len();
                if sources == 0 || columns == 0 {
                    continue;
                }
                let Some(other_work) = self.works[other_id.index() as usize].as_ref() else {
                    continue;
                };
                debug_assert_eq!(work.dfdy.rows as usize, rows);
                debug_assert_eq!(work.dfdy.cols as usize, measured);
                debug_assert_eq!(other_work.dgdu.rows as usize, sources);
                debug_assert_eq!(other_work.dgdu.cols as usize, columns);
                copy_submatrix(
                    hy,
                    element.slots.y.clone(),
                    other.slots.z.clone(),
                    &mut self.hy_block,
                );
                self.intermediate.resize_zeroed(rows as u32, sources as u32);
                work.dfdy
                    .mul_add_into(&self.hy_block, &mut self.intermediate);
                self.product.resize_zeroed(rows as u32, columns as u32);
                self.intermediate
                    .mul_add_into(&other_work.dgdu, &mut self.product);
                for i in 0..rows {
                    for j in 0..columns {
                        let updated = self.jacobian.at(row_start + i, column_start + j)
                            + self.product.at(i, j);
                        self.jacobian.set(row_start + i, column_start + j, updated);
                    }
                }
            }
        }
    }
}

/// Copies `mat[rows, cols]` into a compact matrix, reusing its buffer.
fn copy_submatrix(mat: &Mat, rows: Range<u32>, cols: Range<u32>, out: &mut Mat) {
    let row_count = rows.len();
    let col_count = cols.len();
    out.resize_zeroed(row_count as u32, col_count as u32);
    for i in 0..row_count {
        for j in 0..col_count {
            let value = mat.at(rows.start as usize + i, cols.start as usize + j);
            out.set(i, j, value);
        }
    }
}
