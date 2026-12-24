// Copies the parts of Cesium that the live page loads into public/cesium/:
// Cesium.js and the data files it asks for. scripts/live-server.mjs serves
// them from there, so nothing is ever loaded from a CDN. The copy is a build
// artefact (gitignored).
import { cp, rm } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';

const require = createRequire(import.meta.url);
const source = join(dirname(require.resolve('cesium/package.json')), 'Build', 'Cesium');
const target = new URL('../public/cesium/', import.meta.url).pathname;

await rm(target, { recursive: true, force: true });
for (const path of ['Cesium.js', 'Assets']) {
  await cp(join(source, path), join(target, path), { recursive: true });
}
