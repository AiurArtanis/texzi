"""Refresh the dependency inventory with locked Cargo reads only. Python 3.11+."""
import argparse
from collections import defaultdict, deque
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "dependencies" / "resolved.json"
TARGET = "x86_64-pc-windows-msvc"


def cargo(*args):
    return subprocess.check_output(
        ["cargo", *args, "--locked", "--color", "never"], cwd=ROOT, encoding="utf-8"
    )


def digest(path):
    data = path.read_bytes()
    if path.suffix not in (".ico", ".rgba", ".zst"):
        data = data.replace(b"\r\n", b"\n")
    return hashlib.sha256(data).hexdigest()


def local_inputs():
    """Pin declarations, notices and bundled data, not arbitrary working files."""
    paths = {"Cargo.lock", "Cargo.toml", ".cargo/config.toml", "rust-toolchain.toml"}
    for pattern in (
        "crates/*/Cargo.toml", "vendor/*/Cargo.toml", "vendor/*/UPSTREAM-MANIFEST.json",
        "vendor/*/TEXZI-PATCH.md", "vendor/*/NOTICE*", "vendor/*/LICENSE*",
        "vendor/markdown/license", "vendor/nsh-base/fonts/katex.*", "vendor/*/src/**/emoji.tsv",
        "vendor/quiet-core/src/emoji.rs",
        "vendor/nsh-base/src/emoji_picker/emoji.LICENSE.txt",
        "docs/t05/LICENSE-SOURCES.json", "docs/tx00/licenses/SOURCES.md",
        "docs/design-v1/tools/vendor/marked*", "scripts/package-licenses.ps1",
        "crates/texzi-search/*LICEN*", "crates/texzi-app/assets/app.ico",
        "crates/texzi-app/assets/README.md", "crates/texzi-app/assets/origami-icons/LICENSE",
        "crates/texzi-app/assets/origami-icons/README.md",
        "crates/texzi-app/assets/*json", "crates/texzi-app/assets/theme-badges/*.rgba",
    ):
        paths.update(p.relative_to(ROOT).as_posix() for p in ROOT.glob(pattern) if p.is_file())
    return {name: digest(ROOT / name) for name in sorted(paths)}


def workflow_pins():
    """Review actions separately from normal command edits."""
    pins = {}
    for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
        declarations = set()
        for line in path.read_text(encoding="utf-8").splitlines():
            field = line.strip().removeprefix("- ")
            if field.startswith(("uses:", "runs-on:")):
                declarations.add(field.split(" #", 1)[0].rstrip())
        pins[path.name] = sorted(declarations)
    return pins


def tree(scope, edges, known):
    """Use the actual selected tree, with depth before each package, including repeats."""
    features = defaultdict(set)
    stack = []
    pairs = set()
    lines = cargo("tree", *scope, "--target", TARGET, "--prefix", "depth",
                  "-e", edges, "--format", "{p}|{f}").splitlines()
    for row in lines:
        if not row:
            continue
        match = re.fullmatch(r"(\d+)([^\s]+) v([^\s|]+)(?: .*)?\|(.*)", row)
        if not match:
            raise ValueError("unexpected cargo tree line: " + row)
        depth, name, version, flags = match.groups()
        key = f"{name}@{version}"
        if key not in known or int(depth) > len(stack):
            raise ValueError("unresolved tree entry: " + row)
        del stack[int(depth):]
        if stack:
            pairs.add((stack[-1], key))
        stack.append(key)
        features[key].update(filter(None, flags.removesuffix(" (*)").split(",")))
    return features, pairs


def declaration(parent, child, dep, kind):
    # Cargo normalizes rustc crate names. A library target may have a different
    # name than its package. Disambiguate target-specific aliases first.
    options = [d for d in parent["dependencies"] if d["name"] == child["name"]
               and d["kind"] == kind["kind"] and d["target"] == kind["target"]]
    if len(options) != 1:
        options = [d for d in options if (d["rename"] or d["name"]).replace("-", "_") == dep["name"]]
    if len(options) != 1:
        raise ValueError(f"ambiguous edge: {parent['name']} -> {dep['name']}")
    return options[0]


