# Replaying saved walks

One command runs every saved [guided phone test](phone-test.md) again
through the desktop's [visual odometry](live-vo.md) and Rust map session,
and compares the result with a stored baseline. A change can be tried on
old walks instead of walking again.

```powershell
just replay-walks --save     # once: store today's results as the baseline
just replay-walks            # after a change: what got better or worse?
```

It needs `just build` in the WSL Nix shell first, and Windows for the recipe.
A one-minute test takes a few seconds. The files are served on loopback to a
headless Edge and never leave the computer.

| Option | Effect |
| --- | --- |
| `--depth` | Also run the [depth model](live-depth-map.md) and count mapped cells |
| `--height M`, `--fov DEG` | Camera height and long-edge field of view, if known for the walk |
| `--vo maxCorners=40,levels=3` | Try other odometry settings (`VO_DEFAULTS` in `web/public/live-vo.mjs`) |
| `--save` | Store the results as the new baseline. Refused together with `--vo` |
| A directory | Replay only that test |

On Linux run `node scripts/replay-walks.mjs /path/to/chromium [options]`. The
browser must decode H.264 for walks recorded on Android.

## What is compared

Each test directory keeps its own `baseline.json`. The exit code is 1 if a
walk fails to replay or gets worse than its baseline by more than this:

| Measure | Worse when |
| --- | --- |
| Walked distance against the measured one | Error grows by over 5 cm |
| Drift while still | Grows by over 5 cm |
| Tracking losses | Any more |
| Tracked positions | Over 10 % fewer |
| Mapped cells, with `--depth` | Over 10 % fewer |

A distance that can no longer be estimated is also worse. Smaller changes are
reported as "Changed, not worse". These limits are a starting choice, not an
accuracy target.

## How it works

- The video is decoded frame by frame (`web/scripts/webm-frames.mjs` and the
  browser's decoder), not played. Frames go through the frame tap's rate and
  size limits.
- The live controller, estimator and Rust session run on a simulated clock
  (`web/scripts/walk-replay.mjs`), so a slow computer drops no frames.
- **Phone time.** The saved video has no phone clock of its own. The replay
  finds the shift at which its frame times fit the capture times in
  `frames.jsonl`, and prints the spread that is left. If another shift fits
  nearly as well, it says the match may be off by a frame. With fewer than 10
  frames it uses the recorder's start and says so.

## Repeatability

The same walk gave identical results every time, including the state hash:
rendered walks in Node and Chromium, one with depth on WebGPU (three runs, one
computer), and a session from a real Pixel 4a. Depth on another graphics card
may differ slightly.

## Limits

- **One real 5 m walk has been replayed, and odometry gave no distance for
  it:** tracking was lost 5 times on the way. The replay repeated the same
  counts and matched the main video to the phone clock within 0.5 ms for 95 %
  of frames. With `--vo maxCorrectionDeg=8,minTracks=8` it estimated 5.70 m.
  One walk is too little to choose settings by.
- Replay is not a copy of the live session. The saved video is sharper than
  the streamed one, delays are fixed (100 ms per frame, 30 ms per estimate,
  1 s per depth frame), and live frame times carry the clock transfer error.
- Only the indoor map. WebM only: tests recorded as MP4 (iOS) are refused.

> **Privacy.** Saved tests show your surroundings and location. Keep them, and
> their baselines, out of git and off GitHub.

## Checks

`just test-wasm` runs both, in CI too: `web/scripts/test-walk-replay.mjs`
(WebM reading, clock matching, a rendered walk, a screen lock, depth) and
`web/scripts/test-replay-walks.mjs` (records a rendered walk with
`MediaRecorder` and runs the command on it, with a baseline and a bad
setting).
