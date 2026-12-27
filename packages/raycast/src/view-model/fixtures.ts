import type {
  MergedPr,
  ProjectWorkspace,
  QueueListResult,
  QueueViewResult,
  ReviewQueueItem,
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

/** The M159 review-queue fixtures: the wire shapes mirrored from
 * `crates/braid-model/src/review_queue.rs`, in the daemon's focus → CI →
 * age spirit (the ordering itself is the daemon's; fixtures only pin the
 * projections). */
export const QUEUE_NOW = 1_760_000_000_000;

export function makeQueueItem(
  i: number,
  overrides: Partial<ReviewQueueItem> = {},
): ReviewQueueItem {
  return {
    artifact_id: `art-0123456789abcdef-${String(i).padStart(2, "0")}`,
    name: `demo--fix-${i}.zip`,
    kind: "archive",
    state: "inspected",
    repo: `/work/demo-${i % 3}`,
    branch: `braid/apply-${i}`,
    review_status: null,
    safety_verdict: i % 4 === 0 ? "suspicious" : "clean",
    created_at_ms: QUEUE_NOW - i * 60_000,
    focused: i === 0,
    ci: i % 3 === 0 ? "failing" : i % 3 === 1 ? "passing" : "unknown",
    ...overrides,
  };
}

export const makeQueueItems = (n: number): ReviewQueueItem[] =>
  Array.from({ length: n }, (_, i) => makeQueueItem(i));

export function queueListResult(items: ReviewQueueItem[]): QueueListResult {
  return {
    items,
    counts: {
      queued: items.length,
      focused: items.filter((x) => x.focused).length,
      failing: items.filter((x) => x.ci === "failing").length,
    },
  };
}

/** The failing ids in the daemon's order (the batch fold's expectation). */
export const failingQueueIds = (items: ReviewQueueItem[]): string[] =>
  items.filter((x) => x.ci === "failing").map((x) => x.artifact_id);

export function queueViewFor(id: string): QueueViewResult {
  return {
    item:
      makeQueueItems(10).find((x) => x.artifact_id === id) ?? makeQueueItem(0),
    artifact: null,
    review: {
      status: "passed",
      summary: "5 checks passed",
      first_failure: null,
      duration_ms: 41_000,
      reviewed_ms: 120_000,
    },
    diff: {
      stats: { files_changed: 6, additions: 120, deletions: 40 },
      from_tree: "base",
      to_tree: "head",
    },
    timebox_budget_ms: 600_000,
  };
}

/** The per-id `queue.decide` outcomes a command suite scripts: the ids in
 * request order, all accepted unless `refusedIndex` names the odd one out. */
export function makeQueueOutcomes(
  ids: string[],
  decision: "apply" | "discard" | "run_tests",
  refusedIndex = -1,
  refusedDetail = "the store refused",
  acceptedDetail = "discarded",
): Array<{ id: string; decision: string; accepted: boolean; detail: string }> {
  return ids.map((id, i) => ({
    id,
    decision,
    accepted: i !== refusedIndex,
    detail: i !== refusedIndex ? acceptedDetail : refusedDetail,
  }));
}
