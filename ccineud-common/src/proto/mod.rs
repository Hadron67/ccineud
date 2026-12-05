//! Wire protocol shared by `ccineud-main` and `ccineud-render`.
//!
//! This module holds messages, wire-format world objects, the stable error
//! codes and the frame codec. It contains no game logic: `ccineud-main`
//! translates messages into its own types and back.
//!
//! Framing (`doc/ccineud-main.md`「编码与分帧」): `u32 len | u16 kind | u16
//! flags | u32 seq | payload`, little-endian, no alignment padding. A message
//! is never split.

use ccineud_util::Id;

use crate::codec::{Decode, DecodeError, DecodeErrorKind, Encode, Reader};
use crate::registry::{
    ChunkKey, ChunkTerrain, ConductorType, DiagramPos, Dims, ElementDef, ExprProgram, GeoPos,
    GeoPos3, GroupId, MapSpec, Metric, ParamSet, RegistryView, StateSet, TileCell, TileRect,
};
use crate::wire_struct;

/// Wire protocol version; exchanged in `Ready`/`Welcome`.
pub const PROTO: u16 = 2;

/// A document's open-instance id. Never reused within one instance.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocId(pub u64);

impl Encode for DocId {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for DocId {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(DocId(u64::decode(r)?))
    }
}

/// A persisted file id. Never reused within one instance.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub u64);

impl Encode for FileId {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for FileId {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(FileId(u64::decode(r)?))
    }
}

/// A cross-crate object id. Process-wide monotonic, never reused, never saved.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjId(pub u64);

impl Encode for ObjId {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for ObjId {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(ObjId(u64::decode(r)?))
    }
}

/// Object kinds that cross the protocol.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ObjKind {
    /// Element.
    Element,
    /// Line.
    Line,
    /// Prop.
    Prop,
    /// Pin.
    Pin,
    /// Display bundle.
    Bundle,
}

impl Encode for ObjKind {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            ObjKind::Element => 0,
            ObjKind::Line => 1,
            ObjKind::Prop => 2,
            ObjKind::Pin => 3,
            ObjKind::Bundle => 4,
        });
    }
}

impl Decode for ObjKind {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => ObjKind::Element,
            1 => ObjKind::Line,
            2 => ObjKind::Prop,
            3 => ObjKind::Pin,
            4 => ObjKind::Bundle,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A typed object reference.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ObjRef {
    /// Kind.
    pub kind: ObjKind,
    /// Object id.
    pub obj: ObjId,
}

wire_struct!(ObjRef { kind: ObjKind, obj: ObjId });

/// Kind of a file.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// A game save.
    Save,
    /// A scene-editor map (first version: listed but not openable).
    Map,
}

impl FileKind {
    /// File extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            FileKind::Save => "ccsave",
            FileKind::Map => "ccmap",
        }
    }
}

impl Encode for FileKind {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            FileKind::Save => 0,
            FileKind::Map => 1,
        });
    }
}

impl Decode for FileKind {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => FileKind::Save,
            1 => FileKind::Map,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Which editor a document belongs to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EditorKind {
    /// The game editor.
    Game,
    /// The scene editor (not implemented in the first version).
    Scene,
}

impl Encode for EditorKind {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            EditorKind::Game => 0,
            EditorKind::Scene => 1,
        });
    }
}

impl Decode for EditorKind {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => EditorKind::Game,
            1 => EditorKind::Scene,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Document state.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DocState {
    /// Being constructed.
    Loading,
    /// Running.
    Running,
    /// Paused.
    Paused,
    /// The solver failed.
    Failed,
    /// The last commit was rejected.
    CoreInvalid,
}

impl Encode for DocState {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            DocState::Loading => 0,
            DocState::Running => 1,
            DocState::Paused => 2,
            DocState::Failed => 3,
            DocState::CoreInvalid => 4,
        });
    }
}

impl Decode for DocState {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => DocState::Loading,
            1 => DocState::Running,
            2 => DocState::Paused,
            3 => DocState::Failed,
            4 => DocState::CoreInvalid,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A startup validation rule id (`1..=11`), defined in the main document.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RuleId(pub u8);

impl Encode for RuleId {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for RuleId {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(RuleId(u8::decode(r)?))
    }
}

/// A stable error code. `0` means success.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ErrorCode(pub u16);

impl ErrorCode {
    /// Success.
    pub const OK: ErrorCode = ErrorCode(0);
    /// Unknown object id.
    pub const UNKNOWN_OBJECT: ErrorCode = ErrorCode(0x1000);
    /// Object kind mismatch.
    pub const OBJ_KIND_MISMATCH: ErrorCode = ErrorCode(0x1001);
    /// Command does not match the object role.
    pub const ROLE_MISMATCH: ErrorCode = ErrorCode(0x1002);
    /// Unknown element definition.
    pub const UNKNOWN_ELEMENT_DEF: ErrorCode = ErrorCode(0x1003);
    /// Unknown preset index.
    pub const UNKNOWN_PRESET: ErrorCode = ErrorCode(0x1004);
    /// Unknown conductor type.
    pub const UNKNOWN_CONDUCTOR: ErrorCode = ErrorCode(0x1005);
    /// Unknown tile type.
    pub const UNKNOWN_TILE: ErrorCode = ErrorCode(0x1006);
    /// Unknown metric.
    pub const UNKNOWN_METRIC: ErrorCode = ErrorCode(0x1007);
    /// Unknown scene preset.
    pub const UNKNOWN_MAP_PRESET: ErrorCode = ErrorCode(0x1008);
    /// Unsupported field for this command.
    pub const FIELD_NOT_SUPPORTED: ErrorCode = ErrorCode(0x1009);
    /// Clipboard is empty.
    pub const CLIPBOARD_EMPTY: ErrorCode = ErrorCode(0x100A);
    /// Object id space exhausted.
    pub const ID_EXHAUSTED: ErrorCode = ErrorCode(0x100C);
    /// Invalid object name.
    pub const NAME_INVALID: ErrorCode = ErrorCode(0x100D);
    /// Parameter count mismatch.
    pub const PARAM_COUNT: ErrorCode = ErrorCode(0x1020);
    /// Parameter type mismatch.
    pub const PARAM_TYPE: ErrorCode = ErrorCode(0x1021);
    /// Parameter out of range.
    pub const PARAM_RANGE: ErrorCode = ErrorCode(0x1022);
    /// Parameter violates the step.
    pub const PARAM_STEP: ErrorCode = ErrorCode(0x1023);
    /// Parameter is not finite.
    pub const PARAM_NOT_FINITE: ErrorCode = ErrorCode(0x1024);
    /// Parameter value invalid.
    pub const PARAM_VALUE_INVALID: ErrorCode = ErrorCode(0x1025);
    /// Dimension vector invalid.
    pub const DIMS_INVALID: ErrorCode = ErrorCode(0x1026);
    /// State slot out of range.
    pub const STATE_SLOT_OUT_OF_RANGE: ErrorCode = ErrorCode(0x1027);
    /// State type mismatch.
    pub const STATE_TYPE_MISMATCH: ErrorCode = ErrorCode(0x1028);
    /// State value out of range.
    pub const STATE_OUT_OF_RANGE: ErrorCode = ErrorCode(0x1029);
    /// Tile placement gate denied the placement.
    pub const TILE_DENIED: ErrorCode = ErrorCode(0x1040);
    /// Footprint overlaps another object.
    pub const FOOTPRINT_OVERLAP: ErrorCode = ErrorCode(0x1041);
    /// Footprint width or height is not positive.
    pub const FOOTPRINT_INVALID: ErrorCode = ErrorCode(0x1042);
    /// Coordinate out of range.
    pub const COORDINATE_OUT_OF_RANGE: ErrorCode = ErrorCode(0x1043);
    /// A required placement is missing.
    pub const PLACEMENT_MISSING: ErrorCode = ErrorCode(0x1044);
    /// A placement is forbidden for this definition.
    pub const PLACEMENT_FORBIDDEN: ErrorCode = ErrorCode(0x1045);
    /// Invalid rotation.
    pub const ROTATION_INVALID: ErrorCode = ErrorCode(0x1046);
    /// Map edit index out of range.
    pub const MAP_EDIT_INDEX_OUT_OF_RANGE: ErrorCode = ErrorCode(0x1047);
    /// Both line ends belong to the same element.
    pub const LINE_SAME_ELEMENT: ErrorCode = ErrorCode(0x1060);
    /// Both line ends are the same pin.
    pub const LINE_SAME_PIN: ErrorCode = ErrorCode(0x1061);
    /// The line definition is not a line.
    pub const BAD_LINE_DEF: ErrorCode = ErrorCode(0x1062);
    /// Bad overhead-line anchor reference.
    pub const BAD_ROUTE_PORT: ErrorCode = ErrorCode(0x1063);
    /// A tower appears twice on one line.
    pub const DUPLICATE_TOWER: ErrorCode = ErrorCode(0x1064);
    /// Tap on a network that is not declared tap-capable.
    pub const TAP_NOT_DECLARED: ErrorCode = ErrorCode(0x1065);
    /// Tap net index out of range.
    pub const TAP_NET_OUT_OF_RANGE: ErrorCode = ErrorCode(0x1066);
    /// Message sent before the handshake completed.
    pub const NOT_READY: ErrorCode = ErrorCode(0x1200);
    /// Document transition not allowed.
    pub const INVALID_TRANSITION: ErrorCode = ErrorCode(0x1201);
    /// Document is not loaded.
    pub const NOT_LOADED: ErrorCode = ErrorCode(0x1202);
    /// Unknown or closed document.
    pub const UNKNOWN_DOC: ErrorCode = ErrorCode(0x1203);
    /// Malformed request.
    pub const BAD_REQUEST: ErrorCode = ErrorCode(0x1204);
    /// Invalid new-file parameters.
    pub const INVALID_NEW_FILE_PARAM: ErrorCode = ErrorCode(0x1205);
    /// Documents are open.
    pub const DOCUMENTS_OPEN: ErrorCode = ErrorCode(0x1206);
    /// Unsaved documents block quitting.
    pub const DIRTY_DOCUMENTS: ErrorCode = ErrorCode(0x1207);
    /// The document already has an in-flight write.
    pub const DOC_BUSY: ErrorCode = ErrorCode(0x1208);
    /// The scene editor is unavailable.
    pub const EDITOR_UNAVAILABLE: ErrorCode = ErrorCode(0x1209);
    /// Unsupported file kind.
    pub const UNSUPPORTED_FILE_KIND: ErrorCode = ErrorCode(0x120A);
    /// Edits are pending in the core.
    pub const EDITS_PENDING: ErrorCode = ErrorCode(0x1280);
    /// Corrupt save.
    pub const SAVE_CORRUPT: ErrorCode = ErrorCode(0x1281);
    /// Save schema/content mismatch.
    pub const SAVE_INCOMPATIBLE: ErrorCode = ErrorCode(0x1282);
    /// Binding table invalid.
    pub const BINDING_INVALID: ErrorCode = ErrorCode(0x1283);
    /// Core restore failed.
    pub const CORE_RESTORE_FAILED: ErrorCode = ErrorCode(0x1284);
    /// File not found.
    pub const FILE_NOT_FOUND: ErrorCode = ErrorCode(0x1285);
    /// Storage quota exceeded.
    pub const STORAGE_QUOTA: ErrorCode = ErrorCode(0x1286);
    /// Storage unavailable.
    pub const STORAGE_UNAVAILABLE: ErrorCode = ErrorCode(0x1287);
    /// Storage I/O failure.
    pub const STORAGE_IO: ErrorCode = ErrorCode(0x1288);
    /// Invalid storage key.
    pub const STORAGE_INVALID_KEY: ErrorCode = ErrorCode(0x1289);
    /// Invalid file name.
    pub const FILE_NAME_INVALID: ErrorCode = ErrorCode(0x128A);
    /// File name already taken.
    pub const FILE_NAME_TAKEN: ErrorCode = ErrorCode(0x128B);
    /// Untitled document.
    pub const UNTITLED_DOCUMENT: ErrorCode = ErrorCode(0x128C);
    /// File kind does not match the magic.
    pub const SAVE_KIND_MISMATCH: ErrorCode = ErrorCode(0x128D);
    /// The solver failed.
    pub const SOLVER_FAILED: ErrorCode = ErrorCode(0x12A0);
    /// `finish_edits` was rejected.
    pub const CORE_INVALID: ErrorCode = ErrorCode(0x12A1);
    /// Content validation failed.
    pub const CONTENT_INVALID: ErrorCode = ErrorCode(0x2000);
    /// Protocol version mismatch.
    pub const PROTOCOL_VERSION_MISMATCH: ErrorCode = ErrorCode(0x2001);
    /// Registry schema mismatch.
    pub const SCHEMA_MISMATCH: ErrorCode = ErrorCode(0x2002);

