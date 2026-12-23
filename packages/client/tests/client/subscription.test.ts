/**
 * M8 T3 tests: the dashboard subscription feed — snapshot ingest, keyed patch
 * application, seq-gap resync (M8 A2 / REQ-032), unsubscribe lifecycle and
 * the async-iterator API.
 */
import { describe, expect, it } from "vitest";
import type { Envelope, ProjectWorkspace } from "../../src/types";
import { DashboardFeed, applyPatches } from "../../src/subscription";

function project(name: string, dirty = 0): ProjectWorkspace {
  return {
    repo_name: name,
    repo_path: `/tmp/${name}`,
    git_branch: "main",
    dirty_files: dirty,
    favorite_editor: "zed",
    last_commit_sha: "",
    last_commit_msg: "",
    last_commit_ts: 0,
    commit_sparkline: [1],
    sparkline_png_path: "",
    sparkline_png_path_dark: "",
    repo_url: "",
    recent_prs: [],
    main_ci_status: "",
    tabs: [],
    has_alert: false,
    muted_until_ms: 0,
  };
}

/** Minimal BraidClient stand-in: captures requests, replays events. */
class FakeClient {
  handler: ((env: Envelope) => void) | null = null;
  requests: Array<{ method: string; params?: Record<string, unknown> }> = [];
  dashboard: ProjectWorkspace[] = [];

  onEvent(handler: ((env: Envelope) => void) | null): void {
    this.handler = handler;
  }

  async request(method: string, params?: Record<string, unknown>): Promise<Envelope> {
    this.requests.push({ method, params });
    if (method === "dashboard.subscribe") {
      return {
        v: 2,
        id: "r1",
        kind: "response",
        result: {
          subscription_id: "d1",
          snapshot: { projects: this.dashboard },
        },
      };
    }
    if (method === "dashboard.get") {
      return { v: 2, id: "r2", kind: "response", result: { projects: this.dashboard } };
    }
    return { v: 2, id: "r3", kind: "response", result: null };
  }

  emit(data: unknown): void {
    this.handler?.({
      v: 2,
      id: `e${Math.random()}`,
      kind: "event",
      event: "dashboard.updated",
      ts: 1,
      data,
    });
  }
}

describe("applyPatches (M8 T1 keyed patches)", () => {
  it("upserts add and replace by repo_name, removes drop", () => {
    const base = [project("alpha"), project("beta")];
    const changed = project("alpha", 5);
    const next = applyPatches(base, [
      { op: "upsert", repo_name: "alpha", project: changed },
      { op: "remove", repo_name: "beta" },
      { op: "upsert", repo_name: "gamma", project: project("gamma") },
    ]);
    expect(next.map((p) => p.repo_name).sort()).toEqual(["alpha", "gamma"]);
    expect(next.find((p) => p.repo_name === "alpha")?.dirty_files).toBe(5);
  });
});

describe("DashboardFeed", () => {
  it("ingests the REQ-037 snapshot and applies seq deltas", async () => {
    const client = new FakeClient();
    client.dashboard = [project("alpha")];
    const feed = new DashboardFeed(client as unknown as import("../../src/socket").BraidClient);
    await feed.start(true);

    expect(client.requests[0]?.method).toBe("dashboard.subscribe");
    expect(feed.getSnapshot().projects.map((p) => p.repo_name)).toEqual(["alpha"]);

    client.emit({ seq: 1, recovery: false, patches: [
      { op: "upsert", repo_name: "beta", project: project("beta", 2) },
    ] });
    client.emit({ seq: 2, recovery: false, patches: [{ op: "remove", repo_name: "alpha" }] });

    const snapshot = feed.getSnapshot();
    expect(snapshot.seq).toBe(2);
    expect(snapshot.recovering).toBe(false);
    expect(snapshot.projects.map((p) => p.repo_name)).toEqual(["beta"]);
  });

  it("resyncs from a snapshot on a seq gap (M8 A2 / REQ-032)", async () => {
    const client = new FakeClient();
    client.dashboard = [project("fresh")];
    const feed = new DashboardFeed(client as unknown as import("../../src/socket").BraidClient);
    await feed.start(true);

    // Event seq 2 arrives while the feed is at 0: a gap → resync via
    // dashboard.get instead of applying patches onto a hole.
    client.emit({ seq: 2, recovery: false, patches: [
      { op: "upsert", repo_name: "ghost", project: project("ghost") },
    ] });

    await Promise.resolve();
    await Promise.resolve();
    const snapshot = feed.getSnapshot();
    expect(snapshot.recovering).toBe(true);
    expect(snapshot.projects.map((p) => p.repo_name)).toEqual(["fresh"]);
    expect(
      client.requests.some((r) => r.method === "dashboard.get"),
      "resync must fetch a fresh snapshot",
    ).toBe(true);
  });

  it("a recovery event replaces the state with the full snapshot", async () => {
    const client = new FakeClient();
    client.dashboard = [project("alpha")];
    const feed = new DashboardFeed(client as unknown as import("../../src/socket").BraidClient);
    await feed.start(true);

    client.emit({
      seq: 1,
      recovery: true,
      full: { projects: [project("resynced", 9)] },
      patches: [],
    });
    const snapshot = feed.getSnapshot();
    expect(snapshot.recovering).toBe(true);
    expect(snapshot.projects[0]?.repo_name).toBe("resynced");
    expect(snapshot.projects[0]?.dirty_files).toBe(9);
  });

  it("stop() unsubscribes and detaches the handler", async () => {
    const client = new FakeClient();
    const feed = new DashboardFeed(client as unknown as import("../../src/socket").BraidClient);
    await feed.start(false);
    expect(client.handler).not.toBeNull();

    await feed.stop();
    expect(
      client.requests.some((r) => r.method === "dashboard.unsubscribe"),
      "REQ-030 unsubscribe sent",
    ).toBe(true);
    expect(client.handler).toBeNull();

    // Events after stop no longer mutate the state.
    client.emit({ seq: 1, recovery: false, patches: [] });
    expect(feed.getSnapshot().seq).toBe(0);
  });

  it("events() yields deltas as an async iterator until stopped", async () => {
    const client = new FakeClient();
    const feed = new DashboardFeed(client as unknown as import("../../src/socket").BraidClient);
    await feed.start(false);

    const iterator = feed.events();
    client.emit({ seq: 1, recovery: false, patches: [] });
    const first = await iterator.next();
    expect(first.done).toBe(false);
    expect(first.value?.seq).toBe(1);

    await feed.stop();
    const done = await iterator.next();
    expect(done.done).toBe(true);
  });
});
