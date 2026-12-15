# Architecture

Follow a marker from the map to replay:

1. React collects a label and a map position. The browser sends the command across the worker boundary using the versioned `verimap-protocol` types.
2. The worker runs the Rust core through `verimap-wasm`. The domain validates the edit and records accepted changes in the session journal. The simulator supplies synthetic observations through a separate input path.
3. The Cesium adapter draws the resulting scene. Changing the camera changes the view. Placing a marker changes scene state.
4. Seeking reconstructs an earlier scene from the journal, using a checkpoint when available. Event sequence distinguishes edits made at the same tick.

## Coordinates and time

A local position of (10, −4, 0) metres is ten metres east and four south of the anchor on the ground plane. Keep the frame attached to each position. Acquisition time describes when a sensor observed something, while delivery can happen later. See the [coordinate conventions](https://github.com/r0whammer/verimap/blob/main/docs/coordinates.md).

## Verification boundary

The domain uses a small Rust kernel. Charon and Aeneas translate production kernel code into a Lean model. The [proof inventory](https://github.com/r0whammer/verimap/blob/main/proofs/inventory.toml) and [verification notes](https://github.com/r0whammer/verimap/blob/main/docs/verification.md) describe the checked properties and assumptions. Rendering and sensor accuracy remain outside those proofs.

Read the decisions on the [toolchain](https://github.com/r0whammer/verimap/blob/main/docs/adr/0001-toolchain.md) and [phone camera inputs](https://github.com/r0whammer/verimap/blob/main/docs/adr/0002-phone-camera-first.md). Check [implementation status](https://github.com/r0whammer/verimap/blob/main/docs/status.md) before documenting a planned feature.