    /// The stable text key, e.g. `err.unknown_object`.
    pub fn text_key(self) -> &'static str {
        match self.0 {
            0x1000 => "err.unknown_object",
            0x1001 => "err.obj_kind_mismatch",
            0x1002 => "err.role_mismatch",
            0x1003 => "err.unknown_element_def",
            0x1004 => "err.unknown_preset",
            0x1005 => "err.unknown_conductor",
            0x1006 => "err.unknown_tile",
            0x1007 => "err.unknown_metric",
            0x1008 => "err.unknown_map_preset",
            0x1009 => "err.field_not_supported",
            0x100A => "err.clipboard_empty",
            0x100C => "err.id_exhausted",
            0x100D => "err.name_invalid",
            0x1020 => "err.param_count",
            0x1021 => "err.param_type",
            0x1022 => "err.param_range",
            0x1023 => "err.param_step",
            0x1024 => "err.param_not_finite",
            0x1025 => "err.param_value_invalid",
            0x1026 => "err.dims_invalid",
            0x1027 => "err.state_slot_out_of_range",
            0x1028 => "err.state_type_mismatch",
            0x1029 => "err.state_out_of_range",
            0x1040 => "err.tile_denied",
            0x1041 => "err.footprint_overlap",
            0x1042 => "err.footprint_invalid",
            0x1043 => "err.coordinate_out_of_range",
            0x1044 => "err.placement_missing",
            0x1045 => "err.placement_forbidden",
            0x1046 => "err.rotation_invalid",
            0x1047 => "err.map_edit_index_out_of_range",
            0x1060 => "err.line_same_element",
            0x1061 => "err.line_same_pin",
            0x1062 => "err.bad_line_def",
            0x1063 => "err.bad_route_port",
            0x1064 => "err.duplicate_tower",
            0x1065 => "err.tap_not_declared",
            0x1066 => "err.tap_net_out_of_range",
            0x1200 => "err.not_ready",
            0x1201 => "err.invalid_transition",
            0x1202 => "err.not_loaded",
            0x1203 => "err.unknown_doc",
            0x1204 => "err.bad_request",
            0x1205 => "err.invalid_new_file_param",
            0x1206 => "err.documents_open",
            0x1207 => "err.dirty_documents",
            0x1208 => "err.doc_busy",
            0x1209 => "err.editor_unavailable",
            0x120A => "err.unsupported_file_kind",
            0x1280 => "err.edits_pending",
            0x1281 => "err.save_corrupt",
            0x1282 => "err.save_incompatible",
            0x1283 => "err.binding_invalid",
            0x1284 => "err.core_restore_failed",
            0x1285 => "err.file_not_found",
            0x1286 => "err.storage_quota",
            0x1287 => "err.storage_unavailable",
            0x1288 => "err.storage_io",
            0x1289 => "err.storage_invalid_key",
            0x128A => "err.file_name_invalid",
            0x128B => "err.file_name_taken",
            0x128C => "err.untitled_document",
            0x128D => "err.save_kind_mismatch",
            0x12A0 => "err.solver_failed",
            0x12A1 => "err.core_invalid",
            0x2000 => "err.content_invalid",
            0x2001 => "err.protocol_version_mismatch",
            0x2002 => "err.schema_mismatch",
            _ => "err.ok",
        }
    }
}

impl Encode for ErrorCode {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for ErrorCode {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(ErrorCode(u16::decode(r)?))
    }
}

/// Severity of a diagnostic.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Severity {
    /// Informational.
    Info,
    /// Warning.
    Warning,
    /// Error.
    Error,
}

impl Encode for Severity {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            Severity::Info => 0,
            Severity::Warning => 1,
            Severity::Error => 2,
        });
    }
}

impl Decode for Severity {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => Severity::Info,
            1 => Severity::Warning,
            2 => Severity::Error,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A scene table subject: a system row or an object.
#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    /// The system row.
    System,
    /// An element.
    Element(ObjId),
    /// A pin.
    Pin(ObjId),
    /// A line.
    Line(ObjId),
}

impl Encode for Subject {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Subject::System => out.push(0),
            Subject::Element(id) => {
                out.push(1);
                id.encode(out);
            }
            Subject::Pin(id) => {
                out.push(2);
                id.encode(out);
            }
            Subject::Line(id) => {
                out.push(3);
                id.encode(out);
            }
        }
    }
}

impl Decode for Subject {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => Subject::System,
            1 => Subject::Element(ObjId::decode(r)?),
            2 => Subject::Pin(ObjId::decode(r)?),
            3 => Subject::Line(ObjId::decode(r)?),
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// One display-table row.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneRow {
    /// Subject.
    pub subject: Subject,
    /// Metric.
    pub metric: Id<Metric>,
    /// Index inside the subject's metric group.
    pub idx: u16,
}

wire_struct!(SceneRow {
    subject: Subject,
    metric: Id<Metric>,
    idx: u16,
});

/// The display table sent to the renderer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneTable {
    /// Structure version of the table.
    pub version: u64,
    /// World model version it was built for.
    pub world_version: u64,
    /// Rows.
    pub rows: Vec<SceneRow>,
}

wire_struct!(SceneTable {
    version: u64,
    world_version: u64,
    rows: Vec<SceneRow>,
});

/// A map anchor reference of a pin.
#[derive(Clone, Debug, PartialEq)]
pub enum PortRefWire {
    /// Fixed port index.
    Port(u16),
    /// Tap on an internal network.
    TapNet(u16),
}

impl Encode for PortRefWire {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            PortRefWire::Port(index) => {
                out.push(0);
                index.encode(out);
            }
            PortRefWire::TapNet(index) => {
                out.push(1);
                index.encode(out);
            }
        }
    }
}

impl Decode for PortRefWire {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => PortRefWire::Port(u16::decode(r)?),
            1 => PortRefWire::TapNet(u16::decode(r)?),
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A resolved overhead-line anchor.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RoutePortWire {
    /// Planar offset from the footprint center (already rotated).
    pub pos: GeoPos,
    /// Height above ground.
    pub height: f32,
}

wire_struct!(RoutePortWire { pos: GeoPos, height: f32 });

/// A route node of a line.
#[derive(Clone, Debug, PartialEq)]
pub enum RouteNodeWire {
    /// A waypoint.
    Waypoint(GeoPos),
    /// A tower anchor.
    Tower {
        /// Tower object.
        tower: ObjId,
        /// Anchor index on the tower.
        route_port: u32,
    },
}

impl Encode for RouteNodeWire {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            RouteNodeWire::Waypoint(pos) => {
                out.push(0);
                pos.encode(out);
            }
            RouteNodeWire::Tower { tower, route_port } => {
                out.push(1);
                tower.encode(out);
                route_port.encode(out);
            }
        }
    }
}

