//! Single-line diagram models: drawing metadata, port anchors and labels.
//!
//! A model belongs to the client's [`crate::registry::ResourcePack`] and is
//! keyed by the SVG file stem. The drawing instructions live in the resource
//! layer's `symbol_shape` table parsed from the same SVG file; the model holds
//! the drawing slot, text label overrides, port anchors, parameter declarations
//! and port grouping.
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
use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use ccineud_resources::registry::{RegistryContext, RegistryId};
use ccineud_resources::shape::SymbolShape;
use ccineud_util::math::{Rect, Vec2};
use ccineud_util::str::Str;

use crate::expression::compile::Expected;
use crate::expression::{Function, FunctionContext, Type};
use crate::registry::model::ModelParam;

use super::L10nKey;

/// One part of a symbol text label.
///
/// A label is composed at draw time: literals are copied unchanged, localized
/// parts resolve through the localized table, and expression parts are
/// evaluated and formatted. The expression language therefore never
/// concatenates strings by itself.
#[derive(Clone, Debug, PartialEq, DeriveEncode)]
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
#[derive(Clone, Debug, PartialEq, DeriveEncode)]
pub struct OneLineModelDef {
    /// Drawing table slot of this model's [`SymbolShape`].
    pub drawing: RegistryId<SymbolShape>,
    /// Text part overrides keyed by SVG text element `id`, sorted by `id`.
    pub labels: Vec<(Box<str>, TextLabel)>,
    /// Port anchors, one per declared port, ordered by port index.
    pub ports: Vec<SymbolPort>,
    /// Bounding box computed from the referenced drawing and the port anchors.
    pub bounds: Rect,
    /// Behavior parameters the model's expressions read, in model order.
    pub params: Vec<ModelParam>,
    /// Port group index of each external port, in port order.
    pub port_group: Vec<u16>,
    /// Merge groups and main ports of the port groups, indexed by group index.
    pub port_group_def: Vec<PortGroupDef>,
}

impl<C: FunctionContext + RegistryContext + ?Sized> Decode<C> for TextPart {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_enum(decoder, "TextPart")?;
        if Decoder::variant(decoder, "literal")?.is_some() {
            let text = decoder.decode::<Str, C>(ctx)?;
            Decoder::end_enum(decoder)?;
            return Ok(TextPart::Literal(text));
        }
        if Decoder::variant(decoder, "l10n")?.is_some() {
            let id = decoder.decode::<RegistryId<L10nKey>, C>(ctx)?;
            Decoder::end_enum(decoder)?;
            return Ok(TextPart::L10n(id));
        }
        if Decoder::variant(decoder, "number")?.is_some() {
            Decoder::begin_struct(decoder, "Number")?;
            if !Decoder::field(decoder, "expr")? {
                return Err(CodecError::invalid("missing field `expr`"));
            }
            let expr = ctx.decode_function(decoder, Expected::Value(Type::F64))?;
            if !Decoder::field(decoder, "decimals")? {
                return Err(CodecError::invalid("missing field `decimals`"));
            }
            let decimals = decoder.decode::<u8, C>(ctx)?;
            Decoder::end_struct(decoder)?;
            Decoder::end_enum(decoder)?;
            return Ok(TextPart::Number { expr, decimals });
        }
        if Decoder::variant(decoder, "text")?.is_some() {
            Decoder::begin_struct(decoder, "Text")?;
            if !Decoder::field(decoder, "expr")? {
                return Err(CodecError::invalid("missing field `expr`"));
            }
            let expr = ctx.decode_function(decoder, Expected::Value(Type::Text))?;
            Decoder::end_struct(decoder)?;
            Decoder::end_enum(decoder)?;
            return Ok(TextPart::Text { expr });
        }
        Decoder::end_enum(decoder)?;
        Err(CodecError::invalid("unknown TextPart variant"))
    }
}

impl<C: FunctionContext + RegistryContext + ?Sized> Decode<C> for OneLineModelDef {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "OneLineModelDef")?;
        if !Decoder::field(decoder, "drawing")? {
            return Err(CodecError::invalid("missing field `drawing`"));
        }
        let drawing = decoder.decode::<RegistryId<SymbolShape>, C>(ctx)?;
        if !Decoder::field(decoder, "labels")? {
            return Err(CodecError::invalid("missing field `labels`"));
        }
        let labels = decoder.decode::<Vec<(Box<str>, TextLabel)>, C>(ctx)?;
        if !Decoder::field(decoder, "ports")? {
            return Err(CodecError::invalid("missing field `ports`"));
        }
        let ports = decoder.decode::<Vec<SymbolPort>, C>(ctx)?;
        if !Decoder::field(decoder, "bounds")? {
            return Err(CodecError::invalid("missing field `bounds`"));
        }
        let bounds = decoder.decode::<Rect, C>(ctx)?;
        if !Decoder::field(decoder, "params")? {
            return Err(CodecError::invalid("missing field `params`"));
        }
        let params = decoder.decode::<Vec<ModelParam>, C>(ctx)?;
        if !Decoder::field(decoder, "port_group")? {
            return Err(CodecError::invalid("missing field `port_group`"));
        }
        let port_group = decoder.decode::<Vec<u16>, C>(ctx)?;
        if !Decoder::field(decoder, "port_group_def")? {
            return Err(CodecError::invalid("missing field `port_group_def`"));
        }
        let port_group_def = decoder.decode::<Vec<PortGroupDef>, C>(ctx)?;
        Decoder::end_struct(decoder)?;
        if ports.len() != port_group.len() || port_group_def.len() > ports.len() {
            return Err(CodecError::invalid(
                "port group table does not match the port list",
            ));
        }
        let mut used = vec![false; port_group_def.len()];
        for (port_index, group) in port_group.iter().enumerate() {
            let index = usize::from(*group);
            if index >= port_group_def.len() {
                return Err(CodecError::invalid("port group index is out of range"));
            }
            used[index] = true;
            if port_index == usize::from(port_group_def[index].main_port) {
                continue;
            }
            let main = usize::from(port_group_def[index].main_port);
            if main >= ports.len() || port_group[main] != *group {
                return Err(CodecError::invalid("port group main port is inconsistent"));
            }
        }
        if used.iter().any(|used| !used) {
            return Err(CodecError::invalid("port group is unused"));
        }
        let mut names: Vec<&str> = Vec::with_capacity(params.len());
        for param in &params {
            if param.name.as_str().is_empty()
                || names.iter().any(|name| *name == param.name.as_str())
            {
                return Err(CodecError::invalid(
                    "model parameter name is empty or duplicated",
                ));
            }
            names.push(param.name.as_str());
        }
        Ok(OneLineModelDef {
            drawing,
            labels,
            ports,
            bounds,
            params,
            port_group,
            port_group_def,
        })
    }
}
