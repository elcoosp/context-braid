/**
 * M34 — the adapter runtime (`docs/milestones/M34.md`): one signal engine
 * per tab. It interprets the declarative adapters (M33, data-only per D-07),
 * arms a scoped `MutationObserver` at the adapter's anchors (T1), batches
 * evaluations through the injected clock/idle callback, normalizes everything
 * to `TabSignal` (T2), never throws into the host page (A3, kill-switch) and
 * profiles its own per-tick cost (T4, `?cb_profile=1`).
 *
 * The engine keeps the two contracts of ADR 0010 equivalent: adapter signals
 * and the legacy extractor baseline agree on the M26 fixture corpus (pinned
 * by `tests/unit/signal_engine.test.ts`).
 */
// Pure type-only import: the adapters index also exports the node loader
// (`bundled.ts`), which must never reach the browser bundle (INV-11: the
// content script ships data + the restricted interpreter only).
import type {
  AdapterManifest,
  AdapterTaskExtraction,
  Condition,
} from '@context-braid/adapters';
import { compileCachedRegex, urlMatchesAdapter } from '@context-braid/adapters/match';
import {
  type AgentStatus,
  type ZipDownloadTarget,
  collectFastSnippet,
  extractPageState,
  findZipDownloadTargets,
  isVisible,
  DEFAULT_RULES,
} from './extractor.ts';
import type {
  SignalEnvironment,
  TabSignal,
  TabSignalAdapterHealth,
  TabSignalArtifactTarget,
  TabSignalCandidate,
  TabSignalProfile,
  TabSignalTask,
  TabSignalTurnAnchors,
} from './tab_signal.ts';

/** Deterministic clock seam (M24 T2): `ScriptedClock` satisfies this. */
export interface EngineClock {
  now(): number;
  setTimeout(callback: () => void, delayMs: number): number;
  clearTimeout(id?: number): void;
}

/** Minimal observer seam so tests can arm/inspect scopes without a DOM API. */
export interface EngineObserver {
  disconnect(): void;
}

export interface SignalEngineOptions {
  /** The bundled (or synthetic) adapter pack, already validated upstream. */
  adapters: AdapterManifest[];
  /** Clock for debounce/dedup timing; defaults to the host timers. */
  clock?: EngineClock;
  /** Observer seam; defaults to a real `MutationObserver` when available. */
  observerFactory?: (root: Node, deliver: () => void) => EngineObserver;
  /** Live URL probe for SPA navigation checks (T3). */
  locationHref?: () => string;
  /** Idle batching seam; defaults to running immediately. */
  requestIdle?: (callback: () => void) => void;
  /** T4: attach `profile` to signals and stream entries to the sink. */
  profileEnabled?: boolean;
  /** T4: receives one profile entry per tick when enabled. */
  profileSink?: (entry: TabSignalProfile) => void;
  /** Hard per-tick time budget in milliseconds (T1, default 2 ms). */
  budgetMs?: number;
  /** Injectable monotonic clock for the budget check (deterministic tests). */
  performanceNow?: () => number;
  /** Base debounce delay between mutation and tick (default 900 ms). */
  tickDelayMs?: number;
  /** Window inside which an identical signal is suppressed (default 5 s). */
  resendWindowMs?: number;
}

const DEFAULT_BUDGET_MS = 2;
const DEFAULT_TICK_DELAY_MS = 900;
/** M40 T1: while a turn is streaming, mutations arrive per token — the tick
 * loop throttles to this floor so per-mutation content-script cost stays
 * inside the M27 budget (fewer evaluations, same per-tick work). */
const STREAMING_EVAL_THROTTLE_MS = 2_500;
const DEFAULT_RESEND_WINDOW_MS = 5000;
/** INV-13: the back-off doubles but never runs away. */
const MAX_TICK_DELAY_MS = 30_000;
/** Selector families that anchor the scoped observer (T1). */
const ANCHOR_SELECTOR_CAP = 32;

