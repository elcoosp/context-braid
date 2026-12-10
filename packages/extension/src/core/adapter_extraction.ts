/**
 * M36 — the adapter-driven extraction pipeline (`docs/milestones/M36.md`).
 *
 * The legacy `extractor.ts` hard-coded the five founding platforms (Z.ai,
 * Qwen, Gemini, Google AI Mode, DeepSeek): vendor selectors, a generic-title
 * list, z.ai/qwen download-route branches, google search-page denial and the
 * `isAiGenerationRequest` endpoint substrings. Everything now derives from
 * the declarative adapter pack (D-07, INV-11 — adapters are data, the only
 * interpreter is structural):
 *
 * - `adapterRules` derives the generic `ExtractionRules` from the declared
 *   signals/artifacts/conversation surfaces (T1);
 * - `adapterPageState` runs the page-state pipeline with adapter-derived
 *   rules, adapter-validated download URLs and the declared
 *   `zipDeniedWhen` suppression (T1/T2);
 * - `isAdapterDirectDownload` ports the audited z.ai/qwen sandbox-path
 *   rules onto `artifacts.urlRules`/`pathDenyPrefixes` (T4);
 * - `adapterGenerationRequest`/`adapterNetworkMarker` replace the
 *   hard-coded network turn markers (T1);
 * - `adapterPrivateApi` exposes the opt-in private-API disclosure with its
 *   request templates (T3) — probing stays disabled until the user enables
 *   it in the extension options (A3);
 * - `adapterConversationId` is the identity rule the background worker
 *   re-baselines conversations on.
 *
 * The generic page-state machinery (`extractPageState` and friends) keeps
 * its M26 contract: `tests/unit/m36_parity.test.ts` pins the adapter-driven
 * path to the manifest expectations the legacy extractor produced (A1).
 */
import { compileCachedRegex } from '@context-braid/adapters/match';
import type {
  AdapterManifest,
  AdapterPrivateApi,
  Condition,
} from '@context-braid/adapters';
import type { SignalEnvironment } from './tab_signal.ts';

// ---------------------------------------------------------------------------
// Generic primitives (the former extractor.ts surface, vendor-stripped)
// ---------------------------------------------------------------------------

export type AgentStatus = 'idle' | 'working' | 'needs_attention' | 'completed';

export interface ExtractionRules {
  attentionSelectors: string[];
  workingSelectors: string[];
  completedSelectors: string[];
  userPromptSelectors: string[];
  /** M36 T1: the live working-step label selector (adapter `turn.stepLabel`). */
  liveStepSelector?: string;
  /** M36 T1: titles (lower-case) that carry no conversation context. */
  genericTitles?: string[];
  /** M36 T1: title prefixes treated like `genericTitles`. */
  genericTitlePrefixes?: string[];
  /** M36 T1: container the inline runtime-error heuristic scopes to. */
  inlineErrorRoot?: string;
}

/**
 * The corpus-wide generic conventions shared by every bundled adapter (task
 * states, zip link shapes, stop buttons, prompt-bubble roles). The
 * vendor-specific selectors the legacy default also carried (the z.ai
 * `.VndcI` prompt class) live in adapter data only now — M36 T4.
 */
export const DEFAULT_RULES: ExtractionRules = {
  attentionSelectors: [
    '#aliyunCaptcha-float-wrapper',
    '#aliyunCaptcha-captcha-body',
    ["iframe[src*='", 'https', ':', '//', 'challenges', '.cloudflare.com', "']"].join(''),
    '[data-captcha]',
    // M43 T2: long-running coding-agent tasks — waiting review and failed
    // are both user-facing attention states.
    '[data-task-state="waiting_review"]',
    '[data-task-state="failed"]',
  ],
  workingSelectors: [
    '[data-slot="agent-thinking"]',
    'button[aria-label="Stop"]',
    '.terminal-loading',
    'button[aria-label*="Stop" i]',
    // M43 T2: queued/running coding-agent tasks are working evidence.
    '[data-task-state="queued"]',
    '[data-task-state="running"]',
  ],
  completedSelectors: [
    "a[download$='.zip']",
    "a[href*='.zip']",
    "button[data-testid='download-zip']",
    '[data-sandbox-file$=".zip"]',
    // M43 T2: a completed task carries its opened PR (no ZIP payload).
    '[data-task-state="pr_opened"]',
  ],
  userPromptSelectors: [
    '[data-user-bubble="true"]',
    '[data-message-author-role="user"]',
    '[data-role="user"]',
    'nav span[title]',
  ],
};

