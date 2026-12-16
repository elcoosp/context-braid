//! The M194 standup engine (`docs/milestones/M194.md`): the store-free,
//! deterministic model behind the standup and changelog generator. The
//! daemon folds durable store rows into [`StandupInput`]; this module
//! groups the window's work by project and issue (T1) and the renderer
//! (`standup_render`) prints the three T2 formats.
//!
//! > **T1.** Deterministic summary from git/forge/session data with
//! > grouping by project and issue; optional on-device phrasing (M188).
//! > **T3.** Schedules and templates.
//!
//! > **A1.** Summaries are accurate on fixtures and contain no session
//! > content beyond titles/notes.
//! > **A2.** Generation runs fully offline.
//!
//! Privacy is structural (A1): the input types carry titles, the user's
//! own notes and metadata only — there is no field a conversation body
//! could ride. Determinism is structural (A2): every function is a pure
//! function of its arguments (the caller passes the clock), so identical
//! input renders byte-identical output and nothing in the module touches
//! the network or the environment.

use crate::issues::{IssueLinkConfig, parse_issue_keys};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Milliseconds in one UTC day (the windows are UTC-calendar based,
/// mirroring the M16 insights windows).
const DAY_MS: i64 = 86_400_000;

/// The report window the generator covers (T1: "daily/weekly summary").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StandupWindow {
    /// The UTC day containing `now_ms` (00:00 → next 00:00).
    Day,
    /// The Monday 00:00 UTC → next Monday week containing `now_ms`.
    Week,
}

impl StandupWindow {
    /// The stable wire name (`--window` value, JSON).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
        }
    }
}

/// One landed work item (a commit or an opened pull request), metadata
/// only: subject line, agent platform, owning session, timestamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandupWorkItem {
    /// The repository the work landed in (the section key, T1).
    pub repo: String,
    /// Commit or pull request.
    pub kind: WorkKind,
    /// The subject line (commit subject, PR title or the ledger's bounded
    /// detail line — never a diff or a conversation body).
    pub subject: String,
    /// The agent platform id (`zai`, `claude-code`, …); empty for
    /// human-authored work.
    pub platform: String,
    /// The session the work is attributed to (M72); empty when unlinked.
    pub session_id: String,
    /// Epoch-ms the work landed.
    pub at_ms: u64,
}

/// The work item's landing shape (T2's release-notes draft separates the
/// two).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkKind {
    /// A commit in the repository.
    Commit,
    /// An opened pull request (the M143 publish seam).
    PullRequest,
}

/// One agent session's standup row (A1: titles/notes only). The note is
/// the user's own annotation — conversation content never rides the
/// record (the M72 T4 privacy posture, extended with the note slot).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandupSessionEntry {
    /// The stable session id (M72).
    pub session_id: String,
    /// The reporter's title, when published (T4: titles only).
    pub title: Option<String>,
    /// The user's own note, when one exists.
    pub note: Option<String>,
    /// The agent/platform id.
    pub agent_id: String,
    /// The bound repository, when matched.
    pub repo: Option<String>,
    /// The bounded turn count.
    pub turns: u32,
    /// Epoch-ms of the last activity.
    pub last_activity_ms: u64,
}

/// The generator's input: the window and the window's raw rows (A1: the
/// only fields that exist).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandupInput {
    /// The window to summarize.
    pub window: StandupWindow,
    /// The "now" the window and the schedule are computed against (A2:
    /// the caller passes the clock; the engine never reads one).
    pub now_ms: u64,
    /// The sessions active in the window.
    pub sessions: Vec<StandupSessionEntry>,
    /// The work landed in the window.
    pub work: Vec<StandupWorkItem>,
}

/// One issue group inside a repository section (T1's "grouping by
/// project and issue").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandupIssueGroup {
    /// The parsed issue key (`OPS-12`, `#45`); `None` is the ungrouped
    /// "general work" bucket.
    pub issue: Option<String>,
    /// The group's items, oldest first.
    pub items: Vec<StandupWorkItem>,
}

/// One repository section (T1: grouping by project).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandupSection {
    /// The repository path (the section key).
    pub repo: String,
    /// The issue groups keyed first (sorted by key), the ungrouped
    /// "general work" bucket last; items oldest first within a group.
    pub issue_groups: Vec<StandupIssueGroup>,
}

