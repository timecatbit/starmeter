import { defineConfig, devices } from '@playwright/test';

// R13-22: ensure Playwright's webServer readiness probe and local Vite requests bypass any terminal HTTP proxy.
const loopback = ['127.0.0.1', 'localhost'];
const currentNoProxy = (process.env.NO_PROXY ?? process.env.no_proxy ?? '').split(',').map((s) => s.trim()).filter(Boolean);
for (const host of loopback) if (!currentNoProxy.includes(host)) currentNoProxy.push(host);
process.env.NO_PROXY = process.env.no_proxy = currentNoProxy.join(',');

// The panel's UI against the Vite dev server with the synthetic fixtures. WebKit is the engine closest to the macOS
// app's WKWebView; install it once with `npx playwright install webkit`. PLAYWRIGHT_BASE_URL points the tests at a dev
// server that is already running instead of starting one.
const given = process.env.PLAYWRIGHT_BASE_URL;
const baseURL = given ?? 'http://127.0.0.1:1431';

export default defineConfig({
  testDir: 'tests',
  timeout: 30_000,
  fullyParallel: true,
  reporter: [['list']],
  projects: [{ name: 'webkit', use: { ...devices['Desktop Safari'], locale: 'zh-CN', baseURL, viewport: { width: 700, height: 1700 }, deviceScaleFactor: 1 } }],
  webServer: given ? undefined : { command: 'npx vite --host 127.0.0.1 --port 1431 --strictPort', url: baseURL, reuseExistingServer: true, timeout: 60_000 },
});
