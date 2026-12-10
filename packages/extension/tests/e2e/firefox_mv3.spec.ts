import { test, expect, firefox } from '@playwright/test';
import path from 'node:path';
import fs from 'node:fs';

/**
 * M49 T3/A1 (`docs/milestones/M49.md`) — the Firefox-engine e2e leg.
 *
 * Acceptance criterion pinned (quoted from the roadmap):
 *
 * > **A1.** Feature parity table shows no unexplained gaps; E2E passes on
 * > Firefox.
 *
 * Playwright cannot load a WebExtension into Firefox, so this leg drives
 * the **built firefox-mv3 content script** — the code the engine actually
 * differs on — inside a real headless Firefox page, with a minimal
 * `browser` shim standing in for the extension runtime (the shim records
 * the `TAB_CONTEXT_UPDATE` / `AUTO_DOWNLOAD_ZIP` messages the script sends
 * to the worker). The classification, conversation-identity and
 * download-decision logic under test is the same bundled code the MV3
 * build ships; the worker half is engine-agnostic JavaScript already
 * covered by the browser-fake unit suite (`tests/unit/background_worker`).
 */

test.skip(({ browserName }) => browserName !== 'firefox', 'firefox-engine only');

test.setTimeout(120_000);

const OLD_ZIP = 'https://chat.z.ai/api/v1/storage/chats/old/files/report-old.zip';
const FRESH_ZIP = 'https://chat.z.ai/api/v1/storage/chats/new/files/report-fresh.zip';

const PK_HEADER = [0x50, 0x4b, 0x03, 0x04, 0x14, 0x00, 0x00, 0x00];

/** The same SPA shell the M39 chromium leg uses (one `cbRender` per conversation). */
function spaHtml(): string {
  return `<!doctype html>
<html>
  <head><title>SPA conversations</title></head>
  <body>
    <main><section class="chat" id="conv"></section></main>
    <script>
      window.cbRender = function (conv) {
        history.pushState({}, '', '/c/' + conv.id);
        var section = document.getElementById('conv');
        var prompt = '<nav><span class="VndcI" title="SPA prompt">SPA prompt</span></nav>' +
          '<div data-user-bubble="true">SPA prompt</div>';
        if (conv.working) {
          section.innerHTML = prompt +
            '<div data-slot="agent-thinking"><div data-slot="agent-thinking-label">Running tests</div></div>' +
            '<button aria-label="Stop">Stop</button>';
        } else if (conv.zip) {
          section.innerHTML = prompt +
            '<a id="zip" href="' + conv.zip + '" download="report.zip">report.zip</a>';
        } else {
          section.innerHTML = prompt +
            '<div data-message-author-role="assistant">All set.</div>';
        }
      };
    </script>
  </body>
</html>`;
}

/** Minimal extension-runtime shim: records every message the content
 * script sends the worker (the senders chain `.catch`, so the shim returns
 * a resolved promise), backs `storage.session` with sessionStorage exactly
 * like the script's own fallback, and keeps `storage.local` settings
 * enabled. */
const SHIM = `
  window.__cbMessages = [];
  globalThis.browser = {
    runtime: {
      id: 'firefox-mv3-e2e',
      sendMessage: (msg) => {
        window.__cbMessages.push(JSON.parse(JSON.stringify(msg)));
        return Promise.resolve();
      },
      onMessage: { addListener: () => {} },
    },
    storage: {
      session: window.sessionStorage,
      local: {
        get: async () => ({}),
        set: async () => {},
      },
    },
  };
`;

test('M49 A1 — the firefox-mv3 content script classifies states and honors the conversation baseline on Firefox', async ({ page }) => {
  const rootDir = path.resolve(import.meta.dirname, '../../../../');
  const scriptPath = path.join(
    rootDir,
    'packages/extension/.output/firefox-mv3/content-scripts/content.js',
  );
  if (!fs.existsSync(scriptPath)) {
    throw new Error(
      'firefox-mv3 build missing — run `pnpm --filter @context-braid/extension build:firefox-mv3` first',
    );
  }
  const contentScript = fs.readFileSync(scriptPath, 'utf8');

  await page.route('https://chat.z.ai/**', (route) =>
    route.fulfill({ status: 200, contentType: 'text/html', body: spaHtml() }),
  );
  await page.route('**/api/v1/storage/**', (route) =>
    route.fulfill({
      status: 200,
      contentType: 'application/zip',
      body: Buffer.from(PK_HEADER),
    }),
  );

  await page.addInitScript(SHIM);
  // The shim mounts at document_start; the script itself is injected after
  // load — the real extension runs it at document_idle, when
  // `document.body` exists (the engine's scoped observers need it).
  await page.goto('https://chat.z.ai/c/old-conv');
  await page.evaluate(contentScript);
  await page.evaluate((zip) => {
    (window as unknown as { cbRender: (conv: Record<string, unknown>) => void }).cbRender({
      id: 'old-conv',
      zip,
    });
  }, OLD_ZIP);

  const messages = async (): Promise<Array<Record<string, unknown>>> =>
    page.evaluate(() => (window as unknown as { __cbMessages: Array<Record<string, unknown>> }).__cbMessages);

  // The historical conversation's ZIP is baseline-captured (M39 A1 parity
  // on the Firefox engine): fetches may probe it, but no download decision.
  await expect
    .poll(async () => (await messages()).filter((m) => m['type'] === 'AUTO_DOWNLOAD_ZIP').length, {
      timeout: 15_000,
    })
    .toBe(0);

  // The active turn: working state is classified, then the fresh ZIP is
  // auto-download-decided exactly once (M39 A2 parity).
  await page.evaluate(() => {
    (window as unknown as { cbRender: (conv: Record<string, unknown>) => void }).cbRender({
      id: 'new-conv',
      working: true,
    });
  });
  await expect
    .poll(async () => (await messages()).some((m) => m['status'] === 'working'), {
      timeout: 15_000,
    })
    .toBe(true);

  await page.evaluate((zip) => {
    (window as unknown as { cbRender: (conv: Record<string, unknown>) => void }).cbRender({
      id: 'new-conv',
      zip,
    });
  }, FRESH_ZIP);
  await expect
    .poll(async () => (await messages()).filter((m) => m['type'] === 'AUTO_DOWNLOAD_ZIP').length, {
      timeout: 20_000,
    })
    .toBe(1);
  // The worker-side ZIP validation fetch (verifyRemoteZipBeforeDownload)
  // is out of scope here — no worker runs in this leg; the chromium
  // extension leg and the background-worker unit suite cover it.

  // Back to the historical conversation: still zero additional downloads.
  await page.evaluate((zip) => {
    (window as unknown as { cbRender: (conv: Record<string, unknown>) => void }).cbRender({
      id: 'old-conv',
      zip,
    });
  }, OLD_ZIP);
  await page.waitForTimeout(3_000);
  expect(
    (await messages()).filter((m) => m['type'] === 'AUTO_DOWNLOAD_ZIP').length,
  ).toBe(1);
});
