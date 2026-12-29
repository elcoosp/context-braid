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
  // M23 T1 (`docs/milestones/M23.md`): the declared component identity.
  component: z.string().optional(),
  protocol_min: z.string().optional(),
  protocol_max: z.string().optional(),
});

// M23 T1: the handshake verdict — `ok | upgrade_client | upgrade_daemon |
// degraded(features)` (snake_case on the wire, matching the Rust enum).
export const compatibilityStatusSchema = z.enum([
  "ok",
  "upgrade_client",
  "upgrade_daemon",
  "degraded",
]);

export const compatibilityVerdictSchema = z.object({
  status: compatibilityStatusSchema,
  degraded_features: z.array(z.string()),
  reason: z.string(),
});

export const sessionCapabilitiesSchema = z.object({
  protocol: z.string(),
  heartbeat_ms: z.number().int().min(0),
  max_frame: z.number().int().min(0),
  events: z.array(z.string()),
  features: z.array(z.string()),
  daemon_version: z.string(),
  server_time_ms: z.number().int().min(0),
  // M23 T1: the compatibility verdict, absent for identity-free clients.
  compatibility: compatibilityVerdictSchema.optional(),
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
  profile_id: z.string().optional(),
  tabs: z.array(tabContextPayloadSchema),
});

export const tabSyncResultSchema = z.object({
  accepted: z.number().int().min(0),
  deduplicated: z.number().int().min(0),
});

export const tabFocusParamsSchema = z.object({
  browser: z.string(),
  profile_id: z.string().optional(),
  tab_id: z.number().int().min(0),
  window_id: z.number().int().min(0),
});

export const focusCommandSchema = z.object({
  action: z.string(),
  profile_id: z.string().optional(),
  tab_id: z.number().int().min(0),
  window_id: z.number().int().min(0),
});

export const tabFocusEventSchema = z.object({
  browser: z.string(),
  commands: z.array(focusCommandSchema),
  profile_id: z.string().optional(),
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
  sparkline_png_path_dark: z.string(),
  repo_url: z.string(),
  recent_prs: z.array(mergedPrSchema),
  main_ci_status: z.string(),
  tabs: z.array(tabContextPayloadSchema),
  has_alert: z.boolean(),
  muted_until_ms: z.number().int().min(0).optional(),
});

// M6 A1 drift repair: validators for the schema types the Learning /
// Project / Receipts / Session families added to the Rust projection
// without a zod counterpart, plus the M23 verdict types
// (generated from schema/protocol.v2.json; topo-ordered).

export const learningAliasRemoveParamsSchema = z.object({
  alias: z.string(),
});

export const learningAliasRemoveResultSchema = z.object({
  removed: z.boolean(),
});

export const correctionActionSchema = z.object({
});

export const learningCorrectParamsSchema = z.object({
  action: correctionActionSchema,
  conversation_id: z.string(),
  platform: z.string(),
});

export const learningCorrectResultSchema = z.object({
  applied: z.boolean(),
  learned_aliases: z.number().int().min(0),
});

export const learningExportResultSchema = z.object({
  document: z.string(),
});

export const learningImportParamsSchema = z.object({
  document: z.string(),
});

export const learningImportResultSchema = z.object({
  aliases: z.number().int().min(0),
  corrections: z.number().int().min(0),
  projects: z.number().int().min(0),
});

export const aliasEntrySchema = z.object({
  alias: z.string(),
  repo: z.string(),
  updated_ms: z.number().int().min(0),
  weight: z.number(),
});

export const conversationKeySchema = z.object({
  conversation_id: z.string(),
  platform: z.string(),
});

export const matchCorrectionSchema = z.object({
  action: correctionActionSchema,
  key: conversationKeySchema,
  updated_ms: z.number().int().min(0),
});

export const learningListResultSchema = z.object({
  aliases: z.array(aliasEntrySchema),
  corrections: z.array(matchCorrectionSchema),
});

export const learningResetResultSchema = z.object({
  aliases_cleared: z.number().int().min(0),
  corrections_cleared: z.number().int().min(0),
});

export const learningUnpinParamsSchema = z.object({
  conversation_id: z.string(),
  platform: z.string(),
});

export const learningUnpinResultSchema = z.object({
  removed: z.boolean(),
});

export const projectGroupSchema = z.object({
  aliases: z.array(z.string()).optional(),
  color: z.string().optional(),
  favorite: z.boolean().optional(),
  icon: z.string().optional(),
  name: z.string(),
  repos: z.array(z.string()),
  updated_ms: z.number().int().min(0),
});

export const projectListResultSchema = z.object({
  groups: z.array(projectGroupSchema),
});

export const projectMuteParamsSchema = z.object({
  duration_ms: z.number().int().min(0),
  name: z.string(),
});

export const projectMutedRepoSchema = z.object({
  muted_until_ms: z.number().int().min(0),
  repo: z.string(),
});

export const projectMuteResultSchema = z.object({
  muted: z.array(projectMutedRepoSchema),
});

export const projectRemoveParamsSchema = z.object({
  name: z.string(),
});

export const projectRemoveResultSchema = z.object({
  removed: z.boolean(),
});

export const projectSetParamsSchema = z.object({
  group: projectGroupSchema,
});

export const projectSuggestResultSchema = z.object({
  suggestions: z.array(projectGroupSchema),
});

export const receiptsSeenParamsSchema = z.object({
  repo: z.string(),
});

export const receiptsSeenResultSchema = z.object({
  repo: z.string(),
  seen_at_ms: z.number().int().min(0),
});

