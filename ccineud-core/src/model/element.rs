//! The unified element model: one tagged union and one [`ElementOp`] trait.
//!
//! `ElementData` is the single tagged union; every variant carries its own
//! parameters, so a tag can never disagree with its parameter set. Each
//! built-in variant implements the same contract:
//!
//! * `fill_element_spec` declares the expanded terminal table, extra unknowns,
//!   interface unknowns, measurements and snapshot columns;
//! * `compile_plan` writes the element's equations for one channel;
//! * `fill_coefficients` fills the numeric K/C/E values;
//! * `sources` / `residual` / `outputs` implement the optional interface side.
//!
//! An element whose interface side is empty is a *linear element*; one with a
//! non-empty interface side is a *device*. Both are the same type.

use std::fmt;

use crate::diag::Code;
use crate::linalg::Mat;

use super::ctx::{OutputCtx, ResidualCtx, SourceCtx, EMPTY_MAT};
use super::interface::{Generator, Lcc, Vsc};
use super::mutual::MutualNetwork;
use super::source::{SourceForm, Waveform};
use super::spec::{Coefficients, ElementPlan, ElementSpec, PlanCtx, StampCtx};

/// The element contract.
///
/// Implementations must be deterministic, perform no I/O, read no clock, use
/// no randomness and never panic. All evaluation results are written into the
/// context's `Work` buffer, which is preallocated from the declaration, so the
/// hot path allocates nothing.
pub trait ElementOp {
    /// Fills the element's declaration. The buffer content is undefined on
    /// entry; the implementation must clear it first.
    fn fill_element_spec(&self, spec: &mut ElementSpec);

    /// Writes the element's equations for one channel into `plan`.
    fn compile_plan(&self, spec: &ElementSpec, ctx: PlanCtx<'_>, plan: &mut ElementPlan);

    /// Fills the numeric coefficients of `plan`.
    fn fill_coefficients(&self, ctx: StampCtx, plan: &ElementPlan, out: &mut Coefficients);

    /// Interface source values and `dg/du`; empty when the element has no
    /// interface side.
    fn sources<'a>(&self, ctx: SourceCtx<'a>) -> (&'a [f64], &'a Mat);

    /// Interface residual, `dF/du` and `dF/dy`; empty when the element has no
    /// interface side.
    fn residual<'a>(&self, ctx: ResidualCtx<'a>) -> (&'a [f64], &'a Mat, &'a Mat);

    /// Snapshot column values and warnings; empty when no column is declared.
    fn outputs<'a>(&self, ctx: OutputCtx<'a>) -> (&'a [f64], &'a [Code]);

    /// Object-safe clone, so a netlist stays cloneable.
    fn clone_box(&self) -> Box<dyn ElementOp>;
}

/// Built-in element parameters plus the dynamic escape hatch.
pub enum ElementData {
    /// Ideal resistor; `r = 0` is an ideal contact (structural predicate).
    Resistor {
        /// Resistance in ohm.
        r: f64,
    },
    /// Ideal capacitor.
    Capacitor {
        /// Capacitance in farad.
        c: f64,
    },
    /// `n`-port resistor network: `u = R i`, reference terminal last.
    ResistorNetwork {
        /// Dense `n x n` resistance matrix.
        r: Mat,
    },
    /// `n`-port capacitor network: `i = C du/dt`, reference terminal last.
    CapacitorNetwork {
        /// Dense `n x n` capacitance matrix.
        c: Mat,
    },
    /// Resistance–mutual network with its static `L0` analysis.
    MutualNetwork(MutualNetwork),
    /// Classic second-order synchronous generator (interface element).
    Generator(Generator),
    /// Voltage-source converter (interface element).
    Vsc(Vsc),
    /// Line-commutated converter (interface element).
    Lcc(Lcc),
    /// Independent source; the waveform of each channel is decided
    /// independently.
    Source {
        /// Voltage or current source.
        form: SourceForm,
        /// DC-channel waveform; `None` means a zero rhs on that channel.
        dc: Option<Waveform>,
        /// AC-channel waveform; `None` means a zero rhs on that channel.
        ac: Option<Waveform>,
    },
    /// Host-defined element.
    Dynamic(Box<dyn ElementOp>),
}

