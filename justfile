# VeriMap task runner. Run `just` to list recipes.
# Every recipe expects the `nix develop` shell (direnv can activate it on `cd`).
# Recipes appear as their components land; README.md lists what is not yet
# available.

set shell := ["bash", "-euo", "pipefail", "-c"]

# Identifies the UI and WASM bundle in the worker handshake.
export VERIMAP_BUILD_ID := `git describe --always --dirty --abbrev=12 2>/dev/null || echo dev`

# List available recipes
default:
    @just --list

# Serve a durable scene on loopback. Keep the journal outside build outputs.
gateway db="verimap.sqlite3":
    cargo run --locked -p verimap-gateway -- --db {{quote(db)}}

# Run the ten-minute reference workload in an isolated build; writes
# docs/benchmarks/<date>-<device>-reference.json (docs/benchmarks/README.md)
bench: bench-build
    cd web && node scripts/bench.mjs

# Fifteen-second smoke run of the same workload into target/bench/
bench-smoke: bench-build
    cd web && BENCH_SECONDS=15 BENCH_OUT=../target/bench node scripts/bench.mjs

# Bundle sizes and cold, throttled and cached load times of the production
# build; writes target/bench/<date>-<device>-load-<label>.json
# (docs/benchmarks/README.md, "Bundle size and load time")
bench-load: build
    cd web && node scripts/measure-load.mjs

# Build the instrumented bench bundle into web/node_modules/.bench
bench-build: web-install wasm
    cd web && node scripts/copy-cesium.mjs && pnpm exec vite build --mode bench --outDir node_modules/.bench

# Format Rust, Nix, and web sources in place
fmt: web-install
    cargo fmt --all
    nixfmt flake.nix
    cd web && pnpm run fmt

# Check formatting without changing files
fmt-check: web-install
    cargo fmt --all -- --check
    nixfmt --check flake.nix
    cd web && pnpm run fmt-check

# Clippy (native and wasm32) and TypeScript type checks plus ESLint
lint: wasm
    cargo clippy --workspace --all-targets --all-features -- -D warnings
    cargo clippy -p verimap-wasm --target wasm32-unknown-unknown -- -D warnings
    cd web && pnpm run typecheck && pnpm run lint

# Print the seed before running bounded properties and example tests
rust-test:
    #!/usr/bin/env bash
    set -euo pipefail
    export PROPTEST_RNG_SEED="${PROPTEST_RNG_SEED:-$(date +%s)}"
    echo "PROPTEST_RNG_SEED=$PROPTEST_RNG_SEED"
    cargo test --locked --workspace --all-features

# Require every kernel comparison mutant to be caught
mutations:
    python3 scripts/mutations.py

# Deterministic Rust and web unit/integration tests
test: web-install chunk-replay live-replay live-recording test-room
    just rust-test
    cd web && pnpm run test

# Compare live and replayed WASM state with native fixtures in headless Chromium
test-wasm: web-install wasm
    cd web && node scripts/test-wasm.mjs
    cd web && node scripts/test-walk-replay.mjs
    cd web && node scripts/test-replay-walks.mjs

# Rust and pure-web coverage, unit tests and combined (docs/coverage.md).
# Fails on an uncovered production line that is not allowlisted, new code
# not covered by unit tests, an omitted file, a stale or unexplained entry in
# scripts/coverage-scope.json, or pure web code below 100% lines/branches.
# COVERAGE_BASE=<rev> sets the comparison base (default: origin/main).
coverage: web-install
    bash scripts/coverage.sh

# Compare scripts/coverage-scope.json with the base revision. Expanded
# exclusions fail unless VERIMAP_COVERAGE_SCOPE_APPROVED=1 (in CI: the
# coverage-scope-approved PR label).
coverage-scope:
    python3 scripts/coverage_gate.py scope

# Install web dependencies exactly as locked (pnpm-lock.yaml)
web-install:
    cd web && pnpm install --frozen-lockfile --prefer-offline --reporter=silent

# Build the core for the browser: web/src/wasm/verimap_core{.js,_bg.wasm}
wasm:
    cargo build -p verimap-wasm --target wasm32-unknown-unknown --release
    wasm-bindgen --target web --out-dir web/src/wasm --out-name verimap_core \
      target/wasm32-unknown-unknown/release/verimap_wasm.wasm

# Regenerate protocol schemas (schemas/) and TypeScript types (web/src/generated/)
gen: web-install
    cargo run -q -p verimap-protocol --bin verimap-schemas -- schemas
    cd web && node scripts/gen-types.mjs ../schemas src/generated

