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
  /** Event timestamp, epoch ms (REQ-009). */
  ts?: number;
}

export type EnvelopeKind = "request" | "response" | "event" | "error";

/** Error object per the M5 registry (`docs/protocol/v2.md` §9). */
export interface ProtocolError {
  code: number;
  message: string;
  data?: unknown;
}

export type ClientRole = "extension" | "raycast" | "cli" | "app" | "plugin";

export interface SessionOpenParams {
  role: ClientRole;
  client_version?: string;
  accept?: string[];
}

export interface SessionCapabilities {
  protocol: string;
  heartbeat_ms: number;
  max_frame: number;
  events: string[];
  features: string[];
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
