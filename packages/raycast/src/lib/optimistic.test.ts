import { describe, expect, it } from "vitest";
import { makeProject, makeTab, NOW_MS } from "../view-model/fixtures";
import { OptimisticOverlay } from "./optimistic";

/**
 * M102 T2 (`docs/milestones/M102.md`) — optimistic mute updates:
 *
 *   "T2. Optimistic updates for mute/pin/focus with rollback + error toast
 *    using the error catalogue."
 *
 * The overlay holds the expected mute state until the daemon's own event
 * reconciles it (the reference-stable dashboard stays INV-04-clean: an
 * empty overlay returns the input reference untouched). "pin" ships with
 * M105's new commands — this milestone covers the actions that exist today
 * (mute/focus), which is the plan-faithful subset.
 */
describe("M102 T2 — OptimisticOverlay", () => {
  it("applies the expected mute state immediately", () => {
    const overlay = new OptimisticOverlay();
    const projects = [makeProject({ repo_name: "repo-0" })];
    overlay.applyMute("repo-0", NOW_MS + 30 * 60_000, NOW_MS);
    const view = overlay.applyTo(projects);
    expect((view[0].muted_until_ms ?? 0) > NOW_MS).toBe(true);
    expect(view).not.toBe(projects);
    // A different project passes through untouched.
    expect(
      overlay.applyTo([makeProject({ repo_name: "other" })])[0].muted_until_ms,
    ).toBeUndefined();
  });

  it("keeps the input reference when no overlay is pending (INV-04)", () => {
    const overlay = new OptimisticOverlay();
    const projects = [makeProject({ repo_name: "repo-0" })];
    expect(overlay.applyTo(projects)).toBe(projects);
  });

  it("reconciles when the real dashboard event carries the new state", () => {
    const overlay = new OptimisticOverlay();
    overlay.applyMute("repo-0", NOW_MS + 30 * 60_000, NOW_MS);
    const reconciled = overlay.reconcile([
      makeProject({
        repo_name: "repo-0",
        muted_until_ms: NOW_MS + 30 * 60_000,
        tabs: [makeTab()],
      }),
    ]);
    expect(reconciled).toBe(true);
    const projects = [makeProject({ repo_name: "repo-0" })];
    expect(overlay.applyTo(projects)).toBe(projects);
  });

  it("keeps the overlay when the real state has not caught up yet", () => {
    const overlay = new OptimisticOverlay();
    overlay.applyMute("repo-0", NOW_MS + 30 * 60_000, NOW_MS);
    const reconciled = overlay.reconcile([
      makeProject({ repo_name: "repo-0", muted_until_ms: 0 }),
    ]);
    expect(reconciled).toBe(false);
    const view = overlay.applyTo([makeProject({ repo_name: "repo-0" })]);
    expect((view[0].muted_until_ms ?? 0) > NOW_MS).toBe(true);
  });

  it("rolls back on action failure", () => {
    const overlay = new OptimisticOverlay();
    const projects = [makeProject({ repo_name: "repo-0" })];
    overlay.applyMute("repo-0", NOW_MS + 30 * 60_000, NOW_MS);
    overlay.rollback("repo-0");
    expect(overlay.applyTo(projects)).toBe(projects);
    expect(overlay.rollback("repo-0")).toBe(false);
  });

  it("applies unmute optimistically and reconciles on the real value", () => {
    const overlay = new OptimisticOverlay();
    const muted = [
      makeProject({ repo_name: "repo-0", muted_until_ms: NOW_MS + 60_000 }),
    ];
    overlay.applyUnmute("repo-0", NOW_MS);
    const view = overlay.applyTo(muted);
    expect(view[0].muted_until_ms ?? 0).toBeLessThanOrEqual(NOW_MS);
    const reconciled = overlay.reconcile([
      makeProject({ repo_name: "repo-0", muted_until_ms: 0 }),
    ]);
    expect(reconciled).toBe(true);
    expect(overlay.applyTo(muted)).toBe(muted);
  });
});