# Local web demo on http://127.0.0.1:5173 (loopback only); rebuilds WASM on Rust changes
dev: web-install wasm
    #!/usr/bin/env bash
    set -euo pipefail
    watchexec --watch crates --exts rs,toml --postpone --debounce 500ms -- just wasm &
    watcher=$!
    trap 'kill $watcher 2>/dev/null || true' EXIT
    cd web && pnpm run dev

# Production build of the web client into web/dist
build: web-install wasm
    cd web && pnpm run build

# HTTPS on one private address for phones (docs/demo-lan.md). host: an IPv4
# address, else $VERIMAP_LAN_IP, else the only private address (printed).
# mode: app (built map, /pixel.html) or live (/live.html + /camera.html).
demo-lan host="" mode="app": build
    scripts/demo-lan.sh "{{ host }}" "{{ mode }}"

# Guided phone test served from Windows itself, for WSL's NAT network
# (docs/phone-test.md). Needs a finished `just build`, not the Nix shell.
phone-test ip="":
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/phone-test.ps1 {{ if ip == "" { "" } else { "-Ip " + quote(ip) } }}

# Check the built map app on a phone plugged into this Windows computer
# (docs/phone-check.md). Needs a finished `just build`, not the Nix shell.
phone-check browser="app.vanadium.browser":
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/phone-check.ps1 -Browser {{ quote(browser) }}

# Run the guided camera test by itself on a phone plugged into this Windows
# computer (docs/phone-check.md). The phone must be on the same Wi-Fi.
phone-camera-check browser="app.vanadium.browser":
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/phone-check.ps1 -Camera -Browser {{ quote(browser) }}

# Replay every saved phone test through odometry and the map core, and compare
# with its baseline, on Windows (docs/replay-walks.md). Needs `just build`.
replay-walks *options:
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/replay-walks.ps1 {{ options }}

# Create the demo-lan certificate for host outside the repository
# (~/.config/verimap): mkcert if installed, else self-signed with openssl
demo-lan-cert host:
    scripts/demo-lan.sh --cert "{{ host }}"

# Browser end-to-end tests (desktop and mobile emulation) against a production build.
# The shared-scene test starts target/debug/verimap-gateway on its own port.
# projects: some of the Playwright projects, e.g. desktop-firefox (default: all)
e2e *projects: build
    cargo build --locked -p verimap-gateway
    cd web && verimap-xvfb pnpm run e2e {{ prepend("--project=", projects) }}

# Check that exact-match tool pairs agree: web (wasm-bindgen, Playwright)
# and proofs (Lean, Aeneas, Rust); default: both
toolchain-check *parts:
    scripts/toolchain-check.sh {{ parts }}

# Pin proofs/ to the Aeneas revision in flake.lock (only after an Aeneas upgrade)
init-proofs: _nix
    scripts/init-proofs.sh

# Extract verimap-kernel to LLBC with Charon (target/verimap_kernel.llbc)
extract: _nix
    charon cargo --preset=aeneas --dest-file=target/verimap_kernel.llbc -- -p verimap-kernel

# Regenerate the Lean model (proofs/VeriMap/Code) from fresh LLBC
translate: _nix
    scripts/translate.sh

# Build the Lean project, checking every proof imported by proofs/VeriMap.lean
proofs: _proofs-ready
    cd proofs && lake build

# Fetch Mathlib's prebuilt cache (first setup, or after a lake-manifest change)
proofs-cache: _proofs-ready
    cd proofs && lake exe cache get

# Lake build, then fail on unimported proof modules, placeholders, or
# theorems that depend on axioms beyond propext/Classical.choice/Quot.sound.
# Then check proofs/inventory.toml: every public kernel function covered,
# theorems present in the fresh audit and about the generated symbols,
# proofs/theorems.json current, and the docs/verification.md table current.
audit: proofs
    scripts/audit.sh
    python3 scripts/proof_inventory.py check --audit target/proof-audit.json
    scripts/check-badges.sh proofs lean

# Refresh proofs/theorems.json and the docs/verification.md table after a
# proof or inventory change; review the statement diff before committing
proof-inventory: proofs
    scripts/audit.sh
    python3 scripts/proof_inventory.py write --audit target/proof-audit.json

# Fail on unreviewed proof regressions against BASE (default: merge base with
# origin/main): deleted or downgraded checked properties, dropped theorems,
# changed statements, new assumptions, axioms, or exemptions
proof-diff base="":
    scripts/proof-diff.sh {{ base }}

# Negative and positive fixtures for the proof inventory and regression gate
proof-gate-test:
    python3 scripts/proof_inventory_test.py

