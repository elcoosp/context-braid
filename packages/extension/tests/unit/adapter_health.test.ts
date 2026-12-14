import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { parseHTML } from 'linkedom';
import { loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import { ScriptedClock } from '@context-braid/testkit';
import { SignalEngine } from '../../src/core/signal_engine';
import type { SignalEnvironment } from '../../src/core/tab_signal';

/**
 * M37 — adapter health checks and selector-rot detection
 * (`docs/milestones/M37.md`).
 *
 * The acceptance criteria pinned here, quoted from the roadmap:
 *
 * - **T1** "Each adapter declares canary assertions (e.g. composer exists,
 *   message list exists); runtime computes `adapter_health:
 *   ok | degraded | blind` and exposes it in the tab signal."
 * - **A1** "Simulated DOM change flips health to `degraded` within 10 s and
 *   the UI shows it." (the UI half is pinned by the Raycast suite; this file
 *   pins the engine's flip inside one debounce tick — well under 10 s.)
 * - **INV-15** — the honest-state rule: blind is never reported as idle.
 */

function readFixture(relative: string): string {
  return readFileSync(new URL(`../fixtures/${relative}`, import.meta.url), 'utf8');
}

const ENV = (url: string, extra: { hidden?: boolean } = {}): SignalEnvironment => ({
  url,
  hidden: extra.hidden ?? false,
  networkEvents: [],
});

const ZAI_URL = 'https://chat.z.ai/c/fixture-conv';

describe('M37 T1 — the runtime computes adapter_health from the adapter canaries', () => {
  it('reports ok when every canary assertion holds', () => {
    const { document } = parseHTML(readFixture('zai/working.html'));
    const engine = new SignalEngine({
      adapters: loadBundledAdaptersData(),
      clock: new ScriptedClock(),
    });
    const signal = engine.evaluate(document, ENV(ZAI_URL));
    expect(signal.adapterHealth).toMatchObject({
      adapterId: 'zai',
      state: 'ok',
      failedChecks: [],
    });
  });

  it('reports blind when every canary of the adapter rots away', () => {
    const { document } = parseHTML(readFixture('zai/needs_attention.html'));
    // Simulated selector rot (M37 A1): the vendor removes the bubble anchor
    // the z.ai canary asserts on.
    document.querySelector('[data-user-bubble="true"]')?.remove();
    const engine = new SignalEngine({
      adapters: loadBundledAdaptersData(),
      clock: new ScriptedClock(),
    });
    const signal = engine.evaluate(document, ENV(ZAI_URL));
    expect(signal.adapterHealth).toMatchObject({
      adapterId: 'zai',
      state: 'blind',
      failedChecks: ['prompt-bubble'],
    });
    // INV-15: blind is an honest state, never presented as idle.
    expect(signal.reasons.join('\n')).toContain('adapter-health:blind');
  });

  it('reports degraded when only some canaries fail, with the failed ids', () => {
    const { document } = parseHTML(readFixture('zai/idle.html'));
    const twoCanaries = [
      {
        format: 'context-braid/adapter',
        formatVersion: 1,
        id: 'synthetic',
        name: 'Synthetic',
        urls: [{ match: 'https://*.z.ai/*' }],
        capabilities: [],
        signals: [],
        artifacts: { allowedDownloadHosts: [] },
        health: {
          checks: [
            { id: 'prompt-bubble', selector: '[data-user-bubble="true"]', expect: 'present' },
            // M26 T1 regeneration note: the mock corpus renders the shared
            // composer zone on every page, so the degraded canary targets a
            // selector the corpus genuinely lacks.
            { id: 'composer', selector: 'textarea[mock-canary-absent]', expect: 'present' },
            { id: 'gone-banner', selector: '[does-not-exist-anywhere]', expect: 'missing' },
          ],
        },
        i18n: { displayName: 'Synthetic' },
      },
    ];
    const engine = new SignalEngine({
      adapters: twoCanaries as never,
      clock: new ScriptedClock(),
    });
    const signal = engine.evaluate(document, ENV(ZAI_URL));
    expect(signal.adapterHealth).toMatchObject({
      adapterId: 'synthetic',
      state: 'degraded',
      failedChecks: ['composer'],
    });
    expect(signal.reasons.join('\n')).toContain('health-check-failed:composer');
  });

  it('flips to degraded within one debounce tick after the DOM change (A1)', () => {
    const { document } = parseHTML(readFixture('zai/working.html'));
    const clock = new ScriptedClock();
    const observers: Array<{ deliver: () => void }> = [];
    const engine = new SignalEngine({
      adapters: loadBundledAdaptersData(),
      clock,
      observerFactory: (_root: Node, deliver: () => void) => {
        observers.push({ deliver });
        return { disconnect: () => {} };
      },
    });
    const received: Array<{ adapterHealth?: { state: string } }> = [];
    engine.onSignal((signal) => received.push(signal));
    engine.start(document, ENV(ZAI_URL));

    // The vendor ships a redesign: the canary anchor disappears, the observer
    // fires, and the very next tick reports the rot — 900 ms, not 10 s.
    document.querySelector('[data-user-bubble="true"]')?.remove();
    observers[0]?.deliver();
    clock.advance(10_000);
    const latest = received.at(-1);
    expect(latest?.adapterHealth?.state).toBe('blind');
  });

  it('reports blind for a killed adapter: a throwing adapter cannot read the page', () => {
    const { document } = parseHTML(readFixture('zai/needs_attention.html'));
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
      health: { checks: [{ id: 'bubble', selector: '[data-user-bubble="true"]' }] },
      i18n: { displayName: 'Broken' },
    };
    const engine = new SignalEngine({
      adapters: [broken as never],
      clock: new ScriptedClock(),
    });
    const signal = engine.evaluate(document, ENV(ZAI_URL));
    expect(signal.adapterHealth).toMatchObject({
      adapterId: 'broken',
      state: 'blind',
      failedChecks: ['adapter-killed'],
    });
  });

  it('evaluates canaries on hidden tabs too (health is about readability, not focus)', () => {
    const { document } = parseHTML(readFixture('zai/working.html'));
    const engine = new SignalEngine({
      adapters: loadBundledAdaptersData(),
      clock: new ScriptedClock(),
    });
    const signal = engine.evaluate(document, ENV(ZAI_URL, { hidden: true }));
    expect(signal.adapterHealth?.state).toBe('ok');
  });
});
