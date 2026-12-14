import { memo, useMemo } from "react";
import { List } from "@raycast/api";
import type { ProjectWorkspace } from "@context-braid/client";
import { SessionItem } from "./SessionItem";
import type { SessionActions } from "./ActionsPanel";
import { sessionRowViewModel } from "../view-model/rows";
import { repoHeaderViewModel } from "../view-model/repoHeader";

/**
 * One repository section (M101 T1, header redesign per M104 T1): the
 * repo-level accessories (branch, dirty count, CI state, latest PR) ride
 * the section header exactly once — as labelled text (T3: no color-only
 * meaning) — and the per-tab rows carry session-only data. The per-tab row
 * view-models compute once per (project, prefs, detail) change with stable
 * keys; the section is memoized so an update touching a single project
 * never re-renders the other sections (M101 A2's render-cost win).
 *
 * Raycast's `List.Section` exposes title + subtitle only, so the header
 * accessory line is the subtitle string; `timelineMarkdown` arrives
 * prebuilt per repo (from the M72 session summaries) and rides down to the
 * detail pane unchanged, keeping the row props stable (INV-04).
 */
const RepoSectionImpl = function RepoSection({
  proj,
  actions,
  showDetail,
  nowMs,
  timelineMarkdown,
}: {
  proj: ProjectWorkspace;
  actions: SessionActions;
  showDetail: boolean;
  /** Injectable clock for deterministic tests (defaults to Date.now()). */
  nowMs?: number;
  /** The repo's turn-timeline markdown (`view-model/turnTimeline`); `undefined` until the first summaries fetch lands. */
  timelineMarkdown?: string | null;
}) {
  const header = useMemo(
    () => repoHeaderViewModel(proj, nowMs ?? Date.now()),
    [proj, nowMs],
  );
  const rows = useMemo(
    () =>
      proj.tabs.map((tab) =>
        sessionRowViewModel(proj, tab, { showDetail, nowMs }),
      ),
    [proj, showDetail, nowMs],
  );

  return (
    <List.Section
      key={proj.repo_name}
      title={header.title}
      subtitle={header.subtitle}
    >
      {rows.map((row) => {
        const tab = proj.tabs.find(
          (t) => `${t.browser}-${t.window_id}-${t.tab_id}` === row.key,
        );
        if (!tab) return null;
        return (
          <SessionItem
            key={row.key}
            proj={proj}
            tab={tab}
            row={row}
            actions={actions}
            timelineMarkdown={timelineMarkdown}
          />
        );
      })}
    </List.Section>
  );
};

export const RepoSection = memo(RepoSectionImpl);
