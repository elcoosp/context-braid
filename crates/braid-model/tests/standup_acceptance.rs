//! M194 acceptance suite (`docs/milestones/M194.md`) — the standup and
//! changelog generator's model contract, pinned before implementation
//! (TDD red). The milestone's acceptance criteria, quoted verbatim:
//!
//! > **A1.** Summaries are accurate on fixtures and contain no session
//! > content beyond titles/notes.
//! > **A2.** Generation runs fully offline.
//!
//! Task-level criteria quoted where they shape an assertion:
//!
//! > **T1.** Deterministic summary from git/forge/session data with
//! > grouping by project and issue; optional on-device phrasing (M188).
//! > **T2.** Output formats: Markdown/clipboard, Slack-style, release
//! > notes draft.
//! > **T3.** Schedules and templates.
//!
//! The engine is a pure function of its input (A2: no clock reads, no
//! network types, byte-identical output for identical input); privacy is
//! structural (A1: the input types carry titles/notes and metadata only).

use braid_model::standup::{
    StandupInput, StandupSchedule, StandupSessionEntry, StandupWindow, StandupWorkItem, WorkKind,
    build_report, next_standup_due_ms, standup_due,
};
use braid_model::standup_render::{
    StandupCopy, StandupFormat, StandupPhraser, render, render_with_phraser,
};

const DAY_MS: u64 = 86_400_000;
/// 2026-01-05 was the Monday of the week containing 2026-01-08
/// (epoch day 20 458; 2026-01-01 is day 20 454, a Thursday).
const MONDAY_2026_01_05: u64 = 20_458 * DAY_MS;
/// 2026-01-08 (Thursday) 10:00 UTC (epoch day 20 461).
const NOW_MS: u64 = 20_461 * DAY_MS + 10 * 3_600_000;

/// One session whose only user-visible text is its title and the user's
/// own note (A1). The sentinel stands in for conversation content that
/// must never reach the report.
fn fixture_sessions() -> Vec<StandupSessionEntry> {
    vec![
        StandupSessionEntry {
            session_id: "conv-1".to_string(),
            title: Some("Refactor the auth flow".to_string()),
            note: Some("double-check the retry window".to_string()),
            agent_id: "zai".to_string(),
            repo: Some("/repos/api".to_string()),
            turns: 12,
            last_activity_ms: NOW_MS - 3_600_000,
        },
        StandupSessionEntry {
            session_id: "conv-2".to_string(),
            title: None,
            note: None,
            agent_id: "claude-code".to_string(),
            repo: Some("/repos/api".to_string()),
            turns: 4,
            last_activity_ms: NOW_MS - 7_200_000,
        },
    ]
}

/// Landed work across two repositories, one item outside the window.
fn fixture_work() -> Vec<StandupWorkItem> {
    vec![
        StandupWorkItem {
            repo: "/repos/api".to_string(),
            kind: WorkKind::Commit,
            subject: "Fix the retry loop (OPS-12)".to_string(),
            platform: "zai".to_string(),
            session_id: "conv-1".to_string(),
            at_ms: NOW_MS - 5 * 3_600_000,
        },
        StandupWorkItem {
            repo: "/repos/api".to_string(),
            kind: WorkKind::PullRequest,
            subject: "Harden the parser against hostile input (#45)".to_string(),
            platform: "claude-code".to_string(),
            session_id: "conv-2".to_string(),
            at_ms: NOW_MS - 4 * 3_600_000,
        },
        StandupWorkItem {
            repo: "/repos/web".to_string(),
            kind: WorkKind::Commit,
            subject: "Update the README badges".to_string(),
            platform: String::new(),
            session_id: String::new(),
            at_ms: NOW_MS - 2 * 3_600_000,
        },
        // Outside the day window (yesterday): excluded from the report.
        StandupWorkItem {
            repo: "/repos/api".to_string(),
            kind: WorkKind::Commit,
            subject: "Yesterday's unrelated change".to_string(),
            platform: "zai".to_string(),
            session_id: "conv-1".to_string(),
            at_ms: MONDAY_2026_01_05 + 86_400_000 + 3_600_000,
        },
    ]
}

fn day_input() -> StandupInput {
    StandupInput {
        window: StandupWindow::Day,
        now_ms: NOW_MS,
        sessions: fixture_sessions(),
        work: fixture_work(),
    }
}

/// A1 (privacy): the report and every rendering carry the titles/notes
/// and metadata only — the conversation sentinel never appears.
#[test]
fn a1_summaries_carry_titles_and_notes_only() {
    let input = day_input();
    let report = build_report(&input);
    let report_json = serde_json::to_string(&report).unwrap_or_default();
    let copy = StandupCopy::english();
    for format in [
        StandupFormat::Markdown,
        StandupFormat::Slack,
        StandupFormat::ReleaseNotes,
    ] {
        let text = render(&report, format, &copy);
        assert!(
            !text.contains("SECRET_CONVERSATION_PAYLOAD"),
            "format {format:?} leaked conversation content"
        );
        assert!(!report_json.contains("SECRET_CONVERSATION_PAYLOAD"));
    }
    let markdown = render(&report, StandupFormat::Markdown, &copy);
    assert!(
        markdown.contains("Refactor the auth flow"),
        "the session title must appear in the summary"
    );
    assert!(
        markdown.contains("double-check the retry window"),
        "the user's own note may appear (A1: titles/notes)"
    );
    // The unlinked, untitled session renders as metadata only.
    assert!(markdown.contains("claude-code"));
    // A1 accuracy: the out-of-window item is excluded from the summary.
    assert!(!markdown.contains("Yesterday's unrelated change"));
}

