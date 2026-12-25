/**
 * M125 — Extension popup honest states (`docs/milestones/M125.md`):
 *
 * Milestone lines pinned here (quote for plan-fidelity):
 * - **M125 T1** — "Inventory all views × states; design and implement each
 *   with illustration, text, primary action, and link to docs."
 * - **M125 A2** — "No view can render an empty blank area without
 *   explanation." The popup previously returned early when the background
 *   did not answer `GET_POPUP_STATE` — a fully blank popup — and the
 *   platform toggle presented an unknown enabled-state as off (INV-15).
 *
 * The view model carries the honest unknown-state flag; the DOM glue in
 * `entrypoints/popup/main.ts` renders it (unreachable state, notice line,
 * disabled toggle).
 */
import { describe, expect, it } from 'vitest';
import { popupViewModel, type PopupStateInput } from '../../src/core/popup_state';

function baseInput(
  overrides: Partial<PopupStateInput> = {},
): PopupStateInput {
  return {
    linkState: 'connected',
    extensionId: 'abc@dev',
    tab: { tab_id: 1, status: 'working' },
    platformId: 'z.ai',
    platformEnabled: true,
    autoDownloadZip: false,
    logs: [],
    repoBinding: null,
    ...overrides,
  };
}

describe('popupViewModel (M125: honest unknown states)', () => {
  it('flags the platform enabled-state as unknown instead of presenting it as off', () => {
    const unknown = popupViewModel(baseInput({ platformEnabled: null }), (k) => k);
    expect(unknown.platformUnknown).toBe(true);
    const off = popupViewModel(baseInput({ platformEnabled: false }), (k) => k);
    expect(off.platformUnknown).toBe(false);
    const on = popupViewModel(baseInput({ platformEnabled: true }), (k) => k);
    expect(on.platformUnknown).toBe(false);
  });
});
