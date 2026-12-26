/**
 * M129 — the usability fix pass, round 2, on the extension options page
 * (the `settings` surface; `docs/milestones/M129.md`, T2: "synthesize
 * findings; prioritize; fix the top issues; re-test"; A2: "Top issues
 * are tracked and closed or scheduled"). The findings ledger
 * (`docs/usability/findings.toml`) records the second heuristic-evaluation
 * round; the rows fixed here are pinned:
 *
 * - **U-006** — the per-platform toggles never lie: a denied or failed
 *   enable reverts the switch to the pre-change value and names itself
 *   on the shared notice line (INV-15 honest state; the same violation
 *   class as the popup's U-002, on the surface round 1 did not cover).
 * - **U-007** — "Copy diagnostics" never fails silently: a rejected
 *   clipboard write routes through the shared `copyFeedback` decision
 *   with the options failure notice (the U-001 class, carried over to
 *   the sibling surface round 1 missed).
 * - **U-008** — the Google AI Mode toggle acknowledges the permission
 *   outcome: a denied prompt says so (`optionsPermissionDenied`) and a
 *   thrown failure reverts the flip with the failure notice.
 * - **U-009** — the language override applies immediately: the switch
 *   decision (`localeSwitchOutcome`) re-renders from the stored catalog
 *   and reverts the select when the save did not take, instead of
 *   silently deferring the choice to a reload.
 * - **U-010** — the private-API consent toggles acknowledge storage
 *   failures instead of optimistically keeping the flip.
 */
import { describe, expect, it } from 'vitest';
import { copyFeedback, toggleOutcome } from '../../src/core/popup_state';
import { localeSwitchOutcome } from '../../src/core/ui_locale';

describe('toggleOutcome per-surface failure key (M129 U-006/U-008)', () => {
  it('keeps the popup default when no key is passed', () => {
    const outcome = toggleOutcome(false, false);
    expect(outcome.checked).toBe(false);
    expect(outcome.noticeKey).toBe('popupActionFailed');
  });

  it('routes a rejected platform enable to the options failure notice', () => {
    // The user flipped the switch on (preChange = false); the enable was
    // denied — back to off, with the options-surface wording.
    const outcome = toggleOutcome(false, false, 'optionsActionFailed');
    expect(outcome.checked).toBe(false);
    expect(outcome.noticeKey).toBe('optionsActionFailed');
  });

  it('keeps the flip when the enable is accepted on the options page', () => {
    const outcome = toggleOutcome(true, true, 'optionsActionFailed');
    expect(outcome.checked).toBe(false);
    expect(outcome.noticeKey).toBeNull();
  });
});

describe('copyFeedback per-surface failure key (M129 U-007)', () => {
  it('keeps the popup default when no key is passed', () => {
    const feedback = copyFeedback(false);
    expect(feedback.flashKey).toBeNull();
    expect(feedback.noticeKey).toBe('popupActionFailed');
  });

  it('routes a rejected diagnostics copy to the options failure notice', () => {
    const feedback = copyFeedback(false, 'optionsActionFailed');
    expect(feedback.flashKey).toBeNull();
    expect(feedback.noticeKey).toBe('optionsActionFailed');
  });

  it('still flashes the copied label on success', () => {
    const feedback = copyFeedback(true, 'optionsActionFailed');
    expect(feedback.flashKey).toBe('popupDiagnosticsCopied');
    expect(feedback.noticeKey).toBeNull();
  });
});

describe('localeSwitchOutcome (M129 U-009: the language override applies)', () => {
  it('applies and shows the chosen locale when the save took', () => {
    const plan = localeSwitchOutcome('de', 'de');
    expect(plan.applied).toBe(true);
    expect(plan.selectValue).toBe('de');
  });

  it('reverts the select to the stored locale when the save did not take', () => {
    // The stored override still reads "System" — the save failed, so the
    // page must not present the chosen locale as applied (INV-15).
    const plan = localeSwitchOutcome('de', '');
    expect(plan.applied).toBe(false);
    expect(plan.selectValue).toBe('');
  });

  it('never presents an unapplied choice as applied', () => {
    const plan = localeSwitchOutcome('ja', 'en');
    expect(plan.applied).toBe(false);
    expect(plan.selectValue).toBe('en');
  });
});

describe('options honest-state keys locale coverage (M129 U-006..U-010)', () => {
  const LOCALES = [
    'en', 'de', 'es', 'fr', 'it', 'ja', 'ko', 'nl', 'pl', 'pt_BR', 'ru', 'tr', 'zh_CN', 'zh_TW',
  ];

  for (const key of ['optionsActionFailed', 'optionsPermissionDenied']) {
    it(`ships ${key} in every WebExtension locale`, async () => {
      for (const locale of LOCALES) {
        const messages = (await import(`../../public/_locales/${locale}/messages.json`)).default;
        const entry = messages[key] as { message?: string } | undefined;
        expect(
          typeof entry?.message === 'string' && entry.message.length > 0,
          `${locale} is missing ${key}`,
        ).toBe(true);
      }
    });
  }
});
