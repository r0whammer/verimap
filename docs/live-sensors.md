# Live phone sensors (contract v1)

`camera.html` sends motion, orientation and GPS to the paired `live.html`
viewer over a WebRTC data channel next to the video. The video never depends
on sensors: a missing, denied or failing sensor is reported on the phone page
and the stream continues.

The [live map](live-ingest.md#desktop-map) uses a separate in-memory Rust
session. It leaves the demo journal untouched.

The desktop panel reports phone-source health as `healthy`, `degraded` or
`missing`. Health uses desktop receipt age for orientation and motion, plus
messages rejected in the last ten seconds. GPS is optional indoors. Sample times stay on the
phone's `phone-perf` clock and are never compared with the desktop clock.

Code: [`live-sensors.mjs`](../web/public/live-sensors.mjs) (phone collector,
sender, quaternion conversion),
[`live-sensors-view.mjs`](../web/public/live-sensors-view.mjs) (desktop
validator, statistics, panel), [`live-peer.mjs`](../web/public/live-peer.mjs)
(channel setup).

## Channel

- Label `verimap-sensors`, default options (reliable, ordered).
- The phone creates it **before** `createOffer()` so the single non-trickle
  offer carries it. The desktop never sends on this channel. A separate
  [clock channel](live-frames.md#frame-clocks) handles timing probes.
- One text JSON message per `send`, at most **2048 bytes** UTF-8. Binary
  messages are invalid.

## Messages

All messages have `"v":1` and a `kind`. u64 values (`seq`, `t_us`,
`fix_unix_ms`, `wall_unix_ms`) are decimal strings without sign or leading
zeros (`"0"` or `[1-9][0-9]*`), at most 2^64−1, so JavaScript `Number` never
rounds them. Every listed field is required, including those whose value may
be `null`; the desktop rejects missing and extra fields.

```json
{"v":1,"kind":"hello","source":"<32 lowercase hex>","clock":"phone-perf","wall_unix_ms":"…","t_us":"…","ua":"…"}
{"v":1,"kind":"gps","seq":"…","t_us":"…","fix_unix_ms":"…","lat_deg":n,"lon_deg":n,"alt_ellipsoid_m":n|null,"h_acc_m":n,"v_acc_m":n|null,"heading_deg":n|null,"speed_mps":n|null}
{"v":1,"kind":"orientation","seq":"…","t_us":"…","absolute":bool,"quat_xyzw":[x,y,z,w]}
{"v":1,"kind":"motion","seq":"…","t_us":"…","accel_mps2":[x,y,z]|null,"accel_incl_gravity_mps2":[x,y,z]|null,"gyro_rps":[x,y,z]|null,"interval_ms":n}
{"v":1,"kind":"screen","seq":"…","t_us":"…","angle_deg":0|90|180|270}
{"v":1,"kind":"visibility","seq":"…","t_us":"…","state":"paused"|"resumed"}
```

`screen` was added to v1 on 2026-12-15 as an additive kind; a receiver
built before it rejects it as `unknown_kind`, so update the Rust ingest and
the desktop page together.

`relative_pose` (added 2026-12-18, also additive) is not sent by
`camera.html`. It carries an external relative pose product with its own
source and sequence; see
[live ingest](live-ingest.md#relative-pose). The desktop sensor panel does
not validate or count it (it lists one as an unknown kind); the Rust ingest
on the map path does. In indoor mode a `lost` report is visible even before
the first position. Depth placement pauses for captures during loss and
resumes at the next admitted pose. A refused reset or recovery leaves
tracking unchanged. Outdoor GPS placement is independent of these reports.
Relative poses injected on the desktop reach the map worker before any
depth frame offered after them.

### hello

Sent first on every stream, once. `source` is 128 random bits from
`crypto.getRandomValues`, new for each stream. `wall_unix_ms` is `Date.now()`
read immediately after the `performance.now()` that gave `t_us`, so the pair
records the phone-perf origin against the phone's wall clock (no claim that
the phone wall clock is synchronised with anything). `ua` is
`navigator.userAgent` truncated to 200 Unicode code points (not UTF-16 code
units, so a truncated string never contains a lone surrogate).

### Hiding and resuming a paired phone

`visibility` is an additive v1 kind. Update both pages and the WASM together.
The phone disables its video track, stops sensor collection and sends
`paused` when hidden. On return it sends `resumed` before enabling video
and restarting the sensors, including a new screen reading when available.
Both transitions use the existing source, sequence and phone clock. They
bypass motion and orientation throttling. A failed transition send ends
the session. Hiding during local recording still stops recording, and
leaving the page still ends the call.

The viewer shows **Phone paused** when the map worker reports an accepted
pause in `status.phone.visibility`. It displays Rust's `gap_us` in whole
milliseconds after an accepted resume. A refused resume leaves the banner
paused. If the worker inbox refuses a visibility message, the viewer shows
**Map stopped** even if video is playing. The sensor panel counts wire
traffic separately from these map decisions. The gap measures elapsed
phone performance time, which may exclude device sleep.
Some browsers can suspend the page before it sends anything or terminate
the connection while locked. Pair again if the call ends.

Rust requires alternating transitions starting with `paused`, advancing
sequence numbers and nondecreasing transition times. Samples while paused,
or stamped at or before resume, are refused (`visibility_conflict`). A GPS fix whose
`fix_unix_ms` is at or before the newest fix accepted before the pause is
also refused, so a cached position delivered after resume with a fresh
`t_us` cannot move the pose. The sender applies the same comparison to
the greatest fix timestamp it successfully sent before the pause and
ignores callbacks from stopped watches. The location provider's clock can
differ from `Date.now()`. Only fix timestamps are compared, so a provider
clock that steps backwards must pass the old fix time before GPS resumes.
The scene, anchor and trail survive. Motion timing, orientation and screen
history restart. Depth needs fresh orientation and, outdoors, a fresh GPS
pose. Both waiting and delayed depth frames are refused while paused or
when their capture time minus clock uncertainty is at or before resume.
This relies on the reported capture estimate and uncertainty. Indoors a
[relative pose](live-ingest.md#relative-pose) follows the same time fence,
and depth after resume uses neither a pre-pause relative pose nor the
assumed origin once relative poses have moved the trail.

### Sequencing

`seq` starts at `"0"` for the first message after `hello` and increases by 1
for each message of any kind **actually sent**. Samples dropped or throttled on
the phone never get a number. On the reliable ordered channel the desktop
should therefore see no gaps; a gap means lost or reordered transport. The
desktop rejects a message before `hello`, a repeated `hello` with the same
`source`, and a `seq` lower than the next expected value (duplicate or
stale). A `hello` with a new `source` starts a new stream and resets the
statistics.

## Clocks

- `phone-perf`: integer microseconds since the page's `performance.timeOrigin`,
  `Math.round(ms * 1000)`. Monotonic within one page load. It is **not**
  `timeOrigin + now()` (timeOrigin is wall-clock based). Compare it with
  desktop times only after an explicit conversion using the current stream's offset.
- Motion and orientation `t_us` come from the DOM event's `timeStamp`, which
  shares the `performance.now()` origin in current browsers. If it is missing,
  non-positive, more than 1 s ahead of `performance.now()` or more than 60 s
  behind (an old epoch-based implementation), the sender uses
  `performance.now()` at handling instead.
- GPS `t_us` is `performance.now()` when the callback ran. `fix_unix_ms` is the
  position's own `timestamp` (Unix ms from the geolocation provider), rounded.
- A GPS fix that arrives before the channel opens is held (latest only) and
  sent right after `hello` with its original `t_us`. `t_us` is therefore not
  guaranteed to increase in `seq` order across kinds.
- Ages and stale state on the desktop use the desktop's own
  `performance.now()` at receipt.

## Frames and units

- **Device frame** (W3C): x to the right of the screen, y up along the
  screen (toward the top edge), z out of the screen toward the user.
- **ENU**: x east, y north, z up.
- `quat_xyzw` is `T_enu_from_device`: rotating a device-frame vector by it
  gives the same vector in ENU. Computed from the W3C intrinsic Z-X'-Y''
  angles as `q = qz(alpha) ⊗ qx(beta) ⊗ qy(gamma)` (Hamilton product, the
  matrix `Rz(α)·Rx(β)·Ry(γ)`), normalised, sign chosen so `w ≥ 0`.
  - `absolute:true`: from `deviceorientationabsolute`, or a
    `deviceorientation` event with `absolute === true`. Yaw is referenced to
    north. Compass heading of the top edge is `360° − alpha`.
  - `absolute:false`: from `deviceorientation`. Yaw reference is arbitrary;
    only roll and pitch relative to gravity are meaningful. Once an absolute
    event has been seen on a stream, relative events are ignored.
  - Checked in `web/scripts/test-live-sensors-unit.mjs`: (0,0,0) is identity;
    alpha 90 puts the top edge west; beta 90 puts the top edge up and the
    screen south; gamma 90 puts the right edge down; alpha 90 + beta 90 puts
    the screen east; arbitrary angles match the explicit matrix columns.
- `motion` vectors are in the device frame. `accel_mps2` excludes gravity,
  `accel_incl_gravity_mps2` includes it (m/s²). `gyro_rps` is the DOM
  `rotationRate` converted from deg/s to rad/s and reordered: `[beta, gamma, alpha]`
  = rotation about `[x, y, z]`. A vector is `null` if the browser
  gives any of its components as `null`; a motion event with all three `null`
  is not sent. `interval_ms` is the DOM `interval` when it is in (0, 1000],
  otherwise the gap since the previous motion event; with neither, the
  sample is skipped.
- `gps`: WGS84 degrees. `alt_ellipsoid_m` is Geolocation `altitude`, which
  the W3C spec defines as height above the WGS84 ellipsoid; whether every
  browser follows that (rather than mean sea level) is **not verified**.
  `h_acc_m`/`v_acc_m` are 95 % confidence radii per the spec. `heading_deg` is
  clockwise from true north, `null` when stationary or unknown (the API's
  `NaN`). `speed_mps` is ground speed.
- `screen`: the W3C `screen.orientation.angle` (or legacy
  `window.orientation`), snapped to 0, 90, 180 or 270: how far the screen
  content is rotated from the device's natural (portrait) orientation; 90 is
  landscape with the phone turned counter-clockwise. Browsers rotate camera
  frames with the screen, so this fixes the image axes relative to the
  device frame (camera transform version 2 in [live ingest](live-ingest.md)).
  Sent after the hello and on every change; never throttled or dropped (held
  like GPS until the channel opens). With auto-rotate off the angle stays 0
  and frames stay portrait, which is still consistent. Not yet verified on a
  real phone that Chrome/Vanadium rotate the WebRTC frames exactly with
  this angle.

## Rates and bounds (phone)

| Rule                  | Value                                                                     |
| --------------------- | ------------------------------------------------------------------------- |
| Motion cap            | 60 Hz nominal (minimum spacing 15.67 ms)                                  |
| Orientation cap       | 30 Hz nominal (minimum spacing 32.33 ms)                                  |
| GPS                   | as delivered by `watchPosition`, never throttled                          |
| Drop motion when      | `bufferedAmount` > 64 KiB                                                 |
| Drop orientation when | `bufferedAmount` > 256 KiB                                                |
| GPS, hello, visibility | never dropped for back-pressure                                           |
| Message size          | > 2048 bytes is not sent (counted)                                        |
| Sensor detection      | no usable event after 4 s → "No motion sensors" / "No orientation sensor" |

The minimum spacing is one period minus 1 ms so a device firing at exactly
the cap is not throttled by timestamp jitter. Throttled samples (`throttled`),
back-pressure drops (`dropped`), samples before the channel opened
(`notOpen`), oversize messages and `send` exceptions are counted separately
in the sender's `stats`. The phone page shows drops and send errors.
Geolocation uses `enableHighAccuracy: true`, `maximumAge: 0`, `timeout:
30000`.

## Validation and display (desktop)

Every message is checked before use; a failure increments `rejected` with a
reason and never changes the displayed values.

These bounds mirror `verimap-protocol::live` ([live ingest](live-ingest.md)),
which is authoritative; the desktop panel's checks only keep the display
honest.

| Field                 | Accepted                                          |
| --------------------- | ------------------------------------------------- |
| message               | text, ≤ 2048 UTF-8 bytes, JSON object             |
| `v`                   | exactly `1`                                       |
| `kind`                | `hello`, `gps`, `orientation`, `motion`, `screen`, `visibility` |
| fields                | exactly the set for the kind                      |
| u64 strings           | as above                                          |
| `source`              | 32 lowercase hex digits                           |
| `clock`               | `phone-perf`                                      |
| `ua`                  | string, ≤ 200 code points                         |
| `lat_deg` / `lon_deg` | [−90, 90] / [−180, 180]                           |
| `alt_ellipsoid_m`     | null or [−12 000, 100 000]                        |
| `h_acc_m` / `v_acc_m` | (0, 10 000] / null or (0, 10 000]                 |
| `heading_deg`         | null or [0, 360)                                  |
| `speed_mps`           | null or [0, 500]                                  |
| `quat_xyzw`           | 4 finite numbers, \|‖q‖ − 1\| ≤ 1e-3              |
| accel vectors         | null or 3 finite numbers, ‖v‖ ≤ 200               |
| `gyro_rps`            | null or 3 finite numbers, ‖v‖ ≤ 50                |
| `interval_ms`         | (0, 1000]                                         |

The panel under the video shows, per kind, the latest value, the receive rate
over the last 2 s, the time since the last valid sample, and `STALE` (text,
not colour alone) after 10 s for GPS and 2 s for orientation and motion. A
channel row shows open/closed, accepted, rejected and lost (sequence gaps).
All values are written with `textContent`.

## Known limits

- The hello's `t_us` is the sender's creation time, before any sensor
  starts; a sample timestamped earlier is not sent (counted as `early`),
  because the Rust ingest refuses it as `before_hello`. Motion without a
  usable browser `interval` uses the gap since the previous event; the first
  such sample is skipped rather than sent with an invented interval.

- The desktop cannot see the phone's back-pressure drops: v1 has no stats
  message and dropped samples consume no `seq`. They are shown on the phone.
- Tested in Chromium only (two headless pages on loopback with synthetic DOM
  sensor events and emulated geolocation). Real phone sensors, permissions,
  `timeStamp` behaviour and altitude datum are unverified.
- No calibration or bias estimation. Clock alignment
  alone cannot establish the accuracy of a browser's exposure timestamp.
