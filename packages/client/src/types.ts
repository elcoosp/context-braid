/**
 * TypeScript types for the ContextBraid IPC protocol v2, mirroring
 * `crates/braid-proto/src/v2.rs` (the schemars source) and the domain
 * payloads it carries.
 *
 * M6 T2/A2: clients (Raycast, extension tooling) import protocol types ONLY
 * from this package. Drift against the Rust source is caught two ways:
 *  - `cargo run -p xtask -- codegen --check` (Rust → schema, CI gate), and
 *  - tests/client/drift.test.ts (schema → zod validator parity + hash).
 */

export interface Envelope {
  /** Protocol major version (REQ-001); responses echo the request's value. */
  v: number;
  /** Correlation id (REQ-002). */
  id: string;
  /** Message kind (REQ-003). */
  kind: EnvelopeKind;
  /** Method name for `kind: "request"` (REQ-004). */
  method?: string;
  /** Event name for `kind: "event"`. */
  event?: string;
  /** Request parameters (REQ-005). */
  params?: unknown;
  /** Response result (REQ-006). */
  result?: unknown;
  /** Error object for failed responses (REQ-007). */
  error?: ProtocolError;
  /** Event payload (`docs/protocol/v2.md` §6/§7); responses use `result`. */
  data?: unknown;
  /** Event timestamp, epoch ms (REQ-009). */
  ts?: number;
}

export type EnvelopeKind = "request" | "response" | "event" | "error";

/** Error object per the M5 registry (`docs/protocol/v2.md` §9). */
export interface ProtocolError {
  code: number;
  message: string;
  data?: unknown;
  /** Registry title (M29 T1/A1, from schema/error_codes.yaml). */
  title?: string;
  /** Registry remedy (M29 A1): what the user should do next. */
  remedy?: string;
  /** Documentation link for the code (M29 T1). */
  doc?: string;
}

export type ClientRole = "extension" | "raycast" | "cli" | "app" | "plugin";

export interface SessionOpenParams {
  role: ClientRole;
  client_version?: string;
  accept?: string[];
  /** M23 T1: the shipping component declaring itself. */
  component?: string;
  /** M23 T1: lowest protocol major the client speaks (e.g. "v1"). */
  protocol_min?: string;
  /** M23 T1: highest protocol major the client speaks (e.g. "v2"). */
  protocol_max?: string;
}

/** M23 T1 (`docs/milestones/M23.md`): what the evaluator should tell the
 * user — the status names the artifact to update, so the UI renders exactly
 * one "Update X" call-to-action from it (see `updateCallToAction`). */
export type CompatibilityStatus = "ok" | "upgrade_client" | "upgrade_daemon" | "degraded";

/** M23 T1: the computed verdict riding the `session.open` capabilities. */
export interface CompatibilityVerdict {
  status: CompatibilityStatus;
  /** Features unavailable to the peer's protocol range (`degraded` only). */
  degraded_features: string[];
  /** One actionable technical reason naming versions/components. */
  reason: string;
}

export interface SessionCapabilities {
  protocol: string;
  heartbeat_ms: number;
  max_frame: number;
  events: string[];
  features: string[];
  /** Daemon crate version serving the session (M7 T3). */
  daemon_version: string;
  /** Server wall-clock epoch ms at handshake time (M7 T3). */
  server_time_ms: number;
  /** M23 T1: the compatibility verdict — absent for clients that declared
   * no component identity (the pre-M23 wire shape). */
  compatibility?: CompatibilityVerdict;
}

export interface SessionPingResult {
  server_time_ms: number;
}

export interface TabSyncParams {
  browser: string;
  tabs: TabContextPayload[];
}

export interface TabSyncResult {
  accepted: number;
  deduplicated: number;
}

export interface TabFocusParams {
  browser: string;
  window_id: number;
  tab_id: number;
}

/** Focus command pushed to matching subscribers (REQ-035, H-019). */
export interface TabFocusEvent {
  browser: string;
  commands: FocusCommand[];
}

