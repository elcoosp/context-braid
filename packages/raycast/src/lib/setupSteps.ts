import type { DoctorReport } from "./doctorReport";
import type { StepOutcome, WizardDeps, WizardStepId } from "./setupWizard";

/**
 * The M103 step runners (`docs/milestones/M103.md` T1): each wizard step's
 * evidence gathering, split out of `setupWizard.ts` by the M101 A1
 * 300-line budget; the orchestration (run/skip/resume semantics) stays in
 * `setupWizard.ts`. Every runner maps failures onto an honest
 * `StepOutcome` (INV-15) and carries non-sensitive evidence only (INV-11).
 */
import { i18n } from "../i18n";

/** Steps whose doctor checks gate the "Install & update engine" step. */
const ENGINE_CHECKS = [
  "daemon.alive",
  "update.selfcheck",
  "binary.signature",
  "launch.agent",
] as const;

/** Steps whose doctor checks gate the "Grant permissions" step. */
const PERMISSION_CHECKS = [
  "run.permissions",
  "tcc.accessibility",
  "tcc.screen_capture",
] as const;

function outcome(
  status: StepOutcome["status"],
  detail: string,
  data: Record<string, unknown>,
  atMs: number,
): StepOutcome {
  return { status, detail: detail.slice(0, 2_000), data, atMs };
}

/** Worst verdict across the named checks; warn/skip stay visible but pass. */
function worstOf(
  report: DoctorReport,
  ids: readonly string[],
): { verdict: "pass" | "fail"; detail: string } {
  let worst: "pass" | "warn" | "fail" | "skip" = "pass";
  const parts: string[] = [];
  for (const id of ids) {
    const check = report.check(id);
    if (!check) continue;
    parts.push(`${check.id}: ${check.status} (${check.evidence})`);
    if (check.status === "fail") worst = "fail";
    else if (check.status === "warn" && worst === "pass") worst = "warn";
    else if (check.status === "skip" && worst === "pass") worst = "skip";
  }
  return {
    verdict: worst === "fail" ? "fail" : "pass",
    detail: parts.length > 0 ? parts.join("; ") : "no evidence",
  };
}

async function runEngineStep(
  deps: WizardDeps,
  atMs: number,
): Promise<StepOutcome> {
  try {
    const report = await deps.doctor();
    const verdict = worstOf(report, ENGINE_CHECKS);
    return outcome(
      verdict.verdict,
      verdict.detail,
      {
        daemonAlive: report.check("daemon.alive")?.status ?? "skip",
        updateSelfcheck: report.check("update.selfcheck")?.status ?? "skip",
      },
      atMs,
    );
  } catch (err) {
    return outcome("fail", String(err), {}, atMs);
  }
}

async function runRepoRootsStep(
  deps: WizardDeps,
  atMs: number,
): Promise<StepOutcome> {
  try {
    const repos = await deps.gateway.listRepos();
    const repoNames = repos.map((repo) => repo.name);
    if (repos.length === 0) {
      return outcome(
        "fail",
        i18n._({
          id: "wizardNoRepos",
          message: "no repositories discovered yet",
        }),
        { repoNames },
        atMs,
      );
    }
    return outcome(
      "pass",
      i18n._({ id: "wizardReposFound", message: "repositories discovered" }),
      { repoNames },
      atMs,
    );
  } catch (err) {
    return outcome("fail", String(err), {}, atMs);
  }
}

async function runPairBrowsersStep(
  deps: WizardDeps,
  atMs: number,
): Promise<StepOutcome> {
  try {
    const [report, dashboard] = await Promise.all([
      deps.doctor(),
      deps.gateway.getDashboard(),
    ]);
    const manifests = worstOf(report, ["host.manifests"]);
    const data = {
      browsers: dashboard.browsers,
      manifests: report.check("host.manifests")?.status ?? "skip",
    };
    return outcome(manifests.verdict, manifests.detail, data, atMs);
  } catch (err) {
    return outcome("fail", String(err), {}, atMs);
  }
}

async function runEnablePlatformsStep(
  deps: WizardDeps,
  atMs: number,
): Promise<StepOutcome> {
  try {
    const config = await deps.gateway.getConfig();
    // Review step: passes once the current prefs are recorded; the command
    // UI toggles through `setConfig` and re-runs this step (A2).
    return outcome(
      "pass",
      "config read",
      {
        autoDownloadZip: config.auto_download_zip,
        notifyWhenFocused: config.notify_when_focused,
        favoriteEditor: config.favorite_editor,
      },
      atMs,
    );
  } catch (err) {
    return outcome("fail", String(err), {}, atMs);
  }
}

async function runPermissionsStep(
  deps: WizardDeps,
  atMs: number,
): Promise<StepOutcome> {
  try {
    const report = await deps.doctor();
    const verdict = worstOf(report, PERMISSION_CHECKS);
    return outcome(verdict.verdict, verdict.detail, {}, atMs);
  } catch (err) {
    return outcome("fail", String(err), {}, atMs);
  }
}

async function runTestNotificationStep(
  deps: WizardDeps,
  atMs: number,
): Promise<StepOutcome> {
  try {
    await deps.notify();
    return outcome(
      "pass",
      i18n._({ id: "wizardTestNotified", message: "test notification shown" }),
      {},
      atMs,
    );
  } catch (err) {
    return outcome("fail", String(err), {}, atMs);
  }
}

async function runFinalHealthStep(
  deps: WizardDeps,
  atMs: number,
): Promise<StepOutcome> {
  try {
    const report = await deps.doctor();
    if (report.green) {
      return outcome(
        "pass",
        i18n._({ id: "wizardDoctorGreen", message: "doctor is green" }),
        { failed: 0, warned: report.warnedIds.length },
        atMs,
      );
    }
    return outcome(
      "fail",
      report.failedIds.join(", "),
      {
        failed: report.failedIds.length,
        warned: report.warnedIds.length,
        failedIds: report.failedIds,
      },
      atMs,
    );
  } catch (err) {
    return outcome("fail", String(err), {}, atMs);
  }
}

/** One runner per plan step, keyed by step id (M103 T1 order). */
export const STEP_RUNNERS: Record<
  WizardStepId,
  (deps: WizardDeps, atMs: number) => Promise<StepOutcome>
> = {
  engine: runEngineStep,
  repoRoots: runRepoRootsStep,
  pairBrowsers: runPairBrowsersStep,
  enablePlatforms: runEnablePlatformsStep,
  permissions: runPermissionsStep,
  testNotification: runTestNotificationStep,
  finalHealth: runFinalHealthStep,
};
