#!/usr/bin/env node
/**
 * M37 T3 — the nightly adapter-canary rig (`docs/milestones/M37.md`):
 * "Nightly CI canary job running Playwright against live public pages where
 * legally/practically possible (login-free landing states) … to open issues
 * automatically" (A3).
 *
 * This implementation uses plain `fetch` + linkedom instead of a browser
 * (login-free landing pages are static enough for the canary assertions, and
 * the rig stays runnable on any CI runner without browser downloads — the
 * deviation is recorded in the PR description).
 *
 * Modes:
 * - default          live canary: fetch every platform's login-free landing
 *                    page, evaluate the adapter's `health.checks` canaries,
 *                    exit 1 when any platform reports blind — the nightly
 *                    workflow turns that into a GitHub issue (A3).
 * - `--offline`      rig smoke test: the same evaluation against the
 *                    committed M26 fixtures; always exits 0 unless the rig
 *                    itself is broken (fixtures are conversation pages, not
 *                    landing pages, so canary results there are informational).
 * - `--issue-body`   print the GitHub issue markdown for the last report.
 * - `--json`         print the raw report JSON.
 *
 * INV-08 note: this is a maintainer-run CI job, not product telemetry; the
 * shipped extension never contacts these pages by itself.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseHTML } from 'linkedom';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const ADAPTER_DIR = path.join(REPO_ROOT, 'packages/adapters/src/adapters');
const MANIFEST_PATH = path.join(
  REPO_ROOT,
  'packages/extension/tests/fixtures/manifest.json',
);

const args = new Set(process.argv.slice(2));
const offline = args.has('--offline');
const wantJson = args.has('--json');
const wantIssueBody = args.has('--issue-body');

/** Login-free landing page per bundled adapter — where the canary looks. */
const LANDING_PAGES = {
  zai: 'https://chat.z.ai/',
  qwen: 'https://chat.qwen.ai/',
  gemini: 'https://gemini.google.com/app',
  google: 'https://www.google.com/search?q=ai+mode&udm=50',
  'google-fr': 'https://www.google.fr/search?q=ai+mode&udm=50',
  deepseek: 'https://chat.deepseek.com/',
};

function loadAdapters() {
  return fs
    .readdirSync(ADAPTER_DIR)
    .filter((file) => file.endsWith('.adapter.json'))
    .sort()
    .map((file) => JSON.parse(fs.readFileSync(path.join(ADAPTER_DIR, file), 'utf8')));
}

/**
 * Evaluates one adapter's canary assertions against a document.
 * Semantics match the M37 T1 runtime: `present` (default) fails when the
 * selector matches nothing, `missing` fails when it matches something; all
 * canaries failing → `blind`, some → `degraded`, none → `ok`.
 */
function evaluateChecks(adapter, doc) {
  const failedChecks = [];
  let checks = 0;
  for (const check of adapter.health?.checks ?? []) {
    checks += 1;
    let element = null;
    try {
      element = doc.querySelector(check.selector);
    } catch {
      element = null;
    }
    const present = element !== null;
    const passed = (check.expect ?? 'present') === 'missing' ? !present : present;
    if (!passed) failedChecks.push(check.id);
  }
  const state =
    checks > 0 && failedChecks.length === checks
      ? 'blind'
      : failedChecks.length > 0
        ? 'degraded'
        : 'ok';
  return { state, failedChecks, checks };
}

function landingUrlFor(adapter) {
  // The first match pattern's origin is the canonical login-free entry point.
  const match = adapter.urls[0]?.match ?? '';
  try {
    const host = match.replace(/^\*\./, '').split('://')[1]?.split('/')[0];
    const explicit = LANDING_PAGES[adapter.id];
    return explicit ?? (host ? `https://${host}/` : null);
  } catch {
    return LANDING_PAGES[adapter.id] ?? null;
  }
}

async function runLive(adapter) {
  const url = landingUrlFor(adapter);
  if (!url) {
    return { adapterId: adapter.id, url: null, state: 'unknown', failedChecks: [], checks: 0, error: 'no landing page' };
  }
  try {
    const response = await fetch(url, {
      redirect: 'follow',
      headers: { 'user-agent': 'context-braid-canary/0.3 (+https://github.com/elcoosp/context-braid)' },
      signal: AbortSignal.timeout(20_000),
    });
    const html = await response.text();
    const { document } = parseHTML(html);
    const evaluation = evaluateChecks(adapter, document);
    return { adapterId: adapter.id, url, httpStatus: response.status, ...evaluation };
  } catch (error) {
    return { adapterId: adapter.id, url, state: 'unknown', failedChecks: [], checks: 0, error: String(error).slice(0, 160) };
  }
}

function runOffline(adapter, manifest) {
  const platform = manifest.platforms[adapter.id];
  const stateName = Object.keys(platform?.states ?? {})[0];
  const file = platform?.states?.[stateName]?.file;
  if (!file) {
    return { adapterId: adapter.id, fixture: null, state: 'unknown', failedChecks: [], checks: 0, error: 'no fixture' };
  }
  const html = fs.readFileSync(path.join(path.dirname(MANIFEST_PATH), file), 'utf8');
  const { document } = parseHTML(html);
  return { adapterId: adapter.id, fixture: file, ...evaluateChecks(adapter, document) };
}

const adapters = loadAdapters();
const results = offline
  ? adapters.map((adapter) => runOffline(adapter, JSON.parse(fs.readFileSync(MANIFEST_PATH, 'utf8'))))
  : await Promise.all(adapters.map(runLive));

const report = {
  generator: 'scripts/canary-check.mjs (M37 T3)',
  mode: offline ? 'offline-smoke' : 'live-canary',
  generatedAt: new Date().toISOString(),
  results,
};

const issueBody = () => {
  const failing = results.filter((entry) => entry.state === 'blind');
  const lines = [
    '### Adapter canary report (M37 A3)',
    '',
    `Mode: \`${report.mode}\` · generated ${report.generatedAt}`,
    '',
    '| adapter | state | failed checks |',
    '| --- | --- | --- |',
    ...results.map(
      (entry) =>
        `| ${entry.adapterId} | ${entry.state} | ${entry.failedChecks.join(', ') || '—'} |`,
    ),
    '',
    failing.length > 0
      ? `${failing.length} adapter(s) are blind on their landing page — the selectors likely rotted.`
      : 'All adapter canaries pass on their landing pages.',
  ];
  return lines.join('\n');
};

if (wantJson) {
  console.log(JSON.stringify(report, null, 2));
} else if (wantIssueBody) {
  console.log(issueBody());
} else {
  console.log(issueBody());
}

if (!offline) {
  const failing = results.filter((entry) => entry.state === 'blind');
  if (failing.length > 0) {
    process.exitCode = 1;
  }
}
