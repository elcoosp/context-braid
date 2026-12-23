import type { ProjectWorkspace } from "@context-braid/client";

/**
 * Optimistic mute overlay (M102 T2, `docs/milestones/M102.md`): "Optimistic
 * updates for mute/pin/focus with rollback + error toast using the error
 * catalogue."
 *
 * The overlay holds the expected `muted_until_ms` per repository until the
 * daemon's own event reconciles it, and rolls back on action failure. The
 * dashboard stays INV-04-clean: with no pending overlay, `applyTo` returns
 * the input reference untouched, so idle renders keep their identity.
 * ("pin" ships with M105's new commands; this milestone covers the actions
 * that exist today.)
 */
export interface OverlayEntry {
  repoName: string;
  /** The expected muted-until timestamp; 0 = optimistically unmuted. */
  mutedUntilMs: number;
  createdAtMs: number;
}

export class OptimisticOverlay {
  private entries = new Map<string, OverlayEntry>();

  /** Applies an optimistic mute for one repository. */
  applyMute(repoName: string, mutedUntilMs: number, nowMs: number): void {
    this.entries.set(repoName, { repoName, mutedUntilMs, createdAtMs: nowMs });
  }

  /** Applies an optimistic unmute for one repository. */
  applyUnmute(repoName: string, nowMs: number): void {
    this.entries.set(repoName, {
      repoName,
      mutedUntilMs: 0,
      createdAtMs: nowMs,
    });
  }

  /**
   * Reconciles the overlay against the real dashboard state: an entry is
   * dropped when the daemon's value has caught up with the expectation.
   * Returns true when the overlay changed (and the snapshot must rebuild).
   */
  reconcile(projects: ProjectWorkspace[]): boolean {
    let changed = false;
    for (const entry of this.entries.values()) {
      const real = projects.find((p) => p.repo_name === entry.repoName);
      if (!real) continue;
      const realMuted = real.muted_until_ms ?? 0;
      const caughtUp =
        entry.mutedUntilMs > 0
          ? realMuted >= entry.mutedUntilMs
          : realMuted <= entry.createdAtMs;
      if (caughtUp) {
        this.entries.delete(entry.repoName);
        changed = true;
      }
    }
    return changed;
  }

  /** Drops one entry (action failure rollback). Returns true if it existed. */
  rollback(repoName: string): boolean {
    return this.entries.delete(repoName);
  }

  /** True while at least one optimistic expectation is pending. */
  hasEntries(): boolean {
    return this.entries.size > 0;
  }

  /** The overlaid view; the input reference when nothing is pending (INV-04). */
  applyTo(projects: ProjectWorkspace[]): ProjectWorkspace[] {
    if (this.entries.size === 0) return projects;
    return projects.map((project) => {
      const entry = this.entries.get(project.repo_name);
      if (!entry) return project;
      return { ...project, muted_until_ms: entry.mutedUntilMs };
    });
  }
}
