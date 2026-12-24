#!/usr/bin/env python3
"""Tests for scripts/merge_gate.py and the workflow that runs it.

``GitHub`` below answers the script's requests from memory, in the shape of
the real replies.
"""

from __future__ import annotations

import contextlib
import io
import json
import re
import subprocess
import sys
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import merge_gate as gate  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
REPO = "owner/repo"
SHA, OLD_SHA = "a" * 40, "b" * 40
START = datetime(2026, 12, 24, 12, tzinfo=timezone.utc)


def at(minute: int) -> str:
    return (START + timedelta(minutes=minute)).strftime("%Y-%m-%dT%H:%M:%SZ")


def actor(name: str | None) -> dict | None:
    if name is None:
        return None
    bot = name.endswith("[bot]")
    return {"__typename": "Bot" if bot else "User", "login": name.removesuffix("[bot]")}


def labeled(name: str, by: str | None = "owner", minute: int = 0) -> dict:
    return {"__typename": "LabeledEvent", "createdAt": at(minute), "actor": actor(by), "label": {"name": name}}


def status(context: str, state: str = "success", by: str = "owner", minute: int = 20, text: str = "") -> dict:
    return {
        "context": context, "state": state, "creator": {"login": by}, "created_at": at(minute),
        "description": text,
    }  # fmt: skip


def issue(*labels: str, number: int = 7, by: str | None = "owner", labeler: str | None = "owner", **changes) -> dict:
    return {
        "number": number, "state": "OPEN", "repository": {"nameWithOwner": REPO}, "author": actor(by),
        "labels": {"nodes": [{"name": name} for name in labels]},
        "timelineItems": {"nodes": [labeled(name, labeler) for name in labels]},
    } | changes  # fmt: skip


class Pull:
    """A low-risk pull request: an agent:auto issue, ordinary files, pushed at
    minute 10 and reviewed at minute 20."""

    def __init__(self, *files: str, **changes):
        self.files = [{"filename": f} for f in files or ("crates/verimap-sim/src/lib.rs", "docs/status.md")]
        self.issues = [issue("P1", "agent:auto")]
        self.statuses = [status("agent-review")]
        self.pushes = [{"timestamp": at(10), "after": SHA}]
        self.labels: list[str] = []
        self.events: list[dict] = []
        self.head_after = None  # the newest commit once the check is over
        self.pr = {
            "state": "OPEN", "baseRefName": "main", "headRefName": "topic", "headRefOid": SHA,
            "isCrossRepository": False, "author": actor("owner"),
            "headRepository": {"nameWithOwner": REPO},
        } | changes  # fmt: skip

    def approve(self, minute: int = 30, by: str | None = "owner") -> Pull:
        self.labels.append("owner-approved")
        self.events.append(labeled("owner-approved", by, minute))
        return self

    def data(self) -> dict:
        return {
            "changedFiles": len(self.files),
            "labels": {"nodes": [{"name": name} for name in self.labels]},
            "timelineItems": {"nodes": self.events},
            "closingIssuesReferences": {"totalCount": len(self.issues), "nodes": self.issues[:2]},
        } | self.pr


class GitHub:
    permissions = {"owner": "admin", "helper": "write", "stranger": "read"}

    def __init__(self, *pulls: Pull):
        self.pulls = dict(enumerate(pulls, 1))
        self.posted: list[tuple[str, dict]] = []
        self.asked: list[str] = []

    def __call__(self, path: str, body: dict | None = None):
        self.asked.append(path)
        if path == "graphql":
            return {"data": {"repository": {"pullRequest": self.pulls[body["variables"]["number"]].data()}}}
        if body is not None:
            self.posted.append((path, body))
            return {}
        path, _, query = path.partition("?")
        parts = path.split("/")
        if match := re.fullmatch(r"repos/[^/]+/[^/]+/commits/(\w+)/statuses", path):
            return next(p.statuses for p in self.pulls.values() if p.pr["headRefOid"] == match[1])
        if parts[3] == "collaborators":
            return {"permission": self.permissions.get(parts[4], "none")}
        if parts[3] == "activity":
            return next(iter(self.pulls.values())).pushes
        if parts[3:] == ["pulls"]:
            return [{"number": n, "head": {"sha": p.pr["headRefOid"]}} for n, p in self.pulls.items()]
        pull = self.pulls[int(parts[4])]
        if parts[5:] == ["files"]:
            page = int(query.split("page=")[-1])
            return pull.files[(page - 1) * 100 : page * 100]
        return {"head": {"sha": pull.head_after or pull.pr["headRefOid"]}}


