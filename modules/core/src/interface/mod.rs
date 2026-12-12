//! Interface layer: the small nonlinear system of the devices.
//!
//! Three real vectors are the whole interface: `u` (interface unknowns), `z`
//! (interface source values) and `y` (measurements). The network enters only
//! through `H_y`, which is computed once per numeric factorisation; the two
//! chain-rule levels $x = x_0 + Hz$ and $y = y_0 + H_y z$ are composed here.
//!
//! Newton is solved per coupling component (elements sharing a block), so its
//! dense linear algebra never grows with the network.
//!
//! # The three real vectors
//!
//! All three are flat real arrays; a complex quantity takes two adjacent slots
//! (real part first).
//!
//! * `u` — interface unknowns, one contiguous range per element. VSC uses
//!   $2n+3$ slots, LCC $2n+2$, a generator $2$. The ranges are fixed by the
//!   declaration and exposed through [`crate::compile::ElementSlots`].
//! * `z` — interface source values, ordered by ascending element handle, DC
//!   plan before AC plan, then plan allocation order. Its length is the real
//!   slot count of the compiled `Interface` source columns.
//! * `y` — measurements, taken from `x` by the compiled selection matrix. One
//!   real measurement is one row; a complex one is a pair of rows.
//!
//! `n_u`, `n_z` and `n_y` in the crate always count real slots.
//!
//! # Chain rule
//!
//! Elements write $F(u, y) = 0$ and $z = g(u)$ and provide the local blocks
//! `dF/du`, `dF/dy` and `dg/du`. The linear layer provides `H_y`, so the
//! interface assembles
//!
//! $$\frac{\mathrm{d}F}{\mathrm{d}u} = \left.\frac{\partial F}{\partial u}\right|_y + \frac{\partial F}{\partial y} H_y \frac{\partial g}{\partial u}$$
//!
//! No element sees a network index, a block index or another element.
//!
//! # One evaluation
//!
//! An evaluation has three passes over the elements in ascending handle order:
//!
//! 1. every element with `Interface` columns computes its source slice
//!    $z = g(u)$ (the direct copy of $u$ is part of the element);
//! 2. $y = y_0 + H_y z$ is formed once for the whole interface;
//! 3. every interface element computes `F`, `dF/du` and `dF/dy` under the new
//!    `y`.
//!
//! The order is required: `y` depends on all of `z`, and every element only
//! reads its own `y` slice. There is no inner fixed point; `u` and the source
//! values are solved together by the outer Newton.
//!
//! # Coupling components
//!
//! Two interface elements belong to the same Newton component when they read or
//! write the same block: one's measurements and the other's source columns land
//! in that block. The criterion is conservative — `H_y` is dense inside a block,
//! so sharing a block is enough — and the components are the connected
//! components of that relation. Each component gets its own dense LU and Newton
//! iteration; the component size grows with the number of devices on a block or
//! station, not with the node count.
//!
//! # Workspace and failure
//!
//! [`InterfaceWorkspace`] holds one preallocated [`Work`] per element and the
//! component scratch; it is sized from the compiled product once and never
//! allocates on the step path. On success the Newton leaves the converged `u`,
//! `z` and `y` in the caller's buffers; on failure it returns
//! [`NewtonFailure`] and the caller rejects the step, so no rollback is needed.
//! A device that returns slices or matrices of the wrong size is reported as
//! `NewtonFailureKind::ContractViolation`; a non-finite value or a singular
//! component Jacobian has its own failure kind.

pub mod newton;
pub mod residual;

pub use newton::{NewtonFailure, NewtonFailureKind};

use crate::compile::Compiled;
use crate::field::Complex64;
use crate::linalg::{DenseLu, Mat};
use crate::model::{Channel, ElementOp, Netlist, Work};

