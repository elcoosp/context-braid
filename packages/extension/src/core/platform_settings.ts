/**
 * M42 T3/A2 — per-platform settings (`docs/milestones/M42.md`): every
 * adapter-backed platform can be enabled/disabled and configured
 * (notifications, auto-download) independently, stored in `storage.local`
 * under a namespaced key.
 *
 * Disabling a platform removes it at runtime (M42 A2):
 * - the background worker stops reporting its tabs (they drop out of
 *   `sync_tabs`) and skips its ZIP auto-downloads;
 * - the content script goes inert at injection time;
 * - the platform's optional host permissions are revoked via
 *   `browser.permissions.remove` (INV-09: least privilege — a disabled
 *   platform keeps no granted origins).
 *
 * Absent or malformed stored settings never throw: the module resolves to
 * the defaults (`enabled`/`notifications`/`autoDownload` all true) so a
 * corrupt entry degrades to the same behaviour as a fresh install (INV-15:
 * honest state — the options UI shows the resolved values).
 */
import { PLATFORMS } from './registry.gen';

/** Per-platform user settings (M42 T3). */
export interface PlatformSettings {
  /** Master switch; disabled platforms vanish at runtime (M42 A2). */
  enabled: boolean;
  /** Per-platform notification opt-out. */
  notifications: boolean;
  /** Per-platform ZIP auto-download opt-out. */
  autoDownload: boolean;
}

/** `storage.local` key prefix; the platform id is appended. */
export const PLATFORM_SETTINGS_STORAGE_KEY = 'platformSettings';

/** The settings a platform runs with before the user changes anything. */
export function defaultPlatformSettings(): PlatformSettings {
  return { enabled: true, notifications: true, autoDownload: true };
}

function isPlatformSettings(value: unknown): value is PlatformSettings {
  if (typeof value !== 'object' || value === null) return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.enabled === 'boolean' &&
    typeof record.notifications === 'boolean' &&
    typeof record.autoDownload === 'boolean'
  );
}

/**
 * Resolves one platform's stored settings over the defaults.
 *
 * Accepts the raw `storage.local.get(key)` result so the merge path is pure
 * and testable: absent or malformed values always resolve to the defaults.
 */
export function resolvePlatformSettings(stored: unknown, platformId: string): PlatformSettings {
  const defaults = defaultPlatformSettings();
  if (typeof stored !== 'object' || stored === null) return defaults;
  const raw = (stored as Record<string, unknown>)[`${PLATFORM_SETTINGS_STORAGE_KEY}.${platformId}`];
  return isPlatformSettings(raw) ? raw : defaults;
}

/**
 * Loads one platform's settings from a `browser.storage.local`-like handle.
 *
 * # Errors
 *
 * Never throws: a rejected storage read resolves to the defaults.
 */
export async function loadPlatformSettings(
  storage: { get: (keys?: string | string[] | null) => Promise<Record<string, unknown>> },
  platformId: string,
): Promise<PlatformSettings> {
  try {
    const stored = await storage.get(`${PLATFORM_SETTINGS_STORAGE_KEY}.${platformId}`);
    return resolvePlatformSettings(stored, platformId);
  } catch {
    return defaultPlatformSettings();
  }
}

/**
 * Persists one platform's settings.
 */
export async function savePlatformSettings(
  storage: { set: (items: Record<string, unknown>) => Promise<void> },
  platformId: string,
  settings: PlatformSettings,
): Promise<void> {
  await storage.set({ [`${PLATFORM_SETTINGS_STORAGE_KEY}.${platformId}`]: settings });
}

/** The registry origins a platform may hold: its optional host permissions,
 * empty for platforms that ship in the install-time manifest. */
export function platformOptionalOrigins(platformId: string): string[] {
  const platform = PLATFORMS.find((entry) => entry.id === platformId);
  if (!platform) return [];
  return platform.hostPermissionsOptional ? [...platform.hostPermissions] : [];
}

/**
 * Flips a platform's enabled state and keeps the granted origins in sync
 * (M45 T1, INV-09): enabling *requests* exactly the platform's host
 * permissions (A1) and persists the enabled flag only when the user grants
 * them; disabling revokes them (M42 A2). Both permission steps are
 * best-effort: a permissions failure still persists the disable flip (the
 * runtime gates stop using the platform regardless of the grant state),
 * while a declined enable request leaves the platform off rather than
 * enabled-but-blind (INV-15: honest state).
 */
export async function setPlatformEnabled(
  storage: { get: (keys?: string | string[] | null) => Promise<Record<string, unknown>>; set: (items: Record<string, unknown>) => Promise<void> },
  permissions: {
    contains: (spec: { origins?: string[] }) => Promise<boolean>;
    remove: (spec: { origins?: string[] }) => Promise<unknown>;
    request?: (spec: { origins?: string[] }) => Promise<boolean>;
  },
  platformId: string,
  enabled: boolean,
): Promise<boolean> {
  if (enabled) {
    const origins = platformOptionalOrigins(platformId);
    if (origins.length > 0 && permissions.request) {
      const granted = await permissions.request({ origins });
      if (!granted) return false;
    }
    await savePlatformSettings(storage, platformId, { ...defaultPlatformSettings(), enabled: true });
    return true;
  }
  await savePlatformSettings(storage, platformId, { ...defaultPlatformSettings(), enabled: false });
  const origins = platformOptionalOrigins(platformId);
  if (origins.length === 0) return true;
  try {
    if (await permissions.contains({ origins })) {
      await permissions.remove({ origins });
    }
  } catch {
    // Without the `permissions` API (or with an engine quirk) the flip
    // still stands; the runtime gates no longer use the platform.
  }
  return true;
}

/**
 * M36 T3/A3 (`docs/milestones/M36.md`) — the private-API consent seam.
 * Adapters that declare `permissions.privateApi.used` may probe site-private
 * endpoints from inside the tab, but only when the user enabled it here:
 * the consent flag defaults to **off** and lives in `storage.local` under
 * `privateApiConsent.<platformId>` (same change-event wiring as the
 * platform settings). Absent or malformed stored values resolve to
 * `false` — the honest degraded mode (INV-15), never an implicit opt-in.
 */

/** `storage.local` key prefix for the private-API consent flags. */
export const PRIVATE_API_CONSENT_STORAGE_KEY = 'privateApiConsent';

/**
 * Resolves one platform's private-API consent over the default (off).
 * Pure so the options page and the background worker share one merge path.
 */
export function resolvePrivateApiConsent(stored: unknown, platformId: string): boolean {
  if (typeof stored !== 'object' || stored === null) return false;
  const raw = (stored as Record<string, unknown>)[
    `${PRIVATE_API_CONSENT_STORAGE_KEY}.${platformId}`
  ];
  return raw === true;
}

/**
 * Reads one platform's private-API consent from a `storage.local`-like
 * handle; never throws (a failed read resolves to the default: off).
 */
export async function loadPrivateApiConsent(
  storage: { get: (keys?: string | string[] | null) => Promise<Record<string, unknown>> },
  platformId: string,
): Promise<boolean> {
  try {
    return resolvePrivateApiConsent(
      await storage.get(`${PRIVATE_API_CONSENT_STORAGE_KEY}.${platformId}`),
      platformId,
    );
  } catch {
    return false;
  }
}

/** Persists one platform's private-API consent flag. */
export async function savePrivateApiConsent(
  storage: { set: (items: Record<string, unknown>) => Promise<void> },
  platformId: string,
  enabled: boolean,
): Promise<void> {
  await storage.set({ [`${PRIVATE_API_CONSENT_STORAGE_KEY}.${platformId}`]: enabled });
}
