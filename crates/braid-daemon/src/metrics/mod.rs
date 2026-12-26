//! Local metrics and internal tracing (M17, `docs/milestones/M17.md`): a
//! low-overhead, in-process metrics facade — counters, gauges and fixed-bucket
//! histograms — for performance work and self-diagnosis. **No network
//! exporter exists or ever will be added** (M17 T1; INV-08 zero telemetry:
//! the numbers leave the process only through the local `metrics.get` debug
//! endpoint or `braid stats`).
//!
//! Public seams:
//! - [`MetricsRegistry`] — the registry (closed catalogue, bounded label
//!   sets); [`global`] / [`set_global`] — the process-wide instance (tests
//!   swap it).
//! - [`record_duration_ms`] / [`increment`] / [`set_gauge`] — the hot-path
//!   facade the daemon instruments.
//! - [`budget`] — T3 budget assertions usable in tests ("snapshot rebuild
//!   p95 < 30 ms").
//! - [`stats`] — the `braid stats [--watch --json]` CLI surface (T2) and the
//!   client for the hidden `metrics.get` debug endpoint.
//!
//! `ROADMAP.md` §9 pins the milestone:
//! > [M17](../../docs/milestones/M17.md) — Local metrics and internal tracing
//! > (`OBS`, M)

pub mod budget;
pub mod histogram;
pub mod process;
pub mod registry;
pub mod stats;

pub use braid_proto::v2::{MetricSample, MetricsGetResult};
pub use registry::{MetricsRegistry, global, set_global};

/// Per-method IPC latency histogram, labeled `method` (M17 T1).
pub const IPC_LATENCY_MS: &str = "ipc.latency_ms";
/// Dashboard snapshot recomposition time (M17 T1; the M17 T3 budget seam).
pub const SNAPSHOT_REBUILD_MS: &str = "snapshot.rebuild_ms";
/// Per-repository git status time, labeled `repo` (M17 T1).
pub const GIT_STATUS_MS: &str = "git.status_ms";
/// Platform AX-backed call time, measured at the daemon seam (M17 T1).
pub const AX_CALL_MS: &str = "ax.call_ms";
/// Notification decision pipeline time (M17 T1).
pub const NOTIFY_DECISION_MS: &str = "notify.decision_ms";
/// Notification deliveries routed through the subscribed app channel (M111
/// T1 — the authenticated client transport).
pub const NOTIFY_APP_DELIVERY: &str = "notify.app_delivery";
/// Notification deliveries that fell back to the platform helper because no
/// app client was subscribed (M111 T1's fallback clause).
pub const NOTIFY_HELPER_FALLBACK: &str = "notify.helper_fallback";
/// Notification withdrawals the lifecycle manager emitted (M115 T1),
/// labeled `reason` (`focus` / `resume` / `mute` / `session_end` /
/// `expired`) — the honest removal state is observable.
pub const NOTIFY_WITHDRAWALS: &str = "notify.withdrawals";
/// Resident process memory gauge, read live at snapshot time (M17 T1).
pub const RSS_BYTES: &str = "daemon.rss_bytes";
/// Open file descriptor gauge, read live at snapshot time (M17 T1).
pub const OPEN_FDS: &str = "daemon.open_fds";
/// Events dropped by bounded queues (drop-oldest backpressure, M17 T1).
pub const DROPPED_EVENTS: &str = "events.dropped";
/// Records rerouted to the overflow counter because a labeled metric hit its
/// label-set cap (the INV-13 eviction policy for metric labels).
pub const LABEL_OVERFLOW: &str = "labels.overflow";
/// Records rejected because the name or a label key is outside the closed
/// catalogue — misuse is visible, never silently dropped (M17 A3).
pub const REJECTED: &str = "metrics.rejected";
/// M37 T4: cumulative blind time per adapter (milliseconds), labeled
/// `adapter` — how long an adapter's canaries say it cannot read the page.
pub const ADAPTER_BLIND_TIME_MS: &str = "adapter.blind_time_ms";
/// M159 T3 (`docs/milestones/M159.md`): the review queue's latency
/// histogram, labeled `decision` — the queue wait one artifact spent from
/// capture to an accepted terminal triage decision (the M186 insights
/// input M186's completion notes deferred to this row).
pub const REVIEW_DECISION_MS: &str = "review.decision_ms";

/// Records one duration observation in milliseconds on the global registry.
/// Unknown metric names or label keys outside the metric's allowlist are
/// counted in [`REJECTED`] instead of being recorded (M17 A3: user content
/// can never become metric identity).
pub fn record_duration_ms(name: &str, labels: &[(&str, &str)], ms: f64) {
    global().record_duration_ms(name, labels, ms);
}

/// Increments a counter on the global registry (same catalogue rules as
/// [`record_duration_ms`]).
pub fn increment(name: &str, labels: &[(&str, &str)], by: u64) {
    global().increment(name, labels, by);
}
