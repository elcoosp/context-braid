import "../i18n";
import { i18n } from "../i18n";
import { SHORTCUT_MAP } from "../shortcutMap.gen";
import { SESSION_GLYPHS } from "../designTokens.gen";
import { Action, ActionPanel, Icon, List } from "@raycast/api";
import type { QueueViewResult, ReviewQueueItem } from "@context-braid/client";
import {
  ciBadge,
  diffStatsLine,
  formatQueueAge,
  safetyBadge,
  timeboxStateOf,
  type QueueBadge,
} from "../view-model/reviewQueue";

/**
 * The review-queue command's row and detail pieces (M159 slice 2, T2's
 * "summary, safety, tests, diff stats side by side"): the honest badges
 * and the metadata the T2 time-boxed review mode renders, extracted from
 * `src/review-queue.tsx` to honor the M101 A1 source budget (≤ 300 lines
 * per hand-written file). The command owns the state, this owns the
 * render.
 */

/** The M127 map accessor: the queue renders its A/D/T/O keys from the
 * generated map (`shortcutMap.test.ts` pins the map's conflicts). */
export function reviewQueueShortcut(id: string) {
  return SHORTCUT_MAP.find(
    (entry) => entry.context === "raycastReviewQueue" && entry.id === id,
  )?.raycast;
}

function tagOf(badge: QueueBadge): { tag: { value: string; color: string } } {
  return { tag: { value: badge.value, color: badge.color } };
}

function minutesOf(ms: number): string {
  if (ms < 60_000) return `${Math.round(ms / 1000)}s`;
  return `${Math.round(ms / 60_000)}m`;
}

/** The T2 review-mode markdown: tests, safety, diff, timebox — side by
 * side in one pane (INV-15: an absent read renders its honest absence). */
export function reviewMarkdown(view: QueueViewResult): string {
  const lines = [
    view.review
      ? view.review.summary
      : i18n._({
          id: "reviewQueueNoTestsYet",
          message: "No test run recorded yet",
        }),
    view.diff
      ? `${i18n._({ id: "reviewQueueMetaDiff", message: "Diff" })}: ${diffStatsLine(view.diff.stats)} (${view.diff.from_tree} → ${view.diff.to_tree})`
      : i18n._({
          id: "reviewQueueNoDiffYet",
          message: "The diff walk found no changes",
        }),
    `${i18n._({ id: "reviewQueueMetaSafety", message: "Safety" })}: ${view.item.safety_verdict}`,
  ];
  const state = timeboxStateOf(
    view.review?.reviewed_ms ?? 0,
    view.timebox_budget_ms,
  );
  const label =
    state === "over_budget"
      ? i18n._({
          id: "reviewQueueTimeboxOverBudget",
          message: "over budget",
        })
      : state === "near_limit"
        ? i18n._({ id: "reviewQueueTimeboxNearLimit", message: "near limit" })
        : i18n._({ id: "reviewQueueTimeboxOnTrack", message: "on track" });
  lines.push(
    `${i18n._({ id: "reviewQueueMetaTimebox", message: "Timebox" })}: ${minutesOf(view.review?.reviewed_ms ?? 0)} / ${minutesOf(view.timebox_budget_ms)} — ${label}`,
  );
  return lines.join("\n\n");
}

/** The O action's diff-focused markdown, rendered from the payload the
 * queue already fetched (the slice-1 deviation: no fourth verb). */
export function diffMarkdown(view: QueueViewResult): string {
  if (!view.diff) {
    return i18n._({
      id: "reviewQueueNoDiffYet",
      message: "The diff walk found no changes",
    });
  }
  return [
    `${view.diff.from_tree} → ${view.diff.to_tree}`,
    diffStatsLine(view.diff.stats),
  ].join("\n\n");
}

/** One metadata row. The label stays a literal `i18n._` call at every use
 * site — lingui's extractor cannot resolve ids passed through a helper's
 * parameters, so a wrapper here would silently fall back to English in
 * the 13 other locales (INV-07). */
function MetaRow(props: { title: string; value: string }) {
  return (
    <List.Item.Detail.Metadata.Label title={props.title} text={props.value} />
  );
}

