# Renderer and playback benchmark

Run `just bench` in the development shell. The recipe builds release WASM and
a dedicated Vite production bundle, opens a fresh headless Chromium profile
on loopback and writes a timestamped JSON file here. Set `BENCH_DEVICE` to a
hardware description. Use `BENCH_SECONDS=15 just bench` for a smoke test.
The default measurement lasts 600 seconds after setup. Keep the browser
version, graphics backend and build ID with the result. Software rendering
under WSL is useful for regression testing but cannot qualify a laptop or
physical phone. Those reference runs remain outstanding under #22.

## Desktop observation, 2026-12-15

[Raw Chromium results](2026-12-15-wsl2.json) cover 603 seconds on WSL2
with SwiftShader. Local builds and tests ran concurrently. The build ID
includes the first 16 hex digits of the release WASM SHA-256 from the
integration build. This was a stress run, unsuitable for hardware comparisons.

The renderer achieved 1.39 FPS and 3,525 ms p95, missing both targets.
Only 364 of 442 accepted batches had distinct rendered samples. At 10×
the app advanced 53.7 ticks/s and completed 5.57 detail replies/s.
The measured interval advanced from tick 345 to 784, so the ten minutes
of wall time represent only about 44 seconds of simulated time.

Input and normalized queues peaked at 7/16 and 4/4, with 92 pressure
events and no dropped reports. Page heap fluctuated between 58 and 83 MB,
ending at 61 MB. Worker WASM capacity grew in steps from 4.52 to 6.49 MB.
The measurements cannot separate live worker allocations from spare capacity
and journal growth. A steady-state worker memory claim needs further evidence.

## Reading the output

- The five-second 10× profile measures ticks and completed entity-detail
  replies per second with a selected track before introducing extra load.
  Normal playback can skip a timer opportunity while the worker is busy.
- At 1× the renderer retains the live tracks and fills the remaining slots
  to 1,000. A synthetic workload proposes ten position changes and one
  dirty surface chunk every 200 ms. The rates count proposals. Slow frames
  can combine several periods in one sync. These fixtures stay on the
  rendering side of the worker boundary. The worker ingests the ordinary
  seeded simulation and persists its real journal.
- FPS counts Cesium post-render callbacks during a horizontal pointer drag.
  Compare with the 30 FPS target. Latency starts immediately after the worker
  has durably committed a scene reply. The main thread matches its tick to
  the map sync and ends the sample at the first subsequent Cesium post-render
  callback. Both timestamps use performance time origin plus monotonic elapsed
  time. This measures frame submission, excluding physical display scanout.
  Compare the nearest-rank p95 with 200 ms. Compare visible and accepted
  batch counts too, since superseded updates have no separate visible frame.
- Every 30 seconds and at the end, samples record elapsed page time in ms,
  scene tick, ingestion counters, page JS heap bytes after requested garbage
  collection and worker WASM linear memory capacity in bytes. Capacity can
  grow with the durable session's in-memory journal and retains its high-water
  mark. Neither number measures GPU allocations. Check queue peaks against
  their limits and use the native tests for sustained overflow and history
  eviction. A short or stalled run cannot establish steady-state memory use.
