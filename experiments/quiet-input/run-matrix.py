"""Replay the common syntax/action corpus on a fixed mounted texzi-app test executable."""

import argparse
import hashlib
import itertools
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from datetime import datetime, timezone


HERE = Path(__file__).resolve().parent
TEST = "quiet_input_tests::syntax_matrix::replay"
SEQUENCE = "quiet_input_tests::syntax_matrix::sequence"


def build_harness():
    command = ["cargo", "test", "--release", "--locked", "-j1", "-p", "texzi-app",
               "--bin", "texzi-app", "--no-run", "--message-format=json-render-diagnostics"]
    completed = subprocess.run(command, cwd=HERE.parent.parent, stdout=subprocess.PIPE, check=True)
    binaries = set()
    for line in completed.stdout.splitlines():
        item = json.loads(line)
        if (item.get("reason") == "compiler-artifact"
                and item["target"]["name"] == "texzi-app"
                and item["profile"]["test"] and item.get("executable")):
            binaries.add(Path(item["executable"]))
    if len(binaries) != 1:
        raise RuntimeError(f"expected one mounted application test executable, found {binaries}")
    return binaries.pop()


def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def classify(code, states, log, branch, eol, bom):
    if code == 0 and states:
        return "edit-history-reopen" if branch in ("enter", "shift-enter") else "exact"
    if not states:
        if "exact source caret" in log or "exact selection end" in log:
            return "source-position-unmapped"
        if "暂不能保真映射，已保留原选区" in log:
            return "initial-selection-refused"
        return "setup-unresolved"
    if "KeystrokeError(" in log:
        return "fixture-keystroke-error"
    if "mounted key" in log:
        return "binding-unavailable"
    initial = states.get("open", {})
    final = states.get("save-final", {})
    steps = [value for stage, value in states.items() if stage.startswith("step-") and not stage.endswith("-save")]
    # An unchanged save alone cannot distinguish a deliberate rejection from undelivered input.
    document_identity = ("raw", "model", "revision", "undos", "redos", "dirty")
    sep = "\n" if eol == "LF" else "\r\n"
    original = ("\ufeff" if bom else "") + initial.get("raw", "").replace("\n", sep)
    if steps and all(all(step.get(k) == initial.get(k) for k in document_identity) for step in steps):
        if final.get("disk") == original and final.get("reopened") == initial.get("model"):
            rejected = [(before, after) for before, after in zip([initial, *steps], steps) if after.get("status")]
            if rejected and all(before.get("selection") == after.get("selection") for before, after in rejected):
                return "owner-refused-unchanged"
            return "no-edit-observed"
    return "mismatch"


