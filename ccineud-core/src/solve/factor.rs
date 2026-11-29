//! Numeric factorisation and `H_y`.
//!
//! Each cluster's `K` is factorised per channel by reusing the shared symbolic
//! factorisation. `H_y` is assembled from the interface source columns and the
//! measurement rows: for every complex source column the response to a unit
//! real and a unit imaginary excitation is solved, then expanded into the 2x2
//! real blocks that `H_y` uses.

use crate::compile::{Compiled, CompiledMeasure, InterfaceColumn};
use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::field::Complex64;
use crate::linalg::Mat;
use crate::model::{Channel, Coefficients};
use crate::scheme::Scheme;

use super::coeff::{assemble, BuildCtx};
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
    /// Builds the numeric product from a compiled product and a netlist.
    pub fn build(
        compiled: &Compiled,
        netlist: &crate::model::Netlist,
        ctx: BuildCtx,
    ) -> Result<Numeric, Diagnostics> {
        let assembled = assemble(compiled, netlist, ctx)?;
        let mut clusters = assembled.clusters;
        let mut diagnostics: Diagnostics = Vec::new();

        for cluster_index in 0..clusters.len() {
            let Some(symbolic) = compiled.clusters[cluster_index].symbolic.as_ref() else {
                continue;
            };
            let dc_factor = clusters[cluster_index]
                .k_dc
                .as_ref()
                .map(|k| symbolic.factor(k));
            if let Some(result) = dc_factor {
                match result {
                    Ok(lu) => clusters[cluster_index].lu_dc = Some(lu),
                    Err(error) => push_factor_error(
                        &mut diagnostics,
                        compiled,
                        cluster_index,
                        Channel::Dc,
                        error.step,
                    ),
                }
            }
            let ac_factor = clusters[cluster_index]
                .k_ac
                .as_ref()
                .map(|k| symbolic.factor(k));
            if let Some(result) = ac_factor {
                match result {
                    Ok(lu) => clusters[cluster_index].lu_ac = Some(lu),
                    Err(error) => push_factor_error(
                        &mut diagnostics,
                        compiled,
                        cluster_index,
                        Channel::Ac,
                        error.step,
                    ),
                }
            }
        }

        if has_error(&diagnostics) {
            return Err(diagnostics);
        }

        let hy = build_hy(compiled, &mut clusters);
        Ok(Numeric {
            clusters,
            coefficients: assembled.coefficients,
            hy,
            dt: ctx.dt,
            scheme: ctx.scheme,
            omega: ctx.omega,
            scratch_dc: Vec::new(),
            scratch_ac: Vec::new(),
        })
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
    pub fn lu_dc(&self, cluster: u32) -> Option<&crate::linalg::SparseLu<f64>> {
        self.clusters.get(cluster as usize)?.lu_dc.as_ref()
    }

    /// Numeric LU of one cluster / channel, if it exists.
    pub fn lu_ac(&self, cluster: u32) -> Option<&crate::linalg::SparseLu<Complex64>> {
        self.clusters.get(cluster as usize)?.lu_ac.as_ref()
    }
}

fn push_factor_error(
    diagnostics: &mut Diagnostics,
    compiled: &Compiled,
    cluster: usize,
    channel: Channel,
    step: u32,
) {
    let mut diagnostic = Diagnostic::error(Code::NumericSingular).with_message(format!(
        "numeric LU pivot vanished at step {step} ({channel:?})"
    ));
    for (index, element) in compiled.elements.iter().enumerate() {
        if let Some(element) = element {
            if element.cluster == Some(cluster as u32) {
                diagnostic = diagnostic.with_element(crate::ids::ElementId::new(index as u32));
            }
        }
    }
    diagnostics.push(diagnostic);
}

/// Builds `H_y` from the interface columns and measurement rows.
fn build_hy(compiled: &Compiled, clusters: &mut [ClusterNumeric]) -> Mat {
    let mut hy = Mat::zeros(compiled.layout.n_y, compiled.layout.n_z);
    for block in &compiled.blocks {
        if block.measurements.is_empty() || block.interface_columns.is_empty() {
            continue;
        }
        let cluster_index = block.cluster as usize;
        match block.channel {
            Channel::Dc => {
                let Some(lu) = clusters[cluster_index].lu_dc.as_mut() else {
                    continue;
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
                        write_hy(&mut hy, measure, column, value, 0.0);
                    }
                }
            }
            Channel::Ac => {
                let Some(lu) = clusters[cluster_index].lu_ac.as_mut() else {
                    continue;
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
                        write_hy(&mut hy, measure, column, value.re, value.im);
                    }
                }
            }
        }
    }
    hy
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
