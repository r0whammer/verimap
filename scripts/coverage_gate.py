#!/usr/bin/env python3
"""Coverage scope and coverage gates for production Rust and pure web code.

Two subcommands share one scope file, ``scripts/coverage-scope.json``:

``scope``
    Compares the scope with the base revision. It needs only git, so it also
    runs in the light ``coverage-scope`` workflow. It fails when an exclusion,
    allowlist entry, or filter change has no reason, when an entry is stale
    (names a missing file, or a file outside the production filter), when a
    web production file is neither unit-tested nor excluded, and when the
    scope expands without explicit approval (``--approve``, or
    ``VERIMAP_COVERAGE_SCOPE_APPROVED=1``; CI maps the PR label
    ``coverage-scope-approved`` to this flag).

``gate``
    Runs the ``scope`` checks except approval, which only the ``scope``
    check enforces, then reads LCOV reports:

    * Rust unit tests (lib/bin test harnesses) and the combined run (unit
      plus ``tests/`` integration tests), with line and branch records;
    * Vitest for the pure web modules.

    It fails when a production Rust line is uncovered by the combined run
    and not allowlisted, when an allowlist entry is covered or not
    instrumented, when a measured Rust file with code is missing from the
    report (an omitted file), when a line or branch outcome that is new
    relative to the base is not covered by unit tests, and when a pure web
    module is below 100% line or branch coverage or missing from the report.

Both write a Markdown summary (``--summary``) for the PR job summary.
Fixtures for this script are in ``fixtures/coverage/`` and run through
``scripts/coverage_gate_test.py``. See docs/coverage.md.
"""

from __future__ import annotations

import argparse
import difflib
import functools
import json
import os
import re
import subprocess
import sys
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path

SCOPE_PATH = "scripts/coverage-scope.json"
MIN_REASON = 10
APPROVAL_ENV = "VERIMAP_COVERAGE_SCOPE_APPROVED"
APPROVAL_LABEL = "coverage-scope-approved"
FN_RE = re.compile(r"\bfn\s+[A-Za-z_][A-Za-z0-9_]*")
MAX_LISTED = 60


# --------------------------------------------------------------------------
# Paths, globs, and trees


@functools.lru_cache(maxsize=None)
def glob_regex(pattern: str) -> re.Pattern[str]:
    """Translate a path glob: ``**/`` any directories, ``*`` and ``?`` within one segment."""
    out = []
    i = 0
    while i < len(pattern):
        if pattern.startswith("**/", i):
            out.append("(?:.*/)?")
            i += 3
        elif pattern.startswith("**", i):
            out.append(".*")
            i += 2
        elif pattern[i] == "*":
            out.append("[^/]*")
            i += 1
        elif pattern[i] == "?":
            out.append("[^/]")
            i += 1
        else:
            out.append(re.escape(pattern[i]))
            i += 1
    return re.compile("".join(out) + r"\Z")


def matches_any(path: str, patterns: list[str]) -> bool:
    return any(glob_regex(p).match(path) for p in patterns)


def git(root: Path, *args: str, check: bool = True) -> str:
    proc = subprocess.run(
        ["git", "-C", str(root), *args],
        capture_output=True,
        text=True,
        check=False,
    )
    if check and proc.returncode != 0:
        raise SystemExit(f"coverage: git {' '.join(args)} failed: {proc.stderr.strip()}")
    return proc.stdout


class Tree:
    """A set of repo-relative files that can be read."""

    name = "tree"

    def files(self) -> list[str]:
        raise NotImplementedError

    def read(self, path: str) -> str | None:
        raise NotImplementedError


class DirTree(Tree):
    """A directory on disk; in a git work tree, tracked and untracked unignored files."""

    def __init__(self, root: Path, name: str = "working tree") -> None:
        self.root = root.resolve()
        self.name = name
        self._files: list[str] | None = None

    def files(self) -> list[str]:
        if self._files is None:
            top = git(self.root, "rev-parse", "--show-toplevel", check=False).strip()
            if top and Path(top).resolve() == self.root:
                out = git(self.root, "ls-files", "-z", "--cached", "--others", "--exclude-standard")
                names = {n for n in out.split("\0") if n and (self.root / n).is_file()}
            else:
                names = {
                    p.relative_to(self.root).as_posix()
                    for p in self.root.rglob("*")
                    if p.is_file()
                }
            self._files = sorted(names)
        return self._files

    def read(self, path: str) -> str | None:
        p = self.root / path
        return p.read_text(encoding="utf-8") if p.is_file() else None


