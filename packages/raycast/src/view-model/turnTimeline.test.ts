import { describe, expect, it } from "vitest";
import {
  buildTurnTimelineMarkdown,
  pickRepoSessions,
  repoTimelineForSnapshot,
  repoTimelineMarkdown,
  type SessionSummary,
} from "./turnTimeline";
import { NOW_MS } from "./fixtures";

/**
 * Turn-timeline view-model (M104 T1, `docs/milestones/M104.md`).
 *
 * The first failing test encodes the milestone's acceptance criterion,
 * quoted for plan-fidelity:
 *
 * > **T1.** … detail shows turn timeline, artifact list and context actions.
 *
 * The timeline is built from the M72 `session.list` summaries the wire
 * already carries (`turn_count`, `artifact_count`, status, activity stamps)
 * — metadata only (INV-11: conversation content never rides the record, T4).
 * The honest states (INV-15): no sessions reported yet vs. the summaries
 * being unavailable (v1 daemon without the method) render differently.
 */
function makeSummary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    id: "web:zai|default|conv-1",
    kind: "web",
    agent_id: "zai",
    profile: "default",
    conversation_id: "conv-1",
    repo: "context-braid",
    title: "Fix the login redirect",
    started_at_ms: NOW_MS - 3_600_000,
    last_activity_ms: NOW_MS - 60_000,
    status: "live",
    turn_count: 4,
    artifact_count: 1,
    archived: false,
    ...overrides,
  };
}

describe("view-model/turnTimeline (M104 T1)", () => {
  it("picks the repo's sessions, newest activity first, bounded", () => {
    const sessions = [
      makeSummary({ id: "a", last_activity_ms: NOW_MS - 500_000 }),
      makeSummary({ id: "b", last_activity_ms: NOW_MS - 60_000 }),
      makeSummary({
        id: "c",
        repo: "other-repo",
        last_activity_ms: NOW_MS - 1_000,
      }),
      makeSummary({ id: "d", last_activity_ms: NOW_MS - 120_000 }),
    ];
    const picked = pickRepoSessions(sessions, "context-braid", { limit: 2 });
    expect(picked.map((s) => s.id)).toEqual(["b", "d"]);
  });

  it("renders one labelled line per session with turns and artifacts", () => {
    const markdown = buildTurnTimelineMarkdown(
      [
        makeSummary({ agent_id: "zai" }),
        makeSummary({
          agent_id: "claude-code",
          kind: "cli",
          id: "cli:claude-code|conv-2",
          conversation_id: "conv-2",
          title: null,
          turn_count: 2,
          artifact_count: 0,
          last_activity_ms: NOW_MS - 7_200_000,
        }),
      ],
      { nowMs: NOW_MS },
    );
    expect(markdown).toContain("Turn Timeline");
    expect(markdown).toContain("4 turns");
    expect(markdown).toContain("1 artifact");
    expect(markdown).toContain("2 turns");
    expect(markdown).toContain("zai");
    expect(markdown).toContain("claude-code");
    // Recency order: the freshest session first.
    expect(markdown.indexOf("zai")).toBeLessThan(
      markdown.indexOf("claude-code"),
    );
  });

  it("keeps the artifact list honest: counts only, no invented artifacts", () => {
    const markdown = buildTurnTimelineMarkdown(
      [makeSummary({ artifact_count: 3 })],
      { nowMs: NOW_MS },
    );
    expect(markdown).toContain("3 artifacts");
    // The artifacts themselves live in the M131 pipeline; the summary the
    // wire carries is a count, so no artifact names may appear.
    expect(markdown).not.toContain("file://");
  });

  it("shows the honest empty state when the repo has no sessions (INV-15)", () => {
    const markdown = buildTurnTimelineMarkdown([], { nowMs: NOW_MS });
    expect(markdown).toContain("No agent sessions reported yet");
  });

  it("marks the unavailable state when summaries could not be fetched (INV-15)", () => {
    const markdown = buildTurnTimelineMarkdown(null, { nowMs: NOW_MS });
    expect(markdown).toContain("Session history unavailable");
    expect(markdown).not.toContain("No agent sessions reported yet");
  });

  it("carries titles only — never conversation content (INV-11)", () => {
    const markdown = buildTurnTimelineMarkdown(
      [makeSummary({ title: "Fix the login redirect" })],
      { nowMs: NOW_MS },
    );
    expect(markdown).toContain("Fix the login redirect");
    const untitled = buildTurnTimelineMarkdown([makeSummary({ title: null })], {
      nowMs: NOW_MS,
    });
    expect(untitled).toContain("conv-1");
    expect(untitled).not.toContain("undefined");
  });
});

