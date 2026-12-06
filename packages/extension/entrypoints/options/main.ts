/**
 * M44 T1 — the options page: the single "Enable Google AI Mode in my
 * country" consent surface. The checkbox drives the optional-permission
 * request (`enableGoogleAiMode` / `disableGoogleAiMode`), and the status
 * line mirrors the granted state. Strings come from `_locales` (INV-07:
 * all 7 locales ship translated).
 *
 * M42 T3/A2 (`docs/milestones/M42.md`) — per-platform settings: one toggle
 * per adapter-backed platform. Disabling a platform persists the flip and
 * revokes its optional host permissions (`setPlatformEnabled`, INV-09), so
 * the removal takes effect at runtime.
 */
import {
  disableGoogleAiMode,
  enableGoogleAiMode,
  googleAiModeOrigins,
} from '../../src/core/google_ai_mode';
import { loadPlatformSettings, setPlatformEnabled } from '../../src/core/platform_settings';
import { PLATFORMS } from '../../src/core/registry.gen';

const toggle = document.querySelector<HTMLInputElement>('#google-ai-mode-toggle');
const status = document.querySelector<HTMLElement>('#google-ai-mode-status');
const platformList = document.querySelector<HTMLDivElement>('#platform-toggles');

type MessageKey =
  | 'googleAiModeTitle'
  | 'googleAiModeDescription'
  | 'googleAiModeStatusOn'
  | 'googleAiModeStatusOff'
  | 'platformSettingsTitle'
  | 'platformSettingsHint';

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
  void renderPlatformToggles();
}

/** Builds the per-platform toggle rows (M42 T3). Platform names are brand
 * names from the registry (not translated, like the adapter `i18n`
 * displayNameNote); the section title and hint are localized strings. */
async function renderPlatformToggles(): Promise<void> {
  if (!platformList) return;
  const platforms = PLATFORMS.filter((platform) => !platform.raycastOnly && platform.adapterId);
  for (const platform of platforms) {
    const settings = await loadPlatformSettings(browser.storage.local, platform.id);
    const row = document.createElement('div');
    row.className = 'row';

    const input = document.createElement('input');
    input.type = 'checkbox';
    input.id = `platform-toggle-${platform.id}`;
    input.checked = settings.enabled;

    const label = document.createElement('label');
    label.htmlFor = input.id;
    const title = document.createElement('span');
    title.className = 'title';
    title.textContent = platform.displayName;
    const hint = document.createElement('span');
    hint.className = 'hint';
    hint.textContent = localized('platformSettingsHint');
    label.append(title, hint);

    input.addEventListener('change', () => {
      void setPlatformEnabled(
        browser.storage.local,
        browser.permissions,
        platform.id,
        input.checked,
      );
    });

    row.append(input, label);
    platformList.append(row);
  }
}

main();
