//! Numeric factorisation and the sensitivity matrix.
//!
//! Each cluster's `K` is factorised per channel by reusing the shared symbolic
//! factorisation. The sensitivity is assembled from the interface source
//! columns: `H_y` keeps the measurement rows (the interface always needs those),
//! and [`HMode::Full`] additionally keeps every `x` row so the step can commit
//! `x = x0 + H z` without a second triangular solve. Rebuilds are block scoped:
//! a numeric-level edit only redoes the blocks of the edited element's cluster,
//! and an `omega` update only redoes the AC blocks.
//!
//! # `H_y`
//!
//! `H_y = K^{-1} B` is computed by one solve per interface source column, in the
//! storage of the channel. Its rows follow the compiled measurements: one row
//! per real measurement, two adjacent rows (real, imaginary) per complex one.
//! Its columns follow the global interface source order (per element DC plan
//! first, then AC plan, in plan allocation order). A complex entry expands into
//! the real 2x2 block `[[re, -im], [im, re]]`, so `H_y` multiplies the flat real
//! `z` vector and matches the real local blocks `dF/dy` and `dg/du` of the
//! elements.
//!
//! The numeric product records the `(dt, scheme, omega)` it was built for, so
//! [`Numeric::matches`] can tell whether a step may reuse it. `rebuild` replaces
//! only the requested `(cluster, channel)` blocks; used together with the
//! dirty table, this is the per-block invalidation path.
//!
//! # Failure
//!
//! A zero numeric pivot is [`NumericError::Singular`] with the cluster and
//! channel; it is never turned into a NaN. The structural pivot pairing makes a
//! vanishing pivot a real numerical failure rather than a structural one.

use std::collections::BTreeSet;

use crate::compile::{Compiled, CompiledMeasure, InterfaceColumn};
use crate::config::HMode;
use crate::field::Complex64;
use crate::linalg::{Mat, SparseLu, SymbolicLu};
use crate::model::{Channel, Coefficients};
use crate::scheme::Scheme;

use super::coeff::{
    assemble_block, fill_all_coefficients, install_block, refresh_element, BuildCtx,
};
use super::ClusterNumeric;
use super::NumericError;

/// The numeric product: coefficients, factors, `H_y` and solve scratch.
#[derive(Debug)]
pub struct Numeric {
    /// Per-cluster numeric data.
    pub clusters: Vec<ClusterNumeric>,
    /// Per-element coefficients, indexed by `Id<Element>` slot.
    pub coefficients: Vec<Option<[Coefficients; 2]>>,
    /// `n_y x n_z` real sensitivity matrix.
    pub hy: Mat,
    /// Full `x`-row sensitivity matrix when [`HMode::Full`] is selected: rows
    /// are `x_dc` slots followed by adjacent re/im pairs of `x_ac` slots.
    pub full_h: Option<Mat>,
    /// Sensitivity storage mode this product was built for.
    pub h_mode: HMode,
    /// Step size the product was built for.
    pub dt: f64,
    /// Scheme the product was built for.
    pub scheme: Scheme,
    /// Reference frequency the product was built for.
    pub omega: f64,
    pub(super) scratch_dc: Vec<f64>,
    pub(super) scratch_ac: Vec<Complex64>,
}

impl Numeric {
    /// Builds the whole numeric product with the default
    /// [`HMode::MeasurementRows`].
    pub fn build(
        compiled: &Compiled,
        netlist: &crate::model::Netlist,
        ctx: BuildCtx,
    ) -> Result<Numeric, NumericError> {
        Numeric::build_with(compiled, netlist, ctx, HMode::MeasurementRows)
    }

