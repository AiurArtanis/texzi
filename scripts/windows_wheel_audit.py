"""Offline diagnostics only. Never import these runs into performance percentiles."""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import struct

from windows_performance import manual_events, scroll_intervals


REASONS = {
    "wheel": {"accepted"}, "notch": {"accepted"}, "motion": {"pending"},
    "scroll": {"exact", "pixel"}, "scroll_more": {"exact", "pixel"},
    "interrupted": {"pending"},
    "unmatched": {"scale", "binding", "frame", "request", "expired", "invalid",
                  "reverse", "no_candidate", "ambiguous"},
    "foreign": {"input", "interrupt", "forward", "direction", "clock", "target",
                "non_wheel", "expired", "invalid", "non_forward", "queue_full"},
}


def records(path):
    with path.open("rb") as stream:
        data = stream.read(2**21 + 1)
    if len(data) > 2**21 or not data.endswith(b"\n") or b"\r" in data:
        raise ValueError("invalid size or LF framing")
    return data[:-1].decode("ascii").split("\n")


def display(lines):
    match = re.fullmatch(r"TEXZI_DISPLAY1 stable ([1-9]\d{0,9}) ([1-9]\d{0,9}) "
                         r"([1-9]\d{0,9}) ([0-9]{1,10}(?:\.[0-9]{1,12})?) ([1-9]\d{0,9})",
                         lines[0]) if len(lines) == 1 else None
    if not match:
        raise ValueError("missing, unstable or invalid display")
    w, h, dpi, scale, hz = match.groups()
    if (not 1 < int(hz) < 2**32 or max(map(int, (w, h, dpi))) >= 2**32
            or struct.pack("f", float(scale)) != struct.pack("f", int(dpi) / 96)):
        raise ValueError("invalid refresh rate or DPI scale")
    return dict(width=int(w), height=int(h), dpi=int(dpi), scale=float(scale),
                displayRefreshHz=int(hz))


def audit(root, frequency, start, end):
    lines = records(root / "events.txt")
    events = []
    for line in manual_events(lines):
        _, kind, a, b = line.split()
        events.append((kind, int(a), int(b)))
    # The native verdict log is armed only at the large-document binding.
    if (len(events) < 6 or [k for k, _, _ in events[:6]] not in (
            ["body", "change", anchor, "change", "change_large", "bound"]
            for anchor in ("change_source", "change_heading"))):
        raise ValueError("unexpected manual trial prefix")
    body, source, small, plain, large, bound = events[:6]
    if not (frequency > 0 and end - start >= 10 * frequency
            and body[1] == bound[1] == 0
            and 0 < body[2] < source[1] == source[2] == small[1] <= small[2]
            < plain[1] == plain[2] == large[1] <= large[2] == bound[2] < start):
        raise ValueError("invalid trial timing or binding")

    side = records(root / "wheel-verdicts.txt")
    decisions = events[6:]
    trailer = lines[-1].replace("TEXZI_PERF2", "TEXZI_WHEEL1")
    if len(side) != len(decisions) + 1 or side[-1] != f"{trailer} {len(decisions)}":
        raise ValueError("verdict count or stream identity mismatch")
    rejected = []
    bursts = 0
    for seq, (kind, a, b) in enumerate(decisions, 7):
        prefix = f"TEXZI_WHEEL1 {seq} {kind} "
        reason = side[seq - 7].removeprefix(prefix)
        if not side[seq - 7].startswith(prefix) or reason not in REASONS.get(kind, ()):
            raise ValueError(f"missing or mismatched verdict at {seq}")
        bursts += kind == "wheel"
        if kind in ("foreign", "unmatched", "interrupted"):
            rejected.append(dict(seq=seq, burst=bursts or None, qpc=b, kind=kind, reason=reason))

    report = dict(diagnosticOnly=True, qpcFrequency=frequency, wheelStart=start, wheelEnd=end,
                  counts=Counter(k for k, _, _ in decisions), rejected=rejected, errors=[])
    try:
        diag = records(root / "diagnostics.txt")
        if len(diag) != 1 or not re.fullmatch(r"TEXZI_DIAG1 wheel [01] [01] [01]", diag[0]):
            raise ValueError
        report["wheelStages"] = dict(zip(("received", "handled", "moved"),
                                         map(int, diag[0].split()[2:])))
        if not all(report["wheelStages"].values()):
            report["errors"].append("missing wheel stages")
    except (OSError, ValueError):
        report["errors"].append("missing or invalid diagnostics")
    try:
        report["display"] = display(records(root / "display.txt"))
    except (OSError, ValueError):
        report["errors"].append("missing, unstable or invalid display")
    try:
        scroll_intervals(decisions, frequency, start, end)
    except ValueError as error:
        report["errors"].append(str(error))
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    for name in ("qpc-frequency", "wheel-start", "wheel-end"):
        parser.add_argument("--" + name, required=True, type=int)
    args = parser.parse_args()
    try:
        result = audit(args.root, args.qpc_frequency, args.wheel_start, args.wheel_end)
    except (OSError, UnicodeError):
        result = dict(diagnosticOnly=True, errors=["missing or unreadable diagnostic stream"])
    except ValueError as error:
        result = dict(diagnosticOnly=True, errors=[str(error)])
    print(json.dumps(result))
    raise SystemExit(1 if result["errors"] or result.get("rejected") else 0)
