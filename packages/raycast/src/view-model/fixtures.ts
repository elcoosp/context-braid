import type {
  MergedPr,
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";

/**
 * Deterministic dashboard fixtures shared by the view-model and component
 * suites (M101 T4). The shapes mirror `ProjectWorkspace`/`TabContextPayload`
 * from `@context-braid/client` (M6) — hand-copied field shapes are exactly
 * what M101 removes from the cockpit.
 */
export const NOW_MS = 1_700_000_040_000;

export function makeTab(
  overrides: Partial<TabContextPayload> = {},
): TabContextPayload {
  return {
    browser: "chrome",
    window_id: 11,
    tab_id: 21,
    opener_tab_id: null,
    incognito: false,
    url: "https://chat.z.ai/c/1",
    title: "Fix the login redirect",
    context_snippet: "",
    status: "working",
    is_focused: false,
    window_bounds: null,
    updated_at_ms: NOW_MS - 45_000,
    adapter_health: null,
    ...overrides,
  };
}

export function makeProject(
  overrides: Partial<ProjectWorkspace> = {},
): ProjectWorkspace {
  return {
    repo_name: "context-braid",
    repo_path: "/Users/alice/Dev/context-braid",
    git_branch: "main",
    dirty_files: 0,
    favorite_editor: "zed",
    last_commit_sha: "abc1234",
    last_commit_msg: "feat: add the streaming seam",
    last_commit_ts: Math.floor((NOW_MS - 7_200_000) / 1000),
    commit_sparkline: [2, 5, 3],
    sparkline_png_path: "/tmp/spark.png",
    sparkline_png_path_dark: "",
    repo_url: "https://github.com/elcoosp/context-braid",
    recent_prs: [],
    main_ci_status: "success",
    tabs: [],
    has_alert: false,
    ...overrides,
  };
}

export function makePr(overrides: Partial<MergedPr> = {}): MergedPr {
  return {
    number: 42,
    title: "Add the matching engine",
    url: "https://github.com/elcoosp/context-braid/pull/42",
    ...overrides,
  };
}
