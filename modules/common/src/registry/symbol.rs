//! Single-line diagram models: drawing metadata, port anchors and labels.
//!
//! A model belongs to the client's [`crate::registry::ResourcePack`] and is
//! keyed by the SVG file stem. Each model directly owns its guarded drawing
//! instructions in the game frame, its text label overrides, port anchors,
//! parameter declarations and port grouping; the file syntax is interpreted by
//! `crate::resource_models`.
//!
//! A model is self-describing: its `params` list declares the behavior
//! parameters its label expressions may read, in the model's own order. Labels
//! are compiled once against that declaration when the resource pack loads.
//! Whether an element definition can use the model is decided per document by
//! [`crate::registry::bindings::ResourceBindings`], which matches the model's
//! parameters against the element definition by name and type.
//!
//! Port groups: `port_group[i]` is the group of external port `i`.
//! `port_group_def[g]` records the group's merge group and its main port.
//! When a port group is merged, all its ports resolve to the anchor and
//! direction of the main port; unmerged ports keep their own anchors.

use ccineud_codec::{Decode, Decoder, Error as CodecError};
use ccineud_codec_macros::{
    Computed as DeriveComputed, Decode as DeriveDecode, Encode as DeriveEncode,
};
use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::{PackError, SourceSpan};
use ccineud_resources::node::NodeKind;
use ccineud_resources::registry::{Registry, RegistryCodec, RegistryId, RegistryType};
use ccineud_resources::shape::{DrawInst, StrokeStyle, SymbolShape, TextAlign};
use ccineud_util::math::{Rect, Rgba, Vec2};
use ccineud_util::str::Str;

use crate::expression::{compile, Expected, Function, Type, Variable};
use crate::registry::model::ModelParam;

use super::L10nKey;

/// One part of a symbol text label.
///
/// A label is composed at draw time: literals are copied unchanged, localized
/// parts resolve through the localized table, and expression parts are
/// evaluated and formatted. The expression language therefore never
/// concatenates strings by itself.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub enum TextPart {
    /// Literal text.
    Literal(Str),
    /// Localized text by resource table slot.
    L10n(RegistryId<L10nKey>),
    /// Numeric expression formatted with a fixed number of decimals.
    Number {
        /// Single-output numeric program.
        expr: Function,
        /// Digits after the decimal point.
        decimals: u8,
    },
    /// Text expression, inserted unchanged.
    Text {
        /// Single-output [`crate::expression::Value::Text`] program.
        expr: Function,
    },
}

/// A symbol text label: localized and expression-valued parts.
#[derive(Clone, Debug, Default, PartialEq, DeriveEncode, DeriveDecode)]
pub struct TextLabel {
    /// Parts in drawing order.
    pub parts: Vec<TextPart>,
}

/// Where one external port attaches to the symbol.
///
/// Anchors are ordered like [`super::element::ElementDef::ports`], so anchor `i`
/// is port `i`. A direction of length zero means "any direction" (the router may
/// leave in any direction).
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct SymbolPort {
    /// Position in symbol-local metres.
    pub pos: Vec2<f32>,
    /// Preferred outgoing direction, usually a unit vector.
    pub direction: Vec2<f32>,
}

/// One port group of the model.
#[derive(Copy, Clone, Debug, PartialEq, Eq, DeriveEncode, DeriveDecode)]
pub struct PortGroupDef {
    /// Groups of one element with the same merge-group number are merged and
    /// unmerged as one unit, while remaining separate terminals.
    pub merge_group: u16,
    /// External port index of the group's main port. When the group is merged
    /// every port of the group resolves to this port's anchor and direction.
    pub main_port: u16,
}

