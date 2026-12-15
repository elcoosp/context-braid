/**
 * M146 T3 — per-adapter conformance on the mock sites
 * (`docs/milestones/M146.md`): every adapter that declares the
 * `composer` capability must deliver through the real engine against
 * its mock-site page — insertion lands verbatim, the send button stays
 * untouched (A2) and the manifest's selectors are the only input (INV-11).
 */
import { describe, expect, it } from 'vitest';
import { parseHTML } from 'linkedom';
import { loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import { buildMockPage, MOCK_COMPOSER_SELECTORS, type MockPlatform } from '@context-braid/testkit/mock-sites';
import { composerCapabilityOf, deliverContextToComposer } from '../../src/core/composer_delivery';

const PROMPT = 'repo context\n\n```rust\nfn main() {}\n```\n\nplease review';

describe('M146 T3 — composer conformance across the adapter corpus', () => {
  const adapters = loadBundledAdaptersData();

  it('every composer-capable adapter delivers its mock-site page', async () => {
    const capable = adapters.filter((adapter) => composerCapabilityOf(adapter) !== null);
    expect(capable.length, 'the corpus is composer-capable').toBeGreaterThanOrEqual(16);
    for (const adapter of capable) {
      const capability = composerCapabilityOf(adapter);
      if (!capability) continue;
      // The adapter's own page: mock sites are keyed by the adapter id.
      const page = buildMockPage(adapter.id as MockPlatform, 'idle');
      const { document } = parseHTML(page.html);
      const outcome = await deliverContextToComposer(document, capability, PROMPT);
      expect(outcome, `${adapter.id}: the engine delivers`).toMatchObject({
        kind: 'delivered',
        via: 'composer',
      });
      const composer = document.querySelector(MOCK_COMPOSER_SELECTORS.input) as HTMLTextAreaElement | null;
      expect(composer?.value, `${adapter.id}: the prompt lands verbatim`).toBe(PROMPT);
      const send = document.querySelector(MOCK_COMPOSER_SELECTORS.sendButton);
      expect(
        send?.textContent,
        `${adapter.id}: A2 — the send button is never triggered`,
      ).toContain('Send');
    }
  });

  it('a platform without the capability degrades to the clipboard (A3)', async () => {
    // The A3 path: the adapter's composer section is absent or its
    // selectors do not match the page — the clipboard keeps the flow
    // alive with zero silent guessing (INV-15).
    const page = buildMockPage('zai', 'idle');
    const { document } = parseHTML(page.html);
    const writes: string[] = [];
    const outcome = await deliverContextToComposer(
      document,
      { input: ['#no-such-composer'] },
      PROMPT,
      { clipboard: { writeText: async (text: string) => void writes.push(text) } },
    );
    expect(outcome.kind).toBe('clipboard-fallback');
    expect(writes).toEqual([PROMPT]);
  });
});
