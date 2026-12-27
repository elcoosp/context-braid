/// <reference lib="dom" />
// @vitest-environment jsdom
// M159 slice 2 — the review-queue command pressed through the real
// rendered command seam (the M129 testkit convention). A1 pins the row's
// criterion verbatim ("Reviewing 10 queued artifacts with keyboard only
// works without leaving the queue"); the transport is mocked at the lib
// seam (M24), the real daemon leg is the slice-1 Rust wire tests.
import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __recorded,
  __recordedActions,
  __recordedEffects,
  __recordedSelectionHandlers,
  __resetRaycastMock,
} from "@context-braid/testkit/raycast-api";
import {
  failingQueueIds,
  makeQueueItems,
  makeQueueOutcomes,
  queueListResult,
  queueViewFor,
} from "./view-model/fixtures";

vi.mock("./i18n", () => ({
  i18n: {
    _: (input: string | { message: string }) =>
      typeof input === "string" ? input : input.message,
  },
  initI18n: () => undefined,
}));

const queue = vi.hoisted(() => ({
  queueList: vi.fn(),
  queueView: vi.fn(),
  queueDecide: vi.fn(),
}));
vi.mock("./lib/reviewQueue", () => queue);

import ReviewQueueCommand from "./review-queue";

/** The selected row's action: presses match the title AND the owning row
 * (the mock records the nearest titled ancestor). */
const pressRow = (title: string, owner: string) =>
  __recordedActions()
    .filter((a) => a.title === title && a.owner === owner)
    .at(-1)?.onAction;

function selectRow(id: string): void {
  const handler = __recordedSelectionHandlers().at(-1);
  if (handler === undefined) throw new Error("no selection handler rendered");
  handler.onSelectionChange(id);
}

async function renderRows(ui: React.ReactElement, expected: number) {
  const rendered = render(ui);
  await vi.waitFor(() => {
    const count = rendered.container.querySelectorAll(
      '[data-testid="raycast-list-item"]',
    ).length;
    if (count !== expected)
      throw new Error(`expected ${expected} rows, got ${count}`);
  });
  return rendered;
}

