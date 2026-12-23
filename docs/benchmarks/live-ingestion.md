# Live sensor pressure on loopback

This checks issue #19 on the desktop viewer. Two headless Chromium pages
exchange a synthetic camera feed and reliable sensor data over WebRTC.
The receiver runs the production map worker, Rust/WASM inbox and indoor
Cesium view. No phone or real coordinates are needed.

## Run

Inside `nix develop`, run `just build` first. Use a dedicated loopback server
because a new viewer replaces any existing pairing. From the repository
root, in one terminal:

```sh
certs=$(mktemp -d)
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=localhost \
  -keyout "$certs/lan.key" -out "$certs/lan.pem"
node scripts/live-server.mjs 127.0.0.1 4417 "$certs"
```

In a second development shell:

```sh
node web/scripts/test-live-ingestion.mjs
INGEST_SECONDS=600 node web/scripts/test-live-ingestion.mjs > /tmp/live-ingestion.json
```

The default smoke lasts ten seconds after setup. Set `LIVE_URL` to another
`https://127.0.0.1:PORT` if needed. The two test pages ignore certificate
errors for this loopback run only. Stop the server after the test.

## Workload and checks

- Hold the worker's WASM download while the sender transmits one hello and
  5,000 motion samples. Confirm that the viewer reports 905 transport drops
  at its 4,096 limit. Release the download and wait for the 1,024-message
  Rust inbox to drain. The core must have shed motion.
- Send six motion and three orientation readings per 100 ms tick, and one
  GPS reading every ten ticks. Add a burst of 1,500 motion readings every
  150 ticks. Check the sender maintained at least 90% of its target cadence.
- Sample the worker's counters and check its peak, capacity and accounting.
  Finish only once the viewer has accepted all wire messages, the Rust queue
  has drained and every message is accounted for as offered or dropped in
  transit. The sensor feed excludes depth. The separate depth-map browser
  test exercises replacement in the depth slot.
- Sample Chromium's page heap after a requested collection and read the
  map worker's WASM linear memory capacity. The first sample follows the
  startup flood. Subsequent samples are 30 seconds apart for a full run,
  with one final sample after draining. Elapsed times include sampling.
  The JSON reports the ratio of second-half to first-half peak page heap.
  For ten minutes only, it compares this with the existing benchmark's 10%
  growth heuristic. This comparison is reported separately from the
  pass/fail assertions on delivery and queue bounds. Inspect the time
  series as well. A short run cannot
  establish long-term stability.

The heap figure excludes worker JavaScript, video buffers and GPU memory.
WASM capacity is a high-water allocation, not an estimate of live objects.
Neither metric is total process memory. Real-device testing is still needed
for camera, sensor and network behavior.

## Smoke check

On 2026-12-17, Chromium 149.0.7827.55 on WSL2 delivered all 5,911 wire
messages to the desktop. During the forced startup stall, 905 messages
were dropped in transit to the worker. Rust accepted 5,006 offers, shed
3,072 motion samples and drained 1,934 messages, leaving none queued. The
sender completed 100 ticks in 10.014 seconds. This checks recovery from
the initial stall. The periodic bursts start after 15 seconds.

## Ten-minute run, 2026-12-22

[Raw results](2026-12-22-wsl2-live-ingestion.json): Chromium 149.0.7827.55
on WSL2, `INGEST_SECONDS=600`. The sender completed 6,000 ticks in
600.004 s and sent 119,601 messages. The startup stall again dropped 905
messages in transit and shed 3,072 motion samples. After that, the Rust
queue stayed at or below its 1,024 capacity (peak 1,024) and was empty at
every 30 s sample except two moments with 256 queued. Transport drops
stayed at 905. Page heap after collection stayed between 11.6 and 12.9 MB.
The second-half peak was 1.003 × the first-half peak, so the 10% growth
heuristic passed. WASM capacity grew from 1.64 MB to 4.72 MB and then
stayed flat from 420 s onward. This is a desktop loopback run, not a
physical Pixel 7 measurement.
