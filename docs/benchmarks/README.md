# Renderer and playback benchmark

Run `just bench` in the development shell. The recipe builds release WASM and
a dedicated Vite production bundle (`just bench-build`), opens a fresh
headless Chromium profile on loopback and writes
`<date>-<device>-reference.json` here. Set `BENCH_DEVICE` to a hardware
description. `just bench-smoke` runs the same workload for 15 seconds and
writes `<date>-<device>-short.json` to `target/bench/` instead, for CI and
quick checks. `BENCH_SECONDS`, `BENCH_OUT` and `BENCH_PORT` override the
duration (default 600 s after setup), output directory and loopback port
(default 4190). `BENCH_CDP_URL` attaches to a running Chromium instead of
launching one; the [phone procedure](phone.md) uses it.

Keep the browser version, graphics backend and build ID with the result
(the JSON records them). Software rendering under WSL is useful for
regression testing but cannot qualify a laptop or physical phone.

## Results

| Date | Device | Browser / GPU | Mode | FPS | p95 latency | Heap | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 2026-12-22 | WSL2, i7-9700K | Chromium 149 headless, SwiftShader | reference, 603 s | 0.88 | 4,873 ms | 50.4–56.3 MB, not growing | [JSON](2026-12-22-wsl2-i7-9700k-reference.json); current `main` at `8e24711` |
| 2026-12-17 | WSL2, i7-9700K | Chromium 149 headless, SwiftShader | reference, 610 s | 0.97 | 5,890 ms | 41.9–57.0 MB, not growing | [JSON](2026-12-17-wsl2-i7-9700k-reference.json); shared, loaded host |
| 2026-12-15 | WSL2, i7-9700K | Chromium 149 headless, SwiftShader | 603 s | 1.39 | 3,525 ms | 58–83 MB | [JSON](2026-12-15-wsl2.json); builds ran concurrently |
| — | Physical phone | — | — | — | — | — | **Not run.** See [phone.md](phone.md) |
| — | Reference laptop with a GPU | — | — | — | — | — | **Not run** |

Targets for the old Map app: at least 30 FPS during interaction, p95
accepted-event-to-visible latency below 200 ms, bounded queues, no steadily
increasing retained memory over ten minutes. No recorded run meets the FPS
or latency target.

### Desktop observation, 2026-12-22

[Raw results](2026-12-22-wsl2-i7-9700k-reference.json): 603 seconds on
WSL2 (Linux 6.18) with headless Chromium 149.0.7827.55 and SwiftShader
(Vulkan, Subzero) WebGL, 1280 × 800 at device pixel ratio 1, mouse drag.
Build `8e247112b565` (`main` at `8e24711`). This is still software
rendering on WSL and cannot qualify a laptop GPU or a phone.

- **Reference load met:** 1,000 retained renderer entities, 49.99 entity
  updates/s and 5.00 dirty chunks/s.
- **FPS: 0.88** (target 30) during the drag.
- **Latency: p50 3,155 ms, p95 4,873 ms, max 5,752 ms** (target p95 < 200
  ms). 239 of 274 accepted batches reached a distinct rendered frame.
- **Queues:** input peak 7/16, normalized 4/4, 72 backpressure events, no
  drops.
- **Memory:** page JS heap after forced collection stayed between 50.4 and
  56.3 MB. The second half's maximum was 1.02 × the first half's, so the
  heap did not grow under the heuristic below. Worker WASM capacity grew
  from 4.59 to 4.92 MB.
- **Simulated time:** the scene advanced from tick 336 to 609 over ten
  minutes of wall time, about 27 s of simulated time at 1×.
- **10× profile:** 43.26 ticks/s and 4.72 detail replies/s.

A 15-second smoke run of the same workload on this host reached 0.91 FPS
and 2,936 ms p95, with the same load and queue bounds.

### Desktop observation, 2026-12-17

[Raw results](2026-12-17-wsl2-i7-9700k-reference.json): 610 seconds on
WSL2 (Linux 6.18) with headless Chromium 149.0.7827.55 and SwiftShader
(Vulkan, Subzero) WebGL, 1280 × 800 at device pixel ratio 1, mouse drag.
Build `7b7605c06afc-dirty`: main at `7b7605c` with this branch's
uncommitted benchmark script and justfile changes; the measured web and WASM
bundle is unchanged from `7b7605c`. Other agents' builds and tests shared
the machine; the 1-minute load average was 10.9 at the start and 14.2 at
the end on 8 cores. Treat this as a stress run under software rendering. It
does not represent a laptop GPU, and headless/WSL GPU limits apply.

- **Reference load met:** 1,000 retained renderer entities, 49.97 entity
  updates/s and 5.00 dirty chunks/s.
- **FPS: 0.97** (target 30) during the drag.
- **Latency: p50 2,091 ms, p95 5,890 ms, max 8,588 ms** (target p95 < 200
  ms). 257 of 313 accepted batches reached a distinct rendered frame; the
  rest were superseded before a frame.
- **Queues:** input peak 7/16, normalized 4/4, 77 backpressure events, no
  drops.
