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
def large_hash(edited=False):
    h = hashlib.sha256(b"~" if edited else b"")
    chunk = LARGE_ROW * 512
    h.update(chunk[:20] + b"\n" + chunk[21:])
    for _ in range(319):
        h.update(chunk)
    return h.hexdigest().upper()


def file_hash(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest().upper()


def candidate(archive, exe, expected, commit=None, run=None, attempt=None):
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
        for key, value in (("commit", commit), ("run", run), ("attempt", attempt)):
            if value is not None and identity.get(key) != value:
                raise ValueError(f"candidate {key} mismatch")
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


def scroll_intervals(events, frequency, start, end):
    """A notch opens a burst. A motion can have several queued paint offsets."""
    previous = start
    notch = last = None
    pending = False
    frames = 0
    gaps = []
    for kind, a, b in events:
        if a != 0 or not previous < b < end:
            raise ValueError("invalid wheel/scroll timestamp")
        previous = b
        if kind in ("wheel", "notch"):
            # Only input is bounded by the delivery phase. A legitimate
            # last notch may generate motion and Presents during the drain.
            if b - start >= 8 * frequency:
                raise ValueError("wheel input outside delivery window")
            new = notch is None or (b - notch) * 4 >= frequency
            if (kind == "wheel") != new:
                raise ValueError("incorrect wheel boundary")
            if pending:
                raise ValueError("interrupted wheel movement")
            if new:
                if notch is not None and (frames < 2 or last < notch):
                    raise ValueError("unfinished wheel burst")
                last = None
                frames = 0
            notch = b
        elif notch is None or (b - notch) * 4 >= frequency:
            raise ValueError("unarmed or stale scroll")
        elif kind == "motion" and not pending:
            pending = True
        elif kind in ("scroll", "scroll_more") and pending:
            if last is not None:
                gaps.append((b - last) * 1000 / frequency)
            pending = kind == "scroll_more"
            frames += 1
            last = b
        else:
            raise ValueError("unmatched motion or scroll")
    if frames < 2 or pending or last is None or last < notch or (end - last) * 4 < frequency:
        raise ValueError("missing intervals or unfinished wheel burst")
    return gaps


def manual_events(lines):
    """Check sequence, FNV-1a of canonical LF records and native write status."""
    if not isinstance(lines, list) or not 2 <= len(lines) <= 16385:
        raise ValueError("missing or invalid manual stream")
    checksum = 2166136261
    events = []
    for seq, line in enumerate(lines[:-1], 1):
        if not isinstance(line, str) or not re.fullmatch(
                rf"TEXZI_PERF2 {seq} [a-z_]+ [0-9]{{1,19}} [0-9]{{1,19}}", line):
            raise ValueError("damaged or out of sequence manual stream")
        for byte in (line + "\n").encode("ascii"):
            checksum = ((checksum ^ byte) * 16777619) & 0xffffffff
        events.append("TEXZI_PERF1 " + line.split(" ", 2)[2])
    if lines[-1] != f"TEXZI_PERF2 end {len(events)} {checksum}":
        raise ValueError("incomplete or corrupt manual stream")
    return events


def rows(raw, package):
    if raw["schema"] != 3 or any(raw[k] != package[k] for k in ("zip", "exe")):
        raise ValueError("mixed candidate or trace version")
    if raw["markdown"] != digest(MARKDOWN) or raw["large"] != large_hash():
        raise ValueError("fixture mismatch")
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,95}", raw["device"]):
        raise ValueError("require a non-identifying device alias")
    if raw["result"] not in ("passed", "failed", "timeout", "excluded"):
        raise ValueError("unknown result")
    if raw["result"] != "passed" and not (raw.get("reason") or "").strip():
        raise ValueError("missing failure or exclusion reason")
    base = {k: raw[k] for k in ("id", "os", "device", "cpu", "processors", "result", "phase")}
    base.update(package, dpi=raw.get("dpi") or None, hz=raw.get("hz") if (raw.get("hz") or 0) > 1 else None,
                reason=raw.get("reason"), cache="process-restart")
    manual = raw.get("manualWheel", False)
    if type(manual) is not bool:
        raise ValueError("invalid wheel scenario")
    idle = raw["measureIdle"]
    if type(idle) is not bool:
        raise ValueError("invalid idle scenario")
    start, frequency = raw["launch"], raw["frequency"]
    if frequency <= 0 or start <= 0:
        raise ValueError("invalid QPC clock")
    samples = defaultdict(list)

    def interval(name, a, b):
        if b is not None and a is not None:
            if not start <= a <= b:
                raise ValueError("invalid event order")
            samples[name].append((b - a) * 1000 / frequency)

    for key in ("window", "readable", "provider"):
        if key != "window" and (raw["mode"] != "rich" or raw.get("readable") is None):
            continue
        interval(key, start, raw.get(key))
    observed = [raw[k] for k in ("window", "readable", "provider", "startupSample", "idleStart", "idleSample", "switchRequest",
                                   "source", "sourceSaved", "plain", "plainSaved") if k in raw]
    if observed != sorted(observed):
        raise ValueError("out of order milestones")
    motion = []
    bindings = []
    large_end = None
    pending = None
    # One restored document and exactly two UIA marker writes per smoke run.
    # A repaint is not another input. The recorder emits body only once and
    # emits change/ime only for the synthetic marker, not ordinary refreshes.
    anomalies = set()
    if idle and "switchRequest" in raw and (
            "idleStart" not in raw or raw["switchRequest"] - raw["idleStart"] < 2 * frequency):
        anomalies.add("missing idle interval")
    if not idle and any(k in raw for k in ("idleStart", "idleSample", "idleWorkingSet", "idleProcessor")):
        anomalies.add("unexpected idle interval")
    previous = start
    events = raw["events"]
    if manual:
        try:
            events = manual_events(events)
        except ValueError as error:
            anomalies.add(str(error))
            events = []
    prior = None
    for line in events:
        previous_kind = prior
        prefix, kind, a, b = line.split()
        prior = kind
        a, b = int(a), int(b)
        if prefix != "TEXZI_PERF1" or (not manual and b < previous):
            raise ValueError("invalid native event")
        if b < previous:
            anomalies.add("out of order event")
        previous = b
        if kind in ("change", "ime") and a == b:
            if pending:
                raise ValueError("uncancelled earlier input")
            pending = (kind, a)
        elif kind == "superseded":
            if not pending or pending[1] != a:
                raise ValueError("invalid superseded input")
            pending = None
            anomalies.add("superseded marker")
        elif kind == "body":
            if a != 0 or samples["body"] or b >= raw.get("switchRequest", 0):
                anomalies.add("duplicate or misplaced body")
            else:
                interval("body", start, b)
        elif kind == "bound":
            if previous_kind != "change_large" or b != large_end:
                anomalies.add("binding must immediately follow large commit")
            bindings.append((a, b))
        elif kind in ("unbound", "foreign", "overflow", "interrupted", "unmatched"):
            anomalies.add(kind)
        elif kind in ("wheel", "notch", "motion", "scroll", "scroll_more"):
            motion.append((kind, a, b))
        elif kind in ("change_source", "change_heading", "change_large", "ime_source", "ime_heading", "ime_large"):
            stage = "plain" if kind.endswith("_large") else "source"
            if pending != (kind.split("_")[0], a):
                raise ValueError("missing or superseded input")
            pending = None
            if kind.startswith("ime_"):
                anomalies.add("unexpected IME marker in UIA trial")
            elif stage == "source" and raw.get("sourceAnchor") != ("start" if kind == "change_source" else "heading"):
                anomalies.add("displayed and saved source anchors differ")
            elif stage in raw and raw[stage] <= a <= b <= raw.get(stage + "Saved", -1):
                interval("change_source" if stage == "source" else kind, a, b)
                if stage == "plain":
                    large_end = b
                if stage == "source" and not idle:
                    interval("editable", start, b)
            else:
                anomalies.add("out-of-stage " + kind)
        else:
            raise ValueError("unrecognized or unarmed trace event")
    if manual:
        if raw.get("wheelFixture") != large_hash(edited=True):
            anomalies.add("unverified edited wheel fixture")
        begin, end = raw.get("wheelStart", 0), raw.get("wheelEnd", 0)
        if (idle or not raw.get("plainSaved") or not raw["plainSaved"] < begin < end
                or end - begin < 10 * frequency
                or raw.get("wheelVerified") is not True or bindings != [(0, large_end)]):
            anomalies.add("unverified wheel target or stage")
        try:
            gaps = scroll_intervals(motion, frequency, begin, end)
        except ValueError as error:
            anomalies.add(str(error))
        else:
            if not anomalies:
                samples["scroll"].extend(gaps)
    elif motion or bindings or any(k in raw for k in ("wheelStart", "wheelEnd", "wheelVerified", "wheelFixture")):
        if any(a for _, a, _ in motion):
            anomalies.add("invalid wheel/scroll timestamp")
        else:
            anomalies.add("unexpected wheel in UIA trial")
    if raw["result"] == "passed":
        required = ("window", "readable", "body", "change_source", "change_large")
        invalid = [k for k in required if len(samples[k]) != 1]
        if invalid:
            anomalies.add("missing or duplicate: " + ",".join(invalid))
        if pending:
            anomalies.add("unpaired marker")
        if anomalies:
            base.update(result="failed", reason="; ".join(sorted(anomalies)))
    memory = {"peak": "peakWorkingSet", "startup_peak": "startupPeak", "idle": "idleWorkingSet"}
    for metric, field in memory.items():
        value = raw.get(field)
        if type(value) is not int or value <= 0:
            continue
        if metric == "startup_peak" and "startupSample" not in raw:
            continue
        if metric == "idle" and (not idle or "idleStart" not in raw or
                                 raw.get("idleSample", 0) - raw["idleStart"] < 2 * frequency):
            continue
        samples[metric].append(value)
    # Processor time of all threads in 100 ns units, as a share of one processor.
    busy = raw.get("idleProcessor")
    if samples["idle"] and type(busy) is int and busy >= 0:
        samples["idle_cpu"].append(busy * frequency / (raw["idleSample"] - raw["idleStart"]) / 100_000)
    units = dict.fromkeys(memory, "bytes") | {"idle_cpu": "percent"}
    for metric, mode, fixture in (
        ("window", "shell", "markdown"), ("readable", raw["mode"], "markdown"),
        ("provider", raw["mode"], "markdown"), ("editable", "source", "markdown"), ("body", raw["mode"], "markdown"),
        ("change_source", "source", "markdown"), ("change_large", "plain", "large"),
        ("ime_source", "source", "markdown"), ("ime_large", "plain", "large"),
        ("scroll", "plain", "wheelFixture") if manual else ("scroll", "unknown", None), ("peak", "session", None),
        ("startup_peak", "rich", "markdown"), ("idle", "rich", "markdown"),
        ("idle_cpu", "rich", "markdown"),
    ):
        for index, value in enumerate(samples[metric] or [None]):
            yield dict(base, metric=metric, mode=mode,
                       scenario="manual-wheel" if manual else "restore-idle-and-edit" if idle else "restore-and-edit",
                       fixture=fixture, fixture_sha256=raw.get(fixture) if fixture else None,
                       sample=index, value=value, unit=units.get(metric, "ms"),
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
    parser.add_argument("--commit")
    parser.add_argument("--run")
    parser.add_argument("--attempt")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--trace", type=Path, action="append")
    args = parser.parse_args()
    package = candidate(args.archive, args.exe, args.sha256, args.commit, args.run, args.attempt)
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
    if (args.out / "summary.json").exists():
        raise FileExistsError("use a fresh report directory")
    with (args.out / "samples.csv").open("x", newline="", encoding="utf-8") as f:
        writer = csv.DictWriter(f, fieldnames=records[0])
        writer.writeheader()
        writer.writerows(records)
    with (args.out / "summary.json").open("x", encoding="utf-8") as f:
        json.dump(dict(candidate=package, groups=list(summarize(records))), f, indent=2)
    if any(r["result"] != "passed" for r in records):
        raise SystemExit("Incomplete trials retained in report")


if __name__ == "__main__":
    main()
