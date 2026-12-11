import { defineConfig } from '@playwright/test';
export default defineConfig({
  testDir: './tests/browser',
  // The Windows runner is slower and shares sockets with the dev server; a test that passes on a
  // rerun is reported as flaky instead of failing the build. Local runs never retry.
  retries: process.env.CI ? 2 : 0,
  use: { baseURL: 'http://127.0.0.1:1420', viewport: { width: 1280, height: 900 }, launchOptions: process.env.PROJECTPANE_CHROMIUM ? { executablePath: process.env.PROJECTPANE_CHROMIUM } : {} },
  webServer: { command: 'npm run dev', url: 'http://127.0.0.1:1420', reuseExistingServer: !process.env.CI },
});