/// One single-line diagram model of a [`crate::registry::ResourcePack`].
///
/// Only the non-derived fields are stored and encoded; `params` is laid out
/// before the label expressions that read it, and `bounds` is rebuilt from the
/// embedded drawing and port anchors after every decode.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveComputed)]
pub struct OneLineModelDef {
    /// Guarded drawing instructions in the game model frame.
    pub drawing: SymbolShape,
    /// Behavior parameters the model's expressions read, in model order.
    pub params: Vec<ModelParam>,
    /// Text part overrides keyed by SVG text element `id`, sorted by `id`.
    pub labels: Vec<(Box<str>, TextLabel)>,
    /// Port anchors, one per declared port, ordered by port index.
    pub ports: Vec<SymbolPort>,
    /// Bounding box computed from the embedded drawing and the port anchors.
    #[codec(computed = symbol_bounds(&drawing, &ports))]
    pub bounds: Rect,
    /// Port group index of each external port, in port order.
    pub port_group: Vec<u16>,
    /// Merge groups and main ports of the port groups, indexed by group index.
    pub port_group_def: Vec<PortGroupDef>,
}

impl RegistryType for OneLineModelDef {
    const TYPE_NAME: &'static str = "OneLineModelDef";
}

impl<C: RegistryCodec<L10nKey> + ?Sized> Decode<C> for OneLineModelDef {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "OneLineModelDef")?;
        if !Decoder::field(decoder, "drawing")? {
            return Err(CodecError::invalid("missing field `drawing`"));
        }
        let drawing = decoder.decode::<SymbolShape, C>(ctx)?;
        if !Decoder::field(decoder, "params")? {
            return Err(CodecError::invalid("missing field `params`"));
        }
        let params = decoder.decode::<Vec<ModelParam>, C>(ctx)?;
        if !Decoder::field(decoder, "labels")? {
            return Err(CodecError::invalid("missing field `labels`"));
        }
        let labels = decoder.decode::<Vec<(Box<str>, TextLabel)>, C>(ctx)?;
        if !Decoder::field(decoder, "ports")? {
            return Err(CodecError::invalid("missing field `ports`"));
        }
        let ports = decoder.decode::<Vec<SymbolPort>, C>(ctx)?;
        if !Decoder::field(decoder, "port_group")? {
            return Err(CodecError::invalid("missing field `port_group`"));
        }
        let port_group = decoder.decode::<Vec<u16>, C>(ctx)?;
        if !Decoder::field(decoder, "port_group_def")? {
            return Err(CodecError::invalid("missing field `port_group_def`"));
        }
        let port_group_def = decoder.decode::<Vec<PortGroupDef>, C>(ctx)?;
        Decoder::end_struct(decoder)?;
        OneLineModelDef::finish(drawing, params, labels, ports, port_group, port_group_def)
            .map_err(CodecError::invalid)
    }
}

impl OneLineModelDef {
    /// Loads one single-line model from an `Svg` node or a record node.
    ///
    /// File nodes run the independent SVG conversion with the localization
    /// table; record nodes load their fields with handwritten field loading.
    /// Both inputs go through [`OneLineModelDef::finish`] and the shared
    /// reference check, and conversion results are never cached.
    pub fn load(
        node: &NodeCursor<'_>,
        l10n: &Registry<L10nKey>,
    ) -> Result<OneLineModelDef, PackError> {
        let model = match node.kind() {
            NodeKind::Svg => {
                let svg = node.svg()?;
                crate::resource_models::one_line_model_from_svg(svg, l10n).map_err(|error| {
                    node.error_at(
                        SourceSpan {
                            start: error.offset,
                            length: 0,
                        },
                        error.message,
                    )
                })?
            }
            NodeKind::Records => {
                let fields = node.records()?;
                let (drawing, params, labels, ports, port_group, port_group_def) = record!(node, fields, {
                    drawing => |field| load_symbol_shape(field),
                    params => |field| load_sequence(field, ModelParam::load),
                    labels => |field| load_labels(field, &params, l10n),
                    ports => |field| load_sequence(field, load_symbol_port),
                    port_group => |field| load_sequence(field, |item| item.u16()),
                    port_group_def => |field| load_sequence(field, load_port_group_def),
                });
                OneLineModelDef::finish(drawing, params, labels, ports, port_group, port_group_def)
                    .map_err(|message| node.error(message))?
            }
            other => {
                return Err(node.error(format!(
                    "expected an SVG node or a record for `OneLineModelDef`, found {other}"
                )))
            }
        };
        model
            .check_references(l10n)
            .map_err(|(field, message)| error_at_field(node, field, message))?;
        Ok(model)
    }

