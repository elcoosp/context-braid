import { test, expect, chromium } from '@playwright/test';
import path from 'node:path';
import os from 'node:os';
import fs from 'node:fs';

test.skip(({ browserName }) => browserName !== 'chromium', 'chromium-extension only');

/**
 * M39 T4 — Playwright test with a mock SPA that switches conversations
 * containing old ZIP links (`docs/milestones/M39.md`).
 *
 * The acceptance criteria pinned here, quoted from the roadmap:
 *
 * - **A1** "Switching to a historical conversation triggers zero downloads
 *   (regression test)."
 * - **A2** "A ZIP produced in the active turn is still downloaded exactly
 *   once."
 *
 * The harness serves one minimal SPA behind the real z.ai URL (the adapter
 * match patterns gate the content script), switches conversations with
 * `history.pushState` and counts every artifact request the real extension
 * (content script + background worker, MV3) makes. No daemon: the download
 * decision under test is the M39 content-script identity flow.
 */

test.setTimeout(120_000);

const OLD_ZIP = 'https://chat.z.ai/api/v1/storage/chats/old/files/report-old.zip';
const FRESH_ZIP = 'https://chat.z.ai/api/v1/storage/chats/new/files/report-fresh.zip';

const PK_HEADER = [0x50, 0x4b, 0x03, 0x04, 0x14, 0x00, 0x00, 0x00];

/** Minimal SPA shell: `window.cbRender(conversation)` swaps conversations
 * through History API — exactly the SPA pattern that broke the legacy
 * content script (M39 "Why this matters"). */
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

