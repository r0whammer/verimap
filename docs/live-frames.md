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
node scripts/live-server.mjs <LAN-IP> 4173 <cert-dir>
```

Then choose **Depth (experimental, local model)** in Frame stats. The
preview is false-coloured relative inverse depth: warm is nearer, with no
scale. It is not metres and does not feed the map. The page tries WebGPU
first, then WASM. WASM runs on the main thread and stalls the page.

## Test

From `web/`, with a loopback live server on port 4417:

```sh
LIVE_URL=https://127.0.0.1:4417 node scripts/test-live-frames.mjs
```

The test checks timestamps, the rate cap, busy drops and the overlay. It
runs one depth pass if the assets are present and skips that pass otherwise.
