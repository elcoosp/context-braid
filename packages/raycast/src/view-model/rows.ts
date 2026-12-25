import { Color, Icon, type Image, type List } from "@raycast/api";
import type {
  MergedPr,
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";
import { i18n } from "../i18n";
import { SESSION_GLYPHS } from "../designTokens.gen";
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
 *
 * M104 (`docs/milestones/M104.md`) removes the 26-char subtitle squeeze
 * (§Why: "rows show truncated 26-char subtitles"): session intents survive
 * to 60 characters before the ellipsis, and the full text stays in the
 * tooltip (T3: meaningful tooltips). The repo-level header line moved to
 * `view-model/repoHeader` (T1: repo data once, on the section header).
 */

export type StatusFilter = "all" | "attention" | "working" | "editor";

/**
 * The cockpit search-dropdown options (extracted from `index.tsx` to keep
 * the M101 A1 line budget). The i18n ids are the catalog's explicit ids.
 */
export const FILTER_OPTIONS: Array<{
  value: StatusFilter;
  id: string;
  message: string;
  icon: Icon;
}> = [
  {
    value: "all",
    id: "dKqrLj",
    message: "All contexts",
    icon: Icon.AppWindowGrid2x2,
  },
  {
    value: "attention",
    id: "J9_E9D",
    message: "Alerts & Ready ZIPs",
    icon: Icon.Bell,
  },
  // M123 A1: the generating filter's clock rides the generated table's
  // stale glyph (the same shape, token-sourced).
  {
    value: "working",
    id: "0uESxc",
    message: "Generating",
    icon: SESSION_GLYPHS.stale.icon,
  },
  { value: "editor", id: "qFAOGF", message: "Open editors", icon: Icon.Code },
];

/** The row-subtitle squeeze the M104 design refresh widens. */
const SUBTITLE_MAX_CHARS = 60;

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
  /** The row subtitle — working action or task intent, truncated to 60 chars (M104). */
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
    rawRowSub.length <= SUBTITLE_MAX_CHARS
      ? rawRowSub
      : `${rawRowSub.slice(0, SUBTITLE_MAX_CHARS - 1).trimEnd()}…`;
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
  // replaces the status badge above. M123 A2: the warning glyph + amber
  // ride the generated token table.
  if (tab.adapter_health?.state === "degraded") {
    accessories.push({
      icon: {
        source: SESSION_GLYPHS.degraded.icon,
        tintColor: SESSION_GLYPHS.degraded.tintColor,
      },
      tooltip: i18n._({
        id: "m37DegradedTooltip",
        message: "Adapter degraded",
      }),
    });
  }
  accessories.push({ icon: bBadge.icon, tooltip: bBadge.label });
  // M104 T3 (no color-only meaning): the status tag keeps its text label
  // and repeats it in a tooltip so screen readers carry the state too.
  accessories.push({
    tag: { value: meta.label, color: meta.color },
    tooltip: meta.label,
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