export const sessionArchiveParamsSchema = z.object({
  id: z.string(),
});

export const sessionArchiveResultSchema = z.object({
  archived: z.boolean(),
});

export const sessionGetParamsSchema = z.object({
  id: z.string(),
});

export const sessionKindSchema = z.object({
});

export const sessionStatusSchema = z.object({
});

export const sessionSummarySchema = z.object({
  agent_id: z.string(),
  archived: z.boolean(),
  artifact_count: z.number().int().min(0),
  conversation_id: z.string(),
  id: z.string(),
  kind: sessionKindSchema,
  last_activity_ms: z.number().int().min(0),
  profile: z.string().optional(),
  repo: z.string().nullable().optional(),
  started_at_ms: z.number().int().min(0),
  status: sessionStatusSchema,
  title: z.string().nullable().optional(),
  turn_count: z.number().int().min(0),
});

export const sessionGetResultSchema = z.object({
  session: sessionSummarySchema.nullable().optional(),
});

export const sessionListParamsSchema = z.object({
  kind: z.string().nullable().optional(),
  status: z.string().nullable().optional(),
});

export const sessionListResultSchema = z.object({
  sessions: z.array(sessionSummarySchema),
});

export const editorCatalogEntrySchema = z.object({
  custom: z.boolean(),
  id: z.string(),
  installed: z.boolean(),
  label: z.string(),
});

export const dashboardPayloadSchema = z.object({
  projects: z.array(projectWorkspaceSchema),
  sessions: z.array(sessionSummarySchema).optional(),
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
  auto_download_zip: z.boolean().nullable().optional(),
  // M100 T3: additive Spotlight gate — absent on pre-M100 daemons.
  spotlight_indexing: z.boolean().nullable().optional(),
  favorite_editor: z.string().nullable().optional(),
  notify_when_focused: z.boolean().nullable().optional(),
  terminal: z.string().nullable().optional(),
  // M114 T2: the sound-design knobs and M117 A1: the Focus map ride the
  // same effective-document write. Pre-existing drift repair (this train).
  sound_default: z.string().nullable().optional(),
  sound_per_kind: z.record(z.string(), z.string()).nullable().optional(),
  sound_rate_limit_ms: z.number().int().min(0).nullable().optional(),
  focus_map: z.record(z.string(), z.string()).nullable().optional(),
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
  // M100 T1/T3: additive Spotlight gate — absent on pre-M100 daemons.
  spotlight_indexing: z.boolean().optional(),
  editors: z.array(editorCatalogEntrySchema),
  favorite_editor: z.string(),
  min_working_ms: z.number().int().min(0),
  notify_when_focused: z.boolean(),
  // M92 T3: additive pause flag — absent on pre-M92 daemons.
  paused: z.boolean().optional(),
  // M114 T2 (`docs/milestones/M114.md`): the sound-design knobs the
  // settings window writes — additive optional fields on the effective
  // document. Pre-existing drift repair (this train): the zod mirror had
  // not followed the M114 schema projection.
  sound_default: z.string().nullable().optional(),
  sound_per_kind: z.record(z.string(), z.string()).nullable().optional(),
  sound_rate_limit_ms: z.number().int().min(0).nullable().optional(),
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
  agent: z.string(),
  branch: z.string().nullable().optional(),
  cwd: z.string().nullable().optional(),
  focused: z.boolean().nullable().optional(),
  progress: aspProgressSchema.nullable().optional(),
  repo: z.string().nullable().optional(),
  session_id: z.string(),
  state: aspStateSchema,
  title: z.string().nullable().optional(),
  url: z.string().nullable().optional(),
});

export const aspReportResultSchema = z.object({
  session_id: z.string(),
  accepted: z.boolean(),
  expires_in_ms: z.number().int().min(0),
});


// ---------------------------------------------------------------------------
// M132 artifact document (M131 schema; mirrored from
// `crates/braid-model/src/artifact.rs`). Re-anchored after the Dec-16
// schema regeneration (689cddc1) extended the projection without these.
// ---------------------------------------------------------------------------
export const artifactKindSchema = z.enum([
  "archive",
  "patch",
  "file",
  "code_block",
  "context_pack",
]);

export const artifactStateSchema = z.enum([
  "received",
  "inspected",
  "applied",
  "discarded",
]);

export const artifactOriginSchema = z.enum([
  "adapter",
  "drop_inbox",
  "asp",
  "cli_ingest",
]);

export const safetyVerdictSchema = z.enum([
  "pending",
  "clean",
  "suspicious",
  "blocked",
]);

export const artifactLocationSchema = z.object({
  repo: z.string().nullable().optional(),
  worktree: z.string().nullable().optional(),
});

export const artifactSourceSchema = z.object({
  platform: z.string().optional(),
  session: z.string().nullable().optional(),
  url: z.string().nullable().optional(),
});

export const provenanceSchema = z.object({
  captured_at_ms: z.number().int().min(0).optional(),
  origin: artifactOriginSchema.optional(),
  detail: z.string().nullable().optional(),
});

export const safetyReportSchema = z.object({
  notes: z.string().optional(),
  verdict: safetyVerdictSchema.optional(),
});

export const artifactSchema = z.object({
  id: z.string(),
  kind: artifactKindSchema,
  sha256: z.string(),
  size: z.number().int().min(0),
  name: z.string(),
  source: artifactSourceSchema,
  location: artifactLocationSchema,
  created_at_ms: z.number().int().min(0),
  state: artifactStateSchema,
  safety_report: safetyReportSchema,
  provenance: provenanceSchema,
});