def answer(pull: Pull) -> gate.Answer:
    return gate.evaluate(REPO, 1, GitHub(pull))


class Case(unittest.TestCase):
    def assertAllowed(self, pull: Pull, text: str = ""):
        got = answer(pull)
        self.assertTrue(got.allowed, got)
        self.assertIn(text, str(got))

    def assertRefused(self, pull: Pull, text: str = ""):
        got = answer(pull)
        self.assertFalse(got.allowed, got)
        self.assertIn(text, " | ".join([*got.needs_owner, *got.to_do]))


class ThreeCases(Case):
    """The three cases of issue #146."""

    def test_a_reviewed_agent_auto_change_is_allowed(self):
        self.assertAllowed(Pull(), "Low-risk")

    def test_an_agent_review_issue_is_refused(self):
        pull = Pull()
        pull.issues = [issue("agent:review")]
        self.assertRefused(pull, "#7 is labelled agent:review")
        self.assertAllowed(pull.approve(), "Approved by the owner")

    def test_a_protected_path_is_refused(self):
        pull = Pull("crates/verimap-sim/src/lib.rs", "Cargo.lock")
        self.assertRefused(pull, "it changes dependencies (*cargo.lock)")
        self.assertAllowed(pull.approve(), "Approved by the owner")


class OwnerApproval(Case):
    def test_it_works_for_every_pull_request(self):
        no_issue = Pull("web/package.json", author=actor("dependabot[bot]"))
        no_issue.issues, no_issue.statuses = [], []
        fork = Pull(".github/workflows/verify.yml", isCrossRepository=True, author=actor("stranger"))
        fork.pr["headRepository"] = {"nameWithOwner": "stranger/repo"}
        huge = Pull(changedFiles=5000)
        for pull in (no_issue, fork, huge):
            self.assertRefused(pull)
            self.assertAllowed(pull.approve(), "Approved by the owner")

    def test_it_ends_with_the_next_push(self):
        for minute in (5, 10):  # before the push, and in the same second
            self.assertRefused(Pull().approve(minute), "approved an older version")
        self.assertAllowed(Pull().approve(11))
        # Setting the label again counts; an older setting does not.
        self.assertAllowed(Pull().approve(5).approve(11))

    def test_it_ends_when_the_target_branch_changes(self):
        for kind in ("BaseRefChangedEvent", "AutomaticBaseChangeSucceededEvent"):
            pull = Pull().approve(30)
            pull.events.append({"__typename": kind, "createdAt": at(40)})
            self.assertRefused(pull, "approved an older version")
            self.assertAllowed(pull.approve(41))

    def test_only_the_owner_can_give_it(self):
        for name in ("helper", "stranger", "owner[bot]", "github-actions[bot]", None):
            self.assertRefused(Pull().approve(by=name), "not set by the owner")
        pull = Pull()
        pull.labels.append("owner-approved")
        self.assertRefused(pull, "cannot tell who set")

    def test_an_event_without_the_label_is_not_enough(self):
        pull = Pull("Cargo.lock").approve()
        pull.labels.clear()  # the owner took it back
        self.assertRefused(pull)

    def test_an_unknown_push_time_is_refused(self):
        late = Pull().approve()
        late.pushes[0]["after"] = OLD_SHA
        none = Pull().approve()
        none.pushes = []
        deleted_fork = Pull(headRepository=None).approve()
        for pull in (late, none, deleted_fork):
            self.assertRefused(pull, "cannot tell when")

    def test_a_branch_name_cannot_change_the_request(self):
        github = GitHub(Pull(headRefName="x&ref=refs/heads/main#/../é").approve())
        gate.evaluate(REPO, 1, github)
        (path,) = [p for p in github.asked if "/activity" in p]
        ref = "refs%2Fheads%2Fx%26ref%3Drefs%2Fheads%2Fmain%23%2F..%2F%C3%A9"
        self.assertEqual(path, f"repos/{REPO}/activity?ref={ref}&per_page=1")

    def test_it_does_not_open_a_closed_or_retargeted_pull_request(self):
        self.assertRefused(Pull(state="MERGED").approve(), "not open")
        self.assertRefused(Pull(baseRefName="other").approve(), "does not target main")


