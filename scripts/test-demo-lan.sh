#!/usr/bin/env bash
# Exercise scripts/demo-lan.sh and the HTTPS server it starts, using an
# isolated HOME, a throwaway certificate and loopback only. Needs `just build`,
# OpenSSL and curl. VERIMAP_TEST_PORT picks the port (default 4421).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
test -s "$root/web/public/cesium/Cesium.js" || { echo 'Run just build first.' >&2; exit 1; }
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
refuses 'usage: just demo-lan' 127.0.0.1 other
refuses 'No certificate in' 127.0.0.1
VERIMAP_CERT_DIR="$root/target/demo-lan-test" refuses 'inside the repository' --cert 127.0.0.1
test ! -e "$root/target/demo-lan-test"

"${script[@]}" --cert 127.0.0.1 >"$tmp/out"
grep -q 'self-signed certificate for 127.0.0.1' "$tmp/out"
[[ $(stat -c %a "$dir") == 700 && $(stat -c %a "$dir/lan-key.pem") == 600 ]]
refuses 'does not cover 10.0.0.1' 10.0.0.1

# The server still refuses a wildcard bind on its own.
if node "$root/scripts/live-server.mjs" 0.0.0.0 "$port" "$dir" >"$tmp/invalid" 2>&1; then
  exit 1
fi
grep -q 'PRIVATE_IPV4' "$tmp/invalid"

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

VERIMAP_LAN_PORT=$port "${script[@]}" 127.0.0.1 >"$tmp/live" 2>&1 &
pids+=($!)
url=https://127.0.0.1:$port
wait_for "$url/live.html" "$tmp/live"
grep -q "Phone camera   : $url/camera.html" "$tmp/live"
grep -q 'Self-signed: open' "$tmp/live"
grep -qi 'sha256 Fingerprint=' "$tmp/live"
[[ $("${request[@]}" -H 'Host: example.org' "$url/live.html") == 403 ]]
signal=(-X POST -H 'Content-Type: application/json' -d '{"action":"create"}')
[[ $("${request[@]}" "${signal[@]}" -H "Origin: $url" "$url/signal") == 200 ]]
[[ $("${request[@]}" "${signal[@]}" -H 'Origin: https://example.org' "$url/signal") == 403 ]]
echo 'demo-lan.sh refused wildcard/public/out-of-cert hosts and in-repo certificates;'
echo 'the live server served its pages and rejected a foreign Origin and Host.'
