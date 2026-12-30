/**
 * M200 T1/A2 tests — the `agent-status` AI tool surface
 * (`docs/milestones/M200.md`: "T1. Raycast AI tools (read-only status,
 * focus, build pack) with confirmations for actions"; A1: "Natural-language
 * questions in supported hosts return correct status from fixtures").
 *
 * The suite drives the real module exports exactly the Raycast AI host
 * calls them: the default-exported tool function with its typed input, and
 * the optional `confirmation` export (`Tool.Confirmation`) the host runs
 * *before* the tool. The read-only status tool pins A1's negatives too: no
 * confirmation is declared and no network destination beyond the user's
 * own daemon socket is touched (INV-08).
 */
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";

import * as statusTool from "./agent-status";
import { fixtures } from "../lib/aiTools.fixtures";

describe("agent-status tool (M200 A1)", () => {
  let daemon: FakeBraidDaemon;
  let socketPath: string;

  beforeEach(async () => {
    daemon = new FakeBraidDaemon();
    socketPath = await daemon.start();
    daemon.setSnapshot(fixtures.dashboard().projects);
    daemon.setSessions(fixtures.sessionList());
  });

  afterEach(async () => {
    await daemon.stop();
  });

  it("answers a whole-fleet status question from the fixture dashboard", async () => {
    const reply = await statusTool.default({}, { socketPath });

    expect(reply).toContain("braid-core");
    expect(reply).toContain("needs attention");
    expect(reply).toMatch(/stale/i);
    expect(reply).toMatch(/blind/i);
  });

  it("answers a per-repo status question from the same fixtures", async () => {
    const reply = await statusTool.default(
      { repo: "braid-core" },
      { socketPath },
    );

    expect(reply).toContain("braid-core");
    expect(reply).toContain("working");
    expect(reply).not.toContain("quiet-repo");
  });

  it("declares no confirmation (read-only, A2's read-only class)", () => {
    expect(
      (statusTool as { confirmation?: unknown }).confirmation,
    ).toBeUndefined();
  });

  it("touches only the read-scope methods (INV-08: no egress, no writes)", async () => {
    await statusTool.default({}, { socketPath });

    const methods = daemon.getRequests().map((r) => r.method);
    for (const method of methods) {
      expect(["session.open", "dashboard.get", "session.list"]).toContain(
        method,
      );
    }
  });
});
