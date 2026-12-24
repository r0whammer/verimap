# Code reference

Start with the behavior you want to change. Each link opens the Rust reference built from this checkout, including private modules and functions. Use **Source** to read the implementation or press **S** to search across crates.

Most of this code belongs to the old demo and is [being removed](https://github.com/r0whammer/verimap/blob/main/docs/status.md#what-is-being-removed). The kernel, the geometry and the annotation rules stay.

| If you're changing… | Start here |
| --- | --- |
| Worker requests and session dispatch | [verimap-wasm](api/verimap_wasm/index.html) |
| JSON messages, size limits or schemas | [verimap-protocol](api/verimap_protocol/index.html) |
| Simulated sensors, noise and time | [verimap-sim](api/verimap_sim/index.html) |
| Validation, tracking, edits or replay | [verimap-domain](api/verimap_domain/index.html) |
| Integer guards and verified transitions | [verimap-kernel](api/verimap_kernel/index.html) |
| Coordinate frames and rigid transforms | [verimap-geometry](api/verimap_geometry/index.html) |

## Trace one tick

1. Start at `web/src/session/useSession.ts`. Follow the request through `web/src/worker/bridge.ts` and `core.worker.ts` to [Core](api/verimap_wasm/struct.Core.html). Its `handle` method accepts JSON. [CoreSession](api/verimap_wasm/struct.CoreSession.html) owns the request-handling logic shared with native tests.
2. In [LocalSession](api/verimap_sim/struct.LocalSession.html), compare `advance` with the private `advance_one`. One tick checks journal capacity, steps the simulator, submits a clock advance and ingests delivered observations. One tick can produce several events.
3. Follow `ingest` to see where a pose takes a different path from a detection. Keep the simulator's [truth module](api/verimap_sim/truth/index.html) out of the tracker. Otherwise a test can appear accurate because the tracker already knows the answer.
4. Inspect [Authority](api/verimap_domain/struct.Authority.html) for command acceptance and [SceneStore](api/verimap_domain/struct.SceneStore.html) for the resulting state. If the state is correct but the map looks wrong, follow the update through `web/src/scene` and `web/src/map`.

## Debug a replay mismatch

Reproduce with the same seed and compare the **event sequence** first. Two marker edits at the same tick can produce different scenes. In [the authority module](api/verimap_domain/authority/index.html), follow `replay_to` through `checkpoint_at` and `apply_tail`. A checkpoint already contains a prefix of the journal. Reapplying its final event would duplicate a change.

Compare the [canonical encoding](api/verimap_domain/canonical/index.html) before investigating rendering. Run `just test-wasm` to compare the browser core with native fixtures. For a change to a kernel guard, also check the [verification boundary](architecture.md#verification-boundary).

## Regenerate the reference

Run `just docs` from the repository root after Rust changes. Cargo reads the workspace libraries and rustdoc generates signatures, comments, implementation lists and linked source under `target/guide/api`. Edit the Rust comments directly. The generated files stay out of Git.
