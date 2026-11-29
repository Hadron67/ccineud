//! Numeric factorisation and `H_y`.
//!
//! Each cluster's `K` is factorised per channel by reusing the shared symbolic
//! factorisation. `H_y` is assembled from the interface source columns and the
//! measurement rows. Rebuilds are block scoped: a numeric-level edit only
//! redoes the blocks of the edited element's cluster, and an `omega` update
//! only redoes the AC blocks.

use std::collections::BTreeSet;

use crate::compile::{Compiled, CompiledMeasure, InterfaceColumn};
use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::field::Complex64;
use crate::linalg::{Mat, SparseLu, SymbolicLu};
use crate::model::{Channel, Coefficients};
use crate::scheme::Scheme;

use super::coeff::{
    assemble_block, fill_all_coefficients, install_block, refresh_element, BuildCtx,
};
use super::ClusterNumeric;

/// The numeric product: coefficients, factors, `H_y` and solve scratch.
#[derive(Debug)]
pub struct Numeric {
    /// Per-cluster numeric data.
    pub clusters: Vec<ClusterNumeric>,
    /// Per-element coefficients, indexed by `ElementId` slot.
    pub coefficients: Vec<Option<[Coefficients; 2]>>,
    /// `n_y x n_z` real sensitivity matrix.
    pub hy: Mat,
    /// Step size the product was built for.
    pub dt: f64,
    /// Scheme the product was built for.
    pub scheme: Scheme,
    /// Reference frequency the product was built for.
    pub omega: f64,
    pub(crate) scratch_dc: Vec<f64>,
    pub(crate) scratch_ac: Vec<Complex64>,
}

impl Numeric {
    /// Builds the whole numeric product from a compiled product and a netlist.
    pub fn build(
        compiled: &Compiled,
        netlist: &crate::model::Netlist,
        ctx: BuildCtx,
    ) -> Result<Numeric, Diagnostics> {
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
        let mut diagnostics: Diagnostics = Vec::new();
        for cluster_index in 0..clusters.len() {
            let symbolic = compiled.clusters[cluster_index].symbolic.as_ref();
            for channel in Channel::iter() {
                if let Err(block_diagnostics) =
                    factor_block(symbolic, &mut clusters, cluster_index, channel)
                {
                    diagnostics.extend(block_diagnostics);
                }
            }
        }
        if has_error(&diagnostics) {
            return Err(diagnostics);
        }
        for block in &compiled.blocks {
            clusters[block.cluster as usize].rebuilds[block.channel.index()] += 1;
        }
        let mut hy = Mat::zeros(compiled.layout.n_y, compiled.layout.n_z);
        for block_index in 0..compiled.blocks.len() {
            fill_hy_block(compiled, &mut clusters, block_index, &mut hy);
        }
        Ok(Numeric {
            clusters,
            coefficients,
            hy,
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
    ) -> Result<(), Diagnostics> {
        debug_assert_eq!(self.dt, ctx.dt);
        debug_assert_eq!(self.scheme, ctx.scheme);
        let mut diagnostics = Diagnostics::new();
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
            if let Err(block_diagnostics) = factor_block(
                symbolic,
                &mut self.clusters,
                cluster_index as usize,
                channel,
            ) {
                diagnostics.extend(block_diagnostics);
                continue;
            }
            self.clusters[cluster_index as usize].rebuilds[channel.index()] += 1;
            let block = &compiled.blocks[block_index];
            clear_hy_rows(&mut self.hy, compiled, block);
            fill_hy_block(compiled, &mut self.clusters, block_index, &mut self.hy);
        }
        if has_error(&diagnostics) {
            return Err(diagnostics);
        }
        Ok(())
    }

    /// `H_y`.
    #[inline]
    pub fn hy(&self) -> &Mat {
        &self.hy
    }

    /// Whether the product matches `(dt, scheme, omega)`.
    pub fn matches(&self, ctx: BuildCtx) -> bool {
        self.dt == ctx.dt && self.scheme == ctx.scheme && self.omega == ctx.omega
    }

    /// Numeric LU of one cluster / channel, if it exists.
    pub fn lu_dc(&self, cluster: u32) -> Option<&SparseLu<f64>> {
        self.clusters.get(cluster as usize)?.lu_dc.as_ref()
    }

    /// Numeric LU of one cluster / channel, if it exists.
    pub fn lu_ac(&self, cluster: u32) -> Option<&SparseLu<Complex64>> {
        self.clusters.get(cluster as usize)?.lu_ac.as_ref()
    }
}

/// Factorises one block and stores the factors.
fn factor_block(
    symbolic: Option<&SymbolicLu>,
    clusters: &mut [ClusterNumeric],
    cluster_index: usize,
    channel: Channel,
) -> Result<(), Diagnostics> {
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
                Some(Err(error)) => {
                    return Err(factor_diagnostics(cluster_index, channel, error.step))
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
                Some(Err(error)) => {
                    return Err(factor_diagnostics(cluster_index, channel, error.step))
                }
                None => {}
            }
        }
    }
    Ok(())
}

fn factor_diagnostics(cluster: usize, channel: Channel, step: u32) -> Diagnostics {
    vec![
        Diagnostic::error(Code::NumericSingular).with_message(format!(
            "numeric LU pivot vanished at step {step} ({channel:?}, cluster {cluster})"
        )),
    ]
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

/// Computes the `H_y` block of one `(cluster, channel)` pair.
fn fill_hy_block(
    compiled: &Compiled,
    clusters: &mut [ClusterNumeric],
    block_index: usize,
    hy: &mut Mat,
) {
    let block = &compiled.blocks[block_index];
    if block.measurements.is_empty() || block.interface_columns.is_empty() {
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
            }
        }
        Channel::Ac => {
            let Some(lu) = clusters[cluster_index].lu_ac.as_mut() else {
                return;
            };
            let mut rhs = vec![Complex64::ZERO; block.rows as usize];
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
    use super::*;
    use crate::compile::compile;
    use crate::model::{ElementData, Netlist, Waveform};
    use crate::solve::BuildCtx;

    fn both_channel_cache() -> (Netlist, crate::compile::Compiled) {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true).unwrap();
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(1.0)),
            Some(Waveform::Const(1.0)),
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, g).unwrap();
        let capacitor = netlist.add_element(ElementData::capacitor(0.001));
        netlist.connect(capacitor, 0, a).unwrap();
        netlist.connect(capacitor, 1, g).unwrap();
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
        // The caller (`World::ensure_numeric`) updates `omega` after a
        // successful block rebuild; the low-level rebuild itself does not.
    }
}
