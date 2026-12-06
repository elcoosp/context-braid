/**
 * Runtime validators (zod) for the protocol v2 wire shapes.
 *
 * M6: the shape parity between these validators and the generated JSON
 * schema is asserted by tests/client/drift.test.ts — adding a field in Rust
 * without updating both the schema (xtask) and these validators fails CI.
 */
import { z } from "zod";

export const envelopeKindSchema = z.enum(["request", "response", "event", "error"]);

export const protocolErrorSchema = z.object({
  code: z.number().int().min(0),
  message: z.string(),
  data: z.unknown().optional(),
  // M29 T1/A1: registry title, remedy and doc link from
  // schema/error_codes.yaml (generated constants in generated/error-codes.ts).
  title: z.string().optional(),
  remedy: z.string().optional(),
  doc: z.string().optional(),
});

export const clientRoleSchema = z.enum(["extension", "raycast", "cli", "app", "plugin"]);

export const envelopeSchema = z.object({
  v: z.number().int().min(0),
  id: z.string(),
  kind: envelopeKindSchema,
  method: z.string().optional(),
  event: z.string().optional(),
  params: z.unknown().optional(),
  result: z.unknown().optional(),
  error: protocolErrorSchema.optional(),
  data: z.unknown().optional(),
  ts: z.number().int().min(0).optional(),
});

export const sessionOpenParamsSchema = z.object({
  role: clientRoleSchema,
  client_version: z.string().optional(),
  accept: z.array(z.string()).default([]),
});

export const sessionCapabilitiesSchema = z.object({
  protocol: z.string(),
  heartbeat_ms: z.number().int().min(0),
  max_frame: z.number().int().min(0),
  events: z.array(z.string()),
  features: z.array(z.string()),
  daemon_version: z.string(),
  server_time_ms: z.number().int().min(0),
});

export const sessionPingResultSchema = z.object({
  server_time_ms: z.number().int().min(0),
});

export const agentStatusSchema = z.enum(["idle", "working", "needs_attention", "completed"]);

export const windowBoundsSchema = z.object({
  left: z.number(),
  top: z.number(),
  width: z.number(),
  height: z.number(),
});

export const adapterHealthStateSchema = z.enum(["ok", "degraded", "blind"]);

export const adapterHealthSchema = z.object({
  state: adapterHealthStateSchema,
  adapter_id: z.string(),
  failed_checks: z.array(z.string()),
});

// M43 T1 (`docs/milestones/M43.md`): the long-running task hints riding on
// the tab payload (mirror of `braid_model::domain::TaskHints`).
export const taskPhaseSchema = z.enum(["queued", "running", "waiting_review", "pr_opened", "failed"]);

export const taskHintsSchema = z.object({
  task_id: z.string(),
  phase: taskPhaseSchema,
  repo_ref: z.string().nullable().optional(),
  branch: z.string().nullable().optional(),
  pr_url: z.string().nullable().optional(),
  progress: z.string().nullable().optional(),
});

export const tabContextPayloadSchema = z.object({
  browser: z.string(),
  window_id: z.number().int(),
  tab_id: z.number().int(),
  opener_tab_id: z.number().int().nullable(),
  incognito: z.boolean(),
  url: z.string(),
  title: z.string(),
  context_snippet: z.string(),
  status: agentStatusSchema,
  is_focused: z.boolean(),
  window_bounds: windowBoundsSchema.nullable(),
  updated_at_ms: z.number().int().min(0),
  adapter_health: adapterHealthSchema.nullable().optional(),
  task: taskHintsSchema.nullable().optional(),
});

export const tabSyncParamsSchema = z.object({
  browser: z.string(),
  tabs: z.array(tabContextPayloadSchema),
});

export const tabSyncResultSchema = z.object({
  accepted: z.number().int().min(0),
  deduplicated: z.number().int().min(0),
});

export const tabFocusParamsSchema = z.object({
  browser: z.string(),
  window_id: z.number().int(),
  tab_id: z.number().int(),
});

export const focusCommandSchema = z.object({
  action: z.string(),
  window_id: z.number().int(),
  tab_id: z.number().int(),
});

export const tabFocusEventSchema = z.object({
  browser: z.string(),
  commands: z.array(focusCommandSchema),
});

export const mergedPrSchema = z.object({
  number: z.number().int(),
  title: z.string(),
  url: z.string(),
});

export const projectWorkspaceSchema = z.object({
  repo_name: z.string(),
  repo_path: z.string(),
  git_branch: z.string(),
  dirty_files: z.number().int().min(0),
  favorite_editor: z.string(),
  last_commit_sha: z.string(),
  last_commit_msg: z.string(),
  last_commit_ts: z.number(),
  commit_sparkline: z.array(z.number().int().min(0)),
  sparkline_png_path: z.string(),
  repo_url: z.string(),
  recent_prs: z.array(mergedPrSchema),
  main_ci_status: z.string(),
  tabs: z.array(tabContextPayloadSchema),
  has_alert: z.boolean(),
  muted_until_ms: z.number().int().min(0).optional(),
});

export const dashboardPayloadSchema = z.object({
  projects: z.array(projectWorkspaceSchema),
});

export const dashboardSubscribeParamsSchema = z.object({
  include_snapshot: z.boolean().optional(),
});