def replay(exe, source, folder, case, level, eol, branch):
    folder.mkdir()
    env = dict(os.environ, TEXZI_PARITY_MATRIX=str(source), TEXZI_PARITY_ID=case["id"],
               TEXZI_PARITY_LEVEL=str(level), TEXZI_PARITY_ACTION=branch, TEXZI_PARITY_EOL=eol)
    test = TEST
    if branch == "sequence":
        test = SEQUENCE
        env["TEXZI_PARITY_INPUT"] = env.pop("TEXZI_PARITY_MATRIX")
    env["TEMP"] = env["TMP"] = str(folder)
    command = [str(exe), "--exact", test, "--ignored", "--nocapture", "--test-threads=1"]
    try:
        run = subprocess.run(command, env=env, capture_output=True, timeout=30)
        stdout, stderr, code = run.stdout, run.stderr, run.returncode
    except subprocess.TimeoutExpired as exc:
        stdout, stderr, code = exc.stdout or b"", exc.stderr or b"", None
    (folder / "stderr.log").write_bytes(stderr)
    (folder / "stdout.log").write_bytes(stdout)
    log = stderr.decode("utf-8", errors="replace")
    states = {}
    checkpoints = {}
    for line in log.splitlines():
        if not line.startswith("QUIET_PARITY "):
            continue
        event = json.loads(line.removeprefix("QUIET_PARITY "))
        stage, state = event["stage"], event["state"]
        states[stage] = state
        if "disk" in state:
            content = state["disk"].encode("utf-8")
            checkpoints[stage] = {"bytes": len(content), "sha256": hashlib.sha256(content).hexdigest()}
    outcome = ("timeout" if code is None else
               classify(code, states, log, branch, eol, case.get("bom", False)))
    if code == 0 and branch == "sequence" and "steps" not in case:
        required = {"open", "save-edit", "save-first-undo", "save-restored"}
        if not required.issubset(checkpoints) or checkpoints["open"] != checkpoints["save-restored"]:
            outcome = "incomplete-history"
    if outcome == "exact" and branch == "delete" and case.get("protectPairedTagOnDelete"):
        outcome = "protected-unchanged"
    return {"case": case["id"], "level": level, "eol": eol, "action": branch, "exit": code,
            "outcome": outcome, "stages": len(states), "policy": case.get("policy"),
            "receipt": folder.name, "checkpoints": checkpoints}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, help="use an existing Windows application test harness; otherwise build it with Cargo")
    parser.add_argument("--cases", type=Path, default=HERE / "parity-input.json", help="historical fixtures, priority sequences or a syntax/action matrix")
    parser.add_argument("--out", type=Path, required=True, help="new evidence directory")
    parser.add_argument("--id", action="append", help="repeat to select multiple syntax IDs")
    parser.add_argument("--branch", action="append", help="repeat to select multiple action branches")
    args = parser.parse_args()
    source, out = args.cases.resolve(strict=True), args.out.resolve()
    if out.exists():
        parser.error("output directory already exists")
    exe = args.exe.resolve(strict=True) if args.exe else build_harness()
    corpus_bytes = source.read_bytes()
    corpus = json.loads(corpus_bytes)
    listing = subprocess.check_output([str(exe), "--list"], encoding="utf-8")
    sequences = isinstance(corpus, list)
    test = SEQUENCE if sequences else TEST
    if test + ": test" not in listing.splitlines():
        parser.error("the supplied harness does not contain the mounted matrix test")
    cases = corpus if sequences else corpus["syntax"]
    ids = [case["id"] for case in cases]
    actions = ["sequence"] if sequences else [key for key in corpus["branches"] if key != "pointer-edit"]
    for subset, valid in ((args.id, ids), (args.branch, actions)):
        if subset and (unknown := set(subset) - set(valid)):
            parser.error("unknown or unsupported selection: " + ", ".join(sorted(unknown)))
    out.mkdir(parents=True, exist_ok=False)
    frozen = out / "cases.json"
    frozen.write_bytes(corpus_bytes)
    summary = {"binary": str(exe), "binarySha256": digest(exe), "cases": str(source),
               "casesSha256": digest(frozen), "started": datetime.now(timezone.utc).isoformat(),
               "test": test, "excludedActions": [] if sequences else ["pointer-edit"], "outcomes": {}}
    with (out / "rows.ndjson").open("w", encoding="utf-8") as records:
        for case in cases:
            if args.id and case["id"] not in args.id:
                continue
            variants = (["mixed"] if "originalDisk" in case else ["LF", "CRLF"]) if sequences else corpus["variants"]
            for level, eol, branch in itertools.product(case.get("expandCounts", [0]),
                                                        variants, args.branch or actions):
                if branch == "select-replace" and "⟦" not in case["seed"]:
                    continue
                name = f'{case["id"]}-{level}-{eol}-{branch}'
                if not re.fullmatch(r"[a-zA-Z0-9_.-]+", name):
                    parser.error(f"invalid fixture ID {name!r}")
                result = replay(exe, frozen, out / name, case, level, eol, branch)
                records.write(json.dumps(result, ensure_ascii=False) + "\n")
                records.flush()
                outcome = result["outcome"]
                summary["outcomes"][outcome] = summary["outcomes"].get(outcome, 0) + 1
    if not summary["outcomes"]:
        parser.error("no applicable fixture/action pairs were replayed")
    summary["finished"] = datetime.now(timezone.utc).isoformat()
    (out / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(json.dumps(summary, ensure_ascii=False))
    return int(bool(set(summary["outcomes"]) - {"exact", "edit-history-reopen", "protected-unchanged"}))


if __name__ == "__main__":
    sys.exit(main())