// M159 review queue (mirrored from `crates/braid-model/src/review_queue.rs`).
export const ciSignalSchema = z.enum(["failing", "passing", "unknown"]);
export const queueDecisionSchema = z.enum(["apply", "discard", "run_tests"]);
export const timeboxStateSchema = z.enum(["on_track", "near_limit", "over_budget"]);
export const safetyVerdictQueueSchema = z.enum(["pending", "clean", "suspicious", "blocked"]);
export const reviewQueueItemSchema = z.object({
  artifact_id: z.string(),
  name: z.string(),
  kind: artifactKindSchema,
  state: artifactStateSchema,
  repo: z.string().nullable().optional(),
  branch: z.string().nullable().optional(),
  review_status: z.string().nullable().optional(),
  safety_verdict: safetyVerdictQueueSchema,
  created_at_ms: z.number().int().min(0),
  focused: z.boolean(),
  ci: ciSignalSchema,
});
export const queueCountsSchema = z.object({
  queued: z.number().int().min(0),
  focused: z.number().int().min(0),
  failing: z.number().int().min(0),
});
export const queueListResultSchema = z.object({
  items: z.array(reviewQueueItemSchema),
  counts: queueCountsSchema,
});
export const queueReviewSummarySchema = z.object({
  status: z.string(),
  summary: z.string(),
  first_failure: z.string().nullable().optional(),
  duration_ms: z.number().int().min(0),
  reviewed_ms: z.number().int().min(0),
});
export const queueDiffStatsSchema = z.object({
  files_changed: z.number().int().min(0),
  additions: z.number().int().min(0),
  deletions: z.number().int().min(0),
});
export const queueDiffSummarySchema = z.object({
  stats: queueDiffStatsSchema,
  from_tree: z.string(),
  to_tree: z.string(),
});
export const queueViewResultSchema = z.object({
  item: reviewQueueItemSchema,
  artifact: artifactSchema.nullable().optional(),
  review: queueReviewSummarySchema.nullable().optional(),
  diff: queueDiffSummarySchema.nullable().optional(),
  timebox_budget_ms: z.number().int().min(0),
});
export const queueDecideParamsSchema = z.object({
  ids: z.array(z.string()),
  decision: queueDecisionSchema,
  repo_path: z.string().optional(),
  mode: z.string().optional(),
  dry_run: z.boolean().optional(),
  confirm_sensitive: z.boolean().default(false),
  confirm_pipeline_critical: z.boolean().default(false),
});
export const queueDecisionOutcomeSchema = z.object({
  id: z.string(),
  decision: queueDecisionSchema,
  accepted: z.boolean(),
  detail: z.string().nullable().optional(),
});
export const queueDecideResultSchema = z.object({
  results: z.array(queueDecisionOutcomeSchema),
});
export const queueListParamsSchema = z.object({
  limit: z.number().int().min(0).nullable().optional(),
});
export const queueViewParamsSchema = z.object({
  id: z.string(),
});

// M156 storage view (mirrored from `crates/braid-model/src/storage.rs`).
export const pendingCleanupSchema = z.object({
  token: z.string(),
  deadline_ms: z.number().int().min(0),
  staged_blobs: z.number().int().min(0),
  discarded_artifacts: z.number().int().min(0),
  reclaimed_bytes: z.number().int().min(0),
});

export const storageCategorySchema = z.enum([
  "artifacts",
  "worktrees",
  "logs",
  "caches",
  "database",
]);

export const cleanupReasonSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("retention_age"), keep_days: z.number().int().min(0) }),
  z.object({ kind: z.literal("quota"), max_bytes: z.number().int().min(0) }),
  z.object({ kind: z.literal("orphaned_blob") }),
  z.object({ kind: z.literal("log_cap"), max_bytes: z.number().int().min(0) }),
  z.object({ kind: z.literal("cache_eviction"), max_bytes: z.number().int().min(0) }),
]);

export const cleanupItemSchema = z.object({
  category: storageCategorySchema,
  target: z.string(),
  name: z.string(),
  bytes: z.number().int().min(0),
  reason: cleanupReasonSchema,
  consent_required: z.boolean(),
  reversible: z.boolean(),
});

export const cleanupPlanSchema = z.object({
  items: z.array(cleanupItemSchema),
  reclaimable_bytes: z.number().int().min(0),
  consent_required_bytes: z.number().int().min(0),
});

