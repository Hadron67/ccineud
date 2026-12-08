//! Diagnostics: stable codes, severities and the shared diagnostic record.
//!
//! One record type serves compile-time errors, edit-time errors and run-time
//! warnings, so the upper layer only needs one display path. `code` is a
//! stable enum: the UI localises by code and `message` is only a fallback.
//! New codes may be appended at the end; existing discriminants never change.

use crate::model::{Element, Node};
use ccineud_util::id::Id;

/// Severity of a diagnostic.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Severity {
    /// Blocks loading or committing edits.
    Error = 0,
    /// Does not block; e.g. a limiter saturating.
    Warning = 1,
    /// Informational note.
    Info = 2,
}

/// Stable diagnostic / warning code.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum Code {
    // --- handles and editing -------------------------------------------
    /// Node handle refers to an out-of-range or vacant slot.
    NodeVacant = 0,
    /// Element handle refers to an out-of-range or vacant slot.
    ElementVacant = 1,
    /// Terminal index out of range for the element.
    TerminalOutOfRange = 2,
    /// `connect` on an already connected terminal.
    TerminalAlreadyConnected = 3,
    /// `disconnect` on an unconnected terminal / node mismatch.
    TerminalNotConnected = 4,
    /// `remove_node` on a node that still carries terminals.
    NodeNotEmpty = 5,
    /// `modify_element` tried to change the terminal count.
    TerminalCountChanged = 6,
    /// Element data replaced by data whose declaration cannot be built.
    ElementDataInvalid = 7,
    /// Edits are pending; the call requires a `finish_edits`.
    EditsPending = 8,
    /// The operation requires a compiled world.
    NotCompiled = 9,

    // --- declarations and plans ---------------------------------------
    /// An element's declaration is structurally invalid (bad dimensions or
    /// parameter values that cannot be expanded).
    ElementOverflow = 10,
    /// Parameter outside the declared bounds.
    ParamOutOfRange = 11,
    /// Parameter matrix has the wrong dimensions.
    ParamDimension = 12,
    /// Non-finite parameter or waveform value.
    ParamNonFinite = 13,
    /// Empty waveform table or a malformed waveform.
    WaveformInvalid = 14,
    /// `Complex` waveform declared on the DC channel.
    ComplexWaveformOnDc = 15,
    /// PWL breakpoints are not strictly increasing.
    PwlNotIncreasing = 16,
    /// Plan rows do not match currents + extra unknowns.
    PlanRowMismatch = 17,
    /// More than one source column on one equation row.
    PlanDuplicateSourceColumn = 18,
    /// Two channels' plans are not structurally identical.
    ChannelPlanMismatch = 19,
    /// An extra unknown never appears in the element's equations.
    UnusedExtraUnknown = 20,
    /// Plan references a terminal current that does not exist (return terminal).
    PlanInvalidCurrent = 21,
    /// Plan references an out-of-range interface unknown / measurement / column.
    PlanSlotOutOfRange = 22,
    /// Measurement or frequency report declared by an element without interface.
    MeasureWithoutInterface = 23,
    /// A measure target or measured channel does not exist.
    MeasureInvalid = 24,

    // --- topology and structure ---------------------------------------
    /// The island's voltage-difference graph does not connect every node.
    PotentialNotConnected = 25,
    /// A cycle of ideal voltage sources.
    IdealVoltageSourceLoop = 26,
    /// A cycle of zero-impedance edges.
    ZeroImpedanceLoop = 27,
    /// Node / element two-way index mismatch.
    IndexMismatch = 28,
    /// Block has no unknowns but is not skipped (internal invariant).
    BlockInconsistent = 29,
    /// Symbolic factorisation failed (structurally singular block).
    SymbolicSingular = 30,
    /// Numeric factorisation failed (zero pivot).
    NumericSingular = 31,

    // --- initial values and state --------------------------------------
    /// Initial value table entry does not match the netlist.
    InitialValueInvalid = 32,
    /// Initial value on a channel not declared in `channels`.
    InitialValueChannelUndeclared = 33,
    /// Edited state does not match the compiled numbering.
    StateVersionMismatch = 34,
    /// Archived state does not match the current netlist/config digest.
    ///
    /// The core does not produce this code any more; upper-layer archive code
    /// may use it.
    StateDigestMismatch = 35,
    /// A value cannot be encoded (e.g. a dynamic element variant).
    StateEncodingUnsupported = 36,
    /// Reserved: the core no longer has an event table.
    EventTableInvalid = 37,
    /// Reserved: the core no longer has an event table.
    EventDropped = 38,

    // --- run-time warnings --------------------------------------------
    /// A limiter is pinned at its bound.
    LimitSaturated = 39,
    /// Interface Newton did not converge within the iteration limit.
    NewtonNotConverged = 40,
    /// Step rejected and retried with a smaller time step.
    StepRejectedRetry = 41,
    /// Numeric value went non-finite and the step was rejected.
    NonFiniteValue = 42,
    /// Reference frequency averaged over no reporting element.
    FrequencyUpdateSkipped = 43,
    /// Dynamic element needed for serialization but no factory is installed.
    DynamicFactoryMissing = 44,
    /// Waveform exceeds the point-count limit.
    ///
    /// Kept as a stable code; no capacity limit produces it any more.
    WaveformTooLong = 45,
    /// An element's evaluation does not match its declaration (source or
    /// residual length, local Jacobian dimensions).
    ElementContractViolation = 46,
    /// `Circuit::set_config` tried to change a construction-time field.
    ConfigImmutable = 47,
    /// A byte codec failed: I/O error, truncation or malformed bytes.
    MalformedState = 48,
}

