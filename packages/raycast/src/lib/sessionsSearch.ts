/**
 * Search Sessions engine (M105 T1, `docs/milestones/M105.md`): one
 * searchable surface over the M72 uniform `session.list` summaries.
 * Deterministic ranking — query score first (title, agent id, repo, id),
 * recency second, archived last — mirroring the daemon's "live-first
 * deterministic" order without re-deriving state.
 */

/**
 * The M72 session summary as the wire carries it (`SessionSummary` in
 * `v2_catalogue.rs`, serde snake_case). The client package ships the zod
 * validator only; the command surfaces define the matching local type
 * (M6 A2: one wire shape per package).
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

/** One search result with its explanation. */
export interface SessionMatch {
  summary: SessionSummary;
  score: number;
  /** Which fields matched (`title` | `agent` | `repo` | `id`). */
  matchedOn: string[];
}

export interface SessionsSearchOptions {
  limit?: number;
  /** Restrict to one M72 session kind (`web` | `cli` | `editor`). */
  kind?: SessionSummary["kind"];
}

function scoreSession(
  query: string,
  session: SessionSummary,
): { score: number; matchedOn: string[] } {
  if (query.length === 0) return { score: 0, matchedOn: [] };
  const matchedOn: string[] = [];
  let score = 0;
  const title = (session.title ?? "").toLowerCase();
  if (title.length > 0 && title.includes(query)) {
    score += 80;
    matchedOn.push("title");
  }
  if (session.agent_id.toLowerCase().includes(query)) {
    score += 50;
    matchedOn.push("agent");
  }
  if ((session.repo ?? "").toLowerCase().includes(query)) {
    score += 40;
    matchedOn.push("repo");
  }
  if (
    session.id.toLowerCase().includes(query) ||
    session.conversation_id.toLowerCase().includes(query)
  ) {
    score += 20;
    matchedOn.push("id");
  }
  return { score, matchedOn };
}

/** Searches and ranks the sessions; `limit` (default 20) results. */
export function searchSessions(
  sessions: SessionSummary[],
  query: string,
  options: SessionsSearchOptions = {},
): SessionMatch[] {
  const limit = options.limit ?? 20;
  const normalized = query.trim().toLowerCase();
  const filtered = options.kind
    ? sessions.filter((session) => session.kind === options.kind)
    : sessions;

  const matches: SessionMatch[] = filtered.map((session) => {
    const { score, matchedOn } = scoreSession(normalized, session);
    return { summary: session, score, matchedOn };
  });

  // A non-empty query drops non-matches; an empty query keeps everything
  // (recency browse).
  const relevant =
    normalized.length > 0
      ? matches.filter((match) => match.score > 0)
      : matches;
  return relevant
    .sort(
      (a, b) =>
        b.score - a.score ||
        Number(a.summary.archived) - Number(b.summary.archived) ||
        b.summary.last_activity_ms - a.summary.last_activity_ms ||
        a.summary.id.localeCompare(b.summary.id),
    )
    .slice(0, limit);
}
