//! Element declarations and assembly plans.
//!
//! An element declares its structure through [`ElementSpec`] (terminals,
//! extra unknowns, interface unknowns, measurements, snapshot columns) and its
//! equations through [`ElementPlan`] (one per channel). Numeric coefficients
//! are then filled into the plan's slots by `fill_coefficients`; the plan
//! itself only depends on topology, the declaration, the channel and the
//! structural predicates of the parameters.
//!
//! Capacity constants bound every expanded dimension. `fill_element_spec`
//! checks them before expanding and sets [`ElementSpec::overflow`] instead of
//! allocating beyond the bound; the diagnostic itself comes from `check`.

use std::borrow::Cow;

use crate::field::Complex64;
use crate::scheme::Scheme;

use super::Channel;

/// Maximum number of expanded terminals of one element.
pub const MAX_TERMINALS: usize = 64;
/// Maximum number of extra unknowns (K-side internal unknowns) per element.
pub const MAX_EXTRA_UNKNOWNS: u32 = 64;
/// Maximum number of interface unknowns (real slots) per element.
pub const MAX_INTERFACE_UNKNOWNS: usize = 256;
/// Maximum number of measurements per element.
pub const MAX_MEASURES: usize = 64;
/// Maximum number of snapshot columns per element.
pub const MAX_SNAPSHOT_COLUMNS: usize = 32;
/// Maximum number of declared parameters per element.
pub const MAX_PARAMS: usize = 32;
/// Maximum number of plan rows per element.
pub const MAX_PLAN_ROWS: usize = 1024;
/// Maximum number of K/C terms per element plan.
pub const MAX_PLAN_TERMS: usize = 8192;
/// Maximum number of source columns per element plan (one per row).
pub const MAX_SOURCE_COLUMNS: usize = 1024;
/// Maximum number of voltage definition edges per element.
pub const MAX_VOLTAGE_EDGES: usize = 256;
/// Maximum number of ports of a [`super::MutualNetwork`].
pub const MAX_MUTUAL_PORTS: u32 = 64;
/// Maximum number of points of a PWL waveform.
pub const MAX_WAVEFORM_POINTS: usize = 8192;

/// A terminal of the element's expanded terminal table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalSpec {
    /// Display name hint; the core never interprets it.
    pub name: Cow<'static, str>,
    /// Internal electrical network. Terminals of one element with the same
    /// `connection_id` form one connection group; the last terminal of a group
    /// is the return terminal.
    pub connection_id: u32,
}

impl TerminalSpec {
    /// Builds a terminal declaration.
    pub fn new(name: impl Into<Cow<'static, str>>, connection_id: u32) -> TerminalSpec {
        TerminalSpec {
            name: name.into(),
            connection_id,
        }
    }
}

/// Type of a declared parameter, used by the parameter form and bounds check.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ParamType {
    /// Real scalar.
    Real,
    /// Integer scalar, held in `f64` metadata bounds.
    Integer,
    /// Complex scalar.
    Complex,
    /// Real matrix.
    Matrix,
}

/// Current value of one declared real parameter, keyed by its name.
///
/// `ParamMeta` declares the name, type and bounds; this is the value the
/// element actually holds, so the structural check can enforce the declaration
/// instead of repeating the table.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ParamValue {
    /// Name as declared in [`ElementSpec::params`].
    pub name: &'static str,
    /// Current value.
    pub value: f64,
}

impl ParamValue {
    /// Builds a value entry.
    pub fn new(name: &'static str, value: f64) -> ParamValue {
        ParamValue { name, value }
    }
}

/// Parameter metadata: name, type and bounds. Values are not stored here.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamMeta {
    /// Parameter name.
    pub name: Cow<'static, str>,
    /// Parameter type.
    pub ty: ParamType,
    /// Lower bound, if any.
    pub min: Option<f64>,
    /// Upper bound, if any.
    pub max: Option<f64>,
}

