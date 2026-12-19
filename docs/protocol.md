# Worker bridge protocol

The messages between the UI thread and the core worker. Version **0.11**.
The source of truth is `crates/verimap-protocol`. Never edit the generated
files `schemas/worker-bridge.schema.json` (JSON Schema 2020-12) and
`web/src/generated/protocol.ts` by hand. Regenerate them with `just gen`;
`just check-generated` fails if they are stale.

## Transport

The UI starts a dedicated module worker (`web/src/worker/core.worker.ts`).
The worker loads the WASM core and passes each small message to `Core.handle` as a
JSON string. Each request produces exactly one event, and events come back
in request order. The worker posts the parsed event back to the UI.
Messages are JSON objects tagged by `type`.

The one exception is `recovering`. Before it answers `hello`, the worker
replays and checks the session saved in IndexedDB (docs/status.md), and it
posts `recovering` progress at the start and then at least once a second
while that runs. These events answer no request. The UI fails startup if
the core gives no sign of life for 15 s (`HANDSHAKE_TIMEOUT_MS`): to load
and first answer, and then between two progress events. A long recovery
can therefore take longer than 15 s in total, but a stalled one cannot
hang startup. `recovering` after the handshake fails the session.

The `recovering` event introduced in 0.4 remains part of the 0.11 bridge.
The `gateway` event (0.10, below) is the second unsolicited event.

After the handshake, an `error` with code `internal` stops the writer. The
UI sets Failed, terminates the worker, and stays there until reload.
Dismissing a notice does not return to Ready. Playback, Step, and edits stay
disabled. Other error codes are refused requests: the session stays Ready.

The UI (`web/src/worker/bridge.ts`) matches answers to requests by that
order: it keeps a FIFO of pending requests, and an event with no pending
request fails the session. Requests sent before the handshake completes, or
pending when the worker fails, resolve with an `internal` error instead of
hanging.

TypeScript types describe the messages but validate nothing at runtime. The
Rust side parses and validates every request. The UI checks that an event
has a known `type` and fails the session if it does not.

## Transient point preview (0.7)

A scene update can include `depth_preview`, a complete batch of scene-frame
`PointMmDto` samples. A delta without a batch retains the previous one. An
empty array clears the preview. Replacement snapshots discard prior samples,
including on entry to review. Returning live restores the latest batch.
An advance spanning several captures sends only the newest one. The demo
produces at most 484 samples per capture. These points have no journal
identity, persistence, picking target or effect on canonical hashes.

## Simulated source faults (0.8)

Each live `advance` accepts independent `camera_fault` and `pose_fault` modes.
Omission means `off`, including when recovering old requests. The UI resets
both controls on reload or successful import. Previously injected faults
replay from the durable request stream, and reports held before a mode
change still drain. Demo file export refuses affected sessions because the
file format regenerates clean inputs. Export before testing.

The injector operates on camera fixes and poses before queue admission.
Image-only evidence bypasses it. The session seed, source salt and sequence
select about one in four envelopes independently of sensor randomness.

| Mode | Effect |
| --- | --- |
| `duplicate` | Repeat a selected envelope immediately. Normalization rejects the second copy as `Duplicate`. |
| `reorder` | Hold selected reports for 12 ticks. Older fixes matching a newer track count as late. |
| `delay` | Shift all deliveries by three ticks, preserving acquisition time. |
| `missing` | Suppress selected reports before ingestion. |
| `malformed` | Clear selected source IDs, causing `Invalid`. |
| `burst` | Group all reports at multiples of 20 ticks. The input queue can drop overflow. |
| `missing_transform` | Use an unregistered frame for selected reports, causing `UnknownFrame`. |

`camera_faults` and `pose_faults` count originals affected since session start,
including withheld and dropped reports. Ingest outcomes count deliveries
that reach normalization. The simulator adapter health remains independent.

## Messages (0.11)

`open_capture` carries a phone-v1 JSON string in `capture` through the
bulk WASM entry point (4 MiB maximum). On success the scene is replaced
with a read-only review. Its optional `timeline.capture` reports total
frames, observed cells in this prefix and the latest camera centre.
Positive review steps skip gaps to reach at least the next exposure.
`go_live` shows the recording end. `close_capture` restores the demo
view and its original review position. Neither operation writes storage.

