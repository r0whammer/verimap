-- Properties of the validate-then-apply decision for one bounded chunk
-- replacement (docs/verification.md row 6b), about the Aeneas model of
-- `verimap_kernel::chunk_replace`.
--
-- Scope: one chunk's slot. The store (`crates/verimap-domain/src/store.rs`)
-- holds that slot, computes `inside_site` and `same_content`, and writes the
-- chunk only on `Replaced`; that use is tested, not proved. Nothing here is
-- about a whole scene, a batch, or a replay.
--
-- Every theorem is a total-correctness triple, so each also states that
-- `chunk_replace` returns normally (no panic or overflow) on every input.
module

public import VeriMap.Code.Funs

@[expose] public section

namespace VeriMap

open Aeneas Aeneas.Std Result

/-- A refused replacement (wrong time, outside the site, or refused by the
revision rules) returns the previous slot unchanged; an accepted one leaves
the chunk live at the write's revision. -/
theorem chunk_replace_refusal_preserves (s : Slot) (r st et : U64) (inside same : Bool) :
    chunk_replace s r st et inside same ⦃ c =>
      (c.outcome = .Replaced ∧ c.slot = .Live r) ∨
      (c.outcome ≠ .Replaced ∧ c.slot = s) ⦄ := by
  unfold chunk_replace slot_upsert
  cases s <;> simp only [] <;> split_ifs <;> simp_all [WP.spec_ok]

/-- A replacement is accepted exactly when the event is at the scene tick,
the chunk meets the site, and the chunk's slot is vacant or live at a lower
revision. -/
theorem chunk_replace_replaced_iff (s : Slot) (r st et : U64) (inside same : Bool) :
    chunk_replace s r st et inside same ⦃ c =>
      (c.outcome = .Replaced ↔
        (et = st ∧ inside = true ∧ (s = .Vacant ∨ ∃ cur, s = .Live cur ∧ cur.val < r.val))) ⦄ := by
  unfold chunk_replace slot_upsert
  cases s <;> simp only [] <;> split_ifs <;> simp_all [WP.spec_ok] <;> scalar_tac

/-- The time check runs first: an event not at the scene tick is
`WrongTime`, whatever the rest of its input. -/
theorem chunk_replace_wrong_time (s : Slot) (r st et : U64) (inside same : Bool)
    (h : et ≠ st) :
    chunk_replace s r st et inside same ⦃ c => c.outcome = .WrongTime ∧ c.slot = s ⦄ := by
  unfold chunk_replace
  simp_all [WP.spec_ok]

/-- At the scene tick, a chunk that misses the site is `OutsideSite`
before any revision rule applies. -/
theorem chunk_replace_outside_site (s : Slot) (r t : U64) (same : Bool) :
    chunk_replace s r t t false same ⦃ c => c.outcome = .OutsideSite ∧ c.slot = s ⦄ := by
  unfold chunk_replace
  simp_all [WP.spec_ok]

/-- A revision-rule refusal never reports `Apply` as its reason. -/
theorem chunk_replace_refused_not_apply (s : Slot) (r st et : U64) (inside same : Bool) :
    chunk_replace s r st et inside same ⦃ c => c.outcome ≠ .Refused .Apply ⦄ := by
  unfold chunk_replace slot_upsert
  cases s <;> simp only [] <;> split_ifs <;> simp_all [WP.spec_ok]

end VeriMap
