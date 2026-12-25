/**
 * M52 — the popup entrypoint (`docs/milestones/M52.md` T1/T2): connection
 * state, pairing (extension ID + copy), the current tab's status with the
 * daemon-bound repo ("Pin to repo…"), quick toggles and the redacted logs
 * viewer with copy diagnostics. DOM glue only — the testable logic lives in
 * `src/core/popup_state.ts` and the state surface in the M51 background.
 *
 * M52 T3: every user-visible string comes from `_locales` (7 locales,
 * INV-07).
 */
import {
  copyFeedback,
  popupViewModel,
  toggleOutcome,
  type LogEntry,
} from '../../src/core/popup_state';
import { loadUiCatalog, type UiCatalog } from '../../src/core/ui_locale';

type MessageKey =
  | 'popupTitle'
  | 'popupStateConnected'
  | 'popupStateReconnecting'
  | 'popupStateUnreachable'
  | 'popupUnreachableHint'
  | 'popupActionFailed'
  | 'popupExtensionId'
  | 'popupCopyExtensionId'
  | 'popupCopyHint'
  | 'popupTabUnknown'
  | 'popupTabIdle'
  | 'popupTabWorking'
  | 'popupTabNeedsAttention'
  | 'popupTabCompleted'
  | 'popupRepoBinding'
  | 'popupNoBinding'
  | 'popupPinToRepo'
  | 'popupPinQueued'
  | 'popupPlatformToggle'
  | 'popupPlatformUnknown'
  | 'popupAutoDownload'
  | 'popupLogsTitle'
  | 'popupNoLogs'
  | 'popupCopyDiagnostics'
  | 'popupDiagnosticsCopied';

interface PopupStateReply {
  type?: string;
  linkState?: 'connected' | 'reconnecting';
  extensionId?: string;
  tab?: { tab_id?: number; url?: string; title?: string; status?: string } | null;
  platformId?: string | null;
  platformEnabled?: boolean | null;
  autoDownloadZip?: boolean;
  logs?: LogEntry[];
}

interface TabRepoReply {
  type?: string;
  binding?: { repoName: string; repoPath: string } | null;
}

// M122 A2: when the options page stores a language override, the popup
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

function localizeStatic(): void {
  document.title = localized('popupTitle');
  for (const el of document.querySelectorAll<HTMLElement>('[data-i18n]')) {
    const key = el.dataset.i18n as MessageKey | undefined;
    if (key) el.textContent = localized(key);
  }
}

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

