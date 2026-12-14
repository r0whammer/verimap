# Review seek measurements

The authority snapshots the complete scene every 256 committed events.
At 16 snapshots it keeps every second snapshot and doubles the interval.
This bounds the number of copies while keeping coverage back to the start.
Memory per copy still depends on scene size. Snapshots are volatile and
belong to one authority. Schema v1 wraps the reducer version (the event
schema version) and the store, including epoch, sequence, tick, site,
histories and tombstones. There are no external assets in this reducer.
Review clones the latest compatible snapshot at or before the target,
or starts empty, then applies the remaining events in order.

## Native run, 2026-12-14

Windows x86-64 MSVC, Intel Core i7-9700K, rustc 1.98.1, release profile.
The 200 m square scene starts with 1,000 vehicles. Over ten simulated
minutes, 10 clock events/s and 50 round-robin entity updates/s bring the
journal to 37,000 events and the snapshot interval to 4,096 events.
This covers the entity portion of the reference load. The reducer has
no surface chunk events yet, so the five dirty chunks/s are excluded.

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
