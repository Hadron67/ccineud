//! Content fixtures.
//!
//! A fixture owns the registry data and, when a harness is built, hands it to
//! `Game` through a `ContentSource`; only the presentation metadata is kept in
//! the harness side. Fixtures never call the semantic registry validator: that
//! is the job of `Game` at boot, exactly as in production.

use ccineud_common::registry::RegistryView;
use ccineud_common::registry::Registry;

/// The presentation metadata of a fixture (the payload of `RegistryMeta`).
#[derive(Clone, Debug, PartialEq)]
pub struct RegistryMetaView {
    /// Registry schema version.
    pub schema: u16,
    /// Content hash.
    pub content: u64,
    /// Presentation subset.
    pub view: RegistryView,
}

/// One content fixture.
#[derive(Debug)]
pub struct Fixture {
    /// Human-readable fixture name (also used in failure messages).
    pub name: &'static str,
    /// The registry data.
    pub registry: Registry,
}

impl Fixture {
    /// The first-version content pack.
    pub fn baseline() -> Fixture {
        Fixture {
            name: "baseline",
            registry: ccineud_common::content::build(),
        }
    }

    /// The content hash and schema of the fixture.
    pub fn meta(&self) -> RegistryMetaView {
        RegistryMetaView {
            schema: self.registry.schema,
            content: self.registry.content,
            view: self.registry.view(),
        }
    }

    /// The harness-side view: name and presentation metadata only.
    pub fn view(&self) -> FixtureView {
        FixtureView {
            name: self.name,
            meta: self.meta(),
        }
    }
}

/// The part of a fixture the harness keeps after handing the registry over.
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureView {
    /// Fixture name.
    pub name: &'static str,
    /// The registry metadata sent through `RegistryMeta`.
    pub meta: RegistryMetaView,
}
