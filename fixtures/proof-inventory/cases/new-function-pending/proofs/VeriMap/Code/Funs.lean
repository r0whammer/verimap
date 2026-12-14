-- Fixture model for scripts/proof_inventory_test.py (not compiled).
namespace Fix

/-- [verimap_kernel::{impl core::default::Default for verimap_kernel::Gauge}::default]:
    Visibility: public -/
def Gauge.Insts.CoreDefaultDefault.default : Result Gauge := ok { v := 0#u16 }

/-- [verimap_kernel::{verimap_kernel::Gauge}::new]:
    Visibility: public -/
def Gauge.new
  (v : Std.U16) : Result (core.result.Result Gauge Error) := do
  sorry

/-- [verimap_kernel::{verimap_kernel::Gauge}::value]:
    Visibility: public -/
def Gauge.impl.value (self : Gauge) : Result Std.U16 := do
  ok self.v

/-- [verimap_kernel::step]:
    Visibility: public -/
def step (last : Std.U64) : Result (core.result.Result Std.U64 Error) := do
  sorry

/-- [verimap_kernel::apply]:
    Visibility: public -/
def apply (state : Std.U64) (next : Std.U64) : Result Std.U64 := do
  sorry

/-- [verimap_kernel::reset]:
    Visibility: public -/
def reset (state : Std.U64) : Result Std.U64 := do
  ok state

end Fix