export const storageCleanupPreviewParamsSchema = z.object({});
export const storageCleanupPreviewResultSchema = z.object({
  plan: cleanupPlanSchema,
});
export const storageCleanupApplyParamsSchema = z.object({
  consent: z.boolean().default(false),
});
export const storageCleanupApplyResultSchema = z.object({
  token: z.string(),
  deadline_ms: z.number().int().min(0),
  staged_blobs: z.number().int().min(0),
  discarded_artifacts: z.number().int().min(0),
  reclaimed_bytes: z.number().int().min(0),
  reclaimed_bytes_irreversible: z.number().int().min(0),
});
export const storageExportParamsSchema = z.object({});
export const storageExportResultSchema = z.object({
  path: z.string(),
  artifacts: z.number().int().min(0),
  blobs: z.number().int().min(0),
  bytes: z.number().int().min(0),
});
export const storageUndoParamsSchema = z.object({
  token: z.string(),
});
export const storageUndoResultSchema = z.object({
  restored_blobs: z.number().int().min(0),
  restored_artifacts: z.number().int().min(0),
});
export const storageUsageParamsSchema = z.object({
  limit: z.number().int().min(0).nullable().optional(),
});
export const artifactFactSchema = z.object({
  id: z.string(),
  name: z.string(),
  sha256: z.string(),
  size: z.number().int().min(0),
  age_ms: z.number().int().min(0),
  state: z.string(),
  referenced_by_active_session: z.boolean(),
});
export const categoryUsageSchema = z.object({
  category: storageCategorySchema,
  bytes: z.number().int().min(0),
  items: z.number().int().min(0),
  newest_age_ms: z.number().int().min(0).nullable().optional(),
  oldest_age_ms: z.number().int().min(0).nullable().optional(),
});
export const orphanBlobSchema = z.object({
  sha256: z.string(),
  size: z.number().int().min(0),
  age_ms: z.number().int().min(0),
});
export const usageSnapshotSchema = z.object({
  now_ms: z.number().int().min(0),
  categories: z.array(categoryUsageSchema),
  artifacts: z.array(artifactFactSchema),
  orphan_blobs: z.array(orphanBlobSchema),
});
export const storagePolicySchema = z.object({
  artifacts_keep_days: z.number().int().min(0),
  artifacts_max_total_bytes: z.number().int().min(0),
  artifacts_applied_only: z.boolean(),
  logs_max_total_bytes: z.number().int().min(0),
  cache_cap_bytes: z.number().int().min(0),
});
export const storageUsageResultSchema = z.object({
  snapshot: usageSnapshotSchema,
  policy: storagePolicySchema,
  undo_window_ms: z.number().int().min(0),
  pending: z.array(pendingCleanupSchema),
});
export const storageWipeParamsSchema = z.object({
  confirm: z.boolean(),
});
export const wipedCategorySchema = z.object({
  category: z.string(),
  items: z.number().int().min(0),
  bytes: z.number().int().min(0),
});
export const storageWipeResultSchema = z.object({
  categories: z.array(wipedCategorySchema),
  reclaimed_bytes: z.number().int().min(0),
});

export const artifactDiscardParamsSchema = z.object({
  id: z.string(),
});

export const artifactDiscardResultSchema = z.object({
  discarded: z.boolean(),
});

export const artifactGetParamsSchema = z.object({
  id: z.string(),
});

export const artifactGetResultSchema = z.object({
  artifact: artifactSchema.nullable().optional(),
});

export const artifactListParamsSchema = z.object({
  limit: z.number().int().min(0).nullable().optional(),
});

export const artifactListResultSchema = z.object({
  artifacts: z.array(artifactSchema),
});

export const artifactPreviewParamsSchema = z.object({
  id: z.string(),
});

export const artifactPreviewEntrySchema = z.object({
  name: z.string(),
  size: z.number().int().min(0),
  is_dir: z.boolean(),
});

export const artifactPreviewResultSchema = z.object({
  artifact_id: z.string(),
  preview_kind: z.string(),
  entries: z.array(artifactPreviewEntrySchema).optional(),
  total_entries: z.number().int().min(0).optional(),
  entries_truncated: z.boolean().optional(),
  text: z.string().nullable().optional(),
  text_truncated: z.boolean().optional(),
});

export const artifactPathParamsSchema = z.object({
  id: z.string(),
});

export const artifactPathResultSchema = z.object({
  path: z.string().nullable().optional(),
});

export const artifactOpenParamsSchema = z.object({
  id: z.string(),
});

export const artifactOpenResultSchema = z.object({
  path: z.string(),
});

export const artifactRevealParamsSchema = z.object({
  id: z.string(),
});

export const artifactRevealResultSchema = z.object({
  path: z.string(),
});

export const artifactExportParamsSchema = z.object({
  id: z.string(),
});

export const artifactExportResultSchema = z.object({
  path: z.string(),
});

// ---------------------------------------------------------------------------
// Pre-existing drift repair (this train): seven schema types the M111/M117
// and snooze trains projected without their zod validators — the M6 drift
// gate ("every schema type has a registered validator") caught them.
// ---------------------------------------------------------------------------
export const focusStateViewSchema = z.object({
  mode: z.string(),
  preset: z.string(),
});

export const notificationsFocusParamsSchema = z.object({
  active: z.boolean(),
  mode: z.string(),
});

export const notificationsFocusResultSchema = z.object({
  active: z.boolean(),
  enabled_policies: z.number().int().min(0),
  mode: z.string(),
  preset: z.string().nullable().optional(),
  quiet: z.boolean(),
});

export const notifySubscribeParamsSchema = z.object({});

export const notifySubscribeResultSchema = z.object({
  event: z.string(),
  inbox_event: z.string().optional(),
  subscribed: z.boolean(),
  withdraw_event: z.string().optional(),
});

export const snoozePresetSchema = z.enum(['ten_minutes', 'one_hour', 'tomorrow']);

export const snoozeParamsSchema = z.object({
  preset: snoozePresetSchema,
  repo_name: z.string(),
});

export const snoozeResultSchema = z.object({
  snoozed_until_ms: z.number().int().min(0),
});

// ---------------------------------------------------------------------------
// M182 CI-failure loop (mirrored from `crates/braid-proto/src/v2_ci_loop.rs`).
// ---------------------------------------------------------------------------
export const ciLoopBindParamsSchema = z.object({
  branch: z.string(),
  session_id: z.string(),
  browser: z.string().optional(),
  profile_id: z.string().optional(),
  tab_id: z.number().int().optional(),
  window_id: z.number().int().optional(),
});

