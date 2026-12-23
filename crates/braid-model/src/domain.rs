//! Core domain payloads exchanged between the extension, the daemon and the
//! front-ends.

use crate::projects::ProjectRefPayload;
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

/// M43 T1 — the long-running task lifecycle phase of a browser coding agent
/// (`docs/milestones/M43.md`). The wire grammar stays v1-stable by design:
/// this rides *alongside* `status` on the tab payload, never instead of it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskPhase {
    Queued,
    Running,
    WaitingReview,
    PrOpened,
    Failed,
}

/// M43 T1/T2 — the task hints the wave-3 adapters extract from a coding
/// agent's page: the lifecycle phase claim, the `owner/repo` reference the
/// matcher consumes (A2), the branch hint, the PR deep link (A1) and the
/// progress line. `None` on the payload for chat tabs and v0.2 clients.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct TaskHints {
    /// The task/session id the page carries.
    pub task_id: String,
    /// The claimed lifecycle phase (the daemon revalidates through
    /// `braid_model::task_machine`, mirroring the extension twin).
    pub phase: TaskPhase,
    /// The extracted `owner/repo` reference (M43 A2), when known.
    #[serde(default)]
    pub repo_ref: Option<String>,
    /// The extracted branch hint, when known.
    #[serde(default)]
    pub branch: Option<String>,
    /// The extracted PR deep link (M43 A1), when known.
    #[serde(default)]
    pub pr_url: Option<String>,
    /// The extracted progress line (M43 T2), when known.
    #[serde(default)]
    pub progress: Option<String>,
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
    /// M43 T1: the long-running task hints, `None` for chat tabs and v0.2
    /// clients that never computed one.
    #[serde(default)]
    pub task: Option<TaskHints>,
    /// M57 T1 (`docs/milestones/M57.md`): the controlling tty of a
    /// terminal-backed session (CLI agents via the M53 sweep, terminal
    /// editors via M64 detection) — the address `terminal.focus` routes
    /// through the registry drivers. Browser tabs never set it.
    #[serde(default)]
    pub tty: Option<String>,
    /// M58 T2 (`docs/milestones/M58.md`): the git branch the session's
    /// editor workspace has checked out, when the reporter (companion
    /// extension) published one — `None` for sessions without the hint.
    /// Additive like `tty`/`task`/`adapter_health`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// M70 T1 (`docs/milestones/M70.md`): the conversation identity the
    /// reporter computed (M39 SPA identity) — corrections key on
    /// `(platform, conversation_id)`; `None` for reporters predating the
    /// field, where the daemon falls back to the URL. Additive like
    /// `tty`/`task`/`branch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    /// M209 T2 (`docs/milestones/M209.md`): the remote host the session's
    /// local SSH connection targets — `terminal.focus` and the jump
    /// decision resolve the tab through the M53 sweep's `ssh <host>`
    /// classification. `None` for local sessions. Additive like
    /// `tty`/`branch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct MergedPr {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// M77 T2 (`docs/milestones/M77.md`): the merge time as epoch ms
    /// (0 when the forge answered no timestamp — honest absence).
    #[serde(default)]
    pub merged_at_ms: i64,
    /// M77 T2: the PR author's login (empty when the forge omits it).
    #[serde(default)]
    pub author: String,
    /// M77 T2: the base branch the PR merged into.
    #[serde(default)]
    pub base_branch: String,
    /// M77 T3: the receipt is newer than the repository's last visit —
    /// the cockpit's "since last visit" highlight. The daemon fills it at
    /// dashboard assembly; providers leave it `false`.
    #[serde(default)]
    pub is_new: bool,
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
    /// M104 T2 (`docs/milestones/M104.md`): the dark-appearance chart the
    /// M109 graphics service renders for this workspace — additive like
    /// `sparkline_png_path`; empty when the daemon predates the field or
    /// the render failed (clients fall back to the light chart).
    #[serde(default)]
    pub sparkline_png_path_dark: String,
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
    /// M68 A1 (`docs/milestones/M68.md`): the parent repository path when
    /// this workspace is a linked git worktree — the "repo → worktrees"
    /// grouping data; `None` for main repositories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_of: Option<String>,
    /// M68 A1: the branch checked out in this worktree; `None` on main
    /// repositories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    /// M75 T3 (`docs/milestones/M75.md`): the structured CI status of the
    /// checked-out branch (remote head), `None` when the forge answered
    /// nothing yet or the client predates the field — additive like
    /// `worktree_of`/`worktree_branch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_ci: Option<BranchCiPayload>,
    /// M76 T1/T3 (`docs/milestones/M76.md`): the pull request for the
    /// branch — the cockpit renders "my agent's branch → PR #123 →
    /// approved, CI green" from it; `None` when the branch carries no PR
    /// (honest absence, INV-15) or the forge answered nothing yet —
    /// additive like `worktree_of`/`worktree_branch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<PrPayload>,
    /// M77 A2 (`docs/milestones/M77.md`): the receipts are last-good data
    /// served past their refresh TTL — the cockpit shows a stale
    /// indicator instead of guessing freshness. `false` while fresh.
    #[serde(default)]
    pub receipts_stale: bool,
    /// M79 A1 (`docs/milestones/M79.md`): the forge provider's declared
    /// capability vocabulary for this workspace's remote — the UI
    /// degrades gracefully when a capability is absent (T3). `None` when
    /// the repository carries no forge remote or the client predates the
    /// field — additive like `worktree_of`/`worktree_branch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forge_capabilities: Option<ForgeCapabilitiesPayload>,
    /// M87 T2 (`docs/milestones/M87.md`): the direct child repositories
    /// (submodules and nested repos) summarized under this workspace —
    /// the parent status carries the child state; actions on a child
    /// target the child's own `path`. Empty when the repository has no
    /// nested repos — additive like `worktree_of`/`worktree_branch`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_repos: Vec<ChildRepoPayload>,
    /// M88 T1 (`docs/milestones/M88.md`): the freshness of every
    /// forge-derived field of this workspace — live / stale(since) /
    /// unavailable(reason) with the rate-limit reset time (A2). Empty
    /// before the first forge cycle — additive like `child_repos`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forge_freshness: Vec<ForgeFreshnessPayload>,
    /// M69 A2 (`docs/milestones/M69.md`): why each bound tab rides this
    /// workspace — the matcher's confidence and per-signal reasons ("Why
    /// is this here?"). Empty when no tab bound — additive like
    /// `child_repos`; the details ride the workspace they bound to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub match_details: Vec<TabMatchDetail>,
    /// M71 T3 (`docs/milestones/M71.md`): the project group this
    /// workspace belongs to — the unit-of-attention reference the
    /// dashboards group and order by; `None` for ungrouped repos,
    /// additive like `match_details`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectRefPayload>,
    /// M80 A1 (`docs/milestones/M80.md`): the issues/tickets the branch,
    /// PR title and HEAD commit reference, with the fetched title and
    /// open/closed state. Empty while the `[issue_links]` gate is off
    /// (M80 A2: connectors off by default) or nothing referenced —
    /// additive like `project`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issue_links: Vec<IssueLinkPayload>,
    /// M86 T2 (`docs/milestones/M86.md`): the sub-projects (packages,
    /// crates, Go modules) detected inside this repository — the
    /// dashboard grouping/filter data and the context-pack scoping seam;
    /// empty for single-package repositories — additive like
    /// `issue_links`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_projects: Vec<SubProjectPayload>,
}

