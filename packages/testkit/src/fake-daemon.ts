/**
 * The protocol-v2 fake daemon (M24 charter — deterministic test
 * infrastructure; M102 T1/T2 consumer): a real UDS server speaking the
 * envelope protocol so the Raycast live controller, optimistic actions and
 * the `examples/` demo run without a live daemon and without macOS.
 *
 * Handled catalogue methods: `session.open`, `dashboard.subscribe`,
 * `dashboard.unsubscribe`, `dashboard.get`, `repo.mute`, `tab.focus`,
 * `repo.open`, `config.set`. Unknown v2 requests answer `{ok: true}`; a
 * scripted failure (see {@linkcode FakeBraidDaemon.failNextRequest}) is
 * served before the default handler.
 */
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import net from "node:net";
import type { DashboardUpdatedEvent, Envelope } from "@context-braid/client";

export interface RecordedRequest {
  method: string;
  params: unknown;
}

interface ScriptedFailure {
  method: string;
  code: number;
  message: string;
  remaining: number;
}

export class FakeBraidDaemon {
  private server: net.Server | null = null;
  private readonly connections = new Set<net.Socket>();
  private snapshot: { projects: unknown[] } = { projects: [] };
  private seq = 0;
  private readonly requestLog: RecordedRequest[] = [];
  private readonly scripted: ScriptedFailure[] = [];
  private dir: string | null = null;
  private socketPath: string | null = null;

  /**
   * Starts listening on a private 0700 temp socket and returns its path.
   * The socket path is stable across stop/start cycles so reconnect tests
   * can restart the daemon in place (the temp dir is intentionally kept).
   */
  async start(): Promise<string> {
    if (this.server) return this.socketPath as string;
    if (!this.dir || !this.socketPath) {
      this.dir = fs.mkdtempSync(path.join(os.tmpdir(), "braid-fake-daemon-"));
      fs.chmodSync(this.dir, 0o700);
      this.socketPath = path.join(this.dir, "braid.sock");
    }
    const server = net.createServer((socket) => this.onConnection(socket));
    this.server = server;
    await new Promise<void>((resolve) => server.listen(this.socketPath, resolve));
    return this.socketPath;
  }

  /** Closes every connection and the socket; the path survives for restarts. */
  async stop(): Promise<void> {
    const server = this.server;
    if (!server) return;
    this.server = null;
    for (const socket of this.connections) {
      socket.end();
      socket.destroy();
    }
    this.connections.clear();
    await new Promise<void>((resolve) => server.close(() => resolve()));
    if (this.socketPath) {
      fs.rmSync(this.socketPath, { force: true });
    }
  }

  /** Replaces the snapshot served by `dashboard.subscribe` / `dashboard.get`. */
  setSnapshot(projects: unknown[]): void {
    this.snapshot = { projects };
  }

  /** Broadcasts one `dashboard.updated` event to every connected client. */
  pushUpdated(event: DashboardUpdatedEvent): void {
    const env: Envelope = {
      v: 2,
      id: `e${event.seq}`,
      kind: "event",
      event: "dashboard.updated",
      data: event,
    };
    const line = `${JSON.stringify(env)}\n`;
    for (const socket of this.connections) {
      socket.write(line);
    }
  }

  /** Every request seen since start (for the A1 no-polling assertion). */
  getRequests(): RecordedRequest[] {
    return [...this.requestLog];
  }

  /** convenience alias matching the test/readme vocabulary. */
  get requests(): RecordedRequest[] {
    return this.getRequests();
  }

  /** Scripts a coded error envelope for the next `method` request. */
  failNextRequest(method: string, code: number, message: string): void {
    this.scripted.push({ method, code, message, remaining: 1 });
  }

  private onConnection(socket: net.Socket): void {
    this.connections.add(socket);
    let buffer = "";
    socket.on("data", (chunk: Buffer) => {
      buffer += chunk.toString("utf8");
      for (;;) {
        const nl = buffer.indexOf("\n");
        if (nl === -1) return;
        const line = buffer.slice(0, nl).trim();
        buffer = buffer.slice(nl + 1);
        if (!line) continue;
        let req: Envelope;
        try {
          req = JSON.parse(line) as Envelope;
        } catch {
          continue;
        }
        if (req.kind !== "request") continue;
        this.handle(req, socket);
      }
    });
    socket.on("close", () => this.connections.delete(socket));
    socket.on("error", () => this.connections.delete(socket));
  }

  private reply(socket: net.Socket, req: Envelope, partial: Partial<Envelope>): void {
    socket.write(`${JSON.stringify({ v: 2, id: req.id, kind: "response", ...partial })}\n`);
  }

  private handle(req: Envelope, socket: net.Socket): void {
    const method = req.method ?? "";
    this.requestLog.push({ method, params: req.params });

    const scripted = this.scripted.find((s) => s.method === method && s.remaining > 0);
    if (scripted) {
      scripted.remaining -= 1;
      this.reply(socket, req, {
        kind: "error",
        error: { code: scripted.code, message: scripted.message },
      });
      return;
    }

    switch (method) {
      case "session.open":
        this.reply(socket, req, {
          result: {
            protocol: "v2",
            heartbeat_ms: 15000,
            max_frame: 1048576,
            events: ["dashboard.updated"],
            features: [],
          },
        });
        return;
      case "dashboard.subscribe": {
        const includeSnapshot = Boolean(
          (req.params as { include_snapshot?: boolean } | undefined)?.include_snapshot,
        );
        this.seq = 0;
        this.reply(socket, req, {
          result: {
            subscription_id: "sub-fake-1",
            ...(includeSnapshot ? { snapshot: this.snapshot } : {}),
          },
        });
        return;
      }
      case "dashboard.unsubscribe":
        this.reply(socket, req, { result: { unsubscribed: true } });
        return;
      case "dashboard.get":
        this.reply(socket, req, { result: this.snapshot });
        return;
      case "repo.mute": {
        const params = req.params as { duration_ms?: number } | undefined;
        this.reply(socket, req, {
          result: { muted_until_ms: Date.now() + (params?.duration_ms ?? 0) },
        });
        return;
      }
      case "tab.focus":
        this.reply(socket, req, { result: { focused: true } });
        return;
      case "repo.open":
        this.reply(socket, req, { result: { opened: true } });
        return;
      case "config.set":
        this.reply(socket, req, { result: { changed: ["favorite_editor"] } });
        return;
      default:
        this.reply(socket, req, { result: { ok: true } });
    }
  }
}