impl Decode for RouteNodeWire {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => RouteNodeWire::Waypoint(GeoPos::decode(r)?),
            1 => RouteNodeWire::Tower {
                tower: ObjId::decode(r)?,
                route_port: u32::decode(r)?,
            },
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Wire form of an element.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementWire {
    /// Object id.
    pub obj: ObjId,
    /// Element definition.
    pub def: Id<ElementDef>,
    /// Preset index.
    pub preset: u16,
    /// Player-given name.
    pub name: String,
    /// Dimensions.
    pub dims: Dims,
    /// Diagram placement.
    pub diagram: Option<(DiagramPos, u8)>,
    /// Map placement.
    pub map: (TileRect, u8),
    /// Parameters.
    pub params: ParamSet,
    /// States.
    pub states: StateSet,
    /// Fixed-port pins.
    pub ports: Vec<ObjId>,
    /// Tap pins.
    pub taps: Vec<ObjId>,
    /// Resolved route anchors.
    pub route_ports: Vec<RoutePortWire>,
    /// Single-line group.
    pub group: Option<GroupId>,
    /// Display bundle.
    pub bundle: Option<ObjId>,
}

wire_struct!(ElementWire {
    obj: ObjId,
    def: Id<ElementDef>,
    preset: u16,
    name: String,
    dims: Dims,
    diagram: Option<(DiagramPos, u8)>,
    map: (TileRect, u8),
    params: ParamSet,
    states: StateSet,
    ports: Vec<ObjId>,
    taps: Vec<ObjId>,
    route_ports: Vec<RoutePortWire>,
    group: Option<GroupId>,
    bundle: Option<ObjId>,
});

/// Wire form of a line.
#[derive(Clone, Debug, PartialEq)]
pub struct LineWire {
    /// Object id.
    pub obj: ObjId,
    /// Line definition.
    pub def: Id<ElementDef>,
    /// Player-given name.
    pub name: String,
    /// First pin.
    pub a: ObjId,
    /// Second pin.
    pub b: ObjId,
    /// Conductor type.
    pub conductor: ConductorType,
    /// Route.
    pub route: Vec<RouteNodeWire>,
    /// Advanced parameters.
    pub params: ParamSet,
    /// Display bundle.
    pub bundle: Option<ObjId>,
    /// Derived length in kilometers.
    pub length_km: f32,
}

wire_struct!(LineWire {
    obj: ObjId,
    def: Id<ElementDef>,
    name: String,
    a: ObjId,
    b: ObjId,
    conductor: ConductorType,
    route: Vec<RouteNodeWire>,
    params: ParamSet,
    bundle: Option<ObjId>,
    length_km: f32,
});

/// Wire form of a prop.
#[derive(Clone, Debug, PartialEq)]
pub struct PropWire {
    /// Object id.
    pub obj: ObjId,
    /// Definition.
    pub def: Id<ElementDef>,
    /// Player-given name.
    pub name: String,
    /// Map placement.
    pub map: (TileRect, u8),
    /// Parameters.
    pub params: ParamSet,
}

wire_struct!(PropWire {
    obj: ObjId,
    def: Id<ElementDef>,
    name: String,
    map: (TileRect, u8),
    params: ParamSet,
});

/// Wire form of a pin.
#[derive(Clone, Debug, PartialEq)]
pub struct PinWire {
    /// Object id.
    pub obj: ObjId,
    /// Owning element.
    pub owner: ObjId,
    /// Port or tap.
    pub at: PortRefWire,
    /// Diagram position.
    pub frame: DiagramPos,
    /// Map anchor.
    pub map: Option<GeoPos3>,
    /// Label.
    pub label: String,
}

wire_struct!(PinWire {
    obj: ObjId,
    owner: ObjId,
    at: PortRefWire,
    frame: DiagramPos,
    map: Option<GeoPos3>,
    label: String,
});

/// Wire form of a display bundle.
#[derive(Clone, Debug, PartialEq)]
pub struct BundleWire {
    /// Object id.
    pub obj: ObjId,
    /// Label.
    pub label: String,
    /// Whether the bundle is expanded.
    pub expanded: bool,
    /// Members.
    pub members: Vec<ObjRef>,
}

wire_struct!(BundleWire {
    obj: ObjId,
    label: String,
    expanded: bool,
    members: Vec<ObjRef>,
});

/// A model delta operation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Object added.
    Add,
    /// Object removed.
    Remove,
    /// Object updated.
    Update,
}

impl Encode for Op {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            Op::Add => 0,
            Op::Remove => 1,
            Op::Update => 2,
        });
    }
}

impl Decode for Op {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => Op::Add,
            1 => Op::Remove,
            2 => Op::Update,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// The payload of an added or updated object.
#[derive(Clone, Debug, PartialEq)]
pub enum ObjPayload {
    /// Element.
    Element(ElementWire),
    /// Line.
    Line(LineWire),
    /// Prop.
    Prop(PropWire),
    /// Pin.
    Pin(PinWire),
    /// Bundle.
    Bundle(BundleWire),
}

impl Encode for ObjPayload {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            ObjPayload::Element(v) => {
                out.push(0);
                v.encode(out);
            }
            ObjPayload::Line(v) => {
                out.push(1);
                v.encode(out);
            }
            ObjPayload::Prop(v) => {
                out.push(2);
                v.encode(out);
            }
            ObjPayload::Pin(v) => {
                out.push(3);
                v.encode(out);
            }
            ObjPayload::Bundle(v) => {
                out.push(4);
                v.encode(out);
            }
        }
    }
}

impl Decode for ObjPayload {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => ObjPayload::Element(ElementWire::decode(r)?),
            1 => ObjPayload::Line(LineWire::decode(r)?),
            2 => ObjPayload::Prop(PropWire::decode(r)?),
            3 => ObjPayload::Pin(PinWire::decode(r)?),
            4 => ObjPayload::Bundle(BundleWire::decode(r)?),
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// One model delta operation.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelOp {
    /// Document.
    pub doc: DocId,
    /// Object kind.
    pub kind: ObjKind,
    /// Object id.
    pub obj: ObjId,
    /// Operation.
    pub op: Op,
    /// Full object on add/update.
    pub payload: Option<ObjPayload>,
}

wire_struct!(ModelOp {
    doc: DocId,
    kind: ObjKind,
    obj: ObjId,
    op: Op,
    payload: Option<ObjPayload>,
});

/// A diagnostic item.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagItem {
    /// Severity.
    pub severity: Severity,
    /// Stable code (core codes live in `0x3000..=0x3FFF`).
    pub code: u16,
    /// Subjects.
    pub subjects: Vec<Subject>,
    /// Numeric parameters.
    pub params: Vec<f64>,
}

wire_struct!(DiagItem {
    severity: Severity,
    code: u16,
    subjects: Vec<Subject>,
    params: Vec<f64>,
});

/// An alarm row.
#[derive(Clone, Debug, PartialEq)]
pub struct Alarm {
    /// Stable id: hash of `(code, subjects)`.
    pub id: u32,
    /// Level: 0 info, 1 warning, 2 error.
    pub level: u8,
    /// Content code.
    pub code: u16,
    /// Subjects.
    pub subjects: Vec<Subject>,
    /// Time the condition started.
    pub since: f64,
    /// Numeric parameters.
    pub params: Vec<f64>,
}

wire_struct!(Alarm {
    id: u32,
    level: u8,
    code: u16,
    subjects: Vec<Subject>,
    since: f64,
    params: Vec<f64>,
});

/// Latency counters sent with `SimStatus` (observation only).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct LatencyStats {
    /// Ticks measured.
    pub ticks: u16,
    /// Inbound messages.
    pub msg_in: u32,
    /// Outbound messages.
    pub msg_out: u32,
    /// Milliseconds spent simulating.
    pub sim_ms: f32,
    /// Milliseconds spent in the whole tick.
    pub tick_ms: f32,
}

wire_struct!(LatencyStats {
    ticks: u16,
    msg_in: u32,
    msg_out: u32,
    sim_ms: f32,
    tick_ms: f32,
});

/// Solver state of a document.
#[derive(Clone, Debug, PartialEq)]
pub enum SolverView {
    /// Running normally.
    Ok,
    /// The solver failed.
    Failed {
        /// Diagnostic.
        diag: DiagItem,
    },
    /// The last commit was rejected.
    CoreInvalid {
        /// Diagnostic.
        diag: DiagItem,
    },
}

impl Encode for SolverView {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            SolverView::Ok => out.push(0),
            SolverView::Failed { diag } => {
                out.push(1);
                diag.encode(out);
            }
            SolverView::CoreInvalid { diag } => {
                out.push(2);
                diag.encode(out);
            }
        }
    }
}

impl Decode for SolverView {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => SolverView::Ok,
            1 => SolverView::Failed {
                diag: DiagItem::decode(r)?,
            },
            2 => SolverView::CoreInvalid {
                diag: DiagItem::decode(r)?,
            },
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Sandbox counts sent with `Stats`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct SandboxCounts {
    /// Element count.
    pub elements: u32,
    /// Line count.
    pub lines: u32,
    /// Total line length in kilometers.
    pub line_km: f32,
    /// Load count.
    pub loads: u32,
    /// Dwelling count.
    pub dwellings: u32,
}

wire_struct!(SandboxCounts {
    elements: u32,
    lines: u32,
    line_km: f32,
    loads: u32,
    dwellings: u32,
});

/// Log entry kind.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LogKind {
    /// An edit.
    Edit,
    /// A runtime operation.
    Op,
    /// A storage event.
    Storage,
    /// An alarm.
    Alarm,
    /// A diagnostic.
    Diagnostic,
    /// A session event.
    Session,
}

impl Encode for LogKind {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            LogKind::Edit => 0,
            LogKind::Op => 1,
            LogKind::Storage => 2,
            LogKind::Alarm => 3,
            LogKind::Diagnostic => 4,
            LogKind::Session => 5,
        });
    }
}

