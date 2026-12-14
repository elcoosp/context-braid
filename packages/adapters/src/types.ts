/**
 * Type definitions for `adapter.json` v1 (`docs/milestones/M33.md` T1): the
 * declarative description of how to recognise an AI-agent web product and
 * read its state. Adapters are pure data (decision D-07, INV-11) — the only
 * extension point is the restricted condition expression in `./expression`.
 */

/** Agent status values, mirroring the extension's `AgentStatus` union. */
export type AdapterStatus = 'idle' | 'working' | 'needs_attention' | 'completed';

/** Capabilities an adapter declares. */
export type AdapterCapability =
  | 'dom-state'
  | 'zip-download'
  | 'network-signals'
  | 'conversation-id'
  | 'streaming'
  | 'long-running-task'
  | 'composer'
  // M148 T1 (`docs/milestones/M148.md`): the last-response extraction
  // surface — sanitized `{kind, language, path_hint, text}` blocks, read
  // only on explicit user action.
  | 'last_response';

/**
 * The composer-delivery surface (M146 T1, `docs/milestones/M146.md`):
 * adapter-declared selectors that locate the input the delivery engine
 * inserts a context pack or prompt into, plus the optional file
 * attachment target. Everything stays data — the engine interprets it
 * structurally and never auto-submits (A2: nothing is sent without the
 * user pressing send).
 */
export interface AdapterComposerCapability {
  /**
   * Selectors locating the composer input (textarea/input); the first
   * match wins. `null` resolution ⇒ the platform degrades to the
   * clipboard fallback (A3).
   */
  input: string[];
  /**
   * Selectors locating the file input / drop zone for artifact
   * attachments where the platform supports it; absent ⇒ text-only
   * delivery.
   */
  fileInput?: string[];
}

/**
 * The last-response extraction surface (M148 T1,
 * `docs/milestones/M148.md`): adapter-declared selectors that locate the
 * last assistant message and the code/command blocks inside it. The
 * engine returns sanitized blocks `{kind, language, path_hint, text}`
 * (T1) — commands are marked separately and never executed (T2), path
 * hints are normalized before they leave the page (T2), and extraction
 * runs only when the user invokes it (A2).
 */
export interface AdapterLastResponseCapability {
  /**
   * Selectors locating assistant message containers; the LAST match
   * wins (the most recent turn), so an older message never wins over a
   * newer one regardless of selector order.
   */
  messages: string[];
  /**
   * Selectors locating code/command blocks inside the message; the
   * blocks are reported in document order (T2 block ordering).
   */
  codeBlocks: string[];
  /**
   * Language tokens (lower-case, e.g. `bash`, `sh`, `powershell`) that
   * mark a block as a command — the downstream apply command refuses to
   * execute them (T2: commands are data, never actions).
   */
  commandLanguages?: string[];
}

/** One URL rule: a Chrome match pattern plus optional path regex rules. */
export interface AdapterUrlRule {
  /** Chrome match pattern, https-only (`https://*.z.ai/*`). */
  match: string;
  /** Additional path regexes that narrow the rule (e.g. `^/c/[^/?#]+`). */
  pathRules?: string[];
}

/**
 * Restricted condition expression (T2). Combinators and whitelisted atoms
 * only; no code, no eval — the M34 runtime interprets these structurally.
 */
export type Condition =
  | { all: Condition[] }
  | { any: Condition[] }
  | { not: Condition }
  | { dom: { selector: string; state?: 'exists' | 'visible' | 'missing' } }
  | { url: { part?: 'href' | 'host' | 'path'; matches: string } }
  | { title: { contains: string } }
  | { network: { urlContains: string; method?: 'GET' | 'POST' } }
  | { visibility: { state: 'hidden' | 'background' | 'visible' } }
  | { text: { selector: string; contains: string } };

/** One prioritized status signal: `when` holds → the status applies. */
export interface AdapterSignal {
  /** Stable rule id used by health reports and selector-rot output (M37). */
  id: string;
  /** Higher wins when several conditions hold (0..1000). */
  priority: number;
  /** The status this signal maps to; omit for non-status signals. */
  status?: AdapterStatus;
  /** The restricted condition guarding the signal. */
  when: Condition;
}

