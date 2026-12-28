//! Reliability SLOs (M165 T1, `docs/milestones/M165.md`): the objectives
//! `braid stats` exposes, folded from the live M17 registry and the M18
//! crash reports — measured locally, never exported (INV-08).
//!
//! > **T1.** Define SLOs measured locally (e.g. crash-free days ≥ 99.9 %,
//! > successful focus ≥ 99 %, notification delivery success ≥ 99.5 %,
//! > reconnect time p95 < 3 s) and expose them in `braid stats`.
//!
//! The four objectives the row names are the catalogue below
//! ([`SLO_CATALOGUE`]). Each folds from inputs the daemon already records or
//! can derive honestly:
//!
//! - **crash-free days** — the share of UTC days in the trailing
//!   [`CRASH_WINDOW_DAYS`] window on which no crash report was written (the
//!   M18 report directory persists across daemon restarts, so the window
//!   survives them).
//! - **successful focus** — `focus.outcome{outcome=succeeded}` over all
//!   `tab.focus` outcomes counted since the daemon started.
//! - **notification delivery success** — deliveries that reached a channel
//!   (app push or helper) over every notification decision that reached the
//!   delivery tail.
//! - **reconnect time p95** — the `client.reconnect_ms` histogram a
//!   persistent client's (app/extension/raycast) fresh handshake records
//!   against the instant its previous connection dropped.
//!
//! Every fold reports [`SloVerdict::NoData`] when its inputs are absent
//! (a fresh daemon, a platform without the interface) rather than a
//! flattering zero — INV-15's honest-absence rule applied to reliability.

use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use braid_proto::v2::{ClientRole, MetricsGetResult};

/// Counter of `tab.focus` outcomes, labeled `outcome` (`succeeded` /
/// `failed`) — the "successful focus" numerator and denominator.
pub const FOCUS_OUTCOME: &str = "focus.outcome";
/// Counter of notification decisions that reached the delivery tail but
/// could not be serialized for either channel.
pub const NOTIFY_DELIVERY_FAILED: &str = "notify.delivery_failed";
/// Histogram of a persistent client's reconnect time — fresh handshake
/// minus the instant its previous connection dropped (M165 T1 "reconnect
/// time p95 < 3 s").
pub const CLIENT_RECONNECT_MS: &str = "client.reconnect_ms";

/// The `outcome` label value for a focus that the platform accepted.
pub const OUTCOME_SUCCEEDED: &str = "succeeded";
/// The `outcome` label value for a focus the platform refused or could not
/// route.
pub const OUTCOME_FAILED: &str = "failed";

/// Crash-free days target (percent of days in the window without a crash).
pub const CRASH_FREE_DAYS_PCT_TARGET: f64 = 99.9;
/// Successful focus target (percent of `tab.focus` outcomes).
pub const FOCUS_SUCCESS_PCT_TARGET: f64 = 99.0;
/// Notification delivery success target (percent of deliveries).
pub const NOTIFY_DELIVERY_PCT_TARGET: f64 = 99.5;
/// Reconnect time target (p95, milliseconds).
pub const RECONNECT_P95_MS_TARGET: f64 = 3_000.0;
/// The trailing window the crash-free SLO folds over (days).
pub const CRASH_WINDOW_DAYS: i64 = 30;
/// Milliseconds per day — the crash report day bucket.
const MS_PER_DAY: i64 = 86_400_000;

/// One reliability objective's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SloVerdict {
    /// The measured value meets the target.
    Met,
    /// The measured value misses the target.
    Missed,
    /// The inputs are absent — nothing is claimed (INV-15).
    NoData,
}

impl SloVerdict {
    /// The wire/table spelling of the verdict.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Met => "met",
            Self::Missed => "missed",
            Self::NoData => "no_data",
        }
    }
}

/// One objective's status as `braid stats` prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SloStatus {
    /// The objective id (`crash_free_days`, `focus_success`, …).
    pub id: &'static str,
    /// The target as the plan states it.
    pub target: &'static str,
    /// The measured value (empty for [`SloVerdict::NoData`]).
    pub measured: String,
    /// The verdict.
    pub verdict: SloVerdict,
    /// The doctor remedy to run when the objective misses.
    pub remedy: &'static str,
}

/// The inputs of one fold — the live `metrics.get` snapshot plus the
/// crash-report day buckets the CLI derives from the M18 report directory.
#[derive(Debug, Clone)]
pub struct SloInputs {
    /// The live registry snapshot.
    pub metrics: MetricsGetResult,
    /// Crash report timestamps (epoch millis) inside the window.
    pub crash_report_ms: Vec<i64>,
    /// The wall-clock now (epoch millis) the window ends at.
    pub now_ms: i64,
}

