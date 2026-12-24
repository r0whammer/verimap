# Generated test room

A small furnished room drawn by the computer, and a phone-like walk through
it. Because the room is made from code, the right answer to every question
about a scan of it is known: where the camera was, how far away each pixel
is, and how long the walls are.

```sh
just test-room                        # small: 60 frames of 360 x 640
just test-room full --mirror          # full: 270 frames of 720 x 1280
cargo run --release -p verimap-testroom -- small my-folder --blur --dark
```

The result goes to `target/test-room/<size>`, which git ignores. `--help`
lists the options. Everything runs on the processor.

| Option | Effect |
| --- | --- |
| `--seed N` | Other patterns and hand shake. The room keeps its shape |
| `--size WxH`, `--frames N`, `--laps N` | Image size, frame count, and 1 to 3 laps of 20 s |
| `--blur` | Motion blur of a 1/30 s exposure |
| `--dark` | A dim room with sensor noise |
| `--missed-corner` | The walk goes back and forth and never shows the north-east corner directly. The mirror can still show it |
| `--mirror` | A mirror on the south wall with a true reflection |
| `--distortion` | Slight radial lens distortion (`k1` 0.04, `k2` 0.01). Without it the lens is an exact pinhole |

## Files

| File | Content |
| --- | --- |
| `images/frame_00000.png` … | The pictures. **Give a scan tool only this folder**; the rest is the answer |
| `depth/frame_00000.png` … | Depth: 16-bit gray, millimeters |
| `transforms.json` | Lens and camera poses in Nerfstudio's form. Written last: a folder without it, or with an empty one, is incomplete |
| `sparse/0/*.txt` | The same cameras as a COLMAP text model, plus about 2,000 points on surfaces and the frames that see them |
| `motion.csv` | Gyroscope and accelerometer, 200 readings per second |
| `room.json` | Room, furniture, mirror, missed corner, known distances and the options used |
| `room.ply` | Every side that faces into the room, as a triangle mesh |

## Axes and units

Lengths are meters, except for the depth pictures.

- **World:** x east, y north, z up; right-handed. The origin is the middle of
  the floor and the floor is z = 0. The room spans x ±2.3, y ±1.8 and z 0 to
  2.5. The west wall is the plain one.
- **Pictures:** stored upright. The first pixel is the top left one. Pixel
  positions count from the outer corner of the picture, so the middle of the
  first pixel is (0.5, 0.5). COLMAP and Nerfstudio do the same. The
  brightness curve is a gamma of 2.
- **Depth:** the distance along the viewing axis, not along the ray, for the
  middle of the pixel. On a mirror it is the distance to the glass.
- **`transforms.json`:** `transform_matrix` is camera to world. Camera axes
  are x right, y **up**, z **backward** (OpenGL). The last column is the
  camera's position.
- **`images.txt`:** quaternion (`qw qx qy qz`) and translation are **world to
  camera**. Camera axes are x right, y **down**, z **forward** (OpenCV). The
  camera's position is `-Rᵀt`.
- **`motion.csv`:** phone axes, which equal the camera axes of
  `transforms.json`; for an upright phone these are also Android's. The
  gyroscope is in rad/s, right-handed. The accelerometer is in m/s² and
  includes gravity's reaction: at rest, the axis that points up reads +9.8.
  `time_s` runs on the same clock as in `transforms.json`.
- **`room.json`:** boxes are given by center, size and `yaw_deg`, the turn
  counterclockwise seen from above. `mirror_corners_m` runs counterclockwise
  seen from the room. The mirror is at y = -1.77, so anything a scan places
  beyond the south wall (y < -1.8) is the false room.

With `--blur`, poses and depth are for the middle of the exposure.

## What is guaranteed

The same options give the same files, byte for byte, on Windows and Linux, in
debug and release builds. The code uses only arithmetic that IEEE 754 fixes
exactly, and its own sine and cosine, because the systems' versions differ. A
test compares fingerprints of the text files and of the pixels with stored
values. A new version of the `png` crate could change the picture files, but
not the pixels in them.

`tests/dataset.rs` reads the files with separate code, following only this
page. It checks that both camera formats agree, that known points appear at
their pixels with the right color, that depth lies on the furniture, that
depth and poses give the known distances, and that the motion readings lead
from frame to frame.

COLMAP 4.2.1 was also run once on the pictures alone, on 2026-12-24, with
default options and seed 1. Its camera positions were then compared with
`sparse/0` (`colmap model_comparer`, which first aligns scale and position):

| Version | Frames placed | Mean position error | Mean rotation error |
| --- | --- | --- | --- |
| small | 60 of 60 | 0.6 mm | 0.03° |
| full | 270 of 270 | 0.3 mm | 0.01° |

The full run used 2,000 features per picture and compared only pictures close
in time or one lap apart. Splat trainers, Nerfstudio and the hard options have
not been tried.

## What it does not imitate

No cast shadows, glossy surfaces, windows, rolling shutter, focus changes,
automatic exposure or video compression. Motion readings have no noise or
offset, and the sensors sit exactly in the lens. A scan that works here can
still fail in a real room.

## Dependencies

`png` writes the compressed pictures and the 16-bit depth in the form that
COLMAP and Nerfstudio read. `serde` and `serde_json` were already in the
workspace. There is no graphics or math library.
