#!/usr/bin/env bash
# Exact-match tool pairs (docs/adr/0001-toolchain.md). Run inside `nix develop`.
#
#   scripts/toolchain-check.sh [web] [proofs]
#
# Checks both parts by default. CI checks each in the shell that has its tools.
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# -gt 0 ] || set -- web proofs
status=0

check() { # check <what> <expected> <actual>
  if [ "$2" != "$3" ]; then
    echo "toolchain-check: $1: expected $2, found $3"
    status=1
  fi
}

check_web() {
  crate="$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' Cargo.lock)"
  check "wasm-bindgen crate (Cargo.lock) vs wasm-bindgen-cli" "$VERIMAP_WASM_BINDGEN_VERSION" "$crate"
  check "wasm-bindgen-cli on PATH" "wasm-bindgen $VERIMAP_WASM_BINDGEN_VERSION" "$(wasm-bindgen --version)"

  playwright="$(jq -r '.devDependencies["@playwright/test"]' web/package.json)"
  check "@playwright/test (web/package.json) vs Nix playwright-driver" "$VERIMAP_PLAYWRIGHT_VERSION" "$playwright"
}

check_proofs() {
  check "proofs/lean-toolchain vs Aeneas" "$(cat "$AENEAS_SOURCE/backends/lean/lean-toolchain")" "$(cat proofs/lean-toolchain)"
  lake_rev="$(sed -n 's/^rev = "\(.*\)"$/\1/p' proofs/lakefile.toml)"
  check "proofs/lakefile.toml Aeneas rev vs flake.lock" "$AENEAS_REV" "$lake_rev"
  manifest_rev="$(jq -r '.packages[] | select(.name == "aeneas") | .rev' proofs/lake-manifest.json)"
  check "proofs/lake-manifest.json Aeneas rev vs flake.lock" "$AENEAS_REV" "$manifest_rev"
  # Charon brings its own copy of Rust; CI's proofs shell has no other.
  if command -v rustc > /dev/null; then
    check "rustc on PATH vs Charon's" "$("$(charon toolchain-path)/bin/rustc" -vV)" "$(rustc -vV)"
  fi
}

for part in "$@"; do
  case "$part" in
    web) check_web ;;
    proofs) check_proofs ;;
    *)
      echo "toolchain-check: unknown part $part" >&2
      exit 2
      ;;
  esac
done

[ "$status" -eq 0 ] && echo "toolchain-check: ok ($*)"
exit "$status"
