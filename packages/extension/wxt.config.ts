import { defineConfig } from 'wxt';
import { buildManifest } from './src/core/manifest_targets';

export default defineConfig({
  // M49 T1 (`docs/milestones/M49.md`): the per-target manifest contracts —
  // permission keys, gecko identity, Chromium key — live in the pure
  // builder (`src/core/manifest_targets.ts`), pinned by
  // tests/unit/m49_manifest_targets.test.ts and rendered into the parity
  // table by scripts/firefox-parity.mts. This shim only carries the
  // target-agnostic fields.
  manifest: ({ browser, manifestVersion }) => ({
    ...buildManifest(
      // wxt passes the effective manifest version (2 for `-b firefox`,
      // 3 for `-b firefox --mv3`, 3 for `-b chrome`).
      { browser, manifestVersion },
      {
        name: '__MSG_extName__',
        description: '__MSG_extDesc__',
        version: '0.95.0-beta.1',
      },
    ),
    default_locale: 'en',
    icons: {
      16: 'icon/16.png',
      32: 'icon/32.png',
      48: 'icon/48.png',
      128: 'icon/128.png',
    },
  }),
});
