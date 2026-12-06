//! SCAFFOLDING ITEM
//!
//! Single-line symbols of the first content pack.
//!
//! Symbols are authored as flat vector primitives; embedded text uses
//! localization keys or parameter/state references so that a symbol never
//! contains a hard-coded name. Every symbol that belongs to an element or a line
//! exposes one anchor per external port.

use crate::registry::symbol::OneLineSymbolDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the symbol table.
///
/// Expected contents: bus bar, branch, transformer, converter, breaker,
/// grounding point, generator, load and the line symbol, each with an
/// unconditional fallback variant; state-dependent variants (open/closed,
/// energised/de-energised, faulted) come later in the variant list.
pub(super) fn build(l10n: &Registry<L10nKey>) -> Result<Registry<OneLineSymbolDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one OneLineSymbolDef per symbol.
    builder.finish().map_err(ContentError::from)
}
