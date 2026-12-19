# Offline demo

Run `just build`, then `cd web && pnpm run preview` inside the Nix shell.
Open the loopback URL while online. For another device, follow the
[trusted HTTPS instructions](demo-lan.md). Plain HTTP on a LAN address
does not provide a secure context. Development and benchmark builds skip
registration.

Wait for **Offline** in the details panel to report that the files are
cached. Reopen the same URL in the same browser profile, even without
a network. Installation from the browser menu is optional. Keep a session
export before clearing site data. Storage pressure or browser settings can
remove both the local cache and the IndexedDB journal.

## Updates

Serve the production directory at the origin root. The build embeds a
file list, sizes and SHA-256 digests in the service worker. The cache ID
covers the worker script, UI build, generated protocol version and file
digests. The UI, the core worker, the WASM core with the synthetic
demo, icons and Cesium runtime files install together. The map adapter
and Cesium are a separate, lazily imported chunk under `assets/`, so the
manifest lists and digest-checks them like the shell; the build fails if
Cesium is imported statically by the shell again. Standalone capture
and live pages, source maps and arbitrary external imagery are outside
the offline demo.

The browser checks for a changed worker on subsequent visits. Every
download and reused file must match its digest. A failed installation
leaves the previous version available. When **Update ready** appears,
finish your work, close other app tabs and choose **Reload**. You can
also continue until all tabs close, when the browser can activate the
waiting bundle. No running page reloads automatically.

## Tests

`web/e2e/offline.spec.ts` runs in desktop Chromium. It serves the build
from its own loopback server, so it can stand in for a newer `sw.js` and
cut a download short. The interrupted-update test waits until the new
worker has cached one new file. It then cuts the other file and checks
that the partial cache is deleted, never becomes `waiting`, and that the
old bundle still starts offline. The test attaches a
`service-worker-lifecycle` log to the Playwright report. That log comes
from the DevTools protocol and covers worker status changes, cache-list
changes, and the cache names the browser and the page each saw. Its
purpose is to find the cause of a rare CI failure (#93).

## Journal

The worker reopens the saved journal on startup. IndexedDB version 1
creates the initial store. There is no older schema or migration yet.
Unsupported session metadata stops recovery and leaves the journal intact.
The worker protocol and the journal format are separate versions.
