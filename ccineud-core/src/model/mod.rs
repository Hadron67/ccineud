//! Model layer: the editable netlist, channels, elements and their contract.
//!
//! Nothing in this module knows about blocks, numbering or the linear system;
//! it only describes what the user drew and what each element can declare.

pub mod ctx;
pub mod element;
pub mod interface;
pub mod mutual;
pub mod netlist;
pub mod passive;
pub mod source;
pub mod spec;

pub use ctx::{OutputCtx, ResidualCtx, SourceCtx, Work};
pub use element::{ElementData, ElementOp};
pub use interface::{Generator, Lcc, Vsc};
pub use mutual::MutualNetwork;
pub use netlist::{Element, ElementTerminal, Netlist, Node, Remap};
pub use source::SourceForm;
pub use spec::{
    param_in_bounds, Coefficients, ColumnCode, ColumnSpec, ElementPlan, ElementSpec, FreqReport,
    InitRule, InterfaceUnknown, MeasureSpec, MeasureTarget, Origin, ParamMeta, ParamType, PlanCtx,
    PlanTerm, SourceColumn, StampCtx, TerminalSpec, Unit, UnknownKind, VarRef, VoltageEdge,
};

/// Test-only elements shared by the crate's unit tests.
#[cfg(test)]
pub(crate) mod test_support {
    use super::ctx::{OutputCtx, ResidualCtx, SourceCtx, EMPTY_MAT};
    use super::spec::{
        Coefficients, ElementPlan, ElementSpec, PlanCtx, PlanTerm, SourceColumn, StampCtx,
        TerminalSpec, VarRef, VoltageEdge,
    };
    use super::{Channel, ElementOp};
    use crate::diag::WarningKind;
    use crate::field::Complex64;
    use crate::linalg::Mat;

    /// Ideal AC voltage source used only by tests, where a stiff reference
    /// voltage is needed to close an AC network.
    #[derive(Debug)]
    pub(crate) struct AcVoltageSource {
        /// Complex envelope of the source.
        pub value: Complex64,
    }

    impl AcVoltageSource {
        /// Builds a source with the given complex envelope.
        pub(crate) fn new(value: Complex64) -> AcVoltageSource {
            AcVoltageSource { value }
        }
    }

    impl ElementOp for AcVoltageSource {
        fn fill_element_spec(&self, spec: &mut ElementSpec) {
            spec.clear();
            spec.name = "test_ac_source".into();
            spec.terminals.push(TerminalSpec::new("+", 0));
            spec.terminals.push(TerminalSpec::new("-", 0));
        }

        fn compile_plan(&self, _spec: &ElementSpec, ctx: PlanCtx<'_>, plan: &mut ElementPlan) {
            plan.clear();
            plan.rows = 1;
            plan.k_terms
                .push(PlanTerm::new(0, VarRef::TerminalVoltage(0)));
            plan.k_terms
                .push(PlanTerm::new(0, VarRef::TerminalVoltage(1)));
            plan.edges.push(VoltageEdge::between(0, 1, false, true));
            if ctx.channel == Channel::Ac {
                plan.rhs.push(SourceColumn::data(0, 1.0).with_complex(true));
            }
        }

        fn fill_coefficients(&self, ctx: StampCtx, plan: &ElementPlan, out: &mut Coefficients) {
            out.prepare(plan);
            out.k[0] = Complex64::ONE;
            out.k[1] = -Complex64::ONE;
            if ctx.channel == Channel::Ac {
                out.e[0] = self.value;
            }
        }

        fn sources<'a>(&self, _ctx: SourceCtx<'a>) -> (&'a [f64], &'a Mat) {
            (&[], &EMPTY_MAT)
        }

        fn residual<'a>(&self, _ctx: ResidualCtx<'a>) -> (&'a [f64], &'a Mat, &'a Mat) {
            (&[], &EMPTY_MAT, &EMPTY_MAT)
        }

        fn outputs<'a>(&self, _ctx: OutputCtx<'a>) -> (&'a [f64], &'a [WarningKind]) {
            (&[], &[])
        }

        fn clone_box(&self) -> Box<dyn ElementOp> {
            Box::new(AcVoltageSource { value: self.value })
        }
    }
}

/// Simulation channel.
///
/// The DC channel is the AC channel with `omega = 0` restricted to the reals.
/// Both channels exist for every island; a block that is structurally zero can
/// be skipped (see the compilation layer).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Channel {
    /// Real-valued DC channel.
    #[default]
    Dc = 0,
    /// Complex-valued AC envelope channel.
    Ac = 1,
}

impl Channel {
    /// Number of channels.
    pub const COUNT: usize = 2;
    /// Both channels in declaration order.
    pub const ALL: [Channel; Self::COUNT] = [Channel::Dc, Channel::Ac];

    /// Index into per-channel arrays.
    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Channel from its index.
    #[inline]
    pub const fn from_index(index: usize) -> Option<Channel> {
        match index {
            0 => Some(Channel::Dc),
            1 => Some(Channel::Ac),
            _ => None,
        }
    }

    /// Whether this is the AC channel.
    #[inline]
    pub const fn is_ac(self) -> bool {
        matches!(self, Channel::Ac)
    }

    /// The other channel.
    #[inline]
    pub const fn other(self) -> Channel {
        match self {
            Channel::Dc => Channel::Ac,
            Channel::Ac => Channel::Dc,
        }
    }

    /// Iterates over both channels.
    pub fn iter() -> impl Iterator<Item = Channel> {
        Channel::ALL.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::Channel;

    #[test]
    fn channel_round_trip() {
        for channel in Channel::iter() {
            assert_eq!(Channel::from_index(channel.index()), Some(channel));
            assert_eq!(channel.other().other(), channel);
            assert_eq!(channel.other().is_ac(), !channel.is_ac());
        }
        assert_eq!(Channel::from_index(2), None);
    }
}
