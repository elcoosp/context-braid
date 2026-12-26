import { describe, expect, it } from "vitest";
import type { DoctorCheck, DoctorReport } from "./doctorReport";
import {
  WIZARD_STATE_KEY,
  WIZARD_STEP_IDS,
  emptyWizardState,
  loadWizardState,
  overallStatus,
  pendingSteps,
  runStep,
  saveWizardState,
  skipStep,
  wizardPersistOutcome,
  type KeyValueStore,
  type WizardDeps,
  type WizardState,
} from "./setupWizard";
import { reportFrom } from "./setupWizard.test-helpers";

/**
 * M103 (`docs/milestones/M103.md`) — the Raycast setup wizard engine.
 * Every test quotes the acceptance criterion it encodes:
 *
 * > **A2.** Every step is individually re-runnable.
 * > **T2.** Resume-able state, skip options, and a "Fix problems" entry
 * > that runs `doctor --fix`.
 * > **A1.** A new user reaches a green doctor state in < 3 minutes in
 * > usability testing.
 *
 * The engine is pure TypeScript (M0 H-068): doctor runs, daemon calls,
 * the notification and the clock are injected, so the tests are
 * deterministic without sleeps (M24).
 */

function memoryStore(
  initial: Record<string, string> = {},
): KeyValueStore & { map: Map<string, string> } {
  const map = new Map(Object.entries(initial));
  return {
    map,
    async get(key) {
      return map.get(key) ?? null;
    },
    async set(key, value) {
      map.set(key, value);
    },
    async remove(key) {
      map.delete(key);
    },
  };
}

interface DoctorOverrides {
  daemonAlive?: DoctorCheck["status"];
  updateSelfcheck?: DoctorCheck["status"];
  hostManifests?: DoctorCheck["status"];
  runPermissions?: DoctorCheck["status"];
  tccAccessibility?: DoctorCheck["status"];
  tccScreenCapture?: DoctorCheck["status"];
}

function doctorReport(overrides: DoctorOverrides = {}): DoctorReport {
  const status = (
    id: string,
    fallback: DoctorCheck["status"],
  ): DoctorCheck => ({
    id,
    status: fallback,
    evidence: fallback === "pass" ? "ok" : "degraded",
    remedyId: fallback === "pass" ? null : "remedy.test",
  });
  return reportFrom([
    status("daemon.alive", overrides.daemonAlive ?? "pass"),
    status("update.selfcheck", overrides.updateSelfcheck ?? "pass"),
    status("host.manifests", overrides.hostManifests ?? "pass"),
    status("run.permissions", overrides.runPermissions ?? "pass"),
    status("tcc.accessibility", overrides.tccAccessibility ?? "pass"),
    status("tcc.screen_capture", overrides.tccScreenCapture ?? "pass"),
  ]);
}

function deps(overrides: Partial<WizardDeps> = {}): WizardDeps {
  return {
    doctor: overrides.doctor ?? (async () => doctorReport()),
    doctorFix: overrides.doctorFix ?? (async () => doctorReport()),
    gateway: overrides.gateway ?? {
      listRepos: async () => [
        { name: "braid", path: "/dev/braid", pinned: true },
      ],
      addRepo: async (path) => ({ repo_name: "added", path, pinned: true }),
      setRepoRoot: async () => undefined,
      getDashboard: async () => ({ browsers: ["chrome", "firefox"] }),
      getConfig: async () => ({
        auto_download_zip: false,
        favorite_editor: "zed",
        notify_when_focused: false,
      }),
      setConfig: async () => ["auto_download_zip"],
    },
    notify: overrides.notify ?? (async () => undefined),
    nowMs: overrides.nowMs ?? (() => 1_700_000_000_000),
  };
}

