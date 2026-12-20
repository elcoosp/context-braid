/**
 * M48 T1 (`docs/milestones/M48.md`) — the Safari native-messaging link.
 *
 * Plan line pinned here (quote for plan-fidelity):
 * - **M48 T1** — "…implement native messaging to the app/daemon through
 *   App Group + XPC/UDS bridge."
 *
 * Safari's WebKit extension host ships no `runtime.connectNative` port
 * streaming (`nativePort: false` in the capability profile) — the only
 * native surface is `runtime.sendNativeMessage`, which the containing
 * app's `SafariWebExtensionHandler` bridges over the App Group rendezvous
 * to the daemon's UDS socket. The link keeps the M50/M51 contract on the
 * worker side: bounded queue, full-jitter backoff, honest states, and the
 * M51 idempotency rule (`sync_tabs` is the only redelivered type).
 *
 * Deterministic per M24: the browser API, timers and jitter are all
 * injectable fakes — no sleeps, no real messaging.
 */
import { describe, expect, it, vi } from 'vitest';
import { capabilitiesForBrowser } from '../../src/core/browser_capabilities';
import {
  SafariMessageLink,
  type SafariMessageLinkOptions,
} from '../../src/core/safari_message_link';

interface FakeTimers {
  advance: (ms: number) => void;
  pending: () => number;
}

/** Fake scheduler: a deterministic priority queue of timers. */
function fakeScheduler(): { schedule: SafariMessageLinkOptions<Record<string, unknown>>['schedule']; timers: FakeTimers } {
  const pendingTimers = new Map<number, { fn: () => void; cancel: () => void }>();
  let seq = 0;
  const schedule = (fn: () => void, delayMs: number) => {
    const id = ++seq;
    const cancel = (): void => {
      pendingTimers.delete(id);
    };
    pendingTimers.set(id, { fn, cancel });
    return cancel;
  };
  return {
    schedule,
    timers: {
      advance: (ms: number) => {
        const due = [...pendingTimers.entries()].sort((a, b) => a[0] - b[0]);
        for (const [id, timer] of due) {
          void id;
          void ms;
          timer.fn();
          timer.cancel();
        }
      },
      pending: () => pendingTimers.size,
    },
  };
}

/** Fake sendNativeMessage: scripted resolutions/rejections per call. */
function fakeNativeMessaging() {
  const calls: Array<Record<string, unknown>> = [];
  let script: Array<Promise<unknown>> = [];
  return {
    calls,
    sendNativeMessage: (message: Record<string, unknown>): Promise<unknown> => {
      calls.push(message);
      const next = script.shift();
      if (next) return next;
      return new Promise<unknown>(() => {});
    },
    scriptNext: (outcome: Promise<unknown>): void => {
      script = [...script, outcome];
    },
  };
}

function makeLink(
  overrides: Partial<SafariMessageLinkOptions<Record<string, unknown>>> & {
    native?: ReturnType<typeof fakeNativeMessaging>;
  } = {},
) {
  const native = overrides.native ?? fakeNativeMessaging();
  const timers = fakeScheduler();
  const onReply = vi.fn();
  const onStateChange = vi.fn();
  const onDropped = vi.fn();
  const link = new SafariMessageLink<Record<string, unknown>>({
    sendNativeMessage: native.sendNativeMessage,
    onReply,
    baseDelayMs: 500,
    maxDelayMs: 30_000,
    queueCap: 3,
    rng: () => 0.5,
    schedule: timers.schedule,
    onStateChange,
    onDropped,
    ...overrides,
  });
  return { link, native, timers: timers.timers, onReply, onStateChange, onDropped };
}

describe('M48 T1: the Safari capability profile gains the native-port truth', () => {
  it('safari has no connectNative port: the sendNativeMessage link carries the bridge', () => {
    expect(capabilitiesForBrowser('safari').nativePort).toBe(false);
    // The bridge itself still reaches the daemon — through the container.
    expect(capabilitiesForBrowser('safari').nativeMessaging).toBe(true);
  });

  it('chromium and firefox keep port streaming', () => {
    expect(capabilitiesForBrowser('chromium').nativePort).toBe(true);
    expect(capabilitiesForBrowser('firefox').nativePort).toBe(true);
    // Unknown ids resolve to the chromium floor (INV-15).
    expect(capabilitiesForBrowser('mystery').nativePort).toBe(true);
  });
});