class LinkedIssue(Case):
    def refused(self, *issues: dict, text: str):
        pull = Pull()
        pull.issues = list(issues)
        self.assertRefused(pull, text)

    def test_exactly_one(self):
        self.refused(text="link exactly one issue")
        self.refused(issue("agent:auto"), issue("agent:auto", number=8), text="link exactly one issue")
        unreadable = Pull(closingIssuesReferences={"totalCount": 1, "nodes": []})
        self.assertRefused(unreadable, "link exactly one issue")

    def test_labels(self):
        self.refused(issue(), text="#7 is not labelled agent:auto")
        self.refused(issue("agent:autoo", "auto"), text="#7 is not labelled agent:auto")
        self.refused(issue("agent:auto", "agent:review"), text="#7 is labelled agent:review")
        self.refused(issue("agent:auto", "owner:session"), text="#7 is labelled owner:session")

    def test_who_labelled_it(self):
        for name in ("stranger", "dependabot[bot]", None):
            self.refused(issue("agent:auto", labeler=name), text="cannot tell who labelled")
        self.refused(issue("agent:auto", timelineItems={"nodes": []}), text="cannot tell who labelled")

    def test_who_opened_it(self):
        for name in ("stranger", "dependabot[bot]", None):
            self.refused(issue("agent:auto", by=name), text="opened by someone without write access")
        nightly = Pull()
        nightly.issues = [issue("bug", "agent:auto", by=gate.ACTIONS_BOT, labeler=gate.ACTIONS_BOT)]
        self.assertAllowed(nightly)

    def test_a_done_or_foreign_issue(self):
        self.refused(issue("agent:auto", state="CLOSED"), text="#7 is closed")
        elsewhere = {"nameWithOwner": "stranger/repo"}
        self.refused(issue("agent:auto", repository=elsewhere), text="another repository")

    def test_text_is_never_read(self):
        for word in ("title", "body", "comments", "message"):
            self.assertNotIn(word, gate.QUERY)


class Author(Case):
    def test_strangers_and_forks_need_the_owner(self):
        for name in ("stranger", "dependabot[bot]", "github-actions[bot]", None):
            self.assertRefused(Pull(author=actor(name)), "fork or from someone without write access")
        self.assertRefused(Pull(isCrossRepository=True), "fork or from someone without write access")
        self.assertAllowed(Pull(author=actor("helper")))


