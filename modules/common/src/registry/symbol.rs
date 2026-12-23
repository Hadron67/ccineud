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
use ccineud_util::math::{Rect, Vec2};
use ccineud_util::str::Str;

use crate::expression::{Expected, Function, Type, Variable};
use crate::math::{load_rgba, load_vec2_f32};
use crate::read_at;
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
        path: &str,
        l10n: &Registry<L10nKey>,
    ) -> Result<OneLineModelDef, PackError> {
        let (model, labels_node) = match node.kind() {
            NodeKind::Svg => {
                let svg = node.svg()?;
                let model = crate::resource_models::one_line_model_from_svg(svg, l10n).map_err(
                    |error| {
                        node.error_at(
                            SourceSpan {
                                start: error.offset,
                                length: 0,
                            },
                            format!("{path}: {}", error.message),
                        )
                    },
                )?;
                (model, None)
            }
            NodeKind::Records => {
                let (
                    drawing_node,
                    params_node,
                    labels_node,
                    ports_node,
                    port_group_node,
                    port_group_def_node,
                ) = record_fields!(
                    node,
                    path,
                    required [drawing, params, labels, ports, port_group, port_group_def],
                    optional []
                )?;
                let drawing = load_symbol_shape(&drawing_node, &format!("{path}.drawing"))?;
                let params = super::load_sequence(
                    &params_node,
                    &format!("{path}.params"),
                    ModelParam::load,
                )?;
                let labels = load_labels(&labels_node, &format!("{path}.labels"), &params, l10n)?;
                let ports =
                    super::load_sequence(&ports_node, &format!("{path}.ports"), load_symbol_port)?;
                let port_group = super::load_sequence(
                    &port_group_node,
                    &format!("{path}.port_group"),
                    |item, item_path| read_at(item, item_path, item.u16()),
                )?;
                let port_group_def = super::load_sequence(
                    &port_group_def_node,
                    &format!("{path}.port_group_def"),
                    load_port_group_def,
                )?;
                let model = OneLineModelDef::finish(
                    drawing,
                    params,
                    labels,
                    ports,
                    port_group,
                    port_group_def,
                )
                .map_err(|message| node.error(format!("{path}: {message}")))?;
                (model, Some(labels_node))
            }
            other => {
                return Err(node.error(format!(
                    "{path}: expected an SVG node or a record for `OneLineModelDef`, found {other}"
                )))
            }
        };
        if let Err((field, message)) = model.check_references(l10n) {
            let message = match field {
                Some(field) => format!("{path}.{field}: {message}"),
                None => format!("{path}: {message}"),
            };
            return Err(match (field, labels_node) {
                (Some("labels"), Some(cursor)) => cursor.error(message),
                _ => node.error(message),
            });
        }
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

fn load_stroke_style(node: &NodeCursor<'_>, path: &str) -> Result<StrokeStyle, PackError> {
    let (color, width) = record_fields!(node, path, required [color, width], optional [])?;
    Ok(StrokeStyle {
        color: load_rgba(&color, &format!("{path}.color"))?,
        width: read_at(&width, &format!("{path}.width"), width.f32())?,
    })
}

fn load_text_align(node: &NodeCursor<'_>, path: &str) -> Result<TextAlign, PackError> {
    let text = super::load_string(node, path)?;
    match text {
        "left" => Ok(TextAlign::Left),
        "center" => Ok(TextAlign::Center),
        "right" => Ok(TextAlign::Right),
        other => Err(node.error(format!("{path}: unknown variant `{other}` of `TextAlign`"))),
    }
}

fn load_symbol_shape(node: &NodeCursor<'_>, path: &str) -> Result<SymbolShape, PackError> {
    let (draw_insts,) = record_fields!(node, path, required [draw_insts], optional [])?;
    let draw_insts =
        super::load_sequence(&draw_insts, &format!("{path}.draw_insts"), load_draw_inst)?;
    SymbolShape::finish(draw_insts).map_err(|message| node.error(format!("{path}: {message}")))
}

fn load_draw_inst(node: &NodeCursor<'_>, path: &str) -> Result<DrawInst, PackError> {
    if node.kind() == NodeKind::Str {
        let text = super::load_string(node, path)?;
        return match text {
            "end_path" => Ok(DrawInst::EndPath),
            other => Err(node.error(format!("{path}: unknown variant `{other}` of `DrawInst`"))),
        };
    }
    let (variant, payload) = crate::load_enum_variant(node, path, "DrawInst")?;
    let variant_path = format!("{path}.{variant}");
    match variant.as_ref() {
        "br_if" => {
            let (condition, target) = record_fields!(
                &payload,
                &variant_path,
                required [condition, target],
                optional []
            )?;
            Ok(DrawInst::BrIf {
                condition: read_at(
                    &condition,
                    &format!("{variant_path}.condition"),
                    condition.u16(),
                )?,
                target: read_at(&target, &format!("{variant_path}.target"), target.u32())?,
            })
        }
        "begin_path" => {
            let (stroke, fill) = record_fields!(
                &payload,
                &variant_path,
                required [stroke, fill],
                optional []
            )?;
            Ok(DrawInst::BeginPath {
                stroke: crate::load_option(
                    &stroke,
                    &format!("{variant_path}.stroke"),
                    load_stroke_style,
                )?,
                fill: crate::load_option(&fill, &format!("{variant_path}.fill"), load_rgba)?,
            })
        }
        "move_to" => Ok(DrawInst::MoveTo(load_vec2_f32(&payload, &variant_path)?)),
        "line_to" => Ok(DrawInst::LineTo(load_vec2_f32(&payload, &variant_path)?)),
        "circle" => {
            let (centre, radius, stroke, fill) = record_fields!(
                &payload,
                &variant_path,
                required [centre, radius, stroke, fill],
                optional []
            )?;
            Ok(DrawInst::Circle {
                centre: load_vec2_f32(&centre, &format!("{variant_path}.centre"))?,
                radius: read_at(&radius, &format!("{variant_path}.radius"), radius.f32())?,
                stroke: crate::load_option(
                    &stroke,
                    &format!("{variant_path}.stroke"),
                    load_stroke_style,
                )?,
                fill: crate::load_option(&fill, &format!("{variant_path}.fill"), load_rgba)?,
            })
        }
        "text" => {
            let (pos, size, align, id, text, color) = record_fields!(
                &payload,
                &variant_path,
                required [pos, size, align, id, text, color],
                optional []
            )?;
            Ok(DrawInst::Text {
                pos: load_vec2_f32(&pos, &format!("{variant_path}.pos"))?,
                size: read_at(&size, &format!("{variant_path}.size"), size.f32())?,
                align: load_text_align(&align, &format!("{variant_path}.align"))?,
                id: crate::load_option(&id, &format!("{variant_path}.id"), |node, path| {
                    Ok(Box::from(super::load_string(node, path)?))
                })?,
                text: Box::from(super::load_string(&text, &format!("{variant_path}.text"))?),
                color: load_rgba(&color, &format!("{variant_path}.color"))?,
            })
        }
        other => Err(node.error(format!("{path}: unknown variant `{other}` of `DrawInst`"))),
    }
}

fn load_text_part(
    node: &NodeCursor<'_>,
    path: &str,
    variables: &[Variable],
    l10n: &Registry<L10nKey>,
) -> Result<TextPart, PackError> {
    let (variant, payload) = crate::load_enum_variant(node, path, "TextPart")?;
    let variant_path = format!("{path}.{variant}");
    match variant.as_ref() {
        "literal" => Ok(TextPart::Literal(Str::Dynamic(Box::from(
            super::load_string(&payload, &variant_path)?,
        )))),
        "l10n" => Ok(TextPart::L10n(super::load_registry_id::<L10nKey>(
            &payload,
            &variant_path,
            Some(l10n),
            "l10n",
        )?)),
        "number" => {
            let (expr, decimals) =
                record_fields!(&payload, &variant_path, required [expr, decimals], optional [])?;
            Ok(TextPart::Number {
                expr: Function::load(
                    &expr,
                    &format!("{variant_path}.expr"),
                    variables,
                    false,
                    true,
                    Expected::Value(Type::F64),
                )?,
                decimals: read_at(
                    &decimals,
                    &format!("{variant_path}.decimals"),
                    decimals.u8(),
                )?,
            })
        }
        "text" => {
            let (expr,) = record_fields!(&payload, &variant_path, required [expr], optional [])?;
            Ok(TextPart::Text {
                expr: Function::load(
                    &expr,
                    &format!("{variant_path}.expr"),
                    variables,
                    false,
                    true,
                    Expected::Value(Type::Text),
                )?,
            })
        }
        other => Err(node.error(format!("{path}: unknown variant `{other}` of `TextPart`"))),
    }
}

fn load_text_label(
    node: &NodeCursor<'_>,
    path: &str,
    variables: &[Variable],
    l10n: &Registry<L10nKey>,
) -> Result<TextLabel, PackError> {
    let (parts,) = record_fields!(node, path, required [parts], optional [])?;
    let parts = super::load_sequence(&parts, &format!("{path}.parts"), |item, item_path| {
        load_text_part(item, item_path, variables, l10n)
    })?;
    Ok(TextLabel { parts })
}

fn load_labels(
    node: &NodeCursor<'_>,
    path: &str,
    params: &[ModelParam],
    l10n: &Registry<L10nKey>,
) -> Result<Vec<(Box<str>, TextLabel)>, PackError> {
    let variables: Vec<Variable> = crate::expression::parameter_variables(
        params.iter().map(|param| (param.name.as_str(), param.typ)),
    );
    let mut labels = super::load_sequence(node, path, |item, item_path| {
        let pair = read_at(item, item_path, item.sequence())?;
        if pair.len() != 2 {
            return Err(item.error(format!(
                "{item_path}: expected a two-element sequence for a label, found {} elements",
                pair.len()
            )));
        }
        let id: Box<str> = Box::from(super::load_string(&pair[0], &format!("{item_path}[0]"))?);
        let label = load_text_label(&pair[1], &format!("{item_path}[1]"), &variables, l10n)?;
        Ok((id, label))
    })?;
    labels.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(labels)
}

fn load_symbol_port(node: &NodeCursor<'_>, path: &str) -> Result<SymbolPort, PackError> {
    let (pos, direction) = record_fields!(node, path, required [pos, direction], optional [])?;
    Ok(SymbolPort {
        pos: load_vec2_f32(&pos, &format!("{path}.pos"))?,
        direction: load_vec2_f32(&direction, &format!("{path}.direction"))?,
    })
}

fn load_port_group_def(node: &NodeCursor<'_>, path: &str) -> Result<PortGroupDef, PackError> {
    let (merge_group, main_port) =
        record_fields!(node, path, required [merge_group, main_port], optional [])?;
    Ok(PortGroupDef {
        merge_group: read_at(
            &merge_group,
            &format!("{path}.merge_group"),
            merge_group.u16(),
        )?,
        main_port: read_at(&main_port, &format!("{path}.main_port"), main_port.u16())?,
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
