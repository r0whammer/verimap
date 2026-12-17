// Service worker entry, built to dist/sw.js. The build replaces the
// placeholder below with the JSON precache manifest of the complete bundle,
// so every new bundle changes these bytes and the browser sees an update.
import { parseManifest } from './bundle.ts';
import { browserDeps, installServiceWorker, type WorkerScopeLike } from './serviceWorker.ts';

declare const self: WorkerScopeLike;

const MANIFEST = '__VERIMAP_PRECACHE_MANIFEST__';

installServiceWorker(self, parseManifest(MANIFEST), browserDeps());
