//! The in-process metrics registry (M17 T1, `docs/milestones/M17.md`): a
//! closed metric catalogue of lock-free counters, gauges and fixed-bucket
//! histograms.
//!
//! Design notes:
//! - **Closed catalogue (M17 A3).** Only the names declared in [`CATALOGUE`]
//!   can be recorded, and each metric declares its label keys (allowlist).
//!   Anything else is counted in [`super::REJECTED`] — so user content
//!   (titles, URLs, prompts) can never become metric identity, and misuse is
//!   visible rather than silent. Label *values* are bounded by the label-set
//!   cap (INV-13): when a labeled metric exceeds [`MAX_LABEL_SETS`] distinct
//!   label sets, further records are rerouted into the [`super::LABEL_OVERFLOW`]
//!   counter (the documented eviction policy).
//! - **Lock-free hot path.** Histograms are arrays of atomic bucket counters
//!   (log₂-spaced millisecond buckets, exact max); a record takes one
//!   short-lived read lock to clone the entry `Arc` — no lock is held across
//!   any I/O (INV-01), and the A1 budget (< 1 % CPU at 100 events/s ⇒ well
//!   under 100 µs per record) is enforced by `benches/metrics_bench.rs`.
//! - **Percentiles are approximate** (linear interpolation inside the first
//!   non-empty bucket); `max` is exact.

use super::histogram::{AtomicCount, Histogram};
use braid_proto::v2::{MetricSample, MetricsGetResult};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, Instant};

/// Distinct label sets a single labeled metric may hold (INV-13 bound).
pub const MAX_LABEL_SETS: usize = 256;

/// The kind a catalogue metric exposes on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricKind {
    Counter,
    Gauge,
    Histogram,
}

impl MetricKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Counter => "counter",
            Self::Gauge => "gauge",
            Self::Histogram => "histogram",
        }
    }
}

/// One closed-catalogue metric definition (M17 A3).
pub struct MetricDef {
    pub name: &'static str,
    pub kind: MetricKind,
    /// Allowlisted label keys (empty for unlabeled metrics).
    pub labels: &'static [&'static str],
}

/// The closed metric catalogue (M17 T1/A3) — the single source of truth for
/// what may be recorded and exported.
pub const CATALOGUE: &[MetricDef] = &[
    MetricDef {
        name: super::IPC_LATENCY_MS,
        kind: MetricKind::Histogram,
        labels: &["method"],
    },
    MetricDef {
        name: super::SNAPSHOT_REBUILD_MS,
        kind: MetricKind::Histogram,
        labels: &[],
    },
    MetricDef {
        name: super::GIT_STATUS_MS,
        kind: MetricKind::Histogram,
        labels: &["repo"],
    },
    MetricDef {
        name: super::AX_CALL_MS,
        kind: MetricKind::Histogram,
        labels: &[],
    },
    MetricDef {
        name: super::NOTIFY_DECISION_MS,
        kind: MetricKind::Histogram,
        labels: &[],
    },
    MetricDef {
        name: super::NOTIFY_APP_DELIVERY,
        kind: MetricKind::Counter,
        labels: &[],
    },
    MetricDef {
        name: super::NOTIFY_HELPER_FALLBACK,
        kind: MetricKind::Counter,
        labels: &[],
    },
    MetricDef {
        name: super::NOTIFY_WITHDRAWALS,
        kind: MetricKind::Counter,
        labels: &["reason"],
    },
    MetricDef {
        name: super::RSS_BYTES,
        kind: MetricKind::Gauge,
        labels: &[],
    },
    MetricDef {
        name: super::OPEN_FDS,
        kind: MetricKind::Gauge,
        labels: &[],
    },
    MetricDef {
        name: super::DROPPED_EVENTS,
        kind: MetricKind::Counter,
        labels: &[],
    },
    MetricDef {
        name: super::LABEL_OVERFLOW,
        kind: MetricKind::Counter,
        labels: &[],
    },
    MetricDef {
        name: super::REJECTED,
        kind: MetricKind::Counter,
        labels: &[],
    },
    MetricDef {
        name: super::ADAPTER_BLIND_TIME_MS,
        kind: MetricKind::Counter,
        labels: &["adapter"],
    },
    MetricDef {
        // M159 T3 (`docs/milestones/M159.md`): the review queue's wait
        // histogram — the M186 insights input.
        name: super::REVIEW_DECISION_MS,
        kind: MetricKind::Histogram,
        labels: &["decision"],
    },
    MetricDef {
        // M165 T1 (`docs/milestones/M165.md`): the reliability SLO inputs —
        // focus outcomes, undelivered notifications and client reconnect
        // times (folded by `crate::slo`).
        name: crate::slo::FOCUS_OUTCOME,
        kind: MetricKind::Counter,
        labels: &["outcome"],
    },
    MetricDef {
        name: crate::slo::NOTIFY_DELIVERY_FAILED,
        kind: MetricKind::Counter,
        labels: &[],
    },
    MetricDef {
        name: crate::slo::CLIENT_RECONNECT_MS,
        kind: MetricKind::Histogram,
        labels: &[],
    },
];