- **Memory:** page JS heap after forced collection stayed between 52.3 and
  57.0 MB during interaction and fell to 41.9 MB after it stopped. The
  second half's maximum was 0.99 × the first half's, so the heap did not
  grow under the heuristic below. Worker WASM capacity grew once, from 4.52
  to 4.85 MB, then stayed flat.
- **Simulated time:** the scene advanced from tick 335 to 647 over ten
  minutes of wall time, about 31 s of simulated time at 1×, because the
  software renderer starves playback.
- **10× profile:** 51.95 ticks/s and 5.20 detail replies/s.

The earlier 2026-12-15 run used `performance.memory` for the heap, so its
heap figures are not directly comparable.

## Reading the output

- `targets` holds machine-readable verdicts against §11. `met` is `true`,
  `false` or `null` (not established, for example the memory verdict in a
  short run). `heapNotGrowing` is a project heuristic, not a §11 number: the
  page heap's maximum over the second half of the samples may exceed the
  first half's maximum by at most 10 %.
- The five-second 10× profile measures ticks and completed entity-detail
  replies per second with a selected track before introducing extra load.
  Normal playback can skip a timer opportunity while the worker is busy.
- At 1× the renderer retains the live tracks and fills the remaining slots
  to 1,000. A synthetic workload proposes ten position changes and one
  dirty surface chunk every 200 ms. The rates count proposals. Slow frames
  can combine several periods in one sync. These fixtures stay on the
  rendering side of the worker boundary. The worker ingests the ordinary
  seeded simulation and persists its real journal.
- FPS counts Cesium post-render callbacks during a horizontal drag (mouse
  in headless Chromium, CDP touch on an attached browser). Latency starts
  immediately after the worker has durably committed a scene reply. The
  main thread matches its tick to the map sync and ends the sample at the
  first subsequent Cesium post-render callback. Both timestamps are
  `performance.timeOrigin + performance.now()`, which HR Time Level 3 places on one
  shared monotonic clock for the worker and the page. This measures frame
  submission, excluding physical display scanout. Compare the nearest-rank
  p95 with 200 ms. Compare visible and accepted batch counts too, since
  superseded updates have no separate visible frame.
- Every 30 seconds and at the end, samples record elapsed page time in ms,
  scene tick, retained renderer entities, ingestion counters, page JS heap
  bytes (CDP `Runtime.getHeapUsage` after `HeapProfiler.collectGarbage`)
  and worker WASM linear memory capacity in bytes. Capacity can grow with
  the durable session's in-memory journal and retains its high-water mark.
  Neither number measures GPU allocations or the worker's JS heap. Check
  queue peaks against their limits and use the native tests for sustained
  overflow and history eviction. A short or stalled run cannot establish
  steady-state memory use.

## Bundle size and load time

Run `just bench-load` in the development shell. It builds the production
bundle (`just build`) and runs `web/scripts/measure-load.mjs`, which writes
`<date>-<device>-load-<label>.json` to `target/bench/`. `LOAD_DIST` selects
another build directory, `LOAD_RUNS` the loads per mode (default 5),
`LOAD_LABEL` the file label, `LOAD_OUT` the output directory and
`LOAD_PORT` the loopback port (default 4191). `LOAD_CDP_URL` attaches to a
running Chromium instead, as in the [phone procedure](phone.md#load-time-and-bundle-size-manual).

The script reports each built file's bytes and gzip size (Node `zlib`
default level), grouped as:

- **shell:** `index.html`, its stylesheet, the entry script and the scripts
  it imports statically; the page can render nothing before these;
- **preloaded:** files `index.html` preloads without importing (the map
  chunk), downloading and compiling in parallel with the shell;
- **later:** files requested at run time (the core worker, the WASM core
  and the lazily inserted Cesium widget stylesheet).

It fails if the service worker's offline manifest omits any of these files.
Cesium's runtime files under `cesium/` (workers, assets) are outside the
groups but inside the manifest. It then serves the build with `vite
preview`, which compresses responses, and loads it in headless Chromium
(the Playwright flags, 1280 × 800) in three modes, then checks an offline
update:

- **cold:** a new browser context per load: empty HTTP cache, no service
  worker. The service worker installs during the load and downloads the
  offline bundle in the background, competing for bandwidth.
- **throttled:** cold, with CDP network emulation at 9 Mbit/s down, 3 Mbit/s
  up and 150 ms latency.
- **cached:** new tabs in one context after the offline bundle reported
  itself cached, so the service worker answers every request from Cache
  Storage.
- **update reuse:** after those cached loads, a same-file service worker
  with a new bundle id is installed. The result records which paths the
  update server received. An unchanged Cesium chunk must not be requested.

Milestones are `performance.now()` from navigation start: first contentful
paint; **shell**, the status panel in the DOM; **canvas**, the Cesium
canvas in the DOM; **core**, the core worker reporting Ready with the site
name; and **map**, the second animation frame after both canvas and core.
The map milestone is a proxy for the first rendered map frame. It does not
inspect pixels. The tables report medians of seven loads per mode.

