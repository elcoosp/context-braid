/// <reference lib="dom" />
// @vitest-environment jsdom
import { createElement } from "react";
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { __resetRaycastMock } from "@context-braid/testkit/raycast-api";
import { EmptyState } from "./EmptyState";
import { classifyCockpitState } from "../view-model/emptyStates";

/**
 * M102 T3 — each distinct empty state renders its own title, explanation
 * and primary action (snapshots pin the copy).
 */
afterEach(() => {
  cleanup();
  __resetRaycastMock();
  vi.restoreAllMocks();
});

function handlers() {
  return {
    onInstall: vi.fn(),
    onRetry: vi.fn(),
    onPair: vi.fn(),
    onCopyReposAdd: vi.fn(),
    onCopyDoctor: vi.fn(),
    pairFormTarget: createElement("div", { "data-testid": "pair-form-target" }),
  };
}

describe("M102 T3 — EmptyState rendering", () => {
  it.each([
    {
      name: "daemon_missing",
      input: { status: "down", projects: [], wasLive: false, error: null },
    },
    {
      name: "daemon_stopped",
      input: { status: "down", projects: [], wasLive: true, error: null },
    },
    {
      name: "no_repos",
      input: { status: "live", projects: [], wasLive: true, error: null },
    },
    {
      name: "no_sessions",
      input: {
        status: "live",
        projects: [{ repo_name: "r", tabs: [] }],
        wasLive: true,
        error: null,
      },
    },
    {
      name: "permissions_missing",
      input: {
        status: "down",
        projects: [],
        wasLive: true,
        error: { code: 2003 },
      },
    },
    {
      name: "recovering",
      input: { status: "stale", projects: [], wasLive: true, error: null },
    },
  ])("renders the $name state snapshot", ({ name, input }) => {
    const classified = classifyCockpitState(input as never);
    expect(classified.kind).toBe(name);
    const { container } = render(
      <EmptyState state={classified} handlers={handlers()} />,
    );
    expect(container).toMatchSnapshot();
  });

  it("wires the daemon-missing primary action to install", () => {
    const state = classifyCockpitState({
      status: "down",
      projects: [],
      wasLive: false,
      error: null,
    });
    const { container } = render(
      <EmptyState state={state} handlers={handlers()} />,
    );
    const empty = container.querySelector('[data-testid="raycast-list-empty"]');
    expect(empty).toBeDefined();
    // The primary action is the first Action in the empty view's panel.
    const action = container.querySelector('[data-testid="raycast-action"]');
    expect(action?.getAttribute("data-title")).toContain("Install");
  });
});
