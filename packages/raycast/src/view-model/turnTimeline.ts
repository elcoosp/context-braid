import { i18n } from "../i18n";
import { formatRelativeAge } from "./ages";
import { sanitizeMarkdownText } from "./titles";

/**
 * Turn-timeline view-model (M104 T1, `docs/milestones/M104.md`): "detail
 * shows turn timeline, artifact list and context actions". The timeline is
 * built from the M72 `session.list` summaries the protocol already carries —
 * `turn_count` and `artifact_count` are counts, the artifacts themselves
 * live in the M131 pipeline, so the list stays honest: per-session counts
 * and stamps, metadata only (INV-11: conversation content never rides the
 * record, M72 T4; titles are the one human-readable field and only when the
 * reporter published one).
 *
 * Honest states (INV-15): an empty repo summary renders "no sessions
 * reported yet"; a `null` summary list (the daemon refused or lacks the
 * method) renders the explicit unavailable marker instead of guessing.
 */

/**
 * The M72 session summary as the wire carries it (`SessionSummary` in
 * `v2_catalogue.rs`, serde snake_case). Re-declared here (M6 A2: one wire
 * shape per package) so the view-model has no runtime dependency on the
 * workflow gateway.
 */
export interface SessionSummary {
  id: string;
  kind: "web" | "cli" | "editor";
  agent_id: string;
  profile?: string;
  conversation_id: string;
  repo?: string | null;
  title?: string | null;
  started_at_ms: number;
  last_activity_ms: number;
  status: "live" | "stale" | "unknown" | "blind";
  turn_count: number;
  artifact_count: number;
  archived: boolean;
}

export interface TurnTimelineOptions {
  nowMs?: number;
  /** The bounded number of sessions on the timeline (INV-13). */
  limit?: number;
}

/**
 * Picks the repo's sessions: bound to `repo`, newest activity first,
 * capped at `limit` (default 5) — deterministic order, no re-derivation of
 * daemon state (M105's convention).
 */
export function pickRepoSessions(
  sessions: SessionSummary[],
  repoName: string,
  options: TurnTimelineOptions = {},
): SessionSummary[] {
  const limit = options.limit ?? 5;
  return sessions
    .filter((session) => session.repo === repoName)
    .sort((a, b) => b.last_activity_ms - a.last_activity_ms)
    .slice(0, limit);
}

/**
 * Builds the "Turn Timeline" markdown block for the detail pane: one
 * labelled line per session (agent, turns, artifacts, last activity,
 * title when published). `null` summaries render the honest unavailable
 * marker; an empty list renders the honest empty state.
 */
export function buildTurnTimelineMarkdown(
  sessions: SessionSummary[] | null,
  options: TurnTimelineOptions = {},
): string {
  const nowMs = options.nowMs ?? Date.now();
  if (sessions === null) {
    return [
      `**${i18n._({ id: "m104TurnTimeline", message: "Turn Timeline" })}**`,
      i18n._({
        id: "m104SessionsUnavailable",
        message: "Session history unavailable",
      }),
    ].join("  \n");
  }
  if (sessions.length === 0) {
    return [
      `**${i18n._({ id: "m104TurnTimeline", message: "Turn Timeline" })}**`,
      i18n._({
        id: "m104NoSessions",
        message: "No agent sessions reported yet",
      }),
    ].join("  \n");
  }
  const lines = sessions.map((session) => {
    // The title is the one human-readable field (M72 T4, INV-11); an
    // untitled session falls back to its conversation identity, which the
    // wire carries as metadata.
    const identity = session.title
      ? ` — ${sanitizeMarkdownText(session.title, 56)}`
      : ` — \`${sanitizeMarkdownText(session.conversation_id, 40)}\``;
    const age = formatRelativeAge(session.last_activity_ms, nowMs);
    return `- **${session.agent_id}** · ${turnLabel(session.turn_count)} · ${artifactLabel(session.artifact_count)} · ${age}${identity}`;
  });
  return [
    `**${i18n._({ id: "m104TurnTimeline", message: "Turn Timeline" })}**`,
    ...lines,
  ].join("  \n");
}

/**
 * The cockpit composition (M104 T1, `index.tsx` call site): picks the
 * requested repo's sessions and builds their timeline in one pass.
 * `null` summaries — the fetch has not landed yet — stay `null` so the
 * detail pane omits the section entirely instead of rendering a guessed
 * state (INV-15); an empty list renders the honest "no sessions reported
 * yet" marker from `buildTurnTimelineMarkdown`.
 */
export function repoTimelineMarkdown(
  sessions: SessionSummary[] | null,
  repoName: string,
  nowMs: number = Date.now(),
): string | null {
  if (sessions === null) return null;
  return buildTurnTimelineMarkdown(pickRepoSessions(sessions, repoName), {
    nowMs,
  });
}

/**
 * The status-aware cockpit mapping (`index.tsx` passes the whole sessions
 * snapshot): `ready`/`stale` build the timeline (stale is last-good data,
 * INV-15), `unavailable` renders the explicit unavailable marker — never
 * "no sessions" — and `idle`/`loading` keep the last-good timeline or
 * omit the section entirely until the first fetch lands (INV-15, M102's
 * honest-loading convention). Structurally typed so the view-model does
 * not depend on the controller module (M24's module-direction rules).
 */
export interface SessionsStateLike {
  status: "idle" | "loading" | "ready" | "unavailable" | "stale";
  sessions: SessionSummary[];
}

export function repoTimelineForSnapshot(
  state: SessionsStateLike,
  repoName: string,
  nowMs: number = Date.now(),
): string | null {
  if (state.status === "unavailable") {
    return buildTurnTimelineMarkdown(null, { nowMs });
  }
  if (
    state.status === "ready" ||
    state.status === "stale" ||
    state.sessions.length > 0
  ) {
    return repoTimelineMarkdown(state.sessions, repoName, nowMs);
  }
  return null;
}

/** The localized turn count label ("1 turn" / "4 turns"). */
function turnLabel(count: number): string {
  return i18n._({
    id: "m104Turns",
    message: "{0, plural, one {# turn} other {# turns}}",
    values: {
      0: count,
    },
  });
}

/** The localized artifact count label ("1 artifact" / "3 artifacts"). */
function artifactLabel(count: number): string {
  return i18n._({
    id: "m104Artifacts",
    message: "{0, plural, one {# artifact} other {# artifacts}}",
    values: {
      0: count,
    },
  });
}