describe('M48 T1: SafariMessageLink', () => {
  it('routes the container reply into the worker handler', async () => {
    const { link, native, onReply, onStateChange } = makeLink();
    native.scriptNext(Promise.resolve({ type: 'ack', id: 'cb-1-x' }));
    link.send({ type: 'get_dashboard', id: 'cb-1-x' });
    await vi.waitFor(() => {
      expect(onReply).toHaveBeenCalledWith({ type: 'ack', id: 'cb-1-x' });
    });
    expect(onStateChange).toHaveBeenCalledWith('connected');
    expect(link.isConnected).toBe(true);
  });

  it('retries an idempotent sync_tabs upload after the jitter delay (REQ-023)', async () => {
    const { link, native, timers, onReply } = makeLink();
    native.scriptNext(Promise.reject(new Error('container unreachable')));
    link.send({ type: 'sync_tabs', id: 'cb-2', tabs: [] });
    await vi.waitFor(() => {
      expect(onReply).not.toHaveBeenCalled();
      expect(timers.pending()).toBe(1);
    });
    expect(link.isConnected).toBe(false);
    native.scriptNext(Promise.resolve({ type: 'ack', id: 'cb-2' }));
    timers.advance(250);
    await vi.waitFor(() => {
      expect(onReply).toHaveBeenCalledWith({ type: 'ack', id: 'cb-2' });
    });
    expect(native.calls).toHaveLength(2);
    expect(native.calls.at(0)?.id).toBe('cb-2');
    expect(native.calls.at(1)?.id).toBe('cb-2');
  });

  it('drops a non-idempotent failure honestly instead of redelivering it', async () => {
    const { link, native, timers, onDropped } = makeLink();
    native.scriptNext(Promise.reject(new Error('container unreachable')));
    link.send({ type: 'get_dashboard', id: 'cb-3' });
    await vi.waitFor(() => {
      expect(onDropped).toHaveBeenCalledTimes(1);
    });
    const dropped = onDropped.mock.calls.at(0)?.[0];
    expect(dropped).toMatchObject({ type: 'get_dashboard', id: 'cb-3' });
    expect(timers.pending()).toBe(0);
    expect(native.calls).toHaveLength(1);
    expect(link.isConnected).toBe(false);
  });

  it('queues during the backoff window with the drop-oldest cap (INV-13)', async () => {
    const { link, native, timers } = makeLink();
    native.scriptNext(Promise.reject(new Error('container unreachable')));
    link.send({ type: 'sync_tabs', id: 'cb-4', tabs: [] });
    await vi.waitFor(() => expect(timers.pending()).toBe(1));

    // While the retry timer is pending, every send queues; the cap is 3
    // and drop-oldest evicts the stale snapshots first (REQ-023: the
    // freshest upload wins, the older ones are superseded).
    link.send({ type: 'sync_tabs', id: 'q1', tabs: [] });
    link.send({ type: 'sync_tabs', id: 'q2', tabs: [] });
    link.send({ type: 'sync_tabs', id: 'q3', tabs: [] });
    link.send({ type: 'sync_tabs', id: 'q4', tabs: [] });
    expect(link.queueLength).toBe(3);
    expect(link.droppedCount).toBe(2);

    // The drain is in order, oldest first, after the backoff fires.
    native.scriptNext(Promise.resolve({ type: 'ack', id: 'q2' }));
    native.scriptNext(Promise.resolve({ type: 'ack', id: 'q3' }));
    native.scriptNext(Promise.resolve({ type: 'ack', id: 'q4' }));
    timers.advance(250);
    await vi.waitFor(() => {
      const ids = native.calls.map((call) => call.id);
      expect(ids).toEqual(['cb-4', 'q2', 'q3', 'q4']);
    });
    expect(link.queueLength).toBe(0);
  });

  it('stays healthy under concurrent sends (no queue while connected)', async () => {
    const { link, native, timers } = makeLink();
    native.scriptNext(Promise.resolve({ type: 'ack', id: 'a' }));
    native.scriptNext(Promise.resolve({ type: 'ack', id: 'b' }));
    link.send({ type: 'get_dashboard', id: 'a' });
    link.send({ type: 'get_dashboard', id: 'b' });
    await vi.waitFor(() => {
      expect(native.calls.map((call) => call.id)).toEqual(['a', 'b']);
    });
    expect(timers.pending()).toBe(0);
    expect(link.queueLength).toBe(0);
  });
});
