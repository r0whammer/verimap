#!/usr/bin/env bash
# Download the pinned, experimental live-depth assets (ADR 0004) into
# .cache/live-depth/ (gitignored). Every file is checked against a pinned
# SHA-256; a mismatch deletes the download and exits nonzero. Needs curl,
# tar and sha256sum, and Internet access once (~130 MB).
#
#   onnxruntime-web 1.31.1 (MIT) from the npm registry
#   onnx-community/depth-anything-v2-small, revision 4472b736 (Apache-2.0,
#   converted from depth-anything/Depth-Anything-V2-Small), fp32 ONNX
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
dest="$root/.cache/live-depth"
mkdir -p "$dest"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

ORT_VERSION=1.31.1
ORT_URL="https://registry.npmjs.org/onnxruntime-web/-/onnxruntime-web-$ORT_VERSION.tgz"
ORT_SHA256=bdccdb9fbb9ab537247c0c734e9b1d2b1b338b4f2a09faa58f0dc1cfa27c312c
MODEL_REV=4472b7362082ad9968fee890ca0f1e5aca36b93d
MODEL_URL="https://huggingface.co/onnx-community/depth-anything-v2-small/resolve/$MODEL_REV/onnx/model.onnx"
MODEL_SHA256=afb6a5c28f3b6bf1618c6e43f02073ef9dfdc70e937502d51603e57b0a1df10c

check() { # file expected-sha256
  local actual
  actual="$(sha256sum "$1" | cut -d' ' -f1)"
  if [ "$actual" != "$2" ]; then
    echo "SHA-256 mismatch for $1: expected $2, got $actual" >&2
    rm -f "$1"
    exit 1
  fi
}

declare -A ORT_FILES=(
  [ort.webgpu.min.mjs]=329cd956772397a1aedd668e911195d39afefb182f6fc14aafa4f08ac8d8f379
  [ort-wasm-simd-threaded.asyncify.mjs]=59cf781530e1a16df2a291d78798e3ec1152467edaec402d6f9599d85047c302
  [ort-wasm-simd-threaded.asyncify.wasm]=ca319e9539cd0f1e291cf56074760121eaf39650f5dbf84b6e52c07f4b2944ec
)

need_ort=0
for f in "${!ORT_FILES[@]}"; do
  [ -f "$dest/$f" ] && [ "$(sha256sum "$dest/$f" | cut -d' ' -f1)" = "${ORT_FILES[$f]}" ] || need_ort=1
done
if [ "$need_ort" = 1 ]; then
  echo "Fetching onnxruntime-web $ORT_VERSION"
  curl -fsSL --proto '=https' -o "$tmp/ort.tgz" "$ORT_URL"
  check "$tmp/ort.tgz" "$ORT_SHA256"
  tar -xzf "$tmp/ort.tgz" -C "$tmp" package/package.json \
    $(for f in "${!ORT_FILES[@]}"; do printf 'package/dist/%s ' "$f"; done)
  for f in "${!ORT_FILES[@]}"; do
    check "$tmp/package/dist/$f" "${ORT_FILES[$f]}"
    mv "$tmp/package/dist/$f" "$dest/$f"
  done
fi

model="$dest/depth-anything-v2-small.onnx"
if ! { [ -f "$model" ] && [ "$(sha256sum "$model" | cut -d' ' -f1)" = "$MODEL_SHA256" ]; }; then
  echo "Fetching Depth Anything V2 Small (ONNX, revision ${MODEL_REV:0:8})"
  curl -fsSL --proto '=https' -o "$tmp/model.onnx" "$MODEL_URL"
  check "$tmp/model.onnx" "$MODEL_SHA256"
  mv "$tmp/model.onnx" "$model"
fi

cat >"$dest/SOURCES.txt" <<EOF
onnxruntime-web $ORT_VERSION (MIT) $ORT_URL sha256 $ORT_SHA256
Depth Anything V2 Small ONNX (Apache-2.0) $MODEL_URL sha256 $MODEL_SHA256
EOF
echo "Live depth assets ready in $dest"
