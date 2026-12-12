//! The M185 session-analytics model (`docs/milestones/M185.md`): local-only
//! analytics about sessions and turns with strict privacy controls.
//!
//! > **T1.** Aggregate tables (turn durations, wait times, review latency,
//! > apply outcomes) derived from events; no content; configurable
//! > retention; one-click delete.
//! > **T2.** Opt-in switch default off until onboarding choice; clear
//! > explanation.
//! > **T3.** Export CSV/JSON; schema docs.
//!
//! This module is pure domain: the [`AnalyticsConfig`] opt-in switch, the
//! [`SessionAggregate`] rollup (counts and durations only — never content),
//! the [`AnalyticsRecord`] envelope, and the [`CSV_HEADER`] shape. It must
//! never depend on the Tokio runtime or Apple frameworks (the crate
//! boundary from `docs/milestones/M1.md`). The daemon's
//! [`AnalyticsCollector`]
//! (`crates/braid-daemon/src/analytics.rs`) subscribes to the M177
//! [`EventBus`](braid_daemon::event_bus::EventBus) and folds typed events
//! into these records.
//!
//! ## Privacy posture (A2)
//!
//! No field on [`SessionAggregate`] or [`AnalyticsRecord`] is a free-text
//! content field: there is no `title`, `url`, `prompt`, `content`, `body`
//! or `snippet`. The only string is the opaque session id (itself a
//! content-free grammar from `braid_model::session_identity`); every other
//! field is a count or a duration. The A2 scanner test
//! (`tests/analytics.rs`) serializes every record and asserts none of the
//! forbidden field names or URL schemes appear.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Default retention for analytics records (T1: "configurable retention").
/// Mirrors the M177 event-log retention (7 days) so analytics and events
/// age out together.
pub const DEFAULT_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// The opt-in switch (T2: "default off until onboarding choice").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AnalyticsConfig {
    /// Whether the user opted in. `false` until the onboarding choice.
    pub enabled: bool,
    /// How long records survive before the retention sweep prunes them.
    pub retention_ms: u64,
}

impl Default for AnalyticsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            retention_ms: DEFAULT_RETENTION_MS,
        }
    }
}

impl AnalyticsConfig {
    /// An opted-in config (T2: the onboarding "yes").
    #[must_use]
    pub fn enabled() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }

    /// An opted-out config (T2: the default, or the onboarding "no").
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }
}

/// One session's aggregate rollup (T1: "turn durations, wait times, review
/// latency, apply outcomes"). Counts and durations only — never content
/// (A2). Fields are additive: a new event folds into the existing
/// aggregate for its session.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct SessionAggregate {
    /// How many turns completed for this session.
    pub turn_count: u64,
    /// Sum of completed turn durations (epoch-ms). Divide by
    /// `turn_count` for the mean.
    pub total_turn_duration_ms: u64,
    /// Turns that reached the needs-attention state.
    pub needs_attention_count: u64,
    /// Artifacts received for this session's repo (apply pipeline input).
    pub artifacts_received: u64,
    /// Artifacts applied into a worktree (apply outcomes).
    pub artifacts_applied: u64,
    /// CI runs on the session's branch that failed.
    pub ci_failures: u64,
    /// CI runs on the session's branch that passed.
    pub ci_passes: u64,
}

impl SessionAggregate {
    /// Folds one completed turn into the rollup (T1).
    pub fn add_turn_completed(&mut self, duration_ms: u64) {
        self.turn_count = self.turn_count.saturating_add(1);
        self.total_turn_duration_ms = self.total_turn_duration_ms.saturating_add(duration_ms);
    }

    /// Records one needs-attention observation (T1: "wait times").
    pub fn add_needs_attention(&mut self) {
        self.needs_attention_count = self.needs_attention_count.saturating_add(1);
    }

    /// Records one artifact received (T1: "apply outcomes" input).
    pub fn add_artifact_received(&mut self) {
        self.artifacts_received = self.artifacts_received.saturating_add(1);
    }

    /// Records one artifact applied (T1: "apply outcomes").
    pub fn add_artifact_applied(&mut self) {
        self.artifacts_applied = self.artifacts_applied.saturating_add(1);
    }

    /// Records one CI failure (T1).
    pub fn add_ci_failed(&mut self) {
        self.ci_failures = self.ci_failures.saturating_add(1);
    }

    /// Records one CI pass (T1).
    pub fn add_ci_passed(&mut self) {
        self.ci_passes = self.ci_passes.saturating_add(1);
    }
}

/// One persisted analytics record (T1): the opaque session id, the
/// aggregate rollup, and the epoch-ms window the rollup covers. No content
/// (A2): the only string is the session id, which is a content-free
/// grammar from `braid_model::session_identity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AnalyticsRecord {
    /// The opaque session id (`compose_session_id` grammar; no content).
    pub session_id: String,
    /// The aggregate rollup for this session.
    pub aggregate: SessionAggregate,
    /// When the first event for this record fired (epoch-ms).
    pub started_at_ms: u64,
    /// When the last event for this record fired (epoch-ms).
    pub last_activity_ms: u64,
}

impl AnalyticsRecord {
    /// Builds a fresh record for one session at `at_ms`.
    #[must_use]
    pub fn new(session_id: String, at_ms: u64) -> Self {
        Self {
            session_id,
            aggregate: SessionAggregate::default(),
            started_at_ms: at_ms,
            last_activity_ms: at_ms,
        }
    }

    /// Folds one completed turn into the record (T1).
    pub fn fold_turn_completed(&mut self, duration_ms: u64, at_ms: u64) {
        self.aggregate.add_turn_completed(duration_ms);
        self.touch(at_ms);
    }

    /// Folds one needs-attention observation (T1).
    pub fn fold_needs_attention(&mut self, at_ms: u64) {
        self.aggregate.add_needs_attention();
        self.touch(at_ms);
    }

    /// Folds one artifact received (T1).
    pub fn fold_artifact_received(&mut self, at_ms: u64) {
        self.aggregate.add_artifact_received();
        self.touch(at_ms);
    }

    /// Folds one artifact applied (T1).
    pub fn fold_artifact_applied(&mut self, at_ms: u64) {
        self.aggregate.add_artifact_applied();
        self.touch(at_ms);
    }

    /// Folds one CI failure (T1).
    pub fn fold_ci_failed(&mut self, at_ms: u64) {
        self.aggregate.add_ci_failed();
        self.touch(at_ms);
    }

    /// Folds one CI pass (T1).
    pub fn fold_ci_passed(&mut self, at_ms: u64) {
        self.aggregate.add_ci_passed();
        self.touch(at_ms);
    }

    /// Advances the last-activity stamp (T1 window). Public so the
    /// daemon's collector can touch a record's window when it observes a
    /// lifecycle event that carries no aggregate field of its own.
    pub fn touch(&mut self, at_ms: u64) {
        self.last_activity_ms = self.last_activity_ms.max(at_ms);
    }

    /// Whether this record aged past `retention_ms` relative to `now_ms`
    /// (T1: the retention sweep predicate).
    #[must_use]
    pub fn is_expired(&self, retention_ms: u64, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.last_activity_ms) > retention_ms
    }
}

/// The CSV export header (T3): the columns `export_csv` writes, in order.
pub const CSV_HEADER: &str = "session_id,turn_count,total_turn_duration_ms,needs_attention_count,artifacts_received,artifacts_applied,ci_failures,ci_passes,started_at_ms,last_activity_ms";
