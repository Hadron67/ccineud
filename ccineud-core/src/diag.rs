//! Diagnostics: stable codes, severities and the shared diagnostic record.
//!
//! One record type serves compile-time errors, edit-time errors and run-time
//! warnings, so the upper layer only needs one display path. `code` is a
//! stable enum: the UI localises by code and `message` is only a fallback.
//! New codes may be appended at the end; existing discriminants never change.

use crate::ids::{ElementId, NodeId};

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
    /// An element's declaration exceeded a capacity constant.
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
    /// A node equation row spans islands without a shared `coupling_id`.
    RowSpansIslands = 25,
    /// The island's voltage-difference graph does not connect every node.
    PotentialNotConnected = 26,
    /// A cycle of ideal voltage sources.
    IdealVoltageSourceLoop = 27,
    /// A cycle of zero-impedance edges.
    ZeroImpedanceLoop = 28,
    /// Node / element two-way index mismatch.
    IndexMismatch = 29,
    /// Block has no unknowns but is not skipped (internal invariant).
    BlockInconsistent = 30,
    /// Symbolic factorisation failed (structurally singular block).
    SymbolicSingular = 31,
    /// Numeric factorisation failed (zero pivot).
    NumericSingular = 32,

    // --- initial values and state --------------------------------------
    /// Initial value table entry does not match the netlist.
    InitialValueInvalid = 33,
    /// Initial value on a channel not declared in `channels`.
    InitialValueChannelUndeclared = 34,
    /// Edited state does not match the compiled numbering.
    StateVersionMismatch = 35,
    /// Imported state blob does not match the current netlist/config digest.
    StateDigestMismatch = 36,
    /// State blob cannot be encoded (e.g. dynamic variant without factory).
    StateEncodingUnsupported = 37,
    /// Event table is invalid (time order, missing element, capacity).
    EventTableInvalid = 38,
    /// Event dropped because its element disappeared.
    EventDropped = 39,

    // --- run-time warnings --------------------------------------------
    /// A limiter is pinned at its bound.
    LimitSaturated = 40,
    /// Interface Newton did not converge within the iteration limit.
    NewtonNotConverged = 41,
    /// Step rejected and retried with a smaller time step.
    StepRejectedRetry = 42,
    /// Numeric value went non-finite and the step was rejected.
    NonFiniteValue = 43,
    /// Reference frequency averaged over no reporting element.
    FrequencyUpdateSkipped = 44,
    /// Dynamic element needed for serialization but no factory is installed.
    DynamicFactoryMissing = 45,
    /// Waveform exceeds the point-count limit.
    WaveformTooLong = 46,
}

impl Code {
    /// Short stable identifier, for logging and tests.
    pub fn as_str(self) -> &'static str {
        use Code::*;
        match self {
            NodeVacant => "node_vacant",
            ElementVacant => "element_vacant",
            TerminalOutOfRange => "terminal_out_of_range",
            TerminalAlreadyConnected => "terminal_already_connected",
            TerminalNotConnected => "terminal_not_connected",
            NodeNotEmpty => "node_not_empty",
            TerminalCountChanged => "terminal_count_changed",
            ElementDataInvalid => "element_data_invalid",
            EditsPending => "edits_pending",
            NotCompiled => "not_compiled",
            ElementOverflow => "element_overflow",
            ParamOutOfRange => "param_out_of_range",
            ParamDimension => "param_dimension",
            ParamNonFinite => "param_non_finite",
            WaveformInvalid => "waveform_invalid",
            ComplexWaveformOnDc => "complex_waveform_on_dc",
            PwlNotIncreasing => "pwl_not_increasing",
            PlanRowMismatch => "plan_row_mismatch",
            PlanDuplicateSourceColumn => "plan_duplicate_source_column",
            ChannelPlanMismatch => "channel_plan_mismatch",
            UnusedExtraUnknown => "unused_extra_unknown",
            PlanInvalidCurrent => "plan_invalid_current",
            PlanSlotOutOfRange => "plan_slot_out_of_range",
            MeasureWithoutInterface => "measure_without_interface",
            MeasureInvalid => "measure_invalid",
            RowSpansIslands => "row_spans_islands",
            PotentialNotConnected => "potential_not_connected",
            IdealVoltageSourceLoop => "ideal_voltage_source_loop",
            ZeroImpedanceLoop => "zero_impedance_loop",
            IndexMismatch => "index_mismatch",
            BlockInconsistent => "block_inconsistent",
            SymbolicSingular => "symbolic_singular",
            NumericSingular => "numeric_singular",
            InitialValueInvalid => "initial_value_invalid",
            InitialValueChannelUndeclared => "initial_value_channel_undeclared",
            StateVersionMismatch => "state_version_mismatch",
            StateDigestMismatch => "state_digest_mismatch",
            StateEncodingUnsupported => "state_encoding_unsupported",
            EventTableInvalid => "event_table_invalid",
            EventDropped => "event_dropped",
            LimitSaturated => "limit_saturated",
            NewtonNotConverged => "newton_not_converged",
            StepRejectedRetry => "step_rejected_retry",
            NonFiniteValue => "non_finite_value",
            FrequencyUpdateSkipped => "frequency_update_skipped",
            DynamicFactoryMissing => "dynamic_factory_missing",
            WaveformTooLong => "waveform_too_long",
        }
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
    pub nodes: Vec<NodeId>,
    /// Elements to highlight.
    pub elements: Vec<ElementId>,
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
    pub fn with_node(mut self, node: NodeId) -> Diagnostic {
        self.nodes.push(node);
        self
    }

    /// Adds an element to highlight.
    pub fn with_element(mut self, element: ElementId) -> Diagnostic {
        self.elements.push(element);
        self
    }

    /// Adds several elements to highlight.
    pub fn with_elements(mut self, elements: impl IntoIterator<Item = ElementId>) -> Diagnostic {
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
