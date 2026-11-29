//! Coefficient assembly: `fill_coefficients` into the plan positions, KCL
//! stamping, and the `Data` source refresh.
//!
//! `K` is block diagonal; each cluster owns one `K`/`C` matrix per channel with
//! local (block) row/column indices. Assembly is done once per numeric
//! rebuild; per step only the `Data` source values of the affected elements are
//! refreshed.

use crate::compile::{Compiled, Position};
use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::field::Complex64;
use crate::ids::ElementId;
use crate::linalg::SparseMatrix;
use crate::model::{Channel, Coefficients, ElementOp, Netlist, StampCtx};
use crate::scheme::Scheme;

use super::{ClusterNumeric, Numeric};

/// Numeric rebuild parameters.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BuildCtx {
    /// Step size.
    pub dt: f64,
    /// Integration scheme.
    pub scheme: Scheme,
    /// Reference angular frequency (used by the AC channel only).
    pub omega: f64,
}

/// Per-step evaluation parameters for refreshing `Data` source values.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TimeCtx {
    /// Step size.
    pub dt: f64,
    /// Integration scheme.
    pub scheme: Scheme,
    /// Reference angular frequency.
    pub omega: f64,
    /// Reference phase angle at `t`.
    pub phi: f64,
    /// Evaluation time.
    pub t: f64,
}

/// Intermediate result of coefficient assembly.
pub(crate) struct Assembled {
    pub clusters: Vec<ClusterNumeric>,
    pub coefficients: Vec<Option<[Coefficients; 2]>>,
}

fn stamp_ctx(channel: Channel, ctx: BuildCtx, t: f64, phi: f64) -> StampCtx {
    StampCtx {
        channel,
        dt: ctx.dt,
        scheme: ctx.scheme,
        omega: if channel.is_ac() { ctx.omega } else { 0.0 },
        phi,
        t,
    }
}