export const ciLoopConfirmParamsSchema = z.object({
  branch: z.string(),
});

export const ciLoopConfirmResultSchema = z.object({
  delivered: z.boolean(),
  branch: z.string(),
  session_id: z.string(),
  attempt: z.number().int().min(0),
  note: z.string().optional(),
});

export const ciLoopResumeParamsSchema = z.object({
  branch: z.string(),
});

export const ciLoopStatusParamsSchema = z.object({
  branch: z.string(),
});

export const ciLoopStatusResultSchema = z.object({
  branch: z.string(),
  decision: z.string(),
  attempts: z.number().int().min(0),
  cooldown_remaining_ms: z.number().int().min(0),
  proposed: z.boolean(),
  session_id: z.string(),
  preview: z.string(),
});

export const ciLoopStopParamsSchema = z.object({
  branch: z.string(),
});

// ---------------------------------------------------------------------------
// M184 shell hook report (mirrored from `crates/braid-proto/src/v2_shell.rs`).
// ---------------------------------------------------------------------------
export const shellReportParamsSchema = z.object({
  phase: z.string(),
  branch: z.string().optional(),
  cwd: z.string().optional(),
  duration_ms: z.number().int().min(0).optional(),
  exit_status: z.number().int().optional(),
  terminal_focused: z.boolean().optional(),
});

export const shellReportResultSchema = z.object({
  notified: z.boolean(),
});

// ---------------------------------------------------------------------------
// M48 zip-fetch (mirrored from the `artifact.zip_fetch` projection).
// ---------------------------------------------------------------------------
export const zipFetchDeclineSchema = z.enum([
  "consent_disabled",
  "unknown_platform",
  "host_not_allowed",
  "already_fetched",
]);

export const zipFetchParamsSchema = z.object({
  url: z.string(),
  platform_id: z.string(),
  artifact_id: z.string().optional(),
  conversation_id: z.string().optional(),
  profile_id: z.string().optional(),
});

export const zipFetchReceiptSchema = z.object({
  path: z.string(),
  sha256: z.string(),
  bytes: z.number().int().min(0),
  already_present: z.boolean(),
});

export const zipFetchResultSchema = z.object({
  accepted: z.boolean(),
  declined: zipFetchDeclineSchema.nullable().optional(),
  receipt: zipFetchReceiptSchema.nullable().optional(),
});

// ---------------------------------------------------------------------------
// M6 A1 drift repair (regenerated alongside the M104 delivery): the Dec-23
// schema regeneration (18237898) projected the M198 config-describe,
// M97 permissions, M105 shortcuts, M95 session-timeline, M68 worktree,
// M53 terminal-catalog, M35 catalog and M131 artifact-apply types without
// registering their zod mirrors — these close that gap.
// ---------------------------------------------------------------------------

export const agentCatalogEntrySchema = z.object({
  adapter: z.string().nullable().optional(),
  id: z.string(),
  label: z.string(),
  raycast_only: z.boolean(),
});

export const artifactApplyParamsSchema = z.object({
  confirm_pipeline_critical: z.boolean().optional(),
  confirm_sensitive: z.boolean().optional(),
  dry_run: z.boolean().optional(),
  id: z.string(),
  mode: z.string().optional(),
  repo_path: z.string(),
});

export const artifactApplyPlanEntrySchema = z.object({
  path: z.string(),
});

export const artifactApplyResultSchema = z.object({
  applied: z.boolean(),
  base_sha: z.string().nullable().optional(),
  branch: z.string().nullable().optional(),
  diff_stat: z.string().nullable().optional(),
  head_sha: z.string().nullable().optional(),
  plan: z.array(artifactApplyPlanEntrySchema).optional(),
  worktree_path: z.string().nullable().optional(),
});

export const browserCatalogEntrySchema = z.object({
  id: z.string(),
  installed: z.boolean(),
  label: z.string(),
});

export const configDescribeParamsSchema = z.object({
});

export const configSectionLayerSchema = z.enum(["default", "system", "user", "runtime"]);

export const configSectionProvenanceSchema = z.object({
  layer: configSectionLayerSchema,
  section: z.string(),
  // Required on the wire but unconstrained (`serde_json::Value`): `z.unknown()`
  // alone parses `undefined`, which the M6 optionality probe reads as
  // optional — the refine keeps the required semantics.
  value: z.unknown().refine((v) => v !== undefined, "required"),
});

export const configDescribeResultSchema = z.object({
  live: configGetResultSchema,
  problems: z.array(z.string()),
  schema_version: z.number().int().min(0),
  sections: z.array(configSectionProvenanceSchema),
  system_path: z.string().nullable().optional(),
  user_path: z.string().nullable().optional(),
});

export const configExportParamsSchema = z.object({
});

export const configExportResultSchema = z.object({
  document: z.string(),
});

export const configImportParamsSchema = z.object({
  document: z.string(),
});

export const configImportResultSchema = z.object({
  changed: z.array(z.string()),
});

export const configResetParamsSchema = z.object({
  sections: z.array(z.string()).optional(),
});

export const configResetResultSchema = z.object({
  changed: z.array(z.string()),
});

export const configRootOptionsSetParamsSchema = z.object({
  depth: z.number().int().min(0).nullable().optional(),
  ignore: z.array(z.string()).optional(),
  root: z.string(),
});

export const configRootOptionsSetResultSchema = z.object({
  changed: z.array(z.string()),
});

