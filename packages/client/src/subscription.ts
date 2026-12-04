/**
 * Dashboard subscription feed (M8 T3): consumes `dashboard.updated` events
 * from a {@link BraidClient} into a reference-stable dashboard state
 * (INV-04) with seq-gap resync (M8 A2 / REQ-032). Framework-agnostic: the
 * `subscribe`/`getSnapshot` pair plugs into React's `useSyncExternalStore`
 * (see `react.ts`), and `events()` exposes the async-iterator API.
 */
import type { DashboardPatch, DashboardUpdatedEvent, Envelope, ProjectWorkspace } from "./types";
import { BraidClient, ProtocolErrorRejection } from "./socket";
import type { DashboardPayload, DashboardSubscribeResult } from "./types";

/** Reference-stable feed state (INV-04: unchanged state keeps its reference). */
export interface DashboardSnapshotState {
  projects: ProjectWorkspace[];
  /** Seq of the last applied event (0 = initial snapshot only). */
  seq: number;
  /** True after a resync snapshot (M8 A2). */
  recovering: boolean;
}

/** Applies keyed per-project patches (M8 T1) onto a project list. */
export function applyPatches(
  projects: ProjectWorkspace[],
  patches: DashboardPatch[],
): ProjectWorkspace[] {
  const next = projects.filter(
    (p) => !patches.some((patch) => patch.op === "remove" && patch.repo_name === p.repo_name),
  );
  for (const patch of patches) {
    if (patch.op === "upsert" && patch.project) {
      const index = next.findIndex((p) => p.repo_name === patch.repo_name);
      if (index === -1) {
        next.push(patch.project);
      } else {
        next[index] = patch.project;
      }
    }
  }
  return next;
}

type Listener = () => void;

/**
 * One dashboard subscription over one client. The daemon serves a single
 * connection-wide event handler per client (`BraidClient.onEvent`), so one
 * feed owns one client.
 */
export class DashboardFeed {
  private readonly client: BraidClient;
  private subscriptionId: string | null = null;
  private state: DashboardSnapshotState = { projects: [], seq: 0, recovering: false };
  private readonly listeners = new Set<Listener>();
  private readonly eventQueue: DashboardUpdatedEvent[] = [];
  private waiter: ((result: IteratorResult<DashboardUpdatedEvent>) => void) | null = null;
  private handler: ((env: Envelope) => void) | null = null;

  constructor(client: BraidClient) {
    this.client = client;
  }

  /**
   * Subscribes on the daemon (REQ-037) and starts consuming events. With
   * `includeSnapshot` the daemon answers with the inline snapshot.
   */
  async start(includeSnapshot = true): Promise<DashboardSubscribeResult> {
    const res = await this.client.request("dashboard.subscribe", {
      include_snapshot: includeSnapshot,
    });
    if (res.kind === "error" && res.error) {
      throw new ProtocolErrorRejection(res.error);
    }
    const result = res.result as DashboardSubscribeResult;
    this.subscriptionId = result.subscription_id;
    if (result.snapshot) {
      this.state = {
        projects: result.snapshot.projects,
        seq: 0,
        recovering: false,
      };
      this.emit();
    }
    this.handler = (env: Envelope) => this.onEnvelope(env);
    this.client.onEvent(this.handler);
    return result;
  }

  /** Unsubscribes (REQ-030/REQ-038) and releases the event handler. */
  async stop(): Promise<void> {
    const id = this.subscriptionId;
    this.subscriptionId = null;
    this.client.onEvent(null);
    this.handler = null;
    const waiter = this.waiter;
    this.waiter = null;
    waiter?.({ done: true, value: undefined });
    if (id) {
      await this.client.request("dashboard.unsubscribe", { subscription_id: id });
    }
  }

  /**
   * Async-iterator API (M8 T3): yields `dashboard.updated` payloads as they
   * arrive; finishes when the feed is stopped.
   */
  async *events(): AsyncGenerator<DashboardUpdatedEvent, void, unknown> {
    if (!this.handler) {
      await this.start(false);
    }
    for (;;) {
      const queued = this.eventQueue.shift();
      if (queued) {
        yield queued;
        continue;
      }
      if (!this.subscriptionId) {
        return;
      }
      const result = await new Promise<IteratorResult<DashboardUpdatedEvent>>((resolve) => {
        this.waiter = resolve;
      });
      if (result.done) {
        return;
      }
      yield result.value;
    }
  }

  /** External-store plumbing for `useSyncExternalStore` (see react.ts). */
  readonly subscribe = (listener: Listener): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  /** External-store plumbing for `useSyncExternalStore` (see react.ts). */
  readonly getSnapshot = (): DashboardSnapshotState => this.state;

  private emit(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  private onEnvelope(env: Envelope): void {
    if (env.kind !== "event" || env.event !== "dashboard.updated") {
      return;
    }
    const data = env.data as DashboardUpdatedEvent | undefined;
    if (!data || typeof data.seq !== "number") {
      return;
    }
    // M8 A2 / REQ-032: a seq gap means events were lost on the wire — resync
    // from a snapshot instead of applying patches onto a hole.
    if (data.seq !== this.state.seq + 1 && !data.recovery) {
      void this.resync();
      return;
    }
    if (data.full) {
      this.state = {
        projects: data.full.projects,
        seq: data.seq,
        recovering: data.recovery,
      };
    } else {
      this.state = {
        projects: applyPatches(this.state.projects, data.patches),
        seq: data.seq,
        recovering: data.recovery,
      };
    }
    this.emit();
    // Buffer for the async iterator; resolve a pending waiter immediately.
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = null;
      waiter({ done: false, value: data });
    } else {
      this.eventQueue.push(data);
    }
  }

  private async resync(): Promise<void> {
    try {
      const res = await this.client.request("dashboard.get", {});
      if (res.kind === "error" && res.error) {
        throw new ProtocolErrorRejection(res.error);
      }
      const payload = res.result as DashboardPayload;
      this.state = {
        projects: payload.projects,
        seq: this.state.seq,
        recovering: true,
      };
      this.emit();
    } catch {
      // The socket is gone; the next reconnect owns recovery.
    }
  }
}

export type { DashboardPayload, DashboardSubscribeResult, DashboardUpdatedEvent };
