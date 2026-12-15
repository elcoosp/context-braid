/**
 * M49 T1 (`docs/milestones/M49.md`) — the build-target manifest contracts.
 *
 * One pure builder produces the user-authored manifest for every supported
 * target — `chrome-mv3`, `firefox-mv2` (the fallback) and the new
 * `firefox-mv3` — so `wxt.config.ts` stays a thin wiring shim and the
 * parity table (A1) is generated from this single source of truth instead
 * of being asserted against a build output. The keys that differ per
 * manifest version are exactly the permission keys: MV2 gecko grants the
 * optional AI hosts through `optional_permissions`, while both MV3 flavors
 * use `optional_host_permissions`; the Chromium distribution `key` and the
 * gecko identity block are mutually exclusive.
 *
 * The vendor selectors and hosts themselves stay in the generated registry
 * (`registry.gen.ts`, M35) — nothing in this module is hand-maintained.
 */
import {
  AI_HOST_PERMISSIONS,
  AI_OPTIONAL_HOST_PERMISSIONS,
} from './origins';

/** The core install-time permissions, identical on every target. */
export const CORE_PERMISSIONS = [
  'tabs',
  'nativeMessaging',
  'scripting',
  'alarms',
  'webRequest',
  'downloads',
  'storage',
] as const;

/** A build target: the browser flavor plus the manifest version. */
export interface ManifestTarget {
  /** The browser family (wxt's `-b` value minus the version suffix). */
  browser: string;
  /** The manifest version wxt will emit (`--mv3` / default per browser). */
  manifestVersion: 2 | 3;
}

/** The target-agnostic fields every manifest carries (wxt.config passes them). */
export interface ManifestBase {
  /** The localized display name placeholder. */
  name: string;
  /** The localized description placeholder. */
  description: string;
  /** The extension version (kept in wxt.config.ts for `sync-version`). */
  version: string;
}

/** The user-authored manifest shape (wxt merges it over the generated one). */
export interface TargetManifest {
  name: string;
  description: string;
  version: string;
  key?: string;
  permissions: string[];
  host_permissions: string[];
  optional_permissions?: string[];
  optional_host_permissions?: string[];
  browser_specific_settings?: {
    gecko: {
      id: string;
      strict_min_version: string;
      data_collection_permissions: { required: string[] };
    };
  };
}

/** The gecko identity block shared by both Firefox targets (M47 manifests). */
const GECKO_IDENTITY: {
  id: string;
  strict_min_version: string;
  data_collection_permissions: { required: string[] };
} = {
  id: 'contextbraid@extensions.local',
  strict_min_version: '140.0',
  data_collection_permissions: { required: ['none'] },
};

/**
 * Builds the user-authored manifest for `target` (M49 T1). Throws on an
 * unsupported combination — an undescribed target must fail the build
 * loudly rather than drift (INV-15: honest state).
 */
export function buildManifest(
  target: ManifestTarget,
  base: ManifestBase,
): TargetManifest {
  const common = {
    name: base.name,
    description: base.description,
    version: base.version,
    permissions: [...CORE_PERMISSIONS],
    host_permissions: [...AI_HOST_PERMISSIONS],
  };
  if (target.browser === 'chrome' && target.manifestVersion === 3) {
    return {
      ...common,
      key: CHROMIUM_KEY,
      optional_host_permissions: [...AI_OPTIONAL_HOST_PERMISSIONS],
    };
  }
  if (target.browser === 'firefox' && target.manifestVersion === 2) {
    // The audited MV2 fallback (kept until Mozilla's support window ends).
    return {
      ...common,
      optional_permissions: [...AI_OPTIONAL_HOST_PERMISSIONS],
      browser_specific_settings: { gecko: { ...GECKO_IDENTITY } },
    };
  }
  if (target.browser === 'firefox' && target.manifestVersion === 3) {
    // M49 T1: the event-page target. MV3 gecko takes the same optional-host
    // key as Chromium MV3; the M45 consent UX already requests the hosts at
    // runtime, so a fresh install still ships with none granted (INV-09).
    return {
      ...common,
      optional_host_permissions: [...AI_OPTIONAL_HOST_PERMISSIONS],
      browser_specific_settings: { gecko: { ...GECKO_IDENTITY } },
    };
  }
  if (target.browser === 'safari' && target.manifestVersion === 2) {
    // M48 T1 (`docs/milestones/M48.md`), the portable half of the Xcode
    // target: the converter keeps this manifest inside the app container,
    // so the build output is shared and no Chromium `key` or gecko identity
    // applies. The install-time permissions drop the two APIs Safari's
    // WebKit host does not ship (`webRequest`, `downloads` — T2); the
    // capability profile routes around them instead of forking logic.
    const safariPermissions = CORE_PERMISSIONS.filter(
      (permission) => permission !== 'webRequest' && permission !== 'downloads',
    );
    return {
      ...common,
      permissions: safariPermissions,
      optional_permissions: [...AI_OPTIONAL_HOST_PERMISSIONS],
    };
  }
  throw new Error(
    `unsupported build target: ${target.browser}-mv${String(target.manifestVersion)}`,
  );
}

/**
 * The Chromium Web Store distribution key (kept from the pre-M49 config —
 * a public key, not a secret: it only pins the extension id on Chromium).
 */
const CHROMIUM_KEY =
  'MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAornU7posS3zyYrbNsD+7lH70iQLorIgaBFRUpY96vGJx4VBKwuTYkblHfUM/QS2G6BjiSO+v0rehh6bm4z/fh9j+MleBR2NNZlbcviR0VHTaKkMAWHkI0fh5HaUtyseTz1C92tovOs45eIjyzYB3DFTDv3ina0Rt4z5adysQ+uhdrDYWsqId6g2qzcUIgJz9BphyaGglx4vBy+Jn9mTT0hA5Y7v6Zwq/v3Rusb08rCyEEue9iiYvo39KG/DJKaxjuFLp8abUxwImPocT8T64ezHV5vVQxLxYebsid/3gVmRG3fiEq6imoQ+Ux4tk7H934ElabPhqyOxyNoUWSE1DrQIDAQAB';