impl Decode for LogKind {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => LogKind::Edit,
            1 => LogKind::Op,
            2 => LogKind::Storage,
            3 => LogKind::Alarm,
            4 => LogKind::Diagnostic,
            5 => LogKind::Session,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// One log entry.
#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    /// Simulation time.
    pub sim_time: f64,
    /// Kind.
    pub kind: LogKind,
    /// Subjects.
    pub subjects: Vec<ObjId>,
    /// Optional content code.
    pub code: Option<u16>,
}

wire_struct!(LogEntry {
    sim_time: f64,
    kind: LogKind,
    subjects: Vec<ObjId>,
    code: Option<u16>,
});

/// One objective state change.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ObjectiveState {
    /// Content code.
    pub code: u16,
    /// Whether it is completed.
    pub done: bool,
    /// Since when.
    pub since: Option<f64>,
}

wire_struct!(ObjectiveState {
    code: u16,
    done: bool,
    since: Option<f64>,
});

/// A file entry.
#[derive(Clone, Debug, PartialEq)]
pub struct FileEntry {
    /// File id.
    pub file: FileId,
    /// Kind.
    pub kind: FileKind,
    /// Display name without extension.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
}

wire_struct!(FileEntry {
    file: FileId,
    kind: FileKind,
    name: String,
    size: u64,
});

/// A history value range.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct HistoryRange {
    /// Start simulation time.
    pub from_sim: f64,
    /// End simulation time.
    pub to_sim: f64,
}

wire_struct!(HistoryRange {
    from_sim: f64,
    to_sim: f64,
});

/// One history sample.
#[derive(Clone, Debug, PartialEq)]
pub struct HistorySample {
    /// Simulation time.
    pub sim_time: f64,
    /// Values in statistic-rule order.
    pub values: Vec<f32>,
}

wire_struct!(HistorySample {
    sim_time: f64,
    values: Vec<f32>,
});

/// A document's file metadata.
#[derive(Clone, Debug, PartialEq)]
pub struct DocInfo {
    /// Document.
    pub doc: DocId,
    /// File kind.
    pub kind: FileKind,
    /// Editor.
    pub editor: EditorKind,
    /// Title.
    pub title: String,
    /// Bound file.
    pub file: Option<FileId>,
    /// State.
    pub state: DocState,
    /// Whether there are unsaved changes.
    pub dirty: bool,
}

wire_struct!(DocInfo {
    doc: DocId,
    kind: FileKind,
    editor: EditorKind,
    title: String,
    file: Option<FileId>,
    state: DocState,
    dirty: bool,
});

/// A content validation failure item.
#[derive(Clone, Debug, PartialEq)]
pub struct ContentErrorItem {
    /// Which startup rule failed.
    pub rule: RuleId,
    /// Optional content key.
    pub key: Option<crate::registry::Key>,
    /// Human-readable detail.
    pub detail: String,
}

wire_struct!(ContentErrorItem {
    rule: RuleId,
    key: Option<crate::registry::Key>,
    detail: String,
});

/// Loading phase.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BusyPhase {
    /// Terrain and startup scene generation.
    GenerateWorld,
    /// Netlist assembly.
    Assemble,
    /// File / core state loading.
    Load,
}

impl Encode for BusyPhase {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            BusyPhase::GenerateWorld => 0,
            BusyPhase::Assemble => 1,
            BusyPhase::Load => 2,
        });
    }
}

impl Decode for BusyPhase {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => BusyPhase::GenerateWorld,
            1 => BusyPhase::Assemble,
            2 => BusyPhase::Load,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// File operations requested by the renderer.
#[derive(Clone, Debug, PartialEq)]
pub enum FileOp {
    /// Create a new save document.
    New {
        /// Kind (only `Save` in the first version).
        kind: FileKind,
        /// Scene preset.
        map: Id<crate::registry::MapPreset>,
        /// Load level.
        load_level: f64,
        /// Start of day in seconds.
        start_of_day: f64,
    },
    /// Open a file.
    Open {
        /// File.
        file: FileId,
    },
    /// Activate a document.
    Activate {
        /// Document.
        doc: DocId,
    },
    /// Close a document.
    Close {
        /// Document.
        doc: DocId,
        /// Whether to save first.
        save: bool,
    },
    /// Save a document.
    Save {
        /// Document.
        doc: DocId,
    },
    /// Save a document under a new name.
    SaveAs {
        /// Document.
        doc: DocId,
        /// New name.
        name: String,
    },
    /// List files.
    ListFiles {
        /// Optional kind filter.
        kind: Option<FileKind>,
    },
    /// Delete a file.
    DeleteFile {
        /// File.
        file: FileId,
    },
    /// Rename a file.
    RenameFile {
        /// File.
        file: FileId,
        /// New name.
        name: String,
    },
    /// Reload content (only with an empty workspace).
    ReloadContent,
    /// Quit.
    Quit {
        /// Discard unsaved changes.
        force: bool,
    },
}

impl Encode for FileOp {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            FileOp::New {
                kind,
                map,
                load_level,
                start_of_day,
            } => {
                out.push(0);
                kind.encode(out);
                map.encode(out);
                load_level.encode(out);
                start_of_day.encode(out);
            }
            FileOp::Open { file } => {
                out.push(1);
                file.encode(out);
            }
            FileOp::Activate { doc } => {
                out.push(2);
                doc.encode(out);
            }
            FileOp::Close { doc, save } => {
                out.push(3);
                doc.encode(out);
                save.encode(out);
            }
            FileOp::Save { doc } => {
                out.push(4);
                doc.encode(out);
            }
            FileOp::SaveAs { doc, name } => {
                out.push(5);
                doc.encode(out);
                name.encode(out);
            }
            FileOp::ListFiles { kind } => {
                out.push(6);
                kind.encode(out);
            }
            FileOp::DeleteFile { file } => {
                out.push(7);
                file.encode(out);
            }
            FileOp::RenameFile { file, name } => {
                out.push(8);
                file.encode(out);
                name.encode(out);
            }
            FileOp::ReloadContent => out.push(9),
            FileOp::Quit { force } => {
                out.push(10);
                force.encode(out);
            }
        }
    }
}

