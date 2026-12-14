# Review seek measurements

The authority snapshots the complete scene every 256 committed events.
At 16 snapshots it keeps every second snapshot and doubles the interval.
This bounds the number of copies while keeping coverage back to the start.
Memory per copy still depends on scene size. Snapshots are volatile and
belong to one authority. Schema v1 wraps the reducer version (the event
schema version) and the store, including epoch, sequence, tick, site,
histories and tombstones, and every surface chunk record (live cells,
revisions and chunk tombstones). Chunks are stored inline in the store;
there are no external assets in this reducer. Review clones the latest
compatible snapshot at or before the target, or starts empty, then
applies the remaining events in order. Tests compare checkpoint seek with
full replay for every probed prefix, including chunk replacements and a
chunk tombstone taken before the first snapshot.

Each snapshot is a full clone of the scene, taken synchronously on the
ingestion path when its sequence is reached. At most 16
complete scene copies, and a review seek clones one more. Neither the
memory held by snapshots nor the ingestion pause caused by cloning has
been measured, in native or in the browser worker.

## Native run, 2026-12-14

Windows x86-64 MSVC, Intel Core i7-9700K, rustc 1.98.1, release profile.
The 200 m square scene starts with 1,000 vehicles. Over ten simulated
minutes, 10 clock events/s and 50 round-robin entity updates/s bring the
journal to 37,000 events and the snapshot interval to 4,096 events.
This covers the entity portion of the reference load. The reducer had
no surface chunk events when this ran, so the five dirty chunks/s are
excluded. Chunk events now exist (issue #1); this measurement was not
rerun with them, so these numbers do not include chunk cloning or chunk
replay cost.

| Method | Median | p95 |
| --- | ---: | ---: |
| Full replay | 51.155 ms | 100.231 ms |
| Checkpoint seek | 7.083 ms | 13.283 ms |

One run sampled 100 targets six seconds apart in a fixed shuffled order.
For each target, full replay ran first. Timings include tick lookup and
store reconstruction, including snapshot cloning. All 100 canonical byte
comparisons passed outside the timed region. Percentiles use nearest rank.
The measurement excludes ingestion, worker messaging, rendering and
browser/WASM costs. Reproduce from the repository root with

```sh
cargo test --locked --release -p verimap-domain --test scene measure_review_seek -- --ignored --nocapture
```