fn definition(name: &str) -> Option<&'static MetricDef> {
    CATALOGUE.iter().find(|def| def.name == name)
}

/// Identity of one recorded series: metric name plus its (validated) labels.
type SeriesKey = (Arc<str>, Arc<BTreeMap<String, String>>);

/// One catalogue entry behind an `Arc`: counters/gauges are single atomics,
/// histograms own their (boxed) buckets, and labeled histograms track their
/// distinct label sets for the INV-13 bound. The histogram is boxed so the
/// 48-bucket array does not bloat the counter/gauge variants.
enum Entry {
    Counter { value: AtomicCount },
    Gauge { value: AtomicCount },
    Histogram { hist: Box<Histogram> },
}

/// Whether `name`/`labels` respect the closed catalogue (M17 A3).
fn respects_catalogue(name: &str, labels: &[(&str, &str)]) -> bool {
    definition(name).is_some_and(|def| labels.iter().all(|(key, _)| def.labels.contains(key)))
}

/// The in-process metrics registry (M17 T1).
pub struct MetricsRegistry {
    entries: RwLock<HashMap<SeriesKey, Arc<Entry>>>,
}

impl Default for MetricsRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricsRegistry {
    /// Creates an empty registry (the catalogue is fixed; entries appear on
    /// first record).
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: RwLock::new(HashMap::new()),
        }
    }

    /// Looks up (or creates) the entry for a validated key. Creating takes a
    /// write lock; recording an existing entry takes one read lock.
    fn entry_for(&self, name: &str, labels: &[(&str, &str)]) -> Option<Arc<Entry>> {
        let key: SeriesKey = (
            Arc::from(name),
            Arc::new(
                labels
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect::<BTreeMap<String, String>>(),
            ),
        );
        if let Some(entry) = self
            .entries
            .read()
            .ok()
            .and_then(|entries| entries.get(&key).cloned())
        {
            return Some(entry);
        }
        let mut entries = self.entries.write().ok()?;
        // Labeled metrics are bounded (INV-13): at the cap, new label sets
        // are evicted into the overflow counter.
        if !labels.is_empty() {
            let labeled = entries
                .keys()
                .filter(|(existing_name, existing_labels)| {
                    existing_name.as_ref() == name && !existing_labels.is_empty()
                })
                .count();
            if labeled >= MAX_LABEL_SETS {
                let overflow_key: SeriesKey =
                    (Arc::from(super::LABEL_OVERFLOW), Arc::new(BTreeMap::new()));
                let entry = entries.entry(overflow_key).or_insert_with(|| {
                    Arc::new(Entry::Counter {
                        value: AtomicCount::new(0),
                    })
                });
                if let Entry::Counter { value } = entry.as_ref() {
                    value.fetch_add(1, Ordering::Relaxed);
                }
                return None;
            }
        }
        let entry = Arc::new(match definition(name)?.kind {
            MetricKind::Counter => Entry::Counter {
                value: AtomicCount::new(0),
            },
            MetricKind::Gauge => Entry::Gauge {
                value: AtomicCount::new(0),
            },
            MetricKind::Histogram => Entry::Histogram {
                hist: Box::new(Histogram::new()),
            },
        });
        let existing = entries.entry(key).or_insert_with(|| Arc::clone(&entry));
        Some(Arc::clone(existing))
    }

    /// Records one duration (milliseconds) into the named histogram.
    /// `None` from [`entry_for`](Self::entry_for) means the record was
    /// already accounted (overflow eviction) — not an error.
    pub fn record_duration_ms(&self, name: &str, labels: &[(&str, &str)], ms: f64) {
        if !respects_catalogue(name, labels) {
            self.reject();
            return;
        }
        if ms < 0.0 || !ms.is_finite() {
            self.reject();
            return;
        }
        let Some(entry) = self.entry_for(name, labels) else {
            return;
        };
        match entry.as_ref() {
            Entry::Histogram { hist } => {
                // f64 → µs through `Duration` (validated above: finite, ≥ 0),
                // saturating — no lossy cast on the codebase's terms.
                let um = u64::try_from(Duration::from_secs_f64(ms / 1_000.0).as_micros())
                    .unwrap_or(u64::MAX)
                    .max(1);
                hist.record_um(um);
            }
            _ => self.reject(),
        }
    }

    /// Adds `by` to the named counter.
    pub fn increment(&self, name: &str, labels: &[(&str, &str)], by: u64) {
        if !respects_catalogue(name, labels) {
            self.reject();
            return;
        }
        let Some(entry) = self.entry_for(name, labels) else {
            return;
        };
        match entry.as_ref() {
            Entry::Counter { value } => {
                value.fetch_add(by, Ordering::Relaxed);
            }
            _ => self.reject(),
        }
    }

    /// Sets the named gauge (process gauges are refreshed live by
    /// [`snapshot`](Self::snapshot)).
    pub fn set_gauge(&self, name: &str, value: u64) {
        if !respects_catalogue(name, &[]) {
            self.reject();
            return;
        }
        let Some(entry) = self.entry_for(name, &[]) else {
            return;
        };
        match entry.as_ref() {
            Entry::Gauge { value: slot } => slot.store(value, Ordering::Relaxed),
            _ => self.reject(),
        }
    }

    fn reject(&self) {
        if let Some(entry) = self.entry_for(super::REJECTED, &[])
            && let Entry::Counter { value } = entry.as_ref()
        {
            value.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Refreshes the live process gauges (RSS, open fds) where the platform
    /// exposes them. Platforms without the interface simply leave the gauges
    /// absent from the snapshot (INV-15: honest absence, never a fake zero).
    fn refresh_process_gauges(&self) {
        if let Some(rss) = super::process::rss_bytes() {
            self.set_gauge(super::RSS_BYTES, rss);
        }
        if let Some(fds) = super::process::open_fds() {
            self.set_gauge(super::OPEN_FDS, fds);
        }
    }

    /// The full registry snapshot as wire samples (M17 T2 `metrics.get`).
    #[must_use]
    pub fn snapshot(&self) -> MetricsGetResult {
        self.refresh_process_gauges();
        let mut samples: Vec<MetricSample> = Vec::new();
        let Ok(entries) = self.entries.read() else {
            return MetricsGetResult {
                metrics: samples,
                safe_mode: false,
            };
        };
        let mut keys: Vec<SeriesKey> = entries.keys().cloned().collect();
        keys.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| label_order(a, b)));
        for (name, labels) in &keys {
            let Some(entry) = entries.get(&(Arc::clone(name), Arc::clone(labels))) else {
                continue;
            };
            let mut sample = MetricSample {
                name: name.to_string(),
                labels: labels.as_ref().clone(),
                kind: String::new(),
                value: None,
                count: None,
                sum_ms: None,
                p50_ms: None,
                p95_ms: None,
                p99_ms: None,
                max_ms: None,
            };
            match entry.as_ref() {
                Entry::Counter { value } => {
                    sample.kind = MetricKind::Counter.as_str().to_string();
                    sample.value = Some(value.load(Ordering::Relaxed));
                }
                Entry::Gauge { value } => {
                    sample.kind = MetricKind::Gauge.as_str().to_string();
                    sample.value = Some(value.load(Ordering::Relaxed));
                }
                Entry::Histogram { hist } => {
                    sample.kind = MetricKind::Histogram.as_str().to_string();
                    sample.count = Some(hist.count());
                    sample.sum_ms = Some(hist.sum_ms());
                    sample.p50_ms = hist.quantile_ms(1, 2);
                    sample.p95_ms = hist.quantile_ms(95, 100);
                    sample.p99_ms = hist.quantile_ms(99, 100);
                    sample.max_ms = Some(hist.max_ms());
                }
            }
            samples.push(sample);
        }
        MetricsGetResult {
            metrics: samples,
            safe_mode: false,
        }
    }

    /// Approximate p95 of an (unlabeled) histogram metric, for
    /// [`super::budget`] assertions.
    #[must_use]
    pub fn p95_ms(&self, name: &str) -> Option<f64> {
        let entries = self.entries.read().ok()?;
        let key: SeriesKey = (Arc::from(name), Arc::new(BTreeMap::new()));
        let entry = entries.get(&key)?;
        match entry.as_ref() {
            Entry::Histogram { hist } => hist.quantile_ms(95, 100),
            _ => None,
        }
    }
}

