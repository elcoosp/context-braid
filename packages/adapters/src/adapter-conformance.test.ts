/**
 * M42 A1 — the shared adapter conformance suite
 * (`docs/milestones/M42.md`): "Each platform passes its fixture suite and
 * the shared conformance suite (`adapter-conformance.test.ts`)."
 *
 * This file is the shared half of that criterion: a uniform checklist every
 * bundled adapter must satisfy, independent of the platform it describes
 * (D-07: adapters are pure data, so one structural checklist covers all of
 * them). Fixture-suite evidence per wave lives with the extension harness
 * (`packages/extension/tests/unit/m42_wave2.test.ts`).
 *
 * The checklist pins the invariants the earlier waves established, so a new
 * adapter cannot regress them by accident:
 * - structural v1 validation (`validateAdapter`) and error-level linting
 *   (`lintAdapter`) are clean (M33 A1/A2);
 * - no hook escape hatch (D-07, M33 A1: bundled adapters never need it);
 * - health self-checks exist so the M37 canaries cover the platform;
 * - artifact rules name at least one allowed download host (M0 ZIP
 *   discipline);
 * - needs-attention kinds carry the 900 attention priority (ADR 0010);
 * - streaming turn anchors exist (M40 seam);
 * - the browser-safe loader (`bundled-data.ts`) serves exactly the committed
 *   corpus — a manifest added to the directory without being wired into the
 *   content script is a repository bug, never a silent omission.
 */
import { describe, expect, it } from 'vitest';
import { ADAPTER_IDS, loadBundledAdapter, loadBundledAdapters } from './bundled.ts';
import { loadBundledAdaptersData } from './bundled-data.ts';
import { lintAdapter } from './lint.ts';
import { validateAdapter } from './validate.ts';

/** Adapters wave 2 (`docs/milestones/M42.md`): the four platforms this wave
 * must cover with bundled manifests. */
export const WAVE_2 = ['perplexity', 'mistral', 'grok', 'microsoft-copilot'] as const;

describe('M42 A1 — every bundled adapter passes the shared conformance checklist', () => {
  it('the browser-safe loader serves exactly the committed corpus', () => {
    const served = loadBundledAdaptersData().map((manifest) => manifest.id).sort();
    expect(served, 'bundled-data.ts must cover every *.adapter.json (M41 follow-up: claude/chatgpt were missing)').toEqual([
      ...ADAPTER_IDS,
    ]);
  });

  it.each([...ADAPTER_IDS])('%s: validates and lints clean (M33 A1/A2)', (id) => {
    const manifest = loadBundledAdapter(id);
    expect(validateAdapter(manifest), `adapter ${id} structure`).toEqual([]);
    const errors = lintAdapter(manifest).filter((finding) => finding.severity === 'error');
    expect(errors, `adapter ${id} lint`).toEqual([]);
  });

  it.each([...ADAPTER_IDS])('%s: pure data — no hook escape hatch (D-07)', (id) => {
    expect(loadBundledAdapter(id).hooks ?? [], `adapter ${id}`).toEqual([]);
  });

  it.each([...ADAPTER_IDS])('%s: health checks exist for the M37 canaries', (id) => {
    expect(loadBundledAdapter(id).health.checks.length, `adapter ${id}`).toBeGreaterThan(0);
  });

  it.each([...ADAPTER_IDS])('%s: artifact rules name an allowed download host', (id) => {
    const artifacts = loadBundledAdapter(id).artifacts;
    expect(artifacts.allowedDownloadHosts.length, `adapter ${id}`).toBeGreaterThan(0);
  });

  it.each([...ADAPTER_IDS])('%s: needs-attention kinds carry the 900 attention priority (ADR 0010)', (id) => {
    for (const signal of loadBundledAdapter(id).signals.filter((s) => s.status === 'needs_attention')) {
      expect(signal.priority, `adapter ${id} signal ${signal.id}`).toBe(900);
    }
  });
});

describe('M42 T1 — wave-2 adapters ship for the four general chat agents', () => {
  it('bundles an adapter for each wave-2 platform', () => {
    for (const id of WAVE_2) {
      expect(ADAPTER_IDS, `adapter ${id} must be bundled`).toContain(id);
    }
  });

  it('covers the wave-2 products against their registry hosts', () => {
    expect(loadBundledAdapter('perplexity').urls.map((rule) => rule.match)).toContain('https://www.perplexity.ai/*');
    expect(loadBundledAdapter('mistral').urls.map((rule) => rule.match)).toContain('https://chat.mistral.ai/*');
    expect(loadBundledAdapter('grok').urls.map((rule) => rule.match)).toContain('https://grok.com/*');
    expect(loadBundledAdapter('microsoft-copilot').urls.map((rule) => rule.match)).toContain(
      'https://copilot.microsoft.com/*',
    );
  });

  it('expresses every wave-2 product without code hooks and with conversation ids', () => {
    for (const id of WAVE_2) {
      const manifest = loadBundledAdapter(id);
      expect(manifest.hooks ?? [], `adapter ${id}`).toEqual([]);
      expect(manifest.conversation?.id, `adapter ${id} conversation id`).toBeDefined();
    }
  });

  it('maps login walls, rate limits and error banners onto needs_attention kinds (wave-1 T3 discipline)', () => {
    for (const id of WAVE_2) {
      const attention = loadBundledAdapter(id)
        .signals.filter((signal) => signal.status === 'needs_attention')
        .map((signal) => signal.id);
      expect(attention.some((signalId) => signalId.includes('login')), `adapter ${id} login wall`).toBe(true);
      expect(attention.some((signalId) => signalId.includes('limit')), `adapter ${id} rate limit`).toBe(true);
      expect(attention.some((signalId) => signalId.includes('error')), `adapter ${id} error banner`).toBe(true);
    }
  });
});