impl ElementData {
    /// Builds a resistor.
    pub fn resistor(r: f64) -> ElementData {
        ElementData::Resistor { r }
    }

    /// Builds a capacitor.
    pub fn capacitor(c: f64) -> ElementData {
        ElementData::Capacitor { c }
    }

    /// Builds a resistor network.
    pub fn resistor_network(r: Mat) -> ElementData {
        ElementData::ResistorNetwork { r }
    }

    /// Builds a capacitor network.
    pub fn capacitor_network(c: Mat) -> ElementData {
        ElementData::CapacitorNetwork { c }
    }

    /// Builds a mutual network.
    pub fn mutual_network(r: Vec<f64>, l0: f64, l0m: Mat) -> ElementData {
        ElementData::MutualNetwork(MutualNetwork::new(r, l0, l0m))
    }

    /// Builds a generator.
    pub fn generator(generator: Generator) -> ElementData {
        ElementData::Generator(generator)
    }

    /// Builds a VSC.
    pub fn vsc(vsc: Vsc) -> ElementData {
        ElementData::Vsc(vsc)
    }

    /// Builds a LCC.
    pub fn lcc(lcc: Lcc) -> ElementData {
        ElementData::Lcc(lcc)
    }

    /// Builds an independent voltage source.
    pub fn voltage_source(dc: Option<Waveform>, ac: Option<Waveform>) -> ElementData {
        ElementData::Source {
            form: SourceForm::Voltage,
            dc,
            ac,
        }
    }

    /// Builds an independent current source.
    pub fn current_source(dc: Option<Waveform>, ac: Option<Waveform>) -> ElementData {
        ElementData::Source {
            form: SourceForm::Current,
            dc,
            ac,
        }
    }

    /// Wraps a host-defined element.
    pub fn dynamic(op: Box<dyn ElementOp>) -> ElementData {
        ElementData::Dynamic(op)
    }

    /// Whether the element contains a dynamic variant.
    pub fn has_dynamic(&self) -> bool {
        matches!(self, ElementData::Dynamic(_))
    }