/// One issue/ticket reference resolved on a branch (M80 A1: "A branch
/// `feat/ABC-123-x` shows the issue title and state when configured").
/// `system` carries the tracker vocabulary (`github` / `linear` / `jira` /
/// `custom`), `state` the forge answer (`open` / `closed`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct IssueLinkPayload {
    /// The normalized key (`ABC-123`, `#123`).
    pub key: String,
    /// The tracker family (`github` / `linear` / `jira` / `custom`).
    pub system: String,
    /// The fetched title (empty when the connector is not configured —
    /// the key still surfaces, INV-15).
    #[serde(default)]
    pub title: String,
    /// `open` / `closed`; empty when not fetched.
    #[serde(default)]
    pub state: String,
    /// The deep link the cockpit opens; empty when not fetched.
    #[serde(default)]
    pub url: String,
}

/// One detected sub-project of a monorepo (M86 T2): the entity the
/// dashboards group by and the matching engine names as a package signal
/// (A1). `kind` carries the manifest vocabulary (`pnpm` / `npm` / `yarn` /
/// `cargo` / `go` / `python`), `test_cmd` the sub-project's own test
/// command when its manifest declares one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct SubProjectPayload {
    /// The package/crate/module name (`@shop/cart`, `billing`).
    pub name: String,
    /// The sub-project's path under the repository root (`packages/cart`).
    pub path: String,
    /// The manifest family (`pnpm` / `npm` / `yarn` / `cargo` / `go` /
    /// `python`).
    pub kind: String,
    /// The test command to run inside the sub-project (`pnpm test`,
    /// `cargo test -p billing`); absent when the manifest declares none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_cmd: Option<String>,
}

/// One bound tab's match explanation (M69 T2/A2): the decision confidence
/// and the per-signal reasons the engine accumulated for this tab.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct TabMatchDetail {
    /// The tab the explanation belongs to (the dashboard tab identity).
    pub browser: String,
    pub window_id: i64,
    pub tab_id: i64,
    /// The matched repository (equals the workspace name).
    pub repo: String,
    /// Decision confidence in `[0, 0.99]`.
    pub confidence: f64,
    /// The human-readable reasons, strongest signal first.
    pub reasons: Vec<String>,
}

/// One failed check on the branch (M75 A2: "Failing check names are
/// available to rules and context packs (M145)").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct BranchCiCheck {
    pub name: String,
    pub url: String,
}

