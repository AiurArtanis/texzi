"""Verify raw files from compare.py without running either probe.

Example (Python 3.11+): python -B summarize.py --archives runs --probes validation
    --output summary validation/workload-regular-01 validation/workload-reversed-01
"""
import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path, PureWindowsPath
import re
import sys


TEST = "rich_projection::projection_work::measure_projection_work"
FLAGS = ["--ignored", "--exact", TEST, "--nocapture", "--test-threads=1"]
EVENTS = ["insert", "replace", "delete", "asterisk"]
PHASES = ["seek", "dispatch", "oracle", "undo", "redo"]
OPEN = re.compile(rb"PROFILE_OPEN shape=(\w+) bytes=(\d+) blocks=(\d+) open_us=(\d+)")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def frozen(probes, archives, folder):
    directory = probes / folder
    identity = directory / "identity.json"
    rec = json.loads(identity.read_bytes())
    require(rec["exit"] == 0 and rec["fresh"] is False, identity)
    exe = directory / rec["file"]
    require(exe.parent == directory and exe.stat().st_size == rec["size"], exe)
    require(sha(exe) == rec["sha256"], exe)
    build = directory / "build.stdout"
    messages = [json.loads(line) for line in build.read_bytes().splitlines()]
    binaries = [m for m in messages if m.get("executable") and
                m["target"]["name"] == "texzi-app" and m["profile"]["test"]]
    require(len(binaries) == 1 and binaries[0]["fresh"] is False and
            PureWindowsPath(binaries[0]["executable"]).name == exe.name and
            messages[-1].get("reason") == "build-finished" and messages[-1].get("success") is True, build)
    archive = archives / folder
    overlay = json.loads((archive / "overlay.json").read_bytes())
    require(all(rec[key] == value for key, value in overlay.items()), identity)
    source = archive / "source"
    adapter = source / "crates/texzi-app/src/rich_projection"
    paths = {
        "rich_projection.rs": adapter.with_suffix(".rs"),
        "lib.rs": source / "crates/texzi-markdown/src/lib.rs",
        "shared.rs": source / "crates/texzi-markdown/src/mapping/shared.rs",
    }
    for name, digest in overlay["after"].items():
        path = paths.get(name, adapter / name)
        require(sha(path) == digest, path)
    for path, key in [(archive / "input.tar", "archive"), (source / "Cargo.lock", "lock"),
                      (adapter / "projection_work.rs", "fixture")]:
        require(sha(path) == rec[key], path)
    pinned = {k: rec[k] for k in ("commit", "tree", "sha256", "size", "file", "lock",
                                  "archive", "fixture", "driver", "fresh", "exit")}
    pinned.update(identity_sha256=sha(identity), build_stdout_sha256=sha(build),
                  overlay_sha256=sha(archive / "overlay.json"))
    return pinned, (rec["fixture"], rec["driver"], rec["rustflags"], tuple(rec["args"][1:]))


def verify_run(batch, row, pin, logfile):
    size, shape, repeat, arm = (row[k] for k in ("size", "shape", "repeat", "arm"))
    require(shape in {"mixed", "prose", "long", "structured", "containers", "fence"} and arm in (0, 1), logfile)
    require(row["exit"] == 0 and (row["commit"], row["sha256"]) ==
            (pin["commit"], pin["sha256"]), logfile)
    require(row["cmd"][1:] == FLAGS and PureWindowsPath(row["cmd"][0]).name == pin["file"], logfile)
    name = f"{size}-{shape}-{repeat}-{arm}"
    stdout, stderr = (batch / f"{name}.{ext}" for ext in ("stdout", "stderr"))
    out = stdout.read_text(encoding="utf-8")
    require(f"test {TEST} ... ok" in out and "test result: ok. 1 passed; 0 failed;" in out, stdout)
    lines = stderr.read_bytes().splitlines()
    opens = [OPEN.fullmatch(line) for line in lines if line.startswith(b"PROFILE_OPEN ")]
    require(len(opens) == 1 and opens[0] is not None, stderr)
    tag, count, blocks, opened = opens[0].groups()
    require((tag.decode(), int(count), int(opened)) == (shape, size, row["open_us"]), stderr)
    events = [json.loads(line.removeprefix(b"PROFILE_EVENT ")) for line in lines
              if line.startswith(b"PROFILE_EVENT ")]
    require(events == row["events"] and [e["event"] for e in events] == EVENTS, stderr)
    previous_size = size
    previous_digest = None
    for e in events:
        require((e["shape"], e["bytes"], e["blocks"]) == (shape, size, int(blocks)), stderr)
        require(0 <= e["from"] <= e["to"] <= previous_size and e["old_bytes"] == previous_size
                and e["new_bytes"] == previous_size - (e["to"] - e["from"]) + e["inserted"], stderr)
        if "input_sha256" in e:
            require(previous_digest is None or previous_digest == e["input_sha256"], stderr)
            require(all(re.fullmatch(r"[0-9a-f]{64}", e[k]) for k in ("input_sha256", "output_sha256")), stderr)
            previous_digest = e["output_sha256"]
        previous_size = e["new_bytes"]
    return {"log": name, "stdout_sha256": sha(stdout), "stderr_sha256": sha(stderr)}