Since 0.11, `open_capture` also accepts a live walk file (it starts with
`VeriMap-walk/`; up to 32 MiB, see
[walk export](live-ingest.md#walk-export)). Its committed journal is rebuilt
instead of replayed from observations. `timeline.capture.trail` lists
camera or phone positions up to the shown tick (newest 512), for phone
captures too, and `timeline.capture.walk` names a walk's anchor origin,
dropped poses and the observation sources in its journal.

Requests (UI → core):

| `type` | Fields | Mode | Effect |
| --- | --- | --- | --- |
| `hello` | `protocol`, `ui_build` | before handshake | Opens the session. Must be first. |
| `advance` | `ticks` (1–100), `camera_fault?`, `pose_fault?` | live | Runs the simulation and pipeline one tick at a time. |
| `put_path` | `target?`, `label`, `vertices`, `closed`, `placement` | live | Creates or replaces a line or polygon. Delete either with `delete_annotation`. |
| `add_marker` | `label`, `at` | live | Commits a new operator marker. |
| `edit_marker` | `id`, `base_revision`, `label?`, `at?` | live | Relabels and/or moves a marker if it is still at `base_revision`. |
| `delete_annotation` | `id`, `base_revision` | live | Deletes (tombstones) a marker, line, or polygon. |
| `put_correction` | `at` (metres), optional `target` (ID and base revision) | live | Creates or revises a 2 × 2 m operator height correction. The picked cell is the southwest cell. All four corners must be inside the site. |
| `undo_annotation` | `id`, `base_revision` | live | Compensates the specified current annotation revision. Creation becomes a deletion, an edit restores the preceding complete value, and a deletion can be copied once to a fresh ID (a second attempt fails with `rejected`). Older revisions fail with `precondition_failed`. Added in 0.4. |
| `remove_entity` | `id`, `base_revision` | live | Deletes (tombstones) a track. |
| `inspect_entity` | `id` | either | A track's details and history in the current view. Includes up to 16 retained unresolved camera observations delivered by the view tick, newest delivery first. Earlier reports can age out of the live 1,024-image history while reviewing an old tick. |
| `review` | `tick` | either | Shows the state at `tick` (clamped to the live tick), replayed from the journal. |
| `review_step` | `ticks` (1–100) | review | Moves the review forward through the journal. |
| `go_live` | — | either | Leaves review. |
| `open_capture` | `capture` | either | Open a read-only phone recording in memory. |
| `close_capture` | none | capture | Restore the previous demo view. |
| `export_session` | none | demo | Download the full live journal, including events beyond the review cursor. |
| `import_session` | `archive`, `observations` | demo | Stage and validate a session, then replace the live view and leave review. |
| `state_hash` | — | either | Canonical state hash of the current view. |
| `connect_gateway` | `token?` (1–128 printable ASCII) | not following | Follow the same-origin gateway as a replica (0.10, below). Without a token the view is read-only. |
| `leave_gateway` | none | following | Stop following and show the local demo session again. This is the explicit way to start an independent local session. |
| `dismiss_pending` | `id` | following | Remove a refused or unconfirmed pending edit from the list. |

Events (core → UI):

| `type` | Fields | Answers |
| --- | --- | --- |
| `recovering` | `done`, `total` | Nothing; progress before `ready` (above). Committed events checked so far, of those saved. |
| `ready` | `protocol`, `core_build`, `site`, `session`, `scene` | `hello` accepted. `scene` is a complete (replacing) view. |
| `incompatible` | `core_protocol`, `ui_protocol` | `hello` refused. The UI terminates the worker. |
| `session_export` | `archive` | Successful export as UTF-8 text. |
| `scene` | `update` | Every request that changes or switches the view. |
| `entity_detail` | `detail` | `inspect_entity`. |
| `state_hash` | `tick`, `sequence`, `hash` | `state_hash`. |
| `error` | `code`, `message` | Any request that was refused. No state changed. |
| `pending` | `pending` | An edit sent to the gateway while following it (0.10). |
| `gateway` | `status`, `pending`, `update?` | Nothing; pushed while following a gateway (0.10). |

### Following a gateway (0.10)

`connect_gateway` puts the worker into connected mode. The worker hosts
the Rust replica (`verimap_domain::Replica` with
`verimap_protocol::replica::ReplicaClient`, docs/gateway.md) and performs
its actions with `fetch` and a `WebSocket` on the page's own origin
(`/v1/checkpoint`, `/v1/events`, `/v1/stream`, `/v1/commands`). The
gateway sends no CORS headers, so it must be served from the same origin,
for example through the Vite proxy (`VERIMAP_GATEWAY_URL`) or, for a LAN
phone over TLS, the live server's gateway proxy (docs/demo-lan.md). Rust
decides what to fetch and when to retry. TypeScript only moves bytes and
reports a monotonic time (`Core.gateway_input`,
`Core.gateway_tick`, `Core.gateway_outbox`).

Browsers cannot read the HTTP refusal of a WebSocket upgrade. A stream
that closes before it ever opened is therefore probed with
`GET /v1/events?after=N&limit=1`: a 409 is treated as a refused stream,
a head more than 10,000 events ahead takes a newer checkpoint, and
anything else is an ordinary disconnect with backoff.

While following, the view is the replica's store. A `gateway` event
carries the status, the pending edits and, when the replica changed, a
scene update (`replace: true` after a checkpoint). `timeline.connected`
is true and playback, review, simulation, import and export are refused
with `wrong_mode`. `inspect_entity` and `state_hash` read the replica.

`status.current` is true only when the stream is open, nothing is
missing, buffered or behind the known head, and the checkpoint belongs to
the same site. The UI shows green only then. A gap, a resync, a refused
stream, a wrong site or a disconnect is shown as not current.

Operator edits (`add_marker`, `edit_marker`, `put_path`,
`put_correction`, `delete_annotation`, `undo_annotation`) are validated in
Rust and sent to `POST /v1/commands` with the session token. They are not
applied locally. The answer is a `pending` event in state `sending`. It
moves to `accepted` (with the committed sequence) when the gateway
replies, and leaves the list once the replica has applied that sequence.
A refusal or a lost answer becomes `refused` or `unknown` and stays
until dismissed. A lost answer is not retried, because creation has no
idempotency key. At most 16 edits can be pending. Edits are refused with
`wrong_mode` without a token, while the stream is not open, or for any
other request. A disconnected viewer can still inspect the cached scene
but never becomes a second writer: `leave_gateway` is the only way back
to a local session.

Error codes: `request_too_large`, `malformed_request`, `invalid_field`,
`handshake_required`, `not_found`, `deleted`, `precondition_failed`,
`wrong_mode`, `journal_full`, `rejected`, `internal`. `message` is
diagnostic text for people. The UI renders it as text and never interprets
it.

### Scene updates

`SceneUpdateDto` carries what the view shows, not raw observations:

- `replace: true`: the lists are the complete view, and the UI discards
  everything else (`ready`, `review`, `go_live`).
- `replace: false`: upserts (`entities`, `annotations`, `chunks`) and removals
  (`removed_entities`, `removed_annotations`, `removed_chunks`) by ID. They
  cover every object the request created, changed, or deleted, and every
  track whose freshness changed because the clock moved. A chunk id is the
  text `ix,iy`. Unknown cells (`known: false`, height 0, occupancy 0) are
  not observed-empty cells, and a height grid does not represent overhangs.
- `timeline`: the view's mode, tick, and last sequence, the live tick and
  sequence, the journal's size and bound, and the live session's track and
  marker records (tombstones included) against the session file limit
  (`archive_objects`, `archive_object_limit`).
- `stats`: the live session's observation counts. `received` counts every
  fully processed report and equals `accepted + duplicates + late + rejected +
  unresolved + poses`. `unresolved` counts image-only camera reports without
  a 3D fix, which appear in history but never change track state. `poses`
  counts accepted platform poses, which are not scene events (0.4).
  In 0.6, `stats.pose_health` and `stats.detector_health` report live
  adapter health (healthy, degraded or missing), including during review.
  Live queue peaks count deliveries in one clock tick. The source FIFO
  admits the first 16, counting excess raw reports in `queue_dropped`.
  After each four normalized results, the authority drains them in order
  before normalization resumes. `queue_backpressure` counts one per
  overflowing tick plus one for each such stall. Both queues empty before
  the next tick. An authority failure returns a problem and all committed
  changes up to the stop. Peak and pressure metrics reset on archive import.
  The newest 1,024 unresolved images are retained independently of their
  lifetime counter. `freshness_ticks` is the live scene clock minus the
  newest retained track acquisition tick, or null without tracks.
- `problem`: set when a request stopped part way and the update holds only
  what was done. For example, a full journal stops `advance`.

The UI applies updates in arrival order (`web/src/scene/model.ts`). It makes
no domain decisions.

### Live and review

The local core runs a single session. `review` replays the committed journal
from the start into a separate read-only store, up to the last event at or
before `tick`. While reviewing:

- requests that would change the session (`advance`, edits) fail with
  `wrong_mode`;
- the live session does not advance, so scene time is paused;
- `go_live` discards the review store and shows the unchanged live state.

Reviewing therefore never mutates the live session. The e2e suite checks
this by comparing the live state hash before and after a review.

### Edits and revisions

Every committed event has the next authority sequence, and an object's
revision is the sequence of the event that last changed it. Edits and
deletions name the `base_revision` the operator saw. If the object has
changed since then, the edit fails with `precondition_failed`, and a
deleted object reports `deleted`. Deletions leave tombstones, so a deleted
ID is never reused or resurrected in the session.

For `put_path`, omit `target` or send null to create. To edit, send
`{id, base_revision}` captured at the start of editing. The kind cannot
change. The ordered metre coordinates are quantized to millimetres and
placed on the ground plane. Lines require 2 to 256 distinct vertices.
Polygons (`closed: true`) require 3 to 256 and a simple boundary. Omit the
repeated closing vertex. The store checks every point against the site.
In scene updates `position` is the pin or first vertex, and `vertices`
contains the entire path in millimetres or an empty list for a marker.

Undo is a new compensating event, never a journal rewrite. Undoing a
deletion commits an `AnnotationRestored` event (committed-event schema 3)
that names the deleted ID and the sequence of the deletion it compensates.
The scene store records each restored deletion as part of its state, and
the canonical encoding (v3) includes that set, so a store rebuilt by
replaying the journal refuses to restore the same deletion again, as the
live store does.

Marker positions arrive as `PlacedPointDto`: metres plus a `placement`
saying where the height came from. In 0.4 the only placement is
`ground_plane`, which stores the marker at z = 0 m. The UI states that this
is an assumed height, not a measured surface.

Since 0.5, `operator_height` identifies a committed correction. Rust snaps
the pick down to a metre cell after quantization and returns four corners
at the entered height above the anchor. Ordinary paths and markers still
require `ground_plane`. Corrections use operator annotation revisions and
support deletion and undo. In overlapping cells the display uses the newest
operator revision. Deleting it exposes any older patch, then the latest
sensor measurement. The derived chunk is never rewritten.

### State hash

`state_hash` is the 64-bit FNV-1a of the view's canonical encoding
(`verimap_domain::canonical`). The encoding writes fields in a fixed order
and maps in ID order, so native and WASM builds produce the same bytes for
the same events. It is a checksum for comparing replays, not a
cryptographic digest. `fixtures/replay/demo-seed-1.json` records native
hashes of the seeded demo session at several ticks. The Rust tests and the
browser e2e suite (WASM) both compare against it.

## Validation before use

`parse_request` checks, in this order:

1. size: at most 64 KiB of UTF-8 (`MAX_REQUEST_BYTES`), checked before
   parsing;
2. shape: valid JSON matching a known message. Unknown fields and unknown
   `type` values are rejected (`deny_unknown_fields`);
3. fields: `ui_build` must be 1–64 printable ASCII characters; `ticks`
   must be 1–100 (`MAX_TICKS_PER_REQUEST`); `u64` strings must be
   canonical (below).

Domain values are validated when the request is converted to a command:
IDs, labels (1–128 bytes of UTF-8 without control characters), finite
coordinates that round to millimetres within range, and positions inside
the site. The command is checked against the current state before anything
is committed.

A rejected request produces an `error` event and does not change the
session.

## Versions and compatibility

`ProtocolVersion { major, minor }` is defined in `verimap-protocol`
(`PROTOCOL_VERSION`) and is generated into TypeScript, so the UI and the
core are built from the same constant. This build speaks **0.11**. The
`recovering` event documented above is part of that version.

- **While `major` is 0**, any change may be incompatible. The core serves
  only a UI with the identical version.
- **From 1.0**, a core serves a UI with the same major version and an equal
  or lower minor version. Additions that an older UI can ignore bump the
  minor version. Removing or renaming a message or field, changing a field's
  meaning or units, or tightening a bound bumps the major version.
- Requests reject unknown fields. A UI therefore must not send a field its
  negotiated core version does not define.

The build IDs (`ui_build`, `core_build`) come from
`git describe --always --dirty` at build time, or `dev`. They are exchanged
and shown in the details panel for diagnosis. **They are not compared**:
the protocol version alone decides compatibility. The app has no offline
cache yet, so the UI and core always come from the same server build. When
the service worker arrives (M3), the cache will be versioned as one complete
UI/worker/WASM bundle, so a mixed-version bundle is never activated.

## Encoding rules

- Coordinates are integer millimetres within ±10⁸ (see
  [coordinates.md](coordinates.md)). These are exact as JSON numbers in
  JavaScript, because 10⁸ is far below 2⁵³.
- 64-bit values (sequences, revisions, ticks, counts, the seed) are
  `U64String`: a canonical decimal string with no sign, no leading zeros
  (except `"0"`), and at most 20 digits, within `u64`. They are never JSON
  numbers, so JavaScript cannot round them. The UI converts one to a
  `Number` only for a slider, and only when it is a safe integer; scene time
  is formatted with `BigInt`.
- Positions in requests are metres (`PointMDto`, finite `f64`). The core
  rounds them to millimetres, half away from zero, and rejects
  out-of-range values.
- Floating-point values (anchor degrees and metres) are JSON numbers and
  must be finite. Rust rejects non-finite values in domain conversion.
- **String lengths:** the schema's `maxLength` counts Unicode code points,
  but Rust enforces the limit in UTF-8 **bytes**. A string that fits the
  schema can still be rejected. Rust is authoritative.

## Schema generation

`cargo run -p verimap-protocol --bin verimap-schemas -- schemas` writes the
schema from `WorkerBridgeSchema`. Its `x-verimap-protocol-version` field
records the protocol version. `web/scripts/gen-types.mjs` converts it with
`json-schema-to-typescript`. Before conversion, the script removes keywords
that sit beside a `$ref`, so each shared definition becomes one TypeScript
type rather than numbered copies. It also appends the `PROTOCOL_VERSION`
constant.

## Portable demo sessions

The worker passes bulk `import_session` data directly to `Core.import_session`.
The 64 KiB limit still applies to normal JSON requests. The UI admits one file
transfer at a time and checks the 32 MiB file limit before reading. The core
checks it again before parsing. Compression and external assets are unsupported.

A v2 `.verimap` file starts with a single UTF-8 manifest line (`VeriMap/2`)
followed by LF and the exact bytes of the sole asset, `session.jsonl`. The
importer reconstructs the manifest and requires byte equality. This pins every
version, demo seed, asset name, length and SHA-256 digest. The digest detects
corruption. It cannot establish authorship. No path is opened or content
evaluated. v1 files (vehicle-only records) are rejected.

Each JSON line has at most 512 bytes and one fixed-shape record. Clock,
Fix, Remove, Marker and Delete records are committed in order from sequence
1 in epoch 1. Each Clock advances one tick. Following Delivery lines encode
the detector's source sequence, acquisition tick, entity class, raw IEEE 754
metre and sigma bits, and confidence. Fix lines carry the same class with the
track id. The enclosing tick is the delivery time. Remaining source metadata
and ground-plane marker placement are fixed by the demo version. Export
regenerates deliveries from the deterministic simulator. Import checks them
against the pinned source while restoring its pending deliveries. Platform
poses (simulator version 2) are not archived: they never enter the journal,
and import regenerates them from the pinned simulator and applies them through
the live ingest path in both modes, restoring pose counts and the bounded pose
log. Event mode applies recorded track assignments and millimetre fixes without
association. Observation mode runs normalization and association and requires
the resulting journal to match. Both restore operator edits.

The limit is 200,000 events and 4,096 total track and marker records including
tombstones. Markers have one point and at most 128 UTF-8 label bytes. No
variable geometry or file-specified queue sizes are supported. Failures
discard staging and preserve the current session and review cursor.

The live session does not enforce the 4,096-record limit: tracks and markers
keep committing past it, and export then fails. Every scene update reports the
count and the limit, and the Session panel shows them, warning once fewer than
10 % remain and again when export is no longer possible.

Demo files do not hold surface chunks. A chunk is 1,024 cells and does not
fit the 512-byte record bound, so supporting it needs a new record layout and
format version. Export of a journal with a `ChunkReplaced` or `ChunkDeleted`
event fails with `rejected` ("Demo session files cannot hold surface chunk
edits") before any file is produced, and the importer has no chunk record, so a
file cannot introduce one. The UI has no chunk command yet, so a live demo
session never contains such events today.

Demo files also refuse a line or polygon. A path is more than one point;
export returns `rejected` ("Demo session files cannot hold line or polygon
annotations") instead of storing the first vertex as a marker. Operator
commands on this build only place markers. `Annotation::is_marker` is false
when further vertices exist, and export fails closed on that predicate. The
worker still passes `import_session` straight to `Core.import_session`. That
bulk path is not the 64 KiB `parse_request` limit, which applies only to
`Core.handle` JSON.
