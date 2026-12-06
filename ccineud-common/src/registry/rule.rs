//! SCAFFOLDING ITEM
//!
//! Rules, metrics and data tables: the declarative half of the simulation
//! economy.
//!
//! The engine evaluates metrics and rules by tags and expressions; it never
//! branches on an element type. A metric is a named scalar computed from the
//! snapshot; a rule is a predicate over metrics, states and parameters that
//! produces an alarm, a statistic or a goal; a data table is a parameter
//! catalogue whose rows are offered as presets in the UI.
//!
//! All of them are pure content: adding a rule never changes main or render.

use super::element::TagSet;
use super::expression::{Expr, Symbol};
use super::param::{ParamType, Value};
use super::{L10nKey, RegistryKey};

/// SCAFFOLDING ITEM
///
/// Severity of an alarm or of a diagnostic produced by a rule.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Severity {
    /// Informational.
    Info,
    /// Warning, no action required.
    Warning,
    /// Alarm, the player should act.
    Alarm,
    /// Critical, an immediate failure condition.
    Critical,
}

/// SCAFFOLDING ITEM
///
/// How a metric aggregates over time.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MetricKind {
    /// Current value of the expression.
    Instant,
    /// Maximum since the document was opened.
    Peak,
    /// Moving average over a fixed window.
    Average,
    /// Integral of power over time.
    Energy,
    /// Monotone counter.
    Counter,
}

/// SCAFFOLDING ITEM
///
/// One registry metric.
///
/// The expression is evaluated per world object that carries the metric's tags
/// (or once for the world, when the rule target is [`RuleTarget::World`]);
/// aggregation across objects happens in rules, not here.
#[derive(Clone, Debug, PartialEq)]
pub struct MetricDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Unit symbol, for example `"kV"`; presentation only.
    pub unit: Option<Box<str>>,
    /// Aggregation kind.
    pub kind: MetricKind,
    /// Value expression.
    pub value: Expr,
}

/// SCAFFOLDING ITEM
///
/// What one rule applies to.
#[derive(Clone, Debug, PartialEq)]
pub enum RuleTarget {
    /// One evaluation for the whole world.
    World,
    /// Every element carrying all tags of the set.
    Elements(TagSet),
    /// Every line carrying all tags of the set.
    Lines(TagSet),
    /// Every object contributing to one metric.
    Metric(RegistryKey<MetricDef>),
}

/// SCAFFOLDING ITEM
///
/// One alarm, statistic or goal rule.
///
/// `when` is evaluated per target object after every accepted simulation step;
/// a non-zero result raises the rule with its severity and message. Rules never
/// mutate the world: they only feed the diagnostics channel of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Predicate.
    pub when: Expr,
    /// Severity of the raised alarm.
    pub severity: Severity,
    /// Targets the rule is evaluated on.
    pub target: RuleTarget,
    /// Message displayed when the rule is raised.
    pub message: RegistryKey<L10nKey>,
}

/// SCAFFOLDING ITEM
///
/// One column of a data table.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnDef {
    /// Stable key used to bind the column to a parameter.
    pub key: Symbol,
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Column type.
    pub ty: ParamType,
    /// Unit symbol; presentation only.
    pub unit: Option<Box<str>>,
}

/// SCAFFOLDING ITEM
///
/// A parameter catalogue: a fixed number of typed columns and any number of
/// rows.
///
/// Invariants: every row has exactly `columns.len()` cells and every cell matches
/// its column's [`ParamType`].
#[derive(Clone, Debug, PartialEq)]
pub struct DataTableDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Columns in display order.
    pub columns: Vec<ColumnDef>,
    /// Rows.
    pub rows: Vec<Vec<Value>>,
}

/// SCAFFOLDING ITEM
///
/// A named preset: one row of a data table, offered in the parameter form or in
/// the new-document dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct DataPresetDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Table the row belongs to.
    pub table: RegistryKey<DataTableDef>,
    /// Row index; must be in range.
    pub row: u32,
}
