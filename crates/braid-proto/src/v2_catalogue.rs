//! Protocol v2 envelope and payload types (`docs/protocol/v2.md`).
//!
//! Schema-first by M6 (`docs/milestones/M6.md` T1): every type carries
//! `schemars::JsonSchema` so `xtask codegen` emits `schema/protocol.v2.json`
//! and the generated `@context-braid/client` validators can drift-check the
//! wire contract. The M7 server implements the dispatch over these shapes.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

// Mechanical M1 A3 split from v2.rs (source-file budget); the types here
// re-export through the original module so the wire namespace stays one.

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

// M77 T3 (`docs/milestones/M77.md`): the receipts methods live in their
// own file for the source budget; the wire namespace stays one.
pub use crate::v2_learning::{
    LearningAliasRemoveParams, LearningAliasRemoveResult, LearningCorrectParams,
    LearningCorrectResult, LearningExportResult, LearningImportParams, LearningImportResult,
    LearningListResult, LearningResetResult, LearningUnpinParams, LearningUnpinResult,
};
pub use crate::v2_receipts::{ReceiptsSeenParams, ReceiptsSeenResult};

// M54 T1 (`docs/milestones/M54.md`): the ASP payload types moved to
// `v2_asp.rs` by the M1 A3 source budget; the wire namespace stays one.
pub use crate::v2_asp::{AspProgress, AspReportParams, AspReportResult, AspState};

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

// M71 T2/T4 (`docs/milestones/M71.md`): the project methods — create/edit
// (`project.set`), list (`project.list`), remove (`project.remove`), the
// member-wide mute cascade (`project.mute`) and the group suggester
// (`project.suggest`). The wire reuses the model's `ProjectGroup` so the
// schema projection stays schema-first over one definition.
use braid_model::projects::ProjectGroup;

/// `project.set` params (M71 T2): upserts one validated group (create or
/// edit, keyed by name).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectSetParams {
    /// The group to store.
    pub group: ProjectGroup,
}

/// `project.list` result (M71 T2): every group, sorted by name.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectListResult {
    /// The project groups, deterministic order.
    pub groups: Vec<ProjectGroup>,
}

/// `project.remove` params (M71 T2): the group to delete.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectRemoveParams {
    /// The group name.
    pub name: String,
}

/// `project.remove` result (M71 T2): `false` when the name was unknown.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectRemoveResult {
    /// Whether a group was removed.
    pub removed: bool,
}

/// `project.mute` params (M71 A1): arms (or clears, `duration_ms == 0`)
/// the mute window for every member repo of the project.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectMuteParams {
    /// The project name.
    pub name: String,
    /// The window length in milliseconds; `0` clears every member.
    pub duration_ms: u64,
}

/// One member repo's effective mute window (M71 A1).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectMutedRepo {
    /// The member repository name.
    pub repo: String,
    /// The window end (epoch ms); `0` when cleared.
    pub muted_until_ms: u64,
}

/// `project.mute` result (M71 A1): the per-member windows the cascade set.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectMuteResult {
    /// One row per member repo, sorted by repo name.
    pub muted: Vec<ProjectMutedRepo>,
}

/// `project.suggest` result (M71 T1): the deterministic group suggestions
/// computed from the catalogue (orgs, shared parent directories, co-edit
/// patterns), excluding names already in use.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectSuggestResult {
    /// The suggested groups, sorted by name.
    pub suggestions: Vec<ProjectGroup>,
}

// M72 T4 (`docs/milestones/M72.md`): the session methods — `session.list`,
// `session.get`, `session.archive` — and the uniform dashboard summary
// (A3: one shape for web, CLI and editor sessions).
use braid_model::session_identity::{SessionKind, SessionStatus};

/// One session's uniform dashboard summary (M72 A3): the same payload
/// shape for every reporting kind, `kind` discriminates. Privacy: `title`
/// is the only human-readable field and only when the reporter published
/// one — no conversation content ever rides the wire (T4).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionSummary {
    /// The stable session id (`web:{platform}|{profile}|{conversation}`).
    pub id: String,
    /// The reporting kind (`web` / `cli` / `editor`).
    pub kind: SessionKind,
    /// The agent/platform id (`brave`, `claude-code`, `zed`, …).
    pub agent_id: String,
    /// The profile scope (web sessions; `default` otherwise).
    #[serde(default = "crate::default_profile_id")]
    pub profile: String,
    /// The conversation id or URL/ASP-session fallback.
    pub conversation_id: String,
    /// The bound repository, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The reporter title, when published (titles only, T4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The start stamp (survives merges and restarts, A1).
    pub started_at_ms: u64,
    /// The last activity stamp.
    pub last_activity_ms: u64,
    /// The honest lifecycle status (INV-15).
    pub status: SessionStatus,
    /// The bounded turn count.
    pub turn_count: u32,
    /// The announced artifact count.
    pub artifact_count: u32,
    /// The user-actioned terminal state.
    pub archived: bool,
}

/// `session.list` params (M72 T4): optional kind/status filters.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SessionListParams {
    /// Filter by kind (`web` / `cli` / `editor`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Filter by status (the INV-15 vocabulary or `archived`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// `session.list` result (M72 T4): the summaries, live-first deterministic.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionListResult {
    /// The uniform summaries.
    pub sessions: Vec<SessionSummary>,
}

/// `session.get` params (M72 T4): the session id.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionGetParams {
    /// The stable session id.
    pub id: String,
}

/// `session.get` result (M72 T4): honest absence (`session: null`) when
/// the id is unknown (INV-15).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionGetResult {
    /// The session, when it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionSummary>,
}

/// `session.archive` params (M72 T4): the session to archive.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionArchiveParams {
    /// The stable session id.
    pub id: String,
}

/// `session.archive` result (M72 T4): `false` when the id was unknown.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionArchiveResult {
    /// Whether the session was archived.
    pub archived: bool,
}

/// One timeline turn (M95 T1, `docs/milestones/M95.md`): the metadata-only
/// entry the `session.timeline` method serves — identity, time, duration
/// and the honest status word (`working` for the in-flight turn,
/// `completed` for the ring), never conversation content (T4).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TimelineTurnDto {
    /// The stable turn id (the M40 grammar).
    pub turn_id: String,
    /// Epoch-ms: the streak start for a `working` turn, the completion for
    /// a `completed` one.
    pub at_ms: u64,
    /// The measured duration (M95 T1 "durations"); `None` when the streak
    /// start was never seen — no fabricated numbers (INV-15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// `working` | `completed` (M95 T1 "statuses").
    pub status: String,
}

/// `session.timeline` params (M95 T1): the session id plus the bounded
/// page size (INV-13; `None` serves the server's bound).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionTimelineParams {
    /// The stable session id.
    pub id: String,
    /// The requested page size, capped by the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// `session.timeline` result (M95 T1): the bounded completed-turn ring
/// (newest last, the record's order) plus the in-flight turn, honest
/// absence (`turns: []` + `open_turn: null`) when the id is unknown.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionTimelineResult {
    /// The completed turns (bounded ring, newest last).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<TimelineTurnDto>,
    /// The in-flight turn, when the session is mid-streak.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_turn: Option<TimelineTurnDto>,
    /// The server's ring bound (INV-13) — the client renders the honest
    /// "oldest turns pruned" note against it.
    pub ring_cap: u32,
}