impl Code {
    /// Short stable identifier, for logging and tests.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NodeVacant => "node_vacant",
            Self::ElementVacant => "element_vacant",
            Self::TerminalOutOfRange => "terminal_out_of_range",
            Self::TerminalAlreadyConnected => "terminal_already_connected",
            Self::TerminalNotConnected => "terminal_not_connected",
            Self::NodeNotEmpty => "node_not_empty",
            Self::TerminalCountChanged => "terminal_count_changed",
            Self::ElementDataInvalid => "element_data_invalid",
            Self::EditsPending => "edits_pending",
            Self::NotCompiled => "not_compiled",
            Self::ElementOverflow => "element_overflow",
            Self::ParamOutOfRange => "param_out_of_range",
            Self::ParamDimension => "param_dimension",
            Self::ParamNonFinite => "param_non_finite",
            Self::WaveformInvalid => "waveform_invalid",
            Self::ComplexWaveformOnDc => "complex_waveform_on_dc",
            Self::PwlNotIncreasing => "pwl_not_increasing",
            Self::PlanRowMismatch => "plan_row_mismatch",
            Self::PlanDuplicateSourceColumn => "plan_duplicate_source_column",
            Self::ChannelPlanMismatch => "channel_plan_mismatch",
            Self::UnusedExtraUnknown => "unused_extra_unknown",
            Self::PlanInvalidCurrent => "plan_invalid_current",
            Self::PlanSlotOutOfRange => "plan_slot_out_of_range",
            Self::MeasureWithoutInterface => "measure_without_interface",
            Self::MeasureInvalid => "measure_invalid",
            Self::PotentialNotConnected => "potential_not_connected",
            Self::IdealVoltageSourceLoop => "ideal_voltage_source_loop",
            Self::ZeroImpedanceLoop => "zero_impedance_loop",
            Self::IndexMismatch => "index_mismatch",
            Self::BlockInconsistent => "block_inconsistent",
            Self::SymbolicSingular => "symbolic_singular",
            Self::NumericSingular => "numeric_singular",
            Self::InitialValueInvalid => "initial_value_invalid",
            Self::InitialValueChannelUndeclared => "initial_value_channel_undeclared",
            Self::StateVersionMismatch => "state_version_mismatch",
            Self::StateDigestMismatch => "state_digest_mismatch",
            Self::StateEncodingUnsupported => "state_encoding_unsupported",
            Self::EventTableInvalid => "event_table_invalid",
            Self::EventDropped => "event_dropped",
            Self::LimitSaturated => "limit_saturated",
            Self::NewtonNotConverged => "newton_not_converged",
            Self::StepRejectedRetry => "step_rejected_retry",
            Self::NonFiniteValue => "non_finite_value",
            Self::FrequencyUpdateSkipped => "frequency_update_skipped",
            Self::DynamicFactoryMissing => "dynamic_factory_missing",
            Self::WaveformTooLong => "waveform_too_long",
            Self::ElementContractViolation => "element_contract_violation",
            Self::ConfigImmutable => "config_immutable",
            Self::MalformedState => "malformed_state",
        }
    }
}

impl Code {
    /// Numeric discriminant, used by the deterministic diagnostic encoding.
    ///
    /// The discriminants are stable: new variants are only appended.
    pub fn as_u16(self) -> u16 {
        self as u16
    }

