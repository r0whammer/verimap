# Synthetic relative pose (VIO) walk (contract v1)

`walk.jsonl` is 21 `relative_pose` messages
([docs/live-ingest.md](../../docs/live-ingest.md#relative-pose)) from the
producer `desktop-vio:synthetic`. It is synthetic: no estimator produced it.
Capture times follow the first five lines of
[`live-sensors-v1/valid.jsonl`](../live-sensors-v1/valid.jsonl) (hello at
`t_us` 5 000 000, newest phone sample at 7 200 000), so the pair replays as
one stream.

- seq 0–10, every 100 ms from `t_us` 7 300 000: 2 m east in 0.2 m steps,
  σ growing from 0.05 m to 0.10 m; seq 8 reports `limited`.
- seq 11–12: `lost` (no pose).
- seq 13: `reset` at the producer's new origin, which the core places at the
  last admitted position (segment 2).
- seq 14–20: 1.4 m north in 0.2 m steps.

In local mode the scene trail ends at (2.0, 1.4, 0) m. Checked by
`cargo test -p verimap-sim --lib live::tests::the_synthetic_vio_walk` and,
in a browser, by `web/scripts/test-live-map.mjs`.