### Results, 2026-12-17 (issue #23)

WSL2 (Linux 6.18) on an i7-9700K (8 cores), headless Chromium
149.0.7827.55 with SwiftShader WebGL. The two runs were back to back with a
1-minute load average of 2.2–4.5. Before: `main` at `41d26f3`
([JSON](2026-12-17-wsl2-i7-9700k-load-before.json)). After: this change on
top of `41d26f3`, built from the uncommitted working tree, so its build ID
is `41d26f31cab7-dirty` ([JSON](2026-12-17-wsl2-i7-9700k-load-after.json)).

| Files | Before: bytes | Before: gzip | After: bytes | After: gzip |
| --- | ---: | ---: | ---: | ---: |
| Shell | 4,210.8 kB | 1,120.0 kB | 285.1 kB | 88.9 kB |
| Preloaded (map chunk) | — | — | 3,925.1 kB | 1,035.0 kB |
| Later (worker, WASM, CSS) | 1,079.3 kB | 293.1 kB | 1,081.1 kB | 293.7 kB |
| All hashed assets and `index.html` | 5,290.1 kB | 1,413.0 kB | 5,291.3 kB | 1,417.5 kB |
| Offline manifest | 350 files, 12.34 MB | | 355 files, 12.34 MB | |

| Median, ms | Before: FCP | Before: map | After: FCP | After: map |
| --- | ---: | ---: | ---: | ---: |
| Cold, loopback | 416 | 882 | 100 | 391 |
| Cold, throttled | 1,560 | 2,197 | 536 | 1,577 |
| Cached (service worker) | 356 | 669 | 84 | 267 |

The total download is unchanged: the change moves Cesium out of the shell
rather than shrinking it. Before, nothing painted and the core worker did
not start until the whole 4.2 MB script had been evaluated. After, the
shell paints first and the core worker starts while the preloaded Cesium
chunk downloads and compiles. The map milestone also came earlier in every
mode in this run. The script records the network bytes per load, but they
varied between loads of the same build (for example 1.23 MB and 2.30 MB in
cold loads after the change). The cause has not been identified, so
compare the file sizes instead.

Third-party code is now in its own chunks (`react-*.js`, `cesium-*.js`).
Two trial builds, one editing a toolbar label and one editing the map
adapter, changed only `index-*.js` and `CesiumMap-*.js` (15 kB); the Cesium
and React chunk names stayed the same. The service worker reuses a cached
file whose path and digest match the new manifest
(`web/src/offline/serviceWorker.ts`), so such an update should not download
the 3.9 MB Cesium chunk again. Before, any app change renamed the single
4.2 MB script. No browser update was measured for this.

Lazy-loading individual panels was not done: the whole app shell, including
every panel, is 55 kB (17 kB gzip) of the 285 kB shell; React is the rest.
Splitting it further would add requests for a few kilobytes. Cesium is
already imported by name and built through `CesiumWidget` rather than
`Viewer`; reducing Cesium itself would need a different renderer build and
is not attempted here.

### Results, 2026-12-22 (issue #23)

Same host and Chromium as the 2026-12-17 run, five loads per mode, 1-minute
load average 3.9 at the start
([JSON](2026-12-22-wsl2-i7-9700k-load-current.json)). Build
`8e247112b565-dirty`: `main` at `8e24711` plus this branch's measurement
script. The production bundle itself is unchanged from `8e24711`.

| Files | 2026-12-17 after | 2026-12-22 current |
| --- | ---: | ---: |
| Shell | 285.1 kB (88.9 kB gzip) | 292.5 kB (90.9 kB gzip) |
| Preloaded (map chunk) | 3,925.1 kB (1,035.0 kB gzip) | 3,925.2 kB (1,035.0 kB gzip) |
| Later (worker, WASM, CSS) | 1,081.1 kB (293.7 kB gzip) | 1,877.6 kB (431.8 kB gzip) |
| WASM core | 1,068.1 kB (289.2 kB gzip) | 1,861.6 kB (426.5 kB gzip) |
| Offline manifest | 355 files, 12.34 MB | 355 files, 12.54 MB |

| Median, ms | Cold FCP | Cold map | Throttled FCP | Throttled map | Cached FCP | Cached map |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2026-12-17 after | 100 | 391 | 536 | 1,577 | 84 | 267 |
| 2026-12-22 current | 124 | 600 | 536 | 1,610 | 92 | 282 |

The shell is still far smaller than the original 4.2 MB bundle. The later
group grew because the release WASM core is larger. This run did not shrink
that file.

The same-file update requested only `/sw.js` from the server. The Cesium
chunk was not downloaded again (`reusedCesium: true`). `offline.spec.ts`
checks the same reuse.

Not measured: a physical phone (the [procedure](phone.md#load-time-and-bundle-size-manual)
is written but has not been run), a desktop with a GPU, and browsers other
than Chromium. Headless SwiftShader on WSL is useful for comparing builds,
not for absolute load times on user hardware.
