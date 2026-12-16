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
