# Guided phone test

A phone shows one test step at a time while it streams to the desktop. The
test checks what it can by itself, asks about the rest, and saves the result
with the raw video and sensor data. One run gives a device report and a walk
that can be examined again without the phone.

## Run it

On Windows, from the repository in PowerShell:

```powershell
just phone-test
```

It uses the address of the current Wi-Fi network, downloads a pinned Node
into `.cache/` once (hash checked), creates a certificate for that address
in `~/.config/verimap/<ip>/`, starts the server and opens the test page. A
new Wi-Fi address gets its own certificate. Pass an address to override the
choice. Build once first with `just build` in the WSL Nix shell, and run
`just wasm` there after Rust changes. The first time, Windows asks whether
Node.js may accept connections: allow it for the kind of network you are on
(Windows treats many home networks as Public). If that
prompt was missed, Windows keeps a block rule. The next start then stops and
prints the administrator command that allows it. The script does not change
the firewall or WSL itself.

On Linux, or WSL with mirrored networking, use `just demo-lan <ip> live`
([setup](demo-lan.md)) and open `https://<ip>:4173/live.html?test=1`.

1. Keep the test page visible on the computer.
2. Scan the QR code with the phone and tap **Start streaming**.
3. Follow the steps. Measure a straight 5 m line on a clear floor first, or
   enter another distance.
4. Wait for **Test saved**. The phone shows the summary, and the server
   prints it with the directory name.

| Step | Decided by |
| --- | --- |
| Connect to the desktop | The video connection reports Live |
| Check the desktop video | You: Pass or Fail |
| Motion sensors | 50 motion and 20 orientation samples sent |
| GPS | First fix. Skip it indoors |
| Rotate to landscape, then portrait | The reported screen angle |
| Hold still, 10 s | Mean rotation of at most 0.15 rad/s |
| Walk a measured line | Start and Done. The summary has the estimate |
| Lock and unlock | At least 5 s away, then still Live 3 s after returning |

Any step can be failed or skipped, and a note can be added. **Redo** repeats
a step that waits for **Continue**. If the call ends, the current step fails
and **Continue** saves what was recorded. There is no resume after the page
is closed or reloaded: scan again to start a new test. Files uploaded until
then stay on the computer, marked `"complete": false`.

## What is saved

Each run has a directory in `.cache/phone-tests/`, which git ignores:

| File | Contents |
| --- | --- |
| `summary.md` | Results, commit, browser and position estimates |
| `report.json` | Steps with status, detail, note and phone times |
| `video-N.webm` or `.mp4` | Camera video as recorded on the phone, about 5 Mbit/s. Locking starts a new segment |
| `frames.jsonl` | Per preview frame: display time, capture time if known, media time, size and the video segment |
| `sensors.jsonl` | Every sensor message sent, in the [recording format](live-recording.md). `rx_ms` is the phone's send time here |
| `desktop-poses.jsonl` | `relative_pose` messages estimated on the desktop |
| `build.json` | Commit, and whether tracked files had changes |

`node scripts/phone-test-summary.mjs` prints the newest test again.
`sensors.jsonl` opens in **Replay recording** on the live viewer.

> **Privacy.** A run holds video of your surroundings and your location.
> It is sent only to the computer you paired with. Delete its directory when
> you no longer need it, and never attach one to a GitHub issue.

## Position estimate

Test mode turns on the experimental [visual odometry](live-vo.md). For the
still and walk steps, the summary compares desktop positions near the start
and end, matched on the phone's clock. If tracking was lost or restarted in
between, it says so and gives no number. The walk step passes when it was
recorded, whatever the estimate: there is no accuracy target yet. Your
measured distance and stopping points limit the precision.

## Limits

- One person has completed it on a real phone
  ([result](status.md)), and it runs there [by itself](phone-check.md#camera-page).
  `web/scripts/test-phone-test.mjs` runs
  every step in headless Chromium with a fake camera, synthetic sensors and a
  synthetic lock.
- It covers the capture path only. Map touch controls, safe areas and offline
  use remain on the [manual checklist](demo-lan.md#manual-real-device-checklist).
- Video start and frame times are recorded separately.
  [Replaying saved walks](replay-walks.md) matches them and reports the error.
- Recording video while streaming adds load that a normal session does not
  have.
- One run stores at most 1 GiB. Video stops, and the summary says so, if the
  phone holds 64 MiB that Wi-Fi could not send.
- Uploads need a token that only a paired phone receives. The server never
  serves the saved files.
