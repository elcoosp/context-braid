/**
 * M48 T2/T3 + A2 (`docs/milestones/M48.md`) — the per-browser capability
 * profile.
 *
 * > **T2.** Handle Safari-specific limits: no `webRequest`
 * > blocking/observing parity, `downloads` API absent, per-site permission
 * > prompts, service-worker lifecycle.
 * > **A2.** Limitations are documented in-app (feature matrix per browser).
 *
 * Safari's WebKit extension host ships no `webRequest` observation, no
 * `browser.downloads`, and no Chromium-native messaging quirks — the
 * plan's risk row ("API gaps → degrade features per capability flags
 * instead of forking adapter logic") pins the design: every call site asks
 * this module what the running browser can do, and the adapter corpus stays
 * untouched (A3 — the conformance suite is capability-blind).
 *
 * The ZIP-capture degradation is T3's "daemon-assisted fetch": Safari jobs
 * ride the `zip_fetch` request over the native-messaging ack link, and the
 * daemon re-validates the URL against its registry allow-list plus the
 * user's consent before anything leaves the machine (INV-08). Chromium
 * family and Firefox keep every capability; an unknown identity resolves
 * to the chromium floor (`detectBrowserId`'s own default) instead of
 * silently degrading (INV-15: honest state).
 */

/** What one browser family can do at runtime (T2). Every field is a
 * boolean so a missing capability can never half-execute. */
export interface BrowserCapabilities {
  /** `browser.webRequest` turn markers drive the M40 streaming tracking. */
  webRequest: boolean;
  /** `browser.downloads.download` exists (the direct-URL transport). */
  downloadsApi: boolean;
  /** The native-messaging bridge reaches the daemon at all (the port API, or on Safari the committed container handler). */
  nativeMessaging: boolean;
  /**
   * M48 T1: `runtime.connectNative` port streaming exists. Safari's host
   * ships only `sendNativeMessage` — its messages ride the committed app
   * container (`safari-app/`) instead of the port link, so the worker
   * selects the `SafariMessageLink` when this is false.
   */
  nativePort: boolean;
  /** The daemon-assisted `zip_fetch` transport is available (T3). */
  daemonAssist: boolean;
  /** The M45 per-site consent model applies to platform hosts. */
  perSitePermissions: boolean;
}

/** The full-capability profile (Chromium family and Firefox). */
const FULL_CAPABILITIES: BrowserCapabilities = {
  webRequest: true,
  downloadsApi: true,
  nativeMessaging: true,
  nativePort: true,
  daemonAssist: false,
  perSitePermissions: true,
};

/** Safari's profile (T2): the two absent APIs degrade to the daemon
 * transport, everything else keeps parity. M48 T1: there is no
 * `connectNative` port — the committed app container's handler is the
 * native-messaging surface (`safari_message_link.ts`). */
const SAFARI_CAPABILITIES: BrowserCapabilities = {
  webRequest: false,
  downloadsApi: false,
  nativeMessaging: true,
  nativePort: false,
  daemonAssist: true,
  perSitePermissions: true,
};

/** The Firefox profile: full parity today (the M49 target), but the
 * daemon-assist seam stays off — the downloads API is present. */
const FIREFOX_CAPABILITIES: BrowserCapabilities = { ...FULL_CAPABILITIES };

/**
 * The capability profile for one registry browser id (M48 T2). Unknown ids
 * resolve to the chromium floor — the same default `detectBrowserId` uses —
 * so a fork the registry gains later never degrades by accident.
 */
export function capabilitiesForBrowser(browserId: string): BrowserCapabilities {
  if (browserId === 'safari') return SAFARI_CAPABILITIES;
  if (browserId === 'firefox') return FIREFOX_CAPABILITIES;
  return FULL_CAPABILITIES;
}

/** The ZIP-capture transport a family uses (A2 matrix value). */
export type ZipCaptureMode = 'browser_downloads' | 'page_click' | 'daemon';

/** One in-app feature-matrix row (A2): what a browser family tracks,
 * captured with, and which localized limitation note describes its gaps. */
export interface BrowserSupportRow {
  /** The matrix family id (`chromium`, `firefox`, `safari`). */
  browser: string;
  /** Status tracking (sensing + reporting to the daemon) works. */
  statusTracking: boolean;
  /** The ZIP-capture transport the family's jobs ride. */
  zipCapture: ZipCaptureMode;
  /** Completion notifications reach the user. */
  notifications: boolean;
  /** The `_locales` key naming this family's limitations (A2). */
  limitationsKey: string;
}

/**
 * The feature matrix the options page renders (M48 A2): one row per
 * supported browser family, honest about what degrades (INV-15). The rows
 * are data — the page never guesses, and the localization notes carry the
 * exact limitation text.
 */
export const BROWSER_SUPPORT_MATRIX: readonly BrowserSupportRow[] = [
  {
    browser: 'chromium',
    statusTracking: true,
    zipCapture: 'browser_downloads',
    notifications: true,
    limitationsKey: 'browserSupportChromiumLimitations',
  },
  {
    browser: 'firefox',
    statusTracking: true,
    zipCapture: 'browser_downloads',
    notifications: true,
    limitationsKey: 'browserSupportFirefoxLimitations',
  },
  {
    browser: 'safari',
    statusTracking: true,
    zipCapture: 'daemon',
    notifications: true,
    limitationsKey: 'browserSupportSafariLimitations',
  },
];