describe("lib/setupWizard", () => {
  it("M103 A2 — every step is individually re-runnable, and a rerun replaces the outcome", async () => {
    let call = 0;
    const doctor = async () => {
      call += 1;
      return call === 1
        ? doctorReport({ daemonAlive: "fail" })
        : doctorReport();
    };
    const d = deps({ doctor });
    let state = await runStep("engine", d, emptyWizardState(1_700_000_000_000));
    expect(state.outcomes.engine?.status).toBe("fail");

    // Re-run the same step once the failure is fixed: outcome replaced, others untouched.
    state = await runStep("engine", d, state);
    expect(state.outcomes.engine?.status).toBe("pass");
    expect(call).toBe(2);
    expect(state.outcomes.repoRoots).toBeUndefined();
  });

  it("runs the seven plan steps in order and derives the green state (A1)", async () => {
    const d = deps();
    expect(WIZARD_STEP_IDS).toEqual([
      "engine",
      "repoRoots",
      "pairBrowsers",
      "enablePlatforms",
      "permissions",
      "testNotification",
      "finalHealth",
    ]);
    let state = emptyWizardState(1_700_000_000_000);
    for (const id of WIZARD_STEP_IDS) {
      state = await runStep(id, d, state);
    }
    expect(overallStatus(state)).toBe("green");
    expect(state.outcomes.finalHealth?.status).toBe("pass");
  });

  it("keeps failing steps out of the green verdict but still skippable (T2)", async () => {
    const d = deps({
      doctor: async () => doctorReport({ tccAccessibility: "fail" }),
    });
    let state = emptyWizardState(1_700_000_000_000);
    for (const id of WIZARD_STEP_IDS) {
      state = await runStep(id, d, state);
    }
    expect(overallStatus(state)).toBe("blocked");

    // The user may explicitly skip a step; a skip is honest (INV-15) but not green.
    state = skipStep("permissions", state, 1_700_000_000_500);
    expect(state.outcomes.permissions?.status).toBe("skip");
    // finalHealth still reports the doctor's failure honestly, so the user
    // skips it too: no fail remains, but a skip is never green (INV-15).
    state = skipStep("finalHealth", state, 1_700_000_000_600);
    expect(overallStatus(state)).toBe("attention");
  });

  it("resumes from the store and honors previously recorded outcomes (T2)", async () => {
    const store = memoryStore();
    let state = await runStep(
      "engine",
      deps(),
      emptyWizardState(1_700_000_000_000),
    );
    state = skipStep("pairBrowsers", state, 1_700_000_000_100);
    await saveWizardState(store, state);

    const resumed = await loadWizardState(store);
    expect(resumed).not.toBeNull();
    expect(resumed?.outcomes.engine?.status).toBe("pass");
    expect(resumed?.outcomes.pairBrowsers?.status).toBe("skip");
    expect(pendingSteps(resumed as WizardState)).toEqual([
      "repoRoots",
      "enablePlatforms",
      "permissions",
      "testNotification",
      "finalHealth",
    ]);
  });

  it("tolerates a corrupt or foreign store payload by starting fresh", async () => {
    const store = memoryStore({ [WIZARD_STATE_KEY]: "{{{not json" });
    expect(await loadWizardState(store)).toBeNull();

    const foreign = memoryStore({
      [WIZARD_STATE_KEY]: JSON.stringify({ version: 99 }),
    });
    expect(await loadWizardState(foreign)).toBeNull();
  });

  it("maps doctor failures onto the right steps (engine, pairBrowsers, permissions)", async () => {
    const d = deps({
      doctor: async () =>
        doctorReport({ daemonAlive: "fail", hostManifests: "warn" }),
    });
    const engineState = await runStep("engine", d, emptyWizardState(1));
    expect(engineState.outcomes.engine?.status).toBe("fail");
    expect(engineState.outcomes.engine?.detail).toContain("daemon.alive");

    const pairState = await runStep("pairBrowsers", d, emptyWizardState(1));
    expect(pairState.outcomes.pairBrowsers?.status).toBe("pass");
    expect(pairState.outcomes.pairBrowsers?.detail).toContain("warn");

    const permD = deps({
      doctor: async () => doctorReport({ runPermissions: "fail" }),
    });
    const permState = await runStep("permissions", permD, emptyWizardState(1));
    expect(permState.outcomes.permissions?.status).toBe("fail");
  });

  it("records the notification step through the injected notifier (T1)", async () => {
    let notified = 0;
    const d = deps({ notify: async () => void (notified += 1) });
    const state = await runStep("testNotification", d, emptyWizardState(1));
    expect(notified).toBe(1);
    expect(state.outcomes.testNotification?.status).toBe("pass");
  });

  it("captures the repo catalogue into the repoRoots outcome (T1)", async () => {
    const d = deps({
      gateway: {
        ...deps().gateway,
        listRepos: async () => [
          { name: "braid", path: "/dev/braid", pinned: true },
          { name: "guiwright", path: "/dev/guiwright", pinned: false },
        ],
      },
    });
    const state = await runStep("repoRoots", d, emptyWizardState(1));
    expect(state.outcomes.repoRoots?.status).toBe("pass");
    expect(state.outcomes.repoRoots?.data.repoNames).toEqual([
      "braid",
      "guiwright",
    ]);
  });
});

/**
 * M129 slice 4 — U-011 (`docs/usability/findings.toml`): the wizard's
 * `persist` swallowed `saveWizardState` failures, presenting step progress
 * the store refused to keep. The decision is pinned here as a pure
 * function — the revert-and-notice shape of the extension fix pass:
 *
 * > **U-011.** … the step toast reports success, the in-session state
 * > shows the step done, and the persistence failure surfaces only as the
 * > wizard presenting every step as unrun on the next launch.
 */
describe("M129 slice 4 — U-011 the persistence outcome decision", () => {
  it("an accepted save keeps the new state", () => {
    const previous = emptyWizardState(1_000);
    const next = skipStep("engine", previous, 2_000);
    const outcome = wizardPersistOutcome(previous, next, true);
    expect(outcome.persisted).toBe(true);
    expect(outcome.state).toBe(next);
  });

  it("a refused save reverts the presentation to the stored state", () => {
    const previous = emptyWizardState(1_000);
    const next = skipStep("engine", previous, 2_000);
    const outcome = wizardPersistOutcome(previous, next, false);
    expect(outcome.persisted).toBe(false);
    expect(outcome.state).toBe(previous);
  });
});