class GitTree(Tree):
    """Files at a git revision."""

    def __init__(self, root: Path, rev: str) -> None:
        self.root = root
        self.rev = rev
        self.name = rev[:12]
        self._files: list[str] | None = None

    def files(self) -> list[str]:
        if self._files is None:
            out = git(self.root, "ls-tree", "-r", "-z", "--name-only", self.rev)
            self._files = sorted(n for n in out.split("\0") if n)
        return self._files

    def read(self, path: str) -> str | None:
        proc = subprocess.run(
            ["git", "-C", str(self.root), "show", f"{self.rev}:{path}"],
            capture_output=True,
            check=False,
        )
        return proc.stdout.decode("utf-8") if proc.returncode == 0 else None


# --------------------------------------------------------------------------
# Scope


@dataclass
class Entry:
    kind: str  # "rust exclusion", "rust allowlist", "web exclusion"
    path: str
    reason: str
    line: int | None = None

    def label(self) -> str:
        return f"{self.path}:{self.line}" if self.line is not None else self.path


@dataclass
class Lang:
    production: list[str]
    production_exclude: list[str]
    exclude: list[Entry]


@dataclass
class Scope:
    rust: Lang
    rust_marker: str
    allow: list[Entry]
    web: Lang
    web_unit: list[str]


class ScopeError(Exception):
    pass


def _strings(obj: dict, key: str, where: str) -> list[str]:
    val = obj.get(key, [])
    if not isinstance(val, list) or not all(isinstance(v, str) and v for v in val):
        raise ScopeError(f"{where}.{key} must be a list of non-empty strings")
    return list(val)


def _entries(obj: dict, key: str, kind: str, where: str, with_line: bool) -> list[Entry]:
    val = obj.get(key, [])
    if not isinstance(val, list):
        raise ScopeError(f"{where}.{key} must be a list")
    out = []
    for i, item in enumerate(val):
        if not isinstance(item, dict) or not isinstance(item.get("path"), str):
            raise ScopeError(f"{where}.{key}[{i}] needs a string path")
        reason = item.get("reason", "")
        if not isinstance(reason, str):
            raise ScopeError(f"{where}.{key}[{i}].reason must be a string")
        line = None
        if with_line:
            line = item.get("line")
            if not isinstance(line, int) or isinstance(line, bool) or line < 1:
                raise ScopeError(f"{where}.{key}[{i}] needs a positive integer line")
        out.append(Entry(kind, item["path"], reason, line))
    return out


def parse_scope(text: str) -> Scope:
    try:
        data = json.loads(text)
    except json.JSONDecodeError as e:
        raise ScopeError(f"not valid JSON: {e}") from e
    if not isinstance(data, dict):
        raise ScopeError("top level must be an object")
    rust = data.get("rust")
    web = data.get("web")
    if not isinstance(rust, dict) or not isinstance(web, dict):
        raise ScopeError("needs rust and web objects")
    marker = rust.get("test_module_marker")
    if not isinstance(marker, str) or not marker:
        raise ScopeError("rust.test_module_marker must be a non-empty string")
    return Scope(
        rust=Lang(
            _strings(rust, "production", "rust"),
            _strings(rust, "production_exclude", "rust"),
            _entries(rust, "exclude", "rust exclusion", "rust", False),
        ),
        rust_marker=marker,
        allow=_entries(rust, "allow", "rust allowlist", "rust", True),
        web=Lang(
            _strings(web, "production", "web"),
            _strings(web, "production_exclude", "web"),
            _entries(web, "exclude", "web exclusion", "web", False),
        ),
        web_unit=_strings(web, "unit", "web"),
    )


LEGACY_ALLOW = "scripts/coverage-allowlist.txt"
LEGACY_VITE = "web/vite.config.ts"


def legacy_scope(base: Tree, head_scope: Scope) -> Scope | None:
    """The scope a base revision from before coverage-scope.json enforced.

    That gate measured the same production files, allowlisted lines in
    ``scripts/coverage-allowlist.txt`` (``path:line reason``), and listed the
    pure web modules in the Vitest ``coverage.include`` array. Web files
    outside that list were left out without an entry, so they have no base
    exclusion here: making them explicit counts as an expansion to review.
    """
    allow_text = base.read(LEGACY_ALLOW)
    vite = base.read(LEGACY_VITE)
    if allow_text is None and vite is None:
        return None
    allow = []
    for raw in (allow_text or "").splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        loc, _, reason = line.partition(" ")
        path, _, num = loc.rpartition(":")
        if path and num.isdigit():
            allow.append(Entry("rust allowlist", path, reason.strip(), int(num)))
    unit: list[str] = []
    m = re.search(r"coverage:\s*\{.*?include:\s*\[(.*?)\]", vite or "", re.S)
    if m:
        unit = ["web/" + s for s in re.findall(r"['\"]([^'\"]+)['\"]", m.group(1))]
    return Scope(
        rust=Lang(head_scope.rust.production, head_scope.rust.production_exclude, []),
        rust_marker=head_scope.rust_marker,
        allow=allow,
        web=Lang(head_scope.web.production, head_scope.web.production_exclude, []),
        web_unit=unit,
    )


