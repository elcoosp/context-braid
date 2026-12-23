//! CLI rendering benchmark (M19, `docs/milestones/M19.md` T2): the
//! human-renderer cost for a large dashboard and the `--json` parse path
//! against the M6 schema types. Runs with
//! `cargo test -p braid-cli --bench cli_render_bench`.

use braid_cli::query::{SessionRow, render_repos, render_sessions, render_status};
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_proto::v2::DashboardPayload;
use std::hint::black_box;
use std::time::Instant;

/// A synthetic dashboard: 200 repos with 5 tabs each (1 000 sessions), the
/// scale the target architecture (§4) assumes for the "50 repos, 20 tabs"
/// budget with headroom.
fn synthetic_dashboard() -> DashboardPayload {
    let projects = (0..200)
        .map(|repo_index| {
            let repo_name = format!("repo-{repo_index:03}");
            let tabs = (0..5)
                .map(|tab_index| TabContextPayload {
                    browser: "chromium".to_string(),
                    window_id: i64::from(tab_index),
                    tab_id: i64::from(tab_index) * 10,
                    opener_tab_id: None,
                    incognito: false,
                    url: format!("https://chat.example.com/c/{repo_name}?t={tab_index}"),
                    title: format!("{repo_name} session {tab_index}"),
                    context_snippet: String::new(),
                    status: AgentStatus::Working,
                    is_focused: tab_index == 0,
                    window_bounds: None,
                    updated_at_ms: 1_700_000_000_000
                        + u64::from(u32::try_from(tab_index).unwrap_or(0)),
                    adapter_health: None,
                    task: None,
                    tty: None,
                    branch: None,
                    conversation_id: None,
                    remote_host: None,
                })
                .collect();
            braid_model::domain::ProjectWorkspace {
                repo_name,
                repo_path: format!("/code/repo-{repo_index:03}"),
                git_branch: "main".to_string(),
                dirty_files: repo_index % 7,
                favorite_editor: "cursor".to_string(),
                last_commit_sha: "abcdef123456".to_string(),
                last_commit_msg: "feat: synthetic commit".to_string(),
                last_commit_ts: 1_700_000_000,
                commit_sparkline: Vec::new(),
                sparkline_png_path: String::new(),
                sparkline_png_path_dark: String::new(),
                repo_url: format!("https://github.com/example/repo-{repo_index:03}"),
                recent_prs: Vec::new(),
                main_ci_status: "passing".to_string(),
                tabs,
                has_alert: repo_index % 5 == 0,
                muted_until_ms: 0,
                worktree_of: None,
                worktree_branch: None,
                branch_ci: None,
                pull_request: None,
                receipts_stale: false,
                forge_capabilities: None,
                child_repos: Vec::new(),
                forge_freshness: Vec::new(),
                match_details: Vec::new(),
                project: None,
                issue_links: Vec::new(),
                sub_projects: Vec::new(),
            }
        })
        .collect();
    DashboardPayload {
        projects,
        // The bench renders from the typed payload only; the session
        // roster over synthetic summaries rides the same shape (M72 A3).
        sessions: Vec::new(),
    }
}

fn main() -> anyhow::Result<()> {
    println!("== braid CLI render bench (M19) ==");

    let payload = black_box(synthetic_dashboard());

    // Human rendering of the full dashboard (status/repos) — must stay far
    // below the 100 ms UI-response budget so a scripted cockpit loop is
    // never render-bound.
    let started = Instant::now();
    let status = render_status(&payload);
    let repos = render_repos(&payload);
    let render_elapsed = started.elapsed();
    black_box((status.as_str(), repos.as_str()));
    println!("human render (200 repos, 1 000 tabs): status+repos in {render_elapsed:?}");

    // The session roster derivation over the typed payload.
    let started = Instant::now();
    let rows: Vec<SessionRow<'_>> = payload
        .projects
        .iter()
        .flat_map(|project| {
            project.tabs.iter().map(|tab| SessionRow {
                repo_name: &project.repo_name,
                repo_path: &project.repo_path,
                browser: &tab.browser,
                window_id: tab.window_id,
                tab_id: tab.tab_id,
                title: &tab.title,
                status: "working",
                url: &tab.url,
            })
        })
        .collect();
    let roster = render_sessions(&rows);
    let roster_elapsed = started.elapsed();
    black_box(roster.as_str());
    println!("session roster (1 000 sessions) rendered in {roster_elapsed:?}");

    // The `--json` path: serialize + parse through the M6 schema types.
    let started = Instant::now();
    let raw = serde_json::to_string_pretty(&payload)?;
    let reparsed: DashboardPayload = serde_json::from_str(&raw)?;
    let json_elapsed = started.elapsed();
    black_box(&reparsed);
    println!("json round-trip ({} bytes) in {json_elapsed:?}", raw.len());
    Ok(())
}
