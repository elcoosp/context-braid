//! The soak half of the M28 rig (`docs/milestones/M28.md`): process-gauge
//! sampling (RSS, open fds, thread count) and the growth budget that fails a
//! soak run on more than 5 %/h growth after warm-up (M28 T1/A1).
//!
//! The nightly job drives a long run through [`SoakRun::record`] and
//! [`SoakRun::evaluate`]; unit tests pin the math on short, deterministic
//! sample lists. Gauges are read from the live process via the M17
//! `metrics::process` seam — absent gauges are recorded as `None` and never
//! guessed (INV-15: honest state), so non-Linux runs degrade to the metrics
//! they can see instead of reporting a fake zero.

use std::collections::BTreeMap;

use crate::metrics::process;

/// One soak sample: wall-clock position (from the injected clock, so runs
/// are reproducible) plus the process gauges captured there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessSample {
    /// Epoch milliseconds of the capture (fake clock in tests).
    pub at_ms: u64,
    /// Resident set size in bytes, `None` when the platform cannot answer.
    pub rss_bytes: Option<u64>,
    /// Open file descriptors, `None` when the platform cannot answer.
    pub open_fds: Option<u64>,
    /// Live threads, `None` when the platform cannot answer.
    pub thread_count: Option<u64>,
}

impl ProcessSample {
    /// Captures the current process gauges at `at_ms`.
    #[must_use]
    pub fn capture(at_ms: u64) -> Self {
        Self {
            at_ms,
            rss_bytes: process::rss_bytes(),
            open_fds: process::open_fds(),
            thread_count: thread_count(),
        }
    }
}

/// Live thread count from `/proc/self/status`, or `None` off-Linux.
#[must_use]
pub fn thread_count() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Threads:") {
            return rest.trim().parse::<u64>().ok();
        }
    }
    None
}

/// The soak growth budget (M28 T1: "fail on growth > 5 %/h after warm-up").
#[derive(Debug, Clone, Copy)]
pub struct SoakBudget {
    /// Maximum tolerated fractional growth per hour (0.05 = 5 %/h).
    pub max_growth_per_hour: f64,
    /// Warm-up window: samples inside it are excluded from the baseline so
    /// allocator ramp-up does not read as a leak.
    pub warmup_ms: u64,
}

impl SoakBudget {
    /// The roadmap budget: 5 %/h with a 10-minute warm-up.
    #[must_use]
    pub fn roadmap_default() -> Self {
        Self {
            max_growth_per_hour: 0.05,
            warmup_ms: 600_000,
        }
    }
}

/// One budget breach: which metric grew how fast.
#[derive(Debug, Clone, PartialEq)]
pub struct SoakViolation {
    /// `"rss"`, `"fds"` or `"threads"`.
    pub metric: &'static str,
    /// Extrapolated fractional growth per hour between baseline and last sample.
    pub growth_per_hour: f64,
    /// The budget that tripped.
    pub budget: f64,
}

/// An in-progress soak: samples in time order.
#[derive(Debug, Default)]
pub struct SoakRun {
    samples: Vec<ProcessSample>,
}

impl SoakRun {
    /// An empty run.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one sample (callers keep them ordered by `at_ms`).
    pub fn record(&mut self, sample: ProcessSample) {
        self.samples.push(sample);
    }

    /// The recorded samples (for reports).
    #[must_use]
    pub fn samples(&self) -> &[ProcessSample] {
        &self.samples
    }

    /// Evaluates the budget: the baseline is the first sample at or after the
    /// warm-up window; every gauge present on both ends is compared against
    /// the last sample, its fractional growth extrapolated to per-hour.
    /// Gauges absent on either end are skipped (INV-15), not treated as zero.
    #[must_use]
    pub fn evaluate(&self, budget: &SoakBudget) -> Vec<SoakViolation> {
        let Some(&baseline) = self.samples.iter().find(|s| s.at_ms >= budget.warmup_ms) else {
            return Vec::new();
        };
        let Some(&last) = self.samples.last() else {
            return Vec::new();
        };
        let elapsed_ms = last.at_ms.saturating_sub(baseline.at_ms);
        if elapsed_ms == 0 {
            return Vec::new();
        }
        // Hour fraction of the elapsed window (ms); u32 covers ~49 days.
        let hours = f64::from(u32::try_from(elapsed_ms).unwrap_or(u32::MAX)) / 3_600_000.0;
        let mut violations = Vec::new();
        for (metric, first, final_value) in [
            ("rss", baseline.rss_bytes, last.rss_bytes),
            ("fds", baseline.open_fds, last.open_fds),
            ("threads", baseline.thread_count, last.thread_count),
        ] {
            let (Some(first), Some(final_value)) = (first, final_value) else {
                continue;
            };
            if first == 0 || final_value <= first {
                continue;
            }
            let growth_per_hour = f64::from(u32::try_from(final_value - first).unwrap_or(u32::MAX))
                / f64::from(u32::try_from(first).unwrap_or(u32::MAX))
                / hours;
            if growth_per_hour > budget.max_growth_per_hour {
                violations.push(SoakViolation {
                    metric,
                    growth_per_hour,
                    budget: budget.max_growth_per_hour,
                });
            }
        }
        violations
    }

    /// Compact per-gauge drift summary for the report (metric → growth/h);
    /// gauges that cannot be evaluated are absent, not zero (INV-15).
    #[must_use]
    pub fn drift_summary(&self, budget: &SoakBudget) -> BTreeMap<String, f64> {
        let mut out = BTreeMap::new();
        for violation in self.evaluate(budget) {
            out.insert(violation.metric.to_string(), violation.growth_per_hour);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{ProcessSample, SoakBudget, SoakRun};

    /// A run with only warm-up samples has no baseline — nothing to judge yet.
    #[test]
    fn warmup_only_run_has_no_verdict() {
        let mut run = SoakRun::new();
        run.record(ProcessSample {
            at_ms: 0,
            rss_bytes: Some(1),
            open_fds: Some(1),
            thread_count: Some(1),
        });
        assert_eq!(
            run.evaluate(&SoakBudget::roadmap_default()),
            [] as [super::SoakViolation; 0]
        );
    }

    /// A shrinking process is not a violation (memory drops are good news).
    #[test]
    fn shrinking_gauges_pass() {
        let mut run = SoakRun::new();
        run.record(ProcessSample {
            at_ms: 600_000,
            rss_bytes: Some(50_000_000),
            open_fds: Some(120),
            thread_count: Some(30),
        });
        run.record(ProcessSample {
            at_ms: 4_200_000,
            rss_bytes: Some(30_000_000),
            open_fds: Some(80),
            thread_count: Some(30),
        });
        assert_eq!(
            run.evaluate(&SoakBudget::roadmap_default()),
            [] as [super::SoakViolation; 0]
        );
    }
}