async function main(): Promise<void> {
  uiCatalog = await loadUiCatalog(browser.storage.local, { systemMessage });
  localizeStatic();

  const tabs = await browser.tabs.query({ active: true, currentWindow: true });
  const tabId = typeof tabs[0]?.id === 'number' ? (tabs[0].id as number) : -1;

  // The M51 background owns the state; one message carries everything the
  // popup renders.
  const state = (await browser.runtime
    .sendMessage({ type: 'GET_POPUP_STATE', tabId })
    .catch(() => null)) as PopupStateReply | null;
  const notice = document.querySelector<HTMLElement>('#notice');
  if (!state) {
    // M125 A2 (`docs/milestones/M125.md`): a background that does not
    // answer never renders a blank popup — the honest unreachable state
    // explains the absence and names the remedy.
    const connection = document.querySelector<HTMLElement>('#connection');
    if (connection) {
      connection.textContent = localized('popupStateUnreachable');
      connection.dataset.state = 'unreachable';
    }
    if (notice) {
      notice.textContent = localized('popupUnreachableHint');
      notice.hidden = false;
    }
    return;
  }
  const showActionFailed = (): void => {
    if (notice) {
      notice.textContent = localized('popupActionFailed');
      notice.hidden = false;
    }
  };
  // M129 fix pass: the notice line is the shared failure channel — the
  // copy feedback and the toggle outcomes route through it too.
  const showNotice = (key: string): void => {
    if (notice) {
      notice.textContent = localized(key as MessageKey);
      notice.hidden = false;
    }
  };

  const connection = document.querySelector<HTMLElement>('#connection');
  const localize = (key: string): string => localized(key as MessageKey);
  const model = popupViewModel(
    {
      linkState: state.linkState ?? 'reconnecting',
      extensionId: state.extensionId ?? '',
      tab: state.tab ?? null,
      platformId: state.platformId ?? null,
      platformEnabled: state.platformEnabled ?? null,
      autoDownloadZip: state.autoDownloadZip ?? false,
      logs: state.logs ?? [],
      repoBinding: null,
    },
    localize,
  );

  if (connection) {
    connection.textContent = localized(model.connectionKey as MessageKey);
    connection.dataset.state = state.linkState ?? 'reconnecting';
  }

  const extensionIdEl = document.querySelector<HTMLElement>('#extension-id');
  if (extensionIdEl) extensionIdEl.textContent = model.extensionId;
  document
    .querySelector<HTMLButtonElement>('#copy-extension-id')
    ?.addEventListener('click', () => {
      // M129 fix pass: a rejected clipboard write names itself on the
      // notice line (never a silent failure).
      void copyText(model.extensionId).then((ok) => {
        const feedback = copyFeedback(ok);
        if (feedback.flashKey) flashCopied('#copy-extension-id');
        if (feedback.noticeKey) showNotice(feedback.noticeKey);
      });
    });

  const tabStatus = document.querySelector<HTMLElement>('#tab-status');
  if (tabStatus) {
    tabStatus.textContent = localized(model.tabStatusKey as MessageKey);
    if (state.tab?.title) tabStatus.title = state.tab.title;
  }
  const tabUrl = document.querySelector<HTMLElement>('#tab-url');
  if (tabUrl) tabUrl.textContent = model.tabUrlRedacted ?? '';

  // M52 T1: the matched repo — one bounded dashboard query through the v2
  // link; the pin rides the allow-listed `repo.add`.
  const pinButton = document.querySelector<HTMLButtonElement>('#pin-repo');
  const bindingEl = document.querySelector<HTMLElement>('#repo-binding');
  if (tabId > 0) {
    const repo = (await browser.runtime
      .sendMessage({ type: 'GET_TAB_REPO', tabId })
      .catch(() => null)) as TabRepoReply | null;
    const binding = repo?.binding ?? null;
    if (bindingEl) {
      bindingEl.textContent = binding
        ? `${localized('popupRepoBinding')}: ${binding.repoName}`
        : localized('popupNoBinding');
    }
    if (pinButton && binding) {
      pinButton.hidden = false;
      pinButton.dataset.repoPath = binding.repoPath;
      pinButton.addEventListener('click', () => {
        // M129 fix pass: the queued reply is the honest acknowledgement
        // (the daemon still has to answer) — the button names the send
        // instead of staying mute, and a rejected send shows the
        // failure notice.
        void browser.runtime
          .sendMessage({ type: 'REPO_PIN', repoPath: pinButton.dataset.repoPath })
          .then((reply) => {
            if ((reply as { type?: string } | null)?.type === 'REPO_PIN_QUEUED') {
              pinButton.disabled = true;
              pinButton.textContent = localized('popupPinQueued');
            } else {
              showActionFailed();
            }
          }, showActionFailed);
      });
    }
  }

  // M52 T1: quick toggles. The platform toggle flips the per-platform
  // setting the worker already honors; the auto-download toggle routes
  // through the daemon (`update_config` → `config.set`).
  const platformRow = document.querySelector<HTMLElement>('#platform-row');
  const platformToggle = document.querySelector<HTMLInputElement>('#platform-toggle');
  if (platformRow && platformToggle && model.platformId) {
    platformRow.hidden = false;
    const label = document.querySelector<HTMLLabelElement>('#platform-label');
    if (label) label.textContent = `${localized('popupPlatformToggle')} (${model.platformId})`;
    // M125 A2/INV-15: an unknown enabled-state is never presented as off —
    // the toggle stays disabled with its own explanation until the worker
    // reports the real value.
    if (model.platformUnknown) {
      platformToggle.disabled = true;
      if (label) label.title = localized('popupPlatformUnknown');
    }
    platformToggle.checked = model.platformEnabled === true;
    platformToggle.addEventListener('change', () => {
      // M129 fix pass: a rejected send reverts the switch to the
      // pre-change value — the toggle never lies about the applied
      // setting (INV-15).
      const preChange = model.platformEnabled === true;
      void browser.runtime
        .sendMessage({
          type: 'SET_PLATFORM_ENABLED',
          platformId: model.platformId,
          enabled: platformToggle.checked,
        })
        .then((reply) => {
          const accepted =
            (reply as { type?: string } | null)?.type === 'PLATFORM_SET';
          const outcome = toggleOutcome(preChange, accepted);
          platformToggle.checked = outcome.checked;
          if (outcome.noticeKey) showNotice(outcome.noticeKey);
        }, () => {
          const outcome = toggleOutcome(preChange, false);
          platformToggle.checked = outcome.checked;
          showNotice(outcome.noticeKey ?? 'popupActionFailed');
        });
    });
  }

  const autoToggle = document.querySelector<HTMLInputElement>('#auto-download-toggle');
  if (autoToggle) {
    autoToggle.checked = model.autoDownloadZip;
    autoToggle.addEventListener('change', () => {
      // M129 fix pass: same revert-on-rejection discipline as the
      // platform toggle (the daemon's authoritative push still wins).
      const preChange = model.autoDownloadZip;
      void browser.runtime
        .sendMessage({ type: 'UPDATE_AUTODOWNLOAD', value: autoToggle.checked })
        .then((reply) => {
          const accepted =
            (reply as { type?: string } | null)?.type === 'UPDATE_AUTODOWNLOAD_QUEUED';
          const outcome = toggleOutcome(preChange, accepted);
          autoToggle.checked = outcome.checked;
          if (outcome.noticeKey) showNotice(outcome.noticeKey);
        }, () => {
          const outcome = toggleOutcome(preChange, false);
          autoToggle.checked = outcome.checked;
          showNotice(outcome.noticeKey ?? 'popupActionFailed');
        });
    });
  }

  // M52 T1/A3: the logs viewer — the rows arrive pre-redacted from the
  // worker (the M15 daemon contract applied before they cross the surface).
  const logList = document.querySelector<HTMLUListElement>('#log-list');
  const noLogs = document.querySelector<HTMLElement>('#no-logs');
  if (logList) {
    logList.replaceChildren();
    for (const row of model.logRows) {
      const item = document.createElement('li');
      item.textContent = Object.entries(row)
        .filter(([key]) => key !== 'ts')
        .map(([key, value]) => `${key}=${String(value)}`)
        .join(' ');
      logList.append(item);
    }
    if (noLogs) noLogs.hidden = model.logRows.length > 0;
  }

  document
    .querySelector<HTMLButtonElement>('#copy-diagnostics')
    ?.addEventListener('click', () => {
      void browser.runtime.sendMessage({ type: 'GET_DIAGNOSTICS', tabId }).then((reply) => {
        const text = (reply as { diagnostics?: string } | null)?.diagnostics;
        if (typeof text === 'string') {
          // M129 fix pass: the same honest copy feedback as the
          // extension-ID button.
          void copyText(text).then((ok) => {
            const feedback = copyFeedback(ok);
            if (feedback.flashKey) flashCopied('#copy-diagnostics');
            if (feedback.noticeKey) showNotice(feedback.noticeKey);
          });
        } else {
          showActionFailed();
        }
      }, showActionFailed);
    });
}

/** Brief visual acknowledgement on a copy button (no color-only meaning —
 * the label itself changes). */
function flashCopied(selector: string): void {
  const button = document.querySelector<HTMLButtonElement>(selector);
  if (!button) return;
  const original = button.textContent;
  button.textContent = localized('popupDiagnosticsCopied');
  window.setTimeout(() => {
    button.textContent = original;
  }, 1200);
}

void main();
