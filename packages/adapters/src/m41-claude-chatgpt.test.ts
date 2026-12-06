/**
 * M41 — Adapters wave 1: Claude and ChatGPT (`docs/milestones/M41.md`).
 *
 * Milestone acceptance criterion pinned here (quote for plan-fidelity):
 * - **M41 T1** — "Write adapters, fixtures, brand icons, registry entries
 *   and notification strings for claude.ai and chatgpt.com (including
 *   projects, artifacts, code interpreter/file outputs, 'needs approval/
 *   limit reached' states)."
 * - **M41 T3** — "Handle login walls, captcha/challenge, rate-limit banners
 *   as `needs_attention` kinds."
 *
 * The wave-1 platforms ship as pure adapter.json v1 manifests (D-07: data
 * only, no hook escape hatch). Fixture-level assertions for A1 live with the
 * extension harness (`packages/extension/tests/unit/m41_wave1.test.ts`).
 */
import { describe, expect, it } from 'vitest';
import { ADAPTER_IDS, loadBundledAdapter, loadBundledAdapters } from './bundled.ts';
import { lintAdapter } from './lint.ts';
import { validateAdapter } from './validate.ts';

const WAVE_1 = ['claude', 'chatgpt'] as const;

describe('M41 T1 — wave-1 adapters ship for claude.ai and chatgpt.com', () => {
  it('bundles an adapter for each wave-1 platform (T1)', () => {
    for (const id of WAVE_1) {
      expect(ADAPTER_IDS, `adapter ${id} must be bundled`).toContain(id);
    }
  });

  it('validates and lints every wave-1 manifest with zero issues', () => {
    for (const [id, manifest] of loadBundledAdapters()) {
      if (!WAVE_1.includes(id as (typeof WAVE_1)[number])) continue;
      expect(validateAdapter(manifest), `adapter ${id} structure`).toEqual([]);
      const errors = lintAdapter(manifest).filter((f) => f.severity === 'error');
      expect(errors, `adapter ${id} must lint clean`).toEqual([]);
    }
  });

  it('expresses both products without the hook escape hatch (D-07)', () => {
    for (const id of WAVE_1) {
      expect(loadBundledAdapter(id).hooks ?? [], `adapter ${id}`).toEqual([]);
    }
  });

  it('covers the products against their registry hosts (T1)', () => {
    expect(loadBundledAdapter('claude').urls.map((u) => u.match)).toContain('https://claude.ai/*');
    const chatgptMatches = loadBundledAdapter('chatgpt').urls.map((u) => u.match);
    expect(chatgptMatches).toContain('https://chatgpt.com/*');
  });

  it('covers projects/artifacts/file outputs in the artifact rules (T1)', () => {
    for (const id of WAVE_1) {
      const artifacts = loadBundledAdapter(id).artifacts;
      expect(artifacts.downloadSelectors?.length ?? 0, `adapter ${id} download selectors`).toBeGreaterThan(0);
      expect(artifacts.allowedDownloadHosts.length, `adapter ${id} download hosts`).toBeGreaterThan(0);
    }
  });

  it('maps login walls, rate-limit banners and error banners onto needs_attention kinds (T3)', () => {
    for (const id of WAVE_1) {
      const manifest = loadBundledAdapter(id);
      const statuses = manifest.signals.flatMap((s) => (s.status ? [s.status] : []));
      expect(statuses, `adapter ${id} working`).toContain('working');
      expect(statuses, `adapter ${id} needs_attention`).toContain('needs_attention');
      const attentionIds = manifest.signals
        .filter((s) => s.status === 'needs_attention')
        .map((s) => s.id);
      expect(attentionIds.some((signal) => signal.includes('login')), `adapter ${id} login wall`).toBe(true);
      expect(attentionIds.some((signal) => signal.includes('limit')), `adapter ${id} rate limit`).toBe(true);
      expect(attentionIds.some((signal) => signal.includes('error')), `adapter ${id} error banner`).toBe(true);
      // The needs-attention kinds carry the 900 attention priority (ADR 0010).
      for (const signal of manifest.signals.filter((s) => s.status === 'needs_attention')) {
        expect(signal.priority, `adapter ${id} signal ${signal.id}`).toBe(900);
      }
    }
  });

  it('carries health checks so the M37 canaries cover the new platforms (T1)', () => {
    for (const id of WAVE_1) {
      const checks = loadBundledAdapter(id).health.checks;
      expect(checks.length, `adapter ${id} health checks`).toBeGreaterThan(0);
    }
  });

  it('declares streaming turn anchors (M40 seam) for both products', () => {
    for (const id of WAVE_1) {
      const streaming = loadBundledAdapter(id).turn?.streaming ?? [];
      expect(streaming.length, `adapter ${id} streaming anchors`).toBeGreaterThan(0);
    }
  });
});
