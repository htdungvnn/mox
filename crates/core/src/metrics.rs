//! End-to-end latency tracking with percentiles (SPEC §18.3).
//!
//! Samples are stored in a bounded ring so a long session never grows without
//! limit; percentiles are computed over the retained window.

use std::{collections::VecDeque, time::Duration};

use crate::subtitle::SubtitleStage;

/// Bounded reservoir of latency samples.
#[derive(Debug, Clone)]
pub struct LatencyTracker {
    capacity: usize,
    samples: VecDeque<Duration>,
    total: u64,
}

impl Default for LatencyTracker {
    fn default() -> Self {
        Self::new(512)
    }
}

impl LatencyTracker {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            samples: VecDeque::new(),
            total: 0,
        }
    }

    /// Record one sample, evicting the oldest when full.
    pub fn record(&mut self, sample: Duration) {
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        self.total += 1;
    }

    /// Number of samples ever recorded (including evicted ones).
    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Most recent sample.
    pub fn latest(&self) -> Option<Duration> {
        self.samples.back().copied()
    }

    /// Arithmetic mean of the retained window.
    pub fn average(&self) -> Option<Duration> {
        if self.samples.is_empty() {
            return None;
        }
        let sum: Duration = self.samples.iter().sum();
        Some(sum / u32::try_from(self.samples.len()).unwrap_or(u32::MAX))
    }

    /// Nearest-rank percentile (`0.5` = p50, `0.95` = p95).
    pub fn percentile(&self, fraction: f64) -> Option<Duration> {
        if self.samples.is_empty() {
            return None;
        }
        let mut sorted: Vec<Duration> = self.samples.iter().copied().collect();
        sorted.sort_unstable();
        let fraction = fraction.clamp(0.0, 1.0);
        let rank = (fraction * sorted.len() as f64).ceil() as usize;
        let index = rank.saturating_sub(1).min(sorted.len() - 1);
        Some(sorted[index])
    }

    pub fn summary(&self) -> LatencySummary {
        LatencySummary {
            count: self.len(),
            latest: self.latest(),
            average: self.average(),
            p50: self.percentile(0.50),
            p95: self.percentile(0.95),
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }
}

/// Rendered form of a tracker's statistics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LatencySummary {
    pub count: usize,
    pub latest: Option<Duration>,
    pub average: Option<Duration>,
    pub p50: Option<Duration>,
    pub p95: Option<Duration>,
}

impl LatencySummary {
    /// `p50 1.2s · p95 2.4s`, or `no samples yet`.
    pub fn label(&self) -> String {
        match (self.p50, self.p95) {
            (Some(p50), Some(p95)) => format!(
                "p50 {:.2}s · p95 {:.2}s",
                p50.as_secs_f64(),
                p95.as_secs_f64()
            ),
            _ => "no samples yet".to_owned(),
        }
    }
}

/// Latency trackers for each stage of the pipeline.
#[derive(Debug, Clone, Default)]
pub struct PipelineLatency {
    pub instant: LatencyTracker,
    pub final_: LatencyTracker,
}

impl PipelineLatency {
    /// Record the end-to-end latency of a delivered event.
    pub fn record(&mut self, stage: SubtitleStage, latency: Duration) {
        match stage {
            SubtitleStage::Instant => self.instant.record(latency),
            SubtitleStage::Final => self.final_.record(latency),
        }
    }

    pub fn for_stage(&self, stage: SubtitleStage) -> &LatencyTracker {
        match stage {
            SubtitleStage::Instant => &self.instant,
            SubtitleStage::Final => &self.final_,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn percentiles_use_nearest_rank() {
        let mut tracker = LatencyTracker::new(100);
        for value in [10, 20, 30, 40, 50] {
            tracker.record(ms(value));
        }
        assert_eq!(tracker.percentile(0.5), Some(ms(30)));
        assert_eq!(tracker.percentile(0.95), Some(ms(50)));
        assert_eq!(tracker.percentile(1.0), Some(ms(50)));
        assert_eq!(tracker.latest(), Some(ms(50)));
        assert_eq!(tracker.average(), Some(ms(30)));
    }

    #[test]
    fn ring_is_bounded_but_counts_every_sample() {
        let mut tracker = LatencyTracker::new(3);
        for value in 1..=10 {
            tracker.record(ms(value));
        }
        assert_eq!(tracker.len(), 3);
        assert_eq!(tracker.total(), 10);
        assert_eq!(tracker.percentile(0.5), Some(ms(9)));
    }

    #[test]
    fn empty_tracker_has_no_summary_values() {
        let tracker = LatencyTracker::default();
        assert!(tracker.is_empty());
        assert_eq!(tracker.percentile(0.5), None);
        assert_eq!(tracker.summary().label(), "no samples yet");
    }

    #[test]
    fn stages_are_tracked_separately() {
        let mut latency = PipelineLatency::default();
        latency.record(SubtitleStage::Instant, ms(300));
        latency.record(SubtitleStage::Final, ms(1200));
        latency.record(SubtitleStage::Final, ms(1800));
        assert_eq!(latency.instant.summary().count, 1);
        assert_eq!(latency.final_.summary().p50, Some(ms(1200)));
        assert_eq!(latency.final_.summary().p95, Some(ms(1800)));
    }
}
