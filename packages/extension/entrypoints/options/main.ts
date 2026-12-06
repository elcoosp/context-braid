/**
 * M44 T1 — the options page: the single "Enable Google AI Mode in my
 * country" consent surface. The checkbox drives the optional-permission
 * request (`enableGoogleAiMode` / `disableGoogleAiMode`), and the status
 * line mirrors the granted state. Strings come from `_locales` (INV-07:
 * all 7 locales ship translated).
 */
import {
  disableGoogleAiMode,
  enableGoogleAiMode,
  googleAiModeOrigins,
} from '../../src/core/google_ai_mode';

const toggle = document.querySelector<HTMLInputElement>('#google-ai-mode-toggle');
const status = document.querySelector<HTMLElement>('#google-ai-mode-status');

type MessageKey =
  | 'googleAiModeTitle'
  | 'googleAiModeDescription'
  | 'googleAiModeStatusOn'
  | 'googleAiModeStatusOff';

function localized(key: MessageKey): string {
  try {
    return browser.i18n.getMessage(key) || key;
  } catch {
    return key;
  }
}

function localizeStatic(): void {
  document.title = localized('googleAiModeTitle');
  for (const el of document.querySelectorAll<HTMLElement>('[data-i18n]')) {
    const key = el.dataset.i18n as MessageKey | undefined;
    if (key) el.textContent = localized(key);
  }
  if (status) {
    status.dataset.on = localized('googleAiModeStatusOn');
    status.dataset.off = localized('googleAiModeStatusOff');
  }
}

/** Reflects the granted permission state onto the checkbox and status line. */
async function reflect(): Promise<void> {
  if (!toggle || !status) return;
  const granted = await browser.permissions.contains({
    origins: googleAiModeOrigins(),
  });
  toggle.checked = granted;
  status.textContent = granted ? status.dataset.on ?? '' : status.dataset.off ?? '';
}

async function apply(): Promise<void> {
  if (!toggle) return;
  if (toggle.checked) {
    await enableGoogleAiMode(browser);
  } else {
    await disableGoogleAiMode(browser);
  }
  await reflect();
}

function main(): void {
  localizeStatic();
  toggle?.addEventListener('change', () => {
    void apply();
  });
  void reflect();
}

main();
