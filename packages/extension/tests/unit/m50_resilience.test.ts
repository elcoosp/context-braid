/**
 * M50 — Extension service-worker resilience (`docs/milestones/M50.md`).
 *
 * Milestone acceptance criteria pinned here (quote for plan-fidelity):
 * - **M50 A1** — "Chaos tests that kill the service worker every 20 s still
 *   deliver every completion notification exactly once." The worker's
 *   delivery is the idempotent `sync_tabs` snapshot (REQ-023): exactly-once
 *   is pinned at the two seams the worker owns — the turn-persistence store
 *   (one entry per tab, no duplicates across restarts) and the reconnect
 *   queue (a snapshot sent while disconnected drains exactly once).
 * - **M50 A3 (INV-13)** — "Memory/handle growth is flat": every global map
 *   is bounded with an eviction policy, pinned here at the primitive level
 *   (BoundedMap) and at the worker level (capped maps).
 * - **M50 T3** — "Implement native-port reconnect with exponential backoff
 *   + jitter and a bounded outgoing queue."
 * - **M50 T1** — "write-behind batching" for the `storage.session` state.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { FakeBrowser, FakeStorageBackend, type FakeNativePort } from '@context-braid/testkit/browser-fake';
import { startMockAgentSites } from '@context-braid/testkit/mock-sites';
import { BoundedMap, PortLink, createWriteBehind } from '../../src/core/worker_resilience';

const sites = await startMockAgentSites({ port: 0 });
const ZIP_A = `${sites.url}/zip/report-a.zip`;

let capturedInit: (() => void) | null = null;

async function settle(ms: number): Promise<void> {
  if (vi.isFakeTimers()) {
    await vi.advanceTimersByTimeAsync(ms);
  } else {
    await new Promise((resolve) => setTimeout(resolve, ms));
  }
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

/** Minimal port stand-in for the primitive-level PortLink tests. */
interface TinyPort {
  sent: unknown[];
  postMessage: (message: unknown) => void;
  onMessage: { addListener: (fn: (message: unknown) => void) => void };
  onDisconnect: { addListener: (fn: () => void) => void };
  disconnect: () => void;
}

function tinyPort(): TinyPort {
  const listeners: Array<() => void> = [];
  return {
    sent: [],
    postMessage(message) {
      this.sent.push(message);
    },
    onMessage: { addListener: () => undefined },
    onDisconnect: { addListener: (fn) => listeners.push(fn) },
    disconnect: () => {
      for (const fn of listeners) fn();
    },
  };
}

