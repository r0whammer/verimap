# Fixture ledger

<!-- proof-inventory:begin; generated from proofs/inventory.toml by `just proof-inventory` -->

| # | ID | Property | Production symbol | Generated Lean symbol | Preconditions | Theorems (`proofs/VeriMap/Properties/`) | Extra assumptions | Status | Last checked |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | `gauge.bounds` | Gauge accepts exactly 0..=100 | `verimap_kernel::Gauge::new` | `Fix.Gauge.new` | none | `Fix.lean`: `Fix.Gauge.new_spec`, `Fix.Gauge.new_le` | none | proof checked | fixture |
| 2 | `gauge.value` | The accessor returns the stored value | `verimap_kernel::Gauge::value` | `Fix.Gauge.impl.value` | none | `Fix.lean`: `Fix.Gauge.impl.value_spec` | none | proof checked | fixture |
| 3 | `gauge.roundtrip` | A constructed gauge reads back its value | `verimap_kernel::Gauge::new`, `verimap_kernel::Gauge::value` | `Fix.Gauge.impl.value`, `Fix.Gauge.new` | none | `Fix.lean`: `Fix.Gauge.roundtrip` | none | proof checked | fixture |
| 4 | `step.next` | The step is last + 1 and never wraps | `verimap_kernel::step` | `Fix.step` | none | `Fix.lean`: `Fix.step_spec` | the caller passes the state it holds | proof checked | fixture |
| 5 | `apply.no-effect` | A refused apply leaves the state unchanged | `verimap_kernel::apply` | — | — | — | none | not modeled (#20) | — |

<!-- proof-inventory:end -->

Prose after the table is not generated.
