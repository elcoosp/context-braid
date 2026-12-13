/**
 * M105 example — the four workflow commands without Raycast
 * (`docs/milestones/M105.md`).
 *
 * Runs the M105 engines against the testkit's fake protocol-v2 daemon (a
 * real UDS server) and walks through the plan behaviours: the Agent Inbox
 * attention queue with ack (INV-14), the repo snooze through `repo.mute`,
 * Pin Tab persisting its correction through `learning.correct` (A2 — read
 * back over a fresh connection), Search Sessions over the uniform M72
 * summaries and the fuzzy Switch Workspace ranking.
 *
 * Run from the repository root:
 *
 *     pnpm --filter context-braid-raycast run example:agent-inbox
 * (or `node --experimental-strip-types packages/raycast/examples/agent-inbox.mts`)
 */
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";
import { InboxMemoryStore, acknowledge, inboxItems, pendingInbox } from "../src/lib/agentInbox.ts";
import { buildPinCorrection } from "../src/lib/pinTab.ts";
import { createWorkflowGateway } from "../src/lib/workflowGateway.ts";
import { rankWorkspaces } from "../src/lib/workspaceSwitcher.ts";
import { searchSessions } from "../src/lib/sessionsSearch.ts";

import type { ProjectWorkspace } from "@context-braid/client";

const NOW_MS = 1_700_000_040_000;

function project(name: string, tabs: ProjectWorkspace["tabs"]): ProjectWorkspace {
  return {
    repo_name: name,
    repo_path: `/Users/alice/Dev/${name}`,
    git_branch: "main",
    dirty_files: 0,
    favorite_editor: "zed",
    last_commit_sha: "abc1234",
    last_commit_msg: "feat: example",
    last_commit_ts: NOW_MS,
    commit_sparkline: [],
    sparkline_png_path: "",
    repo_url: `https://github.com/elcoosp/${name}`,
    recent_prs: [],
    main_ci_status: "",
    tabs,
    has_alert: false,
  };
}

function tab(browser: string, tabId: number, status: ProjectWorkspace["tabs"][number]["status"], title: string): ProjectWorkspace["tabs"][number] {
  return {
    browser,
    window_id: 11,
    tab_id: tabId,
    opener_tab_id: null,
    incognito: false,
    url: `https://chatgpt.com/c/${tabId}`,
    title,
    context_snippet: `Working on ${title.toLowerCase()}`,
    status,
    is_focused: false,
    window_bounds: null,
    updated_at_ms: NOW_MS,
  };
}

async function main(): Promise<void> {
  const daemon = new FakeBraidDaemon();
  const socketPath = await daemon.start();

  const projects = [
    project("braid", [
      tab("chrome", 1, "needs_attention", "Fix the login redirect"),
      tab("firefox", 2, "working", "Write the streaming tests"),
    ]),
    project("guiwright", [tab("brave", 3, "completed", "Ship the ZIP pipeline")]),
  ];
  daemon.setSnapshot(projects);
  daemon.setSessions([
    {
      id: "web:chrome|default|conv-1",
      kind: "web",
      agent_id: "chrome",
      conversation_id: "conv-1",
      repo: "braid",
      title: "Fix the login redirect",
      started_at_ms: NOW_MS - 60_000,
      last_activity_ms: NOW_MS - 10_000,
      status: "live",
      turn_count: 4,
      artifact_count: 1,
      archived: false,
    },
    {
      id: "cli:claude-code|default|run-7",
      kind: "cli",
      agent_id: "claude-code",
      conversation_id: "run-7",
      repo: null,
      title: null,
      started_at_ms: NOW_MS - 300_000,
      last_activity_ms: NOW_MS - 200_000,
      status: "stale",
      turn_count: 12,
      artifact_count: 2,
      archived: false,
    },
  ]);

  // 1. Agent Inbox: the attention queue and the ack path (INV-14).
  const store = new InboxMemoryStore();
  console.log("inbox      →", inboxItems(projects, NOW_MS).map((i) => `${i.repoName}/${i.tabId}:${i.reason}`));
  const first = inboxItems(projects, NOW_MS)[0];
  if (first) {
    await acknowledge(store, first, NOW_MS);
    console.log("ack        →", (await pendingInbox(projects, store, NOW_MS)).map((i) => i.repoName));
  }

  // 2. Snooze rides the daemon's own repo.mute (the engine's policy source).
  const gateway = createWorkflowGateway({ socketPath });
  const muted = await gateway.muteRepo("braid", 30 * 60_000);
  console.log("snooze     → muted_until_ms =", muted.muted_until_ms > 0);

  // 3. M105 A2: the pin persists through learning.correct (M70), read back
  //    over a fresh connection.
  await gateway.pinConversation(buildPinCorrection("chrome", "https://chatgpt.com/c/1", "braid"));
  const corrections = await createWorkflowGateway({ socketPath }).listCorrections();
  console.log("pin        →", corrections.corrections.map((c) => `${c.key.platform}|${c.key.conversation_id}→${c.action.kind}:${"repo" in c.action ? c.action.repo : "?"}`));

  // 4. Search Sessions over the M72 uniform summaries.
  console.log("sessions   →", searchSessions(await gateway.listSessions(), "login").map((m) => m.summary.id));

  // 5. The fuzzy Switch Workspace ranking.
  console.log("switcher   →", rankWorkspaces("login", projects).map((m) => m.project.repo_name));

  await daemon.stop();
  console.log("M105 example done.");
}

void main();
