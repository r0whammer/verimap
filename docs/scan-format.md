# The saved scan

How a finished scan of a room is stored, on the PC and on the phone. Format
version 1.0. The Rust crate `crates/verimap-scan` is the only way into it: it
checks every byte that comes from outside. [ADR 0006](adr/0006-saved-scan-format.md)
says why it is built this way.

## The folder

```text
<room>/                     chosen by the app, one for each room
  v1/                       the first scan
  v2/                       the next one; v1 stays
    scan.json               describes the scan and lists its files
    seal.txt                written last
    splats.ply              the 3D data
    splats-phone.ply        a smaller version for the phone, if made
    camera-path.json        where the camera was, if known
    walking-surface.ply     what people walk on and bump into, if made
  unfinished/               a save that is running or was interrupted
  lock                      held while saving
```

The version with the highest number is the newest. A saved version never
changes. A folder counts only if it is called `v` and its number.

`seal.txt` is one line: `full` or `phone`, a space, and the SHA-256 of
`scan.json`. That hash is the **id of the scan**. Because `scan.json` has the
hash of every other file, the id stands for the whole scan, and it is the same
on every device.

**A phone copy** has the same `scan.json`, and so the same version and id. Only
the file of kind `splats` is left out, and the seal says `phone`.

## `scan.json`

A scan with only the 3D data, whose size was measured:

```json
{
  "format": "verimap-scan",
  "major": 1,
  "minor": 0,
  "room": "0f1e2d3c4b5a69788796a5b4c3d2e1f0",
  "version": 2,
  "files": [
    {
      "kind": "splats",
      "name": "splats.ply",
      "count": 300000,
      "bytes": 74401484,
      "sha256": "1111111111111111111111111111111111111111111111111111111111111111"
    }
  ],
  "scale": { "metres_per_unit": 0.52, "source": "measured_distance", "uncertainty": 0.02 },
  "up": null,
  "recordings": [
    {
      "kind": "video",
      "sha256": "2222222222222222222222222222222222222222222222222222222222222222"
    }
  ],
  "tools": [{ "name": "COLMAP", "version": "4.2.1", "sha256": null }]
}
```

| Field | Meaning |
| --- | --- |
| `format`, `major`, `minor` | Always `verimap-scan`, and the version of this format |
| `room` | A random number the app gives each room: 32 hexadecimal digits |
| `version` | 1 for the first scan of the room, then higher |
| `files` | Every file except `scan.json` and `seal.txt`: what it is, its name, how many splats, triangles or frames it holds, its size and its SHA-256 |
| `scale` | How many metres one scan unit is, `measured_distance` or `phone_tracking` as the source, and how far off it may be (0.02 is 2%). **`null`: the true size is not known** |
| `up` | A direction of length 1 away from the floor, with `cameras` (a rough guess), `floor`, `phone_gravity` or `person` as the source, and how far it may be off in degrees. `null`: not known |
| `recordings` | What the scan was made from: `video`, `pictures` (a folder) or `phone` (VeriMap's recording), and its hash. Never a path, a name or a device number |
| `tools` | Name, exact version and hash of the programs that made it |

Something unknown is written as `null` or an empty list, never left out and
never guessed. This also holds for `uncertainty`, `uncertainty_deg`, the
`sha256` of a tool, and the files.

The hash of a folder of pictures is the SHA-256 of a text that has `64:` and
the picture's own hash for each picture, in the order of their names as people
sort them (`2.jpg` before `10.jpg`).

## The other files

- **`splats` and `phone_splats`**: a binary little-endian `.ply` as Spirula and
  Brush write it. Each splat has 32-bit floating point numbers: `x y z`, `f_dc_0`
  to `f_dc_2`, 0, 9, 24 or 45 `f_rest_` values, `opacity`, `scale_0` to `scale_2`
  (natural logarithms) and `rot_0` to `rot_3` (w first, any length; readers
  bring it to 1). `nx ny nz` are allowed and ignored.
- **`walking_surface`**: a binary little-endian `.ply` with corners (`x y z`,
  32-bit) and triangles (a byte with 3, and three 32-bit indices).
- **`camera_path`**: JSON.

```json
{
  "paths": [
    {
      "recording": "2222222222222222222222222222222222222222222222222222222222222222",
      "frames": [
        { "time_s": 0.0, "pose": { "position": [0, 0, 0], "rotation": [0, 0, 0, 1] } },
        { "time_s": 0.25, "pose": null }
      ]
    }
  ]
}
```

`time_s` counts from the start of the recording, and is `null` for pictures.
`pose` is `null` where the place of the camera is not known, for example because
tracking was lost.

## Axes, units and directions

- Everything in a scan is in **the axes and the unit of its 3D data**, which are
  those of the tool that made it. Nothing is turned or resized on saving. The
  axes are right-handed.
- **Metres** = scan units × `metres_per_unit`.
- **`up`** levels the scan. It says nothing about north.
- **`pose`** is `T_scan_from_camera`: it turns a point from the camera's axes (x
  right in the picture, y down, z forward) into those of the scan. `position`
  is the camera's place in scan units. `rotation` is a unit quaternion
  `[x, y, z, w]`.
