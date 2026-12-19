import { defineConfig, devices } from '@playwright/test';

// Browsers come from Nix (PLAYWRIGHT_BROWSERS_PATH); @playwright/test must
// match its version exactly (just toolchain-check). Runs against the
// production build served by `vite preview` on loopback. VERIMAP_E2E_PORT
// picks another loopback port when 4173 is already in use.
const port = Number(process.env['VERIMAP_E2E_PORT'] ?? 4173);
// e2e/gateway.spec.ts starts a gateway here; the preview server forwards
// /v1 to it so the page and gateway share an origin. Set before workers
// start, so they inherit it.
process.env['VERIMAP_E2E_GATEWAY_PORT'] ??= String(port + 1);
const gatewayPort = Number(process.env['VERIMAP_E2E_GATEWAY_PORT']);
// The same test file serves the app through scripts/live-server.mjs over TLS
// here, with its gateway proxy on.
process.env['VERIMAP_E2E_LIVE_PORT'] ??= String(port + 2);
const chromium = {
  launchOptions: {
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  },
};

export default defineConfig({
  testDir: 'e2e',
  fullyParallel: true,
  forbidOnly: Boolean(process.env['CI']),
  retries: 0,
  reporter: process.env['CI'] ? [['list'], ['html', { open: 'never' }]] : 'list',
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    trace: 'retain-on-failure',
    // The production build registers an offline service worker; only
    // e2e/offline.spec.ts allows it, so other tests load from the network.
    serviceWorkers: 'block',
  },
  projects: [
    { name: 'desktop-chromium', use: { ...devices['Desktop Chrome'], ...chromium } },
    // Emulation only: it checks layout and touch input wiring, not real
    // mobile browsers or GPUs (see docs/status.md for device checks).
    { name: 'mobile-chromium', use: { ...devices['Pixel 7'], ...chromium } },
    {
      name: 'desktop-firefox',
      use: {
        ...devices['Desktop Firefox'],
        headless: false,
        launchOptions: { firefoxUserPrefs: { 'webgl.force-enabled': true } },
      },
    },
    { name: 'desktop-webkit', use: { ...devices['Desktop Safari'] } },
  ],
  webServer: {
    command: `pnpm exec vite preview --host 127.0.0.1 --port ${port} --strictPort`,
    url: `http://127.0.0.1:${port}`,
    reuseExistingServer: !process.env['CI'],
    timeout: 30_000,
    env: { VERIMAP_GATEWAY_URL: `http://127.0.0.1:${gatewayPort}` },
  },
});
