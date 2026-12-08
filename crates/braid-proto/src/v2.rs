//! Protocol v2 envelope and payload types (`docs/protocol/v2.md`).
//!
//! Schema-first by M6 (`docs/milestones/M6.md` T1): every type carries
//! `schemars::JsonSchema` so `xtask codegen` emits `schema/protocol.v2.json`
//! and the generated `@context-braid/client` validators can drift-check the
//! wire contract. The M7 server implements the dispatch over these shapes.

use braid_model::domain::{ProjectWorkspace, TabContextPayload};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Wire envelope for every v2 message (`docs/protocol/v2.md` §3).
///
/// `params`/`result` are typed per method by the dedicated param/result
/// structs below; the envelope carries them as serde values so unknown
/// future methods need no envelope change (REQ-008).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Envelope {
    /// Protocol major version (REQ-001); responses echo the request's value.
    pub v: u16,
    /// Correlation id (REQ-002): responses reuse the request id, events get
    /// unique ids.
    pub id: String,
    /// Message kind (REQ-003).
    pub kind: EnvelopeKind,
    /// Method name for `kind: "request"` (REQ-004).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Event name for `kind: "event"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    /// Request parameters (REQ-005).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Value>,
    /// Response result (REQ-006).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// Error object for failed responses (REQ-007).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ProtocolError>,
    /// Event payload (`docs/protocol/v2.md` §6/§7); responses use `result`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// Event timestamp, epoch ms (REQ-009).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnvelopeKind {
    Request,
    Response,
    Event,
    Error,
}

/// Error object per the M5 registry (`docs/protocol/v2.md` §9).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProtocolError {
    /// Registry code (`E1xxx` transport, `E2xxx` auth, `E3xxx` validation,
    /// `E4xxx` state, `E5xxx` platform) as its integer value (e.g. 1002).
    pub code: u16,
    /// Stable English technical message (REQ-047).
    pub message: String,
    /// Optional structured context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// Registry title (M29 T1/A1): the canonical, actionable name of the
    /// failure, straight from `schema/error_codes.yaml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Registry remedy (M29 A1): what the user should do next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
    /// Documentation link for the code (M29 T1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
}

/// Client roles (REQ-012).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClientRole {
    Extension,
    Raycast,
    Cli,
    App,
    Plugin,
}

/// `session.open` params (REQ-012/REQ-014).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionOpenParams {
    pub role: ClientRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
    /// Protocol majors the client accepts, e.g. `["v2", "v1-shim"]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accept: Vec<String>,
}

/// `session.open` result: the negotiated capabilities (REQ-013). The M7
/// handshake additionally reports the daemon version and server time
/// (`docs/milestones/M7.md` T3).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionCapabilities {
    pub protocol: String,
    pub heartbeat_ms: u64,
    pub max_frame: u32,
    pub events: Vec<String>,
    pub features: Vec<String>,
    /// Daemon crate version serving the session (M7 T3).
    pub daemon_version: String,
    /// Server wall-clock epoch ms at handshake time (M7 T3).
    pub server_time_ms: u64,
}

/// `session.ping` result (heartbeat answer, REQ-015).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionPingResult {
    pub server_time_ms: u64,
}

/// `tab.sync` params (idempotent snapshot upload, REQ-023).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TabSyncParams {
    pub browser: String,
    /// M46 T1: the browser profile the tabs belong to.
    #[serde(default = "crate::default_profile_id")]
    pub profile_id: String,
    pub tabs: Vec<TabContextPayload>,
}

/// `tab.sync` result.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TabSyncResult {
    pub accepted: u32,
    pub deduplicated: u32,
}

/// `tab.focus` / `tab.notify_focused` params.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TabFocusParams {
    pub browser: String,
    /// M46 T1: the profile the focus applies to.
    #[serde(default = "crate::default_profile_id")]
    pub profile_id: String,
    pub window_id: i64,
    pub tab_id: i64,
}

/// `dashboard.get` / `dashboard.updated` payload.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DashboardPayload {
    pub projects: Vec<ProjectWorkspace>,
}

/// `dashboard.subscribe` params (REQ-037).
#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
pub struct DashboardSubscribeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_snapshot: Option<bool>,
}

/// `dashboard.subscribe` result (REQ-037).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DashboardSubscribeResult {
    pub subscription_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<DashboardPayload>,
}

/// `dashboard.unsubscribe` params (REQ-030: idempotent).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DashboardUnsubscribeParams {
    pub subscription_id: String,
}

