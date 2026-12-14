#!/usr/bin/env python3
"""Kernel proof inventory and proof-regression gate.

``proofs/inventory.toml`` is the machine-readable source of the verification
ledger: stable property IDs, production Rust symbols, generated Lean symbols,
theorem names, status, assumptions, and the review log. ``proofs/theorems.json``
is a committed snapshot of what the Lean audit (``proofs/VeriMap/Audit.lean``)
found in the compiled proofs: each declared theorem's module, statement, axioms,
and the generated (``VeriMap.Code``) constants its statement mentions. The
property table in ``docs/verification.md`` is rendered from both.

Subcommands:

``check [--audit FILE]``
    Consistency of the working tree: every public kernel function is covered,
    symbols match the generated model, checked properties name theorems that
    exist, are axiom-clean, and state something about the property's generated
    symbols, unchecked properties carry a rationale and a follow-up issue, and
    the ledger table is current. With ``--audit`` (fresh output of
    ``scripts/audit.sh``) the committed snapshot must equal it.
``write --audit FILE``
    Refresh ``proofs/theorems.json`` from the audit and re-render the ledger
    table. Review the resulting diff: statement changes appear there.
``compare --base REF [--summary FILE]``
    Fail on regressions relative to a git revision (the PR base): a deleted or
    downgraded checked property, a dropped theorem or production symbol, a
    changed theorem statement or specification definition, a new assumption or
    axiom, or a new exemption,
    unless the working tree adds a matching ``[[review]]`` record. Writes a
    Markdown report (counts and changes by status) to ``--summary`` or
    ``$GITHUB_STEP_SUMMARY``.
``badge``
    Print ``covered/total`` public kernel functions with a checked property.

Exit status 1 on any finding, 2 on usage or environment errors. Every finding
starts with a stable ``[code]`` that the negative fixtures in
``fixtures/proof-inventory`` match.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

INVENTORY = "proofs/inventory.toml"
LOCK = "proofs/theorems.json"
LEDGER = "docs/verification.md"
AUDIT_LEAN = "proofs/VeriMap/Audit.lean"
FUNS = "proofs/VeriMap/Code/Funs.lean"
KERNEL_SRC = "crates/verimap-kernel/src"
SPEC_DIR = "proofs/VeriMap/Spec"
CRATE = "verimap_kernel"

STATUSES = ("not modeled", "model generated", "proof pending", "proof checked")
CHECKED = "proof checked"
RANK = {s: i for i, s in enumerate(STATUSES)}

BEGIN = "<!-- proof-inventory:begin; generated from proofs/inventory.toml by `just proof-inventory` -->"
END = "<!-- proof-inventory:end -->"

PROPERTY_KEYS = {
    "id": str,
    "row": str,
    "property": str,
    "production": list,
    "lean": list,
    "preconditions": str,
    "theorems": list,
    "assumptions": list,
    "status": str,
    "last_checked": str,
    "rationale": str,
    "follow_up": str,
}
PROPERTY_REQUIRED = ("id", "row", "property", "status")

# Each review change kind and the fields it must name besides `change` and
# `rationale`.
REVIEW_KINDS = {
    "removed": ("property",),
    "downgraded": ("property", "follow_up"),
    "theorem-removed": ("property", "theorem"),
    "symbol-removed": ("property", "symbol"),
    "statement-changed": ("property", "theorem"),
    "assumption-added": ("property", "assumption"),
    "assumption-changed": ("assumption",),
    "axiom-added": ("axiom",),
    "exempted": ("symbol",),
    "spec-changed": ("file",),
}
REVIEW_KEYS = {
    "change",
    "rationale",
    "property",
    "theorem",
    "symbol",
    "assumption",
    "axiom",
    "follow_up",
    "replaced_by",
    "file",
}
ISSUE_REF = re.compile(r"^#[0-9]+$")
PROPERTY_ID = re.compile(r"^[a-z][a-z0-9]*(?:[.-][a-z0-9]+)*$")


class UsageError(Exception):
    """Bad arguments or an unreadable input; exit status 2."""


# ---------------------------------------------------------------------------
# Snapshots


@dataclass
class Snapshot:
    """The files the gate reads, from the working tree or a git revision."""

    inventory: dict
    lock: dict
    kernel: dict[str, str]  # path relative to KERNEL_SRC -> text
    funs: str
    audit_lean: str
    ledger: str | None  # None: skip the ledger check
    spec: dict[str, str]  # repo-relative path under SPEC_DIR -> text


def _toml(text: str, where: str) -> dict:
    try:
        return tomllib.loads(text)
    except tomllib.TOMLDecodeError as e:
        raise UsageError(f"{where}: {e}") from e


def _json(text: str, where: str) -> dict:
    try:
        return json.loads(text)
    except json.JSONDecodeError as e:
        raise UsageError(f"{where}: {e}") from e


def load_dir(root: Path, with_ledger: bool = True) -> Snapshot:
    def read(rel: str) -> str:
        path = root / rel
        if not path.is_file():
            raise UsageError(f"{path} is missing")
        return path.read_text(encoding="utf-8")

    src = root / KERNEL_SRC
    kernel = {
        p.relative_to(src).as_posix(): p.read_text(encoding="utf-8")
        for p in sorted(src.rglob("*.rs"))
    }
    ledger_path = root / LEDGER
    spec = {
        p.relative_to(root).as_posix(): p.read_text(encoding="utf-8")
        for p in sorted((root / SPEC_DIR).rglob("*.lean"))
    }
    return Snapshot(
        spec=spec,
        inventory=_toml(read(INVENTORY), INVENTORY),
        lock=_json(read(LOCK), LOCK),
        kernel=kernel,
        funs=read(FUNS),
        audit_lean=read(AUDIT_LEAN),
        ledger=ledger_path.read_text(encoding="utf-8")
        if with_ledger and ledger_path.is_file()
        else None,
    )


def _git(root: Path, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["git", "-C", str(root), *args], capture_output=True, text=True, encoding="utf-8"
    )


def load_git(root: Path, ref: str) -> Snapshot | None:
    """The snapshot at `ref`, or None if that revision has no inventory."""
    if _git(root, "rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}").returncode:
        raise UsageError(f"git revision {ref!r} not found (fetch it first)")

    def show(rel: str) -> str | None:
        r = _git(root, "show", f"{ref}:{rel}")
        return r.stdout if r.returncode == 0 else None

    inv = show(INVENTORY)
    if inv is None:
        return None
    listing = _git(root, "ls-tree", "-r", "--name-only", ref, "--", KERNEL_SRC)
    kernel = {}
    for path in sorted(listing.stdout.split()):
        if path.endswith(".rs"):
            kernel[path[len(KERNEL_SRC) + 1 :]] = show(path) or ""
    listing = _git(root, "ls-tree", "-r", "--name-only", ref, "--", SPEC_DIR)
    spec = {p: show(p) or "" for p in sorted(listing.stdout.split()) if p.endswith(".lean")}
    return Snapshot(
        spec=spec,
        inventory=_toml(inv, f"{ref}:{INVENTORY}"),
        lock=_json(show(LOCK) or "{}", f"{ref}:{LOCK}"),
        kernel=kernel,
        funs=show(FUNS) or "",
        audit_lean=show(AUDIT_LEAN) or "",
        ledger=None,
    )


# ---------------------------------------------------------------------------
# Parsing Rust, the generated model, and the audit


def kernel_functions(kernel: dict[str, str]) -> list[str]:
    """Fully qualified public functions, e.g. `verimap_kernel::Confidence::new`.

    The kernel's style rules (plain structs, inherent `impl` blocks at column
    0, no macros) keep this line-based scan sound; trait impl methods and
    `#[cfg(test)]` code are skipped.
    """
    out: list[str] = []
    for rel, text in sorted(kernel.items()):
        mod = rel[:-3]
        if mod.endswith("/mod"):
            mod = mod[:-4]
        prefix = CRATE if mod == "lib" else f"{CRATE}::{mod.replace('/', '::')}"
        owner: str | None = None
        in_trait_impl = False
        for line in text.splitlines():
            if line.strip() == "#[cfg(test)]":
                break
            m = re.match(r"^impl(?:<[^>]*>)?\s+(.+?)\s*\{", line)
            if m:
                head = m.group(1)
                in_trait_impl = " for " in f" {head} "
                owner = None if in_trait_impl else re.sub(r"<.*", "", head).strip()
                continue
            if line.startswith("}"):
                owner, in_trait_impl = None, False
                continue
            m = re.match(r"^\s*pub\s+(?:const\s+)?fn\s+([A-Za-z0-9_]+)", line)
            if m and not in_trait_impl:
                parts = [prefix] + ([owner] if owner else []) + [m.group(1)]
                out.append("::".join(parts))
    return out


def generated_symbols(funs: str) -> dict[str, str]:
    """Rust path -> Lean name, from the source paths Aeneas writes into each
    definition's doc comment in `Code/Funs.lean`."""
    ns = re.search(r"^namespace\s+(\S+)", funs, re.M)
    prefix = f"{ns.group(1)}." if ns else ""
    lines = funs.splitlines()
    out: dict[str, str] = {}
    for i, line in enumerate(lines):
        m = re.match(rf"^/-- \[({CRATE}::[^\]]*)\]", line)
        if not m or "{impl " in m.group(1):
            continue
        path = m.group(1)
        inherent = re.match(rf"^{CRATE}::\{{(.+)\}}::([A-Za-z0-9_]+)$", path)
        if inherent:
            path = f"{inherent.group(1)}::{inherent.group(2)}"
        for follow in lines[i + 1 : i + 8]:
            d = re.search(r"(?:^|\s)def\s+(\S+)", follow)
            if d:
                out[path] = prefix + d.group(1)
                break
    return out


