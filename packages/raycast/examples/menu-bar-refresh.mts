/**
 * M107 example — the menu-bar refresh path without Raycast
 * (`docs/milestones/M107.md`).
 *
 * The daemon no longer launches `open -g raycast://…` on state changes
 * (T3: the hack and its platform seam are deleted). The menu bar now rides
 * the M8 subscription exactly like the native menu bar: this example opens
 * a real UDS connection to the testkit's fake protocol-v2 daemon, mutates
 * the dashboard twice and re-derives the menu-bar chrome from each pushed
 * snapshot — the refresh the old hack performed with a subprocess, now
 * delivered as data (A1: no `open`; A2: both menu bars agree within one
 * refresh interval). It also prints the M107 T1/T2 decisions: the
 * native-menu-bar note and the hide-when-native-active option.
 *
 * Run from the repository root (the `tsconfig.bench.json` alias resolves
 * `@raycast/api` to the shared testkit mock; the compiled catalogs must
 * exist, which `test:unit` / `i18n:compile` produce):
 *
 *     pnpm --filter context-braid-raycast run example:menu-bar
 */
import { BraidClient, DashboardFeed } from "@context-braid/client";
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";
import {
  menuBarChrome,
  menuBarVisibility,
  nativeMenuBarNote,
} from "../src/view-model/menuBar.ts";
import { makeProject, makeTab } from "../src/view-model/fixtures.ts";
import type { ProjectWorkspace } from "@context-braid/client";

function snapshot(
  title: string,
  tabs: ProjectWorkspace["tabs"],
): ProjectWorkspace[] {
  return [
    makeProject({
      repo_name: "context-braid",
      has_alert: title === "alerts",
      tabs,
    }),
  ];
}

/** One live feed cycle: connect, subscribe, read the first pushed snapshot. */
async function readPushedSnapshot(socketPath: string): Promise<{
  title: string | undefined;
  alertCount: number;
}> {
  const client = new BraidClient({ socketPath, timeoutMs: 5000 });
  try {
    await client.openSession("raycast", "0.5.0-beta.1");
    const feed = new DashboardFeed(client);
    await feed.start(true);
    const { projects } = feed.getSnapshot();
    const chrome = menuBarChrome(projects, false);
    return { title: chrome.title, alertCount: chrome.alertCount };
  } finally {
    await client.close();
  }
}

async function main(): Promise<void> {
  const daemon = new FakeBraidDaemon();
  const socketPath = await daemon.start();

  try {
    // T1: the menu bar renders the subscription snapshot — the same pushed
    // state the native menu bar consumes.
    daemon.setSnapshot(
      snapshot("alerts", [
        makeTab({
          tab_id: 1,
          status: "needs_attention",
          title: "Fix the login redirect",
        }),
        makeTab({
          tab_id: 2,
          status: "working",
          title: "Write the streaming tests",
        }),
      ]),
    );
    const alerted = await readPushedSnapshot(socketPath);
    console.log(
      "push 1     →",
      `title=${alerted.title} alerts=${alerted.alertCount}`,
    );

    // The daemon's own push reconciles the chrome — no `open` relaunch.
    daemon.setSnapshot(
      snapshot("calm", [
        makeTab({ tab_id: 1, status: "idle", title: "Fix the login redirect" }),
      ]),
    );
    const calm = await readPushedSnapshot(socketPath);
    console.log(
      "push 2     →",
      `title=${calm.title} alerts=${calm.alertCount}`,
    );

    // T1: the clear note recommending the native menu bar.
    const note = nativeMenuBarNote();
    console.log("note       →", `${note.title} — ${note.tooltip}`);

    // T2: the hide-when-native-active option renders nothing.
    console.log("visibility →", "default:", menuBarVisibility({}));
    console.log(
      "visibility →",
      "native active:",
      menuBarVisibility({ hideWhenNativeMenuBarActive: true }),
    );

    console.log(
      "no `open`  → the daemon never spawns the raycast:// relaunch (T3);",
      "refresh arrives through the M8 feed alone",
    );
  } finally {
    await daemon.stop();
  }
}

await main();
