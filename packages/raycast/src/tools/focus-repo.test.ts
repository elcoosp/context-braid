/**
 * M200 T1/A2 tests — the `focus-repo` AI tool surface
 * (`docs/milestones/M200.md` A2: "State-changing tools always confirm").
 *
 * Focus is a state-changing action (it drives the user's windows), so the
 * suite pins the real `Tool.Confirmation` contract: the named export
 * resolves the same dashboard the tool will act on and returns the
 * side-effect descriptors naming exactly what will be focused — and it
 * never resolves `undefined` for a real target (the always-confirm rule).
 * The suites reach the fake daemon through the module-level default
 * context (the testkit's process-global discipline), so the confirmation
 * keeps its exact one-argument host signature.
 */
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";

import * as focusTool from "./focus-repo";
import { __setDefaultAiToolContext } from "../lib/aiTools";
import { fixtures } from "../lib/aiTools.fixtures";

describe("focus-repo tool (M200 A2: always confirm)", () => {
  let daemon: FakeBraidDaemon;
  let socketPath: string;

  beforeEach(async () => {
    daemon = new FakeBraidDaemon();
    socketPath = await daemon.start();
    daemon.setSnapshot(fixtures.dashboard().projects);
    __setDefaultAiToolContext({ socketPath });
  });

  afterEach(async () => {
    __setDefaultAiToolContext({});
    await daemon.stop();
  });

  it("confirms before acting and names the repo and the target", async () => {
    const resolved = await focusTool.confirmation?.({ repo: "braid-core" });

    expect(resolved).toBeDefined();
    expect(resolved?.message).toContain("braid-core");
    const info = resolved?.info ?? [];
    const names = info.map((entry) => entry.name);
    expect(names).toContain("Repository");
    expect(names).toContain("Target");
    const target = info.find((entry) => entry.name === "Target")?.value ?? "";
    expect(target).toContain("agent tab");
    expect(target).toContain("chromium");
  });

  it("the confirmation stays metadata-only (no tab titles or URLs)", async () => {
    const resolved = await focusTool.confirmation?.({ repo: "braid-core" });
    const rendered = JSON.stringify(resolved);
    expect(rendered).not.toContain("Fixture conversation title");
    expect(rendered).not.toContain("chat.example.test");
  });

  it("after confirmation the tool performs the focus through the real seam", async () => {
    const reply = await focusTool.default({ repo: "braid-core" });

    expect(reply).toContain("Focused");
    expect(reply).toContain("braid-core");
    const focusCall = daemon
      .getRequests()
      .find((r) => r.method === "tab.focus");
    expect(focusCall).toBeDefined();
  });

  it("the editor fallback confirms the editor target honestly", async () => {
    const resolved = await focusTool.confirmation?.({ repo: "quiet-repo" });
    const target =
      resolved?.info?.find((entry) => entry.name === "Target")?.value ?? "";
    expect(target).toContain("editor");
  });

  it("an unknown repo fails honestly before any confirmation can act", async () => {
    await expect(focusTool.default({ repo: "no-such-repo" })).rejects.toThrow(
      /no tracked repository named/i,
    );
    await expect(
      focusTool.confirmation?.({ repo: "no-such-repo" }),
    ).rejects.toThrow(/no tracked repository named/i);
  });
});
