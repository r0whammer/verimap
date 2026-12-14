#!/usr/bin/env python3
"""Regression fixtures for scripts/coverage_gate.py.

Each directory in ``fixtures/coverage/`` holds a ``base/`` and a ``head/``
tree (each with its own ``scripts/coverage-scope.json``), optional LCOV
reports (``rust-unit.lcov``, ``rust-all.lcov``, ``web.lcov``), and
``case.json``: a description and a list of runs, each with the gate
arguments, extra environment, the expected exit status, and text the output
must or must not contain. Changed lines come from diffing the two trees.

``just coverage`` runs this before measuring, so CI and ``just verify`` fail
if the gate stops catching an uncovered line, an omitted file, or an
expanded exclusion.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GATE = ROOT / "scripts" / "coverage_gate.py"
FIXTURES = ROOT / "fixtures" / "coverage"
REQUIRED = {"uncovered-line", "omitted-file", "expanded-exclusion"}


def run_case(case: Path, run: dict) -> tuple[int, str, str]:
    args = list(run["args"])
    args += ["--root", str(case / "head"), "--base-dir", str(case / "base")]
    if args[0] == "gate":
        args += [
            "--rust-unit", str(case / "rust-unit.lcov"),
            "--rust-all", str(case / "rust-all.lcov"),
            "--web", str(case / "web.lcov"),
        ]
    env = {k: v for k, v in os.environ.items() if k not in {"VERIMAP_COVERAGE_SCOPE_APPROVED", "COVERAGE_BASE"}}
    env.update(run.get("env", {}))
    with tempfile.TemporaryDirectory() as tmp:
        summary = Path(tmp) / "summary.md"
        proc = subprocess.run(
            [sys.executable, str(GATE), *args, "--summary", str(summary)],
            capture_output=True,
            text=True,
            env=env,
            check=False,
        )
        md = summary.read_text(encoding="utf-8") if summary.exists() else ""
    return proc.returncode, proc.stdout + proc.stderr, md


class CoverageGateFixtures(unittest.TestCase):
    def test_required_fixtures_exist(self) -> None:
        present = {p.name for p in FIXTURES.iterdir() if p.is_dir()}
        self.assertTrue(REQUIRED <= present, f"missing fixtures: {sorted(REQUIRED - present)}")

    def test_fixtures(self) -> None:
        cases = sorted(p for p in FIXTURES.iterdir() if (p / "case.json").is_file())
        self.assertTrue(cases)
        for case in cases:
            spec = json.loads((case / "case.json").read_text(encoding="utf-8"))
            for i, run in enumerate(spec["runs"]):
                with self.subTest(case=case.name, run=i, args=run["args"]):
                    status, out, md = run_case(case, run)
                    self.assertEqual(status, run["exit"], out)
                    for text in run.get("contains", []):
                        self.assertIn(text, out)
                    for text in run.get("excludes", []):
                        self.assertNotIn(text, out)
                    # Every run writes a summary with the result first.
                    self.assertIn("**Result:**", md)
                    if run["args"][0] == "gate":
                        self.assertIn("### Rust (production sources)", md)
                        self.assertIn("### Web (pure modules)", md)
                    self.assertIn("### Scope changes", md)
                    self.assertIn("### Exceptions", md)


if __name__ == "__main__":
    result = unittest.main(argv=[sys.argv[0]], exit=False, verbosity=1).result
    if not result.wasSuccessful():
        sys.exit(1)
    print("coverage: gate fixtures passed")
