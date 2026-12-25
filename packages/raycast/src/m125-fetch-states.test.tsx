/// <reference lib="dom" />
// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { __resetRaycastMock } from "@context-braid/testkit/raycast-api";

import { makeProject, makeTab } from "./view-model/fixtures";

const { getDashboard, listSessions, inboxList } = vi.hoisted(() => ({
  getDashboard: vi.fn(),
  listSessions: vi.fn(),
  inboxList: vi.fn(),
}));

vi.mock("./i18n", () => ({
  i18n: { _: ({ message }: { message: string }) => message },
}));
vi.mock("./lib/workflowGateway", () => ({
  createWorkflowGateway: () => ({ getDashboard, listSessions }),
}));
vi.mock("./lib/inboxDaemon", () => ({
  inboxList,
  inboxAck: vi.fn(),
  inboxSnooze: vi.fn(),
}));

import PinTabCommand from "./pin-tab";
import AgentInboxCommand from "./agent-inbox";
import SearchSessionsCommand from "./search-sessions";
import SwitchWorkspaceCommand from "./switch-workspace";

/**
 * M125 T1/A2 (`docs/milestones/M125.md`) — "Every screen has designed
 * empty/loading/error/denied states with a primary remedy" and A2 "No view
 * can render an empty blank area without explanation". The workflow
 * commands used to conflate a failed fetch with a genuinely empty list
 * (toast only, then a blank/unexplained empty view) and pin-tab rendered a
 * blank list outright — the exact "Why this matters" complaint.
 */
afterEach(() => {
  cleanup();
  __resetRaycastMock();
  vi.restoreAllMocks();
});

function emptyViews(container: HTMLElement): Element[] {
  return Array.from(
    container.querySelectorAll('[data-testid="raycast-list-empty"]'),
  );
}

describe("M125 A2 — pin tab never renders a blank list", () => {
  it("renders the coded failure in-list when the dashboard fetch fails", async () => {
    getDashboard.mockRejectedValueOnce(new Error("socket down"));
    const { container } = render(<PinTabCommand />);
    const empty = await vi.waitFor(() => {
      const view = emptyViews(container)[0];
      if (!view) throw new Error("no empty view yet");
      return view;
    });
    expect(empty.getAttribute("data-title")).toBe(
      "E1005 · Daemon socket unavailable",
    );
    expect(empty.getAttribute("data-description")).toContain("braid daemon");
    const actions = Array.from(
      container.querySelectorAll('[data-testid="raycast-action"]'),
    ).map((action) => action.getAttribute("data-title"));
    expect(actions).toContain("Retry Now");
  });

  it("explains the no-repositories first run instead of a blank list", async () => {
    getDashboard.mockResolvedValueOnce({ projects: [] });
    const { container } = render(<PinTabCommand />);
    const empty = await vi.waitFor(() => {
      const view = emptyViews(container)[0];
      if (!view) throw new Error("no empty view yet");
      return view;
    });
    expect(empty.getAttribute("data-title")).toBe("No repositories yet");
    expect(empty.getAttribute("data-description")).toContain("braid repos add");
  });

  it("explains the no-agent-tabs state when repos are connected", async () => {
    getDashboard.mockResolvedValueOnce({
      projects: [makeProject({ tabs: [] })],
    });
    const { container } = render(<PinTabCommand />);
    const empty = await vi.waitFor(() => {
      const view = emptyViews(container)[0];
      if (!view) throw new Error("no empty view yet");
      return view;
    });
    expect(empty.getAttribute("data-title")).toBe("No agent tabs to pin");
    expect(empty.getAttribute("data-description")).toContain("agent tab");
  });
});

describe("M125 A2 — agent inbox distinguishes failure from empty", () => {
  it("renders the coded failure in-list when inbox.list fails", async () => {
    inboxList.mockRejectedValueOnce(new Error("socket down"));
    const { container } = render(<AgentInboxCommand />);
    const empty = await vi.waitFor(() => {
      const view = emptyViews(container)[0];
      if (!view) throw new Error("no empty view yet");
      return view;
    });
    expect(empty.getAttribute("data-title")).toBe(
      "E1005 · Daemon socket unavailable",
    );
  });

  it("keeps the honest empty queue copy when the inbox is clear", async () => {
    inboxList.mockResolvedValueOnce({
      items: [],
      counts: { new: 0, seen: 0, snoozed: 0 },
    });
    const { container } = render(<AgentInboxCommand />);
    const empty = await vi.waitFor(() => {
      const view = emptyViews(container)[0];
      if (!view) throw new Error("no empty view yet");
      return view;
    });
    expect(empty.getAttribute("data-title")).toBe("Nothing needs you");
  });
});

describe("M125 A2 — search sessions distinguishes failure from empty", () => {
  it("renders the coded failure in-list when the session list fails", async () => {
    listSessions.mockRejectedValueOnce(new Error("socket down"));
    getDashboard.mockRejectedValueOnce(new Error("socket down"));
    const { container } = render(<SearchSessionsCommand />);
    const empty = await vi.waitFor(() => {
      const view = emptyViews(container)[0];
      if (!view) throw new Error("no empty view yet");
      return view;
    });
    expect(empty.getAttribute("data-title")).toBe(
      "E1005 · Daemon socket unavailable",
    );
  });

  it("explains the no-sessions-yet state before any query narrows it", async () => {
    listSessions.mockResolvedValueOnce([]);
    getDashboard.mockResolvedValueOnce({ projects: [] });
    const { container } = render(<SearchSessionsCommand />);
    const empty = await vi.waitFor(() => {
      const view = emptyViews(container)[0];
      if (!view) throw new Error("no empty view yet");
      return view;
    });
    expect(empty.getAttribute("data-title")).toBe(
      "No AI agent sessions yet",
    );
  });
});

describe("M125 A2 — switch workspace distinguishes failure from empty", () => {
  it("renders the coded failure in-list when the dashboard fetch fails", async () => {
    getDashboard.mockRejectedValueOnce(new Error("socket down"));
    const { container } = render(<SwitchWorkspaceCommand />);
    const empty = await vi.waitFor(() => {
      const view = emptyViews(container)[0];
      if (!view) throw new Error("no empty view yet");
      return view;
    });
    expect(empty.getAttribute("data-title")).toBe(
      "E1005 · Daemon socket unavailable",
    );
  });

  it("explains the no-workspaces first run instead of a no-match miss", async () => {
    getDashboard.mockResolvedValueOnce({ projects: [] });
    const { container } = render(<SwitchWorkspaceCommand />);
    const empty = await vi.waitFor(() => {
      const view = emptyViews(container)[0];
      if (!view) throw new Error("no empty view yet");
      return view;
    });
    expect(empty.getAttribute("data-title")).toBe("No repositories yet");
  });
});
