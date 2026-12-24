# Architecture

## Planned

A scan will pass through five steps:

1. The phone records frames, positions and depth, and shows which surfaces still need a look.
2. The recording goes to the PC when it is reachable.
3. The PC runs separate, pinned 3D tools on the recording.
4. Rust checks the result and accepts it completely or not at all.
5. The same Rust app shows the room on both devices.

None of this exists yet. The [stack decision](https://github.com/r0whammer/verimap/blob/main/docs/adr/0005-room-scanning-stack.md) has the reasons and the open trials.

## What runs today

A browser prototype that is [being removed](https://github.com/r0whammer/verimap/blob/main/docs/status.md#what-is-being-removed). Follow a phone's position from the sensor to the map:

1. `camera.html` on the phone streams video and sensor messages to `live.html` on the PC over WebRTC. A small Node server only introduces the two.
2. A worker passes the messages to `LiveIngest` in `verimap-wasm`. Rust checks each one and records accepted changes in the session journal.
3. The page draws the resulting positions and surfaces with Cesium. It decides nothing about them.
4. The page saves the inputs and the journal in the browser. After a reload it replays the inputs and compares the result with the journal.

Rust also keeps the rules for markers, lines, areas and undo in `verimap-domain`. No screen uses them until the new app does.

## Coordinates and time

A local position of (10, −4, 0) metres is ten metres east and four south of the anchor on the ground plane. Keep the frame attached to each position. Acquisition time describes when a sensor observed something, while delivery can happen later. See the [coordinate conventions](https://github.com/r0whammer/verimap/blob/main/docs/coordinates.md).

## Verification boundary

The domain uses a small Rust kernel. Charon and Aeneas translate production kernel code into a Lean model. The [proof inventory](https://github.com/r0whammer/verimap/blob/main/proofs/inventory.toml) and [verification notes](https://github.com/r0whammer/verimap/blob/main/docs/verification.md) describe the checked properties and assumptions. Rendering and sensor accuracy remain outside those proofs.

Read the decision on the [toolchain](https://github.com/r0whammer/verimap/blob/main/docs/adr/0001-toolchain.md). Check [implementation status](https://github.com/r0whammer/verimap/blob/main/docs/status.md) before documenting a planned feature.