impl ParamMeta {
    /// Real parameter with optional bounds.
    pub fn real(name: impl Into<Cow<'static, str>>, min: Option<f64>, max: Option<f64>) -> Self {
        ParamMeta {
            name: name.into(),
            ty: ParamType::Real,
            min,
            max,
        }
    }

    /// Matrix parameter.
    pub fn matrix(name: impl Into<Cow<'static, str>>) -> Self {
        ParamMeta {
            name: name.into(),
            ty: ParamType::Matrix,
            min: None,
            max: None,
        }
    }
}

/// Whether an interface unknown is real or complex.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnknownKind {
    /// One real slot.
    Real,
    /// Two real slots (real part, imaginary part).
    Complex,
}

impl UnknownKind {
    /// Number of real slots occupied by one dimension.
    #[inline]
    pub const fn slots(self) -> u32 {
        match self {
            UnknownKind::Real => 1,
            UnknownKind::Complex => 2,
        }
    }
}

/// Default value of an interface unknown slot when the initial-value plan does
/// not mention it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum InitRule {
    /// Zero.
    Zero,
    /// Fixed constant.
    Const(f64),
}

impl InitRule {
    /// Value of the rule.
    #[inline]
    pub fn value(self) -> f64 {
        match self {
            InitRule::Zero => 0.0,
            InitRule::Const(value) => value,
        }
    }
}

/// One interface unknown (one or two real slots).
#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceUnknown {
    /// Display name hint.
    pub name: Cow<'static, str>,
    /// Real or complex.
    pub kind: UnknownKind,
    /// Initial rule of the real part (real slot for `Real`).
    pub init_re: InitRule,
    /// Initial rule of the imaginary part (`Complex` only).
    pub init_im: InitRule,
}

impl InterfaceUnknown {
    /// Real unknown with a zero default.
    pub fn real(name: impl Into<Cow<'static, str>>) -> Self {
        InterfaceUnknown {
            name: name.into(),
            kind: UnknownKind::Real,
            init_re: InitRule::Zero,
            init_im: InitRule::Zero,
        }
    }

    /// Complex unknown with a zero default.
    pub fn complex(name: impl Into<Cow<'static, str>>) -> Self {
        InterfaceUnknown {
            name: name.into(),
            kind: UnknownKind::Complex,
            init_re: InitRule::Zero,
            init_im: InitRule::Zero,
        }
    }

    /// Sets the real-part default.
    pub fn with_init_re(mut self, rule: InitRule) -> Self {
        self.init_re = rule;
        self
    }

    /// Sets the imaginary-part default.
    pub fn with_init_im(mut self, rule: InitRule) -> Self {
        self.init_im = rule;
        self
    }
}

/// What a measurement reads. All targets are terminals of the declaring
/// element itself, because `fill_element_spec` is a pure function of the
/// element and cannot know other elements' handles.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MeasureTarget {
    /// Voltage between two own terminals: `V(a) - V(b)`.
    Voltage {
        /// Positive terminal index.
        a: u32,
        /// Negative terminal index.
        b: u32,
    },
    /// The group current carried by one of the element's terminals.
    GroupCurrent {
        /// Terminal index; must be a non-return terminal of its group.
        terminal: u32,
    },
}

/// One measurement declaration.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MeasureSpec {
    /// Channel the measurement belongs to.
    pub channel: Channel,
    /// What is measured.
    pub target: MeasureTarget,
    /// A complex measurement occupies two adjacent `y` rows (re, im).
    pub complex: bool,
}

impl MeasureSpec {
    /// Real measurement.
    pub fn real(channel: Channel, target: MeasureTarget) -> MeasureSpec {
        MeasureSpec {
            channel,
            target,
            complex: false,
        }
    }

    /// Complex measurement (two `y` rows).
    pub fn complex(channel: Channel, target: MeasureTarget) -> MeasureSpec {
        MeasureSpec {
            channel,
            target,
            complex: true,
        }
    }

