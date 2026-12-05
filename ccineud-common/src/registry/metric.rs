//! Metric declarations: how the scene table reads one quantity of an object.

use crate::codec::{Decode, DecodeError, DecodeErrorKind, Encode, Reader};
use crate::registry::element_def::Role;
use crate::registry::geometry::End;
use crate::registry::rule::AggOp;
use crate::registry::{Key, L10nKey, TagSet};
use crate::wire_struct;
use ccineud_util::Id;

/// Which quantity of a voltage is read.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VoltageQty {
    /// RMS magnitude.
    Rms,
    /// Percentage deviation from the nominal voltage.
    Deviation,
    /// Phase angle in degrees.
    Angle,
}

impl Encode for VoltageQty {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            VoltageQty::Rms => 0,
            VoltageQty::Deviation => 1,
            VoltageQty::Angle => 2,
        });
    }
}

impl Decode for VoltageQty {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => VoltageQty::Rms,
            1 => VoltageQty::Deviation,
            2 => VoltageQty::Angle,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A network slot of the owning element definition.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ElementDefNetRef {
    /// Network slot index.
    pub net: u16,
}

wire_struct!(ElementDefNetRef { net: u16 });

/// A primitive part of the owning element definition.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ElementDefPartRef {
    /// Primitive index.
    pub prim: u16,
    /// Sub-index.
    pub sub: u8,
}

wire_struct!(ElementDefPartRef { prim: u16, sub: u8 });

/// A system-wide aggregate quantity.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SystemQty {
    /// Reference frequency.
    Frequency,
    /// Total generation.
    TotalGeneration,
    /// Total load.
    TotalLoad,
    /// Total losses.
    TotalLoss,
}

impl Encode for SystemQty {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            SystemQty::Frequency => 0,
            SystemQty::TotalGeneration => 1,
            SystemQty::TotalLoad => 2,
            SystemQty::TotalLoss => 3,
        });
    }
}

impl Decode for SystemQty {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => SystemQty::Frequency,
            1 => SystemQty::TotalGeneration,
            2 => SystemQty::TotalLoad,
            3 => SystemQty::TotalLoss,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Tag filter used by rules and aggregates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TagFilter {
    /// All of these tags must be present.
    pub all: TagSet,
    /// At least one of these tags must be present.
    pub any: TagSet,
    /// None of these tags may be present.
    pub none: TagSet,
}

wire_struct!(TagFilter {
    all: TagSet,
    any: TagSet,
    none: TagSet,
});

impl TagFilter {
    /// Matches a tag set.
    pub fn matches(&self, tags: &TagSet) -> bool {
        tags.contains_all(&self.all)
            && (self.any.is_empty() || self.any.intersects(tags))
            && !self.none.intersects(tags)
    }
}

/// Where a metric value comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum MetricSource {
    /// Voltage of one of the definition's internal networks.
    NodeVoltage {
        /// Network slot.
        net: ElementDefNetRef,
        /// Quantity.
        qty: VoltageQty,
    },
    /// Voltage of the port or tap itself.
    PinVoltage {
        /// Quantity.
        qty: VoltageQty,
    },
    /// Current flowing into the port or tap.
    PinCurrent,
    /// 1 when at least one line is attached to the port or tap.
    PinConnected,
    /// Voltage at one end of a line.
    LineVoltage {
        /// End.
        end: End,
        /// Quantity.
        qty: VoltageQty,
    },
    /// Current of a line conductor.
    LineCurrent {
        /// End.
        end: End,
    },
    /// A branch current of one primitive part.
    BranchCurrent {
        /// Part.
        part: ElementDefPartRef,
        /// Terminal index.
        terminal: u16,
    },
    /// A raw core snapshot column.
    CoreColumn {
        /// Part.
        part: ElementDefPartRef,
        /// Column.
        column: u16,
    },
    /// A build parameter.
    Param {
        /// Parameter index.
        param: Id<super::params::ParamDef>,
    },
    /// A state slot.
    State {
        /// Slot index.
        slot: Id<super::params::StateSlotDef>,
    },
    /// Number of world objects matching the role and filter.
    ObjectCount {
        /// Role.
        role: Role,
        /// Filter.
        filter: TagFilter,
    },
    /// A system-wide quantity.
    System {
        /// Quantity.
        qty: SystemQty,
    },
    /// A derived program over other metrics.
    Derived {
        /// Program.
        program: Id<super::expr::ExprProgram>,
        /// Arguments.
        args: Vec<Id<Metric>>,
    },
    /// An aggregate over all objects carrying a metric.
    Aggregate {
        /// Filter over the owning definitions' tags.
        filter: TagFilter,
        /// Aggregated metric.
        metric: Id<Metric>,
        /// Operation.
        op: AggOp,
    },
    /// Aggregated alarm level of the subject: `0` none, `1` info, `2` warning,
    /// `3` error.
    AlarmLevel,
}

