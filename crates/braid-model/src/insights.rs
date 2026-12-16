//! The M186 insights engine (`docs/milestones/M186.md`): honest, local-only
//! week/month rollups over the M185 analytics store, the actionable
//! suggestions and the Monday-morning digest schedule.
//!
//! > **A1.** Insights computed only from the local analytics store;
//! > numbers match raw exports in tests.
//! > **A2.** Digest respects notification policies.
//!
//! This module is pure domain (the M1 crate-boundary rule): it folds
//! [`AnalyticsRecord`]s — the exact rows the M185 CSV/JSON export carries —
//! into [`InsightsReport`]s. Session-level granularity is what the store
//! retains, so a session is in-window when its activity overlaps
//! `[start, end)`; the sums are the export columns' sums (A1 is checked by
//! `crates/braid-daemon/tests/insights.rs`). Per-agent/repo/platform
//! breakdowns ride content-free identifiers only (the M72 session grammar
//! and the store facts), never titles or URLs (the M185 privacy posture).
//!
//! "Streaks / context switches / review latency" (the goal bullets) need
//! event-level history the session-level store does not retain — the
//! M186.x store extension fills them in; the window schema here is their
//! landing spot.

use crate::analytics::AnalyticsRecord;
use crate::compare::agent_id_of_session;
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::BTreeMap;

/// The report window (T1: "Dashboard (week/month)").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub enum WindowKind {
    /// Monday 00:00 UTC → next Monday.
    Week,
    /// The 1st 00:00 UTC → the 1st of the next month.
    Month,
}

impl WindowKind {
    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    /// Parses a wire name; `None` for unknown names.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "week" => Some(Self::Week),
            "month" => Some(Self::Month),
            _ => None,
        }
    }
}

/// The content-free store facts a session carries (T1 breakdown
/// dimensions): repository and platform labels. Opaque identifiers, never
/// titles or URLs (the M185 privacy posture).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionFacts {
    /// The repository label the session's artifacts applied to.
    pub repo: Option<String>,
    /// The reporter platform/browser id.
    pub platform: Option<String>,
}

/// One aggregate cell (the export columns' sums).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, JsonSchema)]
pub struct InsightsTotals {
    /// Confirmed working turns.
    pub turns: u64,
    /// Sum of turn durations.
    pub total_turn_duration_ms: u64,
    /// Needs-attention events.
    pub needs_attention: u64,
    /// Artifacts received.
    pub artifacts_received: u64,
    /// Artifacts applied into a worktree.
    pub artifacts_applied: u64,
    /// CI failures on the session's repo.
    pub ci_failures: u64,
    /// CI passes on the session's repo.
    pub ci_passes: u64,
}

impl InsightsTotals {
    /// Folds one record's aggregate in (the export columns, A1).
    pub fn add_record(&mut self, record: &AnalyticsRecord) {
        let a = &record.aggregate;
        self.turns = self.turns.saturating_add(a.turn_count);
        self.total_turn_duration_ms = self
            .total_turn_duration_ms
            .saturating_add(a.total_turn_duration_ms);
        self.needs_attention = self.needs_attention.saturating_add(a.needs_attention_count);
        self.artifacts_received = self.artifacts_received.saturating_add(a.artifacts_received);
        self.artifacts_applied = self.artifacts_applied.saturating_add(a.artifacts_applied);
        self.ci_failures = self.ci_failures.saturating_add(a.ci_failures);
        self.ci_passes = self.ci_passes.saturating_add(a.ci_passes);
    }
}

/// The week/month rollup (T1): totals plus the per-agent/platform/repo
/// breakdowns, computed only from the analytics store (A1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct InsightsReport {
    /// The window kind the report covers.
    pub kind: WindowKind,
    /// Inclusive window start (epoch-ms).
    pub start_ms: u64,
    /// Exclusive window end (epoch-ms).
    pub end_ms: u64,
    /// Sessions with activity inside the window.
    pub sessions_active: u64,
    /// The window's totals.
    pub totals: InsightsTotals,
    /// Per-agent breakdown (the M72 session-grammar agent id).
    pub per_agent: BTreeMap<String, InsightsTotals>,
    /// Per-repository breakdown (the store facts' repo label).
    pub per_repo: BTreeMap<String, InsightsTotals>,
    /// Per-platform breakdown (the store facts' platform id).
    pub per_platform: BTreeMap<String, InsightsTotals>,
}

/// The actionable suggestion (T2): a deterministic rule verdict over the
/// report, carrying the numbers it cites (A2 of M192's explainability
/// convention applies here too — no bare advice).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct InsightSuggestion {
    /// The rule that fired.
    pub kind: InsightSuggestionKind,
    /// The platform the rule points at, when the rule is per-platform.
    pub platform: Option<String>,
    /// The attention share the rule cites (0–100).
    pub attention_share_pct: u64,
}

