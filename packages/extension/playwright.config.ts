import { defineConfig, devices } from '@playwright/test';

// M49 T3 (`docs/milestones/M49.md`): the e2e matrix gains the Firefox
// engine. `chromium-extension` loads the real chrome-mv3 build; the new
// headless mode (`channel: 'chromium'`, Playwright >= 1.41) is what loads
// MV3 extensions without a headed browser — the old headless shell cannot.
// Headless is the CI default (M26 A3: "runs headless in < 6 min on macOS
// CI"); set `BRAID_E2E_HEADED=1` for a headed run when debugging locally.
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
      use: {
        ...devices['Desktop Chrome'],
        channel: 'chromium',
        headless: process.env.BRAID_E2E_HEADLESS === '1',
      },
    },
    {
      name: 'firefox-engine',
      use: { ...devices['Desktop Firefox'], headless: true },
    },
  ],
});