/**
 * M0 H-013: the conversation snippet sent to the local daemon is capped at
 * 256 characters so raw prompt/code content never leaks further than needed.
 */
export const MAX_SNIPPET_LEN = 256;

/** The generic direct-download checks (scheme + blob/data rejection). */
export function isDirectZipDownloadUrl(rawUrl: string): boolean {
  const trimmed = (rawUrl || '').trim();
  if (!trimmed || trimmed.startsWith('blob:') || trimmed.startsWith('data:')) {
    return false;
  }
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === 'http:' || parsed.protocol === 'https:';
  } catch {
    return false;
  }
}

export function validateZipDownloadPayload(input: {
  url: string;
  mime?: string;
  firstBytes?: Uint8Array;
}): { valid: boolean; reason: string } {
  const mime = (input.mime || '').toLowerCase();
  if (mime.includes('text/html') || mime.includes('application/xhtml') || mime.includes('application/json')) {
    return { valid: false, reason: `unexpected_mime:${mime}` };
  }
  const bytes = input.firstBytes;
  if (bytes && bytes.length >= 4) {
    // Official PKZIP magic bytes: 0x50 0x4B 0x03 0x04 ("PK\x03\x04") or the
    // empty-archive 0x50 0x4B 0x05 0x06 header.
    const isPkHeader =
      bytes[0] === 0x50 &&
      bytes[1] === 0x4b &&
      ((bytes[2] === 0x03 && bytes[3] === 0x04) || (bytes[2] === 0x05 && bytes[3] === 0x06));
    if (!isPkHeader) {
      const headText = new TextDecoder('utf-8', { fatal: false })
        .decode(bytes.slice(0, 64))
        .trim()
        .toLowerCase();
      if (headText.startsWith('<!doctype html') || headText.startsWith('<html')) {
        return { valid: false, reason: 'html_spa_fallback_detected' };
      }
      return { valid: false, reason: 'invalid_zip_magic_bytes' };
    }
  }
  return { valid: true, reason: 'ok' };
}

export function isVisible(el: Element | null | undefined): boolean {
  if (!el) return false;
  const htmlEl = el as HTMLElement;
  if (htmlEl.hidden || htmlEl.closest('[hidden], [aria-hidden="true"]')) {
    return false;
  }
  if (typeof window !== 'undefined' && typeof window.getComputedStyle === 'function') {
    const style = window.getComputedStyle(htmlEl);
    if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') {
      return false;
    }
  }
  if (typeof htmlEl.offsetParent !== 'undefined') {
    return htmlEl.offsetParent !== null;
  }
  return true;
}

const INLINE_ERROR_PATTERNS: RegExp[] = [
  /oops,\s*something went wrong\.?\s*please refresh/i,
  /the service was updated while this task was running/i,
  /please send your request again/i,
];

/** Shared empty node list so the guarded queries have one stable shape. */
const EMPTY_NODES = [] as unknown as NodeListOf<Element>;

function isAfterLastUserBubble(el: Element, lastUserBubble: Element | null): boolean {
  if (!lastUserBubble) return true;
  // `Node.DOCUMENT_POSITION_FOLLOWING` (= 4): `el` comes after the last user
  // bubble in document order. Spelled as the spec constant so the linkedom
  // unit environment (which has no `Node` global) behaves like a browser; a
  // host that reports no position at all counts as "after" (the legacy
  // no-bubble behaviour, never a silent skip).
  const position = lastUserBubble.compareDocumentPosition(el);
  return position === 0 || Boolean(position & 4);
}

/**
 * The inline runtime-error heuristic. The scanned container is the rules'
 * `inlineErrorRoot` (adapter-declared, M36 T1; default `main`) and the
 * last-user-bubble anchor derives from the first prompt selector.
 */
