//! Immutable-after-loading node arena shared by resource file parsers and
//! content loaders.
//!
//! Every node knows its zero-based byte range in the source file it came from
//! and its kind. Child nodes are referenced by [`NodeId`]. Parsers and archive
//! loading write nodes through crate-private constructors; content loaders
//! receive [`NodeCursor`](crate::archive::NodeCursor) values, which add the
//! source file, reference chain and error construction around the arena's read
//! accessors.

use std::fmt;

use crate::error::SourceSpan;
use crate::glb::Glb;
use crate::svg::Svg;

/// Index of one node in a [`NodeArena`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

impl NodeId {
    /// Raw arena index.
    pub const fn index(self) -> u32 {
        self.0
    }

    /// Arena id of a node at `index`.
    pub(crate) const fn from_index(index: u32) -> NodeId {
        NodeId(index)
    }
}

/// Kind discriminant of one node.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// YAML `null`.
    Null,
    /// YAML boolean.
    Bool,
    /// Non-negative integer that fits in 32 bits.
    U32,
    /// Non-negative integer larger than 32 bits.
    U64,
    /// Negative integer.
    I64,
    /// Floating-point literal.
    F64,
    /// String scalar.
    Str,
    /// Ordered sequence of nodes.
    Seq,
    /// Ordered records with unique string keys.
    Records,
    /// Raw file bytes.
    Bytes,
    /// Parsed SVG file.
    Svg,
    /// Parsed GLB file.
    Glb,
}

impl fmt::Display for NodeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NodeKind::Null => "null",
            NodeKind::Bool => "boolean",
            NodeKind::U32 | NodeKind::U64 | NodeKind::I64 => "integer",
            NodeKind::F64 => "floating-point number",
            NodeKind::Str => "string",
            NodeKind::Seq => "sequence",
            NodeKind::Records => "record",
            NodeKind::Bytes => "bytes",
            NodeKind::Svg => "SVG",
            NodeKind::Glb => "GLB",
        })
    }
}

/// Failure to read a node as a requested kind or value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeError {
    /// Node whose value was requested.
    pub node: NodeId,
    /// Human-readable explanation.
    pub message: Box<str>,
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for NodeError {}

fn integer_magnitude(value: i128) -> u128 {
    if value < 0 {
        (-(value + 1)) as u128 + 1
    } else {
        value as u128
    }
}

fn integer_fits_float(value: i128, precision: u32) -> bool {
    let magnitude = integer_magnitude(value);
    if magnitude == 0 {
        return true;
    }
    let bits = 128 - magnitude.leading_zeros();
    if bits <= precision {
        return true;
    }
    let shift = bits - precision;
    if shift >= 128 {
        return false;
    }
    magnitude & ((1u128 << shift) - 1) == 0
}

#[derive(Clone, Debug, PartialEq)]
struct Node {
    span: SourceSpan,
    value: Value,
    /// For string values whose decoded text differs from the source spelling
    /// (quoted, escaped, folded or block scalars), the source byte offset of
    /// every decoded byte boundary, including one past the last byte. Plain
    /// single-line strings have `None`, meaning `span.start + offset`.
    source_points: Option<Box<[u32]>>,
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Null,
    Bool(bool),
    U32(u32),
    U64(u64),
    I64(i64),
    F64(f64),
    Str(Box<str>),
    Seq(Box<[NodeId]>),
    Records(Box<[(Box<str>, NodeId)]>),
    Bytes(Box<[u8]>),
    Svg(Box<Svg>),
    Glb(Box<Glb>),
}

impl Value {
    fn kind(&self) -> NodeKind {
        match self {
            Value::Null => NodeKind::Null,
            Value::Bool(_) => NodeKind::Bool,
            Value::U32(_) => NodeKind::U32,
            Value::U64(_) => NodeKind::U64,
            Value::I64(_) => NodeKind::I64,
            Value::F64(_) => NodeKind::F64,
            Value::Str(_) => NodeKind::Str,
            Value::Seq(_) => NodeKind::Seq,
            Value::Records(_) => NodeKind::Records,
            Value::Bytes(_) => NodeKind::Bytes,
            Value::Svg(_) => NodeKind::Svg,
            Value::Glb(_) => NodeKind::Glb,
        }
    }
}