/// The report's roll-up counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandupTotals {
    /// Repositories touched in the window.
    pub repos: usize,
    /// Work items landed (commits + pull requests).
    pub work_items: usize,
    /// Of which plain commits.
    pub commits: usize,
    /// Of which pull requests.
    pub pulls: usize,
    /// Sessions active in the window.
    pub sessions: usize,
    /// The sessions' total turn count.
    pub turns: u32,
}

/// The standup report (T1's output; the renderer's input).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandupReport {
    /// The window the report covers.
    pub window: StandupWindow,
    /// The window's inclusive start (epoch-ms).
    pub since_ms: u64,
    /// The window's exclusive end (epoch-ms).
    pub until_ms: u64,
    /// The instant the report was generated (the caller's clock).
    pub generated_ms: u64,
    /// One section per repository, sorted by repo path.
    pub sections: Vec<StandupSection>,
    /// The window's sessions, most recent first.
    pub sessions: Vec<StandupSessionEntry>,
    /// The roll-up counts.
    pub totals: StandupTotals,
}

/// The inclusive-start/exclusive-end bounds of the window containing
/// `now_ms` (UTC calendar math, mirroring the M16 insights windows).
#[must_use]
pub fn window_bounds_ms(now_ms: u64, window: StandupWindow) -> (u64, u64) {
    let days = i64::try_from(now_ms).unwrap_or(0).div_euclid(DAY_MS);
    let (start, end) = match window {
        StandupWindow::Day => (days * DAY_MS, (days + 1) * DAY_MS),
        StandupWindow::Week => {
            let monday = days - weekday_monday0(days);
            (monday * DAY_MS, (monday + 7) * DAY_MS)
        }
    };
    (
        u64::try_from(start).unwrap_or(0),
        u64::try_from(end).unwrap_or(0),
    )
}

