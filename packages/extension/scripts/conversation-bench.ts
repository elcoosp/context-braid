/**
 * M36 bench — the adapter conversation-identity hot path
 * (`docs/milestones/M36.md`, INV-16: budgets are code).
 *
 * Measures the real cost the TAB_CONTEXT_UPDATE completed path pays per
 * tick: `adapterConversationId` resolution over every bundled adapter
 * against the fixture-corpus URL shapes (the `/c/<id>`, `/app/<id>` and
 * `/a/chat/s/<id>` rules plus the no-rule platforms). No browser, no
 * network (M24 fakes).
 *
 * Run from the repository root:
 *
 *     node packages/extension/scripts/conversation-bench.ts [iterations]
 */
import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { adapterConversationId } from '../src/core/adapter_extraction.ts';
import type { AdapterManifest } from '@context-braid/adapters';

const DEFAULT_ITERATIONS = 20_000;
const iterations = Math.max(1, Number(process.argv[2] ?? DEFAULT_ITERATIONS) || DEFAULT_ITERATIONS);

// The bundled adapter JSONs, read as data (the bench runs under plain node,
// which wants an import attribute the bundler never needs).
const adaptersDir = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  '../../adapters/src/adapters',
);
const adapters: AdapterManifest[] = readdirSync(adaptersDir)
  .filter((name) => name.endsWith('.adapter.json'))
  .map((name) => JSON.parse(readFileSync(path.join(adaptersDir, name), 'utf8')));
/** The conversation-bearing URL shapes the corpus pins (one per declared
 * rule) plus the no-rule platforms (google AI Mode rides `/search`). */
const urls = [
  'https://chat.z.ai/c/68653f2e1234abcd',
  'https://chat.qwen.ai/c/7f3b9c2e5d41',
  'https://gemini.google.com/app/8f2e01ab45cd',
  'https://chat.deepseek.com/a/chat/s/3d91feed9021',
  'https://www.google.com/search?q=ai+mode',
  'https://www.google.fr/search?q=mode+ia',
  'https://chatgpt.com/c/abc123',
  'https://claude.ai/chat/def456',
  'https://x.com/i/grok?conversation=abc',
];

let hits = 0;
const start = process.hrtime.bigint();
for (let i = 0; i < iterations; i++) {
  for (const adapter of adapters) {
    for (const url of urls) {
      if (adapterConversationId(adapter, url) !== null) hits += 1;
    }
  }
}
const elapsedNs = Number(process.hrtime.bigint() - start);
const resolutions = iterations * adapters.length * urls.length;

console.log(`adapters=${adapters.length} urls=${urls.length} iterations=${iterations}`);
console.log(`resolutions=${resolutions} hits=${hits}`);
console.log(`total=${(elapsedNs / 1e6).toFixed(1)}ms`);
console.log(`per-resolution=${(elapsedNs / resolutions).toFixed(1)}ns`);
