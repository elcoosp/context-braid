/**
 * M36 (`docs/milestones/M36.md`): the extractor is now a compatibility
 * barrel. The vendor-specific behaviors this file used to hard-code for the
 * five founding platforms — the private prompt class, the generic-title
 * list, the sandbox-domain download-route branches, the search-page denial
 * and the generation-request endpoint substrings — were ported into adapter
 * data (`packages/adapters`) and the adapter-driven pipeline in
 * `adapter_extraction.ts` (T4: "delete legacy selector code once parity
 * tests pass"; A2: no vendor-specific string remains in the background
 * worker). The generic page-state pipeline keeps its M26 contract here.
 */
export type {
  AgentStatus,
  AdapterTickEnvironment,
  ExtractionRules,
  ZipDownloadTarget,
  ZipGateOptions,
} from './adapter_extraction.ts';
export {
  DEFAULT_RULES,
  MAX_SNIPPET_LEN,
  collectFastSnippet,
  evalCondition,
  extractLiveAgentStep,
  extractPageState,
  findZipDownloadTargets,
  hasInlineRuntimeError,
  isDirectZipDownloadUrl,
  isVisible,
  validateZipDownloadPayload,
} from './adapter_extraction.ts';
export type {
  LastResponseBlock,
  LastResponseCapability,
  LastResponseOutcome,
} from './last_response.ts';
export {
  LAST_RESPONSE_LIMITS,
  extractLastResponse,
  lastResponseCapabilityOf,
  normalizePathHint,
} from './last_response.ts';
