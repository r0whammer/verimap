# Live depth → map

This page covers how the desktop turns live phone video into 1 m surface cells on the live map.
It implements option C1 of [ADR 0004](adr/0004-live-video-depth.md).
Sensor ingest is described in [live-ingest.md](live-ingest.md), and the frame tap and depth model in [live-frames.md](live-frames.md).

## Using it

1. Run `scripts/fetch-live-depth.sh` once. It downloads the pinned model and runtime into `.cache/live-depth/`.
2. Pair the phone on `/live.html`. Keep **Indoor (local, no GPS)** selected, or use Outdoor once a GPS fix anchors the map.
3. Set **Camera height** to the height at which you hold the phone. The default is 1.4 m.
4. Press **Map with depth**. You can cancel loading or stop mapping without
   interrupting video. If the model fails to load, check the local files
   and press **Retry depth mapping**. Reconnecting starts with depth off.
5. Tilt the phone down so that open floor fills the lower part of the image, then turn slowly in place.
6. Open floor appears as teal cells. Walls and furniture appear as orange cells. The status line shows the mapped cell count and the floor-fit inliers, or why a frame was refused.

For better distances, calibrate the field of view under **Frame stats → Camera field of view**.
Until then every frame is marked `fov_assumed`, and a 69° long-edge field of view is used.
That value is an unverified guess for a Pixel 7 main camera at 1×.