def production(tree: Tree, lang: Lang) -> list[str]:
    return [
        f
        for f in tree.files()
        if matches_any(f, lang.production) and not matches_any(f, lang.production_exclude)
    ]


def test_cutoff(text: str, marker: str) -> int:
    """First line of the test module (lines at or after it are not production)."""
    for n, line in enumerate(text.splitlines(), start=1):
        if line.strip() == marker:
            return n
    return 10**12


# --------------------------------------------------------------------------
# Findings


@dataclass
class Report:
    errors: list[str] = field(default_factory=list)
    review: list[str] = field(default_factory=list)  # expansions needing approval
    notes: list[str] = field(default_factory=list)  # narrowing and other changes

    def error(self, msg: str) -> None:
        self.errors.append(msg)


def check_entries(scope: Scope, head: Tree, rep: Report) -> None:
    """Reasons, duplicates, and entries that point nowhere."""
    rust_prod = set(production(head, scope.rust))
    web_prod = set(production(head, scope.web))
    head_files = set(head.files())

    def explained(e: Entry) -> None:
        if len(e.reason.strip()) < MIN_REASON:
            rep.error(
                f"unexplained {e.kind} {e.label()}: give a reason of at least {MIN_REASON} characters"
            )

    seen: Counter[tuple[str, str]] = Counter()
    for e in scope.rust.exclude + scope.web.exclude + scope.allow:
        explained(e)
        seen[(e.kind, e.label())] += 1
    for (kind, label), n in sorted(seen.items()):
        if n > 1:
            rep.error(f"duplicate {kind} {label} ({n} entries)")

    for lang, prod in ((scope.rust, rust_prod), (scope.web, web_prod)):
        for e in lang.exclude:
            if e.path not in head_files:
                rep.error(f"stale {e.kind} {e.path}: file does not exist")
            elif e.path not in prod:
                rep.error(f"stale {e.kind} {e.path}: not matched by the production filter")

    for path in scope.web_unit:
        if path not in head_files:
            rep.error(f"stale web unit module {path}: file does not exist")
        elif path not in web_prod:
            rep.error(f"web unit module {path} is not matched by the production filter")
    excluded_web = {e.path for e in scope.web.exclude}
    for path in sorted(set(scope.web_unit) & excluded_web):
        rep.error(f"web module {path} is both unit-tested and excluded")
    for path, n in Counter(scope.web_unit).items():
        if n > 1:
            rep.error(f"duplicate web unit module {path}")
    for path in sorted(web_prod - set(scope.web_unit) - excluded_web):
        rep.error(
            f"omitted web file {path}: add unit tests and list it in web.unit, "
            "or exclude it with a reason"
        )

    excluded_rust = {e.path for e in scope.rust.exclude}
    for e in scope.allow:
        text = head.read(e.path)
        if e.path in excluded_rust:
            rep.error(f"stale rust allowlist {e.label()}: the file is excluded")
        elif text is None or e.path not in rust_prod:
            rep.error(f"stale rust allowlist {e.label()}: not a production Rust file")
        else:
            lines = text.splitlines()
            if e.line > len(lines):
                rep.error(f"stale rust allowlist {e.label()}: past the end of the file")
            elif e.line >= test_cutoff(text, scope.rust_marker):
                rep.error(f"stale rust allowlist {e.label()}: inside the test module")


def allow_key(tree: Tree, e: Entry) -> tuple[str, str]:
    text = tree.read(e.path) or ""
    lines = text.splitlines()
    src = lines[e.line - 1].strip() if e.line is not None and 0 < e.line <= len(lines) else ""
    return (e.path, src)


GATE_FILES = [
    "scripts/coverage_gate.py",
    "scripts/coverage_gate_test.py",
    "scripts/coverage.sh",
    ".github/workflows/coverage-scope.yml",
    "fixtures/coverage/**",
]


def gate_file_changes(head: Tree, base: Tree) -> list[str]:
    """Files of the gate itself that differ from the base.

    A change to the rules can weaken them as surely as a new exclusion, so
    it needs the same review.
    """
    paths = {f for f in head.files() + base.files() if matches_any(f, GATE_FILES)}
    changed = sorted(p for p in paths if head.read(p) != base.read(p))
    # One row per fixture case rather than one per file in its trees.
    grouped: Counter[str] = Counter()
    out: list[str] = []
    for p in changed:
        parts = p.split("/")
        if p.startswith("fixtures/coverage/") and len(parts) > 3:
            grouped["/".join(parts[:3]) + "/"] += 1
        else:
            out.append(p)
    out += [f"{d} ({n} file{'s' if n > 1 else ''})" for d, n in sorted(grouped.items())]
    return out


