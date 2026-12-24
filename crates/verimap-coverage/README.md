# verimap-coverage

Measures how well each surface has been captured while someone scans a room.
The phone app draws the result on the surfaces and uses it to say where to
look next. Plain Rust without dependencies, for the phone and the PC.

The [crate documentation](src/lib.rs) has an example, how the score works, and
what the crate can and cannot know. In short:

- Input per update: tracking state, camera position and direction, lens,
  depth image, sharpness and brightness. Wrong input gives an error and
  changes nothing. Lost tracking changes nothing.
- Output: patches of 5 cm with a level (missing, partly, good), a score and
  the main reason; places that were never seen; the patches that changed;
  progress; one target; and a small picture from above.
- It only knows the edges of what it has seen. It cannot report a corner or a
  room that the camera was never near.

## Tuning

All thresholds are in [`Settings`](src/settings.rs) with their defaults and
can be changed during a scan with `CoverageMap::retune`, except patch size and
the three limits marked there. The defaults come from geometry and made-up
scenes, **not from real phone scans**. Set these first:

| What you see | Setting |
| --- | --- |
| Everything is "blurry", or nothing ever is | `blurry_sharpness` and `sharp_sharpness`. They must match the sharpness measure of the phone app. |
| One surface shows up in two layers | Raise `match_per_m2`, then `match_base_m`. |
| Thin gaps or small steps disappear | Lower `match_base_m`. |
| Surfaces turn good too early or too late | `good_from`, `wanted_spread_deg`, `wanted_views` |
| The target points at tiny leftovers | Raise `target_min_patches`. |
| The target jumps or stays too long | `target_switch`, `target_patience` |

Doubled patches on a made-up walk toward a wall, with 1 % noise per pixel and
each whole depth image off by another random amount (standard deviations):

| Whole image off by | default 0.012 | `match_per_m2` 0.025 |
| --- | --- | --- |
| 2 % | 0 to 0.1 % | 0 % |
| 3.5 % | 0 to 0.5 % | 0 to 0.7 % |
| 5 % | 7 % | 0 to 1.4 % |

## Speed

`just surface-coverage-bench`, on an Intel Core i7-9700K under Windows on
2026-12-24, in milliseconds per update. A walk of 240 updates through a
furnished room; the last row is a hall with more surface than fits.

| Depth image | Median | 95 of 100 | Slowest |
| --- | --- | --- | --- |
| 160x90 | 1.3 | 1.7 | 2.2 |
| 160x120 | 1.6 | 2.0 | 2.5 |
| 320x240 | 1.7 | 2.2 | 3.2 |
| 640x480 | 2.1 | 2.6 | 3.3 |
| 160x90, full map | 3.3 | 4.0 | 4.1 |

Images above 20 000 pixels are thinned to that number. These are single runs
at high process priority, because other programs kept the processor at 100 %.
At normal priority, they paused some updates for up to 105 ms; the medians
stayed below 3.5 ms. Speed on a phone has not been measured.

Memory with default settings: 21 MB, reserved at the start.

## Tests

`cargo test -p verimap-coverage`. The tests contain their own made-up scenes
(`tests/scene/mod.rs`). `every_platform_gives_the_same_map` compares a whole
scan with a fixed number, so it fails on a platform that calculates
differently, and after every change to the rules. In the second case, put the
new number into the test.
