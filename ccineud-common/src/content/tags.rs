//! Tag definitions: the coarse categories rules and the UI dispatch on.
//!
//! Tags are deliberately few and stable. A rule targets tags, never element
//! definitions, so adding an element with an existing tag set needs no rule
//! change.

use crate::registry::tag::TagDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::{lookup, ContentError};

/// Builds the tag table.
pub(super) fn build(l10n: &Registry<L10nKey>) -> Result<Registry<TagDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    builder.add(
        "tag.role.device",
        TagDef {
            desc: lookup(l10n, "l10n.tag.device.desc")?,
        },
    );
    builder.finish().map_err(ContentError::from)
}