def schedule(row):
    return [{k: v for k, v in event.items() if k not in {"dispatch_us", "undo_us", "work", "list_lookups", "history_charge"}}
            for event in row["events"]]


def summarize_arm(rows):
    events = {}
    for i, event in enumerate(EVENTS):
        samples = [r["events"][i] for r in rows]
        work = Counter()
        for sample in samples:
            work.update(sample["work"])
        data = {"dispatch_us": [e["dispatch_us"] for e in samples], "undo_us": [e["undo_us"] for e in samples],
                "work_sum": dict(work)}
        if "history_charge" in samples[0]:
            data["history_charge"] = [e["history_charge"] for e in samples]
        if "list_lookups" in samples[0]:
            data["list_lookups_sum"] = {phase: [sum(e["list_lookups"][phase][j] for e in samples)
                                                for j in (0, 1)] for phase in PHASES}
        events[event] = data
    return {"open_us": [r["open_us"] for r in rows], "elapsed_s": [r["elapsed"] for r in rows],
            "peak_working_set_bytes": [r["peak_working_set"] for r in rows], "events": events}


def summarize(batches, probes, archives):
    pins, protocols, manifests, groups, runs = {}, {}, {}, [], []
    arms = {0: set(), 1: set()}
    for batch in batches:
        log = batch / "observations.jsonl"
        rows = [json.loads(line) for line in log.read_bytes().splitlines()]
        require(rows and len(rows) % 2 == 0 and batch.name not in manifests, log)
        logs = []
        grouped = defaultdict(list)
        seen = set()
        for row in rows:
            folder = PureWindowsPath(row["cmd"][0]).parent.name
            if folder not in pins:
                pins[folder], protocols[folder] = frozen(probes, archives, folder)
            logs.append(verify_run(batch, row, pins[folder], log))
            row["probe"] = folder
            arms[row["arm"]].add((row["commit"], pins[folder]["tree"]))
            runs.append((batch.name, row["start"], row["start"] + row["elapsed"]))
        expected_logs = {entry["log"] for entry in logs}
        require(len(expected_logs) == len(rows) and
                all({p.stem for p in batch.glob(f"*.{ext}")} == expected_logs for ext in ("stdout", "stderr")),
                f"{batch}: raw file count or name differs from the ledger")
        for first, second in zip(rows[::2], rows[1::2]):
            key = (first["shape"], first["size"], first["repeat"])
            require(key == tuple(second[k] for k in ("shape", "size", "repeat")) and key not in seen, log)
            seen.add(key)
            require(first["arm"] == key[2] % 2 and second["arm"] == 1 - first["arm"]
                    and first["start"] + first["elapsed"] <= second["start"], log)
            require(protocols[first["probe"]] == protocols[second["probe"]]
                    and schedule(first) == schedule(second), log)
            pair = sorted((first, second), key=lambda row: row["arm"])
            grouped[key[:2] + (first["arm"], pair[0]["probe"], pair[1]["probe"])].append(pair)
        for (shape, size, first_arm, baseline, candidate), pairs in grouped.items():
            old, new = zip(*pairs)
            groups.append({"batch": batch.name, "shape": shape, "bytes": size,
                           "blocks": old[0]["events"][0]["blocks"], "repeats": [r["repeat"] for r in old],
                           "order": "AB" if first_arm == 0 else "BA", "probes": [baseline, candidate],
                           "baseline": summarize_arm(old), "candidate": summarize_arm(new)})
        manifests[batch.name] = {"observations_sha256": sha(log), "processes": len(rows), "raw": logs}
    require(len(arms[0]) == len(arms[1]) == 1 and arms[0] != arms[1], "inconsistent arm revisions")
    overlaps = Counter()
    for batch, begin, end in runs:
        if any(other != batch and start < end and begin < stop for other, start, stop in runs):
            overlaps[batch] += 1
    for name, manifest in manifests.items():
        manifest["processes_overlapping_another_batch"] = overlaps[name]
    return {"batches": manifests, "probes": pins, "groups": groups, "pairs": len(runs) // 2,
            "processes": len(runs), "events": len(runs) * len(EVENTS)}


def pretty_range(values):
    ends = min(values), max(values)
    return f"{ends[0]:,.2f}" if ends[0] == ends[1] else f"{ends[0]:,.2f}–{ends[1]:,.2f}"