To verify the same scan later, [record the map inputs](live-recording.md#verify-a-depth-map-offline)
before pairing. Sensor-only recordings omit the depth grids.

## Pipeline

1. **Desktop, depth worker:** Depth Anything V2 Small outputs relative inverse depth `d` at about 266 × 196. `poolGrid` averages it down to a grid with a long side of at most 48. The grid limits are 8–64 per side.
2. **Desktop, map:** `depthFrame` packages one `LiveDepthFrameDto` ([schema](../schemas/live-sensors-v1.schema.json)). It contains:
   - the grid;
   - the frame's estimated `phone-perf` time;
   - pinhole intrinsics scaled to the grid;
   - whether the field of view was assumed;
   - the declared camera height.

   The frame time is the mapped `captureTime` when the browser provides it. Otherwise it is the receive time minus 80 ms, with an uncertainty of ±150 ms. Chromium currently omits `captureTime`. Without a phone clock estimate the frame is not sent. The map worker offers the frame to the core's keep-only-latest [depth slot](live-ingest.md#depth-slot): a newer frame supersedes a waiting one, every superseded frame is counted on the ingest line, and the frame is processed only after queued sensor messages.
3. **Rust core** (`LiveSession::push_depth`, `crates/verimap-sim/src/session/live/depth.rs`), all in f64:
   - **Validation:** bounded parsing happens before any state changes (`verimap-protocol::live_depth`).
   - **Context:** match each frame to the nearest retained GPS fix within
     2 seconds, preferring the earlier fix on ties. Local mode uses the
     nearest pose in the capture's [tracking interval](live-ingest.md#relative-pose).
     The same 2-second limit applies to relative poses. The assumed origin
     has no age limit. Both modes need an orientation within 250 ms. GPS
     mode requires absolute orientation. Use the last in-order screen angle
     at or before frame time, defaulting to portrait if none was reported.
     A rotation during inference therefore leaves the earlier image unchanged.
   - **Ground rays:** for each pixel with camera ray `r`, a ray at least 10° below the horizon would hit a level floor `h` metres down at camera depth `Z_g = h / −r_z`. Rays with `Z_g` in [0.3, 8] m are ground candidates. At least 48 are needed.
   - **Scale fit:** a deterministic trimmed least-squares fit of `d = s / Z + t` over the candidates. It makes 3 passes, each keeping the 60 % smallest residuals with index tie-breaks. Rays that see a wall or furniture instead of the floor are trimmed. The fit must give `s > 0` and an RMS of at most 15 % of the kept rays' `d` spread, otherwise the frame is refused (`fit_failed`).
   - **Back-projection:** every pixel whose fitted depth `Z = s / (d − t)` is in [0.3, 8] m becomes the point `camera + Z·r`. Points outside the site are skipped.
   - **Free space:** each accepted point's ray is marched from the camera
     across the 1 m grid, in integer millimetres, up to but not including the
     cell that holds the point. Crossings are compared as exact fractions.
     An exact corner steps diagonally. If the camera starts on a grid line
     and the ray immediately leaves its cell, that cell gets no vote.
     An occupied cell gets one free vote if the ray passes below its fused
     top. Unknown and observed-empty cells get a vote only if the ray passes
     less than 0.25 m above the floor, even if an old top is still recorded.
     Cells beyond an endpoint are never touched. At most 1024 rays per frame
     are marched, striding evenly in pixel order for larger frames.
     A segment longer than 16 m on an axis is
     skipped, so each ray visits at most about 33 cells. Votes are judged
     against the fused evidence from before the frame.
   - **Cells:** a frame contributes to a 1 m cell when its points plus its
     counted free votes reach two. Free votes are capped at 16 per cell and
     frame. They are ignored in a cell where the same frame also sees an
     elevated point, because a ray can cross the free front of a cell whose
     surface stands inside it. Counted votes add to the cell's points as
     non-elevated evidence. The core combines counts across frames and
     halves them together above 64 points. A cell is occupied if at least
     30% of the accumulated points are more than 0.25 m above the floor. It
     uses the most recent elevated frame's top height. Other observed cells
     are empty at floor height. Untouched cells persist. A moved obstacle
     therefore fades to observed empty after a few frames that see through
     its cell, and an unknown cell that rays skim close to the floor becomes
     observed empty even if no point lands in it.
   - **Commit:** each changed chunk is committed as one `ObserveChunk`, with provenance `phone-live-depth` and the frame counter as sequence. If the journal cannot hold the clock advance plus every chunk, nothing is committed and the session stops visibly (`journal_full`).
   - **Result:** the core returns the fit, the counts and every changed chunk's known cells. The desktop renders these as one batched Cesium primitive per chunk, replacing only the changed chunks.

Refusals change nothing except the depth counters (`depth_frames`, `depth_accepted`, `depth_rejected` in the status). The refusal codes are:

| Code | Meaning |
| --- | --- |
| `too_large` | The frame is too large |
| `malformed` | The frame is not well formed |
| `unsupported_version` | The contract version is not supported |
| `out_of_range` | A field is out of range (the field is named) |
| `no_hello` | No sensor hello yet |
| `before_hello` | The frame is older than the hello |
| `no_pose` | No usable pose in the capture interval, or the interval expired |
| `no_orientation` | No orientation near the frame time |
| `tracking_lost` | In local mode the relative pose producer reported tracking lost at the frame time |
| `relative_orientation` | GPS mode needs an absolute orientation |
| `few_ground_rays` | Too few rays hit the floor |
| `fit_failed` | The scale fit failed its checks |
| `stopped` | The session has stopped |
| `scene_refused` | The scene refused a chunk |

## Verified

- Rust unit tests, with exact synthetic relative depth from a ray-cast room: a floor 1.4 m down and a wall 4.5 m ahead, with a camera pitched 30° down.
  - The fit recovers `s` and `t` to within 1e-6, and the wall rays are trimmed.
  - The floor cells are empty at −1400 mm and the wall cells are occupied.
  - Cells west and south of the origin land in chunk −1.
  - A repeated frame changes nothing.
  - Free space: the integer march across chunk boundaries, negative
    coordinates, exact corners and boundary endpoints; the per-frame ray
    budget and stride; the vote rule against fused tops and the floor; a
    cell traversed but never hit becoming observed empty; and a wall moved
    from 2.5 m to 4.5 m whose old cell (with its floor hits masked) needs
    more than one frame, and at most eight, to become empty.
  - Every refusal path is covered.
  - A full journal commits nothing.
- `web/scripts/test-live-depth-map.mjs` (headless Chromium, real WASM worker and Cesium): grid pooling, frame packaging (capture time, receive time and assumed field of view), the floor fit through the worker, and rendered orange and teal cells read back from WebGL. It also checks the refusal guidance.

## Not verified / limitations

- **Real phone video:** no physical Pixel 7 depth scan has been checked. Accuracy, flicker and the validity of the field-of-view guess are unmeasured.
- **Position:** in local mode the phone is assumed to stay where it started until visual odometry supplies poses. Walking without a pose source smears the map. In GPS mode, whole frames inherit several metres of GPS error.
- **Time and orientation:** frame-to-orientation pairing uses an assumed receive latency. Fast turns therefore rotate points by the latency error.
- **Geometry assumptions:** the floor is assumed level and the camera height fixed. Stairs, slopes and cluttered floors fail the fit or bias the scale.
- **Fusion:** each cell's point counts are summed across accepted frames and halved past 64 points, so a single noisy frame cannot flip a well-observed cell. This damps flicker but cannot fix a wrong pose or scale, and the fused state is held in the live session, not the journal (replaying committed events is unaffected; replaying recorded inputs re-derives it deterministically).
- **Free space:** carving trusts the monocular depth along the whole ray. A depth overestimate (for example a dark or reflective surface) votes against cells in front of the true surface, and a wrong pose carves the wrong cells. Votes are 2D: a ray passing under a table top or through a doorway counts against the whole 1 m cell below the recorded top, and a thin obstacle smaller than a cell can fade when rays pass beside it. Rays from about 1.4 m clear unknown cells only where they come within 0.25 m of the floor, which is usually the cell just before the endpoint. The vote rule and limits are untested on real phone video.
- **Map representation:** the 1 m height-grid cells cannot represent overhangs or anything under a recorded top. Cells are only written where points land or where free votes reach the threshold.
- **Operator corrections:** corrections are a separate overlay; free-space carving only changes derived `ObserveChunk` cells and never removes a correction.