    /// Number of real `y` rows.
    pub fn slots(&self) -> u32 {
        if self.complex {
            2
        } else {
            1
        }
    }
}

/// Optional frequency report used by the reference-frequency update.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FreqReport {
    /// Index into the element's `measures`.
    pub measure: u32,
    /// Weight in the weighted average.
    pub weight: f64,
}

/// Stable snapshot column code; the UI localises by code.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum ColumnCode {
    /// Active power.
    P = 0,
    /// Reactive power.
    Q = 1,
    /// DC voltage.
    Udc = 2,
    /// AC voltage magnitude or phasor.
    Uac = 3,
    /// DC current.
    Id = 4,
    /// AC current.
    Iac = 5,
    /// Firing angle.
    Alpha = 6,
    /// Extinction angle.
    Gamma = 7,
    /// Rotor angle.
    Delta = 8,
    /// Mechanical angular speed.
    Omega = 9,
    /// Electrical angular speed.
    OmegaE = 10,
    /// Electrical power.
    Pe = 11,
    /// Electrical reactive power.
    Qe = 12,
    /// Magnetic flux (state of a mutual network).
    Flux = 13,
    /// DC voltage of a converter.
    Ud = 14,
    /// Converter AC-side active power.
    Pac = 15,
    /// Converter AC-side reactive power.
    Qac = 16,
    /// Loss power.
    Loss = 17,
    /// Regulator integrator state.
    Integrator = 18,
}

/// Unit of a snapshot column.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Unit {
    /// Volt.
    Volt = 0,
    /// Ampere.
    Ampere = 1,
    /// Watt.
    Watt = 2,
    /// Var.
    Var = 3,
    /// Ohm.
    Ohm = 4,
    /// Henry.
    Henry = 5,
    /// Farad.
    Farad = 6,
    /// Radian.
    Radian = 7,
    /// Radian per second.
    RadianPerSecond = 8,
    /// Weber.
    Weber = 9,
    /// Second.
    Second = 10,
    /// Dimensionless.
    Dimensionless = 11,
}

impl Unit {
    /// Short symbol.
    pub fn symbol(self) -> &'static str {
        match self {
            Unit::Volt => "V",
            Unit::Ampere => "A",
            Unit::Watt => "W",
            Unit::Var => "var",
            Unit::Ohm => "Ω",
            Unit::Henry => "H",
            Unit::Farad => "F",
            Unit::Radian => "rad",
            Unit::RadianPerSecond => "rad/s",
            Unit::Weber => "Wb",
            Unit::Second => "s",
            Unit::Dimensionless => "",
        }
    }
}

/// One snapshot column declaration.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ColumnSpec {
    /// Stable code.
    pub code: ColumnCode,
    /// Real or complex; a complex column occupies two adjacent slots.
    pub kind: UnknownKind,
    /// Physical unit.
    pub unit: Unit,
}

impl ColumnSpec {
    /// Real column.
    pub fn real(code: ColumnCode, unit: Unit) -> Self {
        ColumnSpec {
            code,
            kind: UnknownKind::Real,
            unit,
        }
    }

    /// Complex column (two slots).
    pub fn complex(code: ColumnCode, unit: Unit) -> Self {
        ColumnSpec {
            code,
            kind: UnknownKind::Complex,
            unit,
        }
    }
}

/// Complete declaration of one element, filled by `fill_element_spec`.
///
/// The declaration carries no sources and no channel field: source columns are
/// part of the per-channel plan.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementSpec {
    /// Element type name (stable identifier).
    pub name: Cow<'static, str>,
    /// Expanded terminal table; the position is the terminal index.
    pub terminals: Vec<TerminalSpec>,
    /// Parameter metadata (name, type, bounds); values are not stored.
    pub params: Vec<ParamMeta>,
    /// Extra K-side unknowns per channel (internal states, not in KCL).
    pub extra_unknowns: u32,
    /// Interface unknowns.
    pub unknowns: Vec<InterfaceUnknown>,
    /// Measurements.
    pub measures: Vec<MeasureSpec>,
    /// Optional frequency report.
    pub freq: Option<FreqReport>,
    /// Snapshot columns.
    pub snapshot: Vec<ColumnSpec>,
    /// Set when a capacity constant was hit; `check` reports it.
    pub overflow: bool,
}

