import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RepoSessionsController, type SessionsSnapshot } from "./repoSessions";
import { makeProject, makeTab } from "../view-model/fixtures";

/**
 * The M104 session-summaries seam (`docs/milestones/M104.md` T1: "detail
 * shows turn timeline, artifact list and context actions"): the cockpit
 * already rides the M102 live subscription, so the M72 `session.list`
 * summaries are fetched over the *same live connection*, triggered by the
 * dashboard's own events (M102 A1: no periodic daemon work — no timer runs
 * while the dashboard is quiet) and debounced deterministically via the
 * injectable scheduler (M24: fakes, not sleeps).
 *
 * Honest degradation (INV-15): when the daemon refuses or lacks
 * `session.list`, the snapshot says `unavailable` and the detail renders
 * the honest marker — it never guesses.
 */
describe("lib/repoSessions (M104 T1)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  function makeProjects(repoNames: string[]) {
    return repoNames.map((repo_name) =>
      makeProject({ repo_name, tabs: [makeTab()] }),
    );
  }

  it("fetches session.list over the live connection once per repo-set change", async () => {
    const request = vi.fn(
      async () =>
        ({
          v: 2,
          id: "r",
          kind: "response",
          result: {
            sessions: [{ id: "web:zai|default|conv-1", repo: "repo-0" }],
          },
        }) as import("@context-braid/client").Envelope,
    );
    const controller = new RepoSessionsController({ request });
    const projects = makeProjects(["repo-0", "repo-1"]);

    controller.sync(projects);
    await vi.advanceTimersByTimeAsync(600);
    expect(request).toHaveBeenCalledTimes(1);
    expect(request).toHaveBeenCalledWith("session.list");

    // Same repo set again: no new daemon work (M102 A1).
    controller.sync(makeProjects(["repo-0", "repo-1"]));
    await vi.advanceTimersByTimeAsync(600);
    expect(request).toHaveBeenCalledTimes(1);
  });

  it("debounces a burst of feed updates into one fetch", async () => {
    const request = vi.fn(
      async () =>
        ({
          v: 2,
          id: "r",
          kind: "response",
          result: { sessions: [] },
        }) as import("@context-braid/client").Envelope,
    );
    const controller = new RepoSessionsController({ request });

    controller.sync(makeProjects(["repo-0"]));
    controller.sync(makeProjects(["repo-0", "repo-1"]));
    controller.sync(makeProjects(["repo-0", "repo-1", "repo-2"]));
    await vi.advanceTimersByTimeAsync(600);
    expect(request).toHaveBeenCalledTimes(1);
  });

  it("exposes a reference-stable ready snapshot (INV-04)", async () => {
    const sessions = [
      {
        id: "web:zai|default|conv-1",
        kind: "web" as const,
        agent_id: "zai",
        conversation_id: "conv-1",
        started_at_ms: 1,
        last_activity_ms: 2,
        status: "live" as const,
        turn_count: 3,
        artifact_count: 1,
        archived: false,
      },
    ];
    const request = vi.fn(
      async () =>
        ({
          v: 2,
          id: "r",
          kind: "response",
          result: { sessions },
        }) as import("@context-braid/client").Envelope,
    );
    const controller = new RepoSessionsController({ request });
    controller.sync(makeProjects(["repo-0"]));
    await vi.advanceTimersByTimeAsync(600);

    const first = controller.getSnapshot();
    expect(first.status).toBe("ready");
    expect(first.sessions).toEqual(sessions);
    expect(controller.getSnapshot()).toBe(first);
    // Further syncs of the same set keep the same snapshot object.
    controller.sync(makeProjects(["repo-0"]));
    await vi.advanceTimersByTimeAsync(600);
    expect(controller.getSnapshot()).toBe(first);
  });

  it("degrades honestly to unavailable when the daemon refuses (INV-15)", async () => {
    const request = vi.fn(async () => {
      throw new Error("daemon rejected session.list");
    });
    const controller = new RepoSessionsController({ request });
    controller.sync(makeProjects(["repo-0"]));
    await vi.advanceTimersByTimeAsync(600);

    const snap = controller.getSnapshot();
    expect(snap.status).toBe("unavailable");
    expect(snap.sessions).toEqual([]);
    // Retrying after a real repo-set change tries again once the min
    // interval elapses (self-healing, never a retry storm).
    controller.sync(makeProjects(["repo-0", "repo-1"]));
    await vi.advanceTimersByTimeAsync(31_000);
    expect(request).toHaveBeenCalledTimes(2);
  });

  it("keeps a stale signature pending until the min interval elapses", async () => {
    const request = vi.fn(
      async () =>
        ({
          v: 2,
          id: "r",
          kind: "response",
          result: { sessions: [] },
        }) as import("@context-braid/client").Envelope,
    );
    const controller = new RepoSessionsController({
      request,
      minIntervalMs: 30_000,
    });

    controller.sync(makeProjects(["repo-0"]));
    await vi.advanceTimersByTimeAsync(600);
    expect(request).toHaveBeenCalledTimes(1);

    // The user adds a repo 1 s later: inside the min interval, so no fetch.
    controller.sync(makeProjects(["repo-0", "repo-1"]));
    await vi.advanceTimersByTimeAsync(700);
    expect(request).toHaveBeenCalledTimes(1);
    expect(controller.getSnapshot().status).toBe("stale");

    // After the interval a new change fires exactly one catch-up fetch.
    controller.sync(makeProjects(["repo-0", "repo-1", "repo-2"]));
    await vi.advanceTimersByTimeAsync(30_000);
    expect(request).toHaveBeenCalledTimes(2);
    expect(controller.getSnapshot().status).toBe("ready");
  });

  it("cancels the pending fetch on stop and reports idle", async () => {
    const request = vi.fn(
      async () =>
        ({
          v: 2,
          id: "r",
          kind: "response",
          result: { sessions: [] },
        }) as import("@context-braid/client").Envelope,
    );
    const controller = new RepoSessionsController({ request });
    controller.sync(makeProjects(["repo-0"]));
    controller.stop();
    await vi.advanceTimersByTimeAsync(600);
    expect(request).not.toHaveBeenCalled();
    expect(controller.getSnapshot().status).toBe("idle");
  });

  it("notifies subscribers only when the snapshot changes", async () => {
    const request = vi.fn(
      async () =>
        ({
          v: 2,
          id: "r",
          kind: "response",
          result: { sessions: [] },
        }) as import("@context-braid/client").Envelope,
    );
    const controller = new RepoSessionsController({ request });
    const seen: SessionsSnapshot[] = [];
    controller.subscribe(() => seen.push(controller.getSnapshot()));

    controller.sync(makeProjects(["repo-0"]));
    await vi.advanceTimersByTimeAsync(600);
    const statuses = seen.map((s) => s.status);
    expect(statuses[0]).toBe("loading");
    expect(statuses.at(-1)).toBe("ready");
  });
});