def markdown(result):
    lines = ["# Projection cost comparison", "",
             f"{len(result['batches'])} batches, {result['pairs']} pairs, {result['processes']} successful "
             f"single-test processes and {result['events']} verified edit events.", "",
             "Each pair used the same compiled fixture source, overlay driver digest, Cargo arguments and Rust flags. "
             "The verifier rehashed the frozen executables, source archives, lockfiles, instrumented files and raw "
             "test output. The pinned generator, shape and byte budget identify the input. The probe emits "
             "event coordinates and source lengths. Where present it also compares the source digests. "
             "The probe checks Store bytes, revision, selection, full reparse, Undo and Redo.", "",
             "| Probe | Commit | Tree | PE SHA-256 |",
             "|---|---|---|---|"]
    for name, pin in result["probes"].items():
        lines.append(f"| {name} | {pin['commit'][:12]} | {pin['tree'][:12]} | {pin['sha256']} |")
    lines.extend(["", "A denotes baseline and B candidate. Each cell gives A / B in that order. "
                  "Counts are four-edit totals per process, averaged within the indicated order. Times give the observed range of "
                  "the replacement dispatch in milliseconds for that batch and order.", "",
                  "| Batch | Shape | Bytes | Blocks | Order | Pairs | Full calls A / B | "
                  "Local calls A / B | Replace ms A / B |",
                  "|---|---|---:|---:|---|---:|---|---|---|"])
    for group in result["groups"]:
        sides = [group[key]["events"] for key in ("baseline", "candidate")]
        n = len(group["repeats"])
        counts = [" / ".join(f"{sum(e['work_sum'][key] for e in side.values()) / n:g}"
                             for side in sides) for key in ("full_calls", "local_calls")]
        times = " / ".join(pretty_range([v / 1000 for v in side["replace"]["dispatch_us"]]) for side in sides)
        lines.append(f"| {group['batch']} | {group['shape']} | {group['bytes']:,} | {group['blocks']:,} "
                     f"| {group['order']} | {n} | {counts[0]} | {counts[1]} | {times} |")
    lines.extend(["", "## Replacement work at the largest measured size of each shape", "",
                  "Full and local input bytes and output mapping units are per-replacement means in the group. "
                  "The assembled column counts the candidate's separately assembled source string. "
                  "The last column counts whole-source list lookups during dispatch when instrumented.", "",
                  "| Batch / shape / order | Bytes | Full bytes A / B | Local bytes A / B | Map units A / B | "
                  "Assembled B | List calls A / B |", "|---|---:|---|---|---|---:|---|"])
    largest = {}
    for group in result["groups"]:
        shape = group["shape"]
        largest[shape] = max(group["bytes"], largest.get(shape, 0))
    for group in result["groups"]:
        if group["bytes"] != largest[group["shape"]]:
            continue
        n = len(group["repeats"])
        sides = [group[k]["events"]["replace"] for k in ("baseline", "candidate")]
        cells = [" / ".join(f"{e['work_sum'][key] / n:,.0f}" for e in sides)
                 for key in ("full_bytes", "local_bytes", "map_units_built")]
        assembled = sides[1]["work_sum"]["assembled_source_bytes"] / n
        lookups = " / ".join(f"{e['list_lookups_sum']['dispatch'][0] / n:g}" for e in sides
                             if "list_lookups_sum" in e) or "unmeasured"
        lines.append(f"| {group['batch']} / {group['shape']} / {group['order']} | {group['bytes']:,} "
                     f"| {' | '.join(cells)} | {assembled:,.0f} | {lookups} |")
    overlapping = sum(b["processes_overlapping_another_batch"] for b in result["batches"].values())
    lines.extend(["", "## Reading the measurements", "",
                  "- Opening times cover the rich-mode switch. Dispatch starts after the source selection and "
                  "transaction are prepared. Undo is timed separately. Full-reparse checks and Redo also contribute "
                  "to whole-process elapsed time and peak working set. These are instrumented component runs.",
                  "- Full and local bytes count projection inputs. Repeated parsing inside those calls and "
                  "other allocations have separate costs. Shifted units count mappings covered, eager offsets "
                  "count entries visited by the old loop, and materialized offsets count translated entries. "
                  "Source clone and assembly counters cover their named sites.",
                  "- The machine report retains individual times by run order and sums work per event for each "
                  "group. When present, list lookups report [calls, source bytes] separately for selection, "
                  "dispatch, the correctness oracle, Undo and Redo.",
                  f"- Recorded process intervals overlap a different supplied batch for {overlapping} of "
                  f"{result['processes']} processes. Other host work was unobserved. "
                  "The samples do not establish screen latency, production memory use or a percentile guarantee."])
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probes", type=Path, required=True, help="parent of the frozen probe directories")
    parser.add_argument("--archives", type=Path, required=True, help="parent of the matching overlay directories")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("batches", nargs="+", type=Path, help="comparison directories containing observations.jsonl")
    args = parser.parse_args()
    result = summarize(args.batches, args.probes, args.archives)
    args.output.mkdir(parents=True, exist_ok=True)
    (args.output / "summary.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8", newline="\n")
    (args.output / "report.md").write_text(markdown(result), encoding="utf-8", newline="\n")
    print(f"Verified {result['pairs']} pairs, {result['processes']} processes, {result['events']} events.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError) as exc:
        sys.exit(f"Verification failed: {exc}")