/// Patch operation of a `dashboard.updated` delta (M8 T1: custom keyed
/// patches per project, carried on the containing project payload). `upsert`
/// carries the full workspace on the patch; `remove` names a project that
/// left the dashboard. Variant docs are omitted so schemars projects a flat
/// `enum` (the M6 drift test's enum branch).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DashboardPatchOp {
    Upsert,
    Remove,
}

/// One keyed patch: identified by `repo_name`, carrying the project state for
/// upserts (M8 T1).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DashboardPatch {
    pub op: DashboardPatchOp,
    pub repo_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectWorkspace>,
}

/// `dashboard.updated` event payload (M8 T1): a monotonically increasing
/// per-subscription `seq`, optional keyed patches, or a full snapshot after a
/// lag (REQ-032: `recovery` resync hint — A2 "never a corrupted state").
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DashboardUpdatedEvent {
    pub seq: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recovery: bool,
    /// Full snapshot; present instead of `patches` on resync/oversized diffs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<DashboardPayload>,
    /// Keyed per-project patches; empty when `full` is present.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<DashboardPatch>,
}

/// `repo.open` params (REQ-048: path must be a discovered repo).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoOpenParams {
    pub repo_path: String,
    pub target: RepoOpenTarget,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RepoOpenTarget {
    Editor,
    Terminal,
}

/// `terminal.focus` params (M57 T1/T2, `docs/milestones/M57.md`): raise the
/// tab/pane hosting a detected session, addressed by its controlling tty
/// and/or process id. Exactly one of `tty`/`pid` must be present — the
/// daemon resolves the configured terminal through the registry
/// (`E3003` when the configured id is unknown) and degrades to app
/// activation when the driver cannot reach the session (`E5001` only when
/// even the fallback fails, M57 A2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct TerminalFocusParams {
    /// The session's controlling tty (`/dev/ttys001`, `/dev/pts/3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tty: Option<String>,
    /// The session's process id (M53 sweep evidence).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

/// `repo.mute` params (M0 mute semantics).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoMuteParams {
    pub repo_name: String,
    pub duration_ms: u64,
}

/// `repo.mute` result.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoMuteResult {
    pub muted_until_ms: u64,
}

/// `repo.set_root` params (M0 H-054).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoSetRootParams {
    pub root_dir: String,
}

/// `repo.add` params (M66 T3, `docs/milestones/M66.md`): pin a repository
/// into the catalogue so it is listed even outside any configured root.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoAddParams {
    pub path: String,
}

/// `repo.add` result: the discovered display name and the pin outcome.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoAddResult {
    pub repo_name: String,
    pub path: String,
    pub pinned: bool,
}

/// `repo.remove` params (M66 T3): unpin a repository from the catalogue.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoRemoveParams {
    pub path: String,
}

/// `repo.remove` result: whether a pin was actually removed.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoRemoveResult {
    pub removed: bool,
}

/// One repository catalogue entry (`repo.list`, M66 T3).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoEntry {
    pub name: String,
    pub path: String,
    pub pinned: bool,
}

/// `repo.list` result: the discovered catalogue, sorted by name.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RepoListResult {
    pub repos: Vec<RepoEntry>,
}

/// `worktree.list` params (M68 T1, `docs/milestones/M68.md`): the
/// repository whose main + linked worktrees are listed.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeListParams {
    pub repo_path: String,
}

/// One worktree entry (M68 T1): the main working tree or a linked worktree
/// with its branch and HEAD.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeEntry {
    /// Directory name of the worktree.
    pub name: String,
    /// Absolute path of the working tree.
    pub path: String,
    /// Short branch name; empty when `detached`.
    pub branch: String,
    /// Abbreviated (7-char) HEAD commit.
    pub head_sha: String,
    /// True for the repository's main working tree.
    pub is_main: bool,
    /// True when the working tree vanished while the metadata lingers
    /// (honest state, INV-15; `worktree.prune` cleans these).
    pub prunable: bool,
    /// True when the worktree is on a detached HEAD.
    pub detached: bool,
}

/// `worktree.list` result: the main working tree first, linked worktrees
/// sorted by path (M68 T1).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeListResult {
    pub worktrees: Vec<WorktreeEntry>,
}

/// `worktree.create` params (M68 T1): create a worktree on `branch`
/// (created from HEAD when missing) named `<repo>-<branch>` in
/// `parent_dir`, or beside the repository when omitted.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeCreateParams {
    pub repo_path: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_dir: Option<String>,
}

