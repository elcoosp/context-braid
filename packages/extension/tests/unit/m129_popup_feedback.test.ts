/**
 * M129 — the usability fix pass on the extension popup
 * (`docs/milestones/M129.md`, T2: "synthesize findings; prioritize; fix
 * the top issues"; A2: "top issues are tracked and closed or
 * scheduled"). The findings ledger (`docs/usability/findings.toml`)
 * records the expert heuristic evaluation; the three `fixed` rows are
 * pinned here:
 *
 * - **U-001** — copy actions never fail silently: a rejected clipboard
 *   write names itself on the shared notice line (M125 A2's honest
 *   states applied to the copy buttons).
 * - **U-002** — quick toggles never lie: a rejected
 *   `SET_PLATFORM_ENABLED`/`UPDATE_AUTODOWNLOAD` send reverts the switch
 *   to the pre-change value (INV-15 honest state).
 * - **U-003** — "Pin to repo…" acknowledges the queued send instead of
 *   staying mute (the honest `REPO_PIN_QUEUED` semantics, INV-15).
 */
import { describe, expect, it } from 'vitest';
import { copyFeedback, toggleOutcome } from '../../src/core/popup_state';

describe('copyFeedback (M129 U-001: copy actions never fail silently)', () => {
  it('flashes the shared copied label on success', () => {
    const feedback = copyFeedback(true);
    expect(feedback.flashKey).toBe('popupDiagnosticsCopied');
    expect(feedback.noticeKey).toBeNull();
  });

  it('routes a rejected write to the failure notice instead of silence', () => {
    const feedback = copyFeedback(false);
    expect(feedback.flashKey).toBeNull();
    expect(feedback.noticeKey).toBe('popupActionFailed');
  });
});

describe('toggleOutcome (M129 U-002: toggles never lie)', () => {
  it('keeps the flip when the send is accepted', () => {
    const outcome = toggleOutcome(false, true);
    expect(outcome.checked).toBe(true);
    expect(outcome.noticeKey).toBeNull();
  });

  it('reverts the switch to the pre-change value on a rejected send', () => {
    const outcome = toggleOutcome(false, false);
    expect(outcome.checked).toBe(false);
    expect(outcome.noticeKey).toBe('popupActionFailed');
  });

  it('reverts an optimistic enable without presenting it as applied', () => {
    // The user flipped the switch on (preChange = false → shows true),
    // the send failed — back to off, with the notice.
    const outcome = toggleOutcome(false, false);
    expect(outcome.checked).toBe(false);
  });
});

describe('popupPinQueued locale coverage (M129 U-003)', () => {
  const LOCALES = [
    'en', 'de', 'es', 'fr', 'it', 'ja', 'ko', 'nl', 'pl', 'pt_BR', 'ru', 'tr', 'zh_CN', 'zh_TW',
  ];

  it('ships the queued acknowledgement in every WebExtension locale', async () => {
    for (const locale of LOCALES) {
      const messages = (await import(`../../public/_locales/${locale}/messages.json`)).default;
      const entry = messages.popupPinQueued as { message?: string } | undefined;
      expect(
        typeof entry?.message === 'string' && entry.message.length > 0,
        `${locale} is missing popupPinQueued`,
      ).toBe(true);
    }
  });
});