    /// Structural parameter diagnostics of the built-in variants.
    ///
    /// Only codes are returned; `check` turns them into diagnostics carrying
    /// the element handle. Dynamic variants are not inspected here: their
    /// consistency is the implementation's own contract.
    pub fn param_codes(&self) -> Vec<Code> {
        use super::spec::{MAX_MUTUAL_PORTS, MAX_TERMINALS};
        let mut codes = Vec::new();
        match self {
            ElementData::Resistor { r } => {
                check_finite(&mut codes, *r);
                if *r < 0.0 {
                    codes.push(Code::ParamOutOfRange);
                }
            }
            ElementData::Capacitor { c } => {
                check_finite(&mut codes, *c);
                if *c < 0.0 {
                    codes.push(Code::ParamOutOfRange);
                }
            }
            ElementData::ResistorNetwork { r } | ElementData::CapacitorNetwork { c: r } => {
                check_matrix(&mut codes, r);
            }
            ElementData::MutualNetwork(network) => {
                if network.overflow() {
                    codes.push(Code::ElementOverflow);
                }
                if !network.has_valid_dimensions() {
                    codes.push(Code::ParamDimension);
                } else if network.ports() > MAX_MUTUAL_PORTS
                    || network.ports() as usize * 2 > MAX_TERMINALS
                {
                    codes.push(Code::ElementOverflow);
                }
                for value in network.r() {
                    check_finite(&mut codes, *value);
                    if *value < 0.0 {
                        codes.push(Code::ParamOutOfRange);
                    }
                }
                check_finite(&mut codes, network.l0());
                if network.l0() < 0.0 {
                    codes.push(Code::ParamOutOfRange);
                }
                check_matrix(&mut codes, network.l0m());
            }
            ElementData::Generator(generator) => {
                for value in [
                    generator.flux,
                    generator.j,
                    generator.d,
                    generator.k_g,
                    generator.p_m,
                    generator.t_max,
                    generator.omega_ref,
                    generator.freq_weight,
                ] {
                    check_finite(&mut codes, value);
                }
                if generator.n == 0 || generator.n > super::interface::MAX_PHASES {
                    codes.push(Code::ElementOverflow);
                }
                if generator.p == 0 {
                    codes.push(Code::ParamOutOfRange);
                }
                if generator.j <= 0.0
                    || generator.t_max < 0.0
                    || generator.d < 0.0
                    || generator.k_g < 0.0
                    || generator.freq_weight < 0.0
                {
                    codes.push(Code::ParamOutOfRange);
                }
            }
            ElementData::Vsc(vsc) => {
                for value in [
                    vsc.beta,
                    vsc.k_i,
                    vsc.tau_i,
                    vsc.p_max,
                    vsc.i_max,
                    vsc.p_loss,
                    vsc.u_dc_ref,
                    vsc.q_ref,
                    vsc.k_aw,
                ] {
                    check_finite(&mut codes, value);
                }
                if vsc.n == 0 || vsc.n > super::interface::MAX_PHASES {
                    codes.push(Code::ElementOverflow);
                }
                if vsc.tau_i <= 0.0 || vsc.p_max < 0.0 || vsc.i_max <= 0.0 {
                    codes.push(Code::ParamOutOfRange);
                }
            }
            ElementData::Lcc(lcc) => {
                for value in [
                    lcc.alpha_min,
                    lcc.alpha_max,
                    lcc.i_max,
                    lcc.p_loss,
                    lcc.gamma_ref,
                    lcc.i_d_ref,
                    lcc.k_r,
                    lcc.beta_r,
                    lcc.k_aw,
                ] {
                    check_finite(&mut codes, value);
                }
                if lcc.n == 0 || lcc.n > super::interface::MAX_PHASES {
                    codes.push(Code::ElementOverflow);
                }
                if lcc.n_bridges == 0 || lcc.i_max <= 0.0 {
                    codes.push(Code::ParamOutOfRange);
                }
                if lcc.alpha_min >= lcc.alpha_max {
                    codes.push(Code::ParamOutOfRange);
                }
            }
            ElementData::Source { dc, ac, .. } => {
                if let Some(dc) = dc {
                    if let Err(code) = dc.validate_real() {
                        codes.push(code);
                    }
                }
                if let Some(ac) = ac {
                    if let Err(code) = ac.validate() {
                        codes.push(code);
                    }
                }
                if dc.is_none() && ac.is_none() {
                    // A source with no value on either channel is legal (it is
                    // simply a short / open), so this is not an error.
                }
            }
            ElementData::Dynamic(_) => {}
        }
        codes
    }

    /// Number of declared terminals (fills a scratch declaration).
    pub fn terminal_count(&self) -> u32 {
        let mut spec = ElementSpec::new();
        self.fill_element_spec(&mut spec);
        spec.terminals.len() as u32
    }
}

fn check_finite(codes: &mut Vec<Code>, value: f64) {
    if !value.is_finite() {
        codes.push(Code::ParamNonFinite);
    }
}

fn check_matrix(codes: &mut Vec<Code>, matrix: &Mat) {
    if matrix.rows != matrix.cols {
        codes.push(Code::ParamDimension);
    }
    if matrix.data.iter().any(|v| !v.is_finite()) {
        codes.push(Code::ParamNonFinite);
    }
}