impl Default for SloInputs {
    fn default() -> Self {
        Self {
            metrics: MetricsGetResult {
                metrics: Vec::new(),
                safe_mode: false,
            },
            crash_report_ms: Vec::new(),
            now_ms: 0,
        }
    }
}

/// The four objectives M165 T1 names, in roadmap order.
#[must_use]
pub fn slo_catalogue() -> Vec<SloStatus> {
    vec![
        SloStatus {
            id: "crash_free_days",
            target: ">= 99.9 % of days crash-free (30-day window)",
            measured: String::new(),
            verdict: SloVerdict::NoData,
            remedy: "braid crash list; remedy.crash.safe_mode",
        },
        SloStatus {
            id: "focus_success",
            target: ">= 99 % of tab.focus outcomes succeed",
            measured: String::new(),
            verdict: SloVerdict::NoData,
            remedy: "braid doctor (tcc.accessibility)",
        },
        SloStatus {
            id: "notify_delivery_success",
            target: ">= 99.5 % of notifications delivered",
            measured: String::new(),
            verdict: SloVerdict::NoData,
            remedy: "braid doctor (notifications.authorization)",
        },
        SloStatus {
            id: "reconnect_p95_ms",
            target: "p95 < 3000 ms",
            measured: String::new(),
            verdict: SloVerdict::NoData,
            remedy: "braid doctor (daemon.alive)",
        },
    ]
}

/// The UTC day bucket of an epoch-millisecond timestamp.
#[must_use]
pub const fn day_bucket(ms: i64) -> i64 {
    ms.div_euclid(MS_PER_DAY)
}

/// Collects the distinct crash-report day buckets inside the trailing
/// window ending at `now_ms` — the crash-free numerator input.
#[must_use]
pub fn crash_days_in_window(crash_report_ms: &[i64], now_ms: i64) -> Vec<i64> {
    let first_day = day_bucket(now_ms - CRASH_WINDOW_DAYS * MS_PER_DAY);
    let mut days: Vec<i64> = crash_report_ms
        .iter()
        .map(|ms| day_bucket(*ms))
        .filter(|day| *day > first_day)
        .collect();
    days.sort_unstable();
    days.dedup();
    days
}

/// Folds the four objectives from `inputs`.
///
/// Rates fold over the counters a daemon accumulates since it started; the
/// crash-free window folds over the persisted M18 crash reports, so it
/// survives restarts. An empty input yields [`SloVerdict::NoData`] for every
/// objective — never a flattering 100 %.
#[must_use]
pub fn fold(inputs: &SloInputs) -> Vec<SloStatus> {
    let mut out = slo_catalogue();
    let counter = |name: &str, label: Option<(&str, &str)>| -> Option<u64> {
        inputs
            .metrics
            .metrics
            .iter()
            .find(|sample| {
                sample.name == name
                    && label.is_none_or(|(key, value)| {
                        sample.labels.get(key) == Some(&value.to_string())
                    })
            })?
            .value
    };
    let histogram = |name: &str| -> Option<&braid_proto::v2::MetricSample> {
        inputs
            .metrics
            .metrics
            .iter()
            .find(|sample| sample.name == name && sample.labels.is_empty())
    };

    // Crash-free days: the share of the window's UTC days without a report.
    // A window with no reports and no clock is still NoData (now_ms == 0).
    if inputs.now_ms > 0 {
        let days = CRASH_WINDOW_DAYS;
        let crash_days =
            i64::try_from(crash_days_in_window(&inputs.crash_report_ms, inputs.now_ms).len())
                .unwrap_or(i64::MAX)
                .min(days);
        let clean = u32::try_from(days - crash_days).unwrap_or(u32::MAX);
        let window = u32::try_from(days).unwrap_or(u32::MAX);
        let pct = 100.0 * f64::from(clean) / f64::from(window);
        out[0].measured = format!("{pct:.1} % ({crash_days} crash day(s) in the last {days})");
        out[0].verdict = if pct >= CRASH_FREE_DAYS_PCT_TARGET {
            SloVerdict::Met
        } else {
            SloVerdict::Missed
        };
    }

    // Successful focus: succeeded / (succeeded + failed).
    let succeeded = counter(FOCUS_OUTCOME, Some(("outcome", OUTCOME_SUCCEEDED)));
    let failed = counter(FOCUS_OUTCOME, Some(("outcome", OUTCOME_FAILED)));
    if let Some(succeeded) = succeeded {
        let failed = failed.unwrap_or_default();
        let total = succeeded.saturating_add(failed);
        let pct = ratio_pct(succeeded, total);
        out[1].measured = format!("{pct:.1} % ({succeeded}/{total} focus outcomes)");
        out[1].verdict = if pct >= FOCUS_SUCCESS_PCT_TARGET {
            SloVerdict::Met
        } else {
            SloVerdict::Missed
        };
    }

    // Notification delivery: (app + helper) / (app + helper + failed).
    let app = counter(crate::metrics::NOTIFY_APP_DELIVERY, None);
    let helper = counter(crate::metrics::NOTIFY_HELPER_FALLBACK, None);
    let undelivered = counter(NOTIFY_DELIVERY_FAILED, None);
    if let (Some(app), Some(helper)) = (app, helper) {
        let delivered = app.saturating_add(helper);
        let total = delivered.saturating_add(undelivered.unwrap_or_default());
        let pct = ratio_pct(delivered, total);
        out[2].measured = format!("{pct:.1} % ({delivered}/{total} notifications delivered)");
        out[2].verdict = if pct >= NOTIFY_DELIVERY_PCT_TARGET {
            SloVerdict::Met
        } else {
            SloVerdict::Missed
        }
    }

    // Reconnect p95: the histogram's approximate p95 against the target.
    if let Some(sample) = histogram(CLIENT_RECONNECT_MS) {
        let count = sample.count.unwrap_or_default();
        let p95 = sample.p95_ms.unwrap_or_default();
        out[3].measured = format!("p95 {p95:.0} ms ({count} reconnect(s))");
        out[3].verdict = if count > 0 && p95 < RECONNECT_P95_MS_TARGET {
            SloVerdict::Met
        } else {
            SloVerdict::Missed
        };
    }
    out
}

