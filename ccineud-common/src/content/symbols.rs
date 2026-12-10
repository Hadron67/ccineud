//! Single-line symbols of the first content pack.
//!
//! Symbols are authored as flat vector primitives; embedded text is a
//! [`crate::registry::symbol::TextLabel`] of localization keys and typed value
//! expressions so that a symbol never contains a hard-coded name. Every symbol
//! that belongs to an element or a line exposes one anchor per external port.

use crate::math::{Rect, Vec2};
use crate::registry::symbol::{DrawInst, OneLineSymbolDef, SymbolPort, SymbolShape, SymbolVariant};
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::{lookup, ContentError};

/// Builds the symbol table.
///
/// The first skeleton defines one two-port generic symbol; per-device art and
/// state variants are content work recorded in `doc/todo.md`.
pub(super) fn build(l10n: &Registry<L10nKey>) -> Result<Registry<OneLineSymbolDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    let port = |x: f32| SymbolPort {
        pos: Vec2::new(x, 0.0),
        direction: Vec2::new(if x < 0.0 { -1.0 } else { 1.0 }, 0.0),
        phase_group: 0,
        phase_group_port_priority: 0,
    };
    builder.add(
        "symbol.generic",
        OneLineSymbolDef {
            name: lookup(l10n, "l10n.symbol.generic.name")?,
            variants: vec![SymbolVariant {
                predicate: None,
                shapes: vec![SymbolShape {
                    draw_insts: vec![
                        DrawInst::BeginPath {
                            stroke: None,
                            fill: None,
                        },
                        DrawInst::EndPath,
                    ],
                }],
                ports: vec![port(-1.0), port(1.0)],
                bounds: Rect::from_corners(Vec2::new(-1.0, -0.5), Vec2::new(1.0, 0.5)),
            }],
        },
    );
    builder.finish().map_err(ContentError::from)
}
