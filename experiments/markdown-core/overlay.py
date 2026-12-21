"""Insert count sites in a *fresh archive* of an immutable Git object.

Both arms use the same fixture and counters. Never edits the calling checkout.
Usage: python overlay.py <baseline|revision> <new-isolated-output-directory>
"""
from pathlib import Path
import hashlib
import json
import os
import subprocess
import sys
import tarfile

here = Path(__file__).resolve().parent
repo = here.parents[1]
dst = Path(sys.argv[2]).resolve()
if not Path(sys.argv[2]).is_absolute() or dst.is_relative_to(repo):
    raise ValueError("supply a new absolute directory outside the checkout")
dst.mkdir(parents=True, exist_ok=False)


def git(*args, env=None, data=None):
    return subprocess.check_output(["git", "-C", str(repo), *args], env=env, input=data).decode().strip()


def sha(p):
    with p.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


# A squash merge leaves the private measurement commit outside normal history.
# Use an isolated index and object directory to reconstruct the exact tree.
archive = dst / "input.tar"
origin = {}
if sys.argv[1] == "baseline":
    pin = "9a3ae627acd5ae38c18a6010557bac566683a39e"
    parent = "a99d65b7160cd6e0489e83902a41ea43395f3bb6"
    expected = "d3a1847860514dae33ca20d9c9f03a42a0c1fa18"
    patch = here / "baseline.patch"
    objects = dst / "objects"
    objects.mkdir()
    env = dict(os.environ, GIT_INDEX_FILE=str(dst / "index"),
               GIT_OBJECT_DIRECTORY=str(objects),
               GIT_ALTERNATE_OBJECT_DIRECTORIES=git("rev-parse", "--path-format=absolute", "--git-path", "objects"))
    git("read-tree", parent, env=env)
    # A Windows checkout may give the checked-in text patch CRLF endings.
    git("apply", "--cached", "--unidiff-zero", "-", env=env,
        data=patch.read_bytes().replace(b"\r\n", b"\n"))
    tree = git("write-tree", env=env)
    if tree != expected:
        raise ValueError(("benchmark tree mismatch", tree, expected))
    git("archive", tree, "--mtime=2026-12-14T19:21:13+08:00", "--format=tar", "-o", str(archive), env=env)
    origin = {"reconstructed_from": parent, "patch": sha(patch)}
else:
    pin = git("rev-parse", "--verify", "--end-of-options", sys.argv[1] + "^{commit}")
    tree = git("rev-parse", pin + "^{tree}")
    git("archive", pin, "--format=tar", "-o", str(archive))
source = dst / "source"
with tarfile.open(archive) as files:
    files.extractall(source, filter="data")
app = source / "crates/texzi-app/src"
mod = app / "rich_projection"
fixture = mod / "projection_work.rs"
with fixture.open("xb") as stream:
    stream.write((here / "measure.rs").read_bytes())
files = [app / "rich_projection.rs", mod / "plain_insert.rs", mod / "text_map.rs", mod / "local_patch.rs"]
record = {**origin, "commit": pin, "tree": tree, "lock": sha(source / "Cargo.lock"),
          "archive": sha(archive), "fixture": sha(fixture), "driver": sha(Path(__file__)),
          "before": {p.name: sha(p) for p in files}, "hooks": []}


def insert(path, anchor, counter, expected=1, after=False):
    data = path.read_bytes()
    key = anchor.encode()
    count = data.count(key)
    if count != expected:
        raise ValueError((path, anchor, count))
    code = ("\n#[cfg(test)] crate::rich_projection::projection_work::count(|w| {" + counter + "});\n").encode()
    path.write_bytes(data.replace(key, (key + code) if after else (code + key)))
    record["hooks"].append([path.name, anchor, counter, count, after])


base, paragraph, mapping, patches = files
with base.open("ab") as stream:
    stream.write(b"\n#[cfg(test)] pub(crate) mod projection_work;\n")
