#!/usr/bin/env python3
"""Tests for scripts/ci.py and for the workflow files it relies on."""

from __future__ import annotations

import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ci  # noqa: E402

ALL = set(ci.JOBS)
WORKFLOWS = ci.ROOT / ".github" / "workflows"


def needed(*files: str) -> set[str]:
    return ci.plan(list(files))[0]


class Plan(unittest.TestCase):
    def test_docs_only(self):
        self.assertEqual(needed("docs/status.md", "guide/src/map.md", "README.md"), {"docs"})
        self.assertEqual(needed("docs/badges/coverage.json"), {"code"})

    def test_rust_only(self):
        self.assertEqual(needed("crates/verimap-sim/src/lib.rs"), {"code", "docs", "browser"})
        self.assertEqual(
            needed("crates/verimap-domain/src/lib.rs"), {"code", "docs", "browser", "mutations"}
        )

    def test_kernel_runs_the_proofs(self):
        for path in ("src/lib.rs", "Cargo.toml", "tests/new.rs"):
            self.assertEqual(needed(f"crates/verimap-kernel/{path}"), ALL)

    def test_web_and_proofs(self):
        self.assertEqual(needed("web/src/App.tsx"), {"code", "browser"})
        self.assertEqual(needed("schemas/scene.json"), {"code", "browser"})
        self.assertEqual(needed("proofs/VeriMap/Spec/Slot.lean"), {"proofs"})
        self.assertEqual(needed("fixtures/proof-inventory/base/a.toml"), set())

    def test_shared_and_unknown_files_run_everything(self):
        for path in (
            "Cargo.toml", "Cargo.lock", "clippy.toml", "flake.nix", "flake.lock", "justfile",
            ".github/workflows/verify.yml", ".github/actions/nix-shell/build.sh", ".gitattributes",
            "scripts/ci.py", "scripts/translate.sh", "android/build.gradle", "new-file",
            "crates/README.md", "crates/no-such-crate/src/lib.rs", "Docs/x.md", "sub/README.md",
            "::error::x\n", "docs", "web",
        ):  # fmt: skip
            self.assertEqual(needed(path), ALL, path)

    def test_mixed_change_is_the_union(self):
        self.assertEqual(needed("docs/a.md", "proofs/a.lean"), {"docs", "proofs"})
        self.assertEqual(needed("docs/a.md", "unknown"), ALL)

    def test_no_file_list_runs_everything(self):
        self.assertEqual(ci.plan(None)[0], ALL)
        self.assertEqual(ci.plan([])[0], ALL)

    def test_reasons_hold_no_text_from_the_change(self):
        _, why = ci.plan(["crates/$(id)/x.rs", "docs/`id`.md"])
        self.assertEqual(why["docs"], ["crates/(unknown crate)", "docs/*"])

    def test_crate_roots_exist(self):
        names = {name for name, _ in ci.crate_graph(ci.ROOT).values()}
        for job, roots in ci.CRATE_ROOTS.items():
            self.assertLessEqual(set(roots), names, f"CRATE_ROOTS[{job!r}]")

    def test_new_crates_follow_their_dependencies(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            manifests = {
                "verimap-kernel": "",
                "verimap-domain": "",
                "verimap-protocol": "",
                "verimap-gateway": "[target.'cfg(unix)'.dependencies]\nleaf = {path = '../leaf'}",
                "verimap-wasm": "[build-dependencies]\nrenamed.workspace = true",
                "leaf": "",
                "shared": "[dev-dependencies]\ndeep = {path = '../deep'}\nserde = '1'",
                "deep": "",
                "alone": "",
            }
            (root / "Cargo.toml").write_text(
                "[workspace.dependencies]\nrenamed = {path = 'crates/shared', package = 'shared'}"
            )
            for name, rest in manifests.items():
                (root / "crates" / name).mkdir(parents=True)
                manifest = f"[package]\nname = '{name}'\n{rest}"
                (root / "crates" / name / "Cargo.toml").write_text(manifest)
            for name, browser in (("leaf", 1), ("shared", 1), ("deep", 1), ("alone", 0)):
                jobs = ci.plan([f"crates/{name}/src/lib.rs"], root)[0]
                self.assertEqual(jobs, {"code", "docs"} | ({"browser"} if browser else set()), name)


class ChangedFiles(unittest.TestCase):
    """Against a real repository, since the merge commit matters."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.addCleanup(setattr, ci, "ROOT", ci.ROOT)
        ci.ROOT = Path(tmp.name)
        self.git("init", "-qb", "main")
        self.git("config", "user.name", "test")
        self.git("config", "user.email", "test@example.invalid")
        self.git("config", "commit.gpgsign", "false")
        self.first = self.commit("old.md")
        self.git("switch", "-qc", "topic")
        self.git("mv", "old.md", "ünï code.md")
        self.git("commit", "-qm", "move")
        self.git("switch", "-q", "main")
        self.second = self.commit("on-main.rs")

    def git(self, *args: str) -> str:
        return subprocess.run(
            ["git", *args], cwd=ci.ROOT, check=True, capture_output=True, text=True
        ).stdout.strip()

    def commit(self, name: str) -> str:
        (ci.ROOT / name).write_text(name)
        self.git("add", ".")
        self.git("commit", "-qm", name)
        return self.git("rev-parse", "HEAD")

    def test_pull_request_lists_only_its_own_changes(self):
        self.git("merge", "-q", "--no-ff", "-m", "merge", "topic")
        files = ci.changed_files("pull_request", "")
        self.assertEqual(sorted(files), ["old.md", "ünï code.md"])

    def test_pull_request_without_a_merge_commit(self):
        self.assertIsNone(ci.changed_files("pull_request", ""))

    def test_push(self):
        self.assertEqual(ci.changed_files("push", self.first), ["on-main.rs"])
        for before in ("", "0" * 40, "f" * 40, "--output=x", self.git("rev-parse", "topic")):
            self.assertIsNone(ci.changed_files("push", before), before)

    def test_other_events_run_everything(self):
        for event in ("schedule", "workflow_dispatch", ""):
            self.assertIsNone(ci.changed_files(event, self.first))


class Summary(unittest.TestCase):
    def needs(self, skipped: tuple[str, ...] = (), **results: str) -> dict:
        out = {"plan": {"result": "success", "outputs": {}}, "gates": {"result": "success"}}
        for job in ci.JOBS:
            out["plan"]["outputs"][job] = "false" if job in skipped else "true"
            out[job] = {"result": "skipped" if job in skipped else "success"}
        for job, result in results.items():
            out[job]["result"] = result
        return out

    def test_passes(self):
        self.assertEqual(ci.problems(self.needs()), [])
        self.assertEqual(ci.problems(self.needs(skipped=ci.JOBS)), [])

    def test_a_needed_job_must_succeed(self):
        for job in (*ci.JOBS, "gates", "plan"):
            for result in ("failure", "cancelled", "skipped", "", "new-state"):
                self.assertTrue(ci.problems(self.needs(**{job: result})), f"{job} {result}")

    def test_an_unneeded_job_may_only_be_skipped(self):
        for result in ("failure", "cancelled"):
            self.assertTrue(ci.problems(self.needs(skipped=("docs",), docs=result)), result)

    def test_a_missing_plan_or_job_fails(self):
        no_outputs = self.needs(skipped=ci.JOBS)
        no_outputs["plan"]["outputs"] = {}
        self.assertEqual(len(ci.problems(no_outputs)), len(ci.JOBS))
        for job in ("plan", *ci.JOBS):
            needs = self.needs()
            del needs[job]
            self.assertTrue(ci.problems(needs), job)


class NightlyIssue(unittest.TestCase):
    def run_with(self, issues: list[dict]) -> list[tuple[str, dict]]:
        posted = []

        def api(path, body=None):
            if body is None:
                return issues
            posted.append((path, body))
            return {"html_url": "https://example.invalid"}

        ci.report_failure("o/r", "T", "text", api)
        return posted

    def test_opens_one_labelled_issue(self):
        other = [{"number": 1, "title": "T 2"}, {"number": 2, "title": "T", "pull_request": {}}]
        ((path, body),) = self.run_with(other)
        self.assertEqual(path, "repos/o/r/issues")
        self.assertEqual(body["labels"], ["bug", "agent:auto"])
        self.assertTrue(body["body"].endswith("text"))

    def test_updates_the_open_issue(self):
        ((path, body),) = self.run_with([{"number": 9, "title": "T"}, {"number": 7, "title": "T"}])
        self.assertEqual((path, body), ("repos/o/r/issues/7/comments", {"body": "text"}))

    def test_lists_failed_jobs(self):
        def api(path):
            job = {"html_url": "u"}
            return {"jobs": [
                {**job, "name": "a", "conclusion": "success"},
                {**job, "name": "b", "conclusion": "failure"},
                {**job, "name": "c", "conclusion": "cancelled"},
                {**job, "name": "d", "conclusion": None},
                {**job, "name": "checks / summary", "conclusion": "failure"},
            ]}  # fmt: skip

        self.assertEqual(ci.failed_jobs("o/r", "1", "1", api), ["[b](u): failure", "[c](u): cancelled"])

        def summary_only(path):
            return {"jobs": [api(path)["jobs"][-1]]}

        self.assertEqual(len(ci.failed_jobs("o/r", "1", "1", summary_only)), 1)

        def broken(path):
            raise subprocess.CalledProcessError(1, "gh")

        self.assertEqual(len(ci.failed_jobs("o/r", "1", "1", broken)), 1)


class Workflows(unittest.TestCase):
    """The parts of the workflow files that a mistake would silently break."""

    verify = (WORKFLOWS / "verify.yml").read_text(encoding="utf-8")

    def job(self, name: str) -> str:
        match = re.search(rf"^  {name}:\n((?:    .*\n|\n|  #.*\n)+)", self.verify, re.M)
        self.assertIsNotNone(match, name)
        return match[1]

    def test_the_summary_needs_every_job(self):
        jobs = re.findall(r"^  ([a-z-]+):$", self.verify.split("\njobs:\n")[1], re.M)
        summary = self.job("summary")
        needs = re.search(r"needs: \[(.*)\]", summary)[1].split(", ")
        self.assertEqual(sorted(jobs), sorted([*needs, "summary"]))
        self.assertEqual(sorted(needs), sorted(["plan", "gates", *ci.JOBS]))
        self.assertRegex(summary, r"(?m)^    if: always\(\)$")

    def test_each_job_follows_the_plan(self):
        plan = self.job("plan")
        for job in ci.JOBS:
            self.assertIn(f"      {job}: ${{{{ steps.plan.outputs.{job} }}}}\n", plan)
            self.assertIn(f"    if: needs.plan.outputs.{job} == 'true'\n", self.job(job))
            self.assertNotIn("continue-on-error", self.job(job))

    def test_every_browser_project_runs(self):
        config = (ci.ROOT / "web" / "playwright.config.ts").read_text(encoding="utf-8")
        projects = re.findall(r"\bname: '([a-z-]+)'", config)
        shards = re.findall(r"^ +projects: (.*)$", self.job("browser"), re.M)
        self.assertEqual(sorted(projects), sorted(" ".join(shards).split()))

    def test_actions_are_pinned_and_scripts_take_no_expressions(self):
        paths = [*WORKFLOWS.glob("*.yml"), *(ci.ROOT / ".github" / "actions").glob("*/action.yml")]
        for path in paths:
            text = path.read_text(encoding="utf-8")
            for use in re.findall(r"\buses: (\S+)", text):
                self.assertRegex(use, r"^(\./|[\w./-]+@[0-9a-f]{40}$)", path.name)
            for script in re.findall(r"^( +)run: \|\n((?:\1  .*\n|\n)+)|^ +run: (.*)$", text, re.M):
                self.assertNotIn("${{", "".join(script), path.name)

    def test_only_the_nightly_report_and_the_merge_gate_may_write(self):
        known = {"nightly.yml": ["      issues: write"], "merge-gate.yml": ["      statuses: write"]}
        for path in WORKFLOWS.glob("*.yml"):
            writes = re.findall(r"^ +[a-z-]+: write$", path.read_text(encoding="utf-8"), re.M)
            self.assertEqual(writes, known.get(path.name, []), path.name)


if __name__ == "__main__":
    unittest.main()
