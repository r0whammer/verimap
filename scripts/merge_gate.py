#!/usr/bin/env python3
"""Decide whether a pull request may be merged (docs/merging.md).

    merge_gate.py check <number>  print the answer for one pull request; reads only
    merge_gate.py sweep           answer for every open pull request, written as
                                  the `merge-gate` status of its newest commit

A pull request may be merged if the owner approved this version of it, or if
it is low-risk and an agent reviewed its newest commit. Anything unclear is
refused. Titles, descriptions, branch names and comments decide nothing.

A pull request must not be judged by its own rules, so run the version on
main. This file needs only the standard library, `gh`, and no other file:

    git show origin/main:scripts/merge_gate.py | python3 - check 123

Tests are in ``merge_gate_test.py``.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone
from fnmatch import fnmatchcase
from urllib.parse import quote

BASE = "main"
GATE = "merge-gate"  # the status this script writes
REVIEW = "agent-review"  # the status a reviewing agent writes
APPROVED = "owner-approved"  # the label the owner sets on a pull request
AUTO = "agent:auto"
NOT_AUTO = ("agent:review", "owner:session")
# Opens the issue about failed nightly checks, labelled agent:auto. Only
# workflows of this repository can act as this user.
ACTIONS_BOT = "github-actions[bot]"
# More than this is not low-risk. GitHub itself lists at most 3000 files.
MAX_FILES = 300

# Files that always need the owner, by reason. Patterns are lower case and
# ignore case; `*` also matches `/`.
NEEDS_OWNER: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("proofs or what they cover", (
        "proofs/*", "*.lean", "crates/verimap-kernel/*", "docs/verification.md",
        "docs/badges/proofs.json", "docs/badges/lean.json", "fixtures/proof-inventory/*",
    )),
    ("the saved scan format", (
        "crates/verimap-scan/*", "docs/scan-format.md", "docs/coordinates.md", "schemas/*",
        "fixtures/*scan*",
    )),
    ("dependencies", (
        "*cargo.toml", "*cargo.lock", "flake.lock", "*package.json", "*pnpm-lock.yaml", "*build.rs",
    )),
    ("checks, merge rules or agent instructions", (
        ".github/*", "scripts/*", "justfile", "flake.nix", "clippy.toml", "docs/ci.md",
        "docs/coverage.md", "docs/merging.md", "fixtures/coverage/*", "*claude*.md", "*agents.md",
    )),
    ("recorded decisions", ("docs/adr/*",)),
    ("how the app looks", ("crates/verimap-app/*", "web/*")),
    # Tools read these as settings in any folder: .cargo, .claude, .gitignore.
    ("hidden files", (".*", "*/.*")),
)  # fmt: skip

# Files an agent may change without the owner. A file that is in neither list
# needs the owner, so a new kind of file is safe until someone decides.
OPEN = (
    "crates/*/src/*", "crates/*/tests/*", "crates/*/examples/*", "crates/*/benches/*",
    "crates/*/proptest-regressions/*", "crates/*/README.md", "docs/*.md", "docs/benchmarks/*",
    "docs/badges/coverage.json", "fixtures/*", "guide/src/*.md", "README.md",
)  # fmt: skip

QUERY = """
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      state baseRefName headRefName headRefOid isCrossRepository changedFiles
      author { __typename login }
      headRepository { nameWithOwner }
      labels(first: 100) { nodes { name } }
      timelineItems(last: 100, itemTypes: [
        LABELED_EVENT, BASE_REF_CHANGED_EVENT, AUTOMATIC_BASE_CHANGE_SUCCEEDED_EVENT
      ]) {
        nodes {
          __typename
          ... on LabeledEvent { createdAt actor { __typename login } label { name } }
          ... on BaseRefChangedEvent { createdAt }
          ... on AutomaticBaseChangeSucceededEvent { createdAt }
        }
      }
      closingIssuesReferences(first: 2) {
        totalCount
        nodes {
          number state
          repository { nameWithOwner }
          author { __typename login }
          labels(first: 100) { nodes { name } }
          timelineItems(last: 100, itemTypes: [LABELED_EVENT]) {
            nodes { ... on LabeledEvent { actor { __typename login } label { name } } }
          }
        }
      }
    }
  }
}
"""


@dataclass
class Answer:
    sha: str = ""
    # The owner approved this version; nothing else matters then.
    approved: bool = False
    # What only the owner can settle, and what the agents still have to do.
    needs_owner: list[str] = field(default_factory=list)
    to_do: list[str] = field(default_factory=list)

    @property
    def allowed(self) -> bool:
        return self.approved or not (self.needs_owner or self.to_do)

    def __str__(self) -> str:
        if self.approved:
            return "Approved by the owner"
        if self.needs_owner:
            return "Needs the owner: " + "; ".join(self.needs_owner)
        if self.to_do:
            return "Not yet: " + "; ".join(self.to_do)
        return "Low-risk, and an agent reviewed this commit"


def gh_api(path: str, body: dict | None = None):
    command = ["gh", "api", path]
    if body is not None:
        command += ["--input", "-"]
    result = subprocess.run(
        command, input=None if body is None else json.dumps(body), check=True,
        stdout=subprocess.PIPE, text=True, encoding="utf-8",
    )
    return json.loads(result.stdout)


def remember(api):
    """Send each read request once: a workflow has 1000 requests an hour."""
    seen: dict = {}

    def call(path: str, body: dict | None = None):
        if body is not None:
            return api(path, body)
        if path not in seen:
            seen[path] = api(path)
        return seen[path]

    return call


def login(actor: dict | None) -> str:
    """The user's name as the REST API writes it, or "" for a deleted user."""
    if not actor:
        return ""
    return actor["login"] + ("[bot]" if actor["__typename"] == "Bot" else "")


