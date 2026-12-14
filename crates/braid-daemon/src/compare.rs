//! The M187 outcome-linked comparison join (`docs/milestones/M187.md`
//! T1: "Join turns ↔ artifacts ↔ tests ↔ PR results"): folds the M185
//! [`AnalyticsCollector`] records and the artifact store's per-artifact
//! facts into the pure engine's [`OutcomeSample`] rows.
//!
//! > **T1.** Join turns ↔ artifacts ↔ tests ↔ PR results; compute
//! > per-platform/agent stats with confidence intervals and minimum
//! > sample sizes.
//!
//! The engine (`braid_model::compare`) stays store-free and
//! deterministic (A2); this module is the only place where both sides of
//! the join are visible. The agent id parses out of the M72 session
//! grammar (`braid_model::compare::agent_id_of_session`) — a
//! content-free identifier, never a title or URL (the M185 privacy
//! posture carries over: counts, durations and rates only).

use crate::analytics::AnalyticsCollector;
use braid_model::analytics::AnalyticsRecord;
use braid_model::compare::{OutcomeSample, outcome_sample_from_record};
use std::collections::BTreeMap;

/// One artifact's outcome facts (the store's view of one artifact):
/// what the M140/M142/M143/M77 seams recorded about it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArtifactFacts {
    /// The session the artifact came from (the M72 grammar id; `None`
    /// when unassigned).
    pub session_id: Option<String>,
    /// The repository label the artifact was applied to, when known.
    pub repo: Option<String>,
    /// The artifact was applied into a worktree (M140 `artifact.applied`).
    pub applied: bool,
    /// The M142 review-loop verdict, when the loop ran.
    pub review: Option<ReviewVerdict>,
    /// The artifact was published (M143 PR opened).
    pub published: bool,
    /// The opened PR merged (the M77 receipt).
    pub merged: bool,
    /// Whether the M185 collector already counted this artifact's
    /// receipt (it was enabled at receipt time). When `false`, the join
    /// counts the receipt itself so the apply-rate denominator stays
    /// honest even with analytics opted out.
    pub collector_counted_receipt: bool,
}

/// The M142 review-loop verdict (the `artifact_reviews` status,
/// vocabulary `passed` / `failed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewVerdict {
    /// The loop's build/lint/test run passed.
    Passed,
    /// The loop failed (the excerpt rides the store record, never here).
    Failed,
}

/// The joined per-agent samples (T1, all-repo scope): one
/// [`OutcomeSample`] per agent, folding the collector's records and the
/// store's facts. Deterministic: the fold is a `BTreeMap` and the engine
/// sorts its output.
#[must_use]
pub fn outcome_samples(records: &[AnalyticsRecord], facts: &[ArtifactFacts]) -> Vec<OutcomeSample> {
    let mut rows: BTreeMap<String, OutcomeSample> = BTreeMap::new();
    for record in records {
        let sample = outcome_sample_from_record(record);
        // Records and facts fold under the same agent key; a record
        // whose session grammar is unparseable folds under "unknown"
        // (the engine's fallback), never dropped.
        let entry = rows.entry(sample.agent_id.clone()).or_default();
        entry.agent_id.clone_from(&sample.agent_id);
        // The turn dimension rides the records; the artifact dimension
        // folds from the store's facts below (one source per dimension —
        // the records' artifact aggregates and the facts measure the
        // same artifacts, and folding both would double-count).
        entry.turns = entry.turns.saturating_add(sample.turns);
        entry.turn_duration_total_ms = entry
            .turn_duration_total_ms
            .saturating_add(sample.turn_duration_total_ms);
        entry.artifacts_received = entry
            .artifacts_received
            .saturating_add(sample.artifacts_received);
    }
    for fact in facts {
        let agent = fact
            .session_id
            .as_deref()
            .and_then(braid_model::compare::agent_id_of_session)
            .unwrap_or_else(|| "unknown".to_string());
        let entry = rows.entry(agent).or_insert_with(|| OutcomeSample {
            agent_id: fact
                .session_id
                .as_deref()
                .and_then(braid_model::compare::agent_id_of_session)
                .unwrap_or_else(|| "unknown".to_string()),
            ..OutcomeSample::default()
        });
        if !fact.collector_counted_receipt {
            entry.artifacts_received = entry.artifacts_received.saturating_add(1);
        }
        if fact.applied {
            entry.artifacts_applied = entry.artifacts_applied.saturating_add(1);
        }
        match fact.review {
            Some(ReviewVerdict::Passed) => {
                entry.review_passed = entry.review_passed.saturating_add(1);
            }
            Some(ReviewVerdict::Failed) => {
                entry.review_failed = entry.review_failed.saturating_add(1);
            }
            None => {}
        }
        if fact.published {
            entry.prs_opened = entry.prs_opened.saturating_add(1);
        }
        if fact.merged {
            entry.prs_merged = entry.prs_merged.saturating_add(1);
        }
    }
    rows.into_values().collect()
}

/// The T3 per-repo join: repo-scoped samples from the facts alone (the
/// M185 records carry no repo label, so the per-repo receipt basis is
/// the store's facts). One row per `(agent, repo)`.
#[must_use]
pub fn outcome_samples_by_repo(facts: &[ArtifactFacts]) -> Vec<OutcomeSample> {
    let mut rows: BTreeMap<(String, String), OutcomeSample> = BTreeMap::new();
    for fact in facts {
        let (Some(agent), Some(repo)) = (
            fact.session_id
                .as_deref()
                .and_then(braid_model::compare::agent_id_of_session),
            fact.repo.clone(),
        ) else {
            continue;
        };
        let entry = rows
            .entry((agent.clone(), repo.clone()))
            .or_insert_with(|| OutcomeSample {
                agent_id: agent,
                repo: Some(repo),
                ..OutcomeSample::default()
            });
        entry.artifacts_received = entry.artifacts_received.saturating_add(1);
        if fact.applied {
            entry.artifacts_applied = entry.artifacts_applied.saturating_add(1);
        }
        match fact.review {
            Some(ReviewVerdict::Passed) => {
                entry.review_passed = entry.review_passed.saturating_add(1);
            }
            Some(ReviewVerdict::Failed) => {
                entry.review_failed = entry.review_failed.saturating_add(1);
            }
            None => {}
        }
        if fact.published {
            entry.prs_opened = entry.prs_opened.saturating_add(1);
        }
        if fact.merged {
            entry.prs_merged = entry.prs_merged.saturating_add(1);
        }
    }
    rows.into_values().collect()
}

/// Convenience: the collector's current records snapshot joined with the
/// given facts (the daemon calls this on the read path; the collector's
/// `records()` is the M185 T3 read seam).
#[must_use]
pub fn outcome_samples_from_collector(
    collector: &AnalyticsCollector,
    facts: &[ArtifactFacts],
) -> Vec<OutcomeSample> {
    outcome_samples(&collector.records(), facts)
}
