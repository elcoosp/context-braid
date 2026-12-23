import { describe, expect, it } from "vitest";
import { makeProject, makeTab } from "./fixtures";
import { classifyCockpitState } from "./emptyStates";

/**
 * M102 T3 (`docs/milestones/M102.md`) — the distinct empty states:
 *
 *   "T3. Distinct empty states: daemon missing, daemon stopped, no repos
 *    configured, no sessions, permissions missing — each with a primary
 *    action."
 *
 * INV-15 (honest state): the classifier never presents unknown as idle;
 * the recovering state stays visible instead of collapsing into live.
 */
describe("M102 T3 — cockpit empty-state classifier", () => {
  const base = { wasLive: false, error: null as { code: number } | null };

  it("classifies a never-connected socket as daemon missing", () => {
    const state = classifyCockpitState({
      status: "down",
      projects: [],
      ...base,
    });
    expect(state.kind).toBe("daemon_missing");
    expect(state.primaryAction).toBe("install");
  });

  it("classifies a connection lost after being live as daemon stopped", () => {
    const state = classifyCockpitState({
      status: "down",
      projects: [makeProject()],
      wasLive: true,
      error: null,
    });
    expect(state.kind).toBe("daemon_stopped");
    expect(state.primaryAction).toBe("retry");
  });

  it("classifies an empty catalogue as no repos configured", () => {
    const state = classifyCockpitState({
      status: "live",
      projects: [],
      ...base,
    });
    expect(state.kind).toBe("no_repos");
    expect(state.primaryAction).toBe("copy_repos_add");
  });

  it("classifies projects without tabs as no sessions", () => {
    const state = classifyCockpitState({
      status: "live",
      projects: [makeProject({ tabs: [] })],
      ...base,
    });
    expect(state.kind).toBe("no_sessions");
    expect(state.primaryAction).toBe("pair_extension");
  });

  it("classifies auth-range errors as permissions missing", () => {
    const state = classifyCockpitState({
      status: "down",
      projects: [],
      wasLive: true,
      error: { code: 2003 },
    });
    expect(state.kind).toBe("permissions_missing");
    expect(state.primaryAction).toBe("run_doctor");
  });

  it("keeps a live dashboard with sessions out of the empty states", () => {
    const state = classifyCockpitState({
      status: "live",
      projects: [makeProject({ tabs: [makeTab()] })],
      ...base,
    });
    expect(state.kind).toBe("live");
  });

  it("keeps the recovering feed honest (INV-15)", () => {
    const state = classifyCockpitState({
      status: "stale",
      projects: [makeProject({ tabs: [makeTab()] })],
      ...base,
    });
    expect(state.kind).toBe("recovering");
    expect(state.primaryAction).toBe("retry");
  });
});