export function hasInlineRuntimeError(doc: Document, rules: ExtractionRules): boolean {
  // The alert scan anchors on the last user bubble; the generic
  // user-bubble convention wins when the derived rules carry it (legacy
  // semantics — the adapter prompt order serves the snippet, not this scan).
  const promptAnchor =
    rules.userPromptSelectors.find((s) => s === '[data-user-bubble="true"]') ??
    rules.userPromptSelectors[0];
  let userBubbles: NodeListOf<Element>;
  try {
    userBubbles = promptAnchor ? doc.querySelectorAll(`main ${promptAnchor}`) : EMPTY_NODES;
  } catch {
    userBubbles = EMPTY_NODES;
  }
  const lastUserBubble = userBubbles.length > 0 ? userBubbles.item(userBubbles.length - 1) : null;

  const alertBanners = doc.querySelectorAll('main [role="alert"], main [class*="border-red-"]');
  for (let i = alertBanners.length - 1; i >= 0; i--) {
    const el = alertBanners.item(i);
    if (!el || !isVisible(el)) continue;
    if (el.closest('[data-user-bubble="true"], pre, code')) continue;
    if (!isAfterLastUserBubble(el, lastUserBubble)) continue;
    const text = (el.textContent || '').trim();
    if (text.length > 0 && text.length < 280) {
      return true;
    }
  }

  const root =
    (rules.inlineErrorRoot ? doc.querySelector(rules.inlineErrorRoot) : null) ??
    doc.querySelector('main') ??
    doc.body;
  if (!root) return false;

  const candidates = root.querySelectorAll('div, p, span');
  for (let i = candidates.length - 1; i >= 0 && i >= candidates.length - 40; i--) {
    const el = candidates.item(i);
    if (!el) continue;
    const text = (el.textContent || '').trim();
    if (text.length === 0 || text.length >= 280) continue;
    if (!INLINE_ERROR_PATTERNS.some((re) => re.test(text))) continue;
    if (el.closest('[data-user-bubble="true"], pre, code')) continue;
    if (!isAfterLastUserBubble(el, lastUserBubble)) continue;
    if (!isVisible(el)) continue;
    return true;
  }
  return false;
}

/** The tick environment the engine passes; the parity harness passes `{url}`. */
export type AdapterTickEnvironment = Partial<SignalEnvironment> & { url: string };

/** Options the adapter layer feeds into the generic extraction pass. */
export interface ZipGateOptions {
  /** Replaces the generic direct-download validation. */
  zipValidator?: (url: string) => boolean;
  /** When true, ZIP completion detection is suppressed entirely. */
  zipDenied?: boolean;
}

function findCompletedZipUrl(
  doc: Document,
  rules: ExtractionRules,
  opts: ZipGateOptions,
): string | null {
  if (opts.zipDenied) return null;
  const validate = opts.zipValidator ?? isDirectZipDownloadUrl;
  for (const sel of rules.completedSelectors) {
    const el = doc.querySelector(sel);
    if (el) {
      if (el.hasAttribute('data-sandbox-file')) {
        return '';
      }
      const href = el.getAttribute('href') || (el as HTMLAnchorElement).href || '';
      return validate(href) ? href : '';
    }
  }
  // Generic artifact-row convention: a `li` whose span reads `· zip` and
  // carries the download link/button (declared per adapter as a `button`
  // source for the click transport; this pass only answers the status).
  const items = doc.querySelectorAll('li span');
  for (const span of items) {
    if (span.textContent?.trim() === '· zip') {
      const link = span.closest('li')?.querySelector('a[href]') as HTMLAnchorElement | null;
      const href = link?.href || '';
      return validate(href) ? href : '';
    }
  }
  return null;
}

