"""Work and time per key in the whole workbench, without a window or a screen.

run      makes the samples, types into each and keeps every round
compare  sets two runs of the same samples side by side

The program is the app's own test binary of an optimised build:
cargo test --release -p texzi-app --bin texzi-app --no-run --locked
"""
import argparse
import csv
import ctypes
import json
import os
import platform
import subprocess
import sys
import time
from pathlib import Path

from windows_performance import file_hash, percentiles
from windows_performance_fixtures import generate

SCHEMA = 1
TEST = "app_shell::reading_column_tests::editing_work::measure_editing_work"
PLACES = ("first", "middle", "last")
VIEWS = ("rich", "typewriter", "source", "outline")
# Every round has these, and nothing else.
TIMES = ("handled_us", "committed_us", "settled_us")
# The entry in the outline follows a pause in typing. Only the outline view waits for it.
OUTLINE = "outlined_us"
COUNTS = ("complete_reads", "partial_reads", "partial_bytes", "prepared", "prepared_bytes",
          "laid_out", "laid_out_bytes", "items")
TYPED = "defghij "
# Text that a character can be typed into without a rule of its own applying.
MARKS = {"mixed.md": b"quote", "headings.md": b"Heading"}


def headings():
    """480 headings of all six levels, each with a paragraph: within what the outline reads."""
    return "".join(f"{'#' * (i % 6 + 1)} Heading {i:04d}\n\n中文 text {'x' * 300}\n\n"
                   for i in range(480)).encode()


class Invalid(ValueError):
    """A result that must not count as a measurement."""