/// Builds the report over the input's rows (A1/A2: pure, metadata only).
/// Work outside the window is dropped; the rest groups by repository and
/// the M80 issue key parsed from each subject under the default local
/// link config (key parsing is local-only and always available; nothing
/// is fetched).
#[must_use]
pub fn build_report(input: &StandupInput) -> StandupReport {
    let (since_ms, until_ms) = window_bounds_ms(input.now_ms, input.window);
    let cfg = IssueLinkConfig::default();
    let mut by_repo: BTreeMap<&str, BTreeMap<Option<String>, Vec<StandupWorkItem>>> =
        BTreeMap::new();
    let mut commits = 0_usize;
    let mut pulls = 0_usize;
    for item in &input.work {
        if item.at_ms < since_ms || item.at_ms >= until_ms {
            continue;
        }
        match item.kind {
            WorkKind::Commit => commits += 1,
            WorkKind::PullRequest => pulls += 1,
        }
        let issue = parse_issue_keys(&item.subject, &cfg)
            .first()
            .map(|key| key.key.clone());
        let group_items = by_repo
            .entry(item.repo.as_str())
            .or_default()
            .entry(issue)
            .or_default();
        group_items.push(StandupWorkItem {
            repo: item.repo.clone(),
            kind: item.kind,
            subject: item.subject.clone(),
            platform: item.platform.clone(),
            session_id: item.session_id.clone(),
            at_ms: item.at_ms,
        });
    }
    let mut sections = Vec::with_capacity(by_repo.len());
    for (repo, groups) in by_repo {
        // The keyed groups keep the BTreeMap's sorted-key order; the
        // ungrouped "general work" bucket moves to the end.
        let mut ungrouped: Option<Vec<StandupWorkItem>> = None;
        let mut issue_groups: Vec<StandupIssueGroup> = Vec::new();
        for (issue, mut items) in groups {
            items.sort_by(|a, b| {
                a.at_ms
                    .cmp(&b.at_ms)
                    .then_with(|| a.subject.cmp(&b.subject))
            });
            match issue {
                Some(key) => issue_groups.push(StandupIssueGroup {
                    issue: Some(key),
                    items,
                }),
                None => ungrouped = Some(items),
            }
        }
        if let Some(items) = ungrouped {
            issue_groups.push(StandupIssueGroup { issue: None, items });
        }
        sections.push(StandupSection {
            repo: repo.to_string(),
            issue_groups,
        });
    }
    let mut sessions: Vec<StandupSessionEntry> = input
        .sessions
        .iter()
        .filter(|session| {
            session.last_activity_ms >= since_ms && session.last_activity_ms < until_ms
        })
        .cloned()
        .collect();
    sessions.sort_by(|a, b| {
        b.last_activity_ms
            .cmp(&a.last_activity_ms)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    let turns: u32 = sessions.iter().map(|session| session.turns).sum();
    StandupReport {
        window: input.window,
        since_ms,
        until_ms,
        generated_ms: input.now_ms,
        totals: StandupTotals {
            repos: sections.len(),
            work_items: commits + pulls,
            commits,
            pulls,
            sessions: sessions.len(),
            turns,
        },
        sections,
        sessions,
    }
}

/// The standup schedule (T3: "schedules and templates"): the window kind
/// and the local hour the generator fires at, mirroring the M16 digest
/// schedule's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandupSchedule {
    /// The schedule's off switch.
    pub enabled: bool,
    /// The window the scheduled run summarizes.
    pub kind: StandupWindow,
    /// The local hour of day (0–23) the run fires at.
    pub local_hour: u8,
    /// The platform clock's UTC offset in seconds (the M193 seam).
    pub utc_offset_seconds: i64,
}

/// The next due instant (epoch-ms) at or after `now_ms` under
/// `schedule`: the next `local_hour` boundary in local time — the next
/// day for a daily schedule whose hour has passed, the next Monday for
/// a weekly one.
#[must_use]
pub fn next_standup_due_ms(now_ms: u64, schedule: &StandupSchedule) -> u64 {
    let offset_ms = schedule.utc_offset_seconds.saturating_mul(1_000);
    let local_ms = i64::try_from(now_ms).unwrap_or(0).saturating_add(offset_ms);
    let local_days = local_ms.div_euclid(DAY_MS);
    let local_minute_of_day = local_ms.rem_euclid(DAY_MS) / 60_000;
    let target_minute = i64::from(schedule.local_hour) * 60;
    let mut due_local_days = match schedule.kind {
        StandupWindow::Day => local_days,
        StandupWindow::Week => local_days - weekday_monday0(local_days),
    };
    if local_minute_of_day > target_minute {
        due_local_days += match schedule.kind {
            StandupWindow::Day => 1,
            StandupWindow::Week => 7,
        };
    }
    let due = due_local_days * DAY_MS + target_minute * 60_000 - offset_ms;
    u64::try_from(due).unwrap_or(0)
}

/// Whether a scheduled run fires at `now_ms`: the schedule must be
/// enabled, the due instant reached, and the previous send must predate
/// that due instant (at most one run per due boundary).
#[must_use]
pub fn standup_due(now_ms: u64, last_sent_ms: u64, schedule: &StandupSchedule) -> bool {
    if !schedule.enabled {
        return false;
    }
    let due = next_standup_due_ms(now_ms, schedule);
    now_ms >= due && last_sent_ms < due
}

/// Weekday with Monday = 0 for a day count since the Unix epoch
/// (1970-01-01 was a Thursday, index 3).
#[must_use]
pub(crate) fn weekday_monday0(days: i64) -> i64 {
    (days + 3).rem_euclid(7)
}

/// Civil date for a day count since the Unix epoch (Howard Hinnant's
/// `civil_from_days`; public domain formulation) — the renderer's date
/// labels.
#[must_use]
pub(crate) fn civil_from_days(days: i64) -> (i64, i64, i64) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_bounds_cover_the_known_calendar() {
        // 2026-01-01 was a Thursday (epoch day 20 454).
        let thursday_ms = 20_454 * u64::try_from(DAY_MS).unwrap_or(0);
        let day = u64::try_from(DAY_MS).unwrap_or(0);
        let (since, until) = window_bounds_ms(thursday_ms, StandupWindow::Day);
        assert_eq!(since, thursday_ms, "the day window starts at UTC midnight");
        assert_eq!(until, since + day);
        let (week_since, week_until) = window_bounds_ms(thursday_ms, StandupWindow::Week);
        assert_eq!(
            week_since,
            20_451 * day,
            "the week window starts on Monday 1970-01-05-style alignment"
        );
        assert_eq!(week_until, week_since + 7 * day);
    }

    #[test]
    fn civil_math_matches_known_dates() {
        // 2026-01-01 is epoch day 20 454 (the M16 test pins this too).
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(weekday_monday0(20_454), 3);
        assert_eq!(weekday_monday0(20_458), 0);
    }

    #[test]
    fn empty_input_renders_an_empty_report() {
        let report = build_report(&StandupInput {
            window: StandupWindow::Day,
            now_ms: 0,
            sessions: Vec::new(),
            work: Vec::new(),
        });
        assert_eq!(report.sections.len(), 0);
        assert_eq!(report.totals.work_items, 0);
        assert_eq!(report.since_ms, 0);
    }
}
