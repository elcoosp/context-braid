import { describe, expect, it } from "vitest";
import { searchSessions, type SessionSummary } from "./sessionsSearch";

/**
 * M105 (`docs/milestones/M105.md`) — the Search Sessions command (T1):
 * one searchable surface over the M72 uniform `session.list` summaries
 * ("Search Sessions"). Deterministic ranking: query score first
 * (title/agent/repo/id), recency second, archived last.
 */
function session(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    id: "web:chrome|default|conv-1",
    kind: "web",
    agent_id: "chrome",
    profile: "default",
    conversation_id: "conv-1",
    repo: "braid",
    title: "Fix the login redirect",
    started_at_ms: 1_700_000_000_000,
    last_activity_ms: 1_700_000_030_000,
    status: "live",
    turn_count: 4,
    artifact_count: 1,
    archived: false,
    ...overrides,
  };
}

describe("lib/sessionsSearch", () => {
  it("returns all sessions most-recent-first for an empty query", () => {
    const sessions = [
      session({ id: "s-old", last_activity_ms: 1 }),
      session({ id: "s-new", last_activity_ms: 2 }),
    ];
    const results = searchSessions(sessions, "", { limit: 10 });
    expect(results.map((r) => r.summary.id)).toEqual(["s-new", "s-old"]);
  });

  it("ranks title matches above recency-only sessions", () => {
    const sessions = [
      session({
        id: "s-recent",
        title: "Unrelated work",
        last_activity_ms: 99,
      }),
      session({
        id: "s-match",
        title: "Fix the login redirect",
        last_activity_ms: 1,
      }),
    ];
    const results = searchSessions(sessions, "login", { limit: 10 });
    expect(results[0]?.summary.id).toBe("s-match");
    expect(results[0]?.matchedOn).toContain("title");
  });

  it("filters by kind and agent (the M72 uniform summary discriminates)", () => {
    const sessions = [
      session({ id: "web", kind: "web" }),
      session({ id: "cli", kind: "cli", agent_id: "claude-code" }),
    ];
    expect(
      searchSessions(sessions, "", { limit: 10, kind: "cli" }).map(
        (r) => r.summary.id,
      ),
    ).toEqual(["cli"]);
    expect(
      searchSessions(sessions, "claude", { limit: 10 }).map(
        (r) => r.summary.id,
      ),
    ).toEqual(["cli"]);
  });

  it("sinks archived sessions below live ones and caps at the limit", () => {
    const sessions = [
      session({ id: "archived", title: "login", archived: true }),
      session({ id: "live-1", title: "login", last_activity_ms: 5 }),
      session({ id: "live-2", title: "login", last_activity_ms: 6 }),
    ];
    const results = searchSessions(sessions, "login", { limit: 2 });
    expect(results.map((r) => r.summary.id)).toEqual(["live-2", "live-1"]);
  });
});