export interface FocusCommand {
  action: string;
  window_id: number;
  tab_id: number;
}

export interface DashboardPayload {
  projects: ProjectWorkspace[];
}

export interface DashboardSubscribeParams {
  include_snapshot?: boolean;
}

export interface DashboardSubscribeResult {
  subscription_id: string;
  snapshot?: DashboardPayload;
}

export interface DashboardUnsubscribeParams {
  subscription_id: string;
}

/** Patch operation of a `dashboard.updated` delta (M8 T1). */
export type DashboardPatchOp = "upsert" | "remove";

/** One keyed patch: identified by `repo_name`, carrying the project state for upserts (M8 T1). */
export interface DashboardPatch {
  op: DashboardPatchOp;
  repo_name: string;
  project?: ProjectWorkspace;
}

/**
 * `dashboard.updated` event payload (M8 T1): per-subscription monotonic
 * `seq`, keyed patches — or a full snapshot flagged `recovery` after a lag
 * (REQ-032 / M8 A2).
 */
export interface DashboardUpdatedEvent {
  seq: number;
  recovery: boolean;
  full?: DashboardPayload;
  patches: DashboardPatch[];
}

export interface RepoOpenParams {
  repo_path: string;
  target: RepoOpenTarget;
}

export type RepoOpenTarget = "editor" | "terminal";

export interface RepoMuteParams {
  repo_name: string;
  duration_ms: number;
}

export interface RepoMuteResult {
  muted_until_ms: number;
}

export interface RepoSetRootParams {
  root_dir: string;
}

export interface ConfigSetParams {
  auto_download_zip?: boolean;
  /** M100 T3: the Spotlight donation gate the app's indexer toggles. */
  spotlight_indexing?: boolean;
  favorite_editor?: string;
  notify_when_focused?: boolean;
}

export interface ConfigSetResult {
  changed: string[];
}

/** M37 T1 — the adapter health grammar (`ok | degraded | blind`). */
export type AdapterHealthState = "ok" | "degraded" | "blind";

/** Domain payload (braid_model::domain::AdapterHealth, M37 T1). */
export interface AdapterHealth {
  state: AdapterHealthState;
  adapter_id: string;
  failed_checks: string[];
}

/** Domain payload (braid_model::domain::TabContextPayload). */
export interface TabContextPayload {
  browser: string;
  window_id: number;
  tab_id: number;
  opener_tab_id: number | null;
  incognito: boolean;
  url: string;
  title: string;
  context_snippet: string;
  status: AgentStatus;
  is_focused: boolean;
  window_bounds: WindowBounds | null;
  updated_at_ms: number;
  /** M37 T1: runtime-computed adapter health; `null` for v0.2 clients. */
  adapter_health?: AdapterHealth | null;
}

export type AgentStatus = "idle" | "working" | "needs_attention" | "completed";