/// One arena of source-located nodes.
///
/// Parsers append nodes while parsing; after loading, callers only use the
/// shared read accessors. Records keep their written field order even though
/// field order is not semantic.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeArena {
    nodes: Vec<Node>,
}

impl NodeArena {
    /// Creates an empty arena.
    pub fn new() -> NodeArena {
        NodeArena { nodes: Vec::new() }
    }

    /// Number of nodes stored in the arena.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether the arena has no nodes.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Source byte range of `node`.
    pub fn span(&self, node: NodeId) -> SourceSpan {
        self.nodes[node.0 as usize].span
    }

    /// Source byte offset of `text_offset`, a byte offset into the decoded
    /// text of a string node.
    ///
    /// Quoted, escaped, folded and block scalars map each decoded byte back
    /// through the offsets recorded while parsing; plain strings map linearly
    /// from the node start.
    pub fn source_offset(&self, node: NodeId, text_offset: usize) -> usize {
        let entry = &self.nodes[node.0 as usize];
        match entry.source_points.as_deref() {
            Some(points) => points
                .get(text_offset)
                .copied()
                .or_else(|| points.last().copied())
                .unwrap_or(entry.span.start as u32) as usize,
            None => entry.span.start.saturating_add(text_offset),
        }
    }

    /// Kind discriminant of `node`.
    pub fn kind(&self, node: NodeId) -> NodeKind {
        self.nodes[node.0 as usize].value.kind()
    }

    /// Boolean value of a boolean node.
    pub fn bool(&self, node: NodeId) -> Result<bool, NodeError> {
        match self.nodes[node.0 as usize].value {
            Value::Bool(value) => Ok(value),
            _ => Err(self.type_error(node, "a boolean")),
        }
    }

    /// Exact `u8` value of an integer or integral floating-point node.
    pub fn u8(&self, node: NodeId) -> Result<u8, NodeError> {
        u8::try_from(self.unsigned(node, 8, "u8")?).map_err(|_| self.range_error(node, "u8"))
    }

    /// Exact `u16` value of an integer or integral floating-point node.
    pub fn u16(&self, node: NodeId) -> Result<u16, NodeError> {
        u16::try_from(self.unsigned(node, 16, "u16")?).map_err(|_| self.range_error(node, "u16"))
    }

    /// Exact `u32` value of an integer or integral floating-point node.
    pub fn u32(&self, node: NodeId) -> Result<u32, NodeError> {
        u32::try_from(self.unsigned(node, 32, "u32")?).map_err(|_| self.range_error(node, "u32"))
    }

    /// Exact `u64` value of an integer or integral floating-point node.
    pub fn u64(&self, node: NodeId) -> Result<u64, NodeError> {
        self.unsigned(node, 64, "u64")
    }

    /// Exact `i8` value of an integer or integral floating-point node.
    pub fn i8(&self, node: NodeId) -> Result<i8, NodeError> {
        i8::try_from(self.signed(node, 8, "i8")?).map_err(|_| self.range_error(node, "i8"))
    }

    /// Exact `i16` value of an integer or integral floating-point node.
    pub fn i16(&self, node: NodeId) -> Result<i16, NodeError> {
        i16::try_from(self.signed(node, 16, "i16")?).map_err(|_| self.range_error(node, "i16"))
    }

    /// Exact `i32` value of an integer or integral floating-point node.
    pub fn i32(&self, node: NodeId) -> Result<i32, NodeError> {
        i32::try_from(self.signed(node, 32, "i32")?).map_err(|_| self.range_error(node, "i32"))
    }

    /// Exact `i64` value of an integer or integral floating-point node.
    pub fn i64(&self, node: NodeId) -> Result<i64, NodeError> {
        self.signed(node, 64, "i64")
    }