/** Conversation identity/title extraction (T1). */
export interface AdapterConversation {
  id?:
    | { from: 'url-path'; pattern: string; group?: number }
    | { from: 'dom'; selector: string; attribute?: string };
  title?: { from: 'dom'; selector: string; attribute?: string } | { from: 'title' };
  /** Selectors anchoring the user's own prompt bubble (snippet capture). */
  promptSelectors?: string[];
  /**
   * M36 T1 (`docs/milestones/M36.md`): product titles (or title prefixes)
   * that carry no conversation context — the generic-title set ported from
   * the legacy extractor's hard-coded list into adapter data. Lower-case
   * compared against the document title.
   */
  genericTitles?: string[];
  /** Prefixes treated like `genericTitles` (e.g. `z.ai - advanced`). */
  genericTitlePrefixes?: string[];
  /**
   * M36 T1: the container selector the inline runtime-error heuristic
   * scopes to (the legacy extractor hard-coded the z.ai turn root);
   * defaults to `main` when absent.
   */
  inlineErrorRoot?: string;
}

/** Artifact (ZIP) download rules (T1). */
export interface AdapterArtifacts {
  /** Selector candidates for download links/buttons. */
  downloadSelectors?: string[];
  /** URL rules a candidate must satisfy to be a direct download. */
  urlRules?: { hostSuffix?: string; pathPattern?: string }[];
  /** Hosts a download URL may point at (checked by the verifier). */
  allowedDownloadHosts: string[];
  /** SPA path prefixes that are never direct downloads (audited z.ai behavior). */
  pathDenyPrefixes?: string[];
  /**
   * M132 T1 (`docs/milestones/M132.md`): the declared artifact sources the
   * capture pipeline normalizes into jobs — links, buttons, API endpoints,
   * code blocks with file paths and generated-file lists, all data (INV-11).
   * The legacy `urlRules`/`allowedDownloadHosts` above keep normalizing as
   * api-endpoint sources, byte-compatible with adapters shipped before M132.
   */
  sources?: AdapterArtifactSource[];
  /**
   * M36 T1: the restricted condition under which ZIP completion detection is
   * suppressed entirely (the audited google `/search` behavior — a search
   * results page may link arbitrary archives). Evaluated against the tick
   * environment; pure data (INV-11).
   */
  zipDeniedWhen?: Condition;
}

/** The artifact-source kinds the capture pipeline understands (M132 T1). */
export type AdapterArtifactSourceKind =
  | 'link'
  | 'button'
  | 'api_endpoint'
  | 'code_block'
  | 'generated_files';

/** One adapter-declared artifact source: pure data, never code (INV-11). */
export interface AdapterArtifactSource {
  /** Which capture shape the source describes. */
  kind: AdapterArtifactSourceKind;
  /** CSS selector resolving the source inside the page. */
  selector?: string;
  /** Optional container narrowed before applying `selector`. */
  containerSelector?: string;
  /** Text pattern a container item must match (e.g. the z.ai `· zip` row). */
  itemTextPattern?: string;
  /** Regex a resolved URL must satisfy before it becomes a capture job. */
  urlPattern?: string;
  /** Filename hint captured with the job when known. */
  filenamePattern?: string;
}

/** Health self-checks (T1); the selector-rot canaries (M37) consume these. */
export interface AdapterHealth {
  checks: AdapterHealthCheck[];
}

export interface AdapterHealthCheck {
  id: string;
  selector: string;
  expect?: 'present' | 'missing';
  description?: string;
}

/**
 * Turn-tracking anchors (M40 T1, `docs/milestones/M40.md`): adapter-declared
 * DOM anchors from which the turn tracker derives turn start/stop — the stop
 * button (a turn is streaming), the composer being locked (the turn was
 * accepted) and the last assistant message container (the turn output
 * boundary). All three arrays are optional; an adapter that declares none of
 * them is turn-tracked through its network patterns alone (T2).
 */
export interface AdapterTurnAnchors {
  /** Presence of any selector ⇒ a turn is streaming right now. */
  streaming?: string[];
  /** Presence of any selector ⇒ the composer is locked by the turn. */
  composerLocked?: string[];
  /** The assistant message containers; their count marks turn output. */
  assistantMessage?: string[];
  /**
   * M36 T1: the live progress label inside the streaming indicator
   * (e.g. the z.ai `agent-thinking-label`); its visible text prefixes the
   * working-status snippet. Absent ⇒ no live-step enrichment.
   */
  stepLabel?: string;
}

