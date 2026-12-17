# Recorded phone camera replay

For a Pixel 7, follow the [HTTPS setup](demo-lan.md) and open `/pixel.html`.
To check the exporter and Rust importer together without hardware, run
`node scripts/check-pixel-replay.mjs` from the repository root. It compares
coverage after one synthetic exposure and a 300-frame walk. This checks
format compatibility and scene growth. It cannot validate device tracking.

The [synthetic phone sidecar](../fixtures/replay/phone-v1.json) is the
executable example for [ADR 0002](adr/0002-phone-camera-first.md). Run
`cargo test -p verimap-sim --lib session::phone` to replay it. The first
exposure produces one vehicle and one known cell. The second updates that
vehicle, adds an obstacle and expands coverage across the site origin to
three cells. The last pose advances time without adding evidence.

## Open a recording on the map

In the main app, choose **Session → Open phone capture** and select the
phone-v1 JSON file. The map opens at the last exposure. Press **Play** to
restart, or scrub back and use **Step**. Gaps between exposures are skipped.
The cyan dot marks the camera centre. The observed cell count includes
observed-empty cells. **Compute state hash** checks the current prefix.
Use **Back to demo session** to restore the previous view. The recording
is read-only, stays in memory and has no GPS or surveyed alignment.

## Check a recording

From the repository root, replace the fixture path with your downloaded
phone-v1 JSON file to check a capture locally.

```sh
cargo run -q -p verimap-sim --example phone_replay -- fixtures/replay/phone-v1.json
```

The command imports the file twice into independent scenes, compares
journals, ingestion counters and final state hashes, then checks the
hash again after rebuilding from the journal. A failed check or invalid
input exits nonzero. Success prints a JSON summary. The fixture yields
3 frames, 8 events, 2 chunks, 3 known cells and state hash
`ce8301a71f179380`. Known cells count distinct observed square metres,
including observed-empty cells. A valid pose-only capture can have zero
known cells. Matching hashes check reproducibility. Spatial accuracy needs
separate validation against measured landmarks.

For local WebXR experiments, map the session origin to the demo site
origin. The resulting coordinates have no surveyed alignment. Normalize
each quaternion to within `1e-9` of unit length after converting axes.
Keep poses and projected samples within the site (±100 m horizontally
and −20 to +80 m vertically). Export short clips to stay under the limits
below. A single frame can produce one clock event and several chunk updates.

Call `verimap_sim::phone::replay(json_bytes)` for a fresh `Authority` and
`IngestStats`. Use `authority.replay_to(sequence)` for earlier states.
The adapter reads a UTF-8 JSON sidecar containing frame products. Video
decoding, detection, lens correction, motion estimation and GNSS conversion
run upstream. The browser demo archive has a separate format.

## phone-v1 contract

- Set `format` to `phone-v1` and `site` to `demo-site-alpha`. Use the
  [site coordinate convention](coordinates.md) with WGS84 anchor
  longitude -98.35 degrees, latitude 38.75 degrees, ellipsoid height 0 m.
  Calibrate the video once with positive `size_px` [width, height] and
  `focal_px`, square pixels and the principal point at image centre.
- Each entry of the nonempty `frames` array represents one sampled video
  exposure. Synchronize video presentation times and GNSS/IMU on the
  recorder, resample to strictly increasing positive 32-bit scene ticks
  (100 ms each) and interpolate the pose at each exposure. `tick` identifies
  the frame and supplies both acquisition and delivery time. Gaps are valid.
- Supply the derived optical centre `position_m` in east, north, up metres
  and unit quaternion `xyzw` rotating camera right, down, forward into
  that scene frame. Apply the calibrated phone-to-camera offset and
  rotation upstream. The frame's `sigma_m` is the horizontal standard
  deviation used for pose and resolved detections in this prototype.
- `detections` is an array, possibly empty. Each entry supplies a lowercase
  domain `class`, `confidence_bp` (0 through 10000) and `bounds` in left,
  top, right, bottom pixel edges from the upper left. Positive `depth_m`
  measures optical-axis depth at box centre. Without depth, the adapter
  counts an unresolved image and leaves tracks alone.
- Optional `surface` contains sparse, registered depth or map samples.
  Each `camera_m` is an optical-frame 3D point with positive forward
  component. `occupancy_bp` ranges from 0 (observed empty) through 10000.
  The exposure pose maps points to site millimetres. Last sample per
  metre cell wins, untouched cells persist, unchanged chunks emit no
  event. A missing product adds no coverage.

The normalizer validates `phone-pose` and `phone-camera` in source session
1, scene clock and transform version 1. Pose sequence equals the tick.
Detection sequence packs the tick in the high 32 bits and the zero-based
box index in the low bits. The normal tracker associates fixes and submits
`ObserveEntity`. Each changed chunk yields `ObserveChunk` with provenance
`phone-depth` and the exposure tick, in chunk key order. Only the authority
commits events. The simulator never advances during this replay.

Malformed input, unknown fields, invalid geometry, out-of-site points and
limit failures discard the entire private import. The input budget is
4 MiB, with at most 4096 journal events and 4096 entity records.

## Follow-up

Issue #30 covers a real recorded dataset. Live capture and streaming
remain in #31; the Rust side of live sensor samples is described in
[live-ingest.md](live-ingest.md). Browser camera and geolocation access require a secure
context and device permissions. A live adapter must feed the active
authority. In connected mode, send proposals to the gateway and surface
disconnects explicitly. Never start a local writer as a fallback.
