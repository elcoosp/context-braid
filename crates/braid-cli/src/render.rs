//! Human-facing CLI renderers (M19 T2), split out of `query.rs` to keep the
//! M1 A3 source-file budget (< 600 lines) honest. The bench and the example
//! reuse the exact production renderers; colour honours `NO_COLOR`/TTY via
//! [`color_enabled`].

use crate::cli::color_enabled;
use braid_proto::v2::DashboardPayload;
use serde::Serialize;
use std::fmt::Write as _;

/// The output mode of a read command (M19 T2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// Compact, colour-on-TTY human table.
    Human,
    /// Machine-readable JSON from the M6 schema types.
    Json,
}

/// One flattened agent session for `braid sessions` (a dashboard tab with
/// its owning workspace; the schema types stay intact inside).
#[derive(Debug, Serialize)]
pub struct SessionRow<'a> {
    /// Owning workspace name.
    pub repo_name: &'a str,
    /// Owning workspace path.
    pub repo_path: &'a str,
    /// Browser identity of the agent tab.
    pub browser: &'a str,
    /// Browser window id.
    pub window_id: i64,
    /// Browser tab id.
    pub tab_id: i64,
    /// Tab title (metadata only — content is never stored, INV-01/privacy).
    pub title: &'a str,
    /// Rendered agent status.
    pub status: &'a str,
    /// Tab URL.
    pub url: &'a str,
}

/// Renders the human `status` table (public API: the bench and the example
/// reuse the exact production renderer; colour honours `NO_COLOR`/TTY).
#[must_use]
pub fn render_status(payload: &DashboardPayload) -> String {
    let mut out = String::new();
    let color = color_enabled();
    let bold = if color { "\u{1b}[1m" } else { "" };
    let reset = if color { "\u{1b}[0m" } else { "" };
    let _ = writeln!(out, "{bold}ContextBraid dashboard{reset}\n"); // String writes are infallible (std::fmt::Write on String).
    if payload.projects.is_empty() {
        out.push_str("  no workspaces tracked — check `braid config get repos.roots`\n");
        return out;
    }
    for project in &payload.projects {
        let state = if project.muted_until_ms > 0 {
            "muted"
        } else if project.has_alert {
            "ALERT"
        } else {
            "ok"
        };
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "  {:<24} {:<12} {:>2} tab(s) {}\n",
            project.repo_name,
            if project.git_branch.is_empty() {
                "-"
            } else {
                &project.git_branch
            },
            project.tabs.len(),
            state
        );
    }
    out
}

/// Renders the human `repos` table (public API for the bench/example).
#[must_use]
pub fn render_repos(payload: &DashboardPayload) -> String {
    let mut out = String::new();
    if payload.projects.is_empty() {
        out.push_str("  no repositories discovered\n");
        return out;
    }
    for project in &payload.projects {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "  {:<24} dirty={:<3} {} ({})\n",
            project.repo_name,
            project.dirty_files,
            project.repo_path,
            if project.main_ci_status.is_empty() {
                "ci unknown"
            } else {
                &project.main_ci_status
            }
        );
    }
    out
}

/// Renders the human `sessions` roster (public API for the bench/example).
#[must_use]
pub fn render_sessions(rows: &[SessionRow<'_>]) -> String {
    let mut out = String::new();
    if rows.is_empty() {
        out.push_str("  no agent sessions tracked\n");
        return out;
    }
    for row in rows {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "  {:<24} {:<8} {:<10} w{}:t{} {}\n",
            row.repo_name, row.browser, row.status, row.window_id, row.tab_id, row.title
        );
    }
    out
}
