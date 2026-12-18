"""Build a single isolated probe, pin its hash and require a new test executable."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

cargo, overlay, output = map(Path, sys.argv[1:])
assert all(x.is_absolute() for x in (cargo, overlay, output))
output.mkdir(parents=True)
source = overlay / "source"
rec = json.loads((overlay / "overlay.json").read_bytes())


def digest(file):
    with file.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


assert digest(source / "Cargo.lock") == rec["lock"]
assert digest(source / "crates/texzi-app/src/rich_projection/projection_work.rs") == rec["fixture"]
assert digest(Path(__file__).with_name("overlay.py")) == rec["driver"]
for name, sha in rec["after"].items():
    root = source / "crates/texzi-app/src/rich_projection"
    loc = {
        "lib.rs": source / "crates/texzi-markdown/src/lib.rs",
        "shared.rs": source / "crates/texzi-markdown/src/mapping/shared.rs",
        "rich_projection.rs": root.with_suffix(".rs"),
    }.get(name, root / name)
    assert digest(loc) == sha, name
cmd = [str(cargo), "test", "-p", "texzi-app", "--bin", "texzi-app", "--no-run",
       "--locked", "--offline", "-j1", "--message-format=json-render-diagnostics"]
rec.update(args=cmd, source=str(source), target=os.environ["CARGO_TARGET_DIR"],
           rustflags=os.environ.get("RUSTFLAGS"), started=time.time())
with (output / "build.stdout").open("xb") as out, (output / "build.stderr").open("xb") as err:
    rec["exit"] = subprocess.run(cmd, cwd=source, stdout=out, stderr=err).returncode
rec["seconds"] = time.time() - rec["started"]
if rec["exit"] == 0:
    log = (output / "build.stdout").read_bytes().splitlines()
    exe, = [a for line in log if (a := json.loads(line)).get("executable")
            and a["target"]["name"] == "texzi-app" and a["profile"]["test"]]
    assert not exe["fresh"]
    frozen = output / Path(exe["executable"]).name
    shutil.copyfile(exe["executable"], frozen)
    rec.update(fresh=False, file=frozen.name, sha256=digest(frozen), size=frozen.stat().st_size)
with (output / "identity.json").open("x", encoding="utf8") as f:
    json.dump(rec, f, indent=2)
print(rec["commit"], rec["seconds"], rec["exit"], rec.get("sha256"), flush=True)
sys.exit(rec["exit"])
