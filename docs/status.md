# Implementation status

What exists and has been checked. CLAUDE.md is the specification; this file
is the only place that claims progress. Remaining work is tracked as GitHub
issues in the VeriMap project, under milestones M2–M5. Updated 2026-12-17.

**Product direction (ADR 0002):** phone camera + GPS/motion first; LiDAR
deferred. M2 no longer requires a LiDAR-like source to exit.

## Documentation

The [operator and developer guide](../guide/src/index.md) includes a
simulated session walkthrough. `just docs-check` builds it, checks local
links and assets, and requires rustdoc on public workspace library APIs.
The [code reference](../guide/src/reference.md) links to generated private
and public items. The [roadmap](../guide/src/roadmap.md) summarizes milestones.

## M0 — Foundation (done; CI passing)

| Item | Status | Evidence |
| --- | --- | --- |
| Pinned Nix dev shell (Rust nightly + WASM target, Charon, Aeneas, Lean via elan, Node, pnpm, Playwright browsers) | done | `flake.nix`, `flake.lock`, ADR 0001, `just toolchain-check` |
| Cargo workspace, safe-Rust lints | done | `Cargo.toml`, `clippy.toml`; clippy clean on native and wasm32 |
| Kernel guards (confidence, coordinate range, axis bounds) | done, tested | `crates/verimap-kernel`; boundary + property tests |
| Extract kernel and check Lean theorems | done | `just check-generated`, `just audit`; docs/verification.md rows 1a–1d |
| Domain site frame (anchor, scene bounds) using kernel guards | done, tested | `crates/verimap-domain` |
| Versioned worker protocol, bounded parsing, generated schema + TS types | done, tested | `crates/verimap-protocol`, docs/protocol.md, `just check-generated` |
| WASM worker round trip with protocol negotiation | done, tested | `crates/verimap-wasm`, `web/src/worker/`; Rust session tests, Vitest bridge tests, e2e handshake |
| Synthetic Cesium scene (local ground, bounds box, anchor), 2D/3D switch | done, tested | `web/src/map/`; e2e switch test |
| CI workflow | done, passing | `.github/workflows/verify.yml` runs the same recipes as `just verify`; GitHub Actions passed on `fc7a3a1` (run 40260738548) and `dcf979f` (run 40265412370) |

### What `just verify` checked

On 2026-10-25, on Linux 6.18 under WSL2, the whole suite passed:
toolchain pairs, formatting, lint, tests, generated output, `lake build`
plus the audit of 44 theorems, and e2e. Playwright 1.61.1 ran the Nix
Chromium with SwiftShader WebGL: 7 tests passed and 1 was skipped by design
(the bottom-sheet test runs only at mobile width). The e2e tests check:

- the handshake reaches *Ready* with matching protocol versions, the site
  name and size are shown, and there are no console errors and no requests
  to anything except the local server or `data:`/`blob:` URLs;
- 3D → 2D → 3D through the button and the keyboard shortcut;
- every visible button is at least 44 × 44 CSS px, at desktop size and with
  Pixel 7 emulation;
- the narrow-screen details panel is a bottom sheet that can collapse.

The dev server (`just dev`, with React StrictMode) also loads with no
console errors or warnings.

### Known limitations

