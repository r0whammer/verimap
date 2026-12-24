# ADR 0005: Scan rooms with one Rust app on phone and PC

Date: 2026-12-24. Status: accepted by the owner in
[#144](https://github.com/r0whammer/verimap/issues/144). Two parts wait for a
trial and may switch to their fallback. Supersedes
[ADR 0002](0002-phone-camera-first.md),
[ADR 0003](0003-live-anchor-and-camera-frame.md) and
[ADR 0004](0004-live-video-depth.md).

## Context

VeriMap grew into a simulator with moving vehicles, a tracker, a sharing
server, an offline web app and a live video link. None of it produces a 3D
room. In the one real 5 m walk replayed so far, the desktop odometry gave no
distance ([results](../status.md#checked-on-real-phones)).

The goal is now narrower: a phone guides you through scanning a room, and you
explore the realistic result on the phone and the PC.

## Decision

| Part | Decision | Replaces |
| --- | --- | --- |
| App | One Rust app for Windows and Android | React, TypeScript, Cesium and the browser |
| Phone camera and AR | A thin Kotlin layer using ARCore | Browser camera page |
| Transfer | Recordings saved on the phone, sent to the PC after the scan; the finished scan comes back | Live WebRTC video |
| 3D building | Existing tools, run as separate programs at pinned versions | Our own odometry, depth model and 1 m height grid |
| PC | The same app receives recordings and runs the 3D tools | Node live server and the separate gateway |
| Proofs | Lean, for the rules that protect saved scans and notes | Proofs for removed features |
| Nix | Proofs and CI | Needing it to run the app |

Exploring, walking, measuring and notes work on both devices. Only scanning
is phone-only, and detailed building is PC-only for now.

The app builds with stable Rust. The proved kernel keeps the pinned compiler
from [ADR 0001](0001-toolchain.md) and is tested with both.

## Waiting for a result

| Question | Decided by | If yes | If no |
| --- | --- | --- | --- |
| Is one Rust app comfortable and fast enough on both devices? | [#181](https://github.com/r0whammer/verimap/issues/181) | It becomes `crates/verimap-app` | One web viewer inside both apps. Check first that it runs with WebAssembly off, as some GrapheneOS settings do |
| Does ARCore work on GrapheneOS? | [#158](https://github.com/r0whammer/verimap/issues/158) | The phone records positions, and depth when available | Another way to track on the phone, tracking on the PC, or standard Android on the spare Pixel 4a |
| Which tools make a recognizable room? | [#149](https://github.com/r0whammer/verimap/issues/149) | Pin them | Rethink Goals 2 to 4: better recording, known camera positions or another tool |

When an issue closes, add its result here and update the stack in
[CLAUDE.md](../../CLAUDE.md).

**#149 so far:** the tools are chosen: COLMAP for the camera positions and
Spirula Studio for the scan ([trial](../scan-tools.md)).
[One command](../../crates/verimap-scan-build/README.md) runs them at pinned
versions. Both of the owner's rooms were built, but the phone moved too fast
for a scan to walk around in. The owner has not yet judged whether the rooms
are recognizable.

## Why

- One app gives both devices the same features without writing them twice.
- Scanning without a network is simpler and more private than streaming, and
  a dropped connection cannot spoil a scan.
- Turning video into 3D is a field of its own with working open tools. Running
  them as separate programs keeps them replaceable.
- Outside tools create the 3D data, so Rust checks what is allowed into the
  saved map. That is where proofs are most useful.

## Consequences

- The Map app goes in [#147](https://github.com/r0whammer/verimap/issues/147),
  the Rust code behind it in
  [#148](https://github.com/r0whammer/verimap/issues/148), and the live pages,
  WebAssembly and Cesium in
  [#170](https://github.com/r0whammer/verimap/issues/170). Until then they
  still run, and [status](../status.md) lists them.
- Properties proved about removed code leave the inventory with a recorded
  reason.
- We depend on tools we do not control. Versions and hashes are pinned, and
  each licence is checked before a tool is bundled.
- Not solved here: mirrors, a tidy scan of large or plain rooms, and building
  on the phone alone.
