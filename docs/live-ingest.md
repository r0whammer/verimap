# Live phone sensor ingest (contract v1)

A phone streams camera video plus GPS, orientation and motion samples to a
desktop browser over WebRTC (`scripts/live-server.mjs`,
`web/public/live-*.mjs`). The samples arrive as JSON text messages on the
RTCDataChannel `verimap-sensors`. This page describes how the Rust core
turns them into validated, bounded VeriMap observations.

What exists: the contract DTOs and parser (`verimap-protocol::live`),
WGS84 geodesy (`verimap-geometry`, `EnuFrame`), the per-stream session
(`verimap-sim::live::LiveSession`) and a WASM binding (`LiveIngest`). The
desktop viewer invokes the binding in a [dedicated worker](#desktop-map).
No accelerometer integration, visual odometry, detection or surface
reconstruction happens here; an external
[relative pose product](#relative-pose) can supply indoor positions.

## Message contract v1

The phone side emits exactly these JSON objects, each at most 2048 bytes
of UTF-8. `u64` values are canonical decimal strings (no sign, no leading
zeros). Every `t_us` is integer microseconds on the phone's monotonic
`performance.now()` clock, clock domain `phone-perf`, per stream source.

| `kind` | Fields |
| --- | --- |
| `hello` | `v`, `source` (32 hex digits), `clock` (`phone-perf`), `wall_unix_ms`, `t_us`, `ua` (≤ 200 characters) |
| `gps` | `v`, `seq`, `t_us`, `fix_unix_ms`, `lat_deg`, `lon_deg`, `alt_ellipsoid_m` or null, `h_acc_m`, `v_acc_m` or null, `heading_deg` or null, `speed_mps` or null |
| `orientation` | `v`, `seq`, `t_us`, `absolute`, `quat_xyzw` (`T_enu_from_device`) |
| `motion` | `v`, `seq`, `t_us`, `accel_mps2` or null, `accel_incl_gravity_mps2` or null, `gyro_rps` or null, `interval_ms` |
| `visibility` | `v`, `seq`, `t_us`, `state` (`paused` or `resumed`) |
| `screen` | `v`, `seq`, `t_us`, `angle_deg` (0, 90, 180 or 270; anything else is `out_of_range`) |
| `relative_pose` | `v`, `source` (`namespace:name`), `seq`, `t_us`, `tracking`, `reset`, `position_m` or null, `quat_xyzw` or null, `sigma_m` or null ([below](#relative-pose)) |

`seq` starts at `"0"` per source and increases by one per message of any
kind after the hello (except `relative_pose`, which has its own producer
and sequence). Non-hello messages carry no source: one
`LiveIngest` serves one data channel, and every sample belongs to that
channel's hello.

The schema is generated: `schemas/live-sensors-v1.schema.json` and the
TypeScript types `web/src/generated/live.ts` (`just gen`;
`just check-generated` fails if they are stale). The types describe the
messages; they validate nothing.

## Validation (before any state changes)

`parse_live_message` checks, in order, and returns the first failure as a
typed `LiveParseError` with a stable wire code:

1. size ≤ 2048 bytes (`too_large`);
2. JSON object with an integer `v` (`malformed`), `v` = 1
   (`unsupported_version`);
3. `kind` is listed above (`unknown_kind`);
4. exact field set, types and arity (`malformed`; unknown fields are
   refused, nullable fields may be null or absent). JSON cannot carry
   NaN or infinity; a literal that overflows `f64` is `malformed`;
5. field values:

| Rule | Code |
| --- | --- |
| `u64` text: digits only, no leading zero | `invalid_u64` |
| canonical digits above `u64::MAX` | `u64_overflow` |
| finite numbers | `non_finite` |
| latitude in [−90, 90], longitude in [−180, 180] | `out_of_range` |
| `h_acc_m`, `v_acc_m` in (0, 10 000] m | `out_of_range` |
| `alt_ellipsoid_m` in [−12 000, 100 000] m | `out_of_range` |
| `heading_deg` in [0, 360); `speed_mps` in [0, 500] | `out_of_range` |
| `interval_ms` in (0, 1000] | `out_of_range` |
| ‖accel‖ ≤ 200 m/s² (≈ 20 g), ‖gyro‖ ≤ 50 rad/s | `out_of_range` |
| `source` is 32 hex digits (stored lowercase); `ua` ≤ 200 characters, no control characters | `invalid_text` |
| `clock` is `phone-perf` | `unsupported_clock` |
| `|‖q‖ − 1| ≤ 1e-3`, then q is divided by ‖q‖ | `rotation_not_unit` |
| relative `source`: `namespace:name`, namespace `[a-z][a-z0-9-]{0,31}`, name `[A-Za-z0-9._-]{1,64}` | `invalid_text` |
| relative `position_m` components in [−2000, 2000] m; `sigma_m` in (0, 100] m | `out_of_range` |
| relative pose fields null exactly when `tracking` is `lost`; `lost` with `reset: true` | `tracking_mismatch` |

The quaternion tolerance (`QUAT_NORM_TOLERANCE`) is looser than the
geometry crate's `1e-9` because browsers report rounded single-precision
sensor fusion. After normalisation the value is within `1e-12` of unit.

## Sequencing (per source, `phone-perf` only)

[Phone visibility changes](live-sensors.md#hiding-and-resuming-a-paired-phone)
bound the interval used for sensor and depth pairing. They consume a
sequence and increment `counts.visibility` without placing a pose.
`visibility_conflict` rejects invalid transitions, samples outside the
current interval and depth captures that could overlap the pause.

`LiveStatusDto.phone.visibility` is null until the first accepted pause.
It then gives the latest accepted `state`, `seq` and `t_us`. On resume,
`gap_us` holds the elapsed phone microseconds since the matching pause,
even if both transitions were drained together. It is null while paused.
Duplicates and refusals leave this boundary unchanged. The same status
reports `phone.newest_fix_ms`, the greatest accepted geolocation timestamp,
and `phone.fix_fence_ms`, its value at the last pause. Both start null.
A GPS timestamp at or below that fence is a `visibility_conflict` even
with a fresh callback time. All these integers use decimal strings.

`LiveSession` binds the first hello. An identical repeat is a duplicate;
a different hello (another source, or the same source with another
`t_us`) is `hello_conflict`, because its `phone-perf` clock may have a
different origin. Start a new `LiveIngest` for it. A sample before any
hello is `no_hello`.

For each sample:

- the same `seq` with identical content is a duplicate (no effect, counted);
  different content is `conflicting_duplicate`;
- a `seq` more than 4096 below the highest accepted one is
  `outside_window` (duplicates can no longer be detected);
  (this and the rest of the list do not apply to `relative_pose`, see
  [relative pose](#relative-pose));
- `t_us` before the hello's `t_us` is `before_hello`;
- otherwise the sample is accepted. A sample whose `t_us` is not newer than
  the newest accepted sample of the same kind is **late**: it is kept in
  history (512 per kind) but never replaces the newer one or moves the
  platform. Arrival order and `seq` order do not decide recency.

`phone-perf` is never compared with `wall_unix_ms`, `fix_unix_ms` or any
other clock. The live scene clock is *defined* from the bound source's
clock: `tick = (t_us − hello.t_us) div 100 000` (100 ms ticks). The newest
accepted orientation or GPS fix advances it with an ordinary
`AdvanceClock` event; late samples never move it back.

## Relative pose

`relative_pose` carries a pose from an external relative pose product: the
experimental [desktop visual odometry spike](live-vo.md) (#106, off by
default, untested on a real phone), or a future VIO app on the phone. The
synthetic fixture
[`fixtures/live-relative-pose-v1`](../fixtures/live-relative-pose-v1/README.md)
is the other producer.

```json
{"v":1,"kind":"relative_pose","source":"desktop-vio:frame-tap","seq":"0","t_us":"7300000","tracking":"tracking","reset":false,"position_m":[0.2,0,0],"quat_xyzw":[0,0,0,1],"sigma_m":0.05}
```

**Who may send it.** Any producer that knows the bound phone stream's
`phone-perf` capture time of the frame it measured. On the desktop,
`injectRelativePose(text)` exported by `live-viewer.mjs` (the map's
`relativePose` hook) adds a message to the current map session's sensor
stream, behind the same transit bound as data-channel messages, so an
estimator on the frame tap can call it per frame. A phone-side producer may
send the same JSON on the `verimap-sensors` data channel. Both reach the
same bounded inbox (`relative_pose` is never shed: it counts as `refused`
when the inbox is full of kept messages) and the same Rust checks.

**Frame.** `position_m` is the device position in the producer's own local
frame, metres, right-handed with z up along gravity and an arbitrary yaw
and origin. `quat_xyzw` is `T_local_from_camera` in the VeriMap camera
optical frame (x right, y down, z forward), normalised within
`QUAT_NORM_TOLERANCE` (1e-3); it is reported on poses but not yet used:
depth frames still take their rotation from the phone's `orientation`
samples. **Assumption:** the producer's x and y axes are the local scene's
east and north axes. Nothing aligns the two yaw references, so with a
relative phone orientation the depth rays and the trail can be rotated
against each other. `sigma_m` is the horizontal 1σ (no covariance).

**Clock.** `t_us` is the capture time of the measured camera frame on the
bound phone source's `phone-perf` clock, not the time the pose was
computed. It is never compared with any desktop clock. A pose before the
hello is `before_hello`.

**Sequencing (per producer).** The first accepted `relative_pose` binds its
`source`; another source is `unknown_source` (start a new session for it).
Each producer has its own `seq`, independent of the phone's. An exact
repeat of the newest accepted sample is a duplicate; the same `seq` with
other content is `conflicting_duplicate`; a lower `seq`, or a `t_us` not
after the newest, is `out_of_order`. Late relative poses are refused, not
kept as history, because a reset makes their frame ambiguous.

**Pause and resume.** A relative pose measures a camera frame of the bound
phone, on the same `phone-perf` clock as its
[visibility](#sequencing-per-source-phone-perf-only) samples. While the page
is paused, and after a resume for any `t_us` at or before the latest pause
or resume, a pose is `visibility_conflict` (`t_us`) with no effect: no frame
is captured while the page is hidden, and one stamped at the boundary could
predate it. A pose's own `seq` is never compared with the phone's.

**Tracking state.** `tracking` and `limited` carry a pose; `lost` carries
none and is a distinct state in the status (`status.relative.tracking`).
In local mode the trail holds still during loss. The session divides
time into tracking intervals: the first starts at hello, and each later
one starts at an accepted sample that changes between `lost` and a pose.
Repeated loss reports therefore keep the start of the loss. A depth frame
captured from the first `lost` sample up to but excluding the next
admitted pose is refused (`tracking_lost`). Otherwise its pose is the
nearest one, within 2 seconds, from the interval containing the capture
time, even if inference finishes after recovery. The session keeps the
newest 512 intervals. A frame older than all of them is refused
(`no_pose`), never placed with an assumed position. Outdoor depth uses
GPS independently of relative tracking.

`reset: true` means the producer
re-initialised its origin at this sample: it starts the next segment. The
first pose of a segment (the first pose ever, or a reset) is placed at the
last admitted scene position (the assumed origin if nothing else), and
later poses in the segment move by the producer's displacement from it.
**Assumption:** the phone did not move between that last position and the
segment start; motion during a loss is lost, not invented. A `tracking`
pose after `lost` without a reset continues the old segment (the producer
says it relocalised in the same frame).

**Placement.** Only local mode places relative poses. Each pose goes through
the shared `Normalizer` as an `ObservationPayload::Pose` from its own source
`phone-live-relative-pose` (sequence = the producer's `seq`), so the site
bounds and σ limit apply as for every pose; a refusal appears in
`pose_rejects` with `relative_source` and in `rejects` as `pose_rejected`.
The sample counts as rejected, not accepted. The pose is checked before
anything changes, so a refused reset or recovery leaves the producer
sequence, tracking state, intervals, segment, offset and clock unchanged. Poses report `source:
relative_pose` and a `relative` object (segment, tracking, `rebased`, the
quaternion) and pair with the phone's orientation like other poses. Once a
relative pose is admitted the assumed origin pose is never placed. Every
accepted sample advances the scene clock to its tick. In first-fix or
configured mode relative samples are validated, counted (`unplaced`) and
never move GPS poses.

`status.relative` (present once a sample is accepted) reports the source,
tracking state, newest `seq`/`t_us`, segment, and counts of samples, lost
samples, resets, admitted poses and unplaced samples.

## Anchoring

A live scene needs an immutable WGS84 anchor ([ADR 0003](adr/0003-live-anchor-and-camera-frame.md)).

- **Configured** (`LiveIngest.withAnchor(lon, lat, ellipsoidal_h)`): the
  scene exists from the start.
- **Local** (indoor, `LiveIngest.local()`, the desktop viewer's default):
  no GPS needed. The scene exists from the start with a nominal anchor at
  0°, 0°, 0 m (`origin: local_nominal`), which is a placeholder for the
  renderer and not a location. The origin is where the phone started. The
  first in-order sample after the hello places one pose at (0, 0, 0) with
  `source: assumed_origin` and an assumed 1σ of 0.5 m. Nothing is
  dead-reckoned; walking is tracked only when a
  [relative pose](#relative-pose) producer reports. Fixes are validated and
  retained; the first newest fix with an ellipsoidal altitude, accuracy
  ≤ 20 m and a valid anchor latitude is recorded once as `georeference`
  (status and batch, `origin: first_fix`). It never moves poses, and fixes
  never count as `unresolved` in this mode.
- **First fix** (native default, `new LiveIngest()`): the first *newest* GPS fix
  with an ellipsoidal altitude, horizontal 95 % accuracy ≤ 20 m
  (`ANCHOR_MAX_H_ACC_M`) and |latitude| ≤ 85° becomes the anchor. Its
  sequence, `t_us` and accuracies are recorded in the status
  (`origin: first_fix`). Until then fixes count as `unresolved` and no
  coordinates are produced.

The anchor creates a live site `live-phone`: ENU, ±1 km east and north,
−200 m to +300 m vertically. Heights are ellipsoidal throughout; the anchor
height is the fix's `alt_ellipsoid_m`, never mean sea level.

## Poses

Each pose reports `source`: `gps`, or `assumed_origin` for the local-mode
origin pose (which skips steps 1, 2 and 4 below). Each newest fix after
anchoring, outside local mode:

1. needs `alt_ellipsoid_m` (otherwise `unresolved`; no height is invented);
2. converts to ENU with `EnuFrame` (f64 WGS84; tested against
   independently computed fixtures in `scripts/enu_reference.py`, round
   trips within 1e-6 m over ±2 km);
3. enters the shared `Normalizer` as an `ObservationPayload::Pose` from
   source `phone-live-pose` in the scene frame, exactly like simulated and
   replayed poses. Horizontal 1σ = `h_acc_m / 2.4477` (browsers report a
   95 % radius; 2.4477 = √(−2 ln 0.05) for a circular normal). A position
   outside the site or σ above 100 m is refused there and reported in
   `pose_rejects` (`pose_rejected` with the normaliser's field);
4. reports vertical 1σ = `v_acc_m / 1.96` when given (not yet used by the
   scene);
5. pairs with the newest orientation whose `t_us` is within 250 ms
   (`ORIENTATION_PAIR_US`), no interpolation.

Poses are not scene events (as for simulated poses); 128 are retained.

### Orientation and the camera

`quat_xyzw` is `T_enu_from_device` in the W3C device frame (x right,
y up along the screen, z out of the screen). The rear camera optical frame
used by VeriMap is image x right, y down, z forward. Device→camera
transform **version 2** accounts for screen rotation, because browsers
rotate camera frames to stay upright on screen: with screen angle θ (the
newest in-order `screen` sample, else 0),
`R_device_from_camera = Rz(−θ) · Rx(π) = [cos(θ/2), −sin(θ/2), 0, 0]`
(`[x, y, z, w]`), zero lever arm. θ = 0 is version 1's half turn about
device x; at θ = 90 image right is −device y and image down is −device x.
Reported orientations are
`T_enu_from_camera = T_enu_from_device · T_device_from_camera` and carry
`screen_angle_deg` and `screen_reported` (false: no `screen` sample yet,
portrait assumed). The angle in force when the orientation is processed is
used, not one interpolated to its `t_us`, so frames right around a rotation
can be mislabelled. Late `screen` samples are history only. When
`absolute` is false the yaw reference is arbitrary; the flag is passed
through and must not be read as a north heading.

### Motion

Motion samples are validated, counted, retained (512) and reported as a
rate (`motion_rate_hz`, from in-order samples). They are not integrated:
no dead reckoning.

## Binding and limits

`LiveIngest.push(messages: string[])` takes at most 256 raw messages
(`batch_too_large` refuses the whole batch) and returns one JSON
`LiveIngestEventDto`: `processed`, `accepted`, `duplicates`, `late`,
`rejected`, per-message `rejects` (`index`, `code`, `field`), a newly
chosen `anchor`, admitted `poses`, `pose_rejects`, the newest
`orientation`, committed `events`, and `status` (phase, anchor, counts,
tick, journal size, state hash, motion rate). Splitting a stream into
different batches produces the same state.

A full journal (200 000 events by default) stops processing with
`stopped: journal_full`; later batches are not processed. Nothing is
dropped silently.

## Bounded inbox

The desktop worker does not call `push` directly. It offers every message
to the session's bounded inbox as it arrives
(`LiveIngest.offer(messages)`, `LiveSession::offer`) and drains at most one
batch of 256 per worker task (`LiveIngest.drain()`, `LiveSession::drain`).
A drained batch is processed exactly like `push` and carries an `inbox`
object (`LiveInboxDto`). Slow processing therefore backs messages up in
Rust, where each message's meaning is known, not in a JavaScript queue.

The inbox holds at most `INBOX_CAPACITY` = 1024 messages (about 2 MiB of
text). A message over 2048 bytes is refused before queueing (`oversized`).
When the inbox is full, room is made in this order:

| Step | What leaves | Counter | Why it is acceptable |
| --- | --- | --- | --- |
| 1 | oldest queued motion sample, else the incoming one | `shed_motion` | motion is retained only; no scene state depends on it |
| 2 | oldest queued invalid message, else the incoming one | `shed_invalid` | it would only have been rejected |
| 3 | oldest queued orientation, if a newer queued or incoming orientation supersedes it | `coalesced_orientation` | only the newest attitude sets the bearing; a fix may pair with a later orientation, or none |
| 4 | the incoming message | `refused` | the inbox is full of hello, GPS, visibility, screen and unsuperseded orientation messages, which it never removes |

Every offered message is counted exactly once: `offered` = `queued` +
`drained` + the five loss counters (a unit and a property test check this).
`peak` is the highest queue length. `backlog_us` is how far processing is
behind in the phone's own `phone-perf` clock: the newest offered sample's
`t_us` minus the oldest queued sample's `t_us`. No desktop clock is
compared with it.

A refused GPS fix is a lost observation, not a lost committed event: the
inbox sits before the authority, and every committed event stays in the
journal. Committed events reach the viewer in order in each batch answer.

### Depth slot

Desktop depth frames ([live depth → map](live-depth-map.md)) do not enter the
message queue. The worker offers each one to a keep-only-latest depth slot
(`LiveIngest.offerDepth(frame)`, `LiveSession::offer_depth`). The frame is
parsed when offered, so the slot holds at most one bounded frame (or its
parse refusal). A newer frame replaces a waiting one, and the replaced frame
is counted in `depth_superseded`; it committed nothing.

`drain` processes the waiting frame only when no sensor message is queued,
so depth never delays a sensor batch, and the frame is fitted against the
nearest retained pose and orientation at frame time, using the screen
rotation in effect then. Processing is the same as
`push_depth`; the `depth` answer carries the same `inbox` object. The
counters satisfy `depth_offered` = `depth_drained` + `depth_superseded` +
(1 if `depth_pending`). Committed depth chunks stay in the journal and reach
the viewer in the answer that committed them; a full journal still stops the
session visibly (`journal_full`).

A frame can wait in the slot while sensor messages keep arriving faster than
one batch per task; it is then superseded by the next frame rather than fitted
late.

## Checks

- `cargo test -p verimap-protocol --lib live` — parser unit and property
  tests (NaN/Infinity, ranges, overflowing decimals, oversize, unknown
  kind, bad version, quaternion tolerance, arbitrary text).
- `cargo test -p verimap-sim --lib live` — sequencing, anchoring, ENU
  poses, pairing, camera transform, bounds, batching invariance, and a
  property test over arbitrary streams (balanced counters, determinism,
  monotone clock, journal replay equal to live state). The inbox tests
  check the shedding order, one-batch draining, the backlog and that every
  offered message is accounted for.
- The relative pose tests in both crates cover valid tracking, limited and
  lost samples, resets and rebasing, every refusal (`tracking_mismatch`,
  `unknown_source`, `out_of_order`, ranges, quaternion, sequence),
  outdoor (unplaced) samples, a pose outside the site, depth frames during
  a loss, and the [synthetic walk](../fixtures/live-relative-pose-v1/README.md).
- `cargo test -p verimap-geometry --lib geodesy` — ECEF/ENU fixtures
  including negative coordinates, and round-trip properties.
- `just live-replay` (part of `just test`) — native vs Node-hosted WASM
  outcomes for [the fixtures](../fixtures/live-sensors-v1/README.md),
  compared with `expected.json`. `just test-wasm` runs the same fixtures
  in headless Chromium.

## Desktop map

Run `just demo-lan <LAN-IP> live`, which builds the local Cesium and WASM
assets and starts `scripts/live-server.mjs` with the
[LAN certificate](demo-lan.md). Open `/live.html` on the host and
pair `/camera.html` on the phone. The **Map frame** selector chooses
**Indoor (local, no GPS)** (default) or **Outdoor (GPS)**, and the choice is
remembered in `localStorage`. Indoors the map starts at the phone, shows
an 8 m minimum view, and labels a relative (non-compass) camera bearing as
such; a GPS reference, if any, appears in the status. Outdoors the map waits
for an altitude and a horizontal accuracy of 20 m or better. Changing the
mode drains outstanding sensor messages, then starts a fresh ingest for
the same channel. The viewer transfers Rust's `status.phone` through
`LiveIngest.restorePhone` before replaying the hello and current screen
message. A later pause can still use a fix accepted before the switch.
The transfer itself never anchors or moves the new map. Phone messages
arriving during the switch wait in order, up to the 4096-message
transport limit. Desktop visual-odometry poses are not held for that
replay: they belong to the old session.

Each sensor channel gets its own worker and `LiveIngest` session.
The viewer forwards messages to the worker every 100 ms, or at once when
256 are waiting, without waiting for answers. The worker offers each post to
the [bounded inbox](#bounded-inbox). Each answer reports how many messages
the worker has taken off the transport (`acked`). If 4096 messages are posted
but not yet taken (`TRANSIT_LIMIT`; the worker is stalled, for example by a
slow WASM start), the viewer drops new messages and counts them as
`dropped (map worker stalled)`. Disconnect ends the session; its
[saved walk](#saved-walk) stays in the browser. No demo journal is changed.

Under the map status, an ingest line shows the queue length, capacity and
peak, every non-zero shed, coalesced, refused, oversized and dropped
count (or `no drops`), the phone-clock backlog when it is at least 50 ms,
messages in transit, and freshness: `map fresh` within 1 s of the last
worker answer, otherwise the age in seconds. Draw requests that arrive
while a frame is being drawn coalesce into one more draw of the newest
path, so every admitted pose is drawn.

The offline Cesium plan view follows the latest admitted position on a
north-up local grid. The mint line covers up to 128 fixes. The blue ring
shows horizontal 1σ. The gold line is the latest absolute optical bearing
and disappears for near-vertical, relative, or stale (>2 s) orientation.
The latest position is marked stale after 10 s. Ages use desktop receipt
time. Altitude is used in geodesy, then flattened for this view. There
are no remote imagery requests or reconstructed surfaces.

To check on loopback, run the server with address `127.0.0.1` and port
`4417`, then `node web/scripts/test-live-map.mjs`. The test sends fixture
messages over WebRTC and checks a rendered WebGL pixel, pose count, stale
heading and teardown. It also stalls a map worker by holding its WASM
download, floods 5000 messages (one fix per 100), and checks the visible
drop and shed counts and that all 41 fixes that reached the inbox are
drawn. Indoors it injects the synthetic relative pose walk on the desktop
(`injectRelativePose`) and over the data channel, and checks the
`Tracking lost` state, 19 relative poses 2.4 m from the start in segment
2, and the phone point drawn at the map centre after the move.

Indoors, the status line reads `Position assumed at start` until a relative
pose producer reports; then `Visual tracking (source) · N poses · d m from
start` (`Tracking limited` for limited samples), or `Tracking lost (source)
· position held, not moving`, with the segment once a reset has happened.
Before any position is available, an initial loss displays
`Tracking lost (source) · waiting for first position` without drawing a
point. The source is rendered as text.

## Saved walk

`live.html` keeps the latest live map in IndexedDB so a reload does not
lose it (issue #102). It is on by default and can be turned off with
**Save the live map in this browser** (remembered in `localStorage`). Replays
of a sensor recording are never saved. The database is `verimap-live` v1,
store `walk`, separate from the demo journal (`verimap`). It holds one
walk: key 0 is the head, keys 1… are batches.

What is saved follows the demo journal's approach (status.md, local
persistence): deterministic inputs plus the events Rust committed from
them. A batch is a list of map-worker drain steps, each the sensor batches
and depth frames offered since the previous drain and the scene hash after
the drain (the same `{offers, hash}` rows, with optional initial `phone`, as a
[map input recording](live-recording.md#verify-a-depth-map-offline)), plus
`LiveIngest.journalSince` for that batch, in the storage v1 record encoding.
The head records the walk ID, map frame, core build (`coreBuild()`), counts,
bytes, the final scene hash and the save time. The worker writes one batch at
a time; steps drained during a write go into the next one. Every write
checks, in the same `readwrite` transaction (`durability: 'strict'`), that
the stored head is the one it last wrote, so another tab cannot interleave.
The map panel's save line reports only completed transactions:
`Saved in this browser: N events · up to date` only while every drained step
is written, and `Saving…` with what is saved so far from the moment a drain
needs a write (the report is posted before that drain's answer is drawn).
Steps drained after the last completed write, for example in the moment
before a reload, are not saved; the line never says otherwise.

Failures are visible and stop saving: an IndexedDB error or a full quota
shows `NOT SAVED: <reason> Saved: …. Later changes are lost on reload.`,
since the previous commit is still in the slot, and the map keeps running as
an explicitly unsaved session. The 32 MiB budget (the recording limit) does
the same. A write refused because another tab changed the slot is different:
what this walk wrote may be gone, so the line says `NOT SAVED: The saved walk
changed in another tab. … Nothing from this map is saved in this browser`,
and the saved-walk panel re-reads the slot and describes what IndexedDB
holds now. If storage cannot be opened, new maps run labelled `Not saved`.

After a reload a stored walk is offered, never opened or replaced
automatically. **View saved walk** stops pairing and re-executes every step in a
fresh worker and `LiveIngest` (no input accepted). The store must hold
exactly the batches the head declares (the head's counts are bounded by the
32 MiB budget), and only those are read. Each batch's shape and string sizes
are checked before it is serialized or offered. Each drain must give the
saved scene hash and each batch the saved events, byte for byte, and the
re-executed drain, event, depth-frame and byte counts and final hash must
equal the head's, or the view stops with `Saved walk not restored`. A walk saved by a different core build
is refused, because its depth fusion may differ. The restored map is labelled
`Saved walk · read-only` with its scene hash. It cannot be continued: a new
pairing is a new phone source and `phone-perf` clock, which this session
contract cannot join to the old one (see [contract questions](#contract-questions)).
Until the person chooses **Keep saved walk** or **Discard saved walk** (asked
to confirm), a new live map is held in memory, labelled `Not saved yet`.
Discarding saves the held map from its start; keeping leaves the new map
unsaved. A map that starts before the slot has been read is held too, and
gets its decision whichever of the slot read and its first report comes
first. A discard checks, in its transaction, that the slot still holds
exactly the head this page read (for a damaged or unsupported head, the
same stored value), so a stale tab cannot discard a newer walk. Changing the map frame or pairing again on the page that saved a
walk starts a new walk that replaces it. That replacement waits until the
previous worker has drained its inbox and finished the matching IndexedDB
write, so the new walk starts from the durable head rather than racing the
old saver. **Download saved inputs** writes the
steps as a `verimap-map-inputs` v1 file for `replay-map-inputs.mjs`.

The saved-walk status describes the slot, not a claim from an earlier read.
A discard or a completed write announces the change on a `BroadcastChannel`
(`verimap-live-walk`); every page of this origin re-reads IndexedDB and
updates `#saved-walk-status`. The same re-read runs when the page is shown
again or focused, in case an announcement was missed. Discarding on the page
that is still saving stops that map claiming anything: the save line says
`NOT SAVED` and later drains are not written. A damaged head is compared by
contents (`equal()` in `live-walk-store.mjs`): Map and Set entries, typed
arrays and dates, not `String()` of the objects. A value whose contents
cannot be read (Blob, File, …) never equals another, so a discard is refused
rather than allowed on a guess.

Limits: restore re-executes the whole walk; there are no checkpoints, so a
walk near 32 MiB takes as long to restore as its depth frames take to fuse.
The saved data includes location and room layout in clear text in the
browser profile. `web/scripts/test-live-persist.mjs` (run like `test-live-map.mjs`) checks this in headless
Chromium: a synthetic depth scan is saved, reloaded and restored to the same
scene hash as the live map and its map input recording; a new map is held
until the earlier walk is discarded; with the origin's quota set to one byte
(CDP `Storage.overrideQuotaForOrigin`, before the page first opens
IndexedDB, since Chromium does not apply it to storage already in use) the
first write fails visibly and nothing is offered after a reload; and when
another tab discards the walk mid-walk, the next write is refused and both
panels stop claiming anything is saved. It also holds a write behind another
IndexedDB transaction to check the line says `Saving…` while new cells are
drawn, refuses heads with a false batch or depth-frame count, refuses a
stale tab's discard of a damaged head after another tab saved a new walk,
starts a map before the slot read completes, and replays the downloaded
saved inputs with `replay-map-inputs.mjs`. It also checks that a discard on
the saving page, or in another tab, updates every panel without a reload;
that an unannounced clear is seen when the page is shown again; and that a
walk positioned by the synthetic relative-pose fixture
(`fixtures/live-relative-pose-v1`) restores to the same scene hash and
trail. `web/scripts/test-live-walk-unit.mjs` (part of `pnpm test`) checks
`equal()`, `slot()` and `reconcile()`. Not tested
with a phone-paired real walk or in browsers other than Chromium.

## Depth frames

The live map worker offers desktop depth frames to the
[depth slot](#depth-slot) (`LiveIngest.offerDepth`). Before posting a frame
the viewer flushes pending sensor messages, including desktop relative
poses, to the same worker. It posts each frame at once unless two are
still on their way to a stalled worker
(`DEPTH_TRANSIT_LIMIT`); it then holds only the newest frame and counts the
ones it replaces as `depth frames superseded (map worker stalled)`. The ingest
line also shows the core's `depth frames superseded` count and `depth frame
waiting` while the slot is full. `LiveIngest.pushDepth(frameJson)` still
processes one frame directly and returns a `depth` event. See
[live depth → map](live-depth-map.md).

To capture a walk once and replay it without a phone, see
[live-recording.md](live-recording.md).

## Walk export

**Download walk for the Map app** under the live map asks the worker for
`LiveIngest.exportWalk()`. The Rust session writes the file
(`verimap_sim::live::LiveSession::export_walk`); the page only saves it,
as `verimap-walk-<time>.txt`, and shows the chunk count and scene hash
(`state_hash`) it was written at. It follows the
[demo session file](protocol.md) layout: one manifest line,
`VeriMap-walk/1 site=live-phone schema=<event schema> camera_transform=<n>
asset=walk.jsonl bytes=<n> sha256=<hex>`, then the asset, one JSON record per
line:

1. `{"Walk":{...}}`: the scene frame (`SiteDto`: the nominal 0°, 0° anchor
   indoors, the first accurate fix outdoors), how it was anchored, and how many
   earlier poses were dropped.
2. `{"Pose":["<tick>",x_mm,y_mm,z_mm]}`: admitted phone positions in order,
   the newest 4,096 (`WALK_TRAIL_LIMIT`). Poses are not scene events, so they
   are kept beside the journal.
3. `{"Event":{...}}`: every committed event in sequence, in the strict
   `CommittedEventDto` encoding the gateway journal uses (protocol.md).

Nothing is regenerated on import, because a live walk has no pinned
simulator. The file holds no video, depth image, raw GPS, motion or
orientation sample, and no indoor georeference. It does hold the walk's
positions, the anchor (a real location in GPS mode) and the mapped room
layout. The warning stays beside the button even if export fails. A session
that is not anchored yet cannot be exported.

In the Map app, **Open live walk** (Session panel) reads the file as strict
UTF-8 up to 32 MiB and sends it to the core as a capture. The core checks the
size, the manifest digest, a 256 KiB line bound, that the header comes first
and once, the fixed live site bounds and every pose's position and order.
Before building checkpoints it accepts at most 200,000 events, limited to
clock advances and `phone-live-depth` observations of at most 4,096 distinct
in-site chunks. Replacements of the same chunk use one slot. The core then
rebuilds the journal with `Authority::restore`, so every event passes the
shared reducer in sequence. Poses must be reachable by the restored clock.
Fixes in the same tick retain admission order, with the last fix giving the
camera position. A failed **Open live walk** leaves the current capture and
its state hash unchanged. The walk opens
read-only like a [phone capture](phone-replay.md): scrub, step, inspect and
compute the state hash. It is in memory only. The Session panel names the
frame and the observation sources in the journal (`phone-live-depth`
chunks), and the map draws the trail up to the shown tick as a cyan line
(the newest 512 points per update). The walk's scene coordinates are drawn at
the Map app's own site anchor; the walk's GPS anchor is not used to place it.

`node web/scripts/test-live-walk-export.mjs` (with the live server as
above) maps a synthetic room in `live.html`, downloads the walk, opens it in
the Map app on the same server and checks the same chunk count, the same
state hash, the provenance, the warning after an export failure and that
changing one byte leaves the previously opened walk intact on refusal.

## Contract questions

- Re-hello: a reconnect or page reload cannot continue a session, because
  nothing says whether `t_us` keeps its origin. A stream epoch (or a rule
  that `source` is regenerated per page load) would allow resumption.
  If the same session stays up and already accepted samples are sent
  again, they are duplicates and do not change the scene.
- Samples whose `t_us` precedes the hello are refused; the phone should
  send the hello before forwarding any sample captured earlier.
- `heading_deg` and `speed_mps` are retained but unused.