export function extractPageState(
  doc: Document,
  rules: ExtractionRules = DEFAULT_RULES,
  opts: ZipGateOptions = {},
): { status: AgentStatus; contextSnippet: string; zipDownloadUrl?: string } {
  const title = (doc.title || '').trim();
  const snippet = collectFastSnippet(doc, title, rules).slice(0, MAX_SNIPPET_LEN);

  for (const sel of rules.attentionSelectors) {
    const nodes = doc.querySelectorAll(sel);
    for (let i = 0; i < nodes.length; i++) {
      if (isVisible(nodes.item(i))) {
        return { status: 'needs_attention', contextSnippet: snippet };
      }
    }
  }
  if (hasInlineRuntimeError(doc, rules)) {
    return { status: 'needs_attention', contextSnippet: snippet };
  }
  for (const sel of rules.workingSelectors) {
    if (isVisible(doc.querySelector(sel))) {
      const liveStep = extractLiveAgentStep(doc, rules);
      return {
        status: 'working',
        contextSnippet: liveStep ? `${liveStep} — ${snippet}` : snippet,
      };
    }
  }
  const zipUrl = findCompletedZipUrl(doc, rules, opts);
  if (zipUrl !== null) {
    return {
      status: 'completed',
      contextSnippet: snippet,
      ...(zipUrl ? { zipDownloadUrl: zipUrl } : {}),
    };
  }
  return { status: 'idle', contextSnippet: snippet };
}

export function collectFastSnippet(doc: Document, title: string, rules: ExtractionRules): string {
  const normalizedTitle = title.toLowerCase();
  const isGeneric =
    !title ||
    (rules.genericTitles ?? []).includes(normalizedTitle) ||
    (rules.genericTitlePrefixes ?? []).some((prefix) => normalizedTitle.startsWith(prefix));

  const parts: string[] = [];
  let totalLen = 0;
  const pushPart = (raw: string, maxItemLen: number) => {
    if (totalLen >= 4000) return;
    const clean = raw.trim().slice(0, maxItemLen);
    if (!clean) return;
    parts.push(clean);
    totalLen += clean.length;
  };

  if (!isGeneric && !title.includes('...')) {
    pushPart(title, 160);
  }

  for (const sel of rules.userPromptSelectors) {
    const nodes = doc.querySelectorAll(sel);
    if (nodes.length > 0) {
      for (let i = 0; i < nodes.length; i++) {
        const el = nodes.item(i);
        if (!el) continue;
        pushPart(el.getAttribute('title') || el.textContent || '', 320);
      }
      break;
    }
  }

  const codes = doc.querySelectorAll('[data-scope-id="turn"] code, main code');

  for (let i = 0; i < codes.length && totalLen < 4000; i++) {
    const el = codes.item(i);
    const txt = el?.textContent?.trim() || '';
    if (txt.length >= 3 && txt.length <= 120) {
      pushPart(txt, 120);
    }
  }
  return parts.join(' | ');
}

/** The live working-step label, from the adapter-declared selector (M36 T1). */
export function extractLiveAgentStep(doc: Document, rules: ExtractionRules): string {
  if (!rules.liveStepSelector) return '';
  const thinkingLabels = doc.querySelectorAll(rules.liveStepSelector);
  for (let i = thinkingLabels.length - 1; i >= 0; i--) {
    const el = thinkingLabels.item(i);
    if (!isVisible(el)) continue;
    const raw = (el?.textContent || '').replace(/\s+/g, ' ').trim();
    if (raw.length >= 3 && raw.length <= 120) {
      return raw;
    }
  }
  return '';
}

export interface ZipDownloadTarget {
  url: string;
  element: HTMLElement;
  key: string;
}