    /// Exact `f32` value of a numeric node.
    pub fn f32(&self, node: NodeId) -> Result<f32, NodeError> {
        match self.nodes[node.0 as usize].value {
            Value::F64(value) => {
                let narrowed = value as f32;
                let preserved = if value.is_nan() {
                    narrowed.is_nan()
                } else {
                    (narrowed as f64).to_bits() == value.to_bits()
                };
                if preserved {
                    Ok(narrowed)
                } else {
                    Err(NodeError {
                        node,
                        message: Box::from(
                            "floating-point number cannot be represented exactly as f32",
                        ),
                    })
                }
            }
            Value::U32(_) | Value::U64(_) | Value::I64(_) => {
                let value = self.integer(node)?;
                if !integer_fits_float(value, 24) {
                    return Err(NodeError {
                        node,
                        message: Box::from("integer cannot be represented exactly as f32"),
                    });
                }
                Ok(value as f32)
            }
            _ => Err(self.type_error(node, "a number")),
        }
    }

    /// Exact `f64` value of a numeric node.
    pub fn f64(&self, node: NodeId) -> Result<f64, NodeError> {
        match self.nodes[node.0 as usize].value {
            Value::F64(value) => Ok(value),
            Value::U32(_) | Value::U64(_) | Value::I64(_) => {
                let value = self.integer(node)?;
                if !integer_fits_float(value, 53) {
                    return Err(NodeError {
                        node,
                        message: Box::from("integer cannot be represented exactly as f64"),
                    });
                }
                Ok(value as f64)
            }
            _ => Err(self.type_error(node, "a number")),
        }
    }

    /// String value of a string node.
    pub fn string(&self, node: NodeId) -> Result<&str, NodeError> {
        match &self.nodes[node.0 as usize].value {
            Value::Str(value) => Ok(value),
            _ => Err(self.type_error(node, "a string")),
        }
    }

    /// Items of a sequence node in source order.
    pub fn sequence(&self, node: NodeId) -> Result<&[NodeId], NodeError> {
        match &self.nodes[node.0 as usize].value {
            Value::Seq(items) => Ok(items),
            _ => Err(self.type_error(node, "a sequence")),
        }
    }

    /// Fields of a record node in written order.
    pub fn records(&self, node: NodeId) -> Result<&[(Box<str>, NodeId)], NodeError> {
        match &self.nodes[node.0 as usize].value {
            Value::Records(entries) => Ok(entries),
            _ => Err(self.type_error(node, "a record")),
        }
    }

    /// Raw bytes of a bytes node.
    pub fn bytes(&self, node: NodeId) -> Result<&[u8], NodeError> {
        match &self.nodes[node.0 as usize].value {
            Value::Bytes(bytes) => Ok(bytes),
            _ => Err(self.type_error(node, "bytes")),
        }
    }

    /// Parsed SVG syntax of an SVG node.
    pub fn svg(&self, node: NodeId) -> Result<&Svg, NodeError> {
        match &self.nodes[node.0 as usize].value {
            Value::Svg(svg) => Ok(svg),
            _ => Err(self.type_error(node, "an SVG")),
        }
    }

    /// Parsed GLB syntax of a GLB node.
    pub fn glb(&self, node: NodeId) -> Result<&Glb, NodeError> {
        match &self.nodes[node.0 as usize].value {
            Value::Glb(glb) => Ok(glb),
            _ => Err(self.type_error(node, "a GLB")),
        }
    }

    fn integer(&self, node: NodeId) -> Result<i128, NodeError> {
        match self.nodes[node.0 as usize].value {
            Value::U32(value) => Ok(i128::from(value)),
            Value::U64(value) => Ok(i128::from(value)),
            Value::I64(value) => Ok(i128::from(value)),
            _ => Err(self.type_error(node, "an integer")),
        }
    }

