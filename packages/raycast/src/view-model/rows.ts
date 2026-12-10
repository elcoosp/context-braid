import { Color, Icon, type Image, type List } from "@raycast/api";
import type { MergedPr, ProjectWorkspace, TabContextPayload } from "@context-braid/client";
import { i18n } from "../i18n";
import { browserBadge, editorMeta } from "../brandIcons";
import { isEditorTab } from "../lib/tabRole";
import { formatRelativeAge } from "./ages";
import { detectRole } from "./roles";
import { statusMeta } from "./status";
import { extractCleanIntent, extractWorkingAction } from "./titles";

/**
 * Row-level cockpit view-models (M101 T1 — extracted from the cockpit, M101
 * T4: behaviour identical). Everything the `SessionItem` component renders
 * is computed here as a pure function so the component stays a thin,
 * memoizable shell and the logic is unit-testable (INV-04-friendly: the
 * models derive from the reference-stable dashboard data).
 */

export type StatusFilter = "all" | "attention" | "working" | "editor";

/** Filters each project's tabs by the cockpit's status filter, dropping projects without matching tabs. */
export function filterProjects(
  projects: ProjectWorkspace[],
  filter: StatusFilter,
): ProjectWorkspace[] {
  return projects
    .map((proj) => ({
      ...proj,
      tabs: proj.tabs.filter((t) => {
        if (filter === "attention")
          return t.status === "needs_attention" || t.status === "completed";
        if (filter === "working") return t.status === "working";
        if (filter === "editor") return isEditorTab(t.browser);
        return true;
      }),
    }))
    .filter((proj) => proj.tabs.length > 0);
}

/** The section subtitle: branch, dirty-file count, window count and mute remainder. */
export function sectionSubtitle(
  proj: ProjectWorkspace,
  nowMs: number = Date.now(),
): string {
  const dirtyLabel =
    proj.dirty_files > 0
      ? i18n._({
          id: "oPhHLf",
          message: "{0, plural, one {# modified} other {# modified}}",
          values: {
            0: proj.dirty_files,
          },
        })
      : i18n._({
          id: "tcceNK",
          message: "clean",
        });
  const windowsLabel = i18n._({
    id: "qvv8aA",
    message: "{0, plural, one {# window} other {# windows}}",
    values: {
      0: proj.tabs.length,
    },
  });
  const mutedRemainingMin =
    (proj.muted_until_ms ?? 0) > nowMs
      ? Math.max(1, Math.ceil(((proj.muted_until_ms ?? 0) - nowMs) / 60000))
      : 0;
  const mutedLabel =
    mutedRemainingMin > 0
      ? i18n._({
          id: "8gx77c",
          message: "Muted {mutedRemainingMin}m",
          values: {
            mutedRemainingMin: mutedRemainingMin,
          },
        })
      : "";
  const sectionParts = [
    proj.git_branch ? `⎇ ${proj.git_branch}` : "",
    dirtyLabel,
    windowsLabel,
    mutedLabel,
  ].filter(Boolean);
  return sectionParts.join("  •  ");
}

/** Everything a `SessionItem` renders, computed once per (project, tab). */
export interface SessionRowViewModel {
  /** Stable React key: `browser-window-tab`. */
  key: string;
  /** True when the tab is an editor window (INV-04-stable per tab). */
  isEditor: boolean;
  role: { name: string; icon: Image.ImageLike };
  meta: { label: string; color: Color };
  browser: { icon: Image.ImageLike; label: string };
  workingAction: string;
  taskDetail: string;
  /** The row subtitle — working action or task intent, truncated to 26 chars. */
  subtitle: string;
  age: string;
  keywords: string[];
  accessories: List.Item.Accessory[];
  latestPr: MergedPr | null;
  commits30d: number;
  /** The favorite editor's display label and icon ("Open in {0}" action). */
  editorLabel: string;
  editorIcon: Image.ImageLike;
}

/** Builds the per-session row view model. */
export function sessionRowViewModel(
  proj: ProjectWorkspace,
  tab: TabContextPayload,
  opts: { showDetail: boolean; nowMs?: number },
): SessionRowViewModel {
  const nowMs = opts.nowMs ?? Date.now();
  const role = detectRole(tab, proj.favorite_editor);
  const meta = statusMeta(tab);
  const bBadge = browserBadge(tab.browser, proj.favorite_editor);
  const favEditor = editorMeta(proj.favorite_editor);
  const workingAction = extractWorkingAction(tab);
  const taskDetail = extractCleanIntent(
    tab.title,
    proj.repo_name,
    role.name === "Google AI",
  );
  const rawRowSub = workingAction || taskDetail;
  const rowSubtitle =
    rawRowSub.length <= 26 ? rawRowSub : `${rawRowSub.slice(0, 25).trimEnd()}…`;
  const age = formatRelativeAge(tab.updated_at_ms, nowMs);

  const accessories: List.Item.Accessory[] = [];
  if (age && !opts.showDetail) {
    accessories.push({
      text: age,
      tooltip: i18n._({
        id: "4AKv0-",
        message: "Last activity",
      }),
    });
  }
  if (tab.incognito) {
    accessories.push({
      icon: {
        source: Icon.EyeDisabled,
        tintColor: Color.SecondaryText,
      },
      tooltip: i18n._({
        id: "t1Asbz",
        message: "Private window",
      }),
    });
  }
  // M37 T2: degraded canaries surface as a subtle warning; blind already
  // replaces the status badge above.
  if (tab.adapter_health?.state === "degraded") {
    accessories.push({
      icon: {
        source: Icon.Warning,
        tintColor: Color.Orange,
      },
      tooltip: i18n._({
        id: "m37DegradedTooltip",
        message: "Adapter degraded",
      }),
    });
  }
  accessories.push({ icon: bBadge.icon, tooltip: bBadge.label });
  accessories.push({
    tag: { value: meta.label, color: meta.color },
  });

  return {
    key: `${tab.browser}-${tab.window_id}-${tab.tab_id}`,
    isEditor: isEditorTab(tab.browser),
    role,
    meta,
    browser: bBadge,
    workingAction,
    taskDetail,
    subtitle: rowSubtitle,
    age,
    keywords: [
      proj.repo_name,
      proj.git_branch,
      proj.last_commit_sha,
      proj.last_commit_msg,
      role.name,
      tab.browser,
      workingAction,
      taskDetail,
      meta.label,
    ],
    accessories,
    latestPr: proj.recent_prs?.at(0) ?? null,
    commits30d: (proj.commit_sparkline ?? []).reduce((a, b) => a + b, 0),
    editorLabel: favEditor.label,
    editorIcon: favEditor.icon,
  };
}
