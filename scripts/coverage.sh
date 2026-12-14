#!/usr/bin/env bash
# Coverage of production Rust and the pure web modules, reported for unit
# tests and for the combined run, then gated by scripts/coverage_gate.py
# against scripts/coverage-scope.json. Run inside `nix develop` (the Rust
# sysroot must include llvm-tools). docs/coverage.md explains the rules.
#
#   COVERAGE_BASE=<rev>   compare new lines and scope with this revision
#                         (default: merge base with origin/main, if present)
#   COVERAGE_REQUIRE_BASE=1  fail instead of skipping the new-line check
#
# Outputs in target/coverage/: rust-unit.lcov, rust-all.lcov, web/lcov.info,
# summary.md (also appended to $GITHUB_STEP_SUMMARY in CI), and gate.txt.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

# The gate's own regression fixtures run first: a broken gate must not pass.
python3 scripts/coverage_gate_test.py

host="$(rustc -vV | sed -n 's/^host: //p')"
llvm_bin="$(rustc --print sysroot)/lib/rustlib/$host/bin"
profdata="$llvm_bin/llvm-profdata"
cov="$llvm_bin/llvm-cov"
if [[ ! -x "$profdata" || ! -x "$cov" ]]; then
  echo "coverage: llvm-profdata/llvm-cov not in $llvm_bin." >&2
  echo "coverage: the dev shell's rustToolchain must include the llvm-tools component." >&2
  exit 1
fi

outdir="$root/target/coverage"
rm -rf "$outdir"
mkdir -p "$outdir/unit" "$outdir/integration"
export CARGO_TARGET_DIR="$root/target/coverage-build"
# Branch instrumentation is a nightly option (`-Z coverage-options=branch`);
# docs/coverage.md lists the constructs it covers on the pinned toolchain.
export RUSTFLAGS="-C instrument-coverage -Z coverage-options=branch ${RUSTFLAGS:-}"
# Instrumented build scripts and proc macros run during compilation; keep
# their profiles out of the work tree and out of the measurement.
export LLVM_PROFILE_FILE="$outdir/build/%m_%p.profraw"
cargo_args=(--workspace --all-features)

# Instrumented executables come from cargo itself, listed with exactly the
# arguments of the run that follows: a different target selection can
# rebuild a binary (with a new crate hash) after its profile was written.
executables() {
  cargo test "${cargo_args[@]}" "$@" --no-run --message-format=json \
    | jq -r 'select(.reason == "compiler-artifact" and .executable != null) | .executable' \
    | sort -u
}

# Unit tests: the #[cfg(test)] harnesses of lib and bin targets.
mapfile -t unit_objs < <(executables --lib --bins)
LLVM_PROFILE_FILE="$outdir/unit/%m_%p.profraw" cargo test "${cargo_args[@]}" --lib --bins
# Integration tests: crates/*/tests/*.rs, and any binary they run.
mapfile -t int_objs < <(executables --test '*')
LLVM_PROFILE_FILE="$outdir/integration/%m_%p.profraw" cargo test "${cargo_args[@]}" --test '*'
if [[ ${#unit_objs[@]} -eq 0 || ${#int_objs[@]} -eq 0 ]]; then
  echo "coverage: cargo reported no test executables" >&2
  exit 1
fi
mapfile -t all_objs < <(printf '%s\n' "${unit_objs[@]}" "${int_objs[@]}" | sort -u)

shopt -s nullglob
unit_raw=("$outdir"/unit/*.profraw)
int_raw=("$outdir"/integration/*.profraw)
shopt -u nullglob
if [[ ${#unit_raw[@]} -eq 0 ]]; then
  echo "coverage: unit tests wrote no profiles" >&2
  exit 1
fi
"$profdata" merge -sparse "${unit_raw[@]}" -o "$outdir/unit.profdata"
"$profdata" merge -sparse "${unit_raw[@]}" "${int_raw[@]}" -o "$outdir/all.profdata"

export_lcov() {
  local profile="$1"
  shift
  local objs=()
  for b in "$@"; do
    objs+=(--object "$b")
  done
  "$cov" export "${objs[@]}" --instr-profile="$profile" --format=lcov \
    --ignore-filename-regex='(/rustc/|/\.?cargo/(registry|git)/|/nix/store/)'
}
export_lcov "$outdir/unit.profdata" "${unit_objs[@]}" > "$outdir/rust-unit.lcov"
export_lcov "$outdir/all.profdata" "${all_objs[@]}" > "$outdir/rust-all.lcov"

(cd web && pnpm exec vitest run --coverage)

gate_args=(gate --rust-unit "$outdir/rust-unit.lcov" --rust-all "$outdir/rust-all.lcov"
  --web "$outdir/web/lcov.info" --summary "$outdir/summary.md" --totals "$outdir/gate.txt")
if [[ "${COVERAGE_REQUIRE_BASE:-0}" == 1 ]]; then
  gate_args+=(--require-base)
fi
status=0
python3 scripts/coverage_gate.py "${gate_args[@]}" || status=$?
if [[ -n "${GITHUB_STEP_SUMMARY:-}" && -f "$outdir/summary.md" ]]; then
  cat "$outdir/summary.md" >> "$GITHUB_STEP_SUMMARY"
fi
if [[ $status -ne 0 ]]; then
  echo "coverage: details in $outdir/summary.md" >&2
  exit "$status"
fi

scripts/check-badges.sh coverage
