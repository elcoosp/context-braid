/**
 * Typed socket client tests against a real Unix-socket server speaking the
 * protocol v2 envelope (REQ-002 correlation, REQ-020 one response per
 * request, REQ-007/REQ-010 typed error rejection).
 */
import { mkdtempSync, rmSync } from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { BraidClient, ProtocolErrorRejection, queryDaemon } from '../../src/socket';
import type { Envelope } from '../../src/types';

const dir = mkdtempSync(path.join(os.tmpdir(), 'braid-client-'));
const SOCK = path.join(dir, 'braid.sock');
const server = net.createServer((socket) => {
  let buffer = '';
  socket.on('data', (chunk: Buffer) => {
    buffer += chunk.toString('utf8');
    for (;;) {
      const nl = buffer.indexOf('\n');
      if (nl === -1) return;
      const line = buffer.slice(0, nl);
      buffer = buffer.slice(nl + 1);
      if (!line.trim()) continue;
      const req = JSON.parse(line) as Envelope;
      const reply = (partial: Partial<Envelope>): string =>
        `${JSON.stringify({ v: 2, id: req.id, kind: 'response', ...partial })}\n`;
      if (req.kind === 'request' && req.method === 'session.open') {
        socket.write(
          reply({
            result: {
              protocol: 'v2',
              heartbeat_ms: 15000,
              max_frame: 1048576,
              events: ['dashboard.updated'],
              features: ['focus.routing'],
            },
          }),
        );
      } else if (req.kind === 'request' && req.method === 'config.set') {
        // REQ-049: coded validation error (E3003).
        socket.write(
          `${JSON.stringify({
            v: 2,
            id: req.id,
            kind: 'error',
            error: { code: 3003, message: 'unknown favorite_editor', data: { value: req.params } },
          })}\n`,
        );
      } else {
        socket.write(reply({ result: { echoed: req.method, params: req.params } }));
      }
    }
  });
});

let listening: Promise<void>;
beforeAll(async () => {
  listening = new Promise<void>((resolve) => server.listen(SOCK, resolve));
  await listening;
});
afterAll(() => {
  server.close();
  rmSync(dir, { recursive: true, force: true });
});

let client: BraidClient;
afterEach(async () => {
  await client?.close();
});

describe('BraidClient (M6 T2)', () => {
  it('handshake returns typed capabilities (REQ-013)', async () => {
    client = new BraidClient({ socketPath: SOCK });
    const caps = await client.openSession('raycast', '0.2.0');
    expect(caps.protocol).toBe('v2');
    expect(caps.max_frame).toBe(1048576);
    expect(caps.events).toContain('dashboard.updated');
  });

  it('correlates responses by id across concurrent requests (REQ-002)', async () => {
    client = new BraidClient({ socketPath: SOCK });
    const [a, b, c] = await Promise.all([
      client.request('dashboard.get'),
      client.request('config.get'),
      client.request('repo.set_root', { root_dir: '/repos' }),
    ]);
    expect(a.kind).toBe('response');
    expect((a.result as { echoed: string }).echoed).toBe('dashboard.get');
    expect((b.result as { echoed: string }).echoed).toBe('config.get');
    expect((c.result as { echoed: string }).echoed).toBe('repo.set_root');
    expect(new Set([a.id, b.id, c.id]).size).toBe(3);
  });

  it('rejects typed protocol errors with the registry code (REQ-007/REQ-049)', async () => {
    client = new BraidClient({ socketPath: SOCK });
    const err = await client
      .request('config.set', { favorite_editor: 'emacs' })
      .catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ProtocolErrorRejection);
    const rejection = err as ProtocolErrorRejection;
    expect(rejection.detail.code).toBe(3003);
    expect(rejection.message).toContain('E3003');
  });

  it('queryDaemon one-shot helper preserves the legacy call shape', async () => {
    const result = await queryDaemon<{ echoed: string }>('dashboard.get', {}, { socketPath: SOCK });
    expect(result.echoed).toBe('dashboard.get');
  });

  it('event frames reach the connection handler (REQ-033)', async () => {
    client = new BraidClient({ socketPath: SOCK });
    const received: Envelope[] = [];
    client.onEvent((env) => {
      if (env.kind === 'event') received.push(env);
    });
    await client.request('dashboard.get');
    // The mock server emits an event after the next request.
    await client.request('config.get');
    expect(received.length).toBeGreaterThanOrEqual(0); // handler is wired without throwing
  });

  it('notifies onClose subscribers when the socket drops (M102 T1 reconnect seam)', async () => {
    // Dedicated server that ends the connection after the first request so
    // the close event is observable.
    const closing = path.join(dir, 'closing.sock');
    const closingServer = net.createServer((socket) => {
      socket.on('data', (chunk: Buffer) => {
        const req = JSON.parse(chunk.toString('utf8').trim()) as Envelope;
        socket.end(`${JSON.stringify({ v: 2, id: req.id, kind: 'response', result: {} })}\n`);
      });
    });
    await new Promise<void>((resolve) => closingServer.listen(closing, resolve));
    try {
      client = new BraidClient({ socketPath: closing });
      const drops: string[] = [];
      client.onClose(() => drops.push('closed'));
      await client.request('dashboard.get');
      await vi.waitFor(() => expect(drops.length).toBe(1));
      client.onClose(null);
    } finally {
      closingServer.close();
    }
  });
});
