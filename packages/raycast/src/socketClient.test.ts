import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { EventEmitter } from 'node:events';
import { ScriptedClock } from '@context-braid/testkit/clock';

/**
 * Deterministic characterization of the daemon transport (M24 T2): the
 * retry/backoff loop and the line-delimited framing, driven by fakes —
 * no real sleeps, no real socket (the M24 goal: "use fakes, not sleeps").
 */

const sockets: FakeSocket[] = [];

class FakeSocket extends EventEmitter {
  sent: string[] = [];
  destroyed = false;
  ended = false;

  setTimeout(): void {}

  write(payload: string): void {
    this.sent.push(payload);
  }

  destroy(): void {
    this.destroyed = true;
  }

  end(): void {
    this.ended = true;
  }
}

vi.mock('node:net', () => ({
  default: {
    createConnection: () => {
      const socket = new FakeSocket();
      sockets.push(socket);
      return socket;
    },
  },
}));

import { queryDaemon } from './socketClient';

/** Flushes the promise-queue hops between a socket failure and the next
 * retry attempt (the backoff timer itself is scripted, not slept). */
async function pump(): Promise<void> {
  for (let i = 0; i < 6; i++) {
    await Promise.resolve();
  }
}

describe('socketClient transport (M24 T2)', () => {
  beforeEach(() => {
    sockets.length = 0;
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('sends one line-delimited request and parses the first response line', async () => {
    const promise = queryDaemon<{ pong: string }>({ type: 'ping' });
    const socket = sockets[0];
    expect(socket).toBeDefined();
    socket?.emit('connect');
    expect(socket?.sent).toEqual([`${JSON.stringify({ type: 'ping' })}\n`]);
    socket?.emit('data', Buffer.from(`{"pong":"yes"}\n`));
    await expect(promise).resolves.toEqual({ pong: 'yes' });
    expect(socket?.ended).toBe(true);
  });

  it('destroys the socket on the timeout signal and retries the request', async () => {
    const clock = new ScriptedClock();
    const restore = clock.install();
    try {
      const outcome = queryDaemon({ type: 'ping' }).then(
        (value) => `resolved:${JSON.stringify(value)}`,
        (err: Error) => `rejected:${err.message}`,
      );
      sockets[0]?.emit('timeout');
      await pump();
      expect(sockets[0]?.destroyed).toBe(true);
      clock.advance(150); // scripted backoff, no real sleep
      await pump();
      expect(sockets.length).toBe(2);

      // Settle the remaining attempts so the command rejects.
      for (let attempt = 1; attempt < 4; attempt++) {
        sockets[attempt]?.emit('error', new Error('ECONNREFUSED'));
        await pump();
        clock.advance(150);
        await pump();
      }
      expect(await outcome).toBe('rejected:ECONNREFUSED');
    } finally {
      restore();
    }
  });

  it('retries a failed request exactly four times with 150 ms backoff', async () => {
    const clock = new ScriptedClock();
    const restore = clock.install();
    try {
      const outcome = queryDaemon({ type: 'ping' }).then(
        (value) => `resolved:${JSON.stringify(value)}`,
        (err: Error) => `rejected:${err.message}`,
      );
      expect(sockets.length).toBe(1);

      for (let attempt = 0; attempt < 3; attempt++) {
        sockets[attempt]?.emit('error', new Error('ECONNREFUSED'));
        await pump(); // rejection → catch → schedule the 150 ms backoff
        clock.advance(150); // fires the backoff → next attempt starts
        await pump(); // next sendOnce creates its socket
        expect(sockets.length).toBe(attempt + 2);
      }

      sockets[3]?.emit('error', new Error('ECONNREFUSED'));
      await pump();
      clock.advance(150); // the final catch sleeps before `throw lastErr`
      await pump();
      expect(await outcome).toBe('rejected:ECONNREFUSED');
      expect(sockets.length).toBe(4);
    } finally {
      restore();
    }
  });
});
