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

use ccineud_codec_macros::{
    Decode as DeriveDecode, Encode as DeriveEncode, SemanticHash as DeriveSemanticHash,
};
use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::PackError;
use ccineud_util::str::Str;

use crate::expression::{Expected, Function, Type, Variable};

use super::{L10nKey, RegistryKey};

impl OutputDef {
    /// Loads one output column record. The expression is compiled with the
    /// definition's explicit variables and the caller's line-length setting.
    pub fn load(
        node: &NodeCursor<'_>,
        path: &str,
        variables: &[Variable],
        line_length: bool,
    ) -> Result<OutputDef, PackError> {
        let (name, typ, expr, unit) = record_fields!(
            node,
            path,
            required [name, typ, expr],
            optional [unit]
        )?;
        let name = super::load_registry_key(&name, &format!("{path}.name"))?;
        let typ = Type::load(&typ, &format!("{path}.typ"))?;
        let unit = match unit {
            Some(unit) => crate::load_option(&unit, &format!("{path}.unit"), |node, path| {
                super::load_str(node, path)
            })?,
            None => None,
        };
        let expr = Function::load(
            &expr,
            &format!("{path}.expr"),
            variables,
            line_length,
            false,
            Expected::Value(typ),
        )?;
        Ok(OutputDef {
            name,
            unit,
            typ,
            expr,
        })
    }
}

/// One output column of an element or line definition.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode, DeriveSemanticHash)]
pub struct OutputDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Unit symbol, for example `"kV"`; presentation only.
    #[codec(default = None)]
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
