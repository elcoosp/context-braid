/**
 * Public API of `@context-braid/adapters` (M33): the adapter.json v1 types,
 * the structural validator, the semantic linter, the condition-expression
 * helpers and the bundled prototype adapters.
 */
export type {
  AdapterCapability,
  AdapterConversation,
  AdapterHealth,
  AdapterHealthCheck,
  AdapterHook,
  AdapterI18n,
  AdapterManifest,
  AdapterPermissions,
  AdapterPrivateApi,
  AdapterPrivateApiEndpoint,
  AdapterSignal,
  AdapterStatus,
  AdapterTask,
  AdapterTaskExtraction,
  AdapterTaskPhase,
  AdapterTaskPhaseSignal,
  AdapterTaskPrLink,
  AdapterTaskProgress,
  AdapterTaskTitleMarker,
  AdapterTurnAnchors,
  AdapterUrlRule,
  Condition,
  LintFinding,
  ValidationIssue,
} from './types.ts';
export {
  MAX_CONDITION_DEPTH,
  MAX_CONDITION_NODES,
  MAX_PATTERN_LENGTH,
  MAX_SELECTOR_LENGTH,
  conditionDepth,
  countConditionNodes,
  tooBroadSelectors,
  validateCondition,
} from './expression.ts';
export { validateAdapter } from './validate.ts';
export { lintAdapter } from './lint.ts';
export { captureIdempotencyKey, normalizeCaptureJobs } from './capture.ts';
export type { CaptureObservation, NormalizedCaptureJob } from './capture.ts';
export type {
  AdapterArtifactSource,
  AdapterArtifactSourceKind,
  AdapterArtifacts,
} from './types.ts';
export type {
  AdapterLastResponseCapability,
} from './types.ts';
export {
  buildAdapterHealthReport,
  sanitizeAdapterHealthReport,
  MAX_REPORT_FAILED_CHECKS,
} from './health-report.ts';
export type {
  AdapterHealthReport,
  AdapterHealthReportBundle,
  AdapterHealthReportDraft,
  AdapterHealthReportInput,
  AdapterHealthReportState,
} from './health-report.ts';
export { ADAPTER_IDS, loadBundledAdapter, loadBundledAdapters } from './bundled.ts';
