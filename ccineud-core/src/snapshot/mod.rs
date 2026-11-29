//! Snapshot assembly.
//!
//! `Snapshot` is the SoA view handed to the UI: node voltages, branch currents,
//! element columns and the warnings of the last accepted step. It is a
//! per-step buffer owned by the `World`; `snapshot()` rebuilds it lazily only
//! after a state change outside a step.

use crate::compile::Compiled;
use crate::diag::Diagnostics;
use crate::field::Complex64;
use crate::model::Channel;
use crate::run::State;
use crate::scheme::Scheme;

/// Snapshot metadata.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct SnapshotMeta {
    /// Simulation time.
    pub t: f64,
    /// Accepted step counter.
    pub step: u64,
    /// Structural version.
    pub topo_epoch: u32,
    /// Current integration scheme.
    pub scheme: Scheme,
}

/// SoA snapshot.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Time, step, epoch and scheme.
    pub meta: SnapshotMeta,
    /// `U_dc` per layout node.
    pub nodes_dc: Vec<f64>,
    /// Real part of `U_ac` per layout node.
    pub nodes_ac_re: Vec<f64>,
    /// Imaginary part of `U_ac` per layout node.
    pub nodes_ac_im: Vec<f64>,
    /// `I_dc` per layout branch.
    pub branches_dc: Vec<f64>,
    /// Real part of `I_ac` per layout branch.
    pub branches_ac_re: Vec<f64>,
    /// Imaginary part of `I_ac` per layout branch.
    pub branches_ac_im: Vec<f64>,
    /// Declared element columns.
    pub columns: Vec<f64>,
    /// Warnings of the last accepted step, plus non-step warnings.
    pub warnings: Diagnostics,
}

impl Snapshot {
    /// Allocates the buffers for a compiled product.
    pub fn new(compiled: &Compiled) -> Snapshot {
        Snapshot {
            meta: SnapshotMeta {
                topo_epoch: compiled.topo_epoch,
                scheme: Scheme::Trapezoidal,
                ..SnapshotMeta::default()
            },
            nodes_dc: vec![0.0; compiled.layout.n_nodes as usize],
            nodes_ac_re: vec![0.0; compiled.layout.n_nodes as usize],
            nodes_ac_im: vec![0.0; compiled.layout.n_nodes as usize],
            branches_dc: vec![0.0; compiled.layout.n_branches as usize],
            branches_ac_re: vec![0.0; compiled.layout.n_branches as usize],
            branches_ac_im: vec![0.0; compiled.layout.n_branches as usize],
            columns: vec![0.0; compiled.layout.n_columns as usize],
            warnings: Vec::new(),
        }
    }

    /// Resizes the buffers for a new compiled product.
    pub fn resize(&mut self, compiled: &Compiled) {
        *self = Snapshot::new(compiled);
    }

    /// Fills the node and branch segments from the current state.
    pub fn refresh(
        &mut self,
        compiled: &Compiled,
        state: &State,
        warnings: &[crate::diag::Diagnostic],
    ) {
        self.meta = SnapshotMeta {
            t: state.t,
            step: state.step_count,
            topo_epoch: compiled.topo_epoch,
            scheme: state.scheme,
        };
        self.nodes_dc.fill(0.0);
        self.nodes_ac_re.fill(0.0);
        self.nodes_ac_im.fill(0.0);
        for (index, layout) in compiled.layout.nodes.iter().enumerate() {
            let Some(layout) = layout else { continue };
            let snapshot = layout.snapshot as usize;
            if let Some(slot) = layout.voltage[Channel::Dc.index()] {
                self.nodes_dc[snapshot] = state.x_dc.get(slot as usize).copied().unwrap_or(0.0);
            }
            if let Some(slot) = layout.voltage[Channel::Ac.index()] {
                let value = state
                    .x_ac
                    .get(slot as usize)
                    .copied()
                    .unwrap_or(Complex64::ZERO);
                self.nodes_ac_re[snapshot] = value.re;
                self.nodes_ac_im[snapshot] = value.im;
            }
            let _ = index;
        }

        self.branches_dc.fill(0.0);
        self.branches_ac_re.fill(0.0);
        self.branches_ac_im.fill(0.0);
        for (index, element) in compiled.elements.iter().enumerate() {
            let Some(element) = element else { continue };
            // The branch segment is dense per element in element order, and the
            // element's group currents are contiguous in `x`, so the i-th
            // branch slot maps to the i-th group current.
            let Some(branch) = compiled
                .layout
                .elements
                .get(index)
                .and_then(|layout| layout.as_ref())
                .and_then(|layout| layout.branch.clone())
            else {
                continue;
            };
            for (offset, branch_index) in (branch.start..branch.end).enumerate() {
                let branch_index = branch_index as usize;
                if let Some(slots) = element.slots.per_channel[Channel::Dc.index()].as_ref() {
                    let slot = slots.group_current.start as usize + offset;
                    self.branches_dc[branch_index] = state.x_dc.get(slot).copied().unwrap_or(0.0);
                }
                if let Some(slots) = element.slots.per_channel[Channel::Ac.index()].as_ref() {
                    let slot = slots.group_current.start as usize + offset;
                    let value = state.x_ac.get(slot).copied().unwrap_or(Complex64::ZERO);
                    self.branches_ac_re[branch_index] = value.re;
                    self.branches_ac_im[branch_index] = value.im;
                }
            }
        }

        self.columns.clear();
        self.columns.extend_from_slice(&state.columns);
        self.warnings.clear();
        self.warnings.extend_from_slice(&state.warnings);
        self.warnings.extend_from_slice(warnings);
    }
}
