//! The M194 standup benchmark (`docs/milestones/M194.md`): the engine's
//! fold and the three T2 renderings at the target scale — 200
//! repositories with 5 work items each (1 000 items) plus 200 session
//! rows, the "50 repos, 20 tabs" §4 budget with headroom. Runs with
//! `cargo test -p braid-cli --bench standup_bench`.

use braid_model::standup::{
    StandupInput, StandupSessionEntry, StandupWindow, StandupWorkItem, WorkKind, build_report,
};
use braid_model::standup_render::{StandupCopy, StandupFormat, render};
use std::hint::black_box;
use std::time::Instant;

const REPOS: usize = 200;
const ITEMS_PER_REPO: usize = 5;
const DAY_MS: u64 = 86_400_000;

/// A synthetic day window: 1 000 work items across 200 repositories
/// (every third subject carries an issue key) and 200 titled sessions.
fn synthetic_input() -> StandupInput {
    let now_ms = 20_461 * DAY_MS + 10 * 3_600_000;
    let mut work = Vec::with_capacity(REPOS * ITEMS_PER_REPO);
    for repo_index in 0..REPOS {
        let repo = format!("/repos/repo-{repo_index:03}");
        for item_index in 0..ITEMS_PER_REPO {
            let subject = if item_index % 3 == 0 {
                format!("Fix the retry loop (OPS-{repo_index}{item_index})")
            } else {
                format!("Tighten the {item_index}th invariant")
            };
            work.push(StandupWorkItem {
                repo: repo.clone(),
                kind: if item_index % 4 == 0 {
                    WorkKind::PullRequest
                } else {
                    WorkKind::Commit
                },
                subject,
                platform: if item_index % 2 == 0 {
                    "zai".to_string()
                } else {
                    "claude-code".to_string()
                },
                session_id: format!("conv-{repo_index:03}"),
                at_ms: now_ms - u64::try_from(item_index * 60_000).unwrap_or(0),
            });
        }
    }
    let sessions = (0..REPOS)
        .map(|repo_index| StandupSessionEntry {
            session_id: format!("conv-{repo_index:03}"),
            title: Some(format!("Session {repo_index:03}: the boring refactor")),
            note: None,
            agent_id: "zai".to_string(),
            repo: Some(format!("/repos/repo-{repo_index:03}")),
            turns: 6,
            last_activity_ms: now_ms,
        })
        .collect();
    StandupInput {
        window: StandupWindow::Day,
        now_ms,
        sessions,
        work,
    }
}

fn main() {
    let input = synthetic_input();
    let copy = StandupCopy::english();

    let started = Instant::now();
    let mut report = None;
    for _ in 0..50 {
        report = Some(build_report(black_box(&input)));
    }
    let build_elapsed = started.elapsed();
    let report = report.unwrap_or_else(|| build_report(&input));

    let formats = [
        (StandupFormat::Markdown, "markdown"),
        (StandupFormat::Slack, "slack"),
        (StandupFormat::ReleaseNotes, "release notes"),
    ];
    for (format, name) in formats {
        let started = Instant::now();
        let mut len = 0_usize;
        for _ in 0..50 {
            len = render(black_box(&report), black_box(format), &copy).len();
        }
        let elapsed = started.elapsed();
        println!(
            "standup {name}: {:>8.1?}/render (50 renders, {len} bytes)",
            elapsed / 50
        );
    }
    println!(
        "standup build_report: {:>8.1?}/build (50 builds, {} repos, {} work items, {} sessions)",
        build_elapsed / 50,
        report.totals.repos,
        report.totals.work_items,
        report.totals.sessions,
    );
}
