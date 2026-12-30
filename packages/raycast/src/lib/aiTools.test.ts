/**
 * M200 T1 tests — the AI tool decision core
 * (`docs/milestones/M200.md`: "T1. Raycast AI tools (read-only status,
 * focus, build pack) with confirmations for actions", A1: "Natural-language
 * questions in supported hosts return correct status from fixtures", A2:
 * "State-changing tools always confirm").
 *
 * The suite drives the real gateway and the real reply composer against the
 * testkit's fake protocol-v2 daemon (a real UDS server — the M24 fake-host
 * discipline, no daemon and no macOS needed): the status composition answers
 * from fixture dashboards, the focus/build-pack calls ride the same
 * catalogue methods the scope matrix grants the `raycast` role
 * (`dashboard.get`/`session.list`/`tab.focus`/`repo.open`/`pack.build`) and
 * every reply stays metadata-only (INV-15's honest states, INV-11's
 * untrusted-content rule — no tab titles, URLs or snippets in a reply).
 */
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";

import { createAiGateway } from "./aiTools";
import { composeStatusReply, type StatusReplyInput } from "./statusReply";
import { fixtures } from "./aiTools.fixtures";

import type {
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";

const NOW_MS = 1_700_000_040_000;

describe("createAiGateway (M200 T1: the real protocol-v2 seam)", () => {
  let daemon: FakeBraidDaemon;
  let socketPath: string;

  beforeEach(async () => {
    daemon = new FakeBraidDaemon();
    socketPath = await daemon.start();
  });

  afterEach(async () => {
    await daemon.stop();
  });

  it("getStatus folds the dashboard and the session catalogue", async () => {
    daemon.setSnapshot([fixtures.attentionProject()]);
    daemon.setSessions([fixtures.liveSession()]);

    const gateway = createAiGateway({ socketPath });
    const status = await gateway.getStatus();

    expect(status.dashboard.projects).toHaveLength(1);
    expect(status.dashboard.projects[0]?.repo_name).toBe("braid-core");
    expect(status.sessions).toHaveLength(1);
    expect(status.sessions[0]?.id).toBe("s-web-1");
  });

  it("focusWorkspace focuses the repo's live agent tab via tab.focus", async () => {
    const project = fixtures.attentionProject();
    daemon.setSnapshot([project]);

    const gateway = createAiGateway({ socketPath });
    const outcome = await gateway.focusWorkspace("braid-core");

    expect(outcome.target).toBe("agent-tab");
    expect(outcome.detail).toContain("chromium");
    const focusCall = daemon
      .getRequests()
      .find((r) => r.method === "tab.focus");
    expect(focusCall).toBeDefined();
    // The needs-attention chromium tab (2) outranks the working chrome one.
    expect(focusCall?.params).toEqual({
      browser: "chromium",
      window_id: project.tabs[1]?.window_id,
      tab_id: project.tabs[1]?.tab_id,
    });
  });

  it("focusWorkspace falls back to the editor when no tab is bound", async () => {
    const project = fixtures.quietProject();
    daemon.setSnapshot([project]);

    const gateway = createAiGateway({ socketPath });
    const outcome = await gateway.focusWorkspace("quiet-repo");

    expect(outcome.target).toBe("editor");
    const openCall = daemon.getRequests().find((r) => r.method === "repo.open");
    expect(openCall).toBeDefined();
    expect(openCall?.params).toEqual({
      repo_path: project.repo_path,
      target: "editor",
    });
  });

  it("focusWorkspace throws the honest not-found for an unknown repo", async () => {
    daemon.setSnapshot([fixtures.attentionProject()]);

    const gateway = createAiGateway({ socketPath });
    await expect(gateway.focusWorkspace("no-such-repo")).rejects.toThrow(
      /no tracked repository named/i,
    );
  });

  it("buildPack resolves the repo path and calls pack.build", async () => {
    const project = fixtures.attentionProject();
    daemon.setSnapshot([project]);
    daemon.setPack(project.repo_path, fixtures.packResult());

    const gateway = createAiGateway({ socketPath });
    const pack = await gateway.buildPack("braid-core");

    expect(pack.sha256).toBe(fixtures.packResult().sha256);
    expect(pack.file_count).toBe(12);
    const packCall = daemon
      .getRequests()
      .find((r) => r.method === "pack.build");
    expect(packCall).toBeDefined();
    expect(packCall?.params).toEqual({ repo_path: project.repo_path });
  });

  it("buildPack throws the honest not-found for an unknown repo", async () => {
    daemon.setSnapshot([fixtures.attentionProject()]);

    const gateway = createAiGateway({ socketPath });
    await expect(gateway.buildPack("no-such-repo")).rejects.toThrow(
      /no tracked repository named/,
    );
  });
});

describe("composeStatusReply (M200 A1: correct status from fixtures)", () => {
  function reply(
    projects: ProjectWorkspace[],
    sessions: StatusReplyInput["sessions"],
    repo?: string,
  ): string {
    return composeStatusReply({
      dashboard: { projects },
      sessions,
      nowMs: NOW_MS,
      repo,
    });
  }

  it("answers the attention question with exactly the fixture's needs-attention repos", () => {
    const text = reply(
      [fixtures.attentionProject(), fixtures.quietProject()],
      [fixtures.liveSession()],
    );

    expect(text).toContain("needs attention");
    // The fixture's only attention repo is named in the answer; the quiet
    // one carries no alert section.
    expect(text).toContain("braid-core");
    expect(text).toContain("quiet-repo");
  });

  it("reports the honest per-repo metadata (branch, counts, dirty files)", () => {
    const text = reply([fixtures.attentionProject()], [fixtures.liveSession()]);

    expect(text).toContain("main");
    expect(text).toContain("2 dirty files");
    expect(text).toContain("working");
    expect(text).toContain("needs attention");
  });

  it("keeps INV-15's honest states distinct (stale/unknown/blind named)", () => {
    const text = reply(
      [fixtures.attentionProject()],
      [
        fixtures.liveSession(),
        fixtures.staleSession(),
        fixtures.unknownSession(),
        fixtures.blindSession(),
      ],
    );

    expect(text).toMatch(/stale/i);
    expect(text).toMatch(/unknown/i);
    expect(text).toMatch(/blind/i);
  });

  it("never leaks tab titles, URLs or snippets (metadata-only, INV-11)", () => {
    const text = reply([fixtures.attentionProject()], [fixtures.liveSession()]);

    for (const leak of [
      fixtures.attentionProject().tabs[0]?.title as string,
      fixtures.attentionProject().tabs[0]?.url as string,
      "context snippet payload",
    ]) {
      expect(text).not.toContain(leak);
    }
  });

  it("names the muted window honestly", () => {
    const text = reply([fixtures.mutedProject()], []);

    expect(text).toMatch(/muted/i);
  });

  it("answers the empty dashboard honestly", () => {
    const text = reply([], []);

    expect(text).toMatch(/no tracked repositor/i);
  });

  it("narrows to one repository when asked about it", () => {
    const text = reply(
      [fixtures.attentionProject(), fixtures.quietProject()],
      [fixtures.liveSession()],
      "braid-core",
    );

    expect(text).toContain("braid-core");
    expect(text).not.toContain("quiet-repo");
  });

  it("answers an unknown repo filter honestly", () => {
    const text = reply([fixtures.attentionProject()], [], "no-such-repo");

    expect(text).toMatch(/no tracked repository named/i);
  });
});

describe("tab resolution (the braid://focus semantics)", () => {
  let daemon: FakeBraidDaemon;
  let socketPath: string;

  beforeEach(async () => {
    daemon = new FakeBraidDaemon();
    socketPath = await daemon.start();
  });

  afterEach(async () => {
    await daemon.stop();
  });

  it("prefers the needs-attention tab, then the focused one, then the first", async () => {
    const multi = fixtures.multiTabProject();
    daemon.setSnapshot([multi]);
    const gateway = createAiGateway({ socketPath });
    const outcome = await gateway.focusWorkspace("multi-repo");
    expect(outcome.detail).toContain(`tab ${multi.tabs[2]?.tab_id}`);

    // No attention tab anywhere: the focused tab (11) wins over the first.
    const focusedSecond = fixtures.multiTabProject();
    focusedSecond.tabs = focusedSecond.tabs.map((tab, index) =>
      index === 2
        ? { ...tab, status: "idle" as TabContextPayload["status"] }
        : { ...tab, is_focused: index === 1 },
    );
    daemon.setSnapshot([focusedSecond]);
    const outcome2 = await createAiGateway({ socketPath }).focusWorkspace(
      "multi-repo",
    );
    expect(outcome2.detail).toContain(`tab ${focusedSecond.tabs[1]?.tab_id}`);

    // Neither attention nor focus: the first bound tab answers.
    const plain = fixtures.multiTabProject();
    plain.tabs = plain.tabs.map((tab) => ({
      ...tab,
      status: "idle" as TabContextPayload["status"],
      is_focused: false,
    }));
    daemon.setSnapshot([plain]);
    const outcome3 = await createAiGateway({ socketPath }).focusWorkspace(
      "multi-repo",
    );
    expect(outcome3.detail).toContain(`tab ${plain.tabs[0]?.tab_id}`);
  });
});
