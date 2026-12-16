# Coordinates, units, and limits

What is implemented today, followed by conventions that are specified but
not yet used in code.

## Geographic anchor

Each site has an immutable anchor (`GeodeticAnchor`, `verimap-domain`):

| Field | Unit | Accepted range |
| --- | --- | --- |
| `longitude_deg` | WGS84 degrees, east positive | −180 … 180 |
| `latitude_deg` | WGS84 degrees, north positive | −85 … 85 |
| `ellipsoidal_height_m` | metres above the WGS84 ellipsoid | −12 000 … 100 000 |

Values must be finite. A non-finite value is reported before any range
check. The height is **ellipsoidal**, not mean sea level and not height
above ground. The latitude limit keeps every site inside the 2D view's Web
Mercator range (±85.05°; see below).

## Scene frame

Scene coordinates form a right-handed **ENU** frame at the anchor: x east,
y north, z up, in **integer millimetres** (`i64`). The kernel guards apply:

- every coordinate lies in **[−10⁸, 10⁸] mm** (±100 km;
  `COORD_MIN_MM`/`COORD_MAX_MM`). Both ends are accepted;
- an axis interval `[min, max]` is closed, with `min ≤ max` allowed to be
  equal (`AxisBoundsMm`);
- `SceneBounds` additionally requires positive extent on every axis
  (`max > min`).

These guards are proved for the generated model; see
[verification.md](verification.md) rows 1a–1d. Millimetre storage is a
representation, not an accuracy claim.

## Surface grid

A reconstructed chunk is 32 × 32 cells at 1 m (`CELL_SIZE_MM` = 1000,
`CELLS_PER_CHUNK` = 32). `cell_index` is floor division by one metre, so
−1 mm is cell −1, not cell 0. `chunk_cell` then writes

`cell = chunk * 32 + local` with `local` in `0..32`,

including for negative cells: cell −1 is local 31 of chunk −1. Both
functions are proved for the generated model (verification.md rows 9a–9c).
Coordinates outside ±100 km are rejected before the division. A height in a
cell is not a claim about overhangs. Chunk input uses integer millimetres.
When converting metres, round to the nearest millimetre with ties away
from zero before indexing (-0.0005 m becomes -1 mm).

The bundled **Synthetic Site Alpha** (`verimap-sim`, fictional) is anchored
at (−98.35°, 38.75°, 0 m ellipsoidal). Its bounds are x, y ∈ [−100 m, 100 m]
and z ∈ [−20 m, 80 m], a 200 m × 200 m site.

## Rendering

The browser converts scene millimetres to metres (`/ 1000`) and places them
with Cesium's `Transforms.eastNorthUpToFixedFrame` at the anchor. This is
JavaScript `number` (f64) arithmetic. Cesium uploads positions relative to
the eye or to a centre, so f32 GPU precision does not truncate Earth-centred
coordinates.

- **3D:** the scene-bounds box is drawn in true ENU. The reference ground is
  imagery draped on the ellipsoid over the longitude/latitude rectangle that
  contains the site's corners. At this site size, that rectangle and the
  ENU square differ by millimetres. Over areas tens of kilometres across,
  they would not.
- **2D:** Web Mercator, which is conformal, so a square site stays square.
  Cesium's default plate carrée would stretch it east–west by
  1/cos(latitude), 1.28× at the demo site. Web Mercator still varies in
  scale with latitude, so a distance read off the 2D screen is not a
  measurement. 2D does not show height.

## Sensor frames

`verimap-geometry` holds named, versioned rigid transforms. It is outside
the extracted kernel: every component is `f64`.

- A transform is `T_parent_from_child`. It rotates a child-frame point into
  the parent, then adds the child origin expressed in the parent, in metres.
- Quaternions are `[x, y, z, w]`. A component that is not finite is rejected
  before the norm is considered. The Euclidean norm must lie within
  **1e-9** of 1 (`ROTATION_NORM_TOLERANCE`). Values in that closed band are
  stored unchanged. Rotation divides by the squared norm to preserve
  length. `q` and `-q` are both
  accepted.
- `FrameRegistry` keys a transform by child frame and calibration version.
  An unknown pair is `GeometryError::UnknownFrame` and yields no point, so
  the caller can reject the observation before scene state changes. The same
  registration again is a no-op; a different transform at the same key is
  `FrameConflict` and leaves the registry as it was.
- Composition normalizes the quaternion product to prevent drift.
  Non-finite point inputs and results, including overflow during composition
  or inversion, return `GeometryError::NonFinite`. Round-trip tests use an absolute tolerance of `1e-8` m on
  points within a kilometre of the origin with metre-scale translations.

## Geodesy

`verimap-geometry` converts WGS84 geodetic positions (`Wgs84Position`:
longitude, latitude, **ellipsoidal** height) to ECEF and to a local ENU
frame at an anchor (`EnuFrame`), and back, in `f64` with the WGS84
constants a = 6 378 137 m, f = 1/298.257 223 563. ECEF→geodetic iterates a
fixed eight times. Tests compare with closed-form reference points and
with values from an independent Python implementation
(`scripts/enu_reference.py`), including points with negative east, north
and up, to 1e-6 m. Round trips hold within 1e-6 m over ±2 km of any anchor
with |latitude| ≤ 85°. Live phone ingest uses it (docs/live-ingest.md).

## Specified, not yet implemented

These come from CLAUDE.md §5 and are listed here so the first code that uses
them matches:

- Confidence: integer basis points in [0, 10 000] (implemented in the
  kernel; not yet on the wire).
