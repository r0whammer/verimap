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

None of these is the phone's `phone-perf` clock. Pairing frames with phone
sensor samples needs an explicit offset estimate.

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
