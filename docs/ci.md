# Checks in CI

Pull requests and pushes to `main` run the checks their changed files can
affect (`.github/workflows/verify.yml`). Every night all checks run on `main`
(`.github/workflows/nightly.yml`). `just verify` runs everything locally.

## Which check runs where

| Check | Job | Pull request and push to `main` | Nightly |
| --- | --- | --- | --- |
| Proof regression against the base, proof inventory, proof and Lean badges | `gates` | always | yes, but there is no older revision to compare with |
| Tests for the CI scripts and workflow rules | `gates` | always | yes |
| Formatting, Clippy, `tsc`, ESLint | `code` | Rust, web, schemas, fixtures | yes |
| Rust and web tests | `code` | same | yes |
| Generated schemas and TypeScript types | `code` | same | yes |
| Coverage: no uncovered line, pure web code at 100%, coverage badge | `code` | same | yes |
| Coverage: new lines have unit tests | `code` | same | no, it needs a base |
| WASM replay, browser tests in Chromium, mobile Chromium, Firefox, WebKit | `browser` | web, schemas, fixtures, and the crates behind the WASM core and gateway | yes |
| Properties with a fresh seed, kernel mutations | `mutations` | kernel, domain, protocol | yes, with more mutations |
| Guide, its links, Rust API docs, rendered docs pages | `docs` | docs, guide, Rust | yes |
| Generated Lean model, all proofs, axiom audit | `proofs` | `crates/verimap-kernel`, `proofs/` | yes |
| New coverage exclusions need a label | `scope` in `coverage-scope.yml` | every pull request | no, it compares with a base |
| May it be merged ([merging](merging.md)) | `merge-gate.yml`, which runs from `main` | every open pull request | no |

A file that is shared (`Cargo.lock`, `flake.nix`, `justfile`, `.github/`, most
of `scripts/`) or that no rule knows runs every job. For a change inside
`crates/`, the rules follow the dependencies in the `Cargo.toml` files, so a
new crate needs no entry. The rules are in [`scripts/ci.py`](../scripts/ci.py).

## The summary check

`summary` reports on every pull request, also when jobs were skipped. It fails
if any job the plan asked for failed, was cancelled or was skipped, or if the
plan itself failed. Make it, `scope` and `merge-gate` required in the
repository's rules ([how](merging.md#settings)); the other jobs may be skipped
and should not be.

## Nightly failures

A failed night opens one issue, "Nightly checks are failing on main", labelled
`bug` and `agent:auto`. While it is open, later failures become comments on it.
Close it when the nightly run passes again.

## Adding or removing a job

1. Add or delete the job in `verify.yml`. Copy an existing one: it needs
   `needs: plan` and the matching `if:`.
2. Update the outputs of `plan` and the `needs` of `summary` in the same file.
3. Update `JOBS`, `RULES` and `CRATE_ROOTS` in `scripts/ci.py`.

`just ci-test` fails if these disagree.

## The tool cache

Each job enters the smallest dev shell in `flake.nix` that has its tools:

| Shell | For | Size |
| --- | --- | --- |
| `code` | Rust, web, docs | 2.1 GB |
| `browser` | the same plus Chromium, Firefox and WebKit | 4.7 GB |
| `proofs` | Charon, Aeneas, Lean's installer | 11.1 GB |
| `default` | everything, for local use | 14 GB |

All of them use the Rust nightly that Charon pins; `just toolchain-check`
compares the two compilers.

`cache.nixos.org` serves most tools. The rest (the Rust toolchain, Charon and
Aeneas) are kept in the GitHub Actions cache as an ordinary Nix binary cache,
one per shell, under a key made from `flake.nix` and `flake.lock`. Changing
either file makes the next `proofs` run build what changed; if that includes
Charon, it takes about 20 minutes longer.

Do not rely on `hacl.cachix.org` for anything that must stay available. It
deletes old builds. The cache used before #145 left out whatever that server
had at the time and could only be imported whole, so once two paths were gone
every run rebuilt everything.
