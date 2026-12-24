import { describe, expect, it } from "vitest";
import type {
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";
import {
  ackKey,
  acknowledge,
  inboxItems,
  InboxMemoryStore,
  isAcknowledged,
  pendingInbox,
} from "./agentInbox";

/**
 * M105 (`docs/milestones/M105.md`) — the Agent Inbox command. Every test
 * quotes the acceptance criterion it encodes:
 *
 * > **T1.** Implement the four commands with shared components; Agent
 * > Inbox shows an attention queue with ack/snooze.
 *
 * The queue derives from the honest dashboard state (INV-15): a tab that
 * `needs_attention` or finished its ZIP, or a project with a live alert.
 * An ack is recorded per tab-state identity, so the *same* state stops
 * alerting while a *new* change re-alerts (INV-14: idempotent,
 * exactly-once user-visible effects). Snooze is the daemon's own
 * `repo.mute` — the command action calls it through the gateway.
 */

const NOW = 1_700_000_040_000;

function tab(overrides: Partial<TabContextPayload> = {}): TabContextPayload {
  return {
    browser: "chrome",
    window_id: 11,
    tab_id: 21,
    opener_tab_id: null,
    incognito: false,
    url: "https://chatgpt.com/c/abc",
    title: "Fix the login redirect",
    context_snippet: "Waiting for review",
    status: "needs_attention",
    is_focused: false,
    window_bounds: null,
    updated_at_ms: NOW,
    ...overrides,
  };
}

function project(
  tabs: TabContextPayload[],
  overrides: Partial<ProjectWorkspace> = {},
): ProjectWorkspace {
  return {
    repo_name: "braid",
    repo_path: "/Dev/braid",
    git_branch: "main",
    dirty_files: 0,
    favorite_editor: "zed",
    last_commit_sha: "a",
    last_commit_msg: "",
    last_commit_ts: 1,
    commit_sparkline: [],
    sparkline_png_path: "",
    sparkline_png_path_dark: "",
    repo_url: "",
    recent_prs: [],
    main_ci_status: "",
    tabs,
    has_alert: false,
    ...overrides,
  };
}

describe("lib/agentInbox", () => {
  it("derives attention items from needs_attention and completed tabs (INV-15)", () => {
    const items = inboxItems(
      [
        project([tab(), tab({ tab_id: 22, status: "working" })]),
        project([tab({ browser: "brave", tab_id: 31, status: "completed" })], {
          repo_name: "guiwright",
        }),
        project([tab({ tab_id: 41, status: "idle" })]),
      ],
      NOW,
    );
    expect(items.map((i) => i.tabId).sort()).toEqual([21, 31]);
    expect(items.find((i) => i.tabId === 31)?.reason).toBe("zip_ready");
  });

  it("records an ack for the exact tab-state and stops surfacing it (INV-14)", async () => {
    const store = new InboxMemoryStore();
    const item = inboxItems([project([tab()])], NOW)[0];
    if (!item) throw new Error("fixture produced no item");

    expect(await pendingInbox([project([tab()])], store, NOW)).toHaveLength(1);
    await acknowledge(store, item, NOW);
    expect(await isAcknowledged(store, item)).toBe(true);
    expect(await pendingInbox([project([tab()])], store, NOW)).toHaveLength(0);
  });

  it("re-alerts when the tab state changes (a new state is a new item)", async () => {
    const store = new InboxMemoryStore();
    const before = inboxItems([project([tab()])], NOW)[0];
    if (!before) throw new Error("fixture produced no item");
    await acknowledge(store, before, NOW);

    const changed = inboxItems(
      [project([tab({ updated_at_ms: NOW + 60_000 })])],
      NOW,
    )[0];
    if (!changed) throw new Error("fixture produced no changed item");
    expect(changed.key).not.toBe(before.key);
    expect(await isAcknowledged(store, changed)).toBe(false);
    expect(
      await pendingInbox(
        [project([tab({ updated_at_ms: NOW + 60_000 })])],
        store,
        NOW,
      ),
    ).toHaveLength(1);
  });

  it("keeps the ack key stable for the same identity", () => {
    const item = inboxItems([project([tab()])], NOW)[0];
    if (!item) throw new Error("fixture produced no item");
    expect(ackKey(item)).toBe(`inbox.ack.chrome:11:21:${NOW}`);
  });
});
