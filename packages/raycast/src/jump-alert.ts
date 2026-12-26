import { i18n } from "./i18n";
import "./i18n";
import { showHUD, showToast, Toast } from "@raycast/api";
import { queryDaemon } from "./socketClient";
import { codedFailureDetail } from "./lib/actionErrors";

/**
 * M129 round 3 (U-014): the command carries the same H-055/M125-T1 failure
 * path as its no-view siblings (`cycle-project`, `show-logs`) — a daemon
 * failure surfaces as the coded, localized failure toast and the command
 * still rejects (the Raycast exit log), never a raw crash UI with no
 * explanation.
 */
export default async function Command() {
  try {
    await queryDaemon({ type: "jump_next_alert" });
  } catch (err) {
    await showToast({
      style: Toast.Style.Failure,
      title: i18n._({
        id: "jumpAlertFailedToast",
        message: "Jump failed",
      }),
      message: codedFailureDetail(err),
    });
    throw err;
  }
  await showHUD(
    i18n._({
      id: "Q0dD37",
      message: "Jumped to next agent alert",
    }),
  );
}
