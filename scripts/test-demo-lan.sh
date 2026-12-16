#!/usr/bin/env bash
# Exercise the HTTPS preview using an isolated key and loopback only.
set -euo pipefail
cd "$(dirname "$0")/../web"
test -s dist/index.html || { echo 'Run just build first.' >&2; exit 1; }
export VERIMAP_LAN_PREVIEW=1
tmp=$(mktemp -d)
trap 'if [[ -n "${pid:-}" ]]; then kill "$pid" 2>/dev/null || true; fi; rm -rf "$tmp"' EXIT
export HOME="$tmp"
dir="$HOME/.config/verimap"
mkdir -p "$dir"
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=localhost \
  -addext subjectAltName=IP:127.0.0.1 -out "$dir/lan.pem" -keyout "$dir/lan-key.pem" 2>/dev/null
vite=(node node_modules/vite/bin/vite.js preview)
if VERIMAP_LAN_IP=0.0.0.0 node --input-type=module -e \
  'import { resolveConfig } from "vite"; await resolveConfig({}, "serve")' >"$tmp/invalid" 2>&1; then
  exit 1
fi
grep -q 'Set VERIMAP_LAN_IP' "$tmp/invalid"
VERIMAP_LAN_IP=127.0.0.1 "${vite[@]}" >"$tmp/log" 2>&1 &
pid=$!
url=https://127.0.0.1:4173
request=(curl -s --noproxy '*' --cacert "$dir/lan.pem" -o /dev/null -w '%{http_code}')
for _ in {1..60}; do
  kill -0 "$pid" 2>/dev/null || { cat "$tmp/log"; exit 1; }
  if [[ $("${request[@]}" "$url/") == 200 ]]; then break; fi
  sleep 0.25
done
[[ $("${request[@]}" "$url/") == 200 ]]
[[ $("${request[@]}" --http1.1 -H "Origin: $url" "$url/") == 200 ]]
[[ $("${request[@]}" -H 'Origin: https://example.org' "$url/") == 403 ]]
[[ $("${request[@]}" -H 'Host: example.org' "$url/") == 403 ]]
echo 'HTTPS preview accepted same-origin and rejected foreign Origin and Host.'
