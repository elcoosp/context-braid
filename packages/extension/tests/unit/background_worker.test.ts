/**
 * M26 T3 — the background worker under a `webextension-polyfill` fake with
 * simulated MV3 service-worker restarts.
 * `docs/milestones/M26.md`
 *
 * Milestone acceptance criterion pinned here (quote for plan-fidelity):
 * - **M26 T3** — "Unit-test the background worker through a
 *   `webextension-polyfill` fake (alarms, tabs, webRequest, downloads,
 *   storage) with simulated MV3 service-worker restarts."
 * - **M26 A2 (guard)** — the per-tab 30-second ZIP throttle the harness
 *   pins here is the "30-second ZIP throttle" A2 references; the SPA
 *   mass-download bug was fixed under M0 (H-049/H-050) and its extractor
 *   guards stay pinned by `tests/unit/autodownload_zip.test.ts`.
 *
 * The worker module is imported fresh per simulated restart
 * (`vi.resetModules()`) while the `FakeStorageBackend` persists — exactly
 * the MV3 contract: the service worker dies, `storage.local`/`storage.session`
 * survive, and the new worker must restore its dedup state.
 */
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { FakeBrowser, FakeStorageBackend, type FakeNativePort } from '@context-braid/testkit/browser-fake';
import { startMockAgentSites } from '@context-braid/testkit/mock-sites';

const sites = await startMockAgentSites({ port: 0 });
const realSetTimeout = globalThis.setTimeout.bind(globalThis);
const ZIP_A = `${sites.url}/zip/report-a.zip`;
const ZIP_B = `${sites.url}/zip/report-b.zip`;

let capturedInit: (() => void) | null = null;

async function settle(ms: number): Promise<void> {
  if (vi.isFakeTimers()) {
    await vi.advanceTimersByTimeAsync(ms);
  } else {
    await new Promise((resolve) => setTimeout(resolve, ms));
  }
}

/** Polls until `cond` holds — network round-trips to the local mock sites
 * resolve on real I/O even under fake timers, so download assertions wait
 * instead of racing. */
async function waitFor(cond: () => boolean, what: string): Promise<void> {
  for (let i = 0; i < 300; i++) {
    if (cond()) return;
    await settle(25);
    // Yield a real event-loop turn: local mock-site I/O resolves on real
    // time even under fake timers, so a loaded host must not starve it.
    await new Promise((resolve) => realSetTimeout(resolve, 10));
  }
  throw new Error(`condition not met: ${what}`);
}


async function initBackground(
  backend: FakeStorageBackend,
  seed?: (fake: FakeBrowser) => void,
): Promise<{ fake: FakeBrowser; port: FakeNativePort }> {
  const fake = new FakeBrowser({ storage: backend });
  seed?.(fake);
  (globalThis as unknown as { browser: FakeBrowser }).browser = fake;
  (globalThis as unknown as { defineBackground: (fn: () => void) => void }).defineBackground = (
    fn: () => void,
  ) => {
    capturedInit = fn;
  };
  vi.resetModules();
  await import('../../entrypoints/background/index');
  expect(capturedInit, 'defineBackground captured the init callback').toBeTypeOf('function');
  capturedInit!();
  // Let the storage restoration promises and the initial probe settle.
  await settle(50);
  const port = fake.nativePorts.at(-1) ?? (undefined as unknown as FakeNativePort);
  return { fake, port };
}