def diff_scope(scope: Scope, base_scope: Scope | None, head: Tree, base: Tree, rep: Report) -> list[tuple[str, str, str, str]]:
    """Scope changes relative to the base. Returns rows (change, entry, reason, status)."""
    rows: list[tuple[str, str, str, str]] = []

    def expand(change: str, entry: str, reason: str) -> None:
        rep.review.append(f"{change}: {entry}")
        rows.append((change, entry, reason, "needs review"))

    def narrow(change: str, entry: str, reason: str) -> None:
        rep.notes.append(f"{change}: {entry}")
        rows.append((change, entry, reason, "narrowed"))

    if base_scope is None:
        for e in scope.rust.exclude + scope.web.exclude + scope.allow:
            expand(f"new {e.kind}", e.label(), e.reason)
        for path in gate_file_changes(head, base):
            expand("coverage gate changed", path, "the gate, its fixtures, or its workflow")
        rep.notes.append(f"the base ({base.name}) has no {SCOPE_PATH}; every entry counts as new")
        return rows

    for lang, base_lang in ((scope.rust, base_scope.rust), (scope.web, base_scope.web)):
        head_ex = {e.path: e for e in lang.exclude}
        base_ex = {e.path: e for e in base_lang.exclude}
        for path in sorted(head_ex.keys() - base_ex.keys()):
            e = head_ex[path]
            expand(f"new {e.kind}", path, e.reason)
        for path in sorted(base_ex.keys() - head_ex.keys()):
            e = base_ex[path]
            narrow(f"removed {e.kind}", path, e.reason)

    head_files = set(head.files())
    for path in sorted(set(base_scope.web_unit) - set(scope.web_unit)):
        if path in head_files:
            expand("removed from web unit modules", path, "file still exists")
    for path in sorted(set(scope.web_unit) - set(base_scope.web_unit)):
        narrow("new web unit module", path, "")

    head_allow = Counter(allow_key(head, e) for e in scope.allow)
    base_allow = Counter(allow_key(base, e) for e in base_scope.allow)
    by_key = {allow_key(head, e): e for e in scope.allow}
    base_by_key = {allow_key(base, e): e for e in base_scope.allow}
    for key, n in sorted((head_allow - base_allow).items()):
        e = by_key[key]
        for _ in range(n):
            expand("new rust allowlist", f"{e.label()} `{key[1]}`", e.reason)
    for key, n in sorted((base_allow - head_allow).items()):
        e = base_by_key[key]
        for _ in range(n):
            narrow("removed rust allowlist", f"{e.path} `{key[1]}`", e.reason)

    for name, lang, base_lang in (
        ("rust", scope.rust, base_scope.rust),
        ("web", scope.web, base_scope.web),
    ):
        if (lang.production, lang.production_exclude) == (
            base_lang.production,
            base_lang.production_exclude,
        ):
            continue
        now = set(production(head, lang))
        before = set(production(head, base_lang))
        dropped = sorted(before - now)
        added = sorted(now - before)
        if dropped:
            for path in dropped:
                expand(f"{name} production filter drops", path, "filter changed")
        else:
            narrow(f"{name} production filter changed", f"{len(added)} file(s) added", "")
    for path in gate_file_changes(head, base):
        expand("coverage gate changed", path, "the gate, its fixtures, or its workflow")
    if scope.rust_marker != base_scope.rust_marker:
        expand(
            "rust test-module marker changed",
            f"`{base_scope.rust_marker}` -> `{scope.rust_marker}`",
            "changes which lines count as production",
        )
    return rows


# --------------------------------------------------------------------------
# Changed lines


def git_changed_lines(root: Path, base: str) -> dict[str, set[int]]:
    """Lines added or modified since ``base`` in the working tree, plus untracked files."""
    out = git(root, "diff", "--no-color", "--no-ext-diff", "-U0", "-M", base, "--")
    changed: dict[str, set[int]] = {}
    current: set[int] | None = None
    for line in out.splitlines():
        if line.startswith("+++ "):
            name = line[4:]
            current = None if name == "/dev/null" else changed.setdefault(name[2:], set())
        elif line.startswith("@@") and current is not None:
            m = re.match(r"@@ -\S+ \+(\d+)(?:,(\d+))? @@", line)
            if m:
                start, count = int(m.group(1)), int(m.group(2) or "1")
                current.update(range(start, start + count))
    untracked = git(root, "ls-files", "-z", "--others", "--exclude-standard")
    for name in untracked.split("\0"):
        p = root / name
        if name and p.is_file():
            try:
                n = len(p.read_text(encoding="utf-8").splitlines())
            except UnicodeDecodeError:
                continue
            changed[name] = set(range(1, n + 1))
    return changed


