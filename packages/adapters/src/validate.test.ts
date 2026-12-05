/**
 * M33 — Adapter SDK: structural validation of `adapter.json` v1 manifests
 * (`docs/milestones/M33.md` T3: "JSON Schema + validator").
 *
 * The validator is the contract that keeps adapters data-only (INV-11 /
 * decision D-07): every field must be one of the declared v1 shapes, any
 * unknown field or unbounded structure is rejected before it can ever reach
 * a runtime (M34).
 */
import { describe, expect, it } from 'vitest';
import { validateAdapter } from './validate.ts';
import type { AdapterManifest } from './types.ts';

/** A minimal, fully valid v1 manifest used as the base for mutation tests. */
function baseManifest(): AdapterManifest {
  return {
    format: 'context-braid/adapter',
    formatVersion: 1,
    id: 'example',
    name: 'Example Agent',
    urls: [{ match: 'https://example.ai/*' }],
    capabilities: ['dom-state'],
    signals: [
      {
        id: 'working',
        priority: 100,
        status: 'working',
        when: { dom: { selector: "button[aria-label='Stop']" } },
      },
    ],
    artifacts: { allowedDownloadHosts: ['example.ai'] },
    health: {
      checks: [
        {
          id: 'composer',
          selector: "[contenteditable='true']",
          expect: 'present',
          description: 'composer present',
        },
      ],
    },
    i18n: { displayName: 'Example Agent' },
  };
}

describe('validateAdapter (adapter.json v1)', () => {
  it('accepts a minimal manifest with zero issues', () => {
    expect(validateAdapter(baseManifest())).toEqual([]);
  });

  it('rejects unknown top-level fields (adapters are data, INV-11)', () => {
    const manifest = { ...baseManifest(), exec: 'console.log(1)' } as unknown as AdapterManifest;
    const issues = validateAdapter(manifest);
    expect(issues.some((i) => i.code === 'unknown-field' && i.path === 'exec')).toBe(true);
  });

  it('rejects unknown fields nested inside signals', () => {
    const manifest = baseManifest();
    (manifest.signals[0] as unknown as Record<string, unknown>)['onclick'] = 'alert(1)';
    const issues = validateAdapter(manifest);
    expect(issues.some((i) => i.code === 'unknown-field' && i.path === 'signals[0].onclick')).toBe(
      true,
    );
  });

  it('requires format, formatVersion, id, name, urls, capabilities, signals, artifacts, health, i18n', () => {
    const manifest = {} as unknown as AdapterManifest;
    const codes = validateAdapter(manifest).map((i) => i.code);
    for (const field of [
      'format',
      'formatVersion',
      'id',
      'name',
      'urls',
      'capabilities',
      'signals',
      'artifacts',
      'health',
      'i18n',
    ]) {
      expect(codes).toContain(`missing-${field}`);
    }
  });

  it('enforces the canonical platform id syntax', () => {
    const manifest = { ...baseManifest(), id: 'Example Agent!' };
    expect(validateAdapter(manifest).some((i) => i.code === 'invalid-id')).toBe(true);
  });

  it('requires at least one URL and one capability', () => {
    const manifest = { ...baseManifest(), urls: [], capabilities: [] };
    const codes = validateAdapter(manifest).map((i) => i.code);
    expect(codes).toContain('empty-urls');
    expect(codes).toContain('empty-capabilities');
  });

  it('caps structure size (depth and node budget)', () => {
    const manifest = baseManifest();
    let cond: Record<string, unknown> = { dom: { selector: 'a[href]' } };
    for (let i = 0; i < 10; i += 1) {
      cond = { not: cond };
    }
    (manifest.signals[0] as unknown as { when: unknown }).when = cond;
    const issues = validateAdapter(manifest);
    expect(issues.some((i) => i.code === 'expression-too-deep')).toBe(true);
  });

  it('rejects non-https match patterns', () => {
    const manifest = { ...baseManifest(), urls: [{ match: 'http://example.ai/*' }] };
    expect(validateAdapter(manifest).some((i) => i.code === 'match-pattern-invalid')).toBe(true);
  });

  it('reports invalid regexes in url-path conversation rules as errors', () => {
    const manifest = baseManifest();
    manifest.conversation = {
      id: { from: 'url-path', pattern: '^/c/([a-z+' },
    };
    const issues = validateAdapter(manifest);
    expect(issues.some((i) => i.code === 'invalid-regex')).toBe(true);
  });

  it('validates hook declarations as integrity triples only (no inline code)', () => {
    const manifest = baseManifest();
    manifest.hooks = [{ module: 'ok-hook', sha256: 'zz', reason: '' }];
    const codes = validateAdapter(manifest).map((i) => i.code);
    expect(codes).toContain('invalid-hook-sha256');
    expect(codes).toContain('empty-hook-reason');
  });
});
