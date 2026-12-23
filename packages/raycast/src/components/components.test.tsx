/// <reference lib="dom" />
// @vitest-environment jsdom
import { createElement } from "react";
import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Color } from "@raycast/api";
import {
  __renderCounts,
  __resetRaycastMock,
} from "@context-braid/testkit/raycast-api";
import { RepoSection } from "./RepoSection";
import { SessionItem } from "./SessionItem";
import type { SessionActions } from "./ActionsPanel";
import { sessionRowViewModel } from "../view-model/rows";
import { NOW_MS, makeProject, makeTab } from "../view-model/fixtures";
import type { ProjectWorkspace } from "@context-braid/client";

/**
 * M101 T4 — snapshot tests for the list rendering plus the M101 A2
 * render-cost harness:
 *
 *   "A2. Render cost per update reduced ≥ 3× measured with a React
 *    profiler harness."
 *
 * The harness renders the memoized section/item tree and a non-memoized
 * monolith reference over the same 5×3 dashboard, applies a one-project
 * update, and counts `List.Item` invocations through the testkit mock's
 * render counters. The memoized tree must stay at or below one third of
 * the monolith's count (15 rows → ≤ 5 renders).
 *
 * The relative-age labels in the snapshots (`ages.ts` defaults to
 * `Date.now()`) are clock-dependent, so the suite freezes the system time:
 * the snapshots stay byte-stable on every machine and in CI instead of
 * drifting with the wall clock.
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

function makeActions(): SessionActions {
  return {
    focusTab: vi.fn(),
    runDaemonAction: vi.fn(async (_label: string, run: () => Promise<void>) => {
      await run();
    }),
    cycleProject: vi.fn(async () => undefined),
    jumpNextAlert: vi.fn(async () => undefined),
    openInEditor: vi.fn(async () => undefined),
    openTerminal: vi.fn(async () => undefined),
    toggleMute: vi.fn(),
    copyDropPrompt: vi.fn(async () => undefined),
    toggleDetail: vi.fn(),
    pairFormTarget: createElement("div", { "data-testid": "pair-form-target" }),
    muteMinutes: 30,
    showDetail: true,
  };
}

function makeDashboard(): ProjectWorkspace[] {
  return Array.from({ length: 5 }, (_, p) =>
    makeProject({
      repo_name: `repo-${p}`,
      repo_path: `/Users/alice/Dev/repo-${p}`,
      tabs: Array.from({ length: 3 }, (_, t) =>
        makeTab({
          browser: "chrome",
          window_id: p + 1,
          tab_id: t + 1,
          url: "https://chat.z.ai/c/1",
          title: `Task ${p}-${t}`,
          status: "working",
          context_snippet: "Refactor auth — writing tests",
        }),
      ),
    }),
  );
}

describe("M101 T4 — cockpit component rendering", () => {
  it("renders a repository section with stable keys and badges (snapshot)", () => {
    const proj = makeProject({
      repo_name: "context-braid",
      git_branch: "main",
      dirty_files: 3,
      muted_until_ms: NOW_MS + 10 * 60_000,
      tabs: [
        makeTab({
          status: "working",
          context_snippet: "Refactor auth — writing tests",
        }),
        makeTab({ status: "needs_attention", tab_id: 22, incognito: true }),
        makeTab({
          status: "completed",
          tab_id: 23,
          adapter_health: {
            adapter_id: "zai",
            state: "degraded",
            failed_checks: ["selector"],
          },
        }),
      ],
    });
    const { container } = render(
      <RepoSection
        proj={proj}
        actions={makeActions()}
        showDetail={false}
        nowMs={NOW_MS}
      />,
    );

    const items = container.querySelectorAll(
      '[data-testid="raycast-list-item"]',
    );
    expect(items.length).toBe(3);
    expect(
      container
        .querySelector('[data-testid="raycast-list-section"]')
        ?.getAttribute("data-title"),
    ).toBe("context-braid");
    expect(container).toMatchSnapshot();
  });

  it("renders the session detail pane metadata (snapshot)", () => {
    const proj = makeProject({ dirty_files: 0 });
    const tab = makeTab({
      status: "working",
      context_snippet: "Refactor auth — writing tests",
    });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    const { container } = render(
      <SessionItem proj={proj} tab={tab} row={row} actions={makeActions()} />,
    );
    expect(container).toMatchSnapshot();
    // M104: the git tag list moved to the section header — the session
    // metadata (browser, status, adapter health, age) is what remains.
    expect(
      container.querySelectorAll('[data-testid="raycast-list-metadata-tag"]')
        .length,
    ).toBeGreaterThanOrEqual(3);
  });
});

describe("M101 A2 — render cost per update (React render-count harness)", () => {
  function countListItems(fn: () => void): number {
    const before = __renderCounts()["List.Item"] ?? 0;
    fn();
    return (__renderCounts()["List.Item"] ?? 0) - before;
  }

  it("re-renders only the updated section through the memoized tree (≤ N/3)", () => {
    __resetRaycastMock();
    const dashboard = makeDashboard();
    const actions = makeActions();
    const { rerender } = render(
      <>
        {dashboard.map((proj) => (
          <RepoSection
            key={proj.repo_name}
            proj={proj}
            actions={actions}
            showDetail={true}
          />
        ))}
      </>,
    );
    // Initial mount: all 15 rows render.
    expect(__renderCounts()["List.Item"]).toBe(15);

    // Update: only repo-0's first tab changes status; the other projects
    // keep their object references (INV-04 reference stability).
    const updated = dashboard.map((proj, index) =>
      index === 0
        ? {
            ...proj,
            tabs: proj.tabs.map((tab, t) =>
              t === 0 ? { ...tab, status: "needs_attention" as const } : tab,
            ),
          }
        : proj,
    );

    const memoizedRenders = countListItems(() =>
      rerender(
        <>
          {updated.map((proj) => (
            <RepoSection
              key={proj.repo_name}
              proj={proj}
              actions={actions}
              showDetail={true}
            />
          ))}
        </>,
      ),
    );
    expect(memoizedRenders).toBeLessThanOrEqual(5);
    expect(memoizedRenders).toBe(3);
  });

  it("monolith reference re-renders every row for the same update (baseline)", () => {
    __resetRaycastMock();
    const dashboard = makeDashboard();
    const actions = makeActions();

    function Monolith({ projects }: { projects: ProjectWorkspace[] }) {
      return (
        <>
          {projects.map((proj) => (
            <section key={proj.repo_name}>
              {proj.tabs.map((tab) => (
                <SessionItem
                  key={`${tab.browser}-${tab.window_id}-${tab.tab_id}`}
                  proj={proj}
                  tab={tab}
                  row={{
                    key: `${tab.browser}-${tab.window_id}-${tab.tab_id}`,
                    isEditor: false,
                    role: { name: "Z.ai", icon: "brand-zai.png" },
                    meta: { label: "Working", color: Color.Blue },
                    browser: { label: "Chrome", icon: "brand-chrome.png" },
                    workingAction: "",
                    taskDetail: "",
                    subtitle: "",
                    age: "",
                    keywords: [],
                    accessories: [],
                    latestPr: null,
                    commits30d: 0,
                    editorLabel: "Zed",
                    editorIcon: "brand-zed.png",
                  }}
                  actions={actions}
                />
              ))}
            </section>
          ))}
        </>
      );
    }

    const { rerender } = render(<Monolith projects={dashboard} />);
    expect(__renderCounts()["List.Item"]).toBe(15);

    const updated = dashboard.map((proj, index) =>
      index === 0
        ? {
            ...proj,
            tabs: proj.tabs.map((tab, t) =>
              t === 0 ? { ...tab, status: "needs_attention" as const } : tab,
            ),
          }
        : proj,
    );

    const baselineRenders = countListItems(() =>
      rerender(<Monolith projects={updated} />),
    );
    // The pre-M101 monolith re-renders every row on any update: 15 renders.
    expect(baselineRenders).toBe(15);
  });
});
