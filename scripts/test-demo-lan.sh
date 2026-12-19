#!/usr/bin/env bash
# Exercise scripts/demo-lan.sh and the HTTPS servers it starts, using an
# isolated HOME, a throwaway certificate and loopback only. Needs `just build`,
# OpenSSL and curl. VERIMAP_TEST_PORT picks the first of two ports (default 4421).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$root/web"
test -s dist/index.html || { echo 'Run just build first.' >&2; exit 1; }
port=${VERIMAP_TEST_PORT:-4421}
tmp=$(mktemp -d)
pids=()
trap 'for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"' EXIT
export HOME="$tmp"
unset VERIMAP_LAN_IP VERIMAP_CERT_DIR
dir="$HOME/.config/verimap"
# Hide any mkcert so the self-signed path is exercised deterministically.
mkdir "$tmp/bin"
for tool in openssl bash node awk grep sort sed tr mkdir chmod cp cat dirname realpath ip hostname; do
  if command -v "$tool" >/dev/null; then ln -s "$(command -v "$tool")" "$tmp/bin/$tool"; fi
done
script=(env PATH="$tmp/bin" bash "$root/scripts/demo-lan.sh")

refuses() { # expected-message args...
  local want=$1
  shift
  if "${script[@]}" "$@" >"$tmp/out" 2>&1; then
    echo "demo-lan.sh $* should have failed" >&2
    exit 1
  fi
  grep -q "$want" "$tmp/out" || { cat "$tmp/out" >&2; exit 1; }
}

# Host validation happens before any certificate or server work.
refuses 'Wildcard and public addresses are refused' 0.0.0.0
refuses 'Wildcard and public addresses are refused' 8.8.8.8
refuses 'Wildcard and public addresses are refused' 192.168.1.256
refuses 'Wildcard and public addresses are refused' 192.168.01.2
refuses "mode must be 'app' or 'live'" 127.0.0.1 other
# The gateway proxy is live-mode only and forwards only to loopback.
VERIMAP_GATEWAY_URL=http://127.0.0.1:8740 refuses 'needs live mode' 127.0.0.1 app
VERIMAP_GATEWAY_URL=http://10.0.0.2:8740 refuses 'a loopback gateway' 127.0.0.1 live
refuses 'No certificate in' 127.0.0.1
VERIMAP_CERT_DIR="$root/target/demo-lan-test" refuses 'inside the repository' --cert 127.0.0.1
test ! -e "$root/target/demo-lan-test"

"${script[@]}" --cert 127.0.0.1 >"$tmp/out"
grep -q 'self-signed certificate for 127.0.0.1' "$tmp/out"
[[ $(stat -c %a "$dir") == 700 && $(stat -c %a "$dir/lan-key.pem") == 600 ]]
refuses 'does not cover 10.0.0.1' 10.0.0.1

# The Vite preview still refuses a wildcard bind on its own.
if VERIMAP_LAN_PREVIEW=1 VERIMAP_LAN_IP=0.0.0.0 node --input-type=module -e \
  'import { resolveConfig } from "vite"; await resolveConfig({}, "serve")' >"$tmp/invalid" 2>&1; then
  exit 1
fi
grep -q 'Set VERIMAP_LAN_IP' "$tmp/invalid"

request=(curl -s --noproxy '*' --cacert "$dir/lan.pem" -o /dev/null -w '%{http_code}')
wait_for() { # url log
  for _ in {1..80}; do
    kill -0 "${pids[-1]}" 2>/dev/null || { cat "$2"; exit 1; }
    [[ $("${request[@]}" "$1") == 200 ]] && return
    sleep 0.25
  done
  cat "$2"
  exit 1
}

VERIMAP_LAN_PORT=$port "${script[@]}" 127.0.0.1 app >"$tmp/app" 2>&1 &
pids+=($!)
url=https://127.0.0.1:$port
wait_for "$url/" "$tmp/app"
grep -q "Phone map      : $url/" "$tmp/app"
grep -q 'Self-signed: open' "$tmp/app"
grep -qi 'sha256 Fingerprint=' "$tmp/app"
[[ $("${request[@]}" --http1.1 -H "Origin: $url" "$url/") == 200 ]]
[[ $("${request[@]}" -H 'Origin: https://example.org' "$url/") == 403 ]]
[[ $("${request[@]}" -H 'Host: example.org' "$url/") == 403 ]]

if [[ -s src/wasm/verimap_core_bg.wasm && -s public/cesium/Cesium.js ]]; then
  live=$((port + 1))
  VERIMAP_LAN_PORT=$live "${script[@]}" 127.0.0.1 live >"$tmp/live" 2>&1 &
  pids+=($!)
  wait_for "https://127.0.0.1:$live/live.html" "$tmp/live"
  grep -q "Phone camera   : https://127.0.0.1:$live/camera.html" "$tmp/live"
  [[ $("${request[@]}" -H 'Host: example.org' "https://127.0.0.1:$live/live.html") == 403 ]]
  echo 'Live server served /live.html and rejected a foreign Host.'
fi
echo 'demo-lan.sh refused wildcard/public/out-of-cert hosts and in-repo certificates;'
echo 'the HTTPS preview accepted same-origin and rejected foreign Origin and Host.'
