/**
 * M45 T1/T2 (`docs/milestones/M45.md`) — the least-privilege permission
 * seam: every adapter-backed platform's host permissions are OPTIONAL and
 * are granted only through this module, never at install time (A1: a fresh
 * install requests no host permissions; enabling one platform requests
 * exactly that platform's hosts). The grant is the source of truth (INV-09):
 * a `permissions.onRemoved` revoke unregisters the platform's dynamic
 * content script, so a disabled/revoked platform is fully inactive at
 * runtime (A2).
 *
 * The M44 Google-AI-Mode consent flow keeps its own ccTLD origin set; this
 * module owns the platform host permissions and is capability-guarded for
 * engines without `scripting.registerContentScripts`.
 */
import { PLATFORMS, type PlatformInfo } from './registry.gen';
import type { FakeBrowserShape } from './google_ai_mode';

/** The dynamic content-script registration id of one platform. */
export function platformScriptId(platformId: string): string {
  return `platform-content-${platformId}`;
}

/** The adapter-backed platforms whose host permissions are optional. */
export function optionalPermissionPlatforms(): PlatformInfo[] {
  return PLATFORMS.filter(
    (platform) => platform.hostPermissionsOptional && !platform.raycastOnly,
  );
}

/** One platform's optional host permissions, empty when it has none. */
export function platformHostPermissions(platformId: string): string[] {
  return PLATFORMS.find((entry) => entry.id === platformId)?.hostPermissions ?? [];
}

/** Whether the scripting API can register content scripts dynamically. */
function supportsDynamicRegistration(browser: FakeBrowserShape): boolean {
  return typeof browser.scripting?.registerContentScripts === 'function';
}

/** The content-script files the dynamic registration injects. */
function contentScriptPaths(browser: FakeBrowserShape): string[] {
  const manifestJs = browser.runtime.getManifest().content_scripts?.at(0)?.js;
  return manifestJs && manifestJs.length > 0 ? [...manifestJs] : ['content-scripts/content.js'];
}

async function registerPlatform(
  browser: FakeBrowserShape,
  platform: PlatformInfo,
): Promise<void> {
  if (!supportsDynamicRegistration(browser)) return;
  await browser.scripting.registerContentScripts([
    {
      id: platformScriptId(platform.id),
      matches: platform.matchPatterns,
      js: contentScriptPaths(browser),
      css: [],
      persistAcrossSessions: true,
    },
  ]);
}

async function unregisterPlatform(browser: FakeBrowserShape, platformId: string): Promise<void> {
  if (!supportsDynamicRegistration(browser)) return;
  try {
    await browser.scripting.unregisterContentScripts({ ids: [platformScriptId(platformId)] });
  } catch {
    // Nothing registered: the revoke path stays best effort.
  }
}

/**
 * M45 T1 — enables one platform's host access: `permissions.request` for
 * exactly that platform's origins (A1), then the dynamic content-script
 * registration. Resolves `false` when the user declines; nothing is
 * persisted by this module (the caller owns the enabled flag).
 */
export async function requestPlatformPermissions(
  browser: FakeBrowserShape,
  platformId: string,
): Promise<boolean> {
  const origins = platformHostPermissions(platformId);
  if (origins.length === 0) return false;
  const granted = await browser.permissions.request({ origins });
  if (!granted) return false;
  const platform = PLATFORMS.find((entry) => entry.id === platformId);
  if (platform) await registerPlatform(browser, platform);
  return true;
}

/**
 * M45 T1/A2 — revokes one platform's host access: permission removed,
 * dynamic content script unregistered (the grant is the source of truth).
 */
export async function revokePlatformPermissions(
  browser: FakeBrowserShape,
  platformId: string,
): Promise<void> {
  const origins = platformHostPermissions(platformId);
  if (origins.length > 0) {
    try {
      await browser.permissions.remove({ origins });
    } catch {
      // The unregister below still runs: a revoke is best effort.
    }
  }
  await unregisterPlatform(browser, platformId);
}

/**
 * Worker-startup / grant-change sync (MV3 restarts lose in-memory state):
 * for every optional-permission platform, granted → registered, not granted
 * → unregistered. Returns the granted origins per platform id.
 */
export async function syncPlatformRegistrations(
  browser: FakeBrowserShape,
): Promise<Map<string, string[]>> {
  const granted = new Map<string, string[]>();
  for (const platform of optionalPermissionPlatforms()) {
    let ok = false;
    try {
      ok = await browser.permissions.contains({ origins: platform.hostPermissions });
    } catch {
      ok = false;
    }
    if (ok) {
      await registerPlatform(browser, platform);
      granted.set(platform.id, [...platform.hostPermissions]);
    } else {
      await unregisterPlatform(browser, platform.id);
    }
  }
  return granted;
}

/**
 * The granted origin set across every optional-permission platform — the
 * webRequest filter rebuilds from this (M45 T2), so network listening
 * follows the grants exactly (A2: a disabled platform stops observing
 * within one round-trip).
 */
export async function grantedPlatformOrigins(browser: FakeBrowserShape): Promise<string[]> {
  const granted = await syncPlatformRegistrations(browser);
  return [...granted.values()].flat();
}
