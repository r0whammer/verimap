# From a video to a 3D scan

One command that turns a phone video, or a folder of pictures, into a 3D scan
on a Windows PC. The tools and the reasons for them are in
[docs/scan-tools.md](../../docs/scan-tools.md).

```sh
just scan "C:\Videos\my room.mp4"          # from WSL or Git Bash
cargo run --release --locked -p verimap-scan-build -- "C:\Videos\my room.mp4"
```

Both need [Rust for Windows](https://rustup.rs) and a Vulkan graphics card.
The methods for shaky recordings need an NVIDIA card. Nix is not needed. From
WSL, keep the repository on a Windows drive, and write folders given to options
such as `--out` as Windows paths.

`--help` lists the options. Run the same command again to continue after an
interruption: finished steps are used again if the recording, the settings, the
tools and every file are still the same.

## What it does

1. **Tools.** Fetches each tool once from its official page into
   `.cache/scan-build-tools`, about 700 MB. A download with the wrong hash is
   deleted and never started. Later runs check the hash of every file again.
2. **Pictures.** Takes the sharpest frame of each quarter second and fewer
   while the phone hardly moves, at most 900. Videos are turned upright.
   All pictures of a folder are used, in the order of their names.
3. **Camera path.** Tries the simple method first and measures the result. Only
   if that fails a check, it tries the methods for shaky recordings: the
   learned one from up to three starts, because its result depends on chance
   (only one start if that places less than half of the pictures), and then a
   stricter one. It stops at the first path that passes every check.
   Otherwise it keeps the one with the most pictures that is not plainly wrong.
4. **Flat pictures.** Removes the lens distortion and the misplaced pictures.
5. **Scan.** Trains the splats, then checks the file: size, count, and that
   every number is finite.

| Check of a camera path | Trusted | Refused |
| --- | --- | --- |
| Pictures placed | 90% or more, in one piece | less than 50%, or fewer than 20 |
| Pictures that lean sideways | less than 5% | more than 10% |
| Fastest stretch, compared with the usual speed | less than 3x | more than 4x |
| Strong links between pictures that fit the path | 99% or more | less than 90% |

A path between the two columns still becomes a scan, but the command ends with
**DO NOT TRUST THIS SCAN** and the reasons, and the report says
`"trustworthy": false`. A refused path gives no scan and an explanation. Passing
the checks does not prove that a scan is right.

## Files

They go to `.cache/scans/<name>-<number>`, which git ignores, or to `--out`. The
number stands for the recording, the settings and the tools. A folder that
holds anything else is never touched.

| File | Content |
| --- | --- |
| `scan.ply` | The scan as Gaussian splats, in the usual PLY form |
| `cameras.json` | Where each picture was taken, the lens and the way up |
| `report.json` | Settings, tool versions, licences and hashes, times, every try with its checks, and the hashes of the other two files. Written last: a folder without it is incomplete. It does not name the recording |
| `work/` | The steps, until the build is complete. `--keep-work` keeps them |

This is a plain build folder and not the saved scan format of the app
([#153](https://github.com/r0whammer/verimap/issues/153)). **The true size of a
scan is unknown**: a video alone does not have one.

## Limits

- Videos up to 20 GB and 30 minutes; folders with 20 to 5000 pictures of one
  size.
- 3 hours and 20 GB of disk by default (`--max-minutes`, `--max-gb`). 5 GB
  always stay free on the drive.
- One recording per build. Pictures of another shape, as after turning the
  phone, are left out.
- Tools get file names as arguments, never through a shell. Windows ends them
  together with this command, also if it is closed or crashes.
- Spirula always runs without its viewer, which would show the scan to the whole
  network.

## Measured

On 2026-12-24 with an RTX 2080 (8 GB), 30,000 steps and 300,000 splats. Other
programs used the PC at the same time, so the times are rough.

| | Generated room, pictures | Generated room, video | Room 1 of the trial |
| --- | --- | --- | --- |
| Pictures used and placed | 270 of 270 | 80 of 80 | 155 of 178 |
| Method | simple | simple | learned, start 2 |
| Camera position error | 0.02 cm typical, 0.05 cm worst | 0.02 cm, 0.06 cm | not known |
| Splats to the nearest real surface | 0.2 cm typical, 94% within 5 cm | 0.4 cm, 91% | not known |
| Verdict of the command | trusted | trusted | do not trust |
| Time for cameras / scan | 21 / 8 min | 4 / 8 min | 20 / 11 min |

The generated room is easier than a real one: sharp pictures, even light and
strong patterns. No calm recording of a real room has been built with this
command yet.

## Licences of the tools

They run as separate programs, are fetched by each user from the official
pages, and are not part of this repository. `report.json` lists them.

- Spirula Studio and ffmpeg: GPL-3.0. Shipping them with the app would mean
  following that licence.
- COLMAP and its data files: BSD-3-Clause, LightGlue: Apache-2.0.
- **NVIDIA's libraries** (1.5 GB) have a licence of their own that does not
  allow passing them on freely. They are fetched only for the methods for shaky
  recordings, from NVIDIA's packages on PyPI. `--simple-only` never fetches
  them.

## Code

`pipeline.rs` runs the steps. `tools.rs` pins and fetches the tools, `run.rs`
starts them, and `stage.rs` keeps finished steps. `pictures.rs`, `cameras.rs`
and `scan.rs` are the steps, `path.rs` holds the checks and `problem.rs` the
messages. The tests use stand-ins for all tools (`tests/support`) and need no
graphics card or internet. [`verimap-windows`](../verimap-windows) holds the two
Windows calls that need `unsafe`.
