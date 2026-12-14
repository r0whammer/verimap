-- Clock component of verification ledger row 6.
module

public import VeriMap.Code.Funs

@[expose] public section

namespace VeriMap

open Aeneas Aeneas.Std Result

/-- Both rejection paths preserve the input tick. Only a strictly later
request with a matching timestamp can advance the clock. -/
theorem advance_clock_spec (current requested timestamp : U64) :
    advance_clock current requested timestamp ⦃ r => match r with
      | .NotAdvanced tick => tick = current ∧ requested ≤ current
      | .WrongTime tick => tick = current ∧ current < requested ∧ timestamp ≠ requested
      | .Advanced tick => tick = requested ∧ current < requested ∧ timestamp = requested ⦄ := by
  unfold advance_clock
  step*

end VeriMap
