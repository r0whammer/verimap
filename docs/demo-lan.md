# Phones over local HTTPS (`just demo-lan`)

Phone browsers allow camera, motion, location and service workers only in a
secure context. `http://localhost` counts; a plain `http://192.168.x.y` LAN
address does not. `just demo-lan` serves VeriMap over HTTPS on one explicit
private address so a phone on the same Wi-Fi can open it.

Use a private Wi-Fi network you trust. The server has no login: anyone who
can reach the address can load the app (the live pairing page still needs the
one-time code). Keep the firewall limited to the test device and stop the
server with Ctrl+C after testing. Ordinary `just dev` stays on loopback.

## Quick start

In the project's Nix shell:

```sh
just demo-lan-cert 192.168.1.42   # once per address; writes ~/.config/verimap
just demo-lan 192.168.1.42        # built map at /, Pixel capture at /pixel.html
just demo-lan 192.168.1.42 live   # everything: live video, map app at /, docs at /docs/
```

Substitute the address of the interface the phone can reach.

- **Host.** `just demo-lan` takes the address as its first argument, else
  `VERIMAP_LAN_IP`. With neither, it lists the machine's private IPv4
  addresses. It uses one only if it is the sole candidate, and it prints
  which. With several, it stops and asks you to choose. It refuses `0.0.0.0`,
  public addresses and malformed input, and it never binds every interface.
  Under WSL, a NAT-only `172.16/12` address is flagged because a phone cannot
  reach it. Use mirrored networking and the Windows Wi-Fi address, or run
  the live pages from Windows with [`just phone-test`](phone-test.md#run-it).
- **Port.** 4173 by default; set `VERIMAP_LAN_PORT` to change it.
- **Certificates.** `lan.pem` and `lan-key.pem` live in
  `VERIMAP_CERT_DIR` (default `~/.config/verimap`, mode 700). The script
  refuses a directory inside the repository, so neither the build nor the
  server can serve the key. Before serving, it checks with OpenSSL that the
  certificate covers the chosen address and has not expired.
- **Output.** It prints the phone URL(s), the certificate type, and the
  steps to trust it (with the SHA-256 fingerprint for a self-signed
  certificate) before the server starts.
- **Modes.** `app` (default) is `vite preview` of `web/dist`, restricted to
  the exact `Host` and `Origin`. `live` runs `scripts/live-server.mjs`, the
  WebRTC pairing server described in [live ingest](live-ingest.md). Both
  modes use the same port, so run one at a time. The live server also accepts
  the older key name `lan.key`.
- **One site (`live` mode).** The live server also serves the built map app
  from `web/dist` at `/` and renders the repository docs at `/docs/`, so
  every page shares one navigation bar: Map app, Live viewer, Phone camera,
  WebXR depth scan and Docs. Docs are rendered on the computer by a small
  escaping Markdown renderer (`scripts/markdown.mjs`); the pages carry a
  `script-src 'none'` policy, show images as their alt text instead of
  fetching them, and link source files to GitHub. Only plain `docs/*.md`
  paths and the app's own `index.html`, `assets/`, `icons/`, `cesium/`,
  manifest and service worker are served; dot segments and other characters
  are refused. Without `just build`, `/` explains how to build the app. In
  `app` mode (`vite preview`) the navigation links work except Docs.

## Connected mode on a phone (gateway proxy)

A phone can follow, and with the session token edit, a scene served by the
[native gateway](gateway.md). The gateway speaks plain HTTP/WS and sends no
CORS headers, so the browser must reach it on the page's own HTTPS origin.
In `live` mode, the live server can forward the gateway's API under `/v1`
on that origin. It is off unless you ask for it.

1. Start the gateway on loopback, allowing exactly the LAN page's origin
   (inside the dev shell):

   ```sh
   cargo run --locked -p verimap-gateway -- --db verimap.sqlite3 \
     --allow-origin https://192.168.1.42:4173
   ```

   It binds `127.0.0.1:8740` by default; leave it there. Keep the printed
   session token private.
2. Start the live server with the proxy:

   ```sh
   VERIMAP_GATEWAY_URL=http://127.0.0.1:8740 just demo-lan 192.168.1.42 live
   ```

   The script refuses `VERIMAP_GATEWAY_URL` in `app` mode and any target
   other than `http://127.0.0.1:PORT`. Directly:
   `node scripts/live-server.mjs 192.168.1.42 4173 ~/.config/verimap --gateway http://127.0.0.1:8740`.
3. On the phone, trust the certificate (below), open
   `https://192.168.1.42:4173/`, and choose **Connect to gateway** in the
   Shared scene panel. Paste the token into "Session token" first to edit;
   without it the phone is a read-only viewer.

What the proxy (`scripts/gateway-proxy.mjs`) does and does not do:

- **Only the gateway's documented routes:** `GET /v1/health`, `/v1/snapshot`,
  `/v1/checkpoint`, `/v1/events?after=N&limit=M`, `POST /v1/commands`, and
  the WebSocket upgrade of `GET /v1/stream?after=N`. Paths are matched
  exactly and queries must be decimal cursors. The upstream path is rebuilt
  from the checked parts. Anything else under `/v1` gets 404, 405 or 400.
  Other WebSocket upgrades are refused.
- **Only the configured loopback target.** The proxy never takes a host
  from the request. It is not an open proxy.
- **Same origin.** The live server's exact `Host` check still applies. A
  request may carry only `Origin: https://<ip>:<port>`, and commands and
  streams must carry it. The Origin is passed on unchanged, so the gateway's
  own `--allow-origin` check still decides. The bearer token is checked by
  the gateway, not the proxy. The Origin check only stops other web pages
  from using a visitor's browser; it is not access control. **Reads and the
  event stream are open to anyone on the network:** any device on the Wi-Fi
  can fetch `/v1/snapshot`, `/v1/events` and `/v1/checkpoint`, and a non-browser
  client can open `/v1/stream` by sending a forged Origin. Only commands need
  the session token.
- **Headers are allow-listed** in both directions (`accept`,
  `authorization`, `content-type`, `origin` up; `content-type`,
  `retry-after`, `www-authenticate` down). Hop-by-hop headers, cookies and
  `Sec-WebSocket-Extensions` are dropped, so WebSocket frames are never
  compressed.
- **Bounded.** Command bodies are limited to 64 KiB, the gateway's own
  limit, and must be `application/json`. WebSocket frames are limited to
  4 KiB from the browser and 16 MiB from the gateway; a larger frame closes
  both sides. This is a per-frame limit: a fragmented message can be larger,
  and the gateway enforces its own 4 KiB message limit. At most 32 streams
  are proxied, matching the gateway's subscriber limit. An open stream has
  no idle timeout and needs no token, so one device on the network can hold
  all 32 slots and lock the phone out (503). Use the proxy only on a trusted
  network. Upstream requests time out after 10 s, and a slow phone
  applies backpressure to the gateway connection. The gateway then
  disconnects a stalled stream (docs/gateway.md).
- **Unreachable gateway:** HTTP requests get 502 and stream upgrades fail.
  The page shows Disconnected and reconnects with backoff when the gateway
  returns.

`web/e2e/gateway.spec.ts` checks this path on loopback. It creates a
throwaway self-signed certificate with OpenSSL; the test is skipped without
OpenSSL on `PATH`. It starts the gateway and the live server with the
proxy, then runs the route, origin and size refusals listed above. A
Chromium Pixel 7-emulated context (certificate accepted, not trusted as a
CA) connects with the token, adds a marker by touch, and sees it come back
from the gateway. It shows Disconnected and read-only while the gateway is
stopped, then reconnects after a restart on the same journal. **No physical
phone has joined a gateway this way yet.** Record such a run in
[status](status.md).

## Trusting the certificate

`just demo-lan-cert <ip>` uses mkcert when it is on `PATH`. Otherwise it
creates a self-signed certificate with OpenSSL. Neither tool is in the Nix
shell; the system OpenSSL works, and the project adds no package for this.

| | Self-signed, accept once | Local CA (mkcert) |
| --- | --- | --- |
| Needs | OpenSSL (usually already installed) | [mkcert](https://github.com/FiloSottile/mkcert) installed on the host |
| On the phone | Accept the browser warning for this address | Install the CA certificate in system settings |
| Phone-wide effect | None; only this site in this browser | The CA can certify **any** site until removed |
| Secure context | Yes after accepting, in Chrome, Vanadium and Safari | Yes, without a warning |
| Service worker (none yet, M3) | Chromium refuses to register a service worker on a page with a certificate error, even after accepting it. Future offline tests need the CA path | Allowed |
| Lifetime | 30 days, reissue with `just demo-lan-cert` | mkcert's default (about two years) |

### Self-signed (accept once)

1. Start `just demo-lan <ip>` and note the printed SHA-256 fingerprint.
2. Open the printed URL on the phone. In Chrome or Vanadium choose
   **Advanced → Proceed to … (unsafe)**. In iOS Safari choose
   **Show Details → visit this website**. Check the fingerprint in the
   certificate viewer first if you can; it must match the printed one.
3. Grant camera, location or sensor permissions only after the warning is
   resolved. Chrome may ask again after a restart or a new certificate.

### Local CA with mkcert

1. Install mkcert on the host by your usual method, then run
   `just demo-lan-cert <ip>`. It writes the certificate and copies the CA
   certificate to `~/.config/verimap/verimap-test-ca.crt`. Manually:

   ```sh
   dir="$HOME/.config/verimap"
   mkdir -p "$dir" && chmod 700 "$dir"
   mkcert -cert-file "$dir/lan.pem" -key-file "$dir/lan-key.pem" 192.168.1.42
   cp "$(mkcert -CAROOT)/rootCA.pem" "$dir/verimap-test-ca.crt"
   ```

2. Transfer only `verimap-test-ca.crt` to the phone over a trusted channel
   such as USB. Never copy `rootCA-key.pem` or `lan-key.pem`.
3. **Android / GrapheneOS:** Settings → Security & privacy → More security
   settings → Encryption & credentials → Install a certificate → CA
   certificate. Menu names vary by version. Chrome and Vanadium trust user CAs
   for ordinary browsing.
   **iOS:** open the file to download the profile, install it in Settings →
   General → VPN & Device Management, then enable full trust in Settings →
   General → About → Certificate Trust Settings.
4. Remove the CA from the phone after testing. Reissue the certificate if
   the address changes.

### Android and GrapheneOS notes

- Vanadium (GrapheneOS's browser) blocks local WebRTC by default. For live
  video, allow local connections under Settings → Privacy and security →
  WebRTC IP handling policy, or use Chrome. See the troubleshooting below.
- GrapheneOS adds a per-app **Sensors** permission. Without it, motion and
  orientation events deliver no data. Location must be allowed for the
  browser app and for the site.
- The Pixel 7 on GrapheneOS has no WebXR/ARCore session in Vanadium, so
  `/pixel.html` immersive capture is unavailable there. Use `/camera.html`.

## Checks

Run `bash scripts/test-demo-lan.sh` after `just build` with OpenSSL and curl
available. It uses a temporary `HOME`, a throwaway self-signed certificate
and loopback ports 4421–4422 (`VERIMAP_TEST_PORT` changes them). It checks:

- refusal of `0.0.0.0`, public, malformed and uncovered addresses, an
  unknown mode, a missing certificate and an in-repository certificate
  directory;
- certificate creation and permissions;
- the printed URL and fingerprint;
- HTTPS with the exact `Host` and `Origin` accepted and foreign values
  refused;
- the live server serving `/live.html` (when the WASM and Cesium assets
  are built).

It is not part of `just verify`, which does not require OpenSSL.

An HTTPS smoke test does not establish device support. The real-device
checks below are manual.

## Manual real-device checklist

These pages are being removed ([status](status.md#what-is-being-removed)).
Nobody needs to finish this list. Use an item only to check a change here.

The [guided phone test](phone-test.md) covers most of the Capture items below
and records the browser and commit for you. The [automated phone
check](phone-check.md) covers most of the Map items on a phone connected by USB.

Record each run in [status](status.md): date, commit, host OS, phone model,
OS and version, browser and version, certificate path (self-signed or local
CA), and pass, fail or not tried for each item. Check Android and iOS
separately. Do not mark an item as passing from emulation.

Connection and trust

- [ ] `just demo-lan <ip>` prints the expected address, URL and trust steps.
- [ ] Phone loads `https://<ip>:4173/` after trusting the certificate. No
      mixed-content or certificate error remains.
- [ ] `window.isSecureContext` is true (remote DevTools, or a permission
      prompt that appears).
- [ ] A different `Host` (for example, the machine's hostname) is refused.

Map (`app` mode)

- [ ] 2D and 3D render, with no blank or flickering canvas.
- [ ] One-finger pan, pinch zoom, two-finger tilt and rotate in 3D.
- [ ] Tap selects an entity; the entity list works as an alternative.
- [ ] Annotation drawing and confirm/cancel work by touch; targets are
      usable.
- [ ] Portrait ↔ landscape rotation keeps the selection and layout. The
      bottom sheet stays usable.
- [ ] Safe areas: no control under the notch, camera cutout or gesture bar.
- [ ] Suspend: switch apps or lock for 30 s and back. Rendering resumes and
      replay state is intact, or any loss is visible.
- [ ] WebGL context loss (if observed) rebuilds from state.
- [ ] Offline reload (local CA path only; see the table above). Load
      online, enable airplane mode, reload. The app must reach Ready.

Capture (`live` mode, and `/pixel.html` where WebXR exists)

- [ ] Camera permission prompt appears and video reaches `/live.html`.
- [ ] Vanadium: local WebRTC setting required and effective.
- [ ] Location and motion (GrapheneOS Sensors permission) deliver samples.
      The desktop panel shows rates and no sequence gaps.
- [ ] Rotation updates the `screen` angle on the desktop.
- [ ] Hide the camera tab or lock the phone. Check for **Phone paused**,
      then **Live** and a gap duration on return. Record whether the OS
      suspended delivery or disconnected the call and required pairing again.
- [ ] `/pixel.html` (Chrome with ARCore only): immersive AR session, CPU
      depth availability, tracking loss and recording export.

Connected mode (`live` mode with `VERIMAP_GATEWAY_URL`)

- [ ] **Connect to gateway** reaches Current over `https://<ip>:<port>/`.
- [ ] With the token, a marker added by touch appears on the phone and on
      a desktop viewer of the same gateway.
- [ ] Stopping the gateway shows Disconnected and disables editing; a
      restart reconnects.
- [ ] Suspend or lock the phone for 30 s: the link recovers or shows that
      it is behind, never a stale Current.

## Live video troubleshooting

`live.html` (desktop) and `camera.html` (phone) connect directly over WebRTC; the pairing
server only relays the connection offers.

**Pairing.** Open `live.html` on the computer through its LAN address (for example
`https://192.168.1.42:4173/live.html`); the QR code encodes `location.origin`, so a
`localhost` or `127.0.0.1` address would not work on the phone. The page shows a QR code for
`<origin>/camera.html#code=<code>`. Scan it with the phone's camera app or Chrome's
address-bar scanner and open the link: `camera.html` fills in the code, removes the fragment
from the address bar, and waits for a tap on **Start streaming**, because camera access needs
a user gesture. The code stays in the URL fragment, which browsers never send to the server
or in `Referer`. Codes are still single-use and expire after 5 minutes. While no phone has
joined, the server rotates an expired code and the viewer updates the QR automatically.
After cancellation or disconnect, choose **Pair again**. The six-digit code and a copyable
pairing link remain visible below the QR code.
The QR code is generated locally by `web/public/live-qr.mjs` (first-party, MIT, byte mode, level
M, versions 1–10; no network request).

- **QR code does not open the page.** Open the scanned link in Chrome rather than a preview
  inside the camera app, and check that the phone trusts the desktop's HTTPS certificate.
  Reloading `camera.html` needs a fresh scan, because the spent code is removed
  from the address. Use **Enter code instead** as a fallback.

- **Phone shows video, desktop times out.** The phone's browser offered no network
  candidates. Vanadium on GrapheneOS blocks local WebRTC by default: open
  Settings → Privacy and security → WebRTC IP handling policy and allow local connections,
  or use Google Chrome. Confirmed on a Pixel 7 running GrapheneOS. `camera.html` now
  reports this immediately instead of waiting for the 20 s timeout.
- **Chrome `.local` addresses.** Chrome replaces host IPs with mDNS names unless the page
  has camera permission, and Windows Firewall blocks Chrome's inbound mDNS on Public
  networks. The pairing server replaces those names with the sender's LAN address and logs
  each offer's candidates.
- **Still failing.** Both devices must be on the same Wi-Fi without client isolation or a VPN.
- **"GPS denied" or "No motion sensors" on the phone.** Location must be allowed both for
  the browser app (Android Settings → Apps → browser → Permissions → Location) and for the
  site. GrapheneOS adds a per-app **Sensors** permission; without it motion and orientation
  deliver no data. Reload `camera.html` after changing either. Video streams regardless. The
  sensor contract is in [live-sensors.md](live-sensors.md).
