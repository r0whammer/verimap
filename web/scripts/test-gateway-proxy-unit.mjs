// Unit checks for the live server's same-origin gateway proxy
// (scripts/gateway-proxy.mjs): target, route, origin and header rules and the
// WebSocket frame-size guard. Run by `pnpm test`. The end-to-end path over
// TLS is web/e2e/gateway.spec.ts.
import assert from 'node:assert/strict';
import {
  BODY_LIMIT,
  CLIENT_FRAME_LIMIT,
  MAX_STREAMS,
  downstreamHeaders,
  frameGuard,
  gatewayPath,
  gatewayTarget,
  originAllowed,
  upstreamHeaders,
} from '../../scripts/gateway-proxy.mjs';

// Only an explicit loopback IPv4 gateway is a valid target.
assert.deepEqual(gatewayTarget('http://127.0.0.1:8740'), { host: '127.0.0.1', port: 8740 });
assert.deepEqual(gatewayTarget('http://127.0.0.1:65535').port, 65535);
for (const bad of [
  undefined,
  '',
  'http://127.0.0.1',
  'http://127.0.0.1:0',
  'http://127.0.0.1:65536',
  'http://127.0.0.1:08740',
  'http://127.0.0.1:8740/',
  'http://127.0.0.1:8740/v1',
  'https://127.0.0.1:8740',
  'http://localhost:8740',
  'http://192.168.1.2:8740',
  'http://0.0.0.0:8740',
  'http://127.0.0.1.example.org:8740',
  'http://user@127.0.0.1:8740',
]) {
  assert.throws(() => gatewayTarget(bad), /loopback gateway/, String(bad));
}

// Routes: only the documented v1 paths, methods and cursor queries.
assert.deepEqual(gatewayPath('GET', '/v1/health'), { path: '/v1/health' });
assert.deepEqual(gatewayPath('GET', '/v1/snapshot'), { path: '/v1/snapshot' });
assert.deepEqual(gatewayPath('GET', '/v1/checkpoint'), { path: '/v1/checkpoint' });
assert.deepEqual(gatewayPath('GET', '/v1/events?after=12&limit=1000'), {
  path: '/v1/events?after=12&limit=1000',
});
assert.deepEqual(gatewayPath('GET', '/v1/events?after=0'), { path: '/v1/events?after=0' });
assert.deepEqual(gatewayPath('GET', '/v1/events?limit=5'), { path: '/v1/events?limit=5' });
assert.deepEqual(gatewayPath('GET', '/v1/events?'), { path: '/v1/events' });
assert.deepEqual(gatewayPath('POST', '/v1/commands'), { path: '/v1/commands' });
assert.deepEqual(gatewayPath('GET', '/v1/stream?after=18446744073709551615', true), {
  path: '/v1/stream?after=18446744073709551615',
});
assert.deepEqual(gatewayPath('GET', '/v1/stream', true), { path: '/v1/stream' });
for (const url of [
  '/v1',
  '/v1/',
  '/v1/health/',
  '/v1/../docs/',
  '/v1/%2e%2e/health',
  '/v1//health',
  '/V1/health',
  'http://evil.test/v1/health',
  '//evil.test/v1/health',
  '/v1/stream2',
]) {
  assert.deepEqual(gatewayPath('GET', url), { status: 404 }, url);
}
assert.deepEqual(gatewayPath('GET', '/v1/commands'), { status: 405 });
assert.deepEqual(gatewayPath('POST', '/v1/health'), { status: 405 });
assert.deepEqual(gatewayPath('DELETE', '/v1/commands'), { status: 405 });
// The stream is WebSocket-only; nothing else upgrades.
assert.deepEqual(gatewayPath('GET', '/v1/stream'), { status: 405 });
assert.deepEqual(gatewayPath('GET', '/v1/events', true), { status: 405 });
for (const query of [
  'after=x',
  'after=1&after=2',
  'after=5limit=3',
  'limit=3&after=5',
  'after=1&limit=1&x=1',
  'after=-1',
  'after=1%26x',
  'after=123456789012345678901',
  'limit=12345678',
]) {
  assert.deepEqual(gatewayPath('GET', '/v1/events?' + query), { status: 400 }, query);
}
assert.deepEqual(gatewayPath('GET', '/v1/health?x=1'), { status: 400 });
assert.deepEqual(gatewayPath('GET', '/v1/stream?limit=1', true), { status: 400 });