# Fail if committed generated output is stale, modified, missing, or untracked:
# model (Lean) and schemas (with their TypeScript types); default: both
check-generated *parts:
    scripts/check-generated.sh {{ parts }}

# Tests for the CI scripts and the rules the workflows must follow (docs/ci.md)
ci-test:
    python3 scripts/ci_test.py

# Build the guide and searchable source reference for every workspace library
docs:
    mdbook build guide
    RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --locked --workspace --lib --no-deps --document-private-items --target-dir target/reference
    cp -R target/reference/doc/. target/guide/api

# Validate the guide and its links into the generated reference
docs-check: docs
    python3 scripts/check_guide.py
    node web/scripts/test-site-unit.mjs

# All available required checks
verify: toolchain-check ci-test docs-check fmt-check lint test test-wasm mutations coverage coverage-scope proof-gate-test check-generated audit proof-diff e2e

# Remove build output (keeps committed generated files and node_modules)
clean:
    cargo clean
    rm -rf web/dist web/src/wasm web/public/cesium web/test-results web/playwright-report

[private]
_nix:
    @test -n "${AENEAS_SOURCE:-}" || { echo "run inside nix develop (or allow direnv)"; exit 1; }

[private]
_proofs-ready: _nix
    @test -f proofs/lakefile.toml || { echo "proofs/ not set up; run: just init-proofs"; exit 1; }

# Compare hashes after creation, replacement, and deletion of a surface chunk.
chunk-replay:
    #!/usr/bin/env bash
    set -euo pipefail
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    cargo run -q -p verimap-wasm --example chunk_replay > "$tmp/native"
    cargo build -p verimap-wasm --target wasm32-unknown-unknown --example chunk_replay
    wasm-bindgen --target nodejs --out-dir "$tmp" target/wasm32-unknown-unknown/debug/examples/chunk_replay.wasm
    node -e 'console.log(require(process.argv[1]).chunk_hashes())' "$tmp/chunk_replay.js" > "$tmp/wasm"
    diff -u "$tmp/native" "$tmp/wasm"

# Compare live phone-sensor fixture outcomes from native Rust and Node-hosted
# WASM with fixtures/live-sensors-v1/expected.json.
live-replay:
    #!/usr/bin/env bash
    set -euo pipefail
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    cargo run -q -p verimap-wasm --example live_replay > "$tmp/native"
    cargo build -p verimap-wasm --target wasm32-unknown-unknown --example live_replay
    wasm-bindgen --target nodejs --out-dir "$tmp" target/wasm32-unknown-unknown/debug/examples/live_replay.wasm
    node -e 'console.log(require(process.argv[1]).live_outcomes())' "$tmp/live_replay.js" > "$tmp/wasm"
    diff -u "$tmp/native" "$tmp/wasm"
    python3 -c 'import json,sys; a,b=(json.load(open(p)) for p in sys.argv[1:]); sys.exit(a!=b)' "$tmp/native" fixtures/live-sensors-v1/expected.json

# Replay the synthetic live recording natively with both anchor policies
# (each replays twice and fails unless the results match), then run the
# browser recorder's format tests (docs/live-recording.md).
live-recording:
    cargo run -q -p verimap-sim --example live_recording -- fixtures/live-recording-v1/walk.jsonl > /dev/null
    cargo run -q -p verimap-sim --example live_recording -- fixtures/live-recording-v1/walk.jsonl --local > /dev/null
    node web/scripts/test-live-record-unit.mjs

# Render the computer-generated test room with its exact answers into
# target/test-room/<size>. size: small (under 2 minutes) or full (for real
# reconstructions). Options: crates/verimap-testroom/README.md
test-room size="small" *options:
    cargo run --locked --release -p verimap-testroom -- {{ quote(size) }} {{ quote("target/test-room/" + size) }} {{ options }}

# Time one update of the surface coverage map for typical depth image sizes
# (crates/verimap-coverage/README.md).
surface-coverage-bench:
    cargo run --release --locked -p verimap-coverage --example coverage_bench

# Build a 3D scan from a phone video or a folder of pictures with the graphics
# card of this Windows computer (crates/verimap-scan-build/README.md). Run it
# from WSL or Git Bash, not from the Nix shell.
[positional-arguments]
scan recording *options:
    @convert=cygpath; if command -v wslpath > /dev/null; then convert=wslpath; fi; \
    recording="$("$convert" -wa "$1")"; shift; \
    cargo.exe run --quiet --locked --release --target-dir target/windows -p verimap-scan-build -- "$recording" "$@"