fn ratio_pct(part: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    100.0 * f64::from(u32::try_from(part).unwrap_or(u32::MAX))
        / f64::from(u32::try_from(total).unwrap_or(u32::MAX))
}

/// The process-wide reconnect tracker the v2 serving loop feeds.
pub static RECONNECTS: LazyLock<ReconnectTracker> = LazyLock::new(ReconnectTracker::default);

/// Tracks the instant each persistent client role's previous connection
/// dropped, so its next `session.open` can record the reconnect time.
///
/// Keyed by [`ClientRole`] (a closed enum — no client-declared string
/// becomes identity, M17 A3) and bounded to the four roles. Only roles that
/// hold a subscription are persistent: a `cli` one-shot opening and
/// closing would otherwise flood the p95 with sub-millisecond "reconnects".
#[derive(Debug, Default)]
pub struct ReconnectTracker {
    /// At most one pending drop per role (four rows at most).
    dropped: Mutex<Vec<(ClientRole, Instant)>>,
}

impl ReconnectTracker {
    /// Records that a persistent role's subscribed connection just dropped.
    pub fn note_drop(&self, role: ClientRole, at: Instant) {
        if role == ClientRole::Cli {
            return;
        }
        if let Ok(mut dropped) = self.dropped.lock() {
            dropped.retain(|(tracked, _)| *tracked != role);
            dropped.push((role, at));
        }
    }

    /// Records the reconnect time when `role` handshake comes after a
    /// tracked drop; the first connection of a role records nothing.
    pub fn note_reopen(&self, role: ClientRole, at: Instant) -> Option<f64> {
        if role == ClientRole::Cli {
            return None;
        }
        let mut dropped = self.dropped.lock().ok()?;
        let index = dropped.iter().position(|(tracked, _)| *tracked == role)?;
        let (_, since) = dropped.swap_remove(index);
        let ms = at.saturating_duration_since(since).as_secs_f64() * 1_000.0;
        crate::metrics::record_duration_ms(CLIENT_RECONNECT_MS, &[], ms);
        Some(ms)
    }