impl Decode for FileOp {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => FileOp::New {
                kind: FileKind::decode(r)?,
                map: Id::<crate::registry::MapPreset>::decode(r)?,
                load_level: f64::decode(r)?,
                start_of_day: f64::decode(r)?,
            },
            1 => FileOp::Open {
                file: FileId::decode(r)?,
            },
            2 => FileOp::Activate {
                doc: DocId::decode(r)?,
            },
            3 => FileOp::Close {
                doc: DocId::decode(r)?,
                save: bool::decode(r)?,
            },
            4 => FileOp::Save {
                doc: DocId::decode(r)?,
            },
            5 => FileOp::SaveAs {
                doc: DocId::decode(r)?,
                name: String::decode(r)?,
            },
            6 => FileOp::ListFiles {
                kind: Option::<FileKind>::decode(r)?,
            },
            7 => FileOp::DeleteFile {
                file: FileId::decode(r)?,
            },
            8 => FileOp::RenameFile {
                file: FileId::decode(r)?,
                name: String::decode(r)?,
            },
            9 => FileOp::ReloadContent,
            10 => FileOp::Quit {
                force: bool::decode(r)?,
            },
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// An edit command.
#[derive(Clone, Debug, PartialEq)]
pub enum CmdOp {
    /// Place an element or prop.
    Place {
        /// Definition.
        def: Id<ElementDef>,
        /// Preset index.
        preset: u16,
        /// Diagram placement.
        diagram: Option<(DiagramPos, u8)>,
        /// Map placement.
        map: (TileRect, u8),
        /// Dimensions.
        dims: Dims,
        /// Parameters.
        params: ParamSet,
        /// States.
        states: StateSet,
        /// Single-line group.
        group: Option<GroupId>,
        /// Optional name.
        name: String,
    },
    /// Remove an object.
    Remove {
        /// Object.
        obj: ObjId,
    },
    /// Move a diagram object.
    MoveDiagram {
        /// Object.
        obj: ObjId,
        /// New position.
        pos: DiagramPos,
        /// Rotation.
        rot: u8,
    },
    /// Move a map object.
    MoveMap {
        /// Object.
        obj: ObjId,
        /// New footprint.
        tiles: TileRect,
        /// Rotation.
        rot: u8,
    },
    /// Apply a sparse tile patch.
    SetMapEdit {
        /// Chunk.
        chunk: ChunkKey,
        /// Patch.
        set: Vec<(u32, Id<crate::registry::Tile>)>,
        /// Cleared cells.
        clear: Vec<u32>,
    },
    /// Rename an object.
    Rename {
        /// Object.
        obj: ObjId,
        /// New name.
        name: String,
    },
    /// Replace build parameters.
    SetParams {
        /// Object.
        obj: ObjId,
        /// Parameters.
        params: ParamSet,
    },
    /// Set or clear the single-line group of elements.
    SetGroup {
        /// Members.
        members: Vec<ObjRef>,
        /// Group id, or `None` to clear.
        group: Option<GroupId>,
    },
    /// Add a tap on an internal network.
    AddTap {
        /// Element.
        element: ObjId,
        /// Network slot.
        net: u16,
        /// Diagram position.
        pos: DiagramPos,
    },
    /// Remove a tap.
    RemoveTap {
        /// Tap pin.
        tap: ObjId,
    },
    /// Draw a line between two pins.
    DrawLine {
        /// First pin.
        a: ObjId,
        /// Second pin.
        b: ObjId,
        /// Line definition.
        def: Id<ElementDef>,
        /// Conductor type.
        conductor: ConductorType,
        /// Route.
        route: Vec<RouteNodeWire>,
        /// Advanced parameters.
        params: ParamSet,
    },
    /// Remove a line.
    RemoveLine {
        /// Line.
        line: ObjId,
    },
    /// Replace line parameters.
    SetLineParams {
        /// Line.
        line: ObjId,
        /// Parameters.
        params: ParamSet,
    },
    /// Replace the route of a line.
    SetLineRoute {
        /// Line.
        line: ObjId,
        /// Route.
        route: Vec<RouteNodeWire>,
    },
    /// Reconnect both ends of a line.
    SetLineEnds {
        /// Line.
        line: ObjId,
        /// First pin.
        a: ObjId,
        /// Second pin.
        b: ObjId,
    },
    /// Copy objects into the clipboard.
    CopySelection {
        /// Members.
        members: Vec<ObjRef>,
    },
    /// Paste the clipboard.
    Paste {
        /// Diagram anchor.
        at: DiagramPos,
        /// Map anchor.
        at_map: (i32, i32),
    },
    /// Create or replace a display bundle.
    MakeBundle {
        /// Members.
        members: Vec<ObjRef>,
        /// Expanded.
        expanded: bool,
    },
    /// Change a bundle's expansion state.
    SetBundleExpanded {
        /// Bundle.
        bundle: ObjId,
        /// Expanded.
        expanded: bool,
    },
    /// Dissolve a bundle.
    DissolveBundle {
        /// Bundle.
        bundle: ObjId,
    },
    /// Undo.
    Undo {
        /// Number of steps.
        count: u32,
    },
    /// Redo.
    Redo {
        /// Number of steps.
        count: u32,
    },
}

impl Encode for CmdOp {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            CmdOp::Place {
                def,
                preset,
                diagram,
                map,
                dims,
                params,
                states,
                group,
                name,
            } => {
                out.push(0);
                def.encode(out);
                preset.encode(out);
                diagram.encode(out);
                map.encode(out);
                dims.encode(out);
                params.encode(out);
                states.encode(out);
                group.encode(out);
                name.encode(out);
            }
            CmdOp::Remove { obj } => {
                out.push(1);
                obj.encode(out);
            }
            CmdOp::MoveDiagram { obj, pos, rot } => {
                out.push(2);
                obj.encode(out);
                pos.encode(out);
                rot.encode(out);
            }
            CmdOp::MoveMap { obj, tiles, rot } => {
                out.push(3);
                obj.encode(out);
                tiles.encode(out);
                rot.encode(out);
            }
            CmdOp::SetMapEdit { chunk, set, clear } => {
                out.push(4);
                chunk.encode(out);
                set.encode(out);
                clear.encode(out);
            }
            CmdOp::Rename { obj, name } => {
                out.push(5);
                obj.encode(out);
                name.encode(out);
            }
            CmdOp::SetParams { obj, params } => {
                out.push(6);
                obj.encode(out);
                params.encode(out);
            }
            CmdOp::SetGroup { members, group } => {
                out.push(7);
                members.encode(out);
                group.encode(out);
            }
            CmdOp::AddTap { element, net, pos } => {
                out.push(8);
                element.encode(out);
                net.encode(out);
                pos.encode(out);
            }
            CmdOp::RemoveTap { tap } => {
                out.push(9);
                tap.encode(out);
            }
            CmdOp::DrawLine {
                a,
                b,
                def,
                conductor,
                route,
                params,
            } => {
                out.push(10);
                a.encode(out);
                b.encode(out);
                def.encode(out);
                conductor.encode(out);
                route.encode(out);
                params.encode(out);
            }
            CmdOp::RemoveLine { line } => {
                out.push(11);
                line.encode(out);
            }
            CmdOp::SetLineParams { line, params } => {
                out.push(12);
                line.encode(out);
                params.encode(out);
            }
            CmdOp::SetLineRoute { line, route } => {
                out.push(13);
                line.encode(out);
                route.encode(out);
            }
            CmdOp::SetLineEnds { line, a, b } => {
                out.push(14);
                line.encode(out);
                a.encode(out);
                b.encode(out);
            }
            CmdOp::CopySelection { members } => {
                out.push(15);
                members.encode(out);
            }
            CmdOp::Paste { at, at_map } => {
                out.push(16);
                at.encode(out);
                at_map.encode(out);
            }
            CmdOp::MakeBundle { members, expanded } => {
                out.push(17);
                members.encode(out);
                expanded.encode(out);
            }
            CmdOp::SetBundleExpanded { bundle, expanded } => {
                out.push(18);
                bundle.encode(out);
                expanded.encode(out);
            }
            CmdOp::DissolveBundle { bundle } => {
                out.push(19);
                bundle.encode(out);
            }
            CmdOp::Undo { count } => {
                out.push(20);
                count.encode(out);
            }
            CmdOp::Redo { count } => {
                out.push(21);
                count.encode(out);
            }
        }
    }
}

impl Decode for CmdOp {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => CmdOp::Place {
                def: Id::<ElementDef>::decode(r)?,
                preset: u16::decode(r)?,
                diagram: Option::<(DiagramPos, u8)>::decode(r)?,
                map: <(TileRect, u8)>::decode(r)?,
                dims: Dims::decode(r)?,
                params: ParamSet::decode(r)?,
                states: StateSet::decode(r)?,
                group: Option::<GroupId>::decode(r)?,
                name: String::decode(r)?,
            },
            1 => CmdOp::Remove {
                obj: ObjId::decode(r)?,
            },
            2 => CmdOp::MoveDiagram {
                obj: ObjId::decode(r)?,
                pos: DiagramPos::decode(r)?,
                rot: u8::decode(r)?,
            },
            3 => CmdOp::MoveMap {
                obj: ObjId::decode(r)?,
                tiles: TileRect::decode(r)?,
                rot: u8::decode(r)?,
            },
            4 => CmdOp::SetMapEdit {
                chunk: ChunkKey::decode(r)?,
                set: Vec::<(u32, Id<crate::registry::Tile>)>::decode(r)?,
                clear: Vec::<u32>::decode(r)?,
            },
            5 => CmdOp::Rename {
                obj: ObjId::decode(r)?,
                name: String::decode(r)?,
            },
            6 => CmdOp::SetParams {
                obj: ObjId::decode(r)?,
                params: ParamSet::decode(r)?,
            },
            7 => CmdOp::SetGroup {
                members: Vec::<ObjRef>::decode(r)?,
                group: Option::<GroupId>::decode(r)?,
            },
            8 => CmdOp::AddTap {
                element: ObjId::decode(r)?,
                net: u16::decode(r)?,
                pos: DiagramPos::decode(r)?,
            },
            9 => CmdOp::RemoveTap {
                tap: ObjId::decode(r)?,
            },
            10 => CmdOp::DrawLine {
                a: ObjId::decode(r)?,
                b: ObjId::decode(r)?,
                def: Id::<ElementDef>::decode(r)?,
                conductor: ConductorType::decode(r)?,
                route: Vec::<RouteNodeWire>::decode(r)?,
                params: ParamSet::decode(r)?,
            },
            11 => CmdOp::RemoveLine {
                line: ObjId::decode(r)?,
            },
            12 => CmdOp::SetLineParams {
                line: ObjId::decode(r)?,
                params: ParamSet::decode(r)?,
            },
            13 => CmdOp::SetLineRoute {
                line: ObjId::decode(r)?,
                route: Vec::<RouteNodeWire>::decode(r)?,
            },
            14 => CmdOp::SetLineEnds {
                line: ObjId::decode(r)?,
                a: ObjId::decode(r)?,
                b: ObjId::decode(r)?,
            },
            15 => CmdOp::CopySelection {
                members: Vec::<ObjRef>::decode(r)?,
            },
            16 => CmdOp::Paste {
                at: DiagramPos::decode(r)?,
                at_map: <(i32, i32)>::decode(r)?,
            },
            17 => CmdOp::MakeBundle {
                members: Vec::<ObjRef>::decode(r)?,
                expanded: bool::decode(r)?,
            },
            18 => CmdOp::SetBundleExpanded {
                bundle: ObjId::decode(r)?,
                expanded: bool::decode(r)?,
            },
            19 => CmdOp::DissolveBundle {
                bundle: ObjId::decode(r)?,
            },
            20 => CmdOp::Undo {
                count: u32::decode(r)?,
            },
            21 => CmdOp::Redo {
                count: u32::decode(r)?,
            },
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A runtime operation.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeOp {
    /// Write a state slot.
    SetState {
        /// Element.
        obj: ObjId,
        /// Slot.
        slot: u16,
        /// Value.
        value: crate::registry::StateValue,
    },
    /// Set simulation speed.
    SetSpeed {
        /// Speed.
        speed: u16,
    },
    /// Pause or resume.
    SetPaused {
        /// Paused.
        paused: bool,
    },
    /// Set the load level.
    SetLoadLevel {
        /// Scale, 0.5–2.0.
        scale: f64,
    },
}

impl Encode for RuntimeOp {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            RuntimeOp::SetState { obj, slot, value } => {
                out.push(0);
                obj.encode(out);
                slot.encode(out);
                value.encode(out);
            }
            RuntimeOp::SetSpeed { speed } => {
                out.push(1);
                speed.encode(out);
            }
            RuntimeOp::SetPaused { paused } => {
                out.push(2);
                paused.encode(out);
            }
            RuntimeOp::SetLoadLevel { scale } => {
                out.push(3);
                scale.encode(out);
            }
        }
    }
}

