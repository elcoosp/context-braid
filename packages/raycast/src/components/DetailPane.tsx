import { Color, Icon, List } from "@raycast/api";
import type { ProjectWorkspace, TabContextPayload } from "@context-braid/client";
import { i18n } from "../i18n";
import { buildDetailMarkdown, gitStatusLabel } from "../view-model/detail";
import type { SessionRowViewModel } from "../view-model/rows";
import { mainCiIcon } from "../view-model/status";

/**
 * The `List.Item.Detail` pane (M101 T1: small cockpit components). Renders
 * the markdown built by `view-model/detail` plus the Git/Session metadata
 * tag lists; all values come precomputed in the row view-model.
 */
export function DetailPane({
  proj,
  tab,
  row,
}: {
  proj: ProjectWorkspace;
  tab: TabContextPayload;
  row: SessionRowViewModel;
}) {
  const formattedCommits = row.commits30d.toLocaleString("en-US");

  return (
    <List.Item.Detail
      markdown={buildDetailMarkdown(proj, row)}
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
              id: "MpZRQy",
              message: "Git",
            })}
          >
            {proj.git_branch && (
              <List.Item.Detail.Metadata.TagList.Item
                text={`⎇ ${proj.git_branch}`}
                icon={mainCiIcon(proj.main_ci_status)}
                color={Color.SecondaryText}
              />
            )}
            <List.Item.Detail.Metadata.TagList.Item
              text={gitStatusLabel(proj)}
              color={proj.dirty_files > 0 ? Color.Orange : Color.SecondaryText}
            />
            {row.commits30d > 0 && (
              <List.Item.Detail.Metadata.TagList.Item
                text={`${formattedCommits} / 30d`}
                color={Color.SecondaryText}
              />
            )}
          </List.Item.Detail.Metadata.TagList>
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
