# Code reference

Start with the behavior you want to change. Each link opens the Rust reference built from this checkout, including private modules and functions. Use **Source** to read the implementation or press **S** to search across crates.

Much of this code is old and is [being removed](https://github.com/r0whammer/verimap/blob/main/docs/status.md#what-is-being-removed). The kernel, the geometry and the annotation rules stay.

| If you're changing… | Start here |
| --- | --- |
| What the live page calls | [verimap-wasm](api/verimap_wasm/index.html) |
| JSON messages, size limits or schemas | [verimap-protocol](api/verimap_protocol/index.html) |
| Simulated sensors, noise and time | [verimap-sim](api/verimap_sim/index.html) |
| Validation, tracking, edits or replay | [verimap-domain](api/verimap_domain/index.html) |
| Integer guards and verified transitions | [verimap-kernel](api/verimap_kernel/index.html) |
| Coordinate frames and rigid transforms | [verimap-geometry](api/verimap_geometry/index.html) |

## Trace one sensor message

1. Start at `web/public/live-map.mjs`. Follow the message through `web/public/live-map-worker.mjs` to [LiveIngest](api/verimap_wasm/struct.LiveIngest.html), whose `offer` and `drain` methods take and return JSON.
2. In [LiveSession](api/verimap_sim/live/struct.LiveSession.html), see how a message is checked, counted and turned into a position or a surface chunk.
3. Inspect [Authority](api/verimap_domain/struct.Authority.html) for command acceptance and [SceneStore](api/verimap_domain/struct.SceneStore.html) for the resulting state. If the state is correct but the map looks wrong, the fault is in `live-map.mjs`.

## Debug a replay mismatch

Reproduce with the same seed and compare the **event sequence** first. Two marker edits at the same tick can produce different scenes. In [the authority module](api/verimap_domain/authority/index.html), follow `replay_to` through `checkpoint_at` and `apply_tail`. A checkpoint already contains a prefix of the journal. Reapplying its final event would duplicate a change.

Compare the [canonical encoding](api/verimap_domain/canonical/index.html) before investigating rendering. Run `just test-wasm` to compare the browser core with native fixtures. For a change to a kernel guard, also check the [verification boundary](architecture.md#verification-boundary).

## Regenerate the reference

Run `just docs` from the repository root after Rust changes. Cargo reads the workspace libraries and rustdoc generates signatures, comments, implementation lists and linked source under `target/guide/api`. Edit the Rust comments directly. The generated files stay out of Git.