def tree_changed_lines(base: Tree, head: Tree, paths: list[str]) -> dict[str, set[int]]:
    """Added or modified lines of ``paths``, by diffing two trees."""
    changed: dict[str, set[int]] = {}
    for path in paths:
        new = (head.read(path) or "").splitlines()
        old_text = base.read(path)
        if old_text is None:
            changed[path] = set(range(1, len(new) + 1))
            continue
        sm = difflib.SequenceMatcher(a=old_text.splitlines(), b=new, autojunk=False)
        lines: set[int] = set()
        for tag, _i1, _i2, j1, j2 in sm.get_opcodes():
            if tag in ("replace", "insert"):
                lines.update(range(j1 + 1, j2 + 1))
        changed[path] = lines
    return changed


# --------------------------------------------------------------------------
# LCOV


@dataclass
class FileCov:
    lines: dict[int, int] = field(default_factory=dict)
    branches: dict[tuple[int, str, str], int] = field(default_factory=dict)


def parse_lcov(text: str, root: Path, prefix: str = "") -> dict[str, FileCov]:
    """LCOV records keyed by repo-relative path; counts are merged with max."""
    files: dict[str, FileCov] = {}
    cur: FileCov | None = None
    for raw in text.splitlines():
        if raw.startswith("SF:"):
            name = raw[3:]
            p = Path(name)
            if p.is_absolute():
                try:
                    key = p.resolve().relative_to(root).as_posix()
                except ValueError:
                    cur = None
                    continue
            else:
                key = (prefix + name).replace("\\", "/")
            cur = files.setdefault(key, FileCov())
        elif cur is None:
            continue
        elif raw.startswith("DA:"):
            parts = raw[3:].split(",")
            line, count = int(parts[0]), int(parts[1])
            cur.lines[line] = max(cur.lines.get(line, 0), count)
        elif raw.startswith("BRDA:"):
            line_s, block, branch, taken = raw[5:].split(",", 3)
            k = (int(line_s), block, branch)
            n = 0 if taken == "-" else int(taken)
            cur.branches[k] = max(cur.branches.get(k, 0), n)
        elif raw == "end_of_record":
            cur = None
    return files


def pct(hit: int, total: int) -> str:
    return f"{100.0 * hit / total:.2f}%" if total else "n/a"


def frac(hit: int, total: int) -> str:
    return f"{hit}/{total} ({pct(hit, total)})"


# --------------------------------------------------------------------------
# Gates


@dataclass
class Totals:
    lines: int = 0
    lines_hit: int = 0
    branches: int = 0
    branches_hit: int = 0


