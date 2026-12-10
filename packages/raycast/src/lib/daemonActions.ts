import { showToast, Toast } from "@raycast/api";
import { i18n } from "../i18n";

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
    await showToast({
      style: Toast.Style.Failure,
      title: i18n._({ id: "actionFailed", message: "Action failed" }),
      message: String(err),
    });
  }
}