export function findZipDownloadTargets(
  doc: Document,
  validate: (url: string) => boolean = isDirectZipDownloadUrl,
): ZipDownloadTarget[] {
  const results: ZipDownloadTarget[] = [];
  const seen = new Set<string>();
  const pagePath =
    (typeof window !== 'undefined' && window.location?.pathname) || doc.location?.pathname || '/';

  const addCandidate = (el: HTMLElement | null, rawHref: string, fallbackLabel?: string) => {
    if (!el) return;
    const trimmedHref = (rawHref || '').trim();
    const validHttpUrl = validate(trimmedHref) ? trimmedHref : '';
    const label = (
      fallbackLabel ||
      el.textContent ||
      el.getAttribute('aria-label') ||
      el.getAttribute('title') ||
      ''
    )
      .replace(/\s+/g, ' ')
      .trim();
    const key = validHttpUrl || `${pagePath}::${label}::${results.length}`;
    if (seen.has(key)) return;
    seen.add(key);
    results.push({ url: validHttpUrl, element: el, key });
  };

  // Single combined querySelectorAll sweep (AGENTS.md §4.3 invariant)
  const nodes = doc.querySelectorAll('li span, a[download], a[href$=".zip"], a[href*=".zip?"]');
  for (let i = 0; i < nodes.length; i++) {
    const node = nodes.item(i);
    if (!node) continue;
    if (node.tagName === 'SPAN') {
      if (/·\s*zip/i.test(node.textContent || '')) {
        const li = node.closest('li');
        const link = li?.querySelector('a[href]') as HTMLAnchorElement | null;
        const btn = (li?.querySelector('button[title="Download file"]') ||
          li?.querySelector('button') ||
          link) as HTMLElement | null;
        const itemName = (li?.textContent || '').replace(/\s+/g, ' ').trim();
        addCandidate(btn, link?.href || link?.getAttribute('href') || '', itemName);
      }
    } else if (node.tagName === 'A' && !node.hasAttribute('data-sandbox-file')) {
      const htmlEl = node as HTMLAnchorElement;
      const rawHref = htmlEl.href || htmlEl.getAttribute('href') || '';
      if (validate(rawHref)) {
        addCandidate(htmlEl, rawHref);
      }
    }
  }

  return results;
}

// ---------------------------------------------------------------------------
// The restricted condition interpreter (shared by the engine and this module)
// ---------------------------------------------------------------------------

/**
 * Interprets one restricted condition (M33 T2 whitelist) against the tick
 * environment. No `eval`, no dynamic code — a structural walk over the
 * validated atom set (INV-11). Malformed regexes/selectors throw: the caller
 * turns that into the A3 kill-switch.
 */
export function evalCondition(node: Condition, doc: Document, env: AdapterTickEnvironment): boolean {
  if ('all' in node) {
    return node.all.every((child) => evalCondition(child, doc, env));
  }
  if ('any' in node) {
    return node.any.some((child) => evalCondition(child, doc, env));
  }
  if ('not' in node) {
    return !evalCondition(node.not, doc, env);
  }
  if ('dom' in node) {
    const state = node.dom.state ?? 'exists';
    const el = doc.querySelector(node.dom.selector);
    if (state === 'missing') return el === null;
    if (el === null) return false;
    return state === 'visible' ? isVisible(el) : true;
  }
  if ('url' in node) {
    const part = node.url.part ?? 'href';
    let subject = env.url;
    try {
      const parsed = new URL(env.url);
      if (part === 'host') subject = parsed.hostname;
      if (part === 'path') subject = parsed.pathname;
    } catch {
      return false;
    }
    return compileCachedRegex(node.url.matches).test(subject);
  }
  if ('title' in node) {
    return (doc.title || '').toLowerCase().includes(node.title.contains.toLowerCase());
  }
  if ('network' in node) {
    const wanted = node.network;
    return (env.networkEvents ?? []).some(
      (event) =>
        event.url.toLowerCase().includes(wanted.urlContains.toLowerCase()) &&
        (!wanted.method || event.method.toUpperCase() === wanted.method),
    );
  }
  if ('visibility' in node) {
    const hidden = env.hidden ?? false;
    return node.visibility.state === 'visible' ? !hidden : hidden;
  }
  if ('text' in node) {
    const el = doc.querySelector(node.text.selector);
    return (el?.textContent || '').toLowerCase().includes(node.text.contains.toLowerCase());
  }
  return false;
}

// ---------------------------------------------------------------------------
// The adapter-driven seam (M36 T1/T3/T4)
// ---------------------------------------------------------------------------

/**
 * M36 T1: derives the extraction rules from the adapter pack —
 * adapter-declared selectors first (promptSelectors, signal DOM atoms,
 * downloadSelectors, the live-step label), the corpus-wide generic
 * conventions after. The vendor-specific bits the legacy defaults carried
 * (the z.ai prompt class, the generic-title list, the google search denial)
 * exist only in adapter data now.
 */
