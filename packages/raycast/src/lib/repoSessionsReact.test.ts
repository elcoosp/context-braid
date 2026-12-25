// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useRepoSessions } from "./repoSessionsReact";
import { makeProject, makeTab } from "../view-model/fixtures";

/**
 * React binding for the M104 session-summaries seam
 * (`docs/milestones/M104.md` T1: "Section per repo … and items per
 * session; detail shows turn timeline, artifact list and context
 * actions"). The hook mirrors `useLiveDashboard` (M102): one controller
 * for the component's lifetime, the reference-stable snapshot mapped
 * through `useSyncExternalStore` (INV-04) and the fetches triggered by the
 * dashboard's own project changes — no timer runs while the cockpit is
 * quiet (M102 A1).
 *
 * The first failing test encoded the real cockpit seam: `index.tsx` never
 * wired the controller, so the turn timeline only ever rendered in the
 * component tests — the hook pins the wiring the cockpit command uses.
 */
describe("lib/repoSessionsReact (M104 T1 cockpit wiring)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  function makeProjects(repoNames: string[]) {
    return repoNames.map((repo_name) =>
      makeProject({ repo_name, tabs: [makeTab()] }),
    );
  }

  it("fetches session.list over the live connection when the projects change", async () => {
    const request = vi.fn(
      async () =>
        ({
          v: 2,
          id: "r",
          kind: "response",
          result: {
            sessions: [{ id: "web:zai|default|conv-1", repo: "repo-0" }],
          },
        }) as import("@context-braid/client").Envelope,
    );
    const { result } = renderHook(() => useRepoSessions(request));

    expect(result.current.snapshot.status).toBe("idle");
    await act(async () => {
      result.current.sync(makeProjects(["repo-0", "repo-1"]));
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(request).toHaveBeenCalledWith("session.list");
    expect(result.current.snapshot.status).toBe("ready");
    expect(result.current.snapshot.sessions).toHaveLength(1);
  });

  it("stops the controller on unmount (no daemon work after the command closes)", async () => {
    const request = vi.fn(
      async () =>
        ({
          v: 2,
          id: "r",
          kind: "response",
          result: { sessions: [] },
        }) as import("@context-braid/client").Envelope,
    );
    const { result, unmount } = renderHook(() => useRepoSessions(request));
    await act(async () => {
      result.current.sync(makeProjects(["repo-0"]));
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(request).toHaveBeenCalledTimes(1);
    unmount();
    await act(async () => {
      result.current.sync(makeProjects(["repo-0", "repo-1"]));
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(request).toHaveBeenCalledTimes(1);
  });
});
