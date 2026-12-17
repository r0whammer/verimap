// Unit checks for the LAN server's site pages: the Markdown renderer
// (escaping, link safety, structure) and site path rules. Run by `pnpm test`.
import assert from 'node:assert/strict';
import { inline, render, slug } from '../../scripts/markdown.mjs';
import {
  PAGES,
  appFile,
  docLink,
  docPage,
  docPath,
  docsIndex,
  nav,
  typeOf,
} from '../../scripts/site.mjs';

// Escaping: source text never becomes markup.
assert.equal(
  inline('<script>alert(1)</script> & "q"'),
  '&lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;q&quot;',
);
assert.equal(
  inline('`<b>` **bold** *it* _em_'),
  '<code>&lt;b&gt;</code> <strong>bold</strong> <em>it</em> <em>em</em>',
);
assert.equal(inline('snake_case_name stays'), 'snake_case_name stays');
// Links: only relative, anchor and http(s) targets survive.
assert.equal(inline('[a](x.md)'), '<a href="x.md">a</a>');
assert.equal(inline('[a](javascript:alert(1))'), 'a)');
assert.equal(inline('[a](data:text/html,hi)'), 'a');
assert.equal(inline('[a](https://e.org/?q="x")'), '<a href="https://e.org/?q=&quot;x&quot;">a</a>');
assert.equal(
  inline('[a](x.md)', () => null),
  'a',
  'a link the mapper refuses keeps only its text',
);
// Images never load: they become their alt text (badges inside links too).
assert.equal(inline('![cov](https://img.shields.io/x)'), 'cov');
assert.equal(
  inline('[![cov](https://img/x)](docs/coverage.md)'),
  '<a href="docs/coverage.md">cov</a>',
);
assert.equal(slug('Depth frames → map (C1)'), 'depth-frames--map-c1');

const html = render(
  [
    '# Title <x>',
    '',
    'Para one',
    'continues.',
    '',
    '- a',
    '  - nested',
    '- b',
    '',
    '1. first',
    '2. second',
    '',
    '| h1 | h2 |',
    '| --- | :-: |',
    '| `c` | d |',
    '',
    '```sh',
    'echo "<hi>"',
    '```',
    '',
    '> quoted',
    '',
    '---',
  ].join('\n'),
);
assert.match(html, /<h1 id="title-x">Title &lt;x&gt;<\/h1>/);
assert.match(html, /<p>Para one continues\.<\/p>/);
assert.match(html, /<ul><li>a<ul><li>nested<\/li><\/ul><\/li><li>b<\/li><\/ul>/);
assert.match(html, /<ol><li>first<\/li><li>second<\/li><\/ol>/);
assert.match(html, /<th>h1<\/th><th>h2<\/th>.*<td><code>c<\/code><\/td><td>d<\/td>/s);
assert.match(html, /<pre><code>echo &quot;&lt;hi&gt;&quot;<\/code><\/pre>/);
assert.match(html, /<blockquote><p>quoted<\/p><\/blockquote>/);
assert.match(html, /<hr \/>/);
assert.doesNotMatch(html, /<hi>|<x>/);

// Links between docs stay on the server; other repository paths go to GitHub.
assert.equal(
  docLink('docs/status.md', 'live-ingest.md#depth-frames'),
  '/docs/live-ingest.md#depth-frames',
);
assert.equal(docLink('docs/adr/0004-live-video-depth.md', '../status.md'), '/docs/status.md');
assert.equal(docLink('docs/status.md', '../README.md'), '/docs/README.md');
assert.equal(docLink('README.md', 'docs/'), '/docs/');
assert.equal(
  docLink('docs/status.md', '../crates/verimap-sim/src/lib.rs'),
  'https://github.com/r0whammer/verimap/blob/main/crates/verimap-sim/src/lib.rs',
);
assert.equal(docLink('docs/status.md', '../../etc/passwd'), null);
assert.equal(docLink('docs/status.md', '#top'), '#top');
assert.equal(docLink('docs/status.md', 'https://e.org'), 'https://e.org');

// Only plain doc paths and app files resolve; dot segments never do.
assert.equal(docPath('docs/status.md'), 'docs/status.md');
assert.equal(docPath('docs/adr/0004-live-video-depth.md'), 'docs/adr/0004-live-video-depth.md');
assert.equal(docPath('docs/README.md'), 'README.md');
for (const bad of [
  'docs/../CLAUDE.md',
  'docs/%2e%2e/x.md',
  'docs/a.md.bak',
  'docs/.x.md',
  'CLAUDE.md',
])
  assert.equal(docPath(bad), null, bad);
assert.equal(appFile(''), 'index.html');
assert.equal(appFile('assets/index-abc.js'), 'assets/index-abc.js');
assert.equal(appFile('cesium/Workers/x.js'), 'cesium/Workers/x.js');
for (const bad of [
  'assets/../../CLAUDE.md',
  'cesium/./x',
  'assets/%2e%2e/x',
  'src/main.tsx',
  '.env',
  'assets/',
])
  assert.equal(appFile(bad), null, bad);
assert.equal(typeOf('a.css'), 'text/css; charset=utf-8');
assert.equal(typeOf('a.unknown'), 'application/octet-stream');

// Every page carries the same navigation, current page marked once.
const bar = nav('/docs/');
for (const [href] of PAGES) assert.ok(bar.includes(`href="${href}"`), href);
assert.equal(bar.match(/aria-current/g)?.length, 1);
assert.match(docsIndex(), /href="\/docs\/status\.md"/);
assert.match(docsIndex(), /href="\/docs\/README\.md"/);
assert.match(
  docPage('docs/status.md') ?? '',
  /<h1 id="implementation-status">Implementation status<\/h1>/,
);
assert.equal(docPage('docs/does-not-exist.md'), null);

console.log('site unit checks passed');
