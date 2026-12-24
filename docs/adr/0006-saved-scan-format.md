# ADR 0006: Store each scan as a folder that Rust checks and never changes

Date: 2026-12-24. Status: proposed in
[#153](https://github.com/r0whammer/verimap/issues/153). Merging it means that
the owner accepts it.

## Context

Other people's programs build the 3D data ([scan tools](../scan-tools.md)), and
scans travel between a PC and a phone. A finished scan can take an hour to
make, and later notes and measurements depend on it. So a broken, foreign or
half-written scan must never damage a good one, also when the PC loses power.

The unit of length of a video scan is unknown, the direction up is a guess, and
tracking has gaps. The format must be able to say so.

## Decision

[scan-format.md](../scan-format.md) describes the result. The main choices:

1. **A folder for each version, which never changes.** A new scan of a room
   gets the next number. The highest number is the newest.
2. **`scan.json` lists every other file with its size and SHA-256.** Its own
   SHA-256 is the id of the scan. A small seal, written last, holds that id.
3. **One way in.** The crate `verimap-scan` checks everything while copying it
   into a separate folder, waits until it is on the disk, and renames that
   folder in one step.
4. **Numbers decide, never clocks.** A lower number than the newest is refused
   as older. The same number with another id is a conflict to report. The
   decision is made by the proved kernel functions `slot_upsert` and
   `next_sequence`.
5. **The phone gets the same scan, not another one.** The smaller 3D data is
   listed in the same `scan.json`. A phone copy only leaves out the full data.
6. **Unknown major versions are refused. Unknown minor versions are accepted**,
   and what the app does not know is kept and reported. This works because a
   minor version may only add things that are safe to ignore.
7. **Missing facts are stored as missing.** `null` has to be written out, so
   that forgetting a fact is an error and not a silent "unknown".
8. **The data keeps the axes and the unit of the tool.** Size and up are stored
   next to it.

## Rejected

| Idea | Why not |
| --- | --- |
| Change the data to metres with z up on saving | Size and up are often unknown at first and get better later. Rewriting would change the original data, its hash and its colors each time |
| One archive or database file for each scan | Tools and the viewer read `.ply` directly. A 500 MB file inside another gains nothing, and a damaged one is harder to look into |
| A file that names the current version | A second thing that can disagree with the folders. The highest number says the same |
| Hashes only when sending | Damage on the disk would stay unnoticed, and "the same version" could not be compared |
| Dates in `scan.json` | They invite comparing the clocks of two devices. The version number gives the order |
| Moving the files of a build instead of copying them | Half of them would be gone after an interruption. A copy also means that exactly the checked bytes are saved |
| A separate format or number for the phone version | Notes and measurements refer to a scan. It must be the same one on both devices |
| Skip broken splats while saving | Nobody would learn that something was lost. The build step should remove them and say how many |
| Refuse unknown minor versions too | An older phone could not open any scan from a newer PC, although it understands all it needs |
| Tool settings in `scan.json` | They often hold private paths |

## Consequences

- Each new version needs its full size on the disk again, even if only the
  measured size of the room changed. A scan of 300,000 splats takes 74 MB. If
  that hurts, files that do not change can be shared between versions later.
- Old versions stay until something deletes them. Nothing does yet.
- A damaged saved version is reported, but not repaired.
- A room holds either the full scan or a phone copy of a version. Replacing one
  with the other needs an explicit step that does not exist yet.
- Saving reads all data, about 1.4 s for each million splats on the owner's PC.
  Opening checks only `scan.json` and sizes, and takes about 1 ms.
- The disk itself has to keep its promise that confirmed data stays. Tests
  imitate a power cut. A real one was not tried.
- Rust tests cover all of this. Only the two kernel functions are proved.
  [#179](https://github.com/r0whammer/verimap/issues/179) can prove more.

## Room for later

| Later work | How it fits |
| --- | --- |
| Set the size of a scan ([#154](https://github.com/r0whammer/verimap/issues/154)) | Save a new version with the same files and the new size. The old, new and conflict rules then hold for it too |
| Notes, measurements and hidden parts ([#175](https://github.com/r0whammer/verimap/issues/175) to [#177](https://github.com/r0whammer/verimap/issues/177)) | Stored beside the scans and tied to a scan id. Never inside |
| Line up a new scan with the old one ([#178](https://github.com/r0whammer/verimap/issues/178)) | Can be added in a minor version, or stored beside |
| Use the phone's positions ([#161](https://github.com/r0whammer/verimap/issues/161)) | The values exist: `phone`, `phone_tracking`, `phone_gravity`, and frames without a pose |
| Scan part of a room again ([#165](https://github.com/r0whammer/verimap/issues/165)) | A new version that lists several recordings, each with its own camera path |
