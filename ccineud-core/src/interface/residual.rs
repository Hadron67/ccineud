//! Assembling one Newton component's dense Jacobian.
//!
//! Two-level chain rule:
//!
//! `dF/du = dF/du|_y + (dF/dy) H_y (dg/du)`.
//!
//! `dF/du` and `dF/dy` are block diagonal per element; the coupling between
//! elements of one component comes from the `H_y` block between the measured
//! slots of one element and the source slots of another.

use std::ops::Range;

use crate::compile::Compiled;
use crate::linalg::Mat;
use crate::model::Work;

/// Assembles the dense Jacobian and residual of one component.
pub(crate) fn assemble_component(
    compiled: &Compiled,
    works: &[Option<Work>],
    hy: &Mat,
    component_index: usize,
    f: &[f64],
    jacobian: &mut Mat,
    rhs: &mut Vec<f64>,
) {
    let component = &compiled.interface_components[component_index];
    let length = component.u_len as usize;
    *jacobian = Mat::zeros(length as u32, length as u32);
    rhs.clear();
    rhs.resize(length, 0.0);

    let mut offsets: Vec<usize> = Vec::with_capacity(component.elements.len() + 1);
    offsets.push(0);
    for range in &component.u_ranges {
        offsets.push(offsets.last().copied().unwrap_or(0) + range.len());
    }

    for (element_position, element_id) in component.elements.iter().enumerate() {
        let row_start = offsets[element_position];
        let Some(element) = compiled.element(*element_id) else {
            continue;
        };
        let rows = element.slots.u.len();
        for (local, &slot) in component.u_global[row_start..row_start + rows]
            .iter()
            .enumerate()
        {
            rhs[row_start + local] = f.get(slot as usize).copied().unwrap_or(0.0);
        }
        let Some(work) = works[element_id.index as usize].as_ref() else {
            continue;
        };
        for i in 0..rows {
            for j in 0..rows {
                jacobian.set(row_start + i, row_start + j, work.dfdu.at(i, j));
            }
        }

        let measured = element.slots.y.len();
        if measured == 0 {
            continue;
        }
        for (other_position, other_id) in component.elements.iter().enumerate() {
            let column_start = offsets[other_position];
            let Some(other) = compiled.element(*other_id) else {
                continue;
            };
            let sources = other.slots.z.len();
            let columns = other.slots.u.len();
            if sources == 0 || columns == 0 {
                continue;
            }
            let Some(other_work) = works[other_id.index as usize].as_ref() else {
                continue;
            };
            debug_assert_eq!(work.dfdy.rows as usize, rows);
            debug_assert_eq!(work.dfdy.cols as usize, measured);
            debug_assert_eq!(other_work.dgdu.rows as usize, sources);
            debug_assert_eq!(other_work.dgdu.cols as usize, columns);
            let hy_block = submatrix(hy, element.slots.y.clone(), other.slots.z.clone());
            let Some(intermediate) = work.dfdy.mul(&hy_block) else {
                continue;
            };
            let Some(product) = intermediate.mul(&other_work.dgdu) else {
                continue;
            };
            for i in 0..rows {
                for j in 0..columns {
                    let updated = jacobian.at(row_start + i, column_start + j) + product.at(i, j);
                    jacobian.set(row_start + i, column_start + j, updated);
                }
            }
        }
    }
}

/// Copies `mat[rows, cols]` into a compact matrix.
fn submatrix(mat: &Mat, rows: Range<u32>, cols: Range<u32>) -> Mat {
    let row_count = rows.len();
    let col_count = cols.len();
    let mut out = Mat::zeros(row_count as u32, col_count as u32);
    for i in 0..row_count {
        for j in 0..col_count {
            let value = mat.at(rows.start as usize + i, cols.start as usize + j);
            out.set(i, j, value);
        }
    }
    out
}