def rust_gate(
    scope: Scope,
    head: Tree,
    unit: dict[str, FileCov],
    combined: dict[str, FileCov],
    changed: dict[str, set[int]] | None,
    rep: Report,
) -> dict:
    excluded = {e.path for e in scope.rust.exclude}
    allowed = {(e.path, e.line): e for e in scope.allow}
    measured = [f for f in production(head, scope.rust) if f not in excluded]
    t_unit, t_all = Totals(), Totals()
    uncovered: list[str] = []
    new_uncovered: list[str] = []
    uncovered_branches: list[str] = []
    new_testable = new_hit = 0
    used_allow: set[tuple[str, int]] = set()

    for path in measured:
        text = head.read(path) or ""
        cutoff = test_cutoff(text, scope.rust_marker)
        all_cov = combined.get(path)
        if all_cov is None:
            body = "\n".join(text.splitlines()[: cutoff - 1])
            if FN_RE.search(body):
                rep.error(
                    f"omitted rust file {path}: not in the coverage report; "
                    "make sure a test target compiles it, or exclude it with a reason"
                )
            continue
        u_cov = unit.get(path, FileCov())
        new = changed.get(path, set()) if changed is not None else set()
        for line, count in sorted(all_cov.lines.items()):
            if line >= cutoff:
                continue
            u = u_cov.lines.get(line, 0)
            t_all.lines += 1
            t_unit.lines += 1
            t_all.lines_hit += count > 0
            t_unit.lines_hit += u > 0
            loc = f"{path}:{line}"
            allow = (path, line) in allowed
            if count == 0:
                if allow:
                    used_allow.add((path, line))
                else:
                    uncovered.append(loc)
            if line in new and not allow:
                new_testable += 1
                if u > 0:
                    new_hit += 1
                else:
                    how = "covered only by integration tests" if count > 0 else "not covered"
                    new_uncovered.append(f"{loc} ({how})")
            elif line in new:
                new_testable += 1
        for (line, block, branch), count in sorted(all_cov.branches.items()):
            if line >= cutoff:
                continue
            u = u_cov.branches.get((line, block, branch), 0)
            t_all.branches += 1
            t_unit.branches += 1
            t_all.branches_hit += count > 0
            t_unit.branches_hit += u > 0
            if count == 0:
                uncovered_branches.append(f"{path}:{line} (block {block}, branch {branch})")
            if line in new and (path, line) not in allowed and u == 0:
                new_uncovered.append(
                    f"{path}:{line} branch {block}/{branch} ("
                    + ("covered only by integration tests" if count > 0 else "never taken")
                    + ")"
                )

    for loc in uncovered:
        rep.error(f"uncovered production Rust line {loc}: add a test or an allowlist entry with a reason")
    for loc in new_uncovered:
        rep.error(f"new Rust code not covered by unit tests: {loc}")
    for (path, line), e in sorted(allowed.items()):
        if (path, line) in used_allow:
            continue
        cov = combined.get(path)
        text = head.read(path)
        if path in excluded or not text or line >= test_cutoff(text, scope.rust_marker):
            continue  # reported by check_entries
        if cov is None or line not in cov.lines:
            rep.error(f"stale rust allowlist {path}:{line}: not an instrumented line")
        else:
            rep.error(f"stale rust allowlist {path}:{line}: covered; remove the entry")

    return {
        "unit": t_unit,
        "combined": t_all,
        "uncovered": uncovered,
        "uncovered_branches": uncovered_branches,
        "new_testable": new_testable,
        "new_hit": new_hit,
        "new_uncovered": new_uncovered,
        "files": len(measured),
    }


def web_gate(
    scope: Scope,
    web: dict[str, FileCov],
    changed: dict[str, set[int]] | None,
    rep: Report,
) -> dict:
    t = Totals()
    uncovered: list[str] = []
    new_testable = new_hit = 0
    for path in scope.web_unit:
        cov = web.get(path)
        if cov is None:
            rep.error(f"omitted web unit module {path}: not in the Vitest coverage report")
            continue
        new = changed.get(path, set()) if changed is not None else set()
        for line, count in sorted(cov.lines.items()):
            t.lines += 1
            t.lines_hit += count > 0
            if line in new:
                new_testable += 1
                new_hit += count > 0
            if count == 0:
                uncovered.append(f"{path}:{line}")
        for (line, block, branch), count in sorted(cov.branches.items()):
            t.branches += 1
            t.branches_hit += count > 0
            if count == 0:
                uncovered.append(f"{path}:{line} branch {block}/{branch}")
    for loc in uncovered:
        rep.error(f"uncovered pure web code {loc}: unit tests must cover every line and branch")
    return {
        "unit": t,
        "uncovered": uncovered,
        "new_testable": new_testable,
        "new_hit": new_hit,
    }


# --------------------------------------------------------------------------
# Summary


def md_list(items: list[str], empty: str) -> list[str]:
    if not items:
        return [f"_{empty}_", ""]
    out = [f"- `{i}`" for i in items[:MAX_LISTED]]
    if len(items) > MAX_LISTED:
        out.append(f"- … and {len(items) - MAX_LISTED} more")
    return out + [""]


def md_cell(s: str) -> str:
    return s.replace("|", "\\|").replace("\n", " ")