/// Stable sample order: sort by label values, not pointer identity.
fn label_order(a: &SeriesKey, b: &SeriesKey) -> std::cmp::Ordering {
    let a_labels = a.1.iter().map(|(k, v)| (k.as_str(), v.as_str()));
    let b_labels = b.1.iter().map(|(k, v)| (k.as_str(), v.as_str()));
    a_labels.cmp(b_labels)
}

impl MetricsRegistry {
    /// The A1 self-check: one record must stay far below the 100 µs/event
    /// budget implied by "< 1 % CPU at 100 events/s" (M17 A1).
    #[must_use]
    pub fn record_cost_within_budget(sample_records: u32) -> bool {
        let registry = Self::new();
        let started = Instant::now();
        for index in 0..sample_records {
            registry.record_duration_ms(
                super::IPC_LATENCY_MS,
                &[("method", "dashboard.get")],
                f64::from(index % 100) / 10.0,
            );
        }
        let divisor = u128::from(sample_records.max(1));
        let per_record_us = started.elapsed().as_nanos() / divisor;
        per_record_us < 100_000
    }
}

/// The process-wide instance behind [`global`] / [`set_global`]. One shared
/// static: the swap seam only works when both functions see the same
/// instance (a pre-M37 bug had one static per function, so `set_global`
/// silently swapped nothing).
static GLOBAL_REGISTRY: LazyLock<RwLock<Arc<MetricsRegistry>>> =
    LazyLock::new(|| RwLock::new(Arc::new(MetricsRegistry::new())));

