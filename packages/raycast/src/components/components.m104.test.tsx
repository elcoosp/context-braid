/// <reference lib="dom" />
// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetRaycastMock } from "@context-braid/testkit/raycast-api";
import { DetailPane } from "./DetailPane";
import { RepoSection } from "./RepoSection";
import { SessionItem } from "./SessionItem";
import { makeActions } from "./components.test-helpers";
import { sessionRowViewModel } from "../view-model/rows";
import { buildTurnTimelineMarkdown } from "../view-model/turnTimeline";
import { NOW_MS, makePr, makeProject, makeTab } from "../view-model/fixtures";

/**
 * M104 T1/T3 component contracts (`docs/milestones/M104.md`), quoted for
 * plan-fidelity:
 *
 * > **T1.** Section per repo (header accessories: branch, dirty,
 * > ahead/behind, CI, PR) and items per session; detail shows turn
 * > timeline, artifact list and context actions.
 * > **T3.** Accessibility: meaningful titles/tooltips, no color-only
 * > meaning.
 *
 * The repo-level git data rides the section header exactly once, as
 * labelled text; the per-tab detail turns session-centric (turn timeline +
 * artifact counts) instead of repeating it.
 */
beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-01-01T12:00:00Z"));
});

afterEach(() => {
  cleanup();
  __resetRaycastMock();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("M104 T1/T3 — repo header accessories and session-centric detail", () => {
  it("carries the repo-level accessories on the section header, exactly once", () => {
    const proj = makeProject({
      repo_name: "context-braid",
      git_branch: "main",
      dirty_files: 3,
      main_ci_status: "success",
      recent_prs: [makePr()],
      tabs: [makeTab(), makeTab({ tab_id: 22 })],
    });
    const { container } = render(
      <RepoSection
        proj={proj}
        actions={makeActions()}
        showDetail={false}
        nowMs={NOW_MS}
      />,
    );
    const section = container.querySelector(
      '[data-testid="raycast-list-section"]',
    );
    // T1: "Section per repo (header accessories: branch, dirty, … CI, PR)"
    // — labelled text, never colour alone (T3).
    expect(section?.getAttribute("data-subtitle")).toBe(
      "⎇ main  •  3 modified  •  CI passing  •  PR #42  •  2 windows",
    );
  });

  it("shows the turn timeline in the detail and stops repeating Git metadata per row", () => {
    const proj = makeProject({
      main_ci_status: "success",
      recent_prs: [makePr()],
    });
    const tab = makeTab({
      status: "working",
      context_snippet: "Refactor auth — writing tests",
    });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    const timeline = buildTurnTimelineMarkdown(
      [
        {
          id: "web:zai|default|conv-1",
          kind: "web",
          agent_id: "zai",
          conversation_id: "conv-1",
          repo: "context-braid",
          started_at_ms: NOW_MS - 3_600_000,
          last_activity_ms: NOW_MS - 60_000,
          status: "live",
          turn_count: 4,
          artifact_count: 1,
          archived: false,
        },
      ],
      { nowMs: NOW_MS },
    );
    const { container } = render(
      <SessionItem
        proj={proj}
        tab={tab}
        row={row}
        actions={makeActions()}
        timelineMarkdown={timeline}
      />,
    );
    const md =
      container
        .querySelector('[data-testid="raycast-list-detail"]')
        ?.getAttribute("data-markdown") ?? "";
    // T1: "detail shows turn timeline, artifact list and context actions".
    expect(md).toContain("Turn Timeline");
    expect(md).toContain("4 turns");
    expect(md).toContain("1 artifact");
    // The per-row Git repetition is gone: the repo header carries it now.
    expect(container.querySelector('[data-title="Git"]')).toBeNull();
    expect(md).not.toContain("3 modified");
    // The PR block moved to the header accessory, out of every row.
    expect(md).not.toContain("Recently Merged PRs");
    // The repo title no longer repeats inside the detail markdown — it is
    // the section title already.
    expect(md).not.toContain("## context-braid");
  });

  it("omits the timeline section until the first summaries fetch lands", () => {
    const proj = makeProject();
    const tab = makeTab({ status: "idle" });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    const { container } = render(
      <SessionItem proj={proj} tab={tab} row={row} actions={makeActions()} />,
    );
    const md =
      container
        .querySelector('[data-testid="raycast-list-detail"]')
        ?.getAttribute("data-markdown") ?? "";
    expect(md).not.toContain("Turn Timeline");
    expect(md).not.toContain("Session history unavailable");
  });
});

/**
 * M104 T2 (`docs/milestones/M104.md`): "Retina/dark-mode charts from the
 * graphics service (M109, integrated when it lands)". The component edge
 * reads Raycast's `environment.appearance` and renders the variant the
 * M109 `GraphicsService` produced for that appearance — the dark variant
 * rides the wire additively (`sparkline_png_path_dark`), and an empty
 * value (an older daemon) falls back to the light chart honestly.
 */
describe("M104 T2 — appearance-aware chart in the detail pane", () => {
  it("renders the dark chart when Raycast runs in dark appearance", () => {
    __resetRaycastMock({ environment: { appearance: "dark" } });
    const proj = makeProject({
      sparkline_png_path: "/tmp/cache/light.png",
      sparkline_png_path_dark: "/tmp/cache/dark.png",
    });
    const tab = makeTab({ status: "idle" });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    const { container } = render(
      <DetailPane proj={proj} tab={tab} row={row} timelineMarkdown={null} />,
    );
    const md =
      container
        .querySelector('[data-testid="raycast-list-detail"]')
        ?.getAttribute("data-markdown") ?? "";
    expect(md).toContain("![](file:///tmp/cache/dark.png)");
    expect(md).not.toContain("/tmp/cache/light.png");
  });

  it("renders the light chart when Raycast runs in light appearance", () => {
    __resetRaycastMock({ environment: { appearance: "light" } });
    const proj = makeProject({
      sparkline_png_path: "/tmp/cache/light.png",
      sparkline_png_path_dark: "/tmp/cache/dark.png",
    });
    const tab = makeTab({ status: "idle" });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    const { container } = render(
      <DetailPane proj={proj} tab={tab} row={row} timelineMarkdown={null} />,
    );
    const md =
      container
        .querySelector('[data-testid="raycast-list-detail"]')
        ?.getAttribute("data-markdown") ?? "";
    expect(md).toContain("![](file:///tmp/cache/light.png)");
  });
});
