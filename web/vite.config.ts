/// <reference types="vitest/config" />
import react from '@vitejs/plugin-react';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { readdir, readFile, writeFile } from 'node:fs/promises';
import { isIPv4 } from 'node:net';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { defineConfig, type Plugin, type ProxyOptions, type Rolldown } from 'vite';
import { PROTOCOL_VERSION } from './src/generated/protocol.ts';
import { parseManifest } from './src/offline/bundle.ts';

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

// Paths under dist/ that form the offline bundle: the app shell, its hashed
// assets (UI, core worker, WASM, CSS), the manifest and icons, and the Cesium
// runtime files the app loads at run time. Not Cesium.js (the standalone
// build for the LAN viewer pages), source maps, or the standalone
// live/camera/pixel tools, which are separate pages.
const PRECACHE = [
  /^index\.html$/,
  /^manifest\.webmanifest$/,
  /^icons\/[^/]+\.png$/,
  /^assets\/[^/]+$/,
  /^cesium\/(?:Assets|ThirdParty|Widgets|Workers)\/.+$/,
];
const SW_PLACEHOLDER = /(["'`])__VERIMAP_PRECACHE_MANIFEST__\1/g;

async function listFiles(dir: string, prefix = ''): Promise<string[]> {
  const entries = await readdir(join(dir, prefix), { withFileTypes: true });
  const nested = await Promise.all(
    entries.map((entry) => {
      const path = prefix ? `${prefix}/${entry.name}` : entry.name;
      return entry.isDirectory() ? listFiles(dir, path) : Promise.resolve([path]);
    }),
  );
  return nested.flat();
}

// Builds src/offline/sw.ts to dist/sw.js as a self-contained script, then
// hashes the finished dist/ and embeds the precache manifest in it.
function offlineBundle(): Plugin {
  let outDir = '';
  return {
    name: 'verimap-offline-bundle',
    apply: (_, env) => env.command === 'build' && env.mode !== 'bench',
    config: () => ({
      define: { __VERIMAP_SW__: JSON.stringify(true) },
      build: {
        rolldownOptions: {
          input: { index: 'index.html', sw: 'src/offline/sw.ts' },
          output: {
            entryFileNames: (chunk) => (chunk.name === 'sw' ? 'sw.js' : 'assets/[name]-[hash].js'),
          },
        },
      },
    }),
    configResolved(config) {
      outDir = resolve(config.root, config.build.outDir);
    },
    generateBundle(_, bundle) {
      const sw = bundle['sw.js'];
      if (sw?.type !== 'chunk' || sw.imports.length > 0 || sw.dynamicImports.length > 0) {
        this.error('sw.js must be one chunk without imports (share no runtime code with the app)');
      }
      delete bundle['sw.js.map'];
      sw.map = null;
      sw.code = sw.code.replace(/\n\/\/# sourceMappingURL=.*$/, '');
    },
    writeBundle: {
      sequential: true,
      order: 'post',
      async handler() {
        const paths = (await listFiles(outDir))
          .filter((path) => !path.endsWith('.map') && PRECACHE.some((re) => re.test(path)))
          .sort();
        const files = await Promise.all(
          paths.map(async (path) => {
            const bytes = await readFile(join(outDir, path));
            return {
              path,
              sha256: createHash('sha256').update(bytes).digest('hex'),
              bytes: bytes.length,
            };
          }),
        );
        const swPath = join(outDir, 'sw.js');
        const code = await readFile(swPath, 'utf8');
        const id = createHash('sha256')
          .update(code)
          .update(JSON.stringify([uiBuild, PROTOCOL_VERSION]));
        for (const file of files) id.update(`${file.path}\0${file.sha256}\n`);
        const manifest = JSON.stringify({
          version: 1,
          bundle: id.digest('hex').slice(0, 32),
          uiBuild,
          protocol: PROTOCOL_VERSION,
          files,
        });
        parseManifest(manifest);
        const found = code.match(SW_PLACEHOLDER)?.length ?? 0;
        if (found !== 1) throw new Error(`offline bundle: ${found} manifest placeholders in sw.js`);
        const literal = JSON.stringify(manifest);
        await writeFile(
          swPath,
          code.replace(SW_PLACEHOLDER, () => literal),
        );
      },
    },
  };
}

// Cesium is most of the code. map/MapView.tsx imports the map adapter
// dynamically, so the app shell renders before Cesium has been evaluated.
// This plugin preloads that chunk from index.html, so the map still starts
// downloading with the shell, and fails the build if Cesium reaches the
// shell's static imports again (docs/benchmarks/README.md, issue #23).
const MAP_MODULE = /[\\/]src[\\/]map[\\/]CesiumMap\.ts$/;
const CESIUM_MODULE = /[\\/]node_modules[\\/](?:@cesium|cesium)[\\/]/;

function lazyMap(): Plugin {
  let base = '/';
  return {
    name: 'verimap-lazy-map',
    apply: 'build',
    configResolved(config) {
      base = config.base;
    },
    transformIndexHtml: {
      order: 'post',
      handler(_, ctx) {
        const { bundle, chunk: entry } = ctx;
        if (!bundle || !entry) return;
        const chunks = new Map<string, Rolldown.OutputChunk>();
        for (const output of Object.values(bundle)) {
          if (output.type === 'chunk') chunks.set(output.fileName, output);
        }
        // A chunk and every chunk it imports statically.
        const closure = (start: Rolldown.OutputChunk) => {
          const seen = new Set<string>();
          const visit = (chunk: Rolldown.OutputChunk) => {
            if (seen.has(chunk.fileName)) return;
            seen.add(chunk.fileName);
            for (const name of chunk.imports) {
              const next = chunks.get(name);
              if (next) visit(next);
            }
          };
          visit(start);
          return seen;
        };
        const shell = closure(entry);
        for (const name of shell) {
          if (chunks.get(name)?.moduleIds.some((id) => CESIUM_MODULE.test(id))) {
            throw new Error(`lazy map: Cesium is in the app shell chunk ${name}`);
          }
        }
        const map = [...chunks.values()].find(
          (chunk) =>
            chunk.isDynamicEntry &&
            chunk.facadeModuleId !== null &&
            MAP_MODULE.test(chunk.facadeModuleId),
        );
        if (!map) throw new Error('lazy map: no dynamically imported map adapter chunk');
        return [...closure(map)]
          .filter((name) => !shell.has(name))
          .map((name) => ({
            tag: 'link',
            attrs: { rel: 'modulepreload', crossorigin: true, href: `${base}${name}` },
            injectTo: 'head' as const,
          }));
      },
    },
  };
}

const lan = process.env['VERIMAP_LAN_PREVIEW'] === '1' ? lanPreview() : undefined;

// The gateway must be same-origin (docs/gateway.md). With VERIMAP_GATEWAY_URL
// set, the dev and preview servers forward /v1 (HTTP and WebSocket) to it.
// The browser's Origin header is passed on unchanged, so the gateway still
// checks this page's origin against its --allow-origin list.
function gatewayProxy(): Record<string, ProxyOptions> {
  const target = process.env['VERIMAP_GATEWAY_URL'] ?? '';
  if (target === '') return {};
  if (!/^https?:\/\/[^/]+$/.test(target)) {
    throw new Error('VERIMAP_GATEWAY_URL must look like http://127.0.0.1:8740 (docs/gateway.md).');
  }
  return { '/v1': { target, ws: true, changeOrigin: false } };
}
const proxy = gatewayProxy();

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
  plugins: [react(), contentSecurityPolicyMeta(), lazyMap(), offlineBundle(), lan?.guard],
  define: {
    __VERIMAP_UI_BUILD__: JSON.stringify(uiBuild),
    // offlineBundle() turns this on for production builds.
    __VERIMAP_SW__: JSON.stringify(false),
  },
  // Loopback only by default; LAN exposure is an explicit, documented step.
  server: { host: '127.0.0.1', port: 5173, strictPort: true, proxy },
  preview: { ...(lan?.preview ?? { host: '127.0.0.1', port: 4173, strictPort: true }), proxy },
  worker: { format: 'es' },
  build: {
    target: 'es2022',
    sourcemap: true,
    // Cesium is one large chunk by design; the offline bundle caches it with
    // the app shell.
    chunkSizeWarningLimit: 8000,
    rolldownOptions: {
      output: {
        // Third-party code in chunks of its own, so an app-only change
        // keeps their file names and an offline update can reuse them. Only
        // the map adapter imports Cesium and its dependencies; lazyMap()
        // checks that the shell does not.
        codeSplitting: {
          groups: [
            {
              name: 'react',
              test: /[\\/]node_modules[\\/](?:react|react-dom|scheduler)[\\/]/,
              priority: 2,
            },
            { name: 'cesium', test: /[\\/]node_modules[\\/]/, priority: 1 },
          ],
        },
      },
    },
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
