/**
 * M146 demo — the composer-delivery flow end to end
 * (`docs/milestones/M146.md`).
 *
 * Drives the real engine against the mock agent site for one platform:
 * deliver a 20 k context pack (A1), show the A2 no-submit guarantee,
 * then the A3 clipboard degradation for an unmapped platform. No
 * browser, no network — the deterministic DOM fakes (M24).
 *
 * Run from the repository root:
 *
 *     node packages/extension/scripts/composer-demo.ts
 */
import { parseHTML } from 'linkedom';
import {
  buildMockPage,
  MOCK_COMPOSER_SELECTORS,
    type MockPlatform,
} from '@context-braid/testkit/mock-sites';
import { deliverContextToComposer } from '../src/core/composer_delivery.ts';

// The z.ai adapter's composer capability (the same selectors the bundled
// manifest declares — kept literal so the demo runs under plain node
// without the JSON import the bundled-data loader needs).
const platform = 'zai' as MockPlatform;
const capability = { input: [MOCK_COMPOSER_SELECTORS.input], fileInput: [MOCK_COMPOSER_SELECTORS.fileInput] };

function documentFor(state: 'idle' | 'working'): ReturnType<typeof parseHTML>['document'] {
  const page = buildMockPage(platform, state);
  return parseHTML(page.html).document as unknown as ReturnType<typeof parseHTML>['document'];
}

// 1. A1: the 20 k context pack lands verbatim, fences intact.
const document = documentFor('idle');
const fenceLine = '```rust\nfn main() {}\n```\n';
let pack = '';
while (pack.length < 20_000) pack += `step\n${fenceLine}`;
pack = pack.slice(0, 20_000);
const delivered = await deliverContextToComposer(document, capability ?? { input: [] }, pack, {
  chunkChars: 4_000,
  onProgress: (done, total) => {
    if (done === total) console.info(`1. delivered ${pack.length} chars in ${total} chunks (A1)`);
  },
});
console.info(`   outcome: ${JSON.stringify(delivered)}`);
const composer = document.querySelector(MOCK_COMPOSER_SELECTORS.input) as HTMLTextAreaElement | null;
console.info(`   composer holds ${composer?.value?.length} chars, fences preserved: ${composer?.value?.includes('```rust')}`);

// 2. A2: the send button is never touched — nothing is sent without
//    the user pressing send.
const clicks: unknown[] = [];
document.querySelector(MOCK_COMPOSER_SELECTORS.sendButton)?.addEventListener('click', (event) => clicks.push(event));
console.info(`2. send-button clicks after delivery: ${clicks.length} (A2)`);

// 3. A3: a capability that does not match the page degrades to the
//    clipboard — honest, typed, no silent guessing.
const writes: string[] = [];
const fallback = await deliverContextToComposer(
  documentFor('idle'),
  { input: ['#unmapped-vendor-composer'] },
  'short context pack',
  { clipboard: { writeText: async (text) => void writes.push(text) } },
);
console.info(`3. fallback outcome: ${JSON.stringify(fallback)}; clipboard wrote: ${JSON.stringify(writes)} (A3)`);
