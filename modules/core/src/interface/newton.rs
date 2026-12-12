//! Newton iteration of the interface equations.
//!
//! One iteration is: evaluate every element's sources $z = g(u)$, compose
//! $y = y_0 + H_y z$, evaluate the residuals and local Jacobians, check the
//! global convergence norm $\lVert F\rVert_\infty \le \mathrm{atol} + \mathrm{rtol}\lVert u\rVert_\infty$, then solve
//! each component's dense Jacobian and update `u`.
//!
//! # Iteration and failure
//!
//! The initial guess is the previous step's `u` (hot start). The criterion is
//! one infinite norm over the whole interface vector, not one test per
//! component. Each component is assembled, factored densely and solved in
//! place; the iteration stops successfully when the global residual is below
//! $\mathrm{atol} + \mathrm{rtol}\lVert u\rVert_\infty$, or with the last iterate when the limit is reached.
//!
//! There is one attempt per step. A non-converged iteration, a non-finite
//! residual/iterate, a singular component Jacobian or a contract violation
//! returns [`NewtonFailure`]; the caller rejects the step and does not reduce
//! `dt` or retry. Nothing is committed before the interface succeeds, so the
//! failure path needs no rollback.
//!
//! When the interface has no unknowns, the Newton still evaluates the source
//! values and composes $y = y_0 + H_y z$, because source values may depend on
//! time or `omega` even without a Newton system.

use crate::compile::Compiled;
use crate::linalg::Mat;
use crate::model::Element;
use crate::model::{ElementOp, Netlist, ResidualCtx, SourceCtx};
use ccineud_util::id::Id;

use super::{InterfaceStep, InterfaceWorkspace};

/// Why the interface Newton failed.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NewtonFailureKind {
    /// The iteration limit was reached without meeting the criterion.
    NotConverged,
    /// A component Jacobian was singular.
    Singular,
    /// A residual or iterate became non-finite.
    NonFinite,
    /// An element implementation returned slices or matrices that do not match
    /// its declaration.
    ContractViolation {
        /// Element that violated its contract.
        element: Id<Element>,
    },
}

/// The interface Newton failed for one step.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct NewtonFailure {
    /// Iterations performed.
    pub iterations: u32,
    /// What went wrong.
    pub kind: NewtonFailureKind,
}

impl NewtonFailure {
    fn new(iterations: u32, kind: NewtonFailureKind) -> NewtonFailure {
        NewtonFailure { iterations, kind }
    }
}

impl std::fmt::Display for NewtonFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind {
            NewtonFailureKind::NotConverged => write!(
                f,
                "interface Newton did not converge after {} iteration(s)",
                self.iterations
            ),
            NewtonFailureKind::Singular => f.write_str("interface Newton Jacobian is singular"),
            NewtonFailureKind::NonFinite => {
                f.write_str("interface Newton produced a non-finite value")
            }
            NewtonFailureKind::ContractViolation { element } => {
                write!(f, "element {element:?} violated its declaration")
            }
        }
    }
}

impl std::error::Error for NewtonFailure {}

