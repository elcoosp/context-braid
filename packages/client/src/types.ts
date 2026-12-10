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
  favorite_editor: string;
  notify_when_focused: boolean;
  min_working_ms: number;
}
