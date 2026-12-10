import { memo, useMemo } from "react";
import { List } from "@raycast/api";
import type { ProjectWorkspace } from "@context-braid/client";
import { SessionItem } from "./SessionItem";
import type { SessionActions } from "./ActionsPanel";
import { sectionSubtitle, sessionRowViewModel } from "../view-model/rows";

/**
 * One repository section (M101 T1): computes the per-tab row view-models
 * once per (project, prefs, detail) change with stable keys, then renders
 * the memoized `SessionItem`s. Memoized so an update touching a single
 * project never re-renders the other sections (M101 A2's render-cost win).
 */
const RepoSectionImpl = function RepoSection({
  proj,
  actions,
  showDetail,
  nowMs,
}: {
  proj: ProjectWorkspace;
  actions: SessionActions;
  showDetail: boolean;
  /** Injectable clock for deterministic tests (defaults to Date.now()). */
  nowMs?: number;
}) {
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
      title={proj.repo_name}
      subtitle={sectionSubtitle(proj, nowMs)}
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
          />
        );
      })}
    </List.Section>
  );
};

export const RepoSection = memo(RepoSectionImpl);