def snapshot():
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    meta = json.loads(cargo("metadata", "--format-version", "1", "--all-features"))
    packages = {p["id"]: p for p in meta["packages"]}
    # Only the current graph has unique name/version pairs. Refuse collisions
    # between registries/git forks instead of conflating their origins.
    ids = {key: f"{p['name']}@{p['version']}" for key, p in packages.items()}
    locked = {f"{p['name']}@{p['version']}": p for p in lock["package"]}
    if len(locked) != len(lock["package"]) or len(set(ids.values())) != len(ids):
        raise ValueError("same name/version from multiple sources; review and extend the tree key")
    if set(ids.values()) != set(locked) or lock.get("patch", {}).get("unused"):
        raise ValueError("Cargo.lock and metadata disagree, or an unused patch needs review")
    workspace = sorted(ids[k] for k in meta["workspace_members"])
    app = ["-p", "texzi-app"]
    production, pairs = tree(app, "normal,build", locked)
    runtime, _ = tree(app, "normal,no-proc-macro", locked)
    tests, _ = tree(["--workspace"], "normal,build,dev", locked)
    if not runtime.keys() <= production.keys() <= tests.keys():
        raise ValueError("inconsistent Windows target trees")

    rows = {}
    for k, key in ids.items():
        p = packages[k]
        source = p["source"]
        if source != locked[key].get("source"):
            raise ValueError("source mismatch: " + key)
        if not source:
            manifest = Path(p["manifest_path"]).relative_to(ROOT).as_posix()
            source = "path:" + manifest
        role = ("normal" if key in runtime else "build" if key in production else
                "test" if key in tests else "other")
        rows[key] = {
            "source": source,
            "repository": p["repository"],
            "license": p["license"] or p["license_file"],
            "windows": role,
            "features": sorted(production.get(key, [])),
            "used_by": [],
        }
        if "checksum" in locked[key]:
            rows[key]["sha256"] = locked[key]["checksum"]
        if not p["source"]:
            pin = ROOT / manifest
            vendor = pin.parent / "UPSTREAM-MANIFEST.json"
            if vendor.is_file():
                rows[key]["upstream"] = json.loads(vendor.read_text(encoding="utf-8"))["commit"]
            elif upstream := (p.get("metadata") or {}).get("upstream"):
                rows[key]["upstream"] = upstream["revision"]

    seen = set()
    for node in meta["resolve"]["nodes"]:
        parent = packages[node["id"]]
        parent_key = ids[node["id"]]
        for dep in node["deps"]:
            child_key = ids[dep["pkg"]]
            pair = (parent_key, child_key)
            seen.add(pair)
            for kind in dep["dep_kinds"]:
                d = declaration(parent, packages[dep["pkg"]], dep, kind)
                entry = {"from": parent_key, "kind": d["kind"] or "normal", "req": d["req"]}
                if d["rename"]:
                    entry["as"] = d["rename"]
                if d["target"]:
                    entry["target"] = d["target"]
                if d["optional"]:
                    entry["optional"] = True
                if not d["uses_default_features"]:
                    entry["default_features"] = False
                if d["features"]:
                    entry["features"] = sorted(d["features"])
                rows[child_key]["used_by"].append(entry)
    if pairs - seen:
        raise ValueError(f"unresolved Windows edges: {sorted(pairs - seen)}")
    parents = defaultdict(list)
    for parent, child in sorted(pairs):
        parents[child].append(parent)
    for key, row in rows.items():
        row["used_by"].sort(key=lambda d: (d["from"], d["kind"], d.get("target", ""), d.get("as", "")))
        if key in production:
            row["windows_parents"] = parents[key]
    return {
        "format": 1, "target": TARGET, "workspace": workspace,
        "inputs": local_inputs(),
        "workflows": workflow_pins(),
        "packages": {k: rows[k] for k in sorted(rows)},
    }


def encode(data):
    # Keep each change local: one package and one incoming edge per line.
    def dump(obj):
        return json.dumps(obj, ensure_ascii=False, separators=(", ", ": "))
    lines = ["{"]
    for k in ("format", "target", "workspace"):
        lines.append(f'  "{k}": {dump(data[k])},')
    for k in ("inputs", "workflows"):
        lines.append(f'  "{k}": {{')
        lines.append(",\n".join(f"    {dump(name)}: {dump(v)}" for name, v in data[k].items()))
        lines.append("  },")
    blocks = []
    for name, row in data["packages"].items():
        header = dump({k: v for k, v in row.items() if k != "used_by"})[:-1]
        edges = ",\n".join("        " + dump(e) for e in row["used_by"])
        blocks.append(f'    {dump(name)}: {header}, "used_by": [\n{edges}\n    ]}}')
    lines.extend(['  "packages": {', ",\n".join(blocks), "  }", "}"])
    return ("\n".join(lines) + "\n").encode("utf-8")


def explain(data, query):
    rows = data["packages"]
    matches = [k for k in rows if k == query or k.partition("@")[0] == query]
    if len(matches) != 1:
        raise ValueError(f"specify one package@version: {matches}")
    key = matches[0]
    print(key, rows[key]["source"], rows[key]["windows"])
    for production in (True, False):
        todo = deque([[key]])
        seen = {key}
        while todo:
            path = todo.popleft()
            current = path[-1]
            if current in data["workspace"]:
                print("windows:" if production else "all:", " <- ".join(path))
            node = rows[current]
            parents = node.get("windows_parents", []) if production else [e["from"] for e in node["used_by"]]
            for parent in sorted(set(parents) - seen):
                seen.add(parent)
                todo.append(path + [parent])


def differences(old, new):
    for section in ("packages", "inputs", "workflows"):
        before = old.get(section, {})
        after = new[section]
        for key in sorted(before.keys() | after.keys()):
            if key not in before:
                print("+", key)
            elif key not in after:
                print("-", key)
            elif before[key] != after[key]:
                print("~", key)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    options = parser.add_mutually_exclusive_group()
    options.add_argument("--check", action="store_true", help="verify checked-in inventory (default)")
    options.add_argument("--write", action="store_true", help="write resolved.json only")
    options.add_argument("--explain", metavar="PACKAGE", help="print reverse paths from the saved graph")
    args = parser.parse_args()
    if args.explain:
        explain(json.loads(OUT.read_bytes()), args.explain)
        return 0
    data = snapshot()
    encoded = encode(data)
    if json.loads(encoded) != data:
        raise ValueError("inventory serialization mismatch")
    if re.search(rb'(?i)file:/|(?<![a-z])[a-z]:[/\\]|https?://[^/"\s]*@', encoded):
        raise ValueError("review unexpected local path or credential-bearing URL")
    rows = data["packages"]
    print(f"{TARGET}, {len(rows)} locked,", ", ".join(
        f"{role}={sum(row['windows'] == role for row in rows.values())}"
        for role in ("normal", "build", "test", "other")
    ))
    if args.write:
        OUT.write_bytes(encoded)
    elif not OUT.is_file() or OUT.read_bytes() != encoded:
        if OUT.is_file():
            differences(json.loads(OUT.read_bytes()), data)
        print("Inventory differs. Review changes and history before --write.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(exc, file=sys.stderr)
        sys.exit(2)
