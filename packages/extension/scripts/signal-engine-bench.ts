/**
 * M34 bench — the per-tick cost harness (`docs/milestones/M34.md` T1).
 *
 * The acceptance criterion pins a "hard per-tick time budget (≤ 2 ms p95)"
 * for the signal engine; this script measures the real per-tick cost of the
 * committed M26 fixture corpus with the built-in profiler (T4) and prints
 * p50/p95/max per platform plus the corpus aggregate. No browser, no
 * network — the engine is fully injected (M24 fakes).
 *
 * Run from the repository root:
 *
 *     node packages/extension/scripts/signal-engine-bench.ts [repetitions]
 */
import { readFileSync } from 'node:fs';
import { parseHTML } from 'linkedom';
import { loadBundledAdapters } from '@context-braid/adapters';
import { SignalEngine } from '../src/core/signal_engine.ts';
import type { SignalEnvironment } from '../src/core/tab_signal.ts';

const FIXTURE_DIR = new URL('../tests/fixtures/', import.meta.url);
const DEFAULT_REPS = 40;
const reps = Math.max(1, Number(process.argv[2] ?? DEFAULT_REPS) || DEFAULT_REPS);

const MANIFEST = JSON.parse(
  readFileSync(new URL('manifest.json', FIXTURE_DIR), 'utf8'),
) as {
  platforms: Record<string, { states: Record<string, { file: string }> }>;
};

const ACTIVATION: Record<string, string> = {
  zai: 'https://chat.z.ai/c/bench-conversation',
  claude: 'https://claude.ai/chat/bench-conversation',
  chatgpt: 'https://chatgpt.com/c/bench-conversation',
  perplexity: 'https://www.perplexity.ai/search/bench-conversation',
  mistral: 'https://chat.mistral.ai/chat/bench-conversation',
  grok: 'https://grok.com/chat/bench-conversation',
  'microsoft-copilot': 'https://copilot.microsoft.com/chats/bench-conversation',
  google: 'https://www.google.com/search?q=bench+ai+mode&udm=50',
  'google-fr': 'https://www.google.fr/search?q=bench+ai+mode&udm=50',
};

const adapters = [...loadBundledAdapters().values()];

/** One engine per platform; ticks over every committed fixture state. */
const samples: Record<string, number[]> = {};
let overBudgetTicks = 0;
let totalTicks = 0;

for (const [platformId, platform] of Object.entries(MANIFEST.platforms)) {
  const engine = new SignalEngine({
    adapters,
    profileEnabled: true,
    profileSink: (entry) => {
      totalTicks += 1;
      if (entry.overBudget) overBudgetTicks += 1;
    },
  });
  const env: SignalEnvironment = {
    url: ACTIVATION[platformId] ?? `https://${platformId}.local/`,
    hidden: false,
    networkEvents: [],
  };
  samples[platformId] = [];
  for (let rep = 0; rep < reps; rep += 1) {
    for (const state of Object.values(platform.states)) {
      const html = readFileSync(new URL(state.file, FIXTURE_DIR), 'utf8');
      const { document } = parseHTML(html);
      const signal = engine.evaluate(document, env, { force: true });
      if (!signal.profile) throw new Error(`missing profile for ${platformId}`);
      samples[platformId]?.push(signal.profile.totalMs);
    }
  }
}

function percentile(values: number[], fraction: number): number {
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(sorted.length - 1, Math.ceil(sorted.length * fraction) - 1);
  return sorted[index] ?? 0;
}

let corpus: number[] = [];
for (const [platformId, values] of Object.entries(samples)) {
  corpus = corpus.concat(values);
  console.log(
    `${platformId.padEnd(10)} ticks=${String(values.length).padStart(4)}  ` +
      `p50=${percentile(values, 0.5).toFixed(3)}ms  ` +
      `p95=${percentile(values, 0.95).toFixed(3)}ms  ` +
      `max=${Math.max(...values).toFixed(3)}ms`,
  );
}
console.log(
  `corpus     ticks=${String(totalTicks).padStart(4)}  ` +
    `p50=${percentile(corpus, 0.5).toFixed(3)}ms  ` +
    `p95=${percentile(corpus, 0.95).toFixed(3)}ms  ` +
    `over-budget=${overBudgetTicks}/${totalTicks} (budget 2 ms, M34 T1)`,
);