export const dashboardSubscribeResultSchema = z.object({
  subscription_id: z.string(),
  snapshot: dashboardPayloadSchema.optional(),
});

export const repoOpenParamsSchema = z.object({
  repo_path: z.string(),
  target: z.enum(["editor", "terminal"]),
});

export const repoMuteParamsSchema = z.object({
  repo_name: z.string(),
  duration_ms: z.number().int().min(0),
});

export const repoMuteResultSchema = z.object({
  muted_until_ms: z.number().int().min(0),
});

export const repoSetRootParamsSchema = z.object({
  root_dir: z.string(),
});

export const configSetParamsSchema = z.object({
  auto_download_zip: z.boolean().optional(),
  favorite_editor: z.string().optional(),
  notify_when_focused: z.boolean().optional(),
});

export const configSetResultSchema = z.object({
  changed: z.array(z.string()),
});

export const dashboardUnsubscribeParamsSchema = z.object({
  subscription_id: z.string(),
});

export const dashboardPatchOpSchema = z.enum(["upsert", "remove"]);

export const dashboardPatchSchema = z.object({
  op: dashboardPatchOpSchema,
  repo_name: z.string(),
  project: projectWorkspaceSchema.optional(),
});

export const dashboardUpdatedEventSchema = z.object({
  seq: z.number().int().min(0),
  // `serde(default)` fields: optional on the wire, defaulted when parsed.
  recovery: z.boolean().default(false),
  full: dashboardPayloadSchema.optional(),
  patches: z.array(dashboardPatchSchema).default([]),
});

export const configGetResultSchema = z.object({
  auto_download_zip: z.boolean(),
  favorite_editor: z.string(),
  notify_when_focused: z.boolean(),
  min_working_ms: z.number().int().min(0),
});

export const metricSampleSchema = z.object({
  name: z.string(),
  kind: z.string(),
  value: z.number().int().min(0).nullable().optional(),
  count: z.number().int().min(0).nullable().optional(),
  sum_ms: z.number().nullable().optional(),
  p50_ms: z.number().nullable().optional(),
  p95_ms: z.number().nullable().optional(),
  p99_ms: z.number().nullable().optional(),
  max_ms: z.number().nullable().optional(),
  labels: z.record(z.string(), z.string()).optional(),
});

export const metricsGetResultSchema = z.object({
  metrics: z.array(metricSampleSchema),
  safe_mode: z.boolean(),
});

/**
 * Registry keyed exactly like the JSON-schema `types` map, so the drift test
 * can compare property names and required-ness 1:1 with the schemars output.
 */

// M54 T1 (`docs/milestones/M54.md`): the ASP v1 payload validators — the
// TypeScript projection of the same Rust types the schema serves, closing
// the M6 A1 drift gap (every schema type has a registered validator).
export const aspStateSchema = z.enum(["working", "needs_attention", "completed", "idle"]);

export const aspProgressSchema = z.object({
  done: z.number().int().min(0),
  total: z.number().int().min(0),
  label: z.string().nullable().optional(),
});

export const aspReportParamsSchema = z.object({
  state: aspStateSchema,
  agent: z.string(),
  session_id: z.string(),
  repo: z.string().nullable().optional(),
  cwd: z.string().nullable().optional(),
  title: z.string().nullable().optional(),
  url: z.string().nullable().optional(),
  progress: aspProgressSchema.nullable().optional(),
});

export const aspReportResultSchema = z.object({
  session_id: z.string(),
  accepted: z.boolean(),
  expires_in_ms: z.number().int().min(0),
});

export const VALIDATORS = {
  Envelope: envelopeSchema,
  EnvelopeKind: envelopeKindSchema,
  ProtocolError: protocolErrorSchema,
  ClientRole: clientRoleSchema,
  SessionOpenParams: sessionOpenParamsSchema,
  SessionCapabilities: sessionCapabilitiesSchema,
  SessionPingResult: sessionPingResultSchema,
  TabSyncParams: tabSyncParamsSchema,
  TabSyncResult: tabSyncResultSchema,
  TabFocusParams: tabFocusParamsSchema,
  TabFocusEvent: tabFocusEventSchema,
  FocusCommand: focusCommandSchema,
  AspState: aspStateSchema,
  AspProgress: aspProgressSchema,
  AspReportParams: aspReportParamsSchema,
  AspReportResult: aspReportResultSchema,
  DashboardPayload: dashboardPayloadSchema,
  DashboardSubscribeParams: dashboardSubscribeParamsSchema,
  DashboardSubscribeResult: dashboardSubscribeResultSchema,
  RepoOpenParams: repoOpenParamsSchema,
  RepoMuteParams: repoMuteParamsSchema,
  RepoMuteResult: repoMuteResultSchema,
  RepoSetRootParams: repoSetRootParamsSchema,
  ConfigSetParams: configSetParamsSchema,
  ConfigSetResult: configSetResultSchema,
  ConfigGetResult: configGetResultSchema,
  DashboardUnsubscribeParams: dashboardUnsubscribeParamsSchema,
  DashboardPatchOp: dashboardPatchOpSchema,
  DashboardPatch: dashboardPatchSchema,
  DashboardUpdatedEvent: dashboardUpdatedEventSchema,
  MetricSample: metricSampleSchema,
  MetricsGetResult: metricsGetResultSchema,
} as const;
