import { validateZipDownloadPayload } from '../../src/core/extractor';
import { grantedPlatformOrigins, syncPlatformRegistrations } from '../../src/core/platform_registration';
import {
  adapterConversationId,
  adapterDownloadValidator,
  adapterGenerationRequest,
  adapterNetworkMarker,
  adapterPrivateApi,
  isAdapterDirectDownload,
} from '../../src/core/adapter_extraction';
import {
  loadPrivateApiConsent,
  PLATFORM_SETTINGS_STORAGE_KEY,
  defaultPlatformSettings,
  loadPlatformSettings,
  setPlatformEnabled,
  type PlatformSettings,
} from '../../src/core/platform_settings';
import { detectBrowserId, getOrCreateProfileId, ownsDaemonCommand } from '../../src/core/browser_identity';
// M48 T2 (`docs/milestones/M48.md`): the per-browser capability profile —
// Safari's absent `webRequest`/`downloads` APIs degrade per capability
// flags instead of forking the adapter logic (the plan's risk row).
import { capabilitiesForBrowser } from '../../src/core/browser_capabilities';
import { isSupportedAiUrl, PLATFORMS, platformForUrl } from '../../src/core/registry.gen';
import {
  expandAdapterAiModeUrls,
  isGoogleAiAsyncUrl,
  isGoogleAiModeUrl,
  maybePromptGoogleAiMode,
  shouldPromptGoogleAiMode,
  syncGoogleAiModeRegistration,
} from '../../src/core/google_ai_mode';
import { loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import { urlMatchesAdapter, urlMatchesAdapterHost } from '@context-braid/adapters/match';
import { loadBundledAdapter, normalizeCaptureJobs } from '@context-braid/adapters';
import type { AdapterArtifactSource } from '@context-braid/adapters';
import { CaptureQueue, type CaptureJob, type CaptureOutcome } from '../../src/core/capture';
import {
  base64ToBytes,
  BlobAssembler,
  bytesToDataUrl,
  looksLikeZip,
  planBlobRelay,
} from '../../src/core/blob_relay';
import {
  deliverContextFromCommand,
  deliverOutcomeToReport,
  type DeliverContextCommand,
} from '../../src/core/deliver_command';
import { StatusMachineV2 } from '../../src/core/status_machine';
// M50 (`docs/milestones/M50.md`): the service-worker resilience primitives —
// the reconnecting native-port link (T3), bounded maps (T4/INV-13) and the
// write-behind batching for storage.session (T1).
import { BoundedMap, PortLink, createWriteBehind } from '../../src/core/worker_resilience';
// M48 T1 (`docs/milestones/M48.md`): Safari has no `connectNative` port —
// its link rides the committed app container's `sendNativeMessage`
// handler (`safari-app/`), which bridges into the daemon over the App
// Group rendezvous with the braid-host framing unchanged.
import {
  SafariMessageLink,
  type NativeMessageSender,
} from '../../src/core/safari_message_link';
// M51 T2 (`docs/milestones/M51.md`): protocol v2 adoption — message ids with
// expected acks, tab.sync idempotency keys and the popup-facing link state.
import {
  AckLink,
  tabSyncIdempotencyKey,
  type LinkState,
} from '../../src/core/host_protocol';
// M52 T1 (`docs/milestones/M52.md`): the popup/options state surface — the
// matched-repo binding, the diagnostics bundle and the log redaction (A3).
import {
  bindingForTab,
  buildDiagnostics,
  redactForDisplay,
  type LogEntry,
} from '../../src/core/popup_state';
import {
  type TaskObservationSource,
  type TaskPhase,
  TaskMachineV1,
} from '../../src/core/task_machine';
import { pollTaskHtml } from '../../src/core/task_poller';
import {
  type TurnAnchorSnapshot,
  type TurnEvent,
  type TurnPersistence,
  type TurnPersistenceState,
  TurnTracker,
} from '../../src/core/turn_tracker';

// M35 A3: the private-API endpoint hosts build from the registry, so no
// platform literal stays in the identity surfaces. M36 (`docs/milestones/
// M36.md`): the remaining vendor branches (generation markers, completion
// scans, the z.ai storage probe, the conversation re-baseline regex) read
// the bundled adapter declarations instead — no endpoint path or host
// literal returns to this file (A2).
const bundledAdapters = expandAdapterAiModeUrls(loadBundledAdaptersData());

/** Narrows a cached status field onto the machine's observed grammar. */
const asStatus = (value: unknown) =>
  value === 'idle' || value === 'working' || value === 'needs_attention' || value === 'completed'
    ? value
    : undefined;

// M46 T1: the same registry-driven identity detection as the content
// script (one detector, zero platform literals outside the registry).
function detectRuntimeBrowser(): string {
  const uaNavigator = navigator as Navigator & {
    userAgentData?: { brands?: ReadonlyArray<{ brand: string }> };
  };
  return detectBrowserId({
    userAgent: navigator.userAgent,
    brands: uaNavigator.userAgentData?.brands,
    buildTarget: import.meta.env.BROWSER,
  });
}

// M35 T3 (`docs/milestones/M35.md`): the probe gate is the registry lookup
// (`registry.gen.ts`); the hand-written host chain is gone (A3).

export default defineBackground(() => {
  const HOST_NAME = 'com.contextbraid.host';
  const ALARM_NAME = 'contextbraid-poll-bg-tabs';
  const browserName = detectRuntimeBrowser();
  // M48 T2: the capability profile is resolved once per worker — Safari's
  // missing `webRequest`/`downloads` hosts gate every route below.
  const capabilities = capabilitiesForBrowser(browserName);
  let profileId = '';
  // M46 T1: the per-profile identity rides every message; storage.local is
  // profile-scoped by the browser, so each profile gets its own stable id.
  // The accessor degrades to an in-memory id when the storage area is
  // unavailable (worker must never die over an identity).
  const profileReady = Promise.resolve()
    .then(() =>
      getOrCreateProfileId(
        browser.storage?.local ?? {
          get: async () => ({}),
          set: async () => undefined,
        },
      ),
    )
    .then((id) => {
      profileId = id;
      return id;
    });
  // M50 T4/INV-13: every global map is bounded — an MV3 worker that misses
  // an `onRemoved` cannot grow unbounded (A3: flat memory).
  const tabCache = new BoundedMap<number, Record<string, unknown>>(500);
  const pollDebounce = new Map<number, ReturnType<typeof setTimeout>>();
  const activeNetworkRequests = new BoundedMap<number, Set<string>>(500);

  // M38 T2 (`docs/milestones/M38.md`): one status machine per tab. Every
  // status flip goes through it (engine ticks, network requests, artifacts,
  // HTTP errors, visibility) — the ad-hoc overwrites are gone. A2 ("network
  // completion can never downgrade completed or needs_attention") and the
  // flap damping live in the machine, mirrored rule-for-rule from
  // crates/braid-model/src/status_machine and pinned by the shared vectors
  // in packages/testkit/src/vectors/agent-status-v2.json.
  const statusMachines = new BoundedMap<number, StatusMachineV2>(500);

  // M43 T1 (`docs/milestones/M43.md`): one long-running task machine per
  // tab, mirroring crates/braid-model/src/task_machine and pinned by the
  // shared `agent-task-v1.json` vectors. Coding-agent tasks outlive chat
  // turns; the machine's phase-entry transitions are what the daemon turns
  // into "PR ready for review" / "task failed" alerts (T3).
  const taskMachines = new BoundedMap<number, TaskMachineV1>(500);
  const taskMachineFor = (tabId: number, seed?: { taskId: string; phase: TaskPhase; prUrl?: string; repoRef?: string }) => {
    let machine = taskMachines.get(tabId);
    if (!machine) {
      machine = new TaskMachineV1();
      // H-050 rehydration: a restored cache entry seeds one observation so
      // an MV3 restart keeps the task lifecycle instead of resetting it.
      if (seed) {
        machine.observe({
          atMs: Date.now(),
          taskId: seed.taskId,
          phase: seed.phase,
          ...(seed.prUrl ? { prUrl: seed.prUrl } : {}),
          ...(seed.repoRef ? { repoRef: seed.repoRef } : {}),
          source: 'adapter',
        });
      }
      taskMachines.set(tabId, machine);
    }
    return machine;
  };

  /** The wire shape of a task claim (`TabContextPayload::task`, snake_case
   * so the payload serializes straight into the daemon schema). */
  interface TaskWireClaim {
    task_id: string;
    phase: TaskPhase;
    repo_ref: string | null;
    branch: string | null;
    pr_url: string | null;
    progress: string | null;
  }

  const taskWireFor = (tabId: number): TaskWireClaim | null => {
    const machine = taskMachines.get(tabId);
    if (!machine || machine.phase() === 'unknown' || !machine.taskId()) return null;
    return {
      task_id: machine.taskId() ?? '',
      phase: machine.phase() as TaskPhase,
      repo_ref: machine.repoRef(),
      branch: null,
      pr_url: machine.prUrl(),
      progress: null,
    };
  };

  /** M43 T4: feeds one poller/adapter phase observation into the tab's
   * task machine and returns whether the lifecycle moved. */
  const observeTaskPhase = (
    tabId: number,
    obs: { taskId: string; phase: TaskPhase; prUrl?: string; repoRef?: string; source: TaskObservationSource },
  ): boolean => {
    const cached = tabCache.get(tabId);
    const claimed = cached?.task as TaskWireClaim | undefined;
    const machine = taskMachineFor(tabId, claimed ? {
      taskId: claimed.task_id,
      phase: claimed.phase,
      ...(claimed.pr_url ? { prUrl: claimed.pr_url } : {}),
      ...(claimed.repo_ref ? { repoRef: claimed.repo_ref } : {}),
    } : undefined);
    const outcome = machine.observe({ atMs: Date.now(), ...obs });
    return outcome.changed && machine.phase() !== 'unknown';
  };

  const machineFor = (tabId: number, seedStatus?: 'idle' | 'working' | 'needs_attention' | 'completed') => {
    let machine = statusMachines.get(tabId);
    if (!machine) {
      machine = new StatusMachineV2();
      // Rehydration (H-050 contract): a cache entry restored across an MV3
      // restart (or created by a probe) seeds the machine with one reported
      // observation so the dashboard never dips through `idle`.
      if (seedStatus) {
        machine.observe({ atMs: Date.now(), source: 'reported', status: seedStatus });
      }
      statusMachines.set(tabId, machine);
    }
    return machine;
  };

  // M38 T2: revalidation tick + v1 projection into the cache entry, then
  // the H-037 debounced flush. `unknown` projects to `idle` on the wire.
  const applyMachine = (tabId: number) => {
    const machine = statusMachines.get(tabId);
    const existing = tabCache.get(tabId);
    if (!machine || !existing) return;
    machine.tick(Date.now());
    const v1 = machine.toV1();
    if (existing.status !== v1) {
      tabCache.set(tabId, { ...existing, status: v1, updated_at_ms: Date.now() });
    }
    scheduleFlush(tabId);
  };

  // M40 T2 (`docs/milestones/M40.md`): one turn tracker per tab. Its
  // request-id bookkeeping persists through storage.session so an MV3
  // service-worker restart mid-stream keeps the open turn (T2); the
  // emitted turn.started/turn.completed events feed the tab's status
  // machine (T3, the analytics surface itself lands with M185).
  const turnTrackers = new BoundedMap<number, TurnTracker>(500);
  const TURN_STORE_KEY = 'turnTracker';
  type TurnStore = Array<{ tabId: number; state: TurnPersistenceState }>;
  // M50 T1: the turn store's authoritative mirror lives worker-side; the
  // write-behind batcher carries it into storage.session in one set() per
  // interval (the per-event get-modify-set round trips are gone).
  const turnStoreMirror = new Map<number, TurnPersistenceState>();
  const sessionWriteBehind = createWriteBehind(
    browser.storage?.session ?? { set: async () => undefined },
    { intervalMs: 1_000 },
  );
  const turnPersistence = (tabId: number): TurnPersistence => ({
    save: (state) => {
      turnStoreMirror.set(tabId, state);
      const next: TurnStore = Array.from(turnStoreMirror, ([id, persisted]) => ({ tabId: id, state: persisted }));
      sessionWriteBehind.set(TURN_STORE_KEY, next.slice(-100));
    },
    load: async () => {
      const res = await browser.storage.session.get([TURN_STORE_KEY]);
      const list = Array.isArray(res?.[TURN_STORE_KEY]) ? (res[TURN_STORE_KEY] as TurnStore) : [];
      return list.find((entry) => entry.tabId === tabId)?.state ?? null;
    },
  });
  const turnTrackerFor = (tabId: number): TurnTracker => {
    let tracker = turnTrackers.get(tabId);
    if (!tracker) {
      tracker = new TurnTracker({ persistence: turnPersistence(tabId) });
      turnTrackers.set(tabId, tracker);
      void tracker.restore();
    }
    return tracker;
  };
  const recordTurnEvents = (tabId: number, events: TurnEvent[]) => {
    const machine = statusMachines.get(tabId);
    for (const event of events) {
      // T3 emission: the turn events are the analytics feed (M185 consumes
      // them); here they drive the status machine's response completions.
      console.info('[ContextBraid:Turn]', event);
      if (!machine) continue;
      if (event.type === 'turn.started') {
        machine.observe({
          atMs: event.atMs,
          source: 'dom',
          status: 'working',
          turnId: event.turnId,
        });
      } else {
        machine.observe({
          atMs: event.atMs,
          source: 'dom',
          status: 'completed',
          kind: { type: 'completion', kind: 'response' },
          turnId: event.turnId,
        });
      }
    }
    if (events.length > 0) applyMachine(tabId);
  };

  // M0 H-037: status flips debounce their flush per tab (a burst of network
  // events produced a sync_tabs push per event).
  const flushDebounce = new Map<number, ReturnType<typeof setTimeout>>();
  const scheduleFlush = (tabId: number) => {
    const existing = flushDebounce.get(tabId);
    if (existing) clearTimeout(existing);
    flushDebounce.set(
      tabId,
      setTimeout(() => {
        flushDebounce.delete(tabId);
        flushTabs();
      }, 150),
    );
  };

  const markNetworkRequestStart = (
    tabId: number,
    requestId: string,
    url: string,
    method: string,
  ) => {
    let set = activeNetworkRequests.get(tabId);
    if (!set) {
      set = new Set();
      activeNetworkRequests.set(tabId, set);
    }
    set.add(requestId);
    // M40 T2: the request books into the turn tracker (the earliest turn
    // boundary signal) before the status machine sees the evidence.
    recordTurnEvents(tabId, turnTrackerFor(tabId).observeNetwork({
      atMs: Date.now(),
      phase: 'start',
      requestId,
      url,
      method,
    }));
    // M38 T2: the machine owns the flip. Network working evidence applies
    // through it — and can never downgrade completed/needs_attention (A2).
    const existing = tabCache.get(tabId);
    const machine = machineFor(tabId, asStatus(existing?.status));
    machine.observe({ atMs: Date.now(), source: 'network', status: 'working' });
    applyMachine(tabId);
  };

  const markNetworkRequestEnd = (
    tabId: number,
    requestId: string,
    url: string,
    method: string,
  ) => {
    const set = activeNetworkRequests.get(tabId);
    if (!set) return;
    set.delete(requestId);
    if (set.size === 0) {
      activeNetworkRequests.delete(tabId);
      recordTurnEvents(tabId, turnTrackerFor(tabId).observeNetwork({
        atMs: Date.now(),
        phase: 'end',
        requestId,
        url,
        method,
      }));
      // M38 A2: the request end is recorded evidence, never a downgrade —
      // the machine holds the state until a confirmed (dom) idle arrives
      // or the evidence decays. The H-037 comment lives in the machine now.
      const existing = tabCache.get(tabId);
      const machine = machineFor(tabId, asStatus(existing?.status));
      machine.observe({ atMs: Date.now(), source: 'network', status: 'idle' });
      applyMachine(tabId);
    }
  };
  const downloadedZips = new Set<string>();
  const knownChatZips = new BoundedMap<string, Set<string>>(100);
  const lastServerProbeAt = new BoundedMap<number, number>(500);
  let autoDownloadZip = false;

  // M42 T3 (docs/milestones/M42.md): per-platform settings, cached
  // worker-side and invalidated by `storage.onChanged`, so a toggle in the
  // options page applies to the running worker immediately. An entry that
  // has not loaded yet resolves to the defaults (fail-open) — the cache is
  // populated at worker boot and refreshed on every change event, so the
  // window where a just-disabled platform still reports is one settings
  // round-trip wide.
  const platformSettingsById = new Map<string, PlatformSettings>();
  const refreshPlatformSettings = async () => {
    const next = new Map<string, PlatformSettings>();
    for (const platform of PLATFORMS) {
      next.set(
        platform.id,
        await loadPlatformSettings(browser.storage.local, platform.id),
      );
    }
    platformSettingsById.clear();
    for (const [id, settings] of next) platformSettingsById.set(id, settings);
  };
  void refreshPlatformSettings();
  browser.storage?.local?.onChanged?.addListener((changes) => {
    if (!Object.keys(changes).some((key) => key.startsWith(PLATFORM_SETTINGS_STORAGE_KEY))) return;
    void refreshPlatformSettings();
  });

  /** True when the tab's platform is disabled (M42 A2): the worker stops
   * reporting its tabs and skips its ZIP auto-downloads. */
  const isPlatformDisabled = (url?: string): boolean => {
    if (!url) return false;
    const platform = platformForUrl(url);
    if (!platform) return false;
    const settings = platformSettingsById.get(platform.id);
    return settings ? !settings.enabled : false;
  };

  /** Per-platform ZIP auto-download (M42 T3): the global
   * `autoDownloadZip` still gates everything; a platform may only narrow it. */
  const platformAutoDownloadEnabled = (url?: string): boolean => {
    if (!url) return true;
    const platform = platformForUrl(url);
    if (!platform) return true;
    const settings = platformSettingsById.get(platform.id);
    return settings ? settings.autoDownload : defaultPlatformSettings().autoDownload;
  };

  const persistDownloadedZips = () => {
    const recent = Array.from(downloadedZips).slice(-200);
    browser.storage?.local?.set({ downloadedZips: recent }).catch(() => {});
  };

  // M132 T2/T4 (docs/milestones/M132.md): the unified capture queue replaces
  // the 30 s per-tab throttle — two ZIPs produced 10 s apart are both
  // captured exactly once (A1) — and every terminal state is reported as an
  // event with its skip reason (T4: dedupe, baseline, disabled). The seen
  // store rides the persisted `downloadedZips` set, so the exactly-once
  // semantics survive MV3 worker restarts.
  const pendingCaptureOutcomes: CaptureOutcome[] = [];
  const queueCaptureReport = (outcome: CaptureOutcome) => {
    pendingCaptureOutcomes.push(outcome);
    // INV-13: the report buffer is bounded — oldest dropped first.
    while (pendingCaptureOutcomes.length > 64) pendingCaptureOutcomes.shift();
  };
  const captureQueue = new CaptureQueue({
    perform: (job) => performCaptureJob(job),
    report: (outcome) => {
      void appendAutoDownloadLog({
        ts: new Date().toISOString(),
        source: 'capture_queue',
        event: `capture_${outcome.status}`,
        ...(outcome.reason ? { reason: outcome.reason } : {}),
        key: outcome.key,
        transport: outcome.transport,
        artifact: outcome.artifactId,
      });
      queueCaptureReport(outcome);
    },
    seen: {
      has: (key) => downloadedZips.has(key),
      claim: (key) => {
        downloadedZips.add(key);
        persistDownloadedZips();
      },
    },
    enabled: (job) => {
      const url = typeof tabCache.get(job.tabId ?? -1)?.url === 'string'
        ? (tabCache.get(job.tabId ?? -1)?.url as string)
        : undefined;
      return autoDownloadZip && platformAutoDownloadEnabled(url) && !isPlatformDisabled(url);
    },
    transportAvailable: (job) =>
      job.transport === 'browser_downloads'
        ? typeof browser.downloads?.download === 'function'
        : job.transport === 'page_blob'
          ? // M132 T3: the in-page blob relay lands through the downloads
            // API too — the probe mirrors the browser_downloads transport.
            typeof browser.downloads?.download === 'function'
          : job.transport === 'page_click'
            ? true
            : // M48 T3: the daemon-assisted transport is available wherever
              // the native-messaging bridge is (the ack timeout makes a
              // silent daemon an honest skip, never a fabricated capture).
              capabilities.nativeMessaging,
  });

  /** Resolves the tab's adapter-declared artifact sources (M132 T1): the
   * duplicated selector sets become adapter data — no literals here. */
  const bundledAdapterFor = (tabUrl: string | undefined) => {
    const adapterId = tabUrl ? platformForUrl(tabUrl)?.adapterId : undefined;
    if (!adapterId) return null;
    try {
      return loadBundledAdapter(adapterId);
    } catch {
      return null;
    }
  };

  // M36 T1: request URLs (API endpoints, not page URLs) attribute to their
  // adapter by host — the page match patterns' path rules don't apply to
  // same-origin API paths.
  const adapterForRequestUrl = (requestUrl: string | undefined) => {
    if (!requestUrl) return null;
    return (
      bundledAdapters.find((adapter) => urlMatchesAdapterHost(adapter, requestUrl)) ?? null
    );
  };

  /** The adapter conversation id for any tab URL (M36 T1: the rule is
   * adapter data, not a literal regex). */
  const conversationIdForUrl = (url: string | undefined): string | null => {
    if (!url) return null;
    return adapterConversationId(bundledAdapterFor(url) ?? adapterForRequestUrl(url), url);
  };

  const declaredZipSources = (tabUrl: string | undefined): AdapterArtifactSource[] => {
    return bundledAdapterFor(tabUrl)?.artifacts?.sources ?? [];
  };

  const visibleForTab = (tabId: number): boolean | undefined => {
    const cached = tabCache.get(tabId);
    const winId = typeof cached?.window_id === 'number' ? cached.window_id : undefined;
    const view = winId !== undefined ? windowViews.get(winId) : undefined;
    return view ? view.visible : undefined;
  };

  // M0 H-050: restore the tab snapshot from storage.session so a worker
  // suspension (MV3 idle kill) does not wipe the dashboard for 30 s.
  if (browser.storage?.session) {
    browser.storage.session
      .get(['tabCache'])
      .then((res: Record<string, unknown>) => {
        const restored = res?.tabCache as Array<Record<string, unknown>> | undefined;
        if (Array.isArray(restored)) {
          for (const entry of restored) {
            const id = typeof entry.tab_id === 'number' ? entry.tab_id : null;
            if (id != null) {
              tabCache.set(id, entry);
              // H-050 + M38 T2: the restored status seeds the tab's machine
              // (one reported observation), so the dashboard keeps its
              // state across the MV3 restart instead of dipping to idle.
              machineFor(id, asStatus(entry.status));
              // M43 T1: the restored task claim seeds the task machine so
              // a coding-agent lifecycle survives the MV3 restart.
              const restoredTask = entry.task as TaskWireClaim | undefined;
              if (restoredTask && restoredTask.task_id) {
                taskMachineFor(id, {
                  taskId: restoredTask.task_id,
                  phase: restoredTask.phase,
                  ...(restoredTask.pr_url ? { prUrl: restoredTask.pr_url } : {}),
                  ...(restoredTask.repo_ref ? { repoRef: restoredTask.repo_ref } : {}),
                });
              }
            }
          }
          flushTabs();
        }
      })
      .catch(() => {});
  }

  if (browser.storage?.local) {
    browser.storage.local.get(['autoDownloadZip', 'downloadedZips']).then((res) => {
      if (typeof res?.autoDownloadZip === 'boolean') {
        autoDownloadZip = res.autoDownloadZip;
      }
      if (Array.isArray(res?.downloadedZips)) {
        for (const item of res.downloadedZips) {
          if (typeof item === 'string') downloadedZips.add(item);
        }
      }
    }).catch(() => {});
  }

  const handleDaemonResponse = async (resp: unknown) => {
    const msg = resp as {
      type?: string;
      id?: string;
      auto_download_zip?: boolean;
      keys?: string[];
      commands?: Array<{ action: string; window_id: number; tab_id: number }>;
    };
    // M51 T2: replies stamped with a tracked message id resolve the pending
    // ack; daemon pushes (no tracked id) fall through to their handlers.
    if (ackLink.handleResponse(msg)) {
      return;
    }
    if (msg?.type === 'config.changed') {
      // M51 T3: the authoritative config event — the daemon includes the
      // auto-download flag so the flip applies without the deprecated
      // payload-less shape. `sync_config` below stays as the fallback
      // carrier for older daemons during the v1 shim window.
      if (typeof msg.auto_download_zip === 'boolean') {
        autoDownloadZip = msg.auto_download_zip;
        browser.storage?.local?.set({ autoDownloadZip: msg.auto_download_zip }).catch(() => {});
      }
      return;
    }
    if (msg?.type === 'sync_config' && typeof msg.auto_download_zip === 'boolean') {
      // Deprecated (M51 T3): the pre-M51 push, kept for older daemons.
      autoDownloadZip = msg.auto_download_zip;
      browser.storage?.local?.set({ autoDownloadZip: msg.auto_download_zip }).catch(() => {});
      return;
    }
    if (msg?.type === 'browser_command' && Array.isArray(msg.commands)) {
      // M46 A1 (§7 double-check): commands for another browser or another
      // profile are dropped before any tab mutation, behind the daemon's
      // own H-019 + M46 routing.
      const scoped = ownsDaemonCommand(
        msg as { browser?: string; profile_id?: string },
        msg.commands as Array<{ action: string; profile_id?: string; window_id: number; tab_id: number }>,
        browserName,
        profileId,
      );
      for (const cmd of scoped) {
        if (cmd.action === 'focus_tab' && cmd.tab_id > 0) {
          try {
            await browser.tabs.get(cmd.tab_id);
            if (cmd.window_id > 0) {
              await browser.windows.update(cmd.window_id, { focused: true, state: 'normal' });
            }
            await browser.tabs.update(cmd.tab_id, { active: true });
          } catch {}
        }
        if (cmd.action === 'deliver_context') {
          // M146 (`docs/milestones/M146.md`): the composer-delivery push —
          // the M182 confirm's extension half. The relay resolves the
          // adapter's `composer` capability in the matched tab and inserts
          // the text; nothing is ever submitted (A2), unsupported platforms
          // degrade to the clipboard (A3), and the typed outcome rides the
          // host link back as a `deliver_context_report` so the daemon's
          // deliver ledger learns what actually happened (INV-15).
          const mapped = deliverContextFromCommand(cmd as DeliverContextCommand);
          if (!mapped) continue;
          let outcome: unknown;
          try {
            outcome = await browser.tabs.sendMessage(mapped.tabId, {
              type: 'DELIVER_CONTEXT',
              text: mapped.text,
            });
          } catch {
            // No content script in the target: the honest degradation.
            outcome = undefined;
          }
          const report = deliverOutcomeToReport(
            outcome as Parameters<typeof deliverOutcomeToReport>[0],
            mapped.tabId,
            mapped.sessionId,
          );
          void profileReady.then(() => {
            ackLink.send({
              type: 'deliver_context_report',
              browser: browserName,
              profile_id: profileId,
              outcome: report,
            });
          });
        }
      }
    }
  };

  // M50 T3 (`docs/milestones/M50.md`): the native-port link reconnects
  // with exponential backoff + full jitter, queues sends into a bounded
  // drop-oldest buffer while disconnected and drains on reconnect — the
  // `ensurePort` null-and-hope pattern is gone (a daemon restart no longer
  // silently drops every push until the next tab event).
  // M51 T2: the connection state surface the popup reads — persisted to
  // storage.session (survives worker restarts) and broadcast to listeners.
  let linkState: LinkState = 'reconnecting';
  const publishLinkState = (state: LinkState): void => {
    linkState = state;
    void browser.storage?.session?.set({ linkState: state }).catch(() => {});
    void browser.runtime?.sendMessage?.({ type: 'LINK_STATE', state }).catch(() => {});
  };
  // M48 T1 (`docs/milestones/M48.md`): the capability profile picks the
  // transport — the port link everywhere `connectNative` exists, the
  // committed Safari app container's `sendNativeMessage` bridge (App
  // Group rendezvous → daemon UDS, braid-host framing unchanged) where it
  // does not. The M50/M51 contract is identical: bounded queue, full-
  // jitter backoff, honest states, the idempotent `sync_tabs` redelivery.
  const safariSendNativeMessage = (): NativeMessageSender => {
    const runtime = browser.runtime as typeof browser.runtime & {
      sendNativeMessage?: (
        application: string,
        message: unknown,
      ) => Promise<unknown>;
    };
    const send = runtime.sendNativeMessage;
    if (typeof send !== 'function') {
      // Honest absence (INV-15): every send rejects, the link stays in
      // `reconnecting` and drops nothing silently.
      return async () => {
        throw new Error('sendNativeMessage is unavailable in this runtime');
      };
    }
    return (message) => send.call(runtime, HOST_NAME, message);
  };
  const link: { send(message: Record<string, unknown>): void } =
    capabilities.nativePort
      ? new PortLink<Record<string, unknown>>({
          connect: () => {
            const p = browser.runtime.connectNative(HOST_NAME);
            p.onMessage.addListener(handleDaemonResponse);
            return p;
          },
          onSend: (message, port) => port.postMessage(message),
          baseDelayMs: 500,
          maxDelayMs: 30_000,
          queueCap: 50,
          onStateChange: publishLinkState,
        })
      : new SafariMessageLink<Record<string, unknown>>({
          sendNativeMessage: safariSendNativeMessage(),
          onReply: (reply) => void handleDaemonResponse(reply),
          baseDelayMs: 500,
          maxDelayMs: 30_000,
          queueCap: 50,
          onStateChange: publishLinkState,
          onDropped: (message, reason) => {
            // INV-15: the drop is observable — the honest log line the
            // worker keeps for every fabricated-nothing path.
            console.warn(
              'contextbraid: dropped non-idempotent message after container failure',
              message.type,
              reason,
            );
          },
        });
  const ackLink = new AckLink<Record<string, unknown>>(link, {
    ackTimeoutMs: 8_000,
  });

  interface WindowViewMeta {
    activeTabId: number;
    visible: boolean;
    bounds: { left: number; top: number; width: number; height: number } | null;
  }
  const windowViews = new BoundedMap<number, WindowViewMeta>(100);

  const refreshWindowViews = async () => {
    try {
      const [wins, activeTabs] = await Promise.all([
        browser.windows.getAll({ populate: false }),
        browser.tabs.query({ active: true }),
      ]);
      const activeByWin = new Map<number, number>();
      for (const at of activeTabs) {
        if (typeof at.windowId === 'number' && typeof at.id === 'number') {
          activeByWin.set(at.windowId, at.id);
        }
      }
      windowViews.clear();
      for (const w of wins) {
        if (typeof w.id !== 'number') continue;
        const activeTabId = activeByWin.get(w.id) ?? -1;
        const visible = w.state !== 'minimized' && activeTabId > 0;
        const bounds =
          typeof w.left === 'number' &&
          typeof w.top === 'number' &&
          typeof w.width === 'number' &&
          typeof w.height === 'number'
            ? { left: w.left, top: w.top, width: w.width, height: w.height }
            : null;
        windowViews.set(w.id, { activeTabId, visible, bounds });
      }
    } catch {
      // Keep last known window views on transient query errors
    }
  };

  const flushTabs = () => {
    if (tabCache.size === 0) return;
    void refreshWindowViews().then(() => {
      if (tabCache.size === 0) return;
      const now = Date.now();
      // M40 T2: sweep stale in-flight request ids (their end events may
      // have been lost to a worker restart) on the periodic flush.
      for (const tracker of turnTrackers.values()) tracker.sweep(now);
      // M38 T2: the revalidation tick runs before the payload is built, so
      // TTL decay (explicit `unknown` -> `idle` projection) resolves stale
      // evidence on the flush path too, not just on observations.
      for (const [tabId, machine] of statusMachines) {
        machine.tick(now);
        const existing = tabCache.get(tabId);
        if (existing && existing.status !== machine.toV1()) {
          tabCache.set(tabId, { ...existing, status: machine.toV1(), updated_at_ms: now });
        }
      }
      const freshTabs = Array.from(tabCache.values())
        // M42 A2: a disabled platform vanishes from the dashboard — its tabs
        // are not reported, so the daemon never notifies for them.
        .filter((t) => !isPlatformDisabled(typeof t.url === 'string' ? t.url : undefined))
        .map((t) => {
        const winId = typeof t.window_id === 'number' ? t.window_id : -1;
        const tabId = typeof t.tab_id === 'number' ? t.tab_id : -1;
        const view = windowViews.get(winId);
        const isVisibleActiveTab = Boolean(view && view.visible && view.activeTabId === tabId);
        return {
          ...t,
          is_focused: isVisibleActiveTab,
          window_bounds: view?.bounds ?? null,
          updated_at_ms: now,
        };
      });
      void profileReady.then(() => {
        // M51 T2: the batch carries its idempotency key (a redelivered
        // snapshot after a reconnect is recognized as the same upload) and
        // the message id the host echoes on the ack.
        ackLink.send({
          type: 'sync_tabs',
          browser: browserName,
          profile_id: profileId,
          idempotency_key: tabSyncIdempotencyKey(browserName, profileId, freshTabs),
          tabs: freshTabs,
        });
      });
      // M0 H-050 + M50 T1: the session-scoped snapshot for MV3 worker
      // restarts rides the write-behind batcher (one set() per interval).
      sessionWriteBehind.set('tabCache', Array.from(tabCache.values()).slice(-100));
      // M132 T4: the drained capture outcomes ride the same flush as a
      // `capture_report` IPC message (bounded batch, INV-13).
      if (pendingCaptureOutcomes.length > 0) {
        const outcomes = pendingCaptureOutcomes.splice(0, pendingCaptureOutcomes.length);
        void profileReady.then(() => {
          ackLink.send({
            type: 'capture_report',
            browser: browserName,
            profile_id: profileId,
            outcomes,
          });
        });
      }
    });
  };

  const notifyFocused = (windowId?: number, tabId?: number) => {
    if (windowId == null || tabId == null) return;
    void profileReady.then(() => {
      link.send({
        type: 'notify_tab_focused',
        browser: browserName,
        profile_id: profileId,
        window_id: windowId,
        tab_id: tabId,
      });
    });
  };

  // M132 T3 (`docs/milestones/M132.md`): the blob-URL relay registry —
  // one bounded assembler per in-flight `page_blob` capture. INV-13: the
  // registry itself is capped (the oldest relay fails honestly when the
  // cap is hit) and every relay carries a deadline, so a stalled content
  // script can never hold the queue slot forever.
  const BLOB_RELAY_DEADLINE_MS = 120_000;
  const BLOB_RELAY_REGISTRY_CAP = 8;
  const BLOB_RELAY_CHUNK_BUDGET = 256 * 1024;
  interface BlobRelay {
    assembler: BlobAssembler | null;
    resolve: () => void;
    reject: (reason: Error) => void;
    deadline: ReturnType<typeof setTimeout>;
  }
  const blobRelays = new Map<string, BlobRelay>();

  const failBlobRelay = (relayId: string, reason: string): boolean => {
    const relay = blobRelays.get(relayId);
    if (!relay) return false;
    blobRelays.delete(relayId);
    clearTimeout(relay.deadline);
    relay.reject(new Error(reason));
    return true;
  };

  const completeBlobRelay = async (relayId: string, bytes: Uint8Array): Promise<void> => {
    const relay = blobRelays.get(relayId);
    if (!relay) return;
    // The fail-closed archive gate: a blob that is not an archive is an
    // honest failure, never a fabricated capture (INV-15).
    if (!looksLikeZip(bytes)) {
      failBlobRelay(relayId, 'blob payload is not an archive');
      return;
    }
    blobRelays.delete(relayId);
    clearTimeout(relay.deadline);
    try {
      if (typeof browser.downloads?.download !== 'function') {
        throw new Error('downloads api unavailable for the blob relay');
      }
      await browser.downloads.download({
        url: bytesToDataUrl(bytes),
        filename: 'braid-blob-capture.zip',
        conflictAction: 'uniquify',
        saveAs: false,
      });
      relay.resolve();
    } catch (err) {
      relay.reject(err instanceof Error ? err : new Error(String(err)));
    }
  };

  /** Drives one in-page blob relay (M132 T3): START → META → chunked
   * relay → reassembly → the ZIP gate → the downloads API. */
  const relayBlobCapture = (tabId: number, url: string): Promise<void> =>
    new Promise<void>((resolve, reject) => {
      while (blobRelays.size >= BLOB_RELAY_REGISTRY_CAP) {
        const oldest = blobRelays.keys().next().value;
        if (oldest === undefined) break;
        const evicted = blobRelays.get(oldest);
        blobRelays.delete(oldest);
        if (evicted) {
          clearTimeout(evicted.deadline);
          evicted.reject(new Error('blob relay registry overflow'));
        }
      }
      const relayId = `blob-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
      const deadline = setTimeout(() => {
        if (blobRelays.delete(relayId)) {
          reject(new Error('blob relay deadline exceeded'));
        }
      }, BLOB_RELAY_DEADLINE_MS);
      blobRelays.set(relayId, { assembler: null, resolve, reject, deadline });
      void browser.tabs
        .sendMessage(tabId, { type: 'CAPTURE_BLOB_START', relayId, url })
        .catch(() => {
          // No content script: the honest retryable failure (INV-15).
          failBlobRelay(relayId, 'blob relay target has no content script');
        });
    });

  /** One capture side effect (M132 T2/T3): direct URLs ride the browser
   * downloads transport; declared buttons ride the page-click transport;
   * the page's own `blob:` URLs ride the in-page chunked relay; browsers
   * without a downloads API (Safari, M48 T2) route direct URLs to the
   * daemon-assisted fetch. */
  const performCaptureJob = async (job: CaptureJob): Promise<void> => {
    if (job.transport === 'browser_downloads') {
      if (!job.url) throw new Error('browser_downloads job without a url');
      triggerBackgroundZipDownload(job.url, {
        source: 'capture_queue',
        tabId: job.tabId,
        ...(job.visible === false ? { hidden: true } : {}),
      });
      return;
    }
    if (job.transport === 'page_click') {
      if (job.tabId == null) throw new Error('page_click job without a tab');
      await clickDeclaredDownloadButtons(job.tabId, job.selectors ?? []);
      return;
    }
    if (job.transport === 'page_blob') {
      // M132 T3: a `blob:` URL is the page's own generated file — the
      // content script fetches it in-page and relays bounded chunks; the
      // worker reassembles, gates on the ZIP magic and lands the body
      // through the downloads API. A relay failure throws, so the queue
      // reports the honest `transport_unavailable` skip (INV-15).
      if (!job.url || job.tabId == null) throw new Error('page_blob job without a tab or url');
      if (!job.url.startsWith('blob:')) throw new Error('page_blob job with a non-blob url');
      await relayBlobCapture(job.tabId, job.url);
      return;
    }
    if (job.transport === 'daemon') {
      // M48 T3 (`docs/milestones/M48.md`): the daemon-assisted fetch over
      // the M51 ack link. The daemon re-validates everything peer-side
      // (https, registry host allow-list, the user's auto-download consent)
      // and lands the archive through the M133 DownloadManager pipeline
      // (streaming, inspection gate, quarantine, atomic rename). A decline
      // throws, so the queue reports the honest `transport_unavailable`
      // skip — never a fabricated capture (INV-15).
      if (!job.url) throw new Error('daemon job without a url');
      const { reply } = ackLink.send({
        type: 'zip_fetch',
        url: job.url,
        platform_id: job.platformId,
        conversation_id: job.conversationId,
        artifact_id: job.artifactId,
        browser: browserName,
        profile_id: profileId,
      });
      const receipt = (await reply) as { accepted?: unknown; reason?: unknown };
      if (receipt.accepted !== true) {
        throw new Error(`daemon declined the fetch: ${String(receipt.reason ?? 'unknown')}`);
      }
      return;
    }
    throw new Error(`transport ${job.transport} cannot perform capture`);
  };

  const triggerZipDownload = (tabId: number, zipUrl: string, conversationId: string) => {
    const tabUrl = tabCache.get(tabId)?.url as string | undefined;
    // The platform id keys the daemon's allow-list check (M48 T3): a first
    // sighting races the tab-cache write, so the zip URL's own host is the
    // fallback — the daemon still re-validates everything peer-side.
    const platformId = (tabUrl ? platformForUrl(tabUrl)?.adapterId : undefined)
      ?? (zipUrl ? platformForUrl(zipUrl)?.adapterId : undefined)
      ?? 'unknown';
    // M132 T3: a `blob:` URL is the page's own generated file — it rides
    // the in-page fetch + chunked relay transport (the background can
    // never fetch it; the daemon transport is for allow-listed https
    // hosts with consent).
    if (zipUrl.startsWith('blob:')) {
      const job: CaptureJob = {
        platformId,
        conversationId,
        artifactId: zipUrl,
        url: zipUrl,
        transport: 'page_blob',
        tabId,
        ...(visibleForTab(tabId) === undefined ? {} : { visible: visibleForTab(tabId) }),
      };
      void captureQueue.enqueue(job).then(() => {});
      return;
    }
    // M36 T4: the download-route validation reads the tab's adapter
    // declarations (urlRules/pathDenyPrefixes), not host literals.
    const directUrl =
      zipUrl && isAdapterDirectDownload(bundledAdapterFor(tabUrl), zipUrl) ? zipUrl : undefined;
    if (directUrl) {
      // M48 T3: browsers without a downloads API route the adapter-declared
      // direct URL to the daemon-assisted fetch (the daemon re-checks its
      // registry allow-list + consent before any egress, INV-08); the
      // chromium family keeps the audited downloads transport.
      const transport: CaptureJob['transport'] = capabilities.downloadsApi
        ? 'browser_downloads'
        : capabilities.daemonAssist
          ? 'daemon'
          : 'browser_downloads';
      const job: CaptureJob = {
        platformId,
        conversationId,
        artifactId: directUrl,
        url: directUrl,
        transport,
        tabId,
        ...(visibleForTab(tabId) === undefined ? {} : { visible: visibleForTab(tabId) }),
      };
      void captureQueue.enqueue(job).then(() => {});
      return;
    }
    // No direct URL: the adapter-declared button sources drive the
    // page-click transport (M132 T1 — the selector trio is adapter data
    // now, not literals).
    const buttonSources = declaredZipSources(tabUrl).filter(
      (source) => source.kind === 'button' && typeof source.selector === 'string',
    );
    const job: CaptureJob = {
      platformId,
      conversationId,
      artifactId: `${tabId}|${zipUrl || conversationId}`,
      transport: 'page_click',
      tabId,
      selectors: buttonSources.map((source) => ({
        selector: source.selector as string,
        ...(source.containerSelector === undefined ? {} : { containerSelector: source.containerSelector }),
        ...(source.itemTextPattern === undefined ? {} : { itemTextPattern: source.itemTextPattern }),
      })),
      ...(visibleForTab(tabId) === undefined ? {} : { visible: visibleForTab(tabId) }),
    };
    void captureQueue.enqueue(job).then(() => {});
  };

  // M36 T3: the opt-in private-API probe. The adapter declares the surface
  // (`permissions.privateApi.endpoints`, templates + roles) and the user
  // enables it in the extension options; the probe substitutes the
  // conversation id into the declared templates and treats every response
  // as data (INV-11). Every gate fails closed.
  const privateApiEndpointTemplate = (
    privateApi: NonNullable<ReturnType<typeof adapterPrivateApi>>,
    role: string,
  ): string | null => {
    const endpoint = privateApi.endpoints?.find((entry) => entry.role === role);
    return endpoint?.template ?? null;
  };

  const pendingZipRetries = new Map<string, ReturnType<typeof setTimeout>>();
  const awaitingZipTabs = new Map<number, { chatId: string; baselineCount: number; attempts: number }>();
  const countDownloadedForTab = (tabId: number) =>
    Array.from(downloadedZips).filter((k) => k.startsWith(`${tabId}|http`)).length;

  const scheduleBackgroundZipRetry = (tabId: number, chatId: string, attempt = 0) => {
    const retryKey = `${tabId}|${chatId}`;
    const state = awaitingZipTabs.get(tabId) ?? {
      chatId,
      baselineCount: countDownloadedForTab(tabId),
      attempts: 0,
    };
    state.chatId = chatId;
    state.attempts = attempt;
    awaitingZipTabs.set(tabId, state);

    if (pendingZipRetries.has(retryKey) || attempt >= 6) {
      if (attempt >= 6) awaitingZipTabs.delete(tabId);
      return;
    }
    const delays = Array.from({ length: 6 }, (_, i) => (i + 1) * 2500);
    const timer = setTimeout(() => {
      pendingZipRetries.delete(retryKey);
      const cached = tabCache.get(tabId);
      if (!cached) {
        awaitingZipTabs.delete(tabId);
        return;
      }
      void probeDeclaredServerStorage(tabId, typeof cached.url === 'string' ? cached.url : undefined, true).then(() => {
        const cur = awaitingZipTabs.get(tabId);
        if (!cur) return;
        if (countDownloadedForTab(tabId) > cur.baselineCount) {
          awaitingZipTabs.delete(tabId);
        } else {
          scheduleBackgroundZipRetry(tabId, chatId, attempt + 1);
        }
      });
    }, delays[attempt] ?? 5000);
    pendingZipRetries.set(retryKey, timer);
  };

  const probeDeclaredServerStorage = async (tabId: number, tabUrl?: string, bypassThrottle = false) => {
    const resolvedUrl = tabUrl || (tabCache.get(tabId)?.url as string | undefined) || '';
    const adapter = bundledAdapterFor(resolvedUrl) ?? adapterForRequestUrl(resolvedUrl);
    // M36 T3: only adapters that DECLARE the private-API surface probe, and
    // only when the user enabled it in the extension options (A3: disabled
    // by default). The daemon-side auto-download policy still gates too.
    const privateApi = adapterPrivateApi(adapter);
    if (!privateApi) return;
    const subagentsTemplate = privateApiEndpointTemplate(privateApi, 'subagents');
    const storageTemplate = privateApiEndpointTemplate(privateApi, 'file-scan');
    const downloadTemplate = privateApiEndpointTemplate(privateApi, 'file-download');
    if (!subagentsTemplate || !storageTemplate || !downloadTemplate) return;
    if (isPlatformDisabled(resolvedUrl)) return;
    const consented = await loadPrivateApiConsent(browser.storage.local, adapter!.id);
    if (!consented) return;
    if (!autoDownloadZip && !bypassThrottle) return;
    const now = Date.now();
    if (!bypassThrottle && now - (lastServerProbeAt.get(tabId) ?? 0) < 6000) return;
    lastServerProbeAt.set(tabId, now);
    const chatId = conversationIdForUrl(resolvedUrl) ?? '';
    if (!chatId || chatId.length < 8) return;
    // M132: the capture pipeline keys artifacts per (platform, conversation).
    const platformId = platformForUrl(resolvedUrl)?.adapterId ?? 'unknown';

    try {
      const execResults = await browser.scripting.executeScript({
        target: { tabId },
        func: async (
          cid: string,
          probe: { subagents: string; storage: string; download: string },
        ) => {
          const fill = (template: string, key: string) =>
            template
              .replace('{conversation_id}', encodeURIComponent(cid))
              .replace('{key}', encodeURIComponent(key));
          const token = localStorage.getItem('token') || '';
          const headers: Record<string, string> = token ? { Authorization: `Bearer ${token}` } : {};
          const [subRes, storageRes] = await Promise.all([
            fetch(fill(probe.subagents, ''), { credentials: 'include', headers })
              .then((r) => (r.ok ? r.json() : null))
              .catch(() => null),
            fetch(fill(probe.storage, ''), {
              credentials: 'include',
              headers,
            })
              .then((r) => (r.ok ? r.text() : ''))
              .catch(() => ''),
          ]);
          let signedZipUrl = '';
          try {
            const parsed = JSON.parse(storageRes);
            const files = (parsed?.data?.messages || []).flatMap((m: { files?: Array<{ key?: string; url?: string; download_url?: string }> }) => m.files || []);
            const zipEntries = files.filter((f: { key?: string }) => String(f.key || '').toLowerCase().endsWith('.zip'));
            const lastZip = zipEntries.at(-1);
            if (lastZip) {
              if (lastZip.download_url || lastZip.url) {
                signedZipUrl = String(lastZip.download_url || lastZip.url);
              } else if (lastZip.key) {
                const dlRes = await fetch(fill(probe.download, lastZip.key), {
                  credentials: 'include',
                  headers,
                });
                if (dlRes.ok) {
                  const dlText = await dlRes.text();
                  const m = dlText.match(/https?:\/\/[^"'\s]+/i);
                  if (m) signedZipUrl = m.at(0) ?? '';
                }
              }
            }
          } catch {}
          return { subRes, storageRes, signedZipUrl };
        },
        args: [chatId, { subagents: subagentsTemplate, storage: storageTemplate, download: downloadTemplate }],
      });

      const payload = execResults?.at(0)?.result as

        | { subRes: { data?: Array<{ description?: string; subagent_type?: string }> } | null; storageRes: string; signedZipUrl?: string }
        | undefined;
      if (!payload) return;

      const { subRes, storageRes, signedZipUrl } = payload;
      const existing = tabCache.get(tabId) ?? {
        browser: detectRuntimeBrowser(),
        window_id: 0,
        tab_id: tabId,
        url: resolvedUrl,
        title: '',
        status: 'idle',
        context_snippet: '',
        incognito: false,
        updated_at_ms: Date.now(),
      };

      if (existing.status === 'working' && Array.isArray(subRes?.data) && subRes.data.length > 0) {
        const latestSub = subRes.data.at(-1);
        const subDesc = String(latestSub?.description || latestSub?.subagent_type || '').trim();
        const curSnippet = String(existing.context_snippet || '');
        if (subDesc && (curSnippet.startsWith('Thinking') || !curSnippet.includes(' — '))) {
          const base = curSnippet.includes(' — ') ? curSnippet.split(' — ').slice(1).join(' — ') : curSnippet;
          tabCache.set(tabId, {
            ...existing,
            context_snippet: `${subDesc} — ${base}`,
            updated_at_ms: Date.now(),
          });
          flushTabs();
        }
      }

      if (storageRes && storageRes.toLowerCase().includes('.zip')) {
        const zipKeys = Array.from(
          new Set(
            (storageRes.match(/[A-Za-z0-9_./-]+\.zip/gi) ?? []).map((k) => k.toLowerCase()),
          ),
        );
        let seenForChat = knownChatZips.get(chatId);
        let newlyCreatedZips: string[] = [];

        if (!seenForChat) {
          seenForChat = new Set(zipKeys);
          knownChatZips.set(chatId, seenForChat);
          // M132 A2: the first scan of a conversation is its baseline —
          // those artifacts are history, never capture jobs when the user
          // switches conversations (M39 semantics on the capture queue).
          captureQueue.registerBaseline(platformId, chatId, zipKeys);
          // Si l'onglet est déjà `working` lors du premier scan, le `.zip` vient d'être produit par la tâche en cours !
          if (existing.status === 'working') {
            newlyCreatedZips = zipKeys;
          }
        } else {
          newlyCreatedZips = zipKeys.filter((k) => !seenForChat!.has(k));
          for (const k of newlyCreatedZips) {
            seenForChat.add(k);
          }
        }

        if (newlyCreatedZips.length > 0) {
          let zipDownloadUrl = signedZipUrl || '';
          const urlMatch = storageRes.match(/https?:\/\/[^"'\s]+\.zip[^"'\s]*/i);
          if (urlMatch) {
            zipDownloadUrl = urlMatch.at(0) ?? '';
          }
          // M132 T1: the sighted URLs normalize through the adapter's
          // declared artifact sources (allow-listed hosts only) before
          // becoming capture jobs.
          const adapter = bundledAdapterFor(resolvedUrl);
          const normalized = adapter
            ? normalizeCaptureJobs(adapter, {
                urls: [signedZipUrl, urlMatch?.at(0)].filter(
                  (candidate): candidate is string => typeof candidate === 'string' && candidate.length > 0,
                ),
              })
            : [];
          const captureUrl = normalized.at(0)?.url ?? (adapter ? '' : zipDownloadUrl);
          if (captureUrl) {
            // M132 T2: the queue (concurrency 2) replaces the 30 s per-tab
            // limiter — two ZIPs in one minute both arrive (A1).
            triggerZipDownload(tabId, captureUrl, chatId);
          } else {
            scheduleBackgroundZipRetry(tabId, chatId);
          }
          // M38 T2: the artifact detection rides the machine as completion
          // evidence (kind: artifact, turn id = the conversation), replacing
          // the direct `status: 'completed'` overwrite.
          const latestCached = tabCache.get(tabId) ?? existing;
          const machine = machineFor(tabId, asStatus(latestCached.status));
          machine.observe({
            atMs: Date.now(),
            source: 'artifact',
            status: 'completed',
            turnId: chatId || undefined,
          });
          applyMachine(tabId);
        }
      }
    } catch {}
  };

  const probeTab = async (tabId: number, tabUrl?: string) => {
    try {
      await browser.tabs.sendMessage(tabId, { type: 'PING_EXTRACT' });
    } catch {
      try {
        const manifestScripts = browser.runtime.getManifest().content_scripts?.at(0)?.js;
        await browser.scripting.executeScript({
          target: { tabId },
          files: (manifestScripts && manifestScripts.length > 0 ? manifestScripts : ['content-scripts/content.js']) as never,
        });
      } catch {}
    }
    await probeDeclaredServerStorage(tabId, tabUrl);
  };

  const probeAllOpenAiTabs = async () => {
    try {
      const tabs = await browser.tabs.query({});
      const openIds = new Set<number>();
      for (const tab of tabs) {
        if (
          tab.id != null &&
          (isSupportedAiUrl(tab.url) ||
            (googleAiEnabledOrigins.length > 0 && isGoogleAiModeUrl(String(tab.url ?? ''))))
        ) {
          openIds.add(tab.id);
          void probeTab(tab.id, tab.url);
        }
      }
      for (const cachedId of tabCache.keys()) {
        if (!openIds.has(cachedId)) {
          tabCache.delete(cachedId);
          statusMachines.delete(cachedId);
          turnTrackers.delete(cachedId);
          taskMachines.delete(cachedId);
          taskPollThrottle.delete(cachedId);
        }
      }
      flushTabs();
    } catch {}
  };

  // M43 T4 (`docs/milestones/M43.md`): polling fallback for task tabs the
  // browser discarded (the content script is gone with the renderer). One
  // alarm tick per minute, throttled to one fetch per task per minute: the
  // worker fetches the task page itself and reads the adapter's declarative
  // `task.poll.titleMarkers` off the `<title>` (pure data, no DOM parser in
  // the worker). The verdict feeds the same task machine the live tab uses,
  // so a task finishing in the background still raises exactly one alert
  // with the PR deep link (A1).
  const TASK_POLL_ALARM = 'contextbraid-task-poll';
  const TASK_POLL_THROTTLE_MS = 60_000;
  const taskPollThrottle = new BoundedMap<number, number>(500);

  const adapterForUrl = (url: string) =>
    bundledAdapters.find((adapter) => urlMatchesAdapter(adapter, url)) ?? null;

  const pollDiscardedTaskTabs = async () => {
    const now = Date.now();
    for (const [tabId, machine] of taskMachines) {
      const phase = machine.phase();
      const taskId = machine.taskId();
      // Terminal phases are done (sticky, INV-14); a machine with no task
      // id has nothing to poll for.
      if (taskId === null || phase === 'pr_opened' || phase === 'failed') continue;
      const cached = tabCache.get(tabId);
      const cachedUrl = typeof cached?.url === 'string' ? cached.url : undefined;
      if (!cachedUrl || isPlatformDisabled(cachedUrl)) continue;
      if (now - (taskPollThrottle.get(tabId) ?? 0) < TASK_POLL_THROTTLE_MS) continue;
      // Only fetch when the tab cannot answer by itself: discarded, or
      // already closed (the task may still be running server-side).
      let mustPoll = true;
      try {
        const tab = await browser.tabs.get(tabId);
        mustPoll = tab.discarded === true;
      } catch {
        mustPoll = true;
      }
      if (!mustPoll) continue;
      const markers = adapterForUrl(cachedUrl)?.task?.poll?.titleMarkers ?? [];
      if (markers.length === 0) continue;
      taskPollThrottle.set(tabId, now);
      try {
        const res = await fetch(cachedUrl, { credentials: 'include' });
        if (!res.ok) continue;
        const verdict = pollTaskHtml({ html: await res.text(), titleMarkers: markers });
        if (verdict.phase) {
          const changed = observeTaskPhase(tabId, {
            taskId,
            phase: verdict.phase,
            source: 'poller',
          });
          if (changed) scheduleFlush(tabId);
        }
      } catch {
        // Honest skip (INV-15): an unreachable page never invents a phase.
      }
    }
  };

  browser.tabs.onActivated.addListener((activeInfo) => {
    // M38 T3: focus evidence feeds the tab's machine — a completed turn
    // clears once the tab stays focused longer than the configured window.
    const cached = tabCache.get(activeInfo.tabId);
    const machine = machineFor(activeInfo.tabId, asStatus(cached?.status));
    machine.observe({
      atMs: Date.now(),
      source: 'visibility',
      status: 'idle',
      hidden: false,
    });
    applyMachine(activeInfo.tabId);
    notifyFocused(activeInfo.windowId, activeInfo.tabId);
    flushTabs();
  });

  browser.windows.onFocusChanged.addListener(async (windowId) => {
    if (windowId === browser.windows.WINDOW_ID_NONE) return;
    try {
      const [activeTab] = await browser.tabs.query({ active: true, windowId });
      if (activeTab?.id != null) {
        notifyFocused(windowId, activeTab.id);
      }
      flushTabs();
    } catch {}
  });

  // M0 H-038: tab removal clears EVERY per-tab map (the old handler leaked
  // awaitingZipTabs / pendingZipRetries / throttle timestamps forever).
  // M0 H-049: SPA route changes (history.pushState) fire tabs.onUpdated with
  // the new URL but no cache update — the old code kept serving the STALE
  // conversation URL/context after in-app navigation. Re-baseline the cached
  // tab on every URL change and re-key by conversation.
  browser.tabs.onUpdated.addListener((tabId, changeInfo, tab) => {
    if (!changeInfo.url) return;
    const changedUrl: string = changeInfo.url;
    // M44 T1: the single "Enable Google AI Mode in my country" prompt —
    // once per worker session, only for not-yet-enabled AI Mode pages.
    void (async () => {
      try {
        const granted = googleAiEnabledOrigins.length > 0;
        const prompted = await browser.storage.session.get('googleAiModePrompted');
        if (
          shouldPromptGoogleAiMode(
            changedUrl,
            granted,
            prompted.googleAiModePrompted === true,
          )
        ) {
          await browser.storage.session.set({ googleAiModePrompted: true });
          await maybePromptGoogleAiMode(browser);
        }
      } catch {}
    })();
    const cached = tabCache.get(tabId);
    if (!cached) return;
    const newUrl = changeInfo.url;
    // M36 T1: the conversation re-baseline reads the adapter's declared id
    // rule instead of a literal path regex.
    const oldChatId = conversationIdForUrl(typeof cached.url === 'string' ? cached.url : undefined);
    const newChatId = conversationIdForUrl(newUrl);
    if (typeof cached.url === 'string' && cached.url === newUrl) return;
    tabCache.set(tabId, {
      ...cached,
      url: newUrl,
      title: typeof tab.title === 'string' && tab.title.length > 0 ? tab.title : cached.title,
      updated_at_ms: Date.now(),
    });
    if (oldChatId && newChatId && oldChatId !== newChatId) {
      // New conversation: its baseline ZIP set must not carry over.
      knownChatZips.delete(oldChatId);
      awaitingZipTabs.delete(tabId);
    }
    scheduleFlush(tabId);
  });

  browser.tabs.onRemoved.addListener((tabId) => {
    activeNetworkRequests.delete(tabId);
    tabCache.delete(tabId);
    statusMachines.delete(tabId);
    turnTrackers.delete(tabId);
    taskMachines.delete(tabId);
    taskPollThrottle.delete(tabId);
    awaitingZipTabs.delete(tabId);
    lastServerProbeAt.delete(tabId);
    windowViews.delete(tabId);
    const pending = flushDebounce.get(tabId);
    if (pending) clearTimeout(pending);
    flushDebounce.delete(tabId);
    const debounce = pollDebounce.get(tabId);
    if (debounce) clearTimeout(debounce);
    pollDebounce.delete(tabId);
    for (const [key, timer] of pendingZipRetries) {
      if (key.startsWith(`${tabId}|`)) {
        clearTimeout(timer);
        pendingZipRetries.delete(key);
      }
    }
    flushTabs();
  });

  
const recentDownloadUrls = new Map<string, number>();
// M0 H-051: at most two concurrent artifact downloads; further requests for
// the same artifact queue behind the first, others are dropped (the retry
// paths re-surface them later).
const inFlightDownloads = new Set<string>();
const MAX_CONCURRENT_DOWNLOADS = 2;
const RECENT_URL_CAP = 200;
const LOG_STORAGE_KEY = "cb_autodownload_logs";

const pendingAutoDownloadLogs: Record<string, unknown>[] = [];
let logFlushTimer: ReturnType<typeof setTimeout> | null = null;

async function flushAutoDownloadLogs() {
  logFlushTimer = null;
  if (pendingAutoDownloadLogs.length === 0 || !browser.storage?.local) return;
  const batch = pendingAutoDownloadLogs.splice(0, pendingAutoDownloadLogs.length);
  try {
    const data = await browser.storage.local.get(LOG_STORAGE_KEY);
    const list = Array.isArray(data?.[LOG_STORAGE_KEY]) ? data[LOG_STORAGE_KEY] : [];
    list.push(...batch);
    await browser.storage.local.set({ [LOG_STORAGE_KEY]: list.slice(-50) });
  } catch {
    // ignore storage errors
  }
}

function appendAutoDownloadLog(entry: Record<string, unknown>) {
  console.info("[ContextBraid:AutoDownload:BG]", entry);
  pendingAutoDownloadLogs.push(entry);
  if (!logFlushTimer) {
    logFlushTimer = setTimeout(() => {
      void flushAutoDownloadLogs();
    }, 1500);
  }
}

async function verifyRemoteZipBeforeDownload(url: string, pageUrl?: string): Promise<{ valid: boolean; reason: string }> {
  if (!isAdapterDirectDownload(bundledAdapterFor(pageUrl), url)) {
    return { valid: false, reason: 'blocked_spa_internal_path' };
  }
  try {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 5000);
    const res = await fetch(url, {
      method: 'GET',
      credentials: 'include',
      headers: { Range: 'bytes=0-63' },
      signal: controller.signal,
    });
    clearTimeout(timer);
    if (!res.ok) {
      return { valid: false, reason: `http_status_${res.status}` };
    }
    const mime = res.headers.get('content-type') || '';
    const buf = new Uint8Array(await res.arrayBuffer());
    return validateZipDownloadPayload({ url, mime, firstBytes: buf });
  } catch {
    // M0 H-014: fail-closed — a probe we could not complete must not mark an
    // unknown payload as a valid ZIP (the old code fail-opened on
    // cors_or_network_bypass and downloaded whatever followed).
    return { valid: false, reason: 'verification_unavailable' };
  }
}

/** M132 T1 (`docs/milestones/M132.md`): the adapter-declared button sources
 * drive the in-page click — the duplicated selector sets live in adapter
 * JSON now, not in literals here. Clicks the first resolved match per
 * declaration (container + item-text narrowing included); one 1.5 s retry
 * when React has not mounted the row yet (minimized-window parity). */
async function clickDeclaredDownloadButtons(
  tabId: number,
  sources: Array<{ selector: string; containerSelector?: string; itemTextPattern?: string }>,
): Promise<void> {
  if (sources.length === 0 || typeof browser.scripting?.executeScript !== 'function') return;
  const attempt = () =>
    browser.scripting.executeScript({
      target: { tabId },
      args: [sources],
      func: (
        declared: Array<{ selector: string; containerSelector?: string; itemTextPattern?: string }>,
      ) => {
        for (const source of declared) {
          if (source.containerSelector) {
            const containers = Array.from(
              document.querySelectorAll(source.containerSelector),
            ).filter((container) =>
              source.itemTextPattern
                ? Array.from(container.querySelectorAll('span, div')).some((el) =>
                    new RegExp(source.itemTextPattern as string, 'i').test(el.textContent || ''),
                  )
                : true,
            );
            const latest = containers.at(-1);
            const button = latest?.querySelector<HTMLElement>(source.selector);
            if (button) {
              button.click();
              return 'clicked_container_button';
            }
            continue;
          }
          const direct = document.querySelector<HTMLElement>(source.selector);
          if (direct) {
            direct.click();
            return 'clicked_direct';
          }
        }
        return 'not_ready_yet';
      },
    });
  try {
    const res = await attempt();
    if (res?.at(0)?.result === 'not_ready_yet') {
      setTimeout(() => {
        attempt().catch(() => {});
      }, 1500);
    }
  } catch {
    // Tab gone mid-capture: the queue reports via the next observation.
  }
}

function triggerBackgroundZipDownload(
  url: string,
  meta: { pageUrl?: string; hidden?: boolean; source?: string; tabId?: number } = {},
) {
  // M36 T4: the download-route validation rides the page's adapter
  // declarations; URLs without a resolvable adapter keep the generic checks.
  if (!isAdapterDirectDownload(bundledAdapterFor(meta.pageUrl), url)) {
    void appendAutoDownloadLog({
      ts: new Date().toISOString(),
      source: "background",
      event: "rejected_non_zip_url",
      url,
      ...meta,
    });
    return;
  }
  const now = Date.now();
  const prev = recentDownloadUrls.get(url);
  if (prev && now - prev < 60_000) {
    void appendAutoDownloadLog({
      ts: new Date().toISOString(),
      source: "background",
      event: "duplicate_skipped",
      url,
      ...meta,
    });
    return;
  }
  recentDownloadUrls.set(url, now);
  // H-051: keep the dedup map bounded (10k zips otherwise leak memory).
  while (recentDownloadUrls.size > RECENT_URL_CAP) {
    const oldest = recentDownloadUrls.keys().next().value;
    if (oldest === undefined) break;
    recentDownloadUrls.delete(oldest);
  }
  if (inFlightDownloads.has(url)) return;
  if (inFlightDownloads.size >= MAX_CONCURRENT_DOWNLOADS) {
    void appendAutoDownloadLog({
      ts: new Date().toISOString(),
      source: "background",
      event: "queue_full_dropped",
      url,
      ...meta,
    });
    return;
  }

  if (typeof browser.downloads?.download !== 'function') {
    void appendAutoDownloadLog({
      ts: new Date().toISOString(),
      source: "background",
      event: "downloads_api_unavailable",
      url,
      ...meta,
    });
    return;
  }

  void verifyRemoteZipBeforeDownload(url, meta.pageUrl).then((check) => {
    if (!check.valid) {
      void appendAutoDownloadLog({
        ts: new Date().toISOString(),
        source: "background",
        event: "rejected_invalid_zip_payload",
        reason: check.reason,
        url,
        ...meta,
      });
      return;
    }

    inFlightDownloads.add(url);
    const releaseSlot = () => {
      inFlightDownloads.delete(url);
    };
    void browser.downloads
      .download({
        url,
        conflictAction: "uniquify",
        saveAs: false,
      })
    .then((downloadId) => {
      void appendAutoDownloadLog({
        ts: new Date().toISOString(),
        source: "background",
        event: "download_started",
        downloadId,
        url,
        ...meta,
      });
    })
      .catch((err: unknown) => {
        void appendAutoDownloadLog({
          ts: new Date().toISOString(),
          source: "background",
          event: "download_failed",
          error: String(err),
          url,
          ...meta,
        });
      })
      .finally(releaseSlot);
  });
}

if (browser.downloads?.onChanged) {
  browser.downloads.onChanged.addListener((delta) => {
    const mime = (delta.mime?.current || '').toLowerCase();
    if (mime.includes('text/html') || mime.includes('application/xhtml')) {
      void appendAutoDownloadLog({
        ts: new Date().toISOString(),
        source: 'background',
        event: 'cancelled_html_download',
        downloadId: delta.id,
        mime,
      });
      browser.downloads.cancel(delta.id).catch(() => {});
      browser.downloads.erase({ id: delta.id }).catch(() => {});
    }
  });
}

browser.runtime.onMessage.addListener(async (msg, sender) => {
    // M146 T1 (`docs/milestones/M146.md`): the composer-delivery request
    // is the user's explicit action; the worker forwards it to the
    // matched tab's content script, which resolves the adapter's
    // `composer` capability and inserts the text. The content script
    // inserts but never submits (A2) and degrades to the clipboard on
    // unsupported platforms (A3) — the worker only relays the typed
    // outcome.
    if (
      msg?.type === 'DELIVER_CONTEXT' &&
      typeof msg.tabId === 'number' &&
      typeof msg.text === 'string'
    ) {
      try {
        const outcome = await browser.tabs.sendMessage(msg.tabId, {
          type: 'DELIVER_CONTEXT',
          text: msg.text,
        });
        return { type: 'DELIVER_CONTEXT_RESULT', outcome };
      } catch {
        return {
          type: 'DELIVER_CONTEXT_RESULT',
          outcome: { kind: 'composer-not-found' },
        };
      }
    }
    // M148 T1 (`docs/milestones/M148.md`): the last-response extraction is
    // likewise the user's explicit action — the worker only relays it to
    // the matched tab's content script, which resolves the adapter's
    // `lastResponse` capability. Extraction runs only when invoked (A2):
    // no probe, alarm or flush path sends this message, and nothing here
    // persists the blocks — the caller decides whether to save an artifact.
    if (msg?.type === 'EXTRACT_LAST_RESPONSE' && typeof msg.tabId === 'number') {
      try {
        const outcome = await browser.tabs.sendMessage(msg.tabId, {
          type: 'EXTRACT_LAST_RESPONSE',
        });
        return { type: 'EXTRACT_LAST_RESPONSE_RESULT', outcome };
      } catch {
        return {
          type: 'EXTRACT_LAST_RESPONSE_RESULT',
          outcome: { kind: 'no-response' },
        };
      }
    }
    // M52 T1: the popup state surface — one reply with everything the popup
    // renders. The tab payload is the worker's own cache (the user's own
    // screen); only the log rows cross a redaction boundary (A3).
    if (msg?.type === 'GET_POPUP_STATE' && typeof msg.tabId === 'number') {
      const cached = tabCache.get(msg.tabId);
      const platform = typeof cached?.url === 'string' ? platformForUrl(cached.url) : undefined;
      const settings = platform?.adapterId
        ? await loadPlatformSettings(browser.storage.local, platform.id)
        : null;
      let logs: LogEntry[] = [];
      try {
        const data = await browser.storage?.local?.get(LOG_STORAGE_KEY);
        if (Array.isArray(data?.[LOG_STORAGE_KEY])) logs = data[LOG_STORAGE_KEY] as LogEntry[];
      } catch {}
      return {
        type: 'POPUP_STATE',
        linkState,
        extensionId: browser.runtime.id,
        tab: cached ?? null,
        platformId: platform?.adapterId ?? null,
        platformEnabled: settings?.enabled ?? null,
        autoDownloadZip,
        logs: logs.map(redactForDisplay),
      };
    }
    // M52 T1: the matched repo for the current tab, from a bounded
    // dashboard query through the v2 link ("Pin to repo…").
    if (msg?.type === 'GET_TAB_REPO' && typeof msg.tabId === 'number') {
      const tracked = ackLink.send({ type: 'get_dashboard' });
      try {
        const reply = await tracked.reply;
        const projects = ((reply as { projects?: unknown }).projects ?? []) as Array<{
          repo_name?: string;
          repo_path?: string;
          tabs?: Array<{ tab_id?: number }>;
        }>;
        return { type: 'TAB_REPO', binding: bindingForTab(projects, msg.tabId) };
      } catch {
        return { type: 'TAB_REPO', binding: null };
      }
    }
    // M52 T1: "Pin to repo…" — the allow-listed `repo.add` through the host.
    if (msg?.type === 'REPO_PIN' && typeof msg.repoPath === 'string') {
      ackLink.send({ type: 'repo_add', path: msg.repoPath });
      return { type: 'REPO_PIN_QUEUED' };
    }
    // M52 T1: the popup's platform quick toggle reuses the options-page
    // setting flip (permissions revoked with the platform, INV-09).
    if (msg?.type === 'SET_PLATFORM_ENABLED' && typeof msg.platformId === 'string') {
      await setPlatformEnabled(
        browser.storage.local,
        browser.permissions,
        msg.platformId,
        msg.enabled === true,
      );
      return { type: 'PLATFORM_SET' };
    }
    // M52 T1: the copy-diagnostics bundle — user-invoked, user-reviewed,
    // redacted with the M15 contract (INV-08/D-09).
    if (msg?.type === 'GET_DIAGNOSTICS') {
      const tabId = typeof msg.tabId === 'number' ? msg.tabId : -1;
      const cached = tabId > 0 ? (tabCache.get(tabId) ?? null) : null;
      const platform = typeof cached?.url === 'string' ? platformForUrl(cached.url) : undefined;
      const settings = platform?.adapterId
        ? await loadPlatformSettings(browser.storage.local, platform.id)
        : null;
      let logs: LogEntry[] = [];
      try {
        const data = await browser.storage?.local?.get(LOG_STORAGE_KEY);
        if (Array.isArray(data?.[LOG_STORAGE_KEY])) logs = data[LOG_STORAGE_KEY] as LogEntry[];
      } catch {}
      return {
        type: 'DIAGNOSTICS',
        diagnostics: buildDiagnostics({
          linkState,
          extensionId: browser.runtime.id,
          tab: cached
            ? {
                tab_id: tabId,
                url: typeof cached.url === 'string' ? cached.url : undefined,
                title: typeof cached.title === 'string' ? cached.title : undefined,
                status: typeof cached.status === 'string' ? cached.status : undefined,
              }
            : null,
          platformId: platform?.adapterId ?? null,
          platformEnabled: settings?.enabled ?? null,
          autoDownloadZip,
          logs,
        }),
      };
    }
    // M52 T1: the auto-download policy toggle routes through the daemon
    // config (`config.set` via the host) — the push comes back
    // authoritative (`config.changed` / deprecated `sync_config`).
    if (msg?.type === 'UPDATE_AUTODOWNLOAD' && typeof msg.value === 'boolean') {
      ackLink.send({ type: 'update_config', auto_download_zip: msg.value });
      return { type: 'UPDATE_AUTODOWNLOAD_QUEUED' };
    }
    if (msg?.type === 'AUTO_DOWNLOAD_LOG' && msg.entry) {
    void appendAutoDownloadLog(msg.entry);
    return;
  }
  // M132 T3: the blob-relay relay messages ride the same runtime channel.
  // Every message is keyed by the relay id the START created, so one stale
  // or foreign message can never attach to another relay (INV-11: the
  // untrusted payload is data — bounds are enforced per chunk).
  if (msg?.type === 'CAPTURE_BLOB_META' && typeof msg.relayId === 'string') {
    const relay = blobRelays.get(msg.relayId);
    if (!relay) return;
    const totalBytes = typeof msg.totalBytes === 'number' ? msg.totalBytes : -1;
    const chunks = typeof msg.chunks === 'number' ? msg.chunks : 0;
    const plan = planBlobRelay(totalBytes);
    if (!plan.accepted || chunks !== plan.chunks) {
      failBlobRelay(msg.relayId, 'blob relay past the capture budget');
      return;
    }
    relay.assembler = new BlobAssembler(totalBytes, chunks, BLOB_RELAY_CHUNK_BUDGET);
    return;
  }
  if (msg?.type === 'CAPTURE_BLOB_CHUNK' && typeof msg.relayId === 'string') {
    const relay = blobRelays.get(msg.relayId);
    if (!relay || !relay.assembler) return;
    const index = typeof msg.index === 'number' ? msg.index : -1;
    if (typeof msg.data !== 'string') {
      failBlobRelay(msg.relayId, 'blob relay chunk without bytes');
      return;
    }
    const state = relay.assembler.push(index, base64ToBytes(msg.data));
    if (state.status === 'rejected') {
      failBlobRelay(msg.relayId, `blob relay chunk rejected (${state.reason})`);
      return;
    }
    if (state.status === 'complete') {
      void completeBlobRelay(msg.relayId, state.bytes);
    }
    return;
  }
  if (msg?.type === 'CAPTURE_BLOB_ERROR' && typeof msg.relayId === 'string') {
    failBlobRelay(msg.relayId, `blob relay failed: ${String(msg.reason ?? 'unknown')}`);
    return;
  }
  if (msg?.type === 'AUTO_DOWNLOAD_ZIP' && typeof msg.url === 'string') {
    triggerBackgroundZipDownload(msg.url, {
      pageUrl: typeof msg.pageUrl === 'string' ? msg.pageUrl : undefined,
      hidden: typeof msg.hidden === 'boolean' ? msg.hidden : undefined,
    });
    return;
  }
  if (msg?.type === 'TAB_CONTEXT_UPDATE' && sender.tab?.id != null) {
      if (msg.status === 'completed') {
        const zipUrl = typeof msg.zipDownloadUrl === 'string' ? msg.zipDownloadUrl : '';
        const tabUrl = typeof msg.url === 'string' ? msg.url : '';
        // M36 A2/T1: the conversation identity rides the adapter rule
        // (`conversationIdForUrl`), not a literal regex — the capture
        // idempotency key is conversation-scoped wherever a conversation id
        // is declared, and stays '' where the adapter declares none.
        const chatId = conversationIdForUrl(tabUrl) ?? '';
        // M132 T2: the queue replaces the 30 s per-tab limiter; the
        // conversation id keys the idempotency key (T1).
        triggerZipDownload(sender.tab.id, zipUrl, chatId);
      }
      // M38 T2: the engine tick is DOM (+ visibility) evidence for the tab's
      // machine. The old `hasActiveNetTurn` override is gone — the machine
      // composes network and DOM evidence itself (A2 + precedence + damping).
      const cached = tabCache.get(sender.tab.id);
      const machine = machineFor(sender.tab.id, asStatus(cached?.status));
      if (msg.turnAnchors && typeof msg.turnAnchors === 'object') {
        const anchors = msg.turnAnchors as TurnAnchorSnapshot;
        recordTurnEvents(sender.tab.id, turnTrackerFor(sender.tab.id).observeTick(Date.now(), {
          streaming: anchors.streaming === true,
          composerLocked: anchors.composerLocked === true,
          assistantCount: typeof anchors.assistantCount === 'number' ? anchors.assistantCount : 0,
        }));
      }
      if (asStatus(msg.status)) {
        machine.observe({
          atMs: Date.now(),
          source: 'dom',
          status: asStatus(msg.status)!,
        });
      }
      machine.observe({
        atMs: Date.now(),
        source: 'visibility',
        status: 'idle',
        hidden: msg.hidden === true,
      });
      // M43 T1: the engine's task profile is adapter (DOM) evidence for the
      // tab's task machine — the lifecycle phase-entry decisions (and the
      // daemon's task alerts) run on the machine's view, never the raw claim.
      if (
        msg.task &&
        typeof msg.task === 'object' &&
        typeof (msg.task as { taskId?: unknown }).taskId === 'string' &&
        typeof (msg.task as { phase?: unknown }).phase === 'string'
      ) {
        const claim = msg.task as {
          taskId: string;
          phase: TaskPhase;
          prUrl?: string | null;
          repoRef?: string | null;
        };
        observeTaskPhase(sender.tab.id, {
          taskId: claim.taskId,
          phase: claim.phase,
          ...(claim.prUrl ? { prUrl: claim.prUrl } : {}),
          ...(claim.repoRef ? { repoRef: claim.repoRef } : {}),
          source: 'adapter',
        });
      }
      tabCache.set(sender.tab.id, {
        browser: (msg.browserName as string) || browserName,
        window_id: sender.tab.windowId ?? -1,
        tab_id: sender.tab.id,
        opener_tab_id: sender.tab.openerTabId ?? null,
        incognito: sender.tab.incognito ?? false,
        url: msg.url,
        title: msg.title,
        context_snippet: msg.contextSnippet,
        status: machine.toV1(),
        // M37 T1: the runtime-computed adapter health rides on the payload.
        adapter_health: msg.adapterHealth ?? null,
        // M43 T1: the task machine's view rides on the payload (snake_case
        // wire shape, `null` when no task evidence ever arrived).
        task: taskWireFor(sender.tab.id),
        updated_at_ms: Date.now(),
      });
      flushTabs();
    }
  });

// M44 T2 + M45 T2 (`docs/milestones/M45.md`): the webRequest URL filter
// must cover exactly the GRANTED origins — the install-time list is empty
// since M45 A1, so the filter rebuilds from the granted platform hosts plus
// the enabled Google AI Mode ccTLD origins, and re-registers whenever a
// grant changes (A2: a disabled platform stops observing within one
// round-trip).
let googleAiEnabledOrigins: string[] = [];
let grantedOrigins: string[] = [];

const googleAiWebOrigins = (): string[] => [
  ...grantedOrigins,
  ...googleAiEnabledOrigins,
];

const onBeforeAiRequest = (details: { tabId: number; method: string; url: string; requestId: string }): undefined => {
  if (details.tabId <= 0) return undefined;
  // M36 T1: the generation markers are adapter-declared network signals.
  if (adapterGenerationRequest(adapterForRequestUrl(details.url), details.method, details.url)) {
    markNetworkRequestStart(details.tabId, details.requestId, details.url, details.method);
  }
  return undefined;
};

const onErrorAiRequest = (details: { tabId: number; requestId: string; url: string; method: string }): undefined => {
  if (details.tabId <= 0) return undefined;
  markNetworkRequestEnd(details.tabId, details.requestId, details.url, details.method);
  return undefined;
};

const onCompletedAiRequest = (details: { tabId: number; requestId: string; url: string; method: string; statusCode: number; type?: string }): undefined => {
  if (details.tabId <= 0) return undefined;
  markNetworkRequestEnd(details.tabId, details.requestId, details.url, details.method);
  // M36 T1: the completion-cycle surface is adapter-declared (the z.ai
  // storage scans, the qwen chats/library endpoints, the google async
  // stream); the google_ai_mode seam keeps its ccTLD origins (M44).
  const adapter = adapterForRequestUrl(details.url);
  const isAdapterSurface = adapterNetworkMarker(adapter, details.method, details.url);
  const isGoogleAi =
    (googleAiEnabledOrigins.length > 0 && isGoogleAiAsyncUrl(details.url));
  if (!isAdapterSurface && !isGoogleAi && details.type !== 'xmlhttprequest') {
    return undefined;
  }
  if (
    details.url.includes('/api/') &&
    (details.statusCode === 403 || details.statusCode === 429 || details.statusCode >= 500)
  ) {
    const existingTab = tabCache.get(details.tabId);
    if (existingTab) {
      // M38 T2: HTTP errors raise needs_attention through the machine with the
      // T1 kind grammar (429 -> rate_limit, else error).
      const machine = machineFor(details.tabId, asStatus(existingTab.status));
      machine.observe({
        atMs: Date.now(),
        source: 'network',
        status: 'needs_attention',
        kind: { type: 'attention', kind: details.statusCode === 429 ? 'rate_limit' : 'error' },
      });
      applyMachine(details.tabId);
    }
  }
  const existing = pollDebounce.get(details.tabId);
  if (existing) clearTimeout(existing);
  pollDebounce.set(
    details.tabId,
    setTimeout(() => {
      pollDebounce.delete(details.tabId);
      const cachedUrl = tabCache.get(details.tabId)?.url as string | undefined;
      void probeTab(details.tabId, cachedUrl);
    }, 250),
  );
  return undefined;
};

const registerWebRequestListeners = (): void => {
  if (browser.webRequest?.onBeforeRequest) {
    browser.webRequest.onBeforeRequest.removeListener(onBeforeAiRequest);
    browser.webRequest.onBeforeRequest.addListener(onBeforeAiRequest, { urls: googleAiWebOrigins() });
  }
  if (browser.webRequest?.onErrorOccurred) {
    browser.webRequest.onErrorOccurred.removeListener(onErrorAiRequest);
    browser.webRequest.onErrorOccurred.addListener(onErrorAiRequest, { urls: googleAiWebOrigins() });
  }
  if (browser.webRequest?.onCompleted) {
    browser.webRequest.onCompleted.removeListener(onCompletedAiRequest);
    browser.webRequest.onCompleted.addListener(onCompletedAiRequest, { urls: googleAiWebOrigins() });
  }
};

registerWebRequestListeners();

// M44 T1 + M45 T1: the consent state syncs at worker start. The
// permission grant is the source of truth (an MV3 restart re-syncs;
// onRemoved unregisters and rebuilds the webRequest filter — A2). The
// M45 platform seam registers each granted platform's content script; the
// M44 seam keeps its ccTLD origin set.
void (async () => {
  grantedOrigins = await grantedPlatformOrigins(browser);
  googleAiEnabledOrigins = await syncGoogleAiModeRegistration(browser);
  registerWebRequestListeners();
  // M45 A2: a revoke through the browser UI unregisters everything again.
  browser.permissions.onRemoved.addListener(() => {
    void (async () => {
      // The per-platform map must be flattened into the flat origin set
      // (pre-existing drift: the raw Map broke the `.length` webRequest
      // checks below after every revoke/re-grant cycle).
      grantedOrigins = await grantedPlatformOrigins(browser);
      googleAiEnabledOrigins = await syncGoogleAiModeRegistration(browser);
      registerWebRequestListeners();
    })();
  });
})();

registerWebRequestListeners();

if (browser.alarms) {
// M0 H-050: the 6 s alarm woke the worker ~10x/min for full probes; 30 s is
// the platform floor and keeps responsiveness (push traffic still arrives
// instantly via the native-messaging port).
browser.alarms.create(ALARM_NAME, { periodInMinutes: 0.5 });
// M43 T4: the polling fallback alarm for discarded task tabs.
browser.alarms.create(TASK_POLL_ALARM, { periodInMinutes: 1 });
browser.alarms.onAlarm.addListener((alarm) => {
if (alarm.name === ALARM_NAME) {
void probeAllOpenAiTabs();
}
if (alarm.name === TASK_POLL_ALARM) {
void pollDiscardedTaskTabs();
}
});
}
browser.runtime.onInstalled.addListener(() => {
void probeAllOpenAiTabs();
});
void probeAllOpenAiTabs();
});
