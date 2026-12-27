/**
 * The protocol-v2 fake daemon (M24 charter — deterministic test
 * infrastructure; M102 T1/T2 consumer): a real UDS server speaking the
 * envelope protocol so the Raycast live controller, optimistic actions and
 * the `examples/` demo run without a live daemon and without macOS.
 *
 * Handled catalogue methods: `session.open`, `dashboard.subscribe`,
 * `dashboard.unsubscribe`, `dashboard.get`, `repo.mute`, `tab.focus`,
 * `repo.open`, `config.set`, `config.get`, `repo.list`, `repo.add`,
 * `repo.set_root`, `session.list`, `learning.correct`, `learning.unpin`,
 * `learning.list`, `pack.build` (the M200 AI-tool suites consume these; the
 * learning store keeps its corrections for the fake's lifetime so the
 * M105 A2 "corrections persist" test reads them back over a fresh
 * connection). Unknown v2 requests answer `{ok: true}`; a scripted
 * failure (see {@linkcode FakeBraidDaemon.failNextRequest}) is served
 * before the default handler.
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

/** The `pack.build` result shape the M200 tool suites fixture (`v2_pack.rs`). */
export interface FakePackResult {
  content: string;
  sha256: string;
  file_count: number;
  excluded_count: number;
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
  private repos: unknown[] = [];
  private rootDir: string | null = null;
  private sessions: unknown[] = [];
  /** The M200 `pack.build` fixtures: repo path → the result the daemon serves. */
  private readonly packs = new Map<string, FakePackResult>();
  private config: Record<string, unknown> = {
    auto_download_zip: false,
    favorite_editor: "zed",
    notify_when_focused: false,
    min_working_ms: 30_000,
    editors: [],
  };
  /** The M105 A2 store: corrections survive across client connections. */
  private readonly corrections = new Map<
    string,
    { action: unknown; key: { platform: string; conversation_id: string }; updated_ms: number }
  >();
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

  /** Replaces the repository catalogue served by `repo.list`. */
  setRepos(repos: unknown[]): void {
    this.repos = repos;
  }

  /** Replaces the session summaries served by `session.list`. */
  setSessions(sessions: unknown[]): void {
    this.sessions = sessions;
  }

  /** Mounts the `pack.build` result served for one repository path (M200). */
  setPack(repoPath: string, result: FakePackResult): void {
    this.packs.set(repoPath, result);
  }

  /** Merges into the config served by `config.get` / patched by `config.set`. */
  setConfig(patch: Record<string, unknown>): void {
    this.config = { ...this.config, ...patch };
  }

  /** The root dir recorded via `repo.set_root` (M103 wizard assertion). */
  getRootDir(): string | null {
    return this.rootDir;
  }

  /** The corrections recorded via `learning.correct` (M105 A2 readback). */
  getCorrections(): { action: unknown; key: { platform: string; conversation_id: string }; updated_ms: number }[] {
    return [...this.corrections.values()].sort((a, b) => a.updated_ms - b.updated_ms);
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
      case "config.set": {
        const params = (req.params ?? {}) as Record<string, unknown>;
        const changed = Object.keys(params).filter((key) => key in this.config);
        this.config = { ...this.config, ...params };
        this.reply(socket, req, { result: { changed } });
        return;
      }
      case "config.get":
        this.reply(socket, req, { result: this.config });
        return;
      case "repo.list":
        this.reply(socket, req, { result: { repos: this.repos } });
        return;
      case "repo.add": {
        const params = (req.params ?? {}) as { path?: string };
        const path = params.path ?? "";
        const name = path.split("/").filter(Boolean).pop() ?? "repo";
        const entry = { name, path, pinned: true };
        this.repos = [...this.repos, entry];
        this.reply(socket, req, { result: entry });
        return;
      }
      case "repo.set_root": {
        const params = (req.params ?? {}) as { root_dir?: string };
        this.rootDir = params.root_dir ?? null;
        this.reply(socket, req, { result: { ok: true } });
        return;
      }
      case "session.list":
        this.reply(socket, req, { result: { sessions: this.sessions } });
        return;
      case "pack.build": {
        // The real daemon serves the M145 builder through the read scope
        // (`repo_path` is any path `gix::discover` accepts); the fake
        // serves the mounted fixture or the honest unknown-repo error.
        const params = (req.params ?? {}) as { repo_path?: string };
        const pack = this.packs.get(params.repo_path ?? "");
        if (!pack) {
          this.reply(socket, req, {
            kind: "error",
            error: { code: 3003, message: `no repository at ${params.repo_path ?? ""}` },
          });
          return;
        }
        this.reply(socket, req, { result: pack });
        return;
      }
      case "learning.correct": {
        const params = (req.params ?? {}) as {
          platform?: string;
          conversation_id?: string;
          action?: unknown;
        };
        const platform = params.platform ?? "";
        const conversationId = params.conversation_id ?? "";
        const key = `${platform}|${conversationId}`;
        this.corrections.set(key, {
          action: params.action,
          key: { platform, conversation_id: conversationId },
          updated_ms: Date.now(),
        });
        this.reply(socket, req, { result: { applied: true, learned_aliases: 0 } });
        return;
      }
      case "learning.unpin": {
        const params = (req.params ?? {}) as { platform?: string; conversation_id?: string };
        const removed = this.corrections.delete(`${params.platform ?? ""}|${params.conversation_id ?? ""}`);
        this.reply(socket, req, { result: { removed } });
        return;
      }
      case "learning.list":
        this.reply(socket, req, {
          result: {
            corrections: this.getCorrections().map((c) => ({ ...c })),
            aliases: [],
          },
        });
        return;
      default:
        this.reply(socket, req, { result: { ok: true } });
    }
  }
}
