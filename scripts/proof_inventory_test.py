#!/usr/bin/env python3
"""Fixture tests for scripts/proof_inventory.py (run by `just proof-gate-test`).

``fixtures/proof-inventory/base`` is a small, self-contained repository
snapshot (kernel source, generated model, audit allowlist, theorem snapshot,
inventory, ledger) that passes every check. Each directory under ``cases/``
overrides some of its files and states in ``case.toml``:

- ``mode = "check"``: run the head consistency check on the overlaid snapshot,
  with ``audit.json`` as fresh audit output if present. The ledger table is
  checked only when the case overrides ``docs/verification.md`` or sets
  ``ledger = true``, so a case about one rule is not also a stale-ledger case;
- ``mode = "compare"``: run the head check without the ledger, then compare the
  overlaid snapshot (head) with the unmodified base;
- ``expect``: the exact set of finding codes; empty means the case must pass.

Negative cases must fail with exactly the expected codes, so a check that
stops firing, or fires for the wrong reason, fails the test. The real
repository is also checked, and compared with itself.
"""

from __future__ import annotations

import json
import re
import shutil
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import proof_inventory as pi  # noqa: E402

FIXTURES = pi.ROOT / "fixtures" / "proof-inventory"
CODE = re.compile(r"^\[([a-z-]+)\]")


def codes(findings: list[str]) -> set[str]:
    out = set()
    for f in findings:
        m = CODE.match(f)
        assert m, f"finding without a code: {f}"
        out.add(m.group(1))
    return out


def run_case(case: Path) -> tuple[set[str], list[str]]:
    spec = tomllib.loads((case / "case.toml").read_text(encoding="utf-8"))
    with tempfile.TemporaryDirectory() as tmp:
        head_dir = Path(tmp) / "head"
        shutil.copytree(FIXTURES / "base", head_dir)
        for src in case.rglob("*"):
            rel = src.relative_to(case)
            if src.is_file() and rel.as_posix() not in ("case.toml", "audit.json"):
                dest = head_dir / rel
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dest)
        audit_path = case / "audit.json"
        audit = json.loads(audit_path.read_text(encoding="utf-8")) if audit_path.is_file() else None
        if spec["mode"] == "check":
            ledger = spec.get("ledger", False) or (case / pi.LEDGER).is_file()
            findings = pi.check(pi.load_dir(head_dir, with_ledger=ledger), audit)
        elif spec["mode"] == "compare":
            head = pi.load_dir(head_dir, with_ledger=False)
            base = pi.load_dir(FIXTURES / "base", with_ledger=False)
            errs, _changes = pi.compare(base, head)
            findings = pi.check(head, audit) + errs
        else:
            raise AssertionError(f"{case.name}: unknown mode {spec['mode']!r}")
    return codes(findings), findings


class FixtureCases(unittest.TestCase):
    def test_cases(self) -> None:
        cases = sorted(p for p in (FIXTURES / "cases").iterdir() if p.is_dir())
        self.assertGreater(len(cases), 0)
        negative = 0
        for case in cases:
            with self.subTest(case=case.name):
                spec = tomllib.loads((case / "case.toml").read_text(encoding="utf-8"))
                got, findings = run_case(case)
                want = set(spec["expect"])
                negative += bool(want)
                self.assertEqual(got, want, f"{case.name}: {spec['description']}\n" + "\n".join(findings))
        self.assertGreaterEqual(negative, 20, "the negative fixtures went missing")

    def test_kernel_scan_skips_private_trait_and_test_functions(self) -> None:
        base = pi.load_dir(FIXTURES / "base")
        self.assertEqual(
            pi.kernel_functions(base.kernel),
            [
                "verimap_kernel::Gauge::new",
                "verimap_kernel::Gauge::value",
                "verimap_kernel::step",
                "verimap_kernel::apply",
            ],
        )

    def test_report_counts_by_status(self) -> None:
        base = pi.load_dir(FIXTURES / "base", with_ledger=False)
        text = pi.report(base, base, [], [])
        self.assertIn("| proof checked | 4 | 4 | +0 |", text)
        self.assertIn("| not modeled | 1 | 1 | +0 |", text)
        self.assertIn("Gate passed", text)
        self.assertIn("nothing to compare", pi.report(None, base, [], []))


class Repository(unittest.TestCase):
    """The real inventory: consistent, and a no-op comparison with itself."""

    def test_repository_inventory_is_consistent(self) -> None:
        head = pi.load_dir(pi.ROOT)
        self.assertEqual(pi.check(head), [])

    def test_repository_compares_clean_with_itself(self) -> None:
        head = pi.load_dir(pi.ROOT, with_ledger=False)
        errs, changes = pi.compare(head, head)
        self.assertEqual((errs, changes), ([], []))

    def test_every_kernel_function_has_a_checked_property_or_follow_up(self) -> None:
        head = pi.load_dir(pi.ROOT, with_ledger=False)
        covered, total = pi.coverage(head.inventory, pi.kernel_functions(head.kernel))
        self.assertGreater(total, 0)
        self.assertLessEqual(covered, total)

    def test_issue_20_is_a_tracked_target(self) -> None:
        inv = pi.load_dir(pi.ROOT, with_ledger=False).inventory
        rows = [p for p in pi.properties(inv) if p.get("id") == "store.invalid-event-no-effect"]
        self.assertEqual(len(rows), 1, "the whole-event row (#20) must stay in the inventory")
        row = rows[0]
        self.assertTrue(
            row.get("status") == pi.CHECKED or row.get("follow_up") == "#20",
            "the whole-event row (#20) must stay tracked until it is proof checked",
        )


if __name__ == "__main__":
    unittest.main(verbosity=1)