    /// Builds the whole numeric product from a compiled product and a netlist.
    pub fn build_with(
        compiled: &Compiled,
        netlist: &crate::model::Netlist,
        ctx: BuildCtx,
        h_mode: HMode,
    ) -> Result<Numeric, NumericError> {
        let coefficients = fill_all_coefficients(compiled, netlist, ctx)?;
        let mut clusters: Vec<ClusterNumeric> = (0..compiled.clusters.len())
            .map(|_| ClusterNumeric::default())
            .collect();
        for block_index in 0..compiled.blocks.len() {
            let block = &compiled.blocks[block_index];
            let matrices = assemble_block(compiled, &coefficients, block_index);
            install_block(
                &mut clusters[block.cluster as usize],
                block.channel,
                matrices,
            );
        }
        for cluster_index in 0..clusters.len() {
            let symbolic = compiled.clusters[cluster_index].symbolic.as_ref();
            for channel in Channel::iter() {
                factor_block(symbolic, &mut clusters, cluster_index, channel)?;
            }
        }
        for block in &compiled.blocks {
            clusters[block.cluster as usize].rebuilds[block.channel.index()] += 1;
        }
        let mut hy = Mat::zeros(compiled.layout.n_y, compiled.layout.n_z);
        let mut full_h = if h_mode == HMode::Full {
            Some(Mat::zeros(full_h_rows(compiled), compiled.layout.n_z))
        } else {
            None
        };
        for block_index in 0..compiled.blocks.len() {
            fill_hy_block(
                compiled,
                &mut clusters,
                block_index,
                &mut hy,
                full_h.as_mut(),
            );
        }
        Ok(Numeric {
            clusters,
            coefficients,
            hy,
            full_h,
            h_mode,
            dt: ctx.dt,
            scheme: ctx.scheme,
            omega: ctx.omega,
            scratch_dc: Vec::new(),
            scratch_ac: Vec::new(),
        })
    }

    /// Rebuilds a set of `(cluster, channel)` blocks.
    ///
    /// `ctx` must have the same `dt` and scheme as the product; only `omega`
    /// may differ (an omega update redoes the AC blocks only).
    pub(crate) fn rebuild_blocks(
        &mut self,
        compiled: &Compiled,
        netlist: &crate::model::Netlist,
        ctx: BuildCtx,
        blocks: &BTreeSet<(u32, Channel)>,
    ) -> Result<(), NumericError> {
        debug_assert_eq!(self.dt, ctx.dt);
        debug_assert_eq!(self.scheme, ctx.scheme);
        for &(cluster_index, channel) in blocks {
            let Some(cluster) = compiled.clusters.get(cluster_index as usize) else {
                continue;
            };
            let Some(block_index) = cluster.blocks[channel.index()].map(|index| index as usize)
            else {
                continue;
            };
            // Refresh the coefficients of the cluster's elements on this
            // channel, then re-stamp and re-factor the block.
            for (index, element) in compiled.elements.iter().enumerate() {
                let Some(element) = element else { continue };
                if element.cluster != Some(cluster_index) {
                    continue;
                }
                if element.plans[channel.index()].is_none() {
                    continue;
                }
                if let Some(refreshed) = refresh_element(compiled, netlist, index, channel, ctx) {
                    if let Some(coefficients) = self.coefficients[index].as_mut() {
                        coefficients[channel.index()] = refreshed;
                    }
                }
            }
            let matrices = assemble_block(compiled, &self.coefficients, block_index);
            install_block(
                &mut self.clusters[cluster_index as usize],
                channel,
                matrices,
            );
            let symbolic = compiled.clusters[cluster_index as usize].symbolic.as_ref();
            factor_block(
                symbolic,
                &mut self.clusters,
                cluster_index as usize,
                channel,
            )?;
            self.clusters[cluster_index as usize].rebuilds[channel.index()] += 1;
            let block = &compiled.blocks[block_index];
            clear_hy_rows(&mut self.hy, compiled, block);
            if let Some(full) = self.full_h.as_mut() {
                clear_full_h_block(full, compiled, block);
            }
            fill_hy_block(
                compiled,
                &mut self.clusters,
                block_index,
                &mut self.hy,
                self.full_h.as_mut(),
            );
        }
        Ok(())
    }