/// Preallocated evaluation buffers of the interface.
///
/// One `Work` per element (sized from its declaration) plus the Newton scratch.
/// Created once per compiled product; never allocates on the step path.
#[derive(Debug)]
pub struct InterfaceWorkspace {
    /// Per-element scratch, indexed by `Id<Element>` slot.
    pub works: Vec<Option<Work>>,
    f: Vec<f64>,
    jacobian: Mat,
    rhs: Vec<f64>,
    x_buffer: Vec<f64>,
    /// Row offsets of the component being assembled.
    offsets: Vec<usize>,
    /// `H_y` block between one element's measurements and another's sources.
    hy_block: Mat,
    /// `dF/dy * H_y` of the block pair being assembled.
    intermediate: Mat,
    /// `intermediate * dg/du` written into the Jacobian.
    product: Mat,
    /// Dense LU of the current component, refactored in place.
    lu: DenseLu,
    /// Permutation scratch of `lu.solve_with`.
    lu_scratch: Vec<f64>,
}

impl InterfaceWorkspace {
    /// Builds the workspace from a compiled product.
    pub fn new(compiled: &Compiled) -> InterfaceWorkspace {
        let mut works: Vec<Option<Work>> = vec![None; compiled.elements.len()];
        for (index, element) in compiled.elements.iter().enumerate() {
            let Some(element) = element else { continue };
            let slots = &element.slots;
            if slots.z.is_empty()
                && slots.u.is_empty()
                && slots.y.is_empty()
                && slots.snapshot.is_empty()
            {
                continue;
            }
            let mut work = Work::new();
            work.prepare(
                slots.z.len(),
                slots.u.len(),
                slots.y.len(),
                slots.snapshot.len(),
            );
            works[index] = Some(work);
        }
        InterfaceWorkspace {
            works,
            f: vec![0.0; compiled.layout.n_u as usize],
            jacobian: Mat::zeros(0, 0),
            rhs: Vec::new(),
            x_buffer: Vec::new(),
            offsets: Vec::new(),
            hy_block: Mat::zeros(0, 0),
            intermediate: Mat::zeros(0, 0),
            product: Mat::zeros(0, 0),
            lu: DenseLu::empty(),
            lu_scratch: Vec::new(),
        }
    }
}

/// One Newton iteration's parameters.
#[derive(Copy, Clone, Debug)]
pub struct InterfaceStep {
    /// Step size.
    pub dt: f64,
    /// Integration scheme.
    pub scheme: crate::scheme::Scheme,
    /// Reference angular frequency.
    pub omega: f64,
    /// Reference phase angle at the end of the step.
    pub phi: f64,
    /// Absolute convergence tolerance.
    pub atol: f64,
    /// Relative convergence tolerance.
    pub rtol: f64,
    /// Iteration limit.
    pub max_iter: u32,
}

/// Gathers `y` from the solution vectors: `y` is a linear combination of the
/// measured `x` entries, complex measurements taking two adjacent rows.
pub fn gather_measurements(compiled: &Compiled, x_dc: &[f64], x_ac: &[Complex64], out: &mut [f64]) {
    for value in out.iter_mut() {
        *value = 0.0;
    }
    for measure in &compiled.measures {
        let Some(block) = compiled.blocks.get(measure.block as usize) else {
            continue;
        };
        let mut value = Complex64::ZERO;
        for term in &measure.terms {
            let index = block.x_start as usize + term.x_local as usize;
            let sample = match measure.channel {
                Channel::Dc => Complex64::new(x_dc.get(index).copied().unwrap_or(0.0), 0.0),
                Channel::Ac => x_ac.get(index).copied().unwrap_or(Complex64::ZERO),
            };
            value += sample.scale(term.sign);
        }
        let slot = measure.y_slot as usize;
        if measure.complex {
            if let Some(target) = out.get_mut(slot) {
                *target = value.re;
            }
            if let Some(target) = out.get_mut(slot + 1) {
                *target = value.im;
            }
        } else if let Some(target) = out.get_mut(slot) {
            *target = value.re;
        }
    }
}

