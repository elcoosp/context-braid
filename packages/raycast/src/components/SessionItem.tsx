import { memo } from "react";
import { List } from "@raycast/api";
import type {
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";
import { DetailPane } from "./DetailPane";
import { ActionsPanel } from "./ActionsPanel";
import type { SessionActions } from "./ActionsPanel";
import type { SessionRowViewModel } from "../view-model/rows";

/**
 * One session row (M101 T1): a memoized `List.Item` over the precomputed
 * row view-model. Memoization is the render-cost seam (M101 A2): when the
 * dashboard updates one project, only the affected section's items
 * re-render — untouched rows keep their props (INV-04's UI-side guarantee).
 */
const SessionItemImpl = function SessionItem({
  proj,
  tab,
  row,
  actions,
  timelineMarkdown,
}: {
  proj: ProjectWorkspace;
  tab: TabContextPayload;
  row: SessionRowViewModel;
  actions: SessionActions;
  /** The repo's turn-timeline markdown (M104 T1); `undefined` until the first summaries fetch lands. */
  timelineMarkdown?: string | null;
}) {
  return (
    <List.Item
      key={row.key}
      icon={row.role.icon}
      title={row.role.name}
      subtitle={
        row.subtitle
          ? { value: row.subtitle, tooltip: row.subtitle }
          : undefined
      }
      keywords={row.keywords}
      accessories={row.accessories}
      detail={
        <DetailPane
          proj={proj}
          tab={tab}
          row={row}
          timelineMarkdown={timelineMarkdown}
        />
      }
      actions={
        <ActionsPanel proj={proj} tab={tab} row={row} actions={actions} />
      }
    />
  );
};

export const SessionItem = memo(SessionItemImpl);