    /// `H_y`.
    #[inline]
    pub fn hy(&self) -> &Mat {
        &self.hy
    }

    /// Full sensitivity matrix, present only in [`HMode::Full`].
    #[inline]
    pub fn full_h(&self) -> Option<&Mat> {
        self.full_h.as_ref()
    }

    /// Sensitivity storage mode.
    #[inline]
    pub fn h_mode(&self) -> HMode {
        self.h_mode
    }

    /// Applies the full sensitivity: `x = x0 + H z`, without a second
    /// triangular solve. Does nothing when the product stores measurement rows
    /// only (the caller then falls back to the second solve).
    pub fn apply_full_h(
        &self,
        compiled: &Compiled,
        z: &[f64],
        x0_dc: &[f64],
        x0_ac: &[Complex64],
        out_dc: &mut [f64],
        out_ac: &mut [Complex64],
    ) {
        let Some(h) = self.full_h.as_ref() else {
            return;
        };
        let n_dc = compiled.x_len(Channel::Dc) as usize;
        let n_ac = compiled.x_len(Channel::Ac) as usize;
        debug_assert_eq!(h.nrows(), n_dc + 2 * n_ac);
        debug_assert_eq!(out_dc.len(), n_dc);
        debug_assert_eq!(out_ac.len(), n_ac);
        let columns = h.ncols();
        for row in 0..n_dc {
            let mut acc = x0_dc[row];
            for column in 0..columns {
                acc += h.at(row, column) * z[column];
            }
            out_dc[row] = acc;
        }
        for slot in 0..n_ac {
            let real_row = n_dc + 2 * slot;
            let mut real = x0_ac[slot].re;
            let mut imag = x0_ac[slot].im;
            for column in 0..columns {
                real += h.at(real_row, column) * z[column];
                imag += h.at(real_row + 1, column) * z[column];
            }
            out_ac[slot] = Complex64::new(real, imag);
        }
    }

    /// Whether the product matches `(dt, scheme, omega)`.
    pub fn matches(&self, ctx: BuildCtx) -> bool {
        self.dt == ctx.dt && self.scheme == ctx.scheme && self.omega == ctx.omega
    }

    /// Numeric LU of one cluster / channel, if it exists.
    pub fn lu_dc(&self, cluster: u32) -> Option<&SparseLu<f64>> {
        self.clusters.get(cluster as usize)?.lu_dc.as_ref()
    }
}

/// Factorises one block and stores the factors.
fn factor_block(
    symbolic: Option<&SymbolicLu>,
    clusters: &mut [ClusterNumeric],
    cluster_index: usize,
    channel: Channel,
) -> Result<(), NumericError> {
    let Some(symbolic) = symbolic else {
        return Ok(());
    };
    match channel {
        Channel::Dc => {
            let factor = clusters[cluster_index]
                .k_dc
                .as_ref()
                .map(|k| symbolic.factor(k));
            match factor {
                Some(Ok(lu)) => clusters[cluster_index].lu_dc = Some(lu),
                Some(Err(_)) => {
                    return Err(NumericError::Singular {
                        cluster: cluster_index as u32,
                        channel,
                    })
                }
                None => {}
            }
        }
        Channel::Ac => {
            let factor = clusters[cluster_index]
                .k_ac
                .as_ref()
                .map(|k| symbolic.factor(k));
            match factor {
                Some(Ok(lu)) => clusters[cluster_index].lu_ac = Some(lu),
                Some(Err(_)) => {
                    return Err(NumericError::Singular {
                        cluster: cluster_index as u32,
                        channel,
                    })
                }
                None => {}
            }
        }
    }
    Ok(())
}