/// The suggestion vocabulary (T2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub enum InsightSuggestionKind {
    /// Attention concentrates on one platform — try parallelizing across
    /// worktrees (the milestone's example).
    ParallelizeWorktrees,
    /// A share of received artifacts was never applied — review the
    /// backlog before starting new agents.
    ReviewBacklog,
    /// CI failures outnumber passes — check the failing loop first.
    CiAttention,
}

/// Computes the window bounds for `now_ms` (T1): weeks start Monday 00:00
/// UTC, months on the 1st 00:00 UTC. Deterministic, dependency-free civil
/// math (checked; a `now_ms` beyond the representable range clamps to the
/// Unix epoch).
#[must_use]
pub fn window_bounds_ms(now_ms: u64, kind: WindowKind) -> (u64, u64) {
    let days = i64::try_from(now_ms / 86_400_000).unwrap_or(0);
    match kind {
        WindowKind::Week => {
            let monday = days - weekday_monday0(days);
            (epoch_ms(monday), epoch_ms(monday + 7))
        }
        WindowKind::Month => {
            let (year, month, _) = civil_from_days(days);
            let start = days_from_civil(year, month, 1);
            let (ny, nm) = if month == 12 {
                (year + 1, 1)
            } else {
                (year, month + 1)
            };
            let end = days_from_civil(ny, nm, 1);
            (epoch_ms(start), epoch_ms(end))
        }
    }
}

/// Builds the report over `records` (the M185 store rows) for the window
/// containing `now_ms` (A1: the only input is the analytics store plus the
/// content-free facts map).
#[must_use]
pub fn build_report(
    records: &[AnalyticsRecord],
    facts: &BTreeMap<String, SessionFacts>,
    now_ms: u64,
    kind: WindowKind,
) -> InsightsReport {
    let (start_ms, end_ms) = window_bounds_ms(now_ms, kind);
    let mut report = InsightsReport {
        kind,
        start_ms,
        end_ms,
        sessions_active: 0,
        totals: InsightsTotals::default(),
        per_agent: BTreeMap::new(),
        per_repo: BTreeMap::new(),
        per_platform: BTreeMap::new(),
    };
    for record in records {
        // A session is in-window when its activity overlaps [start, end).
        if record.last_activity_ms < start_ms || record.started_at_ms >= end_ms {
            continue;
        }
        report.sessions_active = report.sessions_active.saturating_add(1);
        report.totals.add_record(record);
        let agent =
            agent_id_of_session(&record.session_id).unwrap_or_else(|| "unknown".to_string());
        let facts_entry = facts.get(&record.session_id).cloned().unwrap_or_default();
        let repo = facts_entry.repo.unwrap_or_else(|| "unknown".to_string());
        let platform = facts_entry
            .platform
            .unwrap_or_else(|| "unknown".to_string());
        fold_into(&mut report.per_agent, &agent, record);
        fold_into(&mut report.per_repo, &repo, record);
        fold_into(&mut report.per_platform, &platform, record);
    }
    report
}

/// The attention share (T1's "time waiting on agents" proxy): attention
/// events as a percent of turns (0–100; 0 when no turns ran).
#[must_use]
pub fn attention_share_pct(report: &InsightsReport) -> u64 {
    if report.totals.turns == 0 {
        return 0;
    }
    (report.totals.needs_attention.saturating_mul(100)) / report.totals.turns
}

/// The deterministic suggestion rules (T2). Each rule cites its numbers;
/// `ParallelizeWorktrees` fires at a ≥ 40 % attention share concentrated
/// ≥ 50 % on one platform.
#[must_use]
pub fn suggestions(report: &InsightsReport) -> Vec<InsightSuggestion> {
    let mut out = Vec::new();
    let share = attention_share_pct(report);
    if share >= 40 {
        // The platform holding the majority of the window's attention.
        let total_attention = report.totals.needs_attention;
        let top = report
            .per_platform
            .iter()
            .max_by_key(|(_, totals)| totals.needs_attention)
            .filter(|(_, totals)| {
                total_attention > 0
                    && totals.needs_attention.saturating_mul(100) >= total_attention * 50
            })
            .map(|(platform, _)| platform.clone());
        if let Some(platform) = top {
            out.push(InsightSuggestion {
                kind: InsightSuggestionKind::ParallelizeWorktrees,
                platform: Some(platform),
                attention_share_pct: share,
            });
        }
    }
    if report.totals.artifacts_received > 0
        && report.totals.artifacts_applied.saturating_mul(100)
            < report.totals.artifacts_received.saturating_mul(66)
    {
        out.push(InsightSuggestion {
            kind: InsightSuggestionKind::ReviewBacklog,
            platform: None,
            attention_share_pct: share,
        });
    }
    if report.totals.ci_failures > 0 && report.totals.ci_failures > report.totals.ci_passes {
        out.push(InsightSuggestion {
            kind: InsightSuggestionKind::CiAttention,
            platform: None,
            attention_share_pct: share,
        });
    }
    out
}