- **No real-device matrix yet.** CI covers only Chromium's Pixel 7
  emulation. The physical runs so far are the automated map check on a
  Pixel 4a and the live-video check on a Pixel 7 (both below). The [manual checklist](demo-lan.md#manual-real-device-checklist)
  for Android and iOS map, touch, rotation, safe-area, suspend and offline
  behavior has not been run (#24).
- No service worker, manifest, or offline cache yet (M3). The CSP meta tag
  is added only to production builds.
- Build IDs are exchanged and shown but not compared; the protocol version
  alone decides compatibility (docs/protocol.md).
- Initial bundle (#23): the map adapter and Cesium load as a separate,
  preloaded chunk, so the shell that must run before the first paint is
  285 kB (89 kB gzip) instead of 4.2 MB (1.1 MB gzip). React and Cesium
  have their own chunks, which kept their names across app-only trial
  builds. The build fails if the shell imports Cesium statically; the
  offline manifest lists every chunk, and `offline.spec.ts` passed.
  `just bench-load` measured headless Chromium with SwiftShader on WSL2
  ([results](benchmarks/README.md#bundle-size-and-load-time)): median first
  contentful paint 416 → 100 ms cold, 1,560 → 536 ms at 9 Mbit/s and 150 ms
  latency, and 356 → 84 ms from the offline cache; the first map frame came
  earlier too (882 → 391, 2,197 → 1,577 and 669 → 267 ms). The total
  download is unchanged. A 2026-12-22 remeasure on the same WSL host kept
  the split shell (292.5 kB) and recorded that a same-file offline update
  reused the Cesium chunk. The release WASM core grew from 1.07 MB to
  1.86 MB since 2026-12-17. Not measured: a physical phone (manual
  [procedure](benchmarks/phone.md#load-time-and-bundle-size-manual) only),
  a GPU desktop, and other browsers.
- The Cesium credit area shows Cesium's bundled logo image. It is a local
  asset; no ion request is made.

## M1 — Vertical slice (done; CI passing)

Two vehicles, a person, and an animal go through the whole path: synthetic observation →
normalization and tracking → command → journal → Rust scene state → Cesium.

| Item | Status | Evidence |
| --- | --- | --- |
| Kernel revision rules: single-slot upsert/delete decisions, base-revision precondition, checked sequence step | done, proof checked | `crates/verimap-kernel`, `tests/slots.rs`; docs/verification.md rows 2–5, 7, 8 |
| Clock update validation and tick preservation on rejection | proof checked for the clock tick only | `advance_clock`, `Properties/Clock.lean`, docs/verification.md row 6a |
| Committed events, scene store (validate the whole event, then apply; every object write through the kernel rules), tombstones, scene clock and freshness | done, tested | `crates/verimap-domain` (`store.rs`, `event.rs`, `entity.rs`) |
| Authority: command validation, strictly increasing sequences, bounded journal (200,000 events), operator markers with revision preconditions | done, tested | `authority.rs`; `tests/scene.rs` |
| Full replay and canonical state hash (fixed-order encoding, FNV-1a) | done, tested | `canonical.rs`; property test: random journals replay to the same state |
| Observation envelopes, source deduplication, late-observation handling, baseline tracker | done, tested | `observation.rs`, `tracker.rs` |
| Seeded simulator: integer-only truth path with an occluder; detector with dropout, noise, and delivery delay | done, tested | `crates/verimap-sim`; journal is independent of how ticks are batched |
| Native replay fixture | done | `fixtures/replay/demo-seed-1.json` (state hashes at ticks 100, 300, 600, 1600) |
| Protocol 0.11: scene deltas, edits, review, state hash, gateway following, live walk captures, `u64` as decimal strings | done, tested | docs/protocol.md; protocol and WASM session tests |
| Web: play/pause, step, speed, scrubber, return to live | done, e2e tested | `web/src/session/`, `Timeline.tsx` |
| Web: select a track from a searchable list or by clicking/tapping the map; details with confidence, 1σ uncertainty, freshness, provenance, history | done, e2e tested | `ObjectList.tsx`, `SelectionDetails.tsx`, `CesiumMap.ts` |
| Web: ground-plane lines and polygon outlines; draw, select/append/move/remove vertices by tap or typed coordinates, explicit Confirm/Cancel, delete with tombstone | done, tested | `Annotation::path` (2–256 distinct vertices; polygons need 3+ and a simple ring), `put_path` with base revision; Rust unit, replay and WASM session tests; e2e on desktop and touch in `session.spec.ts` |
| Web: add, rename, move, delete a marker; placement shows a preview and needs Confirm; height is labelled as the ground plane | done, e2e tested | `PlacementBar.tsx`, `App.tsx` |
| Review is read-only and leaves the live session unchanged | done, e2e tested | live state hash is equal before and after a review |
| Native/WASM canonical replay equivalence | done for one checkpoint | e2e: the browser's replay to tick 300 gives the native fixture hash `4a89f97daf393850` (event 826) |

### What `just verify` checked

On 2026-10-25, on Linux 6.18 under WSL2, the whole suite passed:

- toolchain pairs, formatting, and lint (clippy native and wasm32, `tsc`,
  ESLint);
- 89 Rust tests, among them property tests and the fixture comparisons;
- 16 Vitest tests;
- the generated model, schema, and TypeScript types are up to date;
- `lake build` and the audit of 92 theorems, auxiliary lemmas included;
- the e2e suite. 13 Playwright tests passed and 1 was skipped by design
  (the bottom-sheet test runs only at mobile width). They ran on desktop
  Chromium and on Pixel 7 emulation, which uses touch taps for map picking
  and placement.

The M1 e2e tests check:

- playing at 10× reveals `trk:1`;
- selecting it from the list and by a map pick;
- the selection survives a 2D switch;
- a marker is placed (Confirm stays disabled until a point is picked), then
  renamed and moved, a move is cancelled, and the marker is deleted;
- review to tick 300 matches the native hash, edits are disabled, playback
  stops at the end of the journal, and returning to live gives the same
  live hash.

Every test also checks that there were no console errors and no requests
off the local server.

### Known limitations (M1)

- **Baseline tracker only.** The four demo paths meet at (0, -40 m) on
  tick 120. Noise, missed detections and delivery delays still apply.
  Process detections greedily in delivery tick then source sequence order.
  A frame is an acquisition tick. Skip tracks already updated in that frame,
  even when delivery is split across ticks. Among live same-class tracks
  within the coast limit, choose the nearest horizontal fix within
  7.5 m (demo noise allowance) + 1 m per tick of absolute age. Equal distances go to the smallest
  track ID. A newer winning fix makes the detection late. If no candidate
  qualifies, start a new track.
  In the exact two-vehicle crossing test, the first detection at the
  origin gets `trk:1`, the second gets `trk:2`, and the same tie-break
  applies as they separate. With one candidate, a second ambiguous
  detection starts a new track. Reversing delivery order can swap IDs.
  This baseline cannot resolve real-world identity reliably.
- **Review pauses the live session.** The local core runs one session.
  Review seeks from the nearest compatible in-memory checkpoint and
  applies the remaining journal prefix. See [seek measurements](review-seek.md)
  for the retention policy and native reference results (entity load
  only; not rerun with chunk events). Snapshots clone the whole scene,
  including chunks, during ingestion; their memory and pause cost are
  unmeasured, including in the browser.
- **Local persistence (M3, #14).** One demo session per browser origin
  lives in IndexedDB (`verimap` v1, `journal` store). Reload or a new
  worker opens the paused live view. Review position and selection are
  temporary. Each request's committed events, replay input and head
  (sequence, byte count, format and scenario) commit together before the
  worker replies. That holds for every request that commits events,
  whatever its answer, including surface-chunk events (stored as full
  32 × 32 chunks). A stale tab must reload before writing again.
  Recovery regenerates simulator and ingestion state from the inputs and
  checks every event against the stored batch before returning Ready.
  Incompatible versions or divergent replay stop startup without resetting data.
- **History budget.** Stop at 200,000 events or 32 MiB of UTF-8 event and
  request JSON, whichever comes first. IndexedDB keys, metadata and engine
  overhead are extra. Quota can run out earlier. A durable write that fails
  (quota, an aborted transaction, or a stale tab) stops the writer: status
  becomes Failed, and playback, Step, and edits stay disabled until reload.
  Dismissing a notice does not resume the session. Free storage, then reload
  to open the last committed journal. At the history limit use a separate
  browser profile for a new session, or clear this site's data only if willing to
  lose the entire existing session. Browser eviction can also erase it.
  Full recovery is linear in history and has not been measured on a
  phone. The worker reports progress at least once a second, and the UI
  shows it; startup fails only if recovery makes no progress for 15 s.
  Checkpoints accelerate review seeks in memory; they are not stored in
  IndexedDB yet.
- **Portable sessions (M3, #16).** Export the live demo and import it in
  either replay mode from the Session panel. See docs/protocol.md for file
  limits and versioning. A successful import replaces the IndexedDB journal
  in one transaction so reload recovers the imported session. Tests cover
  archive parsing, continued simulation, interrupted import and state
  hashes across a browser reload. The 4,096 track and marker limit applies
  only to files: a live session can exceed it, and the Session panel shows
  the count and warns before export stops working. Simulated depth records regenerate from the pinned pose stream. Operator
  chunk edits cannot be exported yet (typed refusal, no partial file).
  Line and polygon annotations are refused the same way, before any marker
  line is written.
- **Annotation height is assumed.** Markers and every line or polygon
  vertex sit on the ground plane at z = 0. Polygons render as outlines,
  not fills, and a path edit replaces the whole vertex list.
  A tap is picked on the WGS84 ellipsoid (the anchor is at 0 m ellipsoidal
  height), then projected to the scene frame. The z = 0 plane is tangent at
  the anchor, so the two differ by up to about 2 mm at the site corners.
  There is no surface picking yet.
- **Single-level annotation undo.** In live mode, Undo compensates the last
  successful annotation change. It appends a revision-checked put or deletion.
  Undo delete as copy allocates a fresh ID and preserves the original
  tombstone. The copy is a journaled `AnnotationRestored` event naming the
  deletion it compensates, and the store keeps the set of restored deletions
  in its canonical state (event schema 3, canonical encoding v3, protocol
  0.4), so a session rebuilt by replay cannot restore the same deletion
  twice. Sensor and clock events leave the undo target intact. See the
  domain unit and scene tests, the WASM session test, and the browser marker
  test. Removing a track is permanent for that ID, and later
  detections of the object start a new track (tested in
  `crates/verimap-sim/tests/replay.rs`). Surface edits remain planned for M2.
- **Untuned refreshes.** Playback sends one request per tick period and
  slows down instead of queueing when the core lags. The detail panel asks
  for history on every revision of the selected track, about 10 requests/s
  at 10×. The [benchmark](benchmarks/README.md) profiles both.
- **WebGL context loss** is reported, and *Restart map* rebuilds the map
  from the session. Playwright forces loss with `WEBGL_lose_context`,
  checks track and marker picking and surface draw counts after restart,
  and recomputes the session hash. Recovery remains manual so the operator
  controls when to retry after a renderer failure.
- The M0 limitations above still apply: no real devices, no offline cache,
  and no reference laptop or phone measurements.

## Test and proof coverage

### Coverage gates (issue #40)

Measured on 2026-12-13 with `just coverage`, on Linux 6.18 under WSL2 with
the pinned `rustc 1.100.0-nightly (923c95cdf 2026-09-16)` and Vitest 5.0.5
(V8). [coverage.md](coverage.md) explains the rules.

| | Unit tests | Combined (unit + integration) |
| --- | --- | --- |
| Production Rust lines | 1705/1795 (94.99%) | 1789/1795 (99.67%) |
| Production Rust branch outcomes | 187/218 | 216/218 |
| Pure web lines / branches | 80/80, 32/32 | the same (no Playwright coverage) |

- New production lines must be covered by **unit** tests, as must branch
  outcomes on them; existing code needs combined line coverage or a
  reasoned allowlist entry. Pure web modules stay at 100%.
- `scripts/coverage-scope.json` lists filters, unit-tested web modules,
  exclusions, and allowlisted lines with reasons. Unexplained or stale
  entries and omitted files fail. Expanded scope fails the
  `coverage-scope` workflow until a maintainer adds the
  `coverage-scope-approved` label.
- Rust branch coverage works on the pinned nightly with
  `-Z coverage-options=branch` (`if`, `&&`/`||`, `let … else`, `if let`,
  match guards). Plain `match` arms and `?` error paths are not branch
  instrumented; arms are caught as lines, and `?` paths rely on targeted
  refusal tests. Four targeted domain unit tests took the never-taken
  outcomes from 8 to 2 (both on allowlisted bundled-site failure lines).
- The CI job summary reports both languages: unit and combined tables,
  uncovered locations, scope changes, and exceptions.
- Regression fixtures in `fixtures/coverage/` (uncovered line, omitted
  file, expanded exclusion, unexplained and stale entries) run first in
  `just coverage`.
- Fixed: `scripts/coverage.sh` located `llvm-cov` with a filesystem-order
  `find`, which picked another target's `bin` directory. That broke
  `just coverage` on `main` (CI run 46288492738); the script now uses the
  host target's directory.
- **Not yet run in CI.** The new `coverage-scope` workflow and the CI
  summary have run only locally so far.

### Before the gate

Measured on 2026-11-04 before the coverage gate, with
`cargo llvm-cov` / `llvm-cov` on `nightly-2026-09-17` (source-based
instrumentation). That measurement did not enable branch instrumentation,
so the branch column was zero; see above.

| | Lines | Regions |
| --- | --- | --- |
| All instrumented Rust, including test helpers | 92.88% (179 lines missed) | 90.60% |
| `verimap-kernel` | 100% | 100% |

The misses were display text, a few refusal paths, and the schema/WASM
entry points. After the added tests, production Rust (library and bin
sources, not `#[cfg(test)]` modules or `tests/`) is **2461/2467 lines
(99.76%)**. The six remaining lines are the bundled-site failure returns
in the session handshake; they were listed with reasons in
`scripts/coverage-allowlist.txt` (now `rust.allow` in
`scripts/coverage-scope.json`), and `just coverage` fails if any other
production line is uncovered or if an allowlisted line becomes covered.
The pure web modules (`format`, scene `model`, worker `bridge`, freshness
labels) are at **100% line and branch** coverage (V8). React and Cesium
components stay with the Playwright suite.

## Proof inventory and regression gate (issue #41)

| Item | Status | Evidence |
| --- | --- | --- |
| Machine-readable inventory: stable property IDs, production and generated symbols, theorems, assumptions, status, review log | done | `proofs/inventory.toml`; the [verification.md](verification.md) table is rendered from it |
| Theorem snapshot from the compiled proofs (statement, axioms, generated constants) | done | `proofs/VeriMap/Audit.lean` → `proofs/theorems.json`; `just audit` fails if stale |
| Consistency check: every public kernel function covered, symbols match `Code/Funs.lean`, theorems audited and about the generated symbols | done | `just audit` (`scripts/proof_inventory.py check`) |
| Regression gate against the PR base: deleted/downgraded properties, dropped theorems or symbols, changed statements or `Spec/` files, new assumptions/axioms/exemptions need a new review record | done | `just proof-diff`; CI step with the job-summary report |
| Negative fixtures | done | `fixtures/proof-inventory/`, `just proof-gate-test` (34 cases) |
| Accessor theorems (row 1e) | done, proof checked | `Properties/Guards.lean` |
| Row 6b, a refused bounded chunk replacement leaves that chunk's slot unchanged (one chunk, not the whole scene; issue #108) | done, proof checked | `verimap_kernel::chunk_replace`, called by `SceneStore::plan`; `Properties/Chunks.lean`; inventory `store.invalid-update-no-effect` |
| Row 6c, invalid update has no effect on the whole scene | not modeled; follow-up #20 | inventory `store.invalid-event-no-effect` |

Limits: the gate checks that a changed statement was declared and that a
theorem mentions the generated symbol, not that the new statement is as
strong; that is a reviewer step
([Reviewing a proof change](verification.md#reviewing-a-proof-change)).
`Spec/` changes are flagged per file, not per definition. The report is in
the CI job summary, not a PR comment.

## M2 — Actual map changes (in progress)

| Item | Status | Evidence |
| --- | --- | --- |
| Geometry: named frames, versioned `T_parent_from_child`, unit-quaternion tolerance | done, tested | `crates/verimap-geometry`; docs/coordinates.md. Outside the proof boundary (f64). Round trip and an independent +90° yaw fixture |
| Surface chunks: replacement, deletion, canonical encoding v2, protocol 0.3 (0.4 adds session files) | done, tested | Issue #1. `just chunk-replay` compares native and WASM hashes after creation, replacement and deletion. See [coordinates](coordinates.md) and proof rows 9a through 9c |
| Pose source: known platform path with noise, gaps and delivery delay (simulator version 2); pose adapter and detector share a lifecycle interface and observation normalizer; the session retains the latest 128 accepted poses in delivery order | done, tested | Issue #3. Poses leave the scene journal and replay hashes unchanged. Known motion is assumed; no SLAM |
| Simulated camera (#5): image-space detections for every visible truth object, optional depth, unresolved history (simulator version 3, scene version 3) | done, tested | `crates/verimap-sim/src/camera.rs`, replay fixture and WASM inspector tests |

The fixed camera looks down from 75 m. Its 1024 by 1024 pinhole image uses
a 320 px focal length and centred principal point. Each visible object in
`Truth::positions` gets its own camera-local track, a 16 by 8 px box, and
optional axial depth. The resolver also accepts a known horizontal surface.
The entity detector has no fallback surface, so depth dropouts stay unresolved. Only
resolved reports enter the scene normalizer and tracker. The ingest
counters count every delivered report: `received` is the sum of accepted,
duplicate, late, rejected, `unresolved` (image-only reports with no 3D
fix), and `poses`.

The v4 checkpoint hashes include authoritative camera surface events.
Transient preview samples are excluded.

The session retains image-only reports separately from the event journal.
The journal bound stops the session, which stops that log growing. A
matching camera, session and local track number link a report to the last
committed live association of the same class. A report delivered before
that association, or one whose class no longer matches, stays unassigned.
Review filters by delivery tick. Raw image history requires the running
session or seeded simulation replay.

Simulator v4 (#65) samples an 11 × 11 m synthetic depth product every ten
ticks from the freshest accepted pose (maximum age five ticks). The demo
models flat ground and 0.75 m raised strips, independent of hidden meshes.
Only unknown cells gain measurements. Deleted chunks stay deleted. At most
four full replacements carry camera-depth provenance per capture. Replay
regenerates them before processing that tick's deliveries. The simulator
version change invalidates old demo manifests. Existing scene snapshots and
deltas carry the resulting chunks.

The optional point preview (#7, bridge 0.7) shows the newest live capture
as one Cesium collection. Each uniform product tile supplies four samples.
Dense mode caps points at 484 on desktop and 160 on narrow or coarse-pointer
devices. Sparse mode caps both at 64. The preview starts off and clears
during review. These are conservative demo limits, not throughput claims.

Cesium draws authoritative 32 × 32 surface chunks as local meshes in both
views (#6). The browser test follows camera updates across mode changes
and a map restart.

The live **Correct surface** tool (#8, protocol 0.5) places an operator-entered
height over a 2 × 2 m patch. Select the correction to revise or delete it.
Corrections are journaled and recoverable locally. The marker-only demo file
format rejects histories with corrections, as it does for other polygons.

Phone-path tracking: #63. Simulated LiDAR
(#4) is **deferred** (P3 / backlog) per ADR 0002—not required for M2.

## Resilience and recorded replay

- **Interrupted offline update (#93): cause still unknown.** CI failed
  three times when `offline.spec.ts` still saw the partial bundle cache
  after an interrupted update. The failures predate #95, which polls for
  up to 10 s, and the test has not failed since. Locally, 90 runs under
  CPU load were clean (WSL2, Nix Chromium). A probe found that this
  Chromium build does not recreate a deleted cache when a write lands
  late, so the late-write explanation given in #94 is not confirmed. The
  check added in #98, meant to cut the download only after a partial
  cache exists, passed at once because `page.waitForFunction` does not
  await an async predicate. It now uses `expect.poll`. The test attaches
  a DevTools-protocol log of worker states, cache-list changes and the
  browser's own cache names, so a future CI failure records which step
  went wrong ([offline](offline.md#tests)).

- In the desktop Session panel, **Open phone capture** accepts a local
  [phone-v1 file](phone-replay.md) up to 4 MiB (#76). The read-only scene
  starts at the end. Play restarts from the beginning. The cyan dot
  marks the last camera centre, without orientation or interpolation.
  Empty tick gaps are skipped. The demo journal stays in IndexedDB and
  the capture is discarded on close or reload. The synthetic fixture
  expects three observed cells and hash `ce8301a71f179380`; `capture.spec.ts`
  checks it in Chromium (desktop and Pixel 7 emulation), Firefox and WebKit,
  and `test-wasm` checks it in the browser WASM build. No private Pixel 7
  walk or surveyed/GPS alignment has been verified.
- **One site with shared navigation.** The map app, live viewer, phone camera,
  WebXR depth scan and docs share one navigation bar, and the live LAN server
  (`just demo-lan <ip> live`) serves all of them from one origin, rendering the
  repository docs at `/docs/` ([demo LAN](demo-lan.md)). Verified with
  `web/scripts/test-site-unit.mjs` (renderer escaping, link safety, path
  refusals; part of `pnpm test`) and `web/scripts/test-site.mjs`, which walks
  live viewer → docs → a doc → phone camera → built map app in headless
  Chromium through a loopback server and checks the docs CSP and refusals.
  Not checked on a phone yet.

- Independent camera and pose [fault controls](protocol.md) exercise bounded
  ingestion. The details panel reports peaks, pressure, drops and track age.
- `just demo-lan [ip] [app|live]` ([setup](demo-lan.md), #24) binds HTTPS
  to one explicit private IPv4 address: an argument, `VERIMAP_LAN_IP`, or
  the sole detected private address (printed). It refuses wildcard, public
  and uncovered addresses and an in-repository certificate directory, and
  prints the phone URL and certificate-trust steps. `just demo-lan-cert`
  makes a mkcert or self-signed certificate in `~/.config/verimap`.
  `live` mode starts the pairing server (`scripts/live-server.mjs`). Checked
  on loopback by `scripts/test-demo-lan.sh` (not in `just verify`; needs
  OpenSSL and curl). Not yet run against a phone. The real-device
  checklist is written but has not been run.
- [LAN preview](demo-lan.md) serves the built app over HTTPS. The experimental
  `/pixel.html` page targets WebXR pose and depth capture on a Pixel 7 (#24,
  #31). Physical-device validation is pending. The recording uses a local
  origin at the demo site and makes no GPS alignment claim.
- `/camera.html` records camera-only video without WebXR. Paired live video
  (#77, first step): `node scripts/live-server.mjs <LAN-IP> 4173 <cert-dir>`
  serves `/live.html` (desktop) and `/camera.html` (phone), relays WebRTC
  offers with a one-time six-digit code, and the video flows directly between
  devices. Verified by `web/scripts/test-live.mjs` (two Chromium pages) and
  manually from a Pixel 7 on GrapheneOS to a Windows desktop after allowing
  local WebRTC in Vanadium ([troubleshooting](demo-lan.md)).
- QR pairing (#80): `live.html` shows a QR code by default for
  `<origin>/camera.html#code=<code>` (fragment, not query), with the link
  and typed code visible below it. `camera.html` validates the
  fragment, pre-fills the code, clears it from the address bar and waits for
  a tap on Start streaming. While no phone has joined, the QR code updates
  automatically at expiry.
  The encoder is first-party (`web/public/live-qr.mjs`: byte mode, level M,
  versions 1–10, penalty-based mask choice). `web/scripts/test-live-qr-unit.mjs`
  checks it module-for-module against libqrencode 4.1.1 fixtures (versions
  1, 4, 6, 8, 10) and round-trips through an independent test decoder
  (`web/scripts/qr-decode.mjs`: format/version BCH, Reed–Solomon syndromes,
  byte-mode parsing). `web/scripts/test-live-qr.mjs` decodes the rendered QR
  code in headless Chromium, opens the phone page at that URL, taps Start
  streaming and receives video over loopback; it also covers an invalid
  fragment, cancellation and Pair again.
  **Not yet tried with a real phone camera scanning a monitor.**
- [Automated phone check](phone-check.md) (#137): `just phone-check` drives
  the built map app in the browser of a phone connected by USB. On 2026-12-22
  (commit `3633ff2` plus the check itself, Windows 11 host) all 12 checks
  passed on a **physical Pixel 4a**: GrapheneOS 2025012701 (Android 13),
  Vanadium 132, Adreno 618. Load to Ready took 1.3 s, page frames ran at
  54/s while panning, and the median tap took 22 ms. The state hash at tick
  300 matched native Rust, the state survived a 10 s screen lock, and the app
  restarted offline. **WebAssembly is off in that Vanadium until JavaScript
  JIT is allowed for the site**; the app now says so. Not checked: iOS,
  a Pixel 7, or newer Vanadium versions.
- [Automated camera check](phone-check.md#camera-page) (#137):
  `just phone-camera-check` runs the guided phone test without a person, with
  the phone's real camera, sensors and screen lock and a headless Edge on the
  computer. On 2026-12-23 (branch `test/phone-camera-137`) all 9 checks
  passed three times in a row on the same Pixel 4a: live over Wi-Fi in about
  2.5 s, 360×640 at 29–30 frames/s, no sensor message rejected or lost, and
  video resumed after a 10 s screen lock. The phone lay flat, so **the
  picture was black**, there was no GPS fix, and the walk, GPS and
  sensor-count steps were skipped. The page came over USB, so loading it
  over Wi-Fi is not covered.
- [Guided phone test](phone-test.md) (#24, #31): `live.html?test=1` pairs a
  phone that then shows nine steps, decides most of them itself and uploads
  raw video, frame times, sensor messages and a report to the gitignored
  `.cache/phone-tests/`. The summary compares a measured walk with the
  experimental desktop odometry. Tested by `test-phone-test-unit.mjs` (step
  rules, uploads, storage limits, summary) and `test-phone-test.mjs`
  (headless Chromium, synthetic camera, sensors and lock). On a real phone it runs by
  itself (above), and one person completed it indoors (below).
  `just phone-test` (#134) starts it from Windows with a pinned Node 24.18.1
  and a certificate per Wi-Fi address. Checked on Windows 11 up to serving
  the page on the Wi-Fi address, and a Pixel 4a loading the camera page over
  Wi-Fi. A person then ran the whole
  test over Wi-Fi: 8 steps passed, GPS skipped, the call resumed after a
  15.4 s lock. Live positions stopped after 115 s for an unknown reason. A
  second, shortened run failed the lock step.
- [Replaying saved walks](replay-walks.md) (#135): `just replay-walks` decodes
  the saved video frame by frame and runs the live odometry controller,
  estimator and Rust session on a simulated clock, then compares distance,
  drift, losses and mapped cells with a stored baseline. A rendered 3 m walk
  recorded with `MediaRecorder` gave 2.94 m and 88 cells, identically in
  three runs with depth on WebGPU; too few corners (`--vo maxCorners=8`) is
  reported as worse. Two real guided tests (Android, Chrome 159, commit
  7823fcd, 2026-12-23) replay with the same counts each time, and their first
  videos match the phone clock within 0.5 ms for 95 % of frames. **Odometry
  gave no distance for the real 5 m walk**, live or replayed: tracking was
  lost 5 times on the way, 4 of them just over the 4° orientation limit.
- Live phone sensors ([contract v1](live-sensors.md)): `camera.html` also
  sends motion (≤ 60 Hz), orientation as `T_enu_from_device` quaternions
  (≤ 30 Hz) and GPS on a `verimap-sensors` data channel, dropping motion
  first under back-pressure; `live.html` validates each message and shows a
  text panel with rates, ages, stale state, rejects and sequence gaps.
  Tested in Chromium only: `web/scripts/test-live-sensors-unit.mjs`
  (quaternion angles, sender throttle/drop/size, validator, sequencing) and
  `web/scripts/test-live-sensors.mjs` (two headless pages over a real data
  channel with synthetic DOM sensor events and emulated geolocation, plus
  malformed messages and forced drops). The sensor panel reports phone-source
  health as healthy, degraded or missing from receipt age and rejects; GPS
  remains optional indoors. Sample times stay on the phone clock.
  **Not yet tried on a real phone**:
  sensor permissions (including GrapheneOS's Sensors permission), event
  timestamps, rates and the reported altitude datum are unverified.
- [Phone pause and resume](live-sensors.md#hiding-and-resuming-a-paired-phone)
  (#107) keeps a paired stream open across visibility changes, reports the
  phone-clock gap and requires fresh inputs for depth after resume.
  The banner and gap follow the Rust map session (#115). Switching frames
  preserves the accepted boundary and GPS timestamps without placing an
  old fix. The sender compares provider timestamps across watches.
  Rust tests cover stale GPS (late `t_us` and cached pre-pause fix times),
  samples stamped at the resume instant, short gaps and queued depth. The Chromium
  test `web/scripts/test-live-pause.mjs` uses synthetic visibility events,
  a fake camera and synthetic depth through the map worker. It checks a
  refused resume, a simulated inbox error and a cached fix after switching
  to GPS. `web/scripts/test-live-pause-regress.mjs` checks that a same-turn
  pause and GPS switch waits for the previous walk write, and that an
  escaped visibility kind still stops the map when the inbox is full.
  Run them by hand against a loopback live server.
  Physical screen lock, OS suspension and connection survival remain
  unverified.
- [Clock alignment](live-frames.md#frame-clocks) estimates phone time for
  desktop frames via WebRTC probes. Chromium loopback confirms offset
  transfer and mapped receipt times. Capture time can be absent, and
  its accuracy remains unverified. These samples do not yet update the map.
- Phone rotation: `camera.html` lays out for landscape and sends a `screen`
  message (W3C screen angle 0/90/180/270) at start and on each change; the
  desktop panel shows it, and the Rust ingest uses it in camera transform
  version 2 (`R_device_from_camera = Rz(−θ)·Rx(π)`, unit-tested axes for all
  four angles, fixtures regenerated). Not verified on a real phone that the
  browser rotates WebRTC frames exactly with that angle.
- [Live sensor ingest](live-ingest.md) (contract v1):
  `verimap-protocol::live` parses and bounds `verimap-sensors` data-channel
  messages (typed rejects); `verimap-sim::live::LiveSession` sequences them
  per source, anchors at a configured point or the first fix with ≤ 20 m
  accuracy ([ADR 0003](adr/0003-live-anchor-and-camera-frame.md)), converts
  GPS to ENU (`verimap-geometry::EnuFrame`, fixture-tested) and passes poses
  through the shared normalizer; orientation is paired through a versioned
  device→camera transform; motion is validated, counted and retained only.
  The WASM `LiveIngest` binding matches native fixture outcomes (`just live-replay`,
  `just test-wasm`). A dedicated worker on `live.html` uses it to render a
  north-up Cesium trail, horizontal uncertainty and camera bearing. Verified
  with synthetic GPS over WebRTC (`web/scripts/test-live-map.mjs`). A physical
  walk and reconstructed surfaces are still pending.
- Live depth → map ([live-depth-map.md](live-depth-map.md), ADR 0004 C1):
  **Map with depth** on `live.html` sends pooled relative depth frames with
  phone-clock time and grid intrinsics to `LiveIngest.pushDepth`. The Rust
  core fits scale and shift against a level floor at the declared camera
  height (default 1.4 m) with a deterministic trimmed fit, back-projects
  from the newest pose, and commits changed 1 m chunks (`phone-live-depth`)
  that the map draws as teal (floor) and orange (occupied) cells. Tested with
  ray-cast synthetic rooms in Rust and through the real worker and Cesium in
  headless Chromium (`web/scripts/test-live-depth-map.mjs`). Not verified on
  real phone video; the default field of view is a labelled guess, receive
  latency is assumed, and walking is not tracked.
- Live depth free space (#101, [live-depth-map.md](live-depth-map.md#pipeline)):
  each accepted depth ray (at most 1024 per frame, strided) is marched in
  integer millimetres across the 1 m grid up to the cell before its
  endpoint. A cell gets a free vote when the ray passes below its fused top,
  or within 0.25 m of the floor for other cells; at most 16 votes per cell
  and frame count, none where the same frame sees an elevated point, and
  they fold in as non-elevated points. A moved obstacle therefore fades to
  observed empty over a few frames, and unknown cells skimmed near the floor
  become observed empty. Unit-tested with integer march cases (chunk
  boundaries, negative coordinates, corners), the ray budget, a never-hit
  traversed cell and a moved wall in a ray-cast room. Votes are 2D and trust
  monocular depth along the whole ray; not checked on real phone video.
- [Bounded live ingestion](live-ingest.md#bounded-inbox) (#19, live phone
  path): the map worker offers every sensor message to a 1024-message Rust
  inbox in `LiveSession` and drains one 256-message batch per task. When
  full, the inbox sheds motion first, then invalid messages, then
  superseded orientations, and otherwise refuses the newest message; it
  never removes a queued hello, GPS or screen message. Each case has a
  counter, and `offered` = `queued` + `drained` + losses (unit and property
  tests). The viewer forwards without waiting for answers, bounds messages
  in transit to a stalled worker at 4096 and counts what it drops. An ingest
  line under the map shows queue/peak, every non-zero loss count,
  phone-clock backlog, messages in transit and map freshness. Draw requests
  that arrive while drawing coalesce instead of being skipped. Verified:
  `cargo test`, `just test-wasm` (inbox path equals `push` on the fixtures)
  and `test-live-map.mjs` in headless Chromium on WSL2, which stalls the
  worker, floods 5000 messages and checks 905 visible viewer drops, 3072
  motion shed and all 41 fixes drawn. Depth frames use a keep-only-latest
  [depth slot](live-ingest.md#depth-slot) in the same `LiveSession`: a newer
  frame supersedes a waiting one (`depth_superseded`), and a frame is
  processed only when no sensor message is queued, so depth never delays a
  sensor batch. While the worker is stalled the viewer holds only the newest
  frame and counts the ones it replaces; both counts appear on the ingest
  line. Verified by a Rust unit test (latest frame fitted exactly as
  `push_depth` after the queued sensor batch) and a burst in
  `test-live-depth-map.mjs`. A 2026-12-22 10-minute loopback soak on WSL2
  ([results](benchmarks/live-ingestion.md#ten-minute-run-2026-12-22)) kept
  the inbox within 1,024 messages and the page heap within the 10% growth
  heuristic. **Not verified:** a physical Pixel 7 run and depth-slot
  behaviour on real phone video. The desktop frame tap still drops frames
  while the depth model is busy and counts them. The simulated-session path
  keeps its #74 admission bounds.
- [Live walk export](live-ingest.md#walk-export) (#103): **Download walk for
  the Map app** on `live.html` saves the live session as a manifest-checked
  file written in Rust from the committed journal (strict event encoding) plus
  the newest 4,096 admitted poses, with a location and room-layout warning and
  no video. **Open live walk** in the Map app rebuilds it through the shared
  reducer as a read-only, in-memory capture. Import accepts only clock and
  live depth events within the scene limits and preserves same-tick poses
  in admission order. Verified by Rust unit tests (round trip, every refusal,
  bounds) and `web/scripts/test-live-walk-export.mjs` in headless Chromium on
  WSL2: a synthetic room scan exported 2 chunks and the Map app showed 2
  chunks and the same state hash. Limits: the walk is drawn at the Map app's
  site anchor, not its GPS anchor; it is not saved in IndexedDB; a long
  depth walk can exceed the 32 MiB file budget (each chunk event is about
  50 KB) and is then refused; not tried with a real phone walk.
- Indoor live mapping without GPS (local frame, ADR 0003 amendment):
  `LiveIngest.local()` creates the scene at once with a nominal
  placeholder anchor, places one assumed pose at the start point, and
  records a good GPS fix only as an optional georeference. It is the
  default on `live.html` (Map frame selector; Outdoor keeps first-fix GPS).
  Rust tests cover the origin pose, georeference rules and a full journal;
  `test-live-map.mjs` covers the indoor default, the reference and a
  mid-stream switch to GPS. Positions are assumed, not measured, unless a
  relative pose producer reports (next item).
- External relative pose (VIO) samples (#100): live contract v1 kind
  `relative_pose` (namespaced producer, own sequence, `phone-perf` capture
  time, local-frame position, quaternion, σ, `tracking`/`limited`/`lost`,
  reset) with typed refusals; in local mode `LiveSession` places them
  through the shared normalizer as `relative_pose` poses, segment by
  segment, and shows tracking loss as its own state; depth frames during a
  loss are refused. The desktop page can inject them
  (`injectRelativePose`). Rust tests and `test-live-map.mjs` (a synthetic
  walk moving the indoor trail) cover it. Limits: the only estimator is the
  experimental desktop spike (next item), untested on real video; the producer's yaw
  is assumed to match the scene axes; a reset assumes no motion since the
  last pose; the quaternion is reported but depth still uses the phone
  orientation; outdoors they are not placed; not tested with any real VIO
  output or device.
- [Desktop visual odometry spike](live-vo.md) (#106, experimental, off by
  default): a checkbox in the map panel runs sparse floor-feature tracking
  (Shi–Tomasi corners, pyramidal Lucas–Kanade, floor-plane depth from the
  phone orientation and declared camera height, RANSAC translation with a
  small orientation correction) in a worker on the frame tap and injects
  `relative_pose` samples stamped with the frame's phone capture time;
  Rust validates and places them. It reports `lost` instead of inventing
  motion, and caps CPU (5 frames/s, one frame in flight, drops rather than
  queues). Verified only on synthetic rendered frames: a 5.04 m walk stays
  within the documented bound (final error ≤ 5 % of path, every pose
  ≤ 0.25 m; measured 0.4 %) in `test-live-vo-unit.mjs`, and
  `test-live-vo.mjs` (headless Chromium, real workers and WASM core) shows
  the trail moving only while it is on. Tracking continues through a pause in
  orientation messages while the gyro shows no turn: a real 10 s hold-still
  replays with 1 cm of drift (#135). A refused or inbox-dropped loss is
  retried with its original timestamp; a phone pause queues resume before
  the closing loss, stamped after resume so delayed depth is not placed.
  An in-flight pose from before the pause is dropped, and the VO line
  shows `lost` after that close. A worker crash during that pause still
  delivers the held loss on resume. If the inbox or Rust refuses a pose,
  the estimator is told, the VO line shows `lost`, and the next pose
  starts a new segment. A map mode change stops that
  estimator on the old session and does not replay its poses onto the
  replacement map. ~50–75 ms per frame on WSL2. Not
  SLAM: no loop closure, drift grows, scale depends on a flat textured
  floor and the declared height. **Untested on a real phone or real video.**
- [Live walk recording and replay](live-recording.md) (part of #30, #31):
  A separate [map input capture](live-recording.md#verify-a-depth-map-offline)
  preserves the order of sensor batches, depth frames and inbox drains.
  A synthetic room scan reproduced 22 cells with matching scene hashes
  after every drain. Physical capture validation is still pending.
  `live.html` can record the raw sensor channel and desktop-produced
  `relative_pose` messages (off by default; in memory, stops visibly at
  48 MiB or 200,000 messages) and download it as a versioned `.jsonl`,
  and can replay such a file into a fresh map session without a phone at
  1–8× pace, paced so the map's 256-message buffer never overflows.
  Resending already accepted samples after a reconnect is counted as
  duplicates and does not move the map again. `verimap_protocol::recording` parses the
  format with bounded reads and typed errors; the
  `verimap-sim` `live_recording` example replays it natively through
  `LiveSession` twice and prints a JSON summary with a determinism check.
  Tested with a synthetic fixture (Rust unit tests, `just live-recording`,
  `web/scripts/test-live-replay.mjs` in headless Chromium). An
  [ADVIO adapter](advio-adapter.md) (#30) converts one public outdoor
  iPhone walk's GPS, orientation and motion into the same format; set 20
  replayed deterministically to 298 GPS poses and state hash
  `592c8e76ec154302`, with no video and no reconstructed surface. The
  converted file stays off GitHub. Not yet done with our own phone walk,
  so #30's Pixel 7 capture record (hardware, browser, duration, depth
  quality, scene hash) is still a manual step; no video recording.
  Recordings contain location: keep them off GitHub.
- [Saved live walk](live-ingest.md#saved-walk) (#102): `live.html` saves
  the latest live map in IndexedDB (`verimap-live`) as drain steps plus the
  committed events Rust produced (`LiveIngest.journalSince`), one checked
  transaction per batch, up to 32 MiB. After a reload the walk is offered
  read-only and re-executed with a check of every drain's scene hash and
  every batch's events; a new map stays unsaved in memory until the earlier
  walk is kept or discarded. Storage errors and a full quota are shown as
  `NOT SAVED` and stop saving; the save line names only completed writes.
  `web/scripts/test-live-persist.mjs` passed in headless Chromium (reload to
  the same scene hash, a one-byte quota, another tab discarding mid-walk,
  a same-tab discard, a relative-pose walk restore). The status line re-reads
  IndexedDB after a discard in this tab or another, so it does not keep
  saying a walk is saved after it is gone (#117). Limits: no checkpoints (restore
  re-executes the whole walk), a restored walk cannot be continued with new
  phone data, steps drained after the last write are lost on reload, and it
  is untested with a real phone walk and outside Chromium.
- Desktop [frame tap](live-frames.md) (spike, [ADR 0004](adr/0004-live-video-depth.md)):
  `/live.html` samples decoded frames at a capped rate and size, attaches
  timestamps from the desktop's frame callbacks, drops frames while the
  processor is busy, and shows stats in a toggled overlay. The default
  processor is frame-difference motion. An opt-in experimental processor
  runs Depth Anything V2 Small with ONNX Runtime Web. The model and runtime
  come from `scripts/fetch-live-depth.sh`, pinned and SHA-256 checked into
  the gitignored `.cache/`. It outputs relative inverse depth only: no
  metric scale, 3D points or map updates. `web/scripts/test-live-frames.mjs`
  passed in headless Chromium on WSL2 with a fake camera over loopback
  WebRTC. The depth worker's five-frame benchmark measured 734 ms median
  inference at 266 × 196 with WASM (1.2 processed fps, 15 busy drops).
  The viewer accepts a measured field of view for the camera. Not verified:
  WebGPU speed, real phone video,
  depth quality, scale recovery, and any reconstruction quality.
- [Phone replay](phone-replay.md) accepts derived poses and depth samples.
  Real walk validation (#30) and desktop map import (#76) remain open.
- `just bench` runs the §11 reference load (1,000 renderer entities, 50
  entity updates/s, 5 dirty chunks/s) in headless Chromium for ten minutes
  and writes JSON with FPS, p50/p95/max accepted-to-rendered latency, queue
  peaks, page heap (CDP) and WASM capacity samples, and target verdicts.
  `just bench-smoke` runs it for 15 s. The 2026-12-22 run on WSL2 with
  SwiftShader ([results](benchmarks/README.md)) met the load and showed no
  heap growth, but reached 0.88 FPS and 4,873 ms p95, far from the 30 FPS
  and 200 ms targets. It cannot qualify GPU hardware. Not run: a reference
  laptop with a GPU, and any physical phone.
  The [phone procedure](benchmarks/phone.md) attaches the same script to a
  phone browser over adb and CDP; it has not been tried on a device (#22).
- [Native gateway](gateway.md) serves a single demo scene with a SQLite
  journal, authenticated commands, HTTP snapshots and ordered WebSocket
  events. Recovery uses a durable checkpoint every 256 events, then
  replays the remaining journal; a crash after commit still recovers
  every acknowledged event. Sensor input and asset storage remain planned.
- Replica sync (#28): `verimap_domain::Replica` and
  `verimap_protocol::replica::ReplicaClient` bootstrap from
  `GET /v1/checkpoint`, detect gaps and fetch missing events, ignore equal
  repeats and resnapshot on conflicts, take a newer checkpoint when slow,
  and reconnect with backoff from the last applied sequence
  ([gateway.md](gateway.md#replicas)). Unit tests cover each rule. Gateway
  tests run the replica against a real server over HTTP and WebSocket for
  bootstrap at N, a lost frame, a repeat and a forged conflict, a slow
  subscriber, and a dropped stream with and without a backlog the gateway
  will stream.
- Connected mode in the browser (#28, #29): the core worker runs the same
  replica in WASM. TypeScript only performs its fetch/WebSocket actions on
  the page's origin and reports a monotonic time. A stream that never opens
  is probed over HTTP, because browsers hide the upgrade refusal
  ([protocol.md](protocol.md#following-a-gateway-010)). The Shared scene
  panel and the timeline badge show the link state, applied/known sequence,
  events behind, gaps, resyncs, time since the gateway last sent anything,
  and counters. They are green only when the Rust status is `current` for
  the same site. Edits are validated in Rust, posted with the session
  token and listed as pending (sending, accepted, refused or unconfirmed)
  until the replica applies them. They are never applied locally. Without
  a token, or while the gateway is unreachable, editing is off and the
  cached scene stays inspectable. "Start independent local session" is the
  only way back to a local writer. WASM unit tests drive a fake gateway
  through bootstrap, gaps, an equal repeat, slow-client resync,
  refusals, disconnect/reconnect, a wrong-site checkpoint and every edit
  mapping (conflicting duplicates are covered by the replica and gateway
  tests above, not again in WASM). `e2e/gateway.spec.ts` starts a real
  gateway behind the Vite proxy. A desktop page and a Pixel 7-emulated
  context (Playwright device profile, touch) in the same engine follow
  one scene: a held
  command stays pending, then both show the marker. When the gateway stops,
  both show Disconnected, the desktop cannot edit, and the phone can still
  select the cached marker. After a restart both are current again, a stale
  token is refused, the desktop reconnects with the new token, and the phone
  leaves for a local session. An edit with no answer when the gateway stops
  shows as Unconfirmed and is never applied locally or resent after the
  restart (#29). **No physical phone was used.** It runs in
  desktop-chromium (Chromium phone) and desktop-webkit (WebKit phone); the
  WebKit project has its own preview server and gateway port, so the two
  engines can run in parallel (#105). On 2026-12-19 each passed three
  repeats (`--repeat-each=3 --workers=1`, under `verimap-xvfb`).
  mobile-chromium skips it: the desktop-chromium run already opens the
  emulated Pixel 7 in Chromium. desktop-firefox skips it because of the
  pinned Playwright 1.61.1 Firefox driver, not a known app fault: the core
  worker opens the gateway stream, the driver drops that worker's WebSocket
  handshake request (it has no page frame), and its
  `FFPage._onWebSocketOpened` then asserts, so the run ends with
  `Error: Assertion error` and a closed browser connection. Whether
  connected mode works in Firefox is therefore untested. Remove the skip
  when the pinned Playwright handles worker WebSockets.
  TLS for a LAN phone goes through the live server's gateway proxy (next
  item).
- Gateway over LAN HTTPS (#104): `scripts/live-server.mjs --gateway
  http://127.0.0.1:PORT` (`VERIMAP_GATEWAY_URL=… just demo-lan <ip> live`)
  proxies the gateway's documented `/v1` routes and stream on the page's
  own origin ([demo-lan.md](demo-lan.md#connected-mode-on-a-phone-gateway-proxy)).
  It forwards only to that loopback target and only to exact paths. It uses
  allow-listed headers, a 64 KiB command body, 4 KiB browser and 16 MiB
  gateway WebSocket frames, and at most 32 streams. The gateway's Origin and
  token checks still apply. `web/scripts/test-gateway-proxy-unit.mjs` covers
  the route, origin, header and frame rules. A second test in
  `e2e/gateway.spec.ts` serves the built app through the live server over TLS
  on loopback with a throwaway self-signed certificate. It is skipped without
  OpenSSL. A Pixel 7-emulated Chromium context connects with the token, adds a
  marker by touch, sees Disconnected while the gateway is stopped, and
  reconnects after a restart. **No physical phone and no real LAN address were
  used.** Wi-Fi, certificate trust on a device, suspension and mobile
  browsers other than emulated Chromium are untested.

### Debug truth (#9)

The optional debug worker renders the bundled scenario at the displayed tick, including occluded positions. It has no session or journal. The overlay starts off and is never exported.

### Layers and live sources (#12)

The details panel filters map objects and list rows together and preserves visibility through mode switches. Live pose and camera health remain live during review. The surface toggle hides and restores the Cesium chunk collection without changing the scene.