export const policyPreviewEntrySchema = z.object({
  actions: z.array(z.string()),
  digest: z.boolean(),
  enabled: z.boolean(),
  escalates: z.boolean(),
  focused_hold: z.boolean(),
  id: z.string(),
  kinds: z.array(z.string()).optional(),
  rate_limited: z.boolean(),
  scope: z.string(),
});

export const notificationPoliciesResultSchema = z.object({
  paused: z.boolean(),
  policies: z.array(policyPreviewEntrySchema),
  // M117 A1: the live Focus overlay's view rides the additive field
  // (INV-15). Pre-existing drift repair (this train).
  active_focus: focusStateViewSchema.nullable().optional(),
});

export const packBuildParamsSchema = z.object({
  max_tokens: z.number().int().min(0).nullable().optional(),
  repo_path: z.string(),
});

export const packBuildResultSchema = z.object({
  content: z.string(),
  excluded_count: z.number().int().min(0),
  file_count: z.number().int().min(0),
  sha256: z.string(),
});

// M111 T3 (`docs/milestones/M111.md`): the notification-authorization row
// joins the permissions center catalogue.
export const permissionKindSchema = z.enum([
  "accessibility",
  "screen_recording",
  "notifications",
]);

export const permissionStateSchema = z.enum(["granted", "denied", "unknown"]);

export const permissionEntrySchema = z.object({
  deep_link: z.string(),
  degrades: z.array(z.string()),
  guidance_key: z.string(),
  kind: permissionKindSchema,
  stale: z.boolean(),
  state: permissionStateSchema,
  why: z.string(),
});

export const permissionsDescribeParamsSchema = z.object({
});

export const permissionsDescribeResultSchema = z.object({
  checked_at_ms: z.number().int().min(0),
  permissions: z.array(permissionEntrySchema),
});

export const terminalCatalogEntrySchema = z.object({
  focus_driver: z.string().nullable().optional(),
  id: z.string(),
  installed: z.boolean(),
  kind: z.string(),
  label: z.string(),
});

export const platformCatalogueResultSchema = z.object({
  agents: z.array(agentCatalogEntrySchema),
  browsers: z.array(browserCatalogEntrySchema),
  terminals: z.array(terminalCatalogEntrySchema),
});

export const repoEntrySchema = z.object({
  name: z.string(),
  path: z.string(),
  pinned: z.boolean(),
});

export const repoListResultSchema = z.object({
  repos: z.array(repoEntrySchema),
});

export const sessionTimelineParamsSchema = z.object({
  id: z.string(),
  limit: z.number().int().min(0).nullable().optional(),
});

export const timelineTurnDtoSchema = z.object({
  at_ms: z.number().int().min(0),
  duration_ms: z.number().int().min(0).nullable().optional(),
  status: z.string(),
  turn_id: z.string(),
});

export const sessionTimelineResultSchema = z.object({
  open_turn: timelineTurnDtoSchema.nullable().optional(),
  ring_cap: z.number().int().min(0),
  turns: z.array(timelineTurnDtoSchema).optional(),
});

export const shortcutsActionEntrySchema = z.object({
  help: z.string(),
  id: z.string(),
  label_key: z.string(),
  raycast_hint: z.string(),
});

export const shortcutsBindingSchema = z.object({
  accelerator: z.string(),
  action: z.string(),
});

export const shortcutsDescribeParamsSchema = z.object({
});

export const shortcutsDescribeResultSchema = z.object({
  actions: z.array(shortcutsActionEntrySchema),
  bindings: z.array(shortcutsBindingSchema),
  problems: z.array(z.string()),
});

export const shortcutsSetParamsSchema = z.object({
  accelerator: z.string().nullable().optional(),
  action: z.string(),
});

export const shortcutsSetResultSchema = z.object({
  binding: z.string().nullable().optional(),
});

export const worktreeCreateParamsSchema = z.object({
  branch: z.string(),
  parent_dir: z.string().nullable().optional(),
  repo_path: z.string(),
});

export const worktreeEntrySchema = z.object({
  branch: z.string(),
  detached: z.boolean(),
  head_sha: z.string(),
  is_main: z.boolean(),
  name: z.string(),
  path: z.string(),
  prunable: z.boolean(),
});

export const worktreeCreateResultSchema = z.object({
  worktree: worktreeEntrySchema,
});


// M152 (`docs/milestones/M152.md`): the session-notes family validators —
// the mirror of the M152 schema projection (the drift gate pins this set
// to `Object.keys(schema.types)`).

export const noteLinkKindSchema = z.enum(["commit", "pull_request"]);

export const bookmarkKindSchema = z.enum(["conversation_url", "turn_marker"]);

const noteLinkSchema = z.object({
  kind: noteLinkKindSchema,
  sha: z.string().nullish(),
  repo: z.string().nullish(),
  number: z.number().int().nullish(),
});

export const sessionNoteSchema = z.object({
  id: z.string(),
  session_id: z.string().nullish(),
  repo: z.string().nullish(),
  body: z.string(),
  links: z.array(noteLinkSchema),
  created_ms: z.number().int(),
  updated_ms: z.number().int(),
});

export const sessionBookmarkSchema = z.object({
  id: z.string(),
  session_id: z.string(),
  kind: bookmarkKindSchema,
  target: z.string(),
  label: z.string().nullish(),
  created_ms: z.number().int(),
  updated_ms: z.number().int(),
});

export const noteListParamsSchema = z.object({
  session_id: z.string().nullish(),
  repo: z.string().nullish(),
  limit: z.number().int().nullish(),
});

