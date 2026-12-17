/// <reference types="vitest/config" />
import react from '@vitejs/plugin-react';
import { readFileSync } from 'node:fs';
import { isIPv4 } from 'node:net';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { defineConfig, type Plugin } from 'vite';

/** `web.unit` from scripts/coverage-scope.json, relative to web/. */
function unitTestedModules(): string[] {
  const url = new URL('../scripts/coverage-scope.json', import.meta.url);
  const scope = JSON.parse(readFileSync(url, 'utf8')) as { web: { unit: string[] } };
  return scope.web.unit.map((path) => {
    if (!path.startsWith('web/')) throw new Error(`coverage scope: ${path} is outside web/`);
    return path.slice('web/'.length);
  });
}

// Set by the justfile from git; identifies the UI bundle in the handshake.
const uiBuild = process.env['VERIMAP_BUILD_ID'] ?? 'dev';

// Use an explicit interface and the built site only. Keep the key outside
// the project tree so neither the dev server nor the build can serve it.
function lanPreview() {
  const host = process.env['VERIMAP_LAN_IP'] ?? '';
  if (!isIPv4(host) || !/^(10\.|172\.(1[6-9]|2\d|3[01])\.|192\.168\.|127\.0\.0\.1$)/.test(host)) {
    throw new Error('Set VERIMAP_LAN_IP to one private IPv4 address. See docs/demo-lan.md.');
  }
  // Unset and empty both select the defaults.
  const certDir = process.env['VERIMAP_CERT_DIR'] ?? '';
  const dir = certDir === '' ? join(homedir(), '.config', 'verimap') : certDir;
  const portText = process.env['VERIMAP_LAN_PORT'] ?? '';
  const port = portText === '' ? 4173 : Number(portText);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error('VERIMAP_LAN_PORT must be a port number. See docs/demo-lan.md.');
  }
  const authority = `${host}:${port}`;
  const guard: Plugin = {
    name: 'verimap-lan-origin',
    configurePreviewServer(server) {
      server.middlewares.use((req, res, next) => {
        const { host, origin, ':authority': http2Host } = req.headers;
        if (
          (http2Host ?? host) !== authority ||
          (host !== undefined && host !== authority) ||
          (origin !== undefined && origin !== `https://${authority}`)
        ) {
          res.writeHead(403).end();
          return;
        }
        next();
      });
    },
  };
  return {
    guard,
    preview: {
      host,
      port,
      strictPort: true,
      cors: false,
      https: {
        cert: readFileSync(join(dir, 'lan.pem')),
        key: readFileSync(join(dir, 'lan-key.pem')),
      },
    },
  };
}

const lan = process.env['VERIMAP_LAN_PREVIEW'] === '1' ? lanPreview() : undefined;

// Production pages may load only what they ship: no CDN, telemetry, map
// service, or other origin. 'wasm-unsafe-eval' permits compiling the core's
// WebAssembly; data:/blob: cover locally generated imagery and Cesium's
// workers. Not applied to the dev server, whose HMR client injects inline
// scripts.
const contentSecurityPolicy = [
  "default-src 'self'",
  "script-src 'self' 'wasm-unsafe-eval'",
  "worker-src 'self' blob:",
  "connect-src 'self' data: blob:",
  "img-src 'self' data: blob:",
  "style-src 'self' 'unsafe-inline'",
  "font-src 'self' data:",
  "object-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
].join('; ');

function contentSecurityPolicyMeta(): Plugin {
  return {
    name: 'verimap-csp',
    apply: 'build',
    transformIndexHtml: () => [
      {
        tag: 'meta',
        attrs: { 'http-equiv': 'Content-Security-Policy', content: contentSecurityPolicy },
        injectTo: 'head-prepend',
      },
    ],
  };
}

export default defineConfig({
  plugins: [react(), contentSecurityPolicyMeta(), lan?.guard],
  define: {
    __VERIMAP_UI_BUILD__: JSON.stringify(uiBuild),
  },
  // Loopback only by default; LAN exposure is an explicit, documented step.
  server: { host: '127.0.0.1', port: 5173, strictPort: true },
  preview: lan?.preview ?? { host: '127.0.0.1', port: 4173, strictPort: true },
  worker: { format: 'es' },
  build: {
    target: 'es2022',
    sourcemap: true,
    // Cesium is one large chunk by design; it is cached with the app shell.
    chunkSizeWarningLimit: 8000,
  },
  test: {
    include: ['src/**/*.test.ts'],
    environment: 'node',
    coverage: {
      provider: 'v8',
      reporter: ['text', 'text-summary', 'lcovonly'],
      reportsDirectory: '../target/coverage/web',
      // The pure web modules: UI logic that unit tests can run without a map.
      // scripts/coverage-scope.json lists them, and gives a reason for each
      // excluded module (presentation components exercised by Playwright).
      include: unitTestedModules(),
      thresholds: {
        lines: 100,
        branches: 100,
        functions: 100,
        statements: 100,
      },
    },
  },
});
