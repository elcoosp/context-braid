//! Budget assertions usable in tests (M17 T3, `docs/milestones/M17.md`):
//!
//! > **T3.** Add budget assertions usable in tests (e.g. "snapshot rebuild
//! > p95 < 30 ms").
//!
//! The assertion reads the recorded p95 of an unlabeled histogram metric and
//! fails with the measured value in the message, so a regression report
//! names the number that broke the budget.

use anyhow::{Context, Result};
use std::sync::Arc;

use super::MetricsRegistry;

/// Asserts that the recorded p95 of `name` stays under `budget_ms` (M17 T3).
///
/// # Errors
///
/// Returns an error when the metric has no observations yet, or when the
/// measured p95 exceeds `budget_ms` (the message carries the measured p95).
pub fn assert_p95_under_ms(
    registry: &Arc<MetricsRegistry>,
    name: &str,
    budget_ms: f64,
) -> Result<f64> {
    let p95 = registry
        .p95_ms(name)
        .with_context(|| format!("metric {name} has no recorded observations yet"))?;
    anyhow::ensure!(
        p95 <= budget_ms,
        "budget violated for {name}: p95 {p95:.3} ms > {budget_ms:.3} ms (M17 T3)"
    );
    Ok(p95)
}

/// The milestone's worked example, runnable against any registry: the
/// snapshot-rebuild budget pinned by M17 T3.
pub const SNAPSHOT_REBUILD_P95_BUDGET_MS: f64 = 30.0;

#[cfg(test)]
mod tests {
    use super::assert_p95_under_ms;
    use crate::metrics::{MetricsRegistry, SNAPSHOT_REBUILD_MS};
    use std::sync::Arc;

    /// M17 T3 — the "snapshot rebuild p95 < 30 ms" example asserts cleanly
    /// against a synthetic distribution and names the measured value when
    /// the budget is broken.
    #[test]
    fn budget_assertion_reports_measured_p95() -> anyhow::Result<()> {
        let registry = Arc::new(MetricsRegistry::new());
        // No observations yet: the assertion fails with a helpful context.
        assert!(assert_p95_under_ms(&registry, SNAPSHOT_REBUILD_MS, 30.0).is_err());
        for index in 0..100 {
            registry.record_duration_ms(SNAPSHOT_REBUILD_MS, &[], f64::from(index) / 10.0);
        }
        let p95 = assert_p95_under_ms(&registry, SNAPSHOT_REBUILD_MS, 30.0)?;
        // The log2 buckets from 8 ms are [8, 16): the real p95 (≈9.4 ms)
        // interpolates inside that bucket — coarse but strictly conservative
        // for budget checking (the estimate may overshoot, never undershoot
        // the bucket that holds the true value).
        assert!(
            (8.0..16.0).contains(&p95),
            "p95 in the [8,16) bucket: {p95}"
        );
        let over_budget = assert_p95_under_ms(&registry, SNAPSHOT_REBUILD_MS, 8.0);
        assert!(over_budget.is_err(), "an over-budget p95 must fail");
        assert!(
            over_budget
                .as_ref()
                .is_err_and(|err| err.to_string().contains("p95")),
            "the failure names the measured p95: {over_budget:?}"
        );
        Ok(())
    }
}
