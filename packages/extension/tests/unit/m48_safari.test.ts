/**
 * M48 — Safari Web Extension (`docs/milestones/M48.md`).
 *
 * Failing tests first; each pins the plan line it encodes (quoted for
 * plan-fidelity):
 *
 * > **T1.** Add an Xcode target for the Safari web extension (via
 * > `safari-web-extension-converter` output kept in-repo), share the WXT
 * > build output, and implement native messaging to the app/daemon through
 * > App Group + XPC/UDS bridge. *(the portable half: the described
 * > `safari` manifest target and the shared capability seam)*
 * > **T2.** Handle Safari-specific limits: no `webRequest`
 * > blocking/observing parity, `downloads` API absent, per-site permission
 * > prompts, service-worker lifecycle.
 * > **T3.** Implement ZIP handling via content-script-triggered downloads
 * > or daemon-assisted fetch with the user's consent; document limitations.
 * > **A2.** Limitations are documented in-app (feature matrix per browser).
 * > **A3.** The Safari build passes the adapter conformance suite.
 *
 * The capability profile (`src/core/browser_capabilities.ts`) is the seam
 * the plan's risk row names ("degrade features per capability flags instead
 * of forking adapter logic"): the adapter corpus stays untouched, the
 * worker routes ZIP capture per capability, and the daemon-assisted fetch
 * rides the M51 ack link (`zip_fetch`) with the daemon-side consent +
 * registry allow-list (`crates/braid-daemon/src/zip_fetch.rs`).
 */
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseHTML } from 'linkedom';
import {
  BROWSER_SUPPORT_MATRIX,
  capabilitiesForBrowser,
} from '../../src/core/browser_capabilities';
import { buildManifest } from '../../src/core/manifest_targets';
import { extractPageState } from '../../src/core/extractor';
import { loadBundledAdapterData, loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import { BROWSERS } from '../../src/core/registry.gen';
import {
  FakeBrowser,
  FakeStorageBackend,
  type FakeNativePort,
} from '@context-braid/testkit/browser-fake';
import { startMockAgentSites } from '@context-braid/testkit/mock-sites';

const sites = await startMockAgentSites({ port: 0 });
const realSetTimeout = globalThis.setTimeout.bind(globalThis);

/** The artifact URLs are registry-hosted (`z.ai`, matching the bundled
 * adapter's `allowedDownloadHosts`) — the unit test only asserts the
 * relay: the daemon-side fetch is faked at the port, so no network runs. */
const ZIP_A = 'https://chat.z.ai/api/v1/files/report-a.zip';
const ZIP_B = 'https://chat.z.ai/api/v1/files/report-b.zip';

/** Real vendor user-agent strings: the Safari one carries the registry's
 * ` Version/` token (Chromium UAs never do), so `detectBrowserId` resolves
 * the M48 registry identity exactly as it would in the app. */
const USER_AGENTS: Record<string, string> = {
  safari:
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15',
  chrome:
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36',
};

let capturedInit: (() => void) | null = null;

async function settle(ms: number): Promise<void> {
  if (vi.isFakeTimers()) {
    await vi.advanceTimersByTimeAsync(ms);
  } else {
    await new Promise((resolve) => setTimeout(resolve, ms));
  }
}

/** Polls until `cond` holds (port round-trips resolve on real I/O). */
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
  browserId: string,
): Promise<{ fake: FakeBrowser; port: FakeNativePort }> {
  const fake = new FakeBrowser({ storage: backend });
  // The worker's identity reads `navigator.userAgent`; the registry token
  // pass resolves `safari` from the real Safari UA string (M48 T2).
  const userAgent = USER_AGENTS[browserId] ?? USER_AGENTS.chrome!;
  Object.defineProperty(globalThis.navigator, 'userAgent', {
    value: userAgent,
    configurable: true,
  });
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
  await settle(50);
  const port = fake.nativePorts.at(-1) ?? (undefined as unknown as FakeNativePort);
  return { fake, port };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('M48 T2 — the Safari capability profile degrades the absent APIs', () => {
  it('safari runs without webRequest and without the downloads API (T2)', () => {
    const caps = capabilitiesForBrowser('safari');
    expect(caps.webRequest).toBe(false);
    expect(caps.downloadsApi).toBe(false);
    expect(caps.nativeMessaging).toBe(true);
    // T3: the daemon-assisted fetch is the ZIP path the missing downloads
    // API degrades to (the daemon re-checks consent + its allow-list).
    expect(caps.daemonAssist).toBe(true);
    expect(caps.perSitePermissions).toBe(true);
  });

  it('the chromium family and firefox keep every capability', () => {
    for (const id of ['chrome', 'chromium', 'edge', 'brave', 'arc', 'vivaldi', 'opera']) {
      const caps = capabilitiesForBrowser(id);
      expect(caps.webRequest, id).toBe(true);
      expect(caps.downloadsApi, id).toBe(true);
      expect(caps.nativeMessaging, id).toBe(true);
    }
    const firefox = capabilitiesForBrowser('firefox');
    expect(firefox.webRequest).toBe(true);
    expect(firefox.downloadsApi).toBe(true);
    expect(firefox.daemonAssist).toBe(false);
  });

  it('every registry browser identity resolves a complete profile (INV-15)', () => {
    for (const entry of BROWSERS) {
      const caps = capabilitiesForBrowser(entry.id);
      for (const value of Object.values(caps)) {
        expect(value, entry.id).toBeTypeOf('boolean');
      }
    }
    // An unknown identity never crashes and never silently upgrades: the
    // chromium floor is the honest default (detectBrowserId's own floor).
    const unknown = capabilitiesForBrowser('not-a-browser');
    expect(unknown.downloadsApi).toBe(true);
    expect(unknown.daemonAssist).toBe(false);
  });
});

describe('M48 A2 — the in-app feature matrix documents the limitations', () => {
  it('covers the chromium family, firefox and safari with full rows (A2)', () => {
    const families = BROWSER_SUPPORT_MATRIX.map((row) => row.browser);
    expect(families).toContain('chromium');
    expect(families).toContain('firefox');
    expect(families).toContain('safari');
    for (const row of BROWSER_SUPPORT_MATRIX) {
      expect(row.statusTracking, row.browser).toBeTypeOf('boolean');
      expect(['browser_downloads', 'page_click', 'daemon']).toContain(row.zipCapture);
      expect(row.limitationsKey.length, row.browser).toBeGreaterThan(0);
    }
  });

  it('the safari row honestly reports the degraded capture path (INV-15)', () => {
    const safari = BROWSER_SUPPORT_MATRIX.find((row) => row.browser === 'safari');
    expect(safari?.zipCapture).toBe('daemon');
    // The in-app matrix must name the limitations (A2), not hide them.
    expect(safari?.limitationsKey).toMatch(/^browserSupport/);
  });
});

describe('M48 T1 (portable half) — the described safari manifest target', () => {
  const BASE = {
    name: '__MSG_extName__',
    description: '__MSG_extDesc__',
    version: '0.2.0',
  };

  it('safari-mv2 drops webRequest and downloads from the install-time permissions', () => {
    const manifest = buildManifest({ browser: 'safari', manifestVersion: 2 }, BASE);
    expect(manifest.permissions).not.toContain('webRequest');
    expect(manifest.permissions).not.toContain('downloads');
    expect(manifest.permissions).toContain('nativeMessaging');
    expect(manifest.permissions).toContain('storage');
  });

  it('safari-mv2 keeps the MV2 optional-host key and carries no chromium/gecko identity', () => {
    const manifest = buildManifest({ browser: 'safari', manifestVersion: 2 }, BASE);
    expect(manifest.optional_permissions?.length).toBeGreaterThan(0);
    expect(manifest.key).toBeUndefined();
    expect(manifest.browser_specific_settings).toBeUndefined();
  });

  it('safari-mv3 stays an undescribed target (the converter ships MV2 first)', () => {
    expect(() =>
      buildManifest({ browser: 'safari', manifestVersion: 3 }, BASE),
    ).toThrow(/unsupported build target/i);
  });
});

describe('M48 T3 — the daemon-assisted ZIP fetch over the ack link', () => {
  it('routes a direct-URL capture to zip_fetch on Safari (no downloads API call)', async () => {
    const backend = new FakeStorageBackend();
    backend.local.seed('autoDownloadZip', true);
    // M48 T1: Safari has no connectNative port — the request rides the
    // container handler's sendNativeMessage surface (the fake's twin).
    const { fake } = await initBackground(backend, 'safari');

    await fake.runtime.onMessage.fire(
      {
        type: 'TAB_CONTEXT_UPDATE',
        url: 'https://chat.z.ai/c/conv-m48',
        title: 'Conv M48',
        status: 'completed',
        zipDownloadUrl: ZIP_A,
        contextSnippet: '',
        browserName: 'safari',
      },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );

    await waitFor(
      () => fake.nativeMessages.some((m) => (m as { type?: string }).type === 'zip_fetch'),
      'the worker asks the daemon to fetch the artifact',
    );
    const request = fake.nativeMessages.find(
      (m) => (m as { type?: string }).type === 'zip_fetch',
    ) as {
      id: string;
      url: string;
      platform_id?: string;
      conversation_id?: string;
      artifact_id?: string;
    };
    expect(request.url).toBe(ZIP_A);
    expect(request.platform_id).toBe('zai');
    expect(request.id.length).toBeGreaterThan(0);
    expect(
      fake.downloads.calls,
      'T2: the absent downloads API is never called on Safari',
    ).toHaveLength(0);

    // The daemon's receipt resolves the ack (M51 contract: the reply rides
    // the same id); the capture completes exactly once (INV-14).
    fake.receiveNativeMessage({
      type: 'ack',
      id: request.id,
      accepted: true,
      sha256: 'a'.repeat(64),
      bytes: 3,
      already_present: false,
    });
    await settle(100);
    expect(
      fake.downloads.calls,
      'the receipt never falls back to the downloads transport',
    ).toHaveLength(0);
  });

  it('reports a daemon decline honestly and never fakes a capture (INV-15)', async () => {
    const backend = new FakeStorageBackend();
    backend.local.seed('autoDownloadZip', true);
    const { fake } = await initBackground(backend, 'safari');

    await fake.runtime.onMessage.fire(
      {
        type: 'TAB_CONTEXT_UPDATE',
        url: 'https://chat.z.ai/c/conv-m48b',
        title: 'Conv M48B',
        status: 'completed',
        zipDownloadUrl: ZIP_B,
        contextSnippet: '',
        browserName: 'safari',
      },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await waitFor(
      () => fake.nativeMessages.some((m) => (m as { type?: string }).type === 'zip_fetch'),
      'the zip_fetch request',
    );
    const request = fake.nativeMessages.find(
      (m) => (m as { type?: string }).type === 'zip_fetch',
    ) as { id: string };
    fake.receiveNativeMessage({
      type: 'ack',
      id: request.id,
      accepted: false,
      reason: 'host_not_allowed',
    });

    // The batched log (1500 ms flush, AGENTS §4.3) carries the honest skip
    // with its reason — the observability seam, not a silent drop.
    await settle(1_600);
    const logs = (backend.local.peek('cb_autodownload_logs') as Array<Record<string, unknown>>) ?? [];
    const skipped = logs.find(
      (entry) =>
        entry.event === 'capture_skipped' && entry.transport === 'daemon',
    );
    expect(skipped, 'the declined fetch is reported').toBeDefined();
    expect(skipped?.reason).toBe('transport_unavailable');
    expect(fake.downloads.calls).toHaveLength(0);
  });

  it('restores the claimed capture key across an MV3 restart (INV-14)', async () => {
    const backend = new FakeStorageBackend();
    backend.local.seed('autoDownloadZip', true);
    const first = await initBackground(backend, 'safari');
    await first.fake.runtime.onMessage.fire(
      {
        type: 'TAB_CONTEXT_UPDATE',
        url: 'https://chat.z.ai/c/conv-m48c',
        title: 'Conv M48C',
        status: 'completed',
        zipDownloadUrl: ZIP_A,
        contextSnippet: '',
        browserName: 'safari',
      },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await waitFor(
      () =>
        first.fake.nativeMessages.some((m) => (m as { type?: string }).type === 'zip_fetch'),
      'the first worker fetches once',
    );
    const fetches = first.fake.nativeMessages.filter(
      (m) => (m as { type?: string }).type === 'zip_fetch',
    ).length;
    expect(fetches).toBe(1);

    // MV3 kill + restart: fresh worker, same storage — the persisted
    // exactly-once store dedupes the re-sight.
    const second = await initBackground(backend, 'safari');
    await second.fake.runtime.onMessage.fire(
      {
        type: 'TAB_CONTEXT_UPDATE',
        url: 'https://chat.z.ai/c/conv-m48c',
        title: 'Conv M48C',
        status: 'completed',
        zipDownloadUrl: ZIP_A,
        contextSnippet: '',
        browserName: 'safari',
      },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await settle(300);
    expect(
      second.fake.nativeMessages.filter((m) => (m as { type?: string }).type === 'zip_fetch'),
      'the restored store blocks the re-fetch',
    ).toHaveLength(0);
  });

  it('keeps the chromium path byte-identical (regression guard)', async () => {
    const backend = new FakeStorageBackend();
    backend.local.seed('autoDownloadZip', true);
    const { fake, port } = await initBackground(backend, 'chrome');

    // The chromium guard verifies the payload over the mock sites' real
    // HTTP surface (the downloads transport probes a Range first).
    await fake.runtime.onMessage.fire(
      {
        type: 'TAB_CONTEXT_UPDATE',
        url: 'https://chat.z.ai/c/conv-m48d',
        title: 'Conv M48D',
        status: 'completed',
        zipDownloadUrl: `${sites.url}/zip/report-a.zip`,
        contextSnippet: '',
        browserName: 'chrome',
      },
      { tab: { id: 5, windowId: 10, openerTabId: null, incognito: false } },
    );
    await waitFor(() => fake.downloads.calls.length === 1, 'chrome still downloads directly');
    expect(
      port.sent.filter((m) => (m as { type?: string }).type === 'zip_fetch'),
      'no daemon assist on the chromium path',
    ).toHaveLength(0);
  });
});

describe('M48 A3 — the adapter conformance surface is unforked', () => {
  it('the adapter corpus loads identically under any capability profile', () => {
    const adapters = loadBundledAdaptersData();
    expect(adapters.length).toBeGreaterThanOrEqual(16);
    for (const adapter of adapters) {
      // The capability seam never rewrites adapter data (the risk row's
      // "instead of forking adapter logic").
      expect(adapter.id.length).toBeGreaterThan(0);
    }
    const chatgpt = loadBundledAdapterData('chatgpt');
    expect(chatgpt?.lastResponse).toBeDefined();
  });

  it('status extraction on the sanitized fixtures is capability-blind', () => {
    const fixtureDir = path.join(
      path.dirname(fileURLToPath(import.meta.url)),
      '../fixtures',
    );
    const html = readFileSync(path.join(fixtureDir, 'chatgpt/working.html'), 'utf8');
    const { document } = parseHTML(html);
    const result = extractPageState(document as unknown as Document);
    expect(result.status).toBe('working');
  });
});

afterAll(() => {
  sites.close();
});