/// Clears the `H_y` rows of one block before recomputing them.
fn clear_hy_rows(hy: &mut Mat, compiled: &Compiled, block: &crate::compile::Block) {
    for &measure_index in &block.measurements {
        let Some(measure) = compiled.measures.get(measure_index as usize) else {
            continue;
        };
        let rows = if measure.complex { 2 } else { 1 };
        for offset in 0..rows {
            let row = measure.y_slot as usize + offset;
            if row < hy.nrows() {
                for column in 0..hy.ncols() {
                    hy.set(row, column, 0.0);
                }
            }
        }
    }
}

/// Number of rows of the full sensitivity matrix.
fn full_h_rows(compiled: &Compiled) -> u32 {
    compiled.x_len(Channel::Dc) + 2 * compiled.x_len(Channel::Ac)
}

/// Computes the `H_y` block of one `(cluster, channel)` pair, and the full
/// `H` rows when `full` is given.
fn fill_hy_block(
    compiled: &Compiled,
    clusters: &mut [ClusterNumeric],
    block_index: usize,
    hy: &mut Mat,
    mut full: Option<&mut Mat>,
) {
    let block = &compiled.blocks[block_index];
    if block.interface_columns.is_empty() || (block.measurements.is_empty() && full.is_none()) {
        return;
    }
    let cluster_index = block.cluster as usize;
    match block.channel {
        Channel::Dc => {
            let Some(lu) = clusters[cluster_index].lu_dc.as_mut() else {
                return;
            };
            let mut rhs = vec![0.0f64; block.rows as usize];
            for column in &block.interface_columns {
                rhs.fill(0.0);
                rhs[column.row as usize] = column.coeff;
                lu.solve(&mut rhs);
                for &measure_index in &block.measurements {
                    let measure = &compiled.measures[measure_index as usize];
                    let value: f64 = measure
                        .terms
                        .iter()
                        .map(|term| term.sign * rhs[term.x_local as usize])
                        .sum();
                    write_hy(hy, measure, column, value, 0.0);
                }
                if let Some(full) = full.as_deref_mut() {
                    let z = column.z_slot as usize;
                    debug_assert!(!column.complex, "DC interface columns are real");
                    for local in 0..block.x_len as usize {
                        full.set(block.x_start as usize + local, z, rhs[local]);
                    }
                }
            }
        }
        Channel::Ac => {
            let Some(lu) = clusters[cluster_index].lu_ac.as_mut() else {
                return;
            };
            let mut rhs = vec![Complex64::ZERO; block.rows as usize];
            let real_base = compiled.x_len(Channel::Dc) as usize;
            for column in &block.interface_columns {
                rhs.fill(Complex64::ZERO);
                rhs[column.row as usize] = Complex64::new(column.coeff, 0.0);
                lu.solve(&mut rhs);
                for &measure_index in &block.measurements {
                    let measure = &compiled.measures[measure_index as usize];
                    let value = measure.terms.iter().fold(Complex64::ZERO, |acc, term| {
                        acc + rhs[term.x_local as usize].scale(term.sign)
                    });
                    write_hy(hy, measure, column, value.re, value.im);
                }
                if let Some(full) = full.as_deref_mut() {
                    let z = column.z_slot as usize;
                    for local in 0..block.x_len as usize {
                        let re_row = real_base + 2 * (block.x_start as usize + local);
                        let value = rhs[local];
                        if column.complex {
                            full.set(re_row, z, value.re);
                            full.set(re_row, z + 1, -value.im);
                            full.set(re_row + 1, z, value.im);
                            full.set(re_row + 1, z + 1, value.re);
                        } else {
                            full.set(re_row, z, value.re);
                            full.set(re_row + 1, z, value.im);
                        }
                    }
                }
            }
        }
    }
}