impl Clone for ElementData {
    fn clone(&self) -> Self {
        match self {
            ElementData::Resistor { r } => ElementData::Resistor { r: *r },
            ElementData::Capacitor { c } => ElementData::Capacitor { c: *c },
            ElementData::ResistorNetwork { r } => ElementData::ResistorNetwork { r: r.clone() },
            ElementData::CapacitorNetwork { c } => ElementData::CapacitorNetwork { c: c.clone() },
            ElementData::MutualNetwork(network) => ElementData::MutualNetwork(network.clone()),
            ElementData::Generator(generator) => ElementData::Generator(generator.clone()),
            ElementData::Vsc(vsc) => ElementData::Vsc(vsc.clone()),
            ElementData::Lcc(lcc) => ElementData::Lcc(lcc.clone()),
            ElementData::Source { form, dc, ac } => ElementData::Source {
                form: *form,
                dc: dc.clone(),
                ac: ac.clone(),
            },
            ElementData::Dynamic(op) => ElementData::Dynamic(op.clone_box()),
        }
    }
}

impl fmt::Debug for ElementData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ElementData::Resistor { r } => f.debug_struct("Resistor").field("r", r).finish(),
            ElementData::Capacitor { c } => f.debug_struct("Capacitor").field("c", c).finish(),
            ElementData::ResistorNetwork { r } => {
                f.debug_struct("ResistorNetwork").field("r", r).finish()
            }
            ElementData::CapacitorNetwork { c } => {
                f.debug_struct("CapacitorNetwork").field("c", c).finish()
            }
            ElementData::MutualNetwork(network) => f
                .debug_struct("MutualNetwork")
                .field("network", network)
                .finish(),
            ElementData::Generator(generator) => f
                .debug_struct("Generator")
                .field("generator", generator)
                .finish(),
            ElementData::Vsc(vsc) => f.debug_struct("Vsc").field("vsc", vsc).finish(),
            ElementData::Lcc(lcc) => f.debug_struct("Lcc").field("lcc", lcc).finish(),
            ElementData::Source { form, dc, ac } => f
                .debug_struct("Source")
                .field("form", form)
                .field("dc", dc)
                .field("ac", ac)
                .finish(),
            ElementData::Dynamic(_) => f.write_str("Dynamic(..)"),
        }
    }
}

impl ElementOp for ElementData {
    fn fill_element_spec(&self, spec: &mut ElementSpec) {
        match self {
            ElementData::Resistor { .. } => super::passive::resistor_fill_spec(spec),
            ElementData::Capacitor { .. } => super::passive::capacitor_fill_spec(spec),
            ElementData::ResistorNetwork { r } => {
                super::passive::resistor_network_fill_spec(r, spec)
            }
            ElementData::CapacitorNetwork { c } => {
                super::passive::capacitor_network_fill_spec(c, spec)
            }
            ElementData::MutualNetwork(network) => super::mutual::mutual_fill_spec(network, spec),
            ElementData::Generator(generator) => {
                super::interface::generator_fill_spec(generator, spec)
            }
            ElementData::Vsc(vsc) => super::interface::vsc_fill_spec(vsc, spec),
            ElementData::Lcc(lcc) => super::interface::lcc_fill_spec(lcc, spec),
            ElementData::Source { .. } => super::source::source_fill_spec(spec),
            ElementData::Dynamic(op) => op.fill_element_spec(spec),
        }
    }

    fn compile_plan(&self, spec: &ElementSpec, ctx: PlanCtx<'_>, plan: &mut ElementPlan) {
        match self {
            ElementData::Resistor { r } => super::passive::resistor_plan(*r, plan),
            ElementData::Capacitor { .. } => super::passive::capacitor_plan(plan),
            ElementData::ResistorNetwork { r } => super::passive::resistor_network_plan(r, plan),
            ElementData::CapacitorNetwork { c } => super::passive::capacitor_network_plan(c, plan),
            ElementData::MutualNetwork(network) => super::mutual::mutual_plan(network, plan),
            ElementData::Generator(generator) => {
                super::interface::generator_plan(generator, ctx.channel, plan)
            }
            ElementData::Vsc(vsc) => super::interface::vsc_plan(vsc, ctx.channel, plan),
            ElementData::Lcc(lcc) => super::interface::lcc_plan(lcc, ctx.channel, plan),
            ElementData::Source { form, dc, ac } => {
                super::source::source_plan(*form, dc.as_ref(), ac.as_ref(), &ctx, plan)
            }
            ElementData::Dynamic(op) => op.compile_plan(spec, ctx, plan),
        }
    }

