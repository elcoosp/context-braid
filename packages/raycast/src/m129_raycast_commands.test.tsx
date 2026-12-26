/// <reference lib="dom" />
// @vitest-environment jsdom
// M129 slice 3 — round-3 command-surface fixes pressed through the real
// rendered commands: the artifacts row actions drive their daemon seams
// (U-012), the agent inbox jump posts the real v1 seam instead of a fake
// success (U-013), and the cockpit/pin-tab copy + preference-sync sites
// report rejections instead of swallowing them (U-015/U-016). Each test
// pins one docs/usability/findings.toml row; A2: "Top issues are tracked
// and closed or scheduled."
import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __recorded,
  __recordedActions,
  __recordedEffects,
  __resetRaycastMock,
} from "@context-braid/testkit/raycast-api";

vi.mock("./i18n", () => ({
  i18n: { _: ({ message }: { message: string }) => message },
  initI18n: () => undefined,
}));

const { queryDaemon } = vi.hoisted(() => ({ queryDaemon: vi.fn() }));
vi.mock("./socketClient", () => ({
  queryDaemon,
  ProjectWorkspace: {},
  TabContext: {},
}));

const { inboxList } = vi.hoisted(() => ({ inboxList: vi.fn() }));
vi.mock("./lib/inboxDaemon", () => ({
  inboxList,
  inboxAck: vi.fn(async () => ({ resolved: true })),
  inboxSnooze: vi.fn(async () => ({ snoozed_until_ms: 1 })),
}));

const store = vi.hoisted(() => ({
  artifactList: vi.fn(),
  artifactPreview: vi.fn(),
  artifactPath: vi.fn(),
  artifactReveal: vi.fn(),
  artifactOpen: vi.fn(),
  artifactExport: vi.fn(),
  artifactDiscard: vi.fn(),
}));
vi.mock("./lib/artifactStore", () => store);

const { getDashboard, requestAction, retryNow } = vi.hoisted(() => ({
  getDashboard: vi.fn(),
  requestAction: vi.fn(),
  retryNow: vi.fn(async () => undefined),
}));
vi.mock("./lib/workflowGateway", () => ({
  createWorkflowGateway: () => ({
    getDashboard,
    pinConversation: vi.fn(async () => ({})),
    openRepo: vi.fn(async () => undefined),
    listSessions: vi.fn(async () => []),
  }),
}));
vi.mock("./lib/liveReact", () => ({
  useLiveDashboard: () => ({
    snapshot: { status: "live", projects: [], wasLive: true, error: null },
    controller: { requestAction, retryNow },
  }),
}));
vi.mock("./lib/repoSessionsReact", () => ({
  useRepoSessions: () => ({ snapshot: {}, sync: vi.fn() }),
}));
vi.mock("./bootstrap", () => ({
  ensureBraidInstalledAndRunning: vi.fn(async () => undefined),
}));
vi.mock("./lib/appInstall", () => ({
  detectBraidInstall: vi.fn(() => ({})),
  installGuidance: vi.fn(() => ({ headline: "guide" })),
}));

import AgentInboxCommand from "./agent-inbox";
import ArtifactsCommand from "./artifacts";
import PinTabCommand from "./pin-tab";
import CockpitCommand from "./index";

const INBOX_ITEM = {
  id: "att-1",
  title: "Build finished",
  repo: "my-repo",
  browser: "Chrome",
  state: "new",
  reason: "zip_ready",
};

const ROW = {
  id: "art-0123456789abcdef-build-zip",
  kind: "archive" as const,
  size: 1536,
  name: "my-repo--build.zip",
  sha256: "0123456789abcdef",
  source: { session: "sess-1", platform: "zai", url: null },
  location: { repo: "/work/my-repo", worktree: null },
  created_at_ms: 1_760_000_000_000,
  state: "inspected" as const,
  safety_report: { verdict: "clean", notes: "" },
  provenance: {},
};

const TAB = {
  browser: "Chrome",
  window_id: 7,
  tab_id: 42,
  url: "https://chat.example/s/1",
  title: "Fix the login bug",
  context_snippet: "",
  status: "working",
  updated_at_ms: 1_760_000_000_000,
};

const PROJECT = { repo_name: "my-repo", repo_path: "/work/my-repo", tabs: [TAB] };

const UNSUPPORTED_PREVIEW = {
  artifact_id: ROW.id,
  preview_kind: "unsupported",
  total_entries: 0,
  entries_truncated: false,
  text_truncated: false,
};

function items(container: HTMLElement): Element[] {
  return Array.from(
    container.querySelectorAll('[data-testid="raycast-list-item"]'),
  );
}

function pressAction(title: string): (() => void) | undefined {
  return __recordedActions().find((a) => a.title === title)?.onAction;
}

async function renderRows(ui: React.ReactElement): Promise<HTMLElement> {
  const { container } = render(ui);
  await vi.waitFor(() => {
    if (items(container).length === 0) throw new Error("no rows yet");
  });
  return container;
}

