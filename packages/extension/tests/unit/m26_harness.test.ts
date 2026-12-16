/**
 * M26 — Extension test harness: the headless CI budget (A3) and the
 * CI-enforced platform corpus (A1).
 * `docs/milestones/M26.md`
 *
 * Milestone acceptance criteria pinned here (quote for plan-fidelity):
 * - **M26 A3** — "E2E suite runs headless in < 6 min on macOS CI."
 * - **M26 A1** — "Each supported platform has >= 5 state fixtures and tests;
 *   CI fails when a fixture's expected state changes."
 *
 * A3 had two gaps the harness closes: the `chromium-extension` Playwright
 * project hardcoded `headless: false` because MV3 extensions used to require
 * a headed browser — the new headless mode (`channel: 'chromium'`, Playwright
 * >= 1.41) loads them — so the suite could not run headless, and the e2e
 * workflow never declared the < 6 min budget, so nothing failed when the
 * suite outgrew it. The adapters package ships per-platform tests over the
 * same fixture corpus (A1's "and tests"); the CI js job must run them so an
 * adapter/fixture drift fails the PR, not just the nightly e2e leg.
 * These pins are source-level (the runner configs are data the harness
 * depends on), matching the vendor-ban style of `m36_parity.test.ts`.
 */
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '../../../..');

const playwrightConfig = readFileSync(
  path.join(repoRoot, 'packages/extension/playwright.config.ts'),
  'utf8',
);
const e2eWorkflow = readFileSync(path.join(repoRoot, '.github/workflows/e2e.yml'), 'utf8');
const ciWorkflow = readFileSync(path.join(repoRoot, '.github/workflows/ci.yml'), 'utf8');

/** The `chromium-extension` project block (from its `name:` line to the next
 * project or the closing bracket of the projects array). */
function chromiumProjectBlock(source: string): string {
  const start = source.indexOf("name: 'chromium-extension'");
  expect(start, 'playwright.config.ts declares a chromium-extension project').toBeGreaterThanOrEqual(0);
  const nextProject = source.indexOf("name: 'firefox-engine'", start);
  const end = nextProject === -1 ? source.length : nextProject;
  return source.slice(start, end);
}

describe('M26 A3 — the e2e suite runs headless within the 6 min budget', () => {
  it('the chromium-extension project loads MV3 extensions in the new headless mode', () => {
    const block = chromiumProjectBlock(playwrightConfig);
    // The new headless mode (`channel: 'chromium'`) is what loads MV3
    // extensions without a headed browser; without it `headless: true`
    // would launch the extension-less headless shell.
    expect(block).toContain("channel: 'chromium'");
    // Headless is selected by `BRAID_E2E_HEADLESS` (the CI e2e leg sets it)
    // and never hardcoded off.
    expect(block).toContain("process.env.BRAID_E2E_HEADLESS === '1'");
    expect(block, 'the project must not hardcode headless: false').not.toContain('headless: false');
  });

  it('the e2e workflow runs headless and enforces the < 6 min budget', () => {
    const jobStart = e2eWorkflow.indexOf('playwright:');
    expect(jobStart, 'e2e.yml declares the playwright job').toBeGreaterThanOrEqual(0);
    const nextJob = e2eWorkflow.indexOf('\n  ', e2eWorkflow.indexOf('\n    steps:', jobStart));
    const block = e2eWorkflow.slice(jobStart, nextJob === -1 ? e2eWorkflow.length : nextJob);
    expect(block).toContain('timeout-minutes: 6');
    expect(block).toContain("BRAID_E2E_HEADLESS: '1'");
  });
});

describe('M26 A1 — the platform corpus tests are CI-enforced', () => {
  it('the CI js job runs the adapters package suite (per-platform pins)', () => {
    expect(ciWorkflow).toContain('pnpm --filter @context-braid/adapters test');
  });
});
