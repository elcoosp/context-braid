import type {
  CiSignal,
  QueueCounts,
  QueueDiffStats,
  ReviewQueueItem,
  TimeboxState,
} from "@context-braid/client";

/**
 * The review-queue command's pure shaping (M159 slice 2,
 * `docs/milestones/M159.md` T1/T2). The ordering itself is the daemon's —
 * `queue.list` answers in the shared focus → CI → age order — so this
 * module only shapes what the command renders and how the keyboard flows:
 * the honest badges (INV-15: unknown is never idle), the age lines, the
 * T2 time-box thresholds (mirroring
 * `braid_model::review_queue::timebox_state`), the "next" flow after each
 * decision and the batch id folds.
 */

export type BadgeColor = "red" | "green" | "yellow" | "secondaryText";

export interface QueueBadge {
  value: string;
  color: BadgeColor;
}

/** The folded CI signal as the honest list badge. */
export function ciBadge(ci: CiSignal): QueueBadge {
  switch (ci) {
    case "failing":
      return { value: "failing", color: "red" };
    case "passing":
      return { value: "passing", color: "green" };
    default:
      return { value: "unknown", color: "secondaryText" };
  }
}

/** The M134 safety verdict vocabulary as the honest badge. */
export function safetyBadge(
  verdict: ReviewQueueItem["safety_verdict"],
): QueueBadge {
  switch (verdict) {
    case "clean":
      return { value: "clean", color: "green" };
    case "suspicious":
      return { value: "suspicious", color: "yellow" };
    case "blocked":
      return { value: "blocked", color: "red" };
    default:
      return { value: "pending", color: "secondaryText" };
  }
}

/** Compact age line: "just now", "5m", "3h", "2d". */
export function formatQueueAge(createdMs: number, nowMs: number): string {
  const elapsed = Math.max(0, nowMs - createdMs);
  const minutes = Math.floor(elapsed / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
}

/**
 * The T2 time-box state, threshold-for-threshold with the model's
 * `timebox_state`: over budget past 100 %, near limit from 80 %.
 */
export function timeboxStateOf(
  elapsedMs: number,
  budgetMs: number,
): TimeboxState {
  if (elapsedMs > budgetMs) return "over_budget";
  if ((budgetMs / 5) * 4 <= elapsedMs) return "near_limit";
  return "on_track";
}

/**
 * The "next" flow after each decision (T1): the id that follows the
 * decided row in the queue's order — the next row when one exists, the
 * previous row when the decision removed the last one, `null` when the
 * queue empties, the first row when the id was never queued.
 */
export function nextQueueId(ids: string[], decidedId: string): string | null {
  const index = ids.indexOf(decidedId);
  if (ids.length === 0) return null;
  if (index === -1) return ids[0];
  if (index + 1 < ids.length) return ids[index + 1];
  return ids.length > 1 ? ids[index - 1] : null;
}

/** The queued ids in the daemon's order (the batch fold's input). */
export function queueIds(items: ReviewQueueItem[]): string[] {
  return items.map((item) => item.artifact_id);
}

/** The failing-CI rows (T1's batch operations target). */
export function failingIds(items: ReviewQueueItem[]): string[] {
  return items
    .filter((item) => item.ci === "failing")
    .map((item) => item.artifact_id);
}

/** The counts line reads queued/focused/failing in the shared order. */
export function countsLine(counts: QueueCounts): string {
  return `${counts.queued}/${counts.focused}/${counts.failing}`;
}

/** The diff stats line keeps the +/− grammar locale-neutral. */
export function diffStatsLine(stats: QueueDiffStats): string {
  return `+${stats.additions} −${stats.deletions} across ${stats.files_changed} files`;
}

/** The command's search filter: name, repo label or branch. */
export function filterQueueRows(
  items: ReviewQueueItem[],
  query: string,
): ReviewQueueItem[] {
  const needle = query.trim().toLowerCase();
  if (needle.length === 0) return items;
  return items.filter((item) =>
    [item.name, item.repo ?? "", item.branch ?? ""]
      .join(" ")
      .toLowerCase()
      .includes(needle),
  );
}

/** The {placeholder} fold for the templated strings. Lingui's `i18n._`
 * overload with values takes a bare id (no message fallback), which would
 * break the honest runtime fallback and the test identity mock — so the
 * translations carry the placeholders and this folds them locally. */
export function interpolate(
  template: string,
  values: Record<string, string | number>,
): string {
  return template.replace(/\{(\w+)\}/g, (whole, key: string) =>
    key in values ? String(values[key]) : whole,
  );
}

/** One per-id outcome of a `queue.decide` batch (the wire shape's slice). */
export interface DecisionOutcome {
  id: string;
  accepted: boolean;
  detail?: string | null;
}

/** The honest toast for a decide answer (INV-15): all accepted → the
 * success line; any refusal → the failure line naming itself with the
 * first refusal's detail. The command only renders what this returns. */
export function toastForOutcomes(
  outcomes: DecisionOutcome[],
  successTitle: string,
  labels: { refusedTitle: string; batchRefusedTemplate: string },
): { style: "success" | "failure"; title: string; message?: string } {
  const refused = outcomes.filter((o) => !o.accepted);
  if (refused.length === 0) {
    return { style: "success", title: successTitle };
  }
  return {
    style: "failure",
    title:
      refused.length === outcomes.length
        ? labels.refusedTitle
        : interpolate(labels.batchRefusedTemplate, {
            refused: refused.length,
            total: outcomes.length,
          }),
    message: refused[0]?.detail ?? undefined,
  };
}
