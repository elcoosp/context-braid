import { loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import { SignalEngine } from '../../src/core/signal_engine';
import { AI_MATCH_PATTERNS } from '../../src/core/origins';
import type { SignalEnvironment } from '../../src/core/tab_signal';

declare global {
  interface Window {
    __contextBraidCleanup?: () => void;
  }
}

function detectBrowserName(): string {
  if (import.meta.env.BROWSER === 'firefox') return 'firefox';
  if ('brave' in navigator) return 'brave';
  if (navigator.userAgent.includes('Edg/')) return 'edge';
  return 'chrome';
}

function isContextValid(): boolean {
  try {
    return Boolean(browser?.runtime?.id);
  } catch {
    return false;
  }
}

export default defineContentScript({
  matches: AI_MATCH_PATTERNS,
  runAt: 'document_idle',
  main() {
    // Garantit un seul runtime et un seul timer par onglet, même en cas de ré-injection
    window.__contextBraidCleanup?.();

    const browserName = detectBrowserName();
    const bootedAt = Date.now();

    const STORAGE_KEY = `cb_downloaded_zips:${window.location.pathname}`;
    const downloadedKeys = new Set<string>(
      JSON.parse(sessionStorage.getItem(STORAGE_KEY) || "[]"),
    );
    let baselineCaptured = false;

    const persistKeys = () => {
      try {
        sessionStorage.setItem(STORAGE_KEY, JSON.stringify([...downloadedKeys].slice(-50)));
      } catch {
        // ignore storage quota
      }
    };

    const emitAutoDownloadLog = (
      event: string,
      details: Record<string, unknown> = {},
    ) => {
      const entry = {
        ts: new Date().toISOString(),
        source: "content",
        event,
        hidden: document.hidden,
        pageUrl: window.location.href,
        ...details,
      };
      console.info("[ContextBraid:AutoDownload]", entry);
      browser.runtime.sendMessage({
        type: "AUTO_DOWNLOAD_LOG",
        entry,
      }).catch(() => {});
    };

    // The M34 runtime (docs/milestones/M34.md): one adapter-driven signal
    // engine per tab — lazy adapter activation (T3), scoped observers (T1),
    // a single DOM extraction per tick (A2) normalized to TabSignal (T2).
    const engine = new SignalEngine({
      adapters: loadBundledAdaptersData(),
      locationHref: () => window.location.href,
      requestIdle: (callback) => {
        if ('requestIdleCallback' in window) {
          window.requestIdleCallback(() => callback(), { timeout: 1000 });
        } else {
          callback();
        }
      },
    });

    const env = (): SignalEnvironment => ({
      url: window.location.href,
      hidden: document.hidden,
      networkEvents: [],
    });

    const checkAndAutoDownloadZips = (targets: Array<{ url: string; key: string; kind: string; element?: HTMLElement }>) => {
      if (!baselineCaptured) {
        for (const target of targets) {
          downloadedKeys.add(target.key);
        }
        baselineCaptured = true;
        persistKeys();
        emitAutoDownloadLog("baseline_captured", {
          ignoredCount: targets.length,
          keys: targets.map((t) => t.key),
        });
        return;
      }

      for (const target of targets) {
        if (downloadedKeys.has(target.key)) continue;
        downloadedKeys.add(target.key);
        persistKeys();
        emitAutoDownloadLog("target_detected", {
          key: target.key,
          targetUrl: target.url || "(dom-button)",
        });

        if (target.url.startsWith("http://") || target.url.startsWith("https://")) {
          browser.runtime.sendMessage({
            type: "AUTO_DOWNLOAD_ZIP",
            url: target.url,
            pageUrl: window.location.href,
            hidden: document.hidden,
          }).catch((err: unknown) => {
            emitAutoDownloadLog("send_message_failed_dom_fallback", {
              key: target.key,
              error: String(err),
            });
            target.element?.click();
          });
        } else {
          emitAutoDownloadLog("dom_click_triggered", { key: target.key });
          target.element?.click();
        }
      }
    };

    engine.onSignal((signal) => {
      if (!isContextValid()) {
        teardown();
        return;
      }
      // Ignore les squelettes transitoires de chargement initial (< 2.5s après montage)
      if (signal.status === 'working' && Date.now() - bootedAt < 2500) return;

      checkAndAutoDownloadZips(signal.artifacts.targets);

      try {
        browser.runtime.sendMessage({
          type: 'TAB_CONTEXT_UPDATE',
          browserName,
          hidden: document.hidden,
          url: window.location.href,
          title: signal.title,
          status: signal.status,
          contextSnippet: signal.conversation.snippet,
          // M37 T1: the honest adapter-health verdict rides to the daemon.
          ...(signal.adapterHealth ? { adapterHealth: signal.adapterHealth } : {}),
          ...(signal.artifacts.zipDownloadUrl
            ? { zipDownloadUrl: signal.artifacts.zipDownloadUrl }
            : {}),
        });
      } catch {
        teardown();
      }
    });

    const onVisibilityChange = () => {
      if (!document.hidden) engine.evaluate(document, env(), { force: true });
    };

    const onRuntimeMessage = (msg: { type?: string }) => {
      if (msg?.type === 'PING_EXTRACT') {
        engine.evaluate(document, env(), { force: true });
      }
    };

    // INV-03 (AGENTS.md §4.3): the probe path never stops — a forced
    // evaluation every 12 s keeps background/hidden tabs downloading ZIPs.
    const keepaliveId = setInterval(() => engine.evaluate(document, env(), { force: true }), 12000);
    const bootTimerId = setTimeout(() => engine.evaluate(document, env(), { force: true }), 2500);

    const teardown = () => {
      engine.stop();
      clearInterval(keepaliveId);
      clearTimeout(bootTimerId);
      document.removeEventListener('visibilitychange', onVisibilityChange);
      try {
        browser.runtime.onMessage.removeListener(onRuntimeMessage);
      } catch {}
      if (window.__contextBraidCleanup === teardown) {
        delete window.__contextBraidCleanup;
      }
    };

    window.__contextBraidCleanup = teardown;

    setTimeout(() => engine.evaluate(document, env(), { force: true }), 2600);
    document.addEventListener('visibilitychange', onVisibilityChange);
    browser.runtime.onMessage.addListener(onRuntimeMessage);

    // T3: the runtime activates only for matched URLs and arms its scoped
    // observers itself; the navigation poll unloads it on SPA navigation away.
    engine.start(document, env());
  },
});