    /// Inverse of [`Code::as_u16`]; `None` for a discriminant this build does
    /// not know (a forward-versioned codec).
    pub fn from_u16(value: u16) -> Option<Code> {
        Some(match value {
            0 => Code::NodeVacant,
            1 => Code::ElementVacant,
            2 => Code::TerminalOutOfRange,
            3 => Code::TerminalAlreadyConnected,
            4 => Code::TerminalNotConnected,
            5 => Code::NodeNotEmpty,
            6 => Code::TerminalCountChanged,
            7 => Code::ElementDataInvalid,
            8 => Code::EditsPending,
            9 => Code::NotCompiled,
            10 => Code::ElementOverflow,
            11 => Code::ParamOutOfRange,
            12 => Code::ParamDimension,
            13 => Code::ParamNonFinite,
            14 => Code::WaveformInvalid,
            15 => Code::ComplexWaveformOnDc,
            16 => Code::PwlNotIncreasing,
            17 => Code::PlanRowMismatch,
            18 => Code::PlanDuplicateSourceColumn,
            19 => Code::ChannelPlanMismatch,
            20 => Code::UnusedExtraUnknown,
            21 => Code::PlanInvalidCurrent,
            22 => Code::PlanSlotOutOfRange,
            23 => Code::MeasureWithoutInterface,
            24 => Code::MeasureInvalid,
            25 => Code::PotentialNotConnected,
            26 => Code::IdealVoltageSourceLoop,
            27 => Code::ZeroImpedanceLoop,
            28 => Code::IndexMismatch,
            29 => Code::BlockInconsistent,
            30 => Code::SymbolicSingular,
            31 => Code::NumericSingular,
            32 => Code::InitialValueInvalid,
            33 => Code::InitialValueChannelUndeclared,
            34 => Code::StateVersionMismatch,
            35 => Code::StateDigestMismatch,
            36 => Code::StateEncodingUnsupported,
            37 => Code::EventTableInvalid,
            38 => Code::EventDropped,
            39 => Code::LimitSaturated,
            40 => Code::NewtonNotConverged,
            41 => Code::StepRejectedRetry,
            42 => Code::NonFiniteValue,
            43 => Code::FrequencyUpdateSkipped,
            44 => Code::DynamicFactoryMissing,
            45 => Code::WaveformTooLong,
            46 => Code::ElementContractViolation,
            47 => Code::ConfigImmutable,
            48 => Code::MalformedState,
            _ => return None,
        })
    }
}

/// One diagnostic record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Error / warning / info.
    pub severity: Severity,
    /// Stable code.
    pub code: Code,
    /// Nodes to highlight.
    pub nodes: Vec<Id<Node>>,
    /// Elements to highlight.
    pub elements: Vec<Id<Element>>,
    /// Fallback message; the UI localises by `code`.
    pub message: String,
}

impl Diagnostic {
    /// Builds an empty diagnostic with the given severity and code.
    pub fn new(severity: Severity, code: Code) -> Diagnostic {
        Diagnostic {
            severity,
            code,
            nodes: Vec::new(),
            elements: Vec::new(),
            message: String::new(),
        }
    }

    /// Error diagnostic.
    pub fn error(code: Code) -> Diagnostic {
        Diagnostic::new(Severity::Error, code)
    }

    /// Warning diagnostic.
    pub fn warning(code: Code) -> Diagnostic {
        Diagnostic::new(Severity::Warning, code)
    }

    /// Info diagnostic.
    pub fn info(code: Code) -> Diagnostic {
        Diagnostic::new(Severity::Info, code)
    }

    /// Adds a node to highlight.
    pub fn with_node(mut self, node: Id<Node>) -> Diagnostic {
        self.nodes.push(node);
        self
    }

    /// Adds an element to highlight.
    pub fn with_element(mut self, element: Id<Element>) -> Diagnostic {
        self.elements.push(element);
        self
    }

    /// Adds several elements to highlight.
    pub fn with_elements(mut self, elements: impl IntoIterator<Item = Id<Element>>) -> Diagnostic {
        self.elements.extend(elements);
        self
    }

    /// Sets the fallback message.
    pub fn with_message(mut self, message: impl Into<String>) -> Diagnostic {
        self.message = message.into();
        self
    }

    /// Whether this diagnostic blocks loading or committing.
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

/// A list of diagnostics.
pub type Diagnostics = Vec<Diagnostic>;

/// Returns `Err` with one error diagnostic carrying `code`.
pub fn err(code: Code) -> Result<(), Diagnostics> {
    Err(vec![Diagnostic::error(code)])
}

/// Whether a diagnostic list contains an error.
pub fn has_error(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(Diagnostic::is_error)
}

#[cfg(test)]
mod tests {
    use super::{Code, Severity};

    #[test]
    fn code_discriminants_round_trip() {
        // The codec encodes codes by discriminant, so the forward and inverse
        // conversions must agree and the discriminants must stay stable.
        for value in 0..=48u16 {
            let code = Code::from_u16(value).unwrap_or_else(|| panic!("code {value} missing"));
            assert_eq!(code.as_u16(), value);
            assert!(!code.as_str().is_empty());
        }
        assert_eq!(Code::from_u16(49), None);
        assert_eq!(Code::ElementContractViolation.as_u16(), 46);
        assert_eq!(Code::ConfigImmutable.as_u16(), 47);
        assert_eq!(Code::MalformedState.as_u16(), 48);
        assert_eq!(Severity::Warning as u8, 1);
    }
}