impl Default for ElementSpec {
    fn default() -> Self {
        ElementSpec::new()
    }
}

impl ElementSpec {
    /// Empty declaration.
    pub fn new() -> ElementSpec {
        ElementSpec {
            name: Cow::Borrowed(""),
            terminals: Vec::new(),
            params: Vec::new(),
            extra_unknowns: 0,
            unknowns: Vec::new(),
            measures: Vec::new(),
            freq: None,
            snapshot: Vec::new(),
            overflow: false,
        }
    }

    /// Resets the declaration to the empty one, keeping buffer capacity.
    ///
    /// `fill_element_spec` must call this before pushing, because the buffer is
    /// reused across elements and its entry contents are undefined.
    pub fn clear(&mut self) {
        self.name = Cow::Borrowed("");
        self.terminals.clear();
        self.params.clear();
        self.extra_unknowns = 0;
        self.unknowns.clear();
        self.measures.clear();
        self.freq = None;
        self.snapshot.clear();
        self.overflow = false;
    }

    /// Number of real interface-unknown slots.
    pub fn interface_slots(&self) -> u32 {
        self.unknowns.iter().map(|u| u.kind.slots()).sum()
    }

    /// Number of real measurement slots.
    pub fn measure_slots(&self) -> u32 {
        self.measures.iter().map(MeasureSpec::slots).sum()
    }

    /// Number of real snapshot-column slots.
    pub fn snapshot_slots(&self) -> u32 {
        self.snapshot.iter().map(|c| c.kind.slots()).sum()
    }

    /// Number of connection groups, i.e. distinct `connection_id` values.
    pub fn connection_groups(&self) -> u32 {
        distinct_group_count(self.terminals.iter().map(|t| t.connection_id))
    }

    /// Group currents per channel: `terminals - connection groups`.
    pub fn group_current_count(&self) -> u32 {
        self.terminals.len() as u32 - self.connection_groups()
    }
}

fn distinct_group_count(ids: impl Iterator<Item = u32>) -> u32 {
    // Group ids need not be consecutive, so count sorted distinct values.
    let mut ids: Vec<u32> = ids.collect();
    ids.sort_unstable();
    ids.dedup();
    ids.len() as u32
}

/// A reference to one unknown in the element's local numbering.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VarRef {
    /// Voltage of the node attached to the element's terminal `t`.
    TerminalVoltage(u32),
    /// Group current attached to the element's terminal `t`.
    GroupCurrent(u32),
    /// Element-local extra unknown number `i`.
    Extra(u32),
    /// A right-hand-side constant: the coefficient is added to the rhs.
    Constant,
}

/// One position in a K or C matrix.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PlanTerm {
    /// Local equation row.
    pub row: u32,
    /// Which local unknown (or a rhs constant).
    pub var: VarRef,
}

impl PlanTerm {
    /// Builds a term.
    pub fn new(row: u32, var: VarRef) -> PlanTerm {
        PlanTerm { row, var }
    }
}

/// Where a source column's value comes from.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Filled by the element from its own parameters: goes into `E`.
    Data,
    /// Filled by the interface from `u`: goes into `B`.
    Interface,
}

/// One source column: the external value of one equation row.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SourceColumn {
    /// Local equation row.
    pub row: u32,
    /// Data or interface.
    pub origin: Origin,
    /// Structural coefficient; for `Data` columns the value written into `e`
    /// already includes it.
    pub coeff: f64,
    /// Whether the source value is complex (occupies two real slots).
    pub complex: bool,
}

impl SourceColumn {
    /// Real data source column.
    pub fn data(row: u32, coeff: f64) -> SourceColumn {
        SourceColumn {
            row,
            origin: Origin::Data,
            coeff,
            complex: false,
        }
    }