test('M39 T4/A1+A2 — historical conversations download nothing, the active turn downloads exactly once', async () => {
  const rootDir = path.resolve(import.meta.dirname, '../../../../');
  const extPath = path.join(rootDir, 'packages/extension/.output/chrome-mv3');
  if (!fs.existsSync(path.join(extPath, 'manifest.json'))) {
    throw new Error('extension build missing — run `pnpm --filter @context-braid/extension build` first');
  }

  const hits = new Map<string, number>();
  const count = (url: URL): void => {
    hits.set(url.pathname, (hits.get(url.pathname) ?? 0) + 1);
  };
  /** Console + background download-log capture for diagnostics. */
  const pageLogs: string[] = [];
  const backgroundLogs: Array<{ event: string; url?: string }> = [];

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'braid-e2e-spa-'));
  const context = await chromium.launchPersistentContext(path.join(tmpDir, 'profile'), {
    channel: 'chromium',
    args: [
      `--disable-extensions-except=${extPath}`,
      `--load-extension=${extPath}`,
    ],
  });

  try {
    // The z.ai page body comes from the mock SPA; the artifact requests are
    // counted and answered with real ZIP bytes (PK header, M0 H-049 guard).
    await context.route('https://chat.z.ai/**', (route) =>
      route.fulfill({ status: 200, contentType: 'text/html', body: spaHtml() }),
    );
    await context.route('**/api/v1/storage/**', (route) => {
      count(new URL(route.request().url()));
      return route.fulfill({
        status: 200,
        contentType: 'application/zip',
        body: Buffer.from(PK_HEADER),
      });
    });

    const page = await context.newPage();
    page.on('console', (msg) => pageLogs.push(msg.text()));

    // M45 consent model (`docs/milestones/M45.md`): the content script ships
    // nowhere at install time — it is registered dynamically once the user
    // grants the platform. The M39 flow under test presupposes the
    // post-consent state, so the harness seeds it through the same seams
    // the production consent path uses: the `platformSettings` storage key
    // (`setPlatformEnabled`) and the `scripting.registerContentScripts`
    // shape `syncPlatformRegistrations` builds (`platform-content-zai` over
    // the manifest content-script file). The grant dialog itself is Chrome
    // UI, not scriptable from Playwright — the consent flow stays pinned by
    // the m45 unit tests over the polyfill fake (M26 T3).
    for (let i = 0; i < 20 && context.serviceWorkers().length === 0; i++) {
      await page.waitForTimeout(250);
    }
    const worker = context.serviceWorkers().at(-1);
    if (!worker) throw new Error('the background service worker did not start');
    await worker.evaluate(async () => {
      const manifest = browser.runtime.getManifest();
      const files = manifest.content_scripts?.at(0)?.js ?? ['content-scripts/content.js'];
      await browser.scripting.registerContentScripts([
        {
          id: 'platform-content-zai',
          matches: ['https://chat.z.ai/*'],
          js: files,
          persistAcrossSessions: true,
        },
      ]);
      await browser.storage.local.set({
        'platformSettings.zai': { enabled: true, notifications: true, autoDownload: true },
      });
    });

    // Poll the background's authoritative download log (storage.local,
    // `cb_autodownload_logs`): every download_started / rejected_* event the
    // MV3 worker records, including ones outside the route interceptor.
    const readBackgroundLogs = async (): Promise<void> => {
      for (let i = 0; i < 10 && context.serviceWorkers().length === 0; i++) {
        await page.waitForTimeout(500);
      }
      const worker = context.serviceWorkers().at(-1);
      if (!worker) return;
      try {
        const entries = (await worker.evaluate(async () => {
          const data = (await browser.storage.local.get('cb_autodownload_logs')) as Record<
            string,
            Array<{ event: string; url?: string }>
          >;
          return data['cb_autodownload_logs'] ?? [];
        })) as Array<{ event: string; url?: string }>;
        backgroundLogs.splice(0, backgroundLogs.length, ...entries);
      } catch {
        // The worker may be gone between ticks; the next poll retries.
      }
    };

    await page.goto('https://chat.z.ai/c/old-conv');
    await page.evaluate((zip) => {
      (window as unknown as { cbRender: (conv: { id: string; zip?: string }) => void }).cbRender({
        id: 'old-conv',
        zip,
      });
    }, OLD_ZIP);

    // Boot: the first sight of the historical conversation captures the
    // baseline — the old ZIP renders but must not download (A1).
    await page.waitForTimeout(4500);
    expect(hits.get(new URL(OLD_ZIP).pathname) ?? 0).toBe(0);

    // T1: an in-app switch to another historical conversation (no ZIPs).
    await page.evaluate(() => {
      (window as unknown as { cbRender: (conv: { id: string }) => void }).cbRender({
        id: 'hist-conv',
      });
    });
    await page.waitForTimeout(3500);

    // A1 regression: back to the historical conversation with its old ZIP —
    // still zero downloads.
    await page.evaluate((zip) => {
      (window as unknown as { cbRender: (conv: { id: string; zip?: string }) => void }).cbRender({
        id: 'old-conv',
        zip,
      });
    }, OLD_ZIP);
    await page.waitForTimeout(3500);
    expect(hits.get(new URL(OLD_ZIP).pathname) ?? 0).toBe(0);

    // T2: a conversation created during this session — the id changes while
    // the agent streams, so no historical baseline applies.
    await page.evaluate(() => {
      (window as unknown as { cbRender: (conv: { id: string; working?: boolean }) => void }).cbRender({
        id: 'new-conv',
        working: true,
      });
    });
    await page.waitForTimeout(3000);

    // A2: the active turn completes and its ZIP renders — downloaded
    // exactly once.
    await page.evaluate((zip) => {
      (window as unknown as { cbRender: (conv: { id: string; zip?: string }) => void }).cbRender({
        id: 'new-conv',
        zip,
      });
    }, FRESH_ZIP);
    await page.waitForTimeout(4500);
    await readBackgroundLogs();

    const downloadStarts = backgroundLogs.filter(
      (entry) => entry.event === 'download_started',
    );
    const oldZipDownloads = downloadStarts.filter((entry) => entry.url === OLD_ZIP);
    const freshZipDownloads = downloadStarts.filter((entry) => entry.url === FRESH_ZIP);
    if (freshZipDownloads.length !== 1 || oldZipDownloads.length !== 0) {
      console.error('page console:\n' + pageLogs.join('\n'));
      console.error('background log:\n' + JSON.stringify(backgroundLogs, null, 2));
    }
    expect(oldZipDownloads).toHaveLength(0);
    expect(freshZipDownloads).toHaveLength(1);

    // The dedup key holds: continued ticks do not re-download (INV-14).
    await page.waitForTimeout(13_000);
    await readBackgroundLogs();
    const finalStarts = backgroundLogs.filter((entry) => entry.event === 'download_started');
    expect(finalStarts.filter((entry) => entry.url === FRESH_ZIP)).toHaveLength(1);
    expect(finalStarts.filter((entry) => entry.url === OLD_ZIP)).toHaveLength(0);
  } finally {
    await context.close();
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});