export const noteListResultSchema = z.object({
  notes: z.array(sessionNoteSchema),
  bookmarks: z.array(sessionBookmarkSchema),
});

export const notePutParamsSchema = z.object({
  id: z.string().nullish(),
  session_id: z.string().nullish(),
  repo: z.string().nullish(),
  body: z.string(),
});

export const notePutResultSchema = z.object({
  note: sessionNoteSchema,
  created: z.boolean(),
});

export const noteDeleteParamsSchema = z.object({
  id: z.string(),
});

export const noteDeleteResultSchema = z.object({
  deleted: z.boolean(),
});

export const noteSearchParamsSchema = z.object({
  query: z.string(),
  limit: z.number().int().nullish(),
});

export const noteSearchResultSchema = z.object({
  notes: z.array(sessionNoteSchema),
});

export const noteExportParamsSchema = z.object({
  session_id: z.string(),
});

export const noteExportResultSchema = z.object({
  path: z.string(),
});

export const bookmarkPutParamsSchema = z.object({
  session_id: z.string(),
  kind: z.enum(["conversation_url", "turn_marker"]),
  target: z.string(),
  label: z.string().nullish(),
});

export const bookmarkPutResultSchema = z.object({
  bookmark: sessionBookmarkSchema,
  created: z.boolean(),
});

export const bookmarkDeleteParamsSchema = z.object({
  id: z.string(),
});

export const bookmarkDeleteResultSchema = z.object({
  deleted: z.boolean(),
});