def allowed_axioms(audit_lean: str) -> list[str]:
    m = re.search(r"def\s+allowedAxioms\s*:\s*List Name\s*:=\s*\[(.*?)\]", audit_lean, re.S)
    if not m:
        return []
    return sorted(n.strip().lstrip("`") for n in m.group(1).split(",") if n.strip())


def normalize_audit(raw: dict) -> dict:
    """The audit's JSON in the canonical form committed as theorems.json."""
    theorems = raw.get("theorems", {})
    if isinstance(theorems, list):
        theorems = {t["name"]: t for t in theorems}
    return {
        "allowed_axioms": sorted(raw.get("allowed_axioms", [])),
        "theorems": {
            name: {
                "module": t["module"],
                "statement": t["statement"],
                "axioms": sorted(set(t.get("axioms", []))),
                "generated": sorted(set(t.get("generated", []))),
            }
            for name, t in sorted(theorems.items())
        },
    }


def dump_lock(lock: dict) -> str:
    return json.dumps(lock, indent=2, sort_keys=True, ensure_ascii=False) + "\n"


# ---------------------------------------------------------------------------
# Inventory accessors


def properties(inv: dict) -> list[dict]:
    return inv.get("property", [])


def by_id(inv: dict) -> dict[str, dict]:
    return {p.get("id"): p for p in properties(inv) if isinstance(p, dict)}