/**
 * The long-running task lifecycle of a browser coding agent (M43 T1,
 * `docs/milestones/M43.md`): declarative phase signals, task/repo/branch
 * extraction and the PR deep link, plus title markers for the worker-side
 * polling fallback (T4). Everything stays data — the same restricted
 * condition language guards the phases (INV-11).
 */
export type AdapterTaskPhase = 'queued' | 'running' | 'waiting_review' | 'pr_opened' | 'failed';

/** One prioritized task-phase signal: `when` holds → the phase applies. */
export interface AdapterTaskPhaseSignal {
  /** Stable rule id used by reasons and health output. */
  id: string;
  /** The lifecycle phase this signal maps to. */
  phase: AdapterTaskPhase;
  /** Higher wins when several phase conditions hold (0..1000). */
  priority: number;
  /** The restricted condition guarding the phase. */
  when: Condition;
}

/**
 * One string extraction (M43 T2): repo/branch references read from the URL
 * path, a DOM node or the document title. `url-path`/`title` shapes use a
 * regex + capture group; the `dom` shape reads an attribute (or text).
 */
export interface AdapterTaskExtraction {
  from: 'url-path' | 'dom' | 'title';
  /** `url-path`/`title` only: the capture regex. */
  pattern?: string;
  /** `url-path`/`title` only: the capture group (default 1). */
  group?: number;
  /** `dom` only: the selector. */
  selector?: string;
  /** `dom` only: the attribute (default: trimmed text content). */
  attribute?: string;
}

/** The PR deep link (M43 A1): one selector whose attribute (default href)
 * carries the pull-request URL the notification deep-links to. */
export interface AdapterTaskPrLink {
  selector: string;
  attribute?: string;
}

/** The progress line (M43 T2): one selector whose text is the task progress. */
export interface AdapterTaskProgress {
  selector: string;
}

/** One polling marker (M43 T4): a substring of the fetched page's `<title>`
 * that maps to a phase when the tab is discarded and the worker polls. */
export interface AdapterTaskTitleMarker {
  contains: string;
  phase: AdapterTaskPhase;
}

/** The full declarative task surface (M43 T1). */
export interface AdapterTask {
  /** 1..16 prioritized phase signals; the first matching one wins. */
  phases: AdapterTaskPhaseSignal[];
  /** The task/session id extraction, when the URL carries one. */
  taskId?: { from: 'url-path'; pattern: string; group?: number };
  /** The `owner/repo` reference (M43 A2). */
  repo?: AdapterTaskExtraction;
  /** The branch hint (M43 T1). */
  branch?: AdapterTaskExtraction;
  /** The PR deep link (M43 A1/T3). */
  prLink?: AdapterTaskPrLink;
  /** The progress line (M43 T2). */
  progress?: AdapterTaskProgress;
  /** Title markers for the polling fallback (M43 T4), 1..32 entries. */
  poll?: { titleMarkers: AdapterTaskTitleMarker[] };
}

/** Optional host permissions and private-API disclosure (T1). */
export interface AdapterPermissions {
  hostPermissions?: string[];
  privateApi?: AdapterPrivateApi;
}

/**
 * M36 T3 (`docs/milestones/M36.md`): the private-API disclosure gains the
 * concrete endpoint surface the probe touches, so the runtime gate and the
 * doctor both read the same data. `endpoints` are `urlContains` markers —
 * never executable code (INV-11) — and probing stays disabled until the
 * user enables it in the extension options (A3).
 */
export interface AdapterPrivateApi {
  used: boolean;
  justification?: string;
  /** The request surfaces the opt-in probe reads, 1..16 entries. */
  endpoints?: AdapterPrivateApiEndpoint[];
}

/** One declared private-API endpoint marker (M36 T3). */
export interface AdapterPrivateApiEndpoint {
  /** Case-insensitive URL substring the request must contain. */
  urlContains: string;
  /** Optional method narrowing (default: any method). */
  method?: 'GET' | 'POST';
  /**
   * M36 T3: the request path template the opt-in probe builds, with
   * `{conversation_id}` / `{key}` placeholders. Pure data substituted into
   * a same-origin `fetch` — never executed (INV-11).
   */
  template?: string;
  /**
   * M36 T3: the semantic role the runtime consumes (`subagents`,
   * `file-scan`, `file-download`) — the worker looks templates up by role
   * so no endpoint path literal returns to the host code.
   */
  role?: string;
}

