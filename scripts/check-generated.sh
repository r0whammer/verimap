#!/usr/bin/env bash
# Fail if any committed generated output is stale, hand-modified, missing,
# extra, or untracked. Each generator writes into a fresh temporary
# directory, and the complete file set is compared with the working tree
# (`diff -r` reports changed files and files present on only one side).
# Run inside `nix develop`.
#
#   scripts/check-generated.sh [model] [schemas]
#
# Checks both parts by default. CI checks each in the shell that has its tools.
set -euo pipefail
[ $# -gt 0 ] || set -- model schemas

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0

compare() { # compare <committed dir> <fresh dir> <how to regenerate>
  if ! diff -r "$1" "$2"; then
    echo "check-generated: $1 differs from fresh output; run: $3"
    status=1
  fi
  local untracked
  untracked="$(git ls-files --others --exclude-standard -- "$1")"
  if [ -n "$untracked" ]; then
    echo "check-generated: untracked generated files (commit them):"
    echo "$untracked"
    status=1
  fi
}

check_model() {
  scripts/translate.sh "$tmp/proofs"
  compare proofs/VeriMap/Code "$tmp/proofs/VeriMap/Code" "just translate"
}

check_schemas() {
  cargo run -q -p verimap-protocol --bin verimap-schemas -- "$tmp/schemas"
  compare schemas "$tmp/schemas" "just gen"
  (cd web && node scripts/gen-types.mjs "$tmp/schemas" "$tmp/generated")
  compare web/src/generated "$tmp/generated" "just gen"
}

for part in "$@"; do
  case "$part" in
    model) check_model ;;
    schemas) check_schemas ;;
    *)
      echo "check-generated: unknown part $part" >&2
      exit 2
      ;;
  esac
done

exit "$status"