/// Fills every element's coefficients and stamps `K`/`C`/bias per cluster.
///
/// The `Data` values written here use `t = 0`, `phi = 0` and are provisional;
/// `refresh_sources` overwrites them before the first step.
pub(crate) fn assemble(
    compiled: &Compiled,
    netlist: &Netlist,
    ctx: BuildCtx,
) -> Result<Assembled, Diagnostics> {
    let mut diagnostics: Diagnostics = Vec::new();
    let mut coefficients: Vec<Option<[Coefficients; 2]>> = vec![None; compiled.elements.len()];

    for (index, element) in compiled.elements.iter().enumerate() {
        let Some(element) = element else {
            continue;
        };
        let Some(netlist_element) = netlist.elements.get(index as u32) else {
            continue;
        };
        let mut both = [Coefficients::new(), Coefficients::new()];
        let mut any = false;
        for channel in Channel::iter() {
            let Some(plan) = element.plans[channel.index()].as_ref() else {
                continue;
            };
            let stamp = stamp_ctx(channel, ctx, 0.0, 0.0);
            netlist_element
                .data
                .fill_coefficients(stamp, &plan.raw, &mut both[channel.index()]);
            if !both[channel.index()].is_finite() {
                diagnostics.push(
                    Diagnostic::error(Code::NonFiniteValue)
                        .with_element(ElementId::new(index as u32))
                        .with_message("element coefficients are not finite"),
                );
            }
            any = true;
        }
        if any {
            coefficients[index] = Some(both);
        }
    }
    if has_error(&diagnostics) {
        return Err(diagnostics);
    }

    let mut clusters: Vec<ClusterNumeric> = (0..compiled.clusters.len())
        .map(|_| ClusterNumeric::default())
        .collect();

    for cluster_index in 0..compiled.clusters.len() {
        for channel in Channel::iter() {
            let Some(block) = compiled.block(cluster_index as u32, channel) else {
                continue;
            };
            let cluster = &compiled.clusters[cluster_index];
            let k_pattern = cluster
                .k_pattern
                .as_ref()
                .expect("a block implies a K pattern")
                .clone();
            let c_pattern = cluster
                .c_pattern
                .as_ref()
                .expect("a block implies a C pattern")
                .clone();

            match channel {
                Channel::Dc => {
                    let mut k = SparseMatrix::<f64>::zeroed(k_pattern);
                    let mut c = SparseMatrix::<f64>::zeroed(c_pattern);
                    let mut bias = vec![0.0f64; block.bias_count as usize];
                    for stamp in &block.kcl_stamps {
                        k.add(stamp.row, stamp.col, stamp.sign);
                    }
                    for (index, element) in compiled.elements.iter().enumerate() {
                        let Some(element) = element else { continue };
                        if element.cluster != Some(cluster_index as u32) {
                            continue;
                        }
                        let Some(plan) = element.plans[Channel::Dc.index()].as_ref() else {
                            continue;
                        };
                        let Some(coefficients) = coefficients[index].as_ref() else {
                            continue;
                        };
                        let coefficients = &coefficients[Channel::Dc.index()];
                        for (term, position) in plan.k_positions.iter().enumerate() {
                            match position {
                                Position::Slot(slot) => {
                                    k.add_slot(*slot, dc_value(coefficients.k[term]));
                                }
                                Position::Bias(index) => {
                                    bias[*index as usize] += dc_value(coefficients.k[term]);
                                }
                                Position::Dropped => {}
                            }
                        }
                        for (term, position) in plan.c_positions.iter().enumerate() {
                            if let Position::Slot(slot) = position {
                                c.add_slot(*slot, dc_value(coefficients.c[term]));
                            }
                        }
                    }
                    let numeric = &mut clusters[cluster_index];
                    numeric.k_dc = Some(k);
                    numeric.c_dc = Some(c);
                    numeric.bias_dc = bias;
                }
                Channel::Ac => {
                    let mut k = SparseMatrix::<Complex64>::zeroed(k_pattern);
                    let mut c = SparseMatrix::<Complex64>::zeroed(c_pattern);
                    let mut bias = vec![Complex64::ZERO; block.bias_count as usize];
                    for stamp in &block.kcl_stamps {
                        k.add(stamp.row, stamp.col, Complex64::new(stamp.sign, 0.0));
                    }
                    for (index, element) in compiled.elements.iter().enumerate() {
                        let Some(element) = element else { continue };
                        if element.cluster != Some(cluster_index as u32) {
                            continue;
                        }
                        let Some(plan) = element.plans[Channel::Ac.index()].as_ref() else {
                            continue;
                        };
                        let Some(coefficients) = coefficients[index].as_ref() else {
                            continue;
                        };
                        let coefficients = &coefficients[Channel::Ac.index()];
                        for (term, position) in plan.k_positions.iter().enumerate() {
                            match position {
                                Position::Slot(slot) => {
                                    k.add_slot(*slot, coefficients.k[term]);
                                }
                                Position::Bias(index) => {
                                    bias[*index as usize] += coefficients.k[term];
                                }
                                Position::Dropped => {}
                            }
                        }
                        for (term, position) in plan.c_positions.iter().enumerate() {
                            if let Position::Slot(slot) = position {
                                c.add_slot(*slot, coefficients.c[term]);
                            }
                        }
                    }
                    let numeric = &mut clusters[cluster_index];
                    numeric.k_ac = Some(k);
                    numeric.c_ac = Some(c);
                    numeric.bias_ac = bias;
                }
            }
        }
    }

    Ok(Assembled {
        clusters,
        coefficients,
    })
}

impl Numeric {
    /// Re-fills the `Data` source values of the elements that own them.
    ///
    /// Only the affected elements are touched; their `K`/`C` coefficients are
    /// recomputed as well but not re-stamped (they do not depend on `t`).
    pub fn refresh_sources(&mut self, compiled: &Compiled, netlist: &Netlist, ctx: TimeCtx) {
        for (index, element) in compiled.elements.iter().enumerate() {
            let Some(element) = element else {
                continue;
            };
            let Some(netlist_element) = netlist.elements.get(index as u32) else {
                continue;
            };
            for channel in Channel::iter() {
                let Some(plan) = element.plans[channel.index()].as_ref() else {
                    continue;
                };
                if plan.data_columns.is_empty() {
                    continue;
                }
                let Some(coefficients) = self.coefficients[index].as_mut() else {
                    continue;
                };
                let stamp = StampCtx {
                    channel,
                    dt: ctx.dt,
                    scheme: ctx.scheme,
                    omega: if channel.is_ac() { ctx.omega } else { 0.0 },
                    phi: ctx.phi,
                    t: ctx.t,
                };
                netlist_element.data.fill_coefficients(
                    stamp,
                    &plan.raw,
                    &mut coefficients[channel.index()],
                );
            }
        }
    }
}

/// Converts a coefficient to the DC channel's real scalar.
#[inline]
pub(crate) fn dc_value(value: Complex64) -> f64 {
    debug_assert!(
        value.im == 0.0,
        "DC-channel coefficients must be real, got {value:?}"
    );
    value.re
}