/**
 * The signed TypeScript hook escape hatch (T2): a declaration of an
 * out-of-repository module plus the integrity triple the runtime (M34) must
 * verify before loading it. Bundled adapters never need it (A1).
 */
export interface AdapterHook {
  module: string;
  sha256: string;
  reason: string;
}

/** Display-name hints for host UIs (T1). */
export interface AdapterI18n {
  displayName: string;
  displayNameNote?: string;
}

/**
 * M205 T2 (`docs/milestones/M205.md`) — recognition and ownership
 * metadata: who maintains the adapter and since which shipped version.
 * Shape-checked here; the M205 contribution gate requires its presence.
 */
export interface AdapterOwnership {
  /** The maintainer handle (review routing, mirrors CODEOWNERS). */
  maintainer: string;
  /** The shipped version the adapter landed in. */
  since: string;
}

/**
 * M205 T2 — the deprecation policy for abandoned adapters: when it was
 * retired, why, and (optionally) the adapter that replaces it.
 */
export interface AdapterDeprecation {
  /** The shipped version the adapter was retired in. */
  since: string;
  /** Why the adapter is retired (shown in the dashboard). */
  reason: string;
  /** The adapter id that replaces this one. */
  successor?: string;
}

/** The full `adapter.json` v1 manifest. */
export interface AdapterManifest {
  /** Literal `context-braid/adapter` — self-describing data files. */
  format: 'context-braid/adapter';
  /** Literal `1`. */
  formatVersion: 1;
  /** Canonical platform id (`zai`, `qwen`, `google-fr`, …). */
  id: string;
  /** Human-readable product name. */
  name: string;
  /** Where the agent lives (match patterns + path rules). */
  urls: AdapterUrlRule[];
  /** Declared capabilities. */
  capabilities: AdapterCapability[];
  /** Prioritized status signals (T1). */
  signals: AdapterSignal[];
  /** Conversation identity/title extraction (T1). */
  conversation?: AdapterConversation;
  /** Artifact download rules (T1). */
  artifacts: AdapterArtifacts;
  /** Health self-checks (T1). */
  health: AdapterHealth;
  /** Turn-tracking anchors (M40 T1); absent ⇒ network-only turn tracking. */
  turn?: AdapterTurnAnchors;
  /**
   * Composer-delivery selectors (M146 T1); absent ⇒ the platform is not
   * a delivery target (the caller degrades to the clipboard, A3).
   */
  composer?: AdapterComposerCapability;
  /**
   * Last-response extraction selectors (M148 T1); absent ⇒ the platform
   * exposes no structured response surface (the caller reports
   * `no-response` honestly).
   */
  lastResponse?: AdapterLastResponseCapability;
  /** Long-running task surface (M43 T1); absent ⇒ not a coding-agent task. */
  task?: AdapterTask;
  /** Optional host permissions / private-API disclosure (T1). */
  permissions?: AdapterPermissions;
  /** Signed hook declarations; absent for data-only adapters (T2). */
  hooks?: AdapterHook[];
  /** Display-name hints (T1). */
  i18n: AdapterI18n;
  /**
   * M205 T2 — ownership metadata; shape-checked here, required by the
   * M205 contribution gate (`cargo xtask adapter-conformance`).
   */
  ownership?: AdapterOwnership;
  /** M205 T2 — deprecation record; absent for active adapters. */
  deprecated?: AdapterDeprecation;
}

/** One structural validation issue (fatal for the v1 format). */
export interface ValidationIssue {
  /** Dotted path inside the manifest (`signals[0].when.dom`). */
  path: string;
  /** Stable machine-readable code. */
  code: string;
  /** Human-readable explanation. */
  message: string;
}

/** One semantic lint finding (`pnpm adapter:lint`). */
export interface LintFinding {
  /** Stable rule id (`selector-too-broad`, `health-check-missing`, …). */
  rule: string;
  severity: 'error' | 'warning';
  /** Dotted path the finding applies to. */
  path: string;
  /** Human-readable explanation. */
  message: string;
  /** The offending selector, for selector-scoped rules. */
  selector?: string;
}
