//! Newton iteration of the interface equations.
//!
//! One iteration is: evaluate every element's sources `z = g(u)`, compose
//! `y = y0 + H_y z`, evaluate the residuals and local Jacobians, check the
//! component-wise convergence norm, then solve each component's dense Jacobian
//! and update `u`. Convergence is `||F||_inf <= atol + rtol*||u||_inf`.

use crate::compile::Compiled;
use crate::linalg::{DenseLu, Mat};
use crate::model::{ElementOp, Netlist, ResidualCtx, SourceCtx};

use super::residual::assemble_component;
use super::{InterfaceStep, InterfaceWorkspace};

/// Newton did not converge (or hit a singular Jacobian / non-finite value).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct NewtonFailure {
    /// Iterations performed.
    pub iterations: u32,
}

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
            for (target, value) in y.iter_mut().zip(y0.iter()) {
                *target = *value;
            }
            return Ok(());
        }
        let max_iterations = step.max_iter.max(1);
        for iteration in 0..max_iterations {
            self.evaluate_sources(compiled, netlist, step, u, u_prev, z);
            apply_hy(hy, y0, z, y);
            self.evaluate_residual(compiled, netlist, step, u, u_prev, y, y_prev);
            if self.f.iter().any(|value| !value.is_finite()) {
                return Err(NewtonFailure {
                    iterations: iteration + 1,
                });
            }

            let mut converged = true;
            for component in &compiled.interface_components {
                if component.u_len == 0 {
                    continue;
                }
                let mut norm_f = 0.0f64;
                let mut norm_u = 0.0f64;
                for &slot in &component.u_global {
                    norm_f = norm_f.max(self.f[slot as usize].abs());
                    norm_u = norm_u.max(u[slot as usize].abs());
                }
                if norm_f > step.atol + step.rtol * norm_u {
                    converged = false;
                    break;
                }
            }
            if converged {
                return Ok(());
            }

            for (component_index, component) in compiled.interface_components.iter().enumerate() {
                if component.u_len == 0 {
                    continue;
                }
                assemble_component(
                    compiled,
                    &self.works,
                    hy,
                    component_index,
                    &self.f,
                    &mut self.jacobian,
                    &mut self.rhs,
                );
                let lu = match DenseLu::factor(&self.jacobian) {
                    Ok(lu) => lu,
                    Err(_) => {
                        return Err(NewtonFailure {
                            iterations: iteration + 1,
                        })
                    }
                };
                if lu.solve(&mut self.rhs).is_err() {
                    return Err(NewtonFailure {
                        iterations: iteration + 1,
                    });
                }
                for (local, &slot) in component.u_global.iter().enumerate() {
                    u[slot as usize] -= self.rhs[local];
                }
            }
        }
        Err(NewtonFailure {
            iterations: max_iterations,
        })
    }

    fn evaluate_sources(
        &mut self,
        compiled: &Compiled,
        netlist: &Netlist,
        step: InterfaceStep,
        u: &[f64],
        u_prev: &[f64],
        z: &mut [f64],
    ) {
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
                t: step.t,
                dt: step.dt,
                scheme: step.scheme,
                omega: step.omega,
                phi: step.phi,
                u: u.get(u_range.clone()).unwrap_or(&[]),
                u_prev: u_prev.get(u_range.clone()).unwrap_or(&[]),
                work,
            };
            let (values, dgdu) = netlist_element.data.sources(ctx);
            let count = values.len().min(z_range.len());
            z[z_range.start..z_range.start + count].copy_from_slice(&values[..count]);
            debug_assert_eq!(dgdu.rows as usize, z_range.len());
        }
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
    ) {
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
                    t: step.t,
                    dt: step.dt,
                    scheme: step.scheme,
                    omega: step.omega,
                    phi: step.phi,
                    u: u.get(u_range.clone()).unwrap_or(&[]),
                    u_prev: u_prev.get(u_range.clone()).unwrap_or(&[]),
                    work,
                },
                y: y.get(y_range.clone()).unwrap_or(&[]),
                y_prev: y_prev.get(y_range).unwrap_or(&[]),
            };
            let (values, _, _) = netlist_element.data.residual(ctx);
            let count = values.len().min(u_range.len());
            self.f[u_range.start..u_range.start + count].copy_from_slice(&values[..count]);
        }
    }
}

/// `y = y0 + H_y z`.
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
