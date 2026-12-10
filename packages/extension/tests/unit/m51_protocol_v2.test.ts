/**
 * M51 — Extension-to-host protocol v2 adoption, extension side
 * (`docs/milestones/M51.md` T2/T3): message ids with real acks, idempotency
 * keys for `tab.sync` batches, connection state surfaced for the popup and
 * the `config.changed` event adopted over the deprecated `sync_config` push.
 *
 * Milestone lines pinned here (quote for plan-fidelity):
 * - **M51 T2** — "Extension adds message ids and expects acks; uses
 *   idempotency keys for `tab.sync` batches; surfaces connection state to
 *   the popup."
 * - **M51 T3** — "Deprecate the `sync_config` push in favor of
 *   `config.changed` events."
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { FakeBrowser, FakeStorageBackend } from '@context-braid/testkit/browser-fake';
import { PortLink } from '../../src/core/worker_resilience';
import {
  AckLink,
  tabSyncIdempotencyKey,
  type LinkState,
} from '../../src/core/host_protocol';
import type { FakeNativePort } from '@context-braid/testkit/browser-fake';

let capturedInit: (() => void) | null = null;

async function settle(ms: number): Promise<void> {
  await vi.advanceTimersByTimeAsync(ms);
}

async function initBackground(
  backend: FakeStorageBackend,
): Promise<{ fake: FakeBrowser; port: FakeNativePort }> {
  const fake = new FakeBrowser({ storage: backend });
  (globalThis as unknown as { browser: FakeBrowser }).browser = fake;
  (globalThis as unknown as { defineBackground: (fn: () => void) => void }).defineBackground = (
    fn: () => void,
  ) => {
    capturedInit = fn;
  };
  vi.resetModules();
  await import('../../entrypoints/background/index');
  capturedInit?.();
  await settle(50);
  const port = fake.nativePorts.at(-1) as FakeNativePort;
  return { fake, port };
}

function lastMessageOfType(
  port: FakeNativePort,
  type: string,
): Record<string, unknown> | undefined {
  for (let i = port.sent.length - 1; i >= 0; i--) {
    const msg = port.sent[i] as { type?: string };
    if (msg.type === type) return port.sent[i] as Record<string, unknown>;
  }
  return undefined;
}

describe('tabSyncIdempotencyKey (M51 T2)', () => {
  const tab = {
    tab_id: 11,
    status: 'working',
    updated_at_ms: 1700000000000,
    url: 'https://chat.example.com/c/x',
  };

  it('is stable for identical batches and keys the browser/profile scope', () => {
    const a = tabSyncIdempotencyKey('chromium', 'default', [tab]);
    const b = tabSyncIdempotencyKey('chromium', 'default', [{ ...tab }]);
    expect(a).toBe(b);
    expect(tabSyncIdempotencyKey('firefox', 'default', [tab])).not.toBe(a);
    expect(tabSyncIdempotencyKey('chromium', 'work', [tab])).not.toBe(a);
  });

  it('changes when the batch content changes', () => {
    const a = tabSyncIdempotencyKey('chromium', 'default', [tab]);
    const changed = tabSyncIdempotencyKey('chromium', 'default', [
      { ...tab, status: 'idle' },
    ]);
    const appended = tabSyncIdempotencyKey('chromium', 'default', [tab, { ...tab, tab_id: 12 }]);
    expect(changed).not.toBe(a);
    expect(appended).not.toBe(a);
  });
});

describe('AckLink (M51 T2: message ids and expected acks)', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  interface SentMessage {
    postMessage: (message: unknown) => void;
    sent: unknown[];
    onDisconnect: { addListener: (listener: () => void) => void };
  }

  function fakePort(): SentMessage {
    const sent: unknown[] = [];
    return {
      sent,
      postMessage: (message: unknown) => void sent.push(message),
      // The LinkPort surface PortLink.attach subscribes to.
      onDisconnect: { addListener: () => {} },
    };
  }

  function wiredLink(ackTimeoutMs = 1_000) {
    const port = fakePort();
    const link = new PortLink<Record<string, unknown>>({
      connect: () => port as unknown as never,
      onSend: (message, p) => p.postMessage(message),
      baseDelayMs: 10,
      maxDelayMs: 100,
      queueCap: 5,
    });
    const ackLink = new AckLink(link, { ackTimeoutMs });
    return { port, link, ackLink };
  }

  it('assigns unique message ids and resolves the pending ack', async () => {
    const { port, ackLink } = wiredLink();
    const first = ackLink.send({ type: 'sync_tabs' });
    const second = ackLink.send({ type: 'sync_tabs' });
    expect(first.id).not.toBe(second.id);
    const sent = port.sent[0] as { id?: string };
    expect(sent.id).toBe(first.id);
    port.sent.length = 0;
    setTimeout(() => ackLink.handleResponse({ type: 'ack', id: first.id }), 10);
    await vi.advanceTimersByTimeAsync(20);
    // M52: the resolved value carries the reply payload (the popup
    // dashboard query reads the body this way).
    await expect(first.reply).resolves.toMatchObject({ type: 'ack', id: first.id });
  });

  it('rejects on ack timeout and reports the dropped reply', async () => {
    const { ackLink } = wiredLink(500);
    const timeouts: string[] = [];
    const tracked = ackLink.send({ type: 'sync_tabs' });
    ackLink.onTimeout = (id) => timeouts.push(id);
    await vi.advanceTimersByTimeAsync(600);
    await expect(tracked.reply).rejects.toThrow(/ack timeout/);
    expect(timeouts).toEqual([tracked.id]);
  });

  it('consumes only the replies of pending messages', () => {
    const { ackLink } = wiredLink();
    const tracked = ackLink.send({ type: 'get_dashboard' });
    expect(ackLink.handleResponse({ type: 'ack' })).toBe(false);
    expect(ackLink.handleResponse({ type: 'error', id: 'unknown' })).toBe(false);
    expect(ackLink.handleResponse({ type: 'error', id: tracked.id })).toBe(true);
  });

  it('dispose rejects every pending ack (worker shutdown)', async () => {
    const { ackLink } = wiredLink();
    const tracked = ackLink.send({ type: 'sync_tabs' });
    ackLink.dispose();
    await expect(tracked.reply).rejects.toThrow(/disposed/);
    expect(ackLink.pendingCount).toBe(0);
  });
});

describe('PortLink onStateChange (M51 T2: connection state surface)', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it('reports connected/reconnecting transitions', () => {
    const states: LinkState[] = [];
    const ports: Array<{ postMessage: (m: unknown) => void; onDisconnect: { addListener: (fn: () => void) => void } }> = [];
    const link = new PortLink<Record<string, unknown>>({
      connect: () => {
        const listeners: Array<() => void> = [];
        const port = {
          postMessage: () => {},
          onDisconnect: { addListener: (fn: () => void) => listeners.push(fn) },
        };
        (port as unknown as { fireDisconnect: () => void }).fireDisconnect = () => {
          for (const fn of listeners) fn();
        };
        ports.push(port);
        return port as never;
      },
      onSend: (message, port) => port.postMessage(message),
      baseDelayMs: 10,
      maxDelayMs: 100,
      queueCap: 5,
      onStateChange: (state) => states.push(state),
      schedule: (fn) => {
        fn();
        return () => {};
      },
    });
    expect(states).toEqual(['connected']);
    (ports[0] as unknown as { fireDisconnect: () => void }).fireDisconnect();
    // The injected schedule reconnects immediately: the sequence covers the
    // full connected → reconnecting → connected cycle.
    expect(states).toEqual(['connected', 'reconnecting', 'connected']);
    expect(link.isConnected).toBe(true);
  });
});

describe('background wiring (M51 T2/T3)', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it('stamps message ids and idempotency keys onto sync_tabs', async () => {
    const backend = new FakeStorageBackend();
    const { fake, port } = await initBackground(backend);
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/m51a', title: 'M51 A', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 21, windowId: 10, openerTabId: null, incognito: false } },
    );
    await settle(200);
    const sent = lastMessageOfType(port, 'sync_tabs');
    expect(sent, 'a sync_tabs batch went out').toBeTruthy();
    expect(typeof sent?.id).toBe('string');
    expect(typeof sent?.idempotency_key).toBe('string');
  });

  it('applies the config.changed event and keeps sync_config as the fallback', async () => {
    const backend = new FakeStorageBackend();
    const { fake, port } = await initBackground(backend);
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/m51b', title: 'M51 B', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 22, windowId: 10, openerTabId: null, incognito: false } },
    );
    await settle(200);
    // M51 T3: the new event (with the authoritative flag) applies…
    await port.receiveMessage({ type: 'config.changed', keys: ['auto_download_zip'], auto_download_zip: true });
    await settle(50);
    expect(backend.local.peek('autoDownloadZip')).toBe(true);
    // …and the deprecated push still applies during the shim window.
    await port.receiveMessage({ type: 'sync_config', auto_download_zip: false });
    await settle(50);
    expect(backend.local.peek('autoDownloadZip')).toBe(false);
  });

  it('surfaces the connection state to storage.session for the popup', async () => {
    const backend = new FakeStorageBackend();
    const { fake, port } = await initBackground(backend);
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/m51c', title: 'M51 C', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 23, windowId: 10, openerTabId: null, incognito: false } },
    );
    await settle(200);
    expect(backend.session.peek('linkState')).toBe('connected');
    port.disconnect();
    await settle(100);
    expect(backend.session.peek('linkState')).toBe('reconnecting');
  });
});
