/**
 * M200 T1/A2 tests — the `build-context-pack` AI tool surface
 * (`docs/milestones/M200.md` T1: "Raycast AI tools (read-only status,
 * focus, build pack) with confirmations for actions"; A2: "State-changing
 * tools always confirm").
 *
 * The pack tool hands repository content to the AI host — the
 * privacy-relevant export — so the suite pins the real
 * `Tool.Confirmation` contract: the confirmation names the repository and
 * the bounded budget (what the host can know before the build), and the
 * tool serves the `pack.build` result only through that confirmed seam
 * with the resolved repo path. Suites reach the fake daemon through the
 * module-level default context (the exact one-argument host signature).
 */
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";

import * as packTool from "./build-context-pack";
import { __setDefaultAiToolContext } from "../lib/aiTools";
import { fixtures } from "../lib/aiTools.fixtures";

describe("build-context-pack tool (M200 A2)", () => {
  let daemon: FakeBraidDaemon;
  let socketPath: string;

  beforeEach(async () => {
    daemon = new FakeBraidDaemon();
    socketPath = await daemon.start();
    daemon.setSnapshot(fixtures.dashboard().projects);
    daemon.setPack("/fixtures/braid-core", fixtures.packResult());
    __setDefaultAiToolContext({ socketPath });
  });

  afterEach(async () => {
    __setDefaultAiToolContext({});
    await daemon.stop();
  });

  it("confirms the export and names the repository and the bounded budget", async () => {
    const resolved = await packTool.confirmation?.({ repo: "braid-core" });

    expect(resolved).toBeDefined();
    expect(resolved?.message).toContain("braid-core");
    expect(resolved?.message).toContain("AI");
    const info = Object.fromEntries(
      (resolved?.info ?? []).map((entry) => [entry.name, entry.value]),
    );
    expect(info["Repository"]).toBe("braid-core");
    expect(info["Pack budget"]).toContain("bounded");
  });

  it("the confirmation names the requested budget when the AI passes one", async () => {
    const resolved = await packTool.confirmation?.({
      repo: "braid-core",
      max_tokens: 8192,
    });
    const info = Object.fromEntries(
      (resolved?.info ?? []).map((entry) => [entry.name, entry.value]),
    );
    expect(info["Pack budget"]).toContain("8192");
  });

  it("after confirmation the tool returns the pack with provenance", async () => {
    const reply = await packTool.default({ repo: "braid-core" });

    expect(reply).toContain("Context pack");
    expect(reply).toContain(fixtures.packResult().content.trim());
    expect(reply).toContain(fixtures.packResult().sha256.slice(0, 12));
    expect(reply).toContain("12 files");
  });

  it("rides the read-scope pack.build seam with the resolved repo path", async () => {
    await packTool.default({ repo: "braid-core" });

    const packCall = daemon
      .getRequests()
      .find((r) => r.method === "pack.build");
    expect(packCall).toBeDefined();
    expect(packCall?.params).toEqual({ repo_path: "/fixtures/braid-core" });
  });

  it("forwards the budget knob the AI requested", async () => {
    await packTool.default({ repo: "braid-core", max_tokens: 8192 });

    const packCall = daemon
      .getRequests()
      .find((r) => r.method === "pack.build");
    expect(packCall?.params).toEqual({
      repo_path: "/fixtures/braid-core",
      max_tokens: 8192,
    });
  });

  it("an unknown repo fails honestly (the confirmation yields nothing to confirm)", async () => {
    await expect(packTool.default({ repo: "no-such-repo" })).rejects.toThrow(
      /no tracked repository named/i,
    );
    await expect(
      packTool.confirmation?.({ repo: "no-such-repo" }),
    ).rejects.toThrow(/no tracked repository named/i);
  });
});
