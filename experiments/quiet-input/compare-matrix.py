"""Pair two run-matrix.py surveys by seed, expansion, EOL and action.

Read only the runner's saved observations. A missing observation is never
interpreted as an empty document, and equal exit codes need not mean equal bytes.
"""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read_run(root):
    summary = json.loads((root / "summary.json").read_bytes())
    seed = digest((root / "cases.json").read_bytes())
    if seed != summary["casesSha256"]:
        raise ValueError(f"corpus digest mismatch in {root}")
    rows = {}
    for line in (root / "rows.ndjson").read_bytes().splitlines():
        row = json.loads(line)
        key = (row["case"], row["level"], row["eol"], row["action"])
        if key in rows:
            raise ValueError(f"duplicate observation {key}")
        rows[key] = row
    if not rows or Counter(row["outcome"] for row in rows.values()) != summary["outcomes"]:
        raise ValueError(f"incomplete survey in {root}")
    return summary, rows


def observe(root, row):
    receipt = row["receipt"]
    if Path(receipt).name != receipt or receipt in ("", ".", ".."):
        raise ValueError("expected a single receipt directory")
    stages = {}
    checkpoints = {}
    for line in (root / receipt / "stderr.log").read_bytes().splitlines():
        if not line.startswith(b"QUIET_PARITY "):
            continue
        event = json.loads(line.removeprefix(b"QUIET_PARITY "))
        name, state = event["stage"], event["state"]
        if name in stages:
            raise ValueError(f"duplicate stage {receipt}/{name}")
        stages[name] = state
        if "disk" in state:
            disk = state["disk"].encode()
            checkpoints[name] = {"bytes": len(disk), "sha256": digest(disk)}
    if len(stages) != row["stages"] or checkpoints != row["checkpoints"]:
        raise ValueError(f"receipt or checkpoint mismatch in {receipt}")
    return stages


def describe(row, stages):
    result = {"outcome": row["outcome"], "exit": row["exit"], "receipt": row["receipt"]}
    result["disk"] = row["checkpoints"]
    result["stages"] = {}
    for name, state in stages.items():
        stage = {k: state[k] for k in ("path", "selection", "revision", "undos", "redos", "status")
                 if k in state}
        if "model" in state:
            model = state["model"]
            stage["blocks"] = [node["type"] for node in model.get("content", [])]
            stage["modelSha256"] = digest(json.dumps(model, sort_keys=True).encode())
            if "reopened" in state:
                stage["reopenedSameModel"] = state["reopened"] == model
        result["stages"][name] = stage
    return result


def compare(before, after, output):
    left, old = read_run(before)
    right, new = read_run(after)
    for field in ("casesSha256", "test", "excludedActions"):
        if left[field] != right[field]:
            raise ValueError(f"cannot pair runs with different {field}")
    if old.keys() != new.keys():
        raise ValueError("different case/level/eol/action sets")
    pairs = []
    for key, a in old.items():
        b = new[key]
        x, y = observe(before, a), observe(after, b)
        changed = [step for step in dict.fromkeys((*x, *y)) if x.get(step) != y.get(step)]
        pairs.append({
            **dict(zip(("case", "level", "eol", "action"), key)),
            "before": describe(a, x), "after": describe(b, y),
            "changedStages": changed,
            "changedExit": a["exit"] != b["exit"],
            "changedCheckpoints": a["checkpoints"] != b["checkpoints"],
        })
    summary = {
        "casesSha256": left["casesSha256"], "before": left["binarySha256"],
        "after": right["binarySha256"], "rows": len(pairs),
        "pairs": Counter(f"{a['outcome']} -> {new[k]['outcome']}" for k, a in old.items()),
        "changedOpen": sum("open" in p["changedStages"] for p in pairs),
        "changedState": sum(bool(p["changedStages"]) for p in pairs),
        "changedCheckpoints": sum(p["changedCheckpoints"] for p in pairs),
        "changedExit": sum(p["changedExit"] for p in pairs),
    }
    output.mkdir(parents=True)
    with (output / "pairs.ndjson").open("w", encoding="utf-8", newline="\n") as stream:
        for pair in pairs:
            stream.write(json.dumps(pair, ensure_ascii=False) + "\n")
    (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(summary))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--after", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True, help="a new comparison directory")
    args = parser.parse_args()
    compare(args.before, args.after, args.out)