/// The process-wide registry (M17 T1). The daemon instruments the same
/// instance the `metrics.get` endpoint exports.
pub fn global() -> Arc<MetricsRegistry> {
    GLOBAL_REGISTRY.read().map_or_else(
        |_| Arc::new(MetricsRegistry::new()),
        |guard| Arc::clone(&guard),
    )
}

/// Swaps the process-wide registry (test seam: budgets and endpoint tests
/// observe a private registry).
pub fn set_global(registry: Arc<MetricsRegistry>) {
    if let Ok(mut guard) = GLOBAL_REGISTRY.write() {
        *guard = registry;
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_LABEL_SETS, MetricsRegistry};
    use crate::metrics::budget::assert_p95_under_ms;
    use crate::metrics::{LABEL_OVERFLOW, REJECTED, SNAPSHOT_REBUILD_MS};

    /// M17 A3 — "No metric includes user content": names and label keys
    /// outside the closed catalogue are rejected into the `metrics.rejected`
    /// counter, never recorded.
    #[test]
    fn unknown_names_and_label_keys_are_rejected() {
        let registry = MetricsRegistry::new();
        registry.record_duration_ms("user.title", &[], 1.0);
        registry.record_duration_ms("ipc.latency_ms", &[("url", "https://x")], 1.0);
        registry.increment("prompt.chars", &[], 5);
        let snapshot = registry.snapshot();
        assert!(
            snapshot
                .metrics
                .iter()
                .all(|m| m.name != "user.title" && m.name != "prompt.chars"),
            "user-content metric names must never appear: {snapshot:?}"
        );
        assert!(
            snapshot
                .metrics
                .iter()
                .filter(|m| m.name == "ipc.latency_ms")
                .all(|m| !m.labels.contains_key("url")),
            "label keys outside the allowlist must never appear"
        );
        let rejected = snapshot
            .metrics
            .iter()
            .find(|m| m.name == REJECTED)
            .and_then(|m| m.value)
            .unwrap_or_default();
        assert_eq!(rejected, 3, "each misuse must be counted once: {rejected}");
    }

    /// INV-13 — labeled metrics are bounded: beyond [`MAX_LABEL_SETS`] label
    /// sets, records land in the `labels.overflow` counter and the map stops
    /// growing.
    #[test]
    fn label_sets_are_bounded_with_overflow_eviction() {
        let registry = MetricsRegistry::new();
        for index in 0..(MAX_LABEL_SETS + 50) {
            registry.record_duration_ms(
                crate::metrics::GIT_STATUS_MS,
                &[("repo", &format!("repo-{index}"))],
                1.0,
            );
        }
        let snapshot = registry.snapshot();
        let series = snapshot
            .metrics
            .iter()
            .filter(|m| m.name == crate::metrics::GIT_STATUS_MS)
            .count();
        assert_eq!(series, MAX_LABEL_SETS, "label sets must stop at the cap");
        let overflow = snapshot
            .metrics
            .iter()
            .find(|m| m.name == LABEL_OVERFLOW)
            .and_then(|m| m.value)
            .unwrap_or_default();
        assert_eq!(overflow, 50, "overflowed records must be counted");
    }

    /// M17 T3 — "Add budget assertions usable in tests (e.g. `snapshot
    /// rebuild p95 < 30 ms`)": the percentile math and the assertion API on
    /// a deterministic synthetic distribution.
    #[test]
    fn budget_assertion_pins_the_snapshot_rebuild_p95_example() -> anyhow::Result<()> {
        let registry = std::sync::Arc::new(MetricsRegistry::new());
        // 100 samples: 95 × 1 ms, 5 × 10 ms.
        for _ in 0..95 {
            registry.record_duration_ms(SNAPSHOT_REBUILD_MS, &[], 1.0);
        }
        for _ in 0..5 {
            registry.record_duration_ms(SNAPSHOT_REBUILD_MS, &[], 10.0);
        }
        let p95 = assert_p95_under_ms(&registry, SNAPSHOT_REBUILD_MS, 30.0)?;
        assert!(p95 <= 30.0, "measured p95 {p95} must respect the budget");
        // 95 of 100 samples sit in the [1, 2) ms bucket, so the nearest-rank
        // p95 (ceil(100×0.95) = 95th sample) interpolates to that bucket's
        // upper edge — the log2-bucket representation of the real 1 ms.
        assert!(
            (1.0..=2.0).contains(&p95),
            "log2 bucketing must land on the [1,2) ms bucket: {p95}"
        );
        assert!(assert_p95_under_ms(&registry, SNAPSHOT_REBUILD_MS, 1.5).is_err());
        Ok(())
    }

    /// M17 A1 — "< 1 % CPU at 100 events/s": one record stays well under the
    /// 100 µs/event budget it implies.
    #[test]
    fn single_record_stays_within_the_a1_cpu_budget() {
        assert!(MetricsRegistry::record_cost_within_budget(5_000));
    }
}
