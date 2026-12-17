/* global document */
// Site navigation through the real LAN server, against a loopback instance:
//   LIVE_URL=https://127.0.0.1:4417 node scripts/test-site.mjs
// Walks live viewer → docs → a doc → live viewer → map app using the shared
// navigation, and checks the docs pages' headers and refusals.
import assert from 'node:assert/strict';
import { chromium } from '@playwright/test';

const base = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const browser = await chromium.launch();
const context = await browser.newContext({ ignoreHTTPSErrors: true });
const page = await context.newPage();
const failures = [];
page.on('pageerror', (error) => failures.push(error.message));

const nav = page.getByRole('navigation', { name: 'VeriMap pages' });
const current = async () => nav.locator('[aria-current="page"]').textContent();

await page.goto(new URL('/live.html', base).href);
assert.equal(await current(), 'Live viewer');
for (const name of ['Map app', 'Live viewer', 'Phone camera', 'WebXR depth scan', 'Docs'])
  assert.equal(await nav.getByRole('link', { name, exact: true }).count(), 1, name);

await nav.getByRole('link', { name: 'Docs' }).click();
await page.waitForURL(/\/docs\/$/);
assert.equal(await page.title(), 'Docs · VeriMap');
assert.equal(await current(), 'Docs');

await page.getByRole('link', { name: 'Implementation status' }).click();
await page.waitForURL(/\/docs\/status\.md$/);
assert.equal(await page.getByRole('heading', { level: 1 }).textContent(), 'Implementation status');
// Links inside a doc go to other rendered docs.
const internal = await page.locator('main a[href^="/docs/"]').count();
assert.ok(internal > 3, `status.md links to other docs (${internal})`);

await nav.getByRole('link', { name: 'Phone camera' }).click();
await page.waitForURL(/\/camera\.html$/);
assert.equal(await current(), 'Phone camera');

await nav.getByRole('link', { name: 'Map app' }).click();
await page.waitForURL(new URL('/', base).href);
// Either the built app (its panel carries the same navigation) or the
// explanation that it has not been built yet.
await page.waitForFunction(
  () =>
    document.querySelector('.panel .site-nav') !== null ||
    document.querySelector('h1')?.textContent === 'Map app not built',
  undefined,
  { timeout: 30_000 },
);
assert.equal(await current(), 'Map app');
const built = (await page.locator('.panel .site-nav').count()) === 1;

// Headers and refusals.
const request = context.request;
const docs = await request.get(new URL('/docs/status.md', base).href);
assert.equal(docs.status(), 200);
assert.match(docs.headers()['content-security-policy'] ?? '', /script-src 'none'/);
const css = await request.get(new URL('/site-nav.css', base).href);
assert.match(css.headers()['content-type'] ?? '', /^text\/css/);
for (const path of [
  '/docs/../CLAUDE.md',
  '/docs/%2e%2e/CLAUDE.md',
  '/assets/%2e%2e/%2e%2e/CLAUDE.md',
  '/docs/nope.md',
])
  assert.notEqual((await request.get(new URL(path, base).href)).status(), 200, path);
const redirect = await request.get(new URL('/docs', base).href, { maxRedirects: 0 });
assert.equal(redirect.status(), 301);

assert.deepEqual(failures, []);
await browser.close();
console.log(`site navigation passed (map app ${built ? 'built' : 'not built'})`);