/// The chart-ready per-agent turn series (T3): the counts the M109
/// graphics service renders as the insights bar chart. Deterministic:
/// labels sorted, counts clamped to `u32`.
#[must_use]
pub fn chart_series(report: &InsightsReport) -> (Vec<String>, Vec<u32>) {
    let labels: Vec<String> = report.per_agent.keys().cloned().collect();
    let counts: Vec<u32> = report
        .per_agent
        .values()
        .map(|totals| u32::try_from(totals.turns).unwrap_or(u32::MAX))
        .collect();
    (labels, counts)
}

/// The digest schedule (T1: "digest notification Monday morning
/// (configurable)"): the local hour the digest fires at, plus the
/// platform clock's UTC offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct DigestSchedule {
    /// The digest's off switch (A2: the policy engine is never consulted
    /// while off).
    pub enabled: bool,
    /// The local hour of day (0–23) the digest fires at, Monday.
    pub local_hour: u8,
    /// The platform clock's UTC offset in seconds (the M193 seam).
    pub utc_offset_seconds: i64,
}

impl DigestSchedule {
    /// The default Monday-morning schedule: 08:00 local, enabled.
    #[must_use]
    pub fn default_enabled(utc_offset_seconds: i64) -> Self {
        Self {
            enabled: true,
            local_hour: 8,
            utc_offset_seconds,
        }
    }
}

/// The next Monday-morning due instant (epoch-ms) at or after `now_ms`
/// under `schedule` (T1).
#[must_use]
pub fn next_digest_due_ms(now_ms: u64, schedule: &DigestSchedule) -> u64 {
    let offset_ms = schedule.utc_offset_seconds.saturating_mul(1_000);
    let local_ms = i64::try_from(now_ms).unwrap_or(0).saturating_add(offset_ms);
    let local_days = local_ms.div_euclid(86_400_000);
    let local_minute_of_day = local_ms.rem_euclid(86_400_000) / 60_000;
    let target_minute = i64::from(schedule.local_hour).saturating_mul(60);
    let mut due_local_days = local_days - weekday_monday0(local_days);
    if local_minute_of_day > target_minute {
        due_local_days += 7;
    }
    let due_local_ms = due_local_days * 86_400_000 + target_minute * 60_000;
    let due = due_local_ms - offset_ms;
    u64::try_from(due).unwrap_or(0)
}

/// Whether the digest fires at `now_ms`: the schedule must be enabled,
/// the due instant reached, and the previous send must predate that due
/// instant (at most once per week, A2's policy-independent precondition).
#[must_use]
pub fn digest_due(now_ms: u64, last_sent_ms: u64, schedule: &DigestSchedule) -> bool {
    if !schedule.enabled {
        return false;
    }
    let due = next_digest_due_ms(now_ms, schedule);
    now_ms >= due && last_sent_ms < due
}

/// Weekday with Monday = 0 for a day count since the Unix epoch
/// (1970-01-01 was a Thursday, index 3).
fn weekday_monday0(days: i64) -> i64 {
    (days + 3).rem_euclid(7)
}

/// Inverse of `days_from_civil` (Howard Hinnant's algorithm; public
/// domain formulation).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Days since the Unix epoch for a civil date (Howard Hinnant's
/// algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn epoch_ms(days: i64) -> u64 {
    u64::try_from(days.saturating_mul(86_400).saturating_mul(1_000)).unwrap_or(0)
}

/// Folds one record into a breakdown cell.
fn fold_into(map: &mut BTreeMap<String, InsightsTotals>, key: &str, record: &AnalyticsRecord) {
    map.entry(key.to_string()).or_default().add_record(record);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekday_math_matches_the_known_calendar() {
        // 1970-01-01 was a Thursday (index 3).
        assert_eq!(weekday_monday0(0), 3);
        // 1970-01-05 was a Monday (index 0).
        assert_eq!(weekday_monday0(4), 0);
    }

    #[test]
    fn civil_round_trip_is_exact() {
        for days in [0, 1, 100, 20_000, 20_640] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days, "round trip for day {days}");
        }
        // 2026-01-01 is day 20454 from the epoch.
        let (y, m, d) = civil_from_days(20_454);
        assert_eq!((y, m, d), (2026, 1, 1));
    }
}
