import "./i18n";
import { i18n } from "./i18n";
import { open, showHUD, showToast, Toast } from "@raycast/api";
import { codedFailureDetail } from "./lib/actionErrors";
import os from "node:os";
import path from "node:path";

/**
 * M15 T4 (`docs/milestones/M15.md`): the "Show Logs" action. The daemon's
 * structured logs live in the private 0700 directory
 * `~/Library/Logs/ContextBraid` (M15 goal — never the world-readable `/tmp`
 * files the M0 audit found); this command reveals that directory in Finder
 * so a user can attach redacted excerpts to a support request.
 */
export default async function Command() {
  const logsDir = path.join(os.homedir(), "Library", "Logs", "ContextBraid");
  try {
    await open(logsDir);
    await showHUD(
      i18n._({ id: "oW3vRk", message: "Opened ContextBraid logs" }),
    );
  } catch (err) {
    // H-055 pattern: failures surface as a Raycast error toast, never a
    // world-readable log file. M125 T1: the body is the coded catalogue
    // failure — never raw `String(err)` (A2).
    await showToast({
      style: Toast.Style.Failure,
      title: i18n._({ id: "pX9nQs", message: "Could not open logs" }),
      message: codedFailureDetail(err),
    });
    throw err;
  }
}
