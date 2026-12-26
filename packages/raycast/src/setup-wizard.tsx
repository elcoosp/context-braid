import "./i18n";
import { i18n } from "./i18n";
import { useEffect, useMemo, useState } from "react";
import {
  Action,
  ActionPanel,
  Icon,
  List,
  LocalStorage,
  showToast,
  Toast,
} from "@raycast/api";
import { createDoctorRunner } from "./lib/doctorReport";
import { createDaemonGateway } from "./lib/setupGateway";
import {
  emptyWizardState,
  failedSteps,
  loadWizardState,
  runStep,
  skipStep,
  trySaveWizardState,
  wizardPersistOutcome,
  type KeyValueStore,
  type WizardDeps,
  type WizardPersistOutcome,
  type WizardState,
  type WizardStepId,
} from "./lib/setupWizard";
import {
  doctorSummaryLine,
  codedStepDetail,
  overallLabel,
  stepRunActionTitle,
  wizardStepViews,
} from "./view-model/wizard";
import { summarizeDoctor } from "./lib/doctorReport";

/** The "Set up ContextBraid" command (M103, `docs/milestones/M103.md`): a
 * guided, resume-able flow (T2) whose steps are individually re-runnable
 * (A2) and whose evidence comes from the existing M16 doctor and the
 * protocol v2 catalogue — no second diagnosis implementation (T1). */

const wizardStore: KeyValueStore = {
  get: async (key) => (await LocalStorage.getItem<string>(key)) ?? null,
  set: (key, value) => LocalStorage.setItem(key, value),
};

/** Shows the M102 A2 coded failure under the step's own title (M125 T1). */
async function showStepFailure(title: string, err: unknown): Promise<void> {
  await showToast({
    style: Toast.Style.Failure,
    title,
    message: codedStepDetail(err),
  });
}