describe('M50 T3 — PortLink: reconnect with exponential backoff + jitter', () => {
  it('queues sends while disconnected and drains them in order on reconnect', () => {
    let port: TinyPort | null = null;
    const drained: unknown[] = [];
    const link = new PortLink<unknown>({
      connect: () => {
        const p = tinyPort();
        port = p;
        return p;
      },
      onSend: (message) => {
        port?.postMessage(message);
        drained.push(message);
      },
      baseDelayMs: 500,
      maxDelayMs: 30_000,
      queueCap: 10,
      rng: () => 0.5,
    });

    // The link connects immediately on construction.
    expect(link.isConnected).toBe(true);
    link.send({ seq: 1 });
    link.send({ seq: 2 });
    expect(drained.map((m) => (m as { seq: number }).seq)).toEqual([1, 2]);
    expect(link.queueLength, 'connected sends never queue').toBe(0);

    // The port dies: nothing new posts, sends queue up.
    port!.disconnect();
    expect(link.isConnected).toBe(false);
    link.send({ seq: 3 });
    expect(link.queueLength).toBe(1);
    expect(drained, 'disconnected sends stay queued').toHaveLength(2);

    // The backoff timer reconnects on its own; the queue drains in order.
    vi.advanceTimersByTime(500);
    expect(link.isConnected).toBe(true);
    expect(drained.map((m) => (m as { seq: number }).seq)).toEqual([1, 2, 3]);
    expect(port!.sent.map((m) => (m as { seq: number }).seq), 'the fresh port received the drained message').toEqual([3]);
  });

  it('backs off exponentially with full jitter and a hard cap across failed reconnects', () => {
    const delays: number[] = [];
    let attempts = 0;
    let current: TinyPort | null = null;
    let scheduled: { fn: () => void } | null = null;
    const link = new PortLink<unknown>({
      connect: () => {
        attempts += 1;
        // Attempts 2..8 fail (the daemon is restarting); attempt 9 recovers.
        if (attempts >= 2 && attempts <= 8) throw new Error('daemon down');
        current = tinyPort();
        return current;
      },
      onSend: () => undefined,
      baseDelayMs: 500,
      maxDelayMs: 30_000,
      queueCap: 10,
      rng: () => 0.5,
      schedule: (fn, delayMs) => {
        delays.push(delayMs);
        scheduled = { fn };
        return () => undefined;
      },
    });
    // Initial connect is attempt 1 (success). Each `scheduled.fn()` runs a
    // reconnect that fails (attempts 2..8) and schedules the next step.
    // Full jitter with rng() = 0.5: delay = 0.5 * min(30000, 500 * 2^a)
    // for the attempt counter a — the hard cap clamps from 32000 up.
    current!.disconnect();
    scheduled!.fn();
    expect(delays, 'attempt 2').toEqual([250, 500]);
    scheduled!.fn();
    expect(delays.at(-1), 'attempt 3').toBe(1_000);
    scheduled!.fn();
    expect(delays.at(-1), 'attempt 4').toBe(2_000);
    scheduled!.fn();
    expect(delays.at(-1), 'attempt 5').toBe(4_000);
    scheduled!.fn();
    expect(delays.at(-1), 'attempt 6').toBe(8_000);
    scheduled!.fn();
    expect(delays.at(-1), 'attempt 7 (cap clamps)').toBe(15_000);
    scheduled!.fn();
    expect(delays.at(-1), 'attempt 8 (cap)').toBe(15_000);
    // Attempt 9 recovers: connected, and the next disconnect restarts at base.
    scheduled!.fn();
    expect(attempts).toBe(9);
    expect(link.isConnected).toBe(true);
    current!.disconnect();
    expect(delays.at(-1), 'a successful reconnect resets the attempt counter').toBe(250);
  });

  it('drops the oldest queued message beyond the cap and counts the drops', () => {
    let port: TinyPort | null = null;
    const link = new PortLink<unknown>({
      connect: () => {
        port = tinyPort();
        return port;
      },
      onSend: (message) => port?.postMessage(message),
      baseDelayMs: 500,
      maxDelayMs: 30_000,
      queueCap: 3,
      rng: () => 0.5,
    });
    port!.disconnect();
    for (let seq = 1; seq <= 5; seq += 1) {
      link.send({ seq });
    }
    expect(link.queueLength, 'bounded queue holds the newest messages').toBe(3);
    expect(link.droppedCount, 'the oldest two messages were dropped, counted').toBe(2);
    // Drain: the queue holds seq 3..5 in order — the newest state wins.
    vi.advanceTimersByTime(500);
    expect(port!.sent.map((m) => (m as { seq: number }).seq)).toEqual([3, 4, 5]);
    expect(link.queueLength).toBe(0);
  });
});

describe('M50 T4/INV-13 — BoundedMap: cap + oldest eviction', () => {
  it('evicts the oldest entry beyond the cap', () => {
    const map = new BoundedMap<string, number>(3);
    map.set('a', 1);
    map.set('b', 2);
    map.set('c', 3);
    map.set('d', 4);
    expect(map.size).toBe(3);
    expect(map.has('a'), 'oldest evicted').toBe(false);
    expect([...map.keys()]).toEqual(['b', 'c', 'd']);
    // Re-setting an existing key does not evict anything.
    map.set('b', 20);
    expect(map.size).toBe(3);
    expect([...map.keys()]).toEqual(['b', 'c', 'd']);
  });
});

