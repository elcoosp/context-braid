/// <reference lib="dom" />
// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { __resetRaycastMock } from "@context-braid/testkit/raycast-api";
import { FailureState } from "./FailureState";
import { STATES_GUIDE_URL } from "../lib/docsLinks";

/**
 * M125 T1/A2 (`docs/milestones/M125.md`) — "design and implement each with
 * illustration, text, primary action, and link to docs" and "No view can
 * render an empty blank area without explanation". A fetch failure must
 * never collapse into the honest-empty view: the in-list failure state
 * carries the M102 coded failure (code id + catalogue remedy), a Retry
 * action, the cockpit launcher and the states-catalogue docs link.
 */
afterEach(() => {
  cleanup();
  __resetRaycastMock();
  vi.restoreAllMocks();
});

const failure = {
  code: 1005,
  codeId: "E1005",
  title: "Daemon socket unavailable",
  remedy: "Start the daemon with `braid daemon`, then retry. (socket down)",
};

function handlers() {
  return { onRetry: vi.fn(), onOpenCockpit: vi.fn() };
}

describe("M125 T1 — FailureState rendering", () => {
  it("renders the coded failure with its remedy instead of a blank list", () => {
    const { container } = render(
      <FailureState failure={failure} handlers={handlers()} />,
    );
    const empty = container.querySelector('[data-testid="raycast-list-empty"]');
    expect(empty).toBeDefined();
    expect(empty?.getAttribute("data-title")).toBe(
      "E1005 · Daemon socket unavailable",
    );
    expect(empty?.getAttribute("data-description")).toContain("braid daemon");
  });

  it("offers retry, cockpit and docs-link remedies as actions", () => {
    const onRetry = vi.fn();
    const { container } = render(
      <FailureState
        failure={failure}
        handlers={{ onRetry, onOpenCockpit: vi.fn() }}
      />,
    );
    const titles = Array.from(
      container.querySelectorAll('[data-testid="raycast-action"]'),
    ).map((action) => action.getAttribute("data-title"));
    expect(titles).toContain("Retry Now");
    expect(titles).toContain("Open Project Cockpit");
    const docs = container.querySelector('[data-testid="raycast-action-open"]');
    expect(docs?.getAttribute("data-url")).toBe(STATES_GUIDE_URL);
  });

  it("keeps the failure snapshot honest (code id, remedy, actions)", () => {
    const { container } = render(
      <FailureState failure={failure} handlers={handlers()} />,
    );
    expect(container).toMatchSnapshot();
  });
});
