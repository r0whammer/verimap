# Tools that turn a phone video into a 3D room

Trial for [#149](https://github.com/r0whammer/verimap/issues/149), 2026-12-24,
on Windows 11 with an RTX 2080 (8 GB). Every number was measured on this PC.
"Room 1" and "room 2" are private recordings of the owner's rooms.

## Answer

1. **The tools are good enough.** From a calm 87 s handheld video of an
   office, they find every camera position to about 1 cm and build a scan that
   looks like the video, also from places where the camera never was.
2. **The owner's two recordings are good enough to recognize both rooms, but
   not to walk around in them.** Many views look real. But the phone moved 4 to
   7 times as fast as in the office video, so some parts are joined in the wrong
   place, and there is fog where the phone never looked. Another tool will
   not fix that. [A slower recording](#how-to-record) should.

## Recommended tools

| Step | Tool | SHA-256 of the Windows zip | Licence |
| --- | --- | --- | --- |
| Find where each frame was taken | [COLMAP 4.2.1](https://github.com/colmap/colmap/releases/tag/4.2.1), CUDA build | `e9c5cbd84c2ea986d2e970a2473fc2d2e6b34a2cdcf5d3df2765c319a63af881` | BSD-3-Clause |
| Build the 3D scan | [Spirula Studio 2026.12.15](https://github.com/harry7557558/spirula-studio/releases), Vulkan build, only its `train` command | `b349c697a4e3e460318e24e69e614f0625b1d21263136c69094ee14020ae6e23` | GPL-3.0 |
| Instead of Spirula, if GPL-3.0 is a problem | [Brush v0.3.0](https://github.com/ArthurBrussee/brush/releases/tag/v0.3.0) | `b68e3e9cf052d51bf3ee30776fa5a364de7f2ba13b58443128ff797bb7bcfcd6` | Apache-2.0 |

All are portable downloads and run as separate programs. Nothing was installed.

**Why Spirula and not Brush:** on frames that both had not seen they are about
level, with Brush slightly ahead. Away from the recorded path Spirula's walls,
floors and ceilings are clearly cleaner in all three recordings compared. That
is a judgement by eye, not a measurement, but it is what walking around needs.
It also added half the graphics memory or less. The price is a stricter
licence: running it as a separate program is fine, but shipping it with the app
means following the GPL for Spirula itself.

> [!WARNING]
> `spirula train` shows the scan as a web page to the whole network (port 7007)
> unless told not to, and keeps running when it is done. Always pass
> `--disable-viewer 1 --keep-viewer-alive 0`, as `splat.py` does.

### Extra files for COLMAP

COLMAP recognizes the same spot in two frames in two ways. The classic one
(SIFT) works as downloaded. The learned one (ALIKED with LightGlue) copes with
blur, but crashes on the graphics card (`0xC0000409`) until the DLLs from
these Python packages are next to `colmap.exe`. They have NVIDIA's licence and
take about 2 GB.

| Package | SHA-256 |
| --- | --- |
| nvidia-cublas-cu12 12.9.2.10 | `623f43027d40d44ceadf0043f002bd25cf353e8f13ce90b9a87057019f560661` |
| nvidia-cudnn-cu12 9.29.0.40 | `69e3b98a4307d9981cdb9503e252a9c7d1d760ded838b5728db98b714ba97088` |
| nvidia-cufft-cu12 11.4.1.4 | `8e5bfaac795e93f80611f807d42844e8e27e340e0cde270dcb6c65386d795b80` |
| nvidia-cuda-runtime-cu12 12.9.79 | `8e018af8fa02363876860388bd10ccb89eb9ab8fb0aa749aaf58430a9f7c4891` |

COLMAP downloads its learned models on first use. An app that must work
offline has to bring them along.

### Which method

| Recording | Method |
| --- | --- |
| Calm | 3 to 4 frames per second, SIFT, neighbouring frames plus places seen before, either mapper. Simple and exact |
| Shaky | ALIKED with LightGlue at 1280 px and the incremental mapper. The result depends on chance, so start it up to three times and keep one that passes the checks. If none does, accept only pairs with at least 80 shared points |

No single setting worked for both of the owner's rooms.

## Tools: tested with good recordings

| | Office | Garage |
| --- | --- | --- |
| Source | TUM RGB-D [`freiburg3_long_office_household`](https://cvg.cit.tum.de/data/datasets/rgbd-dataset), CC BY 4.0 | "Garage" by Simon Bethke on Kaggle, CC BY-SA 4.0 |
| Kind | 87 s handheld video, 640x480 | 430 sharp photos of a whole room |
| Frames placed | 259 of 259 | 430 of 430 |
| Position error against measured positions | 1.0 cm typical, 2.2 cm worst | not known |
| Unseen frames, Brush: PSNR / SSIM | 27.0 / 0.92 | 25.0 / 0.85 |
| Unseen frames, Spirula: PSNR / SSIM | 26.3 / 0.92 | not run |
| Time for cameras / scan | 1.6 min / 5.7 min | 18.7 min / 11 min |
| Most graphics memory added | 0.4 GB / 2.1 GB | 1.5 GB / 3.5 GB |

The memory for the cameras is that of recognizing and matching points. COLMAP's
global mapper added none for the office. For the garage it was not measured on
its own.

"Unseen" means every 8th frame, kept out of training and compared with the
view of the scan from the same place. More is better, and an SSIM of 1 is
identical. PSNR is given after matching the brightness, because a phone changes
its exposure while filming.

## Recordings: the owner's two rooms

| | Office, for comparison | Room 1 | Room 2 |
| --- | --- | --- | --- |
| Length | 87 s | 45 s | 73 s |
| Usual movement between two video frames, in a 480 px wide picture | 2.3 px | 16.2 px | 10.5 px |
| Usual turning speed | 10° per second | 36° per second | 22° per second |
| Neighbouring frames without a shared point | 0 | 21 of 179 | 33 of 291 |
| Placed in one piece, best method | 100% | 88% | 85% |
| **Placed the same way by two settings** (see below) | 100% | **62%** | **38%** |
| Strongly linked pairs that the result explains | 100% | 94% | 94% |
| Unseen frames, Brush: PSNR / SSIM | 27.0 / 0.92 | 27.1 / 0.88 | 27.5 / 0.90 |
| Unseen frames, Spirula: PSNR / SSIM | 26.3 / 0.92 | 26.8 / 0.88 | 26.7 / 0.89 |

- **Placed the same way** is the share of all frames that two good tries put in
  the same place, within 15% of the size of the path. Room 1: all pairs
  against at least 80 shared points. Room 2: at least 80 shared
  points against at least 40. Both tries use ALIKED and the incremental mapper,
  so agreement does not prove that a place is right. The office tries were
  really different (SIFT with either mapper, and ALIKED with the incremental
  one), and all three were also right.
- **Where it breaks:** fast swings, mostly across blank walls and ceilings.
  Room 1 breaks at about 3 to 6 s, 26 s, 30 to 33 s and 37 to 39 s. Between
  the breaks the tools have to guess how the parts fit together.
- **What that does:** in room 2 one corner appears twice, at slightly different
  places. In room 1 the first 12 s can end up in a different place depending on
  the method.
- **Do not trust the share of placed frames or PSNR alone.** One method placed
  89% of room 2 with parts of it on top of each other, and another placed all
  of the office 1.4 m off. Unseen frames lie between frames from training, so
  they look good even when the room as a whole is wrong.
- **Holes and debris:** views along the path are clear. One step aside they
  mostly hold up in room 1, and in room 2 only in parts. Ceilings, and
  everything behind the camera, are foggy or empty. The view from above is
  unusable in both.
- **Mirrors:** they did not ruin either scan. The reflection becomes a second
  room behind the glass. From the side it turns into smears. How many wrong
  joins they caused was not measured separately.
- **Choosing the sharpest frame** instead of every 7th or 8th hardly changed
  how many frames were placed (86% against 83% in room 1, 85% both in room 2).
  A blurry swing has no sharp frame to choose. It costs nothing, so keep it.

## Compared

### Finding the cameras

Same frames for every row: the sharpest one from each quarter second.

| Room 1 (180 frames) | Placed in the largest piece | Leaning | Fastest stretch | Explained | Verdict |
| --- | --- | --- | --- | --- | --- |
| COLMAP SIFT, incremental | 39%, 3 pieces | 0% | 2.3x | 94% | Honest but in pieces |
| Spirula `sfm` | 39%, 3 pieces | 0% | 2.6x | 93% | The same |
| COLMAP SIFT, global | 86% | 27% | 4.6x | 85% | Wrong |
| COLMAP ALIKED, global | 94% | 10% | 52x | 83% | Wrong |
| COLMAP ALIKED, incremental | 87% | 28% | 2.1x | 93% | First 12 s tilted by about 30° |
| The same, at least 80 shared points | 62%, 3 pieces | 5% | 2.0x | 94% | Honest but in pieces |
| **The same, another run** | **88%** | **5%** | **2.4x** | **94%** | **Best, by luck** |

| Room 2 (292 frames) | Placed in the largest piece | Leaning | Fastest stretch | Explained | Verdict |
| --- | --- | --- | --- | --- | --- |
| COLMAP SIFT, global | 85% | 26% | 15x | 87% | Wrong |
| COLMAP ALIKED, global | 96% | 8% | 23x | 82% | Wrong |
| COLMAP ALIKED, incremental | 89% | 5% | 25x | 91% | Parts on top of each other |
| The same, pairs filtered with `agree.py` | 25%, 5 pieces | 0% | 1.9x | 93% | In pieces |
| **The same, at least 80 shared points** | **85%** | **2%** | **2.4x** | **94%** | **Best** |

- *Leaning*: frames tilted sideways by more than 12°. An upright phone hardly
  leans, so many of them mean that a part was joined at a wrong angle.
- *Fastest stretch*: compared with the usual speed. A high number means that a
  part got the wrong size.
- *Explained*: pairs with at least 50 shared points that fit the result. The
  correct office results reach 99.5% to 100%, the wrong one 93.6%.

**Corrected on 2026-12-24 (#152):** this page first said that dropping the
pairs that contradict the global mapper (`agree.py`) gave the best result for
room 1. The kept files show that this run used all 1,050 pairs, so the filter
had no effect and the good result was luck. Three more runs with all pairs
placed 154 to 156 of 178 frames, but in two of them more than a quarter of the
frames lean. With the pairs really dropped, only 58 to 64 were placed. In room
2 the filter did drop pairs, and the path fell into five pieces. So it helped
in neither room.

For these rooms, recognizing and matching points with ALIKED took 5 to 9
minutes with the dense search for places seen before, the global mapper about 1
to 2 minutes and the incremental one 1 to 13. With blurry frames the global mapper places the most
frames and gets the most positions wrong. On the office with SIFT both are
right to 1 cm.

### Building the scan

Room 1 with the best cameras, 15,000 steps, 1600 px, 136 training frames.

| | Splats | Time | Graphics memory added | PSNR / SSIM, unseen frames | Writes |
| --- | --- | --- | --- | --- | --- |
| Brush `f0c682c` (main, 2026-12-22) | 1.2 million | 8.6 min | 3.2 GB | 26.7 / 0.88 | PLY |
| Brush `f0c682c` | 300 thousand | 7.4 min | 1.1 GB | 27.1 / 0.89 | PLY |
| Brush v0.3.0 | 300 thousand | 12.0 min | 1.7 GB | 27.7 / 0.89 | PLY |
| OOOBrush 1.3.0 | 300 thousand | 6.7 min | 2.6 GB | 27.0 / 0.89 | PLY |
| **Spirula 2026.12.15** | 300 thousand | 5.4 min | 0.4 GB | 26.8 / 0.88 | PLY, SPZ, SOG, GLB, textured mesh |

- **300 thousand splats look as good as 600 thousand or 1.2 million** from
  these recordings, in both rooms. That is the size the phone viewer needs
  ([#181](https://github.com/r0whammer/verimap/issues/181)), so one scan can
  serve both devices for now. A better recording may need more.
- The three Brush versions differ by less than their results vary. Other jobs
  used the processor during these runs, so treat the times as rough.
- **Textured mesh:** Spirula made one from room 1 in 3.9 minutes (1.6 million
  triangles, 117 MB). Walls, floor and furniture are
  solid surfaces, with holes at the mirrors and in the ceiling. That could help
  with walking and measuring. Looked at with a color per corner, not with the
  finished texture.
- The desktop used 1.6 to 2.8 GB of graphics memory by itself. The highest
  total was 7.7 GB, with ALIKED at 1600 px. At 1280 px it was 7.0 GB.

### Other tools

| Tool | Result |
| --- | --- |
| Spirula's camera tracking (every video frame) | Lost track: placed 17 of 1347 frames in room 1 and 25 of 2184 in room 2 |
| Spirula `sfm` with ALIKED and LightGlue | Stopped with an error (`gemm: weight is [1, 256] but out has 2199 columns`). Tried once |
| [OOOSplat 0.9.2](https://github.com/ooolabdev/ooosplat) (Apache-2.0), exe `97f8c239846b6763ec801f00603b988f978a255b24a0641f40c6f78c9242cfc3` | Runs COLMAP and Brush by itself. Room 1 took 15 minutes and 2.6 GB of graphics memory. It placed 193 of 474 frames (41%) and reported success without a warning. Its scan was not looked at. No gain over running the tools directly |

## How to record

For the next recording of the same rooms:

1. **Go about five times slower.** One small step per second. Turning a quarter
   circle takes about ten seconds. If the picture looks blurry on the screen
   while you move, you are too fast.
2. **Take 3 minutes for room 1 and 5 minutes for room 2.**
3. **Step sideways along the walls and look across the room.** Do not stand
   still and turn: turning on the spot gives no depth.
4. **Always keep something with a pattern in the picture:** furniture, shelves,
   a door frame. Do not sweep across a blank wall or ceiling. If you must pass
   one, include its edge or corner.
5. **Walk three rounds:** at chest height, then with the phone held high and
   tilted down, then low. Stay 1 to 2 m from things. Finish each round where
   it started, looking at the same thing.
6. **Go through doors and around corners slowly,** and look back once.
7. **Switch on every light.** Hold the phone upright and do not zoom.
8. Film a mirror from the side, not from the front, and do not stop there.

The speeds come from the comparison with the office video. Whether they are
enough for these rooms will show with the next recording.

**What would help more than another tool:** positions from the phone. ARCore
or the motion sensors know which way is up and roughly where the phone is, and
the failures here are exactly wrong tilt, wrong size and wrong place. COLMAP can
use the direction of gravity (`GlobalMapper.ra_use_gravity`). Not tried,
because these videos have no sensor data. Guided scanning can also warn about
speed, which is the main cause.

## Run it

`just scan` does all of this with one command and chooses the method by itself:
[`crates/verimap-scan-build`](../crates/verimap-scan-build/README.md). The
scripts below are for comparing tools.

The scripts in [`scripts/scan-trial`](../scripts/scan-trial) need Python 3.12
with `numpy` 2.5.5, `opencv-python-headless` 5.1.0.95 and `scikit-image`
0.26.0. Keep videos and results in the ignored `.cache` folder.

```sh
cd scripts/scan-trial
python frames.py measure VIDEO.mp4 motion.csv
python frames.py pick VIDEO.mp4 motion.csv frames --every 0.25 --method sharp --max-side 1920

# Calm recording
python cameras.py find colmap.exe frames work --features sift --points 8192 --size 1920 --mapper global

# Shaky recording: run it again with other numbers, and compare
python cameras.py find colmap.exe frames work2 --features aliked --size 1280 \
    --mapper incremental --tag=-1 -- --default_random_seed 1
# Shaky recording: strict pairs. A new folder, because it needs more pairs
python cameras.py find colmap.exe frames work3 --features aliked --size 1280 --loop-every 1 \
    --mapper incremental --tag=-strict -- --Mapper.min_num_matches 80

python splat.py prepare colmap.exe frames work/sparse-global/0 dataset
python splat.py train spirula.exe dataset scan --steps 30000 --splats 600000
```

`--lens 1360,1360,540,960,0.08,-0.082,0,0.002` tells COLMAP the lens of the
owner's phone for upright 1080x1920 video. All methods found nearly the same
numbers. The global mapper needs it.

Accept a camera result only if it is in one piece, *leaning* is below 5%,
*fastest stretch* below 3 and *explained* above 99%. Neither of the owner's
rooms reaches the last one.

| Script | Purpose |
| --- | --- |
| `frames.py` | Measures blur and movement, picks frames |
| `cameras.py` | Runs COLMAP and checks the result |
| `links.py` | Checks a result against the points that frames share |
| `agree.py` | Drops pairs that contradict the global mapper. Helped in neither room |
| `splat.py` | Prepares, trains and scores a scan |
| `views.py` | Draws a scan from places the camera never was. Needs Brush `f0c682c` |
| `truth.py` | Compares a result with measured positions |
| `measure.py` | Records time and memory of a command |

`views.py`, and `splat.py render`, need options that Brush v0.3.0 lacks. Build
them with Rust 1.100.0: `cargo build --release --locked -p brush-app` at commit
`f0c682ccd370c4d1b7fa6ef60c02531587de82d2`.

## Not checked

- Real size. A video alone has none, and no distances were measured.
- The planned change in recording. No calm recording by the owner exists yet.
- Recordings with sensor data or known camera positions.
- Whether mirrors cause wrong joins, and COLMAP or Spirula with mirrors masked.
- Other phones, and the saved walk on the computer, which is not a room.
- Results differ a little from run to run. Most rows are a single run.
- Time and memory from 01:43 to 01:52 and 02:59 to 03:10 are left out, because
  other work used the graphics card then.