interface EngineClockLike {
  now(): number;
  setTimeout(callback: () => void, delayMs: number): number;
  clearTimeout(id?: number): void;
}

function defaultClock(): EngineClockLike {
  return {
    now: () => Date.now(),
    // Host timers may return a `Timeout` handle; the engine only ever feeds
    // it back into `clearTimeout`, so the numeric seam is safe here.
    setTimeout: (callback, delayMs) => setTimeout(callback, delayMs) as unknown as number,
    clearTimeout: (id) => clearTimeout(id),
  };
}

function defaultObserverFactory(): (root: Node, deliver: () => void) => EngineObserver {
  return (root, deliver) => {
    if (typeof MutationObserver === 'undefined') {
      return { disconnect: () => {} };
    }
    const observer = new MutationObserver(() => deliver());
    observer.observe(root, { childList: true, subtree: true, attributes: true });
    return { disconnect: () => observer.disconnect() };
  };
}

/** Monotonic cost clock for per-signal profiling — deliberately independent
 * from the injectable budget clock so deterministic tests keep full read
 * control over the two budget reads per tick. */
function monotonicNow(): number {
  return typeof performance !== 'undefined' ? performance.now() : Date.now();
}

/**
 * Interprets one restricted condition (M33 T2 whitelist) against the tick
 * environment. No `eval`, no dynamic code — a structural walk over the
 * validated atom set (INV-11). Malformed regexes/selectors throw: the caller
 * turns that into the A3 kill-switch.
 */
function evalCondition(node: Condition, doc: Document, env: SignalEnvironment): boolean {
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
    return env.networkEvents.some(
      (event) =>
        event.url.toLowerCase().includes(wanted.urlContains.toLowerCase()) &&
        (!wanted.method || event.method.toUpperCase() === wanted.method),
    );
  }
  if ('visibility' in node) {
    const hidden = env.hidden;
    return node.visibility.state === 'visible' ? !hidden : hidden;
  }
  if ('text' in node) {
    const el = doc.querySelector(node.text.selector);
    return (el?.textContent || '').toLowerCase().includes(node.text.contains.toLowerCase());
  }
  return false;
}