export default function Command() {
  const [state, setState] = useState<WizardState>(() =>
    emptyWizardState(Date.now()),
  );
  const [loaded, setLoaded] = useState(false);
  const [runningStep, setRunningStep] = useState<WizardStepId | null>(null);
  const [doctorLine, setDoctorLine] = useState<string | null>(null);

  const deps = useMemo<WizardDeps>(() => {
    const doctor = createDoctorRunner();
    const doctorFix = createDoctorRunner({ fix: true });
    const gateway = createDaemonGateway();
    return {
      doctor,
      doctorFix,
      gateway,
      notify: async () => {
        await showToast({
          style: Toast.Style.Success,
          title: i18n._({
            id: "wizardTestToastTitle",
            message: "ContextBraid is watching your agents",
          }),
          message: i18n._({
            id: "wizardTestToastMessage",
            message: "This is what an agent alert looks like",
          }),
        });
      },
      nowMs: Date.now,
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      const stored = await loadWizardState(wizardStore);
      if (!cancelled) {
        if (stored) setState(stored);
        setLoaded(true);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  /** The honest persistence path (M129 U-011): the save is awaited against the
   * store seam and the presentation follows the decision — a refusal reverts
   * to the last stored state and names itself on the shared toast, so the
   * wizard never presents unpersisted progress as applied (INV-15); success
   * copy gates on `persisted` so a refused save never also reports success. */
  const persist = async (next: WizardState): Promise<WizardPersistOutcome> => {
    const persisted = await trySaveWizardState(wizardStore, next);
    const outcome = wizardPersistOutcome(state, next, persisted);
    setState(outcome.state);
    if (!persisted) {
      await showToast({
        style: Toast.Style.Failure,
        title: i18n._({
          id: "wizardPersistFailedToast",
          message: "Progress not saved",
        }),
        message: i18n._({
          id: "wizardPersistFailedDetail",
          message:
            "The step ran, but the wizard could not store its progress. Re-run the step to retry.",
        }),
      });
    }
    return outcome;
  };

  const runOne = async (id: WizardStepId) => {
    setRunningStep(id);
    try {
      const next = await runStep(id, deps, state);
      await persist(next);
      const outcome = next.outcomes[id];
      if (outcome && outcome.status !== "pass") {
        await showToast({
          style:
            outcome.status === "fail"
              ? Toast.Style.Failure
              : Toast.Style.Success,
          title:
            outcome.status === "fail"
              ? i18n._({
                  id: "wizardStepFailedToast",
                  message: "Step needs attention",
                })
              : i18n._({
                  id: "wizardStepSkippedToast",
                  message: "Step skipped",
                }),
          message: outcome.detail,
        });
      }
      if (id === "finalHealth") {
        try {
          const report = await deps.doctor();
          setDoctorLine(doctorSummaryLine(summarizeDoctor(report)));
        } catch (err) {
          // M125 A2: a doctor failure is honest evidence (coded failure),
          // never a silent fall-through to "no evidence yet".
          setDoctorLine(codedStepDetail(err));
        }
      }
    } catch (err) {
      await showStepFailure(
        i18n._({ id: "wizardStepCrashedToast", message: "Step crashed" }),
        err,
      );
    } finally {
      setRunningStep(null);
    }
  };

  const fixProblems = async () => {
    setRunningStep("finalHealth");
    try {
      await deps.doctorFix();
      const targets = failedSteps(state);
      let next = state;
      for (const id of targets) {
        next = await runStep(id, deps, next);
      }
      const saved = await persist(next);
      if (saved.persisted) {
        await showToast({
          style: Toast.Style.Success,
          title: i18n._({
            id: "wizardFixRerunToast",
            message: "Doctor fix pass done — failed steps re-run",
          }),
        });
      }
    } catch (err) {
      await showStepFailure(
        i18n._({ id: "wizardFixFailedToast", message: "Doctor --fix failed" }),
        err,
      );
    } finally {
      setRunningStep(null);
    }
  };

  const resetWizard = async () => {
    const fresh = emptyWizardState(Date.now());
    const saved = await persist(fresh);
    if (saved.persisted) {
      setDoctorLine(null);
      await showToast({
        style: Toast.Style.Success,
        title: i18n._({ id: "wizardResetToast", message: "Wizard reset" }),
      });
    }
  };

  const views = wizardStepViews(state);

  return (
    <List
      isLoading={!loaded || runningStep !== null}
      searchBarPlaceholder={i18n._({
        id: "wizardSearchPlaceholder",
        message: "Filter setup steps",
      })}
    >
      <List.Section title={overallLabel(state)}>
        {views.map((view) => (
          <List.Item
            key={view.id}
            title={view.title}
            subtitle={view.subtitle}
            accessoryTitle={view.statusLabel}
            accessories={[
              view.status === "pass"
                ? { icon: Icon.Checkmark }
                : view.status === "fail"
                  ? { icon: Icon.ExclamationMark }
                  : view.status === "skip"
                    ? { icon: Icon.Minus }
                    : { icon: Icon.Circle },
            ]}
            detail={
              <List.Item.Detail
                markdown={
                  [
                    view.evidence.length > 0 ? `\`${view.evidence}\`` : null,
                    view.id === "finalHealth" && doctorLine ? doctorLine : null,
                  ]
                    .filter((part): part is string => part !== null)
                    .join("\n\n") ||
                  i18n._({
                    id: "wizardNoEvidence",
                    message: "No evidence yet — run the step",
                  })
                }
              />
            }
            actions={
              <ActionPanel>
                <Action
                  title={stepRunActionTitle(state.outcomes[view.id])}
                  icon={Icon.ArrowClockwise}
                  onAction={() => void runOne(view.id)}
                />
                <Action
                  title={i18n._({
                    id: "wizardActionSkipStep",
                    message: "Skip Step",
                  })}
                  icon={Icon.Minus}
                  onAction={() =>
                    void persist(skipStep(view.id, state, Date.now()))
                  }
                />
                <Action
                  title={i18n._({
                    id: "wizardActionFix",
                    message: "Fix Problems (doctor --fix)",
                  })}
                  icon={Icon.Hammer}
                  onAction={() => void fixProblems()}
                />
                <Action
                  title={i18n._({
                    id: "wizardActionReset",
                    message: "Reset Wizard",
                  })}
                  icon={Icon.Trash}
                  onAction={() => void resetWizard()}
                />
              </ActionPanel>
            }
          />
        ))}
      </List.Section>
    </List>
  );
}
