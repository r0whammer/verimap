# Verification ledger

What is formally checked, about which production code, and under what
assumptions. Status values: **not modeled**, **model generated**, **proof
pending**, **proof checked**. A row is *proof checked* only when the theorem
is about the Aeneas model regenerated from the current Rust
(`just check-generated`), is imported by `proofs/VeriMap.lean`, builds with
`lake build`, and passes `just audit`.

## Kernel proof coverage

The property table below is generated from
[`proofs/inventory.toml`](../proofs/inventory.toml), the machine-readable
inventory, and [`proofs/theorems.json`](../proofs/theorems.json), a
committed snapshot of the compiled theorems (see
[Inventory and regression gate](#inventory-and-regression-gate)). Every
public function in `crates/verimap-kernel`, by its fully qualified path,
is a production symbol of a property; `just audit` fails if one is not.
The current kernel has 17 public functions, and each has a checked
property. Nothing outside this crate is extracted, so proof coverage of
the rest of the program is zero by the boundary in the next section, not
by a missing theorem.

## Trust boundary

A checked theorem states a property of the Lean model that Charon and Aeneas
generate from `crates/verimap-kernel`. It relies on, and does not check:

- Charon's and Aeneas's translation of Rust semantics (pinned revisions in
  `flake.lock`; Aeneas `74aabd52…`, Charon `260ba2c8…`);
- Aeneas's Lean library models of Rust scalars, `Result`, and control flow;
- rustc (`nightly-2026-09-17`) code generation for the native and
  `wasm32-unknown-unknown` targets, and the browser's WebAssembly engine;
- the Lean 4 kernel (`v4.35.0`) and the standard axioms `propext`,
  `Classical.choice`, `Quot.sound`, which are the only ones accepted;
- how the domain, WASM bindings, and UI use the kernel. Integration is tested,
  not proved.

No theorem here says anything about confidence calibration, detection
accuracy, geodesy, rendering, persistence, or the application as a whole.

## Properties

<!-- proof-inventory:begin; generated from proofs/inventory.toml by `just proof-inventory` -->

| # | ID | Property | Production symbol | Generated Lean symbol | Preconditions | Theorems (`proofs/VeriMap/Properties/`) | Extra assumptions | Status | Last checked |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1a | `guard.confidence` | Accepted confidence is within `0..=10000` bp and unchanged; everything above is rejected with `ConfidenceOutOfRange`; never panics | `verimap_kernel::Confidence::new` | `VeriMap.Confidence.new` | none (all `u16`) | `Guards.lean`: `Confidence.new_spec`, `Confidence.new_accepted_le_max`, `Confidence.new_max_accepted`, `Confidence.new_rejects_above_max` | none | proof checked | see below |
| 1b | `guard.coord-range` | Coordinate guard decides `-10⁸ ≤ v ≤ 10⁸` mm; never panics | `verimap_kernel::coord_in_range` | `VeriMap.coord_in_range` | none (all `i64`) | `Guards.lean`: `coord_in_range_spec` | none | proof checked | see below |
| 1c | `guard.axis-bounds` | Axis bounds accept exactly valid intervals (ends in range, `min ≤ max`) and keep both ends; out-of-range ends report `CoordinateOutOfRange`, otherwise inversion reports `BoundsInverted`; never `ConfidenceOutOfRange`; never panics | `verimap_kernel::AxisBoundsMm::new` | `VeriMap.AxisBoundsMm.new` | none (all `i64` pairs) | `Guards.lean`: `AxisBoundsMm.new_spec` | none | proof checked | see below |
| 1d | `guard.axis-contains` | Interval membership decides `min ≤ v ≤ max`; never panics | `verimap_kernel::AxisBoundsMm::contains` | `VeriMap.AxisBoundsMm.contains` | none | `Guards.lean`: `AxisBoundsMm.contains_spec` | none | proof checked | see below |
| 1e | `guard.accessors` | The accessors return the stored field (the value rows 1a and 1c describe); never panic | `verimap_kernel::Confidence::basis_points`, `verimap_kernel::AxisBoundsMm::min`, `verimap_kernel::AxisBoundsMm::max` | `VeriMap.AxisBoundsMm.impl.max`, `VeriMap.AxisBoundsMm.impl.min`, `VeriMap.Confidence.impl.basis_points` | none | `Guards.lean`: `Confidence.impl.basis_points_spec`, `AxisBoundsMm.impl.min_spec`, `AxisBoundsMm.impl.max_spec` | none | proof checked | see below |
| 2 | `slot.refusal-preserves` | A stale, duplicate, conflicting, or tombstoned write leaves the object's slot unchanged; only `Apply` changes it. An upsert older than the recorded revision is `Stale` | `verimap_kernel::slot_upsert`, `verimap_kernel::slot_delete` | `VeriMap.slot_delete`, `VeriMap.slot_upsert` | none (all slots, `u64` revisions, `same_content`) | `Revisions.lean`: `slot_upsert_changes_only_on_apply`, `slot_upsert_older_is_stale`, `slot_delete_changes_only_on_apply` | the caller passes the slot it holds for that object | proof checked | see below |
| 3 | `slot.duplicate-conflict` | At the live revision, equal content is `Duplicate` and different content is `Conflict`; repeating an applied upsert is a no-op `Duplicate`; repeating a delete at its revision is `Duplicate` | `verimap_kernel::slot_upsert`, `verimap_kernel::slot_delete` | `VeriMap.slot_delete`, `VeriMap.slot_upsert` | none | `Revisions.lean`: `slot_upsert_same_revision`, `slot_upsert_idempotent`, `slot_delete_repeat_is_duplicate` | `same_content` is computed by the domain store (equal fix and source for tracks, equal annotation for markers); that comparison is tested, not proved | proof checked | see below |
| 4 | `slot.tombstone` | A tombstone is never overwritten or re-deleted: no upsert applies to a deleted slot, and a delete leaves it unchanged. Upsert applies exactly when the slot is vacant or live at a lower revision; delete exactly when live at a lower revision | `verimap_kernel::slot_upsert`, `verimap_kernel::slot_delete` | `VeriMap.slot_delete`, `VeriMap.slot_upsert` | one scene epoch (the slot type has no epoch) | `Revisions.lean`: `slot_upsert_keeps_tombstone`, `slot_delete_keeps_tombstone`, `slot_upsert_apply_iff`, `slot_delete_apply_iff` | the store keeps every tombstone for the session (tested) | proof checked | see below |
| 5 | `slot.revision-monotone` | The revision a slot records never decreases | `verimap_kernel::slot_upsert`, `verimap_kernel::slot_delete` | `VeriMap.slot_delete`, `VeriMap.slot_upsert` | none (`Vacant` counts as revision 0, `Spec/Slots.lean`) | `Revisions.lean`: `slot_upsert_revision_monotone`, `slot_delete_revision_monotone` | none | proof checked | see below |
| 6a | `clock.advance` | A rejected clock update returns the current tick. An accepted update advances to the requested tick with a matching timestamp | `verimap_kernel::advance_clock` | `VeriMap.advance_clock` | none (all `u64` triples) | `Clock.lean`: `advance_clock_spec` | none | proof checked | see below |
| 6b | `store.invalid-update-no-effect` | One bounded chunk replacement: a refused replacement (wrong tick, footprint outside the site, or refused by the revision rules) returns the previous slot unchanged; it is accepted exactly when at the scene tick, inside the site, and the slot is vacant or live at a lower revision, leaving it live at the write's revision. One chunk, not a whole scene | `verimap_kernel::chunk_replace` | `VeriMap.chunk_replace` | none (all slots, `u64` ticks and revisions, `inside_site`, `same_content`) | `Chunks.lean`: `chunk_replace_refusal_preserves`, `chunk_replace_replaced_iff`, `chunk_replace_wrong_time`, `chunk_replace_outside_site`, `chunk_replace_refused_not_apply` | the caller passes the slot it holds for that object; `inside_site` (the chunk footprint meets the site bounds) and `same_content` (equal stored chunk) are computed by the domain store, which writes the chunk only on `Replaced`; that use is tested, not proved | proof checked | see below |
| 6c | `store.invalid-event-no-effect` | Invalid update has no effect (whole command or event) | — | — | — | — | none | not modeled (#20) | — |
| 7 | `sequence.next` | The authority sequence step is `last + 1` below `u64::MAX` and reports `SequenceExhausted` at the maximum; it never wraps | `verimap_kernel::next_sequence` | `VeriMap.next_sequence` | none | `Revisions.lean`: `next_sequence_spec` | none | proof checked | see below |
| 8 | `slot.base-revision` | An edit's base revision matches exactly when the object is live at that revision | `verimap_kernel::base_revision_matches` | `VeriMap.base_revision_matches` | none | `Revisions.lean`: `base_revision_matches_spec` | none | proof checked | see below |
| 9a | `cell.index` | Floor division by 1000 within ±100 km, rejecting coordinates outside the range without panic | `verimap_kernel::cell_index` | `VeriMap.cell_index` | none (all i64) | `Cells.lean`: `cell_index_spec`, `cell_index_in_range` | none | proof checked | fd23c93 |
| 9b | `cell.split` | Split a cell into chunk * 32 + local with local in 0..32, rejecting out-of-range cells without panic | `verimap_kernel::chunk_cell` | `VeriMap.chunk_cell` | none (all i64) | `Cells.lean`: `chunk_cell_spec` | none | proof checked | fd23c93 |
| 9c | `cell.accessors` | ChunkCell accessors return the stored chunk and local indices | `verimap_kernel::ChunkCell::chunk`, `verimap_kernel::ChunkCell::local` | `VeriMap.ChunkCell.impl.chunk`, `VeriMap.ChunkCell.impl.local` | none | `Cells.lean`: `ChunkCell.chunk_spec`, `ChunkCell.local_spec` | none | proof checked | fd23c93 |

<!-- proof-inventory:end -->

Rows 1a–1e are the "validated values satisfy declared bounds" property for
scalar guards; 1e only says that the accessors return the field that the
constructor specs (1a, 1c) describe. They do not by themselves prove that scene state only holds
valid values; that needs the domain store's use of the guards to enter the
model (or a justified composition argument), which it has not yet.

Rows 2–5, 7, and 8 are about **one transition of one object's slot**. The
domain store (`crates/verimap-domain/src/store.rs`) calls `slot_upsert` or
`slot_delete` for the object each committed event touches. It accepts the
event only on `Apply`, and stores the revision from the returned slot. The
authority calls `next_sequence` and `base_revision_matches`. That use is
covered by tests (`crates/verimap-domain/tests/scene.rs`, including a
property test that random journals replay to the same state), not by a
proof. No theorem here yet says that a whole scene, a batch, or a replay
has these properties.

Row 6a covers the clock tick alone. The store supplies its current tick,
the requested tick and the event timestamp. It uses the accepted tick to
plan freshness changes and returns an error on either rejection. Row 2
covers refused slot writes. Neither proof covers how the store composes
these transitions with sequence checks, change tracking or map mutations.
That integration is tested.

Row 6b is the validate-then-apply decision for **one bounded chunk
replacement** (`ChunkReplaced`), `verimap_kernel::chunk_replace`. It checks,
in order, the event tick against the scene tick, whether the chunk meets the
site, and the revision rules of `slot_upsert`. The theorems say that every
refusal returns the chunk's previous slot unchanged, that only `Replaced`
changes it (to `Live` at the write's revision), exactly when it is accepted,
which check reports first, and that a refusal never names `Apply`. The store
(`SceneStore::plan`) calls it with the chunk's held slot, writes the chunk
record only on `Replaced` (`replaced_chunk`), and otherwise returns an error
before any mutation. Three things stay outside the model and are tested:
the store computes `inside_site` (`ChunkId::intersects_xy`) and
`same_content` (equal stored chunk); the cell payload is validated when the
`SurfaceChunk` is built, before the event exists; and the epoch and
sequence checks that run before the payload. The theorem is about one
chunk's slot. It does not say that an invalid event leaves the whole scene
unchanged; that is row 6c, still *not modeled* (#20).

**Row 6b checked:** on 2026-12-19, at the tree of the change that
introduced it (issue #108, on base `bd63931`), `just extract`, `just
translate`, `just proofs`, `just audit` and `just check-generated` passed;
the audit covered 200 theorems including auxiliary lemmas.

**Last checked:** On 2026-12-13, `just check-generated` and `just audit`
checked the kernel and proofs at `db196de`, including row 6a. The audit
covered 98 theorems including auxiliary lemmas.

Rows 1a–1d were introduced and checked in commit
`896e1c5`. Row 1e was introduced with the inventory (issue #41). On
2026-12-13, on that change's tree (commit `4edde69`), `just check-generated`
and `just audit` checked rows 1a–8: the regenerated model was unchanged,
`lake build` passed, and the audit covered 98 theorems (30 declared ones
are in `proofs/theorems.json`). Rows 2–5, 7, and 8 were introduced in the M1 checkpoint commit
that follows `fc7a3a1`. On 2026-10-25, `just verify` checked rows 1a–8 on
that commit's tree. It regenerated the model from the current kernel,
built it with `lake build`, and audited 92 theorems, auxiliary lemmas
included.

Gate check (2026-12-13, against base `b416e2f`): weakening
`base_revision_matches_spec` from `↔` to `→` still built, but `just audit`
failed with `lock-stale`; after `just proof-inventory`, `just proof-diff`
failed with `statement-changed`. Deleting the `slot.revision-monotone`
property from the inventory failed with `removed-checked`. Both were
reverted.

Mutation check (2026-10-25): a planted resurrection bug in `slot_upsert`
applied a newer upsert over a tombstone. After regeneration, `lake build`
failed on `slot_upsert_apply_iff` and `slot_upsert_keeps_tombstone`. The
Rust tests `upsert_table` and `tombstones_are_permanent` failed too. After
the kernel was restored, the generated model was byte-identical and the
proofs built again.

## Inventory and regression gate

`proofs/inventory.toml` records, for each property: a stable `id` (never
renamed or reused), the ledger row, the production Rust symbols, the
generated Lean symbols, preconditions, theorem names, assumption IDs from
its `[[assumption]]` registry (each with an approval note), status, and, for
anything not proof checked, a `rationale` and a `follow_up` issue. It also
holds the axiom allowlist, deliberate `[[exempt]]` functions (none today),
and an append-only `[[review]]` log. `scripts/proof_inventory.py` enforces
it in three places.

**`just audit`** (after `lake build` and the axiom audit) runs
`proof_inventory.py check` against the audit's fresh output:

- every public kernel function is covered by a property, checked or with a
  rationale and follow-up, or by an exemption;
- each property's Lean symbols are exactly the definitions Aeneas generated
  for its production symbols (read from the source paths in
  `Code/Funs.lean`), so a handwritten look-alike does not count;
- each theorem of a checked property was found by the audit, which only sees
  modules imported by `proofs/VeriMap.lean`, lies in `Spec/` or `Properties/`,
  uses only the allowed axioms, and its statement mentions at least one of
  the property's generated symbols; each generated symbol is mentioned by at
  least one theorem;
- the allowlist equals `allowedAxioms` in `Audit.lean`;
- `proofs/theorems.json` equals the fresh audit (module, pretty-printed
  statement, axioms, and generated constants of every declared theorem), and
  the table above equals its rendering from the inventory.

**`just proof-diff`** (CI: against the pull request's base commit, or the
previous `main` commit on a push) compares the committed inventory and
theorem snapshot with the base revision's. It fails on each of these
unless the change adds a matching `[[review]]` record (records already in
the base do not count, and none may be deleted or edited):

| Regression | Review `change` |
| --- | --- |
| A checked property is deleted | `removed` (optionally `replaced_by`) |
| A checked property's status drops | `downgraded`, with `follow_up` |
| A theorem is dropped from a checked property, including a rename | `theorem-removed` |
| A production symbol is dropped from a checked property | `symbol-removed` |
| The statement of a checked property's theorem changes | `statement-changed` |
| A checked property relies on a new assumption | `assumption-added` |
| A registered assumption is reworded | `assumption-changed` |
| `Audit.lean` accepts a new axiom | `axiom-added` |
| A public kernel function is newly exempted | `exempted` |
| A file under `proofs/VeriMap/Spec/` is changed or deleted | `spec-changed`, with `file` |

A new public kernel function needs a property in the same change: proof
checked, or *not modeled*/*model generated*/*proof pending* with a rationale
and a follow-up issue. Row 6c is tracked this way under #20. The step also
writes a report to the job summary: property counts by status in the base and
the head, audited theorems, kernel functions with a checked property, and the
list of changes.

**`just proof-gate-test`** runs the fixtures in
`fixtures/proof-inventory/`: a small self-contained snapshot, and cases that
each delete, downgrade, weaken, or misattribute something and must fail with
exactly the expected finding codes, plus cases where a matching review makes
the same change pass. It also checks this repository's inventory. `just
verify` and CI run all three.

The gate needs no Lean build on the base side: it trusts the base's committed
`theorems.json`, which that revision's own `just audit` kept current. Python
3.11 or newer (`tomllib`) runs the script; CI uses the runner's.

### Reviewing a proof change

A green gate means every regression was declared, not that it was right. A
reviewer of a `[[review]]` record or a diff of `proofs/theorems.json`
checks:

1. **Statement strength.** Compare the old and new statements in the
   `theorems.json` diff. A replacement is acceptable when the new statement
   implies the old one for every input the property covers: the same or
   weaker hypotheses, the same or stronger conclusion. Look in particular
   for added hypotheses (including `h : ...` binders), a conclusion turned
   into a disjunction or an implication, `True` or a trivially satisfied
   predicate, a narrower quantifier domain, and a total-correctness triple
   (`⦃ ... ⦄`) replaced by a statement that no longer implies termination.
   When in doubt, ask for the old theorem to be re-proved as a corollary of
   the new one in `Properties/`.
2. **Subject.** The statement must be about the generated function (the
   `generated` list names it) and not a specification-only definition with
   the same name. The gate checks that at least one listed Lean symbol is
   mentioned; it cannot check that the mention matters.
3. **Specification definitions.** A change in `Spec/` (for example a bound
   constant or a predicate) changes the meaning of every theorem that uses it
   while leaving their statement text unchanged, which is why it needs a
   `spec-changed` record. Review it as a statement change of every
   dependent property.
4. **Assumptions and axioms.** A new assumption needs an approval note that
   says why it holds and where it is tested. A new axiom is a change to
   the trust boundary above and needs the same scrutiny as new
   unverified code.
5. **Downgrades and removals.** A downgrade names a follow-up issue; a
   removal names the replacing properties or says why the claim was
   withdrawn. The ledger must not keep claiming what was removed.

## Tested, not proved

Deterministic replay, checkpoint/full-replay equivalence, atomic
persistence, coordinate transforms, protocol parsing, and transport recovery
are covered (as they land) by Rust/property/browser tests, not by Lean.

## Audit

`just audit` (scripts/audit.sh, proofs/VeriMap/Audit.lean):

1. every `.lean` file under `VeriMap/Spec` and `VeriMap/Properties` is
   imported by `proofs/VeriMap.lean`, so `lake build` checks it;
2. human-authored Lean contains no `sorry`, `admit`, `native_decide`, axiom
   declarations, or `extern`/`implemented_by` attributes (source scan);
3. every theorem compiled from those modules, including auxiliary lemmas,
   depends only on `propext`, `Classical.choice`, `Quot.sound`
   (`Lean.collectAxioms` over the compiled environment; not a text scan).
   It writes each declared theorem's module, statement, axioms, and
   generated constants to `target/proof-audit.json` for the inventory
   check above.

On 2026-10-25 the audit was shown to reject a planted `sorry`
(`sorryAx`) and a planted `native_decide` (its auxiliary axiom) through
check 3 alone. Note that `lake build` accepts a `sorry` with only a warning,
so the audit is a required step.

## Property and mutation checks

Run `just rust-test` in the development shell. Copy the printed seed into
`PROPTEST_RNG_SEED=42 just rust-test` to reproduce a run (replace 42).
The PR job uses the GitHub run ID. Proptest shrinks failures and records
the failing seed with the minimized input in a comment. Download the
`proptest-regressions` artifact on failure, restore the files under
`crates/` at their original paths, and commit them with the fix. Keep
the strategy stable or promote the minimized example to a named test
when changing generators. Proptest replays saved cases before fresh ones.

The marker model runs 64 histories of up to 39 attempted events. It checks
each prefix against an independent revision counter and v1 byte layout,
including rejected epochs, stale sequences, gaps, invalid positions and
wrong ticks. The protocol test checks 128 canonical decimal JSON round
trips and rejects noncanonical alternatives. These are sampled checks.

Run `just mutations` for the PR gate. Both the Rust tests and this gate
run in `just verify`. Budget five minutes for the bounded checks after
dependency download. The dedicated CI job has a 15-minute limit and the
runner limits each Cargo invocation to three minutes. Every Monday at
04:17 UTC and on manual dispatch, CI runs the broader suite, also
available with `python3 scripts/mutations.py --broad`.

At c489732 the kernel tests caught **16/16** boundary and equality
mutants and **29/29** including reversed inequalities. Zero survived.
For example, changing the confidence upper bound from `<=` to `<`
incorrectly rejects 10,000 basis points and fails the guard tests.
No equivalent mutants are excluded. Any future exclusion needs a
reviewed argument showing identical behavior for every reachable input.

The threshold is 100% on every PR across all space-delimited comparisons
in the kernel's single Rust source file, including changed comparisons.
The runner requires at least 16 cases and reports each location and
survivor. Review the inventory when splitting the file or changing guard
syntax. This score covers those operators only. Each run starts with
passing tests in a temporary workspace and changes one operator at a
time. Build failures and timeouts fail the job without earning credit.
