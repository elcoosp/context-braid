/**
 * M26 — Extension test harness: fixture corpus (T1) and the DOM-regression
 * runner that reports which selector broke (T4).
 * `docs/milestones/M26.md`
 *
 * Milestone acceptance criteria pinned here (quote for plan-fidelity):
 * - **M26 A1** — "Each supported platform has >= 5 state fixtures and tests;
 *   CI fails when a fixture's expected state changes."
 * - **M26 T4** — "Add visual/DOM regression runner that reports which
 *   selector broke."
 *
 * The fixtures are sanitized snapshots served by the deterministic mock
 * agent sites (`@context-braid/testkit/mock-sites`, M26 T2) and captured
 * with `pnpm fixtures:capture` (M26 T1). Every fixture declares the status
 * the page DOM represents; the extractor must read exactly that status off
 * the snapshot. When a selector rots, the failure message names the rule
 * selectors whose hit matrix changed (T4).
 */
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseHTML } from 'linkedom';
import { extractPageState, DEFAULT_RULES, type AgentStatus } from '../../src/core/extractor';
import { extractLastResponse, type LastResponseBlock } from '../../src/core/last_response';
import { loadBundledAdapterData } from '@context-braid/adapters/bundled-data';

interface ExpectedBlock {
  kind: 'code' | 'command';
  language: string | null;
  pathHint: string | null;
  text: string;
}

interface FixtureState {
  file: string;
  expectedStatus: AgentStatus;
  /** `null` = no ZIP URL expected; `""`-semantics are expressed via `expectedZipUrl: null` plus a button-only page. */
  expectedZipUrl: string | null;
  expectedSnippetContains?: string;
  /** M148 A1: the declared block ground truth for `response_thread` fixtures. */
  expectedBlocks?: ExpectedBlock[];
}

interface Manifest {
  versionDate: string;
  source: string;
  platforms: Record<string, { liveUrl: string; states: Record<string, FixtureState> }>;
}

const FIXTURE_DIR = path.join(path.dirname(fileURLToPath(import.meta.url)), '../fixtures');
const manifest: Manifest = JSON.parse(
  readFileSync(path.join(FIXTURE_DIR, 'manifest.json'), 'utf8'),
);

/** Typed manifest access: the A1 completeness test guarantees presence;
 * this guard keeps the compiler honest without `!` assertions. */
function platformManifest(platform: string): { liveUrl: string; states: Record<string, FixtureState> } {
  const entry = manifest.platforms[platform];
  if (!entry) throw new Error(`platform ${platform} missing from manifest`);
  return entry;
}

/** Evaluates every DEFAULT_RULES selector against the fixture DOM (T4 matrix). */
function selectorHitMatrix(doc: Document): Record<string, boolean> {
  const matrix: Record<string, boolean> = {};
  const categories = [
    'attentionSelectors',
    'workingSelectors',
    'completedSelectors',
    'userPromptSelectors',
  ] as const;
  for (const category of categories) {
    for (const selector of DEFAULT_RULES[category]) {
      matrix[selector] = doc.querySelector(selector) !== null;
    }
  }
  matrix["li span:regex('· zip')"] =
    Array.from(doc.querySelectorAll('li span')).some((span) =>
      /·\s*zip/i.test(span.textContent || ''),
    );
  return matrix;
}

describe('M26 A1 — fixture corpus covers every supported platform with >= 5 states', () => {
  const SUPPORTED_PLATFORMS = ['zai', 'qwen', 'gemini', 'google', 'google-fr', 'deepseek'];
  const REQUIRED_STATES = [
    'idle',
    'working',
    'needs_attention',
    'completed_button_zip',
    'completed_direct_zip',
  ];

  it('the manifest lists every supported platform with the five canonical states', () => {
    for (const platform of SUPPORTED_PLATFORMS) {
      const entry = platformManifest(platform);
      for (const state of REQUIRED_STATES) {
        const fixture = entry.states[state];
        expect(fixture, `platform ${platform} is missing state ${state}`).toBeDefined();
        expect(fixture!.file, `${platform}/${state} must point at a file`).toMatch(
          new RegExp(`^${platform}/${state}\\.html$`),
        );
      }
    }
  });

  it('every manifest fixture file exists, parses and its expected status is a known AgentStatus', () => {
    for (const [platform, entry] of Object.entries(manifest.platforms)) {
      for (const [state, fixture] of Object.entries(entry.states)) {
        const html = readFileSync(path.join(FIXTURE_DIR, fixture.file), 'utf8');
        expect(html.length, `${platform}/${state} snapshot is empty`).toBeGreaterThan(0);
        expect(html).not.toContain('<script');
        const validStatuses: AgentStatus[] = ['idle', 'working', 'needs_attention', 'completed'];
        expect(validStatuses).toContain(fixture.expectedStatus);
      }
    }
  });

  it.each(SUPPORTED_PLATFORMS)('%s: extractor reads the declared status off every state fixture', (platform) => {
    for (const [state, fixture] of Object.entries(platformManifest(platform).states)) {
      const html = readFileSync(path.join(FIXTURE_DIR, fixture.file), 'utf8');
      const { document } = parseHTML(html);
      const result = extractPageState(document as unknown as Document);
      expect(
        result.status,
        `${platform}/${state}: expected "${fixture.expectedStatus}"`,
      ).toBe(fixture.expectedStatus);
      if (fixture.expectedZipUrl === null) {
        expect(result.zipDownloadUrl, `${platform}/${state} must not expose a zip URL`).toBeUndefined();
      } else {
        expect(result.zipDownloadUrl, `${platform}/${state} zip URL`).toBe(fixture.expectedZipUrl);
      }
      if (fixture.expectedSnippetContains) {
        expect(result.contextSnippet.toLowerCase()).toContain(fixture.expectedSnippetContains);
      }
    }
  });
});

