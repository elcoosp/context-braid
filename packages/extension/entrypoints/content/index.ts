import { loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import { SignalEngine } from '../../src/core/signal_engine';
import { composerCapabilityOf, deliverContextToComposer } from '../../src/core/composer_delivery';
import { bytesToBase64, planBlobRelay } from '../../src/core/blob_relay';
import { extractLastResponse, lastResponseCapabilityOf } from '../../src/core/last_response';
import { AI_OPTIONAL_MATCH_PATTERNS } from '../../src/core/origins';
import { expandAdapterAiModeUrls } from '../../src/core/google_ai_mode';
import { loadPlatformSettings } from '../../src/core/platform_settings';
import { detectBrowserId } from '../../src/core/browser_identity';
import { platformForUrl } from '../../src/core/registry.gen';
import { registrationMode } from '../../src/core/content_registration';
import {
  ConversationBaselines,
  LEGACY_KEY_PREFIX,
  conversationKey as buildConversationKey,
  readLegacySessionEntries,
} from '../../src/core/conversation_identity';
import { RouteWatcher } from '../../src/core/navigation';
import type { SessionStore } from '../../src/core/conversation_identity';
import type { SignalEnvironment } from '../../src/core/tab_signal';

declare global {
  interface Window {
    __contextBraidCleanup?: () => void;
  }
}

// M46 T1 (`docs/milestones/M46.md`): the label comes from the generated
// registry (brands → UA token → build target), so Chromium forks like Arc,
// Vivaldi and Opera are labelled correctly instead of collapsing onto
// `chrome`.
function detectBrowserName(): string {
  const uaNavigator = navigator as Navigator & {
    userAgentData?: { brands?: ReadonlyArray<{ brand: string }> };
  };
  return detectBrowserId({
    userAgent: navigator.userAgent,
    brands: uaNavigator.userAgentData?.brands,
    buildTarget: import.meta.env.BROWSER,
  });
}

function isContextValid(): boolean {
  try {
    return Boolean(browser?.runtime?.id);
  } catch {
    return false;
  }
}

/**
 * M39 T2: the baseline store persists to `storage.session` (survives MV3
 * worker restarts) and degrades to `sessionStorage` when the area rejects
 * content-script access — every failure path is silent (T3/A3).
 */
function contentSessionStore(): SessionStore {
  return {
    async get(key) {
      try {
        const res = (await browser.storage.session.get(key)) as Record<string, unknown>;
        const raw = res?.[key];
        return typeof raw === 'string' ? raw : null;
      } catch {
        try {
          return window.sessionStorage.getItem(key);
        } catch {
          return null;
        }
      }
    },
    async set(key, value) {
      try {
        await browser.storage.session.set({ [key]: value });
      } catch {
        try {
          window.sessionStorage.setItem(key, value);
        } catch {
          // Storage quota: the in-memory LRU still dedups this tab.
        }
      }
    },
    async remove(key) {
      try {
        await browser.storage.session.remove(key);
      } catch {
        try {
          window.sessionStorage.removeItem(key);
        } catch {
          // Nothing to do.
        }
      }
    },
  };
}

export default defineContentScript({
  // M45 T1 (`docs/milestones/M45.md`): every platform's host permissions are
  // OPTIONAL (A1 — a fresh install requests none), so the content script no
  // longer ships in the install-time manifest on Chrome MV3: the worker
  // registers it dynamically once the user grants a platform's hosts
  // (INV-09). Firefox MV2 declares the patterns in the manifest — MV2
  // content scripts need no host permission.
  matches: AI_OPTIONAL_MATCH_PATTERNS,
  // M49 T1: the mode follows the manifest version (MV3 → runtime
  // registration, MV2 → manifest declaration) — not the browser name,
  // which conflated "firefox" with "MV2". firefox-mv3 registers at
  // runtime exactly like chrome-mv3.
  registration: registrationMode(import.meta.env.MANIFEST_VERSION),
  runAt: 'document_idle',
  async main() {
    // M42 T3/A2 (docs/milestones/M42.md): a disabled platform runs inert —
    // no engine, no listeners, no timers. The background worker drops the
    // tab from `sync_tabs` and revokes the platform's optional host
    // permissions; this early return is the content-script half of the
    // runtime removal, so a disabled platform is fully inactive without a
    // reinstall.
    const platform = platformForUrl(window.location.href);
    if (platform) {
      const settings = await loadPlatformSettings(browser.storage.local, platform.id);
      if (!settings.enabled) return;
    }

    // Garantit un seul runtime et un seul timer par onglet, même en cas de ré-injection
    window.__contextBraidCleanup?.();

    const browserName = detectBrowserName();
    const bootedAt = Date.now();

    // M39 (docs/milestones/M39.md): conversations are identities. Baselines
    // live per (platform, conversation_id) with an LRU; the legacy
    // `cb_downloaded_zips:<pathname>` keys migrate into the new store (T3)
    // as soon as the first conversation identity is known.
    const baselines = new ConversationBaselines({ store: contentSessionStore() });
    const legacyEntries = readLegacySessionEntries(
      window.sessionStorage,
      Object.keys(window.sessionStorage).filter((key) => key.startsWith(LEGACY_KEY_PREFIX)),
    );
    let legacyMigrated = false;
    let lastConversationKey: string | null = null;

    // M39 T1: SPA route changes reload/unload the runtime and re-baseline.
    const routeWatcher = new RouteWatcher({
      getLocation: () => window.location.href,
      onRouteChange: () => engine.pollNavigation(),
    });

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
    // T4: `?cb_profile=1` enables the built-in per-tick cost profiler.
    const profilerEnabled = new URLSearchParams(window.location.search).has('cb_profile');
    const engine = new SignalEngine({
      // M44 T2: the google adapter gains its enabled-ccTLD capture surface
      // from the registry, so its /async/ stream signals stay per-ccTLD.
      adapters: expandAdapterAiModeUrls(loadBundledAdaptersData()),
      locationHref: () => window.location.href,
      requestIdle: (callback) => {
        if ('requestIdleCallback' in window) {
          window.requestIdleCallback(() => callback(), { timeout: 1000 });
        } else {
          callback();
        }
      },
      ...(profilerEnabled
        ? {
            profileEnabled: true,
            profileSink: (entry: { event: string; totalMs: number; overBudget: boolean }) => {
              console.info('[ContextBraid:Profile]', entry);
            },
          }
        : {}),
    });

    const env = (): SignalEnvironment => ({
      url: window.location.href,
      hidden: document.hidden,
      networkEvents: [],
    });

    /**
     * M39 A1/A2: the decision-driven download path. `decision.newKeys` holds
     * exactly the ZIP keys never seen for this conversation — historical
     * conversations produce an empty list (zero downloads), a live turn's
     * ZIP lands here once and only once.
     */
    const downloadTargets = (
      targets: Array<{ url: string; key: string; kind: string; element?: HTMLElement }>,
    ) => {
      for (const target of targets) {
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

      const convKey = buildConversationKey(
        engine.activeAdapterId,
        signal.conversation.id,
        window.location.pathname,
      );
      if (!legacyMigrated) {
        legacyMigrated = true;
        baselines.migrateLegacyKeys(
          convKey,
          () => legacyEntries,
          (key) => window.sessionStorage.removeItem(key),
        );
      }
      if (convKey !== lastConversationKey) void baselines.hydrate(convKey);

      // T2: an in-session transition to a new id while the agent streams is
      // a conversation created during this session — no historical baseline.
      const born =
        lastConversationKey !== null &&
        convKey !== lastConversationKey &&
        signal.status === 'working';
      const decision = baselines.decide(
        convKey,
        signal.artifacts.targets.map((target) => target.key),
        { born },
      );
      lastConversationKey = convKey;

      if (decision.firstSight) {
        emitAutoDownloadLog(decision.baselineCaptured ? 'baseline_captured' : 'conversation_born', {
          conversation: convKey,
          ignoredCount: decision.baselineCaptured
            ? signal.artifacts.targets.length
            : decision.newKeys.length,
        });
      }
      downloadTargets(
        signal.artifacts.targets.filter((target) => decision.newKeys.includes(target.key)),
      );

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
          // M40 T1: the turn-anchor snapshot rides to the worker's tracker.
          ...(signal.turnAnchors ? { turnAnchors: signal.turnAnchors } : {}),
          // M43 T1: the task profile rides to the worker's task machine.
          ...(signal.task ? { task: signal.task } : {}),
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

    // M146 T1 (`docs/milestones/M146.md`): the delivery request arrives
    // from the worker (the user's explicit action); the content script
    // resolves the active adapter's `composer` capability and inserts
    // the text with the shared engine. Insertion never submits (A2)
    // and unsupported platforms degrade to the clipboard (A3). The
    // returned outcome rides the messaging reply back to the caller.
    // M132 T3 (`docs/milestones/M132.md`): the blob-URL transport — the
    // page's own generated file, fetched in the page origin (the worker
    // can never fetch a `blob:` URL) and relayed to the worker in bounded
    // chunks (256 KiB, the INV-13 budget the worker re-checks). Every
    // failure is reported honestly as CAPTURE_BLOB_ERROR — a blob the
    // page revoked or that fetch cannot read is a skip, never a
    // fabricated capture.
    const relayBlobToWorker = async (relayId: string, url: string): Promise<void> => {
      const report = (reason: string): void => {
        void browser.runtime
          .sendMessage({ type: 'CAPTURE_BLOB_ERROR', relayId, reason })
          .catch(() => {});
      };
      let response: Response;
      try {
        response = await fetch(url);
      } catch (err) {
        report(`blob fetch failed: ${String(err)}`);
        return;
      }
      if (!response.ok) {
        report(`blob fetch status ${response.status}`);
        return;
      }
      let bytes: Uint8Array;
      try {
        bytes = new Uint8Array(await response.arrayBuffer());
      } catch (err) {
        report(`blob read failed: ${String(err)}`);
        return;
      }
      const plan = planBlobRelay(bytes.length);
      if (!plan.accepted) {
        report(`blob past the capture budget (${bytes.length} bytes)`);
        return;
      }
      try {
        await browser.runtime.sendMessage({
          type: 'CAPTURE_BLOB_META',
          relayId,
          totalBytes: plan.totalBytes,
          chunks: plan.chunks,
        });
        for (let index = 0; index < plan.chunks; index += 1) {
          const chunk = bytes.subarray(
            index * 256 * 1024,
            Math.min((index + 1) * 256 * 1024, bytes.length),
          );
          await browser.runtime.sendMessage({
            type: 'CAPTURE_BLOB_CHUNK',
            relayId,
            index,
            data: bytesToBase64(chunk),
            last: index === plan.chunks - 1,
          });
        }
      } catch (err) {
        report(`blob relay send failed: ${String(err)}`);
      }
    };

    const onRuntimeMessage = (msg: { type?: string; text?: unknown; relayId?: unknown; url?: unknown }) => {
      if (msg?.type === 'PING_EXTRACT') {
        engine.evaluate(document, env(), { force: true });
        return undefined;
      }
      if (
        msg?.type === 'CAPTURE_BLOB_START' &&
        typeof msg.relayId === 'string' &&
        typeof msg.url === 'string'
      ) {
        void relayBlobToWorker(msg.relayId, msg.url);
        return { started: true };
      }
      if (msg?.type === 'DELIVER_CONTEXT' && typeof msg.text === 'string') {
        const platform = platformForUrl(window.location.href);
        const adapter = platform
          ? loadBundledAdaptersData().find(
              (candidate) => candidate.id === platform.adapterId,
            )
          : undefined;
        const capability = composerCapabilityOf(adapter);
        return deliverContextToComposer(
          document,
          capability ?? { input: [] },
          msg.text,
          {
            composerLockedSelectors: adapter?.turn?.composerLocked,
            clipboard:
              typeof navigator !== 'undefined' ? navigator.clipboard : null,
          },
        );
      }
      // M148 T1 (`docs/milestones/M148.md`): the extraction request also
      // arrives from the worker on explicit user action only (A2 — the
      // probe/keepalive paths below never call this). The content script
      // resolves the active adapter's `lastResponse` capability and
      // returns the sanitized blocks as the messaging reply; nothing is
      // stored here — the caller decides whether to save an artifact.
      if (msg?.type === 'EXTRACT_LAST_RESPONSE') {
        const platform = platformForUrl(window.location.href);
        const adapter = platform
          ? loadBundledAdaptersData().find(
              (candidate) => candidate.id === platform.adapterId,
            )
          : undefined;
        const capability = lastResponseCapabilityOf(adapter);
        if (!capability) {
          return { kind: 'no-response' };
        }
        return extractLastResponse(document, capability);
      }
      return undefined;
    };

    // INV-03 (AGENTS.md §4.3): the probe path never stops — a forced
    // evaluation every 12 s keeps background/hidden tabs downloading ZIPs.
    const keepaliveId = setInterval(() => engine.evaluate(document, env(), { force: true }), 12000);
    const bootTimerId = setTimeout(() => engine.evaluate(document, env(), { force: true }), 2500);

    const teardown = () => {
      engine.stop();
      routeWatcher.uninstall();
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
    // observers itself; the M39 route watcher unloads/reloads it on SPA
    // navigation (T1) so every conversation gets a fresh identity.
    engine.start(document, env());
    routeWatcher.install(window);
  },
});
