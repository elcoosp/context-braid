import { describe, expect, it } from "vitest";
import type {
  CiSignal,
  QueueCounts,
  ReviewQueueItem,
} from "@context-braid/client";
import {
  ciBadge,
  countsLine,
  diffStatsLine,
  failingIds,
  formatQueueAge,
  nextQueueId,
  queueIds,
  safetyBadge,
  timeboxStateOf,
} from "./reviewQueue";

/**
 * M159 slice 2 — the review-queue command's pure shaping
 * (`docs/milestones/M159.md` T1/T2). The ordering itself is the daemon's
 * (`queue.list` answers in the shared order); these helpers pin what the
 * command renders and how the keyboard flows: the honest badges (INV-15 —
 * unknown is never idle), the age lines, the T2 time-box thresholds
 * (mirroring `braid_model::review_queue::timebox_state`), the "next"
 * flow after each decision and the batch id fold.
 */

function item(overrides: Partial<ReviewQueueItem> = {}): ReviewQueueItem {
  return {
    artifact_id: "art-0123456789abcdef-build-zip",
    name: "demo--build.zip",
    kind: "archive",
    state: "inspected",
    repo: "/work/demo",
    branch: "braid/apply-demo",
    review_status: null,
    safety_verdict: "clean",
    created_at_ms: 1_760_000_000_000,
    focused: false,
    ci: "unknown",
    ...overrides,
  };
}

describe("M159 slice 2 — the honest row badges (INV-15)", () => {
  it("the CI signal never guesses: failing red, passing green, unknown secondary", () => {
    const cases: Array<[CiSignal, string, string]> = [
      ["failing", "failing", "red"],
      ["passing", "passing", "green"],
      ["unknown", "unknown", "secondaryText"],
    ];
    for (const [ci, value, color] of cases) {
      expect(ciBadge(ci)).toEqual({ value, color });
    }
  });

  it("the safety verdict mirrors the M134 vocabulary", () => {
    expect(safetyBadge("clean")).toEqual({ value: "clean", color: "green" });
    expect(safetyBadge("suspicious")).toEqual({
      value: "suspicious",
      color: "yellow",
    });
    expect(safetyBadge("blocked")).toEqual({ value: "blocked", color: "red" });
    expect(safetyBadge("pending")).toEqual({
      value: "pending",
      color: "secondaryText",
    });
  });
});

describe("M159 slice 2 — the age line", () => {
  const now = 1_760_000_000_000;

  it("renders minutes, hours and days compactly", () => {
    expect(formatQueueAge(now - 30_000, now)).toBe("just now");
    expect(formatQueueAge(now - 5 * 60_000, now)).toBe("5m");
    expect(formatQueueAge(now - 3 * 3_600_000, now)).toBe("3h");
    expect(formatQueueAge(now - 2 * 86_400_000, now)).toBe("2d");
  });
});

describe("M159 slice 2 — the T2 time-box machine (the model's thresholds)", () => {
  it("near limit at 80% of the budget, over budget past it", () => {
    const budget = 600_000;
    expect(timeboxStateOf(0, budget)).toBe("on_track");
    expect(timeboxStateOf(budget / 2, budget)).toBe("on_track");
    expect(timeboxStateOf((budget / 5) * 4, budget)).toBe("near_limit");
    expect(timeboxStateOf(budget + 1, budget)).toBe("over_budget");
  });
});

describe("M159 slice 2 — the next flow after each decision (T1)", () => {
  it("selects the row after the decided one, then the last, then nothing", () => {
    const ids = ["a", "b", "c", "d"];
    expect(nextQueueId(ids, "a")).toBe("b");
    expect(nextQueueId(ids, "c")).toBe("d");
    expect(nextQueueId(ids, "d")).toBe("c");
    expect(nextQueueId(["a"], "a")).toBeNull();
    expect(nextQueueId([], "a")).toBeNull();
    expect(nextQueueId(ids, "missing")).toBe(ids[0]);
  });

  it("the id fold lists the queue in the daemon's order", () => {
    expect(queueIds([item(), item({ artifact_id: "art-2" })])).toEqual([
      "art-0123456789abcdef-build-zip",
      "art-2",
    ]);
  });

  it("the batch fold picks the failing rows (T1's batch operations)", () => {
    const rows = [
      item({ artifact_id: "a", ci: "failing" }),
      item({ artifact_id: "b", ci: "passing" }),
      item({ artifact_id: "c", ci: "failing" }),
    ];
    expect(failingIds(rows)).toEqual(["a", "c"]);
  });
});

describe("M159 slice 2 — the counts and diff lines", () => {
  it("the counts line reads queued/focused/failing in order", () => {
    const counts: QueueCounts = { queued: 12, focused: 3, failing: 1 };
    expect(countsLine(counts)).toBe("12/3/1");
  });

  it("the diff stats line keeps the +/− grammar locale-neutral", () => {
    expect(
      diffStatsLine({ files_changed: 6, additions: 120, deletions: 40 }),
    ).toBe("+120 −40 across 6 files");
    expect(
      diffStatsLine({ files_changed: 0, additions: 0, deletions: 0 }),
    ).toBe("+0 −0 across 0 files");
  });
});
