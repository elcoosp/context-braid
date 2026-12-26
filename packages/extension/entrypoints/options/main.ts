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
import {
  loadPlatformSettings,
  loadPrivateApiConsent,
  savePrivateApiConsent,
  setPlatformEnabled,
} from '../../src/core/platform_settings';
import { loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import { BROWSER_SUPPORT_MATRIX, type ZipCaptureMode } from '../../src/core/browser_capabilities';
import { PLATFORMS } from '../../src/core/registry.gen';
import { copyFeedback, redactForDisplay, toggleOutcome, type LogEntry } from '../../src/core/popup_state';
import {
  SUPPORTED_UI_LOCALES,
  loadUiCatalog,
  loadUiLocale,
  localeSwitchOutcome,
  saveUiLocale,
  type UiCatalog,
} from '../../src/core/ui_locale';

const toggle = document.querySelector<HTMLInputElement>('#google-ai-mode-toggle');
const status = document.querySelector<HTMLElement>('#google-ai-mode-status');
const platformList = document.querySelector<HTMLDivElement>('#platform-toggles');
const privateApiList = document.querySelector<HTMLDivElement>('#private-api-toggles');

type MessageKey =
  | 'googleAiModeTitle'
  | 'googleAiModeDescription'
  | 'googleAiModeStatusOn'
  | 'googleAiModeStatusOff'
  | 'platformSettingsTitle'
  | 'platformSettingsHint'
  | 'privateApiTitle'
  | 'privateApiHint'
  | 'privateApiToggle'
  // M48 A2: the in-app feature matrix labels.
  | 'browserSupportTitle'
  | 'browserSupportHint'
  | 'browserSupportStatusTracking'
  | 'browserSupportZipCapture'
  | 'browserSupportNotifications'
  | 'browserSupportZipBrowserDownloads'
  | 'browserSupportZipPageClick'
  | 'browserSupportZipDaemon'
  | 'browserSupportChromiumLimitations'
  | 'browserSupportFirefoxLimitations'
  | 'browserSupportSafariLimitations'
  // M122 A2: the language override section.
  | 'uiLocaleTitle'
  | 'uiLocaleHint'
  | 'uiLocaleSystemOption'
  // M129 round 2: the options page's own honest-state notices — the
  // shared failure wording and the permission-denied wording (the
  // popup's `popupActionFailed` names a daemon check that does not
  // apply to this surface).
  | 'optionsActionFailed'
  | 'optionsPermissionDenied';

// M122 A2: when a language override is stored, every option-page string
// renders from that locale's catalog instead of the browser-resolved one.
let uiCatalog: UiCatalog | null = null;

function systemMessage(key: string): string {
  try {
    // WXT narrows getMessage to the generated catalog-key union; the
    // override catalog resolves plain string keys, so cast at the seam.
    return browser.i18n.getMessage(key as MessageKey) || key;
  } catch {
    return key;
  }
}

function localized(key: MessageKey): string {
  return uiCatalog ? uiCatalog.get(key) : systemMessage(key);
}

/** The options page's own clipboard seam (the popup's `copyText`): the
 * absent-API and rejected-write cases both resolve to `false`, so the
 * caller always has an honest outcome to render (M129 round 2, U-007). */
async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** M129 round 2: the notice line is the shared failure channel — every
 * honest-state failure on this surface names itself here, never silently
 * (the popup's `showNotice` convention, applied to the options page). */
function showOptionsNotice(key: string | null): void {
  const notice = document.querySelector<HTMLElement>('#options-notice');
  if (!notice || !key) return;
  notice.textContent = localized(key as MessageKey);
  notice.style.display = 'block';
}

/**
 * M36 T3/A3 (`docs/milestones/M36.md`): the private-API consent surface.
 * One toggle per adapter that declares `permissions.privateApi.used` (the
 * z.ai storage probe today); the flag defaults to OFF and the background
 * worker re-reads it on storage changes.
 */
const PRIVATE_API_LABELS: Record<string, string> = {};

async function renderPrivateApiToggles(): Promise<void> {
  if (!privateApiList) return;
  const declaring = loadBundledAdaptersData().filter(
    (adapter) => adapter.permissions?.privateApi?.used === true,
  );
  privateApiList.textContent = '';
  for (const adapter of declaring) {
    PRIVATE_API_LABELS[adapter.id] = adapter.name;
    const row = document.createElement('label');
    row.className = 'platform-row';
    const box = document.createElement('input');
    box.type = 'checkbox';
    box.dataset.privateApi = adapter.id;
    box.checked = await loadPrivateApiConsent(browser.storage.local, adapter.id);
    box.addEventListener('change', () => {
      // M129 round 2 (U-010): the consent flip acknowledges storage
      // failures — a rejected save reverts the checkbox through the
      // shared `toggleOutcome` decision and names itself on the notice
      // line, instead of optimistically keeping the flip (INV-15).
      const preChange = !box.checked;
      void (async () => {
        let accepted = false;
        try {
          await savePrivateApiConsent(browser.storage.local, adapter.id, !preChange);
          accepted = true;
        } catch {
          accepted = false;
        }
        const outcome = toggleOutcome(preChange, accepted, 'optionsActionFailed');
        box.checked = outcome.checked;
        showOptionsNotice(outcome.noticeKey);
      })();
    });
    const text = document.createElement('span');
    text.textContent = `${localized('privateApiToggle')} — ${adapter.name}`;
    text.dataset.i18nSkip = 'true';
    row.append(box, text);
    privateApiList.append(row);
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

/** M129 round 2 (U-008): the consent toggle acknowledges the permission
 * outcome instead of snapping back silently. `enableGoogleAiMode`
 * resolves `false` on a denied prompt (its own outcome, named by
 * `optionsPermissionDenied`); a thrown failure reverts the flip through
 * the shared `toggleOutcome` decision and names itself on the notice
 * line; on success the granted state stays the source of truth via
 * `reflect()` (INV-15). */
async function apply(): Promise<void> {
  if (!toggle) return;
  const preChange = !toggle.checked;
  let accepted = false;
  let denied = false;
  try {
    if (toggle.checked) {
      accepted = await enableGoogleAiMode(browser);
      denied = !accepted;
    } else {
      await disableGoogleAiMode(browser);
      accepted = true;
    }
  } catch {
    accepted = false;
  }
  const outcome = toggleOutcome(preChange, accepted, 'optionsActionFailed');
  toggle.checked = outcome.checked;
  showOptionsNotice(denied ? 'optionsPermissionDenied' : outcome.noticeKey);
  if (accepted) await reflect();
}

async function main(): Promise<void> {
  uiCatalog = await loadUiCatalog(browser.storage.local, { systemMessage });
  localizeStatic();
  void renderUiLocaleSelect();
  toggle?.addEventListener('change', () => {
    void apply();
  });
  void reflect();
  void renderPlatformToggles();
  void renderBrowserSupportMatrix();
  void renderActivityLog();
  // M36 T3: render the private-API consent toggles on load.
  void renderPrivateApiToggles();
}

/** The option labels are the languages' own names (conventionally never
 * translated); the section strings around them ride the `_locales`
 * pipeline. */
const UI_LOCALE_NAMES: Record<string, string> = {
  de: 'Deutsch',
  en: 'English',
  es: 'Español',
  fr: 'Français',
  it: 'Italiano',
  ja: '日本語',
  ko: '한국어',
  nl: 'Nederlands',
  pl: 'Polski',
  'pt-BR': 'Português (Brasil)',
  ru: 'Русский',
  tr: 'Türkçe',
  'zh-CN': '简体中文',
  'zh-TW': '繁體中文',
};

/** M129 round 2 (U-009): the language override applies immediately —
 * the page re-renders from the stored catalog — instead of persisting
 * the choice and silently deferring it to a reload. The decision rides
 * the shared `localeSwitchOutcome`: when the save did not take, the
 * select reverts to what is actually stored and the notice explains, so
 * the page never presents an unapplied choice as applied (INV-15). */
async function applyUiLocaleChange(chosen: string): Promise<void> {
  try {
    await saveUiLocale(browser.storage.local, chosen);
  } catch {
    // fall through: the stored value below decides the outcome.
  }
  const stored = await loadUiLocale(browser.storage.local);
  const plan = localeSwitchOutcome(chosen, stored);
  uiCatalog = plan.applied
    ? await loadUiCatalog(browser.storage.local, { systemMessage })
    : uiCatalog;
  const select = document.querySelector<HTMLSelectElement>('#ui-locale');
  if (select) select.value = plan.selectValue;
  if (!plan.applied) {
    showOptionsNotice('optionsActionFailed');
    return;
  }
  localizeStatic();
  renderBrowserSupportMatrix();
  await renderPrivateApiToggles();
  await renderActivityLog();
}

/** M122 A2 (`docs/milestones/M122.md`): the language override — one select
 * persisting the choice under `uiLocale`; '' (System) follows the browser.
 * The popup and this page re-render from the chosen catalog on load. */
async function renderUiLocaleSelect(): Promise<void> {
  const select = document.querySelector<HTMLSelectElement>('#ui-locale');
  if (!select) return;
  select.textContent = '';
  const system = document.createElement('option');
  system.value = '';
  system.textContent = localized('uiLocaleSystemOption');
  select.append(system);
  for (const locale of SUPPORTED_UI_LOCALES) {
    const option = document.createElement('option');
    option.value = locale;
    option.textContent = UI_LOCALE_NAMES[locale] ?? locale;
    select.append(option);
  }
  select.value = await loadUiLocale(browser.storage.local);
  select.addEventListener('change', () => {
    void applyUiLocaleChange(select.value);
  });
}

/** M48 A2 (`docs/milestones/M48.md`): the per-browser feature matrix. The
 * rows come from `BROWSER_SUPPORT_MATRIX` (data, never guessed) and every
 * label rides the `_locales` pipeline (INV-07) — the limitations are
 * documented in-app, exactly as the criterion demands. */
function renderBrowserSupportMatrix(): void {
  const container = document.querySelector<HTMLDivElement>('#browser-support');
  if (!container) return;
  const zipLabels: Record<ZipCaptureMode, MessageKey> = {
    browser_downloads: 'browserSupportZipBrowserDownloads',
    page_click: 'browserSupportZipPageClick',
    daemon: 'browserSupportZipDaemon',
  };
  container.textContent = '';
  for (const row of BROWSER_SUPPORT_MATRIX) {
    const card = document.createElement('div');
    card.className = 'row';
    card.dataset.browserSupport = row.browser;

    const body = document.createElement('div');
    body.style.flex = '1';
    const title = document.createElement('span');
    title.className = 'title';
    title.textContent = row.browser;
    const features = document.createElement('span');
    features.className = 'hint';
    features.textContent = [
      `${localized('browserSupportStatusTracking')}: ${row.statusTracking ? '✓' : '✗'}`,
      `${localized('browserSupportZipCapture')}: ${localized(zipLabels[row.zipCapture])}`,
      `${localized('browserSupportNotifications')}: ${row.notifications ? '✓' : '✗'}`,
    ].join(' · ');
    const limitations = document.createElement('span');
    limitations.className = 'hint';
    limitations.textContent = localized(row.limitationsKey as MessageKey);
    body.append(title, features, limitations);
    card.append(body);
    container.append(card);
  }
}

type PopupKey =
  | 'popupLogsTitle'
  | 'popupNoLogs'
  | 'popupCopyDiagnostics'
  | 'popupDiagnosticsCopied';

/** M52 T1/A3: the activity ring from the worker's `cb_autodownload_logs`,
 * rendered through the same redaction the daemon applies to its logs. */
async function renderActivityLog(): Promise<void> {
  const list = document.querySelector<HTMLUListElement>('#options-log-list');
  const empty = document.querySelector<HTMLElement>('#options-no-logs');
  if (!list) return;
  let logs: LogEntry[] = [];
  try {
    const data = await browser.storage?.local?.get('cb_autodownload_logs');
    if (Array.isArray(data?.cb_autodownload_logs)) {
      logs = data.cb_autodownload_logs as LogEntry[];
    }
  } catch {
    // M125 A2: a failed read is honest failure — the notice explains it;
    // the "no logs" empty state stays reserved for a genuine absence.
    const notice = document.querySelector<HTMLElement>('#options-notice');
    if (notice) {
      notice.textContent = localized('optionsLogReadFailed' as MessageKey);
      notice.style.display = 'block';
    }
  }
  list.replaceChildren();
  for (const entry of logs.slice(-20)) {
    const item = document.createElement('li');
    item.textContent = Object.entries(redactForDisplay(entry))
      .filter(([key]) => key !== 'ts')
      .map(([key, value]) => `${key}=${String(value)}`)
      .join(' ');
    list.append(item);
  }
  if (empty) empty.hidden = logs.length > 0;
  document
    .querySelector<HTMLButtonElement>('#options-copy-diagnostics')
    ?.addEventListener('click', () => {
      const lines = logs
        .slice(-20)
        .map((entry) =>
          Object.entries(redactForDisplay(entry))
            .filter(([key]) => key !== 'ts')
            .map(([key, value]) => `${key}=${String(value)}`)
            .join(' '),
        );
      const text = ['linkState=see-popup', ...lines].join('\n');
      // M129 round 2 (U-007): the same honest copy feedback as the
      // popup's U-001 fix — a rejected clipboard write routes through
      // the shared `copyFeedback` decision and names itself on the
      // notice line, never silently.
      void copyText(text).then((ok) => {
        const feedback = copyFeedback(ok, 'optionsActionFailed');
        if (feedback.noticeKey) showOptionsNotice(feedback.noticeKey);
        const button = document.querySelector<HTMLButtonElement>(
          '#options-copy-diagnostics',
        );
        if (button && feedback.flashKey) {
          button.textContent = localized(feedback.flashKey as MessageKey);
          window.setTimeout(() => {
            button.textContent = localized('popupCopyDiagnostics' as MessageKey);
          }, 1200);
        }
      });
    });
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
      // M129 round 2 (U-006): the platform toggle never lies. The click
      // flips the checkbox optimistically; `setPlatformEnabled` resolves
      // `false` when the enable's permission request is denied (its own
      // outcome, named by `optionsPermissionDenied`) and a thrown failure
      // reverts the flip through the shared `toggleOutcome` decision with
      // the failure notice — the same honest-state rule as the popup's
      // U-002 fix, applied to the surface round 1 did not cover.
      const preChange = !input.checked;
      void (async () => {
        let accepted = false;
        let denied = false;
        try {
          accepted = await setPlatformEnabled(
            browser.storage.local,
            browser.permissions,
            platform.id,
            !preChange,
          );
          denied = !accepted;
        } catch {
          accepted = false;
        }
        const outcome = toggleOutcome(preChange, accepted, 'optionsActionFailed');
        input.checked = outcome.checked;
        showOptionsNotice(denied ? 'optionsPermissionDenied' : outcome.noticeKey);
      })();
    });

    row.append(input, label);
    platformList.append(row);
  }
}

void main();
