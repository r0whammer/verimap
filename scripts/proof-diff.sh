#!/usr/bin/env bash
# Proof-regression gate: compare the working tree's proof inventory with a
# base revision (scripts/proof_inventory.py compare). Needs no Lean build: it
# reads the committed proofs/theorems.json on both sides, which `just audit`
# keeps equal to the compiled proofs.
#
#   scripts/proof-diff.sh [BASE]
#
# BASE defaults to $VERIMAP_PROOF_BASE, else the merge base with origin/main.
# CI passes the pull request's base commit (or the previous main commit on a
# push). Locally, with no base available, the comparison is skipped and says so.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

base="${1:-${VERIMAP_PROOF_BASE:-}}"
# A push that creates a branch reports an all-zero "before" commit.
[[ "$base" =~ ^0+$ ]] && base=""
if [[ -z "$base" ]]; then
  if base="$(git merge-base HEAD origin/main 2>/dev/null)"; then
    :
  else
    echo "proof-diff: SKIPPED: no base given and no origin/main to compare with" >&2
    exit 0
  fi
fi
exec python3 scripts/proof_inventory.py compare --base "$base"
