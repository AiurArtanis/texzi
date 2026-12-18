"""Verify one Windows candidate and summarize scoped, synthetic startup traces."""
import argparse
import functools
import csv
import hashlib
import json
import math
import re
import zipfile
from collections import defaultdict
from pathlib import Path

MARKDOWN = b"# TEXZI-STARTUP-HEADING\n\nTEXZI-STARTUP-BODY\n"
LARGE_ROW = b"TEXZI-LARGE-BODY".ljust(127, b".") + b"\n"


def digest(data):
    return hashlib.sha256(data).hexdigest().upper()


@functools.cache
def large_hash():
    h = hashlib.sha256()
    chunk = LARGE_ROW * 512
    for _ in range(320):
        h.update(chunk)
    return h.hexdigest().upper()


def file_hash(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest().upper()


def candidate(archive, exe, expected):
    sha = file_hash(archive)
    if sha != expected.upper():
        raise ValueError("candidate ZIP mismatch")
    with zipfile.ZipFile(archive) as z:
        if len(z.namelist()) != len(set(z.namelist())):
            raise ValueError("ambiguous archive")
        identity = dict(line.split("=", 1) for line in
                        z.read("build-identity.txt").decode("ascii").splitlines())
        if not re.fullmatch("[a-f0-9]{40}", identity["commit"]) or not identity["version"]:
            raise ValueError("missing build identity")
        if identity["target"] != "x86_64-pc-windows-msvc":
            raise ValueError("expected Windows MSVC release")
        with z.open("texzi-app.exe") as stream:
            pe = hashlib.file_digest(stream, "sha256").hexdigest().upper()
        if pe != file_hash(exe):
            raise ValueError("executable mismatch")
    return dict(zip=sha, exe=pe, commit=identity["commit"], version=identity["version"])


def percentiles(values):
    ordered = sorted(values)
    return {("max" if q == 100 else f"p{q}"): ordered[math.ceil(len(ordered) * q / 100) - 1] if values else None
            for q in (50, 95, 99, 100)}


def rows(raw, package):
    if raw["schema"] != 1 or any(raw[k] != package[k] for k in ("zip", "exe")):
        raise ValueError("mixed candidate or trace version")
    if raw["markdown"] != digest(MARKDOWN) or raw["large"] != large_hash():
        raise ValueError("fixture mismatch")
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,95}", raw["device"]):
        raise ValueError("require a non-identifying device alias")
    if raw["result"] not in ("passed", "failed", "timeout", "excluded"):
        raise ValueError("unknown result")
    if raw["result"] == "excluded" and not raw.get("reason", "").strip():
        raise ValueError("missing exclusion reason")
    base = {k: raw[k] for k in ("id", "os", "device", "cpu", "processors", "result", "phase")}
    base.update(package, dpi=raw.get("dpi") or None, hz=raw.get("hz") if (raw.get("hz") or 0) > 1 else None,
                reason=raw.get("reason"), cache="process-restart")
    start, frequency = raw["launch"], raw["frequency"]
    if frequency <= 0 or start <= 0:
        raise ValueError("invalid QPC clock")
    samples = defaultdict(list)

    def interval(name, a, b):
        if b is not None and a is not None:
            if not start <= a <= b:
                raise ValueError("invalid event order")
            samples[name].append((b - a) * 1000 / frequency)

    for key in ("window", "readable", "editable"):
        if key != "window" and (raw["mode"] != "rich" or raw.get("readable") is None):
            continue
        interval(key, start, raw.get(key))
    observed = [raw[k] for k in ("window", "readable", "editable", "source", "plain") if k in raw]
    if observed != sorted(observed):
        raise ValueError("out of order milestones")
    last = None
    active = False
    pending = None
    previous = start
    for line in raw["events"]:
        prefix, kind, a, b = line.split()
        a, b = int(a), int(b)
        if prefix != "TEXZI_PERF1" or b < previous:
            raise ValueError("invalid native event")
        previous = b
        if kind in ("change", "ime") and a == b:
            pending = (kind, a)
        elif kind == "superseded":
            pending = None
        elif kind == "body":
            if not samples["body"] and b <= raw.get("source", b):
                interval("body", start, b)
        elif kind == "wheel":
            active, last = True, None
        elif kind == "scroll" and active:
            interval("scroll", last, b)
            last = b
        elif kind in ("change_source", "change_large", "ime_source", "ime_large"):
            stage = "source" if kind.endswith("_source") else "plain"
            if pending != (kind.split("_")[0], a):
                raise ValueError("missing or superseded input")
            pending = None
            if stage in raw and a >= raw[stage] and (stage == "plain" or b <= raw.get("plain", b)):
                interval(kind, a, b)
        else:
            raise ValueError("unrecognized or unarmed trace event")
    if raw["result"] == "passed" and not all(samples[k] for k in ("window", "readable")):
        raise ValueError("missing successful startup observations")
    if raw.get("peakWorkingSet"):
        samples["peak"].append(raw["peakWorkingSet"])
    for metric, mode, fixture in (
        ("window", "shell", "markdown"), ("readable", raw["mode"], "markdown"),
        ("editable", raw["mode"], "markdown"), ("body", raw["mode"], "markdown"),
        ("change_source", "source", "markdown"), ("change_large", "plain", "large"),
        ("ime_source", "source", "markdown"), ("ime_large", "plain", "large"),
        ("scroll", "unknown", None), ("peak", "session", None),
    ):
        for index, value in enumerate(samples[metric] or [None]):
            yield dict(base, metric=metric, mode=mode, scenario="restore-and-edit",
                       fixture=fixture, fixture_sha256=raw[fixture] if fixture else None,
                       sample=index, value=value, unit="bytes" if metric == "peak" else "ms",
                       missing=value is None)


def summarize(records):
    groups = defaultdict(list)
    keys = ("zip", "os", "device", "cpu", "processors", "dpi", "hz", "scenario",
            "cache", "mode", "fixture_sha256", "metric", "unit")
    for row in records:
        groups[tuple(row[k] for k in keys)].append(row)
    for key, group in groups.items():
        values = [r["value"] for r in group if r["result"] == "passed" and not r["missing"]]
        yield dict(zip(keys, key), n=len(values), missing=sum(r["missing"] for r in group),
                   skipped=sum(r["result"] != "passed" for r in group), **percentiles(values))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("exe", type=Path)
    parser.add_argument("sha256")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--trace", type=Path, action="append")
    args = parser.parse_args()
    package = candidate(args.archive, args.exe, args.sha256)
    print(json.dumps(package))
    if not args.trace:
        return
    if not args.out:
        parser.error("--trace requires --out")
    traces = [json.loads(path.read_text(encoding="utf-8-sig")) for path in args.trace]
    if len({r["id"] for r in traces}) != len(traces):
        raise ValueError("duplicate run")
    records = [row for raw in traces for row in rows(raw, package)]
    args.out.mkdir(parents=True, exist_ok=True)
    with (args.out / "samples.csv").open("x", newline="", encoding="utf-8") as f:
        writer = csv.DictWriter(f, fieldnames=records[0])
        writer.writeheader()
        writer.writerows(records)
    (args.out / "summary.json").write_text(json.dumps(
        dict(candidate=package, groups=list(summarize(records))), indent=2), encoding="utf-8")
    if any(r["result"] != "passed" for r in traces):
        raise SystemExit("Incomplete trials retained in report")


if __name__ == "__main__":
    main()
