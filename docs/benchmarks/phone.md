# Phone benchmark procedure (manual)

**Status: not run, and no longer needed:** the Map app is being removed
([status](../status.md#what-is-being-removed)). This page describes how to measure a physical
phone. No phone result is recorded in this directory. Emulated devices in
desktop Chromium do not count as phone measurements.

The phone runs the same bundle and workload as `just bench`. The script
attaches to the phone's Chromium browser over USB through the Chrome
DevTools Protocol (CDP) instead of launching headless Chromium. Input is a
CDP touch drag instead of a mouse drag. The phone loads the page from
`http://127.0.0.1:<port>` through `adb reverse`. A loopback origin is a
secure context, so no certificate or Wi-Fi exposure is needed.

## Requirements

- A Chromium-based phone browser with USB debugging: Chrome, or Vanadium on
  GrapheneOS. Firefox and Safari do not expose CDP; they need a different
  procedure.
- `adb` on the machine running the script. The Nix shell does not provide
  it; use the platform tools you already trust. Under WSL2, either attach
  the phone to WSL with usbipd-win, or use Windows `adb` with WSL mirrored
  networking so both sides share `127.0.0.1`. Neither path has been tested
  for this project.
- Developer options and USB debugging enabled on the phone, with the host's
  key accepted.
- The browser's Chromium major version should be close to the Playwright
  Chromium in the Nix shell (`just toolchain-check` prints it). Playwright
  may reject or misbehave with a much older or newer CDP endpoint.

## Steps

1. Charge the phone above 80 %, close other apps, keep the screen on and
   unplugged from a charger if you are measuring battery-limited behaviour
   (note which). Record the room temperature if known.
2. On the phone, open the browser once, then confirm it is listening:

   ```sh
   adb shell grep -a devtools_remote /proc/net/unix
   ```

   Chrome uses `@chrome_devtools_remote`. Other Chromium builds use
   `@<package>_devtools_remote`; use the name printed.
3. Forward the DevTools socket to the host and the bench port to the phone:

   ```sh
   adb forward tcp:9333 localabstract:chrome_devtools_remote
   adb reverse tcp:4190 tcp:4190
   curl -s http://127.0.0.1:9333/json/version
   ```

   The `curl` output must show the phone browser's version.
4. In the Nix shell, build and run the workload attached to the phone:

   ```sh
   just bench-build
   cd web
   BENCH_CDP_URL=http://127.0.0.1:9333 BENCH_DEVICE="pixel-7 grapheneos vanadium" \
     node scripts/bench.mjs
   ```

   Use `BENCH_SECONDS=60` first as a smoke test. The default is the
   ten-minute reference run. The script opens one new tab, and closes only
   that tab at the end. Keep the screen on and the tab in the foreground for
   the whole run. A screen lock or tab switch suspends rendering and
   invalidates the run.
5. Afterwards, remove the forwards:

   ```sh
   adb forward --remove tcp:9333
   adb reverse --remove tcp:4190
   ```

## Load time and bundle size (manual)

**Status: not yet run on a phone.** `web/scripts/measure-load.mjs` (`just
bench-load` on the desktop) can attach to the phone browser through the same
DevTools forward. It loads the production build, not the bench build.

1. Complete steps 1–3 above, but reverse port 4191 instead of 4190:

   ```sh
   adb forward tcp:9333 localabstract:chrome_devtools_remote
   adb reverse tcp:4191 tcp:4191
   ```

2. In the Nix shell:

   ```sh
   just build
   cd web
   LOAD_CDP_URL=http://127.0.0.1:9333 BENCH_DEVICE="pixel-7 grapheneos vanadium" \
     LOAD_RUNS=3 node scripts/measure-load.mjs
   ```

   Before each cold load the script clears the site data of
   `http://127.0.0.1:4191` in the phone profile: the offline cache, the
   service worker and any IndexedDB journal stored by that origin. It also
   clears the browser's HTTP cache for the whole profile. Use a browser
   profile without data you need. The throttled mode adds 150 ms round trip
   and 9 Mbit/s on top of the USB link; it does not emulate a mobile
   network's loss or jitter. Keep the screen on and the browser in the
   foreground.
3. Remove both forwards as in step 5. Copy the JSON from `target/bench/` to
   this directory only for a complete run, and record the details below.

To compare before and after on the phone, build each revision separately
and pass its directory as `LOAD_DIST`. Firefox and Safari do not expose CDP,
so this procedure covers Chromium-based browsers only.

## Record with the result

The JSON stores the browser version, user agent, GPU renderer string,
viewport, device pixel ratio, build ID and settings. Add to
[README.md](README.md), next to the JSON link:

- phone model, OS and build, browser and version;
- charging state, battery level at start and end, and whether the phone
  became warm or throttled (Android shows a thermal warning only at high
  temperatures; note any frame-rate drop over time);
- any interruption: screen dim, notification, tab reload, or USB
  disconnection;
- the host and how `adb` reached the phone.

The page heap comes from CDP `Runtime.getHeapUsage`, so it is not affected
by the coarse `performance.memory` values that phone browsers report.

## Limitations

- The drag is synthesized through CDP, not a finger. It exercises the same
  Cesium input handlers but not the touch digitizer or browser gesture
  arbitration.
- USB tethering keeps the phone charging unless the host port is
  data-only; that can hide thermal throttling on battery.
- The workload is the desktop reference load. The old mobile
  point-preview budget (25,000 points) applies to point previews, which this
  workload does not render.
- A walk with live camera, GPS and motion (the Pixel 7 priority in #22) is a
  separate measurement. Record thermal and tracking interruptions for it
  in [live ingest](../live-ingest.md) testing, not as a result of this
  workload.