/// The M75 T2 branch-CI payload: `state` keeps the T2 vocabulary
/// (`pending` / `success` / `failure` / `neutral` / `unknown`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct BranchCiPayload {
    pub branch: String,
    pub state: String,
    /// The remote head the forge reported (empty when unknown); the
    /// exactly-once notification key rides it (INV-14).
    #[serde(default)]
    pub head_sha: String,
    #[serde(default)]
    pub failing_checks: Vec<BranchCiCheck>,
}

/// One forge-derived field's freshness (M88 T1, `docs/milestones/M88.md`:
/// "`Freshness{live, stale(since), unavailable(reason)}` on every
/// forge-derived field" — network failures, auth expiry and rate limits
/// are first-class states instead of silent staleness). `state` carries
/// the vocabulary (`live` / `stale` / `unavailable`); `reason` and
/// `retry_after_secs` ride `unavailable` — the rate-limit reset time is
/// A2.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct ForgeFreshnessPayload {
    /// `receipts` / `branch_ci` / `branch_pr` / `run_events`.
    pub field: String,
    /// `live` / `stale` / `unavailable`.
    pub state: String,
    /// `stale`: the age in seconds of the last-good data being served.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_secs: Option<u64>,
    /// `unavailable`: `never_fetched` / `offline` / `no_forge_remote` /
    /// `auth` / `rate_limited` / `network` / `not_found` / `timeout` /
    /// `protocol` / `unsupported`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// `unavailable(rate_limited)`: the server's reset window in seconds
    /// (M88 A2: "Rate-limit state shows the reset time").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
}

/// One nested repository or submodule summarized under its parent
/// workspace (M87 T2, `docs/milestones/M87.md`: "Parent status shows
/// summarized child state; actions operate on the correct root" — the
/// child's `path` is the root its actions target). `kind` carries the M87
/// vocabulary (`submodule` / `nested`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct ChildRepoPayload {
    pub name: String,
    pub path: String,
    /// `submodule` (registered in `.gitmodules` or `.git/modules/` layout)
    /// or `nested` (a plain repository inside the parent's tree).
    pub kind: String,
    /// The child's checked-out branch; empty on a detached HEAD.
    #[serde(default)]
    pub branch: String,
    /// The child's own dirty file count.
    #[serde(default)]
    pub dirty: usize,
}

/// The M79 A1 (`docs/milestones/M79.md`) forge capability payload: the
/// provider kind one workspace's remote resolves to plus the capability
/// verbs it declares — the front-ends render only the actions the forge
/// supports and degrade gracefully when a verb is absent (T3, INV-15:
/// declared, never guessed).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct ForgeCapabilitiesPayload {
    /// The registry vocabulary (`github`, `gitlab`, `gitea`, `bitbucket`,
    /// `azure-devops`).
    pub provider: String,
    /// The declared verbs in matrix order (`repo_info`, `branch_ci`,
    /// `pr_actions`, ...).
    pub capabilities: Vec<String>,
}

/// The M76 T1 PR payload: the open PR for the branch with the review state
/// the cockpit renders (`state`: draft/open/merged/closed;
/// `review_decision`: `approved` / `changes_requested` / `review_required` / `unknown`;
/// `merge_state`: mergeable/conflicting/unknown). `unresolved_threads` is
/// absent when the forge does not expose thread resolution (INV-15).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct PrPayload {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub review_decision: String,
    #[serde(default)]
    pub merge_state: String,
    pub head_branch: String,
    #[serde(default)]
    pub requested_reviewers: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unresolved_threads: Option<u32>,
}

/// One M76 T3 review/merge event: `id` is stable per event so the daemon's
/// exactly-once set deduplicates per PR event id (INV-14, A2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct PrEventPayload {
    pub id: String,
    /// `review_requested` / `approved` / `changes_requested` / `merged`.
    pub kind: String,
    pub number: u64,
    pub url: String,
}

/// One M81 workflow-run event (`docs/milestones/M81.md`): `id` is stable
/// per `(run, conclusion)` so the daemon's exactly-once set deduplicates
/// per event (INV-14, A1 — "A failing run produces exactly one
/// notification with the failing job names").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct CiRunPayload {
    /// `ci:{run}:{conclusion}` — stable across re-derivations.
    pub id: String,
    /// The rules-event vocabulary (M81 T3): `ci.failed` / `ci.succeeded`.
    pub kind: String,
    pub branch: String,
    /// The run deep link — the T2 "Open run" action.
    pub url: String,
    /// The failing job names joined ("lint, tests") — the T2 "Copy failure
    /// summary" payload; empty on a green run.
    #[serde(default)]
    pub summary: String,
    /// The failing jobs with their log-excerpt URLs (T1: bodies are never
    /// fetched without user action).
    #[serde(default)]
    pub failing_jobs: Vec<CiRunJobPayload>,
}

/// One failing job of a workflow run (M81 T1/T2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct CiRunJobPayload {
    pub name: String,
    /// The job's URL — the log-excerpt deep link.
    pub url: String,
}
