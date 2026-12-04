import "./i18n";
import { showToast, Toast } from "@raycast/api";
import { queryDaemon } from "./socketClient";

export default async function Command() {
  try {
    const res = await queryDaemon({ type: "cycle_project", repo_name: null });
    console.info("[ContextBraid:Cycle]", JSON.stringify(res));
  } catch (err) {
    // H-055: failures surface as a Raycast error toast instead of a
    // world-readable /tmp log file (M0 H-005).
    await showToast({
      style: Toast.Style.Failure,
      title: "Cycle failed",
      message: String(err),
    });
    throw err;
  }
}