    fn unsigned(&self, node: NodeId, bits: u32, target: &str) -> Result<u64, NodeError> {
        let limit = 1i128 << bits;
        match self.nodes[node.0 as usize].value {
            Value::U32(_) | Value::U64(_) | Value::I64(_) => {
                let value = self.integer(node)?;
                if value < 0 || value >= limit {
                    return Err(self.range_error(node, target));
                }
                Ok(value as u64)
            }
            Value::F64(value) => {
                if !value.is_finite()
                    || value.fract() != 0.0
                    || value < 0.0
                    || value >= limit as f64
                {
                    return Err(NodeError {
                        node,
                        message: format!("number cannot be represented exactly as {target}")
                            .into_boxed_str(),
                    });
                }
                Ok(value as u64)
            }
            _ => Err(self.type_error(node, "an integer")),
        }
    }

    fn signed(&self, node: NodeId, bits: u32, target: &str) -> Result<i64, NodeError> {
        let limit = 1i128 << (bits - 1);
        match self.nodes[node.0 as usize].value {
            Value::U32(_) | Value::U64(_) | Value::I64(_) => {
                let value = self.integer(node)?;
                if value < -limit || value >= limit {
                    return Err(self.range_error(node, target));
                }
                Ok(value as i64)
            }
            Value::F64(value) => {
                if !value.is_finite()
                    || value.fract() != 0.0
                    || value < -(limit as f64)
                    || value >= limit as f64
                {
                    return Err(NodeError {
                        node,
                        message: format!("number cannot be represented exactly as {target}")
                            .into_boxed_str(),
                    });
                }
                Ok(value as i64)
            }
            _ => Err(self.type_error(node, "an integer")),
        }
    }

    fn type_error(&self, node: NodeId, expected: &str) -> NodeError {
        NodeError {
            node,
            message: format!(
                "expected {expected}, found {}",
                self.nodes[node.0 as usize].value.kind()
            )
            .into_boxed_str(),
        }
    }

    fn range_error(&self, node: NodeId, target: &str) -> NodeError {
        NodeError {
            node,
            message: format!("integer does not fit in {target}").into_boxed_str(),
        }
    }

