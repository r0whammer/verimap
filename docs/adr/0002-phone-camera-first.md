# ADR 0002: Phone camera + GNSS/IMU first; defer LiDAR

Date: 2026-12-14. Status: **superseded** by
[ADR 0005](0005-room-scanning-stack.md) on 2026-12-24. The simulator, the
entity tracks and the surface chunks described here are being removed.

## Context

The original M2 path treated a simulated LiDAR-like scan source as a primary
way to fill reconstructed surface chunks. The product owner does not expect
LiDAR hardware soon. The intended real-world path is a phone: recorded or
streamed camera video plus GPS (GNSS) and motion telemetry, with the 2D/3D
scene growing as more observations arrive.

Entity/chunk wire contracts are already sensor-agnostic. Pose simulation and
the chunk model exist. What must change is **priority and the preferred
observation path**, not the store's meaning of a chunk or track.

## Decision

- **Primary sensing path:** camera frames (synthetic first, then phone
  recorded/streamed video) plus platform pose from GPS and motion/IMU
  telemetry (simulated or device). Surface and entity updates come from
  camera-derived observations and documented pose, not from LiDAR returns.
- **LiDAR is deferred.** Keep the adapter seam and optional later source.
  Do not schedule simulated LiDAR (#4) or LiDAR-shaped work ahead of the
  phone-camera path. Treat dense point previews as optional visualization
  for any depth-bearing source, not a LiDAR prerequisite.
- **Domain boundary unchanged.** VeriMap remains mapping and visualization.
  Do not implement full SLAM, VIO, or photogrammetry inside the domain
  crate just to animate the UI. External estimators may supply pose and
  map/chunk products through the same adapter and normalization path;
  assumptions (calibration, clock domains, frames) stay explicit.
- **M2 exit condition** is pose + camera-like observations driving bounded
  chunk reconstruction (and the related UI/edit/debug work), without
  requiring LiDAR-like returns.
- **M5** targets a phone-compatible recorded session (video + GNSS/IMU or
  derived pose) before a LiDAR or other specialty sensor.

## Consequences

- Issue #4 moves to later priority (P3 / backlog); M5 phone/real-data issues
  are reframed away from "pose, camera, or LiDAR" as equal choices.
- Simulation should propose chunk updates from camera-side measurements
  (for example depth when available, or an explicit synthetic depth/map
  product), so the demo still *reveals* the scene without marking ground
  truth as reconstructed. Track that M2 work as #65 (not #4).
- Rendering of chunks (#6) stays on the critical path; optional dense point
  previews (#7) are no longer gated on LiDAR.
