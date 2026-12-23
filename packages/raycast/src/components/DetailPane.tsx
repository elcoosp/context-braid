import { Color, Icon, List, environment } from "@raycast/api";
import type {
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";
import { i18n } from "../i18n";
import { buildDetailMarkdown } from "../view-model/detail";
import type { SessionRowViewModel } from "../view-model/rows";

/**
 * The `List.Item.Detail` pane (M104 T1 session-centric redesign,
 * `docs/milestones/M104.md`): the repo-level git data — branch, dirty
 * count, CI, PR — moved to the section header (`view-model/repoHeader`),
 * so the pane stops repeating it for every tab row (§Why: "The detail pane
 * repeats git data for every tab row"). The pane keeps the session
 * metadata (T3: labelled, tooltipped — never colour-only) and renders the
 * M72 turn timeline + artifact counts when the summaries are available.
 * The commit-velocity chart follows Raycast's `environment.appearance`
 * (M104 T2: the M109 graphics service renders the matching variant; an
 * older daemon without the dark field falls back to the light chart).
 */
export function DetailPane({
  proj,
  tab,
  row,
  timelineMarkdown,
}: {
  proj: ProjectWorkspace;
  tab: TabContextPayload;
  row: SessionRowViewModel;
  /** The prebuilt turn-timeline markdown (`view-model/turnTimeline`); `undefined` until the first fetch lands. */
  timelineMarkdown?: string | null;
}) {
  return (
    <List.Item.Detail
      markdown={buildDetailMarkdown(
        proj,
        row,
        timelineMarkdown ?? null,
        Date.now(),
        environment.appearance,
      )}
      metadata={
        <List.Item.Detail.Metadata>
          {row.workingAction && (
            <List.Item.Detail.Metadata.Label
              title={i18n._({
                id: "poZmDH",
                message: "Current Step",
              })}
              text={row.workingAction}
              icon={{
                source: Icon.Bolt,
                tintColor: Color.Blue,
              }}
            />
          )}
          <List.Item.Detail.Metadata.TagList
            title={i18n._({
              id: "CqO9qC",
              message: "Session",
            })}
          >
            <List.Item.Detail.Metadata.TagList.Item
              text={row.browser.label}
              icon={row.browser.icon}
              color={Color.SecondaryText}
            />
            <List.Item.Detail.Metadata.TagList.Item
              text={row.meta.label}
              color={row.meta.color}
            />
            {tab.adapter_health && tab.adapter_health.state !== "ok" && (
              <List.Item.Detail.Metadata.TagList.Item
                text={
                  tab.adapter_health.state === "blind"
                    ? i18n._({
                        id: "m37BlindBadge",
                        message: "Can't Read Page",
                      })
                    : i18n._({
                        id: "m37DegradedTooltip",
                        message: "Adapter degraded",
                      })
                }
                color={Color.Orange}
              />
            )}
            {row.age && (
              <List.Item.Detail.Metadata.TagList.Item
                text={row.age}
                color={Color.SecondaryText}
              />
            )}
          </List.Item.Detail.Metadata.TagList>
        </List.Item.Detail.Metadata>
      }
    />
  );
}