    fn push(&mut self, span: SourceSpan, value: Value) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            span,
            value,
            source_points: None,
        });
        id
    }

    fn push_mapped(&mut self, span: SourceSpan, value: Value, source_points: Box<[u32]>) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            span,
            value,
            source_points: Some(source_points),
        });
        id
    }

    pub(crate) fn push_null(&mut self, span: SourceSpan) -> NodeId {
        self.push(span, Value::Null)
    }

    pub(crate) fn push_bool(&mut self, span: SourceSpan, value: bool) -> NodeId {
        self.push(span, Value::Bool(value))
    }

    pub(crate) fn push_u32(&mut self, span: SourceSpan, value: u32) -> NodeId {
        self.push(span, Value::U32(value))
    }

    pub(crate) fn push_u64(&mut self, span: SourceSpan, value: u64) -> NodeId {
        self.push(span, Value::U64(value))
    }

    pub(crate) fn push_i64(&mut self, span: SourceSpan, value: i64) -> NodeId {
        self.push(span, Value::I64(value))
    }

    pub(crate) fn push_f64(&mut self, span: SourceSpan, value: f64) -> NodeId {
        self.push(span, Value::F64(value))
    }

    /// Appends a string node with its decoded-text to source-byte map.
    ///
    /// Maps that coincide with the linear mapping from the node start are not
    /// stored; plain single-line scalars therefore keep no per-byte map.
    pub(crate) fn push_str(
        &mut self,
        span: SourceSpan,
        text: Box<str>,
        source_points: Box<[u32]>,
    ) -> NodeId {
        let identity = source_points.len() == text.len() + 1
            && source_points
                .iter()
                .enumerate()
                .all(|(offset, point)| *point as usize == span.start + offset);
        if identity {
            self.push(span, Value::Str(text))
        } else {
            self.push_mapped(span, Value::Str(text), source_points)
        }
    }

    pub(crate) fn push_seq(&mut self, span: SourceSpan, items: Vec<NodeId>) -> NodeId {
        self.push(span, Value::Seq(items.into_boxed_slice()))
    }

    /// Appends a record node. Callers must reject duplicate keys before
    /// calling this constructor.
    pub(crate) fn push_records(
        &mut self,
        span: SourceSpan,
        entries: Vec<(Box<str>, NodeId)>,
    ) -> NodeId {
        self.push(span, Value::Records(entries.into_boxed_slice()))
    }

    pub(crate) fn push_bytes(&mut self, span: SourceSpan, bytes: Vec<u8>) -> NodeId {
        self.push(span, Value::Bytes(bytes.into_boxed_slice()))
    }

    pub(crate) fn push_svg(&mut self, span: SourceSpan, svg: Svg) -> NodeId {
        self.push(span, Value::Svg(Box::new(svg)))
    }

    pub(crate) fn push_glb(&mut self, span: SourceSpan, glb: Glb) -> NodeId {
        self.push(span, Value::Glb(Box::new(glb)))
    }

    /// Replaces the text of a string node while archive loading rewrites
    /// escaped references.
    pub(crate) fn set_str(&mut self, node: NodeId, text: Box<str>) {
        if let Value::Str(slot) = &mut self.nodes[node.0 as usize].value {
            *slot = text;
        }
    }

    /// Replaces every key of a record while archive loading resolves
    /// `@@file:`/`@@dir:` escapes in mapping keys.
    pub(crate) fn set_record_keys(&mut self, node: NodeId, keys: Vec<Box<str>>) {
        if let Value::Records(entries) = &mut self.nodes[node.0 as usize].value {
            for (entry, key) in entries.iter_mut().zip(keys) {
                entry.0 = key;
            }
        }
    }

    /// Replaces one item of a sequence while archive loading inlines file
    /// references.
    pub(crate) fn set_sequence_item(&mut self, node: NodeId, index: usize, item: NodeId) {
        if let Value::Seq(items) = &mut self.nodes[node.0 as usize].value {
            items[index] = item;
        }
    }

    /// Replaces one value of a record while archive loading inlines file
    /// references.
    pub(crate) fn set_record_value(&mut self, node: NodeId, index: usize, value: NodeId) {
        if let Value::Records(entries) = &mut self.nodes[node.0 as usize].value {
            entries[index].1 = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{NodeArena, NodeKind};
    use crate::error::SourceSpan;
    use crate::geometry::ModelGeometry;
    use crate::shape::SymbolShape;
    use crate::svg::Svg;

    #[test]
    fn stores_and_checks_non_yaml_node_kinds() {
        let mut arena = NodeArena::new();
        let span = SourceSpan {
            start: 4,
            length: 2,
        };
        let bytes = arena.push_bytes(span, vec![1, 2, 3]);
        assert_eq!(arena.kind(bytes), NodeKind::Bytes);
        assert_eq!(arena.bytes(bytes).unwrap(), &[1, 2, 3]);
        assert_eq!(arena.span(bytes), span);
        assert_eq!(arena.string(bytes).unwrap_err().node, bytes);

        let svg = arena.push_svg(
            SourceSpan {
                start: 0,
                length: 9,
            },
            Svg {
                elements: Vec::new(),
                shape: SymbolShape::default(),
            },
        );
        assert_eq!(arena.kind(svg), NodeKind::Svg);
        assert!(arena.svg(svg).unwrap().elements.is_empty());
        assert!(arena.glb(svg).is_err());

        let glb = arena.push_glb(
            SourceSpan {
                start: 0,
                length: 12,
            },
            crate::glb::Glb {
                scenes: Vec::new(),
                default_scene: None,
                nodes: Vec::new(),
                meshes: Vec::new(),
                geometry: ModelGeometry::default(),
            },
        );
        assert_eq!(arena.kind(glb), NodeKind::Glb);
        assert!(arena.glb(glb).unwrap().scenes.is_empty());
        assert!(arena.svg(glb).is_err());
        assert_eq!(arena.len(), 3);
    }
}
