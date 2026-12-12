"""Prepare synthetic Texzi recovery records. Never starts a process or touches a desktop."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import stat


def row87(i):
    return f"QA87 row {i:05d} ".ljust(62,'x')
TAIL = b''.join(b'\n'+row87(i).encode('ascii')+b'\n' for i in range(1,8192)) + b'\n'+b'QA87 final'.ljust(34,b'z')+b'\n'
ACTIVE = b"# Start87\n\nRECOVERY87ACTIVE\n" + TAIL
assert len(ACTIVE)==524288
ACTIVE_TAB = "active-87.md"
MAIN_ID = 900000010
RECORD_EPOCH = 1767225600
SIZES = (512 * 1024, 1024 * 1024, 2 * 1024 * 1024)
ARMS = ("single-small", "single-rich", "multi-light", "multi-draft")


def digest(raw):
    return hashlib.sha256(raw).hexdigest().upper()


def json_bytes(value):
    return json.dumps(value, ensure_ascii=True, separators=(",", ":")).encode("ascii")


def private_parent(path):
    if not path.is_absolute() or path.resolve(strict=True) != path or path == Path(path.anchor):
        raise ValueError("use an existing absolute private trial parent without redirection")
    for component in (path, *path.parents):
        info = component.lstat()
        if not stat.S_ISDIR(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400:
            raise ValueError(f"unsafe trial ancestor: {component}")


def units(path):
    raw = str(path).encode("utf-16le")
    return [int.from_bytes(raw[i:i + 2], "little") for i in range(0, len(raw), 2)]


def rich_bytes(label, size):
    blocks = []
    for number in range(size // 256):
        prefix = (f"{label} {number:05d} **strong** `code` and *emphasis*.\n"
                  "Short synthetic Markdown paragraph. ").encode("ascii")
        filler = b"Regular synthetic words. " * 12
        blocks.append(prefix + filler[:254 - len(prefix)] + b"\n\n")
    raw = b"".join(blocks)
    assert len(raw) == size
    return raw


def tab(number, path, rich, draft=None):
    return {"id": number, "path": units(path), "view": {"rich": rich, "zoom_percent": 100},
            "draft": draft, "blank": None}


def window(tabs):
    return {"version": 1, "folder": None, "sidebar": False, "sidebar_width": 240,
            "placement": None, "tabs": tabs, "active": 1, "split": None}


def seed(base, arm):
    private_parent(base.parent)
    base.mkdir(exist_ok=False)
    env = {name: str(base / folder) for name, folder in (
        ("LOCALAPPDATA", "local"), ("APPDATA", "roaming"), ("TEMP", "temp"), ("TMP", "temp"))}
    for value in set(env.values()):
        Path(value).mkdir()
    recovery = Path(env["LOCALAPPDATA"]) / "texzi" / "recovery"
    recovery.mkdir(parents=True)
    fixtures = base / "fixtures"
    fixtures.mkdir()
    files = {}

    def write(path, raw, timestamp=None):
        with path.open("xb") as stream:
            stream.write(raw)
        if timestamp is not None:
            os.utime(path, (timestamp, timestamp))
        assert path.read_bytes() == raw
        files[path.relative_to(base).as_posix()] = {"bytes": len(raw), "sha256": digest(raw)}

    write(recovery.parent / "settings.json", json_bytes({"version": 1, "user": {
        "files.autoSave": "off", "session.restoreOnStartup": True, "session.restoreUnsaved": True},
        "folders": {}}))
    active = fixtures / ACTIVE_TAB
    write(active, ACTIVE)
    tabs = [tab(1, active, True)]
    main_tab_files = [active.name]
    if arm == "single-rich":
        for number, size in enumerate(SIZES, 2):
            document = fixtures / f"inactive-{number:02}.md"
            write(document, rich_bytes(f"INACTIVE{number}", size))
            tabs.append(tab(number, document, True))
            main_tab_files.append(document.name)
    main_path = recovery / f"{MAIN_ID}.json"
    write(main_path, json_bytes(window(tabs)), RECORD_EPOCH + 120)

    children = []
    if arm.startswith("multi-"):
        for index, size in enumerate((SIZES[0], SIZES[-1]), 1):
            window_id = MAIN_ID - index
            document = fixtures / f"child-{index:02}.txt"
            original = f"CHILD87BASE{index}\n".encode("ascii")
            write(document, original)
            marker = f"CHILD87DRAFT{index}"
            draft = {"text": (rich_bytes(marker, size).decode("ascii") if arm == "multi-draft"
                              else f"{marker}\n"), "encoding": "utf-8", "bom": False, "eol": "LF",
                     "disk_sha256": list(hashlib.sha256(original).digest())}
            path = recovery / f"{window_id}.json"
            write(path, json_bytes(window([tab(1, document, False, draft)])), RECORD_EPOCH + index)
            assert path.stat().st_mtime_ns < main_path.stat().st_mtime_ns
            children.append({"recordId": str(window_id), "expectedArg": f"--texzi-restore-window={window_id}",
                             "bodyPrefix": marker, "draftUtf8Bytes": len(draft["text"].encode("utf-8")),
                             "draftSha256": digest(draft["text"].encode("utf-8"))})
    plan = {"schema": "texzi-recovery-ab-seed.v1", "scope": "offline-seed", "arm": arm,
            "env": env, "restoreAllArgs": [], "mainRecordId": str(MAIN_ID),
            "activeSha256": digest(ACTIVE), "spec": {
                "scenario": "restored", "mode": "rich", "typewriter": False, "panes": 1,
                "selectedTabFile": ACTIVE_TAB, "baselineLine": "RECOVERY87ACTIVE"},
            "expectedMainTabFiles": main_tab_files, "expectedChildren": children, "files": files}
    receipt = base / "seed.json"
    receipt.write_bytes(json_bytes(plan) + b"\n")
    return {"path": str(receipt), "sha256": digest(receipt.read_bytes()), "arm": arm}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("arm", choices=ARMS)
    parser.add_argument("new_trial_root", type=Path)
    args = parser.parse_args()
    print(json.dumps(seed(args.new_trial_root, args.arm), indent=2))


if __name__ == "__main__":
    main()
