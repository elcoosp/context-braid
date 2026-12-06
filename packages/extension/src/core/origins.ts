/**
 * The extension's AI-origin match patterns and host permissions. Since M35
 * (`docs/milestones/M35.md`) these are generated from the single platform
 * registry (`registry/platforms.yaml`) — this module only re-exports the
 * registry constants so the WXT manifest and the entrypoints keep one
 * import site. Never edit the tables by hand: run
 * `cargo run -p xtask -- registry` (M35 A1) and
 * `registry --check` gates drift in CI.
 */
export { AI_HOST_PERMISSIONS, AI_MATCH_PATTERNS } from './registry.gen';

/**
 * Optional host permissions (M44 T1): the per-ccTLD Google AI Mode
 * surfaces, requested only through the options-page consent toggle — the
 * install-time manifest keeps the required list untouched.
 */
export { AI_OPTIONAL_HOST_PERMISSIONS } from './registry.gen';
