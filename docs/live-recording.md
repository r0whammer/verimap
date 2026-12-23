# Recording and replaying live phone walks

Capture a real walk once on the desktop viewer, then replay it many times
without a phone, in the browser or natively in Rust. Part of issues #30
and #31; the live sensor contract is in [live-ingest.md](live-ingest.md).

> **Privacy.** A recording contains the phone's GPS positions (when GPS
> is on), orientation and motion, with timestamps and the browser's user
> agent. Treat it as personal location data. Keep recordings private,
> out of the repository and off GitHub. Only the synthetic fixture in
> `fixtures/live-recording-v1/` is committed. A public ADVIO walk can be
> converted with [the ADVIO adapter](advio-adapter.md); keep that
> converted file off GitHub as well.

## Recording on the desktop

`live.html` has a **Sensor recording** panel. **Record sensors** is off
by default. While it is on, every text message on the phone's
`verimap-sensors` data channel is kept verbatim, in memory, with the
desktop's `performance.now()` receive time in ms since recording started
(never decreasing). Desktop-produced `relative_pose` messages, including
the experimental visual-odometry spike, are recorded the same way so a
replay can rebuild the same indoor walk. Nothing leaves the browser
unless you press **Download recording**, which saves a `.jsonl` file.
Video is not recorded.

For a complete walk, press **Record sensors** before pairing. For a
mid-session start, the viewer prepends the channel's original `hello` and
latest pause, resume and current `screen` messages if available, verbatim
at `rx_ms: 0`. The viewer keeps these setup messages in memory until
disconnect even while recording is off. Earlier GPS and motion samples
are never backfilled. The map chooses its anchor from the recorded samples.

Limits (`web/public/live-record.mjs`):

| Limit | Value | What happens |
| --- | --- | --- |
| File size | 48 MiB | Recording stops, the panel says so, and the header records `stopped_at_cap: true` |
| Messages | 200,000 | Same |
| One message | 8192 UTF-8 bytes | Not kept; counted in `skipped` and shown in the panel |
| Non-text message | — | Not kept; counted in `skipped` |

Contract messages are at most 2048 bytes, so the per-message limit only
drops messages the live parser would refuse as `too_large` anyway; they
are counted, never hidden. Recording stops when the phone session ends.
Starting a new recording asks before discarding one that was not
downloaded. Reloading the page loses an undownloaded recording.

## Verify a depth map offline

The sensor recording above cannot reproduce surfaces. Depth frames are
kept only by the map-input capture below. To verify the actual
map, open **Record map inputs for verification** on the desktop and check
**Record next map** before pairing. Choose your map mode before collecting
depth. Switching mode starts a new scene and ends the old recording. If you
need to change mode, arm the recorder just before the change.