    /// Whether a drop is pending for `role` (test seam).
    #[must_use]
    pub fn is_pending(&self, role: ClientRole) -> bool {
        self.dropped
            .lock()
            .is_ok_and(|dropped| dropped.iter().any(|(tracked, _)| *tracked == role))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(samples: Vec<braid_proto::v2::MetricSample>) -> MetricsGetResult {
        MetricsGetResult {
            metrics: samples,
            safe_mode: false,
        }
    }

    fn counter(name: &str, outcome: Option<&str>, value: u64) -> braid_proto::v2::MetricSample {
        let mut labels = std::collections::BTreeMap::new();
        if let Some(outcome) = outcome {
            labels.insert("outcome".to_string(), outcome.to_string());
        }
        braid_proto::v2::MetricSample {
            name: name.to_string(),
            labels,
            kind: "counter".to_string(),
            value: Some(value),
            count: None,
            sum_ms: None,
            p50_ms: None,
            p95_ms: None,
            p99_ms: None,
            max_ms: None,
        }
    }

    #[test]
    fn empty_inputs_are_no_data_never_a_flattering_pass() {
        let out = fold(&SloInputs::default());
        assert_eq!(out.len(), 4, "M165 T1 names four SLOs");
        assert!(
            out.iter().all(|slo| slo.verdict == SloVerdict::NoData),
            "an empty registry must not read as 100 %: {out:?}"
        );
    }

    #[test]
    fn crash_free_window_counts_distinct_days_only() {
        let now = 100 * MS_PER_DAY + 1_000;
        let days = crash_days_in_window(
            &[now - MS_PER_DAY, now - MS_PER_DAY, now - 40 * MS_PER_DAY],
            now,
        );
        assert_eq!(
            days,
            vec![99],
            "same-day reports collapse; old reports fall out of the window"
        );
        let out = fold(&SloInputs {
            crash_report_ms: vec![now - MS_PER_DAY, now - MS_PER_DAY + 5],
            now_ms: now,
            ..SloInputs::default()
        });
        assert_eq!(
            out[0].verdict,
            SloVerdict::Missed,
            "one crash day in 30 is 96.7 %"
        );
        assert_eq!(out[0].measured, "96.7 % (1 crash day(s) in the last 30)");
    }

    #[test]
    fn a_clean_window_meets_the_crash_free_target() {
        let out = fold(&SloInputs {
            now_ms: 5 * MS_PER_DAY,
            ..SloInputs::default()
        });
        assert_eq!(out[0].verdict, SloVerdict::Met);
        assert_eq!(out[0].measured, "100.0 % (0 crash day(s) in the last 30)");
    }

    #[test]
    fn focus_and_delivery_rates_fold_against_their_targets() {
        let out = fold(&SloInputs {
            metrics: metrics(vec![
                counter(FOCUS_OUTCOME, Some(OUTCOME_SUCCEEDED), 99),
                counter(FOCUS_OUTCOME, Some(OUTCOME_FAILED), 1),
                counter(crate::metrics::NOTIFY_APP_DELIVERY, None, 0),
                counter(crate::metrics::NOTIFY_HELPER_FALLBACK, None, 199),
                counter(NOTIFY_DELIVERY_FAILED, None, 1),
            ]),
            ..SloInputs::default()
        });
        assert_eq!(
            out[1].verdict,
            SloVerdict::Met,
            "99/100 is exactly the target"
        );
        assert_eq!(out[1].measured, "99.0 % (99/100 focus outcomes)");
        // 199/200 = 99.5 % is exactly the delivery target.
        assert_eq!(out[2].verdict, SloVerdict::Met);
        assert_eq!(out[2].measured, "99.5 % (199/200 notifications delivered)");
    }

    #[test]
    fn a_single_missed_focus_fails_the_one_percent_budget_at_small_scale() {
        let out = fold(&SloInputs {
            metrics: metrics(vec![
                counter(FOCUS_OUTCOME, Some(OUTCOME_SUCCEEDED), 98),
                counter(FOCUS_OUTCOME, Some(OUTCOME_FAILED), 2),
            ]),
            ..SloInputs::default()
        });
        assert_eq!(out[1].verdict, SloVerdict::Missed, "98/100 is 98 %");
    }

    #[test]
    fn reconnect_p95_folds_against_the_three_second_target() {
        let sample = |p95: f64, count: u64| braid_proto::v2::MetricSample {
            name: CLIENT_RECONNECT_MS.to_string(),
            labels: std::collections::BTreeMap::new(),
            kind: "histogram".to_string(),
            value: None,
            count: Some(count),
            sum_ms: None,
            p50_ms: None,
            p95_ms: Some(p95),
            p99_ms: None,
            max_ms: None,
        };
        let fast = fold(&SloInputs {
            metrics: metrics(vec![sample(2_999.0, 10)]),
            ..SloInputs::default()
        });
        assert_eq!(fast[3].verdict, SloVerdict::Met);
        assert_eq!(fast[3].measured, "p95 2999 ms (10 reconnect(s))");
        let slow = fold(&SloInputs {
            metrics: metrics(vec![sample(3_000.0, 10)]),
            ..SloInputs::default()
        });
        assert_eq!(
            slow[3].verdict,
            SloVerdict::Missed,
            "the target is strict (<)"
        );
        let empty = fold(&SloInputs {
            metrics: metrics(vec![sample(0.0, 0)]),
            ..SloInputs::default()
        });
        assert_eq!(
            empty[3].verdict,
            SloVerdict::Missed,
            "an empty histogram is never a pass"
        );
    }
}
