# Desktop visual odometry spike (experimental)

An opt-in estimator on the desktop viewer (`/live.html`) that guesses how
the phone moved indoors from the streamed video. It produces
[`relative_pose`](live-ingest.md#relative-pose) samples. The Rust live
session validates, sequences and places them, as it would for any other
producer (#106). **It is a spike.** It has been tested only on synthetic
rendered frames in Node and headless Chromium, and on one real 5 m walk,
**where it lost tracking and gave no distance**. [Saved walks](replay-walks.md)
can be replayed through it to compare changes.

It is off by default. Check **Visual odometry (experimental)** in the map
panel to start it. It runs only in the indoor (local) map with live video,
not in a replay or a restored read-only saved walk. Unchecking it
reports tracking `lost` once, so the trail holds still and depth frames
from after that point are refused instead of being placed at a position
nobody measures. Checking it again starts a new segment (`reset: true`).

## Method

Files: `web/public/live-vo.mjs` (pure math and the estimator),
`live-vo-worker.mjs` (runs it off the page thread), `live-vo-client.mjs`
(feeds it frames and orientations, injects its messages), wired up in
`live-map.mjs` and `live-frames.mjs`.

For each pair of consecutive frames from the [frame tap](live-frames.md)
(320 × 240 by default):

1. **Corners.** Shi–Tomasi corners on a smoothed grey image, at most one
   per 16 px cell and 160 in all. Only corners whose camera ray meets the
   floor at least 8° below the horizon and within 6 m are kept.
2. **Tracking.** Pyramidal Lucas–Kanade (4 levels, 11 × 11 window). The
   search starts from where the phone's orientation change alone would move
   the point. A forward–backward check rejects tracks that disagree by more
   than 1 px.
3. **Metric depth.** Each tracked corner is placed on the floor plane using
   the previous frame's phone orientation and the declared **Camera
   height**. This is the same assumption that scales the depth model's
   output in the floor fit ([live depth map](live-depth-map.md)). The depth
   model itself is not used: it takes 1–3 s per frame on desktop WASM,
   too slow for frame-to-frame tracking, and it gives no scale of its own.
4. **Motion.** Translation is horizontal (`z = 0`: the phone is assumed to
   stay at the declared height). The solver estimates the translation and a
   small rotation correction (prior σ 1°) that absorbs error in the phone's
   orientation between the two frames. It uses deterministic three-point
   RANSAC (2 px inlier threshold) with Gauss–Newton, then refines on the
   inliers.
5. **Output.** Displacements are summed into a position in the producer's
   frame. The axes are the phone orientation's local ENU axes, which are
   also the scene axes the depth frames use. Each successful pair emits a
   pose stamped with the **frame's phone capture time** (`phone-perf`, from
   the [phone clock transfer](live-frames.md#phone-clock-transfer); the
   receive time minus 80 ms when the browser gives no capture time), never
   desktop time. `quat_xyzw` is the phone's camera orientation at that time.
   `sigma_m` is 5 cm plus 5 % of the distance travelled. This is an assumed
   drift rate, not a measured one.

The phone orientation for a frame is interpolated from the map core's
accepted `orientation` answers (`camera_xyzw`) that bracket its capture
time. If none arrives after the capture time within 300 ms, the nearest
sample within 100 ms is used and the pose is `limited`.

Browsers send no orientation while the phone is still. The last sample then
stays in use for as long as the `motion` messages since it have no gap over
100 ms and their gyro rates add up to a turn of at most 1°. Otherwise the
frame is reported `lost`.

### Producer identity and sequence

`source` is `desktop-vio:frame-tap`. The desktop, not the phone, is the
producer: messages join the map's sensor stream with
`injectRelativePose`/`relativePose` and reach the same bounded Rust inbox
and checks. The sequence continues when the spike is switched off and on
within one map session, and restarts with a new map session (mode change
or new pairing). A mode change stops the old session's estimator first:
its closing loss goes to the old worker, and desktop VO poses are not
held for replay onto the replacement map. Phone messages still wait for
that new session. A pose the map's transport, inbox or Rust session refuses
counts as `not delivered`, the VO line shows `lost — map refused the pose`,
and the next pose starts a new segment. That pose takes a sequence after the
closing loss, because Rust refuses a reused one.

A `lost` report the map refuses is kept with its original timestamp and
retried every 200 ms, up to 25 times, including a mid-session gap loss,
recovery, and shutdown. The estimator is not told to forget that loss, so
stop cannot restamp it at a later frame. Recovery poses wait until the
loss is delivered. If it never gets through, the status line says `loss
not delivered: the map may hold the last pose`, including after the spike
is switched off. If the estimator worker crashes after a delivered pose,
the controller sends that `lost` report itself (same retries), stops
asking the frame tap for frames, and shows `error — estimator worker
failed`. It does the same when the estimator stops with nothing to report
while the last message the map accepted was a pose.

A phone pause interrupts tracking. Relative poses are refused while the
page is hidden and at or before the resume time, so the closing loss is
stamped 1 µs after that resume boundary. The map queues the resume
boundary before that loss: Rust still treats the session as paused until
the resume is processed, and a loss offered earlier is `visibility_conflict`.
If a frame was already in the estimator, its pose is dropped after resume
instead of being injected after that loss. If that worker then crashes,
resume still delivers the held loss; it does not wait for an answer that
cannot arrive. The VO status line then shows `lost`, matching the map,
unless the estimator worker itself failed. The next pose starts a new
segment. Page-side batching is not inbox delivery: the map worker reports
whether the Rust inbox queued each VO loss, and a refusal is retried the
same way.

## Tracking states

| State      | When                                                                                                                                                                                                                                                                                              |
| ---------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `tracking` | At least 30 floor tracks agree, orientation interpolated                                                                                                                                                                                                                                          |
| `limited`  | 12–29 agree, or the orientation was a held nearby sample                                                                                                                                                                                                                                          |
| `lost`     | Fewer than 12 floor tracks, under 50 % agreement, a correction over 4°, a speed over 3 m/s, no orientation, an invalid frame or camera height, consecutive frames more than 1 s apart or with a changed size, camera model or height, the estimator worker crashed, or the spike was switched off |

`lost` is sent once per loss. The next pose after a loss has `reset: true`,
so the Rust session starts a new segment at the last placed position.
Motion during the loss is lost, not invented. Frames more than 1 s apart,
or with a different size, camera model or camera height, are not
compared: that is a loss, and the newer frame becomes the reference.

A loss is stamped 1 µs after the previous frame's capture time, not at
the frame that revealed it: no motion was measured after the previous
frame. After a phone pause it is stamped after the resume time instead,
because Rust refuses relative poses at or before that boundary. The Rust
session closes the tracking interval there, so it never sees one interval
across a gap, and depth captured inside it is refused as `tracking_lost`
instead of being placed at the last pose. Depth that was already placed
before the loss report arrived (a frame captured in the gap but processed
earlier) is not retracted.

## Bounded CPU

- The frame tap hands the spike its own copy of each sampled frame (5
  frames/s cap, 320 × 240) only while the checkbox is on, even while the
  depth processor is busy. With the box off, no pixels are copied.
- The controller also caps at 5 frames/s (with 10 % slack for the tap's
  timing jitter: at most 5.5 frames/s). At most one frame is in the worker and
  at most one waits for its orientation. A newer frame replaces the waiting
  one, and the replacement is counted as `dropped (busy)`. Nothing queues.
- The status line under the map shows the state, the reason, agreeing
  tracks, distance, processed frames, mean step time and drop counts.

## Performance (measured)

| Where                                               | Frame     | Step time       |
| --------------------------------------------------- | --------- | --------------- |
| Node 24, WSL2 (`test-live-vo-unit.mjs`)             | 320 × 240 | 40–75 ms median |
| Headless Chromium worker, WSL2 (`test-live-vo.mjs`) | 320 × 240 | 46–142 ms mean  |

Step time depends heavily on the machine and on the browser's rendering
backend: the 142 ms mean was a reviewer's run in headless Chromium with
SwiftShader under WSL2, the 46 ms one ours. At the 5 frames/s cap this is
roughly a quarter of one core to most of one. Not yet measured on any other
machine, in a headed desktop browser or on real video.

The synthetic walks in `test-live-vo-unit.mjs` make `just test` about
43 s slower.

## Accuracy (synthetic only)

`web/scripts/test-live-vo-unit.mjs` renders a textured box room (floor,
walls, ceiling) by ray casting. The camera walks 2 m north, turns 90° on a
1 m arc and walks 1.5 m east, 5.04 m at 0.6 m/s and 10 frames/s. The phone
is 1.4 m up, pitched about 40° down, with pitch and roll sway. The given
orientation has 0.2° noise per axis and frame. **Documented bound:** after
aligning the segment start, the final position error is at most 5 % of the
path length and no pose is more than 0.25 m off. Measured: 0.018 m final
(0.4 %), 0.019 m max. With 1° noise per axis and frame the same bound holds
(0.017 m final). A camera height declared 10 % too high makes the path
10 % too long (checked to ±2 %).

`web/scripts/test-live-vo.mjs` runs the real worker, map worker and WASM
core in headless Chromium. Off (the default), frames are not requested and
the position stays assumed at the start. On, a rendered 5 cm-per-frame walk
moves the trail 0.45 m north within 5 cm. Off again, tracking is reported
lost and the trail holds still.

## Limits

- **Not SLAM.** There is no map of features and no loop closure. Error
  accumulates without bound. Walking back to the start does not return the
  trail to the start.
- **Monocular scale comes from the floor assumption.** Scale is right only
  if the floor is flat, visible, textured, and the declared camera height
  is right. A 10 % height error is a 10 % distance error. Stairs, ramps,
  carrying the phone up or down, and texture-less or shiny floors break it
  (low-texture floors are reported `lost`).
- Walls and furniture are not used. Their points are rejected by RANSAC as
  outliers or never selected.
- Vertical motion is not estimated (`z` stays 0).
- The rotation correction absorbs small orientation errors only (prior
  1°, refused above 4°). Larger or fast-changing errors, including a wrong
  frame capture time while turning, are reported `lost` or bias the
  translation. The capture time is a browser estimate with unknown error
  (±150 ms assumed when only the receive time is known).
- The producer frame's yaw is the phone orientation's, which is relative
  (arbitrary) on many phones. See the
  [frame assumption](live-ingest.md#relative-pose).
- The field of view is assumed (69° long edge) unless calibrated under
  Frame stats. A wrong focal length biases both direction and scale.
- Rolling shutter, motion blur, video compression artefacts, exposure
  changes and lens distortion are not modelled.
- The σ is an assumed drift rate, not a covariance.
- If the Rust inbox or the live session refuses a pose, the estimator is
  told. The VO line shows `lost — map refused the pose`, a loss is sent so
  the map does not keep placing depth at the last pose, the next pose
  starts a new segment, and motion from the refused sample is not treated
  as placed.
- The checkbox keeps its state across re-pairing in the same page: a new
  pairing starts visual odometry again (with a new sequence) if it was on.

## Run

```sh
node web/scripts/test-live-vo-unit.mjs     # also part of `just test`
node scripts/live-server.mjs 127.0.0.1 4417 <cert-dir> &
LIVE_URL=https://127.0.0.1:4417 node web/scripts/test-live-vo.mjs
```
