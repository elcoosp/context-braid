/**
 * M44 — Locale-agnostic Google AI Mode coverage
 * (`docs/milestones/M44.md`): the optional-permission consent seam for the
 * Google search ccTLD variants.
 *
 * Milestone criteria pinned here (quote for plan-fidelity):
 * - **M44 T1** — "Generate an enumerated list of Google search ccTLD host
 *   patterns from the registry; request them as optional permissions …
 *   with a single 'Enable Google AI Mode in my country' prompt."
 * - **M44 T2** — "Detect Google AI Mode by `udm=50`/path markers rather
 *   than domain alone; keep `/async/` stream detection per ccTLD."
 * - **M44 A2** — "No permission is requested for non-AI Google pages."
 *   Every optional origin is scoped to the AI surfaces (`/search*`,
 *   `/ai*`, `/async/*`), never the whole ccTLD.
 *
 * The platform identities, hosts and AI Mode rules come from the generated
 * registry (`registry.gen.ts`) — this module owns no host literals (M35 A3).
 * Everything takes the `browser` handle as a parameter so the unit tests
 * drive the flow over the testkit fake.
 */
import { PLATFORMS, type PlatformInfo } from './registry.gen';
import type { AdapterManifest, AdapterUrlRule } from '@context-braid/adapters';

/** `storage.local` flag mirroring the granted optional permission. */
export const STORAGE_KEY = 'googleAiModeEnabled';

/** `storage.session` flag: the single prompt per worker session (T1). */
const PROMPTED_KEY = 'googleAiModePrompted';

/** The dynamic content-script registration id (T1: ccTLD injection). */
export const GOOGLE_AI_MODE_SCRIPT_ID = 'google-ai-mode-cctlds';

/** Fallback content-script path when the manifest exposes none. */
const DEFAULT_CONTENT_SCRIPT = 'content-scripts/content.js';

/** The AI Mode platforms (google + the dedicated ccTLD entries). */
export function aiModePlatforms(): PlatformInfo[] {
  return PLATFORMS.filter((platform) => platform.aiMode && !platform.raycastOnly);
}

/** The `google` platform entry (the multi-ccTLD enumeration, M44 T3). */
export function googlePlatform(): PlatformInfo | undefined {
  return PLATFORMS.find((platform) => platform.id === 'google');
}

/** The optional permission origins (M44 T1): the generated per-ccTLD list.
 * Scoped to the AI Mode platforms only (M44 + INV-09): the Google AI Mode
 * consent surface never requests the other optional-permission platforms
 * (claude, chatgpt, the M42 wave), which the M42 per-platform settings own. */
export function googleAiModeOrigins(): string[] {
  return aiModePlatforms().flatMap((platform) => platform.aiMode?.optionalPermissions ?? []);
}

/** Host semantics mirror the Rust detector (M0 H-044): equal or subdomain. */
function hostMatchesDomain(host: string, domain: string): boolean {
  const normalized = host.toLowerCase();
  return normalized === domain || normalized.endsWith(`.${domain}`);
}

interface AiModePlatformUrl {
  platform: PlatformInfo;
  ai: NonNullable<PlatformInfo['aiMode']>;
}

/** The AI Mode URL parts of one URL-ish string, or null. */
function aiModeMatch(rawUrl: string): AiModePlatformUrl | null {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return null;
  }
  const host = parsed.hostname.toLowerCase();
  const path = parsed.pathname || '/';
  for (const platform of aiModePlatforms()) {
    const ai = platform.aiMode;
    if (!ai) continue;
    const hostMatched = [...platform.hosts, ...ai.additionalHosts].some((domain) =>
      hostMatchesDomain(host, domain),
    );
    if (!hostMatched) continue;
    const aiPath =
      ai.paths.some((prefix) => path.startsWith(prefix)) ||
      (path.startsWith(ai.searchPath) && rawUrl.toLowerCase().includes(ai.deepLinkParam));
    if (!aiPath) return null;
    return { platform, ai };
  }
  return null;
}

/**
 * M44 T2 — the AI Mode page gate: `udm=50` deep link or `/ai` conversation
 * path on a Google AI Mode host. A plain search page is never AI Mode (A2).
 */
export function isGoogleAiModeUrl(rawUrl: string): boolean {
  return aiModeMatch(rawUrl) !== null;
}

/**
 * M44 T2 — the `/async/` stream gate per ccTLD: the same AI Mode hosts,
 * the streaming endpoints the adapter's network signals listen on.
 */
export function isGoogleAiAsyncUrl(rawUrl: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return false;
  }
  if (!parsed.pathname.toLowerCase().startsWith('/async/')) return false;
  const host = parsed.hostname.toLowerCase();
  return aiModePlatforms().some((platform) => {
    const ai = platform.aiMode;
    if (!ai) return false;
    return [...platform.hosts, ...ai.additionalHosts].some((domain) =>
      hostMatchesDomain(host, domain),
    );
  });
}

/** The content-script file the manifest ships (dynamic registration needs it). */
function contentScriptPaths(browser: Pick<FakeBrowserShape, 'runtime'>): string[] {
  const manifestJs = browser.runtime.getManifest().content_scripts?.at(0)?.js;
  return manifestJs && manifestJs.length > 0 ? [...manifestJs] : [DEFAULT_CONTENT_SCRIPT];
}

