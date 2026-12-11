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

use ccineud_util::str::Str;

use crate::expression::{Function, Type};

use super::{L10nKey, RegistryKey};

/// One output column of an element or line definition.
#[derive(Clone, Debug, PartialEq)]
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

/// Encoded in declaration order: `name`, `unit`, `typ`, `expr`.
impl ccineud_util::io::Encode for OutputDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.name.encode(sink)?;
        self.unit.encode(sink)?;
        self.typ.encode(sink)?;
        self.expr.encode(sink)
    }
}

impl ccineud_util::io::Decode for OutputDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(OutputDef {
            name: RegistryKey::<L10nKey>::decode(source)?,
            unit: Option::<Str>::decode(source)?,
            typ: Type::decode(source)?,
            expr: Function::decode(source)?,
        })
    }
}