    /// Real interface source column.
    pub fn interface(row: u32) -> SourceColumn {
        SourceColumn {
            row,
            origin: Origin::Interface,
            coeff: 1.0,
            complex: false,
        }
    }

    /// Marks the column as complex.
    pub fn with_complex(mut self, complex: bool) -> SourceColumn {
        self.complex = complex;
        self
    }
}

/// A voltage-definition edge written by an element plan.
///
/// An edge states `V(a) - V(b) = ...`; `zero_impedance` and `ideal` mark it for
/// the loop checks, while every edge (marked or not) participates in the
/// potential-connectivity check of its island.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct VoltageEdge {
    /// Positive side.
    pub a: VarRef,
    /// Negative side.
    pub b: VarRef,
    /// The edge is a zero-impedance connection (`R = 0`).
    pub zero_impedance: bool,
    /// The edge is an ideal voltage source.
    pub ideal: bool,
}

impl VoltageEdge {
    /// Builds an edge between two terminal voltages.
    pub fn between(a: u32, b: u32, zero_impedance: bool, ideal: bool) -> VoltageEdge {
        VoltageEdge {
            a: VarRef::TerminalVoltage(a),
            b: VarRef::TerminalVoltage(b),
            zero_impedance,
            ideal,
        }
    }
}

/// Per-channel assembly plan of one element.
///
/// Positions only: a term names `(row, var)` and the numeric coefficient is
/// supplied later by `fill_coefficients`. The plan is produced twice (once per
/// channel); the two must be structurally identical apart from source columns.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ElementPlan {
    /// Number of equation rows.
    pub rows: u32,
    /// `K` matrix positions.
    pub k_terms: Vec<PlanTerm>,
    /// `C` matrix positions (map previous state to the rhs).
    pub c_terms: Vec<PlanTerm>,
    /// Source columns, in allocation order (defines the `z` slot order).
    pub rhs: Vec<SourceColumn>,
    /// Voltage-definition edges.
    pub edges: Vec<VoltageEdge>,
}

impl ElementPlan {
    /// Empty plan.
    pub fn new() -> ElementPlan {
        ElementPlan::default()
    }

    /// Resets the plan, keeping buffer capacity.
    pub fn clear(&mut self) {
        self.rows = 0;
        self.k_terms.clear();
        self.c_terms.clear();
        self.rhs.clear();
        self.edges.clear();
    }

    /// Number of source columns with `Origin::Interface`.
    pub fn interface_columns(&self) -> usize {
        self.rhs
            .iter()
            .filter(|c| c.origin == Origin::Interface)
            .count()
    }

    /// Number of `Origin::Interface` real slots.
    pub fn interface_slots(&self) -> u32 {
        self.rhs
            .iter()
            .filter(|c| c.origin == Origin::Interface)
            .map(|c| if c.complex { 2 } else { 1 })
            .sum()
    }

    /// Number of `Origin::Data` columns.
    pub fn data_columns(&self) -> usize {
        self.rhs.iter().filter(|c| c.origin == Origin::Data).count()
    }

    /// Whether the plan structurally has a source column (used by the skip
    /// criterion).
    pub fn has_source_columns(&self) -> bool {
        !self.rhs.is_empty()
    }
}

/// Context of `compile_plan`.
#[derive(Clone, Debug)]
pub struct PlanCtx<'a> {
    /// Channel the plan is being generated for.
    pub channel: Channel,
    /// The element's declaration.
    pub spec: &'a ElementSpec,
}

/// Context of `fill_coefficients`.
#[derive(Copy, Clone, Debug)]
pub struct StampCtx {
    /// Channel.
    pub channel: Channel,
    /// Step size.
    pub dt: f64,
    /// Integration scheme.
    pub scheme: Scheme,
    /// Reference angular frequency.
    pub omega: f64,
    /// Reference phase angle at `t`.
    pub phi: f64,
    /// Evaluation time (end of the step).
    pub t: f64,
}