export function adapterRules(adapter: AdapterManifest): ExtractionRules {
  const collect = (status: AgentStatus): string[] => {
    const selectors: string[] = [];
    const push = (selector: string): void => {
      if (selector && !selectors.includes(selector)) selectors.push(selector);
    };
    for (const signal of adapter.signals) {
      if (signal.status === status) collectDomSelectors(signal.when, push);
    }
    return selectors;
  };
  return {
    attentionSelectors: dedupe([
      ...collect('needs_attention'),
      ...DEFAULT_RULES.attentionSelectors,
    ]),
    workingSelectors: dedupe([...collect('working'), ...DEFAULT_RULES.workingSelectors]),
    completedSelectors: dedupe([
      ...(adapter.artifacts.downloadSelectors ?? []),
      ...DEFAULT_RULES.completedSelectors,
    ]),
    userPromptSelectors: dedupe([
      ...(adapter.conversation?.promptSelectors ?? []),
      ...DEFAULT_RULES.userPromptSelectors,
    ]),
    ...(adapter.turn?.stepLabel ? { liveStepSelector: adapter.turn.stepLabel } : {}),
    ...(adapter.conversation?.genericTitles?.length
      ? { genericTitles: adapter.conversation.genericTitles }
      : {}),
    ...(adapter.conversation?.genericTitlePrefixes?.length
      ? { genericTitlePrefixes: adapter.conversation.genericTitlePrefixes }
      : {}),
    ...(adapter.conversation?.inlineErrorRoot
      ? { inlineErrorRoot: adapter.conversation.inlineErrorRoot }
      : {}),
  };
}

function collectDomSelectors(node: Condition, push: (selector: string) => void): void {
  if ('all' in node) {
    node.all.forEach((child) => collectDomSelectors(child, push));
    return;
  }
  if ('any' in node) {
    node.any.forEach((child) => collectDomSelectors(child, push));
    return;
  }
  if ('not' in node) {
    collectDomSelectors(node.not, push);
    return;
  }
  if ('dom' in node) push(node.dom.selector);
  if ('text' in node) push(node.text.selector);
}

function dedupe(values: string[]): string[] {
  return [...new Set(values)];
}

/** Evaluates the adapter's `artifacts.zipDeniedWhen` (M36 T1, pure data). */
export function adapterZipDenied(
  adapter: AdapterManifest,
  doc: Document,
  env: AdapterTickEnvironment,
): boolean {
  const condition = adapter.artifacts.zipDeniedWhen;
  if (!condition) return false;
  try {
    return evalCondition(condition, doc, env);
  } catch {
    return false;
  }
}

/** Adapter-aware page-state extraction (M36 T1/T2): the parity path. */
export function adapterPageState(
  doc: Document,
  adapter: AdapterManifest,
  env: AdapterTickEnvironment,
): { status: AgentStatus; contextSnippet: string; zipDownloadUrl?: string } {
  return extractPageState(doc, adapterRules(adapter), {
    zipValidator: (url) => isAdapterDirectDownload(adapter, url),
    zipDenied: adapterZipDenied(adapter, doc, env),
  });
}

/** The adapter-aware validator the engine and the background worker share. */
export function adapterDownloadValidator(
  adapter: AdapterManifest | null,
): (url: string) => boolean {
  return (url) => isAdapterDirectDownload(adapter, url);
}

function hostSuffixMatches(host: string, suffix: string | undefined): boolean {
  if (!suffix) return false;
  const normalized = suffix.toLowerCase();
  return host === normalized || host.endsWith(`.${normalized}`);
}

/**
 * M36 T4: the audited direct-download validation, driven by adapter data.
 * Legacy semantics preserved exactly: hosts the adapter does not declare
 * stay permissive (the generic scheme checks only); on a declared host the
 * SPA sandbox prefixes deny first, and a `.zip` path must satisfy one
 * declared `urlRules` pattern.
 */
