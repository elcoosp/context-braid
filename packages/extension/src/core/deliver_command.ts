/**
 * M146 (`docs/milestones/M146.md`) — the worker's `deliver_context` push
 * consumer, the seam the M182 confirm rides:
 *
 * > **Goal.** Insert a context pack or prompt into the matched agent
 * > tab's composer (text or file upload) with explicit confirmation.
 *
 * The daemon pushes one `browser_command` with the `deliver_context`
 * action (the M182 registry arm's trigger); the worker half below maps
 * that command onto the composer-delivery relay and reports the typed
 * outcome back over the host link — the daemon's deliver ledger (INV-13)
 * learns what actually happened (INV-15: delivered, degraded, refused —
 * never a fabricated insertion). Pure data-in/data-out (INV-11): the
 * mapping functions carry no I/O, so the worker wiring stays thin and the
 * tests stay deterministic (M24).
 */

/** The composer-delivery outcome the engine returns (M146 T1/T2). */
export type ComposerOutcome =
  | { kind: 'delivered'; via: string; chunks?: number; characters?: number }
  | { kind: 'clipboard-fallback'; via: string; characters?: number }
  | { kind: 'composer-locked' }
  | { kind: 'composer-not-found' }
  | { kind: 'failed'; reason?: string };

/** One pushed `deliver_context` command (the §7 `browser_command` shape). */
export interface DeliverContextCommand {
  action?: string;
  tab_id?: number;
  session_id?: unknown;
  text?: unknown;
}

/** The wire outcome the worker reports (the daemon's deliver ledger row). */
export interface DeliverOutcomeReport {
  session_id: string;
  tab_id: number;
  kind: 'delivered' | 'clipboard_fallback' | 'composer_locked' | 'composer_not_found' | 'failed';
  /** Present exactly when `kind` is `failed` (bounded upstream, INV-10). */
  reason?: string;
}

/**
 * Maps one pushed command onto the composer-delivery relay: `null` when
 * the command is not a deliverable (wrong action, no tab, no text) — the
 * worker skips it without ever touching the tab.
 */
export function deliverContextFromCommand(
  cmd: DeliverContextCommand,
): { tabId: number; sessionId: string; text: string } | null {
  if (cmd?.action !== 'deliver_context') return null;
  if (typeof cmd.tab_id !== 'number' || cmd.tab_id <= 0) return null;
  if (typeof cmd.text !== 'string' || cmd.text.length === 0) return null;
  return {
    tabId: cmd.tab_id,
    sessionId: typeof cmd.session_id === 'string' ? cmd.session_id : '',
    text: cmd.text,
  };
}

/**
 * Maps the engine's typed outcome onto the wire report: the daemon learns
 * the honest kind (the kebab-case engine vocabulary becomes the
 * snake_case wire vocabulary) with the failure reason bounded upstream
 * (INV-10 — the engine already caps its reasons).
 */
export function deliverOutcomeToReport(
  outcome: ComposerOutcome | undefined,
  tabId: number,
  sessionId: string,
): DeliverOutcomeReport {
  if (outcome === undefined) {
    return { session_id: sessionId, tab_id: tabId, kind: 'composer_not_found' };
  }
  switch (outcome.kind) {
    case 'delivered':
      return { session_id: sessionId, tab_id: tabId, kind: 'delivered' };
    case 'clipboard-fallback':
      return { session_id: sessionId, tab_id: tabId, kind: 'clipboard_fallback' };
    case 'composer-locked':
      return { session_id: sessionId, tab_id: tabId, kind: 'composer_locked' };
    case 'composer-not-found':
      return { session_id: sessionId, tab_id: tabId, kind: 'composer_not_found' };
    case 'failed':
      return {
        session_id: sessionId,
        tab_id: tabId,
        kind: 'failed',
        ...(outcome.reason === undefined ? {} : { reason: outcome.reason }),
      };
  }
}
