import { i18n } from "../i18n";
import type { DoctorSummary } from "../lib/doctorReport";
import { codedFailureDetail } from "../lib/actionErrors";
import {
  WIZARD_STEP_IDS,
  overallStatus,
  pendingSteps,
  type StepOutcome,
  type WizardState,
  type WizardStepId,
} from "../lib/setupWizard";

/**
 * The setup wizard view-model (M103 T1/T3): localized step labels, honest
 * status glyphs (INV-15 — a skip never renders as green) and the summary
 * line the command header shows. Pure functions; the command entry stays
 * thin (M101 T1 composition).
 */

export interface WizardStepView {
  id: WizardStepId;
  title: string;
  subtitle: string;
  status: StepOutcome["status"] | "pending";
  statusLabel: string;
  evidence: string;
}

/** Localized title for a step. */
export function stepTitle(id: WizardStepId): string {
  switch (id) {
    case "engine":
      return i18n._({
        id: "wizardStepEngineTitle",
        message: "Install & update engine",
      });
    case "repoRoots":
      return i18n._({
        id: "wizardStepRepoRootsTitle",
        message: "Choose repository roots",
      });
    case "pairBrowsers":
      return i18n._({
        id: "wizardStepPairBrowsersTitle",
        message: "Pair browsers",
      });
    case "enablePlatforms":
      return i18n._({
        id: "wizardStepEnablePlatformsTitle",
        message: "Enable platforms",
      });
    case "permissions":
      return i18n._({
        id: "wizardStepPermissionsTitle",
        message: "Grant permissions",
      });
    case "testNotification":
      return i18n._({
        id: "wizardStepTestNotificationTitle",
        message: "Send a test notification",
      });
    case "finalHealth":
      return i18n._({
        id: "wizardStepFinalHealthTitle",
        message: "Final health check",
      });
  }
}

/** One-line explanation shown under the step title. */
export function stepSubtitle(id: WizardStepId): string {
  switch (id) {
    case "engine":
      return i18n._({
        id: "wizardStepEngineSubtitle",
        message:
          "Verifies the daemon is alive and the update self-check passes",
      });
    case "repoRoots":
      return i18n._({
        id: "wizardStepRepoRootsSubtitle",
        message:
          "Lists the repositories discovered under your configured roots",
      });
    case "pairBrowsers":
      return i18n._({
        id: "wizardStepPairBrowsersSubtitle",
        message:
          "Checks the native-messaging manifests for your installed browsers",
      });
    case "enablePlatforms":
      return i18n._({
        id: "wizardStepEnablePlatformsSubtitle",
        message: "Reviews the sensing preferences synced with the daemon",
      });
    case "permissions":
      return i18n._({
        id: "wizardStepPermissionsSubtitle",
        message: "Checks the private run directory and macOS permissions",
      });
    case "testNotification":
      return i18n._({
        id: "wizardStepTestNotificationSubtitle",
        message:
          "Shows a test alert so you recognize ContextBraid's notifications",
      });
    case "finalHealth":
      return i18n._({
        id: "wizardStepFinalHealthSubtitle",
        message: "Runs the full doctor and requires zero failures",
      });
  }
}

/** Honest per-status label (INV-15). */
export function statusLabel(status: StepOutcome["status"] | "pending"): string {
  switch (status) {
    case "pass":
      return i18n._({ id: "wizardStatusPass", message: "Done" });
    case "fail":
      return i18n._({ id: "wizardStatusFail", message: "Needs attention" });
    case "skip":
      return i18n._({ id: "wizardStatusSkip", message: "Skipped" });
    case "pending":
      return i18n._({ id: "wizardStatusPending", message: "Not run yet" });
  }
}

/** Localized overall verdict for the header. */
export function overallLabel(state: WizardState): string {
  switch (overallStatus(state)) {
    case "green":
      return i18n._({
        id: "wizardOverallGreen",
        message: "Setup complete — doctor is green",
      });
    case "attention":
      return i18n._({
        id: "wizardOverallAttention",
        message: "Setup incomplete — steps skipped or pending",
      });
    case "blocked":
      return i18n._({
        id: "wizardOverallBlocked",
        message: "Setup blocked — fix the failing steps",
      });
  }
}

/** The localized "Run" / "Re-run" action title for a step (M103 A2). */
export function stepRunActionTitle(outcome: StepOutcome | undefined): string {
  return outcome === undefined
    ? i18n._({ id: "wizardActionRunStep", message: "Run Step" })
    : i18n._({ id: "wizardActionRerunStep", message: "Re-run Step" });
}

/** The doctor counter summary rendered for the final-health detail. */
export function doctorSummaryLine(summary: DoctorSummary): string {
  const parts = [
    `${summary.passed} ${i18n._({ id: "doctorSummaryPassed", message: "passed" })}`,
    `${summary.warned} ${i18n._({ id: "doctorSummaryWarned", message: "warnings" })}`,
    `${summary.failed} ${i18n._({ id: "doctorSummaryFailed", message: "failures" })}`,
    `${summary.skipped} ${i18n._({ id: "doctorSummarySkipped", message: "skipped" })}`,
  ];
  return `${parts.join(" · ")} (${summary.total} ${i18n._({ id: "doctorSummaryChecks", message: "checks" })})`;
}

/** Builds the full step list for the command. */
export function wizardStepViews(state: WizardState): WizardStepView[] {
  return WIZARD_STEP_IDS.map((id) => {
    const outcome = state.outcomes[id];
    const status = outcome?.status ?? "pending";
    return {
      id,
      title: stepTitle(id),
      subtitle: stepSubtitle(id),
      status,
      statusLabel: statusLabel(status),
      evidence: outcome?.detail ?? "",
    };
  });
}

/** The next step to suggest running (the header's primary action). */
export function nextPendingStep(state: WizardState): WizardStepId | undefined {
  return pendingSteps(state)[0];
}

/**
 * M125 T1 (`docs/milestones/M125.md`): the coded step-failure detail —
 * `E-code · title — remedy` from the M102 catalogue mapping, so the
 * wizard's toasts and evidence line never render raw `String(err)` (A2).
 */
export function codedStepDetail(err: unknown): string {
  return codedFailureDetail(err);
}
