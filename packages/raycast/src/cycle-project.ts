import "./i18n";
import { showToast, Toast } from "@raycast/api";
import { queryDaemon } from "./socketClient";
import { codedFailureDetail } from "./lib/actionErrors";
import { i18n } from "./i18n";

export default async function Command() {
  try {
    const res = await queryDaemon({ type: "cycle_project", repo_name: null });
    console.info("[ContextBraid:Cycle]", JSON.stringify(res));
  } catch (err) {
    // H-055: failures surface as a Raycast error toast instead of a
    // world-readable /tmp log file (M0 H-005). M125 T1: the toast carries
    // the coded catalogue failure — never raw `String(err)` (A2).
    await showToast({
      style: Toast.Style.Failure,
      title: i18n._({
        id: "cycleFailedToast",
        message: "Cycle failed",
      }),
      message: codedFailureDetail(err),
    });
    throw err;
  }
}
