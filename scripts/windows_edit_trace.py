"""Check one opt-in synthetic edit stream. Caller verifies package and saved bytes."""
import argparse
from hashlib import sha256
import json
from math import ceil
from pathlib import Path

from windows_performance_fixtures import corpus

ANCHORS = (34, 589997, 1179997, 34, 589997, 1179997, 63, 590004, 1179997)
STEPS = (0, 1, 0, 1, 2, 3, 4, 3, 2, 1, 0)


def check(condition, reason):
    if not condition:
        raise ValueError(reason)


def numbers(fields):
    check(all(x.isascii() and x.isdecimal() and len(x) <= 19 and str(int(x)) == x
              for x in fields), "invalid integer")
    return tuple(map(int, fields))


def checksum(data):
    result = 2166136261
    for byte in data:
        result = ((result ^ byte) * 16777619) & 0xffffffff
    return result


def stats(values):
    values = sorted(values)
    return dict(n=len(values), maximum=values[-1],
                percentiles={str(p): values[ceil(len(values) * p / 100) - 1]
                             for p in (50, 95, 99)},
                over={str(limit): sum(v > limit for v in values)
                      for limit in (16.7, 33.3, 50, 100)})


FLOW = ("session", "published", "marksCalls", "marksFirst", "marksLast",
        "batch", "submit", "apply", "applied", "attempts", "firstAttempt",
        "request", "ready", "draw", "drawn", "present")
COST = ("sync_tree", "prepare", "measure", "baseline", "layout", "record", "paint")


def flow_row(lines, seq, revision, commit, end):
    points, costs = (line.split(" ") for line in lines)
    for fields, tag, size in ((points, "TEXZI_FLOW1", len(FLOW)), (costs, "TEXZI_COST1", 21)):
        check(fields[:3] == [tag, str(seq), str(revision)] and len(fields) == size + 3,
              "wrong stage identity or length")
    values = dict(zip(FLOW, numbers(points[3:])))
    raw_cost = numbers(costs[3:])
    check(all(calls or not (work or ns) for calls, work, ns in zip(
        raw_cost[::3], raw_cost[1::3], raw_cost[2::3])), "cost without call")
    check(values["batch"] and values["submit"] and values["apply"],
          "partial batch")
    check(values["request"] and values["attempts"], "unbound frame")
    check(bool(values["marksCalls"]) == bool(values["marksFirst"]), "marks scope")
    check(not values["marksLast"] or values["marksCalls"], "orphan marks end")
    check(bool(values["attempts"]) == bool(values["firstAttempt"]), "attempt count")
    check(values["attempts"] != 1 or values["firstAttempt"] == values["request"], "attempt identity")
    check(len({bool(values[k]) for k in ("request", "ready", "draw", "drawn", "present")}) == 1,
          "partial draw")

    # These chains can overlap. Painting may re-enter apply, and a different
    # batch can already be queued. Never sum these intervals as exclusive work.
    for chain in (("session", "published"), ("marksFirst", "marksLast"),
                  ("submit", "apply", "applied"), ("submit", "apply", "draw"),
                  ("firstAttempt", "request", "ready", "draw", "drawn", "present")):
        times = [commit, *(values[k] for k in chain if values[k]), end]
        check(times == sorted(times), "stage order")
    qpc = {k: v or None for k, v in values.items() if k not in ("marksCalls", "batch", "attempts")}
    qpc.update(commit=commit, presented=end)
    return dict(seq=seq, revision=revision, batch=values["batch"] or None,
                attempts=values["attempts"], marksCalls=values["marksCalls"], qpc=qpc,
                inclusive={name: dict(calls=c, work=w, nanoseconds=n)
                           for name, c, w, n in zip(COST, raw_cost[::3], raw_cost[1::3], raw_cost[2::3])})


def verify(raw, case, *, flow=False):
    shape, position, mode, runs = case.split("-")
    check(mode in ("source", "rich") and runs in ("10", "200"), "unknown case")
    code = ("short", "single", "table").index(shape) * 3 + ("first", "mid", "last").index(position)
    count, anchor = int(runs), ANCHORS[code]
    check(0 < len(raw) <= 65536 and raw.endswith(b"\n") and b"\r" not in raw, "bad framing")
    lines = raw.decode("ascii").split("\n")[:-1]
    check(not flow or (mode == "rich" and count == 10), "not a rich diagnostic")
    stride = 3 if flow else 1
    check(len(lines) == count * stride + 2, "incomplete or extra records")
    header = lines[0].split(" ")
    check(header[:3] == ["TEXZI_PERF3", "0", "run"], "missing header")
    hz, *identity = numbers(header[3:])
    check(hz > 0 and identity == [code, count, anchor, int(mode == "rich")], "wrong run")
    digest = checksum(("\n".join(lines[:-1]) + "\n").encode())
    check(lines[-1] == f"TEXZI_PERF3 end {count * stride + 1} {digest}", "bad trailer")
    previous_end = 0
    last_rev = None
    samples = []
    for seq, line in enumerate(lines[stride:-1:stride], 1):
        fields = line.split(" ")
        check(fields[:3] == ["TEXZI_PERF3", str(seq), "edit"], "sequence")
        start, commit, end, before, after, low, high, caret, size = numbers(fields[3:])
        step = (seq - 1) % 10
        src, dst = STEPS[step:step + 2]
        check(previous_end < start <= commit <= end, "timestamp")
        check((last_rev is None or before == last_rev) and after == before + 1, "revision")
        check((low, high, caret, size) == (anchor + min(src, dst), anchor + src,
                                         anchor + dst, 1180000 + dst), "anchor or byte count")
        previous_end, last_rev = end, after
        if flow:
            samples.append(flow_row(lines[stride * seq - 2:stride * seq], seq, after, commit, end))
            continue
        samples.append(dict(seq=seq, action="delete" if dst < src else "single" if step == 0 else "series",
                            commitMs=(commit - start) * 1000 / hz,
                            presentMs=(end - start) * 1000 / hz))
    fixture = next(blob for name, blob in corpus() if name == shape + ".md")
    if flow:
        return dict(case=case, fixtureSha256=sha256(fixture).hexdigest(), diagnostic=True,
                    eligibleForLatency=False, frequency=hz, events=samples)
    return dict(case=case, fixtureSha256=sha256(fixture).hexdigest(), samples=samples,
                byAction={action: {key: stats([s[key] for s in samples if s["action"] == action])
                                   for key in ("commitMs", "presentMs")}
                          for action in ("single", "series", "delete")})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case")
    parser.add_argument("events", type=Path)
    parser.add_argument("--flow", action="store_true", help="rich COST1 + FLOW1 diagnostic only")
    args = parser.parse_args()
    with args.events.open("rb") as stream:
        print(json.dumps(verify(stream.read(65537), args.case, flow=args.flow), indent=2))