impl InterfaceWorkspace {
    /// Runs the interface Newton for one step.
    ///
    /// `y0` is the linear part of the measurements (`M x0`), `hy` the numeric
    /// sensitivity, `u_prev`/`y_prev` the previous step's values. On success
    /// `u`, `z` and `y` hold the converged values; on failure they hold the
    /// last iterate (the caller rejects the step and does not commit).
    #[allow(clippy::too_many_arguments)]
    pub fn solve_step(
        &mut self,
        compiled: &Compiled,
        netlist: &Netlist,
        step: InterfaceStep,
        hy: &Mat,
        y0: &[f64],
        u_prev: &[f64],
        u: &mut [f64],
        z: &mut [f64],
        y: &mut [f64],
        y_prev: &[f64],
    ) -> Result<(), NewtonFailure> {
        z.fill(0.0);
        if compiled.interface_components.is_empty() || compiled.layout.n_u == 0 {
            // No interface unknowns to solve, but source values may still
            // depend on time / omega, and `y` must include `H_y z`.
            self.evaluate_sources(compiled, netlist, step, u, u_prev, z, 0)?;
            apply_hy(hy, y0, z, y);
            return Ok(());
        }
        let max_iterations = step.max_iter.max(1);
        for iteration in 0..max_iterations {
            self.evaluate_sources(compiled, netlist, step, u, u_prev, z, iteration + 1)?;
            apply_hy(hy, y0, z, y);
            self.evaluate_residual(compiled, netlist, step, u, u_prev, y, y_prev, iteration + 1)?;
            if self.f.iter().any(|value| !value.is_finite()) {
                return Err(NewtonFailure::new(
                    iteration + 1,
                    NewtonFailureKind::NonFinite,
                ));
            }

            // The criterion is global: one infinite norm for the
            // whole interface vector, not one test per Newton component.
            if converged(&self.f, u, step.atol, step.rtol) {
                return Ok(());
            }

            for (component_index, component) in compiled.interface_components.iter().enumerate() {
                if component.u_len == 0 {
                    continue;
                }
                self.assemble_component(compiled, hy, component_index);
                if self.lu.refactor(&self.jacobian).is_err() {
                    return Err(NewtonFailure::new(
                        iteration + 1,
                        NewtonFailureKind::Singular,
                    ));
                }
                if self
                    .lu
                    .solve_with(&mut self.rhs, &mut self.lu_scratch)
                    .is_err()
                {
                    return Err(NewtonFailure::new(
                        iteration + 1,
                        NewtonFailureKind::Singular,
                    ));
                }
                for (local, &slot) in component.u_global.iter().enumerate() {
                    u[slot as usize] -= self.rhs[local];
                }
            }
        }
        Err(NewtonFailure::new(
            max_iterations,
            NewtonFailureKind::NotConverged,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_sources(
        &mut self,
        compiled: &Compiled,
        netlist: &Netlist,
        step: InterfaceStep,
        u: &[f64],
        u_prev: &[f64],
        z: &mut [f64],
        iteration: u32,
    ) -> Result<(), NewtonFailure> {
        z.fill(0.0);
        for (index, element) in compiled.elements.iter().enumerate() {
            let Some(element) = element else { continue };
            if element.slots.z.is_empty() {
                continue;
            }
            let Some(netlist_element) = netlist.elements.get(index as u32) else {
                continue;
            };
            let Some(work) = self.works[index].as_mut() else {
                continue;
            };
            let u_range = element.slots.u.start as usize..element.slots.u.end as usize;
            let z_range = element.slots.z.start as usize..element.slots.z.end as usize;
            let ctx = SourceCtx {
                dt: step.dt,
                scheme: step.scheme,
                omega: step.omega,
                phi: step.phi,
                u: u.get(u_range.clone()).unwrap_or(&[]),
                u_prev: u_prev.get(u_range.clone()).unwrap_or(&[]),
                work,
            };
            let (values, dgdu) = netlist_element.data.sources(ctx);
            // The declaration fixes the counts; a short or long slice would
            // leave stale zeros in `z` and let Newton "converge" on a wrong
            // residual. Reject it in every build profile.
            if values.len() != z_range.len()
                || dgdu.rows as usize != z_range.len()
                || dgdu.cols as usize != u_range.len()
            {
                return Err(NewtonFailure::new(
                    iteration,
                    NewtonFailureKind::ContractViolation {
                        element: Id::<Element>::new(index as u32),
                    },
                ));
            }
            z[z_range.clone()].copy_from_slice(values);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_residual(
        &mut self,
        compiled: &Compiled,
        netlist: &Netlist,
        step: InterfaceStep,
        u: &[f64],
        u_prev: &[f64],
        y: &[f64],
        y_prev: &[f64],
        iteration: u32,
    ) -> Result<(), NewtonFailure> {
        self.f.fill(0.0);
        for (index, element) in compiled.elements.iter().enumerate() {
            let Some(element) = element else { continue };
            if element.slots.u.is_empty() {
                continue;
            }
            let Some(netlist_element) = netlist.elements.get(index as u32) else {
                continue;
            };
            let Some(work) = self.works[index].as_mut() else {
                continue;
            };
            let u_range = element.slots.u.start as usize..element.slots.u.end as usize;
            let y_range = element.slots.y.start as usize..element.slots.y.end as usize;
            let ctx = ResidualCtx {
                source: SourceCtx {
                    dt: step.dt,
                    scheme: step.scheme,
                    omega: step.omega,
                    phi: step.phi,
                    u: u.get(u_range.clone()).unwrap_or(&[]),
                    u_prev: u_prev.get(u_range.clone()).unwrap_or(&[]),
                    work,
                },
                y: y.get(y_range.clone()).unwrap_or(&[]),
                y_prev: y_prev.get(y_range.clone()).unwrap_or(&[]),
            };
            let (values, dfdu, dfdy) = netlist_element.data.residual(ctx);
            // The residual length must equal the declared interface-unknown
            // dimension; truncating would silently drop equations.
            if values.len() != u_range.len()
                || dfdu.rows as usize != u_range.len()
                || dfdu.cols as usize != u_range.len()
                || dfdy.rows as usize != u_range.len()
                || dfdy.cols as usize != y_range.len()
            {
                return Err(NewtonFailure::new(
                    iteration,
                    NewtonFailureKind::ContractViolation {
                        element: Id::<Element>::new(index as u32),
                    },
                ));
            }
            self.f[u_range.clone()].copy_from_slice(values);
        }
        Ok(())
    }
}

/// Global convergence test: $\lVert F\rVert_\infty \le \mathrm{atol} + \mathrm{rtol}\lVert u\rVert_\infty$.
///
/// One norm over the whole interface vector; a per-component
/// test would make components with a large `u` looser than components with a
/// small one.
fn converged(f: &[f64], u: &[f64], atol: f64, rtol: f64) -> bool {
    let norm_f = f.iter().fold(0.0f64, |norm, value| norm.max(value.abs()));
    let norm_u = u.iter().fold(0.0f64, |norm, value| norm.max(value.abs()));
    norm_f <= atol + rtol * norm_u
}

/// $y = y_0 + H_y z$.
fn apply_hy(hy: &Mat, y0: &[f64], z: &[f64], y: &mut [f64]) {
    for (index, target) in y.iter_mut().enumerate() {
        let mut value = y0.get(index).copied().unwrap_or(0.0);
        for (column, z_value) in z.iter().enumerate() {
            if *z_value != 0.0 {
                value += hy.at(index, column) * z_value;
            }
        }
        *target = value;
    }
}

#[cfg(test)]
mod tests {
    use super::converged;

    #[test]
    fn the_convergence_norm_is_global_not_per_component() {
        // Component A has a huge `u` and a tiny residual, component B has a
        // zero `u` and the same residual. A per-component test would reject B;
        // the global norm accepts the whole vector.
        let f = [0.0, 1.0e-3];
        let u = [1.0e9, 0.0];
        assert!(converged(&f, &u, 1.0e-10, 1.0e-10));
        // The same vector treated alone (one component) is rejected: the
        // threshold then only carries `atol`.
        assert!(!converged(&[1.0e-3], &[0.0], 1.0e-10, 1.0e-10));
        // Without the large component the global norm also rejects it.
        assert!(!converged(&[0.0, 1.0e-3], &[1.0, 0.0], 1.0e-10, 1.0e-10));
    }
}
