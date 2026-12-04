//! Alarm, statistic and objective rules, plus the threshold table.

use crate::codec::{Decode, DecodeError, DecodeErrorKind, Encode, Reader};
use crate::registry::metric::{Metric, TagFilter};
use crate::registry::{Key, L10nKey};
use crate::wire_struct;
use ccineud_util::Id;

/// Severity of an alarm rule.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AlarmLevel {
    /// Informational.
    Info,
    /// Warning.
    Warning,
    /// Error.
    Error,
}

impl AlarmLevel {
    /// Numeric level used in messages.
    pub fn index(self) -> u8 {
        match self {
            AlarmLevel::Info => 0,
            AlarmLevel::Warning => 1,
            AlarmLevel::Error => 2,
        }
    }
}

impl Encode for AlarmLevel {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(self.index());
    }
}

impl Decode for AlarmLevel {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => AlarmLevel::Info,
            1 => AlarmLevel::Warning,
            2 => AlarmLevel::Error,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// What the subject of an alarm rule is.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AlarmSubject {
    /// Elements matching the filter.
    Element,
    /// Lines matching the filter.
    Line,
    /// Pins whose owning definition matches the filter.
    Pin,
    /// The system as a whole.
    System,
}

impl Encode for AlarmSubject {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            AlarmSubject::Element => 0,
            AlarmSubject::Line => 1,
            AlarmSubject::Pin => 2,
            AlarmSubject::System => 3,
        });
    }
}

impl Decode for AlarmSubject {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => AlarmSubject::Element,
            1 => AlarmSubject::Line,
            2 => AlarmSubject::Pin,
            3 => AlarmSubject::System,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// How alarms are aggregated.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GroupBy {
    /// One alarm per element definition.
    ElementDef,
    /// One alarm per object.
    None,
}

impl Encode for GroupBy {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            GroupBy::ElementDef => 0,
            GroupBy::None => 1,
        });
    }
}

impl Decode for GroupBy {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => GroupBy::ElementDef,
            1 => GroupBy::None,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// An aggregation operation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AggOp {
    /// Sum.
    Sum,
    /// Maximum.
    Max,
    /// Minimum.
    Min,
    /// Arithmetic mean.
    Avg,
    /// Count of rows.
    Count,
}

impl Encode for AggOp {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            AggOp::Sum => 0,
            AggOp::Max => 1,
            AggOp::Min => 2,
            AggOp::Avg => 3,
            AggOp::Count => 4,
        });
    }
}

impl Decode for AggOp {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => AggOp::Sum,
            1 => AggOp::Max,
            2 => AggOp::Min,
            3 => AggOp::Avg,
            4 => AggOp::Count,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// One alarm rule.
#[derive(Clone, Debug, PartialEq)]
pub struct AlarmRule {
    /// Stable content code below `0x1000`.
    pub code: u16,
    /// Severity.
    pub level: AlarmLevel,
    /// Subject kind.
    pub subject: AlarmSubject,
    /// Subject filter.
    pub filter: TagFilter,
    /// Program returning a boolean.
    pub program: Id<super::expr::ExprProgram>,
    /// Metrics bound to `Arg(k)`.
    pub args: Vec<Id<Metric>>,
    /// Aggregation.
    pub group: Option<GroupBy>,
    /// Text key.
    pub text_key: L10nKey,
}

wire_struct!(AlarmRule {
    code: u16,
    level: AlarmLevel,
    subject: AlarmSubject,
    filter: TagFilter,
    program: Id<super::expr::ExprProgram>,
    args: Vec<Id<Metric>>,
    group: Option<GroupBy>,
    text_key: L10nKey,
});

/// One statistic used by `Stat(k)` and by the stats message.
#[derive(Clone, Debug, PartialEq)]
pub struct StatRule {
    /// Stable key.
    pub key: Key,
    /// Filter over the owning definitions' tags.
    pub filter: TagFilter,
    /// Aggregated metric.
    pub metric: Id<Metric>,
    /// Operation.
    pub op: AggOp,
}

wire_struct!(StatRule {
    key: Key,
    filter: TagFilter,
    metric: Id<Metric>,
    op: AggOp,
});

/// One objective rule.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectiveRule {
    /// Stable content code below `0x1000`.
    pub code: u16,
    /// Program returning a boolean.
    pub program: Id<super::expr::ExprProgram>,
    /// Metrics bound to `Arg(k)`.
    pub args: Vec<Id<Metric>>,
    /// Seconds the condition must hold; `None` means instantaneous.
    pub duration: Option<f64>,
    /// Text key.
    pub text_key: L10nKey,
}

wire_struct!(ObjectiveRule {
    code: u16,
    program: Id<super::expr::ExprProgram>,
    args: Vec<Id<Metric>>,
    duration: Option<f64>,
    text_key: L10nKey,
});

/// Voltage deviation limits for one nominal-voltage band.
#[derive(Clone, Debug, PartialEq)]
pub struct VoltageLimit {
    /// Nominal voltage range in volts (inclusive).
    pub nominal: (f64, f64),
    /// Positive deviation limit as a fraction.
    pub plus: f64,
    /// Negative deviation limit as a fraction.
    pub minus: f64,
}

wire_struct!(VoltageLimit {
    nominal: (f64, f64),
    plus: f64,
    minus: f64,
});

/// Threshold table of the rule set.
#[derive(Clone, Debug, PartialEq)]
pub struct Thresholds {
    /// Voltage bands.
    pub voltage: Vec<VoltageLimit>,
    /// Allowed frequency band in hertz.
    pub frequency: (f64, f64),
    /// Loading warning limit as a fraction.
    pub loading_warn: f64,
    /// Loading error limit as a fraction.
    pub loading_error: f64,
}

wire_struct!(Thresholds {
    voltage: Vec<VoltageLimit>,
    frequency: (f64, f64),
    loading_warn: f64,
    loading_error: f64,
});

impl Thresholds {
    /// The band a nominal voltage falls into, if any.
    pub fn band(&self, nominal: f64) -> Option<&VoltageLimit> {
        self.voltage
            .iter()
            .find(|b| nominal >= b.nominal.0 && nominal <= b.nominal.1)
    }
}

/// The complete rule set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuleSet {
    /// Alarm rules.
    pub alarms: Vec<AlarmRule>,
    /// Statistic rules; the index is `Id<StatRule>`.
    pub stats: Vec<StatRule>,
    /// Objective rules.
    pub objectives: Vec<ObjectiveRule>,
    /// Thresholds.
    pub thresholds: Thresholds,
}

wire_struct!(RuleSet {
    alarms: Vec<AlarmRule>,
    stats: Vec<StatRule>,
    objectives: Vec<ObjectiveRule>,
    thresholds: Thresholds,
});

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds {
            voltage: Vec::new(),
            frequency: (0.0, 0.0),
            loading_warn: 0.0,
            loading_error: 0.0,
        }
    }
}
