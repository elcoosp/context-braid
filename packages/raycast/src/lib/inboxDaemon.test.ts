import { describe, expect, it, vi } from "vitest";
import type { Envelope } from "@context-braid/client";
import type { InboxListResult } from "./inboxDaemon";
import { inboxAck, inboxList, inboxSnooze } from "./inboxDaemon";

/**
 * M116 T2 (`docs/milestones/M116.md`): the Raycast inbox speaks the
 * daemon's `inbox.*` catalogue — the list read carries the shared order
 * and the badge counts, and the triage actions post the E ack and the S
 * snooze to the daemon (the queue is the daemon's persisted state, not a
 * client-side derivation).
 *
 * The transport is mocked at the `BraidClient` seam (the M24
 * deterministic-test rule): the production module builds its own client
 * from `InboxRequestOptions`, so the fake rides a `vi.mock` factory — the
 * pre-M123 fixture built a fake it never injected and connected to
 * `/tmp/unused.sock` for real, failing wherever that socket does not
 * exist. The fake answers the three catalogue methods and records the
 * calls; no fixture ever touches a socket.
 */

const ITEM_A = {
  id: "session|web:chrome|default|conv-1|1|needs_attention",
  session: "web:chrome|default|conv-1",
  reason: "needs_attention",
  repo: "demo",
  browser: "chrome",
  window_id: 301,
  tab_id: 402,
  title: "review ready",
  since_ms: 1000,
  state: "new" as const,
  snooze_until_ms: 0,
  updated_ms: 1000,
};

const LIST: InboxListResult = {
  items: [ITEM_A],
  counts: { new: 1, seen: 0, snoozed: 0 },
};

const { calls } = vi.hoisted(() => ({
  calls: [] as { method: string; params?: unknown }[],
}));

vi.mock("@context-braid/client", () => {
  const envelope = (result: unknown) =>
    ({ v: 2, id: "r", kind: "response", result }) as Envelope;
  return {
    BraidClient: class {
      openSession(): Promise<void> {
        return Promise.resolve();
      }
      async close(): Promise<void> {}
      async request(method: string, params?: unknown): Promise<Envelope> {
        calls.push({ method, params });
        if (method === "inbox.list") return envelope(LIST);
        if (method === "inbox.ack") {
          expect(params).toEqual({ id: ITEM_A.id });
          return envelope({ resolved: true });
        }
        expect(method).toBe("inbox.snooze");
        expect(params).toEqual({ id: ITEM_A.id, preset: "ten_minutes" });
        return envelope({ snoozed_until_ms: 600_000 });
      }
    },
  };
});

const base: import("./inboxDaemon").InboxRequestOptions = {
  socketPath: "/tmp/unused.sock",
};

describe("the daemon-backed attention inbox", () => {
  it("inbox.list reads the queue and its badge counts", async () => {
    const result = await inboxList(base);
    expect(result.counts.new).toBe(1);
    expect(result.items[0].state).toBe("new");
    expect(result.items[0].id).toBe(ITEM_A.id);
    expect(calls.some((c) => c.method === "inbox.list")).toBe(true);
  });

  it("the E action posts the durable ack to the daemon", async () => {
    const result = await inboxAck(ITEM_A.id, base);
    expect(result.resolved).toBe(true);
    expect(calls.some((c) => c.method === "inbox.ack")).toBe(true);
  });

  it("the S action posts the preset snooze to the daemon", async () => {
    const result = await inboxSnooze(ITEM_A.id, "ten_minutes", base);
    expect(result.snoozed_until_ms).toBe(600_000);
    expect(calls.some((c) => c.method === "inbox.snooze")).toBe(true);
  });
});
