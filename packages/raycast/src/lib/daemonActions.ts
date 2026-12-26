import { showToast, Toast } from "@raycast/api";
import type { ProjectWorkspace } from "@context-braid/client";
import { i18n } from "../i18n";
import type { LiveDashboard } from "./live";
import { codedFailureDetail, showActionFailure } from "./actionErrors";

/**
 * H-055: every daemon action runs through this helper so failures surface as
 * a toast (previously unhandled promise rejections) and successes give
 * feedback. Extracted from the cockpit for M101 T2 (tested modules); M102
 * upgrades the failure path to coded, localized toasts.
 */
export async function runDaemonAction(
  label: string,
  action: () => Promise<void>,
): Promise<void> {
  try {
    await action();
    await showToast({ style: Toast.Style.Success, title: label });
  } catch (err) {
    // M129 round 3 (U-017): the body is the coded catalogue failure —
    // never raw `String(err)` (M125 T1/A2, the rule every other surface
    // already follows).
    await showToast({
      style: Toast.Style.Failure,
      title: i18n._({ id: "actionFailed", message: "Action failed" }),
      message: codedFailureDetail(err),
    });
  }
}

/**
 * The optimistic mute toggle (M102 T2, extracted from the cockpit to keep
 * the M101 A1 line budget): the row updates immediately, the daemon's own
 * event reconciles, failures roll back with a coded toast (A2).
 */
export function toggleRepoMute(
  controller: LiveDashboard,
  proj: ProjectWorkspace,
  muteMinutes: number,
): void {
  const now = Date.now();
  const isMuted = (proj.muted_until_ms ?? 0) > now;
  if (isMuted) {
    controller.optimisticUnmute(proj.repo_name, now);
  } else {
    controller.optimisticMute(proj.repo_name, now + muteMinutes * 60_000, now);
  }
  controller
    .requestAction("repo.mute", {
      repo_name: proj.repo_name,
      duration_ms: muteMinutes * 60_000,
    })
    .then(() =>
      showToast({
        style: Toast.Style.Success,
        title: isMuted
          ? i18n._({
              id: "mEyGmz",
              message: "Alerts unmuted for {0}",
              values: { 0: proj.repo_name },
            })
          : i18n._({
              id: "rRzI8x",
              message: "Muted {0} for {muteMinutes}m",
              values: { 0: proj.repo_name, muteMinutes },
            }),
      }),
    )
    .catch((err: unknown) => {
      controller.rollbackOptimistic(proj.repo_name);
      void showActionFailure(err);
    });
}