export interface WindowBounds {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** Domain payload (braid_model::domain::MergedPr). */
export interface MergedPr {
  number: number;
  title: string;
  url: string;
}

/** Domain payload (braid_model::domain::ProjectWorkspace). */
export interface ProjectWorkspace {
  repo_name: string;
  repo_path: string;
  git_branch: string;
  dirty_files: number;
  favorite_editor: string;
  last_commit_sha: string;
  last_commit_msg: string;
  last_commit_ts: number;
  commit_sparkline: number[];
  sparkline_png_path: string;
  /** M104 T2 (`docs/milestones/M104.md`): the dark-appearance chart the
   * M109 graphics service renders — additive like `sparkline_png_path`;
   * empty when the daemon predates the field (clients fall back to the
   * light chart). */
  sparkline_png_path_dark: string;
  repo_url: string;
  recent_prs: MergedPr[];
  main_ci_status: string;
  tabs: TabContextPayload[];
  has_alert: boolean;
  muted_until_ms?: number;
}

/** One exported metric sample (M17 T1/T2) — `braid_daemon::metrics`. */
export interface MetricSample {
  /** Metric name from the closed in-process catalogue (e.g. `ipc.latency_ms`). */
  name: string;
  /** Sample kind: `counter`, `gauge` or `histogram`. */
  kind: string;
  /** Counter/gauge value. */
  value?: number | null;
  /** Histogram observation count. */
  count?: number | null;
  /** Histogram sum in milliseconds. */
  sum_ms?: number | null;
  /** Approximate median (p50) in milliseconds. */
  p50_ms?: number | null;
  /** Approximate 95th percentile in milliseconds (the budget seam, M17 T3). */
  p95_ms?: number | null;
  /** Approximate 99th percentile in milliseconds. */
  p99_ms?: number | null;
  /** Largest observation in milliseconds. */
  max_ms?: number | null;
  /** Label values; keys are allowlisted, values bounded (M17 A3). */
  labels?: Record<string, string>;
}

/** Result of `metrics.get` (M17) — `safe_mode` per M18 T2 (INV-15). */
export interface MetricsGetResult {
  /** One sample per (metric, label-set) currently registered. */
  metrics: MetricSample[];
  /** Whether the daemon is in crash-loop safe mode (INV-15). */
  safe_mode: boolean;
}

/** Result of `config.get` (M14). */
export interface ConfigGetResult {
  auto_download_zip: boolean;
  /** M100 T1/T3: additive Spotlight gate — absent on pre-M100 daemons. */
  spotlight_indexing?: boolean;
  favorite_editor: string;
  notify_when_focused: boolean;
  min_working_ms: number;
  /** M92 T3: the "Pause ContextBraid" flag — absent on pre-M92 daemons (INV-15 honest state). */
  paused?: boolean;
}

// ---------------------------------------------------------------------------
// M132 artifact document (M131 schema, mirrored from
// `crates/braid-model/src/artifact.rs` via the v2 projection). The Dec-16
// schema regeneration (689cddc1) added these types; the mirror rides the
// M6 drift gate (tests/client/drift.test.ts).
// ---------------------------------------------------------------------------

/** What the artifact is (M131 `kind`). */
export type ArtifactKind = "archive" | "patch" | "file" | "code_block" | "context_pack";

/** The lifecycle state (M131: `received | inspected | applied | discarded`). */
export type ArtifactState = "received" | "inspected" | "applied" | "discarded";

/** How the artifact entered the store (M131 `provenance.origin`). */
export type ArtifactOrigin = "adapter" | "drop_inbox" | "asp" | "cli_ingest";

/** The safety verdict (the M134 seam; ingestion always starts `pending`). */
export type SafetyVerdict = "pending" | "clean" | "suspicious" | "blocked";

/** Where the artifact lives (`repo/worktree`). */
export interface ArtifactLocation {
  /** The repository path; `null` = unassigned. */
  repo?: string | null;
  /** The isolated worktree an apply step created (M140). */
  worktree?: string | null;
}

/** Where the artifact came from (`source(session, platform, url?)`). */
export interface ArtifactSource {
  /** The reporting platform id (`chrome`, `codex`, `drop-inbox`, …). */
  platform?: string;
  /** The stable session id (M72); `null` when unattributed. */
  session?: string | null;
  /** The source URL when the capture rode a tab. */
  url?: string | null;
}

/** The provenance record (M131). */
export interface Provenance {
  /** When the capture happened (epoch ms). */
  captured_at_ms?: number;
  /** How it entered the store. */
  origin?: ArtifactOrigin;
  /** Bounded extra detail (release asset id, ASP reporter name, …). */
  detail?: string | null;
}

/** The safety report the pipeline attaches (M134 owns the analysis). */
export interface SafetyReport {
  /** The inspector's bounded notes (empty until M134 runs). */
  notes?: string;
  /** The current verdict. */
  verdict?: SafetyVerdict;
}

/** One first-class artifact (M131): metadata only — content lives in the CAS. */
export interface Artifact {
  /** The stable id (`compose_artifact_id` of sha256 + name). */
  id: string;
  /** What the artifact is. */
  kind: ArtifactKind;
  /** The content hash (the CAS blob name). */
  sha256: string;
  /** The content size in bytes. */
  size: number;
  /** The capture name (file name). */
  name: string;
  /** Where it came from. */
  source: ArtifactSource;
  /** Where it belongs. */
  location: ArtifactLocation;
  /** When it was ingested (epoch ms; upserts keep the first stamp). */
  created_at_ms: number;
  /** The lifecycle state. */
  state: ArtifactState;
  /** The safety report (M134 fills it). */
  safety_report: SafetyReport;
  /** The provenance record. */
  provenance: Provenance;
}

/** `artifact.discard` params (M132). */
export interface ArtifactDiscardParams {
  /** The stable artifact id to discard. */
  id: string;
}

/** `artifact.discard` result (M132): the idempotent, honest report (INV-14). */
export interface ArtifactDiscardResult {
  /** `true` exactly when this call moved the lifecycle state. */
  discarded: boolean;
}

/** `artifact.get` params (M132): one artifact by its stable id. */
export interface ArtifactGetParams {
  /** The stable artifact id (`art-<sha12>-<slug>`). */
  id: string;
}

/** `artifact.get` result (M132): the document, or an honest `null` (INV-15). */
export interface ArtifactGetResult {
  /** The artifact document, absent when the id is unknown. */
  artifact?: Artifact | null;
}

/** `artifact.list` params (M132): one bounded page, newest first. */
export interface ArtifactListParams {
  /** The page size (INV-13 bound). */
  limit?: number | null;
}

/** `artifact.list` result (M132): metadata documents, no blob bytes (INV-11). */
// M159 review queue (`docs/milestones/M159.md`; mirrored from
// `crates/braid-model/src/review_queue.rs`).
export type CiSignal = "failing" | "passing" | "unknown";
export type QueueDecision = "apply" | "discard" | "run_tests";
export type TimeboxState = "on_track" | "near_limit" | "over_budget";

export interface ReviewQueueItem {
  artifact_id: string;
  name: string;
  kind: ArtifactKind;
  state: ArtifactState;
  repo: string | null;
  branch: string | null;
  review_status: string | null;
  safety_verdict: "pending" | "clean" | "suspicious" | "blocked";
  created_at_ms: number;
  focused: boolean;
  ci: CiSignal;
}

export interface QueueCounts {
  queued: number;
  focused: number;
  failing: number;
}

export interface QueueListResult {
  items: ReviewQueueItem[];
  counts: QueueCounts;
}

export interface QueueReviewSummary {
  status: string;
  summary: string;
  first_failure?: string | null;
  duration_ms: number;
  reviewed_ms: number;
}

export interface QueueDiffStats {
  files_changed: number;
  additions: number;
  deletions: number;
}

export interface QueueDiffSummary {
  stats: QueueDiffStats;
  from_tree: string;
  to_tree: string;
}

export interface QueueViewResult {
  item: ReviewQueueItem;
  artifact: Artifact | null;
  review?: QueueReviewSummary | null;
  diff?: QueueDiffSummary | null;
  timebox_budget_ms: number;
}

export interface QueueDecideParams {
  ids: string[];
  decision: QueueDecision;
  repo_path?: string;
  mode?: string;
  dry_run?: boolean;
  confirm_sensitive: boolean;
  confirm_pipeline_critical: boolean;
}

export interface QueueDecisionOutcome {
  id: string;
  decision: QueueDecision;
  accepted: boolean;
  detail?: string | null;
}

export interface QueueDecideResult {
  results: QueueDecisionOutcome[];
}

export interface ArtifactListResult {
  /** The artifacts on this page (newest first). */
  artifacts: Artifact[];
}

/** One tree row of an `artifact.preview` answer (M139). */
export interface ArtifactPreviewEntry {
  /** The entry name (the inspector's bounded form). */
  name: string;
  /** The claimed uncompressed size in bytes. */
  size: number;
  /** `true` for directory entries. */
  is_dir: boolean;
}

/** `artifact.preview` params (M139 T1): the bounded preview payload. */
export interface ArtifactPreviewParams {
  /** The stable artifact id to preview. */
  id: string;
}

/**
 * `artifact.preview` result (M139 T1): `preview_kind` is `tree` /
 * `diff` / `markdown` / `text` / `unsupported`; `entries` populates for
 * `tree`, `text` for the text kinds, neither for `unsupported` (INV-15).
 */
export interface ArtifactPreviewResult {
  /** The previewed artifact id (echoed for correlation). */
  artifact_id: string;
  /** The preview vocabulary. */
  preview_kind: string;
  /** The bounded tree page (tree previews only). */
  entries?: ArtifactPreviewEntry[];
  /** The claimed entry count of the whole archive. */
  total_entries: number;
  /** `true` when `entries` is a prefix of the full tree (INV-13). */
  entries_truncated: boolean;
  /** The bounded text payload (text previews only). */
  text?: string | null;
  /** `true` when `text` truncates the artifact content (INV-13). */
  text_truncated: boolean;
}

/** `artifact.path` params (M139 T2 "Copy path"): the stored path, no side effects. */
export interface ArtifactPathParams {
  /** The stable artifact id. */
  id: string;
}

/** `artifact.path` result (M139 T2): the CAS landing path, or honest `null` (INV-15). */
export interface ArtifactPathResult {
  /** The stored path, when the artifact exists. */
  path?: string | null;
}

/** `artifact.open` params (M139 T2 "Open in editor"): the opener seam (Act). */
export interface ArtifactOpenParams {
  /** The stable artifact id. */
  id: string;
}

/** `artifact.open` result (M139 T2): the path handed to the platform opener. */
export interface ArtifactOpenResult {
  /** The stored path the opener received. */
  path: string;
}

/** `artifact.reveal` params (M139 T2 "Reveal"): the file manager (Act). */
export interface ArtifactRevealParams {
  /** The stable artifact id. */
  id: string;
}

/** `artifact.reveal` result (M139 T2): the revealed path. */
export interface ArtifactRevealResult {
  /** The stored path that was revealed. */
  path: string;
}

/** `artifact.export` params (M139 T2 "Export"): into the daemon's Downloads (Act). */
export interface ArtifactExportParams {
  /** The stable artifact id. */
  id: string;
}

/** `artifact.export` result (M139 T2): the exported file path. */
export interface ArtifactExportResult {
  /** The exported file path. */
  path: string;
}

// ---------------------------------------------------------------------------
// M182 CI-failure loop wire shapes (mirrored from
// `crates/braid-proto/src/v2_ci_loop.rs` via the v2 projection).
// ---------------------------------------------------------------------------

/** `ci_loop.bind` params (M182): binds a branch to the owning agent session. */
export interface CiLoopBindParams {
  /** The agent branch the loop watches (the M75 vocabulary). */
  branch: string;
  /** The session the pack is delivered to (M72 identity). */
  session_id: string;
  /** The hosting browser, when the session is a web-agent tab. */
  browser?: string;
  /** The hosting profile (M46 identity). */
  profile_id?: string;
  /** The hosting tab id. */
  tab_id?: number;
  /** The hosting window id. */
  window_id?: number;
}

/** `ci_loop.confirm` params (A1: the user's one confirmation). */
export interface CiLoopConfirmParams {
  /** The branch whose pending proposal is confirmed. */
  branch: string;
}

/** `ci_loop.confirm` result (A1): accepted-for-delivery report (INV-15). */
export interface CiLoopConfirmResult {
  /** Whether the pack was accepted by the composer sink. */
  delivered: boolean;
  /** The confirmed branch (echoed). */
  branch: string;
  /** The session the pack is bound to. */
  session_id: string;
  /** The 1-based attempt this confirmation consumed. */
  attempt: number;
  /** The honest delivery note (empty when the §7 push went out). */
  note?: string;
}

/** `ci_loop.resume` params (T2): clears the stop switch. */
export interface CiLoopResumeParams {
  /** The branch to resume. */
  branch: string;
}

/** `ci_loop.status` params (T2/T3: the explain surface). */
export interface CiLoopStatusParams {
  /** The branch to inspect. */
  branch: string;
}

/** `ci_loop.status` result: guard decision, attempts, cooldown, proposal. */
export interface CiLoopStatusResult {
  /** The inspected branch (echoed). */
  branch: string;
  /** The guard decision (`allow|stopped|no_session|attempts_exhausted|cooldown`). */
  decision: string;
  /** Attempts consumed so far (T2). */
  attempts: number;
  /** Cooldown remaining in ms (`0` when eligible). */
  cooldown_remaining_ms: number;
  /** Whether a proposal is pending. */
  proposed: boolean;
  /** The bound session id (empty when unbound). */
  session_id: string;
  /** The pending proposal's preview (empty when none pending). */
  preview: string;
}

/** `ci_loop.stop` params (T2: the stop switch). */
export interface CiLoopStopParams {
  /** The branch to stop. */
  branch: string;
}

// ---------------------------------------------------------------------------
// M184 shell hook report shapes (mirrored from
// `crates/braid-proto/src/v2_shell.rs` via the v2 projection).
// ---------------------------------------------------------------------------

/** `shell.report` params (T1): one prompt-hook observation (INV-08 scope). */
export interface ShellReportParams {
  /** The hook phase: `preexec` | `precmd`. */
  phase: string;
  /** The repository branch, best-effort. */
  branch?: string;
  /** The working directory (never arguments). */
  cwd?: string;
  /** The command duration in ms (precmd only). */
  duration_ms?: number;
  /** The command exit status (precmd only). */
  exit_status?: number;
  /** Whether the terminal is focused (T2 suppression flag). */
  terminal_focused?: boolean;
}

/** `shell.report` result (A2/T3): honest ack, never a fabricated success. */
export interface ShellReportResult {
  /** Whether one long-command notification was raised. */
  notified: boolean;
}

// ---------------------------------------------------------------------------
// M48 zip-fetch wire shapes (mirrored from
// `crates/braid-proto/src/v2.rs` via the v2 projection).
// ---------------------------------------------------------------------------

/** Why a fetch was declined (M48 T3: honest degraded state, INV-15). */
export type ZipFetchDecline =
  | "consent_disabled"
  | "unknown_platform"
  | "host_not_allowed"
  | "already_fetched";

/** `artifact.zip_fetch` params (M48 T3): a daemon-assisted download. */
export interface ZipFetchParams {
  /** The direct artifact URL (https only; registry-host-validated). */
  url: string;
  /** The adapter/platform id the artifact belongs to. */
  platform_id: string;
  /** The extension's artifact identity (capture idempotency key). */
  artifact_id?: string;
  /** The stable conversation the artifact belongs to (M39/M72). */
  conversation_id?: string;
  /** The requesting browser (the M46 identity, for the ledger). */
  profile_id?: string;
}

/** The landed receipt (the M133 `DownloadReceipt` wire projection). */
export interface ZipFetchReceipt {
  /** The final file path (already renamed into the downloads directory). */
  path: string;
  /** The streamed SHA-256, hex (T1: ingest by hash). */
  sha256: string;
  /** Total bytes in the final file. */
  bytes: number;
  /** True when the identical content-addressed target already existed. */
  already_present: boolean;
}

/** `artifact.zip_fetch` result (M48 T3): declined with reason, or landed. */
export interface ZipFetchResult {
  /** `true` exactly when the archive landed (or was already present). */
  accepted: boolean;
  /** Present exactly when `accepted` is `false`. */
  declined?: ZipFetchDecline | null;
  /** Present exactly when `accepted` is `true`. */
  receipt?: ZipFetchReceipt | null;
}

// M152 (`docs/milestones/M152.md`): the session-notes family — the
// note/bookmark documents and the verbs the store serves on the wire.

/** What a derived note link points at (T2). */
export type NoteLinkKind = "commit" | "pull_request";

/** One derived link (T2): metadata ids only — never resolved. */
export interface NoteLink {
  /** What the reference points at (`commit` | `pull_request`). */
  kind: NoteLinkKind;
  /** The commit sha (`kind: commit`). */
  sha?: string | null;
  /** The `owner/repo` label for a PR reference (`null` = same-repo `#n`). */
  repo?: string | null;
  /** The PR number (`kind: pull_request`). */
  number?: number | null;
}

/** What a bookmark addresses (T1). Metadata only — never fetched. */
export type BookmarkKind = "conversation_url" | "turn_marker";

/** One session note (T1): the user's Markdown annotation. */
export interface SessionNote {
  /** The stable note id. */
  id: string;
  /** The anchored session id (`None` for a workspace note). */
  session_id?: string | null;
  /** The anchored workspace label (`None` for a session note). */
  repo?: string | null;
  /** The Markdown body (T3: stays local). */
  body: string;
  /** The derived commit/PR metadata (T2). */
  links: NoteLink[];
  /** When the note was created (epoch ms). */
  created_ms: number;
  /** When the note last changed (epoch ms). */
  updated_ms: number;
}

/** One session bookmark (T1): a metadata-only address. */
export interface SessionBookmark {
  /** The stable bookmark id. */
  id: string;
  /** The session the bookmark belongs to. */
  session_id: string;
  /** What the bookmark addresses (T1). */
  kind: BookmarkKind;
  /** The addressed conversation URL or turn id. */
  target: string;
  /** The optional user label. */
  label?: string | null;
  /** When the bookmark was first recorded (epoch ms). */
  created_ms: number;
  /** When the bookmark last changed (epoch ms). */
  updated_ms: number;
}

/** `note.list` params (M152 T1): exactly one anchor. */
export interface NoteListParams {
  session_id?: string | null;
  repo?: string | null;
  limit?: number | null;
}

/** `note.list` result (M152 T1). */
export interface NoteListResult {
  /** The notes (newest first). */
  notes: SessionNote[];
  /** The session's bookmarks (session reads only). */
  bookmarks: SessionBookmark[];
}

/** `note.put` params (M152 T1): create with `id: null`, edit with an id. */
export interface NotePutParams {
  id?: string | null;
  session_id?: string | null;
  repo?: string | null;
  /** The Markdown body (max 64 KiB). */
  body: string;
}

/** `note.put` result (M152 T1): the saved note + the honest creation report. */
export interface NotePutResult {
  note: SessionNote;
  created: boolean;
}

/** `note.delete` params (M152 T3). */
export interface NoteDeleteParams {
  id: string;
}

/** `note.delete` result (M152 T3): `false` = the id was unknown (INV-15). */
export interface NoteDeleteResult {
  deleted: boolean;
}

/** `note.search` params (M152 A1): the bounded substring search. */
export interface NoteSearchParams {
  query: string;
  limit?: number | null;
}

/** `note.search` result (M152 A1). */
export interface NoteSearchResult {
  notes: SessionNote[];
}

/** `note.export` params (M152 T2): the destination is daemon-side (INV-10). */
export interface NoteExportParams {
  session_id: string;
}

/** `note.export` result (M152 T2): the exported Markdown file path. */
export interface NoteExportResult {
  path: string;
}

/** `bookmark.put` params (M152 T1): the metadata-only address. */
export interface BookmarkPutParams {
  session_id: string;
  kind: BookmarkKind;
  target: string;
  label?: string | null;
}

/** `bookmark.put` result (M152 T1): the recorded bookmark + creation report. */
export interface BookmarkPutResult {
  bookmark: SessionBookmark;
  created: boolean;
}

/** `bookmark.delete` params (M152 T1). */
export interface BookmarkDeleteParams {
  id: string;
}

/** `bookmark.delete` result (M152 T1). */
export interface BookmarkDeleteResult {
  deleted: boolean;
}
