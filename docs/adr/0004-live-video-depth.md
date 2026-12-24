# ADR 0004: Desktop depth and pose from live phone video

Date: 2026-12-15. Status: **superseded** by
[ADR 0005](0005-room-scanning-stack.md) on 2026-12-24. It was a spike that
built on [ADR 0002](0002-phone-camera-first.md). The code stays until
[#170](https://github.com/r0whammer/verimap/issues/170) removes it.

## Context

The live prototype streams rear-camera video from a Pixel 7 running
GrapheneOS over WebRTC to a desktop browser (`/live.html`). Vanadium
has no ARCore, so WebXR depth and tracking are not available on the phone.
Other work adds phone motion, orientation and GPS samples over a data channel
and turns them into validated pose observations. The Rust phone-replay path
already turns metric depth samples plus a camera pose into bounded 32 × 32
chunk updates ([phone replay](../phone-replay.md)).

The gap is spatial measurement from plain monocular video, on the desktop,
locally, with no cloud. The project rules of that time apply. SLAM and VIO are
external products that enter through an adapter, never domain code. Nothing
is loaded at runtime from a CDN and nothing is sent as telemetry. A pixel
without a depth measurement does not give a 3D point.

## Options

### A. In-browser monocular depth (ONNX Runtime Web, WebGPU)

| Model | Licence | Output | ONNX size | Notes |
| --- | --- | --- | --- | --- |
| Depth Anything V2 **Small** (24.8 M params) | Apache-2.0 [1][2] | Relative (affine-invariant inverse depth) | 99 MB fp32, 50 MB fp16, 19–27 MB quantised [3] | Base/Large/Giant are CC-BY-NC-4.0 [2]. Unusable here |
| Depth Anything V2 Metric Outdoor Small | No licence field on the model card [4] | Metric (fine-tuned on Virtual KITTI 2) | not checked | Do not adopt until the licence is clarified. Its synthetic road-scene training does not match a handheld walk |
| MiDaS v2.1 small 256 (21 M params) | MIT [5] | Relative inverse depth | not checked | Repo archived Aug 2025 [5]. Older and lower quality than DA-V2 |

ONNX Runtime Web is MIT. It has a WebGPU execution provider, enabled by
importing the WebGPU build and requesting `executionProviders: ['webgpu']`
[6]. Its WASM files can be served from any explicit local path through
`env.wasm.wasmPaths` [7]. CDN use is opt-in in the docs. This spike checked
that the pinned 1.31.1 WebGPU bundle contains no CDN URL.

What a relative model gives: per frame, an inverse-depth map
`d(u,v) ≈ s · (1 / Z) + t` with an unknown scale `s` and shift `t`. That is
not metres. Turning it into points needs `s` and `t` from somewhere else
(option C) plus camera intrinsics.

### B. Native external process (VO/SLAM/SfM)

| Product | Licence | Live? | Notes |
| --- | --- | --- | --- |
| ORB-SLAM3 | GPLv3, commercial licence on request [8] | yes | Monocular and monocular-inertial modes [8]. Mono-inertial needs time-synchronised IMU at high rate and calibrated intrinsics/extrinsics |
| OpenVINS | GPL-3.0 [9] | yes | Filter-based VIO. Needs camera-IMU calibration and tight timing |
| COLMAP | new BSD [10] | no (offline SfM) | Good for post-hoc reconstruction of recorded clips, not live |
| OpenCV feature VO (essential matrix + PnP) | Apache-2.0 (assumed from OpenCV ≥ 4.5; not re-checked) | yes | Monocular translation scale is unobservable, so it drifts without inertial or GPS scale |

All of these need frames in a native process. Options are a local adapter
that receives JPEG/raw frames from the desktop page over a loopback
WebSocket, or a native WebRTC client. Both need a Nix-pinned C++ toolchain
and a calibration workflow. The phone's IMU arrives over a lossy, jittery
data channel on a different clock (`phone-perf`) from the video's RTP clock.
That breaks the timing assumptions of tightly coupled VIO. The GPL licences
need an owner decision before any distribution. Running a GPL tool as a
separate process is a common arrangement, but it is not legal advice.

### C. Scale and shift recovery for relative depth

1. **Ground plane with known camera height.** The phone's gravity vector
   (DeviceMotion, `accelerationIncludingGravity`) gives camera pitch and
   roll. The operator enters the hand-held camera height, for example
   1.4 m ± 0.2 m. Pixels in the lower image band that the model and pose
   agree are ground give rays whose metric depth is known from the plane.
   A robust (RANSAC/median) fit of `s, t` over those pixels gives a
   per-frame metric scale. This needs visible ground and fails on stairs,
   slopes and cluttered foregrounds. Those frames must be rejected, not
   guessed.
2. **GPS displacement.** Over windows of several metres, GPS distance
   travelled scales a VO trajectory (option B). Phone GNSS error of several
   metres makes this useful only over long baselines. It cannot scale a
   single frame.
3. **Known object geometry.** Markers or objects of known size give exact
   scale but need detection and placement. This suits validation, not the
   first walking demo.
4. **Metric model.** This removes the explicit fit but is licence-blocked
   (above). Its errors are unknown on this domain.

## Decision (recommended for the first walking demo)

Use **A + C1**. Run Depth Anything V2 Small in the desktop browser with
ONNX Runtime Web: WebGPU first, WASM fallback, in a dedicated Worker. Take
per-frame scale and shift from a ground-plane fit using phone gravity and an
operator-declared camera height. Take pose from the phone's GPS and
orientation samples through the pose adapter that is being built. Emit
depth samples, limited to a bounded range and to frames whose fit passed,
into the existing phone-replay depth-sample path. Mark them as derived, low
confidence and wide uncertainty. Defer B to M5 as an external adapter
(OpenCV VO first for licence reasons). Use COLMAP offline to validate
recorded walks.

Reasons: no native toolchain, no new runtime service, no licence blocker.
It runs where the video already decodes. It keeps estimation out of the
Rust domain, which receives only explicit depth samples with provenance.
Each step can be inspected in the browser.

### Assets and pinning

- `scripts/fetch-live-depth.sh` downloads `onnxruntime-web` 1.31.1 from the
  npm registry (tarball SHA-256 `bdccdb9f…312c`, with three extracted files
  each hash-checked). It also downloads
  `onnx-community/depth-anything-v2-small` at revision `4472b736…`
  (`onnx/model.onnx`, fp32, 99,060,839 bytes, SHA-256 `afb6a5c2…f10c`).
  Files go into the gitignored `.cache/live-depth/`. A mismatch deletes the
  download and fails. The live server serves only those four file names
  from that directory.
- No npm dependency is added and no lockfile changes. The ONNX model is not
  committed. The npm-native route (`onnxruntime-web` in `package.json`,
  bundled by Vite) is better once this leaves the spike.

## Known limitations

- **Scale ambiguity.** Relative depth is meaningless in metres until C1
  succeeds on that frame. C1's error is at least the camera-height
  uncertainty, and it is worse with pitch error. None of this is measured
  yet.
- **Flicker and drift.** Per-frame `s, t` are independent, so surfaces
  jitter between frames. GPS position error of several metres moves whole
  frames across the 1 m cells. Magnetometer heading error rotates them.
  This is not SLAM and has no loop closure.
- **Intrinsics.** `getUserMedia` crops and scales the sensor. The
  horizontal field of view of the streamed frame must be calibrated, for
  example with a checkerboard or a known-width target. The spike assumes
  nothing.
- **Clocks.** Frame timestamps are on the desktop `performance.now()`
  clock (`receiveTime`, best-effort `captureTime`), the RTP media clock or
  the media timeline (see [live frames](../live-frames.md)). Phone samples
  are on `phone-perf`. Pairing needs an explicit offset estimate, for
  example from data-channel round trips, plus a reported uncertainty.
- **Compression.** WebRTC adapts resolution and bitrate. Depth on a heavily
  compressed frame is worse, and the tap reports the decoded size per frame.
- **GrapheneOS/Vanadium.** No ARCore/WebXR depth or tracking. Local WebRTC
  must be allowed in Vanadium settings. Motion and location need a secure
  context and explicit permission. Background tabs stop sensors. Heading
  from `deviceorientationabsolute` may be unavailable or uncalibrated.
- **Performance.** The WASM fallback measured 1.1–1.4 s per 266 × 196
  frame (below). It runs on the page's main thread and stalls video
  callbacks while it works. A Worker is required before real use. WebGPU
  throughput on a laptop GPU was **not measured**.

**Implementation update.** The [frame tap](../live-frames.md) now runs
inference in a dedicated worker and supports manual calibration of the
streamed field of view. The measurements below describe the original spike.

**Implementation update (2026-12-16).** C1 is implemented for the live session
([live depth → map](../live-depth-map.md)). The phone orientation quaternion
supplies gravity, which is equivalent to the accelerometer approach above. The
declared camera height defaults to 1.4 m. The fit runs in the Rust core rather
than the browser, so the browser only pools and packages the relative map.
Live frames feed the live session's own chunk path instead of the
phone-replay sidecar. Accepted frames become `ObserveChunk` events with
`phone-live-depth` provenance. Only synthetic depth has been verified, not
real phone video.

## Verified vs assumed

Verified in this spike:

- The licences and file sizes above, from the cited pages and the Hugging
  Face API (2026-12-15). The SHA-256 of every downloaded file.
- `web/scripts/test-live-frames.mjs` against a loopback live server in
  headless Chromium (Playwright 1.61.1, WSL2, fake camera over WebRTC).
  The tap delivered rate-capped, timestamped frames and counted drops
  behind a slow processor. With the assets fetched, the depth processor
  loaded on the `wasm` provider (WebGPU unavailable headless) in about
  3.3 s and produced a 266 × 196 relative map. Inference took 1.1–1.4 s
  per frame.

Assumed or not checked:

- WebGPU availability and frame rate on the owner's desktop.
- Depth quality on real phone video.
- Accuracy of the C1 scale fit.
- OpenCV's licence version.
- Any end-to-end map result. Nothing about reconstruction quality is
  verified.

## Sources

1. https://huggingface.co/depth-anything/Depth-Anything-V2-Small
2. https://github.com/DepthAnything/Depth-Anything-V2 (licence section of the README)
3. https://huggingface.co/onnx-community/depth-anything-v2-small/tree/4472b7362082ad9968fee890ca0f1e5aca36b93d/onnx
4. https://huggingface.co/depth-anything/Depth-Anything-V2-Metric-Outdoor-Small-hf
5. https://github.com/isl-org/MiDaS
6. https://onnxruntime.ai/docs/tutorials/web/ep-webgpu.html
7. https://onnxruntime.ai/docs/tutorials/web/env-flags-and-session-options.html
8. https://github.com/UZ-SLAMLab/ORB_SLAM3
9. https://github.com/rpng/open_vins
10. https://github.com/colmap/colmap
11. https://wicg.github.io/video-rvfc/ (frame callback metadata and clocks)