class Files(Case):
    def test_files_that_need_the_owner(self):
        for path in (
            # Proofs, the saved scan format, dependencies.
            "proofs/inventory.toml", "proofs/VeriMap/Spec/Slot.lean", "crates/verimap-kernel/src/lib.rs",
            "docs/verification.md", "docs/badges/proofs.json", "fixtures/proof-inventory/base/a.toml",
            "crates/verimap-scan/src/lib.rs", "docs/scan-format.md", "docs/coordinates.md",
            "schemas/scene.json", "fixtures/scan-v1/scan.json", "Cargo.toml", "Cargo.lock",
            "crates/verimap-new/Cargo.toml", "crates/verimap-sim/tests/x/Cargo.lock", "flake.lock",
            "crates/verimap-sim/build.rs", "crates/verimap-sim/tests/package.json",
            # Checks, merge rules, instructions, decisions.
            ".github/workflows/merge-gate.yml", ".github/CODEOWNERS", "scripts/merge_gate.py",
            "scripts/ci.py", "scripts/coverage-scope.json", "scripts/scan-trial/agree.py", "justfile",
            "flake.nix", "clippy.toml", "docs/ci.md", "docs/coverage.md", "docs/merging.md",
            "fixtures/coverage/pass/a.json", "CLAUDE.md", "docs/adr/0005-room-scanning-stack.md",
            # Screens.
            "crates/verimap-app/src/app.rs", "web/src/App.tsx",
            # Not listed: a new kind of file, or a setting that tools read.
            "new-file", "guide/book.toml", "LICENSE", ".gitignore", ".envrc", "android/app/Main.kt",
            "rust-toolchain.toml", "crates/verimap-sim/clippy.toml", "crates/new.rs", "docs/a.html",
            "docs", "docs/site.js", "",
        ):  # fmt: skip
            self.assertIsNotNone(gate.owner_rule(path), path)
            self.assertRefused(Pull("docs/status.md", path or "x"))

    def test_hostile_paths(self):
        for path in (
            "docs/CLAUDE.md", "crates/verimap-sim/src/claude.local.md", "guide/src/AGENTS.md",
            "docs/.claude/commands/merge.md", "crates/verimap-sim/src/.cargo/config.toml",
            "fixtures/.gitignore", "Proofs/VeriMap/Spec/Slot.lean", "CRATES/verimap-kernel/src/lib.rs",
            "crates/Verimap-Kernel/src/lib.rs", "Docs/status.md", "ſcripts/ci.py", "./docs/status.md",
            "docs/status.md\n", "docs/a.md\nproofs/b", "docs\\status.md", "/docs/status.md",
            " docs/status.md", "docs/status.md/x",
        ):  # fmt: skip
            self.assertIsNotNone(gate.owner_rule(path), repr(path))

    def test_files_an_agent_may_change(self):
        for path in (
            "crates/verimap-sim/src/lib.rs", "crates/verimap-coverage/src/a/b.rs",
            "crates/verimap-scan-build/src/lib.rs", "crates/verimap-domain/tests/undo.rs",
            "crates/verimap-coverage/examples/coverage_bench.rs", "crates/verimap-sim/README.md",
            "docs/status.md", "docs/scan-tools.md", "docs/badges/coverage.json",
            "docs/benchmarks/a.json", "guide/src/map.md", "README.md", "fixtures/replay/a.json",
        ):  # fmt: skip
            self.assertIsNone(gate.owner_rule(path), path)

    def test_everything_ci_runs_needs_the_owner(self):
        texts = [p.read_text(encoding="utf-8") for p in [*WORKFLOWS.glob("*.yml"), ROOT / "justfile"]]
        used = set(re.findall(r"(?<![\w/])(?:web/)?scripts/[\w./-]*\w", "\n".join(texts)))
        self.assertIn("scripts/ci.py", used)
        for path in used:
            self.assertIsNotNone(gate.owner_rule(path), path)

    def test_a_renamed_file_counts_at_both_paths(self):
        for new, old in (("docs/a.md", "proofs/a.md"), ("proofs/a.md", "docs/a.md")):
            pull = Pull(new)
            pull.files[0]["previous_filename"] = old
            self.assertRefused(pull, "proofs or what they cover (proofs/*)")

    def test_a_file_on_a_later_page_counts(self):
        many = [f"docs/{i}.md" for i in range(299)]
        self.assertAllowed(Pull(*many, "docs/last.md"))
        self.assertRefused(Pull(*many, "justfile"), "(justfile)")

    def test_no_or_too_many_or_missing_files(self):
        self.assertRefused(Pull(*(f"docs/{i}.md" for i in range(301))), "it changes 301 files")
        self.assertRefused(Pull(changedFiles=0), "it changes 0 files")
        for count in (1, 3, 300):
            self.assertRefused(Pull("docs/a.md", "docs/b.md", changedFiles=count), "incomplete")

    def test_reasons_hold_no_text_from_the_change(self):
        got = answer(Pull("proofs/::error::x", "::set-output name=x::\ny", "docs/@someone.yml"))
        self.assertNotRegex(str(got), r"::|@|someone")

    def test_patterns_are_lower_case(self):
        for _, patterns in gate.NEEDS_OWNER:
            for pattern in patterns:
                self.assertEqual(pattern, pattern.casefold())


