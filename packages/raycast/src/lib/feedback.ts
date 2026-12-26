import { Clipboard, showToast, Toast } from "@raycast/api";
import { i18n } from "../i18n";
import { codedFailureDetail, showActionFailure } from "./actionErrors";

/**
 * The M129 round-3 honest feedback decisions (the raycast twin of the
 * extension's `copyFeedback`/`toggleOutcome` seams from slices 1-2):
 * clipboard writes and daemon preference syncs that fail NAME THEMSELVES
 * on the shared toast (INV-15 honest state) instead of rejecting into a
 * silent, unhandled promise — the U-001 violation class the earlier
 * rounds fixed on the popup and the options page, carried to the raycast
 * surface. Pinned by `m129_raycast_feedback.test.tsx`.
 */

/** Options for {@link copyWithFeedback} — the surface-localized titles. */
export interface CopyFeedbackOptions {
  successTitle: string;
  failureTitle: string;
}

export interface CopyOutcome {
  copied: boolean;
}

/** The shared copy-toast titles (M129 round 3): localized once, reused by
 * every raycast copy site — cockpit empty states, menu bar, pin tab (INV-07). */
export function copyTitles(): CopyFeedbackOptions {
  return {
    successTitle: i18n._({ id: "raycastCopied", message: "Copied" }),
    failureTitle: i18n._({ id: "raycastCopyFailed", message: "Copy failed" }),
  };
}

/**
 * The honest copy decision (U-015): records the content, confirms the
 * success and routes a rejected write through the coded failure toast —
 * never a bare `void Clipboard.copy(...)`.
 */
export async function copyWithFeedback(
  content: string,
  options: CopyFeedbackOptions,
): Promise<CopyOutcome> {
  try {
    await Clipboard.copy(content);
    await showToast({
      style: Toast.Style.Success,
      title: options.successTitle,
    });
    return { copied: true };
  } catch (err) {
    await showToast({
      style: Toast.Style.Failure,
      title: options.failureTitle,
      message: codedFailureDetail(err),
    });
    return { copied: false };
  }
}

/**
 * The daemon-side preference payload the cockpit syncs from its Raycast
 * preferences (M108's daemon-owned settings seam).
 */
export interface DaemonPreferences {
  auto_download_zip: boolean;
  favorite_editor: string;
  notify_when_focused: boolean;
}

/** Anything with the cockpit controller's `requestAction` seam. */
interface PreferenceSyncTarget {
  requestAction(method: string, params: unknown): Promise<unknown>;
}

/**
 * The honest preference-sync decision (U-016): the daemon learns the
 * Raycast preferences through `config.set`; a rejection means the daemon
 * never saw the setting the preferences UI presents as chosen, so it
 * surfaces the coded failure instead of being swallowed.
 */
export async function syncDaemonPreferences(
  controller: PreferenceSyncTarget,
  params: DaemonPreferences,
): Promise<boolean> {
  try {
    await controller.requestAction("config.set", params);
    return true;
  } catch (err) {
    await showActionFailure(err);
    return false;
  }
}