def assumption_texts(inv: dict) -> dict[str, str]:
    return {a.get("id"): a.get("text", "") for a in inv.get("assumption", [])}


def reviews(inv: dict) -> list[dict]:
    return inv.get("review", [])


def review_key(r: dict) -> str:
    return json.dumps(r, sort_keys=True)


def coverage(inv: dict, fns: list[str]) -> tuple[int, int]:
    checked = {
        s for p in properties(inv) if p.get("status") == CHECKED for s in p.get("production", [])
    }
    return sum(1 for f in fns if f in checked), len(fns)


def status_counts(inv: dict) -> dict[str, int]:
    counts = {s: 0 for s in STATUSES}
    for p in properties(inv):
        if p.get("status") in counts:
            counts[p["status"]] += 1
    return counts


# ---------------------------------------------------------------------------
# Ledger rendering


def _code(xs: list[str]) -> str:
    return ", ".join(f"`{x}`" for x in xs) if xs else "—"


def _theorem_cell(names: list[str], lock: dict) -> str:
    if not names:
        return "—"
    groups: dict[str, list[str]] = {}
    for n in names:
        module = lock.get("theorems", {}).get(n, {}).get("module", "?")
        rel = module.removeprefix("VeriMap.Properties.").replace(".", "/") + ".lean"
        groups.setdefault(rel, []).append(n.removeprefix("VeriMap."))
    return "; ".join(f"`{f}`: {_code(ns)}" for f, ns in groups.items())


