# Coverage gates

`just coverage` measures production Rust and the typed web modules, reports
unit-test coverage separately from combined coverage, and fails on
regressions. `just coverage-scope` (and the `coverage-scope` CI workflow)
compares what is measured with the base revision. Both read
[`scripts/coverage-scope.json`](../scripts/coverage-scope.json) and are
implemented in [`scripts/coverage_gate.py`](../scripts/coverage_gate.py).

## What is measured

| | Production code | Unit tests | Combined |
| --- | --- | --- | --- |
| Rust | `crates/*/src/**/*.rs`, up to the first `#[cfg(test)]` line of each file | `#[cfg(test)]` modules: `cargo test --lib --bins` | unit plus `crates/*/tests/*.rs` (`cargo test --test '*'`), including binaries those tests run |
| Web | `web/src/**/*.{ts,tsx}` except `*.test.ts` and `*.d.ts` | Vitest, for the modules in `web.unit` | the same as unit |

Doc tests run in `just test` but are not instrumented. Since the Map app was
deleted, the only web module left to measure is `web/src/generated/live.ts`.
Web modules outside `web.unit` are listed in `web.exclude`, each with a reason.
The live and camera pages (`web/public/*.mjs`) are plain JavaScript that this
gate has never measured; their own tests are listed in
[live ingest](live-ingest.md), [recording](live-recording.md) and
[phone test](phone-test.md).

The Rust build uses `-C instrument-coverage -Z coverage-options=branch`. The
gate takes the test executables from cargo's JSON output, listed with the
same arguments as the run that produced each profile, so a rebuilt binary
cannot silently lose its counts.

## What fails

`just coverage` fails when:

1. **New code is not unit-tested.** A testable (instrumented) production
   Rust line that is new or modified relative to the base must be covered
   by unit tests. Integration-test coverage alone is not enough. The same
   applies to every branch outcome recorded on such a line. Allowlisted
   lines are exempt.
2. **A production line is uncovered.** Every production Rust line must be
   covered by the combined run or listed in `rust.allow` with a reason.
3. **Pure web code is below 100%.** Every line and branch of the `web.unit`
   modules must be covered by Vitest; the Vitest thresholds stay at 100%.
4. **A file is omitted.** A Rust production file that contains a function
   but is missing from the report (no test target compiles it), a `web.unit`
   module missing from the Vitest report, or a web production file that is
   neither in `web.unit` nor in `web.exclude`.
5. **An entry is unexplained.** Every exclusion and allowlist entry needs a
   reason of at least 10 characters. Approval does not override this.
6. **An entry is stale.** An allowlisted line that is now covered, is not
   instrumented, or is inside the test module; an exclusion of a missing
   file or of a file the production filter does not match; a `web.unit`
   module that does not exist; duplicates. Approval does not override this.

The gate's own regression fixtures (`fixtures/coverage/`, run by
`scripts/coverage_gate_test.py`) run first. They cover an uncovered new line
(including a line reached only by integration tests and an untaken branch
outcome), an omitted file, an expanded exclusion with and without approval,
and unexplained or stale entries.

## Scope changes need review

The gate compares the scope with the base revision:

| Change | Treated as |
| --- | --- |
| New entry in `rust.exclude`, `web.exclude`, or `rust.allow` | expansion: needs review |
| Module removed from `web.unit` while the file still exists | expansion: needs review |
| Changed `production`/`production_exclude` filters that drop a file | expansion: needs review |
| Changed `test_module_marker` | expansion: needs review |
| Changed gate files: `scripts/coverage_gate.py`, `scripts/coverage_gate_test.py`, `scripts/coverage.sh`, `.github/workflows/coverage-scope.yml`, `fixtures/coverage/**` | expansion: needs review |
| Removed entries, new `web.unit` modules, filters that only add files | narrowing: reported |

Allowlist entries are compared by file and source text, not line number. An
entry that moves with its line is not new, but its line number must be
updated, or the gate reports it as stale.

