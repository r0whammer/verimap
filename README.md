# VeriMap

[![CI](https://github.com/r0whammer/verimap/actions/workflows/verify.yml/badge.svg)](https://github.com/r0whammer/verimap/actions/workflows/verify.yml)
[![line coverage](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/r0whammer/verimap/main/docs/badges/coverage.json)](docs/coverage.md)
[![kernel proofs](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/r0whammer/verimap/main/docs/badges/proofs.json)](docs/verification.md)
[![Lean](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/r0whammer/verimap/main/docs/badges/lean.json)](proofs/lean-toolchain)
[![license](https://img.shields.io/github/license/r0whammer/verimap)](LICENSE)

**The goal:** walk around a room with your phone while it shows what to look
at and how well each surface is captured. Then explore the room as a realistic
3D map on your phone or PC: fly around it, look down from above, or walk
through it in first person.

**This does not work yet.** Building it has just started. The repository still
runs an older browser demo with simulated objects and a live phone video
prototype, and both are being removed. [Status](docs/status.md) lists exactly
what exists.

## Plan

| Milestone | Result |
| --- | --- |
| [Reset](https://github.com/r0whammer/verimap/milestone/7) | Old code is gone and checks are fast |
| [Goal 1](https://github.com/r0whammer/verimap/milestone/8) | A phone video of a real room becomes a 3D map you can walk through |
| [Goal 2](https://github.com/r0whammer/verimap/milestone/9) | The phone guides you through scanning a room |
| [Goal 3](https://github.com/r0whammer/verimap/milestone/10) | One app on phone and PC, no terminal needed |
| [Goal 4](https://github.com/r0whammer/verimap/milestone/11) | Measurements, and notes that stay in place after a new scan |

The plan is one Rust app for Windows and Android, with existing tools building
the 3D scan on the PC. Two trials decide whether that holds
([ADR 0005](docs/adr/0005-room-scanning-stack.md)). Small rules that protect
saved data are proved in Lean, about the Rust code that really runs
([what is proved](docs/verification.md)).

Your recordings stay on your own phone and PC. This repository holds only
generated data.

## Work on it

[`CLAUDE.md`](CLAUDE.md) has the rules for picking work, checking it and
merging. It applies to people and agents. The
[guide](guide/src/SUMMARY.md) explains the code.

### Requirements

- Linux (NixOS or another distribution) or Linux under WSL2.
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

The new app will not need Nix to run.

### First run

```sh
nix develop --accept-flake-config   # or: direnv allow
just proofs-cache                    # once: fetch Mathlib's prebuilt Lean cache
just verify                          # every check; or pick one below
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
access after these fetches has not been tested.

### Commands

Run inside `nix develop`. Run `just` to list every recipe.

| Command | What it does |
| --- | --- |
| `just fmt` / `just fmt-check` | Rust, Nix and web formatting |
| `just lint` | Clippy (native and wasm32), type checks, ESLint |
| `just rust-test` | Rust tests, including property tests |
| `just test` | Rust and web tests |
| `just coverage` | Rust and web coverage. New Rust lines need unit tests ([rules](docs/coverage.md)) |
| `just mutations` | Checks that kernel tests catch deliberate mistakes |
| `just translate` | Regenerate the Lean model from the Rust kernel |
| `just proofs` / `just audit` | Check the proofs, then what each theorem depends on |
| `just proof-inventory` | Refresh the theorem snapshot and ledger table after a proof change |
| `just proof-diff [base]` | Fail on unreviewed proof regressions |
| `just check-generated` | Fail on stale or edited generated files |
| `just ci-test` | Test the CI scripts, the workflow rules and the [merge gate](docs/merging.md) |
| `just e2e [projects]` | Old browser tests, in all browsers or only some, such as `just e2e desktop-firefox` |
| `just docs` / `just docs-check` | Build the guide and code reference, and check links |
| `just verify` | All of the above checks, plus the old browser tests |

Not available yet: `just scan`
([#152](https://github.com/r0whammer/verimap/issues/152)), `just phone-install`
([#159](https://github.com/r0whammer/verimap/issues/159)) and `just session`
([#166](https://github.com/r0whammer/verimap/issues/166)).

The CI badge is the verify workflow. The other badges read
[`docs/badges/`](docs/badges/), and `just coverage` and `just audit` fail if a
badge does not match what they measure.

### The old demo

`just dev` still starts the simulated Map app on <http://127.0.0.1:5173>. It
makes no outside requests. Its other commands (`just build`, `just demo-lan`,
`just phone-test`, `just phone-check`, `just replay-walks`, `just bench`,
`just gateway` and the browser tests `just test-wasm` and `just e2e`) go away
with the code. [Status](docs/status.md#what-is-being-removed) links their
documents and says which issue removes each part.

## Layout

```text
crates/verimap-kernel/    # small proved rules, translated to Lean; no dependencies
crates/verimap-domain/    # annotations, commands and events; the tracker and scene go away
crates/verimap-geometry/  # coordinate frames and transforms; tested, not proved
crates/verimap-protocol/  # bounded parsing of messages and files
crates/verimap-sim/       # old: simulated site, and the live phone session
crates/verimap-gateway/   # old: sharing server; parts may be reused
crates/verimap-wasm/      # old: browser bindings
web/                      # old: Map app, live and camera pages
proofs/                   # Lean project: generated Code/, Spec/, Properties/, Audit
schemas/                  # generated JSON Schemas (committed)
fixtures/                 # small test inputs with expected results
scripts/                  # proof, coverage, documentation and phone tools
docs/                     # status, verification, coordinates, decisions (adr/)
guide/                    # developer guide
```

## License

MIT; see [LICENSE](LICENSE).