/** Minimal structural type the module needs from the browser handle. */
export interface FakeBrowserShape {
  runtime: {
    getManifest: () => { content_scripts?: Array<{ js?: string[] }> };
    openOptionsPage: () => Promise<void>;
  };
  permissions: {
    request: (spec: { origins?: string[] }) => Promise<boolean>;
    contains: (spec: { origins?: string[] }) => Promise<boolean>;
    remove: (spec: { origins?: string[] }) => Promise<unknown>;
    onRemoved: {
      addListener: (fn: (permission?: unknown) => void) => void;
    };
  };
  scripting: {
    registerContentScripts: (scripts: Array<{
      id: string;
      matches?: string[];
      js?: string[];
      css: string[];
      persistAcrossSessions?: boolean;
    }>) => Promise<unknown>;
    unregisterContentScripts: (filter: { ids?: string[] }) => Promise<unknown>;
  };
  storage: {
    local: {
      get: (keys: string | string[] | null) => Promise<Record<string, unknown>>;
      set: (items: Record<string, unknown>) => Promise<void>;
      remove: (keys: string | string[]) => Promise<void>;
    };
    session: {
      get: (keys: string | string[] | null) => Promise<Record<string, unknown>>;
      set: (items: Record<string, unknown>) => Promise<void>;
      remove: (keys: string | string[]) => Promise<void>;
    };
  };
}

/**
 * M44 T1 — enables Google AI Mode coverage: one `permissions.request` for
 * exactly the registry-derived origins, then registers the ccTLD content
 * script. Resolves `false` when the user declines.
 */
export async function enableGoogleAiMode(browser: FakeBrowserShape): Promise<boolean> {
  const origins = googleAiModeOrigins();
  const granted = await browser.permissions.request({ origins });
  if (!granted) return false;
  await browser.storage.local.set({ [STORAGE_KEY]: true });
  await browser.scripting.registerContentScripts([
    {
      id: GOOGLE_AI_MODE_SCRIPT_ID,
      matches: origins,
      js: contentScriptPaths(browser),
      css: [],
      persistAcrossSessions: true,
    },
  ]);
  // A permission revoked through the browser UI must unregister everything
  // again (the grant is the source of truth, not the flag).
  browser.permissions.onRemoved.addListener(() => {
    void revokeRegistration(browser);
  });
  return true;
}

/** Disables the coverage: permission removed, script unregistered, flag cleared. */
export async function disableGoogleAiMode(browser: FakeBrowserShape): Promise<void> {
  await browser.permissions.remove({ origins: googleAiModeOrigins() });
  await revokeRegistration(browser);
}

/** Worker-startup sync (MV3 restarts lose in-memory state): granted →
 * register, else unregister. Returns the granted origins ([] when off). */
export async function syncGoogleAiModeRegistration(browser: FakeBrowserShape): Promise<string[]> {
  const origins = googleAiModeOrigins();
  const granted = await browser.permissions.contains({ origins });
  if (granted) {
    await browser.scripting.registerContentScripts([
      {
        id: GOOGLE_AI_MODE_SCRIPT_ID,
        matches: origins,
        js: contentScriptPaths(browser),
        css: [],
        persistAcrossSessions: true,
      },
    ]);
    browser.permissions.onRemoved.addListener(() => {
      void revokeRegistration(browser);
    });
    await browser.storage.local.set({ [STORAGE_KEY]: true });
    return origins;
  }
  await revokeRegistration(browser);
  return [];
}

/** Unregisters the dynamic script and clears the flag (best effort). */
async function revokeRegistration(browser: FakeBrowserShape): Promise<void> {
  try {
    await browser.scripting.unregisterContentScripts({ ids: [GOOGLE_AI_MODE_SCRIPT_ID] });
  } catch {
    // Nothing registered: the revoke path stays best effort.
  }
  try {
    await browser.storage.local.remove(STORAGE_KEY);
  } catch {
    // Storage unavailable: the permission removal already happened.
  }
}

/**
 * M44 T1 — the single-prompt decision: fire only for a not-yet-enabled AI
 * Mode page, once per worker session. The caller supplies the granted
 * state and whether the prompt already ran.
 */
export function shouldPromptGoogleAiMode(
  rawUrl: string,
  granted: boolean,
  promptedThisSession: boolean,
): boolean {
  return !granted && !promptedThisSession && isGoogleAiModeUrl(rawUrl);
}

/** The background's prompt step: one options-page open per session. */
export async function maybePromptGoogleAiMode(browser: FakeBrowserShape): Promise<void> {
  let prompted = false;
  try {
    const stored = await browser.storage.session.get(PROMPTED_KEY);
    prompted = stored[PROMPTED_KEY] === true;
  } catch {
    prompted = false;
  }
  if (prompted) return;
  try {
    await browser.storage.session.set({ [PROMPTED_KEY]: true });
  } catch {
    // Session storage unavailable: still prompt once now.
  }
  try {
    await browser.runtime.openOptionsPage();
  } catch {
    // No options surface in this browser: the toggle stays reachable via
    // the extension details page.
  }
}

/**
 * M44 T2 — expands an adapter's capture surface with the AI Mode ccTLD
 * patterns so the google adapter (signals, health checks, artifacts) stays
 * active on every enabled ccTLD. Pure: the extension wires it between the
 * bundled pack and the signal engine, keeping the registry the single
 * source of the ccTLD list (the adapter JSON keeps only the primary host).
 */
export function expandAdapterAiModeUrls(manifests: AdapterManifest[]): AdapterManifest[] {
  return manifests.map((manifest) => {
    const platforms = PLATFORMS.filter((platform) => platform.adapterId === manifest.id);
    const extra: AdapterUrlRule[] = platforms.flatMap((platform) =>
      (platform.aiMode?.optionalPermissions ?? []).map((match) => ({ match })),
    );
    if (extra.length === 0) return manifest;
    const existing = new Set(manifest.urls.map((rule) => rule.match));
    const additions = extra.filter((rule) => !existing.has(rule.match));
    if (additions.length === 0) return manifest;
    return { ...manifest, urls: [...manifest.urls, ...additions] };
  });
}