/**
 * M104 T1 (`docs/milestones/M104.md`): "Section per repo … and items per
 * session; detail shows turn timeline, artifact list and context actions."
 * The cockpit wiring composes the per-repo pick + build once per render —
 * these tests pin the composition the real `index.tsx` call site uses,
 * including the honest omission (`null` → `null`) until the first
 * summaries fetch lands (INV-15: the unavailable state is never rendered
 * as "no sessions").
 */
describe("repoTimelineMarkdown (M104 T1 cockpit composition)", () => {
  it("builds the timeline for the requested repo only", () => {
    const sessions = [
      makeSummary({
        id: "web:zai|default|conv-a",
        repo: "context-braid",
        turn_count: 4,
      }),
      makeSummary({
        id: "web:zai|default|conv-b",
        repo: "other-repo",
        conversation_id: "conv-b",
        turn_count: 9,
      }),
    ];
    const markdown = repoTimelineMarkdown(sessions, "context-braid", NOW_MS);
    expect(markdown).toContain("Turn Timeline");
    expect(markdown).toContain("4 turns");
    expect(markdown).not.toContain("9 turns");
  });

  it("renders the honest empty state for a repo with no sessions", () => {
    const markdown = repoTimelineMarkdown([], "context-braid", NOW_MS);
    expect(markdown).toContain("No agent sessions reported yet");
  });

  it("returns null until the first summaries fetch lands (honest omission)", () => {
    expect(repoTimelineMarkdown(null, "context-braid", NOW_MS)).toBeNull();
  });
});

/**
 * The status-aware cockpit mapping (M104 T1, INV-15): `unavailable` renders
 * the explicit marker — never "no sessions" — `ready`/`stale` build the
 * timeline, and `idle`/`loading` keep last-good data or omit the section
 * until the first fetch lands.
 */
describe("repoTimelineForSnapshot (M104 T1 status mapping)", () => {
  const ready = (sessions: SessionSummary[]) => ({
    status: "ready" as const,
    sessions,
  });

  it("builds the timeline while ready", () => {
    const markdown = repoTimelineForSnapshot(
      ready([makeSummary({ repo: "context-braid" })]),
      "context-braid",
      NOW_MS,
    );
    expect(markdown).toContain("Turn Timeline");
  });

  it("renders the unavailable marker — never a guessed empty state (INV-15)", () => {
    const markdown = repoTimelineForSnapshot(
      { status: "unavailable", sessions: [] },
      "context-braid",
      NOW_MS,
    );
    expect(markdown).toContain("Session history unavailable");
    expect(markdown).not.toContain("No agent sessions reported yet");
  });

  it("keeps the last-good timeline while loading or stale", () => {
    const sessions = [makeSummary({ repo: "context-braid" })];
    for (const status of ["loading", "stale"] as const) {
      expect(
        repoTimelineForSnapshot({ status, sessions }, "context-braid", NOW_MS),
      ).toContain("Turn Timeline");
    }
  });

  it("omits the section entirely before the first fetch lands", () => {
    expect(
      repoTimelineForSnapshot(
        { status: "idle", sessions: [] },
        "context-braid",
        NOW_MS,
      ),
    ).toBeNull();
  });
});
