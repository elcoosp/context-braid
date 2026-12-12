//! The M185 session-analytics collector (`docs/milestones/M185.md`):
//! local-only analytics about sessions and turns with strict privacy
//! controls.
//!
//! > **T1.** Aggregate tables … derived from events; no content;
//! > configurable retention; one-click delete.
//! > **T2.** Opt-in switch default off until onboarding choice.
//! > **T3.** Export CSV/JSON; schema docs.
//!
//! The collector is a thin subscriber over the M177 [`EventBus`]
//! (`crate::event_bus`): it folds typed [`Event`]s into
//! [`AnalyticsRecord`]s keyed by session id. Privacy is structural (A2):
//! the only string the collector ever stores is the opaque session id
//! from the event subject — never the source event's title, url, prompt
//! or content (those do not exist on the typed [`Event`] anyway; the
//! catalogue is redacted at the source, M177 T3).
//!
//! ## Opt-in (T2)
//!
//! [`AnalyticsConfig::default`] is disabled; the collector built from it
//! records nothing until [`AnalyticsConfig::enabled`] is set. Disabling
//! a running collector ([`AnalyticsCollector::disable_and_purge`]) stops
//! collection and purges every stored record (A1).
//!
//! ## Retention (T1)
//!
//! [`AnalyticsCollector::sweep`] prunes records whose last activity aged
//! past the configured retention window; the daemon drives it on the
//! same cadence as the M177 event-log prune.

use braid_model::analytics::{AnalyticsConfig, AnalyticsRecord, CSV_HEADER, DEFAULT_RETENTION_MS};
use braid_model::event_catalogue::{Event, EventKind};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// The M185 analytics collector (T1/T2/T3). A thin in-process aggregator
/// over the M177 event bus; the daemon owns one and folds events as they
/// publish.
pub struct AnalyticsCollector {
    config: Mutex<AnalyticsConfig>,
    records: Mutex<BTreeMap<String, AnalyticsRecord>>,
    /// The `turn.started` timestamps the collector is mid-aggregation on,
    /// so a later `turn.completed` can compute the duration (T1: "turn
    /// durations"). Keyed by session id (the subject of both events).
    open_turns: Mutex<BTreeMap<String, u64>>,
}

impl AnalyticsCollector {
    /// Builds a collector over `config` (T2: opt-in).
    #[must_use]
    pub fn new(config: AnalyticsConfig) -> Self {
        Self {
            config: Mutex::new(config),
            records: Mutex::new(BTreeMap::new()),
            open_turns: Mutex::new(BTreeMap::new()),
        }
    }

    /// Ingests one event (T1). When opted-out this is a no-op (T2). The
    /// collector never panics on a poisoned lock: it treats poison as
    /// "stop recording" so a panicking thread cannot corrupt analytics.
    pub fn ingest(&self, event: &Event) {
        if !self.enabled() {
            return;
        }
        let Some(session_id) = session_id_of(&event.subject) else {
            return;
        };
        match event.kind {
            EventKind::TurnStarted => {
                if let Ok(mut open) = self.open_turns.lock() {
                    open.insert(session_id.clone(), event.at_ms);
                }
                self.touch_record(&session_id, event.at_ms);
            }
            EventKind::TurnCompleted => {
                let duration = self.take_open_turn(&session_id, event.at_ms);
                if let Some(d) = duration {
                    self.fold(&session_id, |rec| rec.fold_turn_completed(d, event.at_ms));
                } else {
                    // A completion without a seen start (event-bus replay
                    // mid-stream): still count the turn with a zero
                    // duration so the rollup never under-reports.
                    self.fold(&session_id, |rec| rec.fold_turn_completed(0, event.at_ms));
                }
            }
            EventKind::NeedsAttention => {
                self.fold(&session_id, |rec| rec.fold_needs_attention(event.at_ms));
            }
            EventKind::ArtifactReceived => {
                self.fold(&session_id, |rec| rec.fold_artifact_received(event.at_ms));
            }
            EventKind::ArtifactApplied => {
                self.fold(&session_id, |rec| rec.fold_artifact_applied(event.at_ms));
            }
            EventKind::CiFailed => {
                self.fold(&session_id, |rec| rec.fold_ci_failed(event.at_ms));
            }
            EventKind::CiPassed => {
                self.fold(&session_id, |rec| rec.fold_ci_passed(event.at_ms));
            }
            // Session lifecycle and git/permission/config events touch the
            // record's window so the retention sweep sees activity, but
            // carry no aggregate field of their own.
            EventKind::SessionStarted
            | EventKind::SessionUpdated
            | EventKind::SessionArchived
            | EventKind::SessionExpired
            | EventKind::GitDirty
            | EventKind::GitClean
            | EventKind::GitBranchChanged
            | EventKind::PrReviewRequested
            | EventKind::PermissionChanged
            | EventKind::ConfigChanged => {
                self.touch_record(&session_id, event.at_ms);
            }
        }
    }

    /// Returns a snapshot of the stored records, ordered by session id
    /// (T1/T3: the export input).
    #[must_use]
    pub fn records(&self) -> Vec<AnalyticsRecord> {
        let Ok(records) = self.records.lock() else {
            return Vec::new();
        };
        records.values().cloned().collect()
    }