    fn fill_coefficients(&self, ctx: StampCtx, plan: &ElementPlan, out: &mut Coefficients) {
        match self {
            ElementData::Resistor { r } => super::passive::resistor_coefficients(*r, plan, out),
            ElementData::Capacitor { c } => {
                super::passive::capacitor_coefficients(*c, &ctx, plan, out)
            }
            ElementData::ResistorNetwork { r } => {
                super::passive::resistor_network_coefficients(r, plan, out)
            }
            ElementData::CapacitorNetwork { c } => {
                super::passive::capacitor_network_coefficients(c, &ctx, plan, out)
            }
            ElementData::MutualNetwork(network) => {
                super::mutual::mutual_coefficients(network, &ctx, plan, out)
            }
            ElementData::Generator(generator) => {
                super::interface::generator_coefficients(generator, plan, out)
            }
            ElementData::Vsc(vsc) => super::interface::vsc_coefficients(vsc, plan, out),
            ElementData::Lcc(lcc) => super::interface::lcc_coefficients(lcc, plan, out),
            ElementData::Source { form, dc, ac } => {
                super::source::source_coefficients(*form, dc.as_ref(), ac.as_ref(), &ctx, plan, out)
            }
            ElementData::Dynamic(op) => op.fill_coefficients(ctx, plan, out),
        }
    }

