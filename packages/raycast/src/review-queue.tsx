import "./i18n";
import { useEffect, useMemo, useRef, useState } from "react";
import { confirmAlert, List, showToast, Toast } from "@raycast/api";
import type {
  QueueListResult,
  QueueViewResult,
  ReviewQueueItem,
} from "@context-braid/client";
import { queueDecide, queueList, queueView } from "./lib/reviewQueue";
import {
  showActionFailure,
  toCodedFailure,
  type CodedActionFailure,
} from "./lib/actionErrors";
import { reviewQueueLabels as L } from "./lib/reviewQueueLabels";
import { FailureState } from "./components/FailureState";
import {
  ReviewQueueActions,
  ReviewQueueRow,
} from "./components/ReviewQueuePane";
import {
  countsLine,
  failingIds,
  filterQueueRows,
  interpolate,
  nextQueueId,
  queueIds,
  toastForOutcomes,
} from "./view-model/reviewQueue";

/**
 * The Review Queue command (M159 slice 2, `docs/milestones/M159.md`): the
 * keyboard-driven triage queue over the daemon's `queue.list` /
 * `queue.view` / `queue.decide` seam (slice 1): the T1 ordering, the
 * one-key A/D/T/O actions, the batch fold, the next flow; the T2 payload
 * side by side, O reading the fetched diff (no fourth verb). INV-12: A
 * and D confirm first; INV-15: refusals name themselves. The user-facing
 * copy lives in `lib/reviewQueueLabels.ts` (INV-07).
 */

/** The honest toast style for a decide answer's folded verdict. */
function toastStyle(style: "success" | "failure") {
  return style === "success" ? Toast.Style.Success : Toast.Style.Failure;
}

/** The one INV-12 confirm gate both repo-touching decisions share. */
async function confirmQueueGate(
  item: ReviewQueueItem,
  decision: "apply" | "discard",
): Promise<void> {
  await confirmAlert({
    title: decision === "apply" ? L.confirmApplyTitle : L.confirmDiscardTitle,
    message:
      decision === "apply"
        ? `${item.name} → ${item.repo ?? "—"}`
        : L.confirmDiscardBody,
    primaryAction: {
      title:
        decision === "apply" ? L.confirmApplyAction : L.confirmDiscardAction,
    },
  });
}

export default function Command() {
  const [list, setList] = useState<QueueListResult | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [failure, setFailure] = useState<CodedActionFailure | null>(null);
  const [query, setQuery] = useState("");
  const [view, setView] = useState<QueueViewResult | null>(null);
  const [diffMode, setDiffMode] = useState(false);
  const viewSeq = useRef(0);

  const loadView = async (id: string) => {
    const seq = ++viewSeq.current;
    try {
      const next = await queueView(id);
      if (seq === viewSeq.current) {
        setView(next);
        setDiffMode(false);
      }
    } catch (err) {
      if (seq === viewSeq.current) setDiffMode(false);
      await showActionFailure(err);
    }
  };

  const refresh = async (afterDecisionOf?: string) => {
    try {
      const page = await queueList();
      setList(page);
      setFailure(null);
      // The next flow (T1): after a decision the review pane advances to
      // the surviving row — the id that follows the decided one.
      const ids = queueIds(page.items);
      const next =
        afterDecisionOf !== undefined
          ? nextQueueId(ids, afterDecisionOf)
          : (ids[0] ?? null);
      if (next !== null) await loadView(next);
    } catch (err) {
      setFailure(toCodedFailure(err));
      await showActionFailure(err);
    } finally {
      setLoaded(true);
    }
  };

  useEffect(() => {
    void refresh();
    // The queue loads once per launch; Retry and the row actions call
    // `refresh` explicitly (the M102 one-shot reads rule, INV-01).
  }, []);

  const decide = async (
    ids: string[],
    decision: "apply" | "discard" | "run_tests",
    confirmed: boolean,
    repoPath: string | undefined,
    successTitle: string,
  ) => {
    try {
      const result = await queueDecide({
        ids,
        decision,
        ...(repoPath !== undefined ? { repo_path: repoPath } : {}),
        confirm_sensitive: confirmed,
        confirm_pipeline_critical: confirmed,
      });
      const toast = toastForOutcomes(result.results, successTitle, {
        refusedTitle: L.queueRefusedTitle,
        batchRefusedTemplate: L.batchRefusedTemplate,
      });
      await showToast({ ...toast, style: toastStyle(toast.style) });
    } catch (err) {
      await showActionFailure(err);
    }
    await refresh(ids[0]);
  };

  const apply = async (item: ReviewQueueItem) => {
    await confirmQueueGate(item, "apply");
    // The confirm gate rode the alert (INV-12): the flags tell the daemon
    // the sensitive/pipeline-critical paths were confirmed by the user.
    await decide(
      [item.artifact_id],
      "apply",
      true,
      item.repo ?? undefined,
      L.appliedToast,
    );
  };

  const discard = async (item: ReviewQueueItem) => {
    await confirmQueueGate(item, "discard");
    await decide(
      [item.artifact_id],
      "discard",
      false,
      undefined,
      L.discardedToast,
    );
  };

  const runTests = async (item: ReviewQueueItem) => {
    await decide(
      [item.artifact_id],
      "run_tests",
      false,
      undefined,
      L.testsRecordedToast,
    );
  };

  const openDiff = async () => {
    if (view?.diff) {
      setDiffMode(true);
      return;
    }
    await showToast({ style: Toast.Style.Failure, title: L.noDiffToast });
  };

  const discardFailing = async () => {
    const ids = failingIds(list?.items ?? []);
    if (ids.length === 0) {
      await showToast({ style: Toast.Style.Failure, title: L.noFailingToast });
      return;
    }
    // One decide call folds the failing rows; the confirm names the count.
    await confirmAlert({
      title: interpolate(L.confirmBatchTitleTemplate, { count: ids.length }),
      message: L.confirmBatchBody,
      primaryAction: { title: L.confirmDiscardAction },
    });
    await decide(
      ids,
      "discard",
      false,
      undefined,
      interpolate(L.batchDoneTemplate, { count: ids.length }),
    );
  };

  const visible = useMemo(
    () => filterQueueRows(list?.items ?? [], query),
    [list, query],
  );

  return (
    <List
      isLoading={!loaded}
      searchBarPlaceholder={L.searchPlaceholder}
      onSearchTextChange={setQuery}
      onSelectionChange={(id) => {
        if (id == null) return;
        setDiffMode(false);
        void loadView(id);
      }}
    >
      {failure ? (
        <FailureState
          failure={failure}
          handlers={{
            onRetry: () => void refresh(),
            onOpenCockpit: () => undefined,
          }}
        />
      ) : visible.length === 0 ? (
        <List.EmptyView title={L.emptyTitle} description={L.emptyBody} />
      ) : (
        <List.Section
          title={`${L.sectionTitle} · ${countsLine(list?.counts ?? { queued: 0, focused: 0, failing: 0 })}`}
        >
          {visible.map((item) => (
            <ReviewQueueRow
              key={item.artifact_id}
              item={item}
              view={view?.item.artifact_id === item.artifact_id ? view : null}
              diffMode={diffMode}
              actions={
                <ReviewQueueActions
                  onApply={() => void apply(item)}
                  onDiscard={() => void discard(item)}
                  onRunTests={() => void runTests(item)}
                  onOpenDiff={() => void openDiff()}
                  onDiscardFailing={() => void discardFailing()}
                />
              }
            />
          ))}
        </List.Section>
      )}
    </List>
  );
}