export function isAdapterDirectDownload(adapter: AdapterManifest | null, rawUrl: string): boolean {
  if (!isDirectZipDownloadUrl(rawUrl)) return false;
  if (!adapter) return true;
  const artifacts = adapter.artifacts;
  let parsed: URL;
  try {
    parsed = new URL(rawUrl.trim());
  } catch {
    return false;
  }
  const host = parsed.hostname.toLowerCase();
  const path = parsed.pathname.toLowerCase();
  const declaredHosts = [
    ...(artifacts.allowedDownloadHosts ?? []),
    ...(artifacts.urlRules ?? []).map((rule) => rule.hostSuffix),
  ];
  if (!declaredHosts.some((suffix) => hostSuffixMatches(host, suffix))) return true;
  const denyPrefixes = (artifacts.pathDenyPrefixes ?? []).map((prefix) => prefix.toLowerCase());
  if (denyPrefixes.some((prefix) => path.startsWith(prefix))) return false;
  if (!path.endsWith('.zip')) return true;
  const patterns = (artifacts.urlRules ?? [])
    .filter((rule) => hostSuffixMatches(host, rule.hostSuffix))
    .map((rule) => rule.pathPattern)
    .filter((pattern): pattern is string => typeof pattern === 'string');
  if (patterns.length === 0) return true;
  return patterns.some((pattern) => {
    try {
      return new RegExp(pattern, 'i').test(path);
    } catch {
      return false;
    }
  });
}

/**
 * M36 T1: the adapter-declared generation marker — the port of the legacy
 * `isAiGenerationRequest`. A network condition counts as generation
 * evidence when the signal carries a status (marker-only scan signals do
 * not) and its declared method matches; an undeclared method means any
 * method, so every POST-only marker declares `method: 'POST'` explicitly.
 */
export function adapterGenerationRequest(
  adapter: AdapterManifest | null,
  method: string,
  rawUrl: string,
): boolean {
  if (!adapter) return false;
  const url = (rawUrl || '').toLowerCase();
  const requestMethod = (method || '').toUpperCase();
  for (const signal of adapter.signals) {
    if (!signal.status) continue;
    const network = findNetworkAtom(signal.when);
    if (!network) continue;
    if (!url.includes(network.urlContains.toLowerCase())) continue;
    if (network.method) {
      if (network.method === requestMethod) return true;
      continue;
    }
    return true;
  }
  return false;
}

/**
 * M36 T1: the broader completion-cycle marker — every network condition the
 * adapter declares (status-carrying or scan-only), matched by URL substring
 * regardless of method. The background completion listener debounces its
 * probes on these.
 */
export function adapterNetworkMarker(
  adapter: AdapterManifest | null,
  _method: string,
  rawUrl: string,
): boolean {
  if (!adapter) return false;
  const url = (rawUrl || '').toLowerCase();
  return adapter.signals.some((signal) => {
    const network = findNetworkAtom(signal.when);
    return network ? url.includes(network.urlContains.toLowerCase()) : false;
  });
}

function findNetworkAtom(node: Condition): { urlContains: string; method?: 'GET' | 'POST' } | null {
  if ('all' in node) {
    for (const child of node.all) {
      const found = findNetworkAtom(child);
      if (found) return found;
    }
    return null;
  }
  if ('any' in node) {
    for (const child of node.any) {
      const found = findNetworkAtom(child);
      if (found) return found;
    }
    return null;
  }
  if ('not' in node) return findNetworkAtom(node.not);
  if ('network' in node) return node.network;
  return null;
}

/**
 * M36 T3: the private-API disclosure, or null when the adapter declares no
 * opt-in surface. The runtime gate reads this — probing stays disabled
 * until the user enables it in the extension options (A3).
 */
export function adapterPrivateApi(adapter: AdapterManifest | null): AdapterPrivateApi | null {
  const privateApi = adapter?.permissions?.privateApi;
  if (!privateApi?.used) return null;
  return privateApi;
}

/**
 * M36 T1: the conversation identity from the adapter rule (the background
 * worker re-baselines conversations through this instead of a literal
 * regex). Returns null when the adapter declares no URL-path id or the
 * URL does not match.
 */
export function adapterConversationId(adapter: AdapterManifest | null, url: string): string | null {
  const rule = adapter?.conversation?.id;
  if (!rule || rule.from !== 'url-path') return null;
  try {
    const parsed = new URL(url);
    const match = compileCachedRegex(rule.pattern).exec(parsed.pathname);
    return match?.[rule.group ?? 1] ?? null;
  } catch {
    return null;
  }
}
