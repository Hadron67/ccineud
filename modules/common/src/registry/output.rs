//! Output columns declared by a content definition.
//!
//! An output column is a named, typed value a definition declares for every
//! instance; the expression is a single-output program over the definition's
//! formal arguments. Symbol text and variant predicates can read a column
//! through [`crate::expression::ParamSource::Output`].
//!
//! In the first version the output list is content metadata only: frames do not
//! evaluate it. A frame reports each terminal's voltage and current in the
//! fixed layout of [`crate::proto::s2c::FrameColumn`].
//!
//! Output definitions are behavior content, not runtime state: they are part of
//! the [`crate::registry::BehaviorPack`], enter its content hash, and are never
//! edited in a world. The displayed name is a [`crate::registry::RegistryKey`]
//! into the client resource pack.

use ccineud_codec::{Decode, Decoder, Error as CodecError};
use ccineud_codec_macros::Encode as DeriveEncode;
use ccineud_resources::registry::RegistryContext;
use ccineud_util::str::Str;

use crate::expression::compile::Expected;
use crate::expression::{Function, FunctionContext, Type};

use super::{L10nKey, RegistryKey};

/// One output column of an element or line definition.
#[derive(Clone, Debug, PartialEq, DeriveEncode)]
pub struct OutputDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Unit symbol, for example `"kV"`; presentation only.
    pub unit: Option<Str>,
    /// Type of the produced value; frames carry only `F64` columns in the first
    /// version.
    pub typ: Type,
    /// Program producing the value from the definition's formal arguments.
    ///
    /// It may read parameters and, for a line, the derived length. It must not
    /// read another output, so the output list has no evaluation cycle.
    pub expr: Function,
}

impl<C: FunctionContext + RegistryContext + ?Sized> Decode<C> for OutputDef {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "OutputDef")?;
        if !Decoder::field(decoder, "name")? {
            return Err(CodecError::invalid("missing field `name`"));
        }
        let name = decoder.decode::<RegistryKey<L10nKey>, C>(ctx)?;
        let unit = if Decoder::field(decoder, "unit")? {
            decoder.decode::<Option<Str>, C>(ctx)?
        } else {
            None
        };
        if !Decoder::field(decoder, "typ")? {
            return Err(CodecError::invalid("missing field `typ`"));
        }
        let typ = decoder.decode::<Type, C>(ctx)?;
        if !Decoder::field(decoder, "expr")? {
            return Err(CodecError::invalid("missing field `expr`"));
        }
        let expr = ctx.decode_function(decoder, Expected::Value(typ))?;
        Decoder::end_struct(decoder)?;
        Ok(OutputDef {
            name,
            unit,
            typ,
            expr,
        })
    }
}
