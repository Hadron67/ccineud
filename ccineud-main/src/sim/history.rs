//! The history ring: one statistic sample per simulation second.
//!
//! Samples are runtime state (never saved). The ring keeps the most recent
//! `HISTORY_CAPACITY` seconds; a request filters it by simulation time.

use std::collections::VecDeque;

use ccineud_common::proto::{HistoryRange, HistorySample};

/// Seconds of history kept per document (ten minutes).
pub const HISTORY_CAPACITY: usize = 600;

/// Samples per simulation second (the 0.1 s step).
pub const STEPS_PER_SAMPLE: u64 = 10;

/// One document's history ring.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HistoryRing {
    samples: VecDeque<HistorySample>,
    capacity: usize,
}

impl HistoryRing {
    /// An empty ring with the given capacity.
    pub fn with_capacity(capacity: usize) -> HistoryRing {
        HistoryRing {
            samples: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Pushes one sample, dropping the oldest beyond the capacity.
    pub fn push(&mut self, sim_time: f64, values: Vec<f32>) {
        if self.capacity == 0 {
            self.capacity = HISTORY_CAPACITY;
        }
        if self.samples.len() >= self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(HistorySample { sim_time, values });
    }

    /// Number of samples.
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Whether no sample is stored.
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// The samples inside a range, oldest first.
    pub fn range(&self, range: HistoryRange) -> Vec<HistorySample> {
        let (from, to) = if range.from_sim <= range.to_sim {
            (range.from_sim, range.to_sim)
        } else {
            (range.to_sim, range.from_sim)
        };
        self.samples
            .iter()
            .filter(|sample| sample.sim_time >= from && sample.sim_time <= to)
            .cloned()
            .collect()
    }

    /// All samples, oldest first.
    pub fn samples(&self) -> impl Iterator<Item = &HistorySample> {
        self.samples.iter()
    }
}
