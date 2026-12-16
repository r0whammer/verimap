// Separate from sensor v1 so clock probes never acquire a sensor sequence number.
export const CLOCK_CHANNEL = 'verimap-clock';
const streams = new WeakMap();
export const clockForStream = (stream) => streams.get(stream);

const timestamp = (value) =>
  Number.isFinite(value) && value >= 0 && value < Number.MAX_SAFE_INTEGER / 1000;
const freshMs = 4000;
const drift = 0.0002; // 200 ppm assumed relative oscillator drift, not a guarantee.

// Four monotonic timestamps in milliseconds. Subtract phone processing time.
// Positive offset means the phone's page clock reads later than the desktop's.
export function createClock() {
  let samples = [];
  function reset() {
    samples = [];
  }
  function add(d0, p1, p2, d3) {
    if (![d0, p1, p2, d3].every(timestamp) || d3 < d0 || p2 < p1 || d3 - d0 > 500) return false;
    const rtt = d3 - d0 - (p2 - p1);
    if (rtt < 0 || rtt > 200) return false;
    const offset = (p1 - d0 + (p2 - d3)) / 2;
    const radius = rtt / 2 + 1; // Reserve 1 ms for timestamp quantization.
    const last = samples.at(-1);
    if (last && d3 <= last.at) return false;
    // A suspended page or clock discontinuity invalidates earlier exchanges.
    if (
      last &&
      (d3 - last.at > freshMs ||
        samples.some((s) => Math.abs(s.offset - offset) > s.radius + radius + drift * (d3 - s.at)))
    )
      reset();
    samples.push({ at: d3, offset, radius, rtt });
    if (samples.length > 8) samples.shift();
    return true;
  }
  function estimate(now = performance.now()) {
    if (!timestamp(now) || samples.length < 3) return undefined;
    const age = now - samples.at(-1).at;
    if (age < 0 || age > freshMs) return undefined;
    const best = samples.reduce((a, b) => (a.rtt < b.rtt ? a : b));
    return {
      offsetMs: best.offset,
      uncertaintyMs: best.radius + drift * (now - best.at),
      rttMs: best.rtt,
      ageMs: age,
    };
  }
  function frameTime({ captureTime, sampledAt, receiveTime }) {
    const e = estimate(sampledAt);
    if (!e) return undefined;
    // Receive time is a useful upper limit, but never substitute it for capture.
    const mapped = {};
    if (timestamp(receiveTime) && receiveTime <= sampledAt && timestamp(receiveTime + e.offsetMs)) {
      mapped.phoneReceiveUs = Math.round((receiveTime + e.offsetMs) * 1000);
    }
    if (
      !timestamp(captureTime) ||
      captureTime === 0 ||
      captureTime > sampledAt ||
      sampledAt - captureTime > 2000 ||
      (receiveTime !== undefined && (!timestamp(receiveTime) || captureTime > receiveTime))
    ) {
      return mapped.phoneReceiveUs === undefined ? undefined : mapped;
    }
    const phone = captureTime + e.offsetMs;
    if (!timestamp(phone)) return undefined;
    // Only the clock transfer has an error estimate. RTCP capture time has no
    // browser-provided precision bound, so this is not a total exposure error.
    return {
      ...mapped,
      phoneCaptureUs: Math.round(phone * 1000),
      clockUncertaintyUs: Math.ceil((e.uncertaintyMs + drift * (sampledAt - captureTime)) * 1000),
    };
  }
  return { add, estimate, frameTime, reset };
}

// Each peer owns one link. Desktop probes once per second after warming up.
// At most one ping is outstanding. Late replies are ignored, never replayed.
export function createClockLink() {
  const clock = createClock();
  let channel, timer, pending;
  function close() {
    clearTimeout(timer);
    if (channel) channel.onmessage = channel.onopen = channel.onclose = null;
    channel = pending = undefined;
    clock.reset();
  }
  function send(values) {
    if (channel?.readyState !== 'open' || channel.bufferedAmount > 1024) return;
    try {
      channel.send(JSON.stringify(values));
    } catch {
      close();
    }
  }
  function probe() {
    const now = performance.now();
    if (pending === undefined || now - pending >= 500) {
      pending = now;
      send([now]);
    }
    if (channel) timer = setTimeout(probe, clock.estimate(now) ? 1000 : 250);
  }
  function attach(dc, phone) {
    if (channel) {
      dc.close();
      return;
    }
    channel = dc;
    dc.onclose = close;
    dc.onmessage = ({ data }) => {
      const now = performance.now();
      if (typeof data !== 'string' || data.length > 128) return;
      let msg;
      try {
        msg = JSON.parse(data);
      } catch {
        return;
      }
      if (!Array.isArray(msg) || !msg.every(timestamp)) return;
      if (phone) {
        if (msg.length === 1) send([msg[0], now, performance.now()]);
      } else if (msg.length === 3 && pending === msg[0]) {
        pending = undefined;
        clock.add(...msg, now);
      }
    };
    if (!phone) {
      if (dc.readyState === 'open') probe();
      else dc.onopen = probe;
    }
  }
  return {
    attach,
    close,
    bind(stream) {
      if (stream) streams.set(stream, clock);
    },
  };
}