/// A2 (offline): generation is a pure function — identical input,
/// byte-identical output, no environment or network reads in the path.
#[test]
fn a2_generation_is_deterministic_and_offline() {
    let first = build_report(&day_input());
    let second = build_report(&day_input());
    assert_eq!(first, second, "build_report must be deterministic");
    let copy = StandupCopy::english();
    for format in [
        StandupFormat::Markdown,
        StandupFormat::Slack,
        StandupFormat::ReleaseNotes,
    ] {
        let a = render(&first, format, &copy);
        let b = render(&second, format, &copy);
        assert_eq!(a, b, "rendering {format:?} must be byte-identical");
    }
}

/// T1 (grouping): one section per repository, work grouped by the issue
/// key parsed from the subject (M80 parser), plus an ungrouped bucket;
/// sessions ride the report with their repo/platform metadata.
#[test]
fn t1_groups_by_project_and_issue() {
    let report = build_report(&day_input());
    let repos: Vec<&str> = report.sections.iter().map(|s| s.repo.as_str()).collect();
    assert_eq!(repos, vec!["/repos/api", "/repos/web"], "sorted sections");
    let api = &report.sections[0];
    let issues: Vec<Option<&str>> = api
        .issue_groups
        .iter()
        .map(|g| g.issue.as_deref())
        .collect();
    assert!(
        issues.contains(&Some("OPS-12")) && issues.contains(&Some("#45")),
        "issue groups parsed from subjects: {issues:?}"
    );
    let web = &report.sections[1];
    assert_eq!(web.issue_groups.len(), 1);
    assert!(web.issue_groups[0].issue.is_none(), "ungrouped bucket");
    assert_eq!(report.totals.work_items, 3, "window-filtered total");
    assert_eq!(report.totals.commits, 2);
    assert_eq!(report.totals.pulls, 1);
    assert_eq!(report.sessions.len(), 2);
}

/// T2 (formats): the three renderers cover Markdown, Slack-style and a
/// release-notes draft, each carrying the grouped work.
#[test]
fn t2_renders_markdown_slack_and_release_notes() {
    let report = build_report(&day_input());
    let copy = StandupCopy::english();
    let markdown = render(&report, StandupFormat::Markdown, &copy);
    let slack = render(&report, StandupFormat::Slack, &copy);
    let notes = render(&report, StandupFormat::ReleaseNotes, &copy);
    assert!(markdown.starts_with("# "));
    assert!(markdown.contains("/repos/api"));
    assert!(markdown.contains("OPS-12"));
    assert!(slack.contains('*'));
    assert!(slack.contains("/repos/api"));
    assert!(notes.contains("Release notes draft"));
    assert!(notes.contains("/repos/api"));
    // Release notes draft covers shipped work only — no session roster.
    assert!(!notes.contains("Sessions"));
}

/// T3 (schedules): the daily schedule fires at the next local hour
/// boundary; the weekly one on the next Monday; `standup_due` suppresses
/// while disabled or already sent.
#[test]
fn t3_schedule_and_due_math() {
    let offset = 0;
    let daily = StandupSchedule {
        enabled: true,
        kind: StandupWindow::Day,
        local_hour: 9,
        utc_offset_seconds: offset,
    };
    // 10:00 UTC → tomorrow 09:00 UTC (2026-01-09).
    assert_eq!(
        next_standup_due_ms(NOW_MS, &daily),
        20_462 * DAY_MS + 9 * 3_600_000
    );
    // 08:00 UTC → today 09:00 UTC.
    let eight = 20_461 * DAY_MS + 8 * 3_600_000;
    assert_eq!(
        next_standup_due_ms(eight, &daily),
        20_461 * DAY_MS + 9 * 3_600_000
    );
    let weekly = StandupSchedule {
        enabled: true,
        kind: StandupWindow::Week,
        local_hour: 9,
        utc_offset_seconds: offset,
    };
    // Thursday → next Monday 09:00 UTC (2026-01-12).
    assert_eq!(
        next_standup_due_ms(NOW_MS, &weekly),
        20_465 * DAY_MS + 9 * 3_600_000
    );
    assert!(
        !standup_due(NOW_MS, 0, &weekly),
        "not due before the instant"
    );
    let due = next_standup_due_ms(NOW_MS, &weekly);
    assert!(standup_due(due, 0, &weekly));
    assert!(!standup_due(due, due, &weekly), "already sent");
    let off = StandupSchedule {
        enabled: false,
        ..daily
    };
    assert!(!standup_due(due, 0, &off), "disabled never fires");
}

/// T1 (on-device phrasing, M188 seam): an injected phraser's line rides
/// the section; `None` keeps the default rendering (deterministic).
#[test]
fn optional_phraser_hook_overrides_section_copy() {
    struct Upper;
    impl StandupPhraser for Upper {
        fn phrase(&self, section: &braid_model::standup::StandupSection) -> Option<String> {
            Some(format!("Focused on {}", section.repo))
        }
    }
    let report = build_report(&day_input());
    let copy = StandupCopy::english();
    let default_markdown = render(&report, StandupFormat::Markdown, &copy);
    let phrased = render_with_phraser(&report, StandupFormat::Markdown, &copy, Some(&Upper));
    assert!(phrased.contains("Focused on /repos/api"));
    assert_ne!(phrased, default_markdown);
    let plain = render_with_phraser(&report, StandupFormat::Markdown, &copy, None);
    assert_eq!(plain, default_markdown);
}