/** The T2 metadata: every read the daemon answered, labelled and honest. */
export function ReviewQueueMetadata({ view }: { view: QueueViewResult }) {
  return (
    <List.Item.Detail.Metadata>
      <MetaRow
        title={i18n._({ id: "reviewQueueMetaRepo", message: "Repo" })}
        value={view.item.repo ?? "—"}
      />
      <MetaRow
        title={i18n._({ id: "reviewQueueMetaBranch", message: "Branch" })}
        value={view.item.branch ?? "—"}
      />
      <MetaRow
        title={i18n._({ id: "reviewQueueMetaSafety", message: "Safety" })}
        value={safetyBadge(view.item.safety_verdict).value}
      />
      <MetaRow
        title={i18n._({ id: "reviewQueueMetaCI", message: "CI" })}
        value={ciBadge(view.item.ci).value}
      />
      <MetaRow
        title={i18n._({ id: "reviewQueueMetaTests", message: "Tests" })}
        value={
          view.review?.summary ??
          i18n._({
            id: "reviewQueueNoTestsYet",
            message: "No test run recorded yet",
          })
        }
      />
      <MetaRow
        title={i18n._({ id: "reviewQueueMetaDiff", message: "Diff" })}
        value={view.diff ? diffStatsLine(view.diff.stats) : "—"}
      />
      <MetaRow
        title={i18n._({ id: "reviewQueueMetaAge", message: "Age" })}
        value={formatQueueAge(view.item.created_at_ms, Date.now())}
      />
    </List.Item.Detail.Metadata>
  );
}

/** One keyboard actions panel: the one-key A/D/T/O actions plus the batch
 * fold (T1). Every action stays on the keyboard; nothing opens or
 * launches (A1). */
export function ReviewQueueActions(props: {
  onApply: () => void;
  onDiscard: () => void;
  onRunTests: () => void;
  onOpenDiff: () => void;
  onDiscardFailing: () => void;
}) {
  return (
    <ActionPanel>
      <Action
        title={i18n._({
          id: "reviewQueueActionApply",
          message: "Apply artifact",
        })}
        icon={Icon.Checkmark}
        shortcut={reviewQueueShortcut("apply")}
        onAction={props.onApply}
      />
      <Action
        title={i18n._({ id: "reviewQueueActionDiscard", message: "Discard" })}
        icon={Icon.Trash}
        shortcut={reviewQueueShortcut("discard")}
        onAction={props.onDiscard}
      />
      <Action
        title={i18n._({
          id: "reviewQueueActionRunTests",
          message: "Run tests",
        })}
        icon={Icon.Play}
        shortcut={reviewQueueShortcut("runTests")}
        onAction={props.onRunTests}
      />
      <Action
        title={i18n._({
          id: "reviewQueueActionOpenDiff",
          message: "Open diff",
        })}
        icon={Icon.Eye}
        shortcut={reviewQueueShortcut("openDiff")}
        onAction={props.onOpenDiff}
      />
      <ActionPanel.Section>
        <Action
          title={i18n._({
            id: "reviewQueueActionBatchDiscard",
            message: "Discard failing",
          })}
          icon={{
            source: SESSION_GLYPHS.failing.icon,
            tintColor: SESSION_GLYPHS.failing.tintColor,
          }}
          shortcut={reviewQueueShortcut("batchDiscardFailing")}
          onAction={props.onDiscardFailing}
        />
      </ActionPanel.Section>
    </ActionPanel>
  );
}

/** One queue row: the T1 order's honest projection with the T2 detail. */
export function ReviewQueueRow(props: {
  item: ReviewQueueItem;
  view: QueueViewResult | null;
  diffMode: boolean;
  actions: React.ReactNode;
}) {
  const { item, view, diffMode } = props;
  return (
    <List.Item
      id={item.artifact_id}
      key={item.artifact_id}
      title={item.name}
      subtitle={item.repo ?? undefined}
      icon={item.focused ? Icon.Star : Icon.Box}
      accessories={[
        {
          tag: {
            value: formatQueueAge(item.created_at_ms, Date.now()),
            color: "secondaryText",
          },
        },
        tagOf(ciBadge(item.ci)),
        tagOf(safetyBadge(item.safety_verdict)),
      ]}
      detail={
        view ? (
          <List.Item.Detail
            markdown={diffMode ? diffMarkdown(view) : reviewMarkdown(view)}
            metadata={<ReviewQueueMetadata view={view} />}
          />
        ) : undefined
      }
      actions={props.actions}
    />
  );
}
