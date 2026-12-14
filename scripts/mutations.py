"""Exercise each kernel comparison in an isolated workspace. Fail on survivors."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SOURCE = Path("crates/verimap-kernel/src/lib.rs")
BOUNDARY = {"<=": "<", ">=": ">", "<": "<=", ">": ">=", "==": "!=", "!=": "=="}
INVERSE = {"<=": ">", ">=": "<", "<": ">=", ">": "<="}


def mutations(source, broad):
    for line, text in enumerate(source.splitlines(keepends=True), 1):
        code = text.partition("//")[0]
        for match in re.finditer(r" (?P<op><=|>=|==|!=|<|>) ", code):
            op = match["op"]
            replacements = [BOUNDARY[op]]
            if broad and op in INVERSE:
                replacements.append(INVERSE[op])
            for new in replacements:
                start, end = match.span("op")
                yield line, start, end, new, f"{line}:{start + 1} {op} -> {new}"


def run(work):
    result = subprocess.run(
        ["cargo", "test", "--locked", "-q", "-p", "verimap-kernel", "--tests"],
        cwd=work, env={**os.environ, "CARGO_TARGET_DIR": str(work / "target")},
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=180,
    )
    if result.returncode and "test result: FAILED" not in result.stdout:
        sys.exit(result.stdout)
    return result


def main():
    os.environ.setdefault("PROPTEST_RNG_SEED", "42")
    print("PROPTEST_RNG_SEED=" + os.environ["PROPTEST_RNG_SEED"], flush=True)
    source = (ROOT / SOURCE).read_text(encoding="utf-8")
    lines = source.splitlines(keepends=True)
    cases = list(mutations(source, "--broad" in sys.argv))
    if len(cases) < 16:
        sys.exit("Kernel mutation inventory below the reviewed minimum of 16")
    survivors = []
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copy(ROOT / name, work)
        shutil.copytree(ROOT / "crates", work / "crates")
        baseline = run(work)
        if baseline.returncode:
            sys.exit(baseline.stdout)
        for line, start, end, new, label in cases:
            original = lines[line - 1]
            lines[line - 1] = original[:start] + new + original[end:]
            (work / SOURCE).write_text("".join(lines), encoding="utf-8")
            lines[line - 1] = original
            result = run(work)
            if not result.returncode:
                survivors.append(label)
            print(label, "caught" if result.returncode else "SURVIVED", flush=True)
    print(f"{len(cases) - len(survivors)}/{len(cases)} caught. Survivors: {survivors}")
    return int(bool(survivors))


if __name__ == "__main__":
    sys.exit(main())