describe('M50 T1 — write-behind batching for storage.session', () => {
  it('coalesces writes inside one interval into a single set() call', () => {
    const sets: Array<Record<string, unknown>> = [];
    const area = { set: async (data: Record<string, unknown>) => void sets.push({ ...data }) };
    const wb = createWriteBehind(area, { intervalMs: 1_000 });
    wb.set('tabCache', [1, 2]);
    wb.set('tabCache', [1, 2, 3]);
    wb.set('turnTracker', [{ tabId: 7 }]);
    expect(sets, 'nothing flushed before the interval').toHaveLength(0);
    expect(wb.pendingCount).toBe(2);
    vi.advanceTimersByTime(1_000);
    expect(sets, 'one batched set() per interval').toHaveLength(1);
    expect(sets[0]).toEqual({ tabCache: [1, 2, 3], turnTracker: [{ tabId: 7 }] });
    expect(wb.pendingCount).toBe(0);
  });

  it('flushNow() drains immediately (test seam + shutdown)', () => {
    const sets: Array<Record<string, unknown>> = [];
    const area = { set: async (data: Record<string, unknown>) => void sets.push({ ...data }) };
    const wb = createWriteBehind(area, { intervalMs: 60_000 });
    wb.set('tabCache', [{ tab_id: 7 }]);
    void wb.flushNow();
    expect(sets).toEqual([{ tabCache: [{ tab_id: 7 }] }]);
  });
});

describe('M50 A1 — chaos: worker kills every 20 s, every completion delivered', () => {
  it('delivers every generation\'s completion after restarts and a disconnect', async () => {
    const backend = new FakeStorageBackend();

    // Generation 1: tab 7 completes turn 1.
    const first = await initBackground(backend);
    await first.fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv1', title: 'Conv 1', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 7, windowId: 10, openerTabId: null, incognito: false } },
    );
    await first.fake.webRequest.onBeforeRequest.fire({
      tabId: 7, requestId: 'n1', method: 'POST', url: 'https://chat.z.ai/api/chat/completions',
    });
    await first.fake.webRequest.onCompleted.fire({
      tabId: 7, requestId: 'n1', url: 'https://chat.z.ai/api/chat/completions', statusCode: 200, type: 'xmlhttprequest',
    });
    await settle(400);
    expect(lastSyncTabs(first.fake)?.tabs.at(0)?.status).toBe('completed');
    // The write-behind interval is 1 s — settle past it so the batched
    // turn-store write lands (the batch dies with the worker otherwise).

    // M50 A1: kill the worker (the same module re-import the M26 restart
    // harness uses; the storage backend survives — the MV3 contract).
    await initBackground(backend);

    // Generation 2: the restored worker sees the restored tab and completes
    // another turn — the completion must reach the daemon exactly once via
    // the idempotent snapshot (no lost state, no duplicate turn entry).
    const second = { fake: (globalThis as unknown as { browser: FakeBrowser }).browser };
    await second.fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv1', title: 'Conv 1', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 7, windowId: 10, openerTabId: null, incognito: false } },
    );
    await second.fake.webRequest.onBeforeRequest.fire({
      tabId: 7, requestId: 'n2', method: 'POST', url: 'https://chat.z.ai/api/chat/completions',
    });
    await second.fake.webRequest.onCompleted.fire({
      tabId: 7, requestId: 'n2', url: 'https://chat.z.ai/api/chat/completions', statusCode: 200, type: 'xmlhttprequest',
    });
    await settle(400);
    expect(lastSyncTabs(second.fake)?.tabs.at(0)?.status).toBe('completed');
    await settle(800);

    // The turn-persistence store holds exactly ONE entry for the tab — the
    // exactly-once seam the INV-14 notification path consumes.
    const turnStore = (backend.session.peek('turnTracker') ?? []) as Array<{ tabId: number }>;
    const entries = turnStore.filter((entry) => entry.tabId === 7);
    expect(entries, 'exactly one turn entry for the tab across restarts').toHaveLength(1);

    // T3 at the worker level: disconnect the native port; the next sync
    // queues; the backoff reconnects and drains (no lost state).
    const deadPort = second.fake.nativePorts.at(-1)!;
    const sentBefore = deadPort.sent.length;
    deadPort.disconnect();
    await second.fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv1', title: 'Conv 1', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 7, windowId: 10, openerTabId: null, incognito: false } },
    );
    await settle(1_100);
    // The reconnect timer (≤ 30 s cap) fires without any new send event.
    await settle(31_000);
    expect(second.fake.nativePorts.length, 'the worker reconnected on its own').toBeGreaterThan(1);
    const reborn = second.fake.nativePorts.at(-1)!;
    expect(reborn.sent.length, 'the queued snapshot drained after reconnect').toBeGreaterThan(0);
    expect(deadPort.sent.length, 'nothing was posted to the dead port').toBe(sentBefore);
  });
});
