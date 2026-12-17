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
| 2026-12-17 | WSL2, i7-9700K | Chromium 149 headless, SwiftShader | reference, 610 s | 0.97 | 5,890 ms | 41.9–57.0 MB, not growing | [JSON](2026-12-17-wsl2-i7-9700k-reference.json); shared, loaded host |
| 2026-12-15 | WSL2, i7-9700K | Chromium 149 headless, SwiftShader | 603 s | 1.39 | 3,525 ms | 58–83 MB | [JSON](2026-12-15-wsl2.json); builds ran concurrently |
| — | Physical phone | — | — | — | — | — | **Not run.** See [phone.md](phone.md) |
| — | Reference laptop with a GPU | — | — | — | — | — | **Not run** |

Targets (CLAUDE.md §11): at least 30 FPS during interaction, p95
accepted-event-to-visible latency below 200 ms, bounded queues, no steadily
increasing retained memory over ten minutes. No recorded run meets the FPS
or latency target.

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