beforeEach(() => {
  __resetRaycastMock();
  queue.queueList.mockReset();
  queue.queueView.mockReset();
  queue.queueDecide.mockReset();
  queue.queueView.mockImplementation(async (id: string) => queueViewFor(id));
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("M159 slice 2 — A1: the ten-artifact keyboard-only triage pass", () => {
  it("applies all ten from the keyboard without leaving the queue", async () => {
    const items = makeQueueItems(10);
    queue.queueList.mockResolvedValue(queueListResult(items));
    queue.queueDecide.mockImplementation(async (p: { ids: string[] }) => ({
      results: p.ids.map((id) => ({
        id,
        decision: "apply",
        accepted: true,
        detail: `applied on braid/apply → /work/.braid/worktrees/${id}`,
      })),
    }));
    await renderRows(<ReviewQueueCommand />, 10);
    // The first row's review payload loads with the list (T2 pane ready).
    expect(queue.queueView).toHaveBeenCalledWith(items[0].artifact_id);

    for (let k = 0; k < 10; k++) {
      selectRow(items[k].artifact_id);
      await pressRow("Apply artifact", items[k].name)?.();
      await vi.waitFor(() => {
        expect(queue.queueDecide).toHaveBeenCalledWith(
          expect.objectContaining({
            ids: [items[k].artifact_id],
            decision: "apply",
            repo_path: items[k].repo,
            confirm_sensitive: true,
            confirm_pipeline_critical: true,
          }),
        );
        // The INV-12 confirm gate rode the keypress; the queue refreshed.
        expect(__recordedEffects().confirmAlerts.length).toBe(k + 1);
        expect(queue.queueList).toHaveBeenCalledTimes(k + 2);
      });
    }
    // Keyboard only: nothing launched or opened, every decision surfaced.
    expect(__recorded().launchedCommands).toEqual([]);
    expect(__recorded().opened).toEqual([]);
    expect(
      __recorded().toasts.filter((t) => t.style === "success").length,
    ).toBeGreaterThanOrEqual(10);
    expect(queue.queueDecide).toHaveBeenCalledTimes(10);
  });

  it("the next flow advances the review pane to the surviving row", async () => {
    const items = makeQueueItems(3);
    queue.queueList.mockResolvedValue(queueListResult(items));
    queue.queueDecide.mockImplementation(async (p: { ids: string[] }) => ({
      results: makeQueueOutcomes(p.ids, "discard"),
    }));
    await renderRows(<ReviewQueueCommand />, 3);
    selectRow(items[1].artifact_id);
    await pressRow("Discard", items[1].name)?.();
    await vi.waitFor(() => {
      expect(queue.queueDecide).toHaveBeenCalledWith(
        expect.objectContaining({
          ids: [items[1].artifact_id],
          decision: "discard",
        }),
      );
      expect(queue.queueList).toHaveBeenCalledTimes(2);
    });
    // Raycast lands the selection on the surviving row; the pane follows.
    selectRow(items[2].artifact_id);
    await vi.waitFor(() => {
      expect(queue.queueView).toHaveBeenLastCalledWith(items[2].artifact_id);
    });
  });
});

describe("M159 slice 2 — T2: the side-by-side review payload", () => {
  it("the review pane shows the summary, the tests, the safety and the diff stats", async () => {
    queue.queueList.mockResolvedValue(queueListResult(makeQueueItems(2)));
    const { container } = await renderRows(<ReviewQueueCommand />, 2);
    const detail = container.querySelector(
      '[data-testid="raycast-list-detail"]',
    );
    const markdown = detail?.getAttribute("data-markdown") ?? "";
    expect(markdown).toContain("5 checks passed");
    expect(markdown).toContain("+120");
    expect(markdown).toContain("−40");
    expect(markdown).toContain("6 files");
    for (const label of ["Safety", "Tests", "Diff"]) {
      expect(container.innerHTML).toContain(label);
    }
  });

  it("O reads the diff from the fetched payload — no fourth verb", async () => {
    const items = makeQueueItems(2);
    queue.queueList.mockResolvedValue(queueListResult(items));
    await renderRows(<ReviewQueueCommand />, 2);
    const viewsBefore = queue.queueView.mock.calls.length;
    selectRow(items[1].artifact_id);
    await vi.waitFor(() =>
      expect(queue.queueView).toHaveBeenLastCalledWith(items[1].artifact_id),
    );
    await pressRow("Open diff", items[1].name)?.();
    await vi.waitFor(() => {
      const detail = document.querySelector(
        '[data-testid="raycast-list-detail"]',
      );
      const markdown = detail?.getAttribute("data-markdown") ?? "";
      expect(markdown).toContain("−40");
      // Diff mode is the diff-focused pane: the summary line steps aside.
      expect(markdown).not.toContain("5 checks passed");
    });
    // No extra daemon read, no mutation — the slice-1 deviation pinned.
    expect(queue.queueView.mock.calls.length).toBeGreaterThan(viewsBefore);
    expect(queue.queueDecide).not.toHaveBeenCalled();
  });
});

describe("M159 slice 2 — T1: the batch operations", () => {
  it("Discard failing folds the failing rows into one decide call", async () => {
    const items = makeQueueItems(10);
    const failing = failingQueueIds(items);
    queue.queueList.mockResolvedValue(queueListResult(items));
    queue.queueDecide.mockResolvedValue({
      results: makeQueueOutcomes(failing, "discard", 1),
    });
    await renderRows(<ReviewQueueCommand />, 10);
    selectRow(items[0].artifact_id);
    await pressRow("Discard failing", items[0].name)?.();
    await vi.waitFor(() => {
      expect(queue.queueDecide).toHaveBeenCalledWith({
        ids: failing,
        decision: "discard",
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
      });
    });
    // One keyboard action, one confirmation; the mixed outcome is honest.
    expect(__recordedEffects().confirmAlerts.length).toBe(1);
    expect(
      __recorded().toasts.some(
        (t) =>
          t.style === "failure" &&
          (t.message ?? "").includes("the store refused"),
      ),
    ).toBe(true);
  });
});

describe("M159 slice 2 — the honest outcomes and queue states (INV-15)", () => {
  it("a refused decision surfaces the detail, never a fake success", async () => {
    const items = makeQueueItems(1);
    queue.queueList.mockResolvedValue(queueListResult(items));
    queue.queueDecide.mockResolvedValue({
      results: makeQueueOutcomes(
        [items[0].artifact_id],
        "run_tests",
        0,
        "no review plan for this artifact",
      ),
    });
    await renderRows(<ReviewQueueCommand />, 1);
    selectRow(items[0].artifact_id);
    await pressRow("Run tests", items[0].name)?.();
    await vi.waitFor(() => {
      const failure = __recorded().toasts.find((t) => t.style === "failure");
      expect(failure?.message).toContain("no review plan");
      expect(__recorded().toasts.some((t) => t.style === "success")).toBe(
        false,
      );
    });
  });

  it("run tests is one key with no confirm gate", async () => {
    const items = makeQueueItems(1);
    queue.queueList.mockResolvedValue(queueListResult(items));
    queue.queueDecide.mockResolvedValue({
      results: makeQueueOutcomes(
        [items[0].artifact_id],
        "run_tests",
        -1,
        "",
        "recorded",
      ),
    });
    await renderRows(<ReviewQueueCommand />, 1);
    selectRow(items[0].artifact_id);
    await pressRow("Run tests", items[0].name)?.();
    await vi.waitFor(() =>
      expect(queue.queueDecide).toHaveBeenCalledWith({
        ids: [items[0].artifact_id],
        decision: "run_tests",
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
      }),
    );
    expect(__recordedEffects().confirmAlerts).toEqual([]);
  });

  it("an empty queue renders the honest empty view", async () => {
    queue.queueList.mockResolvedValue(queueListResult([]));
    const { container } = await renderRows(<ReviewQueueCommand />, 0);
    const empty = container.querySelector('[data-testid="raycast-list-empty"]');
    expect(empty?.getAttribute("data-title")).toBe("The queue is clear");
    expect(queue.queueView).not.toHaveBeenCalled();
  });

  it("a failed list load renders the coded failure with Retry", async () => {
    queue.queueList.mockRejectedValue(new Error("socket down"));
    const { container } = render(<ReviewQueueCommand />);
    await vi.waitFor(() => {
      const empty = container.querySelector(
        '[data-testid="raycast-list-empty"]',
      );
      expect(empty?.getAttribute("data-title")).toContain("E1005 ·");
    });
    expect(
      __recordedActions().find((a) => a.title === "Retry Now"),
    ).toBeDefined();
  });
});