/// Evaluates the declared output columns of every element.
///
/// The `x` slice handed to `outputs` is the element's own slice on the AC
/// channel when it has one, otherwise on the DC channel; complex entries are
/// expanded into adjacent real slots. Interface devices read their voltages and
/// currents from `y`, so the choice only matters for linear elements with
/// columns (the mutual network's flux).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_outputs(
    workspace: &mut InterfaceWorkspace,
    compiled: &Compiled,
    netlist: &Netlist,
    u: &[f64],
    u_prev: &[f64],
    y: &[f64],
    y_prev: &[f64],
    x_dc: &[f64],
    x_ac: &[Complex64],
    columns: &mut [f64],
) {
    for value in columns.iter_mut() {
        *value = 0.0;
    }
    for (index, element) in compiled.elements.iter().enumerate() {
        let Some(element) = element else { continue };
        let slots = &element.slots;
        if slots.snapshot.is_empty() {
            continue;
        }
        let Some(netlist_element) = netlist.elements.get(index as u32) else {
            continue;
        };
        let Some(work) = workspace.works[index].as_mut() else {
            continue;
        };
        let mut x = core::mem::take(&mut workspace.x_buffer);
        x.clear();
        let channel = if slots.per_channel[Channel::Ac.index()].is_some() {
            Some(Channel::Ac)
        } else if slots.per_channel[Channel::Dc.index()].is_some() {
            Some(Channel::Dc)
        } else {
            None
        };
        if let Some(channel) = channel {
            let channel_slots = slots.per_channel[channel.index()]
                .as_ref()
                .expect("checked");
            match channel {
                Channel::Dc => {
                    let group = channel_slots.group_current.start as usize
                        ..channel_slots.group_current.end as usize;
                    x.extend_from_slice(x_dc.get(group).unwrap_or(&[]));
                    let extra =
                        channel_slots.extra.start as usize..channel_slots.extra.end as usize;
                    x.extend_from_slice(x_dc.get(extra).unwrap_or(&[]));
                }
                Channel::Ac => {
                    let group = channel_slots.group_current.start as usize
                        ..channel_slots.group_current.end as usize;
                    for value in x_ac.get(group).unwrap_or(&[]) {
                        x.push(value.re);
                        x.push(value.im);
                    }
                    let extra =
                        channel_slots.extra.start as usize..channel_slots.extra.end as usize;
                    for value in x_ac.get(extra).unwrap_or(&[]) {
                        x.push(value.re);
                        x.push(value.im);
                    }
                }
            }
        }
        let u_range = slots.u.start as usize..slots.u.end as usize;
        let y_range = slots.y.start as usize..slots.y.end as usize;
        let ctx = crate::model::OutputCtx {
            // An element without per-channel `x` slots has no
            // channel-dependent column values; `Dc` is the neutral default.
            channel: channel.unwrap_or(Channel::Dc),
            u: u.get(u_range.clone()).unwrap_or(&[]),
            u_prev: u_prev.get(u_range).unwrap_or(&[]),
            y: y.get(y_range.clone()).unwrap_or(&[]),
            y_prev: y_prev.get(y_range).unwrap_or(&[]),
            x: &x,
            work,
        };
        let values = netlist_element.data.outputs(ctx);
        let snapshot = slots.snapshot.start as usize..slots.snapshot.end as usize;
        if let Some(target) = columns.get_mut(snapshot) {
            debug_assert_eq!(
                values.len(),
                target.len(),
                "outputs must return exactly one value per declared output-column slot"
            );
            let count = target.len().min(values.len());
            target[..count].copy_from_slice(&values[..count]);
        }
        workspace.x_buffer = x;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        evaluate_outputs, gather_measurements, Channel, InterfaceStep, InterfaceWorkspace, Work,
    };
    use crate::compile::compile;
    use crate::field::Complex64;
    use crate::linalg::Mat;
    use crate::model::ctx::{ResidualCtx, SourceCtx};
    use crate::model::test_support::AcVoltageSource;
    use crate::model::{ElementData, ElementOp, ElementSpec, Generator, Lcc, Netlist, Node, Vsc};
    use crate::scheme::Scheme;
    use crate::solve::{BuildCtx, Numeric};
    use ccineud_util::id::Id;

    fn spec_of(data: &ElementData) -> ElementSpec {
        let mut spec = ElementSpec::new();
        data.fill_element_spec(&mut spec);
        spec
    }

    fn z_slots(data: &ElementData, spec: &ElementSpec) -> usize {
        let mut total = 0u32;
        for channel in [crate::model::Channel::Dc, crate::model::Channel::Ac] {
            let mut plan = crate::model::ElementPlan::new();
            data.compile_plan(spec, crate::model::PlanCtx { channel, spec }, &mut plan);
            total += plan.interface_slots();
        }
        total as usize
    }

    #[allow(clippy::too_many_arguments)]
    fn residual_of(
        data: &ElementData,
        spec: &ElementSpec,
        u: &[f64],
        u_prev: &[f64],
        y: &[f64],
        y_prev: &[f64],
        dt: f64,
        omega: f64,
    ) -> (Vec<f64>, Mat, Mat) {
        let mut work = Work::new();
        work.prepare(
            z_slots(data, spec),
            u.len(),
            y.len(),
            spec.snapshot_slots() as usize,
        );
        let ctx = ResidualCtx {
            source: SourceCtx {
                dt,
                scheme: Scheme::Trapezoidal,
                omega,
                phi: 0.0,
                u,
                u_prev,
                work: &mut work,
            },
            y,
            y_prev,
        };
        let (f, dfdu, dfdy) = data.residual(ctx);
        (f.to_vec(), dfdu.clone(), dfdy.clone())
    }

    fn sources_of(
        data: &ElementData,
        spec: &ElementSpec,
        u: &[f64],
        u_prev: &[f64],
        dt: f64,
        omega: f64,
    ) -> (Vec<f64>, Mat) {
        let mut work = Work::new();
        work.prepare(z_slots(data, spec), u.len(), 0, 0);
        let ctx = SourceCtx {
            dt,
            scheme: Scheme::Trapezoidal,
            omega,
            phi: 0.0,
            u,
            u_prev,
            work: &mut work,
        };
        let (z, dgdu) = data.sources(ctx);
        (z.to_vec(), dgdu.clone())
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-5 * (1.0 + a.abs().max(b.abs()))
    }

    fn finite_difference(
        data: &ElementData,
        spec: &ElementSpec,
        u: &[f64],
        u_prev: &[f64],
        y: &[f64],
        y_prev: &[f64],
    ) {
        let (_, dfdu, dfdy) = residual_of(data, spec, u, u_prev, y, y_prev, 0.01, 1.0);
        let h = 1e-6;
        for index in 0..u.len() {
            let mut plus = u.to_vec();
            plus[index] += h;
            let mut minus = u.to_vec();
            minus[index] -= h;
            let (fp, _, _) = residual_of(data, spec, &plus, u_prev, y, y_prev, 0.01, 1.0);
            let (fm, _, _) = residual_of(data, spec, &minus, u_prev, y, y_prev, 0.01, 1.0);
            for row in 0..fp.len() {
                let fd = (fp[row] - fm[row]) / (2.0 * h);
                assert!(
                    close(fd, dfdu.at(row, index)),
                    "{data:?}: dF[{row}]/du[{index}] fd={fd} analytic={}",
                    dfdu.at(row, index)
                );
            }
        }
        for index in 0..y.len() {
            let mut plus = y.to_vec();
            plus[index] += h;
            let mut minus = y.to_vec();
            minus[index] -= h;
            let (fp, _, _) = residual_of(data, spec, u, u_prev, &plus, y_prev, 0.01, 1.0);
            let (fm, _, _) = residual_of(data, spec, u, u_prev, &minus, y_prev, 0.01, 1.0);
            for row in 0..fp.len() {
                let fd = (fp[row] - fm[row]) / (2.0 * h);
                assert!(
                    close(fd, dfdy.at(row, index)),
                    "{data:?}: dF[{row}]/dy[{index}] fd={fd} analytic={}",
                    dfdy.at(row, index)
                );
            }
        }
        // Source Jacobian.
        let (_, dgdu) = sources_of(data, spec, u, u_prev, 0.01, 1.0);
        for index in 0..u.len() {
            let mut plus = u.to_vec();
            plus[index] += h;
            let mut minus = u.to_vec();
            minus[index] -= h;
            let (zp, _) = sources_of(data, spec, &plus, u_prev, 0.01, 1.0);
            let (zm, _) = sources_of(data, spec, &minus, u_prev, 0.01, 1.0);
            for row in 0..zp.len() {
                let fd = (zp[row] - zm[row]) / (2.0 * h);
                assert!(
                    close(fd, dgdu.at(row, index)),
                    "{data:?}: dg[{row}]/du[{index}] fd={fd} analytic={}",
                    dgdu.at(row, index)
                );
            }
        }
    }

    #[test]
    fn generator_jacobians_match_finite_differences() {
        let generator = Generator::new(3, 1.0, 2, 2.0, 0.5, 0.1, 1.0, 2.0, 1.0);
        let data = ElementData::generator(generator);
        let spec = spec_of(&data);
        let u = [0.3, 1.1];
        let u_prev = [0.28, 1.05];
        let y = [0.5, 0.2, -0.3, 0.4, 0.1, -0.6];
        let y_prev = [0.45, 0.15, -0.25, 0.35, 0.05, -0.5];
        finite_difference(&data, &spec, &u, &u_prev, &y, &y_prev);
    }

    #[test]
    fn vsc_jacobians_match_finite_differences() {
        let vsc = Vsc {
            n: 2,
            beta: 1.0,
            k_i: 2.0,
            tau_i: 0.1,
            p_max: 5.0,
            i_max: 3.0,
            p_loss: 0.1,
            u_dc_ref: 10.0,
            q_ref: 0.5,
            k_aw: 0.2,
        };
        let data = ElementData::vsc(vsc);
        let spec = spec_of(&data);
        let u = [0.2, 1.5, 0.3, 0.1, -0.2, 0.4, 0.5];
        let u_prev = [0.18, 1.4, 0.28, 0.08, -0.18, 0.38, 0.48];
        let y = [1.0, 0.1, -0.5, 0.2, 9.8, 0.4];
        let y_prev = [0.98, 0.12, -0.48, 0.22, 9.82, 0.42];
        finite_difference(&data, &spec, &u, &u_prev, &y, &y_prev);
    }

    #[test]
    fn lcc_rectifier_jacobians_match_finite_differences() {
        let lcc = Lcc {
            n: 3,
            n_bridges: 1,
            alpha_min: 0.1,
            alpha_max: 1.4,
            i_max: 5.0,
            p_loss: 0.1,
            gamma_ref: 0.3,
            i_d_ref: 1.0,
            k_r: 2.0,
            beta_r: 0.3,
            k_aw: 0.1,
            inverter: false,
        };
        let data = ElementData::lcc(lcc);
        let spec = spec_of(&data);
        let u = [0.2, 0.3, 0.1, -0.2, 0.4, 0.5, -0.1, 1.0];
        let u_prev = [0.18, 0.28, 0.08, -0.18, 0.38, 0.48, -0.08, 0.98];
        let y = [1.0, 0.1, -0.5, 0.2, 0.7, -0.3, 1.0, 0.8];
        let y_prev = [0.98, 0.12, -0.48, 0.22, 0.68, -0.28, 1.0, 0.78];
        finite_difference(&data, &spec, &u, &u_prev, &y, &y_prev);
    }

    #[test]
    fn lcc_inverter_jacobians_match_finite_differences() {
        let lcc = Lcc {
            n: 2,
            n_bridges: 2,
            alpha_min: 0.1,
            alpha_max: 1.4,
            i_max: 5.0,
            p_loss: 0.1,
            gamma_ref: 0.35,
            i_d_ref: 1.0,
            k_r: 2.0,
            beta_r: 0.3,
            k_aw: 0.1,
            inverter: true,
        };
        let data = ElementData::lcc(lcc);
        let spec = spec_of(&data);
        let u = [0.2, 0.3, 0.1, -0.2, 0.4, 1.0];
        let u_prev = [0.18, 0.28, 0.08, -0.18, 0.38, 0.98];
        let y = [1.0, 0.1, -0.5, 0.2, 1.0, 0.8];
        let y_prev = [0.98, 0.12, -0.48, 0.22, 1.0, 0.78];
        finite_difference(&data, &spec, &u, &u_prev, &y, &y_prev);
    }

    fn reference_node(netlist: &mut Netlist) -> Id<Node> {
        let node = netlist.add_node();
        netlist.set_preferred_reference(node, true);
        node
    }

    #[test]
    fn generator_newton_converges_on_a_one_port_network() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let generator = netlist.add_element(ElementData::generator(Generator::new(
            1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
        )));
        netlist.connect(generator, 0, a);
        netlist.connect(generator, 1, g);
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, g);

        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.interface_components.len(), 1);
        let mut numeric = Numeric::build(
            &compiled,
            &netlist,
            BuildCtx {
                dt: 0.01,
                scheme: Scheme::Trapezoidal,
                omega: 1.0,
            },
        )
        .expect("factors");
        let mut workspace = InterfaceWorkspace::new(&compiled);

        let x_len = compiled.x_len[Channel::Ac.index()] as usize;
        let x_previous = vec![Complex64::ZERO; x_len];
        let mut b0 = vec![Complex64::ZERO; x_len];
        let mut x0 = vec![Complex64::ZERO; x_len];
        numeric.b0_ac(&compiled, &x_previous, &mut b0);
        numeric.solve_ac(&compiled, &b0, &mut x0);
        let mut y0 = vec![0.0; compiled.layout.n_y as usize];
        gather_measurements(&compiled, &[], &x0, &mut y0);

        let mut u = vec![0.0, 1.0];
        let u_prev = u.clone();
        let mut z = vec![0.0; compiled.n_z as usize];
        let mut y = vec![0.0; compiled.layout.n_y as usize];
        let y_prev = y0.clone();
        let step = InterfaceStep {
            dt: 0.01,
            scheme: Scheme::Trapezoidal,
            omega: 1.0,
            phi: 0.0,
            atol: 1e-10,
            rtol: 1e-10,
            max_iter: 30,
        };
        workspace
            .solve_step(
                &compiled,
                &netlist,
                step,
                numeric.hy(),
                &y0,
                &u_prev,
                &mut u,
                &mut z,
                &mut y,
                &y_prev,
            )
            .expect("Newton converges");
        assert!(workspace.f.iter().all(|value| value.abs() < 1e-8));
        // Network relation: the generator current is the negative of its
        // source value (ideal source in parallel with a 1 ohm resistor).
        let delta = u[0];
        let omega = u[1];
        let expected = Complex64::from_polar(omega, delta).scale(-1.0);
        assert!((y[0] - expected.re).abs() < 1e-7);
        assert!((y[1] - expected.im).abs() < 1e-7);
    }

    #[test]
    fn interface_components_split_by_shared_blocks() {
        let mut netlist = Netlist::new();
        // Two independent generator + resistor islands.
        for _ in 0..2 {
            let g = reference_node(&mut netlist);
            let a = netlist.add_node();
            let generator = netlist.add_element(ElementData::generator(Generator::new(
                1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
            )));
            netlist.connect(generator, 0, a);
            netlist.connect(generator, 1, g);
            let resistor = netlist.add_element(ElementData::resistor(1.0));
            netlist.connect(resistor, 0, a);
            netlist.connect(resistor, 1, g);
        }
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.interface_components.len(), 2);

        // Two generators coupled through a branch share a block and merge
        // (two generators directly in parallel would be an ideal-source loop).
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let b = netlist.add_node();
        for node in [a, b] {
            let generator = netlist.add_element(ElementData::generator(Generator::new(
                1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
            )));
            netlist.connect(generator, 0, node);
            netlist.connect(generator, 1, g);
        }
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, b);
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.interface_components.len(), 1);
        assert_eq!(compiled.interface_components[0].elements.len(), 2);
    }

    #[test]
    fn vsc_newton_converges_across_two_blocks() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let d = netlist.add_node();
        let vsc = Vsc {
            n: 1,
            beta: 1.0,
            k_i: 1.0,
            tau_i: 0.1,
            p_max: 5.0,
            i_max: 3.0,
            p_loss: 0.1,
            u_dc_ref: 10.0,
            q_ref: 0.5,
            k_aw: 0.1,
        };
        let device = netlist.add_element(ElementData::vsc(vsc));
        for (terminal, node) in [(0, a), (1, g), (2, d), (3, g)] {
            netlist.connect(device, terminal, node);
        }
        // Ideal sources pin the AC and DC voltages; the VSC injects currents.
        let ac_source = netlist.add_element(ElementData::dynamic(Box::new(AcVoltageSource::new(
            Complex64::new(1.0, 0.0),
        ))));
        netlist.connect(ac_source, 0, a);
        netlist.connect(ac_source, 1, g);
        let dc_source = netlist.add_element(ElementData::voltage_source(Some(10.0)));
        netlist.connect(dc_source, 0, d);
        netlist.connect(dc_source, 1, g);

        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.interface_components.len(), 1);
        assert_eq!(compiled.blocks.len(), 2);
        let mut numeric = Numeric::build(
            &compiled,
            &netlist,
            BuildCtx {
                dt: 0.01,
                scheme: Scheme::Trapezoidal,
                omega: 1.0,
            },
        )
        .expect("factors");
        let mut workspace = InterfaceWorkspace::new(&compiled);
        let (x0_ac, x0_dc) = linear_solution(&mut numeric, &compiled);
        let mut y0 = vec![0.0; compiled.layout.n_y as usize];
        gather_measurements(&compiled, &x0_dc, &x0_ac, &mut y0);

        let mut u = vec![0.0; compiled.layout.n_u as usize];
        let u_prev = u.clone();
        let mut z = vec![0.0; compiled.n_z as usize];
        let mut y = vec![0.0; compiled.layout.n_y as usize];
        let y_prev = y0.clone();
        let step = InterfaceStep {
            dt: 0.01,
            scheme: Scheme::Trapezoidal,
            omega: 1.0,
            phi: 0.0,
            atol: 1e-9,
            rtol: 1e-9,
            max_iter: 50,
        };
        workspace
            .solve_step(
                &compiled,
                &netlist,
                step,
                numeric.hy(),
                &y0,
                &u_prev,
                &mut u,
                &mut z,
                &mut y,
                &y_prev,
            )
            .expect("VSC Newton converges");
        assert!(workspace.f.iter().all(|value| value.abs() < 1e-7));
        // The ideal sources pin the measured voltages.
        assert!((y[0] - 1.0).abs() < 1e-9);
        assert!((y[1]).abs() < 1e-9);
        assert!((y[2] - 10.0).abs() < 1e-9);
    }

    #[test]
    fn lcc_newton_converges() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let d = netlist.add_node();
        let lcc = Lcc {
            n: 1,
            n_bridges: 1,
            alpha_min: 0.1,
            alpha_max: 1.4,
            i_max: 5.0,
            p_loss: 0.1,
            gamma_ref: 0.3,
            i_d_ref: 1.0,
            k_r: 2.0,
            beta_r: 0.3,
            k_aw: 0.1,
            inverter: false,
        };
        let device = netlist.add_element(ElementData::lcc(lcc));
        for (terminal, node) in [(0, a), (1, g), (2, d), (3, g)] {
            netlist.connect(device, terminal, node);
        }
        let ac_source = netlist.add_element(ElementData::dynamic(Box::new(AcVoltageSource::new(
            Complex64::new(1.0, 0.0),
        ))));
        netlist.connect(ac_source, 0, a);
        netlist.connect(ac_source, 1, g);
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, d);
        netlist.connect(resistor, 1, g);

        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        let mut numeric = Numeric::build(
            &compiled,
            &netlist,
            BuildCtx {
                dt: 0.01,
                scheme: Scheme::Trapezoidal,
                omega: 1.0,
            },
        )
        .expect("factors");
        let mut workspace = InterfaceWorkspace::new(&compiled);
        let (x0_ac, x0_dc) = linear_solution(&mut numeric, &compiled);
        let mut y0 = vec![0.0; compiled.layout.n_y as usize];
        gather_measurements(&compiled, &x0_dc, &x0_ac, &mut y0);

        let mut u = vec![0.0; compiled.layout.n_u as usize];
        u[0] = 0.2;
        let u_prev = u.clone();
        let mut z = vec![0.0; compiled.n_z as usize];
        let mut y = vec![0.0; compiled.layout.n_y as usize];
        let y_prev = y0.clone();
        let step = InterfaceStep {
            dt: 0.01,
            scheme: Scheme::Trapezoidal,
            omega: 1.0,
            phi: 0.0,
            atol: 1e-9,
            rtol: 1e-9,
            max_iter: 60,
        };
        workspace
            .solve_step(
                &compiled,
                &netlist,
                step,
                numeric.hy(),
                &y0,
                &u_prev,
                &mut u,
                &mut z,
                &mut y,
                &y_prev,
            )
            .expect("LCC Newton converges");
        assert!(workspace.f.iter().all(|value| value.abs() < 1e-7));
        assert!(y.iter().all(|value| value.is_finite()));
    }

    fn linear_solution(
        numeric: &mut Numeric,
        compiled: &crate::compile::Compiled,
    ) -> (Vec<Complex64>, Vec<f64>) {
        let ac_len = compiled.x_len(Channel::Ac) as usize;
        let dc_len = compiled.x_len(Channel::Dc) as usize;
        let mut x_ac = vec![Complex64::ZERO; ac_len];
        let mut x_dc = vec![0.0; dc_len];
        if compiled.block(0, Channel::Dc).is_some() {
            let mut b0 = vec![0.0; dc_len];
            numeric.b0_dc(compiled, &vec![0.0; dc_len], &mut b0);
            numeric.solve_dc(compiled, &b0, &mut x_dc);
        }
        if compiled.block(0, Channel::Ac).is_some() {
            let mut b0 = vec![Complex64::ZERO; ac_len];
            numeric.b0_ac(compiled, &vec![Complex64::ZERO; ac_len], &mut b0);
            numeric.solve_ac(compiled, &b0, &mut x_ac);
        }
        (x_ac, x_dc)
    }

    #[test]
    fn outputs_fill_the_declared_columns() {
        let mut netlist = Netlist::new();
        let generator = netlist.add_element(ElementData::generator(Generator::new(
            1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
        )));
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        netlist.connect(generator, 0, a);
        netlist.connect(generator, 1, g);
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, g);
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        let mut workspace = InterfaceWorkspace::new(&compiled);
        let mut columns = vec![0.0; compiled.layout.n_columns as usize];
        let u = [0.1, 1.0];
        let y = [-0.5, 0.25];
        evaluate_outputs(
            &mut workspace,
            &compiled,
            &netlist,
            &u,
            &u,
            &y,
            &y,
            &[],
            &[Complex64::ZERO; 0],
            &mut columns,
        );
        assert_eq!(columns.len(), 5);
        assert!((columns[0] - 0.1).abs() < 1e-12);
        assert!((columns[1] - 1.0).abs() < 1e-12);
        assert!(columns[2].is_finite());
        assert!(columns[3].is_finite());
        assert!(columns[4].is_finite());
    }
}