/// `worktree.create` result: the created entry.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeCreateResult {
    pub worktree: WorktreeEntry,
}

/// `worktree.remove` params (M68 T4): the confirmation flag is required
/// for dirty worktrees ("refuse deleting dirty worktrees; show
/// confirmations") — the refusal is the coded `E4002` state conflict.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeRemoveParams {
    pub worktree_path: String,
    #[serde(default)]
    pub confirm_dirty: bool,
}

/// `worktree.remove` result.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeRemoveResult {
    pub removed: bool,
}

/// `worktree.prune` params (M68 T1/A2): clean metadata whose working tree
/// vanished.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreePruneParams {
    pub repo_path: String,
}

/// `worktree.prune` result: how many stale entries were cleaned.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreePruneResult {
    pub pruned: u32,
}

/// `worktree.open` params (M68 T1): open a worktree like any repository
/// target — reuses the `repo.open` target grammar (REQ-048).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeOpenParams {
    pub worktree_path: String,
    pub target: RepoOpenTarget,
}

/// `config.set` params (REQ-049: unknown editor ids are `E3003`).
#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
pub struct ConfigSetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_download_zip: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite_editor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_when_focused: Option<bool>,
    /// M57 T4 (`docs/milestones/M57.md`): the preferred terminal id; an
    /// unknown registry id is rejected with `E3003` like the editor id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
}

/// `config.set` result: the keys that actually changed.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConfigSetResult {
    pub changed: Vec<String>,
}

/// `config.get` result (M5 catalogue §5). M59 T2 extends it with the
/// editor catalogue (`docs/milestones/M59.md`: the settings UIs list the
/// registry editors plus the user-defined ones, each with the installed
/// flag the installation probe answers).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConfigGetResult {
    pub auto_download_zip: bool,
    pub favorite_editor: String,
    pub notify_when_focused: bool,
    pub min_working_ms: u64,
    pub editors: Vec<EditorCatalogEntry>,
}

/// One editor of the settings catalogue (M59 T2): a registry entry or a
/// user-defined `[editors.custom]` editor with the probe's installed flag.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EditorCatalogEntry {
    /// Stable id (registry id or custom slug).
    pub id: String,
    /// User-facing display name.
    pub label: String,
    /// True when the installation probe finds the editor on this machine.
    pub installed: bool,
    /// True for the user-defined editors.
    pub custom: bool,
}

/// One exported metric sample (M17 T1/T2). Counters and gauges carry
/// `value`; histograms carry the count/sum/percentile fields. Labels are
/// restricted to the registry's allowlist (`method`, `repo` — M17 A3: no
/// user content in metric identity).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MetricSample {
    /// Metric name from the closed in-process catalogue (e.g.
    /// `ipc.latency_ms`).
    pub name: String,
    /// Label values; keys are allowlisted, values bounded (M17 A3).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub labels: std::collections::BTreeMap<String, String>,
    /// Sample kind: `counter`, `gauge` or `histogram`.
    pub kind: String,
    /// Counter/gauge value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<u64>,
    /// Histogram observation count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    /// Histogram sum in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sum_ms: Option<f64>,
    /// Approximate median (p50) in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p50_ms: Option<f64>,
    /// Approximate 95th percentile in milliseconds (the budget seam, M17 T3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p95_ms: Option<f64>,
    /// Approximate 99th percentile in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p99_ms: Option<f64>,
    /// Largest observation in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ms: Option<f64>,
}

/// `metrics.get` result (M17 T2 hidden debug endpoint): the full in-process
/// registry snapshot — no user content, no network exporter ever (M17 T1).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MetricsGetResult {
    /// One sample per (metric, label-set) currently registered.
    pub metrics: Vec<MetricSample>,
    /// M18 T2: whether the daemon is in crash-loop safe mode (INV-15).
    pub safe_mode: bool,
}

/// Focus command pushed to matching subscribers (REQ-035, H-019 routing;
/// M46 A1 adds the profile dimension to the routing key).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TabFocusEvent {
    pub browser: String,
    /// M46 T2: the profile the event targets.
    #[serde(default = "crate::default_profile_id")]
    pub profile_id: String,
    pub commands: Vec<FocusCommand>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FocusCommand {
    pub action: String,
    /// M46 T2: the profile the command targets.
    #[serde(default = "crate::default_profile_id")]
    pub profile_id: String,
    pub window_id: i64,
    pub tab_id: i64,
}