// Origin: absent is fine for reads, required for commands and streams, and
// a foreign one is always refused.
const site = 'https://192.168.1.42:4173';
assert.equal(originAllowed({}, site, false), true);
assert.equal(originAllowed({}, site, true), false);
assert.equal(originAllowed({ origin: site }, site, true), true);
assert.equal(originAllowed({ origin: 'https://evil.test' }, site, false), false);
assert.equal(originAllowed({ origin: 'null' }, site, false), false);
assert.equal(originAllowed({ origin: 'http://192.168.1.42:4173' }, site, true), false);

// Headers: allow-listed in both directions; hop-by-hop ones never pass.
const target = gatewayTarget('http://127.0.0.1:8740');
assert.deepEqual(
  upstreamHeaders(
    {
      host: '192.168.1.42:4173',
      origin: site,
      authorization: 'Bearer t',
      'content-type': 'application/json',
      accept: '*/*',
      cookie: 'a=b',
      connection: 'keep-alive, x-secret',
      'x-secret': '1',
      'x-forwarded-for': '1.2.3.4',
      'transfer-encoding': 'chunked',
      'sec-websocket-extensions': 'permessage-deflate',
    },
    target,
    { 'content-length': '2' },
  ),
  {
    host: '127.0.0.1:8740',
    origin: site,
    authorization: 'Bearer t',
    'content-type': 'application/json',
    accept: '*/*',
    'content-length': '2',
  },
);
assert.deepEqual(
  downstreamHeaders({
    'content-type': 'application/json',
    'retry-after': '1',
    'www-authenticate': 'Bearer',
    'set-cookie': ['a=b'],
    connection: 'close',
    'keep-alive': 'timeout=5',
    'transfer-encoding': 'chunked',
    'access-control-allow-origin': '*',
  }),
  { 'content-type': 'application/json', 'retry-after': '1', 'www-authenticate': 'Bearer' },
);

// Frame guard: payload lengths in every encoding, split across chunks.
const frame = (length, masked = false) => {
  let header;
  if (length < 126) header = [0x81, length];
  else if (length < 65536) header = [0x81, 126, length >> 8, length & 255];
  else {
    header = [0x82, 127, 0, 0, 0, 0];
    for (let shift = 24; shift >= 0; shift -= 8) header.push((length >>> shift) & 255);
  }
  if (masked) header[1] |= 128;
  return Buffer.concat([
    Buffer.from(header),
    Buffer.alloc(masked ? 4 : 0, 7),
    Buffer.alloc(length, 1),
  ]);
};
const feedAll = (limit, bytes, step) => {
  const guard = frameGuard(limit);
  for (let i = 0; i < bytes.length; i += step) {
    if (!guard(bytes.subarray(i, i + step))) return false;
  }
  return true;
};
for (const step of [1, 3, 7, 4096]) {
  assert.equal(feedAll(4096, Buffer.concat([frame(0), frame(125), frame(126, true)]), step), true);
  assert.equal(feedAll(4096, Buffer.concat([frame(4096, true), frame(10)]), step), true);
  assert.equal(feedAll(4096, Buffer.concat([frame(10), frame(4097, true)]), step), false);
  assert.equal(feedAll(65536, frame(65536), step), true);
  assert.equal(feedAll(65535, frame(65536), step), false);
}
// A 64-bit length beyond 2^32 is refused without reading on.
assert.equal(frameGuard(1 << 30)(Buffer.from([0x82, 127, 0, 0, 0, 1, 0, 0, 0, 0])), false);
// A partial header waits for more bytes.
const partial = frameGuard(10);
assert.equal(partial(Buffer.from([0x81])), true);
assert.equal(partial(Buffer.from([126])), true);
assert.equal(partial(Buffer.from([0x01])), true);
assert.equal(partial(Buffer.from([0x00])), false);

// The documented bounds.
assert.equal(BODY_LIMIT, 65536);
assert.equal(CLIENT_FRAME_LIMIT, 4096);
assert.equal(MAX_STREAMS, 32);
console.log('gateway proxy unit checks passed');
