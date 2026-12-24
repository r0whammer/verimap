# Architecture

## Planned

A scan will pass through five steps:

1. The phone records frames, positions and depth, and shows which surfaces still need a look.
2. The recording goes to the PC when it is reachable.
3. The PC runs separate, pinned 3D tools on the recording.
4. Rust checks the result and accepts it completely or not at all.
5. The same Rust app shows the room on both devices.

None of this exists yet. The [stack decision](https://github.com/r0whammer/verimap/blob/main/docs/adr/0005-room-scanning-stack.md) has the reasons and the open trials.

## The old demo

The code that runs today is [being removed](https://github.com/r0whammer/verimap/blob/main/docs/status.md#what-is-being-removed). Follow a marker from the map to replay:

1. React collects a label and a map position. The browser sends the command across the worker boundary using the versioned `verimap-protocol` types.
2. The worker runs the Rust core through `verimap-wasm`. The domain validates the edit and records accepted changes in the session journal. The simulator supplies synthetic observations through a separate input path.
3. The Cesium adapter draws the resulting scene. Changing the camera changes the view. Placing a marker changes scene state.
4. Seeking reconstructs an earlier scene from the journal, using a checkpoint when available. Event sequence distinguishes edits made at the same tick.

## Coordinates and time

A local position of (10, −4, 0) metres is ten metres east and four south of the anchor on the ground plane. Keep the frame attached to each position. Acquisition time describes when a sensor observed something, while delivery can happen later. See the [coordinate conventions](https://github.com/r0whammer/verimap/blob/main/docs/coordinates.md).

## Verification boundary

The domain uses a small Rust kernel. Charon and Aeneas translate production kernel code into a Lean model. The [proof inventory](https://github.com/r0whammer/verimap/blob/main/proofs/inventory.toml) and [verification notes](https://github.com/r0whammer/verimap/blob/main/docs/verification.md) describe the checked properties and assumptions. Rendering and sensor accuracy remain outside those proofs.

Read the decision on the [toolchain](https://github.com/r0whammer/verimap/blob/main/docs/adr/0001-toolchain.md). Check [implementation status](https://github.com/r0whammer/verimap/blob/main/docs/status.md) before documenting a planned feature.
