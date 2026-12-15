/**
 * M49 (`docs/milestones/M49.md`) — Firefox MV3 parity and long-term support.
 *
 * The build-target manifest contracts are the seam the milestone pins; each
 * test quotes the acceptance criterion or task it encodes:
 *
 * > **T1.** Build and test a Firefox MV3 target (event page semantics),
 * > handle `browser.*` promise differences, and keep MV2 only as a fallback
 * > until Mozilla's support window ends.
 *
 * > **A1.** Feature parity table shows no unexplained gaps; E2E passes on
 * > Firefox.
 *
 * The contracts live in one pure builder (`src/core/manifest_targets.ts`)
 * so every target — chrome-mv3, firefox-mv2 (fallback) and the new
 * firefox-mv3 — is pinned here, and the parity table is generated from the
 * same source of truth (INV-15: the table never guesses).
 */
import { describe, expect, it } from 'vitest';
import {
  buildManifest,
  type ManifestTarget,
} from '../../src/core/manifest_targets';
import { registrationMode } from '../../src/core/content_registration';
import { AI_HOST_PERMISSIONS } from '../../src/core/origins';

const BASE = {
  name: '__MSG_extName__',
  description: '__MSG_extDesc__',
  version: '0.2.0',
};

describe('M49 T1 — the firefox-mv3 target emits the MV3 permission keys', () => {
  const firefoxMv3: ManifestTarget = { browser: 'firefox', manifestVersion: 3 };

  it('declares optional AI hosts under optional_host_permissions (MV3 key)', () => {
    const manifest = buildManifest(firefoxMv3, BASE);
    expect(manifest.optional_permissions).toBeUndefined();
    expect(manifest.optional_host_permissions).toBeDefined();
    expect(manifest.optional_host_permissions?.length).toBeGreaterThan(0);
  });

  it('keeps the gecko identity and the no-data-collection declaration', () => {
    const manifest = buildManifest(firefoxMv3, BASE);
    const gecko = manifest.browser_specific_settings?.gecko;
    expect(gecko?.id).toBe('contextbraid@extensions.local');
    expect(gecko?.strict_min_version).toBe('140.0');
    expect(gecko?.data_collection_permissions).toEqual({ required: ['none'] });
  });

  it('carries no Chromium distribution key', () => {
    const manifest = buildManifest(firefoxMv3, BASE);
    expect(manifest.key).toBeUndefined();
  });

  it('keeps the core permissions and the registry-driven host permissions', () => {
    const manifest = buildManifest(firefoxMv3, BASE);
    expect(manifest.permissions).toEqual([
      'tabs',
      'nativeMessaging',
      'scripting',
      'alarms',
      'webRequest',
      'downloads',
      'storage',
    ]);
    // M45 A1: every platform's hosts are optional, so the required list is
    // whatever the registry currently emits (empty today) — the manifest
    // mirrors the registry rather than hard-coding hosts (M35 A1).
    expect(manifest.host_permissions).toEqual([...AI_HOST_PERMISSIONS]);
    expect(manifest.optional_host_permissions?.length).toBeGreaterThan(0);
  });
});

describe('M49 T1 — the firefox-mv2 fallback keeps its audited MV2 shape', () => {
  const firefoxMv2: ManifestTarget = { browser: 'firefox', manifestVersion: 2 };

  it('still uses the MV2 optional_permissions key', () => {
    const manifest = buildManifest(firefoxMv2, BASE);
    expect(manifest.optional_permissions).toBeDefined();
    expect(manifest.optional_host_permissions).toBeUndefined();
  });

  it('still declares the gecko identity and omits the Chromium key', () => {
    const manifest = buildManifest(firefoxMv2, BASE);
    expect(manifest.key).toBeUndefined();
    expect(manifest.browser_specific_settings?.gecko?.id).toBe(
      'contextbraid@extensions.local',
    );
    expect(manifest.browser_specific_settings?.gecko?.strict_min_version).toBe(
      '140.0',
    );
  });
});

describe('M49 T1 — the chrome-mv3 target keeps its audited MV3 shape', () => {
  const chromeMv3: ManifestTarget = { browser: 'chrome', manifestVersion: 3 };

  it('keeps the distribution key and the MV3 optional host key', () => {
    const manifest = buildManifest(chromeMv3, BASE);
    expect(manifest.key).toBeDefined();
    expect(manifest.optional_host_permissions).toBeDefined();
    expect(manifest.optional_permissions).toBeUndefined();
    expect(manifest.browser_specific_settings).toBeUndefined();
  });
});

describe('M49 T1 — an unknown target is a build error, not a silent guess', () => {
  it('rejects a target the parity table cannot describe', () => {
    // INV-15: honest state — an unsupported combination must fail the
    // build loudly instead of drifting into an undescribed target.
    // (M48 (`docs/milestones/M48.md`) described `safari`-mv2; the MV3
    // Safari combination stays undescribed — the converter ships MV2.)
    expect(() =>
      buildManifest(
        { browser: 'safari', manifestVersion: 3 },
        BASE,
      ),
    ).toThrow(/unsupported build target/i);
  });
});

describe('M49 T1 — content-script registration follows the manifest version', () => {
  // entrypoints/content/index.ts keyed registration on the browser name,
  // which conflated "firefox" with "MV2". The manifest version is the real
  // switch: MV3 registers content scripts at runtime, MV2 declares them in
  // the manifest.
  it('registers at runtime on every MV3 target', () => {
    expect(registrationMode(3)).toBe('runtime');
  });

  it('declares content scripts in the manifest on every MV2 target', () => {
    expect(registrationMode(2)).toBe('manifest');
  });
});