    /// Cross-table reference check shared by handwritten loading and binary
    /// decoding: every label names a drawing text element and every localized
    /// label part addresses an entry of `l10n`.
    pub(crate) fn check_references(
        &self,
        l10n: &Registry<L10nKey>,
    ) -> Result<(), (Option<&'static str>, Box<str>)> {
        for (label_id, label) in &self.labels {
            let text_exists = self.drawing.draw_insts.iter().any(|inst| {
                matches!(inst, DrawInst::Text { id: Some(id), .. } if id.as_ref() == label_id.as_ref())
            });
            if !text_exists {
                return Err((
                    Some("labels"),
                    format!("label `{label_id}` does not name a text element of the drawing")
                        .into_boxed_str(),
                ));
            }
            for part in &label.parts {
                if let TextPart::L10n(id) = part {
                    if l10n.get(*id).is_none() {
                        return Err((
                            Some("labels"),
                            format!(
                                "label `{label_id}` references localization slot {} outside the l10n table",
                                id.index()
                            )
                            .into_boxed_str(),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
    /// Builds a model from its stored fields, recomputes the derived boundary
    /// and runs the semantic checks; handwritten loaders call this instead of
    /// reconstructing `bounds` themselves.
    pub(crate) fn finish(
        drawing: SymbolShape,
        params: Vec<ModelParam>,
        labels: Vec<(Box<str>, TextLabel)>,
        ports: Vec<SymbolPort>,
        port_group: Vec<u16>,
        port_group_def: Vec<PortGroupDef>,
    ) -> Result<OneLineModelDef, Box<str>> {
        let value = OneLineModelDef::compute_fields(
            drawing,
            params,
            labels,
            ports,
            port_group,
            port_group_def,
        )?;
        value.check_decode().map_err(Box::from)?;
        Ok(value)
    }

    pub(crate) fn check_decode(&self) -> Result<(), &'static str> {
        if self.ports.len() != self.port_group.len() || self.port_group_def.len() > self.ports.len()
        {
            return Err("port group table does not match the port list");
        }
        let mut used = vec![false; self.port_group_def.len()];
        for (port_index, group) in self.port_group.iter().enumerate() {
            let index = usize::from(*group);
            if index >= self.port_group_def.len() {
                return Err("port group index is out of range");
            }
            used[index] = true;
            if port_index == usize::from(self.port_group_def[index].main_port) {
                continue;
            }
            let main = usize::from(self.port_group_def[index].main_port);
            if main >= self.ports.len() || self.port_group[main] != *group {
                return Err("port group main port is inconsistent");
            }
        }
        if used.iter().any(|used| !used) {
            return Err("port group is unused");
        }
        for inst in &self.drawing.draw_insts {
            if let DrawInst::BrIf { condition, .. } = inst {
                if usize::from(*condition) >= self.port_group_def.len() {
                    return Err("conditional drawing references an unknown port group");
                }
            }
        }
        for (_, label) in &self.labels {
            for part in &label.parts {
                let expr = match part {
                    TextPart::Number { expr, .. } | TextPart::Text { expr } => expr,
                    TextPart::Literal(_) | TextPart::L10n(_) => continue,
                };
                for formal in &expr.typ().formal_args {
                    match formal.source {
                        crate::expression::ParamSource::Param(index)
                            if index as usize >= self.params.len() =>
                        {
                            return Err("label expression references an unknown model parameter");
                        }
                        crate::expression::ParamSource::PortGroupMerged(group)
                            if group as usize >= self.port_group_def.len() =>
                        {
                            return Err("label expression references an unknown port group");
                        }
                        _ => {}
                    }
                }
            }
        }
        let mut names: Vec<&str> = Vec::with_capacity(self.params.len());
        for param in &self.params {
            if param.name.as_str().is_empty()
                || names.iter().any(|name| *name == param.name.as_str())
            {
                return Err("model parameter name is empty or duplicated");
            }
            names.push(param.name.as_str());
        }
        Ok(())
    }
}

fn error_at_field(
    node: &NodeCursor<'_>,
    field: Option<&str>,
    message: impl Into<Box<str>>,
) -> PackError {
    let message = message.into();
    if let Some(field) = field {
        if let Ok(fields) = node.records() {
            if let Some((_, cursor)) = fields.into_iter().find(|(key, _)| key.as_ref() == field) {
                return cursor.error(format!("field `{field}`: {message}"));
            }
        }
        return node.error(format!("field `{field}`: {message}"));
    }
    node.error(message)
}

fn load_sequence<T>(
    node: &NodeCursor<'_>,
    mut load: impl FnMut(&NodeCursor<'_>) -> Result<T, PackError>,
) -> Result<Vec<T>, PackError> {
    let items = node.sequence()?;
    let mut values = Vec::with_capacity(items.len());
    for item in &items {
        values.push(load(item)?);
    }
    Ok(values)
}

fn enum_variant<'a>(
    node: &NodeCursor<'a>,
    name: &str,
) -> Result<(Box<str>, NodeCursor<'a>), PackError> {
    let fields = node.records()?;
    if fields.len() != 1 {
        return Err(node.error(format!(
            "expected a single-key mapping for a `{name}` variant, found {} keys",
            fields.len()
        )));
    }
    Ok(fields.into_iter().next().expect("one field"))
}

fn load_option<T>(
    node: &NodeCursor<'_>,
    mut load: impl FnMut(&NodeCursor<'_>) -> Result<T, PackError>,
) -> Result<Option<T>, PackError> {
    if node.kind() == NodeKind::Str && node.string()? == "none" {
        return Ok(None);
    }
    if node.kind() == NodeKind::Records {
        let fields = node.records()?;
        if fields.len() == 1 {
            let (variant, payload) = fields.into_iter().next().expect("one field");
            if variant.as_ref() == "some" {
                return load(&payload).map(Some);
            }
            if variant.as_ref() == "none" {
                return Ok(None);
            }
        }
    }
    load(node).map(Some)
}

fn load_vec2(node: &NodeCursor<'_>) -> Result<Vec2<f32>, PackError> {
    let fields = node.records()?;
    let (x, y) = record!(node, fields, {
        x => |field| field.f32(),
        y => |field| field.f32(),
    });
    Ok(Vec2::new(x, y))
}

fn load_rgba(node: &NodeCursor<'_>) -> Result<Rgba, PackError> {
    let fields = node.records()?;
    let (r, g, b, a) = record!(node, fields, {
        r => |field| field.u8(),
        g => |field| field.u8(),
        b => |field| field.u8(),
        a => |field| field.u8(),
    });
    Ok(Rgba { r, g, b, a })
}

fn load_stroke_style(node: &NodeCursor<'_>) -> Result<StrokeStyle, PackError> {
    let fields = node.records()?;
    let (color, width) = record!(node, fields, {
        color => |field| load_rgba(field),
        width => |field| field.f32(),
    });
    Ok(StrokeStyle { color, width })
}

fn load_text_align(node: &NodeCursor<'_>) -> Result<TextAlign, PackError> {
    match node.string()? {
        "left" => Ok(TextAlign::Left),
        "center" => Ok(TextAlign::Center),
        "right" => Ok(TextAlign::Right),
        other => Err(node.error(format!("unknown text alignment `{other}`"))),
    }
}

fn load_symbol_shape(node: &NodeCursor<'_>) -> Result<SymbolShape, PackError> {
    let fields = node.records()?;
    let (draw_insts,) = record!(node, fields, {
        draw_insts => |field| load_sequence(field, load_draw_inst),
    });
    SymbolShape::finish(draw_insts).map_err(|message| node.error(message))
}

fn load_draw_inst(node: &NodeCursor<'_>) -> Result<DrawInst, PackError> {
    if node.kind() == NodeKind::Str {
        return match node.string()? {
            "end_path" => Ok(DrawInst::EndPath),
            other => Err(node.error(format!("unknown `DrawInst` variant `{other}`"))),
        };
    }
    let (variant, payload) = enum_variant(node, "DrawInst")?;
    match variant.as_ref() {
        "br_if" => {
            let fields = payload.records()?;
            let (condition, target) = record!(payload, fields, {
                condition => |field| field.u16(),
                target => |field| field.u32(),
            });
            Ok(DrawInst::BrIf { condition, target })
        }
        "begin_path" => {
            let fields = payload.records()?;
            let (stroke, fill) = record!(payload, fields, {
                stroke => |field| load_option(field, load_stroke_style),
                fill => |field| load_option(field, load_rgba),
            });
            Ok(DrawInst::BeginPath { stroke, fill })
        }
        "move_to" => Ok(DrawInst::MoveTo(load_vec2(&payload)?)),
        "line_to" => Ok(DrawInst::LineTo(load_vec2(&payload)?)),
        "circle" => {
            let fields = payload.records()?;
            let (centre, radius, stroke, fill) = record!(payload, fields, {
                centre => |field| load_vec2(field),
                radius => |field| field.f32(),
                stroke => |field| load_option(field, load_stroke_style),
                fill => |field| load_option(field, load_rgba),
            });
            Ok(DrawInst::Circle {
                centre,
                radius,
                stroke,
                fill,
            })
        }
        "text" => {
            let fields = payload.records()?;
            let (pos, size, align, id, text, color) = record!(payload, fields, {
                pos => |field| load_vec2(field),
                size => |field| field.f32(),
                align => |field| load_text_align(field),
                id => |field| load_option(field, |node| Ok(Box::from(node.string()?))),
                text => |field| Ok(Box::from(field.string()?)),
                color => |field| load_rgba(field),
            });
            Ok(DrawInst::Text {
                pos,
                size,
                align,
                id,
                text,
                color,
            })
        }
        other => Err(node.error(format!("unknown `DrawInst` variant `{other}`"))),
    }
}

fn load_function(
    node: &NodeCursor<'_>,
    variables: &[Variable],
    expected: Type,
) -> Result<Function, PackError> {
    let source = node.string()?;
    compile::compile(source, variables, false, true, Expected::Value(expected)).map_err(|error| {
        node.error_at(
            SourceSpan {
                start: node.span().start.saturating_add(error.offset),
                length: 0,
            },
            error.message,
        )
    })
}

fn load_text_part(
    node: &NodeCursor<'_>,
    variables: &[Variable],
    l10n: &Registry<L10nKey>,
) -> Result<TextPart, PackError> {
    let (variant, payload) = enum_variant(node, "TextPart")?;
    match variant.as_ref() {
        "literal" => Ok(TextPart::Literal(Str::Dynamic(Box::from(
            payload.string()?,
        )))),
        "l10n" => {
            let key = payload.string()?;
            let id = l10n
                .find(key)
                .ok_or_else(|| payload.error(format!("unknown localization key `{key}`")))?;
            Ok(TextPart::L10n(id))
        }
        "number" => {
            let fields = payload.records()?;
            let (expr, decimals) = record!(payload, fields, {
                expr => |field| load_function(field, variables, Type::F64),
                decimals => |field| field.u8(),
            });
            Ok(TextPart::Number { expr, decimals })
        }
        "text" => {
            let fields = payload.records()?;
            let (expr,) = record!(payload, fields, {
                expr => |field| load_function(field, variables, Type::Text),
            });
            Ok(TextPart::Text { expr })
        }
        other => Err(node.error(format!("unknown `TextPart` variant `{other}`"))),
    }
}

fn load_text_label(
    node: &NodeCursor<'_>,
    variables: &[Variable],
    l10n: &Registry<L10nKey>,
) -> Result<TextLabel, PackError> {
    let fields = node.records()?;
    let (parts,) = record!(node, fields, {
        parts => |field| load_sequence(field, |item| load_text_part(item, variables, l10n)),
    });
    Ok(TextLabel { parts })
}

fn load_labels(
    node: &NodeCursor<'_>,
    params: &[ModelParam],
    l10n: &Registry<L10nKey>,
) -> Result<Vec<(Box<str>, TextLabel)>, PackError> {
    let variables: Vec<Variable> = crate::expression::parameter_variables(
        params.iter().map(|param| (param.name.as_str(), param.typ)),
    );
    let mut labels = load_sequence(node, |item| {
        let pair = item.sequence()?;
        if pair.len() != 2 {
            return Err(item.error(format!(
                "expected a two-element sequence for a label, found {} elements",
                pair.len()
            )));
        }
        let id: Box<str> = Box::from(pair[0].string()?);
        let label = load_text_label(&pair[1], &variables, l10n)?;
        Ok((id, label))
    })?;
    labels.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(labels)
}

fn load_symbol_port(node: &NodeCursor<'_>) -> Result<SymbolPort, PackError> {
    let fields = node.records()?;
    let (pos, direction) = record!(node, fields, {
        pos => |field| load_vec2(field),
        direction => |field| load_vec2(field),
    });
    Ok(SymbolPort { pos, direction })
}

fn load_port_group_def(node: &NodeCursor<'_>) -> Result<PortGroupDef, PackError> {
    let fields = node.records()?;
    let (merge_group, main_port) = record!(node, fields, {
        merge_group => |field| field.u16(),
        main_port => |field| field.u16(),
    });
    Ok(PortGroupDef {
        merge_group,
        main_port,
    })
}

/// Bounding box of the embedded drawing and its port anchors.
fn symbol_bounds(shape: &SymbolShape, ports: &[SymbolPort]) -> Result<Rect, Box<str>> {
    let mut min = Vec2::new(f32::INFINITY, f32::INFINITY);
    let mut max = Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut any = false;
    let mut grow = |x: f32, y: f32| -> Result<(), Box<str>> {
        if !x.is_finite() || !y.is_finite() {
            return Err(Box::from("drawing contains a non-finite coordinate"));
        }
        any = true;
        min.x = min.x.min(x);
        min.y = min.y.min(y);
        max.x = max.x.max(x);
        max.y = max.y.max(y);
        Ok(())
    };
    for inst in &shape.draw_insts {
        match inst {
            DrawInst::BeginPath { .. } | DrawInst::EndPath => {}
            DrawInst::BrIf { .. } => {}
            DrawInst::MoveTo(point) | DrawInst::LineTo(point) => grow(point.x, point.y)?,
            DrawInst::Circle { centre, radius, .. } => {
                if !radius.is_finite() || *radius < 0.0 {
                    return Err(Box::from("circle radius must be finite and non-negative"));
                }
                grow(centre.x - radius, centre.y - radius)?;
                grow(centre.x + radius, centre.y + radius)?;
            }
            DrawInst::Text { pos, size, .. } => {
                if !size.is_finite() || *size < 0.0 {
                    return Err(Box::from("text size must be finite and non-negative"));
                }
                grow(pos.x - size, pos.y - size)?;
                grow(pos.x + size, pos.y + size)?;
            }
        }
    }
    for port in ports {
        grow(port.pos.x, port.pos.y)?;
        grow(port.direction.x, port.direction.y)?;
    }
    if !any || !min.x.is_finite() || !min.y.is_finite() || !max.x.is_finite() || !max.y.is_finite()
    {
        return Err(Box::from("drawing and ports produce no finite bounds"));
    }
    Ok(Rect { min, max })
}
