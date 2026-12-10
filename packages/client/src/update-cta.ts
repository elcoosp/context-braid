/**
 * M23 T3 (`docs/milestones/M23.md`) — the single clear "Update X"
 * call-to-action every UI surface (Raycast, app, extension popup) renders
 * from the handshake verdict.
 *
 * Milestone acceptance criterion pinned here (quote for plan-fidelity):
 * - **M23 A1** — "a new Raycast against an old daemon shows an actionable
 *   message." The daemon-side verdict arrives in `session.open`
 *   capabilities (`compatibility`); a client that negotiated an old daemon
 *   evaluates the same engine client-side and feeds the verdict here.
 *
 * One verdict at a time: `upgrade_client`/`upgrade_daemon` produce exactly
 * one update action; `degraded` degrades honestly (INV-15) without
 * pretending the session is broken; `ok` produces no CTA at all.
 */

import type { CompatibilityVerdict, CompatibilityStatus } from "./types";

/** The update action a UI renders for one verdict (M23 T3). */
export interface UpdateCallToAction {
  /** Which artifact to update, `null` when nothing needs updating. */
  target: "client" | "daemon" | null;
  /** The single short call-to-action label (UI-localized, INV-07). */
  label: string;
  /** The verdict's actionable reason, shown as secondary text. */
  detail: string;
}

/** The degraded verdict's honest secondary text (INV-15). */
function degradedDetail(verdict: CompatibilityVerdict): string {
  return verdict.degraded_features.length > 0
    ? `unavailable on this protocol range: ${verdict.degraded_features.join(", ")}`
    : verdict.reason;
}

/**
 * Maps the M23 compatibility verdict to the one actionable update CTA
 * (`null` when the session is fully compatible).
 */
export function updateCallToAction(
  verdict: CompatibilityVerdict,
): UpdateCallToAction {
  const status: CompatibilityStatus = verdict.status;
  switch (status) {
    case "upgrade_client":
      return {
        target: "client",
        label: "Update this app",
        detail: verdict.reason,
      };
    case "upgrade_daemon":
      return {
        target: "daemon",
        label: "Update the daemon",
        detail: verdict.reason,
      };
    case "degraded":
      return {
        target: null,
        label: "Some features are unavailable",
        detail: degradedDetail(verdict),
      };
    case "ok":
      return { target: null, label: "", detail: "" };
  }
}
