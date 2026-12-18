"""Verify and run the ignored Windows Core mount probe in a new directory.

python -B viewport.py OLD_FROZEN NEW_FROZEN NEW_OUTPUT [REPEATS]
Each frozen directory is produced by freeze.py from a fresh overlay.py archive.
No native window is created. Measurements cover instrumented Core mount traffic.
"""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time


TEST = "rich_thumb_tests::viewport::measure_viewport"
SAMPLES = (("mixed", 100_000), ("prose", 1_000_000), ("structured", 1_000_000), ("long", 1_000_000))
PHASES = ("head", "to_tail", "tail", "to_head", "return")


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def frozen(root):
    identity = root / "identity.json"
    rec = json.loads(identity.read_bytes())
    exe = root / rec["file"]
    assert rec["fresh"] is False and rec["exit"] == 0
    assert exe.parent == root and exe.stat().st_size == rec["size"] and sha(exe) == rec["sha256"]
    assert rec["viewport_fixture"] == rec["after"]["viewport.rs"]
    assert "../rich_thumb_tests.rs" in rec["after"]
    return rec, exe, sha(identity)


def run(probe, arm, shape, size, repeat, out):
    record, exe, identity = probe
    stem = out / f"{size}-{shape}-{repeat}-{arm}"
    cmd = [str(exe), "--ignored", "--exact", TEST, "--nocapture", "--test-threads=1"]
    env = dict(os.environ, TEXZI_MEASURE_SHAPE=shape, TEXZI_MEASURE_BYTES=str(size))
    start = time.perf_counter()
    proc = subprocess.Popen(cmd, cwd=out, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    stdout, stderr = proc.communicate()
    elapsed = time.perf_counter() - start
    log, err = stem.with_suffix(".stdout"), stem.with_suffix(".stderr")
    log.write_bytes(stdout)
    err.write_bytes(stderr)
    samples = [json.loads(s.removeprefix(b"VIEWPORT_SAMPLE ")) for s in stderr.splitlines()
               if s.startswith(b"VIEWPORT_SAMPLE ")]
    rows = [json.loads(s.removeprefix(b"VIEWPORT_RESULT ")) for s in stderr.splitlines()
            if s.startswith(b"VIEWPORT_RESULT ")]
    receipt = dict(arm=arm, shape=shape, size=size, repeat=repeat, cmd=cmd, exit=proc.returncode,
                   pid=proc.pid, elapsed=elapsed, commit=record["commit"], tree=record["tree"],
                   sha256=record["sha256"], identity_sha256=identity, samples=samples, results=rows,
                   fixture=record["viewport_fixture"], workload=record["fixture"],
                   stdout_sha256=sha(log), stderr_sha256=sha(err))
    with (out / "viewport.jsonl").open("a", encoding="utf8") as f:
        print(json.dumps(receipt), file=f)
    assert proc.returncode == 0 and f"test {TEST} ... ok".encode() in stdout, err
    assert b"test result: ok. 1 passed; 0 failed;" in stdout and len(rows) == 1, err
    result = rows[0]
    assert (result["shape"], result["bytes"]) == (shape, size), err
    assert [m["fraction"] for m in result["moves"]] == [1.0, 0.0], err
    if shape == "long":
        assert result["blocks"] == 1 and result["receiver"] is None, err
        assert [s["phase"] for s in samples] == ["head", "tail", "return"], err
        assert all("ticket" not in m for m in result["moves"]), err
        for s in samples:
            assert s["boxes"][0] == s["boxes"][1] and all(s["intersects"]), err
        start, end, back = [s["boxes"][0] for s in samples]
        assert start == back and start[3] > samples[0]["viewport"][1], err
        assert abs(start[1] - end[1] - result["moves"][0]["offset"]) < 0.5, err
        assert end[1] < 0 and end[1] + end[3] <= samples[1]["viewport"][1] + 0.5, err
        presence = [(1, 1)] * 3
    else:
        assert result["blocks"] > 300 and result["receiver"] is not None, err
        assert [s["phase"] for s in samples] == list(PHASES), err
        assert result["moves"][0]["ticket"] != result["moves"][1]["ticket"], err
        presence = [(1, 0), (1, 1), (0, 1), (1, 1), (1, 0)]
    for sample, ends in zip(samples, presence, strict=True):
        assert tuple(box is not None for box in sample["boxes"]) == ends, err
        if ends != (1, 1):
            assert tuple(sample["intersects"]) == ends, err
    print(shape, size, repeat, arm, result["blocks"], result["peak_nodes"],
          result["peak_texts"], round(elapsed, 3), flush=True)
    # Node IDs, geometry, operation counts and costs are observations, not inputs.
    return result["sha256"], result["blocks"], [s["viewport"] for s in samples]


def main():
    if not __debug__ or len(sys.argv) not in (4, 5):
        raise SystemExit(__doc__)
    old, new, out = (Path(arg).resolve() for arg in sys.argv[1:4])
    repeats = int(sys.argv[4]) if len(sys.argv) == 5 else 1
    assert repeats >= 1
    probes = [frozen(old), frozen(new)]
    for key in ("fixture", "viewport_fixture", "driver", "rustflags"):
        assert probes[0][0][key] == probes[1][0][key], key
    assert probes[0][0]["commit"] != probes[1][0]["commit"]
    out.mkdir(parents=True)
    for shape, size in SAMPLES:
        for repeat in range(repeats):
            a, b = repeat % 2, (repeat + 1) % 2
            left = run(probes[a], a, shape, size, repeat, out)
            right = run(probes[b], b, shape, size, repeat, out)
            assert left == right, (shape, size, left, right)
    print("paired viewport inputs, endpoint boxes and thumb receipts verified")


if __name__ == "__main__":
    main()
