//! Output columns declared by a content definition.
//!
//! An output column is a named, typed value a definition produces for every
//! instance. Frames carry one `f64` per column in this declaration order; the
//! expression is a single-output program over the definition's formal arguments.
//! Symbol text and variant predicates read a column through
//! [`crate::expression::ParamSource::Output`].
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
