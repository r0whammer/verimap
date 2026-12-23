// Guided phone test: step rules, uploads, storage and summary.
// Run: node web/scripts/test-phone-test-unit.mjs
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { STEPS, createGyroMean, walkDistance } from '../public/phone-test-steps.mjs';
import { createUploader } from '../public/phone-test-upload.mjs';
import { phoneTestUrl, readPairingCode, readTestFlag } from '../public/live-qr.mjs';
import { LIMITS, createPhoneTests } from '../../scripts/phone-tests.mjs';
import {
  estimateMovement,
  parsePoses,
  parseReport,
  summarize,
} from '../../scripts/phone-test-summary.mjs';

const step = (id) => STEPS.find((item) => item.id === id);

// Links: the test flag never weakens the pairing code check.
{
  const { hash } = new URL(phoneTestUrl('https://192.168.1.2:4173', '123456'));
  const flag = readTestFlag(hash);
  assert.equal(flag.test, true);
  assert.equal(readPairingCode(flag.hash), '123456');
  assert.deepEqual(readTestFlag('#code=123456'), { test: false, hash: '#code=123456' });
  assert.equal(readPairingCode(readTestFlag('#code=12&test=1').hash), null);
  assert.equal(readTestFlag(undefined).test, false);
}

// Steps.
{
  assert.equal(step('connect').check({ status: 'Connecting…' }), undefined);
  assert.equal(step('connect').check({ status: 'Live' }).status, 'pass');
  const sensors = (motion, orientation) => ({
    sensors: { orientation: 'relative', stats: { sent: { motion, orientation } } },
  });
  assert.equal(step('sensors').check({}), undefined);
  assert.equal(step('sensors').check(sensors(49, 20)), undefined);
  assert.equal(step('sensors').check(sensors(50, 20)).detail, 'Relative, no compass');
  assert.match(step('sensors').waiting({ sensors: { motion: 'denied' } }), /Sensors permission/);
  assert.equal(step('landscape').check({ sensors: { screenAngle: 0 } }), undefined);
  assert.equal(step('landscape').check({ sensors: { screenAngle: 270 } }).detail, '270°');
  assert.equal(step('portrait').check({ sensors: { screenAngle: 0 } }).status, 'pass');
  assert.equal(step('still').finish({}).status, 'fail');
  assert.equal(step('still').finish({ gyroRps: 0.15 }).status, 'pass');
  assert.equal(step('still').finish({ gyroRps: 0.16 }).status, 'fail');

  const lock = step('lock');
  const at = (pausedMs, resumedMs, now, rest = {}) =>
    lock.check({ status: 'Live', lock: { pausedMs, resumedMs }, now, ...rest });
  assert.equal(lock.check({ status: 'Live', now: 0 }), undefined);
  assert.equal(at(0, undefined, 9000), undefined);
  assert.equal(at(0, 4999, 9000), undefined, 'too short');
  assert.equal(at(0, 6000, 8999), undefined, 'still settling');
  assert.equal(at(0, 6000, 9000).detail, 'Resumed after 6.0 s');
  assert.equal(at(0, 6000, 9000, { status: 'Reconnecting…' }), undefined);
  assert.equal(at(0, 6000, 9000, { ended: 'Connection lost.' }).status, 'fail');

  const gyro = createGyroMean();
  assert.equal(gyro.mean(), undefined);
  gyro.add('{"kind":"motion","gyro_rps":[0,3,4]}');
  gyro.add('{"kind":"motion","gyro_rps":null}');
  gyro.add('{"kind":"gps"}');
  assert.equal(gyro.mean(), 5);

  assert.equal(walkDistance(' 5,5 '), 5.5);
  for (const bad of ['', '0', '101', 'abc', '-5', 'Infinity'])
    assert.equal(walkDistance(bad), undefined);
}

// Movement estimate: a number only when tracking was unbroken.
const pose = (t, x, extra = {}) =>
  JSON.stringify({
    kind: 'relative_pose',
    t_us: String(t * 1e6),
    tracking: 'tracking',
    reset: false,
    position_m: [x, 0, 9],
    ...extra,
  });
