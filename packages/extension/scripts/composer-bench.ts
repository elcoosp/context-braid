/**
 * M146 bench — the composer-delivery hot path
 * (`docs/milestones/M146.md`, INV-16: budgets are code).
 *
 * Measures the real insertion cost the content script pays per
 * delivery: the A1 20 k-character prompt through the chunked pipeline
 * against the mock-site DOM (linkedom), per adapter in the corpus, plus
 * the single-chunk baseline. No browser, no network (M24 fakes).
 *
 * Run from the repository root:
 *
 *     node packages/extension/scripts/composer-bench.ts [repetitions]
 */
import { parseHTML } from 'linkedom';
import {
  buildMockPage,
  listMockPlatforms,
  MOCK_COMPOSER_SELECTORS,
  type MockPlatform,
} from '@context-braid/testkit/mock-sites';
import { deliverContextToComposer } from '../src/core/composer_delivery.ts';

// The shared mock-site composer selectors (the bundled adapters declare
// exactly these — kept literal so the bench runs under plain node).
const CAPABILITY = { input: [MOCK_COMPOSER_SELECTORS.input] };

const DEFAULT_REPS = 20;
const reps = Math.max(1, Number(process.argv[2] ?? DEFAULT_REPS) || DEFAULT_REPS);

/** The A1 acceptance prompt: 20 000 characters with fences and newlines. */
function longPrompt(): string {
  const fence = ['```rust', 'fn main() {', '    println!("hi");', '}', '```'].join('\n');
  let text = '';
  while (text.length < 20_000) text += `step\n${fence}\n`;
  return text.slice(0, 20_000);
}

function documentFor(platform: MockPlatform): ReturnType<typeof parseHTML>['document'] {
  const page = buildMockPage(platform, 'idle');
  return parseHTML(page.html).document as unknown as ReturnType<typeof parseHTML>['document'];
}

function percentile(values: number[], fraction: number): number {
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(sorted.length - 1, Math.floor(sorted.length * fraction));
  return sorted[index] ?? 0;
}

const prompt = longPrompt();
const platforms = listMockPlatforms();
let failures = 0;

for (const platform of platforms) {
  const capability = CAPABILITY;
  const samples: number[] = [];
  for (let rep = 0; rep < reps; rep += 1) {
    const document = documentFor(platform);
    const started = performance.now();
    const outcome = await deliverContextToComposer(document, capability, prompt, {
      chunkChars: 4_000,
    });
    const elapsed = performance.now() - started;
    if (outcome.kind !== 'delivered') {
      failures += 1;
      continue;
    }
    const composer = document.querySelector(MOCK_COMPOSER_SELECTORS.input) as HTMLTextAreaElement | null;
    if (composer?.value?.length !== 20_000) failures += 1;
    samples.push(elapsed);
  }
  if (samples.length === 0) continue;
  console.info(
    `${platform}: n=${samples.length} p50=${percentile(samples, 0.5).toFixed(2)}ms ` +
      `p95=${percentile(samples, 0.95).toFixed(2)}ms max=${Math.max(...samples).toFixed(2)}ms`,
  );
}

// The single-chunk baseline (a short context pack).
const short = 'review the diff below\n```diff\n- a\n+ b\n```';
const single: number[] = [];
for (let rep = 0; rep < reps; rep += 1) {
  const document = documentFor('zai');
  const started = performance.now();
  await deliverContextToComposer(document, CAPABILITY, short);
  single.push(performance.now() - started);
}
console.info(
  `short-pack baseline: p50=${percentile(single, 0.5).toFixed(2)}ms ` +
    `p95=${percentile(single, 0.95).toFixed(2)}ms`,
);
console.info(`corpus: ${platforms.length} platforms, ${reps} reps, ${failures} failures`);
process.exit(failures === 0 ? 0 : 1);
