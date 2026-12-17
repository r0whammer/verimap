# Pixel 7 over local HTTPS

Use a private Wi-Fi network you trust. This preview serves the built app to
anyone who can reach the selected address. It has no login. Keep the firewall
limited to the test device and stop the preview with Ctrl+C after testing.
Ordinary `just dev` stays on loopback.

## First run

1. In the project's Nix shell, choose the private IPv4 address of the interface
   that the phone can reach. Under WSL, use a LAN-reachable interface
   (for example, mirrored networking). A WSL NAT-only address will not work
   from the phone. Do not bind to every interface.
2. Create a local test certificate with [mkcert](https://github.com/FiloSottile/mkcert).
   Substitute your address below. Reissue the certificate if the IP changes.

   ```sh
   export VERIMAP_LAN_IP=192.168.1.42
   dir="$HOME/.config/verimap"
   mkdir -p "$dir"
   chmod 700 "$dir"
   mkcert -cert-file "$dir/lan.pem" -key-file "$dir/lan-key.pem" "$VERIMAP_LAN_IP"
   cp "$(mkcert -CAROOT)/rootCA.pem" "$dir/verimap-test-ca.crt"
   ```

3. Transfer only `verimap-test-ca.crt` to the Pixel over a trusted channel
   such as USB. Install it as a CA certificate in Android settings. This lets
   the test CA certify other sites, too. Keep both private keys on the host,
   outside the repository, and remove the CA from the phone after testing.
4. Run `just demo-lan` in the same shell. Open
   `https://192.168.1.42:4173/pixel.html` in Chrome using your IP. The map
   is at `/`. Resolve any certificate warning before granting permissions.
   A plain HTTP LAN URL does not provide the secure context needed for capture.

## Checks

Run `bash scripts/test-demo-lan.sh` after `just build` with OpenSSL and curl
available. It uses temporary credentials on loopback and checks HTTPS, the
Host and Origin restrictions, and rejection of a wildcard bind.

For the physical test, record device, OS, browser, permissions, capture
support, map rendering, gestures, rotation, safe areas, suspend/resume and
offline reload results in [status](status.md). Check Android and iOS separately.
An HTTPS smoke test does not establish device support or transport between
the capture page and another browser.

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
