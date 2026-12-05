/**
 * M33 — Adapter SDK: the bundled declarative adapters for the platforms the
 * extension serves today (`docs/milestones/M33.md` T1, prototypes consumed by
 * the port wave in M36).
 *
 * Milestone acceptance criterion pinned here (quote for plan-fidelity):
 * - **M33 A1** — "Schema and linter exist; the five current platforms are
 *   expressible without hooks (proved by prototypes in M36)."
 *
 * Expressibility is proved by shipping every current platform as a pure
 * adapter.json v1 manifest that passes both the validator and the linter with
 * zero error findings — and by asserting none of them needs the hook escape
 * hatch.
 */
import { describe, expect, it } from 'vitest';
import { ADAPTER_IDS, loadBundledAdapter, loadBundledAdapters } from './bundled.ts';
import { lintAdapter } from './lint.ts';
import { validateAdapter } from './validate.ts';

const FIVE_CURRENT_PLATFORMS = ['zai', 'qwen', 'gemini', 'google', 'deepseek'] as const;

describe('bundled adapters — M33 A1', () => {
  it('ships every one of the five current platforms (plus the google-fr variant)', () => {
    for (const id of FIVE_CURRENT_PLATFORMS) {
      expect(ADAPTER_IDS).toContain(id);
    }
    expect(ADAPTER_IDS).toContain('google-fr');
    expect(ADAPTER_IDS.length).toBeGreaterThanOrEqual(5);
  });

  it('validates every bundled manifest with zero issues', () => {
    for (const [id, manifest] of loadBundledAdapters()) {
      expect(validateAdapter(manifest), `adapter ${id}`).toEqual([]);
    }
  });

  it('lints every bundled manifest with zero error findings', () => {
    for (const [id, manifest] of loadBundledAdapters()) {
      const errors = lintAdapter(manifest).filter((f) => f.severity === 'error');
      expect(errors, `adapter ${id} must lint clean`).toEqual([]);
    }
  });

  it('expresses all five platforms without the hook escape hatch (A1)', () => {
    for (const [id, manifest] of loadBundledAdapters()) {
      expect(manifest.hooks ?? [], `adapter ${id} must not need hooks`).toEqual([]);
    }
  });

  it('maps a working and a needs-attention status signal per interactive platform', () => {
    for (const id of ['zai', 'qwen', 'deepseek'] as const) {
      const manifest = loadBundledAdapter(id);
      const statuses = manifest.signals.flatMap((s) => (s.status ? [s.status] : []));
      expect(statuses, `adapter ${id}`).toContain('working');
      expect(statuses, `adapter ${id}`).toContain('needs_attention');
    }
  });

  it('grounds z.ai artifact rules in the audited code (isDirectZipDownloadUrl)', () => {
    const zai = loadBundledAdapter('zai');
    expect(zai.permissions?.privateApi?.used).toBe(true);
    expect(zai.permissions?.privateApi?.justification ?? '').toContain('H-012');
    expect(zai.artifacts.pathDenyPrefixes).toEqual(['/home/', '/workspace/', '/c/']);
  });

  it('carries the z.ai conversation id rule from the audited /c/ route', () => {
    const zai = loadBundledAdapter('zai');
    expect(zai.conversation?.id).toEqual({
      from: 'url-path',
      pattern: '^/c/([^/?#]+)',
      group: 1,
    });
  });

  it('carries the Google AI Mode network signals (/async/folif|folic)', () => {
    const google = loadBundledAdapter('google');
    const urls = google.signals
      .filter((s) => 'network' in s.when)
      .map((s) => (s.when as { network: { urlContains: string } }).network.urlContains);
    expect(urls).toContain('/async/folif');
    expect(urls).toContain('/async/folic');
  });
});