impl Encode for MetricSource {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            MetricSource::NodeVoltage { net, qty } => {
                out.push(0);
                net.encode(out);
                qty.encode(out);
            }
            MetricSource::PinVoltage { qty } => {
                out.push(1);
                qty.encode(out);
            }
            MetricSource::PinCurrent => out.push(2),
            MetricSource::PinConnected => out.push(3),
            MetricSource::LineVoltage { end, qty } => {
                out.push(4);
                end.encode(out);
                qty.encode(out);
            }
            MetricSource::LineCurrent { end } => {
                out.push(5);
                end.encode(out);
            }
            MetricSource::BranchCurrent { part, terminal } => {
                out.push(6);
                part.encode(out);
                terminal.encode(out);
            }
            MetricSource::CoreColumn { part, column } => {
                out.push(7);
                part.encode(out);
                column.encode(out);
            }
            MetricSource::Param { param } => {
                out.push(8);
                param.encode(out);
            }
            MetricSource::State { slot } => {
                out.push(9);
                slot.encode(out);
            }
            MetricSource::ObjectCount { role, filter } => {
                out.push(10);
                role.encode(out);
                filter.encode(out);
            }
            MetricSource::System { qty } => {
                out.push(11);
                qty.encode(out);
            }
            MetricSource::Derived { program, args } => {
                out.push(12);
                program.encode(out);
                args.encode(out);
            }
            MetricSource::Aggregate { filter, metric, op } => {
                out.push(13);
                filter.encode(out);
                metric.encode(out);
                op.encode(out);
            }
            MetricSource::AlarmLevel => out.push(14),
        }
    }
}

impl Decode for MetricSource {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => MetricSource::NodeVoltage {
                net: ElementDefNetRef::decode(r)?,
                qty: VoltageQty::decode(r)?,
            },
            1 => MetricSource::PinVoltage {
                qty: VoltageQty::decode(r)?,
            },
            2 => MetricSource::PinCurrent,
            3 => MetricSource::PinConnected,
            4 => MetricSource::LineVoltage {
                end: End::decode(r)?,
                qty: VoltageQty::decode(r)?,
            },
            5 => MetricSource::LineCurrent { end: End::decode(r)? },
            6 => MetricSource::BranchCurrent {
                part: ElementDefPartRef::decode(r)?,
                terminal: u16::decode(r)?,
            },
            7 => MetricSource::CoreColumn {
                part: ElementDefPartRef::decode(r)?,
                column: u16::decode(r)?,
            },
            8 => MetricSource::Param {
                param: Id::<super::params::ParamDef>::decode(r)?,
            },
            9 => MetricSource::State {
                slot: Id::<super::params::StateSlotDef>::decode(r)?,
            },
            10 => MetricSource::ObjectCount {
                role: Role::decode(r)?,
                filter: TagFilter::decode(r)?,
            },
            11 => MetricSource::System {
                qty: SystemQty::decode(r)?,
            },
            12 => MetricSource::Derived {
                program: Id::<super::expr::ExprProgram>::decode(r)?,
                args: Vec::<Id<Metric>>::decode(r)?,
            },
            13 => MetricSource::Aggregate {
                filter: TagFilter::decode(r)?,
                metric: Id::<Metric>::decode(r)?,
                op: AggOp::decode(r)?,
            },
            14 => MetricSource::AlarmLevel,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// One quantity the renderer can show.
#[derive(Clone, Debug, PartialEq)]
pub struct Metric {
    /// Stable key.
    pub key: Key,
    /// Text key.
    pub name_key: L10nKey,
    /// Unit.
    pub unit: Id<super::UnitDef>,
    /// Decimal places.
    pub decimals: u8,
    /// Where the value comes from.
    pub source: MetricSource,
    /// Whether the metric produces scene table rows.
    pub display: bool,
}

wire_struct!(Metric {
    key: Key,
    name_key: L10nKey,
    unit: Id<super::UnitDef>,
    decimals: u8,
    source: MetricSource,
    display: bool,
});

/// Remaps metric references after the registry sorted its metrics by key.
pub(crate) fn remap_sources(source: &mut MetricSource, mapping: &[usize]) {
    match source {
        MetricSource::Derived { args, .. } => {
            for arg in args {
                if let Some(new) = mapping.get(arg.index() as usize) {
                    *arg = Id::new(*new as u32);
                }
            }
        }
        MetricSource::Aggregate { metric, .. } => {
            if let Some(new) = mapping.get(metric.index() as usize) {
                *metric = Id::new(*new as u32);
            }
        }
        _ => {}
    }
}
