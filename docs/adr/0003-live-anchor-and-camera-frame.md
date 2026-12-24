# ADR 0003: Live phone anchor policy, clock and camera frame

Date: 2026-12-15. Status: **superseded** by
[ADR 0005](0005-room-scanning-stack.md) on 2026-12-24. The live pages still
work this way until [#170](https://github.com/r0whammer/verimap/issues/170)
removes them.

## Context

Live phone streams (contract v1, docs/live-ingest.md) deliver GPS fixes
anywhere on Earth, timestamps on the phone's own monotonic clock, and
device attitude in the W3C device frame. The scene needs an immutable
WGS84 anchor and a scene clock, and future detections need
a defined camera frame.

## Decision

- **Anchor.** A live session uses either a configured anchor or the first
  newest GPS fix with an ellipsoidal altitude, horizontal 95 % accuracy
  ≤ 20 m and |latitude| ≤ 85°. The anchor is recorded with its fix
  sequence, time and accuracies and never moves. Before it exists, fixes
  are unresolved. The live site spans ±1 km horizontally and −200 m to
  +300 m vertically; leaving it refuses poses rather than re-anchoring.
- **Clock.** The live scene clock is the bound source's `phone-perf`
  clock, `tick = (t_us − hello.t_us) div 100 ms`. One session binds one
  source; a different hello needs a new session. No other clock is
  compared with it.
- **Camera frame, version 1.** `R_device_from_camera = [1, 0, 0, 0]`
  (`[x, y, z, w]`): camera x right = device x, camera y down = −device y,
  camera z forward = −device z (rear camera). Zero lever arm. Changing it
  bumps `CAMERA_TRANSFORM_VERSION`.
- **Camera frame, version 2 (amendment, 2026-12-15).** Browsers rotate
  camera frames with the screen, so the phone sends a `screen` message with
  the W3C screen angle θ and `R_device_from_camera = Rz(−θ) · Rx(π)`
  (`[cos(θ/2), −sin(θ/2), 0, 0]`); θ = 0 equals version 1. The newest
  in-order angle applies; θ defaults to 0 until one arrives, and the
  orientation output says whether it was reported.
- **Local frame (amendment, 2026-12-16).** Indoors there is often no usable
  GPS, so a third policy, `Local`, needs none. The scene frame's origin is
  where the phone started; ENU axes keep their meaning only as far as the
  orientation is absolute. `SiteFrame` still requires a WGS84 anchor, so
  the session uses a nominal 0°, 0°, 0 m anchor labelled
  `origin: local_nominal`; it gives the renderer a frame and must never be
  read as a location. The first in-order sample after the hello places one
  pose at the origin with `source: assumed_origin` and an assumed 1σ of
  0.5 m (`ASSUMED_ORIGIN_SIGMA_M`). No position is measured or
  dead-reckoned: motion is not integrated, and walking is not tracked until
  a visual-odometry or external pose product supplies positions through
  the normalizer. A GPS fix meeting the threshold is recorded once as the
  session's `georeference` (`origin: first_fix`) and never moves poses;
  fixes in local mode never count as unresolved. Local mode is the
  desktop viewer's default; the first-fix policy is unchanged and remains
  the native default so recorded fixtures keep their meaning.

## Consequences

- A walk beyond 1 km from the anchor needs a new session or a later
  re-anchoring design; the 20 m threshold trades start-up time for anchor
  quality and can be revisited with field data.
- Lens offset (a few centimetres on a Pixel 7) and per-device calibration
  are not modelled. Screen rotation is modelled from version 2, assuming
  the browser rotates WebRTC frames exactly with the screen angle; that is
  unverified on a real phone.
- In local mode, positions are only an assumption until visual tracking
  exists; a rotate-in-place scan is the supported indoor case. Linking the
  local frame to the georeference (a yaw and offset) is future work.
- Pose uncertainty uses the browser's 95 % accuracies as circular normal
  radii; this is an assumption about browser semantics, not a calibration.
