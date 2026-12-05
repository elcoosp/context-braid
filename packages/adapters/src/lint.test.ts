/**
 * M33 — Adapter SDK: semantic lint rules (`docs/milestones/M33.md` T3: "an
 * adapter linter (`pnpm adapter:lint`)").
 *
 * Milestone acceptance criterion pinned here (quote for plan-fidelity):
 * - **M33 A2** — "Linter rejects selectors that are too broad (`*`, `div`)
 *   and adapters lacking health checks."
 */
import { describe, expect, it } from 'vitest';
import { lintAdapter } from './lint.ts';
import { validateAdapter } from './validate.ts';
import type { AdapterManifest } from './types.ts';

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

describe('lintAdapter — M33 A2', () => {
  it('rejects the universal selector (*) as too broad', () => {
    const manifest = baseManifest();
    (manifest.signals[0].when as { dom: { selector: string } }).dom.selector = '*';
    const findings = lintAdapter(manifest);
    expect(
      findings.some(
        (f) => f.rule === 'selector-too-broad' && f.severity === 'error' && f.selector === '*',
      ),
    ).toBe(true);
  });

  it('rejects bare element selectors like div or span as too broad', () => {
    const manifest = baseManifest();
    manifest.artifacts.downloadSelectors = ['div', 'span', "a[href$='.zip']"];
    const findings = lintAdapter(manifest);
    const rejected = findings
      .filter((f) => f.rule === 'selector-too-broad')
      .map((f) => f.selector);
    expect(rejected).toContain('div');
    expect(rejected).toContain('span');
    expect(rejected).not.toContain("a[href$='.zip']");
  });

  it('rejects adapters whose health block has no checks', () => {
    const manifest = baseManifest();
    manifest.health = { checks: [] };
    const findings = lintAdapter(manifest);
    expect(
      findings.some((f) => f.rule === 'health-check-missing' && f.severity === 'error'),
    ).toBe(true);
  });

  it('rejects health checks that use too-broad selectors', () => {
    const manifest = baseManifest();
    manifest.health.checks[0].selector = 'div';
    expect(lintAdapter(manifest).some((f) => f.rule === 'selector-too-broad')).toBe(true);
  });

  it('rejects signal priorities outside 0..1000', () => {
    const manifest = baseManifest();
    manifest.signals[0].priority = 1001;
    expect(lintAdapter(manifest).some((f) => f.rule === 'priority-out-of-range')).toBe(true);
  });

  it('rejects unjustified private-API use (M0 H-012 / INV-09)', () => {
    const manifest = baseManifest();
    manifest.permissions = { privateApi: { used: true } };
    expect(lintAdapter(manifest).some((f) => f.rule === 'private-api-unjustified')).toBe(true);
  });

  it('accepts justified private-API use (z.ai precedent, M0 H-012)', () => {
    const manifest = baseManifest();
    manifest.permissions = {
      privateApi: { used: true, justification: 'opt-in storage probe for artifacts' },
    };
    expect(lintAdapter(manifest).filter((f) => f.rule === 'private-api-unjustified')).toEqual([]);
  });

  it('warns when allowed download hosts are unrelated to the declared URLs', () => {
    const manifest = baseManifest();
    manifest.artifacts.allowedDownloadHosts = ['cdn.example.net'];
    const findings = lintAdapter(manifest);
    expect(findings.some((f) => f.rule === 'download-host-unrelated')).toBe(true);
  });

  it('warns when conversation-id capability is declared without conversation.id', () => {
    const manifest = baseManifest();
    manifest.capabilities = ['dom-state', 'conversation-id'];
    expect(lintAdapter(manifest).some((f) => f.rule === 'conversation-id-missing')).toBe(true);
  });

  it('a clean manifest produces no error-severity findings', () => {
    const findings = lintAdapter(baseManifest());
    expect(findings.filter((f) => f.severity === 'error')).toEqual([]);
  });

  it('validator and linter agree on the shipped pipeline contract (no issues = lintable)', () => {
    const manifest = baseManifest();
    expect(validateAdapter(manifest)).toEqual([]);
    expect(lintAdapter(manifest).filter((f) => f.severity === 'error')).toEqual([]);
  });
});
