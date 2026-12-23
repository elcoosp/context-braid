/**
 * M24 T2 — M6-schema fixtures shared across TypeScript packages.
 *
 * Builders produce complete `ProjectWorkspace` / `TabContextPayload` /
 * `DashboardPayload` values that **validate against the generated zod
 * validators** (`@context-braid/client`), so tests assemble payloads by
 * overriding only the fields they care about and never drift from the
 * wire schema. The fixtures test asserts validator parity (the same gate
 * the Rust goldens use, M24 T1).
 */
import type {
  AgentStatus,
  DashboardPayload,
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";
import {
  dashboardPayloadSchema,
  projectWorkspaceSchema,
  tabContextPayloadSchema,
} from "@context-braid/client";

const BASE_EPOCH_MS = 1_700_000_000_000;

/** A complete agent-tab payload; override any field via `overrides`. */
export function tabContextFixture(
  overrides: Partial<TabContextPayload> = {},
): TabContextPayload {
  const fixture: TabContextPayload = {
    browser: "chromium",
    window_id: 1,
    tab_id: 10,
    opener_tab_id: null,
    incognito: false,
    url: "https://chat.example.com/c/session-10",
    title: "Session 10",
    context_snippet: "",
    status: "working",
    is_focused: false,
    window_bounds: null,
    updated_at_ms: BASE_EPOCH_MS,
    ...overrides,
  };
  const parsed = tabContextPayloadSchema.safeParse(fixture);
  if (!parsed.success) {
    throw new Error(
      `tabContextFixture does not satisfy the M6 schema: ${parsed.error.message}`,
    );
  }
  return fixture;
}

/** A complete project workspace with the given tabs; `repoIndex` keeps
 * multi-repo fixtures distinct and stable. */
export function projectWorkspaceFixture(
  overrides: Partial<ProjectWorkspace> & { repoIndex?: number } = {},
): ProjectWorkspace {
  const { repoIndex = 1, ...rest } = overrides;
  const name = rest.repo_name ?? `repo-${String(repoIndex).padStart(3, "0")}`;
  const fixture: ProjectWorkspace = {
    repo_name: name,
    repo_path: `/code/${name}`,
    git_branch: "main",
    dirty_files: 0,
    favorite_editor: "zed",
    last_commit_sha: `f${String(repoIndex).padStart(7, "0")}ace`,
    last_commit_msg: `Commit on ${name}`,
    last_commit_ts: BASE_EPOCH_MS + repoIndex,
    commit_sparkline: [1, 2, 3, 2, 1],
    sparkline_png_path: `/charts/${name}.png`,
    sparkline_png_path_dark: "",
    repo_url: `https://git.example.com/${name}`,
    recent_prs: [],
    main_ci_status: "passing",
    tabs: [],
    has_alert: false,
    ...rest,
  };
  const parsed = projectWorkspaceSchema.safeParse(fixture);
  if (!parsed.success) {
    throw new Error(
      `projectWorkspaceFixture does not satisfy the M6 schema: ${parsed.error.message}`,
    );
  }
  return fixture;
}

/** A dashboard with `count` workspaces (one focused tab each). */
export function dashboardFixture(
  count = 2,
  status: AgentStatus = "working",
): DashboardPayload {
  const projects = Array.from({ length: count }, (_, index) =>
    projectWorkspaceFixture({
      repoIndex: index + 1,
      tabs: [
        tabContextFixture({
          tab_id: (index + 1) * 10,
          status,
          is_focused: true,
        }),
      ],
    }),
  );
  const fixture: DashboardPayload = { projects };
  const parsed = dashboardPayloadSchema.safeParse(fixture);
  if (!parsed.success) {
    throw new Error(
      `dashboardFixture does not satisfy the M6 schema: ${parsed.error.message}`,
    );
  }
  return fixture;
}
