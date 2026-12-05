//! Core domain payloads exchanged between the extension, the daemon and the
//! front-ends.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Idle,
    Working,
    NeedsAttention,
    Completed,
}

/// M37 T1 — the adapter health grammar: `ok | degraded | blind`
/// (`docs/milestones/M37.md`). Blind is an honest state (INV-15): the
/// adapter cannot read the page, and it is never presented as idle.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AdapterHealthState {
    Ok,
    Degraded,
    Blind,
}

/// M37 T1 — the runtime-computed rollup of an adapter's canary assertions
/// (`health.checks`), riding on the tab payload so the daemon and UIs see
/// selector rot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct AdapterHealth {
    /// The honest verdict.
    pub state: AdapterHealthState,
    /// Canonical platform id (`zai`, `gemini`, …).
    #[serde(default)]
    pub adapter_id: String,
    /// Ids of the failed canary checks; the runtime caps the list (INV-13).
    #[serde(default)]
    pub failed_checks: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct WindowBounds {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TabContextPayload {
    pub browser: String,
    pub window_id: i64,
    pub tab_id: i64,
    pub opener_tab_id: Option<i64>,
    #[serde(default)]
    pub incognito: bool,
    pub url: String,
    pub title: String,
    pub context_snippet: String,
    pub status: AgentStatus,
    #[serde(default)]
    pub is_focused: bool,
    #[serde(default)]
    pub window_bounds: Option<WindowBounds>,
    pub updated_at_ms: u64,
    /// M37 T1: the adapter health verdict, `None` for v0.2 clients that
    /// never computed one.
    #[serde(default)]
    pub adapter_health: Option<AdapterHealth>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct MergedPr {
    pub number: u64,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectWorkspace {
    pub repo_name: String,
    pub repo_path: String,
    #[serde(default)]
    pub git_branch: String,
    #[serde(default)]
    pub dirty_files: usize,
    #[serde(default)]
    pub favorite_editor: String,
    #[serde(default)]
    pub last_commit_sha: String,
    #[serde(default)]
    pub last_commit_msg: String,
    #[serde(default)]
    pub last_commit_ts: i64,
    #[serde(default)]
    pub commit_sparkline: Vec<u32>,
    #[serde(default)]
    pub sparkline_png_path: String,
    #[serde(default)]
    pub repo_url: String,
    #[serde(default)]
    pub recent_prs: Vec<MergedPr>,
    #[serde(default)]
    pub main_ci_status: String,
    pub tabs: Vec<TabContextPayload>,
    pub has_alert: bool,
    #[serde(default)]
    pub muted_until_ms: u64,
}
