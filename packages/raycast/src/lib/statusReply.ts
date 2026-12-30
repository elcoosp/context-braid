/**
 * M200 T1 — the status reply composer (`docs/milestones/M200.md` A1:
 * "Natural-language questions in supported hosts return correct status
 * from fixtures").
 *
 * Pure composition, no `@raycast/api` and no transport: the folded
 * dashboard plus the M72 session catalogue go in, the metadata-only
 * markdown answer comes out. The fleet header mirrors the M99
 * `AgentStatusSummary` counts; the per-repo lines carry
 * branch/agents/dirty-files/mute state; the session-state lines keep
 * INV-15's honest states distinct. No tab title, URL or snippet ever
 * enters the reply (INV-11), and attention keeps the M99 semantics —
 * alert-only-when-not-muted (a silenced alert is not attention, INV-15).
 */
import type { DashboardPayload } from "@context-braid/client";

import type { SessionSummary } from "./sessionsSearch";

/** One per-repository status line's data (metadata-only by construction). */
export interface RepoStatusLine {
  repo: string;
  branch: string;
  dirtyFiles: number;
  working: number;
  attention: number;
  idle: number;
  liveSessions: number;
  muted: boolean;
  attentionAlert: boolean;
}

/** The reply-shaping input: the folded snapshot plus the optional narrow. */
export interface StatusReplyInput {
  dashboard: DashboardPayload;
  sessions: SessionSummary[];
  nowMs?: number;
  repo?: string;
}

/** Derives the per-repository status lines (INV-15 attention semantics). */
export function deriveRepoStatusLines(
  input: StatusReplyInput,
): RepoStatusLine[] {
  const nowMs = input.nowMs ?? Date.now();
  const projects = input.repo
    ? input.dashboard.projects.filter(
        (project) => project.repo_name === input.repo,
      )
    : input.dashboard.projects;
  // One pass over the session catalogue — the per-repo live counts are a
  // lookup from here on (the bench's 5,000-repo fleet keeps this linear).
  const liveByRepo = new Map<string, number>();
  for (const session of input.sessions) {
    if (session.archived || session.status !== "live") continue;
    if (session.repo === null || session.repo === undefined) continue;
    liveByRepo.set(session.repo, (liveByRepo.get(session.repo) ?? 0) + 1);
  }
  return projects.map((project) => {
    let working = 0;
    let attention = 0;
    let idle = 0;
    for (const tab of project.tabs) {
      if (tab.status === "working") working += 1;
      else if (tab.status === "needs_attention") attention += 1;
      else if (tab.status === "idle") idle += 1;
    }
    const mutedUntil = project.muted_until_ms;
    const muted = mutedUntil !== undefined && mutedUntil > nowMs;
    return {
      repo: project.repo_name,
      branch: project.git_branch,
      dirtyFiles: project.dirty_files,
      working,
      attention,
      idle,
      liveSessions: liveByRepo.get(project.repo_name) ?? 0,
      muted,
      // M99 semantics: alert-only-when-not-muted (a silenced alert is not
      // attention, INV-15).
      attentionAlert: project.has_alert && !muted,
    };
  });
}

/**
 * Composes the metadata-only markdown status reply (A1: "correct status
 * from fixtures"). The header reflects the asked-about scope: the fleet,
 * or the one repository a "what is X doing?" question named.
 */
export function composeStatusReply(input: StatusReplyInput): string {
  const nowMs = input.nowMs ?? Date.now();
  const projects = input.repo
    ? input.dashboard.projects.filter(
        (project) => project.repo_name === input.repo,
      )
    : input.dashboard.projects;

  if (input.repo && projects.length === 0) {
    return `No tracked repository named ${JSON.stringify(input.repo)}.`;
  }
  if (input.dashboard.projects.length === 0) {
    return "No tracked repositories. Start ContextBraid's discovery to see status here.";
  }

  // Unattached sessions (`repo: null`) belong to the fleet view only.
  const scopedSessions = input.repo
    ? input.sessions.filter((session) => session.repo === input.repo)
    : input.sessions;
  const activeSessions = scopedSessions.filter((session) => !session.archived);
  const liveCount = activeSessions.filter(
    (session) => session.status === "live",
  ).length;
  const attentionCount = projects.filter(
    (project) =>
      project.has_alert &&
      (project.muted_until_ms === undefined || project.muted_until_ms <= nowMs),
  ).length;

  const lines: string[] = [
    "# Agent status",
    "",
    `${liveCount} live agent session${liveCount === 1 ? "" : "s"} across ${
      projects.length
    } tracked ${projects.length === 1 ? "repository" : "repositories"} — ${attentionCount} need${
      attentionCount === 1 ? "s" : ""
    } attention.`,
    "",
  ];

  for (const line of deriveRepoStatusLines({ ...input, nowMs })) {
    const agents: string[] = [];
    if (line.working > 0) agents.push(`${line.working} working`);
    if (line.attention > 0) agents.push(`${line.attention} needs attention`);
    if (line.idle > 0) agents.push(`${line.idle} idle`);
    const agentPart =
      agents.length > 0 ? `${agents.join(", ")}` : "no live tabs";
    const flags: string[] = [];
    if (line.dirtyFiles > 0) flags.push(`${line.dirtyFiles} dirty files`);
    if (line.attentionAlert) flags.push("unrested alert");
    if (line.muted) flags.push("muted");
    const flagPart = flags.length > 0 ? ` — ${flags.join(", ")}` : "";
    lines.push(
      `- ${line.repo} (branch ${line.branch}): ${agentPart}, ${line.liveSessions} live session${
        line.liveSessions === 1 ? "" : "s"
      }${flagPart}`,
    );
  }

  const stateNames: { status: SessionSummary["status"]; label: string }[] = [
    { status: "stale", label: "stale" },
    { status: "unknown", label: "unknown" },
    { status: "blind", label: "blind" },
  ];
  const honesty = stateNames
    .map(({ status, label }) => {
      const count = activeSessions.filter(
        (session) => session.status === status,
      ).length;
      return count > 0 ? `${count} ${label}` : null;
    })
    .filter((entry) => entry !== null);
  if (honesty.length > 0) {
    lines.push("", `Not live right now: ${honesty.join(", ")}.`);
  }

  return lines.join("\n");
}
