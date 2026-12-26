/**
 * M52 — the popup and options page logic (`docs/milestones/M52.md`): the
 * pure view model, the daemon-parity log redactor (M52 A3) and the
 * diagnostics bundle. DOM glue lives in the entrypoints; everything testable
 * is here, headless (M24 deterministic-test rule).
 *
 * The redactor mirrors `crates/braid-daemon/src/logging/redact.rs` (M15 T2):
 * - URLs become `{scheme}://{host}#u{hash8(path?query)}` — the host stays
 *   readable, the path+query become a stable short hash.
 * - Sensitive fields (`title`, `raw_title`, `tab_title`, `prompt`, `url`,
 *   `uri`, `href`) are hashed, never truncated in plaintext.
 * - Non-sensitive string values longer than 256 chars are truncated with a
 *   `(len=N)` marker.
 */

/** Fields whose values are prompt- or title-like and always hashed. */
const SENSITIVE_FIELDS: ReadonlySet<string> = new Set([
  'title',
  'raw_title',
  'tab_title',
  'prompt',
  'url',
  'uri',
  'href',
]);

/** URL-shaped sensitive fields get the `{scheme}://{host}#u{hash}` rewrite. */
const URL_FIELDS: ReadonlySet<string> = new Set(['url', 'uri', 'href']);

/** Non-sensitive string values longer than this are truncated. */
const MAX_PLAIN_VALUE_LEN = 256;

/** FNV-1a 32-bit rendered as 8 hex characters — byte-for-byte parity with
 * the daemon's `logging/redact.rs` `hash8`. */
export function hash8(input: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i++) {
    hash ^= input.charCodeAt(i) & 0xff;
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, '0');
}

/** `{scheme}://{host}#u{hash8(path?query)}` for an absolute URL; anything
 * unparsable falls back to a full hash (untrusted content is data, INV-11). */
export function redactUrl(raw: string): string {
  try {
    const parsed = new URL(raw);
    const tail = `${parsed.pathname}${parsed.search}`;
    return `${parsed.protocol}//${parsed.host}#u${hash8(tail)}`;
  } catch {
    return hash8(raw);
  }
}

export type LogEntry = Record<string, unknown>;

/** One display row: sensitive values hashed/rewritten, lines bounded. */
export function redactForDisplay(entry: LogEntry): Record<string, string | number> {
  const out: Record<string, string | number> = {};
  for (const [key, value] of Object.entries(entry)) {
    if (typeof value === 'number') {
      out[key] = value;
      continue;
    }
    if (typeof value !== 'string') continue;
    if (URL_FIELDS.has(key)) {
      out[key] = redactUrl(value);
    } else if (SENSITIVE_FIELDS.has(key)) {
      out[key] = hash8(value);
    } else if (value.length > MAX_PLAIN_VALUE_LEN) {
      out[key] = `${value.slice(0, MAX_PLAIN_VALUE_LEN)} (len=${value.length})`;
    } else {
      out[key] = value;
    }
  }
  return out;
}

/** The daemon's repo binding for one tab, from a `dashboard_response` body. */
export function bindingForTab(
  projects: Array<{ repo_name?: string; repo_path?: string; tabs?: Array<{ tab_id?: number }> }>,
  tabId: number,
): { repoName: string; repoPath: string } | null {
  for (const project of projects) {
    if (project?.tabs?.some((tab) => tab.tab_id === tabId)) {
      return {
        repoName: project.repo_name ?? '',
        repoPath: project.repo_path ?? '',
      };
    }
  }
  return null;
}

/** The link state the background publishes (M51 T2). */
export type PopupLinkState = 'connected' | 'reconnecting';

export interface PopupStateInput {
  linkState: PopupLinkState;
  extensionId: string;
  tab: { tab_id?: number; url?: string; title?: string; status?: string } | null;
  platformId: string | null;
  platformEnabled: boolean | null;
  autoDownloadZip: boolean;
  logs: LogEntry[];
  repoBinding?: { repoName: string; repoPath: string } | null;
}

export interface PopupViewModel {
  connectionKey: string;
  extensionId: string;
  tabStatusKey: string;
  tabUrlRedacted: string | null;
  platformId: string | null;
  platformEnabled: boolean | null;
  /** M125 A2/INV-15: `platformEnabled == null` is honest-unknown — the
   * entrypoint disables the toggle instead of rendering it as off. */
  platformUnknown: boolean;
  autoDownloadZip: boolean;
  repoBinding: { repoName: string; repoPath: string } | null;
  logRows: Array<Record<string, string | number>>;
}

