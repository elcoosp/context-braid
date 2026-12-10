import { defineConfig, devices } from '@playwright/test';

// M49 T3 (`docs/milestones/M49.md`): the e2e matrix gains the Firefox
// engine. `chromium-extension` loads the real chrome-mv3 build (headful —
// requis par Chromium pour charger les extensions MV3);
// `firefox-engine` runs headless against the real Firefox engine with the
// built firefox-mv3 content script injected (Playwright cannot load
// extensions in Firefox; the sensing path is what the engine differs on).
export default defineConfig({
  testDir: './tests/e2e',
  timeout: 30_000,
  retries: 0,
  projects: [
    {
      name: 'chromium-extension',
      use: { ...devices['Desktop Chrome'], headless: false },
    },
    {
      name: 'firefox-engine',
      use: { ...devices['Desktop Firefox'], headless: true },
    },
  ],
});