def summary(
    scope: Scope,
    base_name: str | None,
    rows: list[tuple[str, str, str, str]],
    approved: bool,
    rust: dict | None,
    web: dict | None,
    rep: Report,
    mode: str,
) -> str:
    md = ["## Coverage" if mode == "gate" else "## Coverage scope", ""]
    status = "❌ failed" if rep.errors else "✅ passed"
    if rep.review and not approved and mode == "scope":
        status = "❌ needs review"
    md.append(f"**Result:** {status}")
    md.append("")
    if rep.errors:
        md.append("<details open><summary>Failures</summary>")
        md.append("")
        md.extend(f"- {md_cell(e)}" for e in rep.errors[:MAX_LISTED])
        if len(rep.errors) > MAX_LISTED:
            md.append(f"- … and {len(rep.errors) - MAX_LISTED} more")
        md.extend(["", "</details>", ""])

    if rust is not None:
        u, c = rust["unit"], rust["combined"]
        md += [
            "### Rust (production sources)",
            "",
            "| | Unit tests | Combined (unit + integration) |",
            "| --- | --- | --- |",
            f"| Lines | {frac(u.lines_hit, u.lines)} | {frac(c.lines_hit, c.lines)} |",
            f"| Branches | {frac(u.branches_hit, u.branches)} | {frac(c.branches_hit, c.branches)} |",
            "",
        ]
        if base_name is None:
            md.append("New lines: _no base revision; not checked_")
        else:
            md.append(
                f"New testable lines since `{base_name}`: {rust['new_testable']}, "
                f"covered by unit tests: {rust['new_hit']} (allowlisted lines count as testable but exempt)"
            )
        md.append("")
        md.append("Uncovered new code (unit tests):")
        md += md_list(rust["new_uncovered"], "none")
        md.append("Uncovered production lines (combined, not allowlisted):")
        md += md_list(rust["uncovered"], "none")
        md.append("<details><summary>Branch outcomes never taken (combined; reported, not gated outside new code)</summary>")
        md.append("")
        md += md_list(rust["uncovered_branches"], "none")
        md += ["</details>", ""]

    if web is not None:
        u = web["unit"]
        md += [
            "### Web (pure modules)",
            "",
            "| | Unit tests (Vitest) | Combined |",
            "| --- | --- | --- |",
            f"| Lines | {frac(u.lines_hit, u.lines)} | same as unit |",
            f"| Branches | {frac(u.branches_hit, u.branches)} | same as unit |",
            "",
            "Combined equals unit: Playwright does not collect coverage. "
            "Excluded modules are exercised only by the end-to-end suite.",
            "",
        ]
        if base_name is not None:
            md.append(
                f"New testable lines since `{base_name}`: {web['new_testable']}, "
                f"covered by unit tests: {web['new_hit']}"
            )
            md.append("")
        md.append("Uncovered pure web code:")
        md += md_list(web["uncovered"], "none")

    md += [f"### Scope changes since `{base_name}`" if base_name else "### Scope changes", ""]
    if base_name is None:
        md.append("_No base revision; scope changes not compared._")
        md.append("")
    elif not rows:
        md.append("_None._")
        md.append("")
    else:
        md += ["| Change | Entry | Reason | Status |", "| --- | --- | --- | --- |"]
        for change, entry, reason, st in rows:
            if st == "needs review" and approved:
                st = f"approved ({APPROVAL_LABEL})"
            md.append(f"| {md_cell(change)} | {md_cell(entry)} | {md_cell(reason)} | {st} |")
        md.append("")
        if rep.review and not approved:
            md.append(
                f"Expanded exclusions need explicit review: a maintainer adds the "
                f"`{APPROVAL_LABEL}` label to the PR (locally: `{APPROVAL_ENV}=1`)."
            )
            md.append("")
    for n in rep.notes:
        if n.startswith("the base"):
            md.append(f"Note: {n}.")
            md.append("")

    md += ["### Exceptions", ""]
    md.append(f"<details><summary>Rust allowlist ({len(scope.allow)})</summary>")
    md.append("")
    md += [f"- `{e.label()}` — {md_cell(e.reason)}" for e in scope.allow] or ["_none_"]
    md += ["", "</details>", ""]
    for name, lang in (("Rust", scope.rust), ("Web", scope.web)):
        md.append(f"<details><summary>{name} excluded files ({len(lang.exclude)})</summary>")
        md.append("")
        md += [f"- `{e.path}` — {md_cell(e.reason)}" for e in lang.exclude] or ["_none_"]
        md += ["", "</details>", ""]
    md.append(
        f"Filters: Rust `{', '.join(scope.rust.production)}` minus "
        f"`{', '.join(scope.rust.production_exclude) or 'nothing'}` and lines from "
        f"`{scope.rust_marker}`; web `{', '.join(scope.web.production)}` minus "
        f"`{', '.join(scope.web.production_exclude) or 'nothing'}`."
    )
    md.append("")
    return "\n".join(md)


# --------------------------------------------------------------------------
# Main


