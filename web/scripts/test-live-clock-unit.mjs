import assert from 'node:assert/strict';
import { clockForStream, createClock, createClockLink } from '../public/live-clock.mjs';

const clock = createClock();
assert.equal(clock.estimate(), undefined);
assert.equal(clock.add(0, 1, 2, 0), false);
assert.equal(clock.add(0, 1, 1, 300), false);
assert.equal(clock.add(0, NaN, 1, 2), false);
assert.equal(clock.add(0, 1, 0, 2), false);
// True offset +200 ms. Exclude phone processing; prefer least network delay.
clock.add(100, 302, 304, 106);
clock.add(200, 413, 413, 220);
assert.equal(clock.estimate(220), undefined);
clock.add(300, 501, 521, 322);
assert.deepEqual(clock.estimate(322), { offsetMs: 200, uncertaintyMs: 2, rttMs: 2, ageMs: 0 });
assert.equal(clock.add(300, 501, 521, 322), false);
assert.deepEqual(clock.frameTime({ captureTime: 320, receiveTime: 321, sampledAt: 322 }), {
  phoneReceiveUs: 521000,
  phoneCaptureUs: 520000,
  clockUncertaintyUs: 2001,
});
for (const captureTime of [undefined, null, -1, 0, NaN, 400, Infinity]) {
  assert.equal(clock.frameTime({ captureTime, sampledAt: 322 }), undefined);
}
assert.deepEqual(clock.frameTime({ captureTime: 320, receiveTime: 319, sampledAt: 322 }), {
  phoneReceiveUs: 519000,
});
assert.deepEqual(clock.frameTime({ receiveTime: 319, sampledAt: 322 }), { phoneReceiveUs: 519000 });
assert.equal(clock.frameTime({ captureTime: 320, sampledAt: 3000 }), undefined);
assert.equal(clock.estimate(4323), undefined);
// After a discontinuity the old estimate cannot be reused.
clock.add(400, 100, 100, 402);
assert.equal(clock.estimate(402), undefined);
clock.add(500, 200, 200, 502);
clock.add(600, 300, 300, 602);
assert.equal(clock.estimate(602).offsetMs, -301);
assert.equal(clock.frameTime({ captureTime: 200, sampledAt: 602 }), undefined);
clock.add(9000, 8700, 8700, 9002);
assert.equal(clock.estimate(9002), undefined);

const sent = [];
const dc = { readyState: 'open', bufferedAmount: 0, send: (data) => sent.push(JSON.parse(data)) };
const link = createClockLink();
const stream = {};
link.bind(stream);
const bound = clockForStream(stream);
assert.ok(bound);
assert.equal(clockForStream({}), undefined);
link.attach(dc, true);
for (const data of [
  '[1,2]',
  '[null]',
  '[-1]',
  '{}',
  'null',
  '[1e400]',
  'bad',
  new Uint8Array(1),
  ' '.repeat(129),
])
  dc.onmessage({ data });
assert.equal(sent.length, 0);
dc.onmessage({ data: '[12]' });
assert.equal(sent.length, 1);
assert.equal(sent[0][0], 12);
assert.ok(sent[0][2] >= sent[0][1]);
dc.bufferedAmount = 2048;
dc.onmessage({ data: '[34]' });
assert.equal(sent.length, 1);
dc.onclose();
assert.equal(dc.onmessage, null);
assert.equal(bound.estimate(), undefined);
console.log('Clock alignment, freshness, frame conversion and channel bounds passed.');