const STATUS_KEYS: ReadonlyMap<string, string> = new Map([
  ['idle', 'popupTabIdle'],
  ['working', 'popupTabWorking'],
  ['needs_attention', 'popupTabNeedsAttention'],
  ['completed', 'popupTabCompleted'],
]);

/** The last rows the viewer renders (INV-13: bounded list). */
const LOG_ROW_CAP = 20;

/**
 * The view model the popup renders: honest states (INV-15 — unknown is
 * never presented as idle), redacted rows and the pin target.
 */
export function popupViewModel(
  input: PopupStateInput,
  localize: (key: string) => string,
): PopupViewModel {
  void localize;
  const status = input.tab?.status;
  return {
    connectionKey: input.linkState === 'connected' ? 'popupStateConnected' : 'popupStateReconnecting',
    extensionId: input.extensionId,
    tabStatusKey: STATUS_KEYS.get(status ?? '') ?? 'popupTabUnknown',
    tabUrlRedacted: input.tab?.url ? redactUrl(input.tab.url) : null,
    platformId: input.platformId,
    platformEnabled: input.platformEnabled,
    platformUnknown: input.platformEnabled === null,
    autoDownloadZip: input.autoDownloadZip,
    repoBinding: input.repoBinding ?? null,
    logRows: input.logs.slice(-LOG_ROW_CAP).map(redactForDisplay),
  };
}

/**
 * The copy-diagnostics bundle (M52 T1): everything a bug report needs,
 * with the same redaction as the log viewer (A3) — user-invoked,
 * user-reviewed (INV-08/D-09).
 */
export function buildDiagnostics(input: PopupStateInput): string {
  const model = popupViewModel(input, (key) => key);
  const lines = [
    `linkState=${input.linkState}`,
    `extensionId=${input.extensionId}`,
    `platform=${input.platformId ?? 'none'}`,
    `platformEnabled=${String(input.platformEnabled ?? 'unknown')}`,
    `autoDownloadZip=${String(input.autoDownloadZip)}`,
    `tabStatus=${model.tabStatusKey}`,
  ];
  if (model.tabUrlRedacted) lines.push(`tabUrl=${model.tabUrlRedacted}`);
  if (model.repoBinding) lines.push(`repo=${model.repoBinding.repoName}`);
  for (const row of model.logRows) {
    const parts = Object.entries(row)
      .filter(([key]) => key !== 'ts')
      .map(([key, value]) => `${key}=${String(value)}`);
    lines.push(parts.join(' '));
  }
  return lines.join('\n');
}

/** The feedback one copy action renders (M129 fix pass): a success
 * flashes the shared "Copied" label; a failure names itself on the
 * notice line — a rejected clipboard write is never silent (M125 A2's
 * honest-state rule applied to the copy actions). */
export interface CopyFeedback {
  /** The flash label key, or null when the copy failed. */
  flashKey: string | null;
  /** The notice key, or null when the copy succeeded. */
  noticeKey: string | null;
}

/** Decides the copy feedback from the clipboard result. `failKey`
 * overrides the failure notice for surfaces with their own shared notice
 * wording (M129 round 2: the options page passes `optionsActionFailed`;
 * the popup default is unchanged). */
export function copyFeedback(ok: boolean, failKey = 'popupActionFailed'): CopyFeedback {
  return ok
    ? { flashKey: 'popupDiagnosticsCopied', noticeKey: null }
    : { flashKey: null, noticeKey: failKey };
}

/** The feedback one quick toggle renders (M129 fix pass): a rejected
 * `SET_PLATFORM_ENABLED`/`UPDATE_AUTODOWNLOAD` send reverts the switch
 * to the pre-change value and names itself on the notice line — the
 * toggle never lies about the applied setting (INV-15 honest state). */
export interface ToggleOutcome {
  /** The value the switch shows after the outcome. */
  checked: boolean;
  /** The notice key, or null when the send was accepted. */
  noticeKey: string | null;
}

/** Decides the toggle outcome from the pre-change value and whether the
 * send was accepted (`preChange` is the value before the user flipped
 * the switch; a success keeps the flip, a failure restores it). `failKey`
 * overrides the failure notice for surfaces with their own shared notice
 * wording (M129 round 2: the options page passes `optionsActionFailed`;
 * the popup default is unchanged). */
export function toggleOutcome(
  preChange: boolean,
  ok: boolean,
  failKey = 'popupActionFailed',
): ToggleOutcome {
  return ok
    ? { checked: !preChange, noticeKey: null }
    : { checked: preChange, noticeKey: failKey };
}
