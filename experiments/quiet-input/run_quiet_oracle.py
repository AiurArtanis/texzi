"""Run the pinned Quiet core with the same synthetic fixtures as Texzi (Python 3.12+)."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import tomllib


REVISION = "5c2b7875bf888d6fa41d6b8306cd0bb0a640e296"
HERE = Path(__file__).resolve().parent


def locked_packages(data):
    return {
        (p["name"], p["version"], p.get("source"), p.get("checksum"))
        for p in tomllib.loads(data)["package"]
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("repository", type=Path, help="existing quiet-md Git checkout with pinned object")
    parser.add_argument("output", type=Path, help="new directory outside the product worktree")
    parser.add_argument("--cargo", default="cargo")
    parser.add_argument("--offline", action="store_true", help="use an already populated Cargo cache")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        archive = Path(tmp) / "core.tar"
        git = ["git", "-C", str(args.repository)]
        # Address subtrees directly. A root archive with pathspecs can fetch
        # unrelated blobs from a partial clone before applying the path filter.
        for directory in ("crates/core", "shared-mock/library", "shared-mock/library-zh"):
            subprocess.run(git + ["archive", "--format=tar", f"--output={archive}",
                                  f"{REVISION}:{directory}"], check=True)
            with tarfile.open(archive) as source:
                source.extractall(output / directory, filter="data")
        for name in ("Cargo.lock", "LICENSE", "README.md"):
            data = subprocess.check_output(git + ["cat-file", "blob", f"{REVISION}:{name}"])
            (output / name).write_bytes(data)
    lockfile = output / "Cargo.lock"
    upstream = locked_packages(lockfile.read_text(encoding="utf-8"))
    (output / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["crates/core"]\nresolver = "3"\n'
        '[workspace.lints.rust]\nunsafe_op_in_unsafe_fn = "warn"\n', encoding="utf-8"
    )
    shutil.copyfile(HERE / "quiet_oracle.rs", output / "crates/core/examples/quiet_oracle.rs")
    cargo = [args.cargo]
    # Cargo prunes the GUI workspace entries. Check every remaining identity before building.
    host = next(line.removeprefix("host: ") for line in subprocess.check_output(
        cargo + ["-vV"], text=True).splitlines() if line.startswith("host: "))
    subprocess.run(cargo + ["metadata", "--format-version", "1", "--filter-platform", host]
                   + (["--offline"] if args.offline else []),
                   cwd=output, stdout=subprocess.DEVNULL, check=True)
    resolved = locked_packages(lockfile.read_text(encoding="utf-8"))
    if not resolved <= upstream:
        raise ValueError(f"core dependency identity differs from upstream: {resolved - upstream!r}")
    with (output / "oracle.ndjson").open("xb") as results:
        subprocess.run(cargo + ["run", "--locked", "--offline", "-j1", "--example", "quiet_oracle",
                                "--", str(HERE / "cases.json"), str(output / "results")],
                       cwd=output, stdout=results, check=True)
    rows = [json.loads(line) for line in (output / "oracle.ndjson").read_bytes().splitlines()]
    cases = json.loads((HERE / "cases.json").read_text(encoding="utf-8"))
    if [(r["id"], r["eol"]) for r in rows] != [(c["id"], e) for c in cases for e in ("LF", "CRLF")]:
        raise ValueError("incomplete or duplicated oracle results")
    print(f"{len(rows)} observations from {REVISION}, {len(resolved)} pinned packages")


if __name__ == "__main__":
    main()
