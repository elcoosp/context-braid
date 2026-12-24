import { describe, expect, it } from "vitest";
import type { Envelope } from "@context-braid/client";
import { BraidClient } from "@context-braid/client";
import type { InboxListResult } from "./inboxDaemon";
import { inboxAck, inboxList, inboxSnooze } from "./inboxDaemon";

/**
 * M116 T2 (`docs/milestones/M116.md`): the Raycast inbox speaks the
 * daemon's `inbox.*` catalogue — the list read carries the shared order
 * and the badge counts, and the triage actions post the E ack and the S
 * snooze to the daemon (the queue is the daemon's persisted state, not a
 * client-side derivation).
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

const calls: { method: string; params?: unknown }[] = [];

const client = {
  openSession: async () => undefined,
  close: async () => undefined,
  request: async (method: string, params?: unknown) => {
    calls.push({ method, params });
    if (method === "inbox.list") {
      return {
        v: 2,
        id: "r",
        kind: "response",
        result: LIST,
      } satisfies Partial<Envelope> as Envelope;
    }
    if (method === "inbox.ack") {
      expect(params).toEqual({ id: ITEM_A.id });
      return {
        v: 2,
        id: "r",
        kind: "response",
        result: { resolved: true },
      } satisfies Partial<Envelope> as Envelope;
    }
    expect(method).toBe("inbox.snooze");
    expect(params).toEqual({ id: ITEM_A.id, preset: "ten_minutes" });
    return {
      v: 2,
      id: "r",
      kind: "response",
      result: { snoozed_until_ms: 600_000 },
    } satisfies Partial<Envelope> as Envelope;
  },
} as unknown as BraidClient;

const base: import("./inboxDaemon").InboxRequestOptions = {
  socketPath: "/tmp/unused.sock",
};

describe("the daemon-backed attention inbox", () => {
  it("inbox.list reads the queue and its badge counts", async () => {
    const result = await inboxList(base);
    expect(result.counts.new).toBe(1);
    expect(result.items[0].state).toBe("new");
    expect(result.items[0].id).toBe(ITEM_A.id);
  });

  it("the E action posts the durable ack to the daemon", async () => {
    const result = await inboxAck(ITEM_A.id, base);
    expect(result.resolved).toBe(true);
  });

  it("the S action posts the preset snooze to the daemon", async () => {
    const result = await inboxSnooze(ITEM_A.id, "ten_minutes", base);
    expect(result.snoozed_until_ms).toBe(600_000);
  });
});
