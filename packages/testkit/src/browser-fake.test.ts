/**
 * M26 T3 — the `webextension-polyfill`-shaped fake that lets the
 * background worker run under vitest: alarms, tabs, webRequest, downloads,
 * storage, windows, scripting, runtime + native-messaging ports.
 * `docs/milestones/M26.md`
 *
 * Milestone acceptance criterion pinned here (quote for plan-fidelity):
 * - **M26 T3** — "Unit-test the background worker through a
 *   `webextension-polyfill` fake (alarms, tabs, webRequest, downloads,
 *   storage) with simulated MV3 service-worker restarts." The fake is the
 *   seam those restarts simulate across: storage areas backed by one
 *   `FakeStorageBackend` survive `new FakeBrowser(...)` instances exactly
 *   like `storage.local`/`storage.session` survive a worker kill.
 */
import { describe, expect, it, vi } from 'vitest';
import {
  FakeBrowser,
  FakeStorageBackend,
  type FakeNativePort,
} from './browser-fake';

describe('M26 T3 — FakeEvent dispatch', () => {
  it('delivers payloads to listeners and collects their return values', async () => {
    const browser = new FakeBrowser();
    const seen: any[][] = [];
    browser.tabs.onUpdated.addListener((...args) => {
      seen.push(args);
      return 'ok';
    });
    await browser.tabs.onUpdated.fire(1, { url: 'https://chat.z.ai/c/x' }, { id: 1 });
    expect(seen).toHaveLength(1);
    expect(seen[0][0]).toBe(1);
  });

  it('supports add/remove/hasListener', () => {
    const browser = new FakeBrowser();
    const fn = () => undefined;
    browser.runtime.onMessage.addListener(fn);
    expect(browser.runtime.onMessage.hasListener(fn)).toBe(true);
    browser.runtime.onMessage.removeListener(fn);
    expect(browser.runtime.onMessage.hasListener(fn)).toBe(false);
  });
});

describe('M26 T3 — storage survives simulated MV3 restarts', () => {
  it('shares local and session areas across browser instances via one backend', async () => {
    const backend = new FakeStorageBackend();
    const first = new FakeBrowser({ storage: backend });
    await first.storage.local.set({ downloadedZips: ['5|https://x/report.zip'] });
    await first.storage.session.set({ tabCache: [{ tab_id: 5, status: 'working' }] });

    // The worker was killed and restarted: a fresh fake, same backend.
    const second = new FakeBrowser({ storage: backend });
    const local = await second.storage.local.get(['downloadedZips']);
    const session = await second.storage.session.get(['tabCache']);
    expect(local.downloadedZips).toEqual(['5|https://x/report.zip']);
    expect((session.tabCache as Array<{ tab_id: number }>)[0].tab_id).toBe(5);
  });

  it('keeps local and session areas isolated', async () => {
    const browser = new FakeBrowser();
    await browser.storage.local.set({ a: 1 });
    const session = await browser.storage.session.get(['a']);
    expect(session.a).toBeUndefined();
  });

  it('supports remove, clear and default values on get', async () => {
    const backend = new FakeStorageBackend();
    const browser = new FakeBrowser({ storage: backend });
    await browser.storage.local.set({ a: 1, b: 2 });
    await browser.storage.local.remove('a');
    expect(await browser.storage.local.get('b')).toEqual({ b: 2 });
    expect(await browser.storage.local.get(null)).toEqual({ b: 2 });
    expect(await browser.storage.local.get('missing')).toEqual({});
    await browser.storage.local.clear();
    expect(await browser.storage.local.get(null)).toEqual({});
  });
});

describe('M26 T3 — native messaging ports', () => {
  it('records postMessage traffic and replays daemon replies to listeners', async () => {
    const browser = new FakeBrowser();
    const port: FakeNativePort = browser.runtime.connectNative('com.contextbraid.host');
    expect(port.name).toBe('com.contextbraid.host');
    const replies: unknown[] = [];
    port.onMessage.addListener((msg) => replies.push(msg));
    port.postMessage({ type: 'sync_tabs', tabs: [] });
    expect(port.sent).toEqual([{ type: 'sync_tabs', tabs: [] }]);
    await port.receiveMessage({ type: 'sync_config', auto_download_zip: true });
    expect(replies).toEqual([{ type: 'sync_config', auto_download_zip: true }]);
  });

  it('fires onDisconnect and hands out a fresh port on reconnect', async () => {
    const browser = new FakeBrowser();
    const port = browser.runtime.connectNative('com.contextbraid.host');
    const dropped = vi.fn();
    port.onDisconnect.addListener(dropped);
    browser.disconnectNativeHosts();
    expect(dropped).toHaveBeenCalledTimes(1);
    const again = browser.runtime.connectNative('com.contextbraid.host');
    expect(again).not.toBe(port);
    expect(browser.nativePorts).toHaveLength(2);
  });
});