const lost = (t) => pose(t, 0, { tracking: 'lost', position_m: null });
const move = (...lines) => estimateMovement(parsePoses(lines.join('\n')), 10e6, 15e6);
assert.equal(move(pose(1, 50), pose(10, 1), pose(12, 3), pose(15, 5.8)).meters.toFixed(1), '4.8');
assert.match(move(pose(10, 0), lost(12), pose(15, 5)).reason, /lost/);
assert.match(move(pose(10, 0), pose(12, 0, { reset: true }), pose(15, 5)).reason, /restarted/);
assert.match(move(pose(10, 0)).reason, /no desktop position/);
assert.match(move(pose(10, 0), pose(13, 5)).reason, /no desktop position/);
assert.equal(parsePoses('junk\n{"t_us":5}\n[]\n').length, 0);

// Reports.
const report = (over = {}) => ({
  format: 'verimap-phone-test',
  version: 1,
  user_agent: 'Test|Phone',
  complete: true,
  steps: [
    {
      id: 'walk',
      title: 'Walk a measured line',
      status: 'pass',
      detail: 'ok',
      note: '<b>|x\n# y',
      started_us: '10000000',
      ended_us: '15000000',
      distance_m: 5,
    },
  ],
  videos: [{ name: 'video-0.webm', mime: 'video/webm', stopped: '' }],
  ...over,
});
{
  const text = summarize({
    report: parseReport(JSON.stringify(report())),
    poses: parsePoses([pose(10, 0), pose(15, 4.5)].join('\n')),
  });
  assert.match(text, /walked 5 m, estimated 4\.50 m \(-10 %\)/);
  assert.match(text, /Note: b x # y/);
  assert.ok(!text.includes('<b>'));
  const [good] = report().steps;
  for (const over of [
    { version: 2 },
    { complete: 1 },
    { steps: [{ ...good, id: '../x' }] },
    { steps: [{ ...good, status: 'maybe' }] },
    { steps: [{ ...good, started_us: 5 }] },
    { steps: [{ ...good, note: 'x'.repeat(501) }] },
    { steps: Array(33).fill(good) },
  ])
    assert.throws(() => parseReport(JSON.stringify(report(over))), /Invalid phone test/);
}

// Storage over real HTTP.
const root = mkdtempSync(join(tmpdir(), 'phone-tests-'));
let room = { desktop: { token: 'd' }, phone: { token: 'p' } };
const store = createPhoneTests({
  root,
  limits: { ...LIMITS, chunk: 1000, test: 5000 },
  build: () => ({ commit: 'abc', dirty: false }),
  log() {},
});
const server = createServer((req, res) => store.handle(req, res, origin, () => room));
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const origin = 'http://127.0.0.1:' + server.address().port;
const json = { 'Content-Type': 'application/json' };
async function call(path, body, headers = {}) {
  const response = await fetch(origin + '/phone-test/' + path, {
    method: 'POST',
    headers: { Origin: origin, ...headers },
    body,
  });
  return { status: response.status, data: await response.json() };
}
try {
  const start = (key, headers = json) => call('start', JSON.stringify({ key }), headers);
  assert.equal((await start('wrong')).status, 403);
  assert.equal((await start('d')).status, 403, 'the desktop key cannot start a test');
  assert.equal((await start('p', { ...json, Origin: 'https://evil.test' })).status, 403);
  assert.equal((await call('start', '{', json)).status, 400);
  const poses = (key, lines) => call('poses', JSON.stringify({ key, lines }), json);
  assert.equal((await poses('d', [])).status, 409, 'no test yet');
  const { data } = await start('p');
  assert.equal((await start('p')).data.token, data.token, 'one test per pairing');
  assert.equal((await poses('p', [])).status, 410);
  assert.equal((await poses('d', ['a\nb'])).status, 400);
  assert.equal((await poses('d', [pose(10, 0), pose(15, 5)])).status, 200);

  // The call can end; the test token still works, and the room keys do not.
  room = undefined;
  assert.equal((await poses('d', [])).status, 410);
  const mine = { 'X-Phone-Test': data.token };
  const file = (query, body, headers = mine) => call('file?' + query, body, headers);
  assert.equal((await file('name=report.json', '{}', {})).status, 403);
  assert.equal((await file('name=report.json', '{}')).status, 400);
  for (const name of ['../x', 'build.json', 'video-30.webm', 'video-0.exe', ''])
    assert.equal((await file('offset=0&name=' + encodeURIComponent(name), 'x')).status, 400);
  assert.equal((await file('name=video-0.webm&offset=0', 'abc')).data.size, 3);
  const again = await file('name=video-0.webm&offset=0', 'abc');
  assert.deepEqual([again.status, again.data.size], [409, 3]);
  assert.equal((await file('name=video-0.webm&offset=3', 'x'.repeat(1001))).status, 413);
  assert.equal((await call('finish', '', mine)).status, 500, 'no report yet');
  assert.equal((await call('other', '', mine)).status, 404);

  // The uploader against the same store.
  const lostNames = [];
  let drop = true;
  const uploader = createUploader({
    token: data.token,
    wait: async () => {},
    onLost: (name) => lostNames.push(name),
    async fetch(path, options) {
      const response = await fetch(origin + path, {
        ...options,
        headers: { ...options.headers, Origin: origin },
      });
      // The first stored chunk's answer is lost: the retry must not repeat it.
      if (drop && path.includes('video-1')) {
        drop = false;
        throw Error('gone');
      }
      return response;
    },
  });
  for (const part of ['one ', 'two ', 'three'])
    assert.ok(uploader.append('video-1.webm', new Blob([part])));
  uploader.replace('report.json', new Blob([JSON.stringify(report({ complete: false }))]));
  uploader.replace('report.json', new Blob([JSON.stringify(report())]));
  await uploader.settle();
  const dir = join(root, readdirSync(root)[0]);
  assert.equal(readFileSync(join(dir, 'video-1.webm'), 'utf8'), 'one two three');
  assert.equal(JSON.parse(readFileSync(join(dir, 'report.json'), 'utf8')).complete, true);

  // A refused video is reported and abandoned; the rest is still saved.
  assert.ok(uploader.append('video-2.webm', new Blob(['x'.repeat(1001)])));
  uploader.replace('frames.jsonl', new Blob(['{}\n']));
  await uploader.settle();
  assert.deepEqual(lostNames, ['video-2.webm']);
  assert.equal(uploader.append('video-2.webm', new Blob(['x'])), false);
  assert.ok(existsSync(join(dir, 'frames.jsonl')));
  const { summary } = await uploader.finish();
  assert.match(summary, /estimated 5\.00 m \(\+0 %\)/);
  assert.equal(readFileSync(join(dir, 'summary.md'), 'utf8'), summary);
  assert.equal((await file('name=frames.jsonl', 'x'.repeat(5000))).status, 413, 'test limit');

  // An outage keeps the item, and a person can retry.
  let down = true;
  const flaky = createUploader({
    token: 't',
    maxQueuedBytes: 10,
    wait: async () => {},
    fetch: async () => {
      if (down) throw Error('offline');
      return new Response('{}');
    },
  });
  flaky.replace('report.json', new Blob(['12345678']));
  await assert.rejects(flaky.settle(), /Could not reach the desktop/);
  assert.equal(flaky.append('video-0.webm', new Blob(['123'])), false, 'bounded');
  flaky.replace('report.json', new Blob(['1']));
  await assert.rejects(flaky.settle());
  down = false;
  flaky.retry();
  await flaky.settle();
  assert.equal(flaky.state().queuedBytes, 0);
} finally {
  server.close();
  rmSync(root, { recursive: true, force: true });
}
console.log('Guided phone test: rules, uploads, storage and summary passed');
