#!/usr/bin/env python3
"""Decide which CI jobs a change needs, check their results, report nightly failures.

    ci.py plan           which jobs to run -> $GITHUB_OUTPUT
    ci.py summary        fail unless every needed job passed ($NEEDS)
    ci.py nightly-issue  open or update the one issue about nightly failures

Standard library only: these run on a plain runner, without Nix. Tests are in
``ci_test.py``. docs/ci.md explains the jobs and how to add or remove one.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
from fnmatch import fnmatchcase
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# Jobs of .github/workflows/verify.yml that a change may skip. Its other
# checks (`gates`) always run.
JOBS = ("code", "browser", "mutations", "docs", "proofs")

# The first matching pattern decides; `*` also matches `/`. A file that no
# pattern matches is shared or unknown and runs every job, so leave a file
# out unless it is clear which jobs can notice a change to it. crates/ is
# handled by crate_jobs().
RULES: tuple[tuple[str, frozenset[str]], ...] = (
    # The coverage badge is checked against the measured coverage.
    ("docs/badges/*", frozenset({"code"})),
    ("docs/*", frozenset({"docs"})),
    ("guide/*", frozenset({"docs"})),
    ("README.md", frozenset({"docs"})),
    ("CLAUDE.md", frozenset({"docs"})),
    ("fixtures/coverage/*", frozenset({"code"})),
    # Read only by the proof-inventory tests in `gates`.
    ("fixtures/proof-inventory/*", frozenset()),
    ("fixtures/*", frozenset({"code", "browser"})),
    ("schemas/*", frozenset({"code", "browser"})),
    ("web/*", frozenset({"code", "browser"})),
    ("scripts/*.mjs", frozenset({"code", "browser"})),
    ("proofs/*", frozenset({"proofs"})),
)

# Any crate change runs these.
CRATE_JOBS = frozenset({"code", "docs"})
# These run when a crate below, or a workspace crate it depends on, changes.
CRATE_ROOTS: dict[str, tuple[str, ...]] = {
    "browser": ("verimap-wasm", "verimap-gateway"),
    "mutations": ("verimap-kernel", "verimap-domain", "verimap-protocol"),
    "proofs": ("verimap-kernel",),
}

NIGHTLY_TITLE = "Nightly checks are failing on main"
NIGHTLY_LABELS = ("bug", "agent:auto")
BOT = "github-actions%5Bbot%5D"  # github-actions[bot], in a URL


# --- plan --------------------------------------------------------------------


def crate_graph(root: Path) -> dict[str, tuple[str, set[str]]]:
    """Directory under crates/ -> (package name, workspace crates it uses)."""
    shared = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    shared_deps = shared.get("workspace", {}).get("dependencies", {})
    manifests = {
        path.parent.name: tomllib.loads(path.read_text(encoding="utf-8"))
        for path in sorted((root / "crates").glob("*/Cargo.toml"))
    }
    names = {manifest["package"]["name"] for manifest in manifests.values()}

    def used(manifest: dict) -> set[str]:
        out = set()
        for table in (manifest, *manifest.get("target", {}).values()):
            for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
                for key, spec in table.get(kind, {}).items():
                    if isinstance(spec, dict) and spec.get("workspace"):
                        spec = shared_deps.get(key, {})
                    out.add(spec.get("package", key) if isinstance(spec, dict) else key)
        return out & names

    return {d: (m["package"]["name"], used(m)) for d, m in manifests.items()}


def crate_jobs(directory: str, graph: dict[str, tuple[str, set[str]]]) -> frozenset[str]:
    """Jobs for a change inside crates/<directory>."""
    if directory not in graph:
        return frozenset(JOBS)  # deleted, or not a crate
    uses = dict(graph.values())
    jobs = set(CRATE_JOBS)
    for job, roots in CRATE_ROOTS.items():
        reached: set[str] = set()
        queue = list(roots)
        while queue:
            name = queue.pop()
            if name not in uses:
                jobs.add(job)  # CRATE_ROOTS is out of date: do not guess
            elif name not in reached:
                reached.add(name)
                queue += uses[name]
        if graph[directory][0] in reached:
            jobs.add(job)
    return frozenset(jobs)


def jobs_for(path: str, graph: dict[str, tuple[str, set[str]]]) -> tuple[str, frozenset[str]]:
    """The rule a changed file falls under, and the jobs it needs.

    The rule's name never contains text from the change itself.
    """
    parts = path.split("/")
    if parts[0] == "crates" and len(parts) > 2:
        known = parts[1] if parts[1] in graph else "(unknown crate)"
        return f"crates/{known}", crate_jobs(parts[1], graph)
    for pattern, jobs in RULES:
        if fnmatchcase(path, pattern):
            return pattern, jobs
    return "shared or unknown files", frozenset(JOBS)


def git(*args: str) -> str:
    return subprocess.run(
        ["git", *args], cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8"
    ).stdout


def changed_files(event: str, before: str) -> list[str] | None:
    """Files changed by this event, or None if everything must run."""
    if event == "pull_request":
        # GitHub checks out the merge of the pull request into its base.
        if len(git("rev-list", "--parents", "-n1", "HEAD").split()) != 3:
            return None
        base = "HEAD^1"
    elif event == "push" and re.fullmatch(r"[0-9a-f]{40}", before) and set(before) != {"0"}:
        base = before
        known = subprocess.run(
            ["git", "merge-base", "--is-ancestor", base, "HEAD"], cwd=ROOT, capture_output=True
        )
        if known.returncode != 0:  # rewritten history
            return None
    else:
        return None
    # Without rename detection a moved file counts at both paths.
    out = git("diff", "--name-only", "--no-renames", "-z", base, "HEAD")
    return [path for path in out.split("\0") if path]


def plan(files: list[str] | None, root: Path = ROOT) -> tuple[set[str], dict[str, list[str]]]:
    """Needed jobs, and for each the rules that asked for it."""
    why: dict[str, list[str]] = {job: [] for job in JOBS}
    if not files:  # not a change we can compare, or an empty one
        return set(JOBS), {job: ["full run"] for job in JOBS}
    graph = crate_graph(root)
    for path in files:
        rule, jobs = jobs_for(path, graph)
        for job in jobs:
            if rule not in why[job]:
                why[job].append(rule)
    return {job for job in JOBS if why[job]}, why


def append(variable: str, text: str) -> None:
    if path := os.environ.get(variable):
        with open(path, "a", encoding="utf-8") as f:
            f.write(text)


def cmd_plan(event: str, before: str) -> int:
    files = changed_files(event, before)
    needed, why = plan(files)
    append("GITHUB_OUTPUT", "".join(f"{j}={str(j in needed).lower()}\n" for j in JOBS))
    count = "Everything runs" if files is None else f"{len(files)} changed files"
    rows = [f"| {j} | {'yes' if j in needed else 'no'} | {', '.join(why[j])} |" for j in JOBS]
    text = "\n".join([f"### Plan: {count}", "", "| Job | Runs | Because of |", "| --- | --- | --- |", *rows])
    print(text)
    append("GITHUB_STEP_SUMMARY", text + "\n")
    return 0


# --- summary -----------------------------------------------------------------


def problems(needs: dict) -> list[str]:
    """Why the run must not count as passed; empty if it may."""
    out = [f"{job}: missing from the summary's `needs`" for job in ("plan", *JOBS) if job not in needs]
    planned = needs.get("plan", {}).get("outputs", {})
    for job, need in needs.items():
        result = need.get("result")
        if result == "success":
            # A job must not pass while the plan is unreadable.
            if job in JOBS and planned.get(job) not in ("true", "false"):
                out.append(f"{job}: the plan does not say whether it was needed")
        elif result == "skipped" and job in JOBS and planned.get(job) == "false":
            pass  # not needed for this change
        else:
            out.append(f"{job}: {result}")
    return out


def cmd_summary() -> int:
    needs = json.loads(os.environ["NEEDS"])
    found = problems(needs)
    rows = [f"| {job} | {need.get('result')} |" for job, need in needs.items()]
    verdict = "Failed: " + "; ".join(found) if found else "Every check this change needs has passed."
    text = "\n".join(["### Result", "", verdict, "", "| Job | Result |", "| --- | --- |", *rows])
    print(text)
    append("GITHUB_STEP_SUMMARY", text + "\n")
    return 1 if found else 0


# --- nightly-issue -----------------------------------------------------------


def gh_api(path: str, *args: str, body: dict | None = None):
    command = ["gh", "api", path, *args]
    if body is not None:
        command += ["--input", "-"]
    result = subprocess.run(
        command, input=None if body is None else json.dumps(body), check=True,
        stdout=subprocess.PIPE, text=True, encoding="utf-8",
    )
    return json.loads(result.stdout)


def failed_jobs(repo: str, run: str, attempt: str, api=gh_api) -> list[str]:
    try:
        jobs = api(f"repos/{repo}/actions/runs/{run}/attempts/{attempt}/jobs?per_page=100")["jobs"]
    except (subprocess.CalledProcessError, ValueError, KeyError) as e:
        print(f"nightly-issue: could not list the jobs: {e}", file=sys.stderr)
        return ["(the job list could not be read; see the run)"]
    failed = {
        job["name"]: f"[{job['name']}]({job['html_url']}): {job['conclusion']}"
        for job in jobs
        if job["conclusion"] not in (None, "success", "skipped", "neutral")
    }
    # The summary fails whenever another job does.
    causes = [line for name, line in failed.items() if not name.endswith("/ summary")]
    return causes or list(failed.values())


def report_failure(repo: str, title: str, text: str, api=gh_api) -> str:
    """Comment on the open issue with this title, or open one. Returns its URL."""
    # The list endpoint, not search: search lags behind new issues.
    issues = api(f"repos/{repo}/issues?state=open&creator={BOT}&per_page=100")
    ours = [i["number"] for i in issues if i["title"] == title and "pull_request" not in i]
    if ours:
        reply = api(f"repos/{repo}/issues/{min(ours)}/comments", body={"body": text})
    else:
        intro = (
            "The full check suite failed on `main`. Pull requests skip checks they cannot "
            "affect, so this may be the first run to notice. [docs/ci.md]"
            f"(https://github.com/{repo}/blob/main/docs/ci.md) lists the jobs and the `just` "
            "recipe behind each.\n\nWhile this issue is open, further failing nights are added "
            "as comments. Close it when the nightly run passes.\n\n"
        )
        reply = api(
            f"repos/{repo}/issues",
            body={"title": title, "body": intro + text, "labels": list(NIGHTLY_LABELS)},
        )
    return reply["html_url"]


def cmd_nightly_issue() -> int:
    env = os.environ
    repo, run, attempt = env["GITHUB_REPOSITORY"], env["GITHUB_RUN_ID"], env["GITHUB_RUN_ATTEMPT"]
    url = f"{env['GITHUB_SERVER_URL']}/{repo}/actions/runs/{run}/attempts/{attempt}"
    failed = failed_jobs(repo, run, attempt)
    lines = [f"[Nightly run]({url}) at {env['GITHUB_SHA']}:", ""]
    lines += [f"- {job}" for job in failed]
    title = env.get("NIGHTLY_TITLE") or NIGHTLY_TITLE
    print(report_failure(repo, title, "\n".join(lines)))
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("plan")
    p.add_argument("--event", default="")
    p.add_argument("--before", default="")
    sub.add_parser("summary")
    sub.add_parser("nightly-issue")
    args = parser.parse_args(argv)
    if args.command == "plan":
        return cmd_plan(args.event, args.before)
    if args.command == "summary":
        return cmd_summary()
    return cmd_nightly_issue()


if __name__ == "__main__":
    sys.exit(main())
