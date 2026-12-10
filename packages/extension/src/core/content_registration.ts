/**
 * M49 T1 (`docs/milestones/M49.md`) — the content-script registration mode
 * per manifest version.
 *
 * MV3 targets register the content script at runtime through
 * `scripting.registerContentScripts`; MV2 declares it in the manifest
 * (MV2 content scripts need no host permission). The switch is the
 * manifest version — never the browser name, which conflated "firefox"
 * with "MV2" before this module existed.
 */

/** The registration modes wxt's `defineContentScript` accepts. */
export type ContentRegistrationMode = 'manifest' | 'runtime';

/**
 * The registration mode for a manifest version: MV3 → `runtime`,
 * MV2 → `manifest`.
 */
export function registrationMode(manifestVersion: 2 | 3): ContentRegistrationMode {
  return manifestVersion === 3 ? 'runtime' : 'manifest';
}
