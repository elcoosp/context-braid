/**
 * M26 T1 — fixture capture tool (`pnpm fixtures:capture`,
 * `docs/milestones/M26.md`): captures sanitized HTML snapshots for every
 * supported platform × state from the deterministic mock agent sites
 * (M26 T2) and writes the fixture manifest the DOM-regression tests
 * (M26 A1/T4) assert against.
 *
 * Usage:
 *   pnpm fixtures:capture                 # boots its own mock server
 *   node scripts/fixtures-capture.mts --base-url http://127.0.0.1:48081
 *
 * Sanitization: `<script>` blocks are stripped and any local mock origin is
 * rewritten to the stable `mock.contextbraid.test` host, so fixtures carry
 * no executable content and no ephemeral-port URLs.
 */
import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  buildMockPage,
  listMockPlatforms,
  listMockStates,
  MOCK_ZIP_HOST,
  startMockAgentSites,
  type MockPlatform,
  type MockState,
} from '@context-braid/testkit/mock-sites';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const FIXTURE_DIR = path.resolve(HERE, '../tests/fixtures');

const LIVE_URLS: Record<MockPlatform, string> = {
  zai: 'https://chat.z.ai/',
  qwen: 'https://chat.qwen.ai/',
  gemini: 'https://gemini.google.com/app',
  google: 'https://www.google.com/search?q=ai+mode',
  'google-fr': 'https://www.google.fr/search?q=ai+mode',
  deepseek: 'https://chat.deepseek.com/',
  claude: 'https://claude.ai/',
  chatgpt: 'https://chatgpt.com/',
  perplexity: 'https://www.perplexity.ai/',
  mistral: 'https://chat.mistral.ai/',
  grok: 'https://grok.com/',
  'microsoft-copilot': 'https://copilot.microsoft.com/',
  // M43 wave 3 (`docs/milestones/M43.md`): the long-running coding agents.
  codex: 'https://chatgpt.com/codex/tasks/42',
  jules: 'https://jules.google.com/task/42',
  devin: 'https://app.devin.ai/sessions/42',
  'github-copilot': 'https://github.com/copilot/tasks/42',
};

function sanitize(html: string, baseUrl: string): string {
  return html
    .replace(/<script\b[\s\S]*?<\/script>/gi, '')
    .replaceAll(baseUrl, `https://${MOCK_ZIP_HOST}`)
    .replace(/http:\/\/127\.0\.0\.1:\d+/g, `https://${MOCK_ZIP_HOST}`);
}

async function fetchPage(base: string, platform: MockPlatform, state: MockState): Promise<string> {
  const res = await fetch(`${base}/${platform}/${state}`);
  if (!res.ok) {
    throw new Error(`mock site ${platform}/${state} responded ${res.status}`);
  }
  return res.text();
}

async function main(): Promise<void> {
  const baseArg = process.argv.indexOf('--base-url');
  const sites = baseArg >= 0 ? null : await startMockAgentSites({ port: 48081 });
  const base = sites ? sites.url : process.argv[baseArg + 1]!;
  try {
    const manifest: Record<string, unknown> = {
      versionDate: new Date().toISOString().slice(0, 10),
      source: 'mock-agent-sites (M26 T2), captured with scripts/fixtures-capture.mts (M26 T1)',
      platforms: {} as Record<string, unknown>,
    };
    const platforms = manifest.platforms as Record<
      string,
      { liveUrl: string; states: Record<string, unknown> }
    >;
    for (const platform of listMockPlatforms()) {
      mkdirSync(path.join(FIXTURE_DIR, platform), { recursive: true });
      const states: Record<string, unknown> = {};
      for (const state of listMockStates()) {
        const page = buildMockPage(platform, state);
        const html = await fetchPage(base, platform, state);
        if (html !== page.html) {
          throw new Error(`mock site content diverged from the deterministic builder for ${platform}/${state}`);
        }
        const file = `${platform}/${state}.html`;
        writeFileSync(path.join(FIXTURE_DIR, file), sanitize(html, base));
        states[state] = {
          file,
          expectedStatus: page.declaredStatus,
          expectedZipUrl: page.declaredZipUrl,
          expectedSnippetContains: `fixture prompt for ${platform}`,
          // M43 T2: task pages pin the extracted task profile as ground truth.
          ...(page.declaredTask ? { expectedTask: page.declaredTask } : {}),
          // M148 A1: response-thread pages pin the sanitized block ground
          // truth the extraction engine must reproduce exactly.
          ...(page.declaredBlocks ? { expectedBlocks: page.declaredBlocks } : {}),
        };
      }
      platforms[platform] = { liveUrl: LIVE_URLS[platform], states };
    }
    writeFileSync(
      path.join(FIXTURE_DIR, 'manifest.json'),
      `${JSON.stringify(manifest, null, 2)}\n`,
    );
    console.log(
      `captured ${listMockPlatforms().length * listMockStates().length} fixtures into ${FIXTURE_DIR}`,
    );
  } finally {
    sites?.close();
  }
}

main().catch((error: unknown) => {
  console.error(error);
  process.exit(1);
});
