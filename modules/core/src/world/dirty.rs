//! Per-block invalidation record.
//!
//! A block is `(cluster, channel)`. A structural change throws away the whole
//! compiled product, so it is recorded as a global flag; the block table only
//! carries the finer `Rhs`/`Numeric` levels. Every source of staleness — edits
//! and the reference-frequency update — joins into the same record, and its
//! consumers (`finish_edits` for the structure flag, `ensure_numeric` for the
//! numeric blocks) drop the entries they handled.
//!
//! # What each level rebuilds
//!
//! | change | structure | symbolic | numeric | `H_y` |
//! |:--|:--:|:--:|:--:|:--:|
//! | add/remove element or node, rewire, switch open/close, reference preference, declaration/plan skeleton, $R = 0$ boundary, $L_0$ rank/zero pattern | yes | if the pattern changed | yes | yes |
//! | `R`, `L`, `C` (not crossing a structural boundary) | | | yes | yes |
//! | `dt`, integration scheme | | | yes | yes |
//! | `omega` | | | AC blocks only | AC blocks only |
//! | `Data` source value | | | | |
//! | interface-side numeric parameter (no `K`/`C` or skeleton change) | | | | |
//!
//! The table is the result of the automatic grading, not a caller declaration.
//! `Rhs` and `None` never trigger a rebuild: `b0` is recomputed every step and
//! `Data` values are re-read when the numeric product is built. Keeping `Rhs`
//! in the table only lets `StateInfo` and logs distinguish "source value
//! changed" from "interface parameter changed"; `clear_rhs` drops those entries
//! at commit time.
//!
//! `omega` marks only the AC blocks of the affected clusters; the DC blocks and
//! the shared symbolic factorisation stay valid. `take_numeric` returns the
//! blocks whose coefficients must be rebuilt and consumes every entry (an `Rhs`
//! entry needs no rebuild, so it is dropped silently).

use std::collections::{BTreeMap, BTreeSet};

use crate::model::Channel;

use super::DirtyLevel;

/// Accumulated invalidation: a global structure flag plus the per-block levels.
#[derive(Clone, Debug, Default)]
pub(super) struct Dirty {
    /// The compilation itself is stale; every block is invalid.
    structure: bool,
    /// Fine-grained levels, joined by `max`. Empty while `structure` is set.
    blocks: BTreeMap<(u32, Channel), DirtyLevel>,
}

impl Dirty {
    /// Marks the compilation stale: every block is invalid.
    pub(super) fn mark_structure(&mut self) {
        self.structure = true;
        // A structural invalidation subsumes every finer level.
        self.blocks.clear();
    }

    /// Joins `level` into one block; `None` is a no-op.
    pub(super) fn join(&mut self, cluster: u32, channel: Channel, level: DirtyLevel) {
        if self.structure || level == DirtyLevel::None {
            return;
        }
        let entry = self.blocks.entry((cluster, channel)).or_default();
        *entry = (*entry).max(level);
    }

    /// Highest level over every block.
    pub(super) fn level(&self) -> DirtyLevel {
        if self.structure {
            return DirtyLevel::Structure;
        }
        self.blocks
            .values()
            .copied()
            .max()
            .unwrap_or(DirtyLevel::None)
    }

    /// Whether the compilation itself is stale.
    pub(super) fn is_structure(&self) -> bool {
        self.structure
    }

    /// Level of one block; `None` when it is not recorded.
    #[cfg(test)]
    pub(super) fn block(&self, cluster: u32, channel: Channel) -> DirtyLevel {
        if self.structure {
            return DirtyLevel::Structure;
        }
        self.blocks
            .get(&(cluster, channel))
            .copied()
            .unwrap_or(DirtyLevel::None)
    }

    /// Whether nothing is stale.
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        !self.structure && self.blocks.is_empty()
    }

    /// Drops the `Rhs` entries: source values are re-read every step, so they
    /// need no rebuild.
    pub(super) fn clear_rhs(&mut self) {
        self.blocks.retain(|_, level| level.needs_numeric());
    }

    /// Removes every entry and returns the blocks whose coefficients need a
    /// numeric rebuild. `Rhs` entries are dropped as well; they need no action.
    pub(super) fn take_numeric(&mut self) -> BTreeSet<(u32, Channel)> {
        debug_assert!(
            !self.structure,
            "a structural rebuild must run before the numeric one"
        );
        let mut blocks = BTreeSet::new();
        for (key, level) in core::mem::take(&mut self.blocks) {
            if level.needs_numeric() {
                blocks.insert(key);
            }
        }
        blocks
    }

    /// Clears every entry after a full rebuild.
    pub(super) fn clear(&mut self) {
        self.structure = false;
        self.blocks.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{Channel, Dirty, DirtyLevel};

    #[test]
    fn join_keeps_the_maximum_per_block() {
        let mut dirty = Dirty::default();
        dirty.join(0, Channel::Dc, DirtyLevel::Rhs);
        dirty.join(0, Channel::Dc, DirtyLevel::Numeric);
        dirty.join(1, Channel::Ac, DirtyLevel::Rhs);
        dirty.join(2, Channel::Ac, DirtyLevel::None);
        assert_eq!(dirty.block(0, Channel::Dc), DirtyLevel::Numeric);
        assert_eq!(dirty.block(1, Channel::Ac), DirtyLevel::Rhs);
        assert_eq!(dirty.block(2, Channel::Ac), DirtyLevel::None);
        assert_eq!(dirty.level(), DirtyLevel::Numeric);

        // Only the numeric blocks are returned; the right-hand-side entry is
        // consumed without triggering a rebuild.
        let blocks = dirty.take_numeric();
        assert_eq!(
            blocks.into_iter().collect::<Vec<_>>(),
            vec![(0, Channel::Dc)]
        );
        assert_eq!(dirty.level(), DirtyLevel::None);
    }

    #[test]
    fn clear_rhs_keeps_the_numeric_entries() {
        let mut dirty = Dirty::default();
        dirty.join(0, Channel::Dc, DirtyLevel::Rhs);
        dirty.join(1, Channel::Dc, DirtyLevel::Numeric);
        dirty.clear_rhs();
        assert_eq!(dirty.block(0, Channel::Dc), DirtyLevel::None);
        assert_eq!(dirty.block(1, Channel::Dc), DirtyLevel::Numeric);
    }

    #[test]
    fn a_structural_mark_subsumes_every_block() {
        let mut dirty = Dirty::default();
        dirty.join(0, Channel::Dc, DirtyLevel::Numeric);
        dirty.mark_structure();
        assert!(dirty.is_structure());
        assert_eq!(dirty.level(), DirtyLevel::Structure);
        assert_eq!(dirty.block(3, Channel::Ac), DirtyLevel::Structure);
        dirty.clear();
        assert!(dirty.is_empty());
        assert_eq!(dirty.level(), DirtyLevel::None);
    }
}
