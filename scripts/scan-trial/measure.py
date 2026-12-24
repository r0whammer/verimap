"""Run one command and record its time, graphics memory and main memory.

    python measure.py LABEL RESULTS.jsonl LOG.txt -- program arguments...

Graphics memory is what the whole card uses, sampled twice a second, next to
what it used just before the start. Windows does not report it per program, so
keep other programs that use the card closed.
"""

import json
import pathlib
import subprocess
import sys
import threading
import time


def card_memory():
    out = subprocess.run(
        ["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"],
        capture_output=True, text=True).stdout.split()
    return int(out[0]) if out and out[0].isdigit() else 0  # one missed sample must not end a long run


def main_memory(pid):
    """Peak working set of a running Windows program, in MB."""
    import ctypes
    from ctypes import wintypes

    class Counters(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
            (name, ctypes.c_size_t) for name in
            ("peak", "now", "a", "b", "c", "d", "pagefile", "peak_pagefile")]

    kernel = ctypes.WinDLL("kernel32")
    kernel.OpenProcess.restype = wintypes.HANDLE
    handle = kernel.OpenProcess(0x1000, False, pid)
    if not handle:
        return 0
    counters = Counters()
    counters.cb = ctypes.sizeof(counters)
    kernel.K32GetProcessMemoryInfo.argtypes = [wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD]
    ok = kernel.K32GetProcessMemoryInfo(handle, ctypes.byref(counters), counters.cb)
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    kernel.CloseHandle(handle)
    return counters.peak // 2**20 if ok else 0


def run(label, results, log, command, cwd=None):
    before = card_memory()
    peak = {"card": before, "main": 0}
    done = threading.Event()
    pathlib.Path(log).parent.mkdir(parents=True, exist_ok=True)
    with open(log, "w", encoding="utf-8", errors="replace") as file:
        start = time.monotonic()
        process = subprocess.Popen([str(part) for part in command], stdout=file, stderr=subprocess.STDOUT, cwd=cwd)

        def watch():
            while not done.wait(0.5):
                peak["card"] = max(peak["card"], card_memory())
                peak["main"] = max(peak["main"], main_memory(process.pid))

        watcher = threading.Thread(target=watch, daemon=True)
        watcher.start()
        code = process.wait()
        seconds = time.monotonic() - start
        done.set()
        watcher.join()
    row = {"label": label, "exit": code, "seconds": round(seconds, 1), "card_before_mb": before,
           "card_peak_mb": peak["card"], "card_added_mb": peak["card"] - before, "main_peak_mb": peak["main"]}
    with open(results, "a", encoding="utf-8") as file:
        file.write(json.dumps(row) + "\n")
    print(json.dumps(row), flush=True)
    return code


if __name__ == "__main__":
    if len(sys.argv) < 6 or sys.argv[4] != "--":
        sys.exit(__doc__)
    sys.exit(run(sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[5:]))
