# Live recording fixture (format v1)

`walk.jsonl` is a synthetic `verimap-live-recording` file
([docs/live-recording.md](../../docs/live-recording.md)). Its message
lines carry the lines of `../live-sensors-v1/valid.jsonl` verbatim, with
made-up desktop receive times 40 ms apart (lines 5 and 6 share one). It
contains no real location: the coordinates are the fictional Synthetic
Site Alpha. Real recordings contain location data and must not be
committed.

Regenerate with `node web/scripts/make-live-recording-fixture.mjs`; the
web unit test checks the generator reproduces this file exactly, and
`cargo test -p verimap-sim --lib recording` checks it replays to the same
state as the sensor fixture.