impl Decode for RuntimeOp {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => RuntimeOp::SetState {
                obj: ObjId::decode(r)?,
                slot: u16::decode(r)?,
                value: crate::registry::StateValue::decode(r)?,
            },
            1 => RuntimeOp::SetSpeed {
                speed: u16::decode(r)?,
            },
            2 => RuntimeOp::SetPaused {
                paused: bool::decode(r)?,
            },
            3 => RuntimeOp::SetLoadLevel {
                scale: f64::decode(r)?,
            },
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// A message from main to the renderer.
#[derive(Clone, Debug, PartialEq)]
pub enum MainMsg {
    /// First message of a session.
    Welcome {
        /// Protocol version.
        proto: u16,
        /// Session number.
        session: u32,
        /// Build number.
        build: u32,
    },
    /// Unrecoverable failure.
    Fatal {
        /// Code.
        code: ErrorCode,
        /// Validation items.
        items: Vec<ContentErrorItem>,
    },
    /// Registry presentation subset.
    RegistryMeta {
        /// Registry schema version.
        schema: u16,
        /// Content hash.
        content: u64,
        /// View.
        view: RegistryView,
    },
    /// Document collection.
    Workspace {
        /// Documents, by `DocId` ascending.
        docs: Vec<DocInfo>,
        /// Active document.
        active: Option<DocId>,
    },
    /// Document state change.
    SessionState {
        /// Document.
        doc: DocId,
        /// New state.
        state: DocState,
    },
    /// Loading progress.
    Busy {
        /// Document.
        doc: DocId,
        /// Phase.
        phase: BusyPhase,
        /// Progress in `0..1`, non-decreasing.
        progress: f32,
    },
    /// Full world of a document.
    WorldFull {
        /// Document.
        doc: DocId,
        /// Model version.
        world_version: u64,
        /// World seed.
        seed: u64,
        /// Map spec.
        map: MapSpec,
        /// Tile edit epoch.
        edit_epoch: u64,
        /// Sparse chunk edits.
        #[allow(clippy::type_complexity)]
        chunk_edits: Vec<(ChunkKey, Vec<(u32, Id<crate::registry::Tile>)>)>,
        /// Elements.
        elements: Vec<ElementWire>,
        /// Lines.
        lines: Vec<LineWire>,
        /// Props.
        props: Vec<PropWire>,
        /// Pins.
        pins: Vec<PinWire>,
        /// Bundles.
        bundles: Vec<BundleWire>,
    },
    /// Model delta.
    WorldDelta {
        /// Document.
        doc: DocId,
        /// Model version.
        world_version: u64,
        /// Operations.
        ops: Vec<ModelOp>,
    },
    /// Display table.
    Table {
        /// Document.
        doc: DocId,
        /// Table.
        table: SceneTable,
    },
    /// Display values of the active document.
    Snapshot {
        /// Document.
        doc: DocId,
        /// Table version the values belong to.
        table_version: u64,
        /// Simulation time.
        sim_time: f64,
        /// Values in table row order.
        values: Vec<f32>,
    },
    /// Simulation status of the active document.
    SimStatus {
        /// Document.
        doc: DocId,
        /// Speed.
        speed: u16,
        /// Paused.
        paused: bool,
        /// Achieved speed.
        achieved_speed: f32,
        /// Simulation time.
        sim_time: f64,
        /// Solver state.
        solver: SolverView,
        /// Latency counters.
        latency: LatencyStats,
    },
    /// Periodic status of every loaded document.
    DocStatus {
        /// Document.
        doc: DocId,
        /// Simulation time.
        sim_time: f64,
        /// Solver state.
        solver: SolverView,
        /// Alarm count.
        alarms: u16,
    },
    /// Terrain chunk.
    Terrain {
        /// Document.
        doc: DocId,
        /// Request id; `0` for unsolicited pushes.
        req: u32,
        /// Chunk.
        chunk: ChunkKey,
        /// Cells.
        cells: Vec<TileCell>,
    },
    /// Diagnostics.
    Diag {
        /// Document.
        doc: DocId,
        /// Items.
        items: Vec<DiagItem>,
    },
    /// Alarm delta.
    Alarms {
        /// Document.
        doc: DocId,
        /// Added alarms.
        add: Vec<Alarm>,
        /// Updated alarms.
        update: Vec<Alarm>,
        /// Removed alarm ids.
        remove: Vec<u32>,
    },
    /// Statistics of the active document.
    Stats {
        /// Document.
        doc: DocId,
        /// Values in statistic-rule order.
        values: Vec<f32>,
        /// Sandbox counters.
        sandbox: SandboxCounts,
    },
    /// History response.
    History {
        /// Document.
        doc: DocId,
        /// Requested range.
        range: HistoryRange,
        /// Samples.
        samples: Vec<HistorySample>,
    },
    /// Log entries.
    Log {
        /// Document.
        doc: DocId,
        /// Entries.
        entries: Vec<LogEntry>,
    },
    /// Objective changes.
    Objectives {
        /// Document.
        doc: DocId,
        /// Changes.
        changed: Vec<ObjectiveState>,
    },
    /// File list response.
    FileList {
        /// Request id.
        req: u32,
        /// Entries.
        entries: Vec<FileEntry>,
    },
    /// File operation result.
    FileResult {
        /// Request id.
        req: u32,
        /// Operation.
        op: FileOp,
        /// Document, when relevant.
        doc: Option<DocId>,
        /// File, when relevant.
        file: Option<FileId>,
        /// Result.
        result: Result<(), ErrorCode>,
    },
    /// Global settings.
    Settings {
        /// UI blob.
        blob: Option<Vec<u8>>,
        /// Recent files.
        recent: Vec<FileEntry>,
    },
    /// Restore a document's UI blob.
    RestoreUi {
        /// Document.
        doc: DocId,
        /// Blob.
        blob: Vec<u8>,
    },
    /// Command batch acknowledgment.
    Ack {
        /// Document.
        doc: DocId,
        /// Request id.
        req: u32,
        /// Objects created by the batch.
        created: Vec<ObjRef>,
        /// Failure.
        error: Option<AckError>,
    },
}

/// A command batch failure.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AckError {
    /// Failing command index.
    pub cmd_index: u32,
    /// Error code.
    pub code: ErrorCode,
}

wire_struct!(AckError { cmd_index: u32, code: ErrorCode });

/// A message from the renderer to main.
#[derive(Clone, Debug, PartialEq)]
pub enum RenderMsg {
    /// Handshake.
    Ready {
        /// Protocol version.
        proto: u16,
    },
    /// File or tab operation.
    FileCmd {
        /// Request id.
        req: u32,
        /// Operation.
        op: FileOp,
    },
    /// Edit commands.
    Cmd {
        /// Document.
        doc: DocId,
        /// Request id.
        req: u32,
        /// Operations.
        ops: Vec<CmdOp>,
    },
    /// Runtime operations.
    Ops {
        /// Document.
        doc: DocId,
        /// Request id.
        req: u32,
        /// Operations.
        ops: Vec<RuntimeOp>,
    },
    /// Terrain viewport request.
    TerrainRequest {
        /// Document.
        doc: DocId,
        /// Request id.
        req: u32,
        /// Viewport focus chunk.
        focus: ChunkKey,
        /// Visible chunks.
        visible: Vec<ChunkKey>,
    },
    /// History request.
    RequestHistory {
        /// Document.
        doc: DocId,
        /// Range.
        range: HistoryRange,
    },
    /// Per-document UI blob.
    DocUi {
        /// Document.
        doc: DocId,
        /// Blob.
        blob: Vec<u8>,
    },
    /// Global settings update.
    SaveSettings {
        /// Blob.
        blob: Vec<u8>,
    },
    /// Global settings request.
    LoadSettings {
        /// Request id.
        req: u32,
    },
    /// Resynchronisation request.
    RequestResync {
        /// Document.
        doc: DocId,
        /// Expected model version.
        world_version: u64,
    },
}

// ---- message kind tags ----

const KIND_WELCOME: u16 = 1;
const KIND_FATAL: u16 = 2;
const KIND_REGISTRY_META: u16 = 3;
const KIND_WORKSPACE: u16 = 4;
const KIND_SESSION_STATE: u16 = 5;
const KIND_BUSY: u16 = 6;
const KIND_WORLD_FULL: u16 = 7;
const KIND_WORLD_DELTA: u16 = 8;
const KIND_TABLE: u16 = 9;
const KIND_SNAPSHOT: u16 = 10;
const KIND_SIM_STATUS: u16 = 11;
const KIND_DOC_STATUS: u16 = 12;
const KIND_TERRAIN: u16 = 13;
const KIND_DIAG: u16 = 14;
const KIND_ALARMS: u16 = 15;
const KIND_STATS: u16 = 16;
const KIND_HISTORY: u16 = 17;
const KIND_LOG: u16 = 18;
const KIND_OBJECTIVES: u16 = 19;
const KIND_FILE_LIST: u16 = 20;
const KIND_FILE_RESULT: u16 = 21;
const KIND_SETTINGS: u16 = 22;
const KIND_RESTORE_UI: u16 = 23;
const KIND_ACK: u16 = 24;

const KIND_READY: u16 = 101;
const KIND_FILE_CMD: u16 = 102;
const KIND_CMD: u16 = 103;
const KIND_OPS: u16 = 104;
const KIND_TERRAIN_REQUEST: u16 = 105;
const KIND_REQUEST_HISTORY: u16 = 106;
const KIND_DOC_UI: u16 = 107;
const KIND_SAVE_SETTINGS: u16 = 108;
const KIND_LOAD_SETTINGS: u16 = 109;
const KIND_REQUEST_RESYNC: u16 = 110;

/// Encodes a message as one frame with the given sequence number.
pub fn encode_main(msg: &MainMsg, seq: u32) -> Vec<u8> {
    let payload = encode_main_payload(msg);
    frame(kind_of_main(msg), seq, &payload)
}

