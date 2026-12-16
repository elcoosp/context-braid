//! The M186 daemon join (`docs/milestones/M186.md`): the only place where
//! the M185 [`AnalyticsCollector`] records, the store facts and the M110
//! notification policy are visible together.
//!
//! > **A1.** Insights computed only from the local analytics store;
//! > numbers match raw exports in tests.
//! > **A2.** Digest respects notification policies.
//!
//! The engine (`braid_model::insights`) stays store-free and
//! deterministic; this module folds the collector's records into it,
//! gates the weekly digest through the same [`NotifyGate`] every other
//! notification passes, and renders the digest copy through the i18n
//! pipeline (INV-07). The dashboard view and T3's native Charts render in
//! the macOS app (out of this repository); the
//! [`braid_model::insights::chart_series`] counts are the chart seam the
//! app consumes.

use crate::analytics::AnalyticsCollector;
use crate::notify_policy::NotifyGate;
use braid_model::insights::{
    DigestSchedule, InsightSuggestion, InsightsReport, WindowKind, build_report,
};
use std::collections::BTreeMap;

/// The per-session store facts (repo/platform labels) joined into the
/// report — content-free identifiers only (the M185 privacy posture).
pub type Facts = BTreeMap<String, braid_model::insights::SessionFacts>;

/// The digest's own switch (A2): off means the policy engine is never
/// consulted — no policy can resurrect a disabled digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DigestGate {
    enabled: bool,
    /// The platform clock's UTC offset (the M193 seam) for the schedule.
    utc_offset_seconds: i64,
}

impl DigestGate {
    /// The enabled gate at a local-hour schedule with the given offset.
    #[must_use]
    pub fn enabled(utc_offset_seconds: i64) -> Self {
        Self {
            enabled: true,
            utc_offset_seconds,
        }
    }

    /// The off switch.
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            utc_offset_seconds: 0,
        }
    }

    /// The schedule the gate encodes (Monday 08:00 local by default).
    #[must_use]
    pub fn schedule(&self) -> DigestSchedule {
        DigestSchedule {
            enabled: self.enabled,
            local_hour: 8,
            utc_offset_seconds: self.utc_offset_seconds,
        }
    }
}

/// The digest delivery verdict: `Deliver` carries the due instant the
/// actor schedules against; `Suppress` records the reason (the M110
/// "every suppression has a recorded reason" convention).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DigestGateDecision {
    /// Deliver the weekly digest at `due_ms`.
    Deliver {
        /// Epoch-ms the digest becomes due.
        due_ms: u64,
        /// The recorded reason.
        reason: String,
    },
    /// Suppress the digest; the reason records why.
    Suppress {
        /// The recorded suppression reason.
        reason: String,
    },
}

/// Computes the weekly report from the collector's records (A1: the only
/// inputs are the analytics store rows and the content-free facts map).
#[must_use]
pub fn report_from_collector(
    collector: &AnalyticsCollector,
    facts: &Facts,
    now_ms: u64,
    kind: WindowKind,
) -> InsightsReport {
    build_report(&collector.records(), facts, now_ms, kind)
}

/// Decides the weekly digest (A2): the schedule's off switch first, then
/// the same M110 policy gate every notification passes (`Digest` kind,
/// global scope). A due digest with a passing policy delivers with its
/// due instant; quiet hours and focus/low-power conditions suppress it.
#[must_use]
pub fn digest_decision(gate: &NotifyGate, digest: &DigestGate, now_ms: u64) -> DigestGateDecision {
    let schedule = digest.schedule();
    if !schedule.enabled {
        return DigestGateDecision::Suppress {
            reason: "digest_disabled".to_string(),
        };
    }
    let due_ms = braid_model::insights::next_digest_due_ms(now_ms, &schedule);
    if !braid_model::insights::digest_due(now_ms, 0, &schedule) {
        return DigestGateDecision::Suppress {
            reason: "not_due".to_string(),
        };
    }
    match gate.decide(
        braid_model::notify_policy::NotificationKind::Digest,
        "",
        "",
        "",
        false,
        false,
    ) {
        // A passing policy either delivers now or coalesces into its own
        // digest window — both mean the weekly digest goes out.
        braid_model::notify_policy::Decision::Notify { reason, .. }
        | braid_model::notify_policy::Decision::Digest { reason, .. } => {
            DigestGateDecision::Deliver { due_ms, reason }
        }
        braid_model::notify_policy::Decision::Suppress { reason } => DigestGateDecision::Suppress {
            reason: reason.code().to_string(),
        },
    }
}

/// The localized weekly digest copy (INV-07): the title carries the turn
/// count, the body the attention share and the top suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestCopy {
    /// The localized title.
    pub title: String,
    /// The localized body.
    pub body: String,
}

/// Renders the localized digest copy for one report (INV-07: no
/// hard-coded language in user-visible strings).
#[must_use]
pub fn digest_payload(report: &InsightsReport) -> DigestCopy {
    let locale = std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en".to_string());
    let suggestion = top_suggestion_phrase(report);
    let title = rust_i18n::t!(
        "notify.insights.digest_title",
        locale = locale.as_str(),
        turns = report.totals.turns,
    )
    .to_string();
    let body = rust_i18n::t!(
        "notify.insights.digest_body",
        locale = locale.as_str(),
        attention_pct = braid_model::insights::attention_share_pct(report),
        suggestion = suggestion.as_str(),
    )
    .to_string();
    DigestCopy { title, body }
}

/// The first suggestion's localized phrase; an empty report localizes to
/// the quiet-week phrase.
fn top_suggestion_phrase(report: &InsightsReport) -> String {
    let locale = std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en".to_string());
    let evaluated = braid_model::insights::suggestions(report);
    let suggestion: Option<&InsightSuggestion> = evaluated.first();
    let (key, platform) = match suggestion {
        Some(s) if s.kind == braid_model::insights::InsightSuggestionKind::ParallelizeWorktrees => {
            (
                "notify.insights.suggestion_parallelize",
                s.platform.clone().unwrap_or_else(|| "unknown".to_string()),
            )
        }
        Some(s) if s.kind == braid_model::insights::InsightSuggestionKind::ReviewBacklog => {
            ("notify.insights.suggestion_review_backlog", String::new())
        }
        Some(s) if s.kind == braid_model::insights::InsightSuggestionKind::CiAttention => {
            ("notify.insights.suggestion_ci_attention", String::new())
        }
        _ => ("notify.insights.suggestion_quiet_week", String::new()),
    };
    if platform.is_empty() {
        rust_i18n::t!(key, locale = locale.as_str()).to_string()
    } else {
        rust_i18n::t!(key, locale = locale.as_str(), platform = platform.as_str()).to_string()
    }
}