def render_table(inv: dict, lock: dict) -> str:
    texts = assumption_texts(inv)
    rows = [
        "| # | ID | Property | Production symbol | Generated Lean symbol | Preconditions "
        "| Theorems (`proofs/VeriMap/Properties/`) | Extra assumptions | Status | Last checked |",
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for p in properties(inv):
        assumptions = "; ".join(texts.get(a, a) for a in p.get("assumptions", [])) or "none"
        status = p.get("status", "")
        if status != CHECKED and p.get("follow_up"):
            status = f"{status} ({p['follow_up']})"
        rows.append(
            "| "
            + " | ".join(
                [
                    p.get("row", ""),
                    f"`{p.get('id', '')}`",
                    p.get("property", ""),
                    _code(p.get("production", [])),
                    _code(p.get("lean", [])),
                    p.get("preconditions", "—"),
                    _theorem_cell(p.get("theorems", []), lock),
                    assumptions,
                    status,
                    p.get("last_checked", "—"),
                ]
            )
            + " |"
        )
    return "\n".join(rows)


def splice_ledger(ledger: str, table: str) -> str | None:
    start, end = ledger.find(BEGIN), ledger.find(END)
    if start < 0 or end < start:
        return None
    return ledger[: start + len(BEGIN)] + "\n\n" + table + "\n\n" + ledger[end:]


# ---------------------------------------------------------------------------
# Head consistency


def check(head: Snapshot, audit: dict | None = None) -> list[str]:
    errs: list[str] = []
    inv, lock = head.inventory, head.lock
    fns = kernel_functions(head.kernel)
    fn_set = set(fns)
    gen = generated_symbols(head.funs)
    lean_names = set(gen.values())
    texts = assumption_texts(inv)
    lock_theorems = lock.get("theorems", {})

    if inv.get("schema") != 1:
        errs.append("[inventory-schema] `schema = 1` is required")

    policy = sorted(inv.get("policy", {}).get("allowed_axioms", []))
    lean_policy = allowed_axioms(head.audit_lean)
    if policy != lean_policy:
        errs.append(
            f"[axiom-allowlist] inventory policy.allowed_axioms {policy} differs from "
            f"Audit.lean allowedAxioms {lean_policy}"
        )
    if lock.get("allowed_axioms", lean_policy) != lean_policy:
        errs.append("[lock-stale] proofs/theorems.json allowed_axioms differs from Audit.lean")

    seen_ids: set[str] = set()
    for a in inv.get("assumption", []):
        if not a.get("id") or not a.get("text") or not a.get("approved"):
            errs.append(f"[inventory-schema] assumption {a.get('id')!r} needs id, text, approved")
        elif a["id"] in seen_ids:
            errs.append(f"[inventory-schema] duplicate assumption id {a['id']!r}")
        seen_ids.add(a.get("id"))

    covered: set[str] = set()
    ids: set[str] = set()
    used_theorems: dict[str, str] = {}
    for p in properties(inv):
        pid = p.get("id", "?")
        for key in PROPERTY_REQUIRED:
            if not p.get(key):
                errs.append(f"[inventory-schema] property {pid!r} is missing {key!r}")
        for key, value in p.items():
            if key not in PROPERTY_KEYS:
                errs.append(f"[inventory-schema] property {pid!r} has unknown key {key!r}")
            elif not isinstance(value, PROPERTY_KEYS[key]):
                errs.append(f"[inventory-schema] property {pid!r}: {key!r} has the wrong type")
        if not PROPERTY_ID.match(pid):
            errs.append(f"[inventory-schema] property id {pid!r} is not a lower-case slug")
        if pid in ids:
            errs.append(f"[inventory-schema] duplicate property id {pid!r}")
        ids.add(pid)
        status = p.get("status")
        if status not in RANK:
            errs.append(f"[inventory-schema] property {pid!r} has unknown status {status!r}")
            continue

        production = p.get("production", [])
        lean = p.get("lean", [])
        theorems = p.get("theorems", [])
        for sym in production:
            if sym not in fn_set:
                errs.append(f"[unknown-symbol] {pid}: {sym} is not a public kernel function")
            covered.add(sym)
        for a in p.get("assumptions", []):
            if a not in texts:
                errs.append(f"[unknown-assumption] {pid}: assumption {a!r} is not registered")

        if status != CHECKED:
            if not p.get("rationale") or not ISSUE_REF.match(p.get("follow_up", "")):
                errs.append(
                    f"[missing-rationale] {pid} is {status!r}: it needs a rationale and a "
                    "follow_up issue (#N)"
                )
        if RANK[status] >= RANK["model generated"]:
            expected = sorted(gen[s] for s in production if s in gen)
            missing = [s for s in production if s not in gen]
            if missing:
                errs.append(f"[lean-mismatch] {pid}: no generated definition for {missing}")
            if sorted(lean) != expected:
                errs.append(
                    f"[lean-mismatch] {pid}: lean {sorted(lean)} should be {expected} "
                    "(from Code/Funs.lean)"
                )
            for name in lean:
                if name not in lean_names:
                    errs.append(f"[lean-mismatch] {pid}: {name} is not in Code/Funs.lean")
        if status != CHECKED:
            continue

        if not production or not theorems:
            errs.append(f"[checked-without-theorems] {pid}: a checked property needs "
                        "production symbols and theorems")
        mentioned: set[str] = set()
        for t in theorems:
            if t in used_theorems:
                errs.append(f"[inventory-schema] {t} is listed by both {used_theorems[t]} and {pid}")
            used_theorems[t] = pid
            entry = lock_theorems.get(t)
            if entry is None:
                errs.append(
                    f"[theorem-missing] {pid}: {t} is not among the audited theorems "
                    "(deleted, renamed, or its module is not imported by proofs/VeriMap.lean)"
                )
                continue
            module = entry.get("module", "")
            if not module.startswith(("VeriMap.Properties.", "VeriMap.Spec.")):
                errs.append(f"[theorem-module] {pid}: {t} is in {module}, not Spec/Properties")
            bad = [a for a in entry.get("axioms", []) if a not in lean_policy]
            if bad:
                errs.append(f"[theorem-axioms] {pid}: {t} depends on {bad}")
            hits = set(entry.get("generated", [])) & set(lean)
            if not hits:
                errs.append(
                    f"[theorem-unrelated] {pid}: the statement of {t} mentions none of {lean}"
                )
            mentioned |= hits
        for name in lean:
            if name not in mentioned:
                errs.append(f"[symbol-unproved] {pid}: no listed theorem states anything about {name}")

    for e in inv.get("exempt", []):
        sym = e.get("symbol")
        if sym not in fn_set:
            errs.append(f"[unknown-symbol] exemption {sym!r} is not a public kernel function")
        if not e.get("rationale"):
            errs.append(f"[exempt-schema] exemption {sym!r} needs a rationale")
        covered.add(sym)

    for fn in fns:
        if fn not in covered:
            errs.append(
                f"[kernel-uncovered] {fn} is a public kernel function with no property "
                "(checked, or with a rationale and follow-up) and no exemption"
            )

    for r in reviews(inv):
        kind = r.get("change")
        unknown = set(r) - REVIEW_KEYS
        if kind not in REVIEW_KINDS:
            errs.append(f"[review-schema] unknown review change {kind!r}")
            continue
        need = ("rationale",) + REVIEW_KINDS[kind]
        missing = [k for k in need if not r.get(k)]
        if missing or unknown:
            errs.append(f"[review-schema] {kind} review needs {missing}, has unknown {sorted(unknown)}")
        if r.get("follow_up") and not ISSUE_REF.match(r["follow_up"]):
            errs.append(f"[review-schema] {kind} review follow_up must be an issue reference (#N)")
        for rid in r.get("replaced_by", []):
            if rid not in ids:
                errs.append(f"[review-schema] {kind} review: replacement {rid!r} is not a property")
        if kind == "removed" and r.get("property") in ids:
            errs.append(f"[id-reused] property id {r['property']!r} was removed and cannot be reused")

    if audit is not None and normalize_audit(audit) != normalize_audit(lock):
        errs.append(
            "[lock-stale] proofs/theorems.json differs from the fresh Lean audit; "
            "run `just proof-inventory` and review the statement diff"
        )

    if head.ledger is not None:
        rendered = splice_ledger(head.ledger, render_table(inv, lock))
        if rendered is None:
            errs.append(f"[ledger-stale] {LEDGER} lacks the proof-inventory markers")
        elif rendered != head.ledger:
            errs.append(
                f"[ledger-stale] the property table in {LEDGER} differs from "
                "proofs/inventory.toml; run `just proof-inventory`"
            )
    return errs


# ---------------------------------------------------------------------------
# Regression gate


def compare(base: Snapshot, head: Snapshot) -> tuple[list[str], list[str]]:
    """Findings and a list of human-readable changes (for the report)."""
    errs: list[str] = []
    changes: list[str] = []
    b_props, h_props = by_id(base.inventory), by_id(head.inventory)
    b_lock = base.lock.get("theorems", {})
    h_lock = head.lock.get("theorems", {})
    base_review_keys = {review_key(r) for r in reviews(base.inventory)}
    head_review_keys = {review_key(r) for r in reviews(head.inventory)}
    new_reviews = [r for r in reviews(head.inventory) if review_key(r) not in base_review_keys]

    for r in reviews(base.inventory):
        if review_key(r) not in head_review_keys:
            errs.append(f"[review-deleted] a {r.get('change')} review record from the base was "
                        "removed or edited; the review log is append-only")

    def reviewed(kind: str, **fields: str) -> bool:
        return any(
            r.get("change") == kind and all(r.get(k) == v for k, v in fields.items())
            for r in new_reviews
        )

    for pid, bp in b_props.items():
        hp = h_props.get(pid)
        b_status = bp.get("status")
        if hp is None:
            changes.append(f"removed `{pid}` (was {b_status})")
            if b_status == CHECKED and not reviewed("removed", property=pid):
                errs.append(f"[removed-checked] checked property {pid} was deleted without a "
                            "`removed` review record")
            continue
        h_status = hp.get("status")
        if h_status != b_status:
            changes.append(f"`{pid}`: {b_status} → {h_status}")
        if b_status != CHECKED:
            continue
        if RANK.get(h_status, -1) < RANK[CHECKED] and not reviewed("downgraded", property=pid):
            errs.append(f"[downgraded-checked] {pid} went from {CHECKED} to {h_status} without a "
                        "`downgraded` review record (with follow_up)")
        for t in bp.get("theorems", []):
            if t not in hp.get("theorems", []):
                changes.append(f"`{pid}`: theorem `{t}` dropped")
                if not reviewed("theorem-removed", property=pid, theorem=t):
                    errs.append(f"[theorem-removed] {pid} no longer lists {t}; add a "
                                "`theorem-removed` review record naming its replacement")
            elif t in b_lock and t in h_lock and b_lock[t]["statement"] != h_lock[t]["statement"]:
                changes.append(f"`{pid}`: statement of `{t}` changed")
                if not reviewed("statement-changed", property=pid, theorem=t):
                    errs.append(f"[statement-changed] the statement of {t} ({pid}) changed; add a "
                                "`statement-changed` review record after checking its strength")
        for s in bp.get("production", []):
            if s not in hp.get("production", []):
                changes.append(f"`{pid}`: production symbol `{s}` dropped")
                if not reviewed("symbol-removed", property=pid, symbol=s):
                    errs.append(f"[symbol-removed] {pid} no longer covers {s}")

    b_texts, h_texts = assumption_texts(base.inventory), assumption_texts(head.inventory)
    for aid, text in h_texts.items():
        if aid in b_texts and b_texts[aid] != text:
            changes.append(f"assumption `{aid}` reworded")
            if not reviewed("assumption-changed", assumption=aid):
                errs.append(f"[assumption-changed] assumption {aid} was reworded without review")
    for pid, hp in h_props.items():
        if hp.get("status") != CHECKED:
            continue
        before = set(b_props.get(pid, {}).get("assumptions", []))
        if b_props.get(pid, {}).get("status") != CHECKED:
            before = set()
        for a in hp.get("assumptions", []):
            if a not in before:
                changes.append(f"`{pid}`: relies on assumption `{a}`")
                if not reviewed("assumption-added", property=pid, assumption=a):
                    errs.append(f"[assumption-added] {pid} now relies on unapproved assumption "
                                f"{a}; add an `assumption-added` review record")

    b_ax, h_ax = allowed_axioms(base.audit_lean), allowed_axioms(head.audit_lean)
    for ax in h_ax:
        if ax not in b_ax:
            changes.append(f"axiom `{ax}` allowed")
            if not reviewed("axiom-added", axiom=ax):
                errs.append(f"[axiom-added] Audit.lean now accepts axiom {ax} without review")

    for path, text in base.spec.items():
        if head.spec.get(path) != text:
            what = "deleted" if path not in head.spec else "changed"
            changes.append(f"specification `{path}` {what}")
            if not reviewed("spec-changed", file=path):
                errs.append(f"[spec-changed] {path} was {what}; its definitions give meaning to "
                            "theorem statements, so add a `spec-changed` review record")

    b_ex = {e.get("symbol") for e in base.inventory.get("exempt", [])}
    for e in head.inventory.get("exempt", []):
        sym = e.get("symbol")
        if sym not in b_ex:
            changes.append(f"`{sym}` exempted from proof")
            if not reviewed("exempted", symbol=sym):
                errs.append(f"[new-exemption] {sym} was exempted from proof without an "
                            "`exempted` review record")

    for pid, hp in h_props.items():
        if pid not in b_props:
            changes.append(f"added `{pid}` ({hp.get('status')})")
        else:
            for t in hp.get("theorems", []):
                if t not in b_props[pid].get("theorems", []):
                    changes.append(f"`{pid}`: theorem `{t}` added")

    b_fns, h_fns = set(kernel_functions(base.kernel)), kernel_functions(head.kernel)
    for fn in h_fns:
        if fn not in b_fns:
            changes.append(f"new kernel function `{fn}`")
    for r in new_reviews:
        changes.append(f"review: {r.get('change')} — {r.get('rationale', '').strip()}")
    return errs, changes


def report(base: Snapshot | None, head: Snapshot, changes: list[str], errs: list[str]) -> str:
    h_fns = kernel_functions(head.kernel)
    h_cov = coverage(head.inventory, h_fns)
    h_counts = status_counts(head.inventory)
    lines = ["### Kernel proof inventory", ""]
    if base is None:
        lines += ["The base revision has no `proofs/inventory.toml`; nothing to compare.", ""]
        b_counts = {s: 0 for s in STATUSES}
        b_cov = (0, 0)
        b_thm = 0
    else:
        b_counts = status_counts(base.inventory)
        b_cov = coverage(base.inventory, kernel_functions(base.kernel))
        b_thm = len(base.lock.get("theorems", {}))
    lines += ["| Status | Base | Head | Change |", "| --- | ---: | ---: | ---: |"]
    for s in STATUSES:
        lines.append(f"| {s} | {b_counts[s]} | {h_counts[s]} | {h_counts[s] - b_counts[s]:+d} |")
    h_thm = len(head.lock.get("theorems", {}))
    lines += [
        f"| *audited theorems* | {b_thm} | {h_thm} | {h_thm - b_thm:+d} |",
        f"| *kernel functions with a checked property* | {b_cov[0]}/{b_cov[1]} "
        f"| {h_cov[0]}/{h_cov[1]} | {h_cov[0] - b_cov[0]:+d} |",
        "",
    ]
    lines += ["**Changes**", ""] + ([f"- {c}" for c in changes] or ["- none"]) + [""]
    if errs:
        lines += ["**Regressions (gate failed)**", ""] + [f"- {e}" for e in errs] + [""]
    else:
        lines += ["Gate passed: no unreviewed proof regression.", ""]
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# CLI


def _print_findings(tool: str, errs: list[str]) -> int:
    for e in errs:
        print(f"{tool}: {e}", file=sys.stderr)
    return 1 if errs else 0


def _load_audit(path: str | None) -> dict | None:
    if path is None:
        return None
    p = Path(path)
    if not p.is_file():
        raise UsageError(f"{p} is missing; run scripts/audit.sh (just audit) first")
    return _json(p.read_text(encoding="utf-8"), str(p))


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--root", type=Path, default=ROOT, help=argparse.SUPPRESS)
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("check")
    c.add_argument("--audit")
    w = sub.add_parser("write")
    w.add_argument("--audit", required=True)
    d = sub.add_parser("compare")
    d.add_argument("--base", required=True)
    d.add_argument("--summary")
    sub.add_parser("badge")
    args = ap.parse_args(argv)
    root: Path = args.root

    try:
        if args.cmd == "check":
            head = load_dir(root)
            errs = check(head, _load_audit(args.audit))
            if not errs:
                cov = coverage(head.inventory, kernel_functions(head.kernel))
                counts = ", ".join(f"{n} {s}" for s, n in status_counts(head.inventory).items() if n)
                print(
                    f"proof-inventory: {len(properties(head.inventory))} properties ({counts}); "
                    f"{cov[0]}/{cov[1]} public kernel functions have a checked property; "
                    f"{len(head.lock.get('theorems', {}))} audited theorems; ledger current"
                )
            return _print_findings("proof-inventory", errs)

        if args.cmd == "write":
            audit = normalize_audit(_load_audit(args.audit) or {})
            (root / LOCK).write_text(dump_lock(audit), encoding="utf-8", newline="\n")
            head = load_dir(root)
            spliced = splice_ledger(head.ledger or "", render_table(head.inventory, head.lock))
            if spliced is None:
                raise UsageError(f"{LEDGER} lacks the proof-inventory markers")
            (root / LEDGER).write_text(spliced, encoding="utf-8", newline="\n")
            print(f"proof-inventory: wrote {LOCK} and the {LEDGER} table; review the diff")
            return _print_findings("proof-inventory", check(load_dir(root), audit))

        if args.cmd == "compare":
            head = load_dir(root, with_ledger=False)
            base = load_git(root, args.base)
            errs, changes = compare(base, head) if base is not None else ([], [])
            text = report(base, head, changes, errs)
            print(text)
            summary = args.summary or os.environ.get("GITHUB_STEP_SUMMARY")
            if summary:
                with open(summary, "a", encoding="utf-8") as f:
                    f.write(text + "\n")
            return _print_findings("proof-diff", errs)

        if args.cmd == "badge":
            head = load_dir(root, with_ledger=False)
            cov = coverage(head.inventory, kernel_functions(head.kernel))
            print(f"{cov[0]}/{cov[1]}")
            return 0
    except UsageError as e:
        print(f"proof-inventory: {e}", file=sys.stderr)
        return 2
    return 2


if __name__ == "__main__":
    sys.exit(main())