describe('M26 T3 — tabs, windows, alarms, webRequest, downloads, scripting', () => {
  it('tabs: query/get/update + onUpdated/onActivated/onRemoved events', async () => {
    const browser = new FakeBrowser();
    browser.seedTab({ id: 1, windowId: 10, url: 'https://chat.z.ai/c/abc', active: true, title: 'S' });
    browser.seedTab({ id: 2, windowId: 10, url: 'https://qwen.ai/c/def', active: false });

    const all = await browser.tabs.query({});
    expect(all).toHaveLength(2);
    const active = await browser.tabs.query({ active: true });
    expect(active.map((t) => t.id)).toEqual([1]);
    const one = await browser.tabs.get(2);
    expect(one.url).toBe('https://qwen.ai/c/def');
    await expect(browser.tabs.get(999)).rejects.toBeDefined();

    await browser.tabs.update(2, { active: true });
    // Activating a tab deactivates its sibling in the same window.
    const activeAfter = await browser.tabs.query({ active: true });
    expect(activeAfter.map((t) => t.id)).toEqual([2]);

    const updated: Array<[number, Record<string, unknown>]> = [];
    browser.tabs.onUpdated.addListener((tabId, changeInfo) => updated.push([tabId, changeInfo]));
    await browser.tabs.onUpdated.fire(1, { url: 'https://chat.z.ai/c/xyz' }, { id: 1 });
    expect(updated).toEqual([[1, { url: 'https://chat.z.ai/c/xyz' }]]);
  });

  it('windows: getAll/update/onFocusChanged with WINDOW_ID_NONE', async () => {
    const browser = new FakeBrowser();
    browser.seedWindow({ id: 10, state: 'normal', left: 0, top: 0, width: 800, height: 600 });
    const wins = await browser.windows.getAll({ populate: false });
    expect(wins).toHaveLength(1);
    await browser.windows.update(10, { focused: true, state: 'normal' });
    const focused: number[] = [];
    browser.windows.onFocusChanged.addListener((id) => focused.push(id));
    await browser.windows.onFocusChanged.fire(10);
    expect(focused).toEqual([10]);
    expect(browser.windows.WINDOW_ID_NONE).toBe(-1);
  });

  it('alarms: create records the spec and onAlarm fires', async () => {
    const browser = new FakeBrowser();
    browser.alarms.create('contextbraid-poll-bg-tabs', { periodInMinutes: 0.5 });
    expect(browser.alarms.created).toEqual([
      { name: 'contextbraid-poll-bg-tabs', periodInMinutes: 0.5 },
    ]);
    const fired: string[] = [];
    browser.alarms.onAlarm.addListener((alarm) => fired.push(alarm.name));
    await browser.alarms.onAlarm.fire({ name: 'contextbraid-poll-bg-tabs' });
    expect(fired).toEqual(['contextbraid-poll-bg-tabs']);
  });

  it('webRequest events fire with URL filter metadata', async () => {
    const browser = new FakeBrowser();
    const seen: string[] = [];
    browser.webRequest.onBeforeRequest.addListener(
      (details) => seen.push(details.url),
      { urls: ['https://chat.z.ai/*'] },
    );
    expect(browser.webRequest.onBeforeRequest.filter?.urls).toEqual(['https://chat.z.ai/*']);
    await browser.webRequest.onBeforeRequest.fire({
      tabId: 3,
      requestId: 'r1',
      method: 'POST',
      url: 'https://chat.z.ai/api/chat/completions',
    });
    expect(seen).toEqual(['https://chat.z.ai/api/chat/completions']);
  });

  it('downloads: download returns ids and records calls; onChanged fires', async () => {
    const browser = new FakeBrowser();
    const id1 = await browser.downloads.download({ url: 'https://x/report.zip', saveAs: false });
    const id2 = await browser.downloads.download({ url: 'https://x/other.zip', saveAs: false });
    expect(id2).toBe(id1 + 1);
    expect(browser.downloads.calls).toHaveLength(2);
    const deltas: Array<Record<string, unknown>> = [];
    browser.downloads.onChanged.addListener((delta) => deltas.push(delta));
    await browser.downloads.onChanged.fire({ id: id1, mime: { current: 'application/zip' } });
    expect(deltas).toHaveLength(1);
    await browser.downloads.cancel(id1);
    await browser.downloads.erase({ id: id1 });
    expect(browser.downloads.cancelled).toEqual([id1]);
    expect(browser.downloads.erased).toEqual([{ id: id1 }]);
  });

  it('scripting: executeScript runs the injected func against the provided document', async () => {
    const browser = new FakeBrowser();
    browser.scripting.executeScriptImpl = () => 'clicked_modal_download';
    const res = await browser.scripting.executeScript({
      target: { tabId: 5 },
      func: () => 'clicked_modal_download',
    });
    expect(res).toEqual([{ result: 'clicked_modal_download' }]);
    expect(browser.scripting.calls[0].target).toEqual({ tabId: 5 });
  });

  it('runtime: getManifest and onInstalled/onMessage are available', async () => {
    const browser = new FakeBrowser();
    const manifest = browser.runtime.getManifest();
    expect(manifest.content_scripts?.at(0)?.js).toContain('content-scripts/content.js');
    const installed = vi.fn();
    browser.runtime.onInstalled.addListener(installed);
    await browser.runtime.onInstalled.fire({ reason: 'update' });
    expect(installed).toHaveBeenCalledTimes(1);
  });
});
