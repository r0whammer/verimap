import { defineConfig, devices } from '@playwright/test';

// Browsers come from Nix (PLAYWRIGHT_BROWSERS_PATH); @playwright/test must
// match its version exactly (just toolchain-check). Runs against the
// production build served by `vite preview` on loopback. VERIMAP_E2E_PORT
// picks another loopback port when 4173 is already in use.
const port = Number(process.env['VERIMAP_E2E_PORT'] ?? 4173);
// e2e/gateway.spec.ts starts a gateway on `gateway` and opens the app from a
// second preview server on `preview`, which forwards /v1 to it so the page
// and gateway share an origin. Each engine has its own pair (the next six
// ports), so parallel workers never share a gateway. Copies of that test
// in one project (--repeat-each) share it: run those with --workers=1.
function gatewayPorts(slot: number) {
  return { preview: port + 1 + 2 * slot, gateway: port + 2 + 2 * slot };
}
const gateways = {
  'desktop-chromium': gatewayPorts(0),
  'desktop-firefox': gatewayPorts(1),
  'desktop-webkit': gatewayPorts(2),
};
const preview = (at: number) => `pnpm exec vite preview --host 127.0.0.1 --port ${at} --strictPort`;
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
    {
      name: 'desktop-chromium',
      use: { ...devices['Desktop Chrome'], ...chromium },
      metadata: { gateway: gateways['desktop-chromium'] },
    },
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
      metadata: { gateway: gateways['desktop-firefox'] },
    },
    {
      name: 'desktop-webkit',
      use: { ...devices['Desktop Safari'] },
      metadata: { gateway: gateways['desktop-webkit'] },
    },
  ],
  webServer: [
    { command: preview(port), url: `http://127.0.0.1:${port}` },
    ...Object.values(gateways).map((at) => ({
      command: preview(at.preview),
      url: `http://127.0.0.1:${at.preview}`,
      env: { VERIMAP_GATEWAY_URL: `http://127.0.0.1:${at.gateway}` },
    })),
  ].map((server) => ({ ...server, reuseExistingServer: !process.env['CI'], timeout: 30_000 })),
});
