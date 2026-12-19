# Live frame tap (experimental)

`web/public/live-frames.mjs` samples frames from the desktop viewer's
`<video>` (`/live.html`) for local processing ([ADR 0004](adr/0004-live-video-depth.md)).
Use **Frame stats** in the viewer footer to show processed fps, busy drops,
rate-skipped frames, processor latency and the latest timestamps.

- **Rate and size are capped:** 5 frames/s and 320 × 240 by default. The
  limits are at most 30 frames/s and 1280 × 1280.
  `requestVideoFrameCallback` drives sampling. Without it, a timer polls
  at the cap.
- **Backpressure:** one processor call at a time. A frame sampled while the
  processor is busy is dropped and counted, never queued.
- **Processors:** `{ name, process(frame), dispose? }`. The default is
  frame-difference motion, which proves the pipeline but is not a spatial
  measurement. **Depth (experimental, local model)** loads only when
  selected.
- **Sampler:** an optional second consumer (`sampler: { wants(), take(frame) }`)
  gets its own copy of every sampled frame while `wants()` is true, even
  while the processor is busy. The experimental
  [visual odometry](live-vo.md) uses it. **Frame stats** counts these frames.

## Frame clocks

| Field | Clock |
| --- | --- |
| `sampledAt`, `presentationTime`, `expectedDisplayTime`, `receiveTime` | Desktop page `performance.now()`, in ms |
| `captureTime` | Desktop `performance.now()`: the browser's best-effort estimate of phone capture time from RTCP sender reports. Often absent: it was absent in the headless test |
| `mediaTime` | `<video>` media timeline, in seconds. Arbitrary origin for live streams |
| `rtpTimestamp` | RTP 90 kHz media clock, random origin, wraps at 2^32 |

### Phone clock transfer

The phone opens a separate unordered WebRTC channel, `verimap-clock`, with
zero retransmissions. Each probe is a JSON array `[d0]` and its reply is
`[d0,p1,p2]`. All times are monotonic milliseconds on the respective page.
The desktop records send time d0 and receive time d3. The phone stamps
receipt p1 and reply p2. Wall clocks, RTP and media time never enter the fit.

- Phone minus desktop offset = ((p1 - d0) + (p2 - d3)) / 2.
- Network RTT = (d3 - d0) - (p2 - p1). Reject RTT outside 0 to 200 ms,
  exchanges over 500 ms, malformed timestamps and unmatched replies.
- Probe every 250 ms until three consistent samples, then every second.
  Use the lowest RTT of the last eight samples. A contradictory interval
  resets the fit. Four seconds without a valid exchange invalidates it.
  Disconnect discards the estimate.
- The desktop frame tap adds `time.phoneCaptureUs` on the sensor
  `phone-perf` clock only when the browser reports a plausible capture
  timestamp (positive, at most two seconds old and no later than receipt).
  `time.clockUncertaintyUs` estimates only clock transfer error using half
  RTT plus 1 ms for timer rounding and a 200 ppm relative drift allowance.
  These are assumptions. Browser RTCP estimation error is unknown.
- `time.phoneReceiveUs` maps desktop receipt into phone time. This is useful
  for diagnostics when capture time is missing, never as an exposure time.
  The overlay shows the offset, RTT, and whether capture time is available.

Run `node web/scripts/test-live-clock-unit.mjs` for deterministic tests.
The frame browser test below also checks a real loopback exchange, mapped
receipt times and reset on disconnect. Confirm capture metadata availability
on the physical device before using the timestamps to select poses.

## Experimental depth

```sh
bash scripts/fetch-live-depth.sh   # once; ~130 MB, SHA-256 checked, into .cache/live-depth/
just demo-lan <LAN-IP> live          # or: node scripts/live-server.mjs <LAN-IP> 4173 <cert-dir>
```

Then choose **Depth (experimental, local model)** in Frame stats. The
preview is false-coloured relative inverse depth: warm is nearer, with no
scale. It is not metres and does not feed the map. A dedicated worker tries WebGPU
first, then WASM. Changing processor cancels loading or inference and
terminates the previous worker. The tap still samples at its usual cap,
dropping frames when the worker is busy. No frames wait in a queue.

With video playing, click **Benchmark depth**. The first completed result
warms up the model. The next five report the provider requested for the
successful session, output dimensions, median inference time, completed
frames per second at the current tap cap and busy drops. The rate includes
frame pacing and transfer time. A change in output shape interrupts the run.
The provider label does not measure how many individual operations the GPU
executed. A WSL headless Chromium trial using the synthetic camera measured
948 ms median inference and 0.9 completed frames/s on WASM at 266 × 196.
A physical Pixel and hardware WebGPU still need testing.

## Calibrate the streamed camera

Open **Frame stats → Camera field of view**. Enter the streamed image’s
long-edge angle in degrees if known. Otherwise, face a wall squarely,
measure the distance from the lens to the wall and the span shown along the
longer side of the actual video, then click **Estimate angle**. Do not
include the viewer’s letterboxing. A 2 m span at 1 m gives 90 degrees.
Repeat this after a change of lens, zoom, crop or stabilization.

The frame tap provides optional `frame.camera` at its downsampled size.
It assumes a centered rectilinear projection and square pixels. The focal
length in pixels is half the long side divided by the tangent of half the
angle. Portrait and landscape swap horizontal and vertical angles. The
reported principal point uses pixel-edge coordinates (the first pixel
center is 0.5, 0.5). These estimates omit distortion and are unset until
calibrated. They never change the phone’s settings or sensor messages.

## Test

From `web/`, with a loopback live server on port 4417:

```sh
LIVE_URL=https://127.0.0.1:4417 node scripts/test-live-frames.mjs
```

The test checks timestamps, the rate cap, busy drops and the overlay. It
checks cancellation and calibration, and runs depth inference and the benchmark if assets are present.