insert(base, "let mut tree = import_format()", "w.full_calls += 1; w.full_bytes += source.len();")
insert(mapping, "let mut parsed = Vec::new();", "w.map_input_bytes += span.len(); w.map_builds += 1;")
# The text units and inline objects are both available when the map is published.
key = "Self {\n            units"
eol = "\r\n" if b"\r\n" in mapping.read_bytes() else "\n"
insert(mapping, key.replace("\n", eol), "w.map_units_built += units.len();")
insert(paragraph, "let ast = super::import_format()", "w.local_calls += 1; w.local_bytes += paragraph.len(); w.paragraph_bytes += paragraph.len();")
insert(paragraph, "for later in &mut blocks[index + 1..] {", "w.shifted_followers += 1; w.shifted_units += later.text_map.units.len();", after=True)
# The original two candidates are the literal splice and code indentation.
# Later revisions added edge-space, underscore and backslash/star rewrites.
# Require the expected count, even when instrumenting a newer revision.
patch_data = patches.read_bytes()
expected_clones = 2 + sum(site in patch_data for site in (
    b"let Some((range, replacement)) = p.exposed_space(step)",
    b"fn underscore_seam(",
    b"A preceding literal backslash can absorb the new star's escape.",
))
insert(patches, "let mut raw = p.source.clone();", "w.candidate_source_clones += 1; w.candidate_clone_bytes += p.source.len();", expected=expected_clones)
if "let source = plan.materialize();" in paragraph.read_text(encoding="utf8"):
    insert(paragraph, "let source = plan.materialize();",
           "if span.len() != current.source.len() { w.assembled_source_bytes += source.len(); }", after=True)
else:
    insert(paragraph, "let mut source = current.source.clone();",
           "w.candidate_source_clones += 1; w.candidate_clone_bytes += current.source.len();")
# Only the isolated candidate archive has shared, lazily rebased units.
# Count actual translations made during dispatch, including non-follower units.
shared = source / "crates/texzi-markdown/src/mapping/shared.rs"
if shared.is_file():
    core = shared.parents[1] / "lib.rs"
    files.extend([core, shared])
    record["before"].update({p.name: sha(p) for p in (core, shared)})
    with core.open("ab") as stream:
        stream.write(b"\nstd::thread_local! { pub static PROBE_OFFSETS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }\n")
    point = b"fn translated(&self) -> Arc<Vec<Unit>> {"
    assert shared.read_bytes().count(point) == 1
    shared.write_bytes(shared.read_bytes().replace(
        point, point + b"\ncrate::PROBE_OFFSETS.set(crate::PROBE_OFFSETS.get() + self.original.len());\n"))
    body = "texzi_markdown::PROBE_OFFSETS.take()"
else:
    insert(mapping, "for unit in &mut self.units {", "w.eager_unit_offsets += self.units.len();")
    body = "0"
with base.open("ab") as stream:
    stream.write(("#[cfg(test)] fn take_translated_units() -> usize { " + body + " }\n").encode())
record["after"] = {p.name: sha(p) for p in files}
# Keep the original Mounted event loop and command/receipt dispatch on both
# pins. Observe mount traffic before the fixture consumes the batch items.
thumb = app / "rich_thumb_tests.rs"
viewport = mod / "viewport.rs"
with viewport.open("xb") as stream:
    stream.write((here / "viewport.rs").read_bytes())
record["viewport_fixture"] = sha(viewport)
record["before"]["../rich_thumb_tests.rs"] = sha(thumb)
data = thumb.read_bytes()
for anchor, extra in (
    (b"struct Mounted {", b"\n    viewport: viewport::Traffic,"),
    (b"for item in batch.items {", b"\n                    self.viewport.observe(&item);"),
):
    if data.count(anchor) != 1:
        raise ValueError((thumb, anchor, data.count(anchor)))
    data = data.replace(anchor, anchor + extra)
thumb.write_bytes(data + b'\nmod viewport { include!("rich_projection/viewport.rs"); }\n')
# Both freeze.py and summarize.py check paths relative to rich_projection/.
record["after"].update({"../rich_thumb_tests.rs": sha(thumb), "viewport.rs": sha(viewport)})
(dst / "overlay.json").write_text(json.dumps(record, indent=2), encoding="utf8")
print(pin, record["tree"], record["fixture"], source)