/// One ASP agent state (`docs/asp.md` §3, M54 T1). The four states are the
/// same grammar the cockpit's [`braid_model::domain::AgentStatus`] uses, so a
/// report maps one-to-one onto dashboard/notifications.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AspState {
    Working,
    NeedsAttention,
    Completed,
    Idle,
}

/// Optional progress readout (`docs/asp.md` §3): bounded counts plus an
/// optional label. Bounded on the wire by the ASP limits (INV-10).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct AspProgress {
    /// Completed steps; never greater than [`AspProgress::total`].
    pub done: u32,
    /// Total steps (≤ 10 000 per the ASP limits).
    pub total: u32,
    /// Optional short label (≤ 120 chars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// `asp.report` params (`docs/asp.md` §3, M54 T1/T2): one status report for
/// one agent session. `repo`/`cwd` are optional location hints — the daemon
/// resolves the session's repository from `repo`, else from the git root
/// containing `cwd` (the M53 resolver seam).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AspReportParams {
    /// The agent's state.
    pub state: AspState,
    /// Reporter identity, e.g. `claude-code` (≤ 64 chars).
    pub agent: String,
    /// Stable session identity the reporter owns (≤ 64 chars); reports with
    /// the same id refresh one session.
    pub session_id: String,
    /// Absolute repository path hint (≤ 4 096 chars), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Working-directory hint (≤ 4 096 chars), resolved through the git root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Human title (≤ 200 chars); the cockpit and notifications show it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional progress readout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<AspProgress>,
    /// Optional URL the session works on (≤ 2 048 chars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// M58 T2 (`docs/milestones/M58.md`): the git branch the reporter's
    /// workspace has checked out (≤ 200 chars). The companion editor
    /// extension publishes it with every report; the registry keeps it as
    /// a sticky session hint like `repo`/`url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// M58 T2: whether the reporter's editor window is focused. The
    /// companion extension publishes the window focus state; the cockpit
    /// tab is synthesized with the same `is_focused` flag browser tabs
    /// carry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused: Option<bool>,
}

// M77 T3 (`docs/milestones/M77.md`): the receipts methods live in their
// own file for the source budget; the wire namespace stays one.
pub use crate::v2_receipts::{ReceiptsSeenParams, ReceiptsSeenResult};

/// `diff.get` params (M83 T3, `docs/milestones/M83.md`): one tree-pair
/// diff of `repo_path`. `from`/`to` are git rev-specs (branch, tag, sha or
/// `HEAD`); the empty string is the empty tree. Pagination is file-level
/// over the path-sorted list (T3: "expose `diff.get` API with
/// pagination"); `include_patch` renders the structured hunks and the
/// unified text of every inlinable file (T2) — the default stats path
/// never carries content (A1: never all content in memory).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DiffGetParams {
    /// The repository to diff (any path `gix::discover` accepts).
    pub repo_path: String,
    /// The source rev spec (empty string = the empty tree).
    pub from: String,
    /// The destination rev spec (empty string = the empty tree).
    pub to: String,
    /// Render hunks and unified text for inlinable files (T2).
    #[serde(default)]
    pub include_patch: bool,
    /// The first file of the page (0-based, path-sorted).
    #[serde(default)]
    pub offset: u32,
    /// The page size; `None` serves the rest of the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// `diff.get` result (M83 T1/T2/T3): the change-set statistics, one page
/// of file entries and the full entry count the pagination slices.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DiffGetResult {
    /// The totals (T1 stats).
    pub stats: DiffStatsDto,
    /// One page of changed files, path-sorted (T3 pagination).
    pub files: Vec<FileDiffDto>,
    /// The full change-set size (the pagination total).
    pub total_files: u32,
    /// Abbreviated source tree id (T3: the cache key's first half).
    pub from_tree: String,
    /// Abbreviated destination tree id (T3: the cache key's second half).
    pub to_tree: String,
}

/// The numstat-style totals of one diff (M83 T1).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
pub struct DiffStatsDto {
    /// Files changed.
    pub files_changed: u32,
    /// Lines added across the change set.
    pub additions: u32,
    /// Lines deleted across the change set.
    pub deletions: u32,
}

