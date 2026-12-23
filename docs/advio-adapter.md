# ADVIO phone recording adapter

Issue #30 needs one phone-compatible recorded dataset through the live
sensor adapter. No consented Pixel 7 walk is available on this machine, so
this adapter uses [ADVIO](https://github.com/AaltoVision/ADVIO) set 20: an
outdoor iPhone walk with GPS, IMU, ARKit poses and camera frames.

ADVIO is published under CC BY-NC 4.0. Cite Cortés, Solin, Rahtu and
Kannala, *ADVIO: An authentic dataset for visual-inertial odometry*,
ECCV 2018. Keep the downloaded set and any converted recording off GitHub.
The committed fixture in `fixtures/advio-mini/` uses fictional Synthetic
Site Alpha coordinates only.

## Convert and replay

```sh
# Download once, outside the repository
curl -L -o /tmp/advio-20.zip https://zenodo.org/record/1476931/files/advio-20.zip
# then unzip and:
node web/scripts/advio-to-live-recording.mjs /path/to/advio-20/iphone /tmp/advio-20.jsonl
cargo run -q -p verimap-sim --example live_recording -- /tmp/advio-20.jsonl
```

The converter writes the existing `verimap-live-recording` format. Replay
uses the same `LiveSession` path as a paired phone. Transport parsing stays
outside the domain crate.

## Assumptions

- **Clock.** ADVIO timestamps are seconds on one shared device clock. They
  become `t_us` on `phone-perf`. The CSV files have no Unix time, so
  `wall_unix_ms` and `fix_unix_ms` are a documented placeholder epoch plus
  the same offset. Those wall values are never compared with `t_us`.
- **Frames.** GPS latitude and longitude are WGS84 degrees. CoreLocation
  altitude is not surveyed ellipsoidal height; the adapter still places it
  in `alt_ellipsoid_m` and records that limitation. Horizontal accuracy is
  CoreLocation's reported radius, which VeriMap treats as the live
  contract's `h_acc_m`.
- **Orientation.** ARKit quaternions are stored as `w,x,y,z` and converted
  to `[x,y,z,w]`. ARKit yaw is not ENU, so `absolute` is false. GPS poses
  do not need that quaternion.
- **Motion.** Accelerometer samples are paired with the nearest gyroscope
  sample within 20 ms. Values whose magnitude exceeds 4 are treated as
  m/s²; otherwise they are treated as g and scaled by 9.80665.
- **Video.** `frames.mov` is the camera recording. This adapter replays
  sensor messages only. It does not claim a reconstructed surface from
  ADVIO video.
- **Pixel.** ADVIO also has Pixel ARCore poses. This first path uses the
  iPhone GPS/IMU/ARKit streams, which match the phone-compatible contract.

## Replay, 2026-12-22

ADVIO set 20 converted to 49,420 live messages (1 hello, 301 GPS, 18,151
orientation, 30,967 motion) covering 302.6 s. Native first-fix replay was
deterministic. The scene anchored on the first fix with horizontal
accuracy 10 m, admitted 298 GPS poses, left 3 early fixes unresolved, and
ended at state hash `592c8e76ec154302`. The last admitted pose was about
16 m from the anchor. No messages
were rejected. What grows here is the pose track: no surface or entity is
reconstructed, because the video is not used.

A Pixel 7 walk from #31 remains the preferred private capture. Do not
commit that recording.
