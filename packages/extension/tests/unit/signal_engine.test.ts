import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { parseHTML } from 'linkedom';
import { loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import { ScriptedClock } from '@context-braid/testkit';
import { extractPageState, findZipDownloadTargets } from '../../src/core/extractor';
import { SignalEngine } from '../../src/core/signal_engine';
import type { TabSignal, TabSignalArtifactTarget, TabSignalProfile } from '../../src/core/tab_signal';

/**
 * M34 — the adapter runtime (`docs/milestones/M34.md`).
 *
 * The acceptance criteria pinned here, quoted from the roadmap:
 *
 * - **T1** "Build a signal engine: scoped `MutationObserver` roots chosen by
 *   the adapter, rAF/idle-batched evaluation, cached compiled selectors,
 *   single extraction per tick, hard per-tick time budget (≤ 2 ms p95) with
 *   automatic back-off."
 * - **T2** "Normalize outputs to `TabSignal{status_candidates, conversation,
 *   title, artifacts, confidence, reasons[]}` with reason strings for
 *   explainability."
 * - **T3** "Implement lazy loading: the runtime and adapter pack are injected
 *   only on matched URLs; unload on navigation away."
 * - **T4** "Add a built-in profiler (`?cb_profile=1`) logging per-signal cost."
 * - **A2** "Exactly one DOM extraction per evaluation tick (asserted in tests)."
 * - **A3** "Adapter exceptions never break the host page (try/catch +
 *   kill-switch)."
 *
 * Equivalence (ADR 0010, Consequences): "Signal priorities (900 attention /
 * 700 working / 600 network) replace the extractor's implicit evaluation
 * order; the first M34 milestone must keep the two equivalent." The corpus is
 * the M26 fixture manifest (`tests/fixtures/manifest.json`).
 */

interface FixtureState {
  file: string;
  expectedStatus: string;
  expectedZipUrl: string | null;
  expectedSnippetContains: string;
}

interface FixtureManifest {
  platforms: Record<string, { liveUrl: string; states: Record<string, FixtureState> }>;
}

const MANIFEST: FixtureManifest = JSON.parse(
  readFileSync(new URL('../fixtures/manifest.json', import.meta.url), 'utf8'),
) as FixtureManifest;

function readFixture(relative: string): string {
  return readFileSync(new URL(`../fixtures/${relative}`, import.meta.url), 'utf8');
}

/** Activation URL per platform: the URL the runtime sees for that page.
 * Adapters whose `urls` narrow activation with path rules get a
 * conversation-shaped URL — the M34 runtime evaluates signals only on pages
 * the adapter actually describes, so home pages stay near-zero cost. */
function activationUrl(platformId: string): string {
  switch (platformId) {
    case 'zai':
      return 'https://chat.z.ai/c/fixture-conv';
    case 'claude':
      return 'https://claude.ai/chat/fixture-conv';
    case 'chatgpt':
      return 'https://chatgpt.com/c/fixture-conv';
    case 'perplexity':
      return 'https://www.perplexity.ai/search/fixture-conv';
    case 'mistral':
      return 'https://chat.mistral.ai/chat/fixture-conv';
    case 'grok':
      return 'https://grok.com/chat/fixture-conv';
    case 'microsoft-copilot':
      return 'https://copilot.microsoft.com/chats/fixture-conv';
    case 'google':
      return 'https://www.google.com/search?q=fixture+ai+mode&udm=50';
    case 'google-fr':
      return 'https://www.google.fr/search?q=fixture+ai+mode&udm=50';
    default:
      // M36: the google fixtures were captured without a page location;
      // the declared /search ZIP suppression is pinned separately, so the
      // harness activates the async surface like the parity suite does.
      const overrides: Record<string, string> = {
        google: 'https://www.google.com/async/folif?parity=1',
        'google-fr': 'https://www.google.fr/async/folif?parity=1',
      };
      return overrides[platformId] ?? MANIFEST.platforms[platformId]?.liveUrl ?? '';
  }
}

interface Harness {
  clock: ScriptedClock;
  observers: Array<{ root: Node; deliver: () => void; disconnected: boolean }>;
  buildEngine(opts?: Partial<ConstructorParameters<typeof SignalEngine>[0]>): SignalEngine;
}

function buildHarness(opts: Partial<ConstructorParameters<typeof SignalEngine>[0]> = {}): Harness {
  const clock = new ScriptedClock();
  const observers: Array<{ root: Node; deliver: () => void; disconnected: boolean }> = [];
  const engine = new SignalEngine({
    adapters: loadBundledAdaptersData(),
    clock,
    observerFactory: (root: Node, deliver: () => void) => {
      const record = { root, deliver, disconnected: false };
      observers.push(record);
      return {
        disconnect: () => {
          record.disconnected = true;
        },
      };
    },
    ...opts,
  });
  return {
    clock,
    observers,
    buildEngine: (extra) =>
      new SignalEngine({
        adapters: loadBundledAdaptersData(),
        clock,
        observerFactory: (root: Node, deliver: () => void) => {
          const record = { root, deliver, disconnected: false };
          observers.push(record);
          return {
            disconnect: () => {
              record.disconnected = true;
            },
          };
        },
        ...extra,
      }),
  };
}

const ENV = (platformId: string, extra: { hidden?: boolean; network?: Array<{ url: string; method: string }> } = {}) => ({
  url: activationUrl(platformId),
  hidden: extra.hidden ?? false,
  networkEvents: extra.network ?? [],
});

describe('M34 A2 — exactly one DOM extraction per evaluation tick', () => {
  it('reports a single extraction per tick and keeps the profile honest', () => {
    const { document } = parseHTML(readFixture('zai/working.html'));
    const { buildEngine } = buildHarness();
    const engine = buildEngine({ profileEnabled: true });
    const signal = engine.evaluate(document, ENV('zai'));
    expect(signal.status).toBe('working');
    expect(signal.profile?.extractions).toBe(1);
    expect(engine.lastProfile?.extractions).toBe(1);
  });
});

describe('M40 T1 — turn-anchor snapshot and streaming throttle', () => {
  it('snapshots the adapter turn anchors on the working fixture', () => {
    const { document } = parseHTML(readFixture('zai/working.html'));
    const { buildEngine } = buildHarness();
    const engine = buildEngine();
    const signal = engine.evaluate(document, ENV('zai'));
    expect(signal.turnAnchors, 'zai declares turn anchors').toBeDefined();
    expect(signal.turnAnchors?.streaming).toBe(true);
    expect(signal.turnAnchors?.composerLocked).toBe(false);
    expect(signal.turnAnchors?.assistantCount).toBe(0);
  });

  it('omits the snapshot when the adapter declares no turn anchors', () => {
    // M36 added turn markers to google; the no-anchors contract uses a
    // synthetic adapter with no `turn` block.
    const { document } = parseHTML('<main><section class="chat"></section></main>');
    const noTurn = {
      format: 'context-braid/adapter' as const,
      formatVersion: 1 as const,
      id: 'synthetic-no-turn',
      name: 'Synthetic',
      urls: [{ match: 'https://synthetic.test/*' }],
      capabilities: ['dom-state' as const],
      signals: [],
      artifacts: { allowedDownloadHosts: ['synthetic.test'] },
      health: { checks: [] },
      i18n: { displayName: 'Synthetic' },
    };
    const engine = new SignalEngine({ adapters: [noTurn] });
    const signal = engine.evaluate(document, {
      url: 'https://synthetic.test/c/1',
      hidden: false,
      networkEvents: [],
    });
    expect(signal.turnAnchors, 'no turn anchors declared').toBeUndefined();
  });

  it('throttles mutation ticks while streaming (M27 per-mutation budget)', () => {
    const { document } = parseHTML(readFixture('zai/working.html'));
    const { buildEngine, clock } = buildHarness();
    let tickRuns = 0;
    const engine = buildEngine({
      tickDelayMs: 900,
      requestIdle: (callback) => {
        tickRuns += 1;
        callback();
      },
    });
    engine.start(document, ENV('zai'));
    engine.evaluate(document, ENV('zai'));
    expect(engine.turnStreaming).toBe(true);

    engine.handleMutation();
    clock.advance(900);
    expect(tickRuns, 'the streaming floor overrides the 900 ms base delay').toBe(0);
    clock.advance(1_600);
    expect(tickRuns, 'the tick runs at the 2 500 ms streaming floor').toBe(1);
  });
});

describe('M34 T2 — TabSignal normalization', () => {
  it('emits prioritized status candidates with reasons on the zai captcha fixture', () => {
    const { document } = parseHTML(readFixture('zai/needs_attention.html'));
    const { buildEngine } = buildHarness();
    const engine = buildEngine();
    const signal = engine.evaluate(document, ENV('zai'));
    expect(signal.status).toBe('needs_attention');
    expect(signal.statusCandidates[0]).toMatchObject({
      status: 'needs_attention',
      priority: 900,
      signalId: 'captcha-challenge',
      source: 'adapter',
    });
    expect(signal.reasons.join('\n')).toContain('captcha-challenge');
    expect(signal.confidence).toBeCloseTo(0.9);
  });

  it('derives the conversation id from the adapter url-path rule', () => {
    const { document } = parseHTML(readFixture('zai/idle.html'));
    const { buildEngine } = buildHarness();
    const engine = buildEngine();
    const signal = engine.evaluate(document, ENV('zai'));
    expect(signal.conversation.id).toBe('fixture-conv');
    expect(signal.title).toBe('Fixture session — zai idle');
    expect(signal.conversation.snippet.toLowerCase()).toContain('fixture prompt for zai');
    expect(signal.conversation.snippet.length).toBeLessThanOrEqual(256);
  });

  it('orders candidates by priority with the top candidate as status', () => {
    const { document } = parseHTML(readFixture('zai/needs_attention.html'));
    const { buildEngine } = buildHarness();
    const engine = buildEngine();
    const signal = engine.evaluate(document, ENV('zai', {
      network: [{ url: 'https://chat.z.ai/api/chat/completions', method: 'POST' }],
    }));
    expect(signal.statusCandidates.map((candidate) => candidate.priority)).toEqual([900, 600]);
    expect(signal.status).toBe('needs_attention');
  });

  it('reports idle with a reason when nothing matches', () => {
    const { document } = parseHTML(readFixture('zai/idle.html'));
    const { buildEngine } = buildHarness();
    const engine = buildEngine();
    const signal = engine.evaluate(document, ENV('zai'));
    expect(signal.status).toBe('idle');
    expect(signal.statusCandidates).toHaveLength(0);
    expect(signal.confidence).toBe(0);
    expect(signal.reasons).toContain('no-signal-matched');
  });

  it('interprets the restricted condition atoms (combinators, url, title, text, visibility)', () => {
    const { document } = parseHTML(readFixture('zai/idle.html'));
    const { buildEngine } = buildHarness();
    const synthetic = [
      {
        format: 'context-braid/adapter',
        formatVersion: 1,
        id: 'synthetic',
        name: 'Synthetic',
        urls: [{ match: 'https://*.z.ai/*' }],
        capabilities: [],
        signals: [
          {
            id: 'by-title-and-url',
            priority: 800,
            status: 'working',
            when: {
              all: [
                { title: { contains: 'zai idle' } },
                { url: { part: 'path', matches: '^/c/' } },
              ],
            },
          },
          {
            id: 'by-text',
            priority: 500,
            status: 'needs_attention',
            when: { text: { selector: 'nav span', contains: 'fixture prompt' } },
          },
          {
            id: 'when-visible-only',
            priority: 700,
            status: 'working',
            when: { visibility: { state: 'visible' } },
          },
          {
            id: 'negated',
            priority: 600,
            status: 'idle',
            when: { not: { dom: { selector: '[does-not-exist-anywhere]', state: 'exists' } } },
          },
        ],
        artifacts: { allowedDownloadHosts: [] },
        health: { checks: [] },
        i18n: { displayName: 'Synthetic' },
      },
    ];
    const engine = buildEngine({ adapters: synthetic as never });
    const signal = engine.evaluate(document, ENV('zai'));
    const ids = signal.statusCandidates.map((candidate) => candidate.signalId);
    expect(ids).toContain('by-title-and-url');
    expect(ids).toContain('when-visible-only');
    expect(ids).toContain('negated');
    expect(ids).toContain('by-text');
    expect(signal.status).toBe('working');
  });

  it('treats hidden tabs through the visibility atom', () => {
    const { document } = parseHTML(readFixture('zai/idle.html'));
    const { buildEngine } = buildHarness();
    const engine = buildEngine();
    const visible = engine.evaluate(document, ENV('zai', { hidden: false }));
    const hidden = engine.evaluate(document, ENV('zai', { hidden: true }), { force: true });
    expect(visible.reasons.join(' ')).not.toContain('visibility:hidden');
    expect(hidden.reasons.join(' ')).toContain('visibility:hidden');
  });
});

describe('M34 T1 — adapter-driven working signal over the network atom', () => {
  it('marks a streaming zai page working from the generation-request signal', () => {
    const { document } = parseHTML(readFixture('zai/idle.html'));
    const { buildEngine } = buildHarness();
    const engine = buildEngine();
    const signal = engine.evaluate(document, ENV('zai', {
      network: [{ url: 'https://chat.z.ai/api/chat/completions', method: 'POST' }],
    }));
    const candidate = signal.statusCandidates.find((entry) => entry.signalId === 'generation-request');
    expect(candidate).toMatchObject({ status: 'working', priority: 600, source: 'adapter' });
    expect(signal.status).toBe('working');
  });
});

/** M36: the google fixtures were captured without a page location; the
 * declared /search ZIP suppression is pinned by the parity suite, so the
 * equivalence loop activates the async surface like it does. */
const PARITY_URLS: Record<string, string> = {
  google: 'https://www.google.com/async/folif?parity=1',
  'google-fr': 'https://www.google.fr/async/folif?parity=1',
};

describe('M34 equivalence — the runtime and the extractor agree on the M26 corpus', () => {
  for (const [platformId, platform] of Object.entries(MANIFEST.platforms)) {
    for (const [stateName, state] of Object.entries(platform.states)) {
      it(`${platformId}/${stateName} → ${state.expectedStatus}`, () => {
        const { document } = parseHTML(readFixture(state.file));
        const { buildEngine } = buildHarness();
        const engine = buildEngine();
        // M36: the captured fixtures record states without a page location;
        // the declared google /search ZIP suppression is pinned in the parity
        // suite, so the equivalence loop evaluates on the async surface.
        const envUrl = PARITY_URLS[platformId] ?? ENV(platformId).url;
        const signal = engine.evaluate(document, { ...ENV(platformId), url: envUrl });
        expect(signal.status).toBe(state.expectedStatus);
        expect(signal.status).toBe(extractPageState(document).status);
        expect(signal.conversation.snippet.toLowerCase()).toContain(state.expectedSnippetContains);

        const engineKeys = signal.artifacts.targets.map((target: TabSignalArtifactTarget) => target.key);
        expect(engineKeys).toEqual(findZipDownloadTargets(document).map((target) => target.key));
        if (state.expectedZipUrl !== null) {
          expect(signal.artifacts.zipDownloadUrl).toBe(state.expectedZipUrl);
        } else {
          expect(signal.artifacts.zipDownloadUrl ?? null).toBeNull();
        }
      });
    }
  }
});

describe('M34 T1 — scoped MutationObserver roots chosen by the adapter', () => {
  it('arms one observer rooted at the common ancestor of the adapter anchors', () => {
    const { document } = parseHTML(readFixture('zai/needs_attention.html'));
    const { buildEngine, observers } = buildHarness();
    const engine = buildEngine();
    engine.start(document, ENV('zai'));
    expect(observers).toHaveLength(1);
    const root = observers[0]?.root as HTMLElement;
    expect(root.tagName).toBe('SECTION');
    expect(document.body.contains(root)).toBe(true);

    observers[0]?.deliver();
    // The mutation schedules a debounced tick on the injected clock.
    expect(engine.currentTickDelayMs()).toBeGreaterThan(0);
  });

  it('falls back to the body root when the adapter has no anchors, and says so', () => {
    const bare = {
      format: 'context-braid/adapter',
      formatVersion: 1,
      id: 'bare',
      name: 'Bare',
      urls: [{ match: 'https://*.z.ai/*' }],
      capabilities: [],
      signals: [],
      artifacts: { allowedDownloadHosts: [] },
      health: { checks: [] },
      i18n: { displayName: 'Bare' },
    };
    const { document } = parseHTML(readFixture('zai/idle.html'));
    const { buildEngine, observers } = buildHarness();
    const engine = buildEngine({ adapters: [bare as never] });
    const signal = engine.evaluate(document, ENV('zai'));
    expect(signal.reasons).toContain('observer-scope:body-fallback');
    engine.start(document, ENV('zai'));
    expect(observers).toHaveLength(1);
    expect((observers[0]?.root as HTMLElement | undefined)?.tagName).toBe('BODY');
  });
});

describe('M34 T1 — hard per-tick budget with automatic back-off', () => {
  it('flags the tick over budget, doubles the next delay and recovers', () => {
    const { document } = parseHTML(readFixture('zai/working.html'));
    let reads: number[] = [];
    const performanceNow = () => (reads.length > 0 ? (reads.shift() as number) : 0);
    const { buildEngine, clock, observers } = buildHarness();
    const engine = buildEngine({ budgetMs: 2, performanceNow, tickDelayMs: 900 });
    reads = [0, 5];
    const signal = engine.evaluate(document, ENV('zai'));
    expect(engine.lastProfile?.overBudget).toBe(true);
    expect(engine.currentTickDelayMs()).toBe(1800);

    // A cheap tick resets the back-off.
    reads = [10, 11];
    engine.evaluate(document, ENV('zai'), { force: true });
    expect(engine.lastProfile?.overBudget).toBe(false);
    expect(engine.currentTickDelayMs()).toBe(900);
    void signal;
    void clock;
    void observers;
  });
});

describe('M34 A3 — adapter exceptions never break the host page', () => {
  it('kills a throwing adapter, keeps the baseline working and never throws', () => {
    const broken = {
      format: 'context-braid/adapter',
      formatVersion: 1,
      id: 'broken',
      name: 'Broken',
      urls: [{ match: 'https://*.z.ai/*' }],
      capabilities: [],
      signals: [
        {
          id: 'explodes',
          priority: 950,
          status: 'working',
          when: { dom: { selector: "input[value='" } },
        },
      ],
      artifacts: { allowedDownloadHosts: [] },
      health: { checks: [] },
      i18n: { displayName: 'Broken' },
    };
    const { document } = parseHTML(readFixture('zai/needs_attention.html'));
    const { buildEngine } = buildHarness();
    const engine = buildEngine({ adapters: [broken as never] });
    const signal = engine.evaluate(document, ENV('zai'));
    // The throwing signal is killed; the platform adapter + baseline still answer.
    expect(signal.reasons.join('\n')).toContain('adapter-killed:broken');
    expect(signal.statusCandidates.every((candidate) => candidate.signalId !== 'explodes')).toBe(true);
    expect(signal.status).toBe('needs_attention');

    const second = engine.evaluate(document, ENV('zai'), { force: true });
    expect(second.reasons.join('\n')).toContain('adapter-killed:broken');
    expect(second.status).toBe('needs_attention');
  });
});

describe('M34 T4 — built-in profiler logs per-signal cost', () => {
  it('emits one profile entry per tick when enabled and none when disabled', () => {
    const { document } = parseHTML(readFixture('zai/needs_attention.html'));
    const entries: TabSignalProfile[] = [];
    const { buildEngine } = buildHarness();
    const engine = buildEngine({ profileEnabled: true, profileSink: (entry) => entries.push(entry) });
    engine.evaluate(document, ENV('zai'));
    expect(entries).toHaveLength(1);
    const entry = entries[0] as {
      event: string;
      extractions: number;
      totalMs: number;
      signals: Array<{ signalId: string; costMs: number }>;
    };
    expect(entry.event).toBe('tick');
    expect(entry.extractions).toBe(1);
    expect(entry.signals.length).toBeGreaterThan(0);
    for (const perSignal of entry.signals) {
      expect(perSignal.signalId.length).toBeGreaterThan(0);
      expect(perSignal.costMs).toBeGreaterThanOrEqual(0);
    }

    const quiet: TabSignalProfile[] = [];
    const silent = buildEngine({ profileEnabled: false, profileSink: (e) => quiet.push(e) });
    const signal = silent.evaluate(document, ENV('zai'), { force: true });
    expect(signal.profile).toBeUndefined();
    expect(quiet).toHaveLength(0);
  });
});

describe('M34 T3 — lazy loading: injected only on matched URLs, unloaded on navigation away', () => {
  it('stays inactive and arms no observer on an unmatched URL', () => {
    const { document } = parseHTML(readFixture('zai/idle.html'));
    const { buildEngine, observers } = buildHarness();
    const engine = buildEngine();
    engine.start(document, { url: 'https://example.com/unrelated', hidden: false, networkEvents: [] });
    expect(engine.state).toBe('inactive');
    expect(engine.activeAdapterId).toBeNull();
    expect(observers).toHaveLength(0);
  });

  it('unloads on navigation away and reloads on navigation back', () => {
    const { document } = parseHTML(readFixture('zai/idle.html'));
    let currentUrl = activationUrl('zai');
    const { buildEngine, observers } = buildHarness();
    const engine = buildEngine({ locationHref: () => currentUrl });
    engine.start(document, { url: currentUrl, hidden: false, networkEvents: [] });
    expect(engine.state).toBe('active');
    expect(engine.activeAdapterId).toBe('zai');

    currentUrl = 'https://example.com/away';
    engine.pollNavigation();
    expect(engine.state).toBe('inactive');
    expect(engine.activeAdapterId).toBeNull();
    expect(observers.every((observer) => observer.disconnected)).toBe(true);

    currentUrl = activationUrl('zai');
    engine.pollNavigation();
    expect(engine.state).toBe('active');
    expect(observers.some((observer) => !observer.disconnected)).toBe(true);
  });

  it('arms and drives the debounced tick loop through the injected clock', () => {
    const { document } = parseHTML(readFixture('zai/working.html'));
    const { buildEngine, clock } = buildHarness();
    const engine = buildEngine();
    const received: TabSignal[] = [];
    engine.onSignal((signal) => received.push(signal));
    engine.start(document, ENV('zai'));
    expect(received).toHaveLength(0);

    engine.handleMutation();
    clock.advance(1000);
    expect(received).toHaveLength(1);
    expect(received[0]?.status).toBe('working');
  });
});

describe('M34 — send-dedup parity with the legacy content script', () => {
  it('suppresses an identical signal inside the resend window unless forced', () => {
    const { document } = parseHTML(readFixture('zai/idle.html'));
    const { buildEngine } = buildHarness();
    const engine = buildEngine();
    const received: TabSignal[] = [];
    engine.onSignal((signal) => received.push(signal));
    engine.evaluate(document, ENV('zai'));
    engine.evaluate(document, ENV('zai'));
    expect(received).toHaveLength(1);
    engine.evaluate(document, ENV('zai'), { force: true });
    expect(received).toHaveLength(2);
  });
});

describe('M34 — the bundled adapter corpus validates before use (INV-11)', () => {
  it('loads every bundled adapter through the browser-safe loader', () => {
    expect(loadBundledAdaptersData().map((adapter) => adapter.id).sort()).toEqual([
      'chatgpt',
      'claude',
      'codex',
      'deepseek',
      'devin',
      'gemini',
      'github-copilot',
      'google',
      'google-fr',
      'grok',
      'jules',
      'microsoft-copilot',
      'mistral',
      'perplexity',
      'qwen',
      'zai',
    ]);
  });
});
