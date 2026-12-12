//! Right-hand side of one channel:
//!
//! $b_0 = Cx_n + Es(t) + \text{bias}$, and the two triangular solves that use
//! the numeric factors ($x_0 = K^{-1}b_0$, then
//! $x_{n+1} = K^{-1}(b_0 + Bz)$).
//!
//! $Cx_n$ is a sparse multiplication over the previous committed solution;
//! $Es(t)$ is read from the per-element coefficient slices of the elements
//! that own `Data` source columns. `Data` values are refreshed when the numeric
//! product is built, not every step, so the step only reads the small per-block
//! `data_columns` table and does not walk the netlist.
//!
//! The two solves are per block: `solve_dc`/`solve_ac` walk the existing blocks
//! and call the numeric factors with the block's slice of the right-hand side.
//! A skipped block has no entries and contributes nothing to the global vector.
//! `HMode::Full` skips the second solve entirely and instead applies the full
//! sensitivity to `z` (see [`crate::solve::factor`]).

use crate::compile::Compiled;
use crate::field::Complex64;
use crate::model::Channel;

use super::coeff::dc_value;
use super::Numeric;

impl Numeric {
    /// Computes `b0` of the DC channel from the previous solution.
    pub fn b0_dc(&mut self, compiled: &Compiled, x_previous: &[f64], out: &mut [f64]) {
        out.fill(0.0);
        let mut scratch = core::mem::take(&mut self.scratch_dc);
        for cluster_index in 0..self.clusters.len() {
            let Some(block) = compiled.block(cluster_index as u32, Channel::Dc) else {
                continue;
            };
            let numeric = &self.clusters[cluster_index];
            let Some(c_matrix) = numeric.c_dc.as_ref() else {
                continue;
            };
            let rows = block.rows as usize;
            debug_assert_eq!(rows, block.x_len as usize, "block must be square");
            scratch.clear();
            scratch.resize(rows, 0.0);
            let x_start = block.x_start as usize;
            let x_len = block.x_len as usize;
            c_matrix.mul_vec(&x_previous[x_start..x_start + x_len], &mut scratch);
            for (index, value) in numeric.bias_dc.iter().enumerate() {
                scratch[index] += value;
            }
            for column in &block.data_columns {
                let Some(coefficients) =
                    self.coefficients[column.element.index() as usize].as_ref()
                else {
                    continue;
                };
                let value = coefficients[Channel::Dc.index()].e[column.rhs_slot as usize];
                scratch[column.row as usize] += dc_value(value);
            }
            let row_start = block.row_start as usize;
            out[row_start..row_start + rows].copy_from_slice(&scratch);
        }
        self.scratch_dc = scratch;
    }

    /// Computes `b0` of the AC channel from the previous solution.
    pub fn b0_ac(&mut self, compiled: &Compiled, x_previous: &[Complex64], out: &mut [Complex64]) {
        for value in out.iter_mut() {
            *value = Complex64::ZERO;
        }
        let mut scratch = core::mem::take(&mut self.scratch_ac);
        for cluster_index in 0..self.clusters.len() {
            let Some(block) = compiled.block(cluster_index as u32, Channel::Ac) else {
                continue;
            };
            let numeric = &self.clusters[cluster_index];
            let Some(c_matrix) = numeric.c_ac.as_ref() else {
                continue;
            };
            let rows = block.rows as usize;
            debug_assert_eq!(rows, block.x_len as usize, "block must be square");
            scratch.clear();
            scratch.resize(rows, Complex64::ZERO);
            let x_start = block.x_start as usize;
            let x_len = block.x_len as usize;
            c_matrix.mul_vec(&x_previous[x_start..x_start + x_len], &mut scratch);
            for (index, value) in numeric.bias_ac.iter().enumerate() {
                scratch[index] += *value;
            }
            for column in &block.data_columns {
                let Some(coefficients) =
                    self.coefficients[column.element.index() as usize].as_ref()
                else {
                    continue;
                };
                let value = coefficients[Channel::Ac.index()].e[column.rhs_slot as usize];
                scratch[column.row as usize] += value;
            }
            let row_start = block.row_start as usize;
            out[row_start..row_start + rows].copy_from_slice(&scratch);
        }
        self.scratch_ac = scratch;
    }

    /// Solves $Kx = b$ on the DC channel, per cluster.
    pub fn solve_dc(&mut self, compiled: &Compiled, b: &[f64], x: &mut [f64]) {
        let mut scratch = core::mem::take(&mut self.scratch_dc);
        for cluster_index in 0..self.clusters.len() {
            let Some(block) = compiled.block(cluster_index as u32, Channel::Dc) else {
                continue;
            };
            let Some(lu) = self.clusters[cluster_index].lu_dc.as_mut() else {
                continue;
            };
            let rows = block.rows as usize;
            scratch.clear();
            let row_start = block.row_start as usize;
            scratch.extend_from_slice(&b[row_start..row_start + rows]);
            lu.solve(&mut scratch);
            let x_start = block.x_start as usize;
            let x_len = block.x_len as usize;
            x[x_start..x_start + x_len].copy_from_slice(&scratch);
        }
        self.scratch_dc = scratch;
    }

    /// Solves $Kx = b$ on the AC channel, per cluster.
    pub fn solve_ac(&mut self, compiled: &Compiled, b: &[Complex64], x: &mut [Complex64]) {
        let mut scratch = core::mem::take(&mut self.scratch_ac);
        for cluster_index in 0..self.clusters.len() {
            let Some(block) = compiled.block(cluster_index as u32, Channel::Ac) else {
                continue;
            };
            let Some(lu) = self.clusters[cluster_index].lu_ac.as_mut() else {
                continue;
            };
            let rows = block.rows as usize;
            scratch.clear();
            let row_start = block.row_start as usize;
            scratch.extend_from_slice(&b[row_start..row_start + rows]);
            lu.solve(&mut scratch);
            let x_start = block.x_start as usize;
            let x_len = block.x_len as usize;
            x[x_start..x_start + x_len].copy_from_slice(&scratch);
        }
        self.scratch_ac = scratch;
    }

    /// Adds the `B z` term to a right-hand side, in place.
    pub fn add_interface_rhs_dc(&self, compiled: &Compiled, z: &[f64], b: &mut [f64]) {
        for block in &compiled.blocks {
            if block.channel != Channel::Dc {
                continue;
            }
            for column in &block.interface_columns {
                let Some(value) = z.get(column.z_slot as usize) else {
                    continue;
                };
                let index = block.row_start as usize + column.row as usize;
                b[index] += column.coeff * *value;
            }
        }
    }

    /// Adds the `B z` term to a right-hand side, in place.
    ///
    /// `z` holds real slots (complex sources occupy two adjacent slots, real
    /// part first), matching the interface layer's representation.
    pub fn add_interface_rhs_ac(&self, compiled: &Compiled, z: &[f64], b: &mut [Complex64]) {
        for block in &compiled.blocks {
            if block.channel != Channel::Ac {
                continue;
            }
            for column in &block.interface_columns {
                let value = if column.complex {
                    let re = z.get(column.z_slot as usize).copied().unwrap_or(0.0);
                    let im = z.get(column.z_slot as usize + 1).copied().unwrap_or(0.0);
                    Complex64::new(re, im)
                } else {
                    let re = z.get(column.z_slot as usize).copied().unwrap_or(0.0);
                    Complex64::new(re, 0.0)
                };
                let index = block.row_start as usize + column.row as usize;
                b[index] += value.scale(column.coeff);
            }
        }
    }
}