/// One changed file on the wire (M83 T1/T2): classification, line
/// statistics, the summarization flags (A2) and — when `include_patch`
/// was set and the file is inlinable — the structured hunks plus the
/// rendered unified text (T2).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FileDiffDto {
    /// The path in the destination tree (the old path for deletions).
    pub path: String,
    /// The source path of a rename/copy (T1), else `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    /// `added` | `modified` | `deleted` | `renamed` | `copied`.
    pub kind: String,
    /// Lines added (0 when summarized or oversized).
    pub additions: u32,
    /// Lines deleted (0 when summarized or oversized).
    pub deletions: u32,
    /// `inlined` | `binary` | `lfs_pointer` | `oversized` — how the
    /// content is reported (A2 summarization).
    pub content: String,
    /// The hunk collection stopped at the per-file line budget (INV-13).
    pub truncated: bool,
    /// T2: the structured hunks (patched requests on inlinable files).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hunks: Vec<HunkDto>,
    /// T2: the rendered unified text (same conditions as `hunks`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unified: String,
}

/// One structured hunk on the wire (M83 T2): a contiguous change region
/// with absolute 1-based line numbers into both sides.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HunkDto {
    /// 1-based first line of the region in the old file.
    pub old_start: u32,
    /// Old-file lines the region covers (0 for pure additions).
    pub old_lines: u32,
    /// 1-based first line of the region in the new file.
    pub new_start: u32,
    /// New-file lines the region covers (0 for pure deletions).
    pub new_lines: u32,
    /// The changed lines in unified order (deletions, then additions).
    pub lines: Vec<HunkLineDto>,
}

/// One structured line change on the wire (M83 T2).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HunkLineDto {
    /// `-` (removed), `+` (added) or ` ` (context).
    pub kind: String,
    /// 1-based old-file line number, `0` for additions.
    pub old_number: u32,
    /// 1-based new-file line number, `0` for deletions.
    pub new_number: u32,
    /// The line content without its terminator.
    pub content: String,
}

/// `repo.health` params (M85 T3, `docs/milestones/M85.md`): the health
/// report of one repository — secret findings over the changed content of
/// `from` → `to` (rev-specs, empty string = the empty tree; defaults scan
/// the last commit) plus the working-tree health checks. Read scope.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoHealthParams {
    /// The repository to inspect (any path `gix::discover` accepts).
    pub repo_path: String,
    /// The source rev spec; defaults to the parent of `to`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The destination rev spec; defaults to `HEAD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

/// `repo.health` result (M85 T1/T2): the badge data source. Findings never
/// carry the secret (INV-08/INV-11) — rule id, location, fingerprint and
/// masked preview only.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoHealthResult {
    /// T1: the secret findings over the changed content.
    pub findings: Vec<SecretFindingDto>,
    /// T2: the health-check signals.
    pub signals: Vec<HealthSignalDto>,
    /// A2: what the scan actually read (the bounds held).
    pub stats: ScanStatsDto,
}

/// One secret finding on the wire (M85 T1) — no secret value, ever.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SecretFindingDto {
    /// The gitleaks-style rule id.
    pub rule_id: String,
    /// The file the matched line rides.
    pub path: String,
    /// The 1-based line in the new file.
    pub line: u32,
    /// The fingerprint the baseline suppresses.
    pub content_hash: u64,
    /// The masked preview, safe to render.
    pub preview: String,
}

/// One health signal on the wire (M85 T2).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HealthSignalDto {
    /// `untracked_large_file` | `missing_ignore` | `stale_branch` |
    /// `lfs_misconfigured` | `conflict_markers`.
    pub kind: String,
    /// The file or branch the signal names (when one exists).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The size (untracked large files) or age in days (stale branches).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<u64>,
    /// The detail line (LFS misconfiguration).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The scan evidence on the wire (M85 A2).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
pub struct ScanStatsDto {
    /// Files (or artifact bodies) the scan walked.
    pub files_scanned: u32,
    /// Lines read.
    pub lines_scanned: u32,
    /// Bytes read.
    pub bytes_scanned: u32,
    /// Files skipped for exceeding the byte bound.
    pub skipped_oversized: u32,
    /// The scan stopped early (finding cap or byte bound).
    pub truncated: bool,
}

/// `asp.report` result (M54 T2): the session's effective expiry — the TTL
/// window the reporter should heartbeat within (`docs/asp.md` §6).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AspReportResult {
    /// Echoed session id.
    pub session_id: String,
    /// Always `true` on a result (refusals are error envelopes).
    pub accepted: bool,
    /// Milliseconds until this session expires without a further heartbeat.
    pub expires_in_ms: u64,
}
