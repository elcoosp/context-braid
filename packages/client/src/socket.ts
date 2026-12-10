/**
 * Typed socket client for the protocol v2 line-delimited JSON transport
 * (ADR 0003). Pure Node (no @raycast/api) so Raycast, extension tooling and
 * CLI tests all consume the same client (M6 T2).
 *
 * REQ-002 correlation, REQ-011 error reply handling, REQ-020 one response per
 * request. Unknown fields are tolerated (REQ-008) — the validators strip
 * them; unknown *methods* are rejected by the daemon with `E3002` (REQ-010).
 */
import net from "node:net";
import os from "node:os";
import path from "node:path";
import type { Envelope, ClientRole, ProtocolError, SessionCapabilities } from "./types";
import { envelopeSchema } from "./validators";

/** The daemon socket default (M0 H-003 run dir); mirrors the daemon override. */
export function defaultSocketPath(env: NodeJS.ProcessEnv = process.env): string {
  const runDir = env.CONTEXT_BRAID_RUN_DIR?.trim();
  if (runDir) return path.join(runDir, "braid.sock");
  return path.join(os.homedir(), "Library", "Application Support", "ContextBraid", "run", "braid.sock");
}

export class ProtocolErrorRejection extends Error {
  readonly detail: ProtocolError;
  constructor(detail: ProtocolError) {
    super(`E${detail.code}: ${detail.message}`);
    this.name = "ProtocolErrorRejection";
    this.detail = detail;
  }
}

export interface ClientOptions {
  socketPath?: string;
  /** Per-request timeout ms (default 5000). */
  timeoutMs?: number;
}

interface PendingRequest {
  resolve: (value: Envelope) => void;
  reject: (err: Error) => void;
  timer: NodeJS.Timeout;
}

/** A request/response UDS client speaking protocol v2 envelopes. */
export class BraidClient {
  private socketPath: string;
  private timeoutMs: number;
  private socket: net.Socket | null = null;
  private buffer = "";
  private nextId = 0;
  private pending = new Map<string, PendingRequest>();
  private lineHandler: ((env: Envelope) => void) | null = null;
  private closeHandler: (() => void) | null = null;
  private closePromise: Promise<void> | null = null;

  constructor(options: ClientOptions = {}) {
    this.socketPath = options.socketPath ?? defaultSocketPath();
    this.timeoutMs = options.timeoutMs ?? 5000;
  }

  /** Connects (lazily) and returns when the socket is writable. */
  private async connect(): Promise<net.Socket> {
    if (this.socket) return this.socket;
    const socket = net.createConnection({ path: this.socketPath });
    await new Promise<void>((resolve, reject) => {
      socket.once("connect", resolve);
      socket.once("error", reject);
    });
    socket.setEncoding("utf8");
    socket.on("data", (chunk: string) => this.onData(chunk));
    socket.on("error", (err) => {
      for (const p of this.pending.values()) {
        clearTimeout(p.timer);
        p.reject(err);
      }
      this.pending.clear();
    });
    socket.on("close", () => {
      this.socket = null;
      // M102 T1: the reconnecting callers need the loss signal — the socket
      // knows when the daemon is gone, so it is the honest source for it.
      this.closeHandler?.();
    });
    this.socket = socket;
    return socket;
  }

  private onData(chunk: string): void {
    this.buffer += chunk;
    for (;;) {
      const nl = this.buffer.indexOf("\n");
      if (nl === -1) return;
      const line = this.buffer.slice(0, nl).trim();
      this.buffer = this.buffer.slice(nl + 1);
      if (!line) continue;
      let parsed: unknown;
      try {
        parsed = JSON.parse(line);
      } catch {
        continue; // REQ-011: daemon answers its own errors; ignore stray noise
      }
      const checked = envelopeSchema.safeParse(parsed);
      if (!checked.success) continue;
      const env = checked.data as Envelope;
      if (env.kind === "response" || env.kind === "error") {
        const pending = this.pending.get(env.id);
        if (pending) {
          this.pending.delete(env.id);
          clearTimeout(pending.timer);
          if (env.kind === "error" && env.error) {
            pending.reject(new ProtocolErrorRejection(env.error));
          } else {
            pending.resolve(env);
          }
        }
      }
      this.lineHandler?.(env);
    }
  }

  /** Sends one request and resolves with the matching response (REQ-020). */
  async request(method: string, params?: Record<string, unknown>): Promise<Envelope> {
    const socket = await this.connect();
    const id = `c${this.nextId++}`;
    const envelope: Envelope = {
      v: 2,
      id,
      kind: "request",
      method,
      params: params ?? {},
    };
    const line = `${JSON.stringify(envelope)}\n`;
    const promise = new Promise<Envelope>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`request ${method} timed out after ${this.timeoutMs}ms`));
      }, this.timeoutMs);
      this.pending.set(id, { resolve, reject, timer });
    });
    socket.write(line);
    return promise;
  }

  /** Subscribes (or clears, with `null`) the connection-wide event handler (REQ-033 per-connection). */
  onEvent(handler: ((env: Envelope) => void) | null): void {
    this.lineHandler = handler;
  }

  /**
   * Subscribes (or clears, with `null`) the connection-loss handler
   * (M102 T1): invoked once per socket close, after pending requests have
   * been rejected. The reconnect policy lives in the caller.
   */
  onClose(handler: (() => void) | null): void {
    this.closeHandler = handler;
  }

  /** Handshake (REQ-013): returns the negotiated capabilities. */
  async openSession(role: ClientRole, clientVersion?: string): Promise<SessionCapabilities> {
    const res = await this.request("session.open", { role, client_version: clientVersion, accept: ["v2"] });
    return res.result as SessionCapabilities;
  }

  /** Graceful close; rejects in-flight requests. */
  async close(): Promise<void> {
    if (!this.socket) return;
    const socket = this.socket;
    this.closePromise ??= new Promise<void>((resolve) => {
      socket.end(() => resolve());
    });
    await this.closePromise;
    this.socket = null;
  }
}

/** One-shot request helper (the old queryDaemon shape, typed). */
export async function queryDaemon<T>(method: string, params?: Record<string, unknown>, options: ClientOptions = {}): Promise<T> {
  const client = new BraidClient(options);
  try {
    const res = await client.request(method, params);
    if (res.kind === "error" && res.error) {
      throw new ProtocolErrorRejection(res.error);
    }
    return res.result as T;
  } finally {
    await client.close();
  }
}

export { envelopeSchema };
export type { Envelope };