function lastSyncTabs(fake: FakeBrowser): { tabs: Array<Record<string, unknown>> } | undefined {
  const port = fake.nativePorts.at(-1);
  if (!port) return undefined;
  for (let i = port.sent.length - 1; i >= 0; i--) {
    const msg = port.sent[i] as { type?: string; tabs?: Array<Record<string, unknown>> };
    if (msg.type === 'sync_tabs') return msg as { tabs: Array<Record<string, unknown>> };
  }
  return undefined;
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('M26 T3 — background worker over the polyfill fake', () => {
  it('tracks the network blip as a turn and holds its completed state (M38 A2 + M40 T2)', async () => {
    const backend = new FakeStorageBackend();
    const { fake } = await initBackground(backend);

    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv1', title: 'Conv 1', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 7, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(200);
    expect(lastSyncTabs(fake)?.tabs.at(0)?.status).toBe('idle');

    await fake.webRequest.onBeforeRequest.fire({
      tabId: 7,
      requestId: 'n1',
      method: 'POST',
      url: 'https://chat.z.ai/api/chat/completions',
    });
    await vi.advanceTimersByTimeAsync(200);
    expect(lastSyncTabs(fake)?.tabs.at(0)?.status).toBe('working');

    // M38 A2: the request end is recorded evidence, never a downgrade —
    // and M40 T2: the drained bookkeeping closes the (anchor-less) turn,
    // so the machine lands on `completed`, never on `idle` (the pre-M38
    // `markNetworkRequestEnd` overwrite is the pinned bug).
    await fake.webRequest.onCompleted.fire({
      tabId: 7,
      requestId: 'n1',
      url: 'https://chat.z.ai/api/chat/completions',
      statusCode: 200,
      type: 'xmlhttprequest',
    });
    await vi.advanceTimersByTimeAsync(300);
    expect(lastSyncTabs(fake)?.tabs.at(0)?.status, 'the completed turn must not flip to idle').toBe('completed');

    // The engine tick (dom evidence) confirms idle — and M38 A2 holds: a
    // dom idle claim never downgrades a finished turn.
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv1', title: 'Conv 1', status: 'idle', contextSnippet: '', browserName: 'chrome', hidden: false },
      { tab: { id: 7, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(1_500);
    expect(lastSyncTabs(fake)?.tabs.at(0)?.status, 'A2: completed survives the idle claim').toBe('completed');
  });

  it('never downgrades a completed turn back to idle (H-037 contract)', async () => {
    const backend = new FakeStorageBackend();
    const { fake } = await initBackground(backend);
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv2', title: 'Conv 2', status: 'completed', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 7, windowId: 10, openerTabId: null, incognito: false } },
    );
    await fake.webRequest.onCompleted.fire({
      tabId: 7,
      requestId: 'n2',
      url: 'https://chat.z.ai/api/chat/completions',
      statusCode: 200,
      type: 'xmlhttprequest',
    });
    await vi.advanceTimersByTimeAsync(300);
    expect(lastSyncTabs(fake)?.tabs.at(0)?.status).toBe('completed');
  });

  it('throttles ZIP auto-downloads to one per tab per 30 seconds (A2 guard)', async () => {
    const backend = new FakeStorageBackend();
    backend.local.seed('autoDownloadZip', true);
    const { fake } = await initBackground(backend);

    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv3', title: 'Conv 3', status: 'completed', zipDownloadUrl: ZIP_A, contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    // The ZIP payload is verified over the network before the download starts.
    await waitFor(() => fake.downloads.calls.length === 1, 'first ZIP downloads');
    expect(fake.downloads.calls, 'first ZIP downloads immediately').toHaveLength(1);

    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv3', title: 'Conv 3', status: 'completed', zipDownloadUrl: ZIP_B, contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(300);
    expect(fake.downloads.calls, 'second ZIP within 30 s is throttled').toHaveLength(1);

    await vi.advanceTimersByTimeAsync(30_000);
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv3', title: 'Conv 3', status: 'completed', zipDownloadUrl: ZIP_B, contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await waitFor(() => fake.downloads.calls.length === 2, 'post-window ZIP downloads');
    expect(fake.downloads.calls, 'after the 30 s window the new ZIP downloads').toHaveLength(2);
    expect(fake.downloads.calls[1]!.url).toBe(ZIP_B);
  });

  it('restores downloadedZips from storage.local across an MV3 restart and never re-downloads', async () => {
    const backend = new FakeStorageBackend();
    backend.local.seed('autoDownloadZip', true);
    const first = await initBackground(backend);
    await first.fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv4', title: 'Conv 4', status: 'completed', zipDownloadUrl: ZIP_A, contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await waitFor(() => first.fake.downloads.calls.length === 1, 'first worker downloads the ZIP');
    expect(first.fake.downloads.calls).toHaveLength(1);

    // MV3 kill + restart: fresh worker, same storage.
    const second = await initBackground(backend);
    expect(second.fake.downloads.calls).toHaveLength(0);
    await second.fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv4', title: 'Conv 4', status: 'completed', zipDownloadUrl: ZIP_A, contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(300);
    expect(second.fake.downloads.calls, 'restored dedup set blocks the re-download').toHaveLength(0);
  });

  it('restores the tab snapshot from storage.session across an MV3 restart (H-050)', async () => {
    const backend = new FakeStorageBackend();
    backend.session.seed('tabCache', [
      {
        browser: 'chrome',
        window_id: 10,
        tab_id: 9,
        opener_tab_id: null,
        incognito: false,
        url: 'https://qwen.ai/c/fix-parser',
        title: 'Fix parser',
        status: 'working',
        context_snippet: '',
        updated_at_ms: 1,
      },
    ]);
    // The restored tab must still exist after the restart (a real worker
    // finds its tabs again); otherwise the poll probe prunes it as stale.
    const { fake } = await initBackground(backend, (fakeToSeed) => {
      fakeToSeed.seedTab({ id: 9, windowId: 10, url: 'https://qwen.ai/c/fix-parser', active: true });
    });
    await vi.advanceTimersByTimeAsync(200);
    const sync = lastSyncTabs(fake);
    expect(sync?.tabs.at(0)?.tab_id).toBe(9);
    expect(sync?.tabs.at(0)?.status).toBe('working');
  });

  it('re-baselines the cached tab on SPA route changes (H-049)', async () => {
    const backend = new FakeStorageBackend();
    const { fake } = await initBackground(backend);
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/one', title: 'One', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(200);

    await fake.tabs.onUpdated.fire(5, { url: 'https://chat.z.ai/c/two' }, { id: 5, title: 'Two' });
    await vi.advanceTimersByTimeAsync(200);
    const sync = lastSyncTabs(fake);
    expect(sync?.tabs.at(0)?.url).toBe('https://chat.z.ai/c/two');
    expect(sync?.tabs.at(0)?.title).toBe('Two');
  });

  it('drops cache entries for tabs that no longer exist on the poll alarm', async () => {
    const backend = new FakeStorageBackend();
    const { fake } = await initBackground(backend);
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/gone', title: 'Gone', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(200);
    expect(lastSyncTabs(fake)?.tabs).toHaveLength(1);

    // The tab closed while the worker was asleep; the next poll alarm prunes
    // it from the worker cache, so the next flush reports only live tabs.
    await fake.alarms.onAlarm.fire({ name: 'contextbraid-poll-bg-tabs' });
    await vi.advanceTimersByTimeAsync(200);
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/fresh', title: 'Fresh', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 6, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(200);
    const tabs = lastSyncTabs(fake)?.tabs ?? [];
    expect(tabs.map((t) => t.tab_id), 'pruned tab must not reappear in sync_tabs').toEqual([6]);
  });

  it('persists the daemon-provided autoDownloadZip flag (sync_config)', async () => {
    const backend = new FakeStorageBackend();
    const { fake } = await initBackground(backend);
    // Trigger one flush so the native-messaging port exists, then replay the
    // daemon's sync_config reply on it.
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv5', title: 'Conv 5', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 7, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(200);
    const port = fake.nativePorts.at(-1)!;
    await port.receiveMessage({ type: 'sync_config', auto_download_zip: true });
    await vi.advanceTimersByTimeAsync(100);
    expect(backend.local.peek('autoDownloadZip')).toBe(true);
  });

  it('drops a disabled platform from sync_tabs and skips its ZIP auto-download (M42 A2/T3)', async () => {
    const backend = new FakeStorageBackend();
    backend.local.seed('autoDownloadZip', true);
    const { fake } = await initBackground(backend);

    // A wave-2 grok tab lands completed with a ZIP: while the platform is
    // enabled (the default) it is reported and its ZIP auto-downloads.
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://grok.com/chat/conv42', title: 'Conv 42', status: 'completed', zipDownloadUrl: ZIP_A, contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(200);
    expect(
      lastSyncTabs(fake)?.tabs.map((t) => t.url),
      'the enabled grok tab is reported',
    ).toContain('https://grok.com/chat/conv42');
    await waitFor(() => fake.downloads.calls.length === 1, 'grok ZIP downloads while enabled');

    // Disable grok through the M42 settings seam: the storage change fires
    // the area's onChanged event, which refreshes the worker's cache.
    await fake.storage.local.set({
      'platformSettings.grok': { enabled: false, notifications: true, autoDownload: true },
    });
    await vi.advanceTimersByTimeAsync(50);

    // The next flush reports WITHOUT the disabled platform's tab, and a new
    // ZIP on that tab never downloads (A2: removed at runtime).
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://grok.com/chat/conv42', title: 'Conv 42', status: 'completed', zipDownloadUrl: ZIP_B, contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(200);
    expect(
      lastSyncTabs(fake)?.tabs.map((t) => t.url),
      'M42 A2 — the disabled grok tab is not reported',
    ).not.toContain('https://grok.com/chat/conv42');
    expect(
      fake.downloads.calls,
      'M42 A2 — no ZIP downloads for a disabled platform',
    ).toHaveLength(1);
  });
});

afterAll(() => {
  sites.close();
});