On a pull request, the `coverage-scope` workflow fails while there is an
unapproved expansion. A maintainer approves by adding the
`coverage-scope-approved` label, which re-runs that workflow in seconds; the
`verify` workflow reports the same changes in its summary but does not
enforce the approval. Locally, `just coverage-scope` (part of
`just verify`) needs `VERIMAP_COVERAGE_SCOPE_APPROVED=1`.

The gate, its fixtures, and the workflow come from the PR itself, so a PR
could also weaken the checks that flag it. Changes to those files are
therefore expansions too, and the label is the review that covers them.

When the base revision predates `coverage-scope.json`, the gate compares
with its `scripts/coverage-allowlist.txt` and its Vitest `coverage.include`
list. Web modules the old gate left out without an entry appear as new
exclusions.

## Base revision and new lines

| Where | Base |
| --- | --- |
| Pull request (CI) | the PR base commit |
| Push to `main` (CI) | the previous `main` commit |
| Local | `COVERAGE_BASE`, else the merge base with `origin/main`; without either, the new-code check is skipped and the summary says so |

CI sets `COVERAGE_REQUIRE_BASE=1`, so a missing base fails instead of
skipping. New lines are those added or modified relative to the merge base,
in the working tree, plus untracked files. Detection is textual: a moved
line counts as new, and where diff alignment is ambiguous (such as a closing
brace), the line it attributes as new may be a neighbour.

## Rust branch coverage on the pinned toolchain

Evaluated on 2026-12-13 with the pinned `rustc 1.100.0-nightly (923c95cdf
2026-09-16)` and its `llvm-tools`. An earlier note in
[status.md](status.md) said this compiler reports no branch data; that was
because the coverage build did not pass `-Z coverage-options=branch`. With
the option, `llvm-cov export` writes LCOV branch records.

Instrumented as branches: `if` / `else if`, the operands of `&&` and `||`,
`let … else`, `if let`, and `match` guards.

Not instrumented as branches:

- `match` arms without a guard. Each arm is its own coverage region, so an
  arm on its own line (rustfmt's layout for any non-trivial arm) shows up as
  an uncovered line, and the new-code gate catches it.
- The error path of `?`. It has no counter of its own. Targeted refusal
  tests cover these paths instead, for example
  `observation::tests::rejects_envelope_problems_before_payload` (one case
  per envelope check) and the WASM session's
  `error_mapping_covers_every_command_failure`.
- Conditions inside closures passed to combinators (`is_some_and`, `all`,
  `any`): the closure body counts as a line, not as branch outcomes.

Measured on that date: 216 of 218 branch outcomes in production Rust are
taken by the combined run, and 187 by unit tests alone. The two outcomes
that are never taken are the bundled-site failure paths in
`crates/verimap-wasm/src/session.rs`, whose lines are allowlisted. Branch
outcomes are gated on new lines (unit tests); elsewhere they are listed in
the summary but not gated. Targeted unit tests added for the outcomes the
first measurement found untaken: a source registered in a sensor frame
(`observation.rs`), a coordinate below the range (`point.rs`), bounds that
differ in one limit (`site.rs`), and each part of `Changes::is_empty`
(`store.rs`).

## The CI job summary

`scripts/coverage.sh` writes `target/coverage/summary.md` and appends it to
the GitHub job summary:

- result and failures;
- Rust: unit and combined line/branch tables, new testable lines and how
  many unit tests cover, uncovered new code, uncovered lines, and untaken
  branch outcomes;
- web: the same tables (combined equals unit) and uncovered locations;
- scope changes since the base, with reasons and review status;
- every exception (allowlist and exclusions) with its reason, and the
  filters.

## Adding an exception

Prefer a test. If a line cannot be reached (for example, a failure path of
bundled data that validates in every build), add it to `rust.allow` with the
path, the line, and why. For a web module that needs a browser, add it to
`web.exclude` with the reason and the browser test that exercises it.
Then ask a maintainer to review and add the `coverage-scope-approved` label.
