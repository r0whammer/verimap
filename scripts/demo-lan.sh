#!/usr/bin/env bash
# Serve VeriMap over HTTPS on one explicit private IPv4 address for phone
# testing. See docs/demo-lan.md.
#
#   scripts/demo-lan.sh [HOST] [app|live]      serve (default mode: app)
#   scripts/demo-lan.sh --cert HOST            create a certificate for HOST
#
# HOST comes from the argument, else VERIMAP_LAN_IP, else detection. Detection
# uses an address only when exactly one private IPv4 address exists, and
# prints it; it never falls back to a wildcard address. Certificates live in
# VERIMAP_CERT_DIR (default ~/.config/verimap), which must be outside the
# repository. VERIMAP_LAN_PORT changes the port (default 4173).
# In live mode, VERIMAP_GATEWAY_URL=http://127.0.0.1:PORT also proxies a
# loopback gateway under /v1 on the same origin (docs/demo-lan.md).
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd -P)
dir=${VERIMAP_CERT_DIR:-$HOME/.config/verimap}
port=${VERIMAP_LAN_PORT:-4173}
private='^(10\.|172\.(1[6-9]|2[0-9]|3[01])\.|192\.168\.|127\.0\.0\.1$)'

die() {
  echo "demo-lan: $*" >&2
  exit 1
}

valid_ipv4() {
  local IFS=. part
  local -a parts
  [[ $1 =~ ^[0-9]{1,3}(\.[0-9]{1,3}){3}$ ]] || return 1
  read -ra parts <<<"$1"
  for part in "${parts[@]}"; do
    [[ $part == 0 || $part != 0* ]] && ((part <= 255)) || return 1
  done
}

check_host() {
  valid_ipv4 "$1" && [[ $1 =~ $private ]] ||
    die "'$1' is not one private IPv4 address (10/8, 172.16/12, 192.168/16 or 127.0.0.1). Wildcard and public addresses are refused."
}

candidates() {
  if command -v ip >/dev/null; then
    ip -4 -o addr show scope global 2>/dev/null | awk '{ sub(/\/.*/, "", $4); print $4 }'
  elif command -v hostname >/dev/null; then
    hostname -I 2>/dev/null | tr ' ' '\n'
  fi | grep -E "$private" | grep -v '^127\.' | sort -u || true
}

is_wsl() { grep -qi microsoft /proc/version 2>/dev/null; }

resolve_host() {
  if [[ -n ${1:-} ]]; then
    host=$1
  elif [[ -n ${VERIMAP_LAN_IP:-} ]]; then
    host=$VERIMAP_LAN_IP
    echo "Using VERIMAP_LAN_IP=$host"
  else
    mapfile -t found < <(candidates)
    case ${#found[@]} in
      0) die "no private IPv4 address found. Pass one: just demo-lan <ip>" ;;
      1)
        host=${found[0]}
        echo "Detected private IPv4 address $host (the only one). Pass another with: just demo-lan <ip>"
        ;;
      *)
        printf 'Several private IPv4 addresses found:\n' >&2
        printf '  %s\n' "${found[@]}" >&2
        die "choose the one your phone can reach: just demo-lan <ip>"
        ;;
    esac
  fi
  check_host "$host"
  if is_wsl && [[ $host =~ ^172\.(1[6-9]|2[0-9]|3[01])\. ]]; then
    echo "Note: under WSL, $host may be a NAT-only address the phone cannot reach." >&2
    echo "      Use mirrored networking and the Windows Wi-Fi address instead." >&2
  fi
}