/** Collects the adapter selectors that anchor the scoped observer (T1). */
function adapterAnchorSelectors(adapter: AdapterManifest): string[] {
  const selectors: string[] = [];
  const push = (selector: string | undefined): void => {
    if (selector && selectors.length < ANCHOR_SELECTOR_CAP && !selectors.includes(selector)) {
      selectors.push(selector);
    }
  };
  for (const signal of adapter.signals) collectDomSelectors(signal.when, push);
  for (const selector of adapter.artifacts.downloadSelectors ?? []) push(selector);
  for (const check of adapter.health.checks) push(check.selector);
  return selectors;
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

/**
 * The scoped observation root (T1): the common ancestor of the adapter's
 * anchors, falling back to `body` (with an honest reason) when the adapter
 * has no live anchors.
 */
function scopeRoot(doc: Document, adapter: AdapterManifest | null): {
  root: Node;
  fallback: boolean;
} {
  if (!adapter) return { root: doc.body, fallback: true };
  const anchors: Element[] = [];
  for (const selector of adapterAnchorSelectors(adapter)) {
    try {
      const el = doc.querySelector(selector);
      if (el) anchors.push(el);
    } catch {
      // Invalid selector: the signal evaluator reports it; scoping skips it.
    }
  }
  if (anchors.length === 0) return { root: doc.body, fallback: true };
  let ancestor: Node = anchors[0] as Element;
  for (const el of anchors.slice(1)) {
    let guarded = 0;
    while (ancestor && !ancestor.contains(el) && guarded < 64) {
      ancestor = ancestor.parentNode ?? doc.body;
      guarded += 1;
    }
    if (!ancestor || !ancestor.contains(el)) return { root: doc.body, fallback: true };
  }
  return { root: ancestor, fallback: false };
}

/** Derives the conversation identity from the adapter's rule (M39 consumer). */
function conversationId(
  adapter: AdapterManifest | null,
  env: SignalEnvironment,
  doc: Document,
): string | null {
  const rule = adapter?.conversation?.id;
  if (!rule) return null;
  try {
    if (rule.from === 'url-path') {
      const parsed = new URL(env.url);
      const match = compileCachedRegex(rule.pattern).exec(parsed.pathname);
      return match?.[rule.group ?? 1] ?? null;
    }
    const el = doc.querySelector(rule.selector);
    if (!el) return null;
    const raw = rule.attribute ? el.getAttribute(rule.attribute) : (el.textContent || '');
    return raw?.trim() || null;
  } catch {
    return null;
  }
}

/**
 * M43 T1/T2: one task string extraction (repo/branch refs) from the URL
 * path, a DOM node or the document title — the same shapes the conversation
 * id uses. Returns the trimmed capture, or null when nothing matched.
 */
function taskExtraction(
  rule: AdapterTaskExtraction,
  env: SignalEnvironment,
  doc: Document,
): string | null {
  try {
    if (rule.from === 'url-path') {
      const parsed = new URL(env.url);
      const match = compileCachedRegex(rule.pattern ?? '').exec(parsed.pathname);
      return match?.[rule.group ?? 1]?.trim() || null;
    }
    if (rule.from === 'title') {
      const match = compileCachedRegex(rule.pattern ?? '').exec(doc.title || '');
      return match?.[rule.group ?? 1]?.trim() || null;
    }
    const el = doc.querySelector(rule.selector ?? '');
    if (!el) return null;
    const raw = rule.attribute ? el.getAttribute(rule.attribute) : (el.textContent || '');
    return raw?.trim() || null;
  } catch {
    return null;
  }
}

/**
 * M43 T1: the task profile of one tick — the highest-priority phase whose
 * condition holds, plus the declarative repo/branch/PR/progress extractions
 * (T2). Undefined when the adapter declares no task surface or no phase
 * condition held (an honest "no task evidence this tick").
 */
function extractTaskProfile(
  adapter: AdapterManifest,
  doc: Document,
  env: SignalEnvironment,
  reasons: string[],
): TabSignalTask | undefined {
  const task = adapter.task;
  if (!task) return undefined;
  const phases = [...task.phases].sort((a, b) => b.priority - a.priority);
  for (const phase of phases) {
    try {
      if (!evalCondition(phase.when, doc, env)) continue;
    } catch {
      // The kill-switch path already recorded the adapter failure in the
      // status pipeline; a throwing phase condition simply yields nothing.
      return undefined;
    }
    reasons.push(`task:${phase.id}`);
    return {
      phase: phase.phase,
      signalId: phase.id,
      taskId: task.taskId ? taskExtraction(task.taskId, env, doc) : null,
      repoRef: task.repo ? taskExtraction(task.repo, env, doc) : null,
      branch: task.branch ? taskExtraction(task.branch, env, doc) : null,
      prUrl: task.prLink
        ? (doc.querySelector(task.prLink.selector)?.getAttribute(task.prLink.attribute ?? 'href') ?? null)
        : null,
      progress: task.progress
        ? (doc.querySelector(task.progress.selector)?.textContent?.trim() || null)
        : null,
    };
  }
  return undefined;
}

/** Adapter prompt selectors first (T2), legacy snippet rules as fallback. */
function adapterSnippet(doc: Document, adapter: AdapterManifest | null, title: string): string {
  const selectors = adapter?.conversation?.promptSelectors ?? [];
  for (const selector of selectors) {
    try {
      const nodes = doc.querySelectorAll(selector);
      if (nodes.length === 0) continue;
      const el = nodes.item(nodes.length - 1);
      const raw = (el.getAttribute('title') || el.textContent || '').trim();
      if (raw.length > 0) return raw.slice(0, 256);
    } catch {
      // Invalid selector: fall through to the legacy rules.
    }
  }
  return collectFastSnippet(doc, title, DEFAULT_RULES).slice(0, 256);
}

interface ExtractedTick {
  baselineStatus: AgentStatus;
  snippet: string;
  zipDownloadUrl: string | null;
  targets: ZipDownloadTarget[];
}

/**
 * The single extraction pass (A2): one normalized read of the page that the
 * whole tick consumes — the legacy path ran the extractor twice per tick.
 */
function extractOnce(doc: Document, adapter: AdapterManifest | null): ExtractedTick {
  const baseline = extractPageState(doc);
  const targets = findZipDownloadTargets(doc);
  const title = (doc.title || '').trim();
  return {
    baselineStatus: baseline.status,
    snippet: adapterSnippet(doc, adapter, title),
    zipDownloadUrl: baseline.zipDownloadUrl ?? null,
    targets,
  };
}

/**
 * The M34 signal engine. See the module doc for the milestone mapping; the
 * pinned contract lives in `tests/unit/signal_engine.test.ts`.
 */
export class SignalEngine {
  private readonly adapters: AdapterManifest[];
  private readonly clock: EngineClockLike;
  private readonly observerFactory: (root: Node, deliver: () => void) => EngineObserver;
  private readonly locationHref: () => string;
  private readonly requestIdle: (callback: () => void) => void;
  private readonly profileEnabled: boolean;
  private readonly profileSink?: (entry: TabSignalProfile) => void;
  private readonly budgetMs: number;
  private readonly perfNow: () => number;
  private readonly baseTickDelayMs: number;
  private readonly resendWindowMs: number;

  private listeners: Array<(signal: TabSignal) => void> = [];
  private observers: EngineObserver[] = [];
  private pendingTick: number | undefined;
  private killedAdapters = new Set<string>();
  private currentDelayMs: number;
  private lastEnv: SignalEnvironment | null = null;
  private lastDocument: Document | null = null;
  private lastProfileInternal: TabSignalProfile | null = null;
  private lastSignature: string | null = null;
  private lastSentAtMs = 0;
  private engineState: 'inactive' | 'active' = 'inactive';
  private activeId: string | null = null;
  /** M40 T1: whether the last anchor snapshot saw a streaming turn. */
  private lastTurnStreaming = false;

  constructor(options: SignalEngineOptions) {
    this.adapters = options.adapters;
    this.clock = options.clock ?? defaultClock();
    this.observerFactory = options.observerFactory ?? defaultObserverFactory();
    this.locationHref = options.locationHref ?? (() => this.lastEnv?.url ?? '');
    this.requestIdle = options.requestIdle ?? ((callback) => callback());
    this.profileEnabled = options.profileEnabled ?? false;
    this.profileSink = options.profileSink;
    this.budgetMs = options.budgetMs ?? DEFAULT_BUDGET_MS;
    this.perfNow = options.performanceNow ?? monotonicNow;
    this.baseTickDelayMs = options.tickDelayMs ?? DEFAULT_TICK_DELAY_MS;
    this.resendWindowMs = options.resendWindowMs ?? DEFAULT_RESEND_WINDOW_MS;
    this.currentDelayMs = this.baseTickDelayMs;
  }

  /** 'active' once an adapter is loaded for the current URL (T3). */
  get state(): 'inactive' | 'active' {
    return this.engineState;
  }

  /** The active adapter id, or null (T3 lazy loading). */
  get activeAdapterId(): string | null {
    return this.activeId;
  }

  /** Profile of the last evaluation — always tracked, emitted only when enabled. */
  get lastProfile(): TabSignalProfile | null {
    return this.lastProfileInternal;
  }

  /** Current debounce delay (back-off doubles it, cheap ticks reset it, T1). */
  currentTickDelayMs(): number {
    return this.currentDelayMs;
  }

  /** Registers a signal consumer; returns the unsubscribe function. */
  onSignal(listener: (signal: TabSignal) => void): () => void {
    this.listeners.push(listener);
    return () => {
      this.listeners = this.listeners.filter((entry) => entry !== listener);
    };
  }

  /**
   * One synchronous evaluation tick: exactly one extraction (A2), adapter
   * signals with the kill-switch (A3), canary health (M37) and send-dedup.
   */
  evaluate(doc: Document, env: SignalEnvironment, opts: { force?: boolean } = {}): TabSignal {
    this.lastDocument = doc;
    this.lastEnv = env;
    const adapter = this.resolveAdapter(env.url);
    const reasons: string[] = [];
    // Honest-state note (INV-15): a hidden tab is labelled as such.
    if (env.hidden) reasons.push('visibility:hidden');

    const started = this.perfNow();
    const extracted = adapter
      ? extractOnce(doc, adapter)
      : { baselineStatus: 'idle' as AgentStatus, snippet: '', zipDownloadUrl: null, targets: [] as ZipDownloadTarget[] };
    if (!adapter) reasons.push('no-adapter-matched');
    else {
      const scope = scopeRoot(doc, adapter);
      if (scope.fallback) reasons.push('observer-scope:body-fallback');
    }

    // M40 T1: the adapter's turn anchors — one existence check per declared
    // selector, inside the same tick pass so the M27 per-tick budget covers
    // the whole pass.
    let turnAnchors: TabSignalTurnAnchors | undefined;
    if (adapter?.turn) {
      turnAnchors = {
        streaming: (adapter.turn.streaming ?? []).some((selector) => {
          const element = doc.querySelector(selector);
          return element != null && isVisible(element);
        }),
        composerLocked: (adapter.turn.composerLocked ?? []).some(
          (selector) => doc.querySelector(selector) != null,
        ),
        assistantCount: (adapter.turn.assistantMessage ?? []).reduce(
          (count, selector) => count + doc.querySelectorAll(selector).length,
          0,
        ),
      };
    }
    this.lastTurnStreaming = turnAnchors?.streaming ?? false;

    const perSignalCosts: Array<{ signalId: string; costMs: number }> = [];
    const candidates: TabSignalCandidate[] = [];
    let health: TabSignalAdapterHealth | undefined;
    let taskProfile: TabSignalTask | undefined;
    if (adapter) {
      this.evaluateSignals(adapter, doc, env, candidates, perSignalCosts, reasons);
      health = this.evaluateHealth(adapter, doc, reasons);
      // M43 T1: the task profile rides the same single pass (A2), so the
      // per-tick budget covers the phase conditions and extractions too.
      taskProfile = extractTaskProfile(adapter, doc, env, reasons);
    }

    const finished = this.perfNow();
    const totalMs = Math.max(0, finished - started);
    const overBudget = totalMs > this.budgetMs;
    this.applyBudgetOutcome(overBudget);

    const baselineCandidate = this.baselineCandidate(extracted, candidates, reasons);
    const ordered = [...candidates].sort((a, b) => b.priority - a.priority);
    if (baselineCandidate) ordered.push(baselineCandidate);

    const top = ordered[0];
    const status: AgentStatus = top?.status ?? 'idle';
    if (!top) reasons.push('no-signal-matched');

    const targets: TabSignalArtifactTarget[] = extracted.targets.map((target) => ({
      url: target.url,
      key: target.key,
      kind: 'zip',
      element: target.element,
    }));

    const profile: TabSignalProfile = {
      event: 'tick',
      extractions: adapter ? 1 : 0,
      totalMs,
      signals: perSignalCosts,
      overBudget,
    };
    this.lastProfileInternal = profile;

    const signal: TabSignal = {
      status,
      statusCandidates: ordered,
      conversation: {
        id: conversationId(adapter, env, doc),
        snippet: extracted.snippet,
      },
      title: (doc.title || '').trim(),
      artifacts: { targets, zipDownloadUrl: extracted.zipDownloadUrl },
      confidence: top ? top.priority / 1000 : 0,
      reasons,
      ...(this.profileEnabled ? { profile } : {}),
      ...(health ? { adapterHealth: health } : {}),
      ...(turnAnchors ? { turnAnchors } : {}),
      ...(taskProfile ? { task: taskProfile } : {}),
    };

    if (this.profileEnabled) this.profileSink?.({ ...profile, signals: [...perSignalCosts] });
    if (adapter) this.maybeEmit(signal, opts.force === true);
    return signal;
  }

  /**
   * T3: activates the adapter pack for `env.url`, arms the scoped observer
   * and stores the evaluation context for the debounced tick loop. Never
   * emits — the host decides when the first tick runs.
   */
  start(doc: Document, env: SignalEnvironment): void {
    this.lastDocument = doc;
    this.lastEnv = env;
    this.activateFor(env.url, doc);
  }

  /** T3: unloads the runtime (observers disconnected, timers cleared). */
  stop(): void {
    this.deactivate();
  }

  /**
   * T3 navigation check: the host calls this after an SPA route change (or
   * on a poll); the engine unloads on navigation away and reloads when a
   * matched URL comes back.
   */
  pollNavigation(): void {
    const url = this.locationHref();
    if (!url || !this.lastEnv || url === this.lastEnv.url) return;
    this.lastEnv = { ...this.lastEnv, url };
    const adapter = this.resolveAdapter(url);
    if (this.engineState === 'active') {
      if (adapter && adapter.id === this.activeId) return;
      this.deactivate();
      if (adapter) this.activateFor(url, this.lastDocument);
      return;
    }
    if (adapter) this.activateFor(url, this.lastDocument);
  }

  /** Debounced tick entry: a mutation reschedules the tick (T1). While the
   * turn is streaming the tick throttles (M40 T1, M27 budget). */
  handleMutation(): void {
    if (this.engineState !== 'active' || !this.lastDocument || !this.lastEnv) return;
    if (this.pendingTick !== undefined) this.clock.clearTimeout(this.pendingTick);
    const delayMs = this.lastTurnStreaming
      ? Math.max(this.currentDelayMs, STREAMING_EVAL_THROTTLE_MS)
      : this.currentDelayMs;
    this.pendingTick = this.clock.setTimeout(() => {
      this.pendingTick = undefined;
      this.requestIdle(() => this.runScheduledTick());
    }, delayMs);
  }

  private runScheduledTick(): void {
    if (!this.lastDocument || !this.lastEnv) return;
    const url = this.locationHref() || this.lastEnv.url;
    this.evaluate(this.lastDocument, { ...this.lastEnv, url });
  }

  private resolveAdapter(url: string): AdapterManifest | null {
    for (const adapter of this.adapters) {
      if (urlMatchesAdapter(adapter, url)) return adapter;
    }
    return null;
  }

  private activateFor(url: string, doc: Document | null): void {
    const adapter = this.resolveAdapter(url);
    if (!adapter || !doc) {
      this.engineState = 'inactive';
      this.activeId = null;
      return;
    }
    this.engineState = 'active';
    this.activeId = adapter.id;
    this.armObserver(doc, adapter);
  }

  private armObserver(doc: Document, adapter: AdapterManifest): void {
    this.disarmObservers();
    const { root } = scopeRoot(doc, adapter);
    this.observers.push(this.observerFactory(root, () => this.handleMutation()));
  }

  private disarmObservers(): void {
    for (const observer of this.observers) observer.disconnect();
    this.observers = [];
  }

  private deactivate(): void {
    this.disarmObservers();
    if (this.pendingTick !== undefined) {
      this.clock.clearTimeout(this.pendingTick);
      this.pendingTick = undefined;
    }
    this.engineState = 'inactive';
    this.activeId = null;
  }

  private evaluateSignals(
    adapter: AdapterManifest,
    doc: Document,
    env: SignalEnvironment,
    candidates: TabSignalCandidate[],
    perSignalCosts: Array<{ signalId: string; costMs: number }>,
    reasons: string[],
  ): void {
    if (this.killedAdapters.has(adapter.id)) {
      reasons.push(`adapter-killed:${adapter.id}`);
      return;
    }
    for (const signal of adapter.signals) {
      const costStart = monotonicNow();
      let matched = false;
      try {
        matched = evalCondition(signal.when, doc, env);
      } catch {
        // A3 kill-switch: one throwing adapter never breaks the host page.
        this.killedAdapters.add(adapter.id);
        reasons.push(`adapter-killed:${adapter.id}`);
        return;
      }
      perSignalCosts.push({ signalId: signal.id, costMs: Math.max(0, monotonicNow() - costStart) });
      if (matched && signal.status) {
        candidates.push({
          status: signal.status,
          priority: signal.priority,
          signalId: signal.id,
          source: 'adapter',
        });
        reasons.push(`signal:${signal.id}`);
      }
    }
  }

  /** M37 T1: canary verdict from `adapter.health.checks` (INV-15). */
  private evaluateHealth(
    adapter: AdapterManifest,
    doc: Document,
    reasons: string[],
  ): TabSignalAdapterHealth {
    if (this.killedAdapters.has(adapter.id)) {
      reasons.push('adapter-health:blind');
      return { adapterId: adapter.id, state: 'blind', failedChecks: ['adapter-killed'] };
    }
    const checks = adapter.health.checks;
    const failedChecks: string[] = [];
    for (const check of checks) {
      let present = false;
      try {
        present = doc.querySelector(check.selector) !== null;
      } catch {
        present = false;
      }
      const expect = check.expect ?? 'present';
      const ok = expect === 'missing' ? !present : present;
      if (!ok) {
        failedChecks.push(check.id);
        reasons.push(`health-check-failed:${check.id}`);
      }
    }
    const state =
      checks.length > 0 && failedChecks.length === checks.length
        ? 'blind'
        : failedChecks.length > 0
          ? 'degraded'
          : 'ok';
    if (state === 'blind') reasons.push('adapter-health:blind');
    return { adapterId: adapter.id, state, failedChecks };
  }

  /** ADR 0010 equivalence: the extractor baseline answers when adapters don't. */
  private baselineCandidate(
    extracted: ExtractedTick,
    candidates: TabSignalCandidate[],
    reasons: string[],
  ): TabSignalCandidate | null {
    if (candidates.length > 0) return null;
    if (extracted.baselineStatus === 'idle') return null;
    reasons.push('baseline:page-state');
    return {
      status: extracted.baselineStatus,
      priority: 400,
      signalId: 'page-state-baseline',
      source: 'extractor',
    };
  }

  /** M40 T1 test/tail seam: whether the last anchor snapshot was streaming. */
  get turnStreaming(): boolean {
    return this.lastTurnStreaming;
  }

  private applyBudgetOutcome(overBudget: boolean): void {
    if (overBudget) {
      this.currentDelayMs = Math.min(this.currentDelayMs * 2, MAX_TICK_DELAY_MS);
    } else {
      this.currentDelayMs = this.baseTickDelayMs;
    }
  }

  /** Send-dedup parity with the legacy content script (INV-04). */
  private maybeEmit(signal: TabSignal, force: boolean): void {
    const signature = [
      signal.status,
      signal.title,
      signal.conversation.id ?? '',
      signal.conversation.snippet,
      signal.artifacts.zipDownloadUrl ?? '',
      signal.adapterHealth?.state ?? '',
      signal.task ? `${signal.task.phase}|${signal.task.taskId ?? ''}|${signal.task.repoRef ?? ''}|${signal.task.prUrl ?? ''}|${signal.task.progress ?? ''}` : '',
    ].join('\u0000');
    if (
      !force &&
      signature === this.lastSignature &&
      this.clock.now() - this.lastSentAtMs < this.resendWindowMs
    ) {
      return;
    }
    this.lastSignature = signature;
    this.lastSentAtMs = this.clock.now();
    for (const listener of [...this.listeners]) listener(signal);
  }
}
