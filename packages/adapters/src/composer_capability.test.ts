/**
 * M146 — the `composer` capability validation and per-adapter conformance
 * (`docs/milestones/M146.md`).
 *
 * The plan lines pinned here:
 *
 * > **T1.** Adapter capability `composer`: locate input, insert text via
 * > safe DOM events (React-compatible), attach files via `DataTransfer` …
 * > **T3.** Per-adapter conformance tests on fixtures and mock sites.
 *
 * The capability is data-only: selectors, never code. Every bundled
 * adapter declares the shared mock-site composer selectors, and the whole
 * corpus must still validate (the conformance suite's precondition).
 */
import { describe, expect, it } from 'vitest';
import { loadBundledAdaptersData } from './bundled-data';
import { validateAdapter } from './validate';

const VALID_COMPOSER = {
  input: ['#mock-composer'],
  fileInput: ['#mock-file-input'],
};

function manifestWith(overrides: Record<string, unknown>): Record<string, unknown> {
  const [base] = loadBundledAdaptersData();
  return {
    ...(base as unknown as Record<string, unknown>),
    // M148: the bundled base also carries the `lastResponse` section, so
    // the override must keep both capabilities (the cross-checks demand
    // the section ⇔ capability pairing).
    capabilities: ['dom-state', 'composer', 'last_response'],
    composer: VALID_COMPOSER,
    ...overrides,
  };
}

describe('M146 composer capability validation', () => {
  it('accepts a well-formed composer section backed by the capability', () => {
    const issues = validateAdapter(manifestWith({}));
    expect(issues).toEqual([]);
  });

  it('rejects a composer section without the composer capability', () => {
    const issues = validateAdapter(manifestWith({ capabilities: ['dom-state'] }));
    expect(
      issues.some((entry) => entry.path === 'composer' && entry.code === 'missing-capability'),
    ).toBe(true);
  });

  it('rejects unknown composer fields and empty selector groups', () => {
    const issues = validateAdapter(
      manifestWith({ composer: { input: [], sendButton: '#mock-send-button' } }),
    );
    expect(issues.some((entry) => entry.path === 'composer.sendButton')).toBe(true);
    expect(
      issues.some((entry) => entry.path === 'composer.input' && entry.code === 'invalid-selectors'),
    ).toBe(true);
  });
});

describe('M146 T3 — every bundled adapter declares the composer capability', () => {
  const adapters = loadBundledAdaptersData();

  it('the corpus carries the capability and the mock-site selectors', () => {
    expect(adapters.length).toBeGreaterThanOrEqual(16);
    for (const adapter of adapters) {
      expect(
        adapter.capabilities,
        `${adapter.id} must declare "composer"`,
      ).toContain('composer');
      expect(adapter.composer?.input.length ?? 0).toBeGreaterThan(0);
    }
  });

  it('every manifest with the composer section still validates', () => {
    for (const adapter of adapters) {
      const issues = validateAdapter(adapter as unknown as Record<string, unknown>);
      expect(issues, `${adapter.id} must validate`).toEqual([]);
    }
  });
});