/// Clears the full-`H` rows of one block before recomputing them.
fn clear_full_h_block(full: &mut Mat, compiled: &Compiled, block: &crate::compile::Block) {
    match block.channel {
        Channel::Dc => {
            let start = block.x_start as usize;
            for row in start..start + block.x_len as usize {
                for column in 0..full.ncols() {
                    full.set(row, column, 0.0);
                }
            }
        }
        Channel::Ac => {
            let base = compiled.x_len(Channel::Dc) as usize;
            let start = base + 2 * block.x_start as usize;
            for row in start..start + 2 * block.x_len as usize {
                for column in 0..full.ncols() {
                    full.set(row, column, 0.0);
                }
            }
        }
    }
}

/// Writes the 2x2 expansion of one complex sensitivity into `H_y`.
fn write_hy(
    hy: &mut Mat,
    measure: &CompiledMeasure,
    column: &InterfaceColumn,
    real: f64,
    imag: f64,
) {
    let y = measure.y_slot as usize;
    let z = column.z_slot as usize;
    if measure.complex {
        if column.complex {
            hy.set(y, z, real);
            hy.set(y + 1, z, imag);
            hy.set(y, z + 1, -imag);
            hy.set(y + 1, z + 1, real);
        } else {
            hy.set(y, z, real);
            hy.set(y + 1, z, imag);
        }
    } else if column.complex {
        hy.set(y, z, real);
        hy.set(y, z + 1, -imag);
    } else {
        hy.set(y, z, real);
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, Channel, Numeric, Scheme};
    use crate::compile::compile;
    use crate::field::Complex64;
    use crate::model::test_support::AcVoltageSource;
    use crate::model::{ElementData, Netlist};
    use crate::solve::BuildCtx;

    fn both_channel_cache() -> (Netlist, crate::compile::Compiled) {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(Some(1.0)));
        netlist.connect(source, 0, a);
        netlist.connect(source, 1, g);
        let b = netlist.add_node();
        let ac_source = netlist.add_element(ElementData::dynamic(Box::new(AcVoltageSource::new(
            Complex64::new(1.0, 0.0),
        ))));
        netlist.connect(ac_source, 0, b);
        netlist.connect(ac_source, 1, g);
        let coupling = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(coupling, 0, a);
        netlist.connect(coupling, 1, b);
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, g);
        let capacitor = netlist.add_element(ElementData::capacitor(0.001));
        netlist.connect(capacitor, 0, a);
        netlist.connect(capacitor, 1, g);
        let compiled = compile(&netlist, [false, false], 0).expect("compiles");
        (netlist, compiled)
    }

    #[test]
    fn omega_rebuild_touches_only_the_ac_block() {
        let (netlist, compiled) = both_channel_cache();
        let ctx = BuildCtx {
            dt: 0.1,
            scheme: Scheme::Trapezoidal,
            omega: 0.0,
        };
        let mut numeric = Numeric::build(&compiled, &netlist, ctx).expect("factors");
        let dc_before = numeric.clusters[0]
            .k_dc
            .as_ref()
            .expect("dc")
            .values()
            .to_vec();
        let ac_before = numeric.clusters[0]
            .k_ac
            .as_ref()
            .expect("ac")
            .values()
            .to_vec();
        let mut blocks = BTreeSet::new();
        blocks.insert((0u32, Channel::Ac));
        numeric
            .rebuild_blocks(
                &compiled,
                &netlist,
                BuildCtx {
                    dt: 0.1,
                    scheme: Scheme::Trapezoidal,
                    omega: 100.0,
                },
                &blocks,
            )
            .expect("rebuilds");
        let dc_after = numeric.clusters[0].k_dc.as_ref().unwrap().values();
        assert_eq!(dc_before, dc_after);
        let ac_after = numeric.clusters[0].k_ac.as_ref().unwrap().values();
        assert_ne!(ac_before, ac_after);
        assert_eq!(numeric.clusters[0].rebuilds, [1, 2]);
        // The caller (`Circuit::ensure_numeric`) updates `omega` after a
        // successful block rebuild; the low-level rebuild itself does not.
    }
}
