import { describe, expect, it } from "vitest";
import { FakeBraidDaemon } from "./fake-daemon";

/** Minimal dashboard payload row for the fake daemon tests. */
function row(repoName: string): { repo_name: string; tabs: never[] } {
  return { repo_name: repoName, tabs: [] };
}

/**
 * The protocol-v2 fake daemon (M102 T1/T2 test infrastructure): a real UDS
 * server speaking the envelope protocol so the Raycast live controller,
 * optimistic actions and the example run deterministically — no sleeps, no
 * live daemon, no macOS (M24: fakes, not sleeps).
 */
describe("testkit FakeBraidDaemon (M102)", () => {
  it("serves session.open, dashboard.subscribe and a snapshot", async () => {
    const daemon = new FakeBraidDaemon();
    const sock = await daemon.start();
    try {
      const { BraidClient } = await import("@context-braid/client");
      const client = new BraidClient({ socketPath: sock });
      const caps = await client.openSession("raycast", "test");
      expect(caps.protocol).toBe("v2");

      daemon.setSnapshot([row("repo-0") as never]);
      const res = await client.request("dashboard.subscribe", {        include_snapshot: true,
      });
      const result = res.result as {
        subscription_id: string;
        snapshot?: { projects: { repo_name: string }[] };
      };
      expect(result.subscription_id).toBeTruthy();
      expect(result.snapshot?.projects[0]?.repo_name).toBe("repo-0");
      await client.close();
    } finally {
      await daemon.stop();
    }
  });

  it("broadcasts dashboard.updated events to subscribed connections", async () => {
    const daemon = new FakeBraidDaemon();
    const sock = await daemon.start();
    try {
      const { BraidClient } = await import("@context-braid/client");
      const client = new BraidClient({ socketPath: sock });
      await client.openSession("raycast", "test");
      await client.request("dashboard.subscribe", { include_snapshot: false });
      const received: unknown[] = [];
      client.onEvent((env) => {
        if (env.event === "dashboard.updated") received.push(env.data);
      });
      daemon.pushUpdated({ seq: 1, recovery: false, patches: [], full: { projects: [] } });
      await new Promise((r) => setTimeout(r, 20));
      expect(received.length).toBe(1);
      await client.close();
    } finally {
      await daemon.stop();
    }
  });

  it("answers repo.mute and records every request", async () => {
    const daemon = new FakeBraidDaemon();
    const sock = await daemon.start();
    try {
      const { BraidClient } = await import("@context-braid/client");
      const client = new BraidClient({ socketPath: sock });
      await client.openSession("raycast", "test");
      const res = await client.request("repo.mute", {
        repo_name: "repo-0",
        duration_ms: 30 * 60_000,
      });
      const result = res.result as { muted_until_ms: number };
      expect(result.muted_until_ms).toBeGreaterThan(Date.now());
      expect(daemon.requests.some((r) => r.method === "repo.mute")).toBe(true);
      await client.close();
    } finally {
      await daemon.stop();
    }
  });

  it("can script a coded failure for the next request (M102 A2)", async () => {
    const daemon = new FakeBraidDaemon();
    const sock = await daemon.start();
    try {
      const { BraidClient, ProtocolErrorRejection } = await import("@context-braid/client");
      const client = new BraidClient({ socketPath: sock });
      await client.openSession("raycast", "test");
      daemon.failNextRequest("repo.mute", 4000, "handler failed");
      const err = await client
        .request("repo.mute", { repo_name: "repo-0", duration_ms: 1000 })
        .catch((e: unknown) => e);
      expect(err).toBeInstanceOf(ProtocolErrorRejection);
      expect((err as { detail: { code: number } }).detail.code).toBe(4000);
      await client.close();
    } finally {
      await daemon.stop();
    }
  });

  it("stops and restarts on the same path for reconnect tests", async () => {
    const daemon = new FakeBraidDaemon();
    const sock = await daemon.start();
    await daemon.stop();
    const sock2 = await daemon.start();
    expect(sock2).toBe(sock);
    const { BraidClient } = await import("@context-braid/client");
    const client = new BraidClient({ socketPath: sock2 });
    const caps = await client.openSession("raycast", "test");
    expect(caps.protocol).toBe("v2");
    await client.close();
    await daemon.stop();
  });
});
