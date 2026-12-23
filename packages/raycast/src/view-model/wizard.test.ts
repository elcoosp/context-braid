import { describe, expect, it } from "vitest";
import {
  emptyWizardState,
  overallStatus,
  skipStep,
  type WizardState,
} from "../lib/setupWizard";
import { reportFrom } from "../lib/setupWizard.test-helpers";
import {
  doctorSummaryLine,
  overallLabel,
  stepRunActionTitle,
  wizardStepViews,
} from "./wizard";
import { parseDoctorReport, summarizeDoctor } from "../lib/doctorReport";

/**
 * The setup wizard view-model (M103 T1/T3): localized labels, honest
 * status glyphs (INV-15) and the doctor summary line. The engine
 * behaviour itself is covered by `src/lib/setupWizard.test.ts`; here the
 * rendering contract is pinned — including M103 A2's "Re-run Step" wording.
 */
describe("view-model/wizard", () => {
  it("renders all seven steps with pending status for a fresh state", () => {
    const views = wizardStepViews(emptyWizardState(1));
    expect(views).toHaveLength(7);
    expect(views.map((v) => v.status)).toEqual(Array(7).fill("pending"));
    expect(views[0].title).toBe("Install & update engine");
    expect(views[6].title).toBe("Final health check");
  });

  it("marks a recorded fail as Needs attention and carries the evidence", async () => {
    const failing = reportFrom([
      {
        id: "daemon.alive",
        status: "fail",
        evidence: "socket missing",
        remedyId: "remedy.daemon.start",
      },
    ]);
    const deps = {
      doctor: async () => failing,
      doctorFix: async () => failing,
      gateway: {
        listRepos: async () => [],
        addRepo: async (path: string) => ({
          repo_name: "x",
          path,
          pinned: true,
        }),
        setRepoRoot: async () => undefined,
        getDashboard: async () => ({ browsers: [] }),
        getConfig: async () => ({
          auto_download_zip: false,
          favorite_editor: "zed",
          notify_when_focused: false,
        }),
        setConfig: async () => [] as string[],
      },
      notify: async () => undefined,
      nowMs: () => 1,
    };
    const { runStep } = await import("../lib/setupWizard");
    const state = await runStep("engine", deps, emptyWizardState(1));
    const view = wizardStepViews(state).find((v) => v.id === "engine");
    expect(view?.status).toBe("fail");
    expect(view?.statusLabel).toBe("Needs attention");
    expect(view?.evidence).toContain("daemon.alive");
  });

  it("A2 — the action label flips from Run Step to Re-run Step once recorded", () => {
    const state = skipStep("engine", emptyWizardState(1), 1);
    expect(stepRunActionTitle(undefined)).toBe("Run Step");
    expect(stepRunActionTitle(state.outcomes.engine)).toBe("Re-run Step");
  });

  it("the overall label is honest about skips and blocks (INV-15)", () => {
    let state: WizardState = emptyWizardState(1);
    state = skipStep("engine", state, 1);
    expect(overallStatus(state)).toBe("attention");
    expect(overallLabel(state)).toBe(
      "Setup incomplete — steps skipped or pending",
    );
  });

  it("formats the doctor summary counters", () => {
    const report = parseDoctorReport(
      JSON.stringify([
        { id: "a", status: "pass", evidence: "", remedy_id: null },
        { id: "b", status: "warn", evidence: "", remedy_id: "r" },
        { id: "c", status: "fail", evidence: "", remedy_id: "r" },
        { id: "d", status: "skip", evidence: "", remedy_id: null },
      ]),
    );
    expect(doctorSummaryLine(summarizeDoctor(report))).toBe(
      "1 passed · 1 warnings · 1 failures · 1 skipped (4 checks)",
    );
  });
});
