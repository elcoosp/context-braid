import { describe, expect, it, vi } from "vitest";
import type { Envelope } from "@context-braid/client";
import { queueDecide, queueList, queueView } from "./reviewQueue";

/**
 * M159 slice 2 — the review-queue transport (`docs/milestones/M159.md`
 * slice 1's daemon seam: `queue.list` / `queue.view` / `queue.decide`).
 * The transport is mocked at the `BraidClient` seam (the M24
 * deterministic-test rule, the `lib/inboxDaemon.test.ts` convention): the
 * fake answers the three catalogue methods and records the calls; no
 * fixture ever touches a socket. The real daemon leg is pinned by the
 * slice-1 Rust wire tests over a live Unix socket.
 */

const ITEM = {
  artifact_id: "art-0123456789abcdef-build-zip",
  name: "demo--build.zip",
  kind: "archive" as const,
  state: "inspected" as const,
  repo: "/work/demo",
  branch: null,
  review_status: null,
  safety_verdict: "clean" as const,
  created_at_ms: 1_760_000_000_000,
  focused: true,
  ci: "failing" as const,
};

const LIST = {
  items: [ITEM],
  counts: { queued: 1, focused: 1, failing: 1 },
};

const VIEW = {
  item: ITEM,
  artifact: null,
  review: null,
  diff: {
    stats: { files_changed: 2, additions: 10, deletions: 3 },
    from_tree: "a",
    to_tree: "b",
  },
  timebox_budget_ms: 600_000,
};

const { calls, script } = vi.hoisted(() => ({
  calls: [] as { method: string; params?: unknown }[],
  script: { error: null as { code: number; message: string } | null },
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
        if (script.error !== null) {
          const error = script.error;
          script.error = null;
          return {
            v: 2,
            id: "r",
            kind: "response",
            error,
          } as unknown as Envelope;
        }
        if (method === "queue.list") return envelope(LIST);
        if (method === "queue.view") return envelope(VIEW);
        if (method === "queue.decide") {
          return envelope({
            results: [
              {
                id: (params as { ids: string[] }).ids[0],
                decision: (params as { decision: string }).decision,
                accepted: true,
                detail: "discarded",
              },
            ],
          });
        }
        return envelope({});
      }
    },
    defaultSocketPath: () => "/tmp/unused.sock",
  };
});

describe("M159 slice 2 — the queue transport posts the real catalogue", () => {
  it("queue.list reads the derived triage queue", async () => {
    const page = await queueList();
    expect(calls.at(-1)).toEqual({ method: "queue.list", params: {} });
    expect(page.counts).toEqual({ queued: 1, focused: 1, failing: 1 });
    expect(page.items[0].artifact_id).toBe("art-0123456789abcdef-build-zip");
  });

  it("queue.view loads the T2 review payload for one id", async () => {
    const view = await queueView(ITEM.artifact_id);
    expect(calls.at(-1)).toEqual({
      method: "queue.view",
      params: { id: ITEM.artifact_id },
    });
    expect(view.timebox_budget_ms).toBe(600_000);
    expect(view.diff?.stats.files_changed).toBe(2);
  });

  it("queue.decide posts the decision with the confirmed flags", async () => {
    const result = await queueDecide({
      ids: [ITEM.artifact_id],
      decision: "discard",
      confirm_sensitive: true,
      confirm_pipeline_critical: true,
    });
    expect(calls.at(-1)).toEqual({
      method: "queue.decide",
      params: {
        ids: [ITEM.artifact_id],
        decision: "discard",
        confirm_sensitive: true,
        confirm_pipeline_critical: true,
      },
    });
    expect(result.results[0]).toEqual({
      id: ITEM.artifact_id,
      decision: "discard",
      accepted: true,
      detail: "discarded",
    });
  });

  it("a daemon refusal envelope throws for the coded-failure path", async () => {
    script.error = { code: 4005, message: "the queue refused" };
    await expect(
      queueDecide({
        ids: [ITEM.artifact_id],
        decision: "apply",
        confirm_sensitive: true,
        confirm_pipeline_critical: true,
      }),
    ).rejects.toThrow("daemon rejected queue.decide");
    expect(calls.at(-1)?.method).toBe("queue.decide");
  });
});