def anchor(name, data, place):
    """The byte between two letters nearest to the start, the middle or the end."""
    mark = MARKS.get(name, b"xxx")
    if place == "last":
        found = data.rfind(mark)
    else:
        found = data.find(mark, 0 if place == "first" else len(data) // 2)
    if found < 0:
        raise Invalid(f"{name} has no place to type at")
    return found + 1


def read_rounds(raw, keys, outline=False):
    """The head and the rounds of one group. Raises when anything is missing."""
    lines = raw.splitlines()
    if not raw.endswith("\n") or not lines:
        raise Invalid("cut off")
    try:
        head, *rounds = [json.loads(line) for line in lines]
    except json.JSONDecodeError as error:
        raise Invalid(f"not JSON: {error}") from None
    if head.get("schema") != SCHEMA or head.get("rounds") != len(rounds):
        raise Invalid("the head does not match the rounds")
    if any(type(head.get(name)) is not int or head[name] < 0
           for name in ("opened_us", "idle_items", "idle_prepared")):
        raise Invalid("the head is not complete")
    if not 0 < len(rounds) <= keys:
        raise Invalid(f"{len(rounds)} rounds for {keys} keys")
    for i, row in enumerate(rounds):
        if set(row) != {"round", "text", OUTLINE, *TIMES, *COUNTS}:
            raise Invalid(f"round {i} has other fields")
        if row["round"] != i or row["text"] != TYPED[i % len(TYPED)]:
            raise Invalid(f"round {i} is out of order")
        if any(type(row[name]) is not int or row[name] < 0 for name in (*TIMES, *COUNTS)):
            raise Invalid(f"round {i} has a value that is not a count")
        if not row["handled_us"] <= row["committed_us"] <= row["settled_us"]:
            raise Invalid(f"round {i} goes back in time")
        seen = row[OUTLINE]
        if (type(seen) is not int or seen < row["settled_us"]) if outline else seen is not None:
            raise Invalid(f"round {i} has no delay of the outline" if outline else
                          f"round {i} has a delay of the outline")
    return head, rounds


def metrics(view):
    return (*TIMES, OUTLINE, *COUNTS) if view == "outline" else (*TIMES, *COUNTS)


def summarize(rounds, view):
    return {name: percentiles([row[name] for row in rounds]) for name in metrics(view)}


def used(process):
    """Peak working set in bytes and processor time in milliseconds of a process that ended."""
    if os.name != "nt":
        return None, None

    class Memory(ctypes.Structure):
        _fields_ = [("cb", ctypes.c_ulong), ("faults", ctypes.c_ulong),
                    *((name, ctypes.c_size_t) for name in (
                        "peak", "current", "a", "b", "c", "d", "pagefile", "peak_pagefile"))]

    memory = Memory(cb=ctypes.sizeof(Memory))
    handle = ctypes.c_void_p(int(process._handle))
    psapi, kernel = ctypes.WinDLL("psapi"), ctypes.WinDLL("kernel32")
    if not psapi.GetProcessMemoryInfo(handle, ctypes.byref(memory), memory.cb):
        return None, None
    times = [ctypes.c_ulonglong() for _ in range(4)]
    if not kernel.GetProcessTimes(handle, *(ctypes.byref(t) for t in times)):
        return memory.peak, None
    return memory.peak, (times[2].value + times[3].value) // 10_000


def command(exe):
    return [exe, "--ignored", "--exact", TEST, "--test-threads=1"]


def measure(exe, folder, name, place, view, keys, seconds):
    sample = folder / "fixtures" / name
    at = anchor(name, sample.read_bytes(), place)
    group = dict(sample=name, place=place, view=view, at=at, keys=keys)
    raw = folder / "raw" / f"{Path(name).stem}-{place}-{view}.ndjson"
    env = dict(os.environ, TEXZI_WORK_SAMPLE=str(sample), TEXZI_WORK_AT=str(at),
               TEXZI_WORK_VIEW=view, TEXZI_WORK_KEYS=str(keys), TEXZI_WORK_SECONDS=str(seconds),
               TEXZI_WORK_OUT=str(raw))
    started = time.monotonic()
    process = subprocess.Popen(command(exe), env=env, stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT)
    try:
        output, _ = process.communicate(timeout=seconds + 600)
    except subprocess.TimeoutExpired:
        process.kill()
        output, _ = process.communicate()
        group["failure"] = "timeout"
    group["wall_ms"] = round((time.monotonic() - started) * 1000)
    group["peak_working_set"], group["processor_ms"] = used(process)
    try:
        if process.returncode or "failure" in group:
            raise Invalid(group.get("failure", f"exit code {process.returncode}"))
        head, rounds = read_rounds(raw.read_text(encoding="utf-8"), keys, view == "outline")
        group.update(raw=raw.name, raw_sha256=file_hash(raw), rounds=len(rounds),
                     complete=len(rounds) == keys, summary=summarize(rounds, view),
                     **{name: head[name] for name in
                        ("opened_us", "caret_top", "idle_items", "idle_prepared")})
    except (Invalid, OSError) as error:
        group.update(failure=str(error), complete=False,
                     output=output.decode("utf-8", "replace")[-2000:])
    return group


def run(args):
    folder = args.out.resolve()
    folder.mkdir(parents=True)
    (folder / "raw").mkdir()
    generate(folder / "fixtures")
    (folder / "fixtures" / "headings.md").write_bytes(headings())
    exe = args.exe.resolve()
    samples = {path.name: dict(bytes=path.stat().st_size, sha256=file_hash(path))
               for path in (folder / "fixtures").glob("*.md")}
    result = dict(schema=SCHEMA, label=args.label, commit=args.commit, exe=file_hash(exe),
                  system=platform.platform(), processor=platform.processor(),
                  processors=os.cpu_count(), python=platform.python_version(),
                  samples={name: samples[name] for name in args.samples}, groups=[])
    for name in args.samples:
        for place in args.places:
            for view in args.views:
                # Only headings have an entry in the outline.
                if view == "outline" and name != "headings.md":
                    continue
                group = measure(exe, folder, name, place, view, args.keys, args.seconds)
                result["groups"].append(group)
                p95 = group.get("summary", {}).get("settled_us", {}).get("p95")
                print(name, place, view, group.get("failure") or
                      f"{group['rounds']} rounds, p95 {p95 / 1000:.2f} ms", flush=True)
    (folder / "run.json").write_text(json.dumps(result, indent=1, ensure_ascii=False) + "\n",
                                     encoding="utf-8", newline="\n")
    with open(folder / "summary.csv", "w", encoding="utf-8", newline="") as file:
        table = csv.writer(file)
        table.writerow(["sample", "place", "view", "rounds", "metric", "p50", "p95", "p99", "max"])
        for group in result["groups"]:
            for metric, values in group.get("summary", {}).items():
                table.writerow([group["sample"], group["place"], group["view"], group["rounds"],
                                metric, *(values[q] for q in ("p50", "p95", "p99", "max"))])
    if not result["groups"]:
        print("nothing was measured: no sample has the chosen views", file=sys.stderr)
        return 1
    return 0 if all(group["complete"] for group in result["groups"]) else 1


def load(folder):
    """A run whose raw rounds are still the ones that were measured. A group that
    ended early is kept, with the rounds counted here under `measured`."""
    result = json.loads((folder / "run.json").read_text(encoding="utf-8"))
    if result.get("schema") != SCHEMA:
        raise Invalid(f"{folder}: other schema")
    groups = {}
    for group in result["groups"]:
        key = tuple(group[name] for name in ("sample", "place", "view"))
        if key in groups:
            raise Invalid(f"{folder}: {key} twice")
        group["measured"] = 0
        if "failure" not in group:
            if "raw" not in group:
                raise Invalid(f"{folder}: {key} has neither rounds nor a failure")
            raw = folder / "raw" / group["raw"]
            if file_hash(raw) != group["raw_sha256"]:
                raise Invalid(f"{raw}: not the measured rounds")
            outline = group["view"] == "outline"
            _, rounds = read_rounds(raw.read_text(encoding="utf-8"), group["keys"], outline)
            if summarize(rounds, group["view"]) != group["summary"] or len(rounds) != group["rounds"]:
                raise Invalid(f"{raw}: other summary")
            group["measured"] = len(rounds)
        groups[key] = group
    return result, groups


def shortfall(group):
    """Why a group from `load` is not a whole measurement. None if it is one."""
    if "failure" in group:
        return f"failed: {group['failure']}"
    keys, measured = group["keys"], group["measured"]
    if type(keys) is not int or keys <= 0 or measured != keys:
        return f"{measured} of {keys} keys"
    if group.get("complete") is not True:
        return f"{measured} of {keys} keys, but not marked complete"
    return None


def compare(before, after, limit):
    """Rows for both runs, the groups that became slower than the limit, and the
    groups that either run did not finish. Those have no numbers in the rows."""
    (a, old), (b, new) = load(before), load(after)
    if a["samples"] != b["samples"]:
        raise Invalid("the samples differ")
    if set(old) != set(new):
        raise Invalid("the groups differ")
    if not old:
        raise Invalid("neither run has a group")
    rows, slower, unfinished = [], [], []
    for key, x in old.items():
        y = new[key]
        if x["at"] != y["at"] or x["keys"] != y["keys"]:
            raise Invalid(f"{key}: other keys or place")
        short = shortfall(x), shortfall(y)
        if any(short):
            rows.append((*key, "unfinished", *(reason or "ok" for reason in short), "", ""))
            unfinished.append(key)
            continue
        for metric in metrics(x["view"]):
            p, q = x["summary"][metric], y["summary"][metric]
            rows.append((*key, metric, p["p50"], q["p50"], p["p95"], q["p95"]))
        for metric in ("opened_us", "idle_items", "idle_prepared", "peak_working_set"):
            rows.append((*key, metric, x[metric], y[metric], "", ""))
        if y["summary"]["settled_us"]["p95"] > limit * x["summary"]["settled_us"]["p95"]:
            slower.append(key)
    return rows, slower, unfinished


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    one = commands.add_parser("run")
    one.add_argument("--exe", type=Path, required=True)
    one.add_argument("--out", type=Path, required=True, help="a new directory")
    one.add_argument("--label", default="")
    one.add_argument("--commit", default="")
    one.add_argument("--samples", nargs="+",
                     default=["short.md", "table.md", "mixed.md", "headings.md", "single.md"])
    one.add_argument("--places", nargs="+", choices=PLACES, default=PLACES)
    one.add_argument("--views", nargs="+", choices=VIEWS, default=VIEWS)
    one.add_argument("--keys", type=int, default=200)
    one.add_argument("--seconds", type=int, default=120, help="a group ends early after this")
    two = commands.add_parser("compare")
    two.add_argument("before", type=Path)
    two.add_argument("after", type=Path)
    two.add_argument("--limit", type=float, default=1.25, help="p95 of a key, after / before")
    args = parser.parse_args()
    if args.command == "run":
        return run(args)
    try:
        rows, slower, unfinished = compare(args.before, args.after, args.limit)
    except Invalid as error:
        print("cannot compare:", error, file=sys.stderr)
        return 1
    table = csv.writer(sys.stdout, lineterminator="\n")
    table.writerow(["sample", "place", "view", "metric", "before p50", "after p50", "before p95", "after p95"])
    table.writerows(rows)
    for key in unfinished:
        print("unfinished:", *key, file=sys.stderr)
    for key in slower:
        print("slower:", *key, file=sys.stderr)
    return 1 if slower or unfinished else 0


if __name__ == "__main__":
    sys.exit(main())
