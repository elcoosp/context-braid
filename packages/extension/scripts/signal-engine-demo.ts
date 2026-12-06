/**
 * M34 example — the adapter runtime in action (`docs/milestones/M34.md`).
 *
 * Runs the signal engine over the committed M26 fixtures with the profiler
 * enabled (T4) and prints the normalized `TabSignal` (T2) for one page per
 * platform, next to the legacy extractor's verdict so reviewers can see the
 * ADR 0010 equivalence live.
 *
 * Run from the repository root:
 *
 *     node packages/extension/scripts/signal-engine-demo.ts
 *
 * No browser and no network: the engine is fully injected (M24 fakes).
 */
import { readFileSync } from 'node:fs';
import { parseHTML } from 'linkedom';
import { loadBundledAdapters } from '@context-braid/adapters';
import { extractPageState } from '../src/core/extractor.ts';
import { SignalEngine } from '../src/core/signal_engine.ts';
import type { SignalEnvironment } from '../src/core/tab_signal.ts';

const FIXTURE_DIR = new URL('../tests/fixtures/', import.meta.url);

const MANIFEST = JSON.parse(
  readFileSync(new URL('manifest.json', FIXTURE_DIR), 'utf8'),
) as {
  platforms: Record<string, { liveUrl: string; states: Record<string, { file: string }> }>;
};

const ACTIVATION: Record<string, string> = {
  zai: 'https://chat.z.ai/c/demo-conversation',
  claude: 'https://claude.ai/chat/demo-conversation',
  chatgpt: 'https://chatgpt.com/c/demo-conversation',
  perplexity: 'https://www.perplexity.ai/search/demo-conversation',
  mistral: 'https://chat.mistral.ai/chat/demo-conversation',
  grok: 'https://grok.com/chat/demo-conversation',
  'microsoft-copilot': 'https://copilot.microsoft.com/chats/demo-conversation',
  google: 'https://www.google.com/search?q=demo+ai+mode&udm=50',
  'google-fr': 'https://www.google.fr/search?q=demo+ai+mode&udm=50',
};

// The node demo reads the corpus through the node loader; the shipped
// content script uses the JSON-inlined browser loader (`bundled-data.ts`).
const engine = new SignalEngine({
  adapters: [...loadBundledAdapters().values()],
  profileEnabled: true,
});

for (const [platformId, platform] of Object.entries(MANIFEST.platforms)) {
  const stateNames = Object.keys(platform.states).sort();
  const stateName = stateNames.includes('working') ? 'working' : (stateNames[0] ?? '');
  const state = platform.states[stateName];
  if (!state) continue;
  const html = readFileSync(new URL(state.file, FIXTURE_DIR), 'utf8');
  const { document } = parseHTML(html);
  const env: SignalEnvironment = {
    url: ACTIVATION[platformId] ?? platform.liveUrl,
    hidden: false,
    networkEvents: [],
  };
  const signal = engine.evaluate(document, env, { force: true });
  console.log(
    `${platformId}/${stateName}: runtime=${signal.status} extractor=${extractPageState(document).status} confidence=${signal.confidence.toFixed(2)} health=${signal.adapterHealth?.state ?? "n/a"}`,
  );
  console.log(`  reasons: ${signal.reasons.join(' | ')}`);
}