def resolve_base(root: Path, args: argparse.Namespace) -> tuple[Tree | None, str | None, dict[str, set[int]] | None]:
    """The base tree, its display name, and changed lines (None if there is no base)."""
    if args.base_dir:
        base = DirTree(Path(args.base_dir), name="base")
        return base, "base", None
    rev = args.base or os.environ.get("COVERAGE_BASE", "")
    if not rev:
        probe = git(root, "rev-parse", "--verify", "-q", "origin/main", check=False).strip()
        rev = "origin/main" if probe else ""
    if not rev:
        return None, None, None
    mb = git(root, "merge-base", rev, "HEAD", check=False).strip()
    if not mb:
        raise SystemExit(f"coverage: no merge base between {rev} and HEAD (fetch full history?)")
    return GitTree(root, mb), mb[:12], git_changed_lines(root, mb)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("mode", choices=["scope", "gate"])
    ap.add_argument("--root", default=str(Path(__file__).resolve().parents[1]))
    ap.add_argument("--base", help="base revision (default: $COVERAGE_BASE, else origin/main)")
    ap.add_argument("--base-dir", help="base tree as a directory (fixtures)")
    ap.add_argument("--require-base", action="store_true", help="fail if no base revision")
    ap.add_argument("--approve", action="store_true", help="approve expanded scope")
    ap.add_argument("--rust-unit", help="LCOV from Rust unit tests")
    ap.add_argument("--rust-all", help="LCOV from all Rust tests")
    ap.add_argument("--web", help="LCOV from Vitest")
    ap.add_argument("--summary", help="write the Markdown summary here")
    ap.add_argument("--totals", help="write the Rust combined line total here (for the badge)")
    args = ap.parse_args(argv)

    root = Path(args.root).resolve()
    head = DirTree(root)
    approved = args.approve or os.environ.get(APPROVAL_ENV, "") == "1"
    rep = Report()

    scope_text = head.read(SCOPE_PATH)
    if scope_text is None:
        print(f"coverage: {SCOPE_PATH} missing", file=sys.stderr)
        return 1
    try:
        scope = parse_scope(scope_text)
    except ScopeError as e:
        print(f"coverage: {SCOPE_PATH}: {e}", file=sys.stderr)
        return 1

    base, base_name, changed = resolve_base(root, args)
    if base is None and args.require_base:
        print("coverage: no base revision (set COVERAGE_BASE or --base)", file=sys.stderr)
        return 1

    check_entries(scope, head, rep)
    rows: list[tuple[str, str, str, str]] = []
    if base is not None:
        base_scope = None
        base_text = base.read(SCOPE_PATH)
        if base_text is not None:
            try:
                base_scope = parse_scope(base_text)
            except ScopeError as e:
                rep.notes.append(f"the base scope does not parse ({e}); every entry counts as new")
        else:
            base_scope = legacy_scope(base, scope)
            if base_scope is not None:
                rep.notes.append(
                    f"the base ({base.name}) predates {SCOPE_PATH}; compared with its "
                    f"{LEGACY_ALLOW} and Vitest include list"
                )
        rows = diff_scope(scope, base_scope, head, base, rep)
        if changed is None:
            paths = production(head, scope.rust) + production(head, scope.web)
            changed = tree_changed_lines(base, head, paths)

    rust = web = None
    if args.mode == "gate":
        if not (args.rust_unit and args.rust_all and args.web):
            print("coverage: gate needs --rust-unit, --rust-all and --web", file=sys.stderr)
            return 2
        unit = parse_lcov(Path(args.rust_unit).read_text(), root)
        combined = parse_lcov(Path(args.rust_all).read_text(), root)
        web_cov = parse_lcov(Path(args.web).read_text(), root, prefix="web/")
        rust = rust_gate(scope, head, unit, combined, changed, rep)
        web = web_gate(scope, web_cov, changed, rep)
    elif rep.review and not approved:
        for r in rep.review:
            rep.error(f"expanded coverage scope needs review ({APPROVAL_LABEL}): {r}")

    text = summary(scope, base_name, rows, approved, rust, web, rep, args.mode)
    if args.summary:
        Path(args.summary).write_text(text + "\n", encoding="utf-8")

    if rust is not None:
        c, u = rust["combined"], rust["unit"]
        line = f"coverage: production Rust {c.lines_hit}/{c.lines} lines ({pct(c.lines_hit, c.lines)})"
        print(line)
        print(f"coverage: production Rust unit tests {u.lines_hit}/{u.lines} lines ({pct(u.lines_hit, u.lines)})")
        print(f"coverage: production Rust branches {c.branches_hit}/{c.branches} combined, {u.branches_hit} by unit tests")
        print(f"coverage: new Rust lines covered by unit tests {rust['new_hit']}/{rust['new_testable']}")
        w = web["unit"]
        print(f"coverage: pure web {frac(w.lines_hit, w.lines)} lines, {frac(w.branches_hit, w.branches)} branches")
        if args.totals:
            Path(args.totals).write_text(line + "\n", encoding="utf-8")
    for r in rep.review:
        print(f"coverage: scope expansion{' (approved)' if approved else ' (needs review)'}: {r}")
    for e in rep.errors:
        print(f"coverage: FAIL {e}", file=sys.stderr)
    if rep.errors:
        print(f"coverage: {len(rep.errors)} failure(s)", file=sys.stderr)
        return 1
    print(f"coverage: {args.mode} passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
