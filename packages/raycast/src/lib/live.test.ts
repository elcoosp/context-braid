import { afterEach, describe, expect, it, vi } from "vitest";
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";
import { makeProject, makeTab } from "../view-model/fixtures";
import { LiveDashboard } from "./live";

/**
 * M102 T1 (`docs/milestones/M102.md`) — the live dashboard controller:
 *
 *   "T1. Use `dashboard.subscribe` through the shared client with
 *    reconnect; apply deltas to local state with memoized derived data."
 *   "A1. Idle Raycast window causes no periodic daemon work; updates
 *    arrive < 100 ms after change."
 *
 * The tests run against the testkit fake daemon (a real UDS server) with an
 * injected backoff timer, so reconnects are deterministic (M24: fakes, not
 * sleeps).
 */
afterEach(() => {
  vi.restoreAllMocks();
});

/** Waits until `probe` returns true, with a hard 1 s deadline. */
async function until(probe: () => boolean): Promise<void> {
  const start = Date.now();
  while (!probe()) {
    if (Date.now() - start > 1000) throw new Error("condition not met in 1s");
    await new Promise((r) => setTimeout(r, 5));
  }
}

describe("M102 T1 — LiveDashboard subscription controller", () => {
  it("opens a session, subscribes and serves the snapshot (push-based)", async () => {
    const daemon = new FakeBraidDaemon();
    const sock = await daemon.start();
    daemon.setSnapshot([
      makeProject({ repo_name: "repo-0", tabs: [makeTab()] }),
    ]);
    const live = new LiveDashboard({ socketPath: sock, clientVersion: "test" });
    try {
      await live.start();
      await until(() => live.getSnapshot().status === "live");
      expect(live.getSnapshot().projects.map((p) => p.repo_name)).toEqual([
        "repo-0",
      ]);

      // A1: updates arrive as pushes — measure the change-to-snapshot delay.
      const started = Date.now();
      daemon.setSnapshot([
        makeProject({ repo_name: "repo-0", tabs: [makeTab()] }),
      ]);
      daemon.pushUpdated({
        seq: 1,
        recovery: false,
        patches: [
          {
            op: "upsert",
            repo_name: "repo-1",
            project: makeProject({ repo_name: "repo-1" }),
          },
        ],
      });
      await until(() => live.getSnapshot().projects.length === 2);
      expect(Date.now() - started).toBeLessThan(100);
    } finally {
      await live.stop();
      await daemon.stop();
    }
  });

  it("sends no periodic daemon work while idle (A1: no polling)", async () => {
    const daemon = new FakeBraidDaemon();
    const sock = await daemon.start();
    daemon.setSnapshot([]);
    const live = new LiveDashboard({ socketPath: sock, clientVersion: "test" });
    try {
      await live.start();
      await until(() => live.getSnapshot().status === "live");
      const afterSetup = daemon.requests.length;
      // The pre-M102 cockpit fired `get_dashboard` every 1.5 s; a live
      // subscription sends nothing until state changes.
      await new Promise((r) => setTimeout(r, 60));
      expect(daemon.requests.length).toBe(afterSetup);
    } finally {
      await live.stop();
      await daemon.stop();
    }
  });

  it("keeps the snapshot reference stable while idle (INV-04)", async () => {
    const daemon = new FakeBraidDaemon();
    const sock = await daemon.start();
    daemon.setSnapshot([makeProject({ repo_name: "repo-0" })]);
    const live = new LiveDashboard({ socketPath: sock, clientVersion: "test" });
    try {
      await live.start();
      await until(() => live.getSnapshot().status === "live");
      const stable = live.getSnapshot();
      await new Promise((r) => setTimeout(r, 30));
      expect(live.getSnapshot()).toBe(stable);
    } finally {
      await live.stop();
      await daemon.stop();
    }
  });

  it("reconnects with capped backoff after the daemon drops (T1)", async () => {
    const daemon = new FakeBraidDaemon();
    const sock = await daemon.start();
    daemon.setSnapshot([makeProject({ repo_name: "repo-0" })]);

    const scheduled: number[] = [];
    const timers: Array<() => void> = [];
    const live = new LiveDashboard({
      socketPath: sock,
      clientVersion: "test",
      reconnectBaseMs: 1000,
      reconnectCapMs: 4000,
      scheduleTimer: (fn, ms) => {
        scheduled.push(ms);
        timers.push(fn);
        return () => undefined;
      },
    });
    try {
      await live.start();
      await until(() => live.getSnapshot().status === "live");

      await daemon.stop();
      await until(() => live.getSnapshot().status === "down");

      // The daemon comes back; the injected backoff fires the retry.
      const sock2 = await daemon.start();
      expect(sock2).toBe(sock);
      expect(scheduled.length).toBe(1);
      expect(scheduled[0]).toBe(1000);
      timers[0]();
      await until(() => live.getSnapshot().status === "live");
      expect(live.getSnapshot().projects.map((p) => p.repo_name)).toEqual([
        "repo-0",
      ]);
    } finally {
      await live.stop();
      await daemon.stop();
    }
  });

  it("maps a seq-gap resync to the honest stale status (INV-15)", async () => {
    const daemon = new FakeBraidDaemon();
    const sock = await daemon.start();
    daemon.setSnapshot([makeProject({ repo_name: "repo-0" })]);
    const live = new LiveDashboard({ socketPath: sock, clientVersion: "test" });
    try {
      await live.start();
      await until(() => live.getSnapshot().status === "live");
      // A gap (seq jumps 0 → 5 without the recovery flag) makes the feed
      // resync from dashboard.get; the state stays honestly stale (INV-15)
      // until the next well-ordered event.
      daemon.pushUpdated({
        seq: 5,
        recovery: false,
        patches: [],
        full: { projects: [makeProject({ repo_name: "repo-0" })] },
      });
      await until(() => live.getSnapshot().status === "stale");
      expect(live.getSnapshot().projects.map((p) => p.repo_name)).toEqual([
        "repo-0",
      ]);
    } finally {
      await live.stop();
      await daemon.stop();
    }
  });
});