    fn sources<'a>(&self, ctx: SourceCtx<'a>) -> (&'a [f64], &'a Mat) {
        match self {
            ElementData::Dynamic(op) => op.sources(ctx),
            ElementData::Generator(generator) => {
                super::interface::generator_sources(generator, ctx)
            }
            ElementData::Vsc(vsc) => super::interface::vsc_sources(vsc, ctx),
            ElementData::Lcc(lcc) => super::interface::lcc_sources(lcc, ctx),
            _ => {
                let _ = ctx;
                (&[], &EMPTY_MAT)
            }
        }
    }

    fn residual<'a>(&self, ctx: ResidualCtx<'a>) -> (&'a [f64], &'a Mat, &'a Mat) {
        match self {
            ElementData::Dynamic(op) => op.residual(ctx),
            ElementData::Generator(generator) => {
                super::interface::generator_residual(generator, ctx)
            }
            ElementData::Vsc(vsc) => super::interface::vsc_residual(vsc, ctx),
            ElementData::Lcc(lcc) => super::interface::lcc_residual(lcc, ctx),
            _ => {
                let _ = ctx;
                (&[], &EMPTY_MAT, &EMPTY_MAT)
            }
        }
    }

    fn outputs<'a>(&self, ctx: OutputCtx<'a>) -> (&'a [f64], &'a [Code]) {
        match self {
            ElementData::MutualNetwork(network) => {
                let OutputCtx { source, x, .. } = ctx;
                let work = source.work;
                super::mutual::mutual_outputs(network, x, &mut work.out);
                (&work.out, &work.warnings)
            }
            ElementData::Generator(generator) => {
                super::interface::generator_outputs(generator, ctx)
            }
            ElementData::Vsc(vsc) => super::interface::vsc_outputs(vsc, ctx),
            ElementData::Lcc(lcc) => super::interface::lcc_outputs(lcc, ctx),
            ElementData::Dynamic(op) => op.outputs(ctx),
            _ => {
                let _ = ctx;
                (&[], &[])
            }
        }
    }

    fn clone_box(&self) -> Box<dyn ElementOp> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::Complex64;
    use crate::model::spec::SourceColumn;
    use crate::model::{Channel, Netlist};
    use crate::scheme::Scheme;

    fn scheme_ctx(dt: f64, channel: Channel) -> StampCtx {
        StampCtx {
            channel,
            dt,
            scheme: Scheme::Trapezoidal,
            omega: 0.0,
            phi: 0.0,
            t: dt,
        }
    }

    #[test]
    fn clone_and_debug() {
        let data = ElementData::resistor(1.0);
        let cloned = data.clone();
        assert!(format!("{cloned:?}").contains("Resistor"));
        assert!(!data.has_dynamic());
        assert_eq!(data.terminal_count(), 2);
    }

    #[test]
    fn source_plan_allocates_per_channel() {
        let data =
            ElementData::voltage_source(Some(Waveform::Const(1.0)), Some(Waveform::Const(2.0)));
        let mut spec = ElementSpec::new();
        data.fill_element_spec(&mut spec);
        for channel in [Channel::Dc, Channel::Ac] {
            let plan_ctx = PlanCtx {
                channel,
                spec: &spec,
            };
            let mut plan = ElementPlan::new();
            data.compile_plan(&spec, plan_ctx, &mut plan);
            assert_eq!(plan.rows, 1);
            assert_eq!(plan.rhs.len(), 1);
            assert_eq!(plan.rhs[0].origin, crate::model::spec::Origin::Data);
            let mut out = Coefficients::new();
            data.fill_coefficients(scheme_ctx(0.01, channel), &plan, &mut out);
            assert_eq!(out.e[0].re, if channel == Channel::Dc { 1.0 } else { 2.0 });
        }
    }

    #[test]
    fn current_source_has_no_voltage_edge() {
        let data = ElementData::current_source(Some(Waveform::Const(3.0)), None);
        let mut spec = ElementSpec::new();
        data.fill_element_spec(&mut spec);
        let mut plan = ElementPlan::new();
        data.compile_plan(
            &spec,
            PlanCtx {
                channel: Channel::Dc,
                spec: &spec,
            },
            &mut plan,
        );
        assert!(plan.edges.is_empty());
        assert_eq!(plan.rhs[0].coeff, -1.0);
        let mut out = Coefficients::new();
        data.fill_coefficients(scheme_ctx(0.01, Channel::Dc), &plan, &mut out);
        assert_eq!(out.e[0], Complex64::new(-3.0, 0.0));
    }

    #[test]
    fn dynamic_element_forwards() {
        #[derive(Debug)]
        struct Dummy;

        impl ElementOp for Dummy {
            fn fill_element_spec(&self, spec: &mut ElementSpec) {
                spec.clear();
                spec.name = "dummy".into();
            }
            fn compile_plan(&self, _spec: &ElementSpec, _ctx: PlanCtx<'_>, plan: &mut ElementPlan) {
                plan.clear();
            }
            fn fill_coefficients(
                &self,
                _ctx: StampCtx,
                plan: &ElementPlan,
                out: &mut Coefficients,
            ) {
                out.prepare(plan);
            }
            fn sources<'a>(&self, _ctx: SourceCtx<'a>) -> (&'a [f64], &'a Mat) {
                (&[], &EMPTY_MAT)
            }
            fn residual<'a>(&self, _ctx: ResidualCtx<'a>) -> (&'a [f64], &'a Mat, &'a Mat) {
                (&[], &EMPTY_MAT, &EMPTY_MAT)
            }
            fn outputs<'a>(&self, _ctx: OutputCtx<'a>) -> (&'a [f64], &'a [Code]) {
                (&[], &[])
            }
            fn clone_box(&self) -> Box<dyn ElementOp> {
                Box::new(Dummy)
            }
        }

        let data = ElementData::dynamic(Box::new(Dummy));
        assert!(data.has_dynamic());
        let mut netlist = Netlist::new();
        let id = netlist.add_element(data);
        let cloned = netlist.elements.get(id.index).unwrap().data.clone();
        assert!(cloned.has_dynamic());
        let mut spec = ElementSpec::new();
        cloned.fill_element_spec(&mut spec);
        assert_eq!(spec.name, "dummy");
    }

    #[test]
    fn dummy_source_column_is_constructible() {
        let column = SourceColumn::interface(0).with_complex(true);
        assert_eq!(column.origin, crate::model::spec::Origin::Interface);
        assert!(column.complex);
    }
}
