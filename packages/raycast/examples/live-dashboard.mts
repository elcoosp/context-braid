/**
 * M101/M102 example — the live Raycast cockpit pipeline without Raycast.
 *
 * Runs the M102 `LiveDashboard` controller against the testkit's fake
 * protocol-v2 daemon (a real UDS server) and walks through the three
 * M102 behaviours: push-based updates (A1: no polling), the optimistic
 * mute overlay with reconciliation (T2) and honest reconnect (T1).
 *
 * Run from the repository root:
 *   node --experimental-strip-types packages/raycast/examples/live-dashboard.mts
 * (or plain `node packages/raycast/examples/live-dashboard.mts` on Node ≥ 22.6
 * where type stripping is enabled by default).
 */
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";
import { LiveDashboard } from "../src/lib/live.ts";
import { toCodedFailure } from "../src/lib/actionErrors.ts";
import { classifyCockpitState } from "../src/view-model/emptyStates.ts";
import { OptimisticOverlay } from "../src/lib/optimistic.ts";

import type { ProjectWorkspace } from "@context-braid/client";

function repo(name: string, status: ProjectWorkspace["tabs"][number]["status"] = "working"): ProjectWorkspace {
  return {
    repo_name: name,
    repo_path: `/Users/alice/Dev/${name}`,
    git_branch: "main",
    dirty_files: 0,
    favorite_editor: "zed",
    last_commit_sha: "abc1234",
    last_commit_msg: "feat: example",
    last_commit_ts: Math.floor(Date.now() / 1000) - 120,
    commit_sparkline: [1, 2, 3],
    sparkline_png_path: "",
    repo_url: "",
    recent_prs: [],
    main_ci_status: "success",
    tabs: [
      {
        browser: "chrome",
        window_id: 1,
        tab_id: 1,
        opener_tab_id: null,
        incognito: false,
        url: "https://chat.z.ai/c/1",
        title: "Fix the login redirect",
        context_snippet: "",
        status,
        is_focused: false,
        window_bounds: null,
        updated_at_ms: Date.now(),
        adapter_health: null,
      },
    ],
    has_alert: false,
  };
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function main(): Promise<void> {
  const daemon = new FakeBraidDaemon();
  const sock = await daemon.start();
  daemon.setSnapshot([repo("context-braid")]);
  console.log(`[example] fake daemon listening at ${sock}`);

  const live = new LiveDashboard({ socketPath: sock, clientVersion: "0.2.0-example" });
  await live.start();
  await sleep(50);
  const snapshot = live.getSnapshot();
  console.log(`[example] status=${snapshot.status} projects=${snapshot.projects.map((p) => p.repo_name).join(", ")}`);
  console.log(`[example] classified=${classifyCockpitState({ status: snapshot.status, projects: snapshot.projects, wasLive: snapshot.wasLive, error: snapshot.error }).kind}`);

  // M102 A1: pushes, not polls — the daemon sent nothing since setup.
  console.log(`[example] daemon requests so far: ${daemon.requests.length} (session.open + dashboard.subscribe only)`);

  // A push arrives: the snapshot updates without any request from us.
  daemon.pushUpdated({
    seq: 1,
    recovery: false,
    patches: [{ op: "upsert", repo_name: "braid-git", project: repo("braid-git") }],
  });
  await sleep(30);
  console.log(`[example] after push: projects=${live.getSnapshot().projects.map((p) => p.repo_name).join(", ")}`);

  // M102 T2: optimistic mute — the overlay shows the new state immediately
  // and reconciles when the daemon's own event lands.
  const overlay = new OptimisticOverlay();
  const now = Date.now();
  overlay.applyMute("context-braid", now + 30 * 60_000, now);
  live.optimisticMute("context-braid", now + 30 * 60_000, now);
  const muted = live.getSnapshot().projects.find((p) => p.repo_name === "context-braid");
  console.log(`[example] optimistic mute visible immediately: ${(muted?.muted_until_ms ?? 0) > now}`);

  // The transport fails: rollback + the M102 A2 coded toast payload.
  daemon.failNextRequest("repo.mute", 4000, "handler failed");
  try {
    await live.requestAction("repo.mute", { repo_name: "context-braid", duration_ms: 30 * 60_000 });
  } catch (err) {
    const failure = toCodedFailure(err);
    live.rollbackOptimistic("context-braid");
    console.log(`[example] coded failure: ${failure.codeId} · ${failure.title}`);
    console.log(`[example] remedy: ${failure.remedy}`);
    console.log(`[example] overlay rolled back: ${live.getSnapshot().projects.find((p) => p.repo_name === "context-braid")?.muted_until_ms ?? 0 <= now}`);
  }

  // M102 T1: honest disconnect + automatic reconnect with backoff.
  await daemon.stop();
  await sleep(30);
  console.log(`[example] after daemon stop: status=${live.getSnapshot().status}`);
  await daemon.start();
  daemon.setSnapshot([repo("context-braid")]);
  await sleep(2100); // base backoff is 1 s; the controller reconnects on its own
  console.log(`[example] after reconnect: status=${live.getSnapshot().status}`);

  void overlay; // the standalone overlay mirrors the controller's seam
  await live.stop();
  await daemon.stop();
  console.log("[example] done");
}

main().catch((err) => {
  console.error("[example] failed:", err);
  process.exitCode = 1;
});
