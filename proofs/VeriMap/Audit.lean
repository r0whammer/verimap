-- Theorem-assumption audit, run by `just audit` (scripts/audit.sh) after
-- `lake build`. Not part of the library.
--
-- Enumerates every theorem declared in the human-authored modules
-- (`VeriMap.Spec.*`, `VeriMap.Properties.*`) from the compiled environment,
-- so a new theorem cannot be left out of the audit, and fails unless each
-- depends only on Lean's standard logical axioms. That rejects `sorry`
-- (`sorryAx`), `native_decide` (`Lean.ofReduceBool`), and any project or
-- generated declaration that is assumed rather than defined, however
-- indirectly a theorem reaches it.
--
-- When `VERIMAP_AUDIT_OUT` names a file, it also writes there, as JSON, each
-- declared theorem's module, statement, axioms, and the generated
-- (`VeriMap.Code.*`) constants its statement mentions.
-- `scripts/proof_inventory.py` compares that with the committed snapshot
-- `proofs/theorems.json` and checks the inventory's theorems against it.
import VeriMap
import Lean

open Lean Elab Command

/-- The only accepted axioms (docs/verification.md). -/
def allowedAxioms : List Name := [``propext, ``Classical.choice, ``Quot.sound]

/-- Modules whose theorems are audited. -/
def auditedModule (m : Name) : Bool :=
  (`VeriMap.Spec).isPrefixOf m || (`VeriMap.Properties).isPrefixOf m

elab "#audit_verimap_theorems" : command => do
  let env ← getEnv
  -- Identifiers avoid `name` and `axioms`: imported syntax makes them tokens.
  let mut checked : Nat := 0
  let mut failures : Array MessageData := #[]
  let mut facts : Array Json := #[]
  for i in [:env.header.moduleNames.size] do
    let some mod := env.header.moduleNames[i]? | continue
    unless auditedModule mod do continue
    let some data := env.header.moduleData[i]? | continue
    for decl in data.constNames do
      let some (.thmInfo thmVal) := env.find? decl | continue
      let deps ← liftCoreM <| collectAxioms decl
      let unexpected := deps.filter (fun a => !allowedAxioms.contains a)
      checked := checked + 1
      -- Auxiliary theorems (equation lemmas, `_proof_N`, private helpers) are
      -- audited too, but only declared theorems are listed.
      unless decl.isInternalDetail do
        logInfo m!"{decl} depends on axioms: {deps.toList}"
        let stmt ← liftTermElabM <| Meta.ppExpr thmVal.type
        let generated := thmVal.type.getUsedConstants.filter fun c =>
          match env.getModuleIdxFor? c with
          | some j => match env.header.moduleNames[j.toNat]? with
            | some m => (`VeriMap.Code).isPrefixOf m
            | none => false
          | none => false
        facts := facts.push <| Json.mkObj [
          ("name", toJson decl.toString),
          ("module", toJson mod.toString),
          ("statement", toJson (toString stmt)),
          ("axioms", toJson (deps.toList.map (·.toString))),
          ("generated", toJson (generated.toList.map (·.toString)))]
      unless unexpected.isEmpty do
        failures := failures.push m!"{decl} depends on {unexpected.toList}"
  if checked == 0 then
    throwError "audit: no theorems found in VeriMap.Spec.* or VeriMap.Properties.*"
  if let some path ← (IO.getEnv "VERIMAP_AUDIT_OUT" : IO _) then
    let out := Json.mkObj [
      ("allowed_axioms", toJson (allowedAxioms.map (·.toString))),
      ("theorems", Json.arr facts)]
    IO.FS.writeFile path out.pretty
  unless failures.isEmpty do
    throwError m!"audit: unexpected axioms\n{MessageData.joinSep failures.toList "\n"}"
  logInfo m!"audit: {checked} theorems (including auxiliary ones) use only {allowedAxioms}"

#audit_verimap_theorems
