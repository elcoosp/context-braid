import { i18n } from "../i18n";
import type { InboxItem } from "../lib/agentInbox";
import type { PinCandidate } from "../lib/pinTab";
import type { SessionSummary } from "../lib/sessionsSearch";
/**
 * The M105 command view-models: localized, honest labels for the Agent
 * Inbox rows (T1), the pin candidates' matching explanation (T1) and the
 * Search Sessions rows. Pure functions; commands stay thin (M101 T1).
 */

/** The localized reason label for an inbox row (INV-15: honest state). */
export function inboxReasonLabel(item: InboxItem): string {
  switch (item.reason) {
    case "needs_attention":
      return i18n._({ id: "inboxReasonNeedsAttention", message: "Needs help" });
    case "zip_ready":
      return i18n._({ id: "inboxReasonZipReady", message: "ZIP ready" });
    case "project_alert":
      return i18n._({ id: "inboxReasonProjectAlert", message: "Repo alert" });
  }
}

/** The per-browser display name (reuses the cockpit's known-browser vocabulary). */
export function browserLabel(browser: string): string {
  const known: Record<string, string> = {
    chrome: "Chrome",
    brave: "Brave",
    edge: "Edge",
    firefox: "Firefox",
    safari: "Safari",
    arc: "Arc",
    editor: "Editor",
  };
  return known[browser.toLowerCase()] ?? browser;
}

/** The localized explanation for a pin candidate (M105 T1). */
export function pinCandidateSubtitle(candidate: PinCandidate): string {
  if (candidate.matchedOn.length === 0) {
    return i18n._({
      id: "pinCandidateNoMatch",
      message: "No automatic signals — pin to teach the matcher",
    });
  }
  return i18n._({
    id: "pinCandidateMatchedOn",
    message: "Matched on {fields} · score {score}",
    values: {
      fields: candidate.matchedOn.join(", "),
      score: candidate.score,
    },
  });
}

/** The localized session kind label (the M72 uniform kinds). */
export function sessionKindLabel(kind: SessionSummary["kind"]): string {
  switch (kind) {
    case "web":
      return i18n._({ id: "sessionKindWeb", message: "Web agent" });
    case "cli":
      return i18n._({ id: "sessionKindCli", message: "CLI agent" });
    case "editor":
      return i18n._({ id: "sessionKindEditor", message: "Editor agent" });
    default:
      return kind;
  }
}

/** One line of session metadata (repo · turns · age). */
export function sessionMetaLine(
  session: SessionSummary,
  nowMs: number,
): string {
  const ageMs = Math.max(0, nowMs - session.last_activity_ms);
  const minutes = Math.floor(ageMs / 60_000);
  const age =
    minutes < 1
      ? i18n._({ id: "sessionAgeNow", message: "just now" })
      : i18n._({
          id: "sessionAgeMinutes",
          message: "{minutes} min ago",
          values: { minutes },
        });
  const repo =
    session.repo ?? i18n._({ id: "sessionRepoUnknown", message: "unmatched" });
  return `${repo} · ${session.turn_count} ${i18n._({ id: "sessionTurns", message: "turns" })} · ${age}`;
}