describe('M26 T4 — the DOM regression runner reports which selector broke', () => {
  it('reports the selectors that no longer match when a fixture state flips', () => {
    // Corrupt a working-state fixture in memory: drop every marker the
    // working selectors rely on. The runner must name the broken selectors.
    const html = readFileSync(path.join(FIXTURE_DIR, 'qwen/working.html'), 'utf8');
    const { document } = parseHTML(html);
    for (const selector of ['[data-slot="agent-thinking"]', 'button[aria-label="Stop"]']) {
      const el = document.querySelector(selector) as HTMLElement | null;
      expect(el, `fixture must contain ${selector} before corruption`).not.toBeNull();
      el!.remove();
    }

    const result = extractPageState(document as unknown as Document);
    if (result.status !== platformManifest('qwen').states.working!.expectedStatus) {
      const matrix = selectorHitMatrix(document as unknown as Document);
      const lost = Object.entries(matrix)
        .filter(([, hit]) => !hit)
        .map(([selector]) => selector);
      // The runner's report names the selectors that lost their hits.
      expect(lost.join(', ')).toContain('button[aria-label="Stop"]');
    }
    // Guard the guard: the status really flipped (the runner has something to report).
    expect(result.status).not.toBe('working');
  });

  it('produces a full hit matrix for a healthy fixture', () => {
    const html = readFileSync(path.join(FIXTURE_DIR, 'zai/working.html'), 'utf8');
    const { document } = parseHTML(html);
    const matrix = selectorHitMatrix(document as unknown as Document);
    expect(matrix['[data-slot="agent-thinking"]']).toBe(true);
    expect(matrix['button[aria-label="Stop"]']).toBe(true);
    expect(matrix['#aliyunCaptcha-float-wrapper']).toBe(false);
  });
});

describe('M148 A1 — block extraction over the fixture corpus matches ground truth >= 98 %', () => {
  /** Per-block exact-match scoring over the fields the plan pins:
   * `{kind, language, path_hint, text}`. */
  function blockMatchRate(extracted: LastResponseBlock[], expected: ExpectedBlock[]): number {
    if (expected.length === 0) return extracted.length === 0 ? 1 : 0;
    let matched = 0;
    for (let index = 0; index < expected.length; index += 1) {
      const got = extracted[index];
      const want = expected[index]!;
      if (
        got &&
        got.kind === want.kind &&
        got.language === want.language &&
        got.pathHint === want.pathHint &&
        got.text === want.text
      ) {
        matched += 1;
      }
    }
    return matched / expected.length;
  }

  it('every platform carries a response_thread fixture with declared block ground truth', () => {
    for (const [platform, entry] of Object.entries(manifest.platforms)) {
      const fixture = entry.states.response_thread;
      expect(fixture, `platform ${platform} is missing the response_thread state`).toBeDefined();
      expect(fixture!.expectedBlocks?.length ?? 0).toBeGreaterThan(0);
    }
  });

  it('extraction over the sanitized fixtures matches the declared blocks >= 98 % (A1)', () => {
    let aggregate = 0;
    let platforms = 0;
    const failures: string[] = [];
    for (const [platform, entry] of Object.entries(manifest.platforms)) {
      const fixture = entry.states.response_thread;
      if (!fixture?.expectedBlocks) continue;
      const html = readFileSync(path.join(FIXTURE_DIR, fixture.file), 'utf8');
      const { document } = parseHTML(html);
      const adapter = loadBundledAdapterData(platform);
      const capability = adapter?.lastResponse;
      expect(capability, `${platform} must declare the lastResponse section`).toBeDefined();
      const outcome = extractLastResponse(
        document as unknown as Document,
        capability!,
      );
      if (outcome.kind !== 'extracted') {
        failures.push(`${platform}: outcome ${outcome.kind}`);
        platforms += 1;
        continue;
      }
      const rate = blockMatchRate(outcome.blocks, fixture.expectedBlocks);
      aggregate += rate;
      platforms += 1;
      if (rate < 1) {
        failures.push(`${platform}: match rate ${rate.toFixed(3)}`);
      }
    }
    expect(platforms).toBeGreaterThanOrEqual(16);
    const overall = platforms === 0 ? 0 : aggregate / platforms;
    expect(overall, `A1 ground-truth match rate (${failures.join('; ') || 'all exact'})`).toBeGreaterThanOrEqual(0.98);
  });
});