fn kind_of_main(msg: &MainMsg) -> u16 {
    match msg {
        MainMsg::Welcome { .. } => KIND_WELCOME,
        MainMsg::Fatal { .. } => KIND_FATAL,
        MainMsg::RegistryMeta { .. } => KIND_REGISTRY_META,
        MainMsg::Workspace { .. } => KIND_WORKSPACE,
        MainMsg::SessionState { .. } => KIND_SESSION_STATE,
        MainMsg::Busy { .. } => KIND_BUSY,
        MainMsg::WorldFull { .. } => KIND_WORLD_FULL,
        MainMsg::WorldDelta { .. } => KIND_WORLD_DELTA,
        MainMsg::Table { .. } => KIND_TABLE,
        MainMsg::Snapshot { .. } => KIND_SNAPSHOT,
        MainMsg::SimStatus { .. } => KIND_SIM_STATUS,
        MainMsg::DocStatus { .. } => KIND_DOC_STATUS,
        MainMsg::Terrain { .. } => KIND_TERRAIN,
        MainMsg::Diag { .. } => KIND_DIAG,
        MainMsg::Alarms { .. } => KIND_ALARMS,
        MainMsg::Stats { .. } => KIND_STATS,
        MainMsg::History { .. } => KIND_HISTORY,
        MainMsg::Log { .. } => KIND_LOG,
        MainMsg::Objectives { .. } => KIND_OBJECTIVES,
        MainMsg::FileList { .. } => KIND_FILE_LIST,
        MainMsg::FileResult { .. } => KIND_FILE_RESULT,
        MainMsg::Settings { .. } => KIND_SETTINGS,
        MainMsg::RestoreUi { .. } => KIND_RESTORE_UI,
        MainMsg::Ack { .. } => KIND_ACK,
    }
}

fn encode_main_payload(msg: &MainMsg) -> Vec<u8> {
    let mut out = Vec::new();
    match msg {
        MainMsg::Welcome {
            proto,
            session,
            build,
        } => {
            proto.encode(&mut out);
            session.encode(&mut out);
            build.encode(&mut out);
        }
        MainMsg::Fatal { code, items } => {
            code.encode(&mut out);
            items.encode(&mut out);
        }
        MainMsg::RegistryMeta {
            schema,
            content,
            view,
        } => {
            schema.encode(&mut out);
            content.encode(&mut out);
            view.encode(&mut out);
        }
        MainMsg::Workspace { docs, active } => {
            docs.encode(&mut out);
            active.encode(&mut out);
        }
        MainMsg::SessionState { doc, state } => {
            doc.encode(&mut out);
            state.encode(&mut out);
        }
        MainMsg::Busy { doc, phase, progress } => {
            doc.encode(&mut out);
            phase.encode(&mut out);
            progress.encode(&mut out);
        }
        MainMsg::WorldFull {
            doc,
            world_version,
            seed,
            map,
            edit_epoch,
            chunk_edits,
            elements,
            lines,
            props,
            pins,
            bundles,
        } => {
            doc.encode(&mut out);
            world_version.encode(&mut out);
            seed.encode(&mut out);
            map.encode(&mut out);
            edit_epoch.encode(&mut out);
            chunk_edits.encode(&mut out);
            elements.encode(&mut out);
            lines.encode(&mut out);
            props.encode(&mut out);
            pins.encode(&mut out);
            bundles.encode(&mut out);
        }
        MainMsg::WorldDelta {
            doc,
            world_version,
            ops,
        } => {
            doc.encode(&mut out);
            world_version.encode(&mut out);
            ops.encode(&mut out);
        }
        MainMsg::Table { doc, table } => {
            doc.encode(&mut out);
            table.encode(&mut out);
        }
        MainMsg::Snapshot {
            doc,
            table_version,
            sim_time,
            values,
        } => {
            doc.encode(&mut out);
            table_version.encode(&mut out);
            sim_time.encode(&mut out);
            values.encode(&mut out);
        }
        MainMsg::SimStatus {
            doc,
            speed,
            paused,
            achieved_speed,
            sim_time,
            solver,
            latency,
        } => {
            doc.encode(&mut out);
            speed.encode(&mut out);
            paused.encode(&mut out);
            achieved_speed.encode(&mut out);
            sim_time.encode(&mut out);
            solver.encode(&mut out);
            latency.encode(&mut out);
        }
        MainMsg::DocStatus {
            doc,
            sim_time,
            solver,
            alarms,
        } => {
            doc.encode(&mut out);
            sim_time.encode(&mut out);
            solver.encode(&mut out);
            alarms.encode(&mut out);
        }
        MainMsg::Terrain { doc, req, chunk, cells } => {
            doc.encode(&mut out);
            req.encode(&mut out);
            chunk.encode(&mut out);
            cells.encode(&mut out);
        }
        MainMsg::Diag { doc, items } => {
            doc.encode(&mut out);
            items.encode(&mut out);
        }
        MainMsg::Alarms {
            doc,
            add,
            update,
            remove,
        } => {
            doc.encode(&mut out);
            add.encode(&mut out);
            update.encode(&mut out);
            remove.encode(&mut out);
        }
        MainMsg::Stats {
            doc,
            values,
            sandbox,
        } => {
            doc.encode(&mut out);
            values.encode(&mut out);
            sandbox.encode(&mut out);
        }
        MainMsg::History {
            doc,
            range,
            samples,
        } => {
            doc.encode(&mut out);
            range.encode(&mut out);
            samples.encode(&mut out);
        }
        MainMsg::Log { doc, entries } => {
            doc.encode(&mut out);
            entries.encode(&mut out);
        }
        MainMsg::Objectives { doc, changed } => {
            doc.encode(&mut out);
            changed.encode(&mut out);
        }
        MainMsg::FileList { req, entries } => {
            req.encode(&mut out);
            entries.encode(&mut out);
        }
        MainMsg::FileResult {
            req,
            op,
            doc,
            file,
            result,
        } => {
            req.encode(&mut out);
            op.encode(&mut out);
            doc.encode(&mut out);
            file.encode(&mut out);
            match result {
                Ok(()) => {
                    out.push(0);
                    ErrorCode::OK.encode(&mut out);
                }
                Err(code) => {
                    out.push(1);
                    code.encode(&mut out);
                }
            }
        }
        MainMsg::Settings { blob, recent } => {
            blob.encode(&mut out);
            recent.encode(&mut out);
        }
        MainMsg::RestoreUi { doc, blob } => {
            doc.encode(&mut out);
            blob.encode(&mut out);
        }
        MainMsg::Ack {
            doc,
            req,
            created,
            error,
        } => {
            doc.encode(&mut out);
            req.encode(&mut out);
            created.encode(&mut out);
            error.encode(&mut out);
        }
    }
    out
}

/// Encodes a renderer message as one frame.
pub fn encode_render(msg: &RenderMsg, seq: u32) -> Vec<u8> {
    let mut payload = Vec::new();
    let kind = match msg {
        RenderMsg::Ready { proto } => {
            proto.encode(&mut payload);
            KIND_READY
        }
        RenderMsg::FileCmd { req, op } => {
            req.encode(&mut payload);
            op.encode(&mut payload);
            KIND_FILE_CMD
        }
        RenderMsg::Cmd { doc, req, ops } => {
            doc.encode(&mut payload);
            req.encode(&mut payload);
            ops.encode(&mut payload);
            KIND_CMD
        }
        RenderMsg::Ops { doc, req, ops } => {
            doc.encode(&mut payload);
            req.encode(&mut payload);
            ops.encode(&mut payload);
            KIND_OPS
        }
        RenderMsg::TerrainRequest {
            doc,
            req,
            focus,
            visible,
        } => {
            doc.encode(&mut payload);
            req.encode(&mut payload);
            focus.encode(&mut payload);
            visible.encode(&mut payload);
            KIND_TERRAIN_REQUEST
        }
        RenderMsg::RequestHistory { doc, range } => {
            doc.encode(&mut payload);
            range.encode(&mut payload);
            KIND_REQUEST_HISTORY
        }
        RenderMsg::DocUi { doc, blob } => {
            doc.encode(&mut payload);
            blob.encode(&mut payload);
            KIND_DOC_UI
        }
        RenderMsg::SaveSettings { blob } => {
            blob.encode(&mut payload);
            KIND_SAVE_SETTINGS
        }
        RenderMsg::LoadSettings { req } => {
            req.encode(&mut payload);
            KIND_LOAD_SETTINGS
        }
        RenderMsg::RequestResync {
            doc,
            world_version,
        } => {
            doc.encode(&mut payload);
            world_version.encode(&mut payload);
            KIND_REQUEST_RESYNC
        }
    };
    frame(kind, seq, &payload)
}

fn frame(kind: u16, seq: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 12);
    (payload.len() as u32).encode(&mut out);
    kind.encode(&mut out);
    0u16.encode(&mut out);
    seq.encode(&mut out);
    out.extend_from_slice(payload);
    out
}

/// A framing failure.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The frame is shorter than its header or than its `len`.
    Truncated,
    /// The declared length does not match the remaining bytes.
    BadLength,
    /// The kind tag is unknown for this direction.
    UnknownKind,
}

/// Decodes one main message frame.
pub fn decode_main(bytes: &[u8]) -> Result<(u32, MainMsg), FrameError> {
    let (kind, seq, payload) = split_frame(bytes)?;
    let mut r = Reader::new(payload);
    let msg = decode_main_payload(kind, &mut r)?;
    if !r.is_empty() {
        return Err(FrameError::BadLength);
    }
    Ok((seq, msg))
}

