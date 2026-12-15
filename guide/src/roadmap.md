# Roadmap

The demo already supports simulated tracks, markers and replay. The next mapping goal is to **watch a surface fill in as the simulated camera moves**. Recorded phone video with GPS and motion data comes later.

## Milestone progress

Snapshot from 14 December 2026. Counts show closed GitHub issues out of all issues in each milestone. Issues vary in size, so the bars measure ticket closure, not effort or time remaining. Follow a milestone for live updates.

| Milestone | Closed | State |
| --- | --- | --- |
| [M0 · Foundation](https://github.com/r0whammer/verimap/milestone/5) | <progress value="1" max="1" aria-label="Foundation"></progress> 1/1 | Complete |
| [M1 · Interactive demo](https://github.com/r0whammer/verimap/milestone/6) | <progress value="1" max="1" aria-label="Interactive demo"></progress> 1/1 | Complete |
| [M2 · Surface mapping](https://github.com/r0whammer/verimap/milestone/1) | <progress value="4" max="13" aria-label="Surface mapping"></progress> 4/13 | In progress |
| [M3 · Resilient demo](https://github.com/r0whammer/verimap/milestone/2) | <progress value="4" max="14" aria-label="Resilient demo"></progress> 4/14 | In progress |
| [M4 · Shared gateway](https://github.com/r0whammer/verimap/milestone/3) | <progress value="0" max="3" aria-label="Shared gateway"></progress> 0/3 | Planned |
| [M5 · Real sensors](https://github.com/r0whammer/verimap/milestone/4) | <progress value="0" max="4" aria-label="Real sensors"></progress> 0/4 | Planned |

## What works and what comes next

### M0 and M1 · Explore and replay

The browser runs a Rust core in a worker. You can [inspect tracks](tracks.md), switch between 2D and 3D, [place markers](markers.md) and [review earlier events](history.md). Native and browser tests compare replay hashes. The first Lean proofs cover selected kernel properties.

### M2 · Build a map from observations

- **Complete** — coordinate transforms, the surface chunk data model, simulated platform poses and multi-object tracking.
- **Next** — [camera detections](https://github.com/r0whammer/verimap/issues/5), [incremental chunk updates](https://github.com/r0whammer/verimap/issues/65) and [2D/3D surface rendering](https://github.com/r0whammer/verimap/issues/6). The existing grid is a reference plane.
- **Still open** — point previews, surface corrections, debug truth, lines and polygons, layer filters and undo.

### M3 · Keep sessions usable

- **Complete** — checkpoint-based seeking, kernel transition proofs, browser WASM fixtures and cross-browser tests.
- **Still open** — durable storage, import/export, offline installation, fault simulation, queue limits, performance and bundle measurements, real-device testing, renderer recovery tracking and this guide. Checkpoints speed up seeking within a session. Reloading still clears it.

### M4 · Share a session

The optional gateway is planned to keep a durable journal, reconnect replicas after gaps and show pending edits. Today the browser owns its local session.

### M5 · Use phone data

The [phone path](https://github.com/r0whammer/verimap/issues/63) starts with a recorded dataset, then a physical phone and streaming. Camera frames, GPS and motion must share a documented time and coordinate system. External estimators will provide pose and map updates. [LiDAR](https://github.com/r0whammer/verimap/issues/4) is deferred.

See [implementation status](https://github.com/r0whammer/verimap/blob/main/docs/status.md) for evidence and limitations. Refresh these counts from the [milestone tracker](https://github.com/r0whammer/verimap/milestones) when updating this snapshot.
