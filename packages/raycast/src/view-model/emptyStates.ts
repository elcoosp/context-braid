import type { ProjectWorkspace } from "@context-braid/client";
import type { ConnectionStatus, LiveError } from "../lib/live";

/**
 * The cockpit empty-state classifier (M102 T3, `docs/milestones/M102.md`):
 * "Distinct empty states: daemon missing, daemon stopped, no repos
 * configured, no sessions, permissions missing — each with a primary
 * action."
 *
 * INV-15 (honest state): a recovering subscription stays visibly
 * `recovering` instead of collapsing into `live`; a connection that never
 * succeeded reports `daemon_missing`, one that dropped reports
 * `daemon_stopped`.
 */

export type EmptyStateKind =
  | "live"
  | "connecting"
  | "recovering"
  | "daemon_missing"
  | "daemon_stopped"
  | "no_repos"
  | "no_sessions"
  | "permissions_missing";

export type EmptyStateAction =
  | "install"
  | "retry"
  | "copy_repos_add"
  | "pair_extension"
  | "run_doctor"
  | "none";

export interface ClassifiedCockpitState {
  kind: EmptyStateKind;
  primaryAction: EmptyStateAction;
  /** The auth-range failure that triggered `permissions_missing`, if any. */
  error: Pick<LiveError, "code"> | null;
}

export interface CockpitStateInput {
  status: ConnectionStatus;
  projects: ProjectWorkspace[];
  wasLive: boolean;
  /** Only the code drives the classification (auth range → permissions). */
  error: Pick<LiveError, "code"> | null;
}

/** Auth-range codes (E2001 peer mismatch, E2003 role capability). */
function isPermissionError(error: Pick<LiveError, "code"> | null): boolean {
  return error?.code === 2001 || error?.code === 2003;
}

/** Classifies the live dashboard snapshot into the cockpit's empty states. */
export function classifyCockpitState(
  input: CockpitStateInput,
): ClassifiedCockpitState {
  if (isPermissionError(input.error)) {
    return {
      kind: "permissions_missing",
      primaryAction: "run_doctor",
      error: input.error,
    };
  }
  if (input.status === "connecting") {
    return { kind: "connecting", primaryAction: "none", error: null };
  }
  if (input.status === "stale") {
    return { kind: "recovering", primaryAction: "retry", error: null };
  }
  if (input.status === "down") {
    return input.wasLive
      ? { kind: "daemon_stopped", primaryAction: "retry", error: input.error }
      : {
          kind: "daemon_missing",
          primaryAction: "install",
          error: input.error,
        };
  }
  // status === "live"
  if (input.projects.length === 0) {
    return { kind: "no_repos", primaryAction: "copy_repos_add", error: null };
  }
  const totalTabs = input.projects.reduce((sum, p) => sum + p.tabs.length, 0);
  if (totalTabs === 0) {
    return {
      kind: "no_sessions",
      primaryAction: "pair_extension",
      error: null,
    };
  }
  return { kind: "live", primaryAction: "none", error: null };
}
