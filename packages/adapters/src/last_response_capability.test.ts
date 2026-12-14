/**
 * M148 — Response parsing and Apply last response
 * (`docs/milestones/M148.md`): the `last_response` adapter capability.
 *
 * The plan lines pinned here:
 *
 * > **T1.** Adapter capability `last_response` returning sanitized blocks
 * > `{kind, language, path_hint, text}` only on explicit user action.
 * > **T2.** Normalize path hints and block ordering; mark commands
 * > separately (never executed automatically).
 *
 * The capability is data-only: selectors and language tokens, never code.
 * Every bundled adapter declares the shared mock-site response selectors,
 * and the whole corpus must still validate (the conformance suite's
 * precondition).
 */
import { describe, expect, it } from 'vitest';
import { loadBundledAdaptersData } from './bundled-data';
import { validateAdapter } from './validate';

const VALID_LAST_RESPONSE = {
  messages: ['[data-message-author-role="assistant"]'],
  codeBlocks: ['pre code'],
  commandLanguages: ['bash', 'sh'],
};

function manifestWith(overrides: Record<string, unknown>): Record<string, unknown> {
  const [base] = loadBundledAdaptersData();
  return {
    ...(base as unknown as Record<string, unknown>),
    // M146: the bundled base also carries the `composer` section, so the
    // override must keep both capabilities (the cross-checks demand the
    // section ⇔ capability pairing).
    capabilities: ['dom-state', 'composer', 'last_response'],
    lastResponse: VALID_LAST_RESPONSE,
    ...overrides,
  };
}

describe('M148 last_response capability validation', () => {
  it('accepts a well-formed lastResponse section backed by the capability', () => {
    const issues = validateAdapter(manifestWith({}));
    expect(issues).toEqual([]);
  });

  it('rejects a lastResponse section without the last_response capability', () => {
    const issues = validateAdapter(manifestWith({ capabilities: ['dom-state'] }));
    expect(
      issues.some((entry) => entry.path === 'lastResponse' && entry.code === 'missing-capability'),
    ).toBe(true);
  });

  it('rejects unknown lastResponse fields and empty selector groups', () => {
    const issues = validateAdapter(
      manifestWith({
        lastResponse: { messages: [], codeBlocks: ['pre code'], sendButton: '#mock-send-button' },
      }),
    );
    expect(issues.some((entry) => entry.path === 'lastResponse.sendButton')).toBe(true);
    expect(
      issues.some(
        (entry) => entry.path === 'lastResponse.messages' && entry.code === 'invalid-selectors',
      ),
    ).toBe(true);
  });

  it('rejects malformed command-language tokens (non-empty, lower-case, bounded)', () => {
    const issues = validateAdapter(
      manifestWith({ lastResponse: { ...VALID_LAST_RESPONSE, commandLanguages: ['', 'BASH', 'x'.repeat(33)] } }),
    );
    expect(
      issues.filter(
        (entry) => entry.path.startsWith('lastResponse.commandLanguages[') && entry.code === 'invalid-language',
      ).length,
    ).toBe(3);
  });

  it('enforces the selector caps (at most 8 per group, at most 256 chars)', () => {
    const issues = validateAdapter(
      manifestWith({
        lastResponse: {
          messages: Array.from({ length: 9 }, (_, i) => `#m-${i}`),
          codeBlocks: ['pre code'],
        },
      }),
    );
    expect(
      issues.some(
        (entry) => entry.path === 'lastResponse.messages' && entry.code === 'invalid-selectors',
      ),
    ).toBe(true);
    const long = validateAdapter(
      manifestWith({
        lastResponse: { messages: ['#a'.padEnd(257, 'z')], codeBlocks: ['pre code'] },
      }),
    );
    expect(
      long.some(
        (entry) => entry.path === 'lastResponse.messages[0]' && entry.code === 'invalid-selector',
      ),
    ).toBe(true);
  });
});

describe('M148 T1 — every bundled adapter declares the last_response capability', () => {
  const adapters = loadBundledAdaptersData();

  it('the corpus carries the capability and the mock-site response selectors', () => {
    expect(adapters.length).toBeGreaterThanOrEqual(16);
    for (const adapter of adapters) {
      expect(
        adapter.capabilities,
        `${adapter.id} must declare "last_response"`,
      ).toContain('last_response');
      expect(adapter.lastResponse?.messages.length ?? 0).toBeGreaterThan(0);
      expect(adapter.lastResponse?.codeBlocks.length ?? 0).toBeGreaterThan(0);
    }
  });

  it('every manifest with the lastResponse section still validates', () => {
    for (const adapter of adapters) {
      const issues = validateAdapter(adapter as unknown as Record<string, unknown>);
      expect(issues, `${adapter.id} must validate`).toEqual([]);
    }
  });
});
