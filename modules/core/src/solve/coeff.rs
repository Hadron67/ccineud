//! Coefficient assembly: `fill_coefficients` into the plan positions and KCL
//! stamping.
//!
//! Assembly is block scoped: `assemble_block` builds one `(cluster, channel)`
//! pair, so a numeric-level edit only redoes the blocks of the edited
//! element's cluster and an `omega` update only redoes the AC blocks.
//!
//! # What is assembled
//!
//! For every element of the cluster, [`ElementOp::fill_coefficients`] writes the
//! `K`/`C`/`E` values for the current channel and `(dt, scheme, omega)`. The
//! values are stamped into the compiled plan's positions: a `Slot` becomes a
//! `(row, column)` entry of the cluster matrix, a `Bias` becomes a right-hand
//! side constant, and a term on a reference node is dropped. KCL is not part of
//! the element plan: the group-current table contributes `+1` at the terminal
//! node and `-1` at the return node, computed here from the compiled stamps.
//!
//! `Data` source values are copied into the block's `E` column table from the
//! element coefficient slice; `Interface` columns are left for the step, which
//! reads them from the interface source vector. A coefficient that is not
//! finite aborts the build with [`NumericError::NonFiniteCoefficients`] carrying
//! the element handle, instead of propagating a NaN into the solve.
//!
//! The matrices use the fixed patterns built by the compilation layer. Numeric
//! values never change the pattern, and iteration over the pattern is in
//! ascending row/column order.

use crate::compile::{Compiled, Position};
use crate::field::Complex64;
use crate::linalg::SparseMatrix;
use crate::model::{Channel, Coefficients, Element, ElementOp, Netlist, StampCtx};
use crate::scheme::Scheme;
use ccineud_util::id::Id;

use super::{ClusterNumeric, NumericError};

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

/// Matrices of one freshly assembled block.
pub(super) enum BlockMatrices {
    Dc {
        k: SparseMatrix<f64>,
        c: SparseMatrix<f64>,
        bias: Vec<f64>,
    },
    Ac {
        k: SparseMatrix<Complex64>,
        c: SparseMatrix<Complex64>,
        bias: Vec<Complex64>,
    },
}

fn stamp_ctx(channel: Channel, ctx: BuildCtx) -> StampCtx {
    StampCtx {
        channel,
        dt: ctx.dt,
        scheme: ctx.scheme,
        omega: if channel.is_ac() { ctx.omega } else { 0.0 },
    }
}

/// Fills every element's coefficients.
pub(super) fn fill_all_coefficients(
    compiled: &Compiled,
    netlist: &Netlist,
    ctx: BuildCtx,
) -> Result<Vec<Option<[Coefficients; 2]>>, NumericError> {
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
            let stamp = stamp_ctx(channel, ctx);
            netlist_element
                .data
                .fill_coefficients(stamp, &plan.raw, &mut both[channel.index()]);
            if !both[channel.index()].is_finite() {
                return Err(NumericError::NonFiniteCoefficients {
                    element: Id::<Element>::new(index as u32),
                });
            }
            any = true;
        }
        if any {
            coefficients[index] = Some(both);
        }
    }
    Ok(coefficients)
}

/// Re-fills one element's coefficients on one channel.
pub(super) fn refresh_element(
    compiled: &Compiled,
    netlist: &Netlist,
    index: usize,
    channel: Channel,
    ctx: BuildCtx,
) -> Option<Coefficients> {
    let element = compiled.elements.get(index)?.as_ref()?;
    let plan = element.plans[channel.index()].as_ref()?;
    let netlist_element = netlist.elements.get(index as u32)?;
    let mut coefficients = Coefficients::new();
    netlist_element
        .data
        .fill_coefficients(stamp_ctx(channel, ctx), &plan.raw, &mut coefficients);
    Some(coefficients)
}

/// Assembles one block's `K`, `C` and bias vector.
pub(super) fn assemble_block(
    compiled: &Compiled,
    coefficients: &[Option<[Coefficients; 2]>],
    block_index: usize,
) -> BlockMatrices {
    let block = &compiled.blocks[block_index];
    let cluster = &compiled.clusters[block.cluster as usize];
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
    match block.channel {
        Channel::Dc => {
            let mut k = SparseMatrix::<f64>::zeroed(k_pattern);
            let mut c = SparseMatrix::<f64>::zeroed(c_pattern);
            let mut bias = vec![0.0f64; block.bias_count as usize];
            for stamp in &block.kcl_stamps {
                k.add(stamp.row, stamp.col, stamp.sign);
            }
            for (index, element) in compiled.elements.iter().enumerate() {
                let Some(element) = element else { continue };
                if element.cluster != Some(block.cluster) {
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
            BlockMatrices::Dc { k, c, bias }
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
                if element.cluster != Some(block.cluster) {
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
                        Position::Slot(slot) => k.add_slot(*slot, coefficients.k[term]),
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
            BlockMatrices::Ac { k, c, bias }
        }
    }
}

/// Converts a coefficient to the DC channel's real scalar.
#[inline]
pub(super) fn dc_value(value: Complex64) -> f64 {
    debug_assert!(
        value.im == 0.0,
        "DC-channel coefficients must be real, got {value:?}"
    );
    value.re
}

/// Installs assembled matrices into one cluster's numeric record.
pub(super) fn install_block(
    cluster: &mut ClusterNumeric,
    channel: Channel,
    matrices: BlockMatrices,
) {
    match (channel, matrices) {
        (Channel::Dc, BlockMatrices::Dc { k, c, bias }) => {
            cluster.k_dc = Some(k);
            cluster.c_dc = Some(c);
            cluster.bias_dc = bias;
        }
        (Channel::Ac, BlockMatrices::Ac { k, c, bias }) => {
            cluster.k_ac = Some(k);
            cluster.c_ac = Some(c);
            cluster.bias_ac = bias;
        }
        _ => unreachable!("block matrices must match the channel"),
    }
}
