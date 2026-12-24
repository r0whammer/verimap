# Automated phone check

One command tests the built map app on a real phone plugged in over USB. Use
it after a change instead of tapping through the app by hand.

```powershell
just phone-check          # Windows, after `just build` in the WSL Nix shell
```

It takes about a minute, prints one line per check and exits with an error
if any fails. Screenshots and `report.json` go to `.cache/phone-checks/`,
which git ignores.

| Check | What it does |
| --- | --- |
| Load the app | First visit with cleared site data, until the core is Ready |
| Graphics hardware | WebGL 2 on the phone's GPU, not software rendering |
| Touch targets | Every visible button is at least 44 × 44 CSS px |
| Pan and pinch | One- and two-finger gestures change the map |
| Switch 2D and 3D | Both directions |
| Play and select a track | Selects from the list, then by tapping the map |
| Rotate the phone | Landscape and back: no sideways scroll, selection kept |
| Lock and unlock | Screen off for 10 s: same tick and state hash after |
| Replay matches native Rust | State hash at tick 300 equals `fixtures/replay/demo-seed-1.json` |
| Frame rate, tap response | Reported only. There is no pass limit |
| Start offline | Cuts the connection, reopens the app, recovers the session |

Any page error or request to another address also fails the check it happens
in. Later checks are skipped if the app does not load.

## How it connects

`scripts/phone-check.ps1` downloads pinned Node and Android platform tools
once and checks their hashes. `adb reverse` lets the phone open the app at
its own `127.0.0.1`, so it needs no certificate, Wi-Fi or firewall change.
The script drives the phone's normal browser through its DevTools
connection. It clears only the site data of `http://127.0.0.1:4192`, closes
its tab and restores the rotation settings when it ends.

## Set up a phone once

1. Turn on **USB debugging** and **Stay awake** in Developer options, and set
   the screen lock to **None**. Use a spare phone without personal accounts.
2. On GrapheneOS, set the USB-C port to **On** (Settings → Security & privacy
   → Exploit protection).
3. Plug it in and allow this computer's key on the phone.
4. In Vanadium, run the check once. It fails with **WebAssembly is off** and
   leaves the site in the browser history. Open `http://127.0.0.1:4192`, tap
   the icon left of the address, then **Permissions**, and allow **JavaScript
   JIT**. The setting applies to this address only and stays.

Vanadium is the default browser. For Chrome, run
`just phone-check com.android.chrome` (not tried yet). Only one phone may be
connected.

## Limits

- It covers the map app, not the camera page. Walking, GPS movement and depth
  quality need the [guided phone test](phone-test.md).
- Touches come from DevTools and enter at the browser, not the touchscreen.
- The frame rate counts page animation frames during a pan. It is not the
  [reference benchmark](benchmarks/README.md).
- Windows only. It is not part of `just verify` or CI.