/// Numeric coefficients of one element plan, produced by `fill_coefficients`.
///
/// `k` and `c` are aligned with `plan.k_terms` / `plan.c_terms`; `e` is aligned
/// with `plan.rhs` (entries of `Interface` columns are ignored).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Coefficients {
    /// `K` coefficients.
    pub k: Vec<Complex64>,
    /// `C` coefficients.
    pub c: Vec<Complex64>,
    /// `E` values (rhs values of `Data` source columns).
    pub e: Vec<Complex64>,
}

impl Coefficients {
    /// Empty coefficient set.
    pub fn new() -> Coefficients {
        Coefficients::default()
    }

    /// Resizes and zeroes the buffers for `plan`.
    pub fn prepare(&mut self, plan: &ElementPlan) {
        self.k.clear();
        self.k.resize(plan.k_terms.len(), Complex64::ZERO);
        self.c.clear();
        self.c.resize(plan.c_terms.len(), Complex64::ZERO);
        self.e.clear();
        self.e.resize(plan.rhs.len(), Complex64::ZERO);
    }

    /// Whether all values are finite.
    pub fn is_finite(&self) -> bool {
        self.k.iter().all(|v| v.is_finite())
            && self.c.iter().all(|v| v.is_finite())
            && self.e.iter().all(|v| v.is_finite())
    }
}

/// Checks whether `value` is inside the declared bounds of `meta`.
pub fn param_in_bounds(meta: &ParamMeta, value: f64) -> bool {
    if !value.is_finite() {
        return false;
    }
    if let Some(min) = meta.min {
        if value < min {
            return false;
        }
    }
    if let Some(max) = meta.max {
        if value > max {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_dimensions_are_counted() {
        let mut spec = ElementSpec::new();
        spec.terminals.push(TerminalSpec::new("a", 0));
        spec.terminals.push(TerminalSpec::new("b", 0));
        spec.terminals.push(TerminalSpec::new("c", 1));
        assert_eq!(spec.connection_groups(), 2);
        assert_eq!(spec.group_current_count(), 1);
        spec.unknowns.push(InterfaceUnknown::complex("i"));
        spec.unknowns.push(InterfaceUnknown::real("x"));
        assert_eq!(spec.interface_slots(), 3);
        spec.snapshot
            .push(ColumnSpec::real(ColumnCode::P, Unit::Watt));
        spec.snapshot
            .push(ColumnSpec::complex(ColumnCode::Uac, Unit::Volt));
        assert_eq!(spec.snapshot_slots(), 3);
        assert_eq!(Unit::Volt.symbol(), "V");
    }

    #[test]
    fn plan_counts() {
        let mut plan = ElementPlan::new();
        plan.rows = 2;
        plan.k_terms.push(PlanTerm::new(0, VarRef::Constant));
        plan.rhs.push(SourceColumn::data(0, -1.0));
        plan.rhs.push(SourceColumn::interface(1).with_complex(true));
        assert_eq!(plan.interface_columns(), 1);
        assert_eq!(plan.interface_slots(), 2);
        assert_eq!(plan.data_columns(), 1);
        let mut coeffs = Coefficients::new();
        coeffs.prepare(&plan);
        assert_eq!(coeffs.k.len(), 1);
        assert_eq!(coeffs.c.len(), 0);
        assert_eq!(coeffs.e.len(), 2);
        assert!(coeffs.is_finite());
    }

    #[test]
    fn bounds_check() {
        let meta = ParamMeta::real("x", Some(0.0), Some(1.0));
        assert!(param_in_bounds(&meta, 0.0));
        assert!(param_in_bounds(&meta, 1.0));
        assert!(!param_in_bounds(&meta, -0.1));
        assert!(!param_in_bounds(&meta, 1.1));
        assert!(!param_in_bounds(&meta, f64::NAN));
    }
}
