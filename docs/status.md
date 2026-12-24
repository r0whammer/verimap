# Implementation status

What exists on `main` and has been checked. This is the only file that claims
progress. Updated 2026-12-24.

**Scanning a room and exploring it in 3D does not work yet.** What runs today
is an older browser demo with simulated objects and a live phone video
prototype. Both are being removed. The proved Rust kernel and the test tools
stay.

The direction is in [CLAUDE.md](../CLAUDE.md) and
[ADR 0005](adr/0005-room-scanning-stack.md). Open work is in the
[milestones](https://github.com/r0whammer/verimap/milestones).

## Room scanning

| Part | State | Next step |
| --- | --- | --- |
| Turn a phone video into a 3D room | [`just scan`](../crates/verimap-scan-build/README.md) builds a 3D scan on the Windows PC with one command and says when not to trust it. The generated test room came out right. The [tools are chosen](scan-tools.md). Both of the owner's rooms were built with them, but from fast recordings: they are not good enough to walk around in, and the owner has not judged them yet | A slower recording ([#150](https://github.com/r0whammer/verimap/issues/150)). [#149](https://github.com/r0whammer/verimap/issues/149) waits for the owner |
| Shared Rust app for Windows and Android | Not built | [#181](https://github.com/r0whammer/verimap/issues/181) is the trial |
| AR tracking on the phone | Unknown. The browser reported "AR not found" on GrapheneOS; a native app has not been tried | [#158](https://github.com/r0whammer/verimap/issues/158) |
| Fly, look down, walk in first person | Not built | [Goal 1](https://github.com/r0whammer/verimap/milestone/8) |
| Guided scanning with a coverage overlay | Not built | [Goal 2](https://github.com/r0whammer/verimap/milestone/9) |
| Rooms on both devices, sent and built automatically | Not built | [Goal 3](https://github.com/r0whammer/verimap/milestone/10) |
| Measuring and lasting notes | Not built. The old Rust rules for markers, lines, areas and undo will be reused | [Goal 4](https://github.com/r0whammer/verimap/milestone/11) |

Merging: the owner approves every merge until
[#146](https://github.com/r0whammer/verimap/issues/146) is closed.

## What stays

| Part | State | Evidence |
| --- | --- | --- |
| `verimap-kernel`: limits, revisions, deletions, sequence numbers | All 17 public functions have a checked property. Properties of removed features will go with them | [Verification ledger](verification.md), `just audit` |
| Proof inventory and regression gate | Works, runs in CI | [How it works](verification.md#inventory-and-regression-gate), `just proof-diff` |
| Annotations with undo, revision and deletion rules | Tested in Rust, and through the old Map app | `crates/verimap-domain` |
| Bounded parsing of outside data | Tested for today's messages and files | `crates/verimap-protocol` |
| Coordinate frames and transforms | Tested, not proved | [Coordinates](coordinates.md), `crates/verimap-geometry` |
| Coverage, property and mutation checks | Run in CI. New Rust lines need unit tests | [Coverage](coverage.md) |
| Pinned Nix shell | Works on Linux and in WSL2. It will be needed only for proofs and CI | [ADR 0001](adr/0001-toolchain.md) |

A pull request waits 30 to 40 minutes for CI
([#145](https://github.com/r0whammer/verimap/issues/145)).

## What is being removed

This code still runs and its checks still pass in CI. Add nothing to it. The
linked documents describe what it does and its limits. They are not requests
for work.

### The simulated Map app

Removed by [#147](https://github.com/r0whammer/verimap/issues/147). Start it
with `just dev`.

- A made-up site with moving vehicles, a person and an animal, in 2D and 3D.
- Markers, lines, areas, surface corrections, undo, filters, playback and
  rewind.
- [Offline use](offline.md), session files, [fault controls](protocol.md), a
  debug layer and [benchmarks](benchmarks/README.md).
- The WebXR page `/pixel.html` and [phone capture files](phone-replay.md).

**Saved sessions.** The Map app keeps one session per browser in IndexedDB.
Each request's events, inputs and head are stored in one transaction before
the app answers. On reload it replays the inputs and compares every event with
the stored one. It stops at 200,000 events or 32 MiB. A failed write stops
editing until a reload. The live pages save their map in the same way
([details](live-ingest.md#saved-walk)).

### The Rust code behind it

Removed by [#148](https://github.com/r0whammer/verimap/issues/148), except
parts that the new app can use.

- The simulated site, detector and [seeking with checkpoints](review-seek.md).
- The baseline tracker. It cannot tell similar objects apart reliably.
- The [gateway](gateway.md), its replicas and connected mode.

### The live and camera pages

Removed by [#170](https://github.com/r0whammer/verimap/issues/170), once the
new app can record, transfer and view. Start them with `just phone-test` or
`just demo-lan <ip> live`.

- [Pairing by QR code and live video](demo-lan.md), [phone sensors](live-sensors.md)
  and [frame sampling](live-frames.md).
- The [live map](live-ingest.md), [desktop depth](live-depth-map.md) and
  experimental [visual odometry](live-vo.md).
- [Recording](live-recording.md), [walk replay](replay-walks.md), the
  [guided phone test](phone-test.md), [USB phone checks](phone-check.md) and the
  [ADVIO adapter](advio-adapter.md).
- The WebAssembly core, the [worker protocol](protocol.md) and the 1 m height
  grid.

## Checked on real phones

Results from the old code that still matter:

| Date | Phone | Result |
| --- | --- | --- |
| 2026-12-22 | Pixel 4a, GrapheneOS, Vanadium 132 | All 12 [Map app checks](phone-check.md) passed over USB: touch, rotation, screen lock, offline start and the same state hash as native Rust. 54 frames/s while panning. **WebAssembly is off in Vanadium** until JavaScript JIT is allowed for the site |
| 2026-12-23 | Same Pixel 4a | All 9 [camera checks](phone-check.md#camera-page) passed three times. Video ran at 360×640 and 29 to 30 frames/s and resumed after a 10 s screen lock. The phone lay flat, so the picture was black. The walk, GPS and sensor-count steps were skipped |
| December 2026 | An Android phone | One person completed the [guided phone test](phone-test.md) over Wi-Fi: 8 steps passed and GPS was skipped. Live positions stopped after 115 s for an unknown reason. A second, shorter run failed the screen lock step |
| 2026-12-23 | Two saved guided tests (Android, Chrome 159) | [Replay](replay-walks.md) gave the same counts each time. **Visual odometry gave no distance for the 5 m walk**, live or replayed |

A Pixel 7 on GrapheneOS has streamed camera video to a Windows PC. The Map app
has not been checked on one.

## Not checked

- Anything on an iPhone.
- Mapping from real phone video. The live depth map has been tested only with
  generated rooms.
- Speed on a PC with a graphics card. With software rendering in WSL2, the old
  Map app reached 0.88 frames/s ([results](benchmarks/README.md)).
- Joining the gateway from a physical phone.

## Older records

The detailed evidence for each closed issue, up to 2026-12-24, is in the
[previous version of this file](https://github.com/r0whammer/verimap/blob/cfd021ba40701bdc2f3cbeea129f7d3c4b1cc57f/docs/status.md).
Comments in old code that cite a numbered section, such as "CLAUDE.md §4",
mean the
[previous CLAUDE.md](https://github.com/r0whammer/verimap/blob/cfd021ba40701bdc2f3cbeea129f7d3c4b1cc57f/CLAUDE.md).