class AgentReview(Case):
    def refused(self, *statuses: dict, text: str):
        pull = Pull()
        pull.statuses = list(statuses)
        self.assertRefused(pull, text)

    def test_it_must_have_passed(self):
        self.refused(text="no agent has reviewed")
        self.refused(status("agent-review-2"), status("review"), text="no agent has reviewed")
        for state in ("failure", "error", "pending"):
            self.refused(status("agent-review", state), text="did not pass")

    def test_the_newest_result_counts(self):
        self.refused(status("agent-review", "failure", minute=25), status("agent-review"), text="did not pass")
        pull = Pull()
        pull.statuses = [status("agent-review", minute=25), status("agent-review", "failure")]
        self.assertAllowed(pull)

    def test_it_belongs_to_one_commit(self):
        github = GitHub(Pull())
        gate.evaluate(REPO, 1, github)
        self.assertIn(f"repos/{REPO}/commits/{SHA}/statuses?per_page=100", github.asked)

    def test_who_recorded_it(self):
        for name in ("stranger", "github-actions[bot]", ""):
            self.refused(status("agent-review", by=name), text="without write access")
        self.refused(status("agent-review") | {"creator": None}, text="without write access")

    def test_it_ends_when_the_target_branch_changes(self):
        pull = Pull()
        pull.events.append({"__typename": "BaseRefChangedEvent", "createdAt": at(21)})
        self.assertRefused(pull, "target branch changed")

    def test_a_push_during_the_check(self):
        pull = Pull()
        pull.head_after = OLD_SHA
        self.assertRefused(pull, "a new commit arrived")


class Sweep(unittest.TestCase):
    now = START + timedelta(hours=1)

    def sweep(self, github) -> tuple[int, list[tuple[str, str, str]]]:
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as err:
            code = gate.cmd_sweep(REPO, "https://example.invalid/run", github, self.now)
        self.stderr = err.getvalue()
        return code, [(p.rsplit("/", 1)[1], b["state"], b["description"]) for p, b in github.posted]

    def test_writes_one_status_per_pull_request(self):
        refused = Pull("Cargo.lock", "web/index.html", headRefOid=OLD_SHA)
        github = GitHub(Pull(), refused)
        code, posted = self.sweep(github)
        self.assertEqual(code, 0)
        self.assertEqual([p[:2] for p in posted], [(SHA, "success"), (OLD_SHA, "failure")])
        path, body = github.posted[0]
        self.assertEqual(path, f"repos/{REPO}/statuses/{SHA}")
        self.assertEqual((body["context"], body["target_url"]), ("merge-gate", "https://example.invalid/run"))

    def test_fits_the_limit_of_a_status(self):
        pull = Pull("Cargo.lock", "web/a", "proofs/a", "justfile", "docs/adr/a.md", "x", ".x")
        _, ((_, _, text),) = self.sweep(GitHub(pull))
        self.assertEqual(len(text), 140)
        self.assertTrue(text.startswith("Needs the owner: "))

    def test_repeats_itself_only_after_a_day(self):
        text = str(answer(Pull()))
        for last, writes in (
            (status("merge-gate", by=gate.ACTIONS_BOT, text=text, minute=30), 0),
            (status("merge-gate", by=gate.ACTIONS_BOT, text=text, minute=30 - 24 * 60), 1),
            (status("merge-gate", by=gate.ACTIONS_BOT, text="other", minute=30), 1),
            (status("merge-gate", "failure", by=gate.ACTIONS_BOT, text=text, minute=30), 1),
            (status("merge-gate", by="owner", text=text, minute=30), 1),  # written by hand
        ):
            pull = Pull()
            pull.statuses = [last, *pull.statuses]
            self.assertEqual(len(self.sweep(GitHub(pull))[1]), writes, last)

    def test_one_unreadable_pull_request_does_not_stop_the_others(self):
        github = GitHub(Pull(headRefOid=OLD_SHA), Pull())

        def api(path, body=None):
            if path.endswith("pulls/1/files?per_page=100&page=1"):
                raise ValueError("\n::error::text from outside")
            return github(path, body)

        api.posted = github.posted
        code, posted = self.sweep(api)
        self.assertEqual(code, 1)
        self.assertEqual([p[:2] for p in posted], [(OLD_SHA, "error"), (SHA, "success")])
        self.assertNotRegex(self.stderr, r"(?m)^::")

    def test_a_copy_cannot_block_or_free_the_original(self):
        copy = Pull(isCrossRepository=True, author=actor("stranger"))
        for pulls in ((Pull(), copy), (copy, Pull())):
            self.assertEqual([p[:2] for p in self.sweep(GitHub(*pulls))[1]], [(SHA, "success")])
        self.assertEqual([p[:2] for p in self.sweep(GitHub(copy))[1]], [(SHA, "failure")])

    def test_a_failed_write_is_reported(self):
        github = GitHub(Pull(), Pull(headRefOid=OLD_SHA))

        def api(path, body=None):
            if path.endswith(f"/statuses/{SHA}"):
                raise subprocess.CalledProcessError(1, "gh")
            return github(path, body)

        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(gate.cmd_sweep(REPO, "", api, self.now), 1)
        self.assertEqual(len(github.posted), 1)