def names(labels: dict) -> set[str]:
    return {node["name"] for node in labels["nodes"]}


def last_labeled(item: dict, label: str) -> dict | None:
    """The latest event that set this label."""
    events = [e for e in item["timelineItems"]["nodes"] if (e.get("label") or {}).get("name") == label]
    return events[-1] if events else None


# --- the rules -----------------------------------------------------------------


def owner_rule(path: str) -> tuple[str, str] | None:
    """Why this file needs the owner: a reason and the pattern it matched.

    Neither holds text from the change itself.
    """
    lower = path.casefold()
    for reason, patterns in NEEDS_OWNER:
        for pattern in patterns:
            if fnmatchcase(lower, pattern):
                return reason, pattern
    if any(fnmatchcase(path, pattern) for pattern in OPEN):
        return None
    return "files that no rule in scripts/merge_gate.py lists", ""


def file_problems(repo: str, number: int, count: int, api) -> list[str]:
    if not 0 < count <= MAX_FILES:
        return [f"it changes {count} files (an agent may merge 1 to {MAX_FILES})"]
    files: list[dict] = []
    for page in range(1, MAX_FILES // 100 + 1):
        files += api(f"repos/{repo}/pulls/{number}/files?per_page=100&page={page}")
        if len(files) < page * 100:
            break
    if len(files) != count:
        return ["GitHub's list of changed files is incomplete"]
    # A renamed file counts at both paths.
    paths = {f[key] for f in files for key in ("filename", "previous_filename") if f.get(key)}
    found: dict[str, set[str]] = {}
    for rule in filter(None, map(owner_rule, paths)):
        found.setdefault(rule[0], set()).add(rule[1])
    return [
        f"it changes {reason}" + (f" ({', '.join(sorted(patterns))})" if any(patterns) else "")
        for reason, patterns in sorted(found.items())
    ]


def check_issue(answer: Answer, repo: str, links: dict, trusted) -> None:
    """The issue that GitHub will close with this pull request.

    The author chooses it, so the reviewing agent checks that it fits.
    """
    if links["totalCount"] != 1 or len(links["nodes"]) != 1:
        answer.to_do.append("link exactly one issue (`Closes #N` in the description)")
        return
    issue = links["nodes"][0]
    if issue["repository"]["nameWithOwner"].casefold() != repo.casefold():
        answer.to_do.append("the linked issue is in another repository")
        return
    name, labels = f"#{issue['number']}", names(issue["labels"])
    if issue["state"] != "OPEN":
        answer.to_do.append(f"{name} is closed")
    wrong = [label for label in NOT_AUTO if label in labels]
    if wrong or AUTO not in labels:
        answer.needs_owner.append(f"{name} is labelled {wrong[0]}" if wrong else f"{name} is not labelled {AUTO}")
    elif not trusted(login((last_labeled(issue, AUTO) or {}).get("actor"))):
        answer.needs_owner.append(f"cannot tell who labelled {name} {AUTO}")
    # The author of an issue can change its text after it was labelled.
    if not trusted(login(issue["author"])):
        answer.needs_owner.append(f"{name} was opened by someone without write access")


def base_changes(pr: dict) -> list[datetime]:
    """When the pull request was pointed at another branch, which changes its content."""
    events = pr["timelineItems"]["nodes"]
    return [when(e["createdAt"]) for e in events if e["__typename"] != "LabeledEvent"]


def when(text: str) -> datetime:
    return datetime.fromisoformat(text)


def approval_problem(repo: str, pr: dict, api) -> str:
    """Why the owner's label does not count; "" if it does."""
    event = last_labeled(pr, APPROVED)
    if event is None:
        return f"cannot tell who set {APPROVED}"
    if login(event["actor"]).casefold() != repo.split("/")[0].casefold():
        return f"{APPROVED} was not set by the owner"
    # GitHub's own record of pushes. The dates in a commit are written by its
    # author and prove nothing.
    pushes = []
    if pr["headRepository"]:
        ref = quote(f"refs/heads/{pr['headRefName']}", safe="")
        head = pr["headRepository"]["nameWithOwner"]
        pushes = api(f"repos/{head}/activity?ref={ref}&per_page=1")
    if not pushes or pushes[0]["after"] != pr["headRefOid"]:
        return "cannot tell when the newest commit was pushed"
    if when(event["createdAt"]) <= max([when(pushes[0]["timestamp"]), *base_changes(pr)]):
        return f"the owner approved an older version (remove {APPROVED} and set it again)"
    return ""


def review_problem(repo: str, pr: dict, can_write, api) -> str:
    """Why there is no valid agent review of the newest commit; "" if there is."""
    statuses = api(f"repos/{repo}/commits/{pr['headRefOid']}/statuses?per_page=100")
    review = next((s for s in statuses if s["context"] == REVIEW), None)  # newest first
    if review is None:
        return "no agent has reviewed the newest commit"
    if not can_write((review["creator"] or {}).get("login", "")):
        return f"{REVIEW} was set by someone without write access"
    if review["state"] != "success":
        return "the agent review did not pass"
    if any(when(review["created_at"]) <= changed for changed in base_changes(pr)):
        return "the target branch changed after the agent review"
    return ""


def evaluate(repo: str, number: int, api=gh_api) -> Answer:
    owner, name = repo.split("/")
    variables = {"owner": owner, "name": name, "number": number}
    reply = api("graphql", {"query": QUERY, "variables": variables})
    pr = reply["data"]["repository"]["pullRequest"]
    answer = Answer(pr["headRefOid"])
    if pr["state"] != "OPEN":
        answer.to_do.append("it is not open")
    if pr["baseRefName"] != BASE:
        answer.to_do.append(f"it does not target {BASE}")
    if APPROVED in names(pr["labels"]):
        problem = approval_problem(repo, pr, api)
        if problem:
            answer.needs_owner.append(problem)
        elif not answer.to_do:
            answer.approved = True
            return answer

    def can_write(user: str) -> bool:
        path = f"repos/{repo}/collaborators/{quote(user, safe='')}/permission"
        return bool(user) and api(path)["permission"] in ("admin", "write")

    def trusted(user: str) -> bool:
        return user == ACTIONS_BOT or can_write(user)

    if pr["isCrossRepository"] or not can_write(login(pr["author"])):
        answer.needs_owner.append("it comes from a fork or from someone without write access")
    check_issue(answer, repo, pr["closingIssuesReferences"], trusted)
    answer.needs_owner += file_problems(repo, number, pr["changedFiles"], api)
    if problem := review_problem(repo, pr, can_write, api):
        answer.to_do.append(problem)
    # The answers above came one after the other.
    if answer.allowed and api(f"repos/{repo}/pulls/{number}")["head"]["sha"] != answer.sha:
        answer.to_do.append("a new commit arrived during this check")
    return answer


# --- commands ------------------------------------------------------------------


def cmd_check(repo: str, number: int, api=gh_api) -> int:
    answer = evaluate(repo, number, remember(api))
    print(f"#{number} at {answer.sha}: {'allowed' if answer.allowed else 'not allowed'}")
    if answer.allowed:
        print(f"{answer}. To merge exactly this commit:")
        print(f"  gh pr merge {number} -R {repo} --squash --match-head-commit {answer.sha}")
        return 0
    for reason in answer.needs_owner:
        print(f"- needs the owner: {reason}")
    for reason in answer.to_do:
        print(f"- not yet: {reason}")
    return 1


def post(repo: str, sha: str, state: str, text: str, url: str, now: datetime, api) -> None:
    """Write the status, unless the newest one already says the same."""
    text = text if len(text) <= 140 else text[:139] + "…"  # GitHub's limit
    statuses = api(f"repos/{repo}/commits/{sha}/statuses?per_page=100")
    last = next((s for s in statuses if s["context"] == GATE), None)
    if (
        last
        and (last["creator"] or {}).get("login") == ACTIONS_BOT
        and (last["state"], last["description"]) == (state, text)
        # GitHub ignores a required status after seven days.
        and now - when(last["created_at"]) < timedelta(days=1)
    ):
        return
    body = {"state": state, "context": GATE, "description": text, "target_url": url}
    api(f"repos/{repo}/statuses/{sha}", body)


def cmd_sweep(repo: str, url: str, api=gh_api, now: datetime | None = None) -> int:
    """Every open pull request each time, so that no event has to be matched to one."""
    api = remember(api)
    pulls: list[dict] = []
    for page in range(1, 11):
        pulls += api(f"repos/{repo}/pulls?state=open&base={BASE}&per_page=100&page={page}")
        if len(pulls) < page * 100:
            break
    # Two pull requests can have the same newest commit, for example when a
    # stranger opens a copy. Their changes are the same, so the better answer
    # counts; otherwise a copy could block the original.
    results: dict[str, tuple[str, str]] = {}
    rows, broken = [], False
    for pull in pulls:
        number, sha = pull["number"], pull["head"]["sha"]
        try:
            answer = evaluate(repo, number, api)
            sha, state, text = answer.sha, "success" if answer.allowed else "failure", str(answer)
        except Exception as e:  # one unreadable pull request must not stop the others
            print(f"merge-gate: #{number}: {type(e).__name__}: {str(e)!a}", file=sys.stderr)
            state, text, broken = "error", "Could not check this pull request; see the run", True
        shown = text.replace("*", "\\*")  # patterns, not Markdown
        rows.append(f"| #{number} | `{sha[:7]}` | {state} | {shown} |")
        if results.get(sha, ("",))[0] != "success":
            results[sha] = (state, text)
    for sha, (state, text) in results.items():
        try:
            post(repo, sha, state, text, url, now or datetime.now(timezone.utc), api)
        except Exception as e:
            print(f"merge-gate: {sha}: {type(e).__name__}: {str(e)!a}", file=sys.stderr)
            broken = True
    head = ["### Merge gate", "", "| Pull request | Commit | Status | Why |", "| --- | --- | --- | --- |"]
    summary = "\n".join([*head, *rows])
    print(summary)
    if path := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(path, "a", encoding="utf-8") as f:
            f.write(summary + "\n")
    return 1 if broken else 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("check").add_argument("number", type=int)
    sub.add_parser("sweep")
    args = parser.parse_args(argv)
    env = os.environ
    repo = env.get("GITHUB_REPOSITORY", "r0whammer/verimap")
    if args.command == "check":
        return cmd_check(repo, args.number)
    server = env.get("GITHUB_SERVER_URL", "https://github.com")
    return cmd_sweep(repo, f"{server}/{repo}/actions/runs/{env['GITHUB_RUN_ID']}")


if __name__ == "__main__":
    sys.exit(main())
