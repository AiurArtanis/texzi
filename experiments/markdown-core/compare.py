"""Run the two previously frozen probes in alternating order. See README.md."""
import ctypes
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time


class Memory(ctypes.Structure):
    _fields_ = [("size", ctypes.c_uint), ("faults", ctypes.c_uint)] + [
        (key, ctypes.c_size_t) for key in "peak_ws ws peak_paged paged peak_nonpaged nonpaged pagefile peak_pagefile".split()
    ]


def peak(proc):
    if os.name != "nt":
        return None
    # CPython's handle to the single, just-exited probe. No other processes.
    fn = ctypes.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    fn.argtypes = [ctypes.c_void_p, ctypes.POINTER(Memory), ctypes.c_uint]
    mem = Memory()
    mem.size = ctypes.sizeof(mem)
    if not fn(int(proc._handle), ctypes.byref(mem), mem.size):
        raise ctypes.WinError(ctypes.get_last_error())
    return mem.peak_ws


def pinned(root):
    rec = json.loads((root / "identity.json").read_bytes())
    exe = root / rec["file"]
    assert not rec["fresh"] and not rec["exit"]
    with exe.open("rb") as f:
        assert rec["sha256"] == hashlib.file_digest(f, "sha256").hexdigest()
    return rec, exe


def one(arm, shape, size, repeat):
    record, exe = probes[arm]
    target = out / f"{size}-{shape}-{repeat}-{arm}"
    cmd = [str(exe), "--ignored", "--exact", "rich_projection::projection_work::measure_projection_work",
           "--nocapture", "--test-threads=1"]
    env = dict(os.environ, TEXZI_MEASURE_SHAPE=shape, TEXZI_MEASURE_BYTES=str(size))
    start = time.time()
    proc = subprocess.Popen(cmd, env=env, cwd=out, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    stdout, stderr = proc.communicate()
    seconds = time.time() - start
    target.with_suffix(".stdout").write_bytes(stdout)
    target.with_suffix(".stderr").write_bytes(stderr)
    memory = peak(proc)
    data = dict(arm=arm, commit=record["commit"], sha256=record["sha256"], repeat=repeat,
                shape=shape, size=size, cmd=cmd, pid=proc.pid, exit=proc.returncode, start=start,
                elapsed=seconds, peak_working_set=memory)
    opened = re.findall(rb"PROFILE_OPEN shape=(\w+) bytes=(\d+) blocks=(\d+) open_us=(\d+)", stderr)
    events = [json.loads(row.split(b" ", 1)[1]) for row in stderr.splitlines() if row.startswith(b"PROFILE_EVENT ")]
    if opened:
        data["open_us"] = int(opened[0][3])
    data["events"] = events
    with (out / "observations.jsonl").open("a", encoding="utf8") as f:
        print(json.dumps(data), file=f)
    print(shape, size, repeat, arm, proc.returncode, memory, round(seconds, 3), flush=True)
    assert proc.returncode == 0 and b"1 passed;" in stdout, target
    assert len(opened) == 1 and (opened[0][0].decode(), int(opened[0][1])) == (shape, size)
    assert [event["event"] for event in events] == ["insert", "replace", "delete", "asterisk"]
    assert all(event["shape"] == shape and event["bytes"] == size for event in events)
    return [{k: v for k, v in event.items() if k not in ("work", "dispatch_us", "undo_us", "list_lookups", "history_charge")} for event in events]


old, new, out = (Path(arg).resolve() for arg in sys.argv[1:4])
probes = [pinned(old), pinned(new)]
for key in ("fixture", "driver", "rustflags"):
    assert probes[0][0][key] == probes[1][0][key], key
out.mkdir(parents=True)
samples = int(sys.argv[4])
assert samples >= 1 and len(sys.argv) > 5
shapes = os.environ.get("TEXZI_MEASURE_SHAPES", "long,prose,mixed").split(",")
assert shapes and all(shape in ("long", "prose", "mixed", "structured", "containers", "fence") for shape in shapes)
for size in map(int, sys.argv[5:]):
    for shape in shapes:
        for repeat in range(samples):
            a, b = (repeat % 2, (repeat + 1) % 2)
            left = one(a, shape, size, repeat)
            right = one(b, shape, size, repeat)
            assert left == right
print("paired source and event schedules verified")