beforeEach(() => {
  __resetRaycastMock();
  queryDaemon.mockReset();
  inboxList.mockReset();
  requestAction.mockReset();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("M129 round 3 — U-012 the artifacts row actions drive their seams", () => {
  it("Copy stored path fetches the daemon path and copies it", async () => {
    store.artifactList.mockResolvedValue({ artifacts: [ROW] });
    store.artifactPreview.mockResolvedValue(UNSUPPORTED_PREVIEW);
    store.artifactPath.mockResolvedValue({
      path: "/store/artifacts/cas/abc/build.zip",
    });
    const container = await renderRows(<ArtifactsCommand />);
    const press = pressAction("Copy stored path");
    expect(press).toBeDefined();
    await press?.();
    await vi.waitFor(() => {
      expect(store.artifactPath).toHaveBeenCalledWith(ROW.id);
    });
    expect(__recordedEffects().clipboardCopies).toEqual([
      { content: "/store/artifacts/cas/abc/build.zip", options: undefined },
    ]);
    expect(__recorded().toasts.some((t) => t.style === "success")).toBe(true);
  });

  it("Reveal in Finder drives the artifactReveal seam", async () => {
    store.artifactList.mockResolvedValue({ artifacts: [ROW] });
    store.artifactPreview.mockResolvedValue(UNSUPPORTED_PREVIEW);
    store.artifactReveal.mockResolvedValue({
      path: "/store/artifacts/cas/abc/build.zip",
    });
    const container = await renderRows(<ArtifactsCommand />);
    const press = pressAction("Reveal in Finder");
    expect(press).toBeDefined();
    await press?.();
    await vi.waitFor(() => {
      expect(store.artifactReveal).toHaveBeenCalledWith(ROW.id);
    });
  });
});

describe("M129 round 3 — U-013 the agent inbox jump posts the real seam", () => {
  it("Jump next alert drives the daemon jump, not a hardcoded toast", async () => {
    inboxList.mockResolvedValue({
      items: [INBOX_ITEM],
      counts: { new: 1, seen: 0, snoozed: 0 },
    });
    queryDaemon.mockResolvedValue({ ok: true });
    const container = await renderRows(<AgentInboxCommand />);
    const press = pressAction("Jump next alert");
    expect(press).toBeDefined();
    await press?.();
    await vi.waitFor(() => {
      expect(queryDaemon).toHaveBeenCalledWith({ type: "jump_next_alert" });
    });
    expect(__recorded().toasts.some((t) => t.style === "success")).toBe(true);
  });

  it("a failed jump surfaces the coded failure, never a fake success", async () => {
    inboxList.mockResolvedValue({
      items: [INBOX_ITEM],
      counts: { new: 1, seen: 0, snoozed: 0 },
    });
    queryDaemon.mockRejectedValue(new Error("socket down"));
    const container = await renderRows(<AgentInboxCommand />);
    const press = pressAction("Jump next alert");
    await press?.();
    await vi.waitFor(() => {
      const failure = __recorded().toasts.find((t) => t.style === "failure");
      expect(failure).toBeDefined();
      expect(failure?.title).toContain("E1005 ·");
    });
    expect(
      __recorded().toasts.some(
        (t) => t.style === "success" && t.title.includes("daemon jump"),
      ),
    ).toBe(false);
  });
});

describe("M129 round 3 — U-015 rejected clipboard writes name themselves", () => {
  it("the cockpit's copy-repos-add action reports a failed copy", async () => {
    __resetRaycastMock({ clipboardShouldFail: true });
    render(<CockpitCommand />);
    await vi.waitFor(() => {
      const press = pressAction("Copy `braid repos add` Command");
      if (press === undefined) throw new Error("empty state not rendered yet");
      return press;
    });
    await pressAction("Copy `braid repos add` Command")?.();
    await vi.waitFor(() => {
      expect(__recorded().toasts.some((t) => t.style === "failure")).toBe(true);
    });
  });

  it("pin-tab's Copy Conversation Link reports a failed copy", async () => {
    __resetRaycastMock({ clipboardShouldFail: true });
    getDashboard.mockResolvedValue({ projects: [PROJECT] });
    const container = await renderRows(<PinTabCommand />);
    const press = pressAction("Copy Conversation Link");
    expect(press).toBeDefined();
    await press?.();
    await vi.waitFor(() => {
      expect(__recorded().toasts.some((t) => t.style === "failure")).toBe(true);
    });
  });
});

describe("M129 round 3 — U-016 the cockpit preference sync reports rejection", () => {
  it("a failed config.set surfaces the coded failure toast", async () => {
    requestAction.mockRejectedValue(new Error("scope denied"));
    render(<CockpitCommand />);
    await vi.waitFor(() => {
      expect(requestAction).toHaveBeenCalledWith(
        "config.set",
        expect.anything(),
      );
      const failure = __recorded().toasts.find((t) => t.style === "failure");
      expect(failure).toBeDefined();
      expect(failure?.title).toContain("E1005 ·");
    });
  });
});
