//! Content sources for tests that need the registry to change between loads.
//!
//! The product only reloads content while the workspace is empty, so a
//! different registry always reaches a fresh set of sessions. `IT-REG-022`
//! exercises exactly that lifecycle with a source that hands out a second
//! registry on the reload.

use std::sync::atomic::{AtomicUsize, Ordering};

use ccineud_common::registry::Registry;
use ccineud_main::error::ContentError;
use ccineud_main::runtime::ContentSource;

/// Hands out registries in order; the last one repeats.
#[derive(Debug)]
pub struct AlternatingContent {
    registries: Vec<Registry>,
    loads: AtomicUsize,
}

impl AlternatingContent {
    /// Wraps the registries to hand out, in load order.
    pub fn new(registries: Vec<Registry>) -> AlternatingContent {
        assert!(!registries.is_empty(), "at least one registry is required");
        AlternatingContent {
            registries,
            loads: AtomicUsize::new(0),
        }
    }

    /// The number of loads served so far.
    pub fn loads(&self) -> usize {
        self.loads.load(Ordering::Relaxed)
    }
}

impl ContentSource for AlternatingContent {
    fn load(&self) -> Result<Registry, ContentError> {
        let load = self.loads.fetch_add(1, Ordering::Relaxed);
        let index = load.min(self.registries.len() - 1);
        Ok(self.registries[index].clone())
    }
}