check_cert_dir() {
  local real
  real=$(realpath -m "$dir")
  case $real/ in
    "$root"/*) die "certificate directory $real is inside the repository. Use a directory outside it (default ~/.config/verimap)." ;;
  esac
  mkdir -p "$dir"
  chmod 700 "$dir"
}

self_signed() {
  local subject issuer
  subject=$(openssl x509 -in "$dir/lan.pem" -noout -subject -nameopt RFC2253 2>/dev/null) || return 1
  issuer=$(openssl x509 -in "$dir/lan.pem" -noout -issuer -nameopt RFC2253 2>/dev/null) || return 1
  [[ ${subject#subject=} == "${issuer#issuer=}" ]]
}

make_cert() {
  local host=$1
  check_host "$host"
  check_cert_dir
  if command -v mkcert >/dev/null; then
    mkcert -cert-file "$dir/lan.pem" -key-file "$dir/lan-key.pem" "$host"
    cp "$(mkcert -CAROOT)/rootCA.pem" "$dir/verimap-test-ca.crt"
    echo "Created a mkcert certificate for $host in $dir."
    echo "Install $dir/verimap-test-ca.crt on the phone as a CA certificate (docs/demo-lan.md)."
  elif command -v openssl >/dev/null; then
    (
      umask 077
      openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj "/CN=VeriMap LAN $host" \
        -addext "subjectAltName=IP:$host" -addext "basicConstraints=critical,CA:FALSE" \
        -addext "extendedKeyUsage=serverAuth" \
        -keyout "$dir/lan-key.pem" -out "$dir/lan.pem" 2>/dev/null
    )
    echo "Created a self-signed certificate for $host in $dir (valid 30 days)."
    echo "The phone browser will warn once; see docs/demo-lan.md."
  else
    die "neither mkcert nor openssl is on PATH. See docs/demo-lan.md for manual steps."
  fi
  chmod 600 "$dir/lan-key.pem"
}

check_cert() {
  [[ -s $dir/lan.pem && -s $dir/lan-key.pem ]] || {
    echo "No certificate in $dir (lan.pem and lan-key.pem)." >&2
    die "create one with: just demo-lan-cert $host   (or follow docs/demo-lan.md)"
  }
  if command -v openssl >/dev/null; then
    openssl x509 -in "$dir/lan.pem" -noout -checkip "$host" 2>/dev/null | grep -q 'does match' ||
      die "$dir/lan.pem does not cover $host. Reissue it: just demo-lan-cert $host"
    openssl x509 -in "$dir/lan.pem" -noout -checkend 0 >/dev/null ||
      die "$dir/lan.pem has expired. Reissue it: just demo-lan-cert $host"
  fi
}

print_steps() {
  local base=https://$host:$port
  echo
  echo "Serving on $base only (not on every interface). Stop with Ctrl+C."
  if [[ $mode == live ]]; then
    echo "  Desktop viewer : $base/live.html   (open on this computer)"
    echo "  Phone camera   : $base/camera.html"
    echo "  Map app        : $base/"
    echo "  Docs           : $base/docs/"
    if [[ -n ${VERIMAP_GATEWAY_URL:-} ]]; then
      echo "  Gateway proxy  : $base/v1 -> $VERIMAP_GATEWAY_URL"
      echo "                   (start the gateway with --allow-origin $base)"
    fi
  else
    echo "  Phone map      : $base/"
    echo "  Pixel capture  : $base/pixel.html"
  fi
  echo
  echo "Trust the certificate before granting camera or location permissions:"
  if ! command -v openssl >/dev/null; then
    echo "  (openssl is not on PATH, so the certificate type is unknown.)"
    echo "  Self-signed: accept the browser warning once after comparing the fingerprint."
    echo "  Local CA: install the CA certificate on the phone. See docs/demo-lan.md."
  elif self_signed; then
    echo "  Self-signed: open $base/ on the phone, check that the certificate"
    echo "  fingerprint matches the one below, then accept the warning once"
    echo "  (Chrome/Vanadium: Advanced -> Proceed). iOS Safari: Show Details -> visit."
    openssl x509 -in "$dir/lan.pem" -noout -fingerprint -sha256 | sed 's/^/    /'
  else
    echo "  Local CA: install $dir/verimap-test-ca.crt on the phone"
    echo "  (Android: Settings -> Security -> Encryption & credentials -> Install a"
    echo "  certificate -> CA certificate; iOS: install the profile, then enable it in"
    echo "  Settings -> General -> About -> Certificate Trust Settings). Remove it after testing."
  fi
  echo "  GrapheneOS Vanadium: for live video allow local WebRTC (Settings -> Privacy"
  echo "  and security -> WebRTC IP handling policy) and the per-app Sensors permission."
  echo "  Same Wi-Fi, no client isolation or VPN. Plain http:// is not a secure context."
  echo
}

if [[ ${1:-} == --cert ]]; then
  [[ -n ${2:-} ]] || die "usage: just demo-lan-cert <ip>"
  make_cert "$2"
  exit
fi

mode=${2:-app}
[[ $mode == app || $mode == live ]] || die "mode must be 'app' or 'live', not '$mode'"
[[ $port =~ ^[0-9]{1,5}$ ]] && ((port >= 1 && port <= 65535)) || die "VERIMAP_LAN_PORT must be a port number"
resolve_host "${1:-}"
gateway=()
if [[ -n ${VERIMAP_GATEWAY_URL:-} ]]; then
  [[ $mode == live ]] ||
    die "VERIMAP_GATEWAY_URL needs live mode: just demo-lan <ip> live (docs/demo-lan.md)"
  [[ $VERIMAP_GATEWAY_URL =~ ^http://127\.0\.0\.1:[0-9]{1,5}$ ]] ||
    die "VERIMAP_GATEWAY_URL must look like http://127.0.0.1:8740 (a loopback gateway)"
  gateway=(--gateway "$VERIMAP_GATEWAY_URL")
fi
check_cert_dir
check_cert
if [[ $mode == app ]]; then
  [[ -s $root/web/dist/index.html ]] || die "run just build first"
else
  [[ -s $root/web/src/wasm/verimap_core_bg.wasm && -s $root/web/public/cesium/Cesium.js ]] ||
    die "run just build first"
fi
print_steps

if [[ $mode == app ]]; then
  cd "$root/web"
  export VERIMAP_LAN_PREVIEW=1 VERIMAP_LAN_IP=$host VERIMAP_LAN_PORT=$port VERIMAP_CERT_DIR=$dir
  exec node node_modules/vite/bin/vite.js preview
else
  exec node "$root/scripts/live-server.mjs" "$host" "$port" "$dir" "${gateway[@]}"
fi