    /// Disables collection and purges every stored record (A1: "disabling
    /// analytics stops collection and optionally purges data within 1 s").
    /// Returns how many records were purged. Subsequent [`Self::ingest`]
    /// calls are no-ops until the collector is re-enabled.
    pub fn disable_and_purge(&self, _now_ms: u64) -> usize {
        if let Ok(mut config) = self.config.lock() {
            config.enabled = false;
        }
        let purged = if let Ok(mut records) = self.records.lock() {
            let n = records.len();
            records.clear();
            n
        } else {
            0
        };
        if let Ok(mut open) = self.open_turns.lock() {
            open.clear();
        }
        purged
    }

    /// Re-enables collection (the onboarding "yes" after a prior opt-out).
    pub fn enable(&self) {
        if let Ok(mut config) = self.config.lock() {
            config.enabled = true;
        }
    }

    /// The retention sweep (T1): prunes records whose last activity aged
    /// past the configured retention window relative to `now_ms`. Returns
    /// how many were pruned.
    pub fn sweep(&self, now_ms: u64) -> usize {
        let retention_ms = match self.config.lock() {
            Ok(config) => config.retention_ms,
            Err(_) => DEFAULT_RETENTION_MS,
        };
        let Ok(mut records) = self.records.lock() else {
            return 0;
        };
        let before = records.len();
        records.retain(|_, rec| !rec.is_expired(retention_ms, now_ms));
        before - records.len()
    }

    /// Exports the records as JSON (T3).
    ///
    /// # Errors
    ///
    /// Returns an error only on a serialization failure (never, given the
    /// record shape).
    pub fn export_json(&self) -> anyhow::Result<String> {
        Ok(serde_json::to_string_pretty(&self.records())?)
    }

    /// Exports the records as CSV (T3) with the [`CSV_HEADER`] columns.
    ///
    /// # Errors
    ///
    /// Never fails in practice (CSV formatting is infallible); the
    /// `Result` mirrors [`Self::export_json`] so the two exports share one
    /// call shape.
    pub fn export_csv(&self) -> anyhow::Result<String> {
        let mut out = String::from(CSV_HEADER);
        out.push('\n');
        for rec in self.records() {
            use std::fmt::Write as _;
            // The CSV row is infallible to format onto a String; ignore the
            // unreachable fmt::Error (Write::write_fmt on String never fails).
            let _ = writeln!(
                out,
                "{},{},{},{},{},{},{},{},{},{}",
                rec.session_id,
                rec.aggregate.turn_count,
                rec.aggregate.total_turn_duration_ms,
                rec.aggregate.needs_attention_count,
                rec.aggregate.artifacts_received,
                rec.aggregate.artifacts_applied,
                rec.aggregate.ci_failures,
                rec.aggregate.ci_passes,
                rec.started_at_ms,
                rec.last_activity_ms,
            );
        }
        Ok(out)
    }

    /// Whether collection is currently enabled (T2).
    fn enabled(&self) -> bool {
        match self.config.lock() {
            Ok(config) => config.enabled,
            Err(_) => false,
        }
    }

    /// Takes (and removes) the open-turn start timestamp for `session_id`,
    /// returning the turn duration if a start was recorded.
    fn take_open_turn(&self, session_id: &str, completed_at_ms: u64) -> Option<u64> {
        let Ok(mut open) = self.open_turns.lock() else {
            return None;
        };
        open.remove(session_id)
            .map(|started| completed_at_ms.saturating_sub(started))
    }

    /// Ensures a record exists for `session_id` and advances its window.
    fn touch_record(&self, session_id: &str, at_ms: u64) {
        let Ok(mut records) = self.records.lock() else {
            return;
        };
        records
            .entry(session_id.to_string())
            .or_insert_with(|| AnalyticsRecord::new(session_id.to_string(), at_ms))
            .touch(at_ms);
    }

    /// Folds one increment into the record for `session_id`.
    fn fold(&self, session_id: &str, f: impl FnOnce(&mut AnalyticsRecord)) {
        let Ok(mut records) = self.records.lock() else {
            return;
        };
        let rec = records
            .entry(session_id.to_string())
            .or_insert_with(|| AnalyticsRecord::new(session_id.to_string(), 0));
        f(rec);
    }
}

/// Extracts the opaque session id from an event subject (A2: never the
/// title/url/prompt). The catalogue's session/turn subjects carry the
/// joinable id; the publisher joins an artifact/CI/git event to its session
/// by giving it a `session:` subject (the session that owns the change).
fn session_id_of(subject: &braid_model::EventSubject) -> Option<String> {
    let s = subject.as_str();
    s.strip_prefix("session:")
        .or_else(|| s.strip_prefix("turn:"))
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::analytics::AnalyticsConfig;

    #[test]
    fn disabled_collector_records_nothing() {
        let c = AnalyticsCollector::new(AnalyticsConfig::disabled());
        c.ingest(&Event::new(
            EventKind::TurnStarted,
            braid_model::EventSubject::session("s1"),
            0,
        ));
        assert_eq!(c.records().len(), 0);
    }
}
