# Live sensor fixtures (contract v1)

Small data-channel streams for `verimap_sim::live::LiveSession`
(docs/live-ingest.md). Each line of a `.jsonl` file is one message, in
arrival order, pushed as one batch to a session using the default
first-fix anchor policy.

- `valid.jsonl`: one source at the Synthetic Site Alpha coordinates.
  Two fixes cannot anchor (45 m accuracy; no ellipsoidal altitude), the
  third anchors the scene, then a north-east pose paired with an
  orientation, an exact duplicate, a late fix and orientation (history
  only), a south-west pose below the anchor (negative ENU on every axis),
  a fix about 1.1 km north whose pose the 1 km live site refuses, then a
  landscape screen angle (90°) and an orientation whose camera rotation
  uses it.
- `invalid.jsonl`: a sample before the hello, then one example of each
  reject code. The last line is a screen angle of 45°. Lines 1, 2 and 16 are valid so that sequencing rejects
  (conflicting duplicate, outside window) have something to conflict with.
- `expected.json`: the `LiveIngestEventDto` each file produces. Rust
  (`cargo test -p verimap-sim --lib live`), Node-hosted WASM
  (`just live-replay`) and Chromium WASM (`just test-wasm`) all compare
  against it. Regenerate after a deliberate behavior change with
  `cargo run -q -p verimap-wasm --example live_replay` and review the diff.