class Check(unittest.TestCase):
    def check(self, pull: Pull) -> tuple[int, str, GitHub]:
        github = GitHub(pull)
        with contextlib.redirect_stdout(io.StringIO()) as out:
            code = gate.cmd_check(REPO, 1, github)
        return code, out.getvalue(), github

    def test_names_the_exact_commit_to_merge(self):
        code, out, github = self.check(Pull())
        self.assertEqual(code, 0)
        self.assertIn(f"gh pr merge 1 -R {REPO} --squash --match-head-commit {SHA}\n", out)
        self.assertEqual(github.posted, [])

    def test_lists_every_reason(self):
        pull = Pull("justfile")
        pull.statuses = []
        code, out, github = self.check(pull)
        self.assertEqual(code, 1)
        self.assertIn("- needs the owner: it changes checks", out)
        self.assertIn("- not yet: no agent has reviewed", out)
        self.assertNotIn("gh pr merge", out)
        self.assertEqual(github.posted, [])


class Workflow(unittest.TestCase):
    """What a change to the workflow files would silently break."""

    text = (WORKFLOWS / "merge-gate.yml").read_text(encoding="utf-8")

    def test_runs_only_the_version_on_main(self):
        events = re.findall(r"^  (\w+):", self.text.split("\non:\n")[1].split("\npermissions:")[0], re.M)
        self.assertEqual(events, ["workflow_run", "status", "issues", "workflow_dispatch"])
        self.assertIn("          ref: main\n", self.text)
        self.assertEqual(self.text.count("actions/checkout@"), 1)
        self.assertNotRegex(self.text, r"(?m)^ +if:")

    def test_writes_nothing_but_statuses(self):
        permissions = re.findall(r"^ +([a-z-]+): (read|write)$", self.text, re.M)
        self.assertEqual([name for name, access in permissions if access == "write"], ["statuses"])

    def test_follows_pushes_and_labels(self):
        scope = (WORKFLOWS / "coverage-scope.yml").read_text(encoding="utf-8")
        name = re.search(r"^    workflows: \[(.*)\]$", self.text, re.M)[1]
        self.assertIn(f"\nname: {name}\n", scope)
        types = re.search(r"  pull_request:\n    types: \[(.*)\]\n", scope)[1].split(", ")
        self.assertLessEqual({"opened", "synchronize", "reopened", "labeled", "unlabeled"}, set(types))

    def test_the_ruleset_requires_checks_that_exist(self):
        rules = json.loads((ROOT / ".github" / "merge-gate-ruleset.json").read_text(encoding="utf-8"))
        self.assertEqual((rules["enforcement"], rules["bypass_actors"]), ("active", []))
        by_type = {rule["type"]: rule["parameters"] for rule in rules["rules"]}
        self.assertEqual(set(by_type), {"pull_request", "required_status_checks"})
        checks = by_type["required_status_checks"]["required_status_checks"]
        self.assertEqual([c["context"] for c in checks], ["summary", "scope", gate.GATE])
        # GitHub Actions, so that a status written with a person's login does not count.
        self.assertEqual({c["integration_id"] for c in checks}, {15368})
        for job, workflow in (("summary", "verify.yml"), ("scope", "coverage-scope.yml")):
            self.assertRegex((WORKFLOWS / workflow).read_text(encoding="utf-8"), rf"(?m)^  {job}:$")

    def test_no_job_has_the_name_of_the_status(self):
        for path in WORKFLOWS.glob("*.yml"):
            jobs = path.read_text(encoding="utf-8").split("\njobs:\n")[1]
            self.assertNotRegex(jobs, rf"(?m)^  ({gate.GATE}|{gate.REVIEW}):|^    name: ({gate.GATE}|{gate.REVIEW})$")


if __name__ == "__main__":
    unittest.main()