/// Decodes one renderer message frame.
pub fn decode_render(bytes: &[u8]) -> Result<(u32, RenderMsg), FrameError> {
    let (kind, seq, payload) = split_frame(bytes)?;
    let mut r = Reader::new(payload);
    let msg = match kind {
        KIND_READY => RenderMsg::Ready {
            proto: u16::decode(&mut r).map_err(|_| FrameError::BadLength)?,
        },
        KIND_FILE_CMD => RenderMsg::FileCmd {
            req: u32::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            op: FileOp::decode(&mut r).map_err(|_| FrameError::BadLength)?,
        },
        KIND_CMD => RenderMsg::Cmd {
            doc: DocId::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            req: u32::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            ops: Vec::<CmdOp>::decode(&mut r).map_err(|_| FrameError::BadLength)?,
        },
        KIND_OPS => RenderMsg::Ops {
            doc: DocId::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            req: u32::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            ops: Vec::<RuntimeOp>::decode(&mut r).map_err(|_| FrameError::BadLength)?,
        },
        KIND_TERRAIN_REQUEST => RenderMsg::TerrainRequest {
            doc: DocId::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            req: u32::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            focus: ChunkKey::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            visible: Vec::<ChunkKey>::decode(&mut r).map_err(|_| FrameError::BadLength)?,
        },
        KIND_REQUEST_HISTORY => RenderMsg::RequestHistory {
            doc: DocId::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            range: HistoryRange::decode(&mut r).map_err(|_| FrameError::BadLength)?,
        },
        KIND_DOC_UI => RenderMsg::DocUi {
            doc: DocId::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            blob: Vec::<u8>::decode(&mut r).map_err(|_| FrameError::BadLength)?,
        },
        KIND_SAVE_SETTINGS => RenderMsg::SaveSettings {
            blob: Vec::<u8>::decode(&mut r).map_err(|_| FrameError::BadLength)?,
        },
        KIND_LOAD_SETTINGS => RenderMsg::LoadSettings {
            req: u32::decode(&mut r).map_err(|_| FrameError::BadLength)?,
        },
        KIND_REQUEST_RESYNC => RenderMsg::RequestResync {
            doc: DocId::decode(&mut r).map_err(|_| FrameError::BadLength)?,
            world_version: u64::decode(&mut r).map_err(|_| FrameError::BadLength)?,
        },
        _ => return Err(FrameError::UnknownKind),
    };
    if !r.is_empty() {
        return Err(FrameError::BadLength);
    }
    Ok((seq, msg))
}

fn split_frame(bytes: &[u8]) -> Result<(u16, u32, &[u8]), FrameError> {
    if bytes.len() < 12 {
        return Err(FrameError::Truncated);
    }
    let mut r = Reader::new(bytes);
    let len = r.u32().map_err(|_| FrameError::Truncated)? as usize;
    let kind = r.u16().map_err(|_| FrameError::Truncated)?;
    let _flags = r.u16().map_err(|_| FrameError::Truncated)?;
    let seq = r.u32().map_err(|_| FrameError::Truncated)?;
    let payload = &bytes[12..];
    if payload.len() != len {
        return Err(FrameError::BadLength);
    }
    Ok((kind, seq, payload))
}

fn decode_main_payload(kind: u16, r: &mut Reader<'_>) -> Result<MainMsg, FrameError> {
    macro_rules! d {
        ($t:ty) => {
            <$t as Decode>::decode(r).map_err(|_| FrameError::BadLength)?
        };
    }
    Ok(match kind {
        KIND_WELCOME => MainMsg::Welcome {
            proto: d!(u16),
            session: d!(u32),
            build: d!(u32),
        },
        KIND_FATAL => MainMsg::Fatal {
            code: d!(ErrorCode),
            items: d!(Vec<ContentErrorItem>),
        },
        KIND_REGISTRY_META => MainMsg::RegistryMeta {
            schema: d!(u16),
            content: d!(u64),
            view: d!(RegistryView),
        },
        KIND_WORKSPACE => MainMsg::Workspace {
            docs: d!(Vec<DocInfo>),
            active: d!(Option<DocId>),
        },
        KIND_SESSION_STATE => MainMsg::SessionState {
            doc: d!(DocId),
            state: d!(DocState),
        },
        KIND_BUSY => MainMsg::Busy {
            doc: d!(DocId),
            phase: d!(BusyPhase),
            progress: d!(f32),
        },
        KIND_WORLD_FULL => MainMsg::WorldFull {
            doc: d!(DocId),
            world_version: d!(u64),
            seed: d!(u64),
            map: d!(MapSpec),
            edit_epoch: d!(u64),
            chunk_edits: d!(Vec<(ChunkKey, Vec<(u32, Id<crate::registry::Tile>)>)>),
            elements: d!(Vec<ElementWire>),
            lines: d!(Vec<LineWire>),
            props: d!(Vec<PropWire>),
            pins: d!(Vec<PinWire>),
            bundles: d!(Vec<BundleWire>),
        },
        KIND_WORLD_DELTA => MainMsg::WorldDelta {
            doc: d!(DocId),
            world_version: d!(u64),
            ops: d!(Vec<ModelOp>),
        },
        KIND_TABLE => MainMsg::Table {
            doc: d!(DocId),
            table: d!(SceneTable),
        },
        KIND_SNAPSHOT => MainMsg::Snapshot {
            doc: d!(DocId),
            table_version: d!(u64),
            sim_time: d!(f64),
            values: d!(Vec<f32>),
        },
        KIND_SIM_STATUS => MainMsg::SimStatus {
            doc: d!(DocId),
            speed: d!(u16),
            paused: d!(bool),
            achieved_speed: d!(f32),
            sim_time: d!(f64),
            solver: d!(SolverView),
            latency: d!(LatencyStats),
        },
        KIND_DOC_STATUS => MainMsg::DocStatus {
            doc: d!(DocId),
            sim_time: d!(f64),
            solver: d!(SolverView),
            alarms: d!(u16),
        },
        KIND_TERRAIN => MainMsg::Terrain {
            doc: d!(DocId),
            req: d!(u32),
            chunk: d!(ChunkKey),
            cells: d!(Vec<TileCell>),
        },
        KIND_DIAG => MainMsg::Diag {
            doc: d!(DocId),
            items: d!(Vec<DiagItem>),
        },
        KIND_ALARMS => MainMsg::Alarms {
            doc: d!(DocId),
            add: d!(Vec<Alarm>),
            update: d!(Vec<Alarm>),
            remove: d!(Vec<u32>),
        },
        KIND_STATS => MainMsg::Stats {
            doc: d!(DocId),
            values: d!(Vec<f32>),
            sandbox: d!(SandboxCounts),
        },
        KIND_HISTORY => MainMsg::History {
            doc: d!(DocId),
            range: d!(HistoryRange),
            samples: d!(Vec<HistorySample>),
        },
        KIND_LOG => MainMsg::Log {
            doc: d!(DocId),
            entries: d!(Vec<LogEntry>),
        },
        KIND_OBJECTIVES => MainMsg::Objectives {
            doc: d!(DocId),
            changed: d!(Vec<ObjectiveState>),
        },
        KIND_FILE_LIST => MainMsg::FileList {
            req: d!(u32),
            entries: d!(Vec<FileEntry>),
        },
        KIND_FILE_RESULT => {
            let req = d!(u32);
            let op = d!(FileOp);
            let doc = d!(Option<DocId>);
            let file = d!(Option<FileId>);
            let tag = d!(u8);
            let code = d!(ErrorCode);
            MainMsg::FileResult {
                req,
                op,
                doc,
                file,
                result: match tag {
                    0 => Ok(()),
                    1 => Err(code),
                    _ => return Err(FrameError::BadLength),
                },
            }
        }
        KIND_SETTINGS => MainMsg::Settings {
            blob: d!(Option<Vec<u8>>),
            recent: d!(Vec<FileEntry>),
        },
        KIND_RESTORE_UI => MainMsg::RestoreUi {
            doc: d!(DocId),
            blob: d!(Vec<u8>),
        },
        KIND_ACK => MainMsg::Ack {
            doc: d!(DocId),
            req: d!(u32),
            created: d!(Vec<ObjRef>),
            error: d!(Option<AckError>),
        },
        _ => return Err(FrameError::UnknownKind),
    })
}

/// Keeps `ChunkTerrain` and `ExprProgram` imports meaningful: they are part of
/// the registry the wire format references.
#[allow(dead_code)]
fn _registry_imports(_: &ChunkTerrain, _: &ExprProgram) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Registry;

    #[test]
    fn ready_frame_round_trips() {
        let msg = RenderMsg::Ready { proto: PROTO };
        let bytes = encode_render(&msg, 7);
        let (seq, decoded) = decode_render(&bytes).unwrap();
        assert_eq!(seq, 7);
        assert_eq!(decoded, msg);
    }

    #[test]
    fn commands_round_trip() {
        let msg = RenderMsg::Cmd {
            doc: DocId(3),
            req: 9,
            ops: vec![
                CmdOp::Remove { obj: ObjId(12) },
                CmdOp::Undo { count: 2 },
            ],
        };
        let bytes = encode_render(&msg, 1);
        let (_, decoded) = decode_render(&bytes).unwrap();
        assert_eq!(decoded, msg);
    }

    #[test]
    fn workspace_round_trips() {
        let msg = MainMsg::Workspace {
            docs: vec![DocInfo {
                doc: DocId(1),
                kind: FileKind::Save,
                editor: EditorKind::Game,
                title: "未命名-1".to_owned(),
                file: None,
                state: DocState::Loading,
                dirty: false,
            }],
            active: Some(DocId(1)),
        };
        let bytes = encode_main(&msg, 2);
        let (seq, decoded) = decode_main(&bytes).unwrap();
        assert_eq!(seq, 2);
        assert_eq!(decoded, msg);
    }

    #[test]
    fn registry_meta_round_trips() {
        let registry = Registry::empty();
        let msg = MainMsg::RegistryMeta {
            schema: registry.schema,
            content: registry.content,
            view: registry.view(),
        };
        let bytes = encode_main(&msg, 1);
        let (_, decoded) = decode_main(&bytes).unwrap();
        assert_eq!(decoded, msg);
    }

    #[test]
    fn malformed_frames_fail_without_panicking() {
        assert_eq!(decode_render(&[]).unwrap_err(), FrameError::Truncated);
        assert_eq!(decode_render(&[1, 2, 3]).unwrap_err(), FrameError::Truncated);
        let mut bytes = encode_render(&RenderMsg::Ready { proto: 1 }, 1);
        bytes.truncate(bytes.len() - 1);
        assert!(decode_render(&bytes).is_err());
        let mut bytes = encode_render(&RenderMsg::Ready { proto: 1 }, 1);
        bytes.push(0);
        assert!(decode_render(&bytes).is_err());
    }

    #[test]
    fn error_codes_have_text_keys() {
        assert_eq!(ErrorCode::UNKNOWN_OBJECT.text_key(), "err.unknown_object");
        assert_eq!(ErrorCode::OK.text_key(), "err.ok");
    }
}