export const VALIDATORS = {
  // M152 (`docs/milestones/M152.md`): the session-notes family.
  NoteListParams: noteListParamsSchema,
  NoteListResult: noteListResultSchema,
  NotePutParams: notePutParamsSchema,
  NotePutResult: notePutResultSchema,
  NoteDeleteParams: noteDeleteParamsSchema,
  NoteDeleteResult: noteDeleteResultSchema,
  NoteSearchParams: noteSearchParamsSchema,
  NoteSearchResult: noteSearchResultSchema,
  NoteExportParams: noteExportParamsSchema,
  NoteExportResult: noteExportResultSchema,
  BookmarkPutParams: bookmarkPutParamsSchema,
  BookmarkPutResult: bookmarkPutResultSchema,
  BookmarkDeleteParams: bookmarkDeleteParamsSchema,
  BookmarkDeleteResult: bookmarkDeleteResultSchema,
AgentCatalogEntry: agentCatalogEntrySchema,
  ArtifactApplyParams: artifactApplyParamsSchema,
  ArtifactApplyPlanEntry: artifactApplyPlanEntrySchema,
  ArtifactApplyResult: artifactApplyResultSchema,
  BrowserCatalogEntry: browserCatalogEntrySchema,
  ConfigDescribeParams: configDescribeParamsSchema,
  ConfigDescribeResult: configDescribeResultSchema,
  ConfigExportParams: configExportParamsSchema,
  ConfigExportResult: configExportResultSchema,
  ConfigImportParams: configImportParamsSchema,
  ConfigImportResult: configImportResultSchema,
  ConfigResetParams: configResetParamsSchema,
  ConfigResetResult: configResetResultSchema,
  ConfigRootOptionsSetParams: configRootOptionsSetParamsSchema,
  ConfigRootOptionsSetResult: configRootOptionsSetResultSchema,
  ConfigSectionLayer: configSectionLayerSchema,
  ConfigSectionProvenance: configSectionProvenanceSchema,
  NotificationPoliciesResult: notificationPoliciesResultSchema,
  PackBuildParams: packBuildParamsSchema,
  PackBuildResult: packBuildResultSchema,
  PermissionEntry: permissionEntrySchema,
  PermissionKind: permissionKindSchema,
  PermissionState: permissionStateSchema,
  PermissionsDescribeParams: permissionsDescribeParamsSchema,
  PermissionsDescribeResult: permissionsDescribeResultSchema,
  PlatformCatalogueResult: platformCatalogueResultSchema,
  PolicyPreviewEntry: policyPreviewEntrySchema,
  RepoEntry: repoEntrySchema,
  RepoListResult: repoListResultSchema,
  SessionTimelineParams: sessionTimelineParamsSchema,
  SessionTimelineResult: sessionTimelineResultSchema,
  ShortcutsActionEntry: shortcutsActionEntrySchema,
  ShortcutsBinding: shortcutsBindingSchema,
  ShortcutsDescribeParams: shortcutsDescribeParamsSchema,
  ShortcutsDescribeResult: shortcutsDescribeResultSchema,
  ShortcutsSetParams: shortcutsSetParamsSchema,
  ShortcutsSetResult: shortcutsSetResultSchema,
  TerminalCatalogEntry: terminalCatalogEntrySchema,
  TimelineTurnDto: timelineTurnDtoSchema,
  WorktreeCreateParams: worktreeCreateParamsSchema,
  WorktreeCreateResult: worktreeCreateResultSchema,
  WorktreeEntry: worktreeEntrySchema,
  Envelope: envelopeSchema,
  EnvelopeKind: envelopeKindSchema,
  ProtocolError: protocolErrorSchema,
  ClientRole: clientRoleSchema,
  SessionOpenParams: sessionOpenParamsSchema,
  SessionCapabilities: sessionCapabilitiesSchema,
  // M23 T1: the verdict types join the drift-checked registry.
  CompatibilityStatus: compatibilityStatusSchema,
  CompatibilityVerdict: compatibilityVerdictSchema,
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
  LearningAliasRemoveParams: learningAliasRemoveParamsSchema,
  LearningAliasRemoveResult: learningAliasRemoveResultSchema,
  LearningCorrectParams: learningCorrectParamsSchema,
  LearningCorrectResult: learningCorrectResultSchema,
  LearningExportResult: learningExportResultSchema,
  LearningImportParams: learningImportParamsSchema,
  LearningImportResult: learningImportResultSchema,
  LearningListResult: learningListResultSchema,
  LearningResetResult: learningResetResultSchema,
  LearningUnpinParams: learningUnpinParamsSchema,
  LearningUnpinResult: learningUnpinResultSchema,
  ProjectListResult: projectListResultSchema,
  ProjectMuteParams: projectMuteParamsSchema,
  ProjectMuteResult: projectMuteResultSchema,
  ProjectRemoveParams: projectRemoveParamsSchema,
  ProjectRemoveResult: projectRemoveResultSchema,
  ProjectSetParams: projectSetParamsSchema,
  ProjectSuggestResult: projectSuggestResultSchema,
  ReceiptsSeenParams: receiptsSeenParamsSchema,
  ReceiptsSeenResult: receiptsSeenResultSchema,
  SessionArchiveParams: sessionArchiveParamsSchema,
  SessionArchiveResult: sessionArchiveResultSchema,
  SessionGetParams: sessionGetParamsSchema,
  SessionGetResult: sessionGetResultSchema,
  SessionListParams: sessionListParamsSchema,
  SessionListResult: sessionListResultSchema,
  SessionSummary: sessionSummarySchema,
  ArtifactDiscardParams: artifactDiscardParamsSchema,
  ArtifactDiscardResult: artifactDiscardResultSchema,
  ArtifactGetParams: artifactGetParamsSchema,
  ArtifactGetResult: artifactGetResultSchema,
  ArtifactListParams: artifactListParamsSchema,
  ArtifactListResult: artifactListResultSchema,
  ArtifactPreviewEntry: artifactPreviewEntrySchema,
  ArtifactPreviewParams: artifactPreviewParamsSchema,
  ArtifactPreviewResult: artifactPreviewResultSchema,
  ArtifactPathParams: artifactPathParamsSchema,
  ArtifactPathResult: artifactPathResultSchema,
  ArtifactOpenParams: artifactOpenParamsSchema,
  ArtifactOpenResult: artifactOpenResultSchema,
  ArtifactRevealParams: artifactRevealParamsSchema,
  ArtifactRevealResult: artifactRevealResultSchema,
  ArtifactExportParams: artifactExportParamsSchema,
  ArtifactExportResult: artifactExportResultSchema,
  FocusStateView: focusStateViewSchema,
  NotificationsFocusParams: notificationsFocusParamsSchema,
  NotificationsFocusResult: notificationsFocusResultSchema,
  NotifySubscribeParams: notifySubscribeParamsSchema,
  NotifySubscribeResult: notifySubscribeResultSchema,
  SnoozeParams: snoozeParamsSchema,
  SnoozeResult: snoozeResultSchema,
  CiLoopBindParams: ciLoopBindParamsSchema,
  CiLoopConfirmParams: ciLoopConfirmParamsSchema,
  CiLoopConfirmResult: ciLoopConfirmResultSchema,
  CiLoopResumeParams: ciLoopResumeParamsSchema,
  CiLoopStatusParams: ciLoopStatusParamsSchema,
  CiLoopStatusResult: ciLoopStatusResultSchema,
  CiLoopStopParams: ciLoopStopParamsSchema,
  ShellReportParams: shellReportParamsSchema,
  ShellReportResult: shellReportResultSchema,
  ZipFetchDecline: zipFetchDeclineSchema,
  ZipFetchParams: zipFetchParamsSchema,
  ZipFetchReceipt: zipFetchReceiptSchema,
  ZipFetchResult: zipFetchResultSchema,
  CiSignal: ciSignalSchema,
  PendingCleanup: pendingCleanupSchema,
  QueueCounts: queueCountsSchema,
  QueueDecideParams: queueDecideParamsSchema,
  QueueDecideResult: queueDecideResultSchema,
  QueueDecision: queueDecisionSchema,
  QueueDecisionOutcome: queueDecisionOutcomeSchema,
  QueueDiffStats: queueDiffStatsSchema,
  QueueDiffSummary: queueDiffSummarySchema,
  QueueListParams: queueListParamsSchema,
  QueueListResult: queueListResultSchema,
  QueueReviewSummary: queueReviewSummarySchema,
  QueueViewParams: queueViewParamsSchema,
  QueueViewResult: queueViewResultSchema,
  ReviewQueueItem: reviewQueueItemSchema,
  StorageCleanupApplyParams: storageCleanupApplyParamsSchema,
  StorageCleanupApplyResult: storageCleanupApplyResultSchema,
  StorageCleanupPreviewParams: storageCleanupPreviewParamsSchema,
  StorageCleanupPreviewResult: storageCleanupPreviewResultSchema,
  StorageExportParams: storageExportParamsSchema,
  StorageExportResult: storageExportResultSchema,
  StorageUndoParams: storageUndoParamsSchema,
  StorageUndoResult: storageUndoResultSchema,
  StorageUsageParams: storageUsageParamsSchema,
  StorageUsageResult: storageUsageResultSchema,
  StorageWipeParams: storageWipeParamsSchema,
  StorageWipeResult: storageWipeResultSchema,
  TimeboxState: timeboxStateSchema,
  WipedCategory: wipedCategorySchema,
} as const;