- A scan has no place on Earth, so the east-north-up axes in
  [coordinates.md](coordinates.md) do not apply. Its limit of 100 km does, once
  the size is known.
- Two versions of a room do **not** share axes or size. Nothing may be carried
  over from one to the other without lining them up first. The one exception:
  if their `splats` have the same hash, only facts such as the size or `up`
  changed. A place in scan units is then the same in both, and notes can be
  carried over.

## Limits

| What | Limit |
| --- | --- |
| Splats in one file | 5 million |
| Walking surface | 2 million corners, 4 million triangles |
| Frames in the camera path | 100,000 |
| A coordinate | 1,000,000 scan units, and 100 km with a known size |
| Length of a splat's axis | 1,000,000 scan units |
| `metres_per_unit` | 0.000001 to 1,000,000 |
| Files, recordings, tools | 16, 64, 32 |
| `scan.json` | 256 KiB |
| `camera_path`, a kind added later | 32 MiB, 256 MiB |

File names have at most 64 lowercase letters, digits, `-`, `_` and `.`, begin
and end with a letter or digit, and are not a Windows device name such as `nul`.
So a name cannot leave the folder or mean something else on another system.

## What is refused

Everything is checked before anything is saved, sizes and counts first. A scan
is refused as a whole, with one clear reason, if

- it is not a scan, has another major version, or `scan.json` breaks a rule;
- `seal.txt` does not fit, or a file is missing, not listed, a link, or has
  another size, hash or count than listed;
- a name could leave the folder, or a file or kind is listed twice;
- a number is not finite or outside its limit, a rotation is not usable, a
  triangle does not have three different corners, or times do not go forward;
- there is no 3D data, or the phone version is not smaller than the full one;
- it belongs to another room;
- it is **older** than the newest saved version and not there yet;
- it has **the same version as a saved scan but other content**. This is a
  conflict. It is reported, and the saved scan stays;
- it is a phone copy of a scan that is saved in full, or the other way around.

Offering a scan that is already there is fine. The saved one is checked again.
Versions may skip numbers, and they never wrap around.

## Saving

1. Lock the room, so that only one save runs.
2. Copy each file into `unfinished/`, checking and hashing exactly the bytes
   that are written.
3. Write `scan.json`, then `seal.txt`. Wait until all of it is on the disk.
4. Rename `unfinished/` to `v3/`, for example, in one step. Wait until that is
   on the disk.
5. Only now say "saved".

If the program stops or something fails before step 4, no new version exists,
and the next save clears `unfinished/`. If only the last wait fails, the app is
told that the version is complete but might not survive a power cut, and can try
that step again.

Opening a scan checks `scan.json`, the seal and the file sizes. `verify` reads
and checks every byte.

## New versions of this format

- **An unknown major version is refused** with "Update the app".
- **An unknown minor version is accepted.** A minor version may only add fields
  to `scan.json` or new kinds of files, and an older app must still be right
  when it ignores them. What the app does not know is kept byte for byte (names,
  sizes and hashes are still checked) and reported, so that it can say so.
- Anything else needs a new major version: another meaning, a new value for an
  existing field, or a change inside an existing kind of file.
- In a minor version the app does know, an unknown field or kind is refused.
