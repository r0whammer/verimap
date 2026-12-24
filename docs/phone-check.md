# Automated phone check

One command tests the [camera page](demo-lan.md) on a real phone plugged in
over USB. Use it after a change instead of tapping through the test by hand.

## Camera page

```powershell
just phone-camera-check   # Windows, after `just build` in the WSL Nix shell
```

This runs the [guided phone test](phone-test.md) without a person, in about
90 seconds. The phone must be on the same Wi-Fi. It opens `camera.html`; a
headless Edge on the computer opens `live.html`. The check stops at the first
failure.

| Check | What it does |
| --- | --- |
| Pair and connect | Opens the pairing link and starts a real video call over Wi-Fi |
| Video on the desktop | At least 5 new frames/s from the phone's camera arrive |
| Motion sensors | Real sensor data arrives and the desktop rejects none of it |
| GPS | Passes on a fix, else skips after 20 s |
| Rotate, hold still | The guide's own steps pass. Rotation is set by software |
| Lock during the call | Screen off for 10 s: the desktop shows the pause, then new video |
| Saved recording | Two videos, frame times and every sensor kind except GPS were stored |

The walk step is always skipped. Browsers send orientation only when it
changes. If a phone lying still sends too little within 10 s, the sensor step
is skipped too, but only when both sensors are sending. The recording
shows the room: it is deleted after a pass and kept in `.cache/phone-tests/`
after a failure. Screenshots in `.cache/phone-checks/` also show the camera
picture and stay until you delete them. Set `VERIMAP_KEEP_RECORDING=1` to keep
a passing recording for [replay](replay-walks.md). Prop the phone up: flat on a desk its
camera sees only black, which the check reports but accepts.

Any page error or request to another address also fails the check it happens
in. The command prints one line per check and exits with an error if any fails.
Screenshots and `report.json` go to `.cache/phone-checks/`, which git ignores.

## How it connects

`scripts/phone-camera-check.ps1` downloads pinned Node and Android platform
tools once and checks their hashes. `adb reverse` lets the phone open the page
at its own `127.0.0.1`, on port 4193 with a self-signed certificate that only
the check's own browser sessions accept. The script drives the phone's normal
browser through its DevTools connection, closes its tab and restores the
rotation settings when it ends.

Video and sensors go over Wi-Fi. The computer connects out to the phone, so
this does not test whether the firewall lets a phone load the page.

## Set up a phone once

1. Turn on **USB debugging** and **Stay awake** in Developer options, and set
   the screen lock to **None**. Use a spare phone without personal accounts.
2. On GrapheneOS, set the USB-C port to **On** (Settings → Security & privacy
   → Exploit protection).
3. Plug it in and allow this computer's key on the phone.
4. In Vanadium, set **Settings → Privacy and security → WebRTC IP handling
   policy** to **Default public and private interfaces**. The check allows the
   browser's camera and location permissions itself, and they stay allowed.

Vanadium is the default browser. For Chrome, run
`just phone-camera-check com.android.chrome` (not tried yet). Only one phone
may be connected.

## Limits

- Walking, GPS movement and depth quality need the [guided phone test](phone-test.md).
- Touches come from DevTools and enter at the browser, not the touchscreen.
- Windows only. It is not part of `just verify` or CI.
