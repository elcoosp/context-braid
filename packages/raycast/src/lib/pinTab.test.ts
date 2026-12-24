import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";
import {
  buildPinCorrection,
  buildUnpinCorrection,
  pinCandidates,
} from "./pinTab";
import { createWorkflowGateway } from "./workflowGateway";
import type { TabContextPayload } from "@context-braid/client";

/**
 * M105 (`docs/milestones/M105.md`) — the Pin Tab command. Every test
 * quotes the acceptance criterion it encodes:
 *
 * > **A2.** Pin Tab corrections persist (M70).
 * > **T1.** … Pin Tab uses the matching explanation UI.
 *
 * The pin rides the existing M70 `learning.correct` seam
 * (`{kind: "pin", repo}` keyed by `(platform, conversation_id)`) — the
 * persistence guarantee comes from the daemon's store, so the test reads
 * the correction back over a *fresh* connection (the fake daemon keeps
 * its store alive across connections, like the real one across restarts).
 */

function tab(overrides: Partial<TabContextPayload> = {}): TabContextPayload {
  return {
    browser: "chrome",
    window_id: 11,
    tab_id: 21,
    opener_tab_id: null,
    incognito: false,
    url: "https://chatgpt.com/c/abc123",
    title: "Fix the login redirect",
    context_snippet: "Working on repo braid — the auth service",
    status: "working",
    is_focused: true,
    window_bounds: null,
    updated_at_ms: 1_700_000_000_000,
    ...overrides,
  };
}

describe("lib/pinTab", () => {
  let daemon: FakeBraidDaemon;
  let socketPath: string;

  beforeEach(async () => {
    daemon = new FakeBraidDaemon();
    socketPath = await daemon.start();
  });

  afterEach(async () => {
    await daemon.stop();
  });

  it("M105 A2 — a pin correction persists via learning.correct (M70)", async () => {
    const gateway = createWorkflowGateway({ socketPath });
    const result = await gateway.pinConversation(
      buildPinCorrection("chrome", "https://chatgpt.com/c/abc123", "braid"),
    );
    expect(result.applied).toBe(true);

    // A fresh connection reads the correction back — daemon-side persistence.
    const list = await createWorkflowGateway({ socketPath }).listCorrections();
    expect(list.corrections).toHaveLength(1);
    expect(list.corrections[0]?.key).toEqual({
      platform: "chrome",
      conversation_id: "https://chatgpt.com/c/abc123",
    });
    expect(list.corrections[0]?.action).toEqual({ kind: "pin", repo: "braid" });
  });

  it("M105 A2 — unpin removes the correction idempotently (M70 T1)", async () => {
    const gateway = createWorkflowGateway({ socketPath });
    await gateway.pinConversation(
      buildPinCorrection("chrome", "conv-1", "braid"),
    );
    expect(
      (
        await gateway.unpinConversation(
          buildUnpinCorrection("chrome", "conv-1"),
        )
      ).removed,
    ).toBe(true);
    expect(
      (
        await gateway.unpinConversation(
          buildUnpinCorrection("chrome", "conv-1"),
        )
      ).removed,
    ).toBe(false);
  });

  it("re-correcting replaces the pinned repo (M70 T1: re-correcting replaces)", async () => {
    const gateway = createWorkflowGateway({ socketPath });
    await gateway.pinConversation(
      buildPinCorrection("chrome", "conv-2", "braid"),
    );
    await gateway.pinConversation(
      buildPinCorrection("chrome", "conv-2", "guiwright"),
    );
    const list = await gateway.listCorrections();
    expect(list.corrections).toHaveLength(1);
    expect(list.corrections[0]?.action).toEqual({
      kind: "pin",
      repo: "guiwright",
    });
  });

  it("ranks candidate repos with an explanation (T1: matching explanation UI)", () => {
    const candidates = pinCandidates(tab(), [
      {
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
        repo_url: "https://github.com/elcoosp/braid",
        recent_prs: [],
        main_ci_status: "",
        tabs: [],
        has_alert: false,
      },
      {
        repo_name: "unrelated",
        repo_path: "/Dev/unrelated",
        git_branch: "dev",
        dirty_files: 0,
        favorite_editor: "zed",
        last_commit_sha: "b",
        last_commit_msg: "",
        last_commit_ts: 2,
        commit_sparkline: [],
        sparkline_png_path: "",
        sparkline_png_path_dark: "",
        repo_url: "https://github.com/elcoosp/unrelated",
        recent_prs: [],
        main_ci_status: "",
        tabs: [],
        has_alert: false,
      },
    ]);
    expect(candidates[0]?.repoName).toBe("braid");
    expect(candidates[0]?.score).toBeGreaterThan(candidates[1]?.score ?? 0);
    expect(candidates[0]?.matchedOn).toContain("snippet");
    expect(candidates[1]?.matchedOn).toHaveLength(0);
  });

  it("builds the M70 wire shape exactly (platform + conversation fallback + pin)", () => {
    expect(
      buildPinCorrection("chrome", "https://chatgpt.com/c/abc123", "braid"),
    ).toEqual({
      platform: "chrome",
      conversation_id: "https://chatgpt.com/c/abc123",
      action: { kind: "pin", repo: "braid" },
    });
    expect(buildUnpinCorrection("chrome", "conv-1")).toEqual({
      platform: "chrome",
      conversation_id: "conv-1",
    });
  });
});