Start **Map with depth**, wait for mapped cells, then press **Stop map
recording** and **Download map inputs**. A download taken while recording
contains the completed processing steps so far. Disconnecting preserves
the recording in this tab. Download it before reloading or pressing
**Discard map inputs**. The latter lets you arm the next session.
A [saved walk](live-ingest.md#saved-walk) keeps the same steps, and its
**Download saved inputs** writes them in this format, also after a reload.

Treat the file as private. It contains the sensor messages delivered to
the map worker (including location if available), pooled depth grids,
camera calibration and scene hashes. It contains no video. No recording
starts automatically, and nothing is uploaded.

After `just wasm`, use the same build that produced the capture:

```sh
node web/scripts/replay-map-inputs.mjs /path/to/verimap-map-inputs-WALK.jsonl
```

The command replays the worker's offer and drain order using the Rust
inbox, including frames replaced under load. It checks the scene hash
after every drain and prints aggregate counts. Exit 0 means at least one
cell was reproduced, 1 indicates an invalid or unreadable capture, 2 a
scene mismatch, and 3 matching steps with no mapped cells. If `pending`
is true, the last recorded step still had work queued. The checker stops
at that same point. Matching hashes check reproducibility, not physical
accuracy or file authenticity.

The separate `verimap-map-inputs` version 1 JSONL format begins with the
mode and drain count. Each row contains ordered offers (arrays of sensor
strings or a depth-frame string) and the resulting scene hash, which can
be null before anchoring. After a map frame change the first drain also
includes `phone`, a JSON string of at most 512 bytes containing Rust's
initial phone timing state. Replay restores it before offering the hello
so cached fixes get the same decision. Recording stops at 32 MiB or
100,000 drains.
The browser's **Replay recording** picker accepts the sensor format only.

## Sensor file format, version 1

UTF-8 JSON lines separated by `\n` (`\r\n` is accepted). Line 1 is the
header; every later line is one message:

```text
{"format":"verimap-live-recording","version":1,"created_unix_ms":"1765800000000","user_agent":"…","messages":2,"skipped":0,"stopped_at_cap":false}
{"rx_ms":0.25,"data":"{\"v\":1,\"kind\":\"hello\",…}"}
{"rx_ms":40.25,"data":"{\"v\":1,\"kind\":\"orientation\",…}"}
```

| Field | Rule |
| --- | --- |
| `format`, `version` | Exactly `verimap-live-recording` and `1`; checked first (`unsupported_format`, `unsupported_version`) |
| `created_unix_ms` | Canonical decimal `u64` string; desktop wall clock, informational only and never compared with phone clocks |
| `user_agent` | String of at most 512 characters with no control characters (`invalid_text`), or null |
| `messages` | Number of message lines; at most 200,000 (`too_many_messages`); a different number of lines is `count_mismatch` (e.g. a truncated file) |
| `skipped`, `stopped_at_cap` | What the recorder did not keep, and whether it hit its limit |
| `rx_ms` | Number in [0, 1e10] (`invalid_rx_ms`), not smaller than the previous line's (`rx_decreasing`) |
| `data` | The raw message text, at most 8192 bytes (`data_too_large`) |

Unknown or missing fields, wrong types and empty lines are `malformed`.
Readers refuse files over 64 MiB (`too_large`) and lines over 64 KiB
(`line_too_long`) before parsing them. The `data` strings are *not*
validated here: replay feeds them to the live session, which validates
each one exactly as it validates a live channel.

The Rust parser (`verimap_protocol::recording`) is the reference; the
browser parser in `live-record.mjs` applies the same rules and codes.

## Check a private walk locally

Use the desktop **Download recording** JSONL file. From the repository root
in the Nix shell, run `just wasm` once to build the viewer's Rust bindings.
Choose the same mode you used for the walk.

```sh
node web/scripts/check-live-recording.mjs ~/Downloads/walk.jsonl --local
node web/scripts/check-live-recording.mjs ~/Downloads/walk.jsonl --gps
```

The checker reads the file locally, without a server. Its JSON report
omits coordinates, absolute timestamps, browser and source identifiers,
hashes, file paths and raw samples. The native command below includes
private details, so keep that output private.

- `deterministic` compares all batch answers and final status from two
  independent Rust/WASM replays. `batch_invariant` checks that switching
  from 256 to 40 messages per batch leaves the same final status and hash.
- `complete` means the engine processed the file through its last message.
  Check `skipped` and `stopped_at_cap` separately for missing data during
  recording. `counts` includes accepted, late, duplicate and rejected
  messages, unresolved fixes, poses and refused poses.
- `receipt_gaps` measures intervals between well-formed messages of each
  kind on the desktop clock. It includes repeats. Fewer than two readings
  give a null maximum. Gaps over 2 seconds for motion or orientation and
  10 seconds for GPS count as stale. A gap alone cannot identify its cause.
- Exit 0 means consistent, complete replay without rejected messages and
  at least one motion or orientation sample in local mode (the default)
  or an admitted pose in GPS mode. Review `issues` even on success.
  Exit 1 indicates an input or runtime error, 2 a replay mismatch and 3
  an incomplete, rejected or insufficient stream. Outdoor anchoring needs
  altitude and horizontal accuracy of 20 m or better.

These checks cover the sensor stream only. The file does not contain
camera frames or desktop depth estimates, so it cannot reproduce a
reconstructed surface or establish map accuracy.

## Native replay

```sh
cargo run -q -p verimap-sim --example live_recording -- walk.jsonl          # first-fix anchor (outdoor)
cargo run -q -p verimap-sim --example live_recording -- walk.jsonl --local  # local frame (indoor)
```

The example reads the file with a 64 MiB bound, parses it, and feeds
the `data` strings in order to a new `verimap_sim::live::LiveSession` in
batches of 256 (`verimap_sim::recording::replay_recording`). It does this
twice with fresh sessions and prints a JSON summary: the header, the
policy, `deterministic`, and the counts (processed, accepted, duplicates,
late, rejected by code), poses and pose rejects, committed events, the
anchor and local-mode georeference, first and last pose, the final status
with its canonical state hash, and `outcomes_sha256`, a hash of every
batch answer. It exits 1 for a refused file and 2 if the two replays
differ. `outcomes_sha256` hashes in-memory answers, so compare it only
between runs of the same build; compare `status.state_hash` across builds.

The browser batches by time (every 100 ms), the native replay by count.
Splitting a stream into batches does not change the session state
(live-ingest.md), so both reach the same final state hash for the same
recording and frame mode. Display-only status (stale fix, orientation age)
in the browser uses desktop time and is not part of that state.

## Browser replay

**Replay recording** on `live.html` takes a `.jsonl` file, checks its size
before reading and its framing before playing, and shows a refusal with
the line and code on failure. A valid file ends any pairing, then feeds a
fresh live map session and the sensor panel through a stand-in data channel,
at the recorded pace or 2×, 4× or 8×. The map frame selector works as for a
live phone. At most 40 messages go out per 50 ms, and never more than keeps
the map's pending buffer below 200 of its 256 messages, so a slow map worker
pauses the replay instead of overflowing it. The status reports lag when
either limit slows the pace. **Stop replay** or **Pair again** closes the replay. A replay
is never recorded.

## Checks

- `node web/scripts/test-live-recording-check.mjs` after `just wasm`:
  synthetic walks, replay consistency across batch sizes, receipt gaps,
  private-field omission, malformed data and truncated files.

- `cargo test -p verimap-protocol --lib recording`: header, limits,
  each error code, CRLF, worst-case escaping, arbitrary bytes, round trip.
- `cargo test -p verimap-sim --lib recording`: the fixture replays to the
  same status as pushing `fixtures/live-sensors-v1/valid.jsonl` directly,
  in both anchor policies; batching, reject counts, determinism.
- `node web/scripts/test-live-record-unit.mjs`: recorder caps and skips,
  monotone receive times, parser rules matching Rust, the committed
  fixture, paced playback with a fake clock.
- `just live-recording` (part of `just test`) runs the example on the
  fixture in both policies, then the web unit test.
- `node web/scripts/test-live-replay.mjs` (needs `just build` and a
  loopback live server, see below) loads the fixture through the file
  input in headless Chromium and checks the map shows the replayed poses.

Run the loopback server for the browser check with a throwaway
certificate (never the LAN address):

```sh
node scripts/live-server.mjs 127.0.0.1 4431 /tmp/verimap-cert &
LIVE_URL=https://127.0.0.1:4431 node web/scripts/test-live-replay.mjs
```

Not yet verified: recording a real phone walk end to end on a physical
device. Not done: video recording.

Regenerate the fixture with `node web/scripts/make-live-recording-fixture.mjs`.
