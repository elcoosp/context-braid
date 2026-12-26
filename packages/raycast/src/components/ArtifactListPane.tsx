import { i18n } from "../i18n";
import { Action, ActionPanel, Icon, List } from "@raycast/api";
import type { Artifact } from "@context-braid/client";
import {
  formatBytes,
  kindLabel,
  safetyBadge,
  stateTag,
  type ArtifactFilter,
} from "../view-model/artifacts";

/**
 * The Artifacts command's catalogue pieces (M139 T1/T3): the filter
 * dropdown and the item row. Extracted from `src/artifacts.tsx` to honor
 * the M101 A1 source budget (≤ 300 lines per hand-written file); the
 * command owns the state, these own the render.
 */

const KIND_OPTIONS: Array<{ value: ArtifactFilter["kind"]; title: string }> = [
  {
    value: "all",
    title: i18n._({ id: "artifactKindAll", message: "All kinds" }),
  },
  { value: "archive", title: "Archives" },
  { value: "patch", title: "Patches" },
  { value: "file", title: "Files" },
  { value: "code_block", title: "Code blocks" },
  { value: "context_pack", title: "Context packs" },
];

const STATE_OPTIONS: Array<{ value: ArtifactFilter["state"]; title: string }> =
  [
    {
      value: "all",
      title: i18n._({ id: "artifactStateAll", message: "All states" }),
    },
    { value: "received", title: "Received" },
    { value: "inspected", title: "Inspected" },
    { value: "applied", title: "Applied" },
    { value: "discarded", title: "Discarded" },
  ];

/** The repo/kind/state catalogue filter (T1's dropdown). */
export function ArtifactFilterDropdown(props: {
  filter: ArtifactFilter;
  onChange: (filter: ArtifactFilter) => void;
}) {
  return (
    <List.Dropdown
      tooltip={i18n._({
        id: "artifactFilterTip",
        message: "Filter the catalogue",
      })}
      onChange={(value) => {
        const [kindPart, statePart] = value.split("|");
        props.onChange({
          ...props.filter,
          kind: (kindPart ?? "all") as ArtifactFilter["kind"],
          state: (statePart ?? "all") as ArtifactFilter["state"],
        });
      }}
    >
      <List.Dropdown.Item
        key="kind"
        title={KIND_OPTIONS.map((option) => option.title).join(" / ")}
        value="all|all"
      />
      {KIND_OPTIONS.map((option) => (
        <List.Dropdown.Item
          key={`kind-${option.value}`}
          title={option.title}
          value={`${option.value}|${props.filter.state}`}
        />
      ))}
      {STATE_OPTIONS.map((option) => (
        <List.Dropdown.Item
          key={`state-${option.value}`}
          title={option.title}
          value={`${props.filter.kind}|${option.value}`}
        />
      ))}
    </List.Dropdown>
  );
}

export interface ArtifactRowActions {
  onPreview: (artifact: Artifact) => void;
  onCopyPath: (artifact: Artifact) => void;
  onOpen: (artifact: Artifact) => void;
  onReveal: (artifact: Artifact) => void;
  onExport: (artifact: Artifact) => void;
  onDiscard: (artifact: Artifact) => void;
}

/** One catalogue row: the badges, the bounded preview pane and the T2 actions. */
export function ArtifactListItem(props: {
  artifact: Artifact;
  repoLabel: string;
  previewText: string | null;
  actions: ArtifactRowActions;
}) {
  const { artifact } = props;
  const badge = safetyBadge(artifact);
  return (
    <List.Item
      title={artifact.name}
      subtitle={props.repoLabel}
      accessories={[
        { tag: { value: stateTag(artifact), color: "secondaryText" } },
        { tag: { value: badge.value, color: badge.color } },
        { tag: formatBytes(artifact.size) },
      ]}
      detail={
        <List.Item.Detail
          markdown={
            props.previewText ??
            i18n._({
              id: "artifactPreviewLoading",
              message: "Loading the bounded preview…",
            })
          }
          metadata={
            <List.Item.Detail.Metadata>
              <List.Item.Detail.Metadata.Label
                title="Kind"
                text={kindLabel(artifact.kind)}
              />
              <List.Item.Detail.Metadata.Label
                title="Repo"
                text={artifact.location.repo ?? "—"}
              />
              <List.Item.Detail.Metadata.Label
                title="Session"
                text={artifact.source.session ?? "—"}
              />
              <List.Item.Detail.Metadata.Label
                title="Size"
                text={formatBytes(artifact.size)}
              />
            </List.Item.Detail.Metadata>
          }
        />
      }
      actions={
        <ActionPanel>
          <Action
            title={i18n._({ id: "artifactActionPreview", message: "Preview" })}
            onAction={() => props.actions.onPreview(artifact)}
          />
          {/* M129 round 3 (U-012): the stored path and the reveal target
           * come from the daemon per id, so both actions ride plain
           * `onAction` handlers — `Action.CopyToClipboard` has no
           * `content` to copy at render time and `Action.ShowInFinder`
           * has no `path` to reveal, and their `onAction` props never
           * fire. */}
          <Action
            title={i18n._({
              id: "artifactActionCopyPath",
              message: "Copy stored path",
            })}
            icon={Icon.Clipboard}
            onAction={() => props.actions.onCopyPath(artifact)}
          />
          <Action
            title={i18n._({
              id: "artifactActionOpen",
              message: "Open in editor",
            })}
            onAction={() => props.actions.onOpen(artifact)}
          />
          <Action
            title={i18n._({
              id: "artifactActionReveal",
              message: "Reveal in Finder",
            })}
            icon={Icon.Finder}
            onAction={() => props.actions.onReveal(artifact)}
          />
          <Action
            title={i18n._({
              id: "artifactActionExport",
              message: "Export to Downloads",
            })}
            onAction={() => props.actions.onExport(artifact)}
          />
          <Action
            title={i18n._({ id: "artifactActionDiscard", message: "Discard" })}
            onAction={() => props.actions.onDiscard(artifact)}
          />
        </ActionPanel>
      }
    />
  );
}
