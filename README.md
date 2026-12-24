# VeriMap

[![CI](https://github.com/r0whammer/verimap/actions/workflows/verify.yml/badge.svg)](https://github.com/r0whammer/verimap/actions/workflows/verify.yml)
[![line coverage](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/r0whammer/verimap/main/docs/badges/coverage.json)](docs/status.md)
[![kernel proofs](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/r0whammer/verimap/main/docs/badges/proofs.json)](docs/verification.md)
[![Lean](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/r0whammer/verimap/main/docs/badges/lean.json)](proofs/lean-toolchain)
[![license](https://img.shields.io/github/license/r0whammer/verimap)](LICENSE)

Interactive 2D/3D mapping with incremental, sensor-driven updates. An
operator explores a scene, inspects detected entities, edits annotations and
map geometry, and sees what changed, when, and why. The intended real-world
path is a phone camera (recorded or streamed) plus GPS and motion telemetry;
LiDAR is deferred. The first target is a hardware-free proof of concept:
deterministic simulation and recorded-data replay in the browser, on
desktops and touchscreen phones.

The [recorded phone replay guide](docs/phone-replay.md) includes a
synthetic video sidecar, calibrated pose and depth products, and a Rust
test that shows how successive exposures grow the scene.

- **Rust** holds the domain behavior: validation, update policies, scene
  state, and simulation. The browser runs it as WebAssembly in a Web Worker.
- **Charon → Aeneas → Lean 4** check selected properties of a small Rust
  kernel (`crates/verimap-kernel`) against a model regenerated from the
  production source.
- **React + CesiumJS** handle presentation only, with one engine for 2D and
  3D.
- **Nix flakes** pin the toolchain.

The CI badge is the verify workflow. The coverage, kernel-proof, and Lean
badges read [`docs/badges/`](docs/badges/). `just coverage` fails if the
coverage message is not the measured production-Rust line percentage, and
`just audit` fails if the proof message is not `M/N`, where M of the
kernel's N public functions have a checked property in
[`proofs/inventory.toml`](proofs/inventory.toml), or if the Lean message is not the pin in
[`proofs/lean-toolchain`](proofs/lean-toolchain). No external coverage
service is configured; each CI run writes a coverage summary (unit and
combined coverage, uncovered locations, scope changes, and exceptions) to
its job summary. See [`docs/coverage.md`](docs/coverage.md).

This is early work. [`docs/status.md`](docs/status.md) is the only place that
records what works. [`CLAUDE.md`](CLAUDE.md) is the specification, not a list
of features. [`docs/verification.md`](docs/verification.md) lists exactly
what has been proved and what each proof assumes.

<p>
  <img src="guide/src/images/demo-desktop.png" width="620" alt="VeriMap in a desktop browser: a 3D view of the synthetic site with a selected vehicle track, an operator marker labelled Gate A, and the playback timeline; the sidebar shows the track's status, confidence, position, 1σ uncertainty, source, and observation history.">
  <img src="guide/src/images/demo-phone.png" width="190" alt="VeriMap at phone size: the same 3D scene above the playback timeline, with the track details in a bottom sheet.">
</p>

The bundled synthetic site after about 30 s of simulated scene time. The
`trk:1` vehicle track is selected, showing its confidence, 1σ uncertainty,
provenance, and observation history, with an operator marker beside it.
All data is simulated. Both images come from the production build in
headless Chromium with software WebGL. The phone image uses Chromium's
Pixel 7 emulation, not a real device.

## Operator and developer guide

Follow the [guided demo](guide/src/start.md) or browse the [chapters](guide/src/SUMMARY.md).
Inside the Nix shell, run `just docs` and open `target/guide/index.html`.
Run `just docs-check` for the same local link, image and public API
documentation checks as CI. See [Contribute](guide/src/contribute.md) for scope.

## Requirements

- Linux (NixOS or another distribution) or Linux under WSL2. No other
  development platform has been verified.
- Nix with flakes enabled (`experimental-features = nix-command flakes`).
- Optional: [direnv](https://direnv.net/) to enter the shell on `cd`
  (`.envrc` is provided; run `direnv allow` once).
- On a multi-user Nix daemon, add this to the daemon's `nix.conf` and
  restart it. `http2` and the cache public key are restricted: an untrusted
  user cannot set them from the flake, and without them a cache resume can
  fail the shell while Charon is built from source. See
  [ADR 0001](docs/adr/0001-toolchain.md). CI writes the same lines into the
  runner's `nix.conf`.

  ```
  http2 = false
  fallback = true
  extra-substituters = https://hacl.cachix.org
  extra-trusted-public-keys = hacl.cachix.org-1:FzsZ2xsByOwKwIWNPII7yMOelJNDZ12mDAj3d1eGX0c=
  ```

Using the app needs only a current browser; it does not need Nix.

## First run

```sh
nix develop --accept-flake-config   # or: direnv allow
just proofs-cache                    # once: fetch Mathlib's prebuilt Lean cache
just dev                             # http://127.0.0.1:5173
```

The first run downloads, at the pinned versions:

| Tool | Fetches | Pinned by |
| --- | --- | --- |
| Nix | nixpkgs, Aeneas/Charon sources, the Rust nightly, Node, pnpm, Playwright's Chromium, Firefox and WebKit | `flake.lock` |
| Cargo | crates from crates.io | `Cargo.lock` |
| pnpm | packages from the npm registry | `web/pnpm-lock.yaml` |
| elan | the Lean toolchain from GitHub releases | `proofs/lean-toolchain` |
| Lake | Aeneas's Lean library, Mathlib, and its dependencies from GitHub; Mathlib's build cache | `proofs/lake-manifest.json` |

Lake builds Aeneas's Lean library locally on the first `just proofs`. Nix
builds Aeneas itself if no cache has it. Pinned downloads are not the same as
a fully offline or fully Nix-built toolchain. Development without network
access after these fetches has not been tested yet.

The default scene makes no network requests: no Cesium ion, geocoder, CDN,
imagery service, or telemetry. Cesium's static assets are copied from
`node_modules` into the build.

## Offline demo

Open the production build over HTTPS or loopback and wait for the Offline
status in the details panel before disconnecting. A phone needs trusted
HTTPS on the LAN. See [offline setup and updates](docs/offline.md).

## Commands

Run inside `nix develop`. Run `just` to list recipes.

| Command | What it does | Available |
| --- | --- | --- |
| `just dev` | Build the WASM core, serve the web demo on 127.0.0.1:5173, and rebuild WASM when Rust changes | yes |
| `just build` | Production build into `web/dist` | yes |
| `just demo-lan [ip] [app\|live]` | Serve the built app (or the live pairing server) over [local HTTPS](docs/demo-lan.md) on one explicit private address for phone testing; prints the phone URL and certificate-trust steps | yes |
| `just phone-test [ip]` | On Windows: serve the live pages with a pinned Windows Node and open the [guided phone test](docs/phone-test.md). Run it after `just build` | yes, not yet with a phone |
| `just phone-check [browser]` | On Windows: check the built map app on a [phone plugged in over USB](docs/phone-check.md): touch, rotation, lock, replay hash, offline. Run it after `just build` | yes |
| `just phone-camera-check [browser]` | On Windows: run the [guided camera test by itself](docs/phone-check.md#camera-page) on that phone: live video, sensors, lock, recording | yes |
| `just replay-walks [options]` | On Windows: [replay saved phone tests](docs/replay-walks.md) through odometry and the map core, and compare with a baseline | yes, no real walk yet |
| `just demo-lan-cert <ip>` | Create the HTTPS certificate outside the repository: mkcert local CA if installed, else self-signed (accept once) | yes |
| `just fmt` / `just fmt-check` | Rust, Nix, and web formatting | yes |
| `just lint` | Clippy (native and wasm32), `tsc -b`, ESLint | yes |
| `just test` | Rust tests (including property tests) and Vitest | yes |
| `just coverage` | Rust and pure-web coverage, unit tests vs combined; new code must be unit-tested, pure web code stays at 100% lines/branches ([docs/coverage.md](docs/coverage.md)) | yes |
| `just coverage-scope` | Compare coverage exclusions, filters, and allowlist with the base; expansions need review | yes |
| `just test-wasm` | Check live and replayed WASM state against every native fixture checkpoint in headless Chromium | yes |
| `just e2e` | Playwright against a production build (desktop Chromium, Firefox and WebKit plus Pixel 7 emulation in Chromium) | yes |
| `just gen` | Regenerate `schemas/` and `web/src/generated/` from `verimap-protocol` | yes |
| `just extract` / `just translate` | Charon LLBC, then the Aeneas Lean model, for the kernel only | yes |
| `just proofs` / `just audit` | `lake build`, then the theorem-axiom and placeholder audit and the proof-inventory check | yes |
| `just proof-inventory` | Refresh `proofs/theorems.json` and the verification-ledger table after a proof change | yes |
| `just proof-diff [base]` | Fail on unreviewed proof regressions against a base revision (default: merge base with `origin/main`) | yes |
| `just proof-gate-test` | Negative and positive fixtures for the proof inventory and regression gate | yes |
| `just check-generated` | Fail on stale, edited, missing, extra, or untracked generated files | yes |
| `just toolchain-check` | Exact-match tool pairs agree (wasm-bindgen, Playwright, Lean/Aeneas) | yes |
| `just bench` | [Ten-minute Chromium reference workload](docs/benchmarks/README.md): JSON with FPS, p95 latency, memory and target verdicts | yes |
| `just bench-smoke` | Fifteen-second run of the same workload into `target/bench/` | yes |
| `just bench-load` | [Bundle sizes and cold, throttled and cached load times](docs/benchmarks/README.md#bundle-size-and-load-time) of the production build in headless Chromium | yes |
| `just verify` | Every available check above, including coverage, plus `e2e` | yes |

`just verify` excludes the hardware-dependent benchmark and the LAN demo.

### Browser rendering

`just e2e` runs all four projects against one production build. Nix supplies
the browsers matched to Playwright and a virtual X display (Xvfb). Chromium
uses headless SwiftShader for both desktop and Pixel 7 emulation. Firefox
runs with a window inside Xvfb and WebGL explicitly enabled. Firefox and
headless WebKit use Mesa software rendering via EGL. The Nix wrapper sets
the graphics library paths only for this command.

To isolate one engine after `just build`, run
`cd web && verimap-xvfb pnpm exec playwright test --project=desktop-firefox`
or substitute `desktop-webkit`. These tests exercise Cesium and input handling
on Linux. Hardware GPU behavior and Safari on Apple devices still need
separate device checks.

## Layout

```text
crates/verimap-kernel/    # extracted to Lean; no_std, no dependencies
crates/verimap-domain/    # scene store, commands/events, journal, replay, tracker; uses the kernel
crates/verimap-geometry/  # frames and versioned T_parent_from_child transforms; outside the proof boundary
crates/verimap-protocol/  # wire DTOs, bounded parsing, JSON Schema generation
crates/verimap-sim/       # seeded synthetic site, simulated detector, local session
crates/verimap-wasm/      # browser bindings; no domain logic of its own
web/                      # React + Cesium client, worker bridge, e2e tests
proofs/                   # Lean project: generated Code/, Spec/, Properties/, Audit
schemas/                  # generated JSON Schemas (committed)
fixtures/                 # expected replay state hashes shared by Rust and browser tests
scripts/                  # translation, audit, generated-file and toolchain checks
docs/                     # status, verification, protocol, coordinates, ADRs
```

## Documentation

- [Implementation status](docs/status.md)
- [Verification ledger](docs/verification.md)
- [Worker bridge protocol](docs/protocol.md)
- [Coordinates and units](docs/coordinates.md)
- [ADR 0001: toolchain pins](docs/adr/0001-toolchain.md)

## License

MIT; see [LICENSE](LICENSE).
